use std::sync::Arc;

use crate::cover::MediaCover;

/// Transport action dispatched to the active OS media session via SMTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaTransportCommand {
    /// Skip to the previous track.
    Previous,
    /// Toggle play/pause on the active session.
    PlayPause,
    /// Skip to the next track.
    Next,
}

/// Returns `true` when `source_app_id` looks like a desktop web browser (e.g. Brave, Chrome, Edge).
#[must_use]
pub fn is_browser_source_id(source_app_id: &str) -> bool {
    let low = source_app_id.to_ascii_lowercase();
    low.contains("brave")
        || low.contains("chrome")
        || low.contains("msedge")
        || low.contains("firefox")
        || low.contains("opera")
        || low.contains("vivaldi")
        || low.contains("chromium")
        || low.contains("zen.exe")
}

/// Filter controlling which OS media sessions [`SmtcMediaMonitor`](crate::SmtcMediaMonitor) tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MediaSourceFilter {
    /// Track any active OS media session (Spotify, Apple Music, browsers, VLC, etc.).
    #[default]
    All,
    /// Match only Spotify sessions (Win32 `Spotify.exe` or Microsoft Store `SpotifyAB.SpotifyMusic*`).
    Spotify,
    /// Match only Apple Music / iTunes sessions (`AppleInc.AppleMusicWin*`, `iTunes.exe`).
    AppleMusic,
}

impl MediaSourceFilter {
    /// Parses a CLI or config string into a [`MediaSourceFilter`].
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "spotify" => Self::Spotify,
            "apple_music" | "apple-music" | "applemusic" | "apple" | "itunes" => Self::AppleMusic,
            _ => Self::All,
        }
    }

    /// Returns the canonical serialized key (`"all"`, `"spotify"`, `"apple_music"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Spotify => "spotify",
            Self::AppleMusic => "apple_music",
        }
    }

    /// Returns a human-readable display label for a source filter.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "Any App",
            Self::Spotify => "Spotify",
            Self::AppleMusic => "Apple Music",
        }
    }

    /// Returns `true` when `source_app_id` (WinRT `SourceAppUserModelId`) matches this filter
    /// and browser-exclusion preference.
    #[must_use]
    pub fn matches_with_options(self, source_app_id: &str, exclude_browsers: bool) -> bool {
        if exclude_browsers && is_browser_source_id(source_app_id) {
            return false;
        }
        self.matches(source_app_id)
    }

    /// Returns `true` when `source_app_id` (WinRT `SourceAppUserModelId`) matches this filter.
    #[must_use]
    pub fn matches(self, source_app_id: &str) -> bool {
        if self == Self::All {
            return true;
        }
        let low = source_app_id.to_ascii_lowercase();
        match self {
            Self::All => true,
            Self::Spotify => low.contains("spotify"),
            Self::AppleMusic => {
                low.contains("applemusic") || low.contains("apple music") || low.contains("itunes")
            }
        }
    }
}

/// Playback state mapped to Wallpaper Engine's documented media event integers
/// (`PLAYBACK_STOPPED = 0`, `PLAYBACK_PLAYING = 1`, `PLAYBACK_PAUSED = 2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MediaPlaybackState {
    /// No active media session or playback stopped (`0`).
    #[default]
    Stopped = 0,
    /// Media is actively playing (`1`).
    Playing = 1,
    /// Media is paused (`2`).
    Paused = 2,
}

impl MediaPlaybackState {
    /// Returns the integer state value expected by Wallpaper Engine's
    /// `mediaPlaybackChanged(event.state)` and `wallpaperRegisterMediaStatusListener`.
    #[must_use]
    pub const fn as_we_u32(self) -> u32 {
        self as u32
    }
}

/// Snapshot of currently playing media metadata, playback state, timeline, and optional artwork.
#[derive(Debug, Clone, Default)]
pub struct MediaMetadataSnapshot {
    /// Track title (`event.title`).
    pub title: String,
    /// Track artist (`event.artist`).
    pub artist: String,
    /// Subtitle (`event.subTitle`).
    pub sub_title: String,
    /// Album title (`event.albumTitle`).
    pub album_title: String,
    /// Album artist (`event.albumArtist`).
    pub album_artist: String,
    /// OS session source identifier (`SourceAppUserModelId`, e.g. `Spotify.exe`).
    pub source_app_id: String,
    /// Current playback state (`0=Stopped`, `1=Playing`, `2=Paused`).
    pub state: MediaPlaybackState,
    /// Current playback position in seconds (`wallpaperRegisterMediaTimelineListener`).
    pub position_sec: f64,
    /// Total track duration in seconds (`wallpaperRegisterMediaTimelineListener`).
    pub duration_sec: f64,
    /// Optional encoded album art image bytes fetched directly from SMTC (never from the network).
    pub thumbnail_bytes: Option<Arc<[u8]>>,
    /// Monotonic revision incremented only when `thumbnail_bytes` changes.
    pub thumbnail_rev: u64,
    /// The image in `thumbnail_bytes`, with its colors.
    pub cover: Option<Arc<MediaCover>>,
}

impl PartialEq for MediaMetadataSnapshot {
    fn eq(&self, other: &Self) -> bool {
        self.title == other.title
            && self.artist == other.artist
            && self.sub_title == other.sub_title
            && self.album_title == other.album_title
            && self.album_artist == other.album_artist
            && self.source_app_id == other.source_app_id
            && self.state == other.state
            && self.position_sec == other.position_sec
            && self.duration_sec == other.duration_sec
            && self.thumbnail_rev == other.thumbnail_rev
            && self.thumbnail_bytes.as_deref() == other.thumbnail_bytes.as_deref()
    }
}

impl MediaMetadataSnapshot {
    /// Returns `true` if track metadata, source app, playback state, or thumbnail revision differs
    /// (ignoring routine timeline position ticks).
    #[must_use]
    pub fn metadata_or_state_differs(&self, other: &Self) -> bool {
        self.title != other.title
            || self.artist != other.artist
            || self.sub_title != other.sub_title
            || self.album_title != other.album_title
            || self.album_artist != other.album_artist
            || self.source_app_id != other.source_app_id
            || self.state != other.state
            || self.thumbnail_rev != other.thumbnail_rev
    }

    /// Returns `true` if anything about the track itself differs.
    #[must_use]
    pub fn track_differs(&self, other: &Self) -> bool {
        self.title != other.title
            || self.artist != other.artist
            || self.sub_title != other.sub_title
            || self.album_title != other.album_title
            || self.album_artist != other.album_artist
    }

    /// Returns `true` when both snapshots refer to the same track (used to avoid re-reading
    /// unchanged SMTC album art on every poll tick).
    #[must_use]
    pub fn has_same_track_key(&self, other: &Self) -> bool {
        self.title == other.title
            && self.artist == other.artist
            && self.album_title == other.album_title
            && self.source_app_id == other.source_app_id
    }

    /// Returns `true` when the snapshot contains any non-empty track identifier.
    #[must_use]
    pub fn has_track_info(&self) -> bool {
        !self.title.trim().is_empty() || !self.artist.trim().is_empty()
    }

    /// Returns a friendly display label inferred from `source_app_id` (e.g. `"Spotify"`).
    #[must_use]
    pub fn friendly_source_name(&self) -> &'static str {
        let low = self.source_app_id.to_ascii_lowercase();
        if low.is_empty() {
            ""
        } else if low.contains("spotify") {
            "Spotify"
        } else if low.contains("applemusic") || low.contains("apple music") {
            "Apple Music"
        } else if low.contains("itunes") {
            "iTunes"
        } else if low.contains("chrome") {
            "Chrome"
        } else if low.contains("msedge") || low.contains("edge") {
            "Edge"
        } else if low.contains("firefox") {
            "Firefox"
        } else if low.contains("brave") {
            "Brave"
        } else if low.contains("vlc") {
            "VLC"
        } else {
            "Media"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_state_matches_scene_script_protocol() {
        assert_eq!(MediaPlaybackState::Stopped.as_we_u32(), 0);
        assert_eq!(MediaPlaybackState::Playing.as_we_u32(), 1);
        assert_eq!(MediaPlaybackState::Paused.as_we_u32(), 2);
    }

    #[test]
    fn source_filter_parses_and_matches_real_windows_aumids() {
        assert_eq!(
            MediaSourceFilter::parse("spotify"),
            MediaSourceFilter::Spotify
        );
        assert_eq!(
            MediaSourceFilter::parse("apple_music"),
            MediaSourceFilter::AppleMusic
        );
        assert_eq!(
            MediaSourceFilter::parse("apple-music"),
            MediaSourceFilter::AppleMusic
        );
        assert_eq!(MediaSourceFilter::parse("unknown"), MediaSourceFilter::All);

        assert!(MediaSourceFilter::All.matches("chrome.exe"));
        assert!(MediaSourceFilter::Spotify.matches("Spotify.exe"));
        assert!(MediaSourceFilter::Spotify.matches("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"));
        assert!(!MediaSourceFilter::Spotify.matches("AppleInc.AppleMusicWin_nzyj5cx40ttqa!App"));

        assert!(MediaSourceFilter::AppleMusic.matches("AppleInc.AppleMusicWin_nzyj5cx40ttqa!App"));
        assert!(MediaSourceFilter::AppleMusic.matches("iTunes.exe"));
        assert!(!MediaSourceFilter::AppleMusic.matches("Spotify.exe"));
        assert!(!MediaSourceFilter::AppleMusic.matches("msedge.exe"));

        assert!(is_browser_source_id("brave.exe"));
        assert!(is_browser_source_id("Brave"));
        assert!(is_browser_source_id("chrome.exe"));
        assert!(is_browser_source_id("msedge.exe"));
        assert!(!is_browser_source_id("Spotify.exe"));
        assert!(!is_browser_source_id(
            "AppleInc.AppleMusicWin_nzyj5cx40ttqa!App"
        ));
        assert!(!MediaSourceFilter::All.matches_with_options("brave.exe", true));
        assert!(MediaSourceFilter::All.matches_with_options("brave.exe", false));
        assert!(MediaSourceFilter::All.matches_with_options("Spotify.exe", true));
    }

    #[test]
    fn metadata_change_detection_ignores_timeline_but_not_track_state_or_artwork() {
        let before = MediaMetadataSnapshot {
            title: "First track".into(),
            artist: "Artist".into(),
            source_app_id: "Spotify.exe".into(),
            state: MediaPlaybackState::Playing,
            position_sec: 10.0,
            duration_sec: 120.0,
            thumbnail_rev: 1,
            ..Default::default()
        };
        let mut after = before.clone();
        after.position_sec = 42.0;
        after.duration_sec = 121.0;
        assert!(!after.metadata_or_state_differs(&before));
        assert!(after.has_same_track_key(&before));

        after.thumbnail_rev = 2;
        assert!(after.metadata_or_state_differs(&before));
        assert!(after.has_same_track_key(&before));

        after.thumbnail_rev = 1;
        after.title = "Second track".into();
        assert!(after.metadata_or_state_differs(&before));
        assert!(!after.has_same_track_key(&before));

        after.title.clone_from(&before.title);
        after.state = MediaPlaybackState::Paused;
        assert!(after.metadata_or_state_differs(&before));
        assert!(after.has_same_track_key(&before));
    }

    #[test]
    fn friendly_source_name_identifies_common_players() {
        let mut snap = MediaMetadataSnapshot {
            source_app_id: "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify".into(),
            ..Default::default()
        };
        assert_eq!(snap.friendly_source_name(), "Spotify");

        snap.source_app_id = "AppleInc.AppleMusicWin_nzyj5cx40ttqa!App".into();
        assert_eq!(snap.friendly_source_name(), "Apple Music");

        snap.source_app_id = "chrome.exe".into();
        assert_eq!(snap.friendly_source_name(), "Chrome");

        snap.source_app_id.clear();
        assert_eq!(snap.friendly_source_name(), "");
    }
}
