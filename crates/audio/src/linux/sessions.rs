//! Detects whether another application is audibly playing, by listing PulseAudio sink inputs and
//! metering each candidate with a peak-detect record stream (the mechanism volume meters use).
//!
//! A stream counts when it is not corked, not muted, not an event sound, not from frame-rust and
//! its peak exceeds the Windows threshold (`0.002`, about -54 dB) within a 750 ms window. A
//! stream that cannot be metered counts as playing.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::Signal;
use super::pulse::{self, Connection, RecordSpec, RecordStream, SinkInput};

/// Evaluation window, the same as the Windows poll period.
const WINDOW: Duration = Duration::from_millis(750);
const AUDIBLE_PEAK: f32 = 0.002;
const MAX_BACKOFF: Duration = Duration::from_secs(10);
/// Peak values delivered per second by each meter stream.
const PEAK_RATE: u32 = 25;
/// Executable names belonging to frame-rust (the kernel truncates them to 15 bytes).
const OWN_NAMES: [&str; 3] = ["frame-rust", "frame-tools", "frame-ui"];

/// Lightweight background monitor that detects whether any other application is actively
/// outputting sound (for "Mute wallpaper when another app plays audio").
pub struct OtherAudioMonitor {
    signal: Arc<Signal>,
    other_playing: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl OtherAudioMonitor {
    /// Starts monitoring on a background thread. Never fails: without `libpulse` or a sound
    /// server nothing is ever reported as playing.
    #[must_use]
    pub fn start() -> Self {
        let signal = Signal::new();
        let other_playing = Arc::new(AtomicBool::new(false));
        let signal_bg = Arc::clone(&signal);
        let playing_bg = Arc::clone(&other_playing);
        let thread = thread::Builder::new()
            .name("frame-audio-session-watch".to_string())
            .spawn(move || monitor_thread(&signal_bg, &playing_bg))
            .ok();
        Self {
            signal,
            other_playing,
            thread,
        }
    }

    /// Returns `true` if another process is currently outputting audible audio.
    #[must_use]
    pub fn is_other_app_playing(&self) -> bool {
        self.other_playing.load(Ordering::Acquire)
    }

    /// Stops the background thread and waits for it.
    pub fn stop(&mut self) {
        self.signal.request_stop();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for OtherAudioMonitor {
    fn drop(&mut self) {
        self.stop();
    }
}

fn monitor_thread(signal: &Signal, playing: &AtomicBool) {
    if !pulse::available() {
        return;
    }
    let mut backoff = Duration::from_secs(1);
    let mut warned = false;
    while !signal.stopped() {
        let started = Instant::now();
        if let Err(error) = session(signal, playing) {
            playing.store(false, Ordering::Release);
            if started.elapsed() > MAX_BACKOFF {
                backoff = Duration::from_secs(1);
                warned = false;
            }
            if warned {
                tracing::debug!(%error, "other-app audio detection unavailable; retrying");
            } else {
                tracing::warn!(%error, "other-app audio detection unavailable");
                warned = true;
            }
            signal.wait(backoff);
            backoff = (backoff * 2).min(MAX_BACKOFF);
        }
    }
}

/// One metered playback stream.
struct Meter<'a> {
    /// `None` when the stream could not be opened.
    stream: Option<RecordStream<'a>>,
    sink: u32,
    peak: f32,
}

fn session(signal: &Signal, playing: &AtomicBool) -> Result<(), String> {
    let conn = Connection::open(signal)?;
    let own_pid = std::process::id();
    let mut meters: HashMap<u32, Meter<'_>> = HashMap::new();
    let mut samples = Vec::new();

    while !signal.stopped() {
        let inputs: Vec<SinkInput> = conn
            .sink_inputs(signal)?
            .into_iter()
            .filter(|input| is_candidate(input, |pid| is_own_process(pid, own_pid, process_stat)))
            .collect();
        meters.retain(|index, meter| {
            inputs
                .iter()
                .any(|i| i.index == *index && i.sink == meter.sink)
        });
        for input in &inputs {
            if meters.contains_key(&input.index) {
                continue;
            }
            let stream = conn
                .monitor_of_index(input.sink, signal)?
                .and_then(|monitor| {
                    conn.record(
                        c"frame-rust peak detect",
                        &monitor,
                        RecordSpec {
                            rate: PEAK_RATE,
                            channels: 1,
                            fragment_bytes: 4,
                            sink_input: Some(input.index),
                            flags: pulse::STREAM_PEAK_DETECT
                                | pulse::STREAM_ADJUST_LATENCY
                                | pulse::STREAM_DONT_MOVE
                                | pulse::STREAM_DONT_INHIBIT_AUTO_SUSPEND,
                        },
                    )
                    .ok()
                });
            meters.insert(
                input.index,
                Meter {
                    stream,
                    sink: input.sink,
                    peak: 0.0,
                },
            );
        }

        let window_start = Instant::now();
        while window_start.elapsed() < WINDOW && !signal.stopped() {
            conn.iterate()?;
            for meter in meters.values_mut() {
                let Some(stream) = &meter.stream else {
                    continue;
                };
                samples.clear();
                if stream.read(&mut samples).is_err() {
                    meter.stream = None;
                    continue;
                }
                meter.peak = samples.iter().fold(meter.peak, |p, s| p.max(s.abs()));
                if meter.peak > AUDIBLE_PEAK {
                    // Report a new sound without waiting for the window to end.
                    playing.store(true, Ordering::Release);
                }
            }
            signal.wait(Duration::from_millis(40));
        }

        let audible = meters
            .values()
            .any(|m| m.stream.is_none() || m.peak > AUDIBLE_PEAK);
        playing.store(audible, Ordering::Release);
        meters.values_mut().for_each(|m| m.peak = 0.0);
        // Retry failed meters on the next pass.
        meters.retain(|_, m| m.stream.is_some());
    }
    Ok(())
}

/// Returns `true` when this stream could be another application's audible playback.
fn is_candidate(input: &SinkInput, is_own: impl Fn(u32) -> bool) -> bool {
    !input.corked
        && !input.muted
        && !input.zero_volume
        && input.role != "event"
        && ![input.pid, input.peer_pid]
            .into_iter()
            .flatten()
            .any(is_own)
}

/// Walks `pid` and its ancestors looking for this process or any frame-rust executable (which
/// covers WebKit helper processes). `stat` maps a pid to its name and parent pid.
fn is_own_process(pid: u32, own_pid: u32, stat: impl Fn(u32) -> Option<(String, u32)>) -> bool {
    let mut current = pid;
    for _ in 0..32 {
        if current == own_pid {
            return true;
        }
        if current <= 1 {
            return false;
        }
        let Some((name, parent)) = stat(current) else {
            return false;
        };
        if OWN_NAMES.iter().any(|own| name.starts_with(own)) {
            return true;
        }
        current = parent;
    }
    false
}

fn process_stat(pid: u32) -> Option<(String, u32)> {
    parse_stat(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

/// Parses `/proc/<pid>/stat` into `(comm, ppid)`; `comm` may itself contain spaces and `)`.
fn parse_stat(stat: &str) -> Option<(String, u32)> {
    let open = stat.find('(')?;
    let close = stat.rfind(')')?;
    let name = stat.get(open + 1..close)?.to_string();
    let parent = stat
        .get(close + 1..)?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()?;
    Some((name, parent))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> SinkInput {
        SinkInput {
            index: 1,
            pid: Some(500),
            ..SinkInput::default()
        }
    }

    #[test]
    fn corked_muted_silent_event_and_own_streams_do_not_count() {
        let other = |_| false;
        assert!(is_candidate(&input(), other));
        for skipped in [
            SinkInput {
                corked: true,
                ..input()
            },
            SinkInput {
                muted: true,
                ..input()
            },
            SinkInput {
                zero_volume: true,
                ..input()
            },
            SinkInput {
                role: "event".into(),
                ..input()
            },
        ] {
            assert!(!is_candidate(&skipped, other), "{skipped:?}");
        }
        assert!(!is_candidate(&input(), |pid| pid == 500));
        let sandboxed = SinkInput {
            pid: Some(2),
            peer_pid: Some(77),
            ..input()
        };
        assert!(!is_candidate(&sandboxed, |pid| pid == 77));
    }

    #[test]
    fn ancestry_finds_own_process_and_frame_rust_parents() {
        let table = |pid: u32| match pid {
            30 => Some(("WebKitWebProces".to_string(), 20)),
            20 => Some(("frame-tools".to_string(), 10)),
            10 => Some(("bash".to_string(), 1)),
            40 => Some(("mpv".to_string(), 10)),
            _ => None,
        };
        assert!(is_own_process(30, 999, table));
        assert!(is_own_process(20, 999, table));
        assert!(!is_own_process(40, 999, table));
        assert!(is_own_process(40, 10, table), "child of this process");
        assert!(!is_own_process(12345, 999, table));
    }

    #[test]
    fn stat_parsing_handles_parentheses_in_names() {
        assert_eq!(
            parse_stat("42 (a) b (c) S 7 42 42"),
            Some(("a) b (c".to_string(), 7))
        );
        assert_eq!(parse_stat("garbage"), None);
    }
}
