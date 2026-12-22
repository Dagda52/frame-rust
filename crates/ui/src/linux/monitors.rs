//! Which workers to run while saved monitors are unplugged, and the Mutter
//! `org.gnome.Mutter.DisplayConfig` `MonitorsChanged` signal that says when to look again.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use zbus::blocking::{Connection, MessageIterator};

const DISPLAY_CONFIG: &str = "org.gnome.Mutter.DisplayConfig";
static CHANGED: AtomicBool = AtomicBool::new(false);

/// The worker key to start for `key`, or `None` to skip it. An absent saved default monitor
/// becomes `"default"` (all monitors) unless a connected monitor has its own wallpaper, which
/// that would replace. The saved settings are not touched.
pub(crate) fn plan_target<'a>(
    key: &str,
    default_monitor: &str,
    mut assigned: impl Iterator<Item = &'a String>,
    connected: &BTreeSet<String>,
) -> Option<String> {
    if key == "default" || connected.is_empty() || connected.contains(key) {
        return Some(key.to_string());
    }
    (key == default_monitor && !assigned.any(|k| connected.contains(k)))
        .then(|| "default".to_string())
}

/// The workers that the saved `assignments` call for with the `connected` monitors, chosen the
/// same way as at startup.
pub(crate) fn desired_workers(
    assignments: &BTreeMap<String, PathBuf>,
    default_monitor: &str,
    connected: &BTreeSet<String>,
) -> BTreeMap<String, PathBuf> {
    let plan = |key: &str| plan_target(key, default_monitor, assignments.keys(), connected);
    if let Some(path) = assignments.get("default") {
        return BTreeMap::from([("default".to_string(), path.clone())]);
    }
    assignments
        .iter()
        .filter_map(|(key, path)| Some((plan(key)?, path.clone())))
        .collect()
}

/// What happens to the all-displays worker when the displays change.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SharedWorker {
    /// It shows what every connected display needs.
    Keep,
    /// It has to stop first: only some displays need its wallpaper, and a display given what all
    /// displays show gets no worker of its own.
    StopFirst,
    /// Starting another wallpaper on one display splits it into one worker per display.
    Split,
}

/// Plans the all-displays worker showing `shared` for the `desired` workers.
pub(crate) fn plan_shared_worker(
    shared: &Path,
    desired: &BTreeMap<String, PathBuf>,
    connected: &BTreeSet<String>,
) -> SharedWorker {
    if desired.values().any(|path| path != shared) {
        SharedWorker::Split
    } else if desired.contains_key("default") || connected.iter().all(|m| desired.contains_key(m)) {
        SharedWorker::Keep
    } else {
        SharedWorker::StopFirst
    }
}

fn listen() -> zbus::Result<()> {
    let connection = Connection::session()?;
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface(DISPLAY_CONFIG)?
        .member("MonitorsChanged")?
        .build();
    for message in MessageIterator::for_match_rule(rule, &connection, Some(16))? {
        message?;
        CHANGED.store(true, Ordering::Release);
        crate::window::wake_main_loop();
    }
    Ok(())
}

/// Listens for monitor changes on a background thread. Without Mutter nothing is reported.
pub(crate) fn watch() {
    // Also here because this is a start-up call of the window process that runs before any
    // preview is decoded.
    super::process::release_large_buffers();
    let spawned = std::thread::Builder::new()
        .name("frame-monitors".into())
        .spawn(|| {
            if let Err(err) = listen() {
                tracing::debug!("monitor changes are not reported: {err}");
            }
        });
    if let Err(err) = spawned {
        tracing::warn!("could not watch for monitor changes: {err}");
    }
}

/// Returns `true` once after a change was reported.
pub(crate) fn take_change() -> bool {
    CHANGED.swap(false, Ordering::AcqRel)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(keys: &[(&str, &str)]) -> BTreeMap<String, PathBuf> {
        keys.iter()
            .map(|&(k, p)| (k.to_string(), PathBuf::from(p)))
            .collect()
    }

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|n| (*n).to_string()).collect()
    }

    #[test]
    fn the_shared_worker_stays_only_if_it_shows_what_every_display_needs() {
        let plan = |desired: &[(&str, &str)], connected: &[&str]| {
            plan_shared_worker(Path::new("a"), &map(desired), &set(connected))
        };
        let both = ["eDP-1", "DP-2"];
        assert_eq!(plan(&[("default", "a")], &both), SharedWorker::Keep);
        // A wallpaper saved for a display that is away leaves one entry per display.
        let same = [("DP-2", "a"), ("eDP-1", "a")];
        assert_eq!(plan(&same, &both), SharedWorker::Keep);
        assert_eq!(plan(&same[1..], &["eDP-1"]), SharedWorker::Keep);
        // Docked again with a wallpaper on the default display only.
        assert_eq!(plan(&same[..1], &both), SharedWorker::StopFirst);
        let mixed = [("DP-2", "b"), ("eDP-1", "a")];
        assert_eq!(plan(&mixed, &both), SharedWorker::Split);
    }

    #[test]
    fn an_absent_default_monitor_falls_back_to_all_monitors_and_back() {
        let saved = map(&[("DP-2", "a")]);
        let docked = desired_workers(&saved, "DP-2", &set(&["eDP-1", "DP-2"]));
        assert_eq!(docked, map(&[("DP-2", "a")]));
        let undocked = desired_workers(&saved, "DP-2", &set(&["eDP-1"]));
        assert_eq!(undocked, map(&[("default", "a")]));
        assert_eq!(desired_workers(&saved, "DP-2", &set(&[])), saved);
        // An all-displays wallpaper stays on all displays whatever the default monitor is.
        let all = map(&[("default", "a")]);
        assert_eq!(desired_workers(&all, "DP-2", &set(&["eDP-1"])), all);
        assert_eq!(desired_workers(&all, "DP-2", &set(&["eDP-1", "DP-2"])), all);
    }

    #[test]
    fn absent_monitors_are_skipped_without_covering_the_others() {
        let saved = map(&[("eDP-1", "a"), ("DP-2", "b")]);
        for default in ["default", "DP-2"] {
            assert_eq!(
                desired_workers(&saved, default, &set(&["eDP-1"])),
                map(&[("eDP-1", "a")])
            );
        }
        let other = map(&[("DP-2", "b")]);
        assert!(desired_workers(&other, "default", &set(&["eDP-1"])).is_empty());
    }
}
