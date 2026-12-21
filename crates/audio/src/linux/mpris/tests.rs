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

#[derive(Debug, Clone)]
struct MockState {
    status: String,
    title: String,
    position_us: i64,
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
        let title = self.0.lock().unwrap().title.clone();
        let own = |v: Value<'_>| OwnedValue::try_from(v).unwrap();
        HashMap::from([
            ("xesam:title".into(), own(Value::from(title))),
            ("xesam:artist".into(), own(Value::from(vec!["Mock Artist"]))),
            ("xesam:album".into(), own(Value::from("Mock Album"))),
            ("mpris:length".into(), own(Value::from(200_000_000_i64))),
        ])
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn position(&self) -> i64 {
        self.0.lock().unwrap().position_us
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
        },
    );
    let mut monitor = SmtcMediaMonitor::start_on(Some(bus.1.clone()));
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
fn missing_bus_reports_nothing_and_stops_promptly() {
    let mut monitor =
        SmtcMediaMonitor::start_on(Some("unix:path=/nonexistent/frame-rust-bus".into()));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(monitor.latest(), MediaMetadataSnapshot::default());
    let begin = Instant::now();
    monitor.stop();
    assert!(begin.elapsed() < Duration::from_secs(2));
}
