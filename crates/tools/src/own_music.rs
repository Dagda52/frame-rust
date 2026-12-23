//! A music file the user added to a wallpaper (#118). It loops in place of the wallpaper's own
//! sound, and follows the worker's pause and mute state.

use std::path::Path;

use frame_audio::{SceneSoundPlayer, SoundLayerSpec, SoundPlaybackMode};

use crate::{parse_str_flag, parse_u64_flag};

/// Larger files are refused: the whole file is held in memory while it plays.
const MAX_MUSIC_BYTES: u64 = 100 * 1024 * 1024;

/// The music given by `--music <file> [--music-volume 0..100]` as a looping sound layer.
pub(crate) fn music_layer(flags: &[String]) -> Option<SoundLayerSpec> {
    let path = Path::new(parse_str_flag(flags, "--music")?);
    let volume = parse_u64_flag(flags, "--music-volume", 100).min(100) as f32 / 100.0;
    let read = std::fs::metadata(path).and_then(|meta| {
        if !meta.is_file() || meta.len() > MAX_MUSIC_BYTES {
            return Err(std::io::Error::other("not a file of at most 100 MB"));
        }
        std::fs::read(path)
    });
    match read {
        Ok(bytes) => {
            println!(
                "Added music: {} ({} KB)",
                path.display(),
                bytes.len() / 1024
            );
            Some(SoundLayerSpec {
                name: "frame-rust:own-music".to_string(),
                tracks: vec![bytes],
                volume,
                mode: SoundPlaybackMode::Loop,
                start_silent: false,
                delay_range: (0.0, 0.0),
            })
        }
        Err(err) => {
            tracing::warn!(path = %path.display(), error = %err, "cannot play the added music");
            None
        }
    }
}

/// Plays [`music_layer`] for workers that have no sound layers of their own.
pub(crate) struct OwnMusic(SceneSoundPlayer);

impl OwnMusic {
    /// `None` without `--music`, or while the worker is muted for good.
    pub(crate) fn start(flags: &[String], muted: bool) -> Option<Self> {
        if muted {
            return None;
        }
        // Volume of the layer is the wallpaper's volume; master stays at full.
        let layer = music_layer(flags)?;
        Some(Self(SceneSoundPlayer::start(vec![layer], 1.0, true)))
    }

    /// Call from the worker loop: silent while every display is paused or audio is muted.
    pub(crate) fn update(&mut self, paused: bool, muted: bool) {
        self.0.set_paused(paused || muted);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flags(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| (*a).to_string()).collect()
    }

    #[test]
    fn the_added_music_is_one_looping_layer_at_the_given_volume() {
        let path =
            std::env::temp_dir().join(format!("frame-rust-music-{}.wav", std::process::id()));
        std::fs::write(&path, b"not decoded here").unwrap();
        let file = path.to_str().unwrap();
        let layer = music_layer(&flags(&["--music", file, "--music-volume", "40"])).unwrap();
        assert_eq!(layer.mode, SoundPlaybackMode::Loop);
        assert!((layer.volume - 0.4).abs() < 1e-6);
        assert!(!layer.start_silent);
        std::fs::remove_file(&path).unwrap();
        // Gone, not given, or not a file: no music, and no error.
        assert!(music_layer(&flags(&["--music", file])).is_none());
        assert!(music_layer(&flags(&["--mute"])).is_none());
        let folder = std::env::temp_dir();
        assert!(music_layer(&flags(&["--music", folder.to_str().unwrap()])).is_none());
    }
}
