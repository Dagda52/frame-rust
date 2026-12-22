//! Workshop downloads through Valve's SteamCMD, for PCs where the Steam client no longer has
//! Wallpaper Engine installed. The account still has to own it.
//!
//! frame-rust never handles a password: the user signs in once in SteamCMD's own window and later
//! runs reuse the session SteamCMD saved.
//!
//! On Linux the window is a terminal emulator, and frame-rust remembers the account name typed
//! there instead of reading SteamCMD's `config.vdf`, whose place differs between packages.
//! Downloads are staged in frame-rust's private data folder there, never beside the library, where
//! another user may be able to swap folders.

use std::fs::{self, File};
#[cfg(target_os = "linux")]
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

const WALLPAPER_ENGINE_APP: &str = "431960";
/// Holds SteamCMD's console text while it runs.
const LOG_FILE: &str = "steamcmd-output.txt";
/// Time one run gets besides what the item's size needs; short in tests, to try a hang.
const BASE_WAIT_SECS: u64 = if cfg!(test) { 3 } else { 600 };
/// Why [`open_login_window`] fails on a desktop without a known terminal emulator (Linux).
pub const NO_TERMINAL: &str =
    "No terminal app was found for signing in to Steam. Install one, then try again.";
/// Asks for the account name, then hands over to SteamCMD for the password and Steam Guard.
#[cfg(windows)]
const SIGN_IN_SCRIPT: &str = "@echo off\r\n\
title Sign in to Steam\r\n\
echo Type your Steam account name. SteamCMD then asks for the password (it stays hidden while you\r\n\
echo type) and for Steam Guard. frame-rust never sees either of them.\r\n\
echo.\r\n\
set /p \"ACCOUNT=Account name: \"\r\n\
\"%~dp0steamcmd.exe\" +login \"%ACCOUNT%\" +quit\r\n\
echo.\r\n\
pause\r\n";
/// The same for a terminal: `$1` is SteamCMD, `$2` gets the account name once it is signed in.
/// Passed to `sh -c`, so there is no script file anyone could swap. The name goes into a new
/// file (`set -C` creates it only if nothing, not even a link, is in the way).
#[cfg(target_os = "linux")]
const SIGN_IN_SCRIPT: &str = r#"
echo "Type your Steam account name. SteamCMD then asks for the password (it stays hidden while you"
echo "type) and for Steam Guard. frame-rust never sees either of them."
echo
printf 'Account name: '
read -r account
case $account in
  '' | [!A-Za-z0-9]* | *[!A-Za-z0-9_.@-]*) echo "That is not a Steam account name." ;;
  *)
    if "$1" +@ShutdownOnFailedCommand 1 +login "$account" +quit; then
      umask 077
      set -C
      echo
      if /bin/rm -f -- "$2" && printf '%s\n' "$account" > "$2"; then
        echo "Signed in. Close this window and download in frame-rust."
      else
        echo "Signed in, but frame-rust could not save the account name."
      fi
    else
      echo
      echo "Sign-in did not succeed."
    fi
    ;;
esac
echo
printf 'Press Enter to close. '
read -r _
"#;
/// Terminal emulators and what goes before the command each one runs.
#[cfg(target_os = "linux")]
const TERMINALS: [(&str, &[&str]); 11] = [
    ("xdg-terminal-exec", &[]),
    ("ptyxis", &["--new-window", "--"]),
    ("kgx", &["--"]),
    ("gnome-terminal", &["--"]),
    ("konsole", &["-e"]),
    ("xfce4-terminal", &["-x"]),
    ("x-terminal-emulator", &["-e"]),
    ("kitty", &[]),
    ("alacritty", &["-e"]),
    ("foot", &[]),
    ("xterm", &["-e"]),
];
#[cfg(windows)]
const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// SteamCMD locks its own folder, so downloads run one at a time.
static RUNNING: Mutex<()> = Mutex::new(());
/// Timestamp of the saved session's file when Steam last refused it.
static REFUSED_SESSION: Mutex<Option<SystemTime>> = Mutex::new(None);
/// Process group of the running SteamCMD, and whether the app is quitting.
#[cfg(target_os = "linux")]
static GROUP: Mutex<(Option<u32>, bool)> = Mutex::new((None, false));

/// Finds `steamcmd\steamcmd.exe` inside or next to the folder of the running executable, or where
/// the `FRAME_RUST_STEAMCMD` environment variable points.
#[cfg(windows)]
#[must_use]
pub fn locate() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("FRAME_RUST_STEAMCMD").map(PathBuf::from) {
        return (path.is_absolute() && path.is_file()).then_some(path);
    }
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    [Some(dir), dir.parent()]
        .into_iter()
        .flatten()
        .map(|d| d.join("steamcmd").join("steamcmd.exe"))
        .find(|p| p.is_file())
}

/// Finds `steamcmd` or `steamcmd.sh` on `PATH`, where distribution packages and manual installs
/// put it, or where the `FRAME_RUST_STEAMCMD` environment variable points.
#[cfg(target_os = "linux")]
#[must_use]
pub fn locate() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("FRAME_RUST_STEAMCMD").map(PathBuf::from) {
        return (path.is_absolute() && is_program(&path)).then_some(path);
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    candidates(&path, home.as_deref())
        .into_iter()
        .find(|p| is_program(p))
}

/// Where SteamCMD may be, best first. Relative entries are skipped: they depend on the current
/// folder.
#[cfg(target_os = "linux")]
fn candidates(path: &std::ffi::OsStr, home: Option<&Path>) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| [dir.join("steamcmd"), dir.join("steamcmd.sh")])
        .collect();
    // Debian's package installs to a folder a desktop session may not have on `PATH`.
    found.extend(["/usr/games/steamcmd", "/usr/bin/steamcmd"].map(PathBuf::from));
    if let Some(home) = home.filter(|h| h.is_absolute()) {
        found.extend(
            [
                ".local/share/Steam/steamcmd/steamcmd.sh",
                ".local/share/Steam/steamcmd.sh",
                ".steam/steamcmd/steamcmd.sh",
                "steamcmd/steamcmd.sh",
            ]
            .map(|p| home.join(p)),
        );
    }
    found
}

#[cfg(target_os = "linux")]
fn is_program(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// State shown to the UI: `"missing"`, `"login"` (no usable session) or `"ready"`.
#[must_use]
pub fn status() -> &'static str {
    let Some(steamcmd) = locate() else {
        return "missing";
    };
    let refused = *REFUSED_SESSION
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if (refused.is_some() && refused == config_stamp(&steamcmd))
        || saved_account(&steamcmd).is_none()
    {
        "login"
    } else {
        "ready"
    }
}

/// Opens the console window where the user signs in to Steam.
#[cfg(windows)]
pub fn open_login_window() -> Result<(), String> {
    let steamcmd = locate().ok_or("SteamCMD was not found")?;
    let script = steamcmd.with_file_name("frame-sign-in.cmd");
    fs::write(&script, SIGN_IN_SCRIPT).map_err(|e| format!("Could not open SteamCMD: {e}"))?;
    Command::new("cmd.exe")
        .arg("/c")
        .arg(script)
        .creation_flags(CREATE_NEW_CONSOLE)
        .spawn()
        .map(drop)
        .map_err(|e| format!("Could not open SteamCMD: {e}"))
}

/// Opens a terminal where the user signs in to Steam.
#[cfg(target_os = "linux")]
pub fn open_login_window() -> Result<(), String> {
    let steamcmd = locate().ok_or("SteamCMD was not found")?;
    let (terminal, before) = find_terminal().ok_or(NO_TERMINAL)?;
    let dir = data_dir(frame_scene::linux_paths::data_home())?;
    private_dir(&dir).map_err(|e| format!("Could not prepare `{}`: {e}", dir.display()))?;
    let mut child = sign_in_command(&terminal, before, &steamcmd, &dir.join(ACCOUNT_FILE))
        .spawn()
        .map_err(|e| format!("Could not open a terminal: {e}"))?;
    // Some terminals stay until closed; reap them without waiting here.
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(target_os = "linux")]
fn find_terminal() -> Option<(PathBuf, &'static [&'static str])> {
    let path = std::env::var_os("PATH")?;
    TERMINALS.iter().find_map(|(name, before)| {
        std::env::split_paths(&path)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(name))
            .find(|p| is_program(p))
            .map(|p| (p, *before))
    })
}

/// `terminal` running [`SIGN_IN_SCRIPT`]; every argument stays one argument.
#[cfg(target_os = "linux")]
fn sign_in_command(
    terminal: &Path,
    before: &[&str],
    steamcmd: &Path,
    account_file: &Path,
) -> Command {
    let mut command = Command::new(terminal);
    command
        .args(before)
        .args(["/bin/sh", "-c", SIGN_IN_SCRIPT, "sign-in"])
        .arg(steamcmd)
        .arg(account_file)
        .stdin(Stdio::null());
    command
}

/// frame-rust's own data folder. There is no stand-in under the shared temporary folder, where
/// another user could read or replace the files.
#[cfg(target_os = "linux")]
fn data_dir(data_home: Option<PathBuf>) -> Result<PathBuf, String> {
    data_home
        .map(|home| home.join("frame-rust"))
        .ok_or_else(|| "No data folder: set HOME or XDG_DATA_HOME".to_string())
}

/// Creates `dir`, or closes an existing one, so that only the user gets in (`0700`).
#[cfg(target_os = "linux")]
fn private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

/// Holds the name of the account signed in from [`open_login_window`].
#[cfg(target_os = "linux")]
const ACCOUNT_FILE: &str = "steamcmd-account";

#[cfg(target_os = "linux")]
fn account_file() -> Option<PathBuf> {
    data_dir(frame_scene::linux_paths::data_home())
        .ok()
        .map(|dir| dir.join(ACCOUNT_FILE))
}

/// Kills a running download and refuses new ones; the app is quitting.
#[cfg(target_os = "linux")]
pub fn stop_running() {
    let mut group = GROUP.lock().unwrap_or_else(PoisonError::into_inner);
    group.1 = true;
    if let Some(pid) = group.0 {
        kill_group(pid);
    }
}

/// The run has ended: its process ID may be given to another program, so it must not be kept for
/// [`stop_running`].
#[cfg(target_os = "linux")]
fn forget_group() {
    GROUP.lock().unwrap_or_else(PoisonError::into_inner).0 = None;
}

/// `steamcmd.sh` runs the real program as its child, so the whole group has to go.
#[cfg(target_os = "linux")]
fn kill_group(pid: u32) {
    use rustix::process::{Pid, Signal, kill_process_group};
    if let Some(pid) = i32::try_from(pid).ok().and_then(Pid::from_raw) {
        let _ = kill_process_group(pid, Signal::KILL);
    }
}

/// Downloads a Workshop item, plus the wallpaper it depends on, into `content_dir\<id>`.
/// `on_stage` receives `"connecting"`, `"downloading"` and `"saving"`.
pub fn download_item(
    content_dir: &Path,
    id: &str,
    size_bytes: u64,
    mut on_stage: impl FnMut(&str),
) -> Result<PathBuf, String> {
    let steamcmd = locate().ok_or("SteamCMD was not found")?;
    let account = saved_account(&steamcmd).ok_or("Sign in to Steam first")?;
    #[cfg(target_os = "linux")]
    let private = data_dir(frame_scene::linux_paths::data_home())?;
    #[cfg(target_os = "linux")]
    private_dir(&private).map_err(|e| format!("Could not prepare `{}`: {e}", private.display()))?;
    // Windows keeps the log in the download folder.
    #[cfg(windows)]
    let private = PathBuf::new();
    let _running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
    let installed = fetch(
        &steamcmd,
        &account,
        &private,
        content_dir,
        id,
        size_bytes,
        &mut on_stage,
    )?;
    // Presets only carry settings and need their base wallpaper.
    if let Some(base) = missing_dependency(&installed, content_dir) {
        fetch(
            &steamcmd,
            &account,
            &private,
            content_dir,
            &base,
            0,
            &mut on_stage,
        )
        .map_err(|e| format!("Downloaded, but its base wallpaper {base} failed: {e}"))?;
    }
    Ok(installed)
}

/// `private` is frame-rust's own folder; Linux writes the log there.
fn fetch(
    steamcmd: &Path,
    account: &str,
    private: &Path,
    content_dir: &Path,
    id: &str,
    size_bytes: u64,
    on_stage: &mut impl FnMut(&str),
) -> Result<PathBuf, String> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
        return Err(format!("invalid Steam Workshop ID `{id}`"));
    }
    let target = content_dir.join(id);
    if fs::symlink_metadata(&target).is_ok() {
        return Err(format!("{} already exists", target.display()));
    }
    // Outside the collection, which is scanned for wallpapers.
    let staging = staging_dir(content_dir, private, id)?;
    prepare_staging(&staging).map_err(|e| {
        if e.kind() == std::io::ErrorKind::StorageFull {
            disk_full(&staging)
        } else {
            format!("Could not create a download folder: {e}")
        }
    })?;
    #[cfg(windows)]
    let log_path = staging.join(LOG_FILE);
    #[cfg(target_os = "linux")]
    let log_path = private.join(LOG_FILE);
    let result = run(
        steamcmd, account, &log_path, &staging, id, size_bytes, on_stage,
    )
    .and_then(|()| {
        on_stage("saving");
        let staged = workshop_dir(&staging, "content").join(id);
        // Checked before anything is read through it: a link could lead out of the folder.
        if !is_plain_folder_tree(&staging, &staged) {
            return Err("Steam sent something that is not a wallpaper".to_string());
        }
        if !staged.join("project.json").is_file() {
            return Err("Steam sent something that is not a wallpaper".to_string());
        }
        move_item(&staged, &target).map_err(|e| {
            if e.kind() == std::io::ErrorKind::StorageFull {
                disk_full(content_dir)
            } else {
                format!("Could not move it into your library: {e}")
            }
        })
    });
    // The log names the account. Removing a tree or a file never follows a link.
    let _ = fs::remove_file(&log_path);
    let _ = fs::remove_dir_all(&staging);
    result.map(|()| target)
}

/// Empties and creates `staging`, which is `frame-staging/<id>`.
#[cfg(windows)]
fn prepare_staging(staging: &Path) -> std::io::Result<()> {
    let _ = fs::remove_dir_all(staging);
    // The last step fails on leftovers that could not be removed.
    staging.parent().map_or(Ok(()), fs::create_dir_all)?;
    fs::create_dir(staging)
}

/// Empties and creates `staging`, which is `steamcmd-staging/<id>`, both readable by the user only.
/// A `steamcmd-staging` that is a link, another user's or writable by others is refused: whoever
/// controls it chooses where SteamCMD writes.
#[cfg(target_os = "linux")]
fn prepare_staging(staging: &Path) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    let mut builder = fs::DirBuilder::new();
    builder.mode(0o700);
    let parent = staging.parent().ok_or(ErrorKind::InvalidInput)?;
    match builder.create(parent) {
        Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let meta = fs::symlink_metadata(parent)?;
    if !meta.is_dir()
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.mode() & 0o022 != 0
    {
        return Err(Error::other(format!(
            "`{}` must be a folder of your own that others cannot write to; remove it or \
             change its permissions",
            parent.display()
        )));
    }
    // A leftover from an interrupted run; a link is removed, not followed.
    match fs::remove_dir_all(staging) {
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    builder.create(staging)
}

/// `true` if `item` and every folder from `staging` down to it are real folders, and nothing
/// inside is a link. Workshop wallpapers have none.
fn is_plain_folder_tree(staging: &Path, item: &Path) -> bool {
    let real = |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
    if !item
        .ancestors()
        .take_while(|p| p.starts_with(staging))
        .all(real)
    {
        return false;
    }
    let mut folders = vec![item.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = fs::read_dir(folder) else {
            return false;
        };
        for entry in entries {
            let Ok((entry, kind)) = entry.and_then(|e| Ok((e.path(), e.file_type()?))) else {
                return false;
            };
            if kind.is_symlink() {
                return false;
            }
            if kind.is_dir() {
                folders.push(entry);
            }
        }
    }
    true
}

/// Next to the collection, so the finished folder is moved in one step.
#[cfg(windows)]
fn staging_dir(content_dir: &Path, _private: &Path, id: &str) -> Result<PathBuf, String> {
    let parent = content_dir
        .parent()
        .ok_or("The wallpaper library folder was not found")?;
    Ok(parent.join("frame-staging").join(id))
}

/// In frame-rust's own `0700` folder, which nobody else can change under SteamCMD's feet.
#[cfg(target_os = "linux")]
fn staging_dir(_content_dir: &Path, private: &Path, id: &str) -> Result<PathBuf, String> {
    Ok(private.join("steamcmd-staging").join(id))
}

#[cfg(windows)]
fn move_item(staged: &Path, target: &Path) -> std::io::Result<()> {
    fs::rename(staged, target)
}

/// Moves `staged` to `target`, copying when the library is on another filesystem.
#[cfg(target_os = "linux")]
fn move_item(staged: &Path, target: &Path) -> std::io::Result<()> {
    match fs::rename(staged, target) {
        Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => copy_item(staged, target),
        moved => moved,
    }
}

/// Copies the wallpaper folder `from` into the new folder `target`. Fails if anything, a link
/// included, is already there, and leaves nothing behind when the copy fails.
///
/// Everything below the library is created and removed through folder handles, so renaming the
/// new folder and putting a link in its place redirects nothing. Known limit: someone who can
/// write to the library can always replace finished wallpapers there; what is guaranteed is only
/// that nothing is written or deleted outside it.
#[cfg(target_os = "linux")]
fn copy_item(from: &Path, target: &Path) -> std::io::Result<()> {
    let item = NewItem::create(target)?;
    copy_folder(from, item.folder.as_fd(), true).inspect_err(|_| item.remove())
}

/// The folder a copy is made in, held open together with the library it was created in.
#[cfg(target_os = "linux")]
struct NewItem {
    library: OwnedFd,
    name: std::ffi::OsString,
    folder: OwnedFd,
}

#[cfg(target_os = "linux")]
impl NewItem {
    /// Creates `target` (`0700` until the copy is complete) and opens it.
    fn create(target: &Path) -> std::io::Result<Self> {
        use rustix::fs::{CWD, Mode, fstat, mkdirat};
        let (Some(parent), Some(name)) = (target.parent(), target.file_name()) else {
            return Err(std::io::ErrorKind::InvalidInput.into());
        };
        let library = open_folder(CWD, fs::canonicalize(parent)?.as_os_str())?;
        mkdirat(&library, name, Mode::RWXU)?;
        let folder = open_folder(library.as_fd(), name)?;
        // What was opened may no longer be what was just made.
        if fstat(&folder)?.st_uid != rustix::process::geteuid().as_raw()
            || !names_in(folder.as_fd())?.is_empty()
        {
            return Err(std::io::Error::other("the new folder was replaced"));
        }
        Ok(Self {
            library,
            name: name.to_os_string(),
            folder,
        })
    }

    /// Takes back a failed copy. The folder's name is removed only while it still means the
    /// folder made here, and only when that is empty.
    fn remove(&self) {
        use rustix::fs::{AtFlags, fstat, statat, unlinkat};
        empty_folder(self.folder.as_fd());
        let (Ok(ours), Ok(named)) = (
            fstat(&self.folder),
            statat(&self.library, &self.name, AtFlags::SYMLINK_NOFOLLOW),
        ) else {
            return;
        };
        if (ours.st_dev, ours.st_ino) == (named.st_dev, named.st_ino) {
            let _ = unlinkat(&self.library, &self.name, AtFlags::REMOVEDIR);
        }
    }
}

/// Opens the folder `name` inside `parent`; a link is refused.
#[cfg(target_os = "linux")]
fn open_folder(parent: BorrowedFd<'_>, name: &std::ffi::OsStr) -> std::io::Result<OwnedFd> {
    use rustix::fs::{Mode, OFlags, openat};
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    Ok(openat(parent, name, flags, Mode::empty())?)
}

#[cfg(target_os = "linux")]
fn names_in(folder: BorrowedFd<'_>) -> std::io::Result<Vec<std::ffi::OsString>> {
    use std::os::unix::ffi::OsStrExt;
    let mut names = Vec::new();
    for entry in rustix::fs::Dir::read_from(folder)? {
        let entry = entry?;
        let name = entry.file_name().to_bytes();
        if name != b"." && name != b".." {
            names.push(std::ffi::OsStr::from_bytes(name).to_os_string());
        }
    }
    Ok(names)
}

/// Removes what is inside `folder`, as far as it can, without following any link.
#[cfg(target_os = "linux")]
fn empty_folder(folder: BorrowedFd<'_>) {
    use rustix::fs::{AtFlags, Mode, fchmod, unlinkat};
    // A finished subfolder may already carry a mode without the owner's write bit.
    let _ = fchmod(folder, Mode::RWXU);
    for name in names_in(folder).unwrap_or_default() {
        if unlinkat(folder, &name, AtFlags::empty()).is_ok() {
            continue;
        }
        if let Ok(inner) = open_folder(folder, &name) {
            empty_folder(inner.as_fd());
        }
        let _ = unlinkat(folder, &name, AtFlags::REMOVEDIR);
    }
}

/// Fills the empty folder `to`, then gives it the mode `from` has. In the `top` folder
/// `project.json` comes last: without it a half-copied folder is not listed as a wallpaper.
#[cfg(target_os = "linux")]
fn copy_folder(from: &Path, to: BorrowedFd<'_>, top: bool) -> std::io::Result<()> {
    use rustix::fs::{Mode, fchmod, mkdirat};
    use std::os::unix::fs::PermissionsExt;
    let project = std::ffi::OsStr::new("project.json");
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            mkdirat(to, &name, Mode::RWXU)?;
            copy_folder(&entry.path(), open_folder(to, &name)?.as_fd(), false)?;
        } else if !kind.is_file() {
            return Err(std::io::Error::other("not a plain file or folder"));
        } else if !(top && name == project) {
            copy_file(&entry.path(), to, &name)?;
        }
    }
    if top {
        copy_file(&from.join(project), to, project)?;
    }
    // Some filesystems have no modes to set.
    let mode = fs::metadata(from)?.permissions().mode();
    let _ = fchmod(to, Mode::from_raw_mode(mode & 0o7777));
    Ok(())
}

/// Copies into a file that must not exist yet, so no link is written through.
#[cfg(target_os = "linux")]
fn copy_file(from: &Path, folder: BorrowedFd<'_>, name: &std::ffi::OsStr) -> std::io::Result<()> {
    use rustix::fs::{Mode, OFlags, openat};
    let mut source = File::open(from)?;
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut copy = File::from(openat(folder, name, flags, Mode::from_raw_mode(0o666))?);
    std::io::copy(&mut source, &mut copy).map(drop)
}

fn disk_full(folder: &Path) -> String {
    format!("Not enough free space in `{}`", folder.display())
}

fn run(
    steamcmd: &Path,
    account: &str,
    log_path: &Path,
    staging: &Path,
    id: &str,
    size_bytes: u64,
    on_stage: &mut impl FnMut(&str),
) -> Result<(), String> {
    // Ten minutes plus the time the item needs at 250 KB/s.
    let limit = Duration::from_secs(BASE_WAIT_SECS + size_bytes / 250_000);
    let mut last_error = String::new();
    // Steam gives up on slow items by itself; a new run resumes where it stopped.
    for _ in 0..3 {
        on_stage("connecting");
        let log = create_log(log_path).map_err(|e| format!("Could not write a log: {e}"))?;
        let mut command = Command::new(steamcmd);
        command
            .args([
                "+@NoPromptForPassword",
                "1",
                "+@ShutdownOnFailedCommand",
                "1",
            ])
            .arg("+force_install_dir")
            .arg(staging)
            .args(["+login", account])
            .args(["+workshop_download_item", WALLPAPER_ENGINE_APP, id])
            .arg("+quit")
            .stdin(Stdio::null())
            .stdout(log)
            .stderr(Stdio::null());
        let mut child = spawn(command)?;
        let started = Instant::now();
        let mut downloading = false;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if started.elapsed() < limit => {}
                _ => {
                    #[cfg(target_os = "linux")]
                    kill_group(child.id());
                    let _ = child.kill();
                    let _ = child.wait();
                    #[cfg(target_os = "linux")]
                    forget_group();
                    return Err("Steam took too long to answer".to_string());
                }
            }
            if !downloading && workshop_dir(staging, "downloads").join(id).is_dir() {
                downloading = true;
                on_stage("downloading");
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        #[cfg(target_os = "linux")]
        forget_group();
        let output = fs::read(log_path).unwrap_or_default();
        match read_outcome(&String::from_utf8_lossy(&output), id) {
            Outcome::Done => return Ok(()),
            Outcome::Retry(reason) => last_error = reason,
            Outcome::Failed(reason) => return Err(reason),
            Outcome::DiskFull => return Err(disk_full(staging)),
            Outcome::SessionRefused => {
                *REFUSED_SESSION
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = config_stamp(steamcmd);
                return Err("Your Steam session expired. Sign in again.".to_string());
            }
        }
    }
    Err(last_error)
}

#[cfg(windows)]
fn create_log(path: &Path) -> std::io::Result<File> {
    File::create(path)
}

/// The log names the account, so only the user may read it. A link in its place is not followed.
#[cfg(target_os = "linux")]
fn create_log(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits().cast_signed())
        .open(path)
}

#[cfg(windows)]
fn spawn(mut command: Command) -> Result<Child, String> {
    command
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("Could not start SteamCMD: {e}"))
}

#[cfg(target_os = "linux")]
fn spawn(mut command: Command) -> Result<Child, String> {
    use std::os::unix::process::CommandExt;
    let mut group = GROUP.lock().unwrap_or_else(PoisonError::into_inner);
    if group.1 {
        return Err("frame-rust is quitting".to_string());
    }
    let child = command
        .process_group(0)
        .spawn()
        .map_err(|e| format!("Could not start SteamCMD: {e}"))?;
    group.0 = Some(child.id());
    Ok(child)
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Done,
    Retry(String),
    Failed(String),
    SessionRefused,
    DiskFull,
}

/// Reads SteamCMD's console text. Only the reason is kept: the text also names the account.
fn read_outcome(output: &str, id: &str) -> Outcome {
    if output.contains(&format!("Success. Downloaded item {id} ")) {
        return Outcome::Done;
    }
    if output.contains("Cached credentials not found")
        || ["Expired", "Invalid Password", "Access Denied", "Logged Out"]
            .iter()
            .any(|r| output.contains(&format!("FAILED ({r})")))
    {
        return Outcome::SessionRefused;
    }
    if [
        "No space left",
        "Disk write failure",
        "Not enough disk space",
    ]
    .iter()
    .any(|r| output.contains(r))
    {
        return Outcome::DiskFull;
    }
    if output.contains("Timeout downloading item") {
        return Outcome::Retry("Steam timed out while downloading".to_string());
    }
    if let Some((_, rest)) = output.split_once(&format!("Download item {id} failed (")) {
        let reason = rest.split(')').next().unwrap_or_default();
        return Outcome::Failed(format!("Steam could not download it: {reason}"));
    }
    if let Some((_, rest)) = output.split_once("FAILED (") {
        let reason = rest.split(')').next().unwrap_or_default();
        return Outcome::Failed(format!("Could not connect to Steam: {reason}"));
    }
    // SteamCMD can restart to update itself before doing any work.
    Outcome::Retry("Steam did not finish the download".to_string())
}

fn workshop_dir(staging: &Path, kind: &str) -> PathBuf {
    staging
        .join("steamapps")
        .join("workshop")
        .join(kind)
        .join(WALLPAPER_ENGINE_APP)
}

/// The file that changes when the user signs in again.
#[cfg(windows)]
fn config_path(steamcmd: &Path) -> Option<PathBuf> {
    Some(steamcmd.with_file_name("config").join("config.vdf"))
}

#[cfg(target_os = "linux")]
fn config_path(_steamcmd: &Path) -> Option<PathBuf> {
    account_file()
}

fn config_stamp(steamcmd: &Path) -> Option<SystemTime> {
    fs::metadata(config_path(steamcmd)?).ok()?.modified().ok()
}

#[cfg(windows)]
fn saved_account(steamcmd: &Path) -> Option<String> {
    parse_saved_account(&fs::read_to_string(config_path(steamcmd)?).ok()?)
}

#[cfg(target_os = "linux")]
fn saved_account(steamcmd: &Path) -> Option<String> {
    read_account(&config_path(steamcmd)?)
}

/// The account name in `path`, which has to be a file of its own and not a link.
#[cfg(target_os = "linux")]
fn read_account(path: &Path) -> Option<String> {
    if !fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let name = fs::read_to_string(path).ok()?;
    Some(name.trim().to_string()).filter(|n| is_account_name(n))
}

/// Safe to pass as the argument of `+login`: nothing SteamCMD would read as another command.
fn is_account_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '@'))
}

/// First account of a `config.vdf` that also holds a saved session.
#[cfg(any(windows, test))]
fn parse_saved_account(config: &str) -> Option<String> {
    if !config.contains("\"ConnectCache\"") {
        return None;
    }
    let (_, rest) = config.split_once("\"Accounts\"")?;
    let (_, rest) = rest.split_once('{')?;
    let name = rest.trim_start().strip_prefix('"')?.split('"').next()?;
    is_account_name(name).then(|| name.to_string())
}

fn missing_dependency(item_dir: &Path, content_dir: &Path) -> Option<String> {
    let text = fs::read_to_string(item_dir.join("project.json")).ok()?;
    let project: serde_json::Value =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let id = match project.get("dependency")? {
        serde_json::Value::String(s) => s.trim().to_string(),
        serde_json::Value::Number(n) => n.to_string(),
        _ => return None,
    };
    let is_id = !id.is_empty() && id.chars().all(|c| c.is_ascii_digit());
    (is_id && !content_dir.join(&id).exists()).then_some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_account_needs_a_session_and_a_plain_name() {
        let vdf = |name: &str, cache: &str| {
            format!(
                "\"InstallConfigStore\"\n{{\n\t\"Accounts\"\n\t{{\n\t\t\"{name}\"\n\t\t{{\n\t\t\t\"SteamID\"\t\t\"1\"\n\t\t}}\n\t}}\n{cache}}}\n"
            )
        };
        let cache = "\t\"ConnectCache\"\n\t{\n\t\t\"ab12\"\t\t\"x\"\n\t}\n";
        assert_eq!(
            parse_saved_account(&vdf("some_user", cache)).as_deref(),
            Some("some_user")
        );
        assert_eq!(parse_saved_account(&vdf("some_user", "")), None);
        assert_eq!(parse_saved_account(&vdf("bad +quit", cache)), None);
        assert_eq!(
            parse_saved_account("\"Accounts\"\n{\n}\n\"ConnectCache\"{}"),
            None
        );
    }

    #[test]
    fn console_text_maps_to_outcomes_without_the_account() {
        let ok = "Logging in user 'someone' to Steam Public...OK\nSuccess. Downloaded item 12 to \"x\" (5 bytes) ";
        assert_eq!(read_outcome(ok, "12"), Outcome::Done);
        assert_ne!(read_outcome(ok, "1"), Outcome::Done);
        assert_eq!(
            read_outcome("Logging in user 'someone'...FAILED (Expired)", "12"),
            Outcome::SessionRefused
        );
        assert_eq!(
            read_outcome("Cached credentials not found.\npassword:", "12"),
            Outcome::SessionRefused
        );
        assert!(matches!(
            read_outcome("ERROR! Timeout downloading item 12", "12"),
            Outcome::Retry(_)
        ));
        assert_eq!(
            read_outcome(
                "user 'someone'...OK\nERROR! Download item 12 failed (File Not Found).",
                "12"
            ),
            Outcome::Failed("Steam could not download it: File Not Found".to_string())
        );
        assert_eq!(
            read_outcome("user 'someone'...FAILED (No Connection)", "12"),
            Outcome::Failed("Could not connect to Steam: No Connection".to_string())
        );
    }

    #[test]
    fn dependency_is_reported_only_while_missing() {
        let root = std::env::temp_dir().join(format!("frame-steamcmd-{}", std::process::id()));
        let item = root.join("20");
        fs::create_dir_all(&item).expect("dir");
        fs::write(item.join("project.json"), "\u{feff}{\"dependency\":\"10\"}").expect("json");
        assert_eq!(missing_dependency(&item, &root).as_deref(), Some("10"));
        fs::create_dir_all(root.join("10")).expect("dir");
        assert_eq!(missing_dependency(&item, &root), None);
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "linux")]
    fn fake() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../linux/scripts/fake-steamcmd.sh")
    }

    /// A fresh library and private folder for one test.
    #[cfg(target_os = "linux")]
    fn fake_root(name: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("frame-fake-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let library = root.join("content/431960");
        fs::create_dir_all(&library).expect("library");
        private_dir(&root.join("private")).expect("private");
        (root, library)
    }

    /// One download of `id` with the fake SteamCMD under `root`.
    #[cfg(target_os = "linux")]
    fn fetch_in(root: &Path, id: &str, stages: &mut Vec<String>) -> Result<PathBuf, String> {
        let library = root.join("content/431960");
        fetch(
            &fake(),
            "someone",
            &root.join("private"),
            &library,
            id,
            0,
            &mut |s| stages.push(s.to_string()),
        )
    }

    /// Runs one download of `id` with the fake SteamCMD into a fresh library.
    #[cfg(target_os = "linux")]
    fn fake_fetch(id: &str) -> (PathBuf, Vec<String>, Result<PathBuf, String>) {
        let (root, _) = fake_root(id);
        let mut stages = Vec::new();
        let result = fetch_in(&root, id, &mut stages);
        assert!(
            !root.join("private/steamcmd-staging").join(id).exists(),
            "{id}"
        );
        assert!(!root.join("private").join(LOG_FILE).exists(), "{id}");
        (root, stages, result)
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_link_at_the_staging_folder_is_refused_and_one_at_the_item_folder_not_followed() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let (root, _) = fake_root("planted");
        let victim = root.join("victim");
        fs::create_dir_all(&victim).expect("victim");
        fs::write(victim.join("keep"), "keep").expect("keep");
        let untouched = |victim: &Path| {
            assert_eq!(fs::read_dir(victim).expect("victim").count(), 1);
            assert_eq!(
                fs::read_to_string(victim.join("keep")).expect("keep"),
                "keep"
            );
        };
        let staging = root.join("private/steamcmd-staging");

        symlink(&victim, &staging).expect("link");
        let refused = fetch_in(&root, "1", &mut Vec::new()).unwrap_err();
        assert!(refused.contains("folder of your own"), "{refused}");
        untouched(&victim);
        fs::remove_file(&staging).expect("unlink");

        fs::create_dir(&staging).expect("staging");
        fs::set_permissions(&staging, fs::Permissions::from_mode(0o775)).expect("mode");
        assert!(fetch_in(&root, "1", &mut Vec::new()).is_err());
        fs::set_permissions(&staging, fs::Permissions::from_mode(0o700)).expect("mode");

        symlink(&victim, staging.join("1")).expect("link");
        fetch_in(&root, "1", &mut Vec::new()).expect("downloaded");
        untouched(&victim);
        let _ = fs::remove_dir_all(&root);
    }

    /// A wallpaper folder with nested folders, as SteamCMD leaves it.
    #[cfg(target_os = "linux")]
    fn staged_item(dir: &Path) {
        fs::create_dir_all(dir.join("materials/deep")).expect("dirs");
        fs::write(dir.join("project.json"), "{}").expect("project");
        fs::write(dir.join("scene.pkg"), "pkg").expect("pkg");
        fs::write(dir.join("materials/deep/a.tex"), "tex").expect("tex");
    }

    #[cfg(target_os = "linux")]
    fn assert_copied(dir: &Path) {
        for (file, text) in [
            ("project.json", "{}"),
            ("scene.pkg", "pkg"),
            ("materials/deep/a.tex", "tex"),
        ] {
            assert_eq!(fs::read_to_string(dir.join(file)).expect(file), text);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_copy_takes_nested_folders_and_refuses_what_is_already_there() {
        use std::os::unix::fs::symlink;
        let (root, library) = fake_root("copy");
        let staged = root.join("staged");
        staged_item(&staged);
        copy_item(&staged, &library.join("1")).expect("copy");
        assert_copied(&library.join("1"));

        fs::create_dir(library.join("2")).expect("existing");
        assert!(copy_item(&staged, &library.join("2")).is_err());
        assert_eq!(fs::read_dir(library.join("2")).expect("kept").count(), 0);

        let victim = root.join("victim");
        fs::create_dir(&victim).expect("victim");
        symlink(&victim, library.join("3")).expect("link");
        assert!(copy_item(&staged, &library.join("3")).is_err());
        assert_eq!(fs::read_dir(&victim).expect("victim").count(), 0);
        assert!(
            fs::symlink_metadata(library.join("3"))
                .expect("link")
                .is_symlink()
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_failed_copy_leaves_no_folder_and_never_writes_project_json_early() {
        use std::os::unix::fs::symlink;
        let (root, library) = fake_root("broken");
        let staged = root.join("staged");
        staged_item(&staged);
        symlink("/etc/hostname", staged.join("materials/deep/link")).expect("link");
        assert!(copy_item(&staged, &library.join("1")).is_err());
        assert!(fs::symlink_metadata(library.join("1")).is_err());

        // Without the clean-up: the failure comes before `project.json` is there.
        let partial = NewItem::create(&library.join("2")).expect("partial");
        assert!(copy_folder(&staged, partial.folder.as_fd(), true).is_err());
        assert!(!library.join("2/project.json").exists());
        let _ = fs::remove_dir_all(&root);
    }

    /// A new item whose name was taken over by a link before anything was copied into it.
    #[cfg(target_os = "linux")]
    fn swapped_item(root: &Path, library: &Path) -> (NewItem, PathBuf) {
        let victim = root.join("victim");
        fs::create_dir_all(victim.join("materials")).expect("victim");
        fs::write(victim.join("materials/keep"), "keep").expect("keep");
        let item = NewItem::create(&library.join("1")).expect("item");
        fs::rename(library.join("1"), library.join("moved")).expect("rename");
        std::os::unix::fs::symlink(&victim, library.join("1")).expect("link");
        (item, victim)
    }

    #[cfg(target_os = "linux")]
    fn assert_untouched(victim: &Path, library: &Path) {
        assert_eq!(fs::read_dir(victim).expect("victim").count(), 1);
        assert_eq!(
            fs::read_dir(victim.join("materials"))
                .expect("inner")
                .count(),
            1
        );
        assert_eq!(
            fs::read_to_string(victim.join("materials/keep")).expect("keep"),
            "keep"
        );
        assert!(
            fs::symlink_metadata(library.join("1"))
                .expect("link")
                .is_symlink()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_link_swapped_in_for_the_new_folder_is_neither_written_nor_cleaned_through() {
        let (root, library) = fake_root("swapped");
        let staged = root.join("staged");
        staged_item(&staged);
        let (item, victim) = swapped_item(&root, &library);
        copy_folder(&staged, item.folder.as_fd(), true).expect("copy");
        assert_untouched(&victim, &library);
        assert_copied(&library.join("moved"));

        item.remove();
        assert_untouched(&victim, &library);
        assert_eq!(
            fs::read_dir(library.join("moved")).expect("moved").count(),
            0
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn copied_folders_get_the_modes_of_the_staged_ones() {
        use std::os::unix::fs::PermissionsExt;
        let (root, library) = fake_root("modes");
        let staged = root.join("staged");
        staged_item(&staged);
        let set = |p: &Path, mode| {
            fs::set_permissions(p, fs::Permissions::from_mode(mode)).expect("mode");
        };
        set(&staged, 0o775);
        set(&staged.join("materials"), 0o750);
        set(&staged.join("materials/deep"), 0o755);
        copy_item(&staged, &library.join("1")).expect("copy");
        for (folder, mode) in [("", 0o775), ("materials", 0o750), ("materials/deep", 0o755)] {
            let meta = fs::metadata(library.join("1").join(folder)).expect("meta");
            assert_eq!(meta.permissions().mode() & 0o7777, mode, "{folder}");
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_item_moves_to_another_filesystem() {
        use std::os::unix::fs::MetadataExt;
        let name = format!("frame-cross-{}", std::process::id());
        let (near, far) = (
            std::env::temp_dir().join(&name),
            Path::new("/dev/shm").join(&name),
        );
        let device = |p: &Path| fs::metadata(p).map(|m| m.dev()).ok();
        let shm = device(Path::new("/dev/shm"));
        if shm.is_none() || shm == device(&std::env::temp_dir()) {
            return;
        }
        let _ = fs::remove_dir_all(&far);
        staged_item(&near);
        fs::create_dir_all(&far).expect("far");
        let renamed = fs::rename(&near, far.join("1")).expect_err("another filesystem");
        assert_eq!(renamed.kind(), std::io::ErrorKind::CrossesDevices);
        move_item(&near, &far.join("1")).expect("moved");
        assert_copied(&far.join("1"));
        let _ = fs::remove_dir_all(&near);
        let _ = fs::remove_dir_all(&far);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_full_disk_names_the_folder() {
        assert_eq!(
            read_outcome("ERROR! Download item 9 failed (Disk write failure).", "9"),
            Outcome::DiskFull
        );
        assert_eq!(
            disk_full(Path::new("/data/steamcmd-staging/9")),
            "Not enough free space in `/data/steamcmd-staging/9`"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_new_staging_folder_is_closed_to_others() {
        use std::os::unix::fs::PermissionsExt;
        let (root, _) = fake_root("closed");
        let staging = root.join("private/steamcmd-staging/5");
        prepare_staging(&staging).expect("staging");
        for dir in [staging.as_path(), staging.parent().expect("parent")] {
            let mode = fs::metadata(dir).expect("meta").permissions().mode();
            assert_eq!(mode & 0o777, 0o700, "{}", dir.display());
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_link_at_the_log_is_not_written_through() {
        use std::os::unix::fs::symlink;
        let (root, library) = fake_root("log");
        let victim = root.join("victim");
        fs::write(&victim, "keep").expect("victim");
        symlink(&victim, root.join("private").join(LOG_FILE)).expect("link");
        let refused = fetch_in(&root, "1", &mut Vec::new()).unwrap_err();
        assert!(refused.starts_with("Could not write a log"), "{refused}");
        assert_eq!(fs::read_to_string(&victim).expect("victim"), "keep");
        assert_eq!(fs::read_dir(library).expect("library").count(), 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_download_is_moved_into_the_library_also_after_a_timeout() {
        for id in ["1", "7"] {
            let (root, stages, result) = fake_fetch(id);
            let item = result.expect("downloaded");
            assert_eq!(item, root.join("content/431960").join(id));
            assert!(item.join("project.json").is_file());
            assert_eq!(stages.last().map(String::as_str), Some("saving"));
            let again = fetch_in(&root, id, &mut Vec::new());
            assert!(again.unwrap_err().contains("already exists"));
            let _ = fs::remove_dir_all(&root);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn failures_leave_the_library_empty_and_do_not_name_the_account() {
        for (id, message) in [
            ("2", "Your Steam session expired. Sign in again."),
            ("3", "Steam could not download it: File Not Found"),
            ("5", "Steam did not finish the download"),
            ("6", "Steam sent something that is not a wallpaper"),
            // Content with a link that leads out of its folder.
            ("8", "Steam sent something that is not a wallpaper"),
        ] {
            let (root, _, result) = fake_fetch(id);
            assert_eq!(result.unwrap_err(), message);
            assert_eq!(
                fs::read_dir(root.join("content/431960")).unwrap().count(),
                0
            );
            let _ = fs::remove_dir_all(&root);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_hung_steamcmd_is_stopped_with_its_children() {
        let started = Instant::now();
        let (root, _, result) = fake_fetch("4");
        assert_eq!(result.unwrap_err(), "Steam took too long to answer");
        assert!(started.elapsed() < Duration::from_secs(20));
        let pid = fs::read_to_string(root.join("private/steamcmd-staging/4.pid")).expect("pid");
        // Gone, or a zombie until its new parent reaps it.
        std::thread::sleep(Duration::from_millis(200));
        let stat = fs::read_to_string(format!("/proc/{}/stat", pid.trim())).unwrap_or_default();
        assert!(stat.is_empty() || stat.contains(") Z "), "{stat}");
        // `stop_running` must not find it either: the number may belong to another program by now.
        let group =
            fs::read_to_string(root.join("private/steamcmd-staging/4.group")).expect("group");
        let kept = GROUP.lock().unwrap_or_else(PoisonError::into_inner).0;
        assert_ne!(
            kept.map(|pid| pid.to_string()).as_deref(),
            Some(group.trim())
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_sign_in_script_saves_the_account_only_after_success() {
        use std::io::Write;
        let saved = std::env::temp_dir().join(format!("frame-account-{}", std::process::id()));
        for (typed, kept) in [
            ("some_user\n\n", Some("some_user\n")),
            ("wrong\n\n", None),
            ("x +quit\n\n", None),
            ("+quit\n\n", None),
            ("$(id)\n\n", None),
            ("\n\n", None),
        ] {
            let _ = fs::remove_file(&saved);
            // `env` stands in for a terminal: it runs the rest of its arguments.
            let mut child = sign_in_command(Path::new("/usr/bin/env"), &[], &fake(), &saved)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()
                .expect("sh");
            let mut stdin = child.stdin.take().expect("stdin");
            stdin.write_all(typed.as_bytes()).expect("type");
            drop(stdin);
            child.wait().expect("wait");
            assert_eq!(fs::read_to_string(&saved).ok().as_deref(), kept, "{typed}");
        }
        let _ = fs::remove_file(&saved);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn signing_in_runs_no_script_file_and_survives_odd_paths() {
        use std::io::Write;
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = std::env::temp_dir().join(format!("frame sign'in \"$x {}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("dir");
        let steamcmd = root.join("steam cmd' \";.sh");
        symlink(fake(), &steamcmd).expect("link");
        // A link planted where the account name goes, and what it points to.
        let victim = root.join("victim");
        fs::write(&victim, "keep").expect("victim");
        let saved = root.join(ACCOUNT_FILE);
        symlink(&victim, &saved).expect("link");
        assert_eq!(read_account(&saved), None);

        let mut command = sign_in_command(Path::new("/usr/bin/env"), &[], &steamcmd, &saved);
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args[..2], ["/bin/sh", "-c"]);
        assert_eq!(args[2], SIGN_IN_SCRIPT);
        assert_eq!(args[4..], [steamcmd.as_os_str(), saved.as_os_str()]);

        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .expect("sh");
        let mut stdin = child.stdin.take().expect("stdin");
        stdin.write_all(b"some_user\n\n").expect("type");
        drop(stdin);
        child.wait().expect("wait");

        assert_eq!(fs::read_to_string(&victim).expect("victim"), "keep");
        let meta = fs::symlink_metadata(&saved).expect("saved");
        assert!(meta.is_file());
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        assert_eq!(read_account(&saved).as_deref(), Some("some_user"));
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_data_folder_is_private_and_never_under_the_temporary_folder() {
        use std::os::unix::fs::PermissionsExt;
        assert!(data_dir(None).is_err());
        assert_eq!(
            data_dir(Some("/home/u/.local/share".into())),
            Ok(PathBuf::from("/home/u/.local/share/frame-rust"))
        );
        let root = std::env::temp_dir().join(format!("frame-private-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("frame-rust");
        let mode = |p: &Path| fs::metadata(p).expect("meta").permissions().mode() & 0o777;
        private_dir(&dir).expect("create");
        assert_eq!(mode(&dir), 0o700);
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).expect("open up");
        private_dir(&dir).expect("close");
        assert_eq!(mode(&dir), 0o700);
        drop(create_log(&dir.join("log")).expect("log"));
        assert_eq!(mode(&dir.join("log")), 0o600);
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn steamcmd_is_looked_for_on_path_then_where_packages_put_it() {
        let found = candidates("relative:/opt/bin".as_ref(), Some(Path::new("/home/u")));
        assert_eq!(found[0], Path::new("/opt/bin/steamcmd"));
        assert_eq!(found[1], Path::new("/opt/bin/steamcmd.sh"));
        assert!(found.iter().all(|p| p.is_absolute()));
        assert!(found.contains(&PathBuf::from("/usr/games/steamcmd")));
        assert!(found.contains(&PathBuf::from(
            "/home/u/.local/share/Steam/steamcmd/steamcmd.sh"
        )));
        let relative = candidates(".:bin:".as_ref(), Some(Path::new("home")));
        assert!(relative.iter().all(|p| p.is_absolute()), "{relative:?}");
        assert!(!is_program(Path::new("/etc/hostname")));
        assert!(is_program(&fake()));
    }

    #[test]
    fn account_names_cannot_be_read_as_commands() {
        assert!(is_account_name("some_user.1@x-y"));
        for name in ["", "+quit", "-x", "a b", "a\"b", "a;b", "a\nb"] {
            assert!(!is_account_name(name), "{name:?}");
        }
    }

    /// `FRAME_RUST_STEAMCMD=... FRAME_TEST_ITEM=<id> cargo test -p frame-ui -- --ignored steamcmd`
    #[test]
    #[ignore = "downloads from Steam with a signed-in SteamCMD"]
    fn downloads_a_real_item() {
        let id = std::env::var("FRAME_TEST_ITEM").expect("item");
        let steamcmd = locate().expect("steamcmd");
        assert_eq!(status(), "ready");
        let library = steamcmd.with_file_name("frame-test-library");
        fs::create_dir_all(&library).expect("library");
        let mut stages = Vec::new();
        let result = download_item(&library, &id, 0, |s| stages.push(s.to_string()));
        println!("stages={stages:?} result={result:?}");
        let dir = result.expect("download");
        assert!(dir.join("project.json").is_file());
        assert_eq!(stages.first().map(String::as_str), Some("connecting"));
        assert_eq!(stages.last().map(String::as_str), Some("saving"));
        assert!(!steamcmd.with_file_name("frame-staging").join(&id).exists());
        assert!(download_item(&library, &id, 0, |_| {}).is_err());
        assert!(download_item(&library, "1", 0, |_| {}).is_err());
    }
}
