//! Controller rumble through CoreHaptics, the engine GameController hands out
//! for each actuator of a pad.
//!
//! A pad with separate handle actuators (Xbox, DualSense, DualShock 4) gets
//! one engine per handle: the left plays the low-frequency motor's strength
//! and the right the high-frequency one's, as the two XInput motors sit. A
//! pad with one actuator gets one engine playing the stronger of the two.
//! Each engine runs one endless continuous event, and the game's motor bytes
//! become its intensity control, so a change costs one parameter send.
use super::*;
use objc2::{AnyThread, msg_send, rc::Retained, runtime::ProtocolObject};
use objc2_core_haptics::{
    CHHapticDynamicParameter, CHHapticDynamicParameterIDHapticIntensityControl, CHHapticEngine,
    CHHapticEvent, CHHapticEventParameter, CHHapticEventParameterIDHapticIntensity,
    CHHapticEventParameterIDHapticSharpness, CHHapticEventTypeHapticContinuous, CHHapticPattern,
    CHHapticPatternPlayer, CHHapticTimeImmediate,
};
use objc2_foundation::NSArray;
use objc2_game_controller::{
    GCController, GCDeviceHaptics, GCHapticDurationInfinite, GCHapticsLocality,
    GCHapticsLocalityDefault, GCHapticsLocalityLeftHandle, GCHapticsLocalityRightHandle,
};

#[derive(Clone, Copy)]
enum Side {
    /// The left handle: the low-frequency (heavy) motor.
    Low,
    /// The right handle: the high-frequency (light) motor.
    High,
    /// A single actuator for both.
    Both,
}

struct Actuator {
    side: Side,
    // Kept alive while its player runs.
    _engine: Retained<CHHapticEngine>,
    // The plain player: macOS refuses an advanced one on a controller's
    // engine, and nothing here loops, seeks or pauses.
    player: Retained<ProtocolObject<dyn CHHapticPatternPlayer>>,
}

/// The running engines of one controller.
pub(super) struct Rumble {
    actuators: Vec<Actuator>,
}

impl Rumble {
    /// Whether `controller` has haptics at all.
    pub(super) fn available(controller: &GCController) -> bool {
        // SAFETY: a main-thread property read.
        unsafe { controller.haptics() }.is_some()
    }

    /// Start silent engines for `controller`'s actuators; `None` when it has
    /// none or CoreHaptics refused.
    pub(super) fn start(controller: &GCController) -> Option<Self> {
        // SAFETY: main-thread GameController and CoreHaptics calls with
        // framework-owned constants; failures come back as values.
        unsafe {
            let haptics = controller.haptics()?;
            let localities = haptics.supportedLocalities();
            let handles = localities.containsObject(GCHapticsLocalityLeftHandle)
                && localities.containsObject(GCHapticsLocalityRightHandle);
            let sides: Vec<(Side, &GCHapticsLocality)> = if handles {
                vec![
                    (Side::Low, GCHapticsLocalityLeftHandle),
                    (Side::High, GCHapticsLocalityRightHandle),
                ]
            } else {
                vec![(Side::Both, GCHapticsLocalityDefault)]
            };
            let mut actuators = Vec::new();
            for (side, locality) in sides {
                actuators.push(actuator(&haptics, side, locality)?);
            }
            Some(Self { actuators })
        }
    }

    /// Play `output`; false when an engine stopped (the caller restarts).
    pub(super) fn play(&self, output: MotorOutput) -> bool {
        let strength = |value: u16| f32::from(value) / f32::from(u16::MAX);
        self.actuators.iter().all(|actuator| {
            let value = match actuator.side {
                Side::Low => strength(output.low_frequency),
                Side::High => strength(output.high_frequency),
                Side::Both => strength(output.low_frequency.max(output.high_frequency)),
            };
            intensity(&actuator.player, value)
        })
    }
}

impl Drop for Rumble {
    fn drop(&mut self) {
        for actuator in &self.actuators {
            // SAFETY: stopping a player this object started.
            let _ = unsafe { actuator.player.stopAtTime_error(CHHapticTimeImmediate) };
        }
    }
}

/// One engine at `locality` running an endless continuous event, silenced
/// until the game drives it. Sharpness leans low for the heavy motor and high
/// for the light one.
///
/// # Safety
/// Main thread, as every GameController call.
unsafe fn actuator(
    haptics: &GCDeviceHaptics,
    side: Side,
    locality: &GCHapticsLocality,
) -> Option<Actuator> {
    // `createEngineWithLocality:` exists on macOS 11 and iOS 14; the bindings
    // declare it for iOS only, so it is sent directly.
    let engine: Option<Retained<CHHapticEngine>> =
        unsafe { msg_send![haptics, createEngineWithLocality: locality] };
    let engine = engine?;
    let sharpness = match side {
        Side::Low => 0.2,
        Side::High => 0.8,
        Side::Both => 0.5,
    };
    unsafe {
        engine.startAndReturnError().ok()?;
        let parameters = NSArray::from_retained_slice(&[
            CHHapticEventParameter::initWithParameterID_value(
                CHHapticEventParameter::alloc(),
                CHHapticEventParameterIDHapticIntensity,
                1.0,
            ),
            CHHapticEventParameter::initWithParameterID_value(
                CHHapticEventParameter::alloc(),
                CHHapticEventParameterIDHapticSharpness,
                sharpness,
            ),
        ]);
        let event = CHHapticEvent::initWithEventType_parameters_relativeTime_duration(
            CHHapticEvent::alloc(),
            CHHapticEventTypeHapticContinuous,
            &parameters,
            0.0,
            f64::from(GCHapticDurationInfinite),
        );
        let pattern = CHHapticPattern::initWithEvents_parameters_error(
            CHHapticPattern::alloc(),
            &NSArray::from_retained_slice(&[event]),
            &NSArray::new(),
        )
        .ok()?;
        let player = engine.createPlayerWithPattern_error(&pattern).ok()?;
        if !intensity(&player, 0.0) {
            return None;
        }
        player.startAtTime_error(CHHapticTimeImmediate).ok()?;
        Some(Actuator {
            side,
            _engine: engine,
            player,
        })
    }
}

/// Set a running player's intensity control, 0 (silent) to 1.
fn intensity(player: &ProtocolObject<dyn CHHapticPatternPlayer>, value: f32) -> bool {
    // SAFETY: a parameter send to a player this module created.
    unsafe {
        let parameter = CHHapticDynamicParameter::initWithParameterID_value_relativeTime(
            CHHapticDynamicParameter::alloc(),
            CHHapticDynamicParameterIDHapticIntensityControl,
            value.clamp(0.0, 1.0),
            0.0,
        );
        player
            .sendParameters_atTime_error(
                &NSArray::from_retained_slice(&[parameter]),
                CHHapticTimeImmediate,
            )
            .is_ok()
    }
}
