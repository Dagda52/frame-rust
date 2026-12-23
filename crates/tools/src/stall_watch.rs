//! Notices a video that stopped moving while it should be playing (#91).

use std::time::{Duration, Instant};

/// How long the position must stay the same before the video counts as stalled.
const STALL_AFTER: Duration = Duration::from_secs(3);
/// Rebuilding does not help for ever: a file that always stops is left as it is.
const MAX_REBUILDS: u32 = 3;

/// One per video player. Survives the rebuild of its player, so that the limit holds.
#[derive(Debug, Default)]
pub(crate) struct StallWatch {
    /// Last position seen and since when it has not changed.
    still: Option<(f64, Instant)>,
    rebuilds: u32,
}

impl StallWatch {
    /// Call regularly with mpv's `time-pos` (`None` before the first frame) and whether the video
    /// should be moving. Returns `true` when the player should be built again.
    pub(crate) fn needs_rebuild(
        &mut self,
        now: Instant,
        playing: bool,
        position: Option<f64>,
    ) -> bool {
        let Some(position) = position.filter(|_| playing) else {
            self.still = None;
            return false;
        };
        match self.still {
            Some((seen, since)) if seen.to_bits() == position.to_bits() => {
                if now.duration_since(since) < STALL_AFTER || self.rebuilds >= MAX_REBUILDS {
                    return false;
                }
                self.rebuilds += 1;
                self.still = None;
                true
            }
            _ => {
                self.still = Some((position, now));
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_playing_video_that_stands_still_is_rebuilt_and_not_for_ever() {
        let start = Instant::now();
        let at = |secs: u64| start + Duration::from_secs(secs);
        let mut watch = StallWatch::default();
        // Moving, loading and paused videos are left alone.
        for second in 0..10 {
            assert!(!watch.needs_rebuild(at(second), true, Some(second as f64)));
        }
        assert!(!watch.needs_rebuild(at(20), true, None));
        assert!(!watch.needs_rebuild(at(21), false, Some(1.0)));
        assert!(!watch.needs_rebuild(at(40), false, Some(1.0)));
        // Stands still: rebuilt after three seconds, at most three times.
        let mut rebuilds = 0;
        for second in 100..200 {
            rebuilds += u32::from(watch.needs_rebuild(at(second), true, Some(0.04)));
        }
        assert_eq!(rebuilds, MAX_REBUILDS);
    }
}
