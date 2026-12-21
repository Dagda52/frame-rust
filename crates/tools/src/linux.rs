//! Linux pieces of the worker CLI: Wayland monitor diagnostics (`probe-desktop`), the libmpv/EGL
//! `bench-video` runner, the first-frame gate behind `--ready-event` for `run-video`, and the
//! process-group replacement of the Windows `KillOnCloseJob` used to stop `yt-dlp`.

use std::cell::Cell;
use std::collections::HashMap;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use frame_desktop_host::{
    DesktopHost, DesktopHostConfig, DesktopHostError, PausePolicy, enumerate_monitors,
};
use frame_video::{
    MPV_END_FILE_REASON_ERROR, MpvEventKind, MpvLibrary, MpvRenderBackend, VideoPlayer,
    VideoPlayerConfig,
};
use rustix::process::{Pid, Signal, kill_process_group, set_parent_process_death_signal};

use crate::{parse_str_flag, parse_u64_flag, resolve_video_input};

/// Error text of `run-app` and of Application wallpapers started through `run-wallpaper`.
pub(crate) const APP_UNSUPPORTED: &str = "Application wallpapers are not supported on Linux: \
     Wayland does not let one program embed another program's window.";

/// Formats a desktop host error, naming the available connectors when `--monitor` is unknown.
pub(crate) fn host_error(err: &DesktopHostError, target: Option<&str>) -> String {
    if matches!(err, DesktopHostError::NoMonitorsFound)
        && let Some(name) = target
        && let Ok(monitors) = enumerate_monitors()
        && monitors.iter().all(|m| m.device_name != name)
    {
        let names: Vec<&str> = monitors.iter().map(|m| m.device_name.as_str()).collect();
        return unknown_monitor_message(name, &names);
    }
    err.to_string()
}

fn unknown_monitor_message(name: &str, available: &[&str]) -> String {
    let list = if available.is_empty() {
        "none".to_string()
    } else {
        available.join(", ")
    };
    format!("unknown monitor `{name}` (connected monitors: {list})")
}

/// `frame-tools probe-desktop`: lists Wayland outputs and the shell backend a worker would use.
///
/// Creating the host checks the GNOME Shell extension; its windows are never painted, so nothing
/// appears on screen.
pub(crate) fn cmd_probe_desktop() -> Result<(), String> {
    for var in ["XDG_CURRENT_DESKTOP", "XDG_SESSION_TYPE", "WAYLAND_DISPLAY"] {
        let value = std::env::var(var).unwrap_or_else(|_| "<unset>".to_string());
        println!("{var}: {value}");
    }
    let monitors = enumerate_monitors().map_err(|e| e.to_string())?;
    println!("Active monitors ({}):", monitors.len());
    for m in &monitors {
        println!(
            "  {} [primary={}] bounds=({}, {})..({}, {}) [{}x{}] scale={:.0}%",
            m.device_name,
            m.is_primary,
            m.bounds.left,
            m.bounds.top,
            m.bounds.right,
            m.bounds.bottom,
            m.bounds.width(),
            m.bounds.height(),
            m.scale_factor() * 100.0
        );
    }
    let host = DesktopHost::new(DesktopHostConfig {
        pause_policy: PausePolicy::disabled(),
        enable_raw_mouse_input: false,
        ..DesktopHostConfig::default()
    })
    .map_err(|e| format!("no usable wallpaper backend: {e}"))?;
    println!("Backend: {:?}", host.embed_target().mode);
    println!("{}", host.embed_target().snapshot);
    println!(
        "Wallpaper windows that would be created: {}",
        host.windows().len()
    );
    Ok(())
}

/// `frame-tools bench-video <path> [--seconds N] [--monitor NAME]`: plays the file on a real
/// wallpaper window with hardware and with software decoding and prints libmpv statistics.
pub(crate) fn cmd_bench_video(args: &[String]) -> Result<(), String> {
    let input = args
        .first()
        .filter(|a| !a.starts_with("--"))
        .ok_or_else(|| "missing <video-or-project-dir> argument for `bench-video`".to_string())?;
    let flag_args = &args[1..];
    let (media_path, _) = resolve_video_input(input)?;
    if !media_path.exists() {
        return Err(format!(
            "video media file not found: `{}`",
            media_path.display()
        ));
    }
    let seconds = parse_u64_flag(flag_args, "--seconds", 3);
    let target = parse_str_flag(flag_args, "--monitor");
    let lib = MpvLibrary::load(parse_str_flag(flag_args, "--mpv-dll").map(Path::new))
        .map_err(|e| e.to_string())?;
    println!(
        "libmpv {}.{} from `{}`, media: `{}`, {seconds}s per case",
        lib.api_version().0,
        lib.api_version().1,
        lib.loaded_path().display(),
        media_path.display()
    );
    for (label, backend) in [
        (
            "A: libmpv/EGL, hwdec=auto-safe",
            MpvRenderBackend::default(),
        ),
        (
            "B: libmpv/EGL, hwdec=no",
            MpvRenderBackend::SoftwareFallback,
        ),
    ] {
        println!("[{label}]");
        let mut host = DesktopHost::new(DesktopHostConfig {
            pause_policy: PausePolicy::disabled(),
            enable_raw_mouse_input: false,
            target_monitor: target.map(str::to_string),
            ..DesktopHostConfig::default()
        })
        .map_err(|e| host_error(&e, target))?;
        let win = host
            .windows()
            .first()
            .ok_or_else(|| "no monitor window".to_string())?;
        let player = VideoPlayer::attach_to_window(
            &lib,
            win,
            win.monitor().bounds.width(),
            win.monitor().bounds.height(),
            VideoPlayerConfig {
                backend,
                muted: true,
                ..VideoPlayerConfig::default()
            },
        )
        .map_err(|e| e.to_string())?;
        player.load_file(&media_path).map_err(|e| e.to_string())?;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(seconds) {
            let _ = player.drain_events();
            let events = host.poll_events(false).map_err(|e| e.to_string())?;
            if events.quit_requested {
                break;
            }
            host.wait_for_events(100);
        }
        let st = player.query_stats();
        println!(
            "  vo={:?} hwdec={:?} size={:?}x{:?} fps={:?} dropped={:?}",
            st.active_vo,
            st.active_hwdec,
            st.video_width,
            st.video_height,
            st.estimated_fps,
            st.dropped_frames
        );
        drop(player);
        drop(host);
    }
    Ok(())
}

/// How long after the decoder reported a frame size the render thread gets to present it.
const PRESENT_SETTLE: Duration = Duration::from_millis(100);
/// The ready event is sent after this long even without a frame, so a slow source cannot keep the
/// previous wallpaper worker alive until the UI's own deadline.
const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(8);

/// Holds back `--ready-event` of `run-video` until the first frame is on screen.
pub(crate) struct FirstFrameGate {
    event: Option<String>,
    started: Instant,
    decoded_at: Option<Instant>,
    done: bool,
}

impl FirstFrameGate {
    /// Creates a gate that signals `event` (if any) once every player shows a frame.
    pub(crate) fn new(event: Option<String>) -> Self {
        Self {
            event,
            started: Instant::now(),
            decoded_at: None,
            done: false,
        }
    }

    /// Returns `true` while the first frame is still outstanding.
    #[must_use]
    pub(crate) const fn pending(&self) -> bool {
        !self.done
    }

    /// Checks the players and signals the event when the first frame is up.
    ///
    /// # Errors
    ///
    /// Fails when libmpv could not play the media, so the worker exits and the UI keeps the
    /// previous wallpaper.
    pub(crate) fn poll(&mut self, players: &HashMap<String, VideoPlayer>) -> Result<(), String> {
        if self.done {
            return Ok(());
        }
        for player in players.values() {
            for event in player.drain_events_detailed() {
                if let MpvEventKind::EndFile { reason, error } = event
                    && reason == MPV_END_FILE_REASON_ERROR
                {
                    return Err(format!("libmpv could not play the media (code {error})"));
                }
            }
        }
        let decoded = !players.is_empty()
            && players
                .values()
                .all(|p| p.query_stats().video_width.is_some());
        if decoded {
            self.decoded_at.get_or_insert_with(Instant::now);
        }
        let presented = self
            .decoded_at
            .is_some_and(|at| at.elapsed() >= PRESENT_SETTLE);
        if !presented && self.started.elapsed() < FIRST_FRAME_TIMEOUT {
            return Ok(());
        }
        if !presented {
            eprintln!("Warning: no video frame yet; signaling ready anyway");
        }
        self.done = true;
        if let Some(event) = self.event.take() {
            frame_desktop_host::signal_named_event(&event);
        }
        Ok(())
    }
}

/// Puts `cmd` in its own process group and has the kernel kill it if this worker dies.
pub(crate) fn isolate_process_group(cmd: &mut Command) {
    cmd.process_group(0);
    // SAFETY: the closure runs between `fork` and `exec` and only makes the async-signal-safe
    // `prctl(PR_SET_PDEATHSIG)` system call.
    unsafe {
        cmd.pre_exec(|| set_parent_process_death_signal(Some(Signal::KILL)).map_err(Into::into));
    }
}

/// Linux counterpart of the Windows Job Object: dropping it kills the child's process group.
///
/// The child must have been spawned after [`isolate_process_group`].
#[derive(Debug, Default)]
pub(crate) struct KillOnCloseJob {
    group: Cell<Option<Pid>>,
}

impl KillOnCloseJob {
    /// Creates an empty job.
    pub(crate) fn create() -> io::Result<Self> {
        Ok(Self::default())
    }

    /// Adopts the process group led by `child`.
    pub(crate) fn assign_child(&self, child: &Child) -> io::Result<()> {
        self.group.set(Some(Pid::from_child(child)));
        Ok(())
    }
}

impl Drop for KillOnCloseJob {
    fn drop(&mut self) {
        if let Some(group) = self.group.take() {
            // `ESRCH` only means every member already exited.
            let _ = kill_process_group(group, Signal::KILL);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;

    use super::*;

    #[test]
    fn unknown_monitor_names_the_connected_ones() {
        assert_eq!(
            unknown_monitor_message("DP-9", &["eDP-1", "HDMI-A-1"]),
            "unknown monitor `DP-9` (connected monitors: eDP-1, HDMI-A-1)"
        );
        assert!(unknown_monitor_message("DP-9", &[]).ends_with("none)"));
    }

    #[test]
    fn dropping_the_job_kills_grandchildren() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 30 & echo started; wait"])
            .stdout(Stdio::piped());
        isolate_process_group(&mut cmd);
        let mut child = cmd.spawn().unwrap();
        let job = KillOnCloseJob::create().unwrap();
        job.assign_child(&child).unwrap();
        let mut out = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        out.read_line(&mut line).unwrap();
        drop(job);
        // The pipe only reaches end of file once the grandchild `sleep` is gone too.
        let started = Instant::now();
        line.clear();
        assert_eq!(out.read_line(&mut line).unwrap(), 0);
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(!child.wait().unwrap().success());
    }
}
