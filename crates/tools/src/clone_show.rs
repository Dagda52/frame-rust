//! Clone mode with one decoder: a single composing player whose picture is shown on every
//! display (#85).

use std::sync::Arc;

use frame_desktop_host::DesktopHost;
use frame_render::shared_present::{PresentWindow, SharedPresenter};
use frame_video::{MpvLibrary, VideoPlayer, VideoPlayerConfig};

/// Keeps the windows showing the player's current swapchain.
pub(crate) struct CloneShow {
    size: (u32, u32),
    /// The swapchain the windows show, and the size it had.
    shown: Option<(isize, (u32, u32), SharedPresenter)>,
    /// The swapchain Windows refused, so it is reported once and not tried again.
    refused: Option<isize>,
}

/// One picture can stand in for every display only if it looks the same as separate players
/// would: displays of one shape, and for unscaled video also of one size.
pub(crate) fn can_share(sizes: &[(u32, u32)], unscaled: bool) -> bool {
    let Some(&(width, height)) = sizes.first() else {
        return false;
    };
    sizes.len() > 1
        && sizes.iter().all(|&(w, h)| {
            if unscaled {
                (w, h) == (width, height)
            } else {
                // Within one percent, so that 2560x1440 and 1366x768 count as one shape.
                let (a, b) = (
                    u64::from(w) * u64::from(height),
                    u64::from(h) * u64::from(width),
                );
                a.abs_diff(b) * 100 <= b
            }
        })
}

/// The pixel size of every display of the host.
pub(crate) fn display_sizes(host: &DesktopHost) -> Vec<(u32, u32)> {
    host.windows()
        .iter()
        .map(|w| (w.monitor().bounds.width(), w.monitor().bounds.height()))
        .collect()
}

impl CloneShow {
    /// The picture is at most as large as the largest display. A smaller video is drawn at its own
    /// size and enlarged by Windows, see [`frame_video::player::picture_size`].
    pub(crate) fn new(host: &DesktopHost) -> Self {
        let size = display_sizes(host)
            .into_iter()
            .max_by_key(|&(width, height)| u64::from(width) * u64::from(height))
            .unwrap_or((1920, 1080));
        Self {
            size,
            shown: None,
            refused: None,
        }
    }

    /// The largest size of the one picture all displays show.
    pub(crate) fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Whether Windows refused the current swapchain, so callers can fall back to per-monitor
    /// players instead of leaving displays black.
    pub(crate) fn is_refused(&self) -> bool {
        self.refused.is_some()
    }

    /// Creates a composing player sized to `self.size` without loading media yet.
    pub(crate) fn compose_player(
        &self,
        lib: &Arc<MpvLibrary>,
        config: &VideoPlayerConfig,
    ) -> frame_video::Result<VideoPlayer> {
        let config = VideoPlayerConfig {
            composition_size: Some(self.size),
            ..config.clone()
        };
        let player = VideoPlayer::compose(lib, config)?;
        player.fit_to_display(self.size.0, self.size.1);
        Ok(player)
    }

    /// Forget the windows, after displays changed; [`Self::update`] shows the picture again.
    pub(crate) fn reset(&mut self) {
        self.shown = None;
        self.refused = None;
    }

    /// Call regularly: puts the player's picture into the windows once it has one, and again if
    /// mpv replaces its swapchain. Returns whether the windows show it.
    pub(crate) fn update(&mut self, host: &DesktopHost, player: &VideoPlayer) -> bool {
        if !player.is_video_ready() {
            return self.shown.is_some();
        }
        let Some(swapchain) = player.display_swapchain() else {
            return self.shown.is_some();
        };
        let size = player.composed_size().unwrap_or(self.size);
        if self
            .shown
            .as_ref()
            .is_some_and(|(at, shown_size, _)| (*at, *shown_size) == (swapchain, size))
        {
            return true;
        }
        if self.refused == Some(swapchain) {
            return false;
        }
        let windows: Vec<PresentWindow> = host
            .windows()
            .iter()
            .map(|w| PresentWindow {
                hwnd: w.hwnd_isize(),
                width: w.monitor().bounds.width(),
                height: w.monitor().bounds.height(),
            })
            .collect();
        // The old targets must go first: a window takes only one.
        self.shown = None;
        // SAFETY: mpv keeps the swapchain alive while its video output runs, which it does for
        // as long as `player` is alive and reports it.
        match unsafe { SharedPresenter::new(swapchain, size, &windows) } {
            Ok(presenter) => self.shown = Some((swapchain, size, presenter)),
            Err(err) => {
                eprintln!("could not show the cloned video: {err}");
                self.refused = Some(swapchain);
            }
        }
        self.shown.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::can_share;

    #[test]
    fn only_displays_that_would_look_the_same_share_a_picture() {
        assert!(can_share(&[(2560, 1440), (1920, 1080)], false));
        assert!(can_share(&[(2560, 1440), (1366, 768)], false));
        assert!(can_share(&[(1920, 1080), (1920, 1080)], true));
        // One display has nothing to share; other shapes would be cropped differently.
        assert!(!can_share(&[(1920, 1080)], false));
        assert!(!can_share(&[(1920, 1080), (1920, 1200)], false));
        assert!(!can_share(&[(1920, 1080), (1080, 1920)], false));
        // Unscaled video is as large as its own pixels on every display.
        assert!(!can_share(&[(2560, 1440), (1920, 1080)], true));
    }
}
