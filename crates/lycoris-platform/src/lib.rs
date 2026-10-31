//! Host operating-system glue that needs native calls, independent of engine
//! types. The workspace forbids unsafe code; this crate denies it except in
//! the private per-OS modules, the same boundary `lycoris-input-windows` keeps.

pub mod console;
#[cfg(target_vendor = "apple")]
#[allow(unsafe_code)]
pub mod metal;
