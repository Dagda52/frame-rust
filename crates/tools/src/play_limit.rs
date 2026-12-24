//! A video that plays for a while and then stays on its last picture (#94).

use std::time::{Duration, Instant};

/// How far one player is towards its limit.
#[derive(Debug, Default)]
pub(crate) struct PlayLimit {
    played: Duration,
    seen: Option<Instant>,
    finished: bool,
}

impl PlayLimit {
    /// Counts the time since the last call if the video was playing and returns whether it is
    /// done. `seconds` is the wallpaper's setting: `0` means once through, which ends when
    /// `at_end` says so. A paused video does not use up its time.
    pub(crate) fn update(
        &mut self,
        seconds: u32,
        now: Instant,
        paused: bool,
        at_end: bool,
    ) -> bool {
        let since = self.seen.replace(now).map(|seen| now - seen);
        if !self.finished && !paused {
            self.played += since.unwrap_or_default();
            self.finished = if seconds == 0 {
                at_end
            } else {
                self.played >= Duration::from_secs(u64::from(seconds))
            };
        }
        self.finished
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_in_seconds_counts_only_the_time_that_played() {
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        let mut limit = PlayLimit::default();
        assert!(!limit.update(10, at(0), false, false));
        assert!(!limit.update(10, at(6), false, false));
        // A minute under a fullscreen app.
        assert!(!limit.update(10, at(66), true, false));
        assert!(!limit.update(10, at(69), false, false));
        assert!(limit.update(10, at(70), false, false));
        // Once done it stays done.
        assert!(limit.update(10, at(71), true, false));
    }

    #[test]
    fn once_through_ends_at_the_end_of_the_file() {
        let start = Instant::now();
        let mut limit = PlayLimit::default();
        assert!(!limit.update(0, start, false, false));
        assert!(!limit.update(0, start + Duration::from_secs(600), false, false));
        assert!(limit.update(0, start + Duration::from_secs(601), false, true));
    }
}
