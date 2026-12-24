//! RAII wrappers for Win32 handles so OS resources cannot leak.

use std::os::windows::io::AsRawHandle;
use std::sync::mpsc;
use std::thread::JoinHandle;

use windows::Win32::Foundation::{
    CloseHandle, HANDLE, HINSTANCE, HWND, LPARAM, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Graphics::Gdi::{DeleteObject, HBRUSH, HDC, HGDIOBJ, ReleaseDC};
use windows::Win32::System::Power::{HPOWERNOTIFY, UnregisterPowerSettingNotification};
use windows::Win32::System::RemoteDesktop::WTSUnRegisterSessionNotification;
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, GetCurrentThreadId,
    SetWaitableTimer, TIMER_ALL_ACCESS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, DispatchMessageW, GetMessageW, IsWindow, MSG, MWMO_NONE,
    MsgWaitForMultipleObjectsEx, PM_NOREMOVE, PM_QS_SENDMESSAGE, PeekMessageW, PostThreadMessageW,
    QS_SENDMESSAGE, UnregisterClassW, WM_QUIT,
};
use windows::core::PCWSTR;

use crate::error::{DesktopHostError, Result};

/// Owns a high resolution waitable timer (Windows 10 1803 and later).
#[derive(Debug)]
pub(crate) struct FrameTimer(HANDLE);

impl FrameTimer {
    /// Returns `None` where the system has no high resolution timers.
    pub(crate) fn new() -> Option<Self> {
        // SAFETY: No attributes and no name; the handle is closed by `Drop`.
        unsafe {
            CreateWaitableTimerExW(
                None,
                PCWSTR::null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
        }
        .ok()
        .map(Self)
    }

    /// Signals the timer once, `after` from now. Returns whether it was set.
    pub(crate) fn set(&self, after: std::time::Duration) -> bool {
        // A negative due time is relative, in 100 ns units.
        let due = -i64::try_from(after.as_nanos() / 100)
            .unwrap_or(i64::MAX)
            .max(1);
        // SAFETY: The handle is live and `due` outlives the call; no completion routine.
        unsafe { SetWaitableTimer(self.0, &due, 0, None, None, false) }.is_ok()
    }

    pub(crate) const fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for FrameTimer {
    fn drop(&mut self) {
        // SAFETY: The handle came from `CreateWaitableTimerExW` and is closed once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Owns a Win32 `HWND` and destroys it via `DestroyWindow` on drop.
#[derive(Debug)]
pub struct OwnedHwnd(HWND);

impl OwnedHwnd {
    /// Takes ownership of a newly created `HWND`.
    ///
    /// # Safety
    /// Caller must ensure `hwnd` is a valid window owned by the current thread
    /// and is not already managed by another `OwnedHwnd`.
    #[must_use]
    pub const unsafe fn from_raw(hwnd: HWND) -> Self {
        Self(hwnd)
    }

    /// Returns the underlying raw `HWND`.
    #[must_use]
    pub const fn raw(&self) -> HWND {
        self.0
    }

    /// Returns the raw handle as an `isize` suitable for `raw-window-handle` or FFI.
    #[must_use]
    pub fn as_isize(&self) -> isize {
        self.0.0 as isize
    }
}

impl Drop for OwnedHwnd {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: `self.0` was validly owned by this `OwnedHwnd`. Checking `IsWindow`
            // prevents double-destroy if Explorer destroyed a child window externally
            // (for example, during an `explorer.exe` restart).
            unsafe {
                if IsWindow(Some(self.0)).as_bool() {
                    let _ = DestroyWindow(self.0);
                }
            }
        }
    }
}

/// Owns a window that answers its messages from a thread of its own.
///
/// Windows joins the input of Explorer with the one of every window inside the desktop. While the
/// thread of a wallpaper window is busy, such as loading a scene, the desktop does not get its clicks
/// either.
#[derive(Debug)]
pub(crate) struct WindowThread {
    hwnd: HWND,
    thread: Option<JoinHandle<()>>,
    thread_id: u32,
}

impl WindowThread {
    /// Starts the thread. It makes the window with `create` and destroys it when this is dropped.
    pub(crate) fn spawn(
        create: impl FnOnce() -> Result<OwnedHwnd> + Send + 'static,
    ) -> Result<Self> {
        let (sender, receiver) = mpsc::channel();
        let answer = move || {
            let window = match create() {
                Ok(window) => window,
                Err(err) => {
                    let _ = sender.send(Err(err));
                    return;
                }
            };
            // SAFETY: Only reads the number of this thread.
            let thread_id = unsafe { GetCurrentThreadId() };
            let _ = sender.send(Ok((window.as_isize(), thread_id)));
            let mut msg = MSG::default();
            // SAFETY: Standard message loop of the thread that owns `window`.
            unsafe {
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    DispatchMessageW(&msg);
                }
            }
        };
        let thread = std::thread::Builder::new()
            .name("wallpaper-window".to_string())
            .spawn(answer)
            .map_err(|_| DesktopHostError::InvalidWindowHandle("no thread for the window"))?;
        let (hwnd, thread_id) = receiver
            .recv()
            .map_err(|_| DesktopHostError::InvalidWindowHandle("the window thread ended"))??;
        Ok(Self {
            hwnd: HWND(hwnd as *mut _),
            thread: Some(thread),
            thread_id,
        })
    }

    /// Returns the underlying raw `HWND`.
    #[must_use]
    pub(crate) const fn raw(&self) -> HWND {
        self.hwnd
    }

    /// Returns the raw handle as an `isize` suitable for `raw-window-handle` or FFI.
    #[must_use]
    pub(crate) fn as_isize(&self) -> isize {
        self.hwnd.0 as isize
    }
}

impl Drop for WindowThread {
    fn drop(&mut self) {
        let Some(thread) = self.thread.take() else {
            return;
        };
        let thread_handle = HANDLE(thread.as_raw_handle());
        // SAFETY: The thread has a message queue because it made a window, and its handle stays open
        // until `thread` is dropped. The parent of the window can be in this thread, so the messages
        // that it gets while the window goes away are answered.
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
            let mut msg = MSG::default();
            while MsgWaitForMultipleObjectsEx(
                Some(&[thread_handle]),
                2000,
                QS_SENDMESSAGE,
                MWMO_NONE,
            )
            .0 == WAIT_OBJECT_0.0 + 1
            {
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE | PM_QS_SENDMESSAGE);
            }
        }
    }
}

/// Owns a registered Win32 window class atom/name and unregisters it on drop.
#[derive(Debug)]
pub struct WindowClassGuard {
    class_name_wide: Vec<u16>,
    hinstance: HINSTANCE,
}

impl WindowClassGuard {
    /// Creates a guard for a successfully registered window class.
    ///
    /// # Safety
    /// Caller must ensure `class_name_wide` is NUL-terminated and was registered
    /// against `hinstance`.
    #[must_use]
    pub const unsafe fn new(class_name_wide: Vec<u16>, hinstance: HINSTANCE) -> Self {
        Self {
            class_name_wide,
            hinstance,
        }
    }

    /// Returns the NUL-terminated UTF-16 class name pointer.
    #[must_use]
    pub fn as_pcwstr(&self) -> PCWSTR {
        PCWSTR::from_raw(self.class_name_wide.as_ptr())
    }
}

impl Drop for WindowClassGuard {
    fn drop(&mut self) {
        // SAFETY: `class_name_wide` is NUL-terminated and outlives the `UnregisterClassW` call.
        // Ignoring error is safe if windows of this class are still tearing down.
        unsafe {
            let _ = UnregisterClassW(self.as_pcwstr(), Some(self.hinstance));
        }
    }
}

/// Owns a borrowed window `HDC` acquired via `GetDC` and releases it on drop.
#[derive(Debug)]
pub struct OwnedWindowDc {
    hwnd: HWND,
    hdc: HDC,
}

impl OwnedWindowDc {
    /// Takes ownership of an `HDC` obtained via `GetDC(Some(hwnd))`.
    ///
    /// # Safety
    /// `hdc` must have been acquired with `GetDC` for `hwnd` and not yet released.
    #[must_use]
    pub const unsafe fn from_raw(hwnd: HWND, hdc: HDC) -> Self {
        Self { hwnd, hdc }
    }

    /// Returns the raw `HDC`.
    #[must_use]
    pub const fn raw(&self) -> HDC {
        self.hdc
    }
}

impl Drop for OwnedWindowDc {
    fn drop(&mut self) {
        if !self.hdc.0.is_null() {
            // SAFETY: `self.hdc` was acquired from `GetDC` for `self.hwnd` and has not been released.
            unsafe {
                let _ = ReleaseDC(Some(self.hwnd), self.hdc);
            }
        }
    }
}

/// Owns a GDI `HBRUSH` and deletes it with `DeleteObject` on drop.
#[derive(Debug)]
pub struct OwnedBrush(HBRUSH);

impl OwnedBrush {
    /// Takes ownership of a newly created `HBRUSH`.
    ///
    /// # Safety
    /// `brush` must be a valid GDI brush handle created by the caller (not a stock object).
    #[must_use]
    pub const unsafe fn from_raw(brush: HBRUSH) -> Self {
        Self(brush)
    }

    /// Returns the raw `HBRUSH`.
    #[must_use]
    pub const fn raw(&self) -> HBRUSH {
        self.0
    }
}

impl Drop for OwnedBrush {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: `self.0` is an owned GDI brush created by the caller and not selected into any DC.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.0.0));
            }
        }
    }
}

/// Unregisters a WTS session notification registration on drop.
#[derive(Debug)]
pub struct WtsSessionNotifyGuard(HWND);

impl WtsSessionNotifyGuard {
    /// Creates a guard for a registered WTS session notification window.
    ///
    /// # Safety
    /// `hwnd` must have been successfully registered via `WTSRegisterSessionNotification`.
    #[must_use]
    pub const unsafe fn from_raw(hwnd: HWND) -> Self {
        Self(hwnd)
    }
}

impl Drop for WtsSessionNotifyGuard {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: `self.0` was registered with `WTSRegisterSessionNotification`.
            unsafe {
                if IsWindow(Some(self.0)).as_bool() {
                    let _ = WTSUnRegisterSessionNotification(self.0);
                }
            }
        }
    }
}

/// Unregisters a Windows power setting notification handle on drop.
#[derive(Debug)]
pub struct PowerNotifyGuard(HPOWERNOTIFY);

impl PowerNotifyGuard {
    /// Takes ownership of a power notification handle returned by `RegisterPowerSettingNotification`.
    ///
    /// # Safety
    /// `handle` must be a valid handle returned by `RegisterPowerSettingNotification`.
    #[must_use]
    pub const unsafe fn from_raw(handle: HPOWERNOTIFY) -> Self {
        Self(handle)
    }
}

impl Drop for PowerNotifyGuard {
    fn drop(&mut self) {
        if self.0.0 != 0 {
            // SAFETY: `self.0` is a valid power notification registration handle.
            unsafe {
                let _ = UnregisterPowerSettingNotification(self.0);
            }
        }
    }
}

/// Encodes a Rust string slice as a NUL-terminated UTF-16 vector for Win32 `*W` APIs.
#[must_use]
pub fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Threading::WaitForSingleObject;

    #[test]
    fn frame_timer_wakes_well_before_the_system_timer_would() {
        let timer = FrameTimer::new().expect("high resolution timers need Windows 10 1803");
        // The best of several tries, so a busy test machine does not fail it.
        let best = (0..20)
            .map(|_| {
                let started = std::time::Instant::now();
                assert!(timer.set(std::time::Duration::from_millis(3)));
                // SAFETY: The timer handle is live for the whole wait.
                unsafe {
                    WaitForSingleObject(timer.raw(), 200);
                }
                started.elapsed()
            })
            .min()
            .expect("tries");
        assert!(best.as_millis() >= 2 && best.as_millis() < 10, "{best:?}");
    }
}
