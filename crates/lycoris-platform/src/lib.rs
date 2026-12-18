//! Host operating-system glue that needs native calls, independent of engine
//! types. The workspace forbids unsafe code; this crate denies it except in
//! the private per-OS modules, the same boundary `lycoris-input-windows` keeps.

#[allow(unsafe_code)]
pub mod audio_session;
pub mod capacity;
pub mod console;
pub mod disk;
pub mod dwm;
#[cfg(target_os = "ios")]
pub mod haptics;
#[cfg(target_os = "ios")]
#[allow(unsafe_code)]
pub mod ios_files;
#[cfg(target_os = "ios")]
#[allow(unsafe_code)]
pub mod ios_scene;
pub mod launch;
#[cfg(target_vendor = "apple")]
#[allow(unsafe_code)]
pub mod memory;
#[cfg(target_vendor = "apple")]
#[allow(unsafe_code)]
pub mod metal;
#[allow(unsafe_code)]
pub mod network;
#[cfg(any(windows, target_os = "android"))]
#[allow(unsafe_code)]
pub mod present_hold;
pub mod shutdown;
#[allow(unsafe_code)]
pub mod thread_qos;
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
pub mod touch_bar;
