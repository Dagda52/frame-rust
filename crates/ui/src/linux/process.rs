//! Process-group guard for external downloaders (the Linux stand-in for a kill-on-close
//! Job Object) and `frame-tools` worker discovery.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicI32, Ordering};

use std::os::unix::process::CommandExt;

use rustix::process::{Pid, Signal, kill_process_group};

/// Watchdog script: `read` returns once the last writer of its stdin is gone, then the
/// process group given as `$1` is killed.
const WATCHDOG_SCRIPT: &str = r#"read -r _; kill -s KILL -- "-$1""#;

/// Kills a child's whole process group (the child and everything it spawned) when dropped
/// and also when this process exits or dies without running destructors. The child must
/// have been spawned with `process_group(0)` so that its group id equals its pid.
///
/// The second case is covered by a small `/bin/sh` watchdog holding the read end of a pipe
/// whose only write end this process owns: the kernel closes it on any kind of death.
/// `PR_SET_PDEATHSIG` would not do, as it follows the spawning thread and does not reach
/// grandchildren such as `ffmpeg`.
#[derive(Debug, Default)]
pub(crate) struct ProcessGroupGuard {
    group: AtomicI32,
    watchdog: Mutex<Option<Child>>,
}

impl ProcessGroupGuard {
    /// Creates an empty guard. Never fails; the signature matches the Windows Job Object.
    pub(crate) fn new_kill_on_close() -> Result<Self, String> {
        Ok(Self::default())
    }

    /// Takes ownership of the process group led by `child`.
    pub(crate) fn assign(&self, child: &Child) {
        // Pids 0 and 1 would address our own group or every process; never signal them.
        let Some(group) = i32::try_from(child.id()).ok().filter(|id| *id > 1) else {
            return;
        };
        self.group.store(group, Ordering::Release);
        let watchdog = Command::new("/bin/sh")
            .args(["-c", WATCHDOG_SCRIPT, "frame-ui-watchdog"])
            .arg(group.to_string())
            // Its own group, so terminal signals aimed at the UI do not take it down first.
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match watchdog {
            Ok(watchdog) => {
                if let Ok(mut slot) = self.watchdog.lock() {
                    *slot = Some(watchdog);
                }
            }
            Err(err) => tracing::warn!("failed to start the download watchdog: {err}"),
        }
    }
}

impl Drop for ProcessGroupGuard {
    fn drop(&mut self) {
        if let Some(group) = Pid::from_raw(self.group.load(Ordering::Acquire)) {
            let _ = kill_process_group(group, Signal::KILL);
        }
        if let Ok(slot) = self.watchdog.get_mut()
            && let Some(mut watchdog) = slot.take()
        {
            // Kill before `wait`, which would close its stdin and let it fire.
            let _ = watchdog.kill();
            let _ = watchdog.wait();
        }
    }
}

/// Locates the `frame-tools` worker next to this executable: `<dir>/bin/frame-tools`, then
/// `<dir>/frame-tools`. The working directory and `PATH` are never searched, so a planted
/// binary cannot be picked up. The result is always absolute; when nothing is installed it is
/// the sibling path, so spawning it fails with a clear error.
pub(crate) fn resolve_worker_executable() -> PathBuf {
    let dir = std::env::current_exe()
        .and_then(|exe| exe.canonicalize())
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    // `current_exe` only fails without `/proc`; name a path that cannot exist.
    find_worker(&dir.unwrap_or_else(|| PathBuf::from("/proc/self/no-executable-dir")))
}

/// [`resolve_worker_executable`] for the executable directory `dir`.
fn find_worker(dir: &Path) -> PathBuf {
    const NAME: &str = "frame-tools";
    let sibling = dir.join(NAME);
    for candidate in [dir.join("bin").join(NAME), sibling.clone()] {
        if candidate.is_file() {
            return candidate;
        }
    }
    // Cargo test binaries live below `target/<profile>/`; development builds only.
    #[cfg(any(test, debug_assertions))]
    for ancestor in dir.ancestors().skip(1).take(5) {
        let candidate = ancestor.join(NAME);
        if candidate.is_file() {
            return candidate;
        }
    }
    sibling
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::time::{Duration, Instant};

    #[test]
    fn worker_is_only_looked_up_beside_the_executable() {
        let root = std::env::temp_dir().join(format!("frame-ui-worker-{}", std::process::id()));
        let dir = root.join("app");
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        assert_eq!(find_worker(&dir), dir.join("frame-tools"));
        std::fs::write(dir.join("frame-tools"), "").unwrap();
        assert_eq!(find_worker(&dir), dir.join("frame-tools"));
        std::fs::write(dir.join("bin/frame-tools"), "").unwrap();
        assert_eq!(find_worker(&dir), dir.join("bin/frame-tools"));
        std::fs::remove_dir_all(&root).unwrap();
        assert!(resolve_worker_executable().is_absolute());
    }

    #[test]
    fn dropping_the_guard_kills_grandchildren_holding_the_pipe() {
        let mut child = Command::new("sh")
            .args(["-c", "sleep 30 & wait"])
            .process_group(0)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let guard = ProcessGroupGuard::new_kill_on_close().unwrap();
        guard.assign(&child);
        std::thread::sleep(Duration::from_millis(100));
        let started = Instant::now();
        drop(guard);
        // EOF only arrives once the backgrounded `sleep` (which inherited stdout) is gone.
        let mut out = Vec::new();
        child.stdout.take().unwrap().read_to_end(&mut out).unwrap();
        let _ = child.wait();
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
