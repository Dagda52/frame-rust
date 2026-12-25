//! What the manager does while it sits in the tray: look for new releases, and leave a trace in
//! the log that it is still there.

use std::time::{Duration, Instant, SystemTime};

use super::{UiApp, UiToast, UpdateCheckResult, check_for_updates};

/// How often a running manager asks GitHub for a new release (#165).
const UPDATE_CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// Sooner after a failed check: the network is often not up right after sign-in or sleep.
const UPDATE_CHECK_RETRY: Duration = Duration::from_secs(30 * 60);
/// So that the log tells roughly when a process that vanished was last there (#173).
const HEARTBEAT_EVERY: Duration = Duration::from_secs(30 * 60);

/// Timers of the upkeep work.
pub(super) struct Upkeep {
    /// Wall clock, so that time spent asleep counts. `None` in runs that must not go online.
    next_update_check: Option<SystemTime>,
    /// The release the user was last told about, so that each one is announced once.
    announced: Option<String>,
    started: Instant,
    next_heartbeat: Instant,
}

impl Upkeep {
    pub(super) fn new(check_updates: bool) -> Self {
        let now = Instant::now();
        Self {
            next_update_check: check_updates.then(SystemTime::now),
            announced: None,
            started: now,
            next_heartbeat: now + HEARTBEAT_EVERY,
        }
    }

    /// The user asked for a check: its answer is worth showing again.
    pub(super) fn forget_announced(&mut self) {
        self.announced = None;
    }
}

/// Whether a check planned for `next` is due. One planned further ahead than the interval means
/// the clock was set back, and waiting for it could take years.
fn is_due(next: SystemTime, now: SystemTime) -> bool {
    next.duration_since(now)
        .map_or(true, |wait| wait.is_zero() || wait > UPDATE_CHECK_EVERY)
}

impl UiApp {
    /// Runs on every turn of the event loop.
    pub(super) fn tick_upkeep(&mut self) {
        if Instant::now() >= self.upkeep.next_heartbeat {
            self.upkeep.next_heartbeat = Instant::now() + HEARTBEAT_EVERY;
            tracing::info!(
                minutes = self.upkeep.started.elapsed().as_secs() / 60,
                wallpapers = self.supervisor.status(&self.settings).worker_count,
                "still running"
            );
        }

        let now = SystemTime::now();
        if self.settings.check_for_updates
            && self
                .upkeep
                .next_update_check
                .is_some_and(|next| is_due(next, now))
        {
            self.upkeep.next_update_check = Some(now + UPDATE_CHECK_EVERY);
            let tx = self.update_tx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(check_for_updates());
            });
        }
    }

    /// Takes the answer of an update check.
    pub(super) fn receive_update_check(&mut self, update: UpdateCheckResult) {
        if let Some(err) = &update.error {
            tracing::warn!("update check failed: {err}");
            if self.upkeep.next_update_check.is_some() {
                self.upkeep.next_update_check = Some(SystemTime::now() + UPDATE_CHECK_RETRY);
            }
            // Going offline must not take back a release that was already found.
            if self
                .latest_update
                .as_ref()
                .is_some_and(|known| known.update_available)
            {
                return;
            }
        }

        let mut toast = None;
        if update.update_available && update.latest_version != self.upkeep.announced {
            let version = update.latest_version.as_deref().unwrap_or("new");
            tracing::info!(version, "a new release is available");
            let message = self.tr_ui_fmt(
                "toast.updateAvailable",
                "Update {version} is available",
                &[("version", version)],
            );
            // Nobody sees a toast while the window is closed: say it from the tray instead.
            #[cfg(windows)]
            if self.session.is_none()
                && let Some(tray) = &self.tray
            {
                tray.notify("frame-rust", &message);
            }
            toast = Some(UiToast {
                kind: "info".into(),
                message,
            });
            self.upkeep.announced.clone_from(&update.latest_version);
        }
        self.latest_update = Some(update);
        if self.session.is_some() {
            self.push_state_to_ui(toast);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_check_is_due_on_time_and_after_the_clock_was_set_back() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let hour = Duration::from_secs(3600);
        assert!(is_due(now, now));
        assert!(is_due(now - hour, now));
        assert!(!is_due(now + hour, now));
        assert!(!is_due(now + UPDATE_CHECK_EVERY, now));
        assert!(is_due(now + UPDATE_CHECK_EVERY + hour, now));
    }
}
