//! Shows one swapchain in several windows with `DirectComposition`, so that a video cloned to
//! several displays is decoded and drawn once (#85).

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::DirectComposition::{
    DCOMPOSITION_BITMAP_INTERPOLATION_MODE_LINEAR, DCompositionCreateDevice, IDCompositionDevice,
    IDCompositionScaleTransform, IDCompositionTarget, IDCompositionVisual,
};
use windows::core::{IUnknown, Interface};

/// One window to show the picture in, with its size in physical pixels.
#[derive(Debug, Clone, Copy)]
pub struct PresentWindow {
    pub hwnd: isize,
    pub width: u32,
    pub height: u32,
}

/// How a `source` sized picture covers a window: the scale and the offset of its top left corner.
/// Like the `cover` wallpaper alignment, the picture fills the window and overflows evenly.
#[must_use]
pub fn cover(source: (u32, u32), window: (u32, u32)) -> (f32, f32, f32) {
    let (sw, sh) = (source.0.max(1) as f32, source.1.max(1) as f32);
    let (ww, wh) = (window.0 as f32, window.1 as f32);
    let scale = (ww / sw).max(wh / sh);
    (scale, (ww - sw * scale) * 0.5, (wh - sh * scale) * 0.5)
}

/// Keeps the composition objects alive; the windows go blank when this is dropped.
pub struct SharedPresenter {
    _device: IDCompositionDevice,
    _windows: Vec<(
        IDCompositionTarget,
        IDCompositionVisual,
        IDCompositionScaleTransform,
    )>,
}

impl SharedPresenter {
    /// Puts the composition swapchain at `swapchain` (an `IDXGISwapChain*`, `source` pixels
    /// large) into every one of `windows`. The windows must belong to this thread.
    ///
    /// # Errors
    ///
    /// Fails when Windows refuses a composition object, or `swapchain` is null.
    ///
    /// # Safety
    ///
    /// `swapchain` must point to a live COM object for the whole call.
    pub unsafe fn new(
        swapchain: isize,
        source: (u32, u32),
        windows: &[PresentWindow],
    ) -> windows::core::Result<Self> {
        let raw = swapchain as *mut core::ffi::c_void;
        // SAFETY: The caller keeps the object alive; a null pointer yields `None`. The borrow
        // does not take over the reference, `SetContent` adds its own.
        let Some(content) = (unsafe { IUnknown::from_raw_borrowed(&raw) }) else {
            return Err(windows::core::Error::from(
                windows::Win32::Foundation::E_POINTER,
            ));
        };
        // SAFETY: A composition device without a rendering device only arranges visuals.
        let device: IDCompositionDevice = unsafe { DCompositionCreateDevice(None)? };
        let mut shown = Vec::with_capacity(windows.len());
        for window in windows {
            let (scale, x, y) = cover(source, (window.width, window.height));
            // SAFETY: `hwnd` is a window of this thread; the objects are used on this thread.
            unsafe {
                let target = device.CreateTargetForHwnd(HWND(window.hwnd as *mut _), true)?;
                let visual = device.CreateVisual()?;
                let transform = device.CreateScaleTransform()?;
                transform.SetScaleX2(scale)?;
                transform.SetScaleY2(scale)?;
                visual.SetContent(content)?;
                // The picture is often smaller or larger than the window.
                visual.SetBitmapInterpolationMode(DCOMPOSITION_BITMAP_INTERPOLATION_MODE_LINEAR)?;
                visual.SetTransform(&transform)?;
                visual.SetOffsetX2(x)?;
                visual.SetOffsetY2(y)?;
                target.SetRoot(&visual)?;
                shown.push((target, visual, transform));
            }
        }
        // SAFETY: Publishes the tree built above.
        unsafe { device.Commit()? };
        Ok(Self {
            _device: device,
            _windows: shown,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picture_fills_each_window_and_overflows_evenly() {
        // Same shape: scaled, not moved.
        assert_eq!(cover((2560, 1440), (1280, 720)), (0.5, 0.0, 0.0));
        // Narrower window: as tall as the window, sides cut off evenly.
        let (scale, x, y) = cover((1920, 1080), (1080, 1080));
        assert_eq!((scale, y), (1.0, 0.0));
        assert!((x + 420.0).abs() < 1e-3);
        // Taller window: as wide as the window, top and bottom cut off evenly.
        let (scale, x, y) = cover((1920, 1080), (1920, 1200));
        assert!((scale - 1200.0 / 1080.0).abs() < 1e-6 && x < 0.0 && y.abs() < 1e-3);
    }
}
