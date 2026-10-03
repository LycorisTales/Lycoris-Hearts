//! Contextual host actions. Native button masks are only a transport detail.
use crate::game_settings::{ControllerDeviceView, ControllerProfile, Ps2Axis, Ps2Button};
use lycoris_engine::pad::InputContext;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum ActionGroup {
    Overworld,
    Menus,
    DialogueEvents,
    Application,
    DebugEntry,
}
impl ActionGroup {
    pub const ALL: [Self; 5] = [
        Self::Overworld,
        Self::Menus,
        Self::DialogueEvents,
        Self::Application,
        Self::DebugEntry,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Overworld => "Overworld",
            Self::Menus => "Menus",
            Self::DialogueEvents => "Dialogue/Events",
            Self::Application => "Application",
            Self::DebugEntry => "Debug entry",
        }
    }
    pub fn active(self, context: InputContext) -> bool {
        self == Self::Application
            || matches!(
                (self, context),
                (Self::Overworld, InputContext::Overworld)
                    | (Self::Menus, InputContext::Menus)
                    | (Self::Menus, InputContext::FreeCursor)
                    | (Self::DialogueEvents, InputContext::DialogueEvents)
                    | (Self::DebugEntry, InputContext::DebugEntry)
            )
    }
    pub fn overlaps(self, other: Self) -> bool {
        self == other || self == Self::Application || other == Self::Application
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum ApplicationAction {
    Settings,
    SaveState,
    LoadState,
    Pause,
    TogglePlaytest,
    MarkPlaytestMoment,
    Fullscreen,
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct Action {
    pub id: &'static str,
    pub label: &'static str,
    pub group: ActionGroup,
    pub bit: u16,
    pub axis: Option<usize>,
    pub key: Option<&'static str>,
    pub application: Option<ApplicationAction>,
}
macro_rules! button {
    ($id:literal,$label:literal,$group:ident,$bit:expr,$key:expr) => {
        Action {
            id: $id,
            label: $label,
            group: ActionGroup::$group,
            bit: $bit,
            axis: None,
            key: $key,
            application: None,
        }
    };
}
macro_rules! axis {
    ($id:literal,$label:literal,$group:ident,$axis:expr) => {
        Action {
            id: $id,
            label: $label,
            group: ActionGroup::$group,
            bit: 0,
            axis: Some($axis),
            key: None,
            application: None,
        }
    };
}
macro_rules! app {
    ($id:literal,$label:literal,$key:literal,$action:ident) => {
        Action {
            id: $id,
            label: $label,
            group: ActionGroup::Application,
            bit: 0,
            axis: None,
            key: Some($key),
            application: Some(ApplicationAction::$action),
        }
    };
}
pub(crate) const ACTIONS: &[Action] = &[
    button!("move_up", "Move up", Overworld, 16, Some("ArrowUp")),
    button!(
        "move_right",
        "Move right",
        Overworld,
        32,
        Some("ArrowRight")
    ),
    button!("move_down", "Move down", Overworld, 64, Some("ArrowDown")),
    button!("move_left", "Move left", Overworld, 128, Some("ArrowLeft")),
    button!("interact", "Interact", Overworld, 8192, Some("KeyX")),
    button!("kick", "Kick", Overworld, 16384, Some("KeyZ")),
    button!("field_l1", "Show clock", Overworld, 1024, None),
    button!("open_camp", "Open camp menu", Overworld, 4096, Some("KeyS")),
    button!("open_map", "Open map", Overworld, 2048, Some("KeyE")),
    axis!("movement_x", "Movement horizontal", Overworld, 0),
    axis!("movement_y", "Movement vertical", Overworld, 1),
    button!("field_square", "PS2 Square", Overworld, 32768, Some("KeyA")),
    button!("field_l2", "PS2 L2", Overworld, 256, None),
    button!("field_r2", "PS2 R2", Overworld, 512, Some("KeyR")),
    button!("field_l3", "Left stick click", Overworld, 2, None),
    button!("field_r3", "Right stick click", Overworld, 4, None),
    button!("field_start", "PS2 Start", Overworld, 8, Some("Enter")),
    button!(
        "field_select",
        "PS2 Select",
        Overworld,
        1,
        Some("ShiftRight")
    ),
    axis!("field_right_x", "Right stick horizontal", Overworld, 2),
    axis!("field_right_y", "Right stick vertical", Overworld, 3),
    button!("menu_up", "Navigate up", Menus, 16, Some("ArrowUp")),
    button!(
        "menu_right",
        "Navigate right",
        Menus,
        32,
        Some("ArrowRight")
    ),
    button!("menu_down", "Navigate down", Menus, 64, Some("ArrowDown")),
    button!("menu_left", "Navigate left", Menus, 128, Some("ArrowLeft")),
    button!("menu_confirm", "Confirm", Menus, 16384, Some("KeyZ")),
    button!("menu_cancel", "Cancel", Menus, 8192, Some("KeyX")),
    button!(
        "menu_secondary",
        "Secondary menu action",
        Menus,
        32768,
        Some("KeyA")
    ),
    button!("menu_options", "Menu options", Menus, 4096, Some("KeyS")),
    button!("menu_start", "Start / accept", Menus, 8, Some("Enter")),
    button!("menu_select", "Select menu", Menus, 1, Some("ShiftRight")),
    button!("menu_l1", "Previous tab / sort", Menus, 1024, None),
    button!("menu_r1", "Next tab / sort", Menus, 2048, Some("KeyE")),
    button!("menu_l2", "Menu auxiliary 1", Menus, 256, None),
    button!("menu_r2", "Menu auxiliary 2", Menus, 512, Some("KeyR")),
    axis!("menu_x", "Analog navigation horizontal", Menus, 0),
    axis!("menu_y", "Analog navigation vertical", Menus, 1),
    button!("menu_l3", "Left stick click", Menus, 2, None),
    button!("menu_r3", "Right stick click", Menus, 4, None),
    axis!("menu_right_x", "Right stick horizontal", Menus, 2),
    axis!("menu_right_y", "Right stick vertical", Menus, 3),
    button!(
        "dialogue_up",
        "Choice up",
        DialogueEvents,
        16,
        Some("ArrowUp")
    ),
    button!(
        "dialogue_right",
        "Choice right",
        DialogueEvents,
        32,
        Some("ArrowRight")
    ),
    button!(
        "dialogue_down",
        "Choice down",
        DialogueEvents,
        64,
        Some("ArrowDown")
    ),
    button!(
        "dialogue_left",
        "Choice left",
        DialogueEvents,
        128,
        Some("ArrowLeft")
    ),
    button!(
        "dialogue_advance",
        "Advance dialogue",
        DialogueEvents,
        16384,
        Some("KeyZ")
    ),
    button!(
        "dialogue_cancel",
        "Dialogue cancel / alternate confirm",
        DialogueEvents,
        8192,
        Some("KeyX")
    ),
    button!(
        "event_square",
        "Event secondary action",
        DialogueEvents,
        32768,
        Some("KeyA")
    ),
    button!(
        "event_triangle",
        "Event options",
        DialogueEvents,
        4096,
        Some("KeyS")
    ),
    button!(
        "event_start",
        "Event start / skip",
        DialogueEvents,
        8,
        Some("Enter")
    ),
    button!(
        "event_select",
        "Event selection",
        DialogueEvents,
        1,
        Some("ShiftRight")
    ),
    button!("event_l1", "Event auxiliary 1", DialogueEvents, 1024, None),
    button!(
        "event_r1",
        "Event auxiliary 2",
        DialogueEvents,
        2048,
        Some("KeyE")
    ),
    button!("event_l2", "Event auxiliary 3", DialogueEvents, 256, None),
    button!(
        "event_r2",
        "Event auxiliary 4",
        DialogueEvents,
        512,
        Some("KeyR")
    ),
    button!("event_l3", "Event auxiliary 5", DialogueEvents, 2, None),
    button!("event_r3", "Event auxiliary 6", DialogueEvents, 4, None),
    axis!("event_x", "Event movement horizontal", DialogueEvents, 0),
    axis!("event_y", "Event movement vertical", DialogueEvents, 1),
    axis!(
        "event_camera_x",
        "Secondary event analog horizontal",
        DialogueEvents,
        2
    ),
    axis!(
        "event_camera_y",
        "Secondary event analog vertical",
        DialogueEvents,
        3
    ),
    button!(
        "debug_r1",
        "Enter debug field",
        DebugEntry,
        2048,
        Some("KeyE")
    ),
    button!(
        "debug_r2",
        "Enter alternate debug field",
        DebugEntry,
        512,
        Some("KeyR")
    ),
    button!(
        "debug_confirm",
        "Title confirm",
        DebugEntry,
        16384,
        Some("KeyZ")
    ),
    button!(
        "debug_cancel",
        "Title alternate confirm",
        DebugEntry,
        8192,
        Some("KeyX")
    ),
    button!("debug_start", "Title start", DebugEntry, 8, Some("Enter")),
    button!("debug_up", "Title up", DebugEntry, 16, Some("ArrowUp")),
    button!(
        "debug_down",
        "Title down",
        DebugEntry,
        64,
        Some("ArrowDown")
    ),
    button!(
        "debug_left",
        "Title left",
        DebugEntry,
        128,
        Some("ArrowLeft")
    ),
    button!(
        "debug_right",
        "Title right",
        DebugEntry,
        32,
        Some("ArrowRight")
    ),
    button!(
        "debug_square",
        "PS2 Square",
        DebugEntry,
        32768,
        Some("KeyA")
    ),
    button!(
        "debug_triangle",
        "PS2 Triangle",
        DebugEntry,
        4096,
        Some("KeyS")
    ),
    button!(
        "debug_select",
        "PS2 Select",
        DebugEntry,
        1,
        Some("ShiftRight")
    ),
    button!("debug_l1", "PS2 L1", DebugEntry, 1024, None),
    button!("debug_l2", "PS2 L2", DebugEntry, 256, None),
    button!("debug_l3", "Left stick click", DebugEntry, 2, None),
    button!("debug_r3", "Right stick click", DebugEntry, 4, None),
    axis!("debug_x", "Left stick horizontal", DebugEntry, 0),
    axis!("debug_y", "Left stick vertical", DebugEntry, 1),
    axis!("debug_right_x", "Right stick horizontal", DebugEntry, 2),
    axis!("debug_right_y", "Right stick vertical", DebugEntry, 3),
    app!("settings", "Settings", "F1", Settings),
    app!("save_state", "Save state", "F5", SaveState),
    app!("load_state", "Load state", "F9", LoadState),
    app!("pause", "Pause", "F6", Pause),
    app!(
        "toggle_playtest",
        "Toggle playtest recording",
        "F7",
        TogglePlaytest
    ),
    app!(
        "mark_playtest_moment",
        "Mark playtest moment",
        "F8",
        MarkPlaytestMoment
    ),
    app!("fullscreen", "Fullscreen", "F11", Fullscreen),
];
pub(crate) fn action(id: &str) -> Option<&'static Action> {
    ACTIONS.iter().find(|a| a.id == id)
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum PhysicalBinding {
    Key(String),
    Button(usize),
    Hat {
        index: usize,
        direction: u16,
    },
    Trigger(usize),
    Axis {
        index: usize,
        invert: bool,
    },
    AxisDirection {
        index: usize,
        positive: bool,
    },
    /// Digital stick output is -1/0/+1. Simultaneous opposite keys are neutral.
    DigitalAxis {
        negative: Option<String>,
        positive: Option<String>,
    },
}
impl PhysicalBinding {
    pub fn label(&self) -> String {
        match self {
            Self::Key(k) => k
                .strip_prefix("Key")
                .or_else(|| k.strip_prefix("Digit"))
                .map(str::to_owned)
                .unwrap_or_else(|| match k.as_str() {
                    "ShiftRight" => "Right Shift".into(),
                    "ShiftLeft" => "Left Shift".into(),
                    "ControlRight" => "Right Ctrl".into(),
                    "ControlLeft" => "Left Ctrl".into(),
                    "AltRight" => "Right Alt".into(),
                    "AltLeft" => "Left Alt".into(),
                    _ => k.clone(),
                }),
            Self::Button(i) => format!("Button {i}"),
            Self::Hat { index, direction } => format!(
                "Hat {index} {}",
                match direction {
                    0 => "up",
                    9000 => "right",
                    18000 => "down",
                    _ => "left",
                }
            ),
            Self::Trigger(i) => format!("Trigger {i}"),
            Self::Axis { index, invert } => {
                format!("Axis {index}{}", if *invert { " (inverted)" } else { "" })
            }
            Self::AxisDirection { index, positive } => {
                format!("Axis {index} {}", if *positive { "+" } else { "−" })
            }
            Self::DigitalAxis { negative, positive } => format!(
                "{} / {} (digital)",
                negative
                    .as_ref()
                    .map(|k| Self::Key(k.clone()).label())
                    .unwrap_or_else(|| "Unassigned".into()),
                positive
                    .as_ref()
                    .map(|k| Self::Key(k.clone()).label())
                    .unwrap_or_else(|| "Unassigned".into()),
            ),
        }
    }
    /// One label provider is shared by assignments, capture, conflict dialogs,
    /// defaults and live input testing. Never infer a name from a PS2 target.
    pub fn label_for_device(&self, device: Option<&ControllerDeviceView>) -> String {
        let Some(device) = device else {
            return self.label();
        };
        match self {
            Self::Button(index) if device.available_buttons.contains(index) => device
                .kind
                .button_name(*index)
                .map(str::to_owned)
                .unwrap_or_else(|| self.label()),
            Self::Hat {
                index: 0,
                direction,
            } if device.kind != lycoris_input_windows::DeviceKind::Generic
                && device.available_hats.contains(&0) =>
            {
                format!(
                    "D-pad {}",
                    match direction {
                        0 => "Up",
                        9000 => "Right",
                        18000 => "Down",
                        27000 => "Left",
                        _ => return self.label(),
                    }
                )
            }
            Self::Trigger(index) if device.available_axes.contains(index) => device
                .kind
                .trigger_name(*index)
                .map(str::to_owned)
                .unwrap_or_else(|| self.label()),
            Self::Axis { index, invert } if device.available_axes.contains(index) => {
                if let Some((right, vertical)) = device.kind.stick_axis(*index) {
                    format!(
                        "{} Stick {}{}",
                        if right { "Right" } else { "Left" },
                        if vertical { "Vertical" } else { "Horizontal" },
                        if *invert { " (inverted)" } else { "" }
                    )
                } else if let Some(trigger) = device.kind.trigger_name(*index) {
                    format!("{trigger}{}", if *invert { " (inverted)" } else { "" })
                } else {
                    self.label()
                }
            }
            Self::AxisDirection { index, positive } if device.available_axes.contains(index) => {
                if let Some((right, vertical)) = device.kind.stick_axis(*index) {
                    format!(
                        "{} Stick - {}",
                        if right { "Right" } else { "Left" },
                        match (vertical, positive) {
                            (true, true) => "Down",
                            (true, false) => "Up",
                            (false, true) => "Right",
                            (false, false) => "Left",
                        }
                    )
                } else {
                    self.label()
                }
            }
            _ => self.label(),
        }
    }
    pub(crate) fn overlaps(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::DigitalAxis { negative, positive }, Self::Key(key))
            | (Self::Key(key), Self::DigitalAxis { negative, positive }) => {
                negative.as_ref() == Some(key) || positive.as_ref() == Some(key)
            }
            (
                Self::DigitalAxis {
                    negative: an,
                    positive: ap,
                },
                Self::DigitalAxis {
                    negative: bn,
                    positive: bp,
                },
            ) => [an, ap]
                .into_iter()
                .flatten()
                .any(|a| [bn, bp].into_iter().flatten().any(|b| a == b)),
            (Self::Axis { index: a, .. }, Self::Axis { index: b, .. })
            | (Self::Axis { index: a, .. }, Self::AxisDirection { index: b, .. })
            | (Self::AxisDirection { index: a, .. }, Self::Axis { index: b, .. })
            | (Self::Trigger(a), Self::Axis { index: b, .. })
            | (Self::Axis { index: a, .. }, Self::Trigger(b))
            | (Self::Trigger(a), Self::AxisDirection { index: b, .. })
            | (Self::AxisDirection { index: a, .. }, Self::Trigger(b)) => a == b,
            _ => self == other,
        }
    }
    pub fn value(
        &self,
        keys: &[String],
        buttons: &[bool],
        axes: &[f32],
        hats: &[Option<u16>],
        stick_deadzone: f32,
        trigger_deadzone: f32,
    ) -> f32 {
        let axis = |i: usize| {
            axes.get(i)
                .copied()
                .filter(|v| v.is_finite())
                .unwrap_or(0.0)
                .clamp(-1.0, 1.0)
        };
        match self {
            Self::Key(k) => u8::from(keys.contains(k)) as f32,
            Self::Button(i) => u8::from(buttons.get(*i).copied().unwrap_or(false)) as f32,
            Self::Hat { index, direction } => {
                u8::from(hats.get(*index).copied().flatten().is_some_and(|a| {
                    let d = (i32::from(a) - i32::from(*direction)).unsigned_abs() % 36000;
                    d.min(36000 - d) <= 4500
                })) as f32
            }
            Self::Trigger(i) => {
                if !axes.get(*i).is_some_and(|v| v.is_finite()) {
                    return 0.0;
                }
                let v = (axis(*i) + 1.0) * 0.5;
                if v > trigger_deadzone { v } else { 0.0 }
            }
            Self::Axis { index, invert } => {
                let v = axis(*index) * if *invert { -1.0 } else { 1.0 };
                if v.abs() > stick_deadzone {
                    v.signum() * (v.abs() - stick_deadzone) / (1.0 - stick_deadzone)
                } else {
                    0.0
                }
            }
            Self::AxisDirection { index, positive } => u8::from(
                axis(*index) * if *positive { 1.0 } else { -1.0 } > stick_deadzone.max(0.5),
            ) as f32,
            Self::DigitalAxis { negative, positive } => {
                let negative = negative.as_ref().is_some_and(|k| keys.contains(k));
                let positive = positive.as_ref().is_some_and(|k| keys.contains(k));
                i8::from(positive) as f32 - i8::from(negative) as f32
            }
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ActionBinding {
    pub action: String,
    pub bindings: Vec<PhysicalBinding>,
}
pub(crate) fn keyboard_defaults() -> Vec<ActionBinding> {
    ACTIONS
        .iter()
        .map(|a| ActionBinding {
            action: a.id.into(),
            bindings: a
                .key
                .map(|k| vec![PhysicalBinding::Key(k.into())])
                .unwrap_or_default(),
        })
        .collect()
}
pub(crate) fn migrate_controller(profile: &ControllerProfile) -> Vec<ActionBinding> {
    ACTIONS
        .iter()
        .map(|a| {
            let mut bindings = vec![];
            if let Some(index) = a.axis {
                let target = Ps2Axis::ALL[index];
                for b in profile.axes.iter().filter(|b| b.target == target) {
                    if let Some(index) = b.axis {
                        bindings.push(PhysicalBinding::Axis {
                            index,
                            invert: b.invert,
                        });
                    }
                }
            } else if a.bit != 0 {
                let target = button_for_bit(a.bit);
                for b in profile.buttons.iter().filter(|b| Some(b.target) == target) {
                    if let Some(index) = b.trigger_axis {
                        bindings.push(PhysicalBinding::Trigger(index));
                    } else {
                        if let Some(i) = b.button {
                            bindings.push(PhysicalBinding::Button(i));
                        }
                        if let Some(direction) = b.hat_direction {
                            bindings.push(PhysicalBinding::Hat {
                                index: b.hat_index,
                                direction,
                            });
                        }
                    }
                }
            }
            ActionBinding {
                action: a.id.into(),
                bindings,
            }
        })
        .collect()
}
pub(crate) fn button_for_bit(bit: u16) -> Option<Ps2Button> {
    Some(match bit {
        1 => Ps2Button::Select,
        2 => Ps2Button::L3,
        4 => Ps2Button::R3,
        8 => Ps2Button::Start,
        16 => Ps2Button::Up,
        32 => Ps2Button::Right,
        64 => Ps2Button::Down,
        128 => Ps2Button::Left,
        256 => Ps2Button::L2,
        512 => Ps2Button::R2,
        1024 => Ps2Button::L1,
        2048 => Ps2Button::R1,
        4096 => Ps2Button::Triangle,
        8192 => Ps2Button::Circle,
        16384 => Ps2Button::Cross,
        32768 => Ps2Button::Square,
        _ => return None,
    })
}
pub(crate) fn conflicts(
    bindings: &[ActionBinding],
    target: &str,
    physical: &PhysicalBinding,
) -> Vec<String> {
    let Some(target) = action(target) else {
        return vec![];
    };
    bindings
        .iter()
        .filter(|b| {
            b.action != target.id
                && action(&b.action).is_some_and(|a| a.group.overlaps(target.group))
                && b.bindings.iter().any(|p| p.overlaps(physical))
        })
        .map(|b| b.action.clone())
        .collect()
}
pub(crate) fn assign(
    bindings: &mut Vec<ActionBinding>,
    target: &str,
    physical: Option<PhysicalBinding>,
    replace: bool,
) -> Result<(), Vec<String>> {
    if let Some(p) = &physical {
        let found = conflicts(bindings, target, p);
        if !replace && !found.is_empty() {
            return Err(found);
        }
        if replace {
            for b in bindings.iter_mut().filter(|b| found.contains(&b.action)) {
                b.bindings.retain(|v| !v.overlaps(p));
            }
        }
    }
    if let Some(b) = bindings.iter_mut().find(|b| b.action == target) {
        b.bindings = physical.into_iter().collect();
    } else {
        bindings.push(ActionBinding {
            action: target.into(),
            bindings: physical.into_iter().collect(),
        });
    }
    Ok(())
}
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ResolvedInput {
    pub held: u16,
    pub sticks: [f32; 4],
    pub pressure: [u8; 12],
    pub applications: Vec<ApplicationAction>,
}
pub(crate) fn resolve(
    context: InputContext,
    bindings: &[ActionBinding],
    keys: &[String],
    buttons: &[bool],
    axes: &[f32],
    hats: &[Option<u16>],
    deadzone: f32,
    trigger_deadzone: f32,
) -> ResolvedInput {
    resolve_calibrated(
        context,
        bindings,
        keys,
        buttons,
        axes,
        hats,
        deadzone,
        trigger_deadzone,
        0.5,
    )
}

pub(crate) fn physical_value(
    binding: &PhysicalBinding,
    keys: &[String],
    buttons: &[bool],
    axes: &[f32],
    hats: &[Option<u16>],
    stick_deadzone: f32,
    trigger_deadzone: f32,
    direction_threshold: f32,
) -> f32 {
    if let PhysicalBinding::AxisDirection { index, positive } = binding {
        let threshold = if direction_threshold.is_finite() {
            direction_threshold.clamp(0.05, 0.95)
        } else {
            0.5
        };
        let value = axes
            .get(*index)
            .copied()
            .filter(|v| v.is_finite())
            .unwrap_or(0.0)
            .clamp(-1.0, 1.0);
        return u8::from(value * if *positive { 1.0 } else { -1.0 } > threshold) as f32;
    }
    binding.value(keys, buttons, axes, hats, stick_deadzone, trigger_deadzone)
}

pub(crate) fn resolve_calibrated(
    context: InputContext,
    bindings: &[ActionBinding],
    keys: &[String],
    buttons: &[bool],
    axes: &[f32],
    hats: &[Option<u16>],
    deadzone: f32,
    trigger_deadzone: f32,
    direction_threshold: f32,
) -> ResolvedInput {
    let mut result = resolve_raw(
        context,
        bindings,
        keys,
        buttons,
        axes,
        hats,
        deadzone,
        trigger_deadzone,
        direction_threshold,
    );
    calibrate_sticks(&mut result.sticks, deadzone);
    result
}
pub(crate) fn resolve_raw(
    context: InputContext,
    bindings: &[ActionBinding],
    keys: &[String],
    buttons: &[bool],
    axes: &[f32],
    hats: &[Option<u16>],
    deadzone: f32,
    trigger_deadzone: f32,
    direction_threshold: f32,
) -> ResolvedInput {
    let mut result = ResolvedInput::default();
    for binding in bindings {
        let Some(a) = action(&binding.action).filter(|a| a.group.active(context)) else {
            continue;
        };
        let value = binding
            .bindings
            .iter()
            .map(|p| {
                physical_value(
                    p,
                    keys,
                    buttons,
                    axes,
                    hats,
                    if a.axis.is_some() { 0.0 } else { deadzone },
                    trigger_deadzone,
                    direction_threshold,
                )
            })
            .max_by(|a, b| a.abs().total_cmp(&b.abs()))
            .unwrap_or(0.0);
        if let Some(i) = a.axis {
            result.sticks[i] = value;
        } else if value > 0.0 {
            result.held |= a.bit;
            if let Some(app) = a
                .application
                .filter(|app| !result.applications.contains(app))
            {
                result.applications.push(app);
            }
        }
        if let Some(i) = [
            32, 128, 16, 64, 4096, 8192, 16384, 32768, 1024, 2048, 256, 512,
        ]
        .iter()
        .position(|b| *b == a.bit)
        {
            let pressure = binding
                .bindings
                .iter()
                .map(|p| match p {
                    // Native pressure remains continuous below the digital trigger threshold.
                    PhysicalBinding::Trigger(index) => axes
                        .get(*index)
                        .copied()
                        .filter(|v| v.is_finite())
                        .map(|v| (v.clamp(-1.0, 1.0) + 1.0) * 0.5)
                        .unwrap_or(0.0),
                    _ => physical_value(
                        p,
                        keys,
                        buttons,
                        axes,
                        hats,
                        deadzone,
                        trigger_deadzone,
                        direction_threshold,
                    )
                    .max(0.0),
                })
                .fold(0.0_f32, f32::max);
            result.pressure[i] = (pressure * 255.0).round() as u8;
        }
    }
    result
}

pub(crate) fn calibrate_sticks(sticks: &mut [f32; 4], deadzone: f32) {
    // Preserve the existing circular-device to native square-gate calibration.
    let deadzone = if deadzone.is_finite() {
        deadzone.clamp(0.0, 0.95)
    } else {
        0.15
    };
    for pair in sticks.chunks_exact_mut(2) {
        let magnitude = pair[0].hypot(pair[1]);
        if magnitude <= deadzone {
            pair.fill(0.0);
        } else {
            let radial = (magnitude.min(1.0) - deadzone) / (1.0 - deadzone);
            let scale = radial / pair[0].abs().max(pair[1].abs());
            pair[0] *= scale;
            pair[1] *= scale;
        }
    }
}

/// Desktop keyboard adaptation for both native free-cursor consumers.
/// Keep controller D-pad and verification pad samples native: the caller
/// passes only live, admitted keyboard navigation bits after release gates.
pub(crate) fn keyboard_cursor_sticks(
    context: InputContext,
    keyboard_held: u16,
    mut sticks: [u8; 4],
) -> [u8; 4] {
    if context == InputContext::FreeCursor {
        for (axis, negative, positive) in [(0, 128, 32), (1, 16, 64)] {
            if keyboard_held & (negative | positive) != 0 {
                sticks[axis] = match (keyboard_held & negative != 0, keyboard_held & positive != 0)
                {
                    (true, false) => 0,
                    (false, true) => 255,
                    _ => 128,
                };
            }
        }
    }
    sticks
}

#[derive(Clone, Debug, Default)]
pub(crate) struct InputReleaseGate {
    blocked: bool,
    require_movement_release: bool,
    remapped_keyboard: u16,
    remapped_controller: u16,
}
impl InputReleaseGate {
    pub fn block(&mut self) {
        self.blocked = true;
        self.require_movement_release = true;
    }
    pub fn context_changed(&mut self, previous: u16, current: u16) {
        self.remapped_keyboard |= current & !previous;
    }
    pub fn controller_context_changed(&mut self, previous: u16, current: u16) {
        self.remapped_controller |= current & !previous;
    }
    pub fn allows(&self) -> bool {
        !self.blocked
    }
    pub fn allows_movement(&self) -> bool {
        !self.blocked || !self.require_movement_release
    }
    pub fn filter_held(&self, held: u16) -> u16 {
        self.filter_unmapped(held & !self.remapped_keyboard)
    }
    pub fn filter_controller_held(&self, held: u16) -> u16 {
        self.filter_unmapped(held & !self.remapped_controller)
    }
    fn filter_unmapped(&self, held: u16) -> u16 {
        if self.allows() {
            held
        } else if self.allows_movement() {
            held & 0x00f0
        } else {
            0
        }
    }
    pub fn observe(&mut self, keyboard: u16, controller: u16, sticks: [f32; 4]) -> bool {
        self.remapped_keyboard &= keyboard;
        self.remapped_controller &= controller;
        let allowed = !self.blocked;
        let held = keyboard | controller;
        let neutral = if self.require_movement_release {
            held == 0 && sticks.iter().all(|v| v.abs() < 0.01)
        } else {
            held & !0x00f0 == 0
        };
        if neutral {
            self.blocked = false;
            self.require_movement_release = false;
        }
        allowed
    }
}
/// Plain-text prompt metadata preserves the exposed controller model while
/// native script glyphs remain owned by the engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DeviceFamily {
    Keyboard,
    DualShock4,
    DualSense,
    Xbox,
    Generic,
}
impl From<lycoris_input_windows::DeviceKind> for DeviceFamily {
    fn from(kind: lycoris_input_windows::DeviceKind) -> Self {
        match kind {
            lycoris_input_windows::DeviceKind::Xbox => Self::Xbox,
            lycoris_input_windows::DeviceKind::DualShock4 => Self::DualShock4,
            lycoris_input_windows::DeviceKind::DualSense => Self::DualSense,
            lycoris_input_windows::DeviceKind::Generic => Self::Generic,
        }
    }
}
#[derive(Clone, Debug)]
pub(crate) struct ActionPrompt {
    pub action: &'static str,
    pub context: InputContext,
    pub bindings: Vec<PhysicalBinding>,
    pub device_family: DeviceFamily,
    pub binding_revision: u64,
}
pub(crate) fn prompt(
    id: &str,
    context: InputContext,
    bindings: &[ActionBinding],
    device_family: DeviceFamily,
    revision: u64,
) -> Option<ActionPrompt> {
    let a = action(id)?;
    Some(ActionPrompt {
        action: a.id,
        context,
        bindings: bindings
            .iter()
            .find(|b| b.action == id)
            .map(|b| b.bindings.clone())
            .unwrap_or_default(),
        device_family,
        binding_revision: revision,
    })
}

#[cfg(test)]
#[path = "../tests/unit/game_actions/tests.rs"]
mod tests;
