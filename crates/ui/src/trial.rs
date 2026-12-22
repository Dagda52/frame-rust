//! The logic of "Try on desktop": a wallpaper played by the ordinary `frame-tools` workers
//! without saving it, with the snapshot to go back to, the countdown, and the temporary folder
//! under the app's cache directory (`$XDG_CACHE_HOME`, `%LOCALAPPDATA%`) that downloads live in.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long a tried wallpaper stays without an answer.
pub const TRY_TIME: Duration = Duration::from_secs(60);

/// One worker slot of the supervisor: what one display, or all of them (`"default"`), showed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    /// `"default"` or a monitor's device name.
    pub key: String,
    /// The wallpaper.
    pub path: PathBuf,
    /// Its display title.
    pub title: String,
}

/// What ran before a wallpaper was tried.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// The wallpapers per display; empty for no wallpaper.
    pub slots: Vec<Slot>,
    /// Manually paused.
    pub paused: bool,
    /// Stopped by the user, so a monitor change must not start anything.
    pub halted: bool,
}

/// The changes that turn the running workers back into a [`Snapshot`].
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RestorePlan {
    /// Slots whose running worker already shows what it has to.
    pub keep: Vec<String>,
    /// Workers to start.
    pub start: Vec<Slot>,
    /// Running workers to retire.
    pub retire: Vec<String>,
}

/// Compares the `running` workers (key and wallpaper) with `wanted`, leaving out displays that
/// are not in `connected` (empty when they cannot be listed).
#[must_use]
pub fn plan_restore(
    running: &BTreeMap<String, PathBuf>,
    wanted: &[Slot],
    connected: &BTreeSet<String>,
) -> RestorePlan {
    let mut plan = RestorePlan::default();
    for slot in wanted {
        if slot.key != "default" && !connected.is_empty() && !connected.contains(&slot.key) {
            continue;
        }
        if running.get(&slot.key) == Some(&slot.path) {
            plan.keep.push(slot.key.clone());
        } else {
            plan.start.push(slot.clone());
        }
    }
    plan.retire = running
        .keys()
        .filter(|k| !plan.keep.contains(k))
        .cloned()
        .collect();
    plan
}

/// What starting to try a wallpaper does to the one being tried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    /// Nothing is being tried: take a snapshot.
    Fresh,
    /// The same wallpaper on the same display is being tried: a double click.
    Ignore,
    /// The new one covers the old one's display: play over it and keep its snapshot.
    Replace,
    /// The old one is on another display: go back first.
    GoBackFirst,
}

/// Decides how trying `next` (wallpaper or item id, display) follows `current`.
#[must_use]
pub fn plan_start(current: Option<(&str, &str)>, next: (&str, &str)) -> Start {
    match current {
        None => Start::Fresh,
        Some(current) if current == next => Start::Ignore,
        Some((_, target)) if next.1 == "default" || next.1 == target => Start::Replace,
        Some(_) => Start::GoBackFirst,
    }
}

/// Whether `snapshot` already shows `path` everywhere `target` means, so there is nothing
/// to try.
#[must_use]
pub fn shows(snapshot: &Snapshot, path: &Path, target: &str, connected: &BTreeSet<String>) -> bool {
    let on = |key: &str| {
        snapshot
            .slots
            .iter()
            .any(|s| (s.key == key || s.key == "default") && s.path == path)
    };
    if snapshot.paused {
        false
    } else if target != "default" {
        on(target)
    } else {
        !snapshot.slots.is_empty()
            && snapshot.slots.iter().all(|s| s.path == path)
            && (on("default") || connected.iter().all(|m| on(m)))
    }
}

/// Whole seconds until `deadline`, rounded up.
#[must_use]
pub fn seconds_left(deadline: Instant, now: Instant) -> u64 {
    let left = deadline.saturating_duration_since(now);
    left.as_millis().div_ceil(1000) as u64
}

/// The folder for downloads being tried.
#[must_use]
pub fn trial_root() -> PathBuf {
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("frame-rust")
        .join("cache");
    #[cfg(not(windows))]
    let base = frame_scene::linux_paths::cache_home()
        .unwrap_or_else(std::env::temp_dir)
        .join("frame-rust");
    base.join("trial")
}

/// Creates the trial folder `root` and refuses one that is a link.
pub fn prepare_root(root: &Path) -> io::Result<()> {
    if let Some(parent) = root.parent() {
        fs::create_dir_all(parent)?;
    }
    match fs::create_dir(root) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => Err(e),
        _ => real_dir(root),
    }
}

/// An error unless `dir` is a folder and not a link to one.
fn real_dir(dir: &Path) -> io::Result<()> {
    if fs::symlink_metadata(dir)?.is_dir() {
        Ok(())
    } else {
        Err(refused(dir, "is not a folder"))
    }
}

fn refused(path: &Path, why: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("`{}` {why}", path.display()),
    )
}

/// Deletes `target`, which must be an entry inside the trial folder `root`. A link is removed
/// itself; what it points to is never touched.
pub fn remove_in_root(root: &Path, target: &Path) -> io::Result<()> {
    real_dir(root)?;
    let outside = || refused(target, "is not inside the trial folder");
    if target
        .components()
        .any(|c| c == std::path::Component::ParentDir)
    {
        return Err(outside());
    }
    let (Some(parent), Some(_)) = (target.parent(), target.file_name()) else {
        return Err(outside());
    };
    let parent = match parent.canonicalize() {
        Ok(parent) => parent,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if !parent.starts_with(root.canonicalize()?) {
        return Err(outside());
    }
    let kind = match fs::symlink_metadata(target) {
        Ok(meta) => meta.file_type(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if kind.is_dir() {
        // `remove_dir_all` removes links inside without following them.
        fs::remove_dir_all(target)
    } else {
        // Windows removes a link to a folder with `remove_dir`.
        fs::remove_file(target).or_else(|e| fs::remove_dir(target).map_err(|_| e))
    }
}

/// Deletes everything in the trial folder `root`, e.g. what a crash left behind.
pub fn clear_root(root: &Path) {
    if real_dir(root).is_err() {
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        if let Err(e) = remove_in_root(root, &entry.path()) {
            tracing::warn!("could not delete {}: {e}", entry.path().display());
        }
    }
}

/// Moves the downloaded wallpaper folder `from` into `library` under its own name and returns
/// the new folder. A complete download that is already there is used instead.
pub fn move_into_library(from: &Path, library: &Path) -> io::Result<PathBuf> {
    let Some(name) = from.file_name() else {
        return Err(refused(from, "has no name"));
    };
    let dest = library.join(name);
    if dest.join("project.json").is_file() {
        return Ok(dest);
    }
    fs::create_dir_all(library)?;
    let new = !dest.exists();
    // One rename when both are on the same disk and nothing is in the way. Windows refuses it
    // while a worker has a file open, so copy then.
    if new && fs::rename(from, &dest).is_ok() {
        return Ok(dest);
    }
    fs::create_dir_all(&dest)?;
    copy_files(from, &dest).inspect_err(|_| {
        if new {
            let _ = fs::remove_dir_all(&dest);
        }
    })?;
    Ok(dest)
}

/// Copies the files of the flat download folder `from`, `project.json` last so that a partial
/// copy is not listed in the library.
fn copy_files(from: &Path, to: &Path) -> io::Result<()> {
    let mut files = Vec::new();
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            files.push(entry.file_name());
        }
    }
    files.sort_by_key(|name| name == "project.json");
    for name in files {
        let mut part = name.clone();
        part.push(".part");
        let part = to.join(part);
        fs::copy(from.join(&name), &part)
            .and_then(|_| fs::rename(&part, to.join(&name)))
            .inspect_err(|_| {
                let _ = fs::remove_file(&part);
            })?;
    }
    Ok(())
}

/// The worker's last error line as a reason for a failed try, or `None` when it is only an
/// ordinary `tracing` line, as happens when a worker is killed and wrote no error.
#[must_use]
pub fn failure_reason(error: Option<String>) -> Option<String> {
    error.filter(|line| {
        !line
            .split_whitespace()
            .take(2)
            .any(|word| matches!(word, "TRACE" | "DEBUG" | "INFO" | "WARN"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_line_is_not_a_failure_reason() {
        for line in [
            "INFO frame_desktop_host::linux::host: wallpaper pause states changed",
            "2026-12-22T10:00:00Z  WARN frame_video: slow frame",
        ] {
            assert_eq!(failure_reason(Some(line.into())), None);
        }
        let error = "libmpv could not play the media (code -17)".to_string();
        assert_eq!(failure_reason(Some(error.clone())), Some(error));
        assert_eq!(failure_reason(None), None);
    }

    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("frame-try-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("temp dir");
            Self(dir)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn file(path: &Path) {
        fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        fs::write(path, b"x").expect("file");
    }

    fn slot(key: &str, path: &str) -> Slot {
        Slot {
            key: key.into(),
            path: path.into(),
            title: path.into(),
        }
    }

    fn running(of: &[(&str, &str)]) -> BTreeMap<String, PathBuf> {
        of.iter().map(|&(k, p)| (k.into(), p.into())).collect()
    }

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|n| (*n).into()).collect()
    }

    #[test]
    fn going_back_keeps_what_still_runs_and_replaces_the_rest() {
        let wanted = [slot("A", "a"), slot("B", "b")];
        let plan = plan_restore(&running(&[("A", "a"), ("B", "tried")]), &wanted, &set(&[]));
        assert_eq!(plan.keep, ["A"]);
        assert_eq!(plan.start, [slot("B", "b")]);
        assert_eq!(plan.retire, ["B"]);
        let plan = plan_restore(
            &running(&[("default", "tried")]),
            &wanted,
            &set(&["A", "B"]),
        );
        assert_eq!(plan.start, wanted);
        assert_eq!(plan.retire, ["default"]);
    }

    #[test]
    fn going_back_skips_a_display_that_is_gone() {
        let wanted = [slot("A", "a"), slot("B", "b")];
        let plan = plan_restore(&running(&[("default", "tried")]), &wanted, &set(&["A"]));
        assert_eq!(plan.start, [slot("A", "a")]);
    }

    #[test]
    fn going_back_to_no_wallpaper_retires_everything() {
        let plan = plan_restore(&running(&[("default", "tried")]), &[], &set(&["A"]));
        assert_eq!(plan.retire, ["default"]);
        assert!(plan.start.is_empty() && plan.keep.is_empty());
    }

    #[test]
    fn only_one_wallpaper_is_tried_at_a_time() {
        assert_eq!(plan_start(None, ("a", "default")), Start::Fresh);
        let current = Some(("a", "D1"));
        assert_eq!(plan_start(current, ("a", "D1")), Start::Ignore);
        assert_eq!(plan_start(current, ("b", "D1")), Start::Replace);
        assert_eq!(plan_start(current, ("b", "default")), Start::Replace);
        assert_eq!(plan_start(current, ("b", "D2")), Start::GoBackFirst);
        assert_eq!(plan_start(current, ("a", "D2")), Start::GoBackFirst);
    }

    #[test]
    fn a_wallpaper_that_is_already_playing_is_recognised() {
        let at = |slots: &[(&str, &str)], paused| Snapshot {
            slots: slots.iter().map(|&(k, p)| slot(k, p)).collect(),
            paused,
            halted: false,
        };
        let two = set(&["A", "B"]);
        let on = |s: &Snapshot, target| shows(s, Path::new("a"), target, &two);
        let all = at(&[("default", "a")], false);
        assert!(on(&all, "default") && on(&all, "B"));
        let split = at(&[("A", "a"), ("B", "b")], false);
        assert!(on(&split, "A") && !on(&split, "B") && !on(&split, "default"));
        assert!(!on(&at(&[("A", "a")], false), "default"));
        assert!(on(&at(&[("A", "a"), ("B", "a")], false), "default"));
        assert!(!on(&at(&[("default", "a")], true), "default"));
        assert!(!on(&at(&[], false), "default"));
    }

    #[test]
    fn the_countdown_runs_out() {
        let now = Instant::now();
        let deadline = now + TRY_TIME;
        assert_eq!(seconds_left(deadline, now), 60);
        assert_eq!(
            seconds_left(deadline, now + Duration::from_millis(59_100)),
            1
        );
        assert_eq!(seconds_left(deadline, deadline), 0);
        assert_eq!(seconds_left(deadline, deadline + TRY_TIME), 0);
    }

    #[test]
    fn deleting_stays_inside_the_trial_folder() {
        let tmp = Temp::new("inside");
        let root = tmp.0.join("trial");
        let outside = tmp.0.join("library/keep.mp4");
        file(&outside);
        prepare_root(&root).expect("root");
        file(&root.join("1/item/wallpaper.mp4"));
        for bad in [
            root.clone(),
            tmp.0.join("library"),
            root.join("../library"),
            root.join("1/../../library"),
        ] {
            assert!(remove_in_root(&root, &bad).is_err(), "{}", bad.display());
        }
        assert!(outside.is_file());
        remove_in_root(&root, &root.join("1")).expect("delete");
        assert!(!root.join("1").exists());
        remove_in_root(&root, &root.join("1")).expect("already gone");
    }

    #[cfg(unix)]
    #[test]
    fn deleting_never_follows_a_link_out() {
        use std::os::unix::fs::symlink;
        let tmp = Temp::new("links");
        let root = tmp.0.join("trial");
        let outside = tmp.0.join("library/keep.mp4");
        file(&outside);
        prepare_root(&root).expect("root");
        // A link as an entry, as a path component, and inside an entry.
        symlink(tmp.0.join("library"), root.join("link")).expect("link");
        assert!(remove_in_root(&root, &root.join("link/keep.mp4")).is_err());
        file(&root.join("2/a"));
        symlink(tmp.0.join("library"), root.join("2/deeper")).expect("link");
        clear_root(&root);
        assert!(outside.is_file());
        assert_eq!(fs::read_dir(&root).expect("root").count(), 0);
        // A trial folder that is itself a link is left alone.
        fs::remove_dir(&root).expect("rmdir");
        symlink(tmp.0.join("library"), &root).expect("link");
        assert!(prepare_root(&root).is_err());
        clear_root(&root);
        assert!(outside.is_file());
    }

    #[test]
    fn keeping_moves_the_download_into_the_library() {
        let tmp = Temp::new("move");
        let from = tmp.0.join("trial/1/item");
        file(&from.join("wallpaper.mp4"));
        file(&from.join("project.json"));
        let library = tmp.0.join("downloads");
        let kept = move_into_library(&from, &library).expect("move");
        assert_eq!(kept, library.join("item"));
        assert!(kept.join("wallpaper.mp4").is_file() && kept.join("project.json").is_file());
        assert!(!from.join("wallpaper.mp4").exists());
    }

    #[test]
    fn keeping_completes_a_partial_download_and_reuses_a_complete_one() {
        let tmp = Temp::new("partial");
        let library = tmp.0.join("downloads");
        file(&library.join("item/wallpaper.mp4.tmp"));
        let from = tmp.0.join("trial/1/item");
        file(&from.join("wallpaper.mp4"));
        file(&from.join("project.json"));
        let kept = move_into_library(&from, &library).expect("copy");
        assert!(kept.join("wallpaper.mp4").is_file() && kept.join("project.json").is_file());
        let again = tmp.0.join("trial/2/item");
        file(&again.join("project.json"));
        fs::write(again.join("project.json"), b"newer").expect("file");
        assert_eq!(move_into_library(&again, &library).expect("reuse"), kept);
        assert_eq!(fs::read(kept.join("project.json")).expect("read"), b"x");
    }
}
