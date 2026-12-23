//! Linux stand-in for the static Windows desktop wallpaper and lock screen sync
//! (`IDesktopWallpaper`, WinRT `LockScreen`): the Settings switches are hidden on Linux and every
//! call does nothing.

use std::path::PathBuf;

use frame_scene::AppSettings;

/// Accepts the calls of the Windows `StaticWallpaperSyncer` and does nothing.
#[derive(Default)]
pub struct StaticWallpaperSyncer;

impl StaticWallpaperSyncer {
    /// Creates the stand-in; no thread is started.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// Does nothing: the desktop picture and lock screen keep what the user chose.
    pub fn schedule_apply(
        &self,
        _monitor_key: &str,
        _wallpaper_path: PathBuf,
        _worker_exe: PathBuf,
        _settings: &AppSettings,
        _update_lockscreen: bool,
    ) {
    }

    /// Does nothing: there is no replaced desktop picture to restore.
    pub const fn schedule_restore_desktop(&self) {}

    /// Does nothing: there is no replaced lock screen picture to restore.
    pub const fn schedule_restore_lockscreen(&self) {}
}
