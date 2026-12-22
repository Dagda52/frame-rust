//! Pure manifest schema and URL validation for direct-streamed YouTube wallpapers.
//!
//! Never persists expiring signed media URLs (`googlevideo.com`) to disk — only the canonical
//! watch URL, validated 11-char video ID, and playback preferences.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::youtube::{YouTubeQuality, is_valid_video_id, parse_and_validate_youtube_url};

/// Filename of the stream sidecar stored inside a managed YouTube stream folder.
pub const STREAM_MANIFEST_FILE: &str = "stream.json";

/// Current schema version for `stream.json`.
pub const STREAM_MANIFEST_SCHEMA_VERSION: u32 = 1;

/// Stdout line prefix emitted by `frame-tools run-stream` for live network & decode telemetry.
pub const STREAM_TELEMETRY_PREFIX: &str = "frame-net:";

/// Live streaming & network usage telemetry snapshot emitted by a stream worker process.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamTelemetry {
    /// Validated 11-character YouTube video ID.
    pub video_id: String,
    /// Active transport protocol label (`"HLS"` or `"HTTPS"`).
    pub protocol: String,
    /// Current download rate into `libmpv`'s demuxer cache in bytes/sec.
    pub speed_bps: u64,
    /// Peak download rate observed for this stream worker in bytes/sec.
    pub peak_speed_bps: u64,
    /// Estimated total bytes downloaded during this worker's lifetime.
    pub session_bytes: u64,
    /// Buffered media duration ahead of the playhead in seconds.
    pub buffer_secs: f64,
    /// Video stream bitrate in bits/sec (when reported by `libmpv`).
    pub video_bitrate_bps: u64,
    /// Audio stream bitrate in bits/sec (when reported by `libmpv`).
    pub audio_bitrate_bps: u64,
    /// Actual decoded video width in pixels (e.g. `3840`).
    pub width: Option<u32>,
    /// Actual decoded video height in pixels (e.g. `2160`).
    pub height: Option<u32>,
    /// Estimated displayed video frame rate.
    pub fps: Option<f64>,
    /// Short active video codec name (e.g. `"VP9"`, `"H.264"`, `"AV1"`).
    pub codec: Option<String>,
    /// Active hardware decoder name (e.g. `"d3d11va"`, `"no"`).
    pub hwdec: Option<String>,
    /// Dropped video frames since playback started.
    pub dropped_frames: u64,
    /// `true` when playing a livestream.
    pub is_live: bool,
    /// `true` when playback is auto-paused.
    pub paused: bool,
    /// Elapsed seconds since this stream worker started playing.
    pub elapsed_secs: u64,
}

impl StreamTelemetry {
    /// Parses a single stdout line starting with [`STREAM_TELEMETRY_PREFIX`].
    #[must_use]
    pub fn parse_line(line: &str) -> Option<Self> {
        let json = line.trim().strip_prefix(STREAM_TELEMETRY_PREFIX)?;
        serde_json::from_str(json).ok()
    }
}

/// Persisted metadata for a zero-disk direct-stream YouTube wallpaper.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamManifest {
    /// Schema version (`1`).
    pub schema_version: u32,
    /// Provider slug (`"youtube"`).
    pub provider: String,
    /// Case-sensitive 11-character YouTube video ID.
    pub video_id: String,
    /// Canonical `https://www.youtube.com/watch?v=<id>` URL.
    pub source_url: String,
    /// Target maximum quality label (`"720p"`, `"1080p"`, `"1440p"`, or `"4K"`).
    pub quality: String,
    /// Whether to resolve and play an audio track (`false` by default for silent wallpapers).
    #[serde(default)]
    pub include_audio: bool,
    /// Whether this entry was detected as a livestream when added.
    #[serde(default)]
    pub is_live: bool,
    /// Display title.
    pub title: String,
    /// Channel / uploader name.
    #[serde(default)]
    pub channel: String,
}

impl StreamManifest {
    /// Parses and validates a [`StreamManifest`] loaded from disk or an imported folder.
    ///
    /// Re-validates `provider`, `video_id`, `source_url`, and `quality` so crafted archives
    /// cannot smuggle arbitrary hosts, CLI flags, or non-YouTube URLs into `yt-dlp`.
    pub fn validate(&self) -> Result<Self, String> {
        if !self.provider.trim().eq_ignore_ascii_case("youtube") {
            return Err(format!("Unsupported stream provider `{}`", self.provider));
        }
        if !is_valid_video_id(&self.video_id) {
            return Err("Invalid YouTube video ID in stream.json".to_string());
        }
        let parsed = parse_and_validate_youtube_url(&self.source_url)?;
        if parsed.video_id != self.video_id {
            return Err("stream.json video_id does not match source_url".to_string());
        }
        let quality = YouTubeQuality::parse(&self.quality)
            .unwrap_or(YouTubeQuality::P1080)
            .label()
            .to_string();

        Ok(Self {
            schema_version: STREAM_MANIFEST_SCHEMA_VERSION,
            provider: "youtube".to_string(),
            video_id: parsed.video_id,
            source_url: parsed.canonical_url,
            quality,
            include_audio: self.include_audio,
            is_live: self.is_live,
            title: sanitize_manifest_text(&self.title, 180),
            channel: sanitize_manifest_text(&self.channel, 120),
        })
    }

    /// Loads and validates `<dir>/stream.json`.
    pub fn load_from_dir(dir: &Path) -> Result<Self, String> {
        let path = dir.join(STREAM_MANIFEST_FILE);
        let raw = crate::read_text_file(&path, crate::MAX_MANIFEST_BYTES)
            .map_err(|e| format!("Failed to read `{}`: {e}", path.display()))?;
        let parsed: Self = serde_json::from_str(&raw)
            .map_err(|e| format!("Failed to parse `{}`: {e}", path.display()))?;
        parsed.validate()
    }

    /// Atomically writes `<dir>/stream.json` after validating all fields.
    pub fn save_to_dir(&self, dir: &Path) -> Result<(), String> {
        let clean = self.validate()?;
        fs::create_dir_all(dir)
            .map_err(|e| format!("Failed to create `{}`: {e}", dir.display()))?;
        let json = serde_json::to_string_pretty(&clean)
            .map_err(|e| format!("Failed to serialize stream.json: {e}"))?;
        let tmp = dir.join(format!("{STREAM_MANIFEST_FILE}.tmp"));
        fs::write(&tmp, json).map_err(|e| format!("Failed to write stream.json: {e}"))?;
        fs::rename(&tmp, dir.join(STREAM_MANIFEST_FILE))
            .map_err(|e| format!("Failed to finalize stream.json: {e}"))?;
        Ok(())
    }

    /// Returns the parsed [`YouTubeQuality`] tier (defaults to `1080p`).
    #[must_use]
    pub fn parsed_quality(&self) -> YouTubeQuality {
        YouTubeQuality::parse(&self.quality).unwrap_or(YouTubeQuality::P1080)
    }
}

/// Returns `true` if `dir` contains a `stream.json` sidecar file.
#[must_use]
pub fn is_stream_wallpaper_dir(dir: &Path) -> bool {
    dir.is_dir() && dir.join(STREAM_MANIFEST_FILE).is_file()
}

/// Strictly validates a resolved YouTube media stream URL returned by `yt-dlp` before handing
/// it to `libmpv`.
///
/// Permits only `https://` URLs (default port or `:443`) on exact label-bounded
/// `*.googlevideo.com` hosts, blocking `file://`, `http://`, `concat:`, userinfo, and
/// arbitrary internal/external hosts. Error messages intentionally omit the URL/query string
/// so signed session tokens and user IPs are never leaked to logs.
pub fn validate_stream_media_url(url: &str) -> Result<(), String> {
    if url.is_empty() || url.len() > 8192 {
        return Err("Resolved stream URL length is out of bounds.".to_string());
    }
    if !url.is_ascii()
        || url
            .bytes()
            .any(|b| b <= 0x20 || b == 0x7F || b == b'\\' || b == b';')
    {
        return Err("Resolved stream URL contains invalid characters.".to_string());
    }
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| "Resolved stream URL must use HTTPS.".to_string())?;
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..auth_end];
    if authority.is_empty() || authority.contains('@') {
        return Err("Resolved stream URL has an invalid host.".to_string());
    }
    let host = match authority.split_once(':') {
        Some((h, "443")) => h,
        Some(_) => return Err("Resolved stream URL uses a non-443 port.".to_string()),
        None => authority,
    };
    let host_low = host.to_ascii_lowercase();
    let is_googlevideo = host_low == "googlevideo.com" || host_low.ends_with(".googlevideo.com");
    if !is_googlevideo
        || host_low.contains("..")
        || host_low.starts_with('.')
        || host_low.ends_with('.')
    {
        return Err("Resolved stream URL host is not an allowed YouTube CDN host.".to_string());
    }
    Ok(())
}

/// Builds a typed `yt-dlp -f` selector for direct streaming.
///
/// Prefers `m3u8_native` HLS streams by default because YouTube's direct `https` DASH URLs
/// from the `TVHTML5` client frequently return HTTP 403 Forbidden (`mpv` error `-13`) without
/// a PO token, while `manifest.googlevideo.com` HLS playlists serve full 1080p/1440p/4K streams.
/// Never puts `vcodec^=avc1` or pre-muxed `b[ext=mp4]` ahead of higher-resolution VP9 streams
/// (YouTube caps H.264 at 1080p and pre-muxed MP4 at 360p/720p).
///
/// Set `prefer_hls = false` for the runtime HTTPS fallback when a video's HLS stream fails.
#[must_use]
pub fn youtube_stream_format_selector_with_protocol(
    quality: YouTubeQuality,
    include_audio: bool,
    is_live: bool,
    prefer_hls: bool,
) -> String {
    let h = quality.max_height();
    if !include_audio {
        return if prefer_hls {
            format!(
                "bv*[height<={h}][protocol^=m3u8][vcodec!^=av01]/bv*[height<={h}][protocol^=m3u8]/bv*[height<={h}][vcodec!^=av01]/bv*[height<={h}]/b[height<={h}]"
            )
        } else {
            format!(
                "bv*[height<={h}][protocol=https][vcodec!^=av01]/bv*[height<={h}][protocol=https]/bv*[height<={h}][vcodec!^=av01]/bv*[height<={h}]/b[height<={h}]"
            )
        };
    }
    if is_live {
        return if prefer_hls {
            format!(
                "b[height<={h}][protocol^=m3u8]/b[height<={h}]/bv*[height<={h}][protocol^=m3u8]+ba[protocol^=m3u8]/bv*[height<={h}]+ba/b"
            )
        } else {
            format!("b[height<={h}]/bv*[height<={h}]+ba/b")
        };
    }
    if prefer_hls {
        format!(
            "bv*[height<={h}][protocol^=m3u8][vcodec!^=av01]+ba[protocol^=m3u8]/bv*[height<={h}][protocol^=m3u8]+ba[protocol^=m3u8]/bv*[height<={h}][protocol^=m3u8]+ba/bv*[height<={h}][vcodec!^=av01]+ba/bv*[height<={h}]+ba/b[height<={h}]"
        )
    } else {
        format!(
            "bv*[height<={h}][protocol=https][vcodec!^=av01]+ba[protocol=https]/bv*[height<={h}][protocol=https]+ba/bv*[height<={h}][vcodec!^=av01]+ba/bv*[height<={h}]+ba/b[height<={h}]"
        )
    }
}

/// Builds the default HLS-first typed `yt-dlp -f` selector for direct streaming.
#[must_use]
pub fn youtube_stream_format_selector(
    quality: YouTubeQuality,
    include_audio: bool,
    is_live: bool,
) -> String {
    youtube_stream_format_selector_with_protocol(quality, include_audio, is_live, true)
}

fn sanitize_manifest_text(raw: &str, max_chars: usize) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let mut out: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_and_round_trips_stream_manifest() {
        let dir = std::env::temp_dir().join("frame_rust_stream_manifest_test");
        let _ = fs::remove_dir_all(&dir);
        let m = StreamManifest {
            schema_version: 1,
            provider: "youtube".to_string(),
            video_id: "jfKfPfyJRdk".to_string(),
            source_url: "https://youtu.be/jfKfPfyJRdk?si=xyz".to_string(),
            quality: "1080p".to_string(),
            include_audio: true,
            is_live: true,
            title: "lofi hip hop radio\n24/7".to_string(),
            channel: "Lofi Girl".to_string(),
        };
        m.save_to_dir(&dir).expect("save manifest");
        assert!(is_stream_wallpaper_dir(&dir));
        let loaded = StreamManifest::load_from_dir(&dir).expect("load manifest");
        assert_eq!(
            loaded.source_url,
            "https://www.youtube.com/watch?v=jfKfPfyJRdk"
        );
        assert_eq!(loaded.title, "lofi hip hop radio 24/7");
        assert!(loaded.include_audio);
        assert!(loaded.is_live);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_mismatched_or_crafted_stream_manifest() {
        let bad = StreamManifest {
            schema_version: 1,
            provider: "youtube".to_string(),
            video_id: "dQw4w9WgXcQ".to_string(),
            source_url: "https://www.youtube.com/watch?v=jfKfPfyJRdk".to_string(),
            quality: "1080p".to_string(),
            include_audio: false,
            is_live: false,
            title: "Bad".to_string(),
            channel: String::new(),
        };
        assert!(bad.validate().is_err());

        let mut bad_provider = bad.clone();
        bad_provider.provider = "file".to_string();
        assert!(bad_provider.validate().is_err());
    }

    #[test]
    fn validates_googlevideo_stream_urls_strictly() {
        assert!(
            validate_stream_media_url(
                "https://rr2---sn-4g5ednsl.googlevideo.com/videoplayback?expire=1700000000&sig=abc"
            )
            .is_ok()
        );
        assert!(
            validate_stream_media_url(
                "https://manifest.googlevideo.com:443/api/manifest/hls_variant/foo.m3u8"
            )
            .is_ok()
        );

        for bad in [
            "http://rr1.googlevideo.com/videoplayback",
            "file:///C:/Windows/win.ini",
            "https://evilgooglevideo.com/videoplayback",
            "https://googlevideo.com.evil.com/videoplayback",
            "https://user@manifest.googlevideo.com/foo",
            "https://manifest.googlevideo.com:8443/foo",
            "https://127.0.0.1/videoplayback",
            "https://rr1.googlevideo.com/a;b",
            "https://rr1.googlevideo.com/a\r\nb",
        ] {
            assert!(
                validate_stream_media_url(bad).is_err(),
                "expected rejection for `{bad}`"
            );
        }
    }

    #[test]
    fn stream_selectors_match_mode() {
        let silent = youtube_stream_format_selector(YouTubeQuality::P1080, false, false);
        assert!(silent.starts_with("bv*[height<=1080][protocol^=m3u8]"));
        assert!(!silent.contains("[vcodec^=avc1]"));
        assert!(!silent.contains("+ba"));

        let silent_https = youtube_stream_format_selector_with_protocol(
            YouTubeQuality::P2160,
            false,
            false,
            false,
        );
        assert!(silent_https.starts_with("bv*[height<=2160][protocol=https]"));

        let live = youtube_stream_format_selector(YouTubeQuality::P1080, true, true);
        assert!(live.starts_with("b[height<=1080][protocol^=m3u8]"));

        let vod_audio = youtube_stream_format_selector(YouTubeQuality::P2160, true, false);
        assert!(vod_audio.starts_with("bv*[height<=2160][protocol^=m3u8]"));
        assert!(!vod_audio.starts_with("b[height<=2160]"));
        assert!(vod_audio.contains("+ba[protocol^=m3u8]"));
    }

    #[test]
    fn round_trips_stream_telemetry_line() {
        let sample = StreamTelemetry {
            video_id: "GKPMwFfWhIU".to_string(),
            protocol: "HLS".to_string(),
            speed_bps: 1_500_000,
            peak_speed_bps: 4_200_000,
            session_bytes: 24_000_000,
            buffer_secs: 14.5,
            video_bitrate_bps: 10_600_000,
            audio_bitrate_bps: 0,
            width: Some(3840),
            height: Some(2160),
            fps: Some(60.0),
            codec: Some("VP9".to_string()),
            hwdec: Some("d3d11va".to_string()),
            dropped_frames: 0,
            is_live: false,
            paused: false,
            elapsed_secs: 18,
        };
        let line = format!(
            "{STREAM_TELEMETRY_PREFIX}{}",
            serde_json::to_string(&sample).expect("serialize")
        );
        let parsed = StreamTelemetry::parse_line(&line).expect("parse");
        assert_eq!(parsed.width, Some(3840));
        assert_eq!(parsed.height, Some(2160));
        assert_eq!(parsed.protocol, "HLS");
        assert!(StreamTelemetry::parse_line("unrelated stdout line").is_none());
    }
}
