//! Built-in low-power Now Playing / Music wallpaper folder & manifest helpers.

use std::fs;
use std::path::{Path, PathBuf};

/// Marker filename stored inside the managed Music wallpaper folder.
pub const MUSIC_MANIFEST_FILE: &str = "music.json";

const MUSIC_PROJECT_JSON: &str = r#"{
  "title": "Now Playing (Music)",
  "type": "music",
  "file": "music.json",
  "description": "Reacts live to Spotify, Apple Music, or any active Windows media session using local SMTC album art and optional audio FFT — zero network, zero WebView overhead.",
  "general": {
    "supportsaudioprocessing": true,
    "supportsmultimedia": true
  }
}
"#;

const MUSIC_MANIFEST_JSON: &str = r#"{
  "schema_version": 1,
  "kind": "now_playing"
}
"#;

/// Returns the managed folder storing the virtual Now Playing / Music wallpaper project
/// (`%LOCALAPPDATA%\frame-rust\music` on Windows, XDG data home on Linux).
#[must_use]
pub fn music_wallpaper_dir() -> PathBuf {
    #[cfg(not(target_os = "linux"))]
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    #[cfg(target_os = "linux")]
    let base = crate::linux_paths::data_home().unwrap_or_else(std::env::temp_dir);
    base.join("frame-rust").join("music")
}

/// Ensures the managed Now Playing / Music wallpaper directory contains valid `project.json`
/// and `music.json` files and returns its directory path.
pub fn ensure_music_wallpaper_dir() -> Result<PathBuf, String> {
    let dir = music_wallpaper_dir();
    fs::create_dir_all(&dir).map_err(|e| {
        format!(
            "failed to create music wallpaper dir `{}`: {e}",
            dir.display()
        )
    })?;
    let proj_path = dir.join("project.json");
    if !proj_path.is_file() {
        fs::write(&proj_path, MUSIC_PROJECT_JSON)
            .map_err(|e| format!("failed to write music project.json: {e}"))?;
    }
    let manifest_path = dir.join(MUSIC_MANIFEST_FILE);
    if !manifest_path.is_file() {
        fs::write(&manifest_path, MUSIC_MANIFEST_JSON)
            .map_err(|e| format!("failed to write {MUSIC_MANIFEST_FILE}: {e}"))?;
    }
    Ok(dir)
}

/// Returns `true` if `path` is a Music wallpaper directory or its `music.json` manifest. The
/// manifest must say `"kind": "now_playing"`, as other wallpapers may ship a `music.json` of
/// their own (a web wallpaper's track list).
#[must_use]
pub fn is_music_wallpaper_dir(path: &Path) -> bool {
    let manifest = if path.is_dir() {
        path.join(MUSIC_MANIFEST_FILE)
    } else if path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case(MUSIC_MANIFEST_FILE))
    {
        path.to_path_buf()
    } else {
        return false;
    };
    // A regular file of a few bytes; anything else is not ours.
    fs::metadata(&manifest).is_ok_and(|m| m.is_file() && m.len() < 4096)
        && fs::read(&manifest)
            .ok()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .is_some_and(|v| v["kind"] == "now_playing")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_music_manifest_and_directory() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("frame_rust_music_test_{unique}"));
        fs::create_dir_all(&dir).unwrap();
        assert!(!is_music_wallpaper_dir(&dir));

        let manifest = dir.join(MUSIC_MANIFEST_FILE);
        fs::write(&manifest, MUSIC_MANIFEST_JSON).unwrap();
        assert!(is_music_wallpaper_dir(&dir));
        assert!(is_music_wallpaper_dir(&manifest));

        fs::write(&manifest, r#"{"tracks":["a.mp3"]}"#).unwrap();
        assert!(!is_music_wallpaper_dir(&dir));
        assert!(!is_music_wallpaper_dir(&manifest));

        let _ = fs::remove_dir_all(&dir);
    }
}
