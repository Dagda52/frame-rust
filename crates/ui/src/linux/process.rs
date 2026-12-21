//! Kill-on-drop POSIX process groups (the Linux stand-in for a Windows Job Object) and
//! `frame-tools` worker discovery.

use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::atomic::{AtomicI32, Ordering};

use rustix::process::{Pid, Signal, kill_process_group};

/// Kills a child's whole process group when dropped. The child must have been spawned
/// with `process_group(0)` so that its group id equals its pid.
#[derive(Debug, Default)]
pub(crate) struct OwnedJobObject(AtomicI32);

impl OwnedJobObject {
    /// Creates an empty guard. Never fails; the signature matches the Windows Job Object.
    pub(crate) fn new_kill_on_close() -> Result<Self, String> {
        Ok(Self::default())
    }

    /// Takes ownership of the process group led by `child`.
    pub(crate) fn assign(&self, child: &Child) {
        self.0
            .store(i32::try_from(child.id()).unwrap_or(0), Ordering::Release);
    }
}

impl Drop for OwnedJobObject {
    fn drop(&mut self) {
        // Pids 0 and 1 would address our own group or every process; never signal them.
        let raw = self.0.load(Ordering::Acquire);
        if raw > 1
            && let Some(group) = Pid::from_raw(raw)
        {
            let _ = kill_process_group(group, Signal::KILL);
        }
    }
}

/// Locates the `frame-tools` worker: next to this executable, in its `bin/` folder, in an
/// enclosing Cargo `target/<profile>` directory, or under `target/` of the working directory.
pub(crate) fn resolve_worker_executable() -> PathBuf {
    const NAME: &str = "frame-tools";
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        for candidate in [dir.join("bin").join(NAME), dir.join(NAME)] {
            if candidate.is_file() {
                return candidate;
            }
        }
        for ancestor in dir.ancestors().skip(1).take(5) {
            let candidate = ancestor.join(NAME);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    let release = Path::new("target/release").join(NAME);
    #[cfg(debug_assertions)]
    {
        let debug = Path::new("target/debug").join(NAME);
        if debug.is_file() {
            return debug;
        }
    }
    release
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    #[test]
    fn dropping_the_guard_kills_grandchildren_holding_the_pipe() {
        let mut child = Command::new("sh")
            .args(["-c", "sleep 30 & wait"])
            .process_group(0)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let guard = OwnedJobObject::new_kill_on_close().unwrap();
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
