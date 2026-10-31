//! Apple's GameController framework, for macOS and iOS.
//!
//! Every extended gamepad (Xbox, DualSense, DualShock 4, MFi, Switch Pro)
//! fills the same `RawInputState` slots `native.rs` produces on Windows, so
//! the app's profiles and default bindings carry over: Sony pads use the
//! DirectInput Sony layout, all others the XInput layout. Buttons are
//! positional (`buttonA` is the bottom face button). GameController exposes
//! no vendor or product ID, so the layout follows the product category.
//!
//! Framework objects stay on the event-loop (main) thread, where
//! GameController delivers its updates; nothing here starts a thread.
//! Rumble is not ported yet: the capability reads `Unsupported`.
use super::*;
use objc2::rc::Retained;
use objc2_game_controller::{
    GCController, GCControllerButtonInput, GCControllerDirectionPad, GCDevice, GCExtendedGamepad,
};

struct Pad {
    info: DeviceInfo,
    controller: Retained<GCController>,
}

pub struct InputManager {
    pads: Vec<Pad>,
    selected: Option<String>,
}

impl InputManager {
    /// No window handle is needed; the argument keeps the Windows signature.
    pub fn new(_window_handle: usize) -> Result<Self, InputError> {
        Ok(Self {
            pads: Vec::new(),
            selected: None,
        })
    }
    pub fn refresh_devices(&mut self) -> Result<Vec<DeviceInfo>, InputError> {
        self.pads = connected();
        Ok(self.pads.iter().map(|pad| pad.info.clone()).collect())
    }
    /// An absent ID is kept and reads neutral until it reconnects.
    pub fn select_device(&mut self, id: Option<String>) -> Result<(), InputError> {
        self.selected = id;
        Ok(())
    }
    pub fn selected_device(&self) -> Option<&str> {
        self.selected.as_deref()
    }
    pub fn poll(&mut self) -> RawInputState {
        let Some(pad) = self
            .selected
            .as_deref()
            .and_then(|id| self.pads.iter().find(|pad| pad.info.id == id))
        else {
            return RawInputState::default();
        };
        // SAFETY: main-thread reads of the framework's current values.
        unsafe {
            // Still connected: in the framework's list. (`isAttachedToDevice`
            // means clipped onto an iPhone, not connected.)
            let connected = GCController::controllers()
                .to_vec()
                .iter()
                .any(|controller| {
                    Retained::as_ptr(controller) == Retained::as_ptr(&pad.controller)
                });
            if !connected {
                return RawInputState::default();
            }
            pad.controller
                .extendedGamepad()
                .map_or_else(RawInputState::default, |gamepad| {
                    read(&gamepad, pad.info.kind)
                })
        }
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
                "controller rumble is not available on this platform yet".into(),
            ))
        }
    }
    pub fn stop_motors(&mut self) -> Result<(), InputError> {
        Ok(())
    }
    pub fn set_hid_rumble(&mut self, _: bool) {}
}

/// The connected extended gamepads, in the framework's order. IDs are the
/// category and name plus an ordinal among identical pads, so a saved
/// selection finds the same pad again after a reconnect.
fn connected() -> Vec<Pad> {
    let mut pads: Vec<Pad> = Vec::new();
    let mut bases: Vec<String> = Vec::new();
    // SAFETY: main-thread reads of the framework's controller list.
    unsafe {
        for controller in GCController::controllers().to_vec() {
            if controller.extendedGamepad().is_none() {
                // A micro gamepad (Siri Remote) has no PS2-sized layout.
                continue;
            }
            let category = controller.productCategory().to_string();
            let name = controller
                .vendorName()
                .map_or_else(|| category.clone(), |name| name.to_string());
            let base = format!("gc:{category}:{name}");
            let ordinal = bases.iter().filter(|seen| **seen == base).count();
            let id = if ordinal == 0 {
                base.clone()
            } else {
                format!("{base}#{ordinal}")
            };
            bases.push(base);
            let kind = kind_of(&category);
            let buttons = match kind {
                DeviceKind::DualShock4 | DeviceKind::DualSense => 13,
                _ => 10,
            };
            pads.push(Pad {
                info: DeviceInfo {
                    id,
                    name,
                    kind,
                    vendor_id: None,
                    product_id: None,
                    axis_count: 6,
                    button_count: buttons,
                    hat_count: 1,
                    available_axes: (0..6).collect(),
                    available_buttons: (0..buttons).collect(),
                    available_hats: vec![0],
                },
                controller,
            });
        }
    }
    pads
}

/// Sony pads by category; every other extended gamepad reads as XInput.
fn kind_of(category: &str) -> DeviceKind {
    if category.contains("DualSense") {
        DeviceKind::DualSense
    } else if category.contains("DualShock") {
        DeviceKind::DualShock4
    } else {
        DeviceKind::Xbox
    }
}

/// # Safety
/// Main thread only, like every GameController read.
unsafe fn read(gamepad: &GCExtendedGamepad, kind: DeviceKind) -> RawInputState {
    let pressed = |button: Retained<GCControllerButtonInput>| unsafe { button.isPressed() };
    let maybe = |button: Option<Retained<GCControllerButtonInput>>| button.is_some_and(pressed);
    // Triggers rest at -1, as `RawInputState` documents.
    let trigger = |button: Retained<GCControllerButtonInput>| unsafe { button.value() } * 2.0 - 1.0;
    let mut state = RawInputState {
        connected: true,
        ..RawInputState::default()
    };
    unsafe {
        let (lx, ly) = stick(&gamepad.leftThumbstick());
        let (rx, ry) = stick(&gamepad.rightThumbstick());
        let (lt, rt) = (
            trigger(gamepad.leftTrigger()),
            trigger(gamepad.rightTrigger()),
        );
        let (buttons, axes): (Vec<bool>, [f32; 6]) = match kind {
            DeviceKind::DualShock4 | DeviceKind::DualSense => (
                vec![
                    pressed(gamepad.buttonX()),
                    pressed(gamepad.buttonA()),
                    pressed(gamepad.buttonB()),
                    pressed(gamepad.buttonY()),
                    pressed(gamepad.leftShoulder()),
                    pressed(gamepad.rightShoulder()),
                    pressed(gamepad.leftTrigger()),
                    pressed(gamepad.rightTrigger()),
                    maybe(gamepad.buttonOptions()),
                    pressed(gamepad.buttonMenu()),
                    maybe(gamepad.leftThumbstickButton()),
                    maybe(gamepad.rightThumbstickButton()),
                    maybe(gamepad.buttonHome()),
                ],
                [lx, ly, rx, lt, rt, ry],
            ),
            _ => (
                vec![
                    pressed(gamepad.buttonA()),
                    pressed(gamepad.buttonB()),
                    pressed(gamepad.buttonX()),
                    pressed(gamepad.buttonY()),
                    pressed(gamepad.leftShoulder()),
                    pressed(gamepad.rightShoulder()),
                    maybe(gamepad.buttonOptions()),
                    pressed(gamepad.buttonMenu()),
                    maybe(gamepad.leftThumbstickButton()),
                    maybe(gamepad.rightThumbstickButton()),
                ],
                [lx, ly, rx, ry, lt, rt],
            ),
        };
        state.buttons[..buttons.len()].copy_from_slice(&buttons);
        state.axes[..6].copy_from_slice(&axes);
        state.hats[0] = hat(&gamepad.dpad());
    }
    state
}

/// GameController's Y is up-positive; `RawInputState` is down-positive.
unsafe fn stick(pad: &GCControllerDirectionPad) -> (f32, f32) {
    unsafe { (pad.xAxis().value(), -pad.yAxis().value()) }
}

/// Clockwise hundredths of a degree from up; `None` when centred.
unsafe fn hat(pad: &GCControllerDirectionPad) -> Option<u16> {
    let (up, down, left, right) = unsafe {
        (
            pad.up().isPressed(),
            pad.down().isPressed(),
            pad.left().isPressed(),
            pad.right().isPressed(),
        )
    };
    match (
        i8::from(right) - i8::from(left),
        i8::from(up) - i8::from(down),
    ) {
        (0, 1) => Some(0),
        (1, 1) => Some(4500),
        (1, 0) => Some(9000),
        (1, -1) => Some(13500),
        (0, -1) => Some(18000),
        (-1, -1) => Some(22500),
        (-1, 0) => Some(27000),
        (-1, 1) => Some(31500),
        _ => None,
    }
}
