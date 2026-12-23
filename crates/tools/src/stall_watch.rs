//! Notices a video that stopped moving while it should be playing (#91).

use std::time::{Duration, Instant};

/// The player's state is written to the worker log every second for this long, then twice more,
/// so that a freeze the watch does not see can still be read about afterwards (#91).
const TRACE_EVERY_SECOND: u64 = 30;
const TRACE_LATER: [u64; 2] = [45, 60];

/// Says when the next state line is due. A limited number per start, so the log stays small.
#[derive(Debug, Default)]
pub(crate) struct Trace {
    written: u64,
}

impl Trace {
    pub(crate) fn due(&mut self, since_start: Duration) -> bool {
        let next = if self.written < TRACE_EVERY_SECOND {
            self.written + 1
        } else {
            let later = (self.written - TRACE_EVERY_SECOND) as usize;
            let Some(&next) = TRACE_LATER.get(later) else {
                return false;
            };
            next
        };
        let due = since_start >= Duration::from_secs(next);
        self.written += u64::from(due);
        due
    }
}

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

    #[test]
    fn state_lines_are_few_and_on_time() {
        let mut trace = Trace::default();
        assert!(!trace.due(Duration::from_millis(900)));
        assert!(trace.due(Duration::from_secs(1)));
        assert!(!trace.due(Duration::from_millis(1500)));
        let written = (2..600)
            .filter(|&s| trace.due(Duration::from_secs(s)))
            .count();
        assert_eq!(written, 29 + TRACE_LATER.len());
    }
}
