//! Game-only settings and an explicit, device-locked controller mapping editor.
use crate::game_actions::{self, ACTIONS, ActionBinding, ActionGroup, PhysicalBinding};
use crate::settings_text::localize;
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
    /// Fit to window: the game runs as 4:3 or 16:9, whichever the window
    /// suits, and the picture fills whatever rectangle it is given.
    FitWindow,
}
impl AspectRatio {
    /// The engine's wide-display bit. Under Fit to
    /// window it is the base the window chose ([`crate::geometry_view::fit_base`]),
    /// which every settled resize redecides.
    #[must_use]
    pub(crate) fn wide_display(self) -> bool {
        match self {
            Self::Standard4x3 => false,
            Self::Wide16x9 => true,
            Self::FitWindow => {
                crate::geometry_view::fit_base() == lycoris_render::view::DisplayMode::SixteenNine
            }
        }
    }

    /// The choice before the player makes one: Fit to window on iOS, where
    /// screens come in every shape (iPad 4:3, iPhones near 19.5:9, Split
    /// View, foldables), 16:9 elsewhere. Saved settings keep their own.
    #[must_use]
    pub(crate) const fn first_run() -> Self {
        if cfg!(target_os = "ios") {
            Self::FitWindow
        } else {
            Self::Wide16x9
        }
    }

    #[must_use]
    pub(crate) const fn fit_window(self) -> bool {
        matches!(self, Self::FitWindow)
    }

    /// The display mode the picture and the 2-D plane are composed at.
    #[must_use]
    pub(crate) fn display_mode(self) -> lycoris_render::view::DisplayMode {
        if self.wide_display() {
            lycoris_render::view::DisplayMode::SixteenNine
        } else {
            lycoris_render::view::DisplayMode::FourThree
        }
    }
}

/// The FMV aspect, a setting of its own rather than the game aspect bit at
/// the time a movie starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum MovieAspect {
    /// The movie as encoded.
    Standard4x3,
    /// The game's own widescreen correction.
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
    /// The game font's glyph word for this button, where it has one.
    pub(crate) fn glyph_word(self) -> Option<u16> {
        let index = match self {
            Self::Circle => 0,
            Self::Cross => 1,
            Self::Square => 2,
            Self::Triangle => 3,
            Self::R1 => 4,
            Self::R2 => 5,
            Self::L1 => 6,
            Self::L2 => 7,
            _ => return None,
        };
        Some(crate::settings_draw::PAD_GLYPH_FIRST + index)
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
            Self::Button(button) => localize(button.label()).into(),
            Self::Axis(axis) => localize(axis.label()).into(),
            Self::AxisDirection { axis, positive } => localize(&format!(
                "{} Stick {}",
                if axis.index() < 2 { "Left" } else { "Right" },
                match (axis.index() % 2 == 1, positive) {
                    (true, false) => "Up",
                    (true, true) => "Down",
                    (false, false) => "Left",
                    (false, true) => "Right",
                }
            ))
            .to_owned(),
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
/// One virtual game pad per profile. Controller and keyboard columns share target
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
    /// Faces follow the pad's positions: its bottom face button is Cross.
    pub(crate) fn built_in(device_id: String, layout: PadLayout) -> Self {
        let mut p = Self::unmapped(device_id);
        let pairs = match layout {
            PadLayout::Xbox => vec![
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
            ],
            PadLayout::SwitchPro => vec![
                (Ps2Button::Cross, 0),
                (Ps2Button::Circle, 1),
                (Ps2Button::Square, 2),
                (Ps2Button::Triangle, 3),
                (Ps2Button::L1, 4),
                (Ps2Button::R1, 5),
                (Ps2Button::L2, 6),
                (Ps2Button::R2, 7),
                (Ps2Button::Select, 8),
                (Ps2Button::Start, 9),
                (Ps2Button::L3, 10),
                (Ps2Button::R3, 11),
            ],
            PadLayout::Sony | PadLayout::Standard => vec![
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
            ],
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
        let sticks = match layout {
            PadLayout::Xbox => [0, 1, 2, 3],
            PadLayout::SwitchPro => [0, 1, 3, 4],
            PadLayout::Sony | PadLayout::Standard => [0, 1, 2, 5],
        };
        for (binding, index) in p.axes.iter_mut().zip(sticks) {
            binding.axis = Some(index);
        }
        let triggers = match layout {
            PadLayout::Xbox => Some([4, 5]),
            PadLayout::Sony => Some([3, 4]),
            // Digital ZL/ZR; an unknown pad's spare axes may not rest like triggers.
            PadLayout::SwitchPro | PadLayout::Standard => None,
        };
        for (target, index) in [Ps2Button::L2, Ps2Button::R2]
            .into_iter()
            .zip(triggers.into_iter().flatten())
        {
            if let Some(binding) = p.buttons.iter_mut().find(|b| b.target == target) {
                binding.trigger_axis = Some(index);
            }
        }
        p.base_mapping = Ps2Mapping::from_legacy(&p);
        p
    }
    /// Every attached controller starts mapped: recognized pads by their own
    /// layout, any other pad by the common DirectInput one.
    pub(crate) fn for_device(device: &ControllerDeviceView) -> Self {
        let layout = PadLayout::of(device.kind);
        let mut profile = Self::built_in(device.id.clone(), layout);
        if matches!(layout, PadLayout::SwitchPro | PadLayout::Standard) {
            // The right stick is Z/Rz on most pads and Rx/Ry on the rest.
            let has = |index: &usize| device.available_axes.contains(index);
            let right = [[2, 5], [3, 4]]
                .into_iter()
                .find(|pair| pair.iter().all(has));
            for (binding, index) in profile.axes.iter_mut().skip(2).zip([0, 1]) {
                binding.axis = right.map(|pair| pair[index]);
            }
            // An unknown pad's D-pad is its first hat.
            if let Some(hat) = device.available_hats.first() {
                for binding in &mut profile.buttons {
                    binding.hat_index = *hat;
                }
            }
            profile.base_mapping = Ps2Mapping::from_legacy(&profile);
        }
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
    /// Whether any row reads the controller; keyboard columns don't count.
    pub(crate) fn reads_controller(&self) -> bool {
        let physical = |binding: &PhysicalBinding| {
            !matches!(
                binding,
                PhysicalBinding::Key(_) | PhysicalBinding::DigitalAxis { .. }
            )
        };
        self.base_mapping.as_ref().is_some_and(|base| {
            base.buttons.iter().any(|row| row.controller.is_some())
                || base.axes.iter().any(|row| row.controller.is_some())
        }) || self
            .actions
            .iter()
            .flatten()
            .any(|row| row.bindings.iter().any(physical))
            || self.buttons.iter().any(|b| {
                b.button.is_some() || b.trigger_axis.is_some() || b.hat_direction.is_some()
            })
            || self.axes.iter().any(|a| a.axis.is_some())
    }
    /// The attached pad's starting layout, for a profile that reads nothing
    /// from it (saved before every pad was mapped).
    fn starting_layout(&self, attached: &[ControllerDeviceView]) -> Option<Self> {
        if self.reads_controller() {
            return None;
        }
        let device = attached.iter().find(|d| d.id == self.device_id)?;
        Some(Self::for_device(device)).filter(Self::reads_controller)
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
/// How many recent games the desktop startup screen lists.
pub(crate) const RECENT_SOURCES: usize = 6;

fn recent_path(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Compare absolute game paths case-insensitively on Windows.
fn game_key(path: &Path) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(path.to_string_lossy().to_lowercase())
    } else {
        path.to_path_buf()
    }
}

/// `paths` in order without repeats.
fn distinct_games(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = std::collections::HashSet::new();
    paths
        .into_iter()
        .filter(|path| seen.insert(game_key(path)))
        .collect()
}

pub(crate) const OUTPUT_DEVICE_SETTING: bool = !cfg!(target_os = "ios");
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct GameSettings {
    /// Transient Camp Config draft. Persistence belongs to ConfigState/save.
    #[serde(skip)]
    pub vibration: bool,
    /// Transient Camp Config draft; persisted in ConfigState and normal saves.
    #[serde(skip)]
    pub battle_camera_homing: bool,
    pub binding_version: u32,
    pub binding_revision: u64,
    pub keyboard_actions: Vec<ActionBinding>,
    pub keyboard_mode: ControlsMode,
    pub keyboard_base: Option<Ps2Mapping>,
    pub aspect_ratio: AspectRatio,
    /// Fit to window: bars ease in while a script camera frames an event, so
    /// events keep the composition of the base the window chose, 4:3 or
    /// 16:9.
    #[serde(alias = "keep_events_16x9")]
    pub keep_events_framed: bool,
    /// None until chosen: the game aspect's own (Fit to window's base), so
    /// nothing changes for existing players.
    pub movie_aspect: Option<MovieAspect>,
    /// Ignored, and its Display Mode row hidden, where the OS owns full
    /// screen ([`WINDOW_MODE_SETTING`]).
    pub fullscreen: bool,
    /// With `fullscreen`: an exclusive display mode instead of borderless.
    pub exclusive_fullscreen: bool,
    pub selected_device: Option<String>,
    /// Background Input: the controller keeps working while the window is
    /// not in focus. Off by default.
    #[serde(default)]
    pub background_input: bool,
    /// Confirm Button: Circle confirms and Cross cancels in menus. Off by
    /// default.
    #[serde(default)]
    pub confirm_swapped: bool,
    /// Event Skip: scenes offer a skip prompt. Off by default.
    #[serde(default, deserialize_with = "event_skip_saved")]
    pub event_skip: bool,
    /// A saved explicit selection, including None, must not be replaced by
    /// first-controller initialization or disconnect discovery.
    pub controls_initialized: bool,
    pub profiles: Vec<ControllerProfile>,
    pub remember_boot_source: bool,
    pub boot_source: Option<PathBuf>,
    /// Games that loaded successfully, newest first, for the desktop
    /// startup screen's list ([`RECENT_SOURCES`] at most). An ISO that
    /// failed to load is never added.
    #[serde(default)]
    pub recent_sources: Vec<PathBuf>,
    pub audio_device: Option<String>,
    pub dualsense_feedback: DualSenseFeedback,
    /// Percent; one of HAPTIC_STRENGTHS.
    #[serde(default = "default_haptic_strength")]
    pub haptic_strength: u8,
    /// The touch controls' rows (touch platforms only).
    pub touch: TouchSettings,
}
/// The Controls page's touch rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct TouchSettings {
    /// Percent, 20..=100.
    pub opacity: u8,
    /// Percent, 70..=140.
    pub size: u8,
    pub haptics: bool,
    /// The layout mirrored left to right.
    pub left_handed: bool,
    /// A name under each button.
    pub names: bool,
}
impl Default for TouchSettings {
    fn default() -> Self {
        Self {
            opacity: 100,
            size: 100,
            haptics: true,
            left_handed: false,
            names: false,
        }
    }
}
impl TouchSettings {
    pub(crate) const OPACITY: std::ops::RangeInclusive<u8> = 20..=100;
    pub(crate) const SIZE: std::ops::RangeInclusive<u8> = 70..=140;
    /// What the overlay draws with, the stored values kept in range.
    pub(crate) fn style(self) -> crate::touch_overlay::TouchStyle {
        crate::touch_overlay::TouchStyle {
            opacity: f32::from(
                self.opacity
                    .clamp(*Self::OPACITY.start(), *Self::OPACITY.end()),
            ) / 100.0,
            size: f32::from(self.size.clamp(*Self::SIZE.start(), *Self::SIZE.end())) / 100.0,
            left_handed: self.left_handed,
            names: self.names,
        }
    }
}
impl GameSettings {
    /// The aspect movies are shown at: the FMV setting, else the game's.
    #[must_use]
    pub(crate) fn movie_display(&self) -> lycoris_render::view::DisplayMode {
        match self.movie_aspect {
            Some(MovieAspect::Standard4x3) => lycoris_render::view::DisplayMode::FourThree,
            Some(MovieAspect::Wide16x9) => lycoris_render::view::DisplayMode::SixteenNine,
            None => self.aspect_ratio.display_mode(),
        }
    }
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
            aspect_ratio: AspectRatio::first_run(),
            keep_events_framed: false,
            movie_aspect: None,
            fullscreen: false,
            exclusive_fullscreen: false,
            selected_device: None,
            background_input: false,
            confirm_swapped: false,
            event_skip: false,
            controls_initialized: false,
            profiles: Vec::new(),
            remember_boot_source: true,
            boot_source: None,
            recent_sources: Vec::new(),
            audio_device: None,
            dualsense_feedback: DualSenseFeedback::Haptics,
            haptic_strength: default_haptic_strength(),
            touch: TouchSettings::default(),
        }
    }
}
impl GameSettings {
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
        let mut settings: Self = serde_json::from_slice(bytes).map_err(io::Error::other)?;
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
        settings.binding_version = 3;
        // A shortcut whose action was removed stays in older files; drop it
        // so the controls page shows no stray row.
        let known = |binding: &ActionBinding| game_actions::action(&binding.action).is_some();
        settings.keyboard_actions.retain(known);
        for profile in &mut settings.profiles {
            profile.keyboard_overrides.retain(known);
            if let Some(actions) = &mut profile.actions {
                actions.retain(known);
            }
        }
        preserve_existing_playtest_keys(
            settings.keyboard_base.as_ref(),
            &mut settings.keyboard_actions,
        );
        for profile in &mut settings.profiles {
            preserve_existing_playtest_keys(
                profile.base_mapping.as_ref(),
                &mut profile.keyboard_overrides,
            );
        }
        settings.validate()?;
        Ok(settings)
    }
    /// Strict draft validation is independent of the presentation and file I/O.
    /// Loading sanitizes historical raw indices before calling this.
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
    /// Discovery supplies only attached devices: DirectInput uses
    /// DIEDFL_ATTACHEDONLY and XInput requires a successful state query. The
    /// view's `connected` flag describes the selected live poll, not discovery
    /// availability, so unselected attached entries can be chosen here.
    pub(crate) fn initialize_connected_controller(
        &mut self,
        attached_devices: &[ControllerDeviceView],
    ) -> bool {
        let mapped = self.map_unmapped_profiles(attached_devices);
        if self.controls_initialized
            || self.selected_device.is_some()
            || !self.profiles.is_empty()
            || self.keyboard_mode != ControlsMode::Simple
            || !self.keyboard_actions.is_empty()
            || self.keyboard_base != Some(Ps2Mapping::keyboard_default())
        {
            return mapped;
        }
        let Some(device) = attached_devices.first() else {
            // With no controller, the complete Simple keyboard map remains
            // ready. A later first connection can still initialize a profile.
            return mapped;
        };
        self.selected_device = Some(device.id.clone());
        self.profiles.push(ControllerProfile::for_device(device));
        self.controls_initialized = true;
        self.binding_revision = self.binding_revision.wrapping_add(1);
        true
    }
    /// Whether `initialize_connected_controller` has anything to do.
    pub(crate) fn needs_controller_setup(&self, attached: &[ControllerDeviceView]) -> bool {
        !self.controls_initialized
            || self
                .profiles
                .iter()
                .any(|profile| profile.starting_layout(attached).is_some())
    }
    /// Profiles that read nothing from their attached pad take its starting
    /// layout. Keyboard columns, modes and dead zones stay.
    fn map_unmapped_profiles(&mut self, attached: &[ControllerDeviceView]) -> bool {
        let mut changed = false;
        for profile in &mut self.profiles {
            let Some(layout) = profile.starting_layout(attached) else {
                continue;
            };
            profile.buttons = layout.buttons;
            profile.axes = layout.axes;
            match (&mut profile.base_mapping, layout.base_mapping) {
                (Some(base), Some(layout)) => {
                    for row in &mut base.buttons {
                        row.controller = layout
                            .buttons
                            .iter()
                            .find(|from| from.target == row.target)
                            .and_then(|from| from.controller.clone());
                    }
                    for row in &mut base.axes {
                        row.controller = layout
                            .axes
                            .iter()
                            .find(|from| from.target == row.target)
                            .and_then(|from| from.controller.clone());
                    }
                }
                (base, layout) => *base = layout,
            }
            changed = true;
        }
        if changed {
            self.binding_revision = self.binding_revision.wrapping_add(1);
        }
        changed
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
    /// Full Controls defaults return to the standard Simple pad map. Existing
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
            self.keyboard_direction_threshold(),
        )
    }
    fn keyboard_direction_threshold(&self) -> f32 {
        self.selected_profile()
            .map_or(0.5, |p| p.direction_threshold)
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
    #[cfg(test)]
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
    /// `path` loaded: first in the recent list, each game once. Paths are
    /// kept absolute, so a command-line `game_iso/game.iso` and the picker's
    /// full path are the same game.
    pub(crate) fn note_recent_source(&mut self, path: &Path) {
        let path = recent_path(path);
        let mut recent = vec![path];
        recent.extend(self.recent_sources.iter().map(|known| recent_path(known)));
        self.recent_sources = distinct_games(recent);
        self.recent_sources.truncate(RECENT_SOURCES);
    }

    /// The recent list as the startup screen shows it: each game once.
    pub(crate) fn recent_games(&self) -> Vec<PathBuf> {
        distinct_games(
            self.recent_sources
                .iter()
                .map(|path| recent_path(path))
                .collect(),
        )
    }

    /// Forget the disc without changing the Auto-Load preference for future games.
    pub(crate) fn forget_recent_source(&mut self, path: &Path) {
        let forgotten = game_key(&recent_path(path));
        let matches = |source: &Path| game_key(&recent_path(source)) == forgotten;
        self.recent_sources.retain(|recent| !matches(recent));
        if self.boot_source.as_deref().is_some_and(matches) {
            self.boot_source = None;
        }
    }

    pub(crate) fn remembered_boot_source(&self) -> Option<&Path> {
        self.remember_boot_source
            .then_some(self.boot_source.as_deref())
            .flatten()
    }
}
/// The keyboard's resolved input, kept until the context, the held keys or
/// the keyboard's bindings change. The bindings are compared by value, so a
/// settings change that keeps its revision still counts.
#[derive(Debug, Default)]
pub(crate) struct KeyboardResolution {
    inputs: Option<KeyboardInputs>,
    output: game_actions::ResolvedInput,
}
/// Everything `GameSettings::resolve_keyboard` reads.
#[derive(Debug)]
struct KeyboardInputs {
    context: InputContext,
    keys: Vec<String>,
    base: Option<Ps2Mapping>,
    overrides: Vec<ActionBinding>,
    mode: ControlsMode,
    direction_threshold: u32,
}
impl KeyboardInputs {
    fn of(settings: &GameSettings, context: InputContext, keys: &[String]) -> Self {
        Self {
            context,
            keys: keys.to_vec(),
            base: settings.controls_base().cloned(),
            overrides: settings.overrides(BindingSource::Keyboard).to_vec(),
            mode: settings.controls_mode(),
            direction_threshold: settings.keyboard_direction_threshold().to_bits(),
        }
    }
    fn matches(&self, settings: &GameSettings, context: InputContext, keys: &[String]) -> bool {
        self.context == context
            && self.keys.as_slice() == keys
            && self.mode == settings.controls_mode()
            && self.direction_threshold == settings.keyboard_direction_threshold().to_bits()
            && self.base.as_ref() == settings.controls_base()
            && self.overrides.as_slice() == settings.overrides(BindingSource::Keyboard)
    }
}
impl KeyboardResolution {
    /// The same input as `settings.resolve_keyboard(context, keys)`.
    pub(crate) fn resolve(
        &mut self,
        settings: &GameSettings,
        context: InputContext,
        keys: &[String],
    ) -> &game_actions::ResolvedInput {
        if !self
            .inputs
            .as_ref()
            .is_some_and(|inputs| inputs.matches(settings, context, keys))
        {
            self.output = settings.resolve_keyboard(context, keys);
            self.inputs = Some(KeyboardInputs::of(settings, context, keys));
        }
        &self.output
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
const PLAYTEST_ACTION_IDS: [&str; 2] = ["toggle_playtest", "mark_playtest_moment"];
/// A saved recording shortcut, including a cleared one, remains the user's
/// choice. Otherwise, when its default key collides with a pad key or an
/// override, the action is stored unbound so it never takes that key.
fn preserve_existing_playtest_keys(base: Option<&Ps2Mapping>, overrides: &mut Vec<ActionBinding>) {
    for id in PLAYTEST_ACTION_IDS {
        if overrides.iter().any(|binding| binding.action == id) {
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
/// The application shortcuts in table order: their default keys on the
/// keyboard, unbound on a controller.
fn application_rows(source: BindingSource) -> Vec<ActionBinding> {
    ACTIONS
        .iter()
        .filter(|action| action.application.is_some())
        .map(|action| ActionBinding {
            action: action.id.into(),
            bindings: match (source, action.key) {
                (BindingSource::Keyboard, Some(key)) => vec![PhysicalBinding::Key(key.into())],
                _ => Vec::new(),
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
    // Application actions are evaluated once, outside the base pad mapping.
    let mut actions = application_rows(source);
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
/// The starting map a controller family gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PadLayout {
    Xbox,
    Sony,
    SwitchPro,
    /// Buttons 0-11 as Square, Cross, Circle, Triangle, L1, R1, L2, R2,
    /// Select, Start, L3, R3: the order most DirectInput pads report.
    Standard,
}
impl PadLayout {
    pub(crate) fn of(kind: DeviceKind) -> Self {
        match kind {
            DeviceKind::Xbox => Self::Xbox,
            DeviceKind::DualShock4 | DeviceKind::DualSense => Self::Sony,
            DeviceKind::SwitchPro | DeviceKind::Switch2Pro => Self::SwitchPro,
            DeviceKind::Generic => Self::Standard,
        }
    }
}

/// Host supplies only raw readings and stable IDs.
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
        if self.id == crate::touch_overlay::DEVICE_ID {
            return localize(crate::touch_overlay::DEVICE_NAME).to_owned();
        }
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
    BindingEditTarget, ControlsBindingRow, ControlsEditor, physical_choices,
};

#[cfg(test)]
#[path = "../tests/unit/game_settings/tests.rs"]
mod tests;

/// Reads on or off, and the mode name earlier settings files hold.
fn event_skip_saved<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum Saved {
        Flag(bool),
        Mode(String),
    }
    Ok(
        match <Saved as serde::Deserialize>::deserialize(deserializer)? {
            Saved::Flag(on) => on,
            Saved::Mode(mode) => mode != "Off",
        },
    )
}
