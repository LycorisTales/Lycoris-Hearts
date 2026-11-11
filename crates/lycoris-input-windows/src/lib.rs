//! Native controller discovery and polling, independent of engine types:
//! DirectInput/XInput on Windows (`native`), GameController on macOS and iOS
//! (`apple`). All OS pointers and unsafe calls are confined to those modules.

mod motors;
pub use motors::{MotorCapability, MotorOutput};
pub mod haptics;
#[cfg(windows)]
#[allow(unsafe_code)]
mod native_haptics;
#[cfg(any(windows, test))]
mod sony;
#[cfg(windows)]
pub use native::arm_dualsense_haptics;
#[cfg(windows)]
pub use native_haptics::HapticOutput;
#[cfg(not(windows))]
pub fn arm_dualsense_haptics() -> Result<usize, InputError> {
    Ok(0)
}
#[cfg(not(windows))]
pub struct HapticOutput {
    pub name: String,
}
#[cfg(not(windows))]
impl HapticOutput {
    pub fn open() -> Result<Self, InputError> {
        Err(InputError("DualSense haptics require Windows".into()))
    }
    pub fn set(&self, _: haptics::HapticTarget) {}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    Xbox,
    DualShock4,
    DualSense,
    Generic,
}

impl DeviceKind {
    /// Family names describe the exposed input layout, not unobserved hardware
    /// behind a virtual XInput device.
    pub fn friendly_name(self) -> &'static str {
        match self {
            Self::Xbox => "Xbox Controller",
            Self::DualShock4 => "DualShock 4",
            Self::DualSense => "DualSense",
            Self::Generic => "Controller",
        }
    }

    /// Indices are the RawInputState slots emitted by native.rs: XInput's
    /// explicit mask table, or the verified Sony DirectInput object instances.
    /// Callers must also check that discovery actually reports the control.
    pub fn button_name(self, index: usize) -> Option<&'static str> {
        let names: &[&str] = match self {
            Self::Xbox => &[
                "A",
                "B",
                "X",
                "Y",
                "LB",
                "RB",
                "View / Back",
                "Menu / Start",
                "Left Stick Click",
                "Right Stick Click",
            ],
            Self::DualShock4 => &[
                "Square",
                "Cross",
                "Circle",
                "Triangle",
                "L1",
                "R1",
                "L2",
                "R2",
                "Share",
                "Options",
                "L3",
                "R3",
                "PS",
                "Touchpad Click",
            ],
            Self::DualSense => &[
                "Square",
                "Cross",
                "Circle",
                "Triangle",
                "L1",
                "R1",
                "L2",
                "R2",
                "Create",
                "Options",
                "L3",
                "R3",
                "PS",
                "Touchpad Click",
                "Mute",
            ],
            Self::Generic => return None,
        };
        names.get(index).copied()
    }

    pub fn stick_axis(self, index: usize) -> Option<(bool, bool)> {
        // (right stick, vertical). DirectInput slots 3/4 are Sony triggers;
        // right-stick vertical is Rz (slot 5), not a contiguous fourth axis.
        match (self, index) {
            (Self::Xbox | Self::DualShock4 | Self::DualSense, 0) => Some((false, false)),
            (Self::Xbox | Self::DualShock4 | Self::DualSense, 1) => Some((false, true)),
            (Self::Xbox | Self::DualShock4 | Self::DualSense, 2) => Some((true, false)),
            (Self::Xbox, 3) | (Self::DualShock4 | Self::DualSense, 5) => Some((true, true)),
            _ => None,
        }
    }

    pub fn trigger_name(self, index: usize) -> Option<&'static str> {
        match (self, index) {
            (Self::Xbox, 4) => Some("LT"),
            (Self::Xbox, 5) => Some("RT"),
            (Self::DualShock4 | Self::DualSense, 3) => Some("L2"),
            (Self::DualShock4 | Self::DualSense, 4) => Some("R2"),
            _ => None,
        }
    }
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
/// The native data format uses stable GUID/object slots. A count alone cannot
/// prove that a recognized Sony layout occupies those slots on this driver.
pub fn classify_reported_device(
    vid: u16,
    pid: u16,
    axes: &[usize],
    buttons: &[usize],
    hats: &[usize],
) -> DeviceKind {
    if !(0..6).all(|i| axes.contains(&i))
        || !(0..12).all(|i| buttons.contains(&i))
        || !hats.contains(&0)
    {
        return DeviceKind::Generic;
    }
    classify_device(vid, pid, axes.len(), buttons.len(), hats.len())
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
#[cfg(target_vendor = "apple")]
#[allow(unsafe_code)]
mod apple;
#[cfg(target_vendor = "apple")]
pub use apple::InputManager;

#[cfg(not(any(windows, target_vendor = "apple")))]
pub struct InputManager;
#[cfg(not(any(windows, target_vendor = "apple")))]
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
    pub fn motor_capability(&self) -> MotorCapability {
        MotorCapability::Unsupported
    }
    pub fn motor_endpoint_revision(&self) -> u64 {
        0
    }
    pub fn set_motors(&mut self, output: MotorOutput) -> Result<(), InputError> {
        if output == MotorOutput::ZERO {
            Ok(())
        } else {
            Err(InputError(
                "selected controller motor output requires Windows".into(),
            ))
        }
    }
    pub fn stop_motors(&mut self) -> Result<(), InputError> {
        Ok(())
    }
    pub fn set_hid_rumble(&mut self, _: bool) {}
    pub fn set_background_input(&mut self, _: bool) {}
}

#[cfg(test)]
#[path = "../tests/unit/lib/tests.rs"]
mod tests;
