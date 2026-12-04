//! Native controller discovery and polling, independent of engine types:
//! DirectInput/XInput on Windows (`native`), GameController on macOS and iOS
//! (`apple`), evdev on Linux (`linux`). All OS pointers and unsafe calls are
//! confined to those modules.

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
    pub fn open(_: haptics::SoundSource) -> Result<Self, InputError> {
        Err(InputError("DualSense haptics require Windows".into()))
    }
    pub fn set(&self, _: haptics::HapticTarget) {}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    Xbox,
    DualShock4,
    DualSense,
    /// Nintendo's Pro Controller: through Windows' own Bluetooth HID driver, or
    /// on USB read from its own input reports.
    SwitchPro,
    /// The Switch 2 Pro Controller on USB, read from its own input reports.
    Switch2Pro,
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
            Self::SwitchPro => "Switch Pro Controller",
            Self::Switch2Pro => "Switch 2 Pro Controller",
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
            Self::SwitchPro => &[
                "B",
                "A",
                "Y",
                "X",
                "L",
                "R",
                "ZL",
                "ZR",
                "Minus",
                "Plus",
                "Left Stick Click",
                "Right Stick Click",
                "Home",
                "Capture",
            ],
            Self::Switch2Pro => &[
                "B",
                "A",
                "Y",
                "X",
                "L",
                "R",
                "ZL",
                "ZR",
                "Minus",
                "Plus",
                "Left Stick Click",
                "Right Stick Click",
                "Home",
                "Capture",
                "C",
                "GR",
                "GL",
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
            // The Pro Controller's right stick is one pair: Rx/Ry or Z/Rz.
            (Self::SwitchPro | Self::Switch2Pro, 0) => Some((false, false)),
            (Self::SwitchPro | Self::Switch2Pro, 1) => Some((false, true)),
            (Self::SwitchPro, 2) | (Self::SwitchPro | Self::Switch2Pro, 3) => Some((true, false)),
            (Self::SwitchPro | Self::Switch2Pro, 4) | (Self::SwitchPro, 5) => Some((true, true)),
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
    if buttons < 12 || hats == 0 {
        return DeviceKind::Generic;
    }
    match (vid, pid) {
        (0x054c, 0x05c4 | 0x09cc) if axes >= 6 => DeviceKind::DualShock4,
        (0x054c, 0x0ce6 | 0x0df2) if axes >= 6 => DeviceKind::DualSense,
        (0x057e, 0x2009) if axes >= 4 => DeviceKind::SwitchPro,
        _ => DeviceKind::Generic,
    }
}
/// The native data format uses stable GUID/object slots. A count alone cannot
/// prove that a recognized layout occupies those slots on this driver.
pub fn classify_reported_device(
    vid: u16,
    pid: u16,
    axes: &[usize],
    buttons: &[usize],
    hats: &[usize],
) -> DeviceKind {
    let has = |wanted: &[usize]| wanted.iter().all(|i| axes.contains(i));
    let kind = classify_device(vid, pid, axes.len(), buttons.len(), hats.len());
    let axes_present = match kind {
        DeviceKind::DualShock4 | DeviceKind::DualSense => has(&[0, 1, 2, 3, 4, 5]),
        DeviceKind::SwitchPro => has(&[0, 1]) && (has(&[3, 4]) != has(&[2, 5])) && axes.len() == 4,
        DeviceKind::Xbox | DeviceKind::Switch2Pro | DeviceKind::Generic => false,
    };
    if axes_present && (0..12).all(|i| buttons.contains(&i)) && hats.contains(&0) {
        kind
    } else {
        DeviceKind::Generic
    }
}
/// Sticks that report less than their full travel: each half of each axis
/// stretches to the furthest value seen, starting from half travel.
#[derive(Clone, Debug, PartialEq)]
pub struct StickReach {
    reach: [[f32; 2]; 8],
}
impl Default for StickReach {
    fn default() -> Self {
        Self::starting_at(0.5)
    }
}
impl StickReach {
    pub fn starting_at(reach: f32) -> Self {
        Self {
            reach: [[reach; 2]; 8],
        }
    }
    pub fn stretch(&mut self, index: usize, value: f32) -> f32 {
        let Some(reach) = self.reach.get_mut(index) else {
            return value;
        };
        if !value.is_finite() {
            return 0.0;
        }
        let half = &mut reach[usize::from(value < 0.0)];
        *half = half.max(value.abs());
        (value / *half).clamp(-1.0, 1.0)
    }
}
/// Uncalibrated sticks: each axis is measured from where it rested in the
/// first report (when that is near the middle), then stretched by its reach.
#[derive(Clone, Debug, PartialEq)]
pub struct LooseSticks {
    centre: Option<[f32; 8]>,
    reach: StickReach,
}
impl LooseSticks {
    /// A rest further than this from the middle is a held stick, not a centre.
    const MAX_CENTRE: f32 = 0.15;
    pub fn starting_at(reach: f32) -> Self {
        Self {
            centre: None,
            reach: StickReach::starting_at(reach),
        }
    }
    fn read(&mut self, raw: &[(usize, f32)]) -> [f32; 8] {
        let centre = self.centre.get_or_insert_with(|| {
            let mut centre = [0.0; 8];
            for (slot, value) in raw {
                if value.abs() <= Self::MAX_CENTRE {
                    centre[*slot] = *value;
                }
            }
            centre
        });
        let mut axes = [0.0; 8];
        for (slot, value) in raw {
            axes[*slot] = self.reach.stretch(*slot, value - centre[*slot]);
        }
        axes
    }
}

/// The Switch 2 Pro Controller's input report 0x05 (the report format its
/// start-up sequence selects). Buttons follow `DeviceKind::Switch2Pro`'s
/// names; the sticks fill slots 0, 1, 3 and 4, down-positive; the D-pad is hat 0.
pub fn read_switch2_pro(report: &[u8], sticks: &mut LooseSticks) -> Option<RawInputState> {
    if report.len() < 17 || report[0] != 0x05 {
        return None;
    }
    let bit = |byte: usize, mask: u8| report[byte] & mask != 0;
    let mut state = RawInputState {
        connected: true,
        ..RawInputState::default()
    };
    for (index, (byte, mask)) in [
        (5, 0x04), // B
        (5, 0x08), // A
        (5, 0x01), // Y
        (5, 0x02), // X
        (7, 0x40), // L
        (5, 0x40), // R
        (7, 0x80), // ZL
        (5, 0x80), // ZR
        (6, 0x01), // Minus
        (6, 0x02), // Plus
        (6, 0x08), // left stick click
        (6, 0x04), // right stick click
        (6, 0x10), // Home
        (6, 0x20), // Capture
        (6, 0x40), // C
        (8, 0x01), // GR
        (8, 0x02), // GL
    ]
    .into_iter()
    .enumerate()
    {
        state.buttons[index] = bit(byte, mask);
    }
    let twelve = |at: usize, high: bool| {
        let value = if high {
            u16::from(report[at] >> 4) | (u16::from(report[at + 1]) << 4)
        } else {
            u16::from(report[at]) | (u16::from(report[at + 1] & 0x0f) << 8)
        };
        (f32::from(value) - 2048.0) / 2048.0
    };
    // The pad's sticks are up-positive.
    state.axes = sticks.read(&[
        (0, twelve(11, false)),
        (1, -twelve(12, true)),
        (3, twelve(14, false)),
        (4, -twelve(15, true)),
    ]);
    let vertical = i32::from(bit(7, 0x01)) - i32::from(bit(7, 0x02));
    let horizontal = i32::from(bit(7, 0x04)) - i32::from(bit(7, 0x08));
    state.hats[0] = match (horizontal, vertical) {
        (0, 0) => None,
        (0, -1) => Some(0),
        (1, -1) => Some(4500),
        (1, 0) => Some(9000),
        (1, 1) => Some(13500),
        (0, 1) => Some(18000),
        (-1, 1) => Some(22500),
        (-1, 0) => Some(27000),
        _ => Some(31500),
    };
    Some(state)
}
/// The original Pro Controller's standard full input report (0x30, or the 0x21
/// that answers a subcommand, which lays out the same bytes), the format its
/// USB start-up selects. Buttons follow `DeviceKind::SwitchPro`'s names; the
/// sticks fill slots 0, 1, 3 and 4, down-positive; the D-pad is hat 0.
pub fn read_switch1_pro(report: &[u8], sticks: &mut LooseSticks) -> Option<RawInputState> {
    if report.len() < 12 || !matches!(report[0], 0x30 | 0x21) {
        return None;
    }
    let bit = |byte: usize, mask: u8| report[byte] & mask != 0;
    let mut state = RawInputState {
        connected: true,
        ..RawInputState::default()
    };
    for (index, (byte, mask)) in [
        (3, 0x04), // B
        (3, 0x08), // A
        (3, 0x01), // Y
        (3, 0x02), // X
        (5, 0x40), // L
        (3, 0x40), // R
        (5, 0x80), // ZL
        (3, 0x80), // ZR
        (4, 0x01), // Minus
        (4, 0x02), // Plus
        (4, 0x08), // left stick click
        (4, 0x04), // right stick click
        (4, 0x10), // Home
        (4, 0x20), // Capture
    ]
    .into_iter()
    .enumerate()
    {
        state.buttons[index] = bit(byte, mask);
    }
    // Two 12-bit values share three bytes.
    let twelve = |at: usize, high: bool| {
        let value = if high {
            u16::from(report[at] >> 4) | (u16::from(report[at + 1]) << 4)
        } else {
            u16::from(report[at]) | (u16::from(report[at + 1] & 0x0f) << 8)
        };
        (f32::from(value) - 2048.0) / 2048.0
    };
    // The pad's sticks are up-positive.
    state.axes = sticks.read(&[
        (0, twelve(6, false)),
        (1, -twelve(7, true)),
        (3, twelve(9, false)),
        (4, -twelve(10, true)),
    ]);
    let vertical = i32::from(bit(5, 0x01)) - i32::from(bit(5, 0x02));
    let horizontal = i32::from(bit(5, 0x04)) - i32::from(bit(5, 0x08));
    state.hats[0] = match (horizontal, vertical) {
        (0, 0) => None,
        (0, -1) => Some(0),
        (1, -1) => Some(4500),
        (1, 0) => Some(9000),
        (1, 1) => Some(13500),
        (0, 1) => Some(18000),
        (-1, 1) => Some(22500),
        (-1, 0) => Some(27000),
        _ => Some(31500),
    };
    Some(state)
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

#[cfg(any(windows, target_os = "linux", test))]
mod discovery;
#[cfg(windows)]
#[allow(unsafe_code)]
mod native;
#[cfg(windows)]
#[allow(unsafe_code)]
mod switch1;
#[cfg(windows)]
#[allow(unsafe_code)]
mod switch2;
#[cfg(windows)]
pub use native::InputManager;
#[cfg(target_vendor = "apple")]
#[allow(unsafe_code)]
mod apple;
#[cfg(target_vendor = "apple")]
pub use apple::InputManager;
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::InputManager;

#[cfg(not(any(windows, target_vendor = "apple", target_os = "linux")))]
pub struct InputManager;
#[cfg(not(any(windows, target_vendor = "apple", target_os = "linux")))]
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
