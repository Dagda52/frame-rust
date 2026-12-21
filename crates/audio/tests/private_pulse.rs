//! End-to-end check of Linux loopback capture and other-app detection against a throw-away
//! PipeWire server (`pipewire`, `wireplumber -p policy`, `pipewire-pulse` and one null sink) in a
//! temporary `XDG_RUNTIME_DIR`. The desktop's own sound server and hardware are never touched.
//!
//! Needs `pipewire`, `wireplumber`, `pipewire-pulse`, `pw-cli`, `pw-metadata`, `dbus-daemon`,
//! `mpv` and `setsid`. Run with:
//! `cargo test -p frame-audio --test private_pulse -- --ignored --nocapture`

#![cfg(target_os = "linux")]

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use frame_audio::{AudioSpectrumSnapshot, OtherAudioMonitor, WasapiLoopbackCapture};

const INSIDE: &str = "FRAME_AUDIO_PRIVATE_SERVER";
const PULSE_PID: &str = "FRAME_AUDIO_PRIVATE_PULSE_PID";
const TEST: &str = "capture_and_detection_against_a_private_server";

/// Kills the servers this test started, newest first.
struct Servers(Vec<Child>);

impl Drop for Servers {
    fn drop(&mut self) {
        for child in self.0.iter_mut().rev() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn isolate(command: &mut Command, dir: &Path) {
    let runtime = dir.join("rt");
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", dir)
        .env("XDG_RUNTIME_DIR", &runtime)
        .env("PIPEWIRE_RUNTIME_DIR", &runtime)
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("XDG_STATE_HOME", dir.join("state"))
        .env(
            "PULSE_SERVER",
            format!("unix:{}", runtime.join("pulse/native").display()),
        )
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path={}", runtime.join("bus").display()),
        );
}

fn server(dir: &Path, program: &str, args: &[&str]) -> Child {
    let mut command = Command::new(program);
    command.args(args);
    isolate(&mut command, dir);
    command
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|e| panic!("cannot start {program}: {e}"))
}

fn run(program: &str, args: &[&str]) {
    let status = Command::new(program)
        .args(args)
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "{program} {args:?} failed");
}

fn null_sink(name: &str, priority: u32) {
    run(
        "pw-cli",
        &[
            "create-node",
            "adapter",
            &format!(
                "{{ factory.name=support.null-audio-sink node.name={name} media.class=Audio/Sink \
                 object.linger=true audio.position=[FL FR] priority.session={priority} }}"
            ),
        ],
    );
}

fn mpv_args(source: &str, seconds: u32) -> Vec<String> {
    [
        "--no-config",
        "--really-quiet",
        "--ao=pulse",
        "--no-video",
        &format!("--length={seconds}"),
        source,
    ]
    .map(str::to_string)
    .to_vec()
}

/// Plays from a process that is not a descendant of this test, i.e. "another application".
fn play_elsewhere(source: &str, seconds: u32) {
    play_elsewhere_on(source, seconds, None);
}

fn play_elsewhere_on(source: &str, seconds: u32, device: Option<&str>) {
    let status = Command::new("setsid")
        .arg("-f")
        .arg("mpv")
        .args(device.map(|d| format!("--audio-device={d}")))
        .args(mpv_args(source, seconds))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());
}

fn wait_for(seconds: u64, mut check: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < deadline {
        if check() {
            return true;
        }
        sleep(Duration::from_millis(20));
    }
    false
}

fn loudest(bands: &[f32]) -> (usize, f32) {
    bands
        .iter()
        .copied()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap()
}

fn describe(label: &str, snap: &AudioSpectrumSnapshot, other: bool) {
    let (band, value) = loudest(&snap.left_64);
    println!(
        "{label}: peak={:.3} loudest_left_band={band} ({value:.3}) other_app_playing={other}",
        snap.peak
    );
}

const TONE: &str = "av://lavfi:sine=frequency=1000:sample_rate=48000";
/// Band of 1 kHz in the 64 logarithmic bands from 25 Hz to 16 kHz.
const TONE_BANDS: std::ops::RangeInclusive<usize> = 34..=39;

/// The state PipeWire reports for a node, e.g. `"suspended"` or `"running"`.
fn node_state(name: &str) -> String {
    let out = Command::new("pw-cli")
        .args(["info", name])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|line| {
            line.split_once("state: ")
                .map(|(_, state)| state.to_string())
        })
        .unwrap_or_default()
}

fn checks() {
    // Pausing and stopping while the capture is still connecting.
    let mut early = WasapiLoopbackCapture::start();
    early.set_paused(true);
    assert!(early.snapshot().is_silent());
    early.set_paused(false);
    let begin = Instant::now();
    early.stop();
    assert!(begin.elapsed() < Duration::from_secs(1));

    let mut capture = WasapiLoopbackCapture::start();
    let mut other = OtherAudioMonitor::start();
    sleep(Duration::from_millis(1500));
    describe("idle", &capture.snapshot(), other.is_other_app_playing());
    assert!(capture.snapshot().is_silent());
    assert!(!other.is_other_app_playing());
    // Listening alone lets an idle output suspend; the tone below is still captured.
    assert!(
        wait_for(15, || node_state("frame_null").contains("suspended")),
        "the idle output stays {}",
        node_state("frame_null")
    );
    println!(
        "idle output with capture open: {}",
        node_state("frame_null")
    );

    // Our own child process is heard by the capture but is not "another app".
    let mut own = Command::new("mpv").args(mpv_args(TONE, 4)).spawn().unwrap();
    assert!(wait_for(4, || capture.snapshot().peak > 0.2));
    sleep(Duration::from_millis(1800));
    describe(
        "own tone",
        &capture.snapshot(),
        other.is_other_app_playing(),
    );
    assert!(TONE_BANDS.contains(&loudest(&capture.snapshot().left_64).0));
    assert!(TONE_BANDS.contains(&loudest(&capture.snapshot().right_64).0));
    assert!(!other.is_other_app_playing(), "own process counted");
    own.wait().unwrap();
    assert!(wait_for(3, || capture.snapshot().is_silent()));

    play_elsewhere(TONE, 6);
    let begin = Instant::now();
    assert!(wait_for(5, || other.is_other_app_playing()));
    println!("other app detected after {:?}", begin.elapsed());
    sleep(Duration::from_millis(1600));
    describe(
        "other tone",
        &capture.snapshot(),
        other.is_other_app_playing(),
    );
    assert!(other.is_other_app_playing());
    assert!(TONE_BANDS.contains(&loudest(&capture.snapshot().left_64).0));

    capture.set_paused(true);
    sleep(Duration::from_millis(300));
    assert!(capture.snapshot().is_silent());
    capture.set_paused(false);
    assert!(wait_for(3, || capture.snapshot().peak > 0.2), "no resume");
    println!("pause releases, resume restores: ok");

    assert!(wait_for(6, || !other.is_other_app_playing()));
    assert!(wait_for(3, || capture.snapshot().is_silent()));
    describe(
        "tone ended",
        &capture.snapshot(),
        other.is_other_app_playing(),
    );

    // An open but silent stream does not count.
    play_elsewhere("av://lavfi:anullsrc=sample_rate=48000", 4);
    sleep(Duration::from_millis(2500));
    describe(
        "silent stream",
        &capture.snapshot(),
        other.is_other_app_playing(),
    );
    assert!(!other.is_other_app_playing(), "silent stream counted");
    sleep(Duration::from_millis(2000));

    // Capture follows the default output: a tone on a second sink is not heard until that sink
    // becomes the default.
    null_sink("frame_second", 100);
    sleep(Duration::from_millis(500));
    play_elsewhere_on(TONE, 9, Some("pulse/frame_second"));
    assert!(wait_for(5, || other.is_other_app_playing()));
    sleep(Duration::from_millis(500));
    assert!(capture.snapshot().is_silent(), "heard a non-default sink");
    run(
        "pw-metadata",
        &[
            "0",
            "default.configured.audio.sink",
            "{ \"name\": \"frame_second\" }",
            "Spa:String:JSON",
        ],
    );
    assert!(
        wait_for(5, || capture.snapshot().peak > 0.2),
        "not followed"
    );
    describe(
        "after default sink change",
        &capture.snapshot(),
        other.is_other_app_playing(),
    );
    sleep(Duration::from_millis(8000));

    // The server restarts underneath us.
    let pid = std::env::var(PULSE_PID).unwrap();
    run("kill", &[&pid]);
    sleep(Duration::from_millis(1500));
    assert!(capture.snapshot().is_silent());
    assert!(!other.is_other_app_playing());
    let mut restarted = Command::new("pipewire-pulse")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    sleep(Duration::from_millis(1000));
    play_elsewhere(TONE, 12);
    let heard = wait_for(12, || {
        capture.snapshot().peak > 0.2 && other.is_other_app_playing()
    });
    describe(
        "after server restart",
        &capture.snapshot(),
        other.is_other_app_playing(),
    );

    let begin = Instant::now();
    capture.stop();
    other.stop();
    println!("stop took {:?}", begin.elapsed());
    let _ = restarted.kill();
    let _ = restarted.wait();
    assert!(heard, "did not reconnect");
    assert!(begin.elapsed() < Duration::from_secs(1));
}

#[test]
#[ignore = "needs the PipeWire daemons and mpv"]
fn capture_and_detection_against_a_private_server() {
    if std::env::var_os(INSIDE).is_some() {
        checks();
        return;
    }
    let dir = std::env::temp_dir().join(format!("frame-audio-pulse-{}", std::process::id()));
    for sub in ["rt", "config", "state"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    // A bus without service activation, so nothing else gets started on it.
    let bus_config = dir.join("bus.conf");
    std::fs::write(
        &bus_config,
        format!(
            "<busconfig><type>session</type><listen>unix:path={}</listen>\
             <auth>EXTERNAL</auth><policy context=\"default\"><allow send_destination=\"*\"/>\
             <allow eavesdrop=\"true\"/><allow own=\"*\"/></policy></busconfig>",
            dir.join("rt/bus").display()
        ),
    )
    .unwrap();

    let status = {
        let mut servers = Servers(Vec::new());
        let config = format!("--config-file={}", bus_config.display());
        servers.0.push(server(
            &dir,
            "dbus-daemon",
            &[&config, "--nofork", "--nopidfile"],
        ));
        sleep(Duration::from_millis(300));
        servers.0.push(server(&dir, "pipewire", &[]));
        sleep(Duration::from_millis(700));
        // The `policy` profile loads no device monitors, so no hardware is opened.
        servers
            .0
            .push(server(&dir, "wireplumber", &["-p", "policy"]));
        sleep(Duration::from_millis(500));
        servers.0.push(server(&dir, "pipewire-pulse", &[]));
        let pulse_pid = servers.0.last().unwrap().id().to_string();
        sleep(Duration::from_millis(1000));

        let mut setup = Command::new("pw-cli");
        isolate(&mut setup, &dir);
        let created = setup
            .args([
                "create-node",
                "adapter",
                "{ factory.name=support.null-audio-sink node.name=frame_null \
                 media.class=Audio/Sink object.linger=true audio.position=[FL FR] \
                 priority.session=2000 }",
            ])
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert!(created.success());
        sleep(Duration::from_millis(500));

        let mut inner = Command::new(std::env::current_exe().unwrap());
        isolate(&mut inner, &dir);
        inner
            .args(["--exact", TEST, "--ignored", "--nocapture"])
            .env(INSIDE, "1")
            .env(PULSE_PID, pulse_pid)
            .status()
            .unwrap()
    };
    let _ = std::fs::remove_dir_all(&dir);
    assert!(status.success(), "checks against the private server failed");
}
