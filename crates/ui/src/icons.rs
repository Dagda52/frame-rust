//! Hides the desktop icons after the chosen idle time and brings them back at the first input
//! (#113). A small guard process shows them again if this one dies while they are hidden.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::Duration;

use frame_desktop_host::icons::{
    desktop_icons_visible, input_idle_time, set_desktop_icons_visible,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// What the next step should be.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    Hide,
    Show,
    /// Explorer restarted and brought the icons back while we are still idle.
    HideAgain,
    Keep,
}

fn next_step(idle_long_enough: bool, hidden_by_us: bool, visible: Option<bool>) -> Step {
    match (idle_long_enough, hidden_by_us, visible) {
        // Only icons that show are ours to hide: with "Show desktop icons" off, leave them be.
        (true, false, Some(true)) => Step::Hide,
        (true, true, Some(true)) => Step::HideAgain,
        (false, true, _) => Step::Show,
        _ => Step::Keep,
    }
}

pub(crate) struct IconAutoHider {
    /// Exists while the icons are hidden by us, so that a later start can undo it.
    marker: PathBuf,
    worker_exe: PathBuf,
    hidden: bool,
    guard: Option<Child>,
}

impl IconAutoHider {
    /// Also shows icons an earlier run left hidden.
    pub(crate) fn new(marker: PathBuf, worker_exe: &Path) -> Self {
        if marker.exists() {
            set_desktop_icons_visible(true);
            let _ = std::fs::remove_file(&marker);
        }
        Self {
            marker,
            worker_exe: worker_exe.to_path_buf(),
            hidden: false,
            guard: None,
        }
    }

    /// Call regularly. `after` is the idle time that hides the icons, `None` when switched off.
    /// Returns whether they are hidden now, so the caller can look again soon.
    pub(crate) fn tick(&mut self, after: Option<Duration>) -> bool {
        if after.is_none() && !self.hidden {
            return false;
        }
        let idle = after.is_some_and(|after| input_idle_time() >= after);
        let visible = if idle { desktop_icons_visible() } else { None };
        match next_step(idle, self.hidden, visible) {
            Step::Hide => self.hide(),
            Step::HideAgain => set_desktop_icons_visible(false),
            Step::Show => self.show(),
            Step::Keep => {}
        }
        self.hidden
    }

    fn hide(&mut self) {
        // Without the way back, do not hide.
        if let Err(err) = std::fs::write(&self.marker, b"") {
            tracing::warn!(
                "desktop icons stay: cannot write {}: {err}",
                self.marker.display()
            );
            return;
        }
        match Command::new(&self.worker_exe)
            .arg("icon-guard")
            .arg("--pid")
            .arg(std::process::id().to_string())
            .arg("--marker")
            .arg(&self.marker)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
        {
            Ok(guard) => self.guard = Some(guard),
            Err(err) => {
                tracing::warn!("desktop icons stay: cannot start the icon guard: {err}");
                let _ = std::fs::remove_file(&self.marker);
                return;
            }
        }
        set_desktop_icons_visible(false);
        self.hidden = true;
    }

    /// Shows the icons if this hid them.
    pub(crate) fn show(&mut self) {
        if !self.hidden {
            return;
        }
        set_desktop_icons_visible(true);
        self.hidden = false;
        let _ = std::fs::remove_file(&self.marker);
        if let Some(mut guard) = self.guard.take() {
            let _ = guard.kill();
            let _ = guard.wait();
        }
    }
}

impl Drop for IconAutoHider {
    fn drop(&mut self) {
        self.show();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_icons_that_show_are_hidden_and_only_ours_are_shown_again() {
        assert_eq!(next_step(true, false, Some(true)), Step::Hide);
        // Switched off in Explorer, or no desktop: not ours.
        assert_eq!(next_step(true, false, Some(false)), Step::Keep);
        assert_eq!(next_step(true, false, None), Step::Keep);
        assert_eq!(next_step(false, false, Some(false)), Step::Keep);
        // Ours: back at the first input, hidden again after an Explorer restart.
        assert_eq!(next_step(false, true, None), Step::Show);
        assert_eq!(next_step(true, true, Some(false)), Step::Keep);
        assert_eq!(next_step(true, true, Some(true)), Step::HideAgain);
    }
}
