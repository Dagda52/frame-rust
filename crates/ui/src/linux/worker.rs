//! OS primitives of the wallpaper supervisor on Linux: the worker ready-event, a parent-death
//! signal and gentle `SIGTERM` shutdown, the worker job guard and `/proc` memory accounting.

use std::collections::BTreeMap;
use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command};
use std::sync::{Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use frame_desktop_host::NamedEvent;
use rustix::process::{Pid, Signal, getppid, kill_process, set_parent_process_death_signal};

/// Time a worker gets to stop its helpers (`yt-dlp`) after `SIGTERM`.
const TERM_GRACE: Duration = Duration::from_secs(2);

static REAPERS: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());

/// Ready-event a new worker signals once its first frame is on screen.
pub(crate) struct OwnedNamedEvent(NamedEvent);

impl OwnedNamedEvent {
    pub(crate) fn create(name: &str) -> Option<Self> {
        match NamedEvent::create(name) {
            Ok(event) => Some(Self(event)),
            Err(err) => {
                tracing::warn!("worker ready event unavailable: {err}");
                None
            }
        }
    }

    pub(crate) fn is_signaled(&self) -> bool {
        self.0.is_signaled()
    }
}

/// Makes the kernel send `SIGTERM` to the child when the spawning thread exits, so workers stop
/// (and stop their helpers) even if the UI is killed with `SIGKILL`. The supervisor spawns only
/// from the main thread.
pub(crate) fn die_with_parent(command: &mut Command) {
    let parent = rustix::process::getpid();
    // SAFETY: the closure runs between `fork` and `exec` and only makes the async-signal-safe
    // `prctl` and `getppid` system calls; it does not allocate or lock.
    unsafe {
        command.pre_exec(move || {
            set_parent_process_death_signal(Some(Signal::TERM))?;
            // The parent may have died before the signal was armed.
            if getppid() != Some(parent) {
                return Err(io::Error::from_raw_os_error(
                    rustix::io::Errno::SRCH.raw_os_error(),
                ));
            }
            Ok(())
        });
    }
}

fn send(child_id: u32, signal: Signal) {
    if let Some(pid) = i32::try_from(child_id).ok().and_then(Pid::from_raw) {
        let _ = kill_process(pid, signal);
    }
}

fn stop_and_reap(child: &mut Child, grace: Duration) {
    let deadline = Instant::now() + grace;
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            _ => return,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Sends `SIGTERM` now and returns at once; a helper thread sends `SIGKILL` after
/// [`TERM_GRACE`] if needed and reaps the child. [`wait_for_stopping_workers`] joins them.
pub(crate) fn terminate_child(mut child: Child) {
    if !matches!(child.try_wait(), Ok(None)) {
        return;
    }
    send(child.id(), Signal::TERM);
    let shared = std::sync::Arc::new(Mutex::new(child));
    let in_thread = std::sync::Arc::clone(&shared);
    let spawned = std::thread::Builder::new()
        .name("frame-reaper".into())
        .spawn(move || {
            let mut child = in_thread.lock().unwrap_or_else(PoisonError::into_inner);
            stop_and_reap(&mut child, TERM_GRACE);
        });
    match spawned {
        Ok(handle) => {
            let mut reapers = REAPERS.lock().unwrap_or_else(PoisonError::into_inner);
            reapers.retain(|h| !h.is_finished());
            reapers.push(handle);
        }
        Err(err) => {
            tracing::warn!("no thread to reap a worker: {err}");
            let mut child = shared.lock().unwrap_or_else(PoisonError::into_inner);
            stop_and_reap(&mut child, TERM_GRACE);
        }
    }
}

/// Blocks (at most about [`TERM_GRACE`]) until every stopped worker is gone; used on exit.
pub(crate) fn wait_for_stopping_workers() {
    let handles = std::mem::take(&mut *REAPERS.lock().unwrap_or_else(PoisonError::into_inner));
    for handle in handles {
        let _ = handle.join();
    }
}

/// `(parent pid, start time)` from the text of `/proc/<pid>/stat`.
fn parse_stat(text: &str) -> Option<(u32, u64)> {
    // The command name may contain spaces and parentheses; fields resume after the last `)`.
    let mut fields = text.rsplit_once(')')?.1.split_whitespace();
    let parent = fields.nth(1)?.parse().ok()?;
    let start = fields.nth(17)?.parse().ok()?;
    Some((parent, start))
}

fn stat_of(pid: u32) -> Option<(u32, u64)> {
    parse_stat(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

/// `roots` and all their live descendants.
fn process_tree(roots: &[u32]) -> Vec<u32> {
    let mut children: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    if let Ok(entries) = std::fs::read_dir("/proc") {
        for pid in entries
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        {
            if let Some((parent, _)) = stat_of(pid) {
                children.entry(parent).or_default().push(pid);
            }
        }
    }
    let mut tree = roots.to_vec();
    let mut next = 0;
    while next < tree.len() {
        if let Some(found) = children.get(&tree[next]) {
            tree.extend(found);
        }
        next += 1;
    }
    tree
}

fn kib_field(text: &str, key: &str) -> Option<u64> {
    text.lines()
        .find_map(|l| l.strip_prefix(key))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

fn memory_kib(pid: u32) -> Option<u64> {
    // Pss divides shared pages between processes, so a tree sum stays meaningful.
    std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup"))
        .ok()
        .and_then(|t| kib_field(&t, "Pss:"))
        .or_else(|| {
            let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
            kib_field(&status, "VmRSS:")
        })
}

/// Memory of the workers and their helper processes in MiB.
pub(crate) fn tree_memory_mb(roots: &[u32]) -> Option<f32> {
    let total: u64 = process_tree(roots).into_iter().filter_map(memory_kib).sum();
    (total > 0).then(|| total as f32 / 1024.0)
}

/// Last-resort guard: kills any worker (and its descendants) still alive when dropped.
pub(crate) struct OwnedJobObject(Mutex<Vec<(u32, u64)>>);

impl OwnedJobObject {
    pub(crate) fn new_kill_on_close() -> Result<Self, String> {
        Ok(Self(Mutex::new(Vec::new())))
    }

    pub(crate) fn assign(&self, child: &Child) {
        let mut members = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        members.retain(|&(pid, start)| stat_of(pid).is_some_and(|s| s.1 == start));
        if let Some((_, start)) = stat_of(child.id()) {
            members.push((child.id(), start));
        }
    }
}

impl Drop for OwnedJobObject {
    fn drop(&mut self) {
        let members = self.0.get_mut().unwrap_or_else(PoisonError::into_inner);
        let live: Vec<u32> = members
            .iter()
            .filter(|&&(pid, start)| stat_of(pid).is_some_and(|s| s.1 == start))
            .map(|&(pid, _)| pid)
            .collect();
        if !live.is_empty() {
            for pid in process_tree(&live) {
                send(pid, Signal::KILL);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_stat_with_odd_command_names() {
        let text = "7 (a ) b) S 3 7 7 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 12345 0";
        assert_eq!(parse_stat(text), Some((3, 12345)));
    }

    #[test]
    fn terminate_sends_sigterm_first_and_always_reaps() {
        let marker = std::env::temp_dir().join(format!("frame-term-{}", std::process::id()));
        let script = format!(
            "trap 'echo term > {}; exit 0' TERM; while :; do sleep 0.05; done",
            marker.display()
        );
        let polite = Command::new("sh").args(["-c", &script]).spawn().unwrap();
        let stubborn = Command::new("sh")
            .args(["-c", "trap '' TERM; exec sleep 60"])
            .spawn()
            .unwrap();
        let pids = [polite.id(), stubborn.id()];
        std::thread::sleep(Duration::from_millis(200));
        let started = Instant::now();
        terminate_child(polite);
        terminate_child(stubborn);
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "must not block"
        );
        wait_for_stopping_workers();
        assert!(pids.iter().all(|&pid| stat_of(pid).is_none()), "not reaped");
        assert_eq!(std::fs::read_to_string(&marker).unwrap().trim(), "term");
        std::fs::remove_file(marker).unwrap();
    }
}
