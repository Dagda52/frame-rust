//! What frame-rust adds to this copy of `wgpu-hal`. The rest is version 31.0.1 as published, except
//! for the call to this module in `device.rs`.

use alloc::{boxed::Box, vec::Vec};
use std::sync::OnceLock;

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
