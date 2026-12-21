//! Desktop GUI application (`frame-ui`) built on a native Win32 window + on-demand
//! WebView2 (`wry`), Wallpaper Engine–inspired library browser, dynamic `project.json`
//! property inspector, multi-monitor display map, system tray integration, and an
//! isolated background wallpaper worker supervisor.

#[cfg(windows)]
pub mod app;
pub mod archive;
#[cfg(windows)]
pub mod autostart;
pub mod catalog;
#[cfg(windows)]
pub mod hotkeys;
pub mod i18n;
#[cfg(windows)]
pub mod instance;
#[cfg(windows)]
pub mod ipc;
#[cfg(target_os = "linux")]
mod linux;
pub mod protocol;
pub mod sources;
#[cfg(windows)]
pub mod supervisor;
pub mod updater;
#[cfg(windows)]
pub mod window;
pub mod workshop;
pub mod youtube;

/// Returns the per-user diagnostics log directory (`%LOCALAPPDATA%\frame-rust\logs`).
#[must_use]
pub fn logs_dir() -> std::path::PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("frame-rust").join("logs")
}

#[cfg(windows)]
pub use app::{UiApp, UiAppConfig};
#[cfg(windows)]
pub use supervisor::{SupervisorStatus, WallpaperSupervisor};

/// Returns the crate identifier for smoke testing the workspace layout.
#[must_use]
pub const fn crate_name() -> &'static str {
    "frame-ui"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholder_smoke_test() {
        assert_eq!(crate_name(), "frame-ui");
    }
}
