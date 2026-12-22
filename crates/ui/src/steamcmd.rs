//! Workshop downloads through Valve's SteamCMD, for PCs where the Steam client no longer has
//! Wallpaper Engine installed. The account still has to own it.
//!
//! frame-rust never handles a password: the user signs in once in SteamCMD's own window and later
//! runs reuse the session SteamCMD saved.

use std::fs::{self, File};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

const WALLPAPER_ENGINE_APP: &str = "431960";
/// Asks for the account name, then hands over to SteamCMD for the password and Steam Guard.
const SIGN_IN_SCRIPT: &str = "@echo off\r\n\
title Sign in to Steam\r\n\
echo Type your Steam account name. SteamCMD then asks for the password (it stays hidden while you\r\n\
echo type) and for Steam Guard. frame-rust never sees either of them.\r\n\
echo.\r\n\
set /p \"ACCOUNT=Account name: \"\r\n\
\"%~dp0steamcmd.exe\" +login \"%ACCOUNT%\" +quit\r\n\
echo.\r\n\
pause\r\n";
const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// SteamCMD locks its own folder, so downloads run one at a time.
static RUNNING: Mutex<()> = Mutex::new(());
/// `config.vdf` timestamp when Steam last refused the saved session.
static REFUSED_SESSION: Mutex<Option<SystemTime>> = Mutex::new(None);

/// Finds `steamcmd\steamcmd.exe` inside or next to the folder of the running executable, or where
/// the `FRAME_RUST_STEAMCMD` environment variable points.
#[must_use]
pub fn locate() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("FRAME_RUST_STEAMCMD").map(PathBuf::from) {
        return path.is_file().then_some(path);
    }
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    [Some(dir), dir.parent()]
        .into_iter()
        .flatten()
        .map(|d| d.join("steamcmd").join("steamcmd.exe"))
        .find(|p| p.is_file())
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
    // Same drive as the collection, so the finished folder is moved in one step. Kept out of the
    // collection because Steam's own bookkeeping file there would mark it as managed by Steam.
    let staging = steamcmd.with_file_name("frame-staging").join(id);
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(|e| format!("Could not create a download folder: {e}"))?;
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
    let limit = Duration::from_secs(600 + size_bytes / 250_000);
    let mut last_error = String::new();
    // Steam gives up on slow items by itself; a new run resumes where it stopped.
    for _ in 0..3 {
        on_stage("connecting");
        let log = File::create(&log_path).map_err(|e| format!("Could not write a log: {e}"))?;
        let mut child = Command::new(steamcmd)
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
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(log)
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Could not start SteamCMD: {e}"))?;
        let started = Instant::now();
        let mut downloading = false;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if started.elapsed() < limit => {}
                _ => {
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

fn config_path(steamcmd: &Path) -> PathBuf {
    steamcmd.with_file_name("config").join("config.vdf")
}

fn config_stamp(steamcmd: &Path) -> Option<SystemTime> {
    fs::metadata(config_path(steamcmd)).ok()?.modified().ok()
}

fn saved_account(steamcmd: &Path) -> Option<String> {
    parse_saved_account(&fs::read_to_string(config_path(steamcmd)).ok()?)
}

/// First account of a `config.vdf` that also holds a saved session.
fn parse_saved_account(config: &str) -> Option<String> {
    if !config.contains("\"ConnectCache\"") {
        return None;
    }
    let (_, rest) = config.split_once("\"Accounts\"")?;
    let (_, rest) = rest.split_once('{')?;
    let name = rest.trim_start().strip_prefix('"')?.split('"').next()?;
    let valid = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '@'));
    valid.then(|| name.to_string())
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
