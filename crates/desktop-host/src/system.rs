//! Checks of the Windows libraries frame-rust depends on.

use windows::Win32::System::Diagnostics::Debug::{
    GetErrorMode, SEM_FAILCRITICALERRORS, SetErrorMode, THREAD_ERROR_MODE,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{HSTRING, Owned, PCSTR, s};

/// The function of Vulkan 1.1 that the video library imports and older loaders lack (#167).
const VULKAN_1_1_SYMBOL: PCSTR = s!("vkGetPhysicalDeviceProperties2");

/// Stops Windows from showing its own "entry point not found" box when a library cannot be
/// loaded. The load then just fails, and the caller reports it in words a user can act on.
pub fn suppress_loader_error_dialogs() {
    // SAFETY: reads and writes the error mode of this process only; no pointers are involved.
    unsafe {
        SetErrorMode(THREAD_ERROR_MODE(GetErrorMode()) | SEM_FAILCRITICALERRORS);
    }
}

/// `true` when the system's `vulkan-1.dll` is missing or too old for the video library, which
/// usually means an old graphics driver.
#[must_use]
pub fn vulkan_is_outdated() -> bool {
    system_library_lacks("vulkan-1.dll", VULKAN_1_1_SYMBOL)
}

/// Whether `name` in System32 cannot be loaded or does not export `symbol`.
fn system_library_lacks(name: &str, symbol: PCSTR) -> bool {
    // SAFETY: the name is a NUL-terminated wide string that lives for the call, and only
    // libraries in System32 are searched.
    let loaded =
        unsafe { LoadLibraryExW(&HSTRING::from(name), None, LOAD_LIBRARY_SEARCH_SYSTEM32) };
    let Ok(module) = loaded else {
        return true;
    };
    // SAFETY: `module` was just loaded and is owned here; `Owned` frees it exactly once.
    let module = unsafe { Owned::new(module) };
    // SAFETY: `module` stays loaded for the call and `symbol` is NUL-terminated.
    unsafe { GetProcAddress(*module, symbol) }.is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_library_is_judged_by_what_it_exports() {
        assert!(!system_library_lacks("kernel32.dll", s!("CreateFileW")));
        assert!(system_library_lacks("kernel32.dll", VULKAN_1_1_SYMBOL));
        assert!(system_library_lacks(
            "frame-rust-no-such.dll",
            s!("CreateFileW")
        ));
    }
}
