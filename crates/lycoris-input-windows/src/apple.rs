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
//! Rumble goes through CoreHaptics ([`rumble`]).
use super::*;
use objc2::rc::Retained;
use objc2_game_controller::{
    GCController, GCControllerButtonInput, GCControllerDirectionPad, GCDevice, GCExtendedGamepad,
};

mod rumble;

struct Pad {
    info: DeviceInfo,
    controller: Retained<GCController>,
}

pub struct InputManager {
    pads: Vec<Pad>,
    selected: Option<String>,
    /// The selected pad's running haptics engines, with its ID.
    rumble: Option<(String, rumble::Rumble)>,
    /// A pad whose engines would not start; not retried every write.
    rumble_refused: Option<String>,
    /// Bumped when the motor target changes, as on Windows.
    revision: u64,
    /// The app's on-screen pad (iOS): its ID and name, listed after every
    /// real controller, and its current state.
    touch: Option<(DeviceInfo, RawInputState)>,
    /// What `shouldMonitorBackgroundEvents` was last set to.
    background: Option<bool>,
    /// Controllers last seen at rest, for [`InputManager::pressed_pad`].
    idle: Vec<String>,
}

impl InputManager {
    /// No window handle is needed; the argument keeps the Windows signature.
    pub fn new(_window_handle: usize) -> Result<Self, InputError> {
        Ok(Self {
            pads: Vec::new(),
            selected: None,
            rumble: None,
            rumble_refused: None,
            revision: 0,
            touch: None,
            background: None,
            idle: Vec::new(),
        })
    }
    /// Whether controllers report while another app is in front. macOS
    /// (11.3 and later) withholds them unless asked; iOS ignores the
    /// property.
    pub fn set_background_input(&mut self, enabled: bool) {
        if self.background == Some(enabled) {
            return;
        }
        self.background = Some(enabled);
        #[cfg(target_os = "macos")]
        // SAFETY: a class property of GCController, set on the main thread.
        unsafe {
            GCController::setShouldMonitorBackgroundEvents(enabled);
        }
    }
    /// Offer the app's on-screen pad as a device, `id` and `name`, filling
    /// the DualShock 4 slots; `None` withdraws it.
    pub fn set_touch_controls(&mut self, touch: Option<(&str, &str, RawInputState)>) {
        self.touch = touch.map(|(id, name, state)| {
            (
                DeviceInfo {
                    id: id.to_owned(),
                    name: name.to_owned(),
                    kind: DeviceKind::DualShock4,
                    vendor_id: None,
                    product_id: None,
                    axis_count: 6,
                    button_count: 12,
                    hat_count: 1,
                    available_axes: (0..6).collect(),
                    available_buttons: (0..12).collect(),
                    available_hats: vec![0],
                },
                state,
            )
        });
    }
    pub fn refresh_devices(&mut self) -> Result<Vec<DeviceInfo>, InputError> {
        self.pads = connected();
        if self
            .rumble
            .as_ref()
            .is_some_and(|(id, _)| !self.pads.iter().any(|pad| pad.info.id == *id))
        {
            self.rumble = None;
            self.revision += 1;
        }
        Ok(self
            .pads
            .iter()
            .map(|pad| pad.info.clone())
            .chain(self.touch.as_ref().map(|(info, _)| info.clone()))
            .collect())
    }
    /// An absent ID is kept and reads neutral until it reconnects.
    pub fn select_device(&mut self, id: Option<String>) -> Result<(), InputError> {
        if self.selected != id {
            self.rumble = None;
            self.rumble_refused = None;
            self.revision += 1;
        }
        self.selected = id;
        Ok(())
    }
    fn selected_pad(&self) -> Option<&Pad> {
        let id = self.selected.as_deref()?;
        self.pads.iter().find(|pad| pad.info.id == id)
    }
    pub fn selected_device(&self) -> Option<&str> {
        self.selected.as_deref()
    }
    /// A listed controller, other than the selected one, that was at rest and
    /// now has a button, the d-pad, a trigger or a stick past halfway held.
    /// Every connected controller reports, selected or not. One held when
    /// first seen counts only after it is let go.
    pub fn pressed_pad(&mut self) -> Option<String> {
        let mut pressed = None;
        let mut idle = Vec::with_capacity(self.pads.len());
        for pad in &self.pads {
            // SAFETY: main-thread reads of the framework's current values.
            let engaged = unsafe { pad.controller.extendedGamepad() }
                .is_some_and(|gamepad| unsafe { engaged(&gamepad) });
            if !engaged {
                idle.push(pad.info.id.clone());
            } else if pressed.is_none()
                && self.selected.as_deref() != Some(pad.info.id.as_str())
                && self.idle.contains(&pad.info.id)
            {
                pressed = Some(pad.info.id.clone());
            }
        }
        self.idle = idle;
        pressed
    }
    pub fn poll(&mut self) -> RawInputState {
        if let Some((info, state)) = &self.touch
            && self.selected.as_deref() == Some(info.id.as_str())
        {
            return state.clone();
        }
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
        match self.selected_pad() {
            Some(pad) if rumble::Rumble::available(&pad.controller) => {
                MotorCapability::GameControllerHaptics
            }
            _ => MotorCapability::Unsupported,
        }
    }
    pub fn motor_endpoint_revision(&self) -> u64 {
        self.revision
    }
    pub fn set_motors(&mut self, output: MotorOutput) -> Result<(), InputError> {
        let Some(pad) = self.selected_pad() else {
            return Ok(());
        };
        let id = pad.info.id.clone();
        if self.rumble.as_ref().is_none_or(|(held, _)| *held != id) {
            if output == MotorOutput::ZERO || self.rumble_refused.as_ref() == Some(&id) {
                self.rumble = None;
                return Ok(());
            }
            match rumble::Rumble::start(&pad.controller) {
                Some(started) => self.rumble = Some((id.clone(), started)),
                None => {
                    self.rumble_refused = Some(id);
                    return Err(InputError(
                        "the controller's haptics engine did not start".into(),
                    ));
                }
            }
        }
        if let Some((_, rumble)) = &self.rumble
            && !rumble.play(output)
        {
            // An engine stops when the app loses the device or goes to the
            // background; the next write starts a fresh one.
            self.rumble = None;
            return Err(InputError("the controller's haptics engine stopped".into()));
        }
        Ok(())
    }
    pub fn stop_motors(&mut self) -> Result<(), InputError> {
        self.rumble = None;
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
                // A micro gamepad (Siri Remote) lacks the full pad layout.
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

/// Whether anything on the pad is held. The XInput layout reads every
/// element: sticks in axes 0 to 3, triggers (resting at -1) in 4 and 5.
///
/// # Safety
/// Main thread only, like every GameController read.
unsafe fn engaged(gamepad: &GCExtendedGamepad) -> bool {
    let state = unsafe { read(gamepad, DeviceKind::Xbox) };
    state.buttons.iter().any(|&held| held)
        || state.hats.iter().any(Option::is_some)
        || state.axes[..4].iter().any(|value| value.abs() > 0.5)
        || state.axes[4..6].iter().any(|&value| value > 0.0)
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
