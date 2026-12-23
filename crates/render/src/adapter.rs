//! Which GPU video playback should decode and present on.

use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_DESC1, DXGI_ADAPTER_FLAG_SOFTWARE,
    DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, DXGI_GPU_PREFERENCE_MINIMUM_POWER, IDXGIAdapter1,
    IDXGIFactory6,
};

/// Name of the adapter that matches the GPU setting, to pin a player to it (mpv's
/// `d3d11-adapter`). `None` when the system default already is that adapter, or when it cannot
/// be told, so that nothing is pinned.
#[must_use]
pub fn video_adapter_name(high_perf: bool) -> Option<String> {
    let preference = if high_perf {
        DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE
    } else {
        DXGI_GPU_PREFERENCE_MINIMUM_POWER
    };
    // SAFETY: Creates a DXGI factory and reads adapter descriptions; nothing is modified and the
    // COM objects are released when they drop.
    let (default, wanted) = unsafe {
        let factory: IDXGIFactory6 = CreateDXGIFactory1().ok()?;
        let default = factory.EnumAdapters1(0).ok()?.GetDesc1().ok()?;
        let wanted: IDXGIAdapter1 = factory.EnumAdapterByGpuPreference(0, preference).ok()?;
        (default, wanted.GetDesc1().ok()?)
    };
    adapter_to_pin(&default, &wanted)
}

fn adapter_to_pin(default: &DXGI_ADAPTER_DESC1, wanted: &DXGI_ADAPTER_DESC1) -> Option<String> {
    let same = default.AdapterLuid.LowPart == wanted.AdapterLuid.LowPart
        && default.AdapterLuid.HighPart == wanted.AdapterLuid.HighPart;
    let software = wanted.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0;
    if same || software {
        return None;
    }
    let end = wanted
        .Description
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(wanted.Description.len());
    let name = String::from_utf16_lossy(&wanted.Description[..end]);
    (!name.trim().is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adapter(luid: u32, name: &str, flags: u32) -> DXGI_ADAPTER_DESC1 {
        let mut desc = DXGI_ADAPTER_DESC1 {
            Flags: flags,
            ..Default::default()
        };
        desc.AdapterLuid.LowPart = luid;
        for (slot, unit) in desc.Description.iter_mut().zip(name.encode_utf16()) {
            *slot = unit;
        }
        desc
    }

    #[test]
    fn pins_only_a_real_adapter_that_is_not_already_the_default() {
        let discrete = adapter(1, "NVIDIA GeForce RTX 3070", 0);
        let integrated = adapter(2, "AMD Radeon(TM) Graphics", 0);
        assert_eq!(
            adapter_to_pin(&discrete, &integrated).as_deref(),
            Some("AMD Radeon(TM) Graphics")
        );
        assert_eq!(adapter_to_pin(&integrated, &integrated), None);
        let software = adapter(3, "Microsoft Basic Render Driver", 2);
        assert_eq!(adapter_to_pin(&discrete, &software), None);
    }
}
