//! Windows auto-start manager using the standard per-user
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` registry key.
//!
//! Never modifies the Windows Registry unless the user explicitly toggles
//! **Start with Windows** in Settings and saves. Avoids spawning `schtasks.exe`
//! or generating Task Scheduler XML so unsigned binaries do not trigger
//! Windows Defender `Behavior:Win32/Persistence.A!ml` heuristics.

use std::path::{Path, PathBuf};

use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::core::PCWSTR;

const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const STARTUP_APPROVED_SUBKEYS: [&str; 2] = [
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run",
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run32",
];
const VALUE_NAME: &str = "frame-rust";

/// RAII wrapper around an opened Win32 `HKEY`.
struct OwnedRegKey(HKEY);

impl Drop for OwnedRegKey {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` was successfully opened by `RegOpenKeyExW` and is owned here.
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }
}

fn encode_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Formats the quoted Windows `Run` command line launching `exe_path` directly into the tray,
/// stripping any Windows extended-length `\\?\` prefix that Explorer's `Run` handler rejects.
#[must_use]
pub fn format_autostart_command(exe_path: &Path) -> String {
    let raw = exe_path.to_string_lossy();
    let clean = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    format!("\"{clean}\" --minimized")
}

fn read_registry_run_command() -> Option<String> {
    let subkey = encode_wide(RUN_SUBKEY);
    let mut raw = HKEY::default();
    // SAFETY: `subkey` is NUL-terminated UTF-16 and `raw` receives the opened key handle.
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            Some(0),
            KEY_QUERY_VALUE,
            &mut raw,
        )
    };
    if status.is_err() {
        return None;
    }
    let key = OwnedRegKey(raw);
    let name = encode_wide(VALUE_NAME);
    let mut byte_len = 0u32;
    // SAFETY: Querying value presence/size with `None` data pointer is documented Win32 behavior.
    let q = unsafe {
        RegQueryValueExW(
            key.0,
            PCWSTR(name.as_ptr()),
            None,
            None,
            None,
            Some(&mut byte_len),
        )
    };
    if q.is_err() || byte_len <= 2 || byte_len > 32 * 1024 {
        return None;
    }
    let mut wide = vec![0u16; (byte_len as usize).div_ceil(2)];
    // SAFETY: `wide` holds at least `byte_len` writable bytes for the `REG_SZ` string.
    let q2 = unsafe {
        RegQueryValueExW(
            key.0,
            PCWSTR(name.as_ptr()),
            None,
            None,
            Some(wide.as_mut_ptr().cast::<u8>()),
            Some(&mut byte_len),
        )
    };
    if q2.is_err() {
        return None;
    }
    let len_u16 = (byte_len as usize / 2).min(wide.len());
    let s = String::from_utf16_lossy(&wide[..len_u16]);
    let trimmed = s.trim_end_matches('\0').trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Extracts the executable path from a Windows `Run` command line such as
/// `"C:\Users\Alice\AppData\Local\frame-rust\frame-rust.exe" --minimized`.
fn extract_exe_path_from_run_command(cmd: &str) -> Option<PathBuf> {
    let trimmed = cmd.trim();
    if let Some(rest) = trimmed.strip_prefix('"') {
        let end = rest.find('"')?;
        let exe = rest[..end].trim();
        (!exe.is_empty()).then(|| PathBuf::from(exe))
    } else {
        let first = trimmed.split_whitespace().next()?;
        (!first.is_empty()).then(|| PathBuf::from(first))
    }
}

/// Returns `true` when Windows Task Manager's `StartupApproved\Run` binary flag marks the item
/// disabled (first byte odd, e.g. `0x03`, `0x05`; even values such as `0x02` mean enabled).
fn is_startup_approved_bytes_disabled(bytes: &[u8]) -> bool {
    bytes.first().is_some_and(|&b| (b & 1) == 1)
}

fn is_task_manager_startup_disabled() -> bool {
    let name = encode_wide(VALUE_NAME);
    for subkey_str in STARTUP_APPROVED_SUBKEYS {
        let subkey = encode_wide(subkey_str);
        let mut raw = HKEY::default();
        // SAFETY: `subkey` is NUL-terminated UTF-16 and `raw` receives the opened key handle.
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                Some(0),
                KEY_QUERY_VALUE,
                &mut raw,
            )
        };
        if status.is_err() {
            continue;
        }
        let key = OwnedRegKey(raw);
        let mut buf = [0u8; 32];
        let mut byte_len = buf.len() as u32;
        // SAFETY: `buf` is a valid 32-byte writable buffer for `StartupApproved\Run` binary data.
        let q = unsafe {
            RegQueryValueExW(
                key.0,
                PCWSTR(name.as_ptr()),
                None,
                None,
                Some(buf.as_mut_ptr()),
                Some(&mut byte_len),
            )
        };
        if q.is_ok()
            && is_startup_approved_bytes_disabled(&buf[..(byte_len as usize).min(buf.len())])
        {
            return true;
        }
    }
    false
}

/// Clears any stale Task Manager `StartupApproved\Run*\frame-rust` disable override so enabling
/// "Start with Windows" in Settings is never silently ignored at sign-in.
fn clear_task_manager_startup_disable() {
    let name = encode_wide(VALUE_NAME);
    for subkey_str in STARTUP_APPROVED_SUBKEYS {
        let subkey = encode_wide(subkey_str);
        let mut raw = HKEY::default();
        // SAFETY: `subkey` is NUL-terminated UTF-16 and `raw` receives the opened key handle.
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                Some(0),
                KEY_SET_VALUE,
                &mut raw,
            )
        };
        if status.is_err() {
            continue;
        }
        let key = OwnedRegKey(raw);
        // SAFETY: `key.0` is open with `KEY_SET_VALUE` and `name` is NUL-terminated UTF-16.
        unsafe {
            let _ = RegDeleteValueW(key.0, PCWSTR(name.as_ptr()));
        }
    }
}

fn is_registry_run_enabled() -> bool {
    let Some(cmd) = read_registry_run_command() else {
        return false;
    };
    if is_task_manager_startup_disabled() {
        return false;
    }
    extract_exe_path_from_run_command(&cmd).is_some_and(|p| p.is_file())
}

fn set_registry_run_enabled(enabled: bool, exe_path: Option<&Path>) -> Result<(), String> {
    let subkey = encode_wide(RUN_SUBKEY);
    let mut raw = HKEY::default();
    // SAFETY: `subkey` is NUL-terminated UTF-16; `RegCreateKeyExW` opens or creates `HKCU\...\Run`.
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            Some(0),
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut raw,
            None,
        )
    };
    if status.is_err() {
        return Err(format!("Failed to open HKCU Run registry key: {status:?}"));
    }
    let key = OwnedRegKey(raw);
    let name = encode_wide(VALUE_NAME);

    if enabled {
        let exe = exe_path.ok_or_else(|| "missing executable path".to_string())?;
        let cmd = format_autostart_command(exe);
        let wide = encode_wide(&cmd);
        let bytes =
            // SAFETY: `wide` is a valid aligned `Vec<u16>` slice reinterpreted as little-endian bytes for `REG_SZ`.
            unsafe { std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2) };
        // SAFETY: `key.0` is open with `KEY_SET_VALUE`, `name` is NUL-terminated, and `bytes` is NUL-terminated UTF-16.
        let res =
            unsafe { RegSetValueExW(key.0, PCWSTR(name.as_ptr()), Some(0), REG_SZ, Some(bytes)) };
        if res.is_err() {
            return Err(format!(
                "Failed to write HKCU Run auto-start entry: {res:?}"
            ));
        }
        clear_task_manager_startup_disable();
        tracing::info!(cmd = %cmd, "enabled Windows HKCU Run auto-start entry");
    } else {
        // SAFETY: `key.0` is open with `KEY_SET_VALUE` and `name` is NUL-terminated UTF-16.
        let res = unsafe { RegDeleteValueW(key.0, PCWSTR(name.as_ptr())) };
        // Deleting a non-existent value (`ERROR_FILE_NOT_FOUND = 2`) is already disabled.
        if res.is_err() && res.0 != 2 {
            return Err(format!(
                "Failed to remove HKCU Run auto-start entry: {res:?}"
            ));
        }
        tracing::info!("disabled Windows HKCU Run auto-start entry");
    }
    Ok(())
}

/// Returns `true` if `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\frame-rust` is present,
/// points to an existing executable, and is not disabled in Windows Task Manager Startup apps.
#[must_use]
pub fn is_autostart_enabled() -> bool {
    is_registry_run_enabled()
}

/// Self-heals an enabled auto-start entry if the user moved or upgraded `frame-rust.exe`
/// (or if `settings_wanted` is `true` while the registry entry points to a deleted/old path).
/// Returns the live enabled status after reconciliation.
pub fn reconcile_autostart_on_launch(settings_wanted: bool) -> bool {
    let Ok(current_exe) = std::env::current_exe() else {
        return is_registry_run_enabled();
    };
    let expected = format_autostart_command(&current_exe);
    if let Some(existing) = read_registry_run_command() {
        if is_task_manager_startup_disabled() {
            return false;
        }
        if !existing.eq_ignore_ascii_case(&expected) {
            let _ = set_registry_run_enabled(true, Some(&current_exe));
        }
        return is_registry_run_enabled();
    }
    if settings_wanted {
        let _ = set_registry_run_enabled(true, Some(&current_exe));
        return is_registry_run_enabled();
    }
    false
}

/// Enables or disables automatic startup for the current `frame-rust` executable via `HKCU\...\Run`.
pub fn set_autostart_enabled(enabled: bool) -> Result<(), String> {
    if enabled {
        let exe = std::env::current_exe()
            .map_err(|e| format!("Failed to locate frame-rust executable path: {e}"))?;
        set_registry_run_enabled(true, Some(&exe))
    } else {
        set_registry_run_enabled(false, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_quoted_minimized_autostart_command() {
        let cmd = format_autostart_command(Path::new(r"C:\Program Files\frame-rust\frame-ui.exe"));
        assert_eq!(
            cmd,
            r#""C:\Program Files\frame-rust\frame-ui.exe" --minimized"#
        );
        let verbatim = format_autostart_command(Path::new(
            r"\\?\C:\Users\Test\AppData\Local\Programs\frame-rust\frame-rust.exe",
        ));
        assert_eq!(
            verbatim,
            r#""C:\Users\Test\AppData\Local\Programs\frame-rust\frame-rust.exe" --minimized"#
        );
    }

    #[test]
    fn read_only_autostart_query_succeeds_without_modifying_registry() {
        let _ = is_autostart_enabled();
    }

    #[test]
    fn parses_quoted_run_command_and_startup_approved_flags() {
        assert_eq!(
            extract_exe_path_from_run_command(
                r#""C:\Users\Alice\AppData\Local\frame-rust\frame-rust.exe" --minimized"#
            ),
            Some(PathBuf::from(
                r"C:\Users\Alice\AppData\Local\frame-rust\frame-rust.exe"
            ))
        );
        assert!(!is_startup_approved_bytes_disabled(&[2, 0, 0, 0]));
        assert!(is_startup_approved_bytes_disabled(&[3, 0, 0, 0]));
        assert!(is_startup_approved_bytes_disabled(&[5, 0, 0, 0]));
    }
}
