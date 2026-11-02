//! Game-only settings and an explicit, device-locked controller mapping editor.
use crate::game_actions::{self, ACTIONS, ActionBinding, ActionGroup, PhysicalBinding};
use lycoris_engine::pad::InputContext;
use lycoris_input_windows::DeviceKind;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum AspectRatio {
    Standard4x3,
    #[default]
    Wide16x9,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Ps2Button {
    Up,
    Down,
    Left,
    Right,
    Triangle,
    Circle,
    Cross,
    Square,
    L1,
    R1,
    L2,
    R2,
    L3,
    R3,
    Start,
    Select,
}
impl Ps2Button {
    pub(crate) const ALL: [Self; 16] = [
        Self::Up,
        Self::Down,
        Self::Left,
        Self::Right,
        Self::Triangle,
        Self::Circle,
        Self::Cross,
        Self::Square,
        Self::L1,
        Self::R1,
        Self::L2,
        Self::R2,
        Self::L3,
        Self::R3,
        Self::Start,
        Self::Select,
    ];
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Up => "D-pad Up",
            Self::Down => "D-pad Down",
            Self::Left => "D-pad Left",
            Self::Right => "D-pad Right",
            Self::Triangle => "Triangle",
            Self::Circle => "Circle",
            Self::Cross => "Cross",
            Self::Square => "Square",
            Self::L1 => "L1",
            Self::R1 => "R1",
            Self::L2 => "L2",
            Self::R2 => "R2",
            Self::L3 => "L3",
            Self::R3 => "R3",
            Self::Start => "Start",
            Self::Select => "Select",
        }
    }
    pub(crate) fn bit(self) -> u16 {
        match self {
            Self::Select => 1,
            Self::L3 => 2,
            Self::R3 => 4,
            Self::Start => 8,
            Self::Up => 16,
            Self::Right => 32,
            Self::Down => 64,
            Self::Left => 128,
            Self::L2 => 256,
            Self::R2 => 512,
            Self::L1 => 1024,
            Self::R1 => 2048,
            Self::Triangle => 4096,
            Self::Circle => 8192,
            Self::Cross => 16384,
            Self::Square => 32768,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Ps2Axis {
    LeftX,
    LeftY,
    RightX,
    RightY,
}
impl Ps2Axis {
    pub(crate) const ALL: [Self; 4] = [Self::LeftX, Self::LeftY, Self::RightX, Self::RightY];
    pub(crate) fn index(self) -> usize {
        Self::ALL.iter().position(|a| *a == self).unwrap_or(0)
    }
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::LeftX => "Left Stick Horizontal",
            Self::LeftY => "Left Stick Vertical",
            Self::RightX => "Right Stick Horizontal",
            Self::RightY => "Right Stick Vertical",
        }
    }
}
/// How a DualSense reproduces the game's two rumble motors (host-owned).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum DualSenseFeedback {
    /// Voice-coil waveforms through the pad's USB audio endpoint.
    #[default]
    Haptics,
    /// The pad's own rumble emulation (output report 0x02).
    Rumble,
}
impl DualSenseFeedback {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Haptics => "HD Haptics",
            Self::Rumble => "Classic Rumble",
        }
    }
}
pub(crate) const HAPTIC_STRENGTHS: [u8; 5] = [50, 75, 100, 125, 150];
fn default_haptic_strength() -> u8 {
    100
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum ControlsMode {
    #[default]
    Simple,
    Advanced,
}
impl ControlsMode {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Simple => "Simple",
            Self::Advanced => "Advanced",
        }
    }
}
fn default_direction_threshold() -> f32 {
    0.5
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BindingSource {
    Controller,
    Keyboard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ps2Target {
    Button(Ps2Button),
    Axis(Ps2Axis),
    AxisDirection { axis: Ps2Axis, positive: bool },
}
impl Ps2Target {
    pub(crate) fn all() -> Vec<Self> {
        Ps2Button::ALL
            .into_iter()
            .map(Self::Button)
            .chain(Ps2Axis::ALL.into_iter().flat_map(|axis| {
                [
                    Self::Axis(axis),
                    Self::AxisDirection {
                        axis,
                        positive: false,
                    },
                    Self::AxisDirection {
                        axis,
                        positive: true,
                    },
                ]
            }))
            .collect()
    }
    pub(crate) fn label(self) -> String {
        match self {
            Self::Button(button) => button.label().into(),
            Self::Axis(axis) => axis.label().into(),
            Self::AxisDirection { axis, positive } => format!(
                "{} Stick {}",
                if axis.index() < 2 { "Left" } else { "Right" },
                match (axis.index() % 2 == 1, positive) {
                    (true, false) => "Up",
                    (true, true) => "Down",
                    (false, false) => "Left",
                    (false, true) => "Right",
                }
            ),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct BaseButtonBinding {
    pub target: Ps2Button,
    pub controller: Option<PhysicalBinding>,
    pub keyboard: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct BaseAxisBinding {
    pub target: Ps2Axis,
    pub controller: Option<PhysicalBinding>,
    pub negative_key: Option<String>,
    pub positive_key: Option<String>,
}
/// One virtual PS2 pad per profile. Controller and keyboard columns share target
/// semantics; digital stick pairs output only -1/0/+1, never invented pressure.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Ps2Mapping {
    pub buttons: Vec<BaseButtonBinding>,
    pub axes: Vec<BaseAxisBinding>,
}
impl Ps2Mapping {
    pub(crate) fn keyboard_default() -> Self {
        let buttons = Ps2Button::ALL
            .into_iter()
            .map(|target| BaseButtonBinding {
                target,
                controller: None,
                keyboard: Some(
                    match target {
                        Ps2Button::Up => "ArrowUp",
                        Ps2Button::Down => "ArrowDown",
                        Ps2Button::Left => "ArrowLeft",
                        Ps2Button::Right => "ArrowRight",
                        Ps2Button::Triangle => "KeyS",
                        Ps2Button::Circle => "KeyX",
                        Ps2Button::Cross => "KeyZ",
                        Ps2Button::Square => "KeyA",
                        Ps2Button::L1 => "KeyQ",
                        Ps2Button::R1 => "KeyE",
                        Ps2Button::L2 => "Digit1",
                        Ps2Button::R2 => "KeyR",
                        Ps2Button::L3 => "KeyF",
                        Ps2Button::R3 => "KeyG",
                        Ps2Button::Start => "Enter",
                        Ps2Button::Select => "ShiftRight",
                    }
                    .into(),
                ),
            })
            .collect();
        let axes = Ps2Axis::ALL
            .into_iter()
            .zip([
                ("KeyJ", "KeyL"),
                ("KeyI", "KeyK"),
                ("Numpad4", "Numpad6"),
                ("Numpad8", "Numpad2"),
            ])
            .map(|(target, (negative, positive))| BaseAxisBinding {
                target,
                controller: None,
                negative_key: Some(negative.into()),
                positive_key: Some(positive.into()),
            })
            .collect();
        Self { buttons, axes }
    }
    fn from_legacy(profile: &ControllerProfile) -> Option<Self> {
        let mut base = Self::keyboard_default();
        for binding in &mut base.buttons {
            binding.controller = profile
                .buttons
                .iter()
                .find(|b| b.target == binding.target)
                .and_then(|b| {
                    b.trigger_axis
                        .map(PhysicalBinding::Trigger)
                        .or_else(|| b.button.map(PhysicalBinding::Button))
                        .or_else(|| {
                            b.hat_direction.map(|direction| PhysicalBinding::Hat {
                                index: b.hat_index,
                                direction,
                            })
                        })
                });
        }
        for binding in &mut base.axes {
            binding.controller = profile
                .axes
                .iter()
                .find(|a| a.target == binding.target)
                .and_then(|a| {
                    a.axis.map(|index| PhysicalBinding::Axis {
                        index,
                        invert: a.invert,
                    })
                });
        }
        base.buttons
            .iter()
            .any(|b| b.controller.is_some())
            .then_some(base.clone())
            .or_else(|| {
                base.axes
                    .iter()
                    .any(|a| a.controller.is_some())
                    .then_some(base)
            })
    }
    pub(crate) fn binding(
        &self,
        target: Ps2Target,
        source: BindingSource,
    ) -> Option<PhysicalBinding> {
        match target {
            Ps2Target::Button(target) => {
                self.buttons
                    .iter()
                    .find(|b| b.target == target)
                    .and_then(|b| match source {
                        BindingSource::Controller => b.controller.clone(),
                        BindingSource::Keyboard => b.keyboard.clone().map(PhysicalBinding::Key),
                    })
            }
            Ps2Target::Axis(target) => {
                self.axes
                    .iter()
                    .find(|a| a.target == target)
                    .and_then(|a| match source {
                        BindingSource::Controller => a.controller.clone(),
                        BindingSource::Keyboard => (a.negative_key.is_some()
                            || a.positive_key.is_some())
                        .then(|| PhysicalBinding::DigitalAxis {
                            negative: a.negative_key.clone(),
                            positive: a.positive_key.clone(),
                        }),
                    })
            }
            Ps2Target::AxisDirection { axis, positive } => self
                .axes
                .iter()
                .find(|a| a.target == axis)
                .and_then(|a| match source {
                    BindingSource::Keyboard => if positive {
                        &a.positive_key
                    } else {
                        &a.negative_key
                    }
                    .clone()
                    .map(PhysicalBinding::Key),
                    BindingSource::Controller => None,
                }),
        }
    }
    fn assign(
        &mut self,
        target: Ps2Target,
        source: BindingSource,
        binding: Option<PhysicalBinding>,
    ) -> Result<(), String> {
        match (target, source) {
            (Ps2Target::Button(target), BindingSource::Controller) => {
                let row = self
                    .buttons
                    .iter_mut()
                    .find(|b| b.target == target)
                    .ok_or("Missing PS2 button row")?;
                if binding.as_ref().is_some_and(|b| {
                    matches!(
                        b,
                        PhysicalBinding::Key(_)
                            | PhysicalBinding::DigitalAxis { .. }
                            | PhysicalBinding::Axis { .. }
                    )
                }) {
                    return Err(
                        "Choose a physical button, hat direction, trigger or stick direction"
                            .into(),
                    );
                }
                row.controller = binding;
            }
            (Ps2Target::Button(target), BindingSource::Keyboard) => {
                let key = match binding {
                    None => None,
                    Some(PhysicalBinding::Key(key)) => Some(key),
                    _ => return Err("Choose a keyboard key".into()),
                };
                self.buttons
                    .iter_mut()
                    .find(|b| b.target == target)
                    .ok_or("Missing PS2 button row")?
                    .keyboard = key;
            }
            (Ps2Target::Axis(target), BindingSource::Controller) => {
                if binding
                    .as_ref()
                    .is_some_and(|b| !matches!(b, PhysicalBinding::Axis { .. }))
                {
                    return Err("Choose an analog axis".into());
                }
                self.axes
                    .iter_mut()
                    .find(|a| a.target == target)
                    .ok_or("Missing PS2 axis row")?
                    .controller = binding;
            }
            (Ps2Target::Axis(target), BindingSource::Keyboard) => {
                let (negative, positive) = match binding {
                    None => (None, None),
                    Some(PhysicalBinding::DigitalAxis { negative, positive }) => {
                        (negative, positive)
                    }
                    _ => return Err("Edit the two digital stick directions separately".into()),
                };
                let row = self
                    .axes
                    .iter_mut()
                    .find(|a| a.target == target)
                    .ok_or("Missing PS2 axis row")?;
                row.negative_key = negative;
                row.positive_key = positive;
            }
            (Ps2Target::AxisDirection { axis, positive }, BindingSource::Keyboard) => {
                let key = match binding {
                    None => None,
                    Some(PhysicalBinding::Key(key)) => Some(key),
                    _ => return Err("Choose a keyboard key".into()),
                };
                let row = self
                    .axes
                    .iter_mut()
                    .find(|a| a.target == axis)
                    .ok_or("Missing PS2 axis row")?;
                if positive {
                    row.positive_key = key;
                } else {
                    row.negative_key = key;
                }
            }
            (Ps2Target::AxisDirection { .. }, BindingSource::Controller) => {
                return Err(
                    "Assign the stick's analog axis; directional rows are digital keyboard inputs"
                        .into(),
                );
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ButtonBinding {
    pub target: Ps2Button,
    pub button: Option<usize>,
    #[serde(default)]
    pub hat_direction: Option<u16>,
    /// Older profiles implicitly used hat 0.
    #[serde(default)]
    pub hat_index: usize,
    #[serde(default)]
    pub trigger_axis: Option<usize>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct AxisBinding {
    pub target: Ps2Axis,
    pub axis: Option<usize>,
    pub invert: bool,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ControllerProfile {
    pub device_id: String,
    #[serde(default)]
    pub actions: Option<Vec<ActionBinding>>,
    #[serde(default)]
    pub mode: ControlsMode,
    #[serde(default)]
    pub base_mapping: Option<Ps2Mapping>,
    #[serde(default)]
    pub keyboard_overrides: Vec<ActionBinding>,
    #[serde(default = "default_direction_threshold")]
    pub direction_threshold: f32,
    pub buttons: Vec<ButtonBinding>,
    pub axes: Vec<AxisBinding>,
    pub stick_deadzone: f32,
    pub trigger_deadzone: f32,
}
impl ControllerProfile {
    pub(crate) fn unmapped(device_id: String) -> Self {
        Self {
            device_id,
            actions: None,
            mode: ControlsMode::Simple,
            base_mapping: Some(Ps2Mapping::keyboard_default()),
            keyboard_overrides: Vec::new(),
            direction_threshold: default_direction_threshold(),
            buttons: Ps2Button::ALL
                .into_iter()
                .map(|target| ButtonBinding {
                    target,
                    button: None,
                    hat_direction: None,
                    hat_index: 0,
                    trigger_axis: None,
                })
                .collect(),
            axes: Ps2Axis::ALL
                .into_iter()
                .map(|target| AxisBinding {
                    target,
                    axis: None,
                    invert: false,
                })
                .collect(),
            stick_deadzone: 0.15,
            trigger_deadzone: 0.10,
        }
    }
    /// Caller must identify these layouts from supported device identity and capabilities.
    pub(crate) fn built_in(device_id: String, xbox: bool, sony: bool) -> Self {
        let mut p = Self::unmapped(device_id);
        if !xbox && !sony {
            return p;
        }
        let pairs = if xbox {
            vec![
                (Ps2Button::Cross, 0),
                (Ps2Button::Circle, 1),
                (Ps2Button::Square, 2),
                (Ps2Button::Triangle, 3),
                (Ps2Button::L1, 4),
                (Ps2Button::R1, 5),
                (Ps2Button::Select, 6),
                (Ps2Button::Start, 7),
                (Ps2Button::L3, 8),
                (Ps2Button::R3, 9),
            ]
        } else {
            vec![
                (Ps2Button::Square, 0),
                (Ps2Button::Cross, 1),
                (Ps2Button::Circle, 2),
                (Ps2Button::Triangle, 3),
                (Ps2Button::L1, 4),
                (Ps2Button::R1, 5),
                (Ps2Button::L2, 6),
                (Ps2Button::R2, 7),
                (Ps2Button::Select, 8),
                (Ps2Button::Start, 9),
                (Ps2Button::L3, 10),
                (Ps2Button::R3, 11),
            ]
        };
        for (target, index) in pairs {
            if let Some(binding) = p.buttons.iter_mut().find(|b| b.target == target) {
                binding.button = Some(index);
            }
        }
        for (target, angle) in [
            (Ps2Button::Up, 0),
            (Ps2Button::Right, 9000),
            (Ps2Button::Down, 18000),
            (Ps2Button::Left, 27000),
        ] {
            if let Some(binding) = p.buttons.iter_mut().find(|b| b.target == target) {
                binding.hat_direction = Some(angle);
            }
        }
        for (binding, index) in
            p.axes
                .iter_mut()
                .zip(if xbox { [0, 1, 2, 3] } else { [0, 1, 2, 5] })
        {
            binding.axis = Some(index);
        }
        if let Some(binding) = p.buttons.iter_mut().find(|b| b.target == Ps2Button::L2) {
            binding.trigger_axis = Some(if xbox { 4 } else { 3 });
        }
        if let Some(binding) = p.buttons.iter_mut().find(|b| b.target == Ps2Button::R2) {
            binding.trigger_axis = Some(if xbox { 5 } else { 4 });
        }
        p.base_mapping = Ps2Mapping::from_legacy(&p);
        p
    }
    pub(crate) fn for_device(device: &ControllerDeviceView) -> Self {
        let mut profile = Self::built_in(
            device.id.clone(),
            device.kind == DeviceKind::Xbox,
            matches!(device.kind, DeviceKind::DualShock4 | DeviceKind::DualSense),
        );
        for binding in &mut profile.buttons {
            binding.button = binding
                .button
                .filter(|i| device.available_buttons.contains(i));
            binding.trigger_axis = binding
                .trigger_axis
                .filter(|i| device.available_axes.contains(i));
            if !device.available_hats.contains(&binding.hat_index) {
                binding.hat_direction = None;
            }
        }
        for axis in &mut profile.axes {
            axis.axis = axis.axis.filter(|i| device.available_axes.contains(i));
        }
        if let Some(base) = &mut profile.base_mapping {
            for row in &mut base.buttons {
                row.controller = row
                    .controller
                    .take()
                    .filter(|b| device.binding_available(b));
            }
            for row in &mut base.axes {
                row.controller = row
                    .controller
                    .take()
                    .filter(|b| device.binding_available(b));
            }
        }
        profile
    }
    #[cfg(test)]
    pub(crate) fn action_bindings(&self) -> std::borrow::Cow<'_, [ActionBinding]> {
        let mut bindings = inherited_actions(self.base_mapping.as_ref(), BindingSource::Controller);
        if self.mode == ControlsMode::Advanced {
            for custom in self.actions.iter().flatten() {
                if let Some(row) = bindings.iter_mut().find(|b| b.action == custom.action) {
                    *row = custom.clone();
                } else {
                    bindings.push(custom.clone());
                }
            }
        }
        std::borrow::Cow::Owned(bindings)
    }
    #[cfg(test)]
    pub(crate) fn mapped_button_down(
        &self,
        target: Ps2Button,
        buttons: &[bool],
        axes: &[f32],
        hats: &[Option<u16>],
    ) -> bool {
        self.buttons.iter().filter(|b| b.target == target).any(|b| {
            if let Some(index) = b.trigger_axis {
                return axes.get(index).is_some_and(|v| {
                    v.is_finite() && (v.clamp(-1.0, 1.0) + 1.0) * 0.5 > self.trigger_deadzone
                });
            }
            let button = b
                .button
                .and_then(|i| buttons.get(i))
                .copied()
                .unwrap_or(false);
            let hat = b
                .hat_direction
                .zip(hats.get(b.hat_index).copied().flatten())
                .is_some_and(|(wanted, actual)| {
                    let distance = (i32::from(wanted) - i32::from(actual)).unsigned_abs();
                    distance.min(36000 - distance.min(36000)) <= 4500
                });
            hat || button
        })
    }
    #[cfg(test)]
    pub(crate) fn mapped_pressure(
        &self,
        target: Ps2Button,
        buttons: &[bool],
        axes: &[f32],
        hats: &[Option<u16>],
    ) -> u8 {
        let trigger = self
            .buttons
            .iter()
            .filter(|b| b.target == target)
            .filter_map(|b| b.trigger_axis.and_then(|i| axes.get(i)))
            .filter(|v| v.is_finite())
            .map(|v| ((v.clamp(-1.0, 1.0) + 1.0) * 0.5 * 255.0).round() as u8)
            .max()
            .unwrap_or(0);
        let digital = self.buttons.iter().filter(|b| b.target == target).any(|b| {
            b.button
                .and_then(|i| buttons.get(i))
                .copied()
                .unwrap_or(false)
                || b.hat_direction
                    .zip(hats.get(b.hat_index).copied().flatten())
                    .is_some_and(|(wanted, actual)| {
                        let distance =
                            (i32::from(wanted) - i32::from(actual)).unsigned_abs() % 36000;
                        distance.min(36000 - distance) <= 4500
                    })
        });
        if self.buttons.iter().filter(|b| b.target == target).any(|b| {
            b.trigger_axis
                .and_then(|i| axes.get(i))
                .is_some_and(|v| v.is_finite())
        }) {
            trigger
        } else if digital {
            255
        } else {
            0
        }
    }
    #[cfg(test)]
    fn raw_axis_value(&self, target: Ps2Axis, raw: &[f32]) -> f32 {
        let Some(binding) = self.axes.iter().find(|b| b.target == target) else {
            return 0.0;
        };
        let value = binding
            .axis
            .and_then(|i| raw.get(i))
            .copied()
            .unwrap_or(0.0);
        if !value.is_finite() {
            return 0.0;
        }
        value.clamp(-1.0, 1.0) * if binding.invert { -1.0 } else { 1.0 }
    }
    #[cfg(test)]
    pub(crate) fn stick_pair(&self, x: Ps2Axis, y: Ps2Axis, raw: &[f32]) -> [f32; 2] {
        let x = self.raw_axis_value(x, raw);
        let y = self.raw_axis_value(y, raw);
        let magnitude = x.hypot(y);
        let deadzone = if self.stick_deadzone.is_finite() {
            self.stick_deadzone.clamp(0.0, 0.95)
        } else {
            0.15
        };
        if magnitude <= deadzone {
            return [0.0, 0.0];
        }

        let radial = (magnitude.min(1.0) - deadzone) / (1.0 - deadzone);
        let square_edge = x.abs().max(y.abs());
        let scale = radial / square_edge;
        [x * scale, y * scale]
    }
}
/// Whether the game picks windowed or full screen. On macOS and iOS the OS
/// owns it (the window's green button, Ctrl+Cmd+F; iOS is always full screen),
/// so Settings shows no Display Mode row and the game never resizes the window.
pub(crate) const WINDOW_MODE_SETTING: bool = !cfg!(target_vendor = "apple");
/// DualSense HD haptics drive the pad's USB audio endpoint through WASAPI.
/// Elsewhere a DualSense offers the same Vibration choices as any pad.
pub(crate) const DUALSENSE_HD_HAPTICS: bool = cfg!(windows);
/// iOS routes sound itself (Control Center, AirPlay, headphones), so Settings
/// shows no Output Device row there; the stored choice is kept.
pub(crate) const OUTPUT_DEVICE_SETTING: bool = !cfg!(target_os = "ios");
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct GameSettings {
    /// Transient native Camp draft. Persistence belongs to ConfigState/save.
    #[serde(skip)]
    pub vibration: bool,
    /// Transient native Camp draft; persisted in ConfigState and normal saves.
    #[serde(skip)]
    pub battle_camera_homing: bool,
    pub binding_version: u32,
    pub binding_revision: u64,
    pub keyboard_actions: Vec<ActionBinding>,
    pub keyboard_mode: ControlsMode,
    pub keyboard_base: Option<Ps2Mapping>,
    pub aspect_ratio: AspectRatio,
    /// Ignored, and its Display Mode row hidden, where the OS owns full
    /// screen ([`WINDOW_MODE_SETTING`]).
    pub fullscreen: bool,
    /// With `fullscreen`: an exclusive display mode instead of borderless.
    pub exclusive_fullscreen: bool,
    pub selected_device: Option<String>,
    /// A saved explicit selection, including None, must not be replaced by
    /// first-controller initialization or disconnect discovery.
    pub controls_initialized: bool,
    pub profiles: Vec<ControllerProfile>,
    pub remember_boot_source: bool,
    pub boot_source: Option<PathBuf>,
    pub audio_device: Option<String>,
    pub dualsense_feedback: DualSenseFeedback,
    /// Percent; one of HAPTIC_STRENGTHS.
    #[serde(default = "default_haptic_strength")]
    pub haptic_strength: u8,
}
impl Default for GameSettings {
    fn default() -> Self {
        Self {
            vibration: false,
            battle_camera_homing: false,
            binding_version: 3,
            binding_revision: 0,
            keyboard_actions: Vec::new(),
            keyboard_mode: ControlsMode::Simple,
            keyboard_base: Some(Ps2Mapping::keyboard_default()),
            aspect_ratio: AspectRatio::Wide16x9,
            fullscreen: false,
            exclusive_fullscreen: false,
            selected_device: None,
            controls_initialized: false,
            profiles: Vec::new(),
            remember_boot_source: true,
            boot_source: None,
            audio_device: None,
            dualsense_feedback: DualSenseFeedback::Haptics,
            haptic_strength: default_haptic_strength(),
        }
    }
}
impl GameSettings {
    pub(crate) fn load() -> Self {
        crate::settings_service::load_game_snapshot()
    }
    pub(crate) fn read(path: &Path) -> io::Result<Self> {
        if fs::metadata(path)?.len() > 256 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "game settings too large",
            ));
        }
        Self::from_json_bytes(&fs::read(path)?)
    }
    pub(crate) fn from_json_bytes(bytes: &[u8]) -> io::Result<Self> {
        let value: serde_json::Value = serde_json::from_slice(bytes).map_err(io::Error::other)?;
        let version = value
            .get("binding_version")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(1);
        let had_initialization_marker = value.get("controls_initialized").is_some();
        let mut settings: Self = serde_json::from_value(value).map_err(io::Error::other)?;
        // Presence is read before legacy migration fills missing default rows.
        // An explicitly saved recording shortcut remains the user's choice.
        let saved_playtest_keyboard = saved_playtest_bindings(&settings.keyboard_actions);
        let saved_profile_playtest_keyboard: Vec<[bool; 2]> = settings
            .profiles
            .iter()
            .map(|profile| {
                let explicit = saved_playtest_bindings(&profile.keyboard_overrides);
                std::array::from_fn(|index| {
                    explicit[index] || (version < 3 && saved_playtest_keyboard[index])
                })
            })
            .collect();
        if !had_initialization_marker {
            // Earlier saved files already contain the user's selection. In
            // particular, None may be an intentional keyboard-only choice.
            settings.controls_initialized = true;
        }
        if !settings.remember_boot_source {
            settings.boot_source = None;
        }
        for profile in &mut settings.profiles {
            profile.stick_deadzone = finite_calibration(profile.stick_deadzone, 0.15, 0.0);
            profile.trigger_deadzone = finite_calibration(profile.trigger_deadzone, 0.10, 0.0);
            profile.direction_threshold =
                finite_calibration(profile.direction_threshold, 0.5, 0.05);
            for binding in &mut profile.buttons {
                binding.button = binding.button.filter(|i| *i < 128);
                binding.trigger_axis = binding.trigger_axis.filter(|i| *i < 8);
                if binding.hat_index >= 4 {
                    binding.hat_index = 0;
                    binding.hat_direction = None;
                }
                binding.hat_direction = binding
                    .hat_direction
                    .filter(|a| [0, 9000, 18000, 27000].contains(a));
            }
            for axis in &mut profile.axes {
                axis.axis = axis.axis.filter(|i| *i < 8);
            }
        }
        if version < 3 {
            let mut legacy_keys = settings.keyboard_actions.clone();
            let keyboard_defaults = game_actions::keyboard_defaults();
            // Older readers added missing action rows at their old defaults.
            // Reproduce that behavior before deriving sparse overrides.
            for default in &keyboard_defaults {
                if !legacy_keys.iter().any(|a| a.action == default.action) {
                    legacy_keys.push(default.clone());
                }
            }
            let keyboard_customized =
                !explicit_differences(&legacy_keys, &keyboard_defaults).is_empty();
            settings.keyboard_mode = if !keyboard_customized {
                ControlsMode::Simple
            } else {
                ControlsMode::Advanced
            };
            settings.keyboard_base = Some(Ps2Mapping::keyboard_default());
            settings.keyboard_actions = if keyboard_customized {
                explicit_differences(
                    &legacy_keys,
                    &inherited_actions(settings.keyboard_base.as_ref(), BindingSource::Keyboard),
                )
            } else {
                Vec::new()
            };
            for profile in &mut settings.profiles {
                // This is a one-time load migration. Drawing/opening a view never
                // regenerates mappings or tries to collapse contextual actions.
                let legacy = profile
                    .actions
                    .clone()
                    .unwrap_or_else(|| game_actions::migrate_controller(profile));
                profile.base_mapping = Ps2Mapping::from_legacy(profile);
                let inherited =
                    inherited_actions(profile.base_mapping.as_ref(), BindingSource::Controller);
                profile.actions = Some(explicit_differences(&legacy, &inherited));
                profile.mode = if profile.actions.as_ref().is_some_and(|a| !a.is_empty())
                    || keyboard_customized
                    || profile.base_mapping.is_none()
                {
                    ControlsMode::Advanced
                } else {
                    ControlsMode::Simple
                };
                // A controller-only action profile may have no base pad. Its
                // existing keyboard controls still work, and legacy Advanced
                // stick actions which were empty must stay empty until edited.
                profile.keyboard_overrides = if profile.mode == ControlsMode::Advanced {
                    explicit_differences(
                        &legacy_keys,
                        &inherited_actions(profile.base_mapping.as_ref(), BindingSource::Keyboard),
                    )
                } else {
                    Vec::new()
                };
            }
        }
        settings.binding_version = 3;
        preserve_existing_playtest_keys(
            settings.keyboard_base.as_ref(),
            &mut settings.keyboard_actions,
            saved_playtest_keyboard,
        );
        for (profile, explicit) in settings
            .profiles
            .iter_mut()
            .zip(saved_profile_playtest_keyboard)
        {
            preserve_existing_playtest_keys(
                profile.base_mapping.as_ref(),
                &mut profile.keyboard_overrides,
                explicit,
            );
        }
        settings.validate()?;
        Ok(settings)
    }
    /// Strict draft validation is independent of the presentation and file I/O.
    /// Load migration sanitizes historical raw indices before calling this.
    pub(crate) fn validate(&self) -> io::Result<()> {
        let invalid = |message| io::Error::new(io::ErrorKind::InvalidData, message);
        if self
            .boot_source
            .as_ref()
            .is_some_and(|p| p.as_os_str().len() > 4096)
            || self.audio_device.as_ref().is_some_and(|s| s.len() > 4096)
            || self
                .selected_device
                .as_ref()
                .is_some_and(|s| s.len() > 4096)
        {
            return Err(invalid("invalid source or device length"));
        }
        if self.profiles.len() > 64 {
            return Err(invalid("too many controller profiles"));
        }
        if !valid_bindings(&self.keyboard_actions) || !valid_base(self.keyboard_base.as_ref()) {
            return Err(invalid("invalid keyboard mapping bounds"));
        }
        for (index, profile) in self.profiles.iter().enumerate() {
            if self.profiles[..index]
                .iter()
                .any(|other| other.device_id == profile.device_id)
            {
                return Err(invalid("duplicate controller profile identity"));
            }
            if profile.device_id.len() > 4096
                || profile.buttons.len() > 64
                || profile.axes.len() > 16
                || ![profile.stick_deadzone, profile.trigger_deadzone]
                    .into_iter()
                    .all(|v| v.is_finite() && (0.0..=0.95).contains(&v))
                || !profile.direction_threshold.is_finite()
                || !(0.05..=0.95).contains(&profile.direction_threshold)
                || profile.actions.as_ref().is_some_and(|a| !valid_bindings(a))
                || !valid_bindings(&profile.keyboard_overrides)
                || !valid_base(profile.base_mapping.as_ref())
            {
                return Err(invalid("invalid controller profile or calibration bounds"));
            }
            if profile.buttons.iter().any(|b| {
                b.button.is_some_and(|i| i >= 128)
                    || b.trigger_axis.is_some_and(|i| i >= 8)
                    || b.hat_index >= 4
                    || b.hat_direction
                        .is_some_and(|a| ![0, 9000, 18000, 27000].contains(&a))
            }) || profile.axes.iter().any(|a| a.axis.is_some_and(|i| i >= 8))
            {
                return Err(invalid("invalid raw controller index"));
            }
        }
        Ok(())
    }
    pub(crate) fn save(&self) -> io::Result<()> {
        crate::settings_service::save_game_preferences(self)
    }
    /// Discovery supplies only attached devices: DirectInput uses
    /// DIEDFL_ATTACHEDONLY and XInput requires a successful state query. The
    /// view's `connected` flag describes the selected live poll, not discovery
    /// availability, so unselected attached entries are eligible here.
    pub(crate) fn initialize_connected_controller(
        &mut self,
        attached_devices: &[ControllerDeviceView],
    ) -> bool {
        if self.controls_initialized
            || self.selected_device.is_some()
            || !self.profiles.is_empty()
            || self.keyboard_mode != ControlsMode::Simple
            || !self.keyboard_actions.is_empty()
            || self.keyboard_base != Some(Ps2Mapping::keyboard_default())
        {
            return false;
        }
        let Some(device) = attached_devices.first() else {
            // With no controller, the complete Simple keyboard map remains
            // ready. A later first connection can still initialize a profile.
            return false;
        };
        self.selected_device = Some(device.id.clone());
        self.profiles.push(ControllerProfile::for_device(device));
        self.controls_initialized = true;
        self.binding_revision = self.binding_revision.wrapping_add(1);
        true
    }
    /// Hot-plug: a newly attached controller, or the first remaining one when
    /// the selected controller is unplugged, becomes the selection. Each
    /// controller keeps its own saved profile.
    pub(crate) fn follow_connected_controller(&mut self, device: &ControllerDeviceView) -> bool {
        if self.controls_initialized && self.selected_device.as_ref() == Some(&device.id) {
            return false;
        }
        self.selected_device = Some(device.id.clone());
        self.controls_initialized = true;
        if !self
            .profiles
            .iter()
            .any(|profile| profile.device_id == device.id)
        {
            let profile = controls::profile_with_keyboard_preferences(self, device);
            self.profiles.push(profile);
        }
        self.binding_revision = self.binding_revision.wrapping_add(1);
        true
    }
    /// Full Controls defaults return to the standard Simple PS2 map. Existing
    /// Advanced overrides stay saved as the inactive layer. The selected
    /// attached identity is preferred; otherwise an attached controller is
    /// selected explicitly by this reset.
    pub(crate) fn restore_controls_defaults(
        &mut self,
        attached_devices: &[ControllerDeviceView],
    ) -> bool {
        let before = self.clone();
        let device = self
            .selected_device
            .as_ref()
            .and_then(|id| attached_devices.iter().find(|device| &device.id == id))
            .or_else(|| attached_devices.first());
        if let Some(device) = device {
            self.selected_device = Some(device.id.clone());
            if !self
                .profiles
                .iter()
                .any(|profile| profile.device_id == device.id)
            {
                self.profiles.push(ControllerProfile::for_device(device));
            }
        }
        self.keyboard_mode = ControlsMode::Simple;
        self.keyboard_base = Some(Ps2Mapping::keyboard_default());
        self.controls_initialized = true;
        if let Some(profile) = self.selected_profile_mut() {
            let preset = device
                .filter(|device| device.id == profile.device_id)
                .map(ControllerProfile::for_device);
            profile.base_mapping = preset
                .as_ref()
                .and_then(|preset| preset.base_mapping.clone())
                .or_else(|| Ps2Mapping::from_legacy(profile))
                .or_else(|| Some(Ps2Mapping::keyboard_default()));
            if let Some(preset) = preset {
                profile.buttons = preset.buttons;
                profile.axes = preset.axes;
            }
            profile.mode = ControlsMode::Simple;
            profile.stick_deadzone = 0.15;
            profile.trigger_deadzone = 0.10;
            profile.direction_threshold = default_direction_threshold();
        }
        if *self == before {
            return false;
        }
        self.binding_revision = self.binding_revision.wrapping_add(1);
        true
    }
    pub(crate) fn selected_profile(&self) -> Option<&ControllerProfile> {
        let id = self.selected_device.as_ref()?;
        self.profiles.iter().find(|p| &p.device_id == id)
    }
    pub(crate) fn selected_profile_mut(&mut self) -> Option<&mut ControllerProfile> {
        let id = self.selected_device.as_ref()?;
        self.profiles.iter_mut().find(|p| &p.device_id == id)
    }
    pub(crate) fn controls_mode(&self) -> ControlsMode {
        self.selected_profile()
            .map_or(self.keyboard_mode, |p| p.mode)
    }
    pub(crate) fn controls_base(&self) -> Option<&Ps2Mapping> {
        if let Some(profile) = self.selected_profile() {
            profile.base_mapping.as_ref()
        } else {
            self.keyboard_base.as_ref()
        }
    }
    fn controls_base_mut(&mut self) -> Option<&mut Ps2Mapping> {
        if self.selected_profile().is_some() {
            self.selected_profile_mut()?.base_mapping.as_mut()
        } else {
            self.keyboard_base.as_mut()
        }
    }
    fn overrides(&self, source: BindingSource) -> &[ActionBinding] {
        match (self.selected_profile(), source) {
            (Some(profile), BindingSource::Controller) => profile.actions.as_deref().unwrap_or(&[]),
            (Some(profile), BindingSource::Keyboard) => &profile.keyboard_overrides,
            (None, BindingSource::Keyboard) => &self.keyboard_actions,
            (None, BindingSource::Controller) => &[],
        }
    }
    fn overrides_mut(&mut self, source: BindingSource) -> Option<&mut Vec<ActionBinding>> {
        if self.selected_profile().is_some() {
            let profile = self.selected_profile_mut()?;
            return Some(match source {
                BindingSource::Controller => profile.actions.get_or_insert_with(Vec::new),
                BindingSource::Keyboard => &mut profile.keyboard_overrides,
            });
        }
        (source == BindingSource::Keyboard).then_some(&mut self.keyboard_actions)
    }
    pub(crate) fn action_assignment(
        &self,
        action: &str,
        source: BindingSource,
    ) -> (Vec<PhysicalBinding>, bool) {
        if let Some(custom) = self.overrides(source).iter().find(|a| a.action == action) {
            return (custom.bindings.clone(), false);
        }
        (
            inherited_actions(self.controls_base(), source)
                .into_iter()
                .find(|a| a.action == action)
                .map(|a| a.bindings)
                .unwrap_or_default(),
            true,
        )
    }
    /// Both modes feed exactly one resolver. A custom contextual target removes
    /// its inherited output before its override is evaluated.
    pub(crate) fn resolve_keyboard(
        &self,
        context: InputContext,
        keys: &[String],
    ) -> game_actions::ResolvedInput {
        resolve_mapping(
            context,
            self.controls_base(),
            self.overrides(BindingSource::Keyboard),
            self.controls_mode(),
            BindingSource::Keyboard,
            keys,
            &[],
            &[],
            &[],
            0.15,
            0.10,
            self.selected_profile()
                .map_or(0.5, |p| p.direction_threshold),
        )
    }
    pub(crate) fn resolve_controller(
        &self,
        context: InputContext,
        buttons: &[bool],
        axes: &[f32],
        hats: &[Option<u16>],
    ) -> game_actions::ResolvedInput {
        let Some(profile) = self.selected_profile() else {
            return game_actions::ResolvedInput::default();
        };
        resolve_mapping(
            context,
            profile.base_mapping.as_ref(),
            profile.actions.as_deref().unwrap_or(&[]),
            profile.mode,
            BindingSource::Controller,
            &[],
            buttons,
            axes,
            hats,
            profile.stick_deadzone,
            profile.trigger_deadzone,
            profile.direction_threshold,
        )
    }
    /// Reset only the active layer. Calibration and the other mode's work stay
    /// intact; recognized presets are applied explicitly by ControlsEditor.
    pub(crate) fn reset_current_controls_mode(&mut self) {
        if let Some(profile) = self.selected_profile_mut() {
            match profile.mode {
                ControlsMode::Simple => {
                    profile.base_mapping = Ps2Mapping::from_legacy(profile)
                        .or_else(|| Some(Ps2Mapping::keyboard_default()))
                }
                ControlsMode::Advanced => {
                    profile.actions = Some(Vec::new());
                    profile.keyboard_overrides.clear();
                }
            }
        } else {
            match self.keyboard_mode {
                ControlsMode::Simple => self.keyboard_base = Some(Ps2Mapping::keyboard_default()),
                ControlsMode::Advanced => self.keyboard_actions.clear(),
            }
        }
        self.binding_revision = self.binding_revision.wrapping_add(1);
    }
    pub(crate) fn remembered_boot_source(&self) -> Option<&Path> {
        self.remember_boot_source
            .then_some(self.boot_source.as_deref())
            .flatten()
    }
}
fn finite_calibration(value: f32, fallback: f32, min: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, 0.95)
    } else {
        fallback
    }
}
fn valid_physical(binding: &PhysicalBinding) -> bool {
    match binding {
        PhysicalBinding::Key(key) => !key.is_empty() && key.len() <= 64,
        PhysicalBinding::Button(index) => *index < 128,
        PhysicalBinding::Hat { index, direction } => {
            *index < 4 && [0, 9000, 18000, 27000].contains(direction)
        }
        PhysicalBinding::Trigger(index)
        | PhysicalBinding::Axis { index, .. }
        | PhysicalBinding::AxisDirection { index, .. } => *index < 8,
        PhysicalBinding::DigitalAxis { negative, positive } => [negative, positive]
            .into_iter()
            .flatten()
            .all(|k| !k.is_empty() && k.len() <= 64),
    }
}
fn valid_bindings(bindings: &[ActionBinding]) -> bool {
    bindings.len() <= ACTIONS.len() * 2
        && bindings.iter().enumerate().all(|(index, b)| {
            !b.action.is_empty()
                && b.action.len() <= 64
                && b.bindings.len() <= 8
                && b.bindings.iter().all(valid_physical)
                && !bindings[..index]
                    .iter()
                    .any(|other| other.action == b.action)
        })
}
fn valid_base(base: Option<&Ps2Mapping>) -> bool {
    base.is_none_or(|base| {
        base.buttons.len() == 16
            && base.axes.len() == 4
            && Ps2Button::ALL
                .iter()
                .all(|target| base.buttons.iter().filter(|b| &b.target == target).count() == 1)
            && Ps2Axis::ALL
                .iter()
                .all(|target| base.axes.iter().filter(|a| &a.target == target).count() == 1)
            && base.buttons.iter().all(|b| {
                b.controller.as_ref().is_none_or(|p| {
                    valid_physical(p)
                        && !matches!(
                            p,
                            PhysicalBinding::Key(_)
                                | PhysicalBinding::DigitalAxis { .. }
                                | PhysicalBinding::Axis { .. }
                        )
                }) && b
                    .keyboard
                    .as_ref()
                    .is_none_or(|k| !k.is_empty() && k.len() <= 64)
            })
            && base.axes.iter().all(|a| {
                a.controller
                    .as_ref()
                    .is_none_or(|p| valid_physical(p) && matches!(p, PhysicalBinding::Axis { .. }))
                    && [&a.negative_key, &a.positive_key]
                        .into_iter()
                        .flatten()
                        .all(|k| !k.is_empty() && k.len() <= 64)
            })
    })
}
fn explicit_differences(
    bindings: &[ActionBinding],
    inherited: &[ActionBinding],
) -> Vec<ActionBinding> {
    bindings
        .iter()
        .filter(|binding| {
            inherited
                .iter()
                .find(|b| b.action == binding.action)
                .is_none_or(|b| b.bindings != binding.bindings)
        })
        .cloned()
        .collect()
}
const PLAYTEST_ACTION_IDS: [&str; 2] = ["toggle_playtest", "mark_playtest_moment"];
fn saved_playtest_bindings(bindings: &[ActionBinding]) -> [bool; 2] {
    PLAYTEST_ACTION_IDS.map(|id| bindings.iter().any(|binding| binding.action == id))
}
fn preserve_existing_playtest_keys(
    base: Option<&Ps2Mapping>,
    overrides: &mut Vec<ActionBinding>,
    explicit: [bool; 2],
) {
    for (id, explicit) in PLAYTEST_ACTION_IDS.into_iter().zip(explicit) {
        if explicit || overrides.iter().any(|binding| binding.action == id) {
            continue;
        }
        let Some(key) = game_actions::action(id).and_then(|action| action.key) else {
            continue;
        };
        let physical = PhysicalBinding::Key(key.into());
        let conflicts_with_pad = base.is_some_and(|base| {
            base.buttons
                .iter()
                .any(|row| row.keyboard.as_deref() == Some(key))
                || base.axes.iter().any(|row| {
                    row.negative_key.as_deref() == Some(key)
                        || row.positive_key.as_deref() == Some(key)
                })
        });
        let conflicts_with_override = overrides.iter().any(|binding| {
            binding
                .bindings
                .iter()
                .any(|binding| binding.overlaps(&physical))
        });
        if conflicts_with_pad || conflicts_with_override {
            overrides.push(ActionBinding {
                action: id.into(),
                bindings: Vec::new(),
            });
        }
    }
}
fn inherited_actions(base: Option<&Ps2Mapping>, source: BindingSource) -> Vec<ActionBinding> {
    ACTIONS
        .iter()
        .map(|action| ActionBinding {
            action: action.id.into(),
            bindings: if action.application.is_some() {
                if source == BindingSource::Keyboard {
                    action
                        .key
                        .map(|k| vec![PhysicalBinding::Key(k.into())])
                        .unwrap_or_default()
                } else {
                    Vec::new()
                }
            } else {
                action
                    .axis
                    .map(|i| Ps2Target::Axis(Ps2Axis::ALL[i]))
                    .or_else(|| game_actions::button_for_bit(action.bit).map(Ps2Target::Button))
                    .and_then(|target| base.and_then(|base| base.binding(target, source)))
                    .into_iter()
                    .collect()
            },
        })
        .collect()
}
const PRESSURE_BITS: [u16; 12] = [
    32, 128, 16, 64, 4096, 8192, 16384, 32768, 1024, 2048, 256, 512,
];
fn resolve_mapping(
    context: InputContext,
    base: Option<&Ps2Mapping>,
    overrides: &[ActionBinding],
    mode: ControlsMode,
    source: BindingSource,
    keys: &[String],
    buttons: &[bool],
    axes: &[f32],
    hats: &[Option<u16>],
    deadzone: f32,
    trigger_deadzone: f32,
    direction_threshold: f32,
) -> game_actions::ResolvedInput {
    let mut result = game_actions::ResolvedInput::default();
    if let Some(base) = base {
        for row in &base.buttons {
            if let Some(physical) = base.binding(Ps2Target::Button(row.target), source) {
                let value = game_actions::physical_value(
                    &physical,
                    keys,
                    buttons,
                    axes,
                    hats,
                    deadzone,
                    trigger_deadzone,
                    direction_threshold,
                );
                if value > 0.0 {
                    result.held |= row.target.bit();
                }
                if let Some(index) = PRESSURE_BITS.iter().position(|b| *b == row.target.bit()) {
                    let pressure = match physical {
                        PhysicalBinding::Trigger(index) => axes
                            .get(index)
                            .copied()
                            .filter(|v| v.is_finite())
                            .map_or(0.0, |v| (v.clamp(-1.0, 1.0) + 1.0) * 0.5),
                        _ => value.max(0.0),
                    };
                    result.pressure[index] = (pressure * 255.0).round() as u8;
                }
            }
        }
        for row in &base.axes {
            if let Some(physical) = base.binding(Ps2Target::Axis(row.target), source) {
                result.sticks[row.target.index()] = game_actions::physical_value(
                    &physical,
                    keys,
                    buttons,
                    axes,
                    hats,
                    0.0,
                    trigger_deadzone,
                    direction_threshold,
                );
            }
        }
    }
    // Application defaults remain reachable in Simple; Advanced explicitly
    // customizes them. Disabling a recording shortcut also applies in Simple,
    // so loading an older custom F7/F8 mapping cannot opt into recording.
    // Application actions are evaluated once, outside the PS2 base mapping.
    let mut actions: Vec<_> = inherited_actions(None, source)
        .into_iter()
        .filter(|a| game_actions::action(&a.action).is_some_and(|a| a.application.is_some()))
        .collect();
    for custom in overrides.iter().filter(|custom| {
        mode == ControlsMode::Advanced
            || (source == BindingSource::Keyboard
                && custom.bindings.is_empty()
                && PLAYTEST_ACTION_IDS.contains(&custom.action.as_str()))
    }) {
        if let Some(action) =
            game_actions::action(&custom.action).filter(|a| a.group.active(context))
        {
            result.held &= !action.bit;
            if let Some(index) = PRESSURE_BITS.iter().position(|b| *b == action.bit) {
                result.pressure[index] = 0;
            }
            if let Some(index) = action.axis {
                result.sticks[index] = 0.0;
            }
        }
        if let Some(row) = actions.iter_mut().find(|row| row.action == custom.action) {
            *row = custom.clone();
        } else {
            actions.push(custom.clone());
        }
    }
    // Calibrate the final raw axis pair once. Combining an inherited horizontal
    // axis with a custom vertical axis must not apply two different radial gates.
    let custom = game_actions::resolve_raw(
        context,
        &actions,
        keys,
        buttons,
        axes,
        hats,
        deadzone,
        trigger_deadzone,
        direction_threshold,
    );
    result.held |= custom.held;
    for (dst, src) in result.pressure.iter_mut().zip(custom.pressure) {
        *dst = (*dst).max(src);
    }
    for binding in &actions {
        if let Some(index) = game_actions::action(&binding.action)
            .filter(|a| a.group.active(context))
            .and_then(|a| a.axis)
        {
            result.sticks[index] = custom.sticks[index];
        }
    }
    game_actions::calibrate_sticks(&mut result.sticks, deadzone);
    result.applications = custom.applications;
    result
}
/// Host supplies only raw readings and stable IDs; no guessed controller layout.
#[derive(Clone, Debug)]
pub(crate) struct ControllerDeviceView {
    pub id: String,
    pub name: String,
    pub buttons: Vec<bool>,
    pub axes: Vec<f32>,
    pub hats: Vec<Option<u16>>,
    pub available_buttons: Vec<usize>,
    pub available_axes: Vec<usize>,
    pub available_hats: Vec<usize>,
    pub connected: bool,
    pub kind: DeviceKind,
    pub vendor_id: Option<u16>,
    pub product_id: Option<u16>,
}
impl ControllerDeviceView {
    pub(crate) fn friendly_name(&self) -> String {
        if self.kind == DeviceKind::Generic {
            self.name.clone()
        } else {
            self.kind.friendly_name().into()
        }
    }
    pub(crate) fn display_name(&self, devices: &[ControllerDeviceView]) -> String {
        let name = self.friendly_name();
        if devices.iter().filter(|d| d.friendly_name() == name).count() <= 1 {
            return name;
        }
        // GUID strings can share a long device-class suffix. Derive this
        // display-only discriminator from the whole stable identity.
        let hash = self.id.bytes().fold(0x811c9dc5_u32, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(0x01000193)
        });
        let suffix = format!("{hash:08x}");
        format!("{name} ({suffix})")
    }
    pub(crate) fn binding_available(&self, binding: &PhysicalBinding) -> bool {
        match binding {
            PhysicalBinding::Button(index) => self.available_buttons.contains(index),
            PhysicalBinding::Hat { index, .. } => self.available_hats.contains(index),
            PhysicalBinding::Trigger(index)
            | PhysicalBinding::Axis { index, .. }
            | PhysicalBinding::AxisDirection { index, .. } => self.available_axes.contains(index),
            PhysicalBinding::Key(_) | PhysicalBinding::DigitalAxis { .. } => true,
        }
    }
}

#[path = "game_settings_controls.rs"]
mod controls;
pub(crate) use controls::{
    BindingCapture, BindingConflict, BindingEditTarget, ControlsBindingRow, ControlsEditor,
    physical_choices,
};

#[cfg(test)]
#[path = "../tests/unit/game_settings/tests.rs"]
mod tests;
