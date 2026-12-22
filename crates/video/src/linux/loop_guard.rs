//! Stops a looping video from using a whole CPU core once its file cannot be read any more.
//!
//! When a file is cut short or overwritten while it plays, every pass of `loop-file=inf` ends at
//! once and mpv seeks back to the start thousands of times a second (`core-idle` and `seeking`
//! stay set). Looping is then turned off, which keeps the last picture, until the file changes or
//! [`RETRY`] has passed.

use std::os::unix::fs::MetadataExt;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use super::ao_watch::{Watch, wait};
use crate::mpv_ffi::{BorrowedHandle, MpvHandle};

const INTERVAL: Duration = Duration::from_secs(1);
/// Looks in a row that must find mpv restarting; a healthy loop seeks for milliseconds.
const STUCK_LOOKS: u32 = 3;
/// Looks in a row a changed file must stay the same, so that a copy in progress is left alone.
const SETTLED_LOOKS: u32 = 3;
/// When an unchanged file is tried again, for a drive that came back.
const RETRY: Duration = Duration::from_secs(300);

/// Size, modification time and inode of a file.
type Stamp = (u64, i64, i64, u64);

fn stamp(path: &str) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.mtime(), meta.mtime_nsec(), meta.ino()))
}

/// A file that could not be repeated.
struct Damaged {
    path: String,
    tried: Option<Stamp>,
    seen: Option<Stamp>,
    settled: u32,
    since: Instant,
    /// Looping is off and the last picture is kept.
    resting: bool,
}

/// Watches a player that loops a local file; `None` (logged) if the thread cannot be spawned.
pub(super) fn spawn(mpv: BorrowedHandle) -> Option<Watch> {
    Watch::spawn("frame-video-loop", move |stop| watch(&mpv, stop, INTERVAL))
}

fn watch(mpv: &MpvHandle, stop: &(Mutex<bool>, Condvar), interval: Duration) {
    let is = |name| mpv.get_property_flag(name).unwrap_or(false);
    let set = |name, value| {
        if let Err(error) = mpv.set_property_string(name, value) {
            tracing::debug!(%error, name, "cannot change how the video repeats");
        }
    };
    let mut damaged: Option<Damaged> = None;
    let mut stuck = 0;
    while wait(stop, interval) {
        if let Some(file) = damaged.as_mut().filter(|file| file.resting) {
            let now = stamp(&file.path);
            file.settled = if now == file.seen {
                file.settled + 1
            } else {
                0
            };
            file.seen = now;
            let changed = now.is_some() && now != file.tried && file.settled >= SETTLED_LOOKS;
            let idle = is("idle-active");
            if changed {
                set("loop-file", "inf");
                if let Err(error) = mpv.command(&["loadfile", &file.path, "replace"]) {
                    tracing::debug!(%error, "cannot reload the changed video");
                }
                (file.tried, file.resting) = (now, false);
            } else if !idle && (file.since.elapsed() >= RETRY || !is("eof-reached")) {
                // Time for another try, or the caller has loaded a file.
                set("loop-file", "inf");
                file.resting = false;
            }
            stuck = 0;
        } else if is("core-idle") && is("seeking") && !is("pause") {
            stuck += 1;
            if stuck < STUCK_LOOKS {
                continue;
            }
            let path = mpv.get_property_string("path").unwrap_or_default();
            if damaged.as_ref().is_none_or(|file| file.path != path) {
                tracing::warn!(
                    path,
                    "the video cannot be read any more; keeping its last picture until it changes"
                );
            }
            // At the end of the file mpv would otherwise also change `pause`, which is the app's.
            set("keep-open-pause", "no");
            set("loop-file", "no");
            let now = stamp(&path);
            damaged = Some(Damaged {
                path,
                tried: now,
                seen: now,
                settled: 0,
                since: Instant::now(),
                resting: true,
            });
        } else {
            stuck = 0;
            if is("idle-active") {
                // The changed file could not be opened either.
                if let Some(file) = &mut damaged {
                    file.resting = true;
                }
            } else if !is("core-idle") && damaged.take().is_some() {
                tracing::info!("the video plays again");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::mpv_ffi::MpvLibrary;

    /// Five seconds of uncompressed video, larger than the demuxer cache.
    fn write_video(path: &Path) {
        let mut data = b"YUV4MPEG2 W320 H240 F30:1 Ip A1:1 C420jpeg\n".to_vec();
        for frame in 0..150u8 {
            data.extend_from_slice(b"FRAME\n");
            data.resize(data.len() + 320 * 240 * 3 / 2, frame);
        }
        std::fs::write(path, data).unwrap();
    }

    fn until(what: &str, check: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(15);
        while !check() {
            assert!(Instant::now() < deadline, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_video_cut_short_while_it_plays_stops_restarting_and_returns_when_repaired() {
        let Ok(lib) = MpvLibrary::load(None) else {
            eprintln!("SKIPPED: libmpv is not installed");
            return;
        };
        let path = std::env::temp_dir().join(format!("frame-loop-{}.y4m", std::process::id()));
        write_video(&path);
        let mpv = lib.create_handle().unwrap();
        for (name, value) in [
            ("vo", "null"),
            ("ao", "null"),
            ("keep-open", "yes"),
            ("idle", "yes"),
            ("cache", "no"),
            ("demuxer-max-bytes", "1MiB"),
            ("demuxer-max-back-bytes", "1MiB"),
            ("loop-file", "inf"),
        ] {
            mpv.set_option_string(name, value).unwrap();
        }
        mpv.initialize().unwrap();
        mpv.command(&["loadfile", path.to_str().unwrap()]).unwrap();
        let is = |name| mpv.get_property_flag(name).unwrap_or(false);
        let looping = || mpv.get_property_string("loop-file").as_deref() == Some("inf");
        let playing = || mpv.get_property_f64("time-pos").is_some_and(|at| at > 0.2);
        until("playing", playing);

        // SAFETY: the watch is dropped (joined) before `mpv` below.
        let view = unsafe { mpv.borrow() };
        let guard = Watch::spawn("test-loop", move |stop| {
            watch(&view, stop, Duration::from_millis(50));
        });
        std::thread::sleep(Duration::from_millis(500));
        assert!(looping(), "a healthy video is left alone");

        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(100)
            .unwrap();
        until("looping is turned off", || !looping() && is("eof-reached"));
        assert!(!is("seeking"));
        assert!(!is("pause"), "the pause state belongs to the app");

        write_video(&path);
        until("the repaired video plays", || {
            looping() && !is("eof-reached") && playing()
        });
        drop(guard);
        drop(mpv);
        std::fs::remove_file(&path).unwrap();
    }
}
