//! A video that plays for a while and then stays on its last picture (#94).

use std::time::{Duration, Instant};

/// A video that is this close to its end plays to it rather than stopping just short.
const CLOSE_TO_END_SECS: f64 = 2.0;

/// What the player should do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Play,
    /// The time is up, but stopping here would look broken: stop looping and end on the last
    /// picture.
    PlayToEnd,
    Stop,
}

/// Where a player is in its file.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Position {
    pub(crate) at_end: bool,
    pub(crate) secs: Option<f64>,
    pub(crate) length: Option<f64>,
}

/// How far one player is towards its limit.
#[derive(Debug, Default)]
pub(crate) struct PlayLimit {
    played: Duration,
    seen: Option<Instant>,
    to_end: bool,
    finished: bool,
}

impl PlayLimit {
    /// Counts the time since the last call if the video was playing. `seconds` is the
    /// wallpaper's setting: `0` means once through. A paused video does not use up its time.
    ///
    /// A video shorter than the time loops, and then ends on its last picture: freezing just
    /// after it started over would look like a skip.
    pub(crate) fn update(
        &mut self,
        seconds: u32,
        now: Instant,
        paused: bool,
        position: Position,
    ) -> Step {
        let since = self.seen.replace(now).map(|seen| now - seen);
        // The first call only starts the clock: after a rewind the player may still say for a
        // moment that it is at the end.
        if let Some(since) = since
            && !self.finished
            && !paused
        {
            self.played += since;
            if seconds == 0 || self.to_end {
                self.finished = position.at_end;
            } else if self.played >= Duration::from_secs(u64::from(seconds)) {
                let shorter = position
                    .length
                    .is_some_and(|length| length < f64::from(seconds));
                let almost_over = position
                    .length
                    .zip(position.secs)
                    .is_some_and(|(length, secs)| length - secs <= CLOSE_TO_END_SECS);
                self.to_end = shorter || almost_over;
                self.finished = !self.to_end;
            }
        }
        match (self.finished, self.to_end) {
            (true, _) => Step::Stop,
            (false, true) => Step::PlayToEnd,
            (false, false) => Step::Play,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: f64, length: f64) -> Position {
        Position {
            at_end: false,
            secs: Some(secs),
            length: Some(length),
        }
    }

    #[test]
    fn a_limit_in_seconds_counts_only_the_time_that_played() {
        let start = Instant::now();
        let t = |secs| start + Duration::from_secs(secs);
        let mut limit = PlayLimit::default();
        assert_eq!(limit.update(10, t(0), false, at(0.0, 60.0)), Step::Play);
        assert_eq!(limit.update(10, t(6), false, at(6.0, 60.0)), Step::Play);
        // A minute under a fullscreen app.
        assert_eq!(limit.update(10, t(66), true, at(6.0, 60.0)), Step::Play);
        assert_eq!(limit.update(10, t(69), false, at(9.0, 60.0)), Step::Play);
        assert_eq!(limit.update(10, t(70), false, at(10.0, 60.0)), Step::Stop);
        // Once done it stays done.
        assert_eq!(limit.update(10, t(71), true, at(10.0, 60.0)), Step::Stop);
    }

    #[test]
    fn a_short_video_or_one_almost_over_ends_on_its_last_picture() {
        let start = Instant::now();
        let t = |secs| start + Duration::from_secs(secs);
        // Four seconds of video for a ten second limit: it looped twice and is in the middle.
        for (position, seconds) in [(at(2.0, 4.0), 10), (at(9.9, 11.2), 10)] {
            let mut limit = PlayLimit::default();
            limit.update(seconds, t(0), false, position);
            assert_eq!(
                limit.update(seconds, t(10), false, position),
                Step::PlayToEnd
            );
            let end = Position {
                at_end: true,
                ..position
            };
            assert_eq!(limit.update(seconds, t(12), false, end), Step::Stop);
        }
    }

    #[test]
    fn once_through_ends_at_the_end_of_the_file() {
        let start = Instant::now();
        let mut limit = PlayLimit::default();
        let t = |secs| start + Duration::from_secs(secs);
        assert_eq!(limit.update(0, t(0), false, at(0.0, 900.0)), Step::Play);
        assert_eq!(limit.update(0, t(600), false, at(600.0, 900.0)), Step::Play);
        let end = Position {
            at_end: true,
            ..at(900.0, 900.0)
        };
        assert_eq!(limit.update(0, t(901), false, end), Step::Stop);
    }
}
