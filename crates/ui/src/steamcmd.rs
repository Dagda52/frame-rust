//! Workshop downloads through Valve's SteamCMD, for PCs where the Steam client no longer has
//! Wallpaper Engine installed. The account still has to own it.
//!
//! frame-rust never handles a password: the user signs in once in SteamCMD's own window and later
//! runs reuse the session SteamCMD saved.
//!
//! On Linux the window is a terminal emulator, and frame-rust remembers the account name typed
//! there instead of reading SteamCMD's `config.vdf`, whose place differs between packages.

use std::fs::{self, File};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

const WALLPAPER_ENGINE_APP: &str = "431960";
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
    let _running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
    let installed = fetch(
        &steamcmd,
        &account,
        content_dir,
        id,
        size_bytes,
        &mut on_stage,
    )?;
    // Presets only carry settings and need their base wallpaper.
    if let Some(base) = missing_dependency(&installed, content_dir) {
        fetch(&steamcmd, &account, content_dir, &base, 0, &mut on_stage)
            .map_err(|e| format!("Downloaded, but its base wallpaper {base} failed: {e}"))?;
    }
    Ok(installed)
}

fn fetch(
    steamcmd: &Path,
    account: &str,
    content_dir: &Path,
    id: &str,
    size_bytes: u64,
    on_stage: &mut impl FnMut(&str),
) -> Result<PathBuf, String> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
        return Err(format!("invalid Steam Workshop ID `{id}`"));
    }
    let target = content_dir.join(id);
    if target.exists() {
        return Err(format!("{} already exists", target.display()));
    }
    // Next to the collection, so the finished folder is moved in one step. Kept out of the
    // collection itself, which is scanned for wallpapers.
    let staging = staging_dir(content_dir, id)?;
    let _ = fs::remove_dir_all(&staging);
    // The last step fails on a folder that is still there, which someone else may control.
    staging
        .parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| fs::create_dir(&staging))
        .map_err(|e| format!("Could not create a download folder: {e}"))?;
    let result = run(steamcmd, account, &staging, id, size_bytes, on_stage).and_then(|()| {
        on_stage("saving");
        let staged = workshop_dir(&staging, "content").join(id);
        if !staged.join("project.json").is_file() {
            return Err("Steam sent something that is not a wallpaper".to_string());
        }
        fs::rename(&staged, &target)
            .map_err(|e| format!("Could not move it into your library: {e}"))
    });
    let _ = fs::remove_dir_all(&staging);
    result.map(|()| target)
}

fn staging_dir(content_dir: &Path, id: &str) -> Result<PathBuf, String> {
    // A collection that is a link to another disk is moved into where it really is. Windows
    // keeps the path as written: SteamCMD does not take `\\?\` paths.
    #[cfg(target_os = "linux")]
    let content_dir = &fs::canonicalize(content_dir)
        .map_err(|e| format!("The wallpaper library folder was not found: {e}"))?;
    let parent = content_dir
        .parent()
        .ok_or("The wallpaper library folder was not found")?;
    Ok(parent.join("frame-staging").join(id))
}

fn run(
    steamcmd: &Path,
    account: &str,
    staging: &Path,
    id: &str,
    size_bytes: u64,
    on_stage: &mut impl FnMut(&str),
) -> Result<(), String> {
    let log_path = staging.join("steamcmd-output.txt");
    // Ten minutes plus the time the item needs at 250 KB/s.
    let limit = Duration::from_secs(BASE_WAIT_SECS + size_bytes / 250_000);
    let mut last_error = String::new();
    // Steam gives up on slow items by itself; a new run resumes where it stopped.
    for _ in 0..3 {
        on_stage("connecting");
        let log = create_log(&log_path).map_err(|e| format!("Could not write a log: {e}"))?;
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
        {
            GROUP.lock().unwrap_or_else(PoisonError::into_inner).0 = None;
        }
        let output = fs::read(&log_path).unwrap_or_default();
        match read_outcome(&String::from_utf8_lossy(&output), id) {
            Outcome::Done => return Ok(()),
            Outcome::Retry(reason) => last_error = reason,
            Outcome::Failed(reason) => return Err(reason),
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

/// The log names the account, so only the user may read it.
#[cfg(target_os = "linux")]
fn create_log(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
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

    /// Runs one download of `id` with the fake SteamCMD into a fresh library.
    #[cfg(target_os = "linux")]
    fn fake_fetch(id: &str) -> (PathBuf, Vec<String>, Result<PathBuf, String>) {
        let root = std::env::temp_dir().join(format!("frame-fake-{id}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let library = root.join("content/431960");
        fs::create_dir_all(&library).expect("library");
        let mut stages = Vec::new();
        let result = fetch(&fake(), "someone", &library, id, 0, &mut |s| {
            stages.push(s.to_string());
        });
        assert!(
            !root.join("content/frame-staging").join(id).exists(),
            "{id}"
        );
        (root, stages, result)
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
            let again = fetch(
                &fake(),
                "someone",
                item.parent().unwrap(),
                id,
                0,
                &mut |_| {},
            );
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
        let pid = fs::read_to_string(root.join("content/frame-staging/4.pid")).expect("pid");
        // Gone, or a zombie until its new parent reaps it.
        std::thread::sleep(Duration::from_millis(200));
        let stat = fs::read_to_string(format!("/proc/{}/stat", pid.trim())).unwrap_or_default();
        assert!(stat.is_empty() || stat.contains(") Z "), "{stat}");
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
