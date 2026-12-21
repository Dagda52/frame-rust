//! The mpv options applied when [`crate::VideoPlayerConfig::stream_mode`] is set, shared by the
//! Windows (`wid`) and Linux (render API) players: silent logging so signed URLs never reach
//! stderr, a bounded network cache, the FFmpeg `protocol_whitelist` for sub-resources and HTTP
//! reconnection.

use crate::error::Result;
use crate::mpv_ffi::MpvHandle;

/// Restricts the protocols the FFmpeg demuxer may open (for example HLS segments).
///
/// mpv splits key/value list options at commas, so the protocol list has to be bracketed.
/// Windows keeps its original unbracketed value, which libmpv rejects, leaving the demuxer
/// default in place; changing that is a separate Windows fix.
#[cfg(not(windows))]
const PROTOCOL_WHITELIST: &str = "protocol_whitelist=[https,tls,tcp,hls,crypto]";
#[cfg(windows)]
const PROTOCOL_WHITELIST: &str = "protocol_whitelist=https,tls,tcp,hls,crypto";

/// Pre-init options of stream mode.
const STREAM_OPTIONS: [(&str, &str); 8] = [
    ("terminal", "no"),
    ("msg-level", "all=no"),
    ("cache", "yes"),
    ("demuxer-max-bytes", "64MiB"),
    ("demuxer-max-back-bytes", "16MiB"),
    ("demuxer-readahead-secs", "25"),
    ("demuxer-lavf-o", PROTOCOL_WHITELIST),
    (
        "stream-lavf-o",
        "reconnect=1,reconnect_streamed=1,reconnect_delay_max=5",
    ),
];

/// Forces FFmpeg's demuxers. Without this, when the whitelist makes FFmpeg refuse a playlist,
/// mpv re-reads it with its own playlist demuxer and opens the refused entries itself. Windows
/// keeps its original option set.
#[cfg(not(windows))]
const FORCED_DEMUXERS: [(&str, &str); 2] = [("demuxer", "lavf"), ("audio-demuxer", "lavf")];
#[cfg(windows)]
const FORCED_DEMUXERS: [(&str, &str); 0] = [];

/// Applies stream mode to `handle`; call before `mpv_initialize`.
///
/// # Errors
///
/// Outside Windows, fails when the protocol whitelist or the forced demuxers cannot be set:
/// playing a remote stream without them is not acceptable. Other rejected options are only logged.
pub(crate) fn apply(handle: &MpvHandle, include_audio: bool) -> Result<()> {
    for (opt, val) in STREAM_OPTIONS {
        if let Err(err) = handle.set_option_string(opt, val) {
            if cfg!(not(windows)) && opt == "demuxer-lavf-o" {
                return Err(err);
            }
            tracing::debug!(option = opt, error = %err, "optional stream mpv option skipped");
        }
    }
    for (opt, val) in FORCED_DEMUXERS {
        handle.set_option_string(opt, val)?;
    }
    if !include_audio {
        let _ = handle.set_option_string("aid", "no");
    }
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::net::TcpListener;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::mpv_ffi::{MPV_END_FILE_REASON_REDIRECT, MpvEventKind, MpvLibrary};

    fn handle(stream_mode: bool, control_whitelist: Option<&str>) -> Option<MpvHandle> {
        let Ok(lib) = MpvLibrary::load(None) else {
            eprintln!("SKIPPED: libmpv is not installed");
            return None;
        };
        let handle = lib.create_handle().unwrap();
        for (opt, val) in [
            ("config", "no"),
            ("ytdl", "no"),
            ("vo", "null"),
            ("ao", "null"),
        ] {
            handle.set_option_string(opt, val).unwrap();
        }
        if stream_mode {
            apply(&handle, false).unwrap();
        }
        if let Some(list) = control_whitelist {
            handle.set_option_string("demuxer-lavf-o", list).unwrap();
        }
        handle.initialize().unwrap();
        Some(handle)
    }

    /// Loads `path` and reports whether it played (`true`) or failed (`false`).
    fn plays(handle: &MpvHandle, path: &Path) -> bool {
        handle
            .command(&["loadfile", &path.to_string_lossy()])
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            for event in handle.drain_events_detailed() {
                match event {
                    MpvEventKind::FileLoaded => return true,
                    // A redirect means mpv is about to open the playlist's entries itself.
                    MpvEventKind::EndFile { reason, .. }
                        if reason != MPV_END_FILE_REASON_REDIRECT =>
                    {
                        return false;
                    }
                    _ => {}
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("frame-video-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn playlist(dir: &Path, segment: &str) -> PathBuf {
        let path = dir.join("list.m3u8");
        std::fs::write(
            &path,
            format!(
                "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:2\n#EXTINF:2,\n{segment}\n\
                 #EXT-X-ENDLIST\n"
            ),
        )
        .unwrap();
        path
    }

    #[test]
    fn whitelist_is_accepted_and_read_back() {
        let Some(handle) = handle(true, None) else {
            return;
        };
        assert_eq!(
            handle.get_property_string("demuxer-lavf-o").as_deref(),
            Some("protocol_whitelist=https,tls,tcp,hls,crypto")
        );
        assert_eq!(
            handle.get_property_string("demuxer").as_deref(),
            Some("lavf")
        );
        assert_eq!(handle.get_property_string("aid").as_deref(), Some("no"));
    }

    #[test]
    fn http_sub_resource_is_refused_in_stream_mode() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let dir = scratch("http");
        let list = playlist(
            &dir,
            &format!("http://{}/seg.ts", listener.local_addr().unwrap()),
        );
        let connected = || {
            let mut any = false;
            while listener.accept().is_ok() {
                any = true;
            }
            any
        };

        let Some(strict) = handle(true, None) else {
            return;
        };
        assert!(!plays(&strict, &list));
        assert!(!connected(), "stream mode opened an http:// sub-resource");

        // Control: with http allowed the same playlist does reach the server.
        let control = handle(false, Some("protocol_whitelist=[file,http,tcp]")).unwrap();
        control
            .command(&["loadfile", &list.to_string_lossy()])
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut reached = false;
        while !reached && Instant::now() < deadline {
            reached = connected();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(reached, "control never connected");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn file_sub_resource_is_refused_in_stream_mode() {
        let dir = scratch("file");
        let segment = dir.join("seg.ts");
        let made = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .args([
                "testsrc=size=64x64:rate=10:duration=2",
                "-c:v",
                "mpeg2video",
            ])
            .arg(&segment)
            .status();
        if !made.is_ok_and(|s| s.success()) {
            eprintln!("SKIPPED: ffmpeg is not available to make a segment");
            return;
        }
        let list = playlist(&dir, &format!("file://{}", segment.display()));
        let Some(control) = handle(false, None) else {
            return;
        };
        assert!(plays(&control, &list), "control could not play the segment");
        let strict = handle(true, None).unwrap();
        assert!(
            !plays(&strict, &list),
            "stream mode opened a file:// segment"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
