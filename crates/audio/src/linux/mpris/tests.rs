//! Unit tests for the MPRIS mapping and selection, and an end-to-end test against mock players on
//! a private `dbus-daemon`.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use zbus::blocking::Connection;
use zbus::blocking::connection::Builder;
use zbus::zvariant::{OwnedValue, Value};

use super::*;

fn player(name: &str, state: MediaPlaybackState, activity: u64) -> Player {
    let mut p = Player::new(name.to_string(), format!(":{name}"));
    p.state = state;
    p.activity = activity;
    p
}

#[test]
fn playing_player_wins_then_the_current_one_then_the_most_recent() {
    use MediaPlaybackState::{Paused, Playing, Stopped};
    let players = [
        player("a", Paused, 5),
        player("b", Playing, 1),
        player("c", Playing, 2),
        player("d", Stopped, 9),
    ];
    assert_eq!(select(&players, None).unwrap().name, "c");
    assert_eq!(select(&players, Some("b")).unwrap().name, "b");
    assert_eq!(select(&players, Some("a")).unwrap().name, "c");
    assert_eq!(select(&players[3..], None).unwrap().name, "d");
    assert!(select(&[], None).is_none());
}

#[test]
fn metadata_is_mapped_and_length_limited() {
    let long = format!("a\n{}", "x".repeat(5000));
    let map: HashMap<String, Value<'_>> = HashMap::from([
        ("xesam:title".into(), Value::from(long)),
        ("xesam:artist".into(), Value::from(vec!["One", "Two"])),
        ("xesam:album".into(), Value::from("Album")),
        ("xesam:albumArtist".into(), Value::from(vec!["Band"])),
        ("mpris:length".into(), Value::from(90_500_000_u64)),
    ]);
    let track = parse_track(&map);
    assert_eq!(track.title.chars().count(), MAX_TEXT);
    assert!(track.title.starts_with("ax"));
    assert_eq!(track.artist, "One, Two");
    assert_eq!(track.album, "Album");
    assert_eq!(track.album_artist, "Band");
    assert!((track.duration_sec - 90.5).abs() < 1e-9);
    assert_eq!(parse_track(&HashMap::new()), Track::default());
}

#[test]
fn player_names_and_statuses_are_recognised() {
    assert!(is_player_name("org.mpris.MediaPlayer2.vlc"));
    assert!(!is_player_name(PLAYERCTLD));
    assert!(!is_player_name("org.mpris.MediaPlayer2"));
    assert_eq!(parse_status("Playing"), MediaPlaybackState::Playing);
    assert_eq!(parse_status("bogus"), MediaPlaybackState::Stopped);
    assert!((extrapolate_position(10.0, 12.0, 5.0) - 12.0).abs() < 1e-9);
}

#[test]
fn a_timeout_quiets_a_player_and_signals_are_merged_per_sender() {
    let mut p = player("a", MediaPlaybackState::Playing, 1);
    let timeout: zbus::Result<()> = Err(zbus::Error::InputOutput(Arc::new(
        std::io::ErrorKind::TimedOut.into(),
    )));
    p.called(&timeout);
    assert!(!p.reachable());
    assert_eq!(p.quiet, QUIET * 2);
    p.called(&Ok(()));
    assert!(p.reachable() && p.quiet == QUIET);

    let mut mail = Mailbox::default();
    for _ in 0..1000 {
        mail.sender(":1.5".into()).unwrap().invalidated = true;
    }
    assert_eq!(mail.senders.len(), 1);
    for i in 0..1000 {
        let _ = mail.sender(format!(":2.{i}"));
        mail.owner(format!("{PREFIX}{i}"), String::new());
    }
    assert_eq!(mail.senders.len(), MAX_PENDING);
    assert_eq!(mail.owners.len(), MAX_PENDING);
}

#[derive(Debug, Clone, Default)]
struct MockState {
    status: String,
    title: String,
    position_us: i64,
    art_url: String,
    /// Transport methods that were called.
    calls: Vec<&'static str>,
}

struct MockPlayer(Arc<Mutex<MockState>>);

#[zbus::interface(name = "org.mpris.MediaPlayer2.Player")]
impl MockPlayer {
    #[zbus(property)]
    fn playback_status(&self) -> String {
        self.0.lock().unwrap().status.clone()
    }

    #[zbus(property)]
    fn metadata(&self) -> HashMap<String, OwnedValue> {
        let state = self.0.lock().unwrap().clone();
        let title = state.title;
        let own = |v: Value<'_>| OwnedValue::try_from(v).unwrap();
        HashMap::from([
            ("xesam:title".into(), own(Value::from(title))),
            ("mpris:artUrl".into(), own(Value::from(state.art_url))),
            ("xesam:artist".into(), own(Value::from(vec!["Mock Artist"]))),
            ("xesam:album".into(), own(Value::from("Mock Album"))),
            ("mpris:length".into(), own(Value::from(200_000_000_i64))),
        ])
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn position(&self) -> i64 {
        self.0.lock().unwrap().position_us
    }

    fn previous(&self) {
        self.0.lock().unwrap().calls.push("Previous");
    }

    fn play_pause(&self) {
        self.0.lock().unwrap().calls.push("PlayPause");
    }

    fn next(&self) {
        self.0.lock().unwrap().calls.push("Next");
    }
}

struct Bus(Child, String);

impl Bus {
    fn start() -> Option<Self> {
        let mut child = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--nopidfile", "--print-address=1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut address = String::new();
        BufReader::new(child.stdout.take()?)
            .read_line(&mut address)
            .ok()?;
        Some(Self(child, address.trim().to_string()))
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn mock(bus: &Bus, name: &str, state: MockState) -> (Connection, Arc<Mutex<MockState>>) {
    let state = Arc::new(Mutex::new(state));
    let conn = Builder::address(bus.1.as_str())
        .unwrap()
        .serve_at(PATH, MockPlayer(Arc::clone(&state)))
        .unwrap()
        .name(format!("{PREFIX}{name}"))
        .unwrap()
        .build()
        .unwrap();
    (conn, state)
}

fn until(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !check() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn notify(conn: &Connection, change: &str) {
    let iface = conn
        .object_server()
        .interface::<_, MockPlayer>(PATH)
        .unwrap();
    let emitter = iface.signal_emitter();
    let player = iface.get();
    zbus::block_on(async {
        match change {
            "status" => player.playback_status_changed(emitter).await,
            _ => player.metadata_changed(emitter).await,
        }
    })
    .unwrap();
}

#[test]
fn follows_mock_players_on_a_private_bus() {
    let Some(bus) = Bus::start() else {
        eprintln!("SKIPPED: dbus-daemon is not available");
        return;
    };
    let (first, first_state) = mock(
        &bus,
        "first",
        MockState {
            status: "Playing".into(),
            title: "Song A".into(),
            position_us: 42_000_000,
            ..MockState::default()
        },
    );
    let mut monitor = SmtcMediaMonitor::start_on(Some(bus.1.clone()), Options::default());
    let mut meta_rev = 0;
    let mut time_rev = 0;

    // Player already present at start-up.
    until("first player", || monitor.latest().title == "Song A");
    let snap = monitor.snapshot_if_changed(&mut meta_rev).unwrap();
    assert_eq!(snap.artist, "Mock Artist");
    assert_eq!(snap.album_title, "Mock Album");
    assert_eq!(snap.state, MediaPlaybackState::Playing);
    assert!((snap.duration_sec - 200.0).abs() < 1e-9);
    assert!((42.0..45.0).contains(&snap.position_sec), "{snap:?}");
    assert!(monitor.snapshot_if_changed(&mut meta_rev).is_none());
    let (position, _) = monitor.timeline_if_changed(&mut time_rev).unwrap();
    std::thread::sleep(Duration::from_millis(400));
    let (later, _) = monitor.timeline_if_changed(&mut time_rev).unwrap();
    assert!(later > position + 0.2, "{position} -> {later}");

    // Track change.
    first_state.lock().unwrap().title = "Song B".into();
    first_state.lock().unwrap().position_us = 1_000_000;
    notify(&first, "metadata");
    until("track change", || monitor.latest().title == "Song B");
    assert!(monitor.snapshot_if_changed(&mut meta_rev).is_some());
    until("new position", || monitor.latest().position_sec < 5.0);

    // Seek.
    zbus::block_on(first.inner().emit_signal(
        None::<&str>,
        PATH,
        PLAYER,
        "Seeked",
        &(120_000_000_i64,),
    ))
    .unwrap();
    until("seek", || monitor.latest().position_sec >= 120.0);

    // Pause freezes the position.
    first_state.lock().unwrap().status = "Paused".into();
    first_state.lock().unwrap().position_us = 121_000_000;
    notify(&first, "status");
    until("pause", || {
        monitor.latest().state == MediaPlaybackState::Paused
    });
    until("paused position", || {
        (monitor.latest().position_sec - 121.0).abs() < 0.01
    });

    // A second, playing player appears and is preferred; when it leaves we fall back.
    let (second, _) = mock(
        &bus,
        "second",
        MockState {
            status: "Playing".into(),
            title: "Other".into(),
            position_us: 0,
            ..MockState::default()
        },
    );
    until("second player", || monitor.latest().title == "Other");
    drop(second);
    until("fallback", || monitor.latest().title == "Song B");
    drop(first);
    until("no players", || {
        monitor.latest() == MediaMetadataSnapshot::default()
    });

    let begin = Instant::now();
    monitor.stop();
    assert!(begin.elapsed() < Duration::from_secs(1));
}

#[test]
fn a_player_whose_object_appears_after_its_name_is_read_again() {
    let Some(bus) = Bus::start() else {
        eprintln!("SKIPPED: dbus-daemon is not available");
        return;
    };
    let mut monitor = SmtcMediaMonitor::start_on(Some(bus.1.clone()), Options::default());
    // zbus answers calls with an error until the object is added, and sends no signal for it.
    let conn = Builder::address(bus.1.as_str())
        .unwrap()
        .serve_at("/other", MockPlayer(Arc::default()))
        .unwrap()
        .name(format!("{PREFIX}late"))
        .unwrap()
        .build()
        .unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let state = MockState {
        status: "Playing".into(),
        title: "Late".into(),
        ..MockState::default()
    };
    conn.object_server()
        .at(PATH, MockPlayer(Arc::new(Mutex::new(state))))
        .unwrap();
    until("late player", || monitor.latest().title == "Late");
    monitor.stop();
}

#[test]
fn missing_bus_reports_nothing_and_stops_promptly() {
    let mut monitor = SmtcMediaMonitor::start_on(
        Some("unix:path=/nonexistent/frame-rust-bus".into()),
        Options::default(),
    );
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(monitor.latest(), MediaMetadataSnapshot::default());
    let begin = Instant::now();
    monitor.stop();
    assert!(begin.elapsed() < Duration::from_secs(2));
}

/// A player that owns its name and never answers a call (it has no object server).
fn hung(bus: &Bus, name: &str) -> Connection {
    Builder::address(bus.1.as_str())
        .unwrap()
        .name(format!("{PREFIX}{name}"))
        .unwrap()
        .build()
        .unwrap()
}

fn stop_time(monitor: &mut SmtcMediaMonitor) -> Duration {
    let begin = Instant::now();
    monitor.stop();
    begin.elapsed()
}

#[test]
fn stop_is_prompt_with_five_hung_players() {
    let Some(bus) = Bus::start() else {
        eprintln!("SKIPPED: dbus-daemon is not available");
        return;
    };
    let _players: Vec<Connection> = (0..5).map(|i| hung(&bus, &format!("hung{i}"))).collect();
    // Stopped during the first calls, and again well into the list.
    for after in [100, 700] {
        let mut monitor = SmtcMediaMonitor::start_on(Some(bus.1.clone()), Options::default());
        std::thread::sleep(Duration::from_millis(after));
        let took = stop_time(&mut monitor);
        eprintln!("5 hung players, stop after {after} ms took {took:?}");
        assert!(took < CALL_TIMEOUT + Duration::from_millis(250), "{took:?}");
    }
}

#[test]
fn flooding_hung_players_neither_delay_stop_nor_starve_a_healthy_one() {
    let Some(bus) = Bus::start() else {
        eprintln!("SKIPPED: dbus-daemon is not available");
        return;
    };
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let floods: Vec<_> = (0..2)
        .map(|i| {
            let conn = hung(&bus, &format!("flood{i}"));
            let done = Arc::clone(&done);
            std::thread::spawn(move || {
                let mut sent = 0_u32;
                while !done.load(Ordering::Acquire) {
                    zbus::block_on(conn.inner().emit_signal(
                        None::<&str>,
                        PATH,
                        PROPERTIES,
                        "PropertiesChanged",
                        &(PLAYER, HashMap::<&str, Value<'_>>::new(), ["Metadata"]),
                    ))
                    .unwrap();
                    sent += 1;
                    std::thread::sleep(Duration::from_millis(if sent.is_multiple_of(2) {
                        10
                    } else {
                        0
                    }));
                }
            })
        })
        .collect();
    let (healthy, state) = mock(
        &bus,
        "healthy",
        MockState {
            status: "Playing".into(),
            title: "Before".into(),
            position_us: 0,
            ..MockState::default()
        },
    );
    let mut monitor = SmtcMediaMonitor::start_on(Some(bus.1.clone()), Options::default());
    until("healthy player among floods", || {
        monitor.latest().title == "Before"
    });
    std::thread::sleep(Duration::from_secs(2));
    state.lock().unwrap().title = "After".into();
    let begin = Instant::now();
    notify(&healthy, "metadata");
    until("update among floods", || monitor.latest().title == "After");
    eprintln!("update during flood took {:?}", begin.elapsed());
    let took = stop_time(&mut monitor);
    eprintln!("2 flooding hung players, stop took {took:?}");
    done.store(true, Ordering::Release);
    floods.into_iter().for_each(|f| f.join().unwrap());
    assert!(took < CALL_TIMEOUT + Duration::from_millis(250), "{took:?}");
}

#[test]
fn players_are_named_filtered_and_browsers_left_out() {
    let named = |bus: &str, entry: &str, identity: &str| {
        let name = format!("{PREFIX}{bus}");
        let mut p = player("x", MediaPlaybackState::Playing, 1);
        p.source = source_id(&name, entry, identity);
        p
    };
    let spotify = named("spotify", "com.spotify.Client", "Spotify");
    let cider = named("chromium.instance42", "sh.cider.genten", "Cider");
    let chrome = named("chromium.instance7", "google-chrome", "Chrome");
    let librewolf = named("firefox.instance_1_2", "librewolf", "LibreWolf");
    let vlc = named("vlc", "", "");
    assert_eq!(cider.source, "Apple Music (Cider)");
    assert_eq!(vlc.source, "vlc");
    assert_eq!(named("chromium.instance7", "", "").source, "chromium");
    let only = |filter, exclude_browsers| {
        let options = Options {
            filter,
            fetch_artwork: false,
            exclude_browsers,
        };
        [&spotify, &cider, &chrome, &librewolf, &vlc].map(|p| options.allows(p))
    };
    use MediaSourceFilter::{All, AppleMusic, Spotify};
    assert_eq!(only(All, false), [true; 5]);
    assert_eq!(only(All, true), [true, true, false, false, true]);
    assert_eq!(only(Spotify, false), [true, false, false, false, false]);
    assert_eq!(only(AppleMusic, false), [false, true, false, false, false]);
}

#[test]
fn artwork_follows_the_track_and_commands_reach_the_player() {
    let Some(bus) = Bus::start() else {
        eprintln!("SKIPPED: dbus-daemon is not available");
        return;
    };
    let dir = std::env::temp_dir().join(format!("frame-mpris-art-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let png = |tag: &str| [&b"\x89PNG\r\n\x1a\n"[..], tag.as_bytes()].concat();
    let cover = dir.join("cover.png");
    std::fs::write(&cover, png("a")).unwrap();
    let (conn, state) = mock(
        &bus,
        "covers",
        MockState {
            status: "Playing".into(),
            title: "Song A".into(),
            art_url: format!("file://{}", cover.display()),
            ..MockState::default()
        },
    );
    let mut monitor = SmtcMediaMonitor::start_on(
        Some(bus.1.clone()),
        Options {
            fetch_artwork: true,
            ..Options::default()
        },
    );
    let bytes = |monitor: &SmtcMediaMonitor| monitor.latest().thumbnail_bytes;
    until("first cover", || {
        bytes(&monitor).as_deref() == Some(&png("a"))
    });
    assert_eq!(monitor.latest().source_app_id, "covers");
    let first_rev = monitor.latest().thumbnail_rev;

    // The same file name with another picture, for another track.
    std::fs::write(&cover, png("b")).unwrap();
    state.lock().unwrap().title = "Song B".into();
    notify(&conn, "metadata");
    until("second cover", || {
        bytes(&monitor).as_deref() == Some(&png("b"))
    });
    assert!(monitor.latest().thumbnail_rev > first_rev);

    // Art that cannot be used clears the picture.
    state.lock().unwrap().art_url = "data:image/png;base64,AAAA".into();
    state.lock().unwrap().title = "Song C".into();
    notify(&conn, "metadata");
    until("no cover", || {
        monitor.latest().title == "Song C" && bytes(&monitor).is_none()
    });

    use MediaTransportCommand::{Next, PlayPause, Previous};
    for cmd in [PlayPause, Next, Previous] {
        monitor.send_transport(cmd);
    }
    until("commands", || {
        state.lock().unwrap().calls == ["PlayPause", "Next", "Previous"]
    });

    drop(conn);
    until("no players", || {
        monitor.latest().title.is_empty() && bytes(&monitor).is_none()
    });
    monitor.stop();
    std::fs::remove_dir_all(dir).unwrap();
}
