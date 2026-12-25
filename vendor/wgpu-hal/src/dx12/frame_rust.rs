//! What frame-rust adds to this copy of `wgpu-hal`. The rest is version 31.0.1 as published, except
//! for the calls to this module in `device.rs` and `instance.rs`.

use alloc::{boxed::Box, vec::Vec};
use core::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

use super::auxil::dxgi::factory::DxgiAdapter;

/// Keeps what the HLSL compiler produces, so the same shader is not compiled again.
pub trait BytecodeStore: Send + Sync {
    /// The bytecode of this shader, if it was compiled before.
    fn get(&self, source: &str, entry_point: &str, profile: &str) -> Option<Vec<u8>>;
    /// Remembers the bytecode of a shader that had to be compiled.
    fn put(&self, source: &str, entry_point: &str, profile: &str, bytecode: &[u8]);
}

static STORE: OnceLock<Box<dyn BytecodeStore>> = OnceLock::new();

/// Sets the store for every device of the process. Only the first call counts.
pub fn set_bytecode_store(store: Box<dyn BytecodeStore>) {
    let _ = STORE.set(store);
}

pub(super) fn bytecode_store() -> Option<&'static dyn BytecodeStore> {
    STORE.get().map(|store| &**store)
}

/// LUID of the only adapter to open, or 0 for all of them.
static ONLY_ADAPTER: AtomicU64 = AtomicU64::new(0);

/// From now on, opens only the adapter with this LUID while it exists. Listing the adapters creates
/// a D3D12 device on each, which is slow and wakes up GPUs that are not going to be used.
pub fn open_only_adapter(luid: u64) {
    ONLY_ADAPTER.store(luid, Ordering::Relaxed);
}

/// Leaves only the chosen adapter in the list. If it is gone, the list stays as it was.
pub(super) fn keep_chosen_adapter(adapters: Vec<DxgiAdapter>) -> Vec<DxgiAdapter> {
    let chosen = ONLY_ADAPTER.load(Ordering::Relaxed);
    let is_chosen = |adapter: &DxgiAdapter| {
        unsafe { adapter.GetDesc() }.is_ok_and(|desc| {
            let luid = desc.AdapterLuid;
            (u64::from(luid.HighPart as u32) << 32 | u64::from(luid.LowPart)) == chosen
        })
    };
    if chosen == 0 || !adapters.iter().any(is_chosen) {
        return adapters;
    }
    adapters.into_iter().filter(is_chosen).collect()
}
