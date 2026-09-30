//! Native Windows controller discovery and polling, independent of engine types.
//! All OS pointers and unsafe calls are confined to `native`.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    Xbox,
    DualShock4,
    DualSense,
    Generic,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub kind: DeviceKind,
    pub vendor_id: Option<u16>,
    pub product_id: Option<u16>,
    pub axis_count: usize,
    pub button_count: usize,
    pub hat_count: usize,
    /// Exact indices in RawInputState; counts must never imply a dense prefix.
    pub available_axes: Vec<usize>,
    pub available_buttons: Vec<usize>,
    pub available_hats: Vec<usize>,
}

/// Axes are signed [-1,1]; trigger rest is -1. Hats are clockwise hundredths
/// of a degree from up. Disconnection always returns this neutral default.
#[derive(Clone, Debug, PartialEq)]
pub struct RawInputState {
    pub connected: bool,
    pub buttons: [bool; 128],
    pub axes: [f32; 8],
    pub hats: [Option<u16>; 4],
}
impl Default for RawInputState {
    fn default() -> Self {
        Self {
            connected: false,
            buttons: [false; 128],
            axes: [0.0; 8],
            hats: [None; 4],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputError(pub String);
impl std::fmt::Display for InputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for InputError {}

/// Recognized layouts require the expected controls, not just a product name.
pub fn classify_device(vid: u16, pid: u16, axes: usize, buttons: usize, hats: usize) -> DeviceKind {
    if vid != 0x054c || axes < 6 || buttons < 12 || hats == 0 {
        return DeviceKind::Generic;
    }
    match pid {
        0x05c4 | 0x09cc => DeviceKind::DualShock4,
        0x0ce6 | 0x0df2 => DeviceKind::DualSense,
        _ => DeviceKind::Generic,
    }
}
pub fn normalize_signed(value: i32, min: i32, max: i32) -> f32 {
    if min >= max {
        return 0.0;
    }
    ((2.0 * (f64::from(value) - f64::from(min)) / (f64::from(max) - f64::from(min))) - 1.0)
        .clamp(-1.0, 1.0) as f32
}
pub fn normalize_thumb(value: i16) -> f32 {
    if value < 0 {
        f32::from(value) / 32768.0
    } else {
        f32::from(value) / 32767.0
    }
}
pub fn normalize_hat(value: u32) -> Option<u16> {
    if value & 0xffff == 0xffff || value >= 36000 {
        None
    } else {
        Some(value as u16)
    }
}

#[cfg(any(windows, test))]
fn is_xinput_duplicate(path: Option<&str>, vid: u16, pid: u16, products: &[(u16, u16)]) -> bool {
    match path {
        Some(path) => path.to_ascii_uppercase().contains("IG_"),
        None => products.contains(&(vid, pid)),
    }
}

/// An explicit selection always removes the previous handle, even when its
/// replacement is absent from discovery. The native caller unacquires it.
#[cfg(any(windows, test))]
fn replace_selection<T>(
    selected: &mut Option<String>,
    active: &mut Option<T>,
    id: Option<String>,
) -> Option<T> {
    let previous = active.take();
    *selected = id;
    previous
}

#[cfg(any(windows, test))]
mod discovery;
#[cfg(windows)]
#[allow(unsafe_code)]
mod native;
#[cfg(windows)]
pub use native::InputManager;

#[cfg(not(windows))]
pub struct InputManager;
#[cfg(not(windows))]
impl InputManager {
    pub fn new(_: usize) -> Result<Self, InputError> {
        Err(InputError("Native controllers require Windows".into()))
    }
    pub fn refresh_devices(&mut self) -> Result<Vec<DeviceInfo>, InputError> {
        Ok(Vec::new())
    }
    pub fn select_device(&mut self, _: Option<String>) -> Result<(), InputError> {
        Ok(())
    }
    pub fn selected_device(&self) -> Option<&str> {
        None
    }
    pub fn poll(&mut self) -> RawInputState {
        RawInputState::default()
    }
}

#[cfg(test)]
#[path = "../tests/unit/lib/tests.rs"]
mod tests;
