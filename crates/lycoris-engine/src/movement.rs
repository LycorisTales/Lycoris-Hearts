use crate::fall_control::ee;
use std::io;

pub mod battle_floor;
pub mod chr_collision;
pub mod connect;

// ---------------------------------------------------------------------------
// Constants, each with the instruction that carries it
// ---------------------------------------------------------------------------

pub const SPEED_SCALE: f32 = 1000.0;

pub const REAIM_SPEED_GAIN: f32 = 4.0;

pub const TURN_LONG_FRAMES: f32 = 6.0;

pub const TURN_BASE_FRAMES: f32 = 15.0;

pub const TURN_SPAN_FRAMES: f32 = 30.0;

pub const TURN_STILL_SPEED: f32 = 0.01;

pub const TURN_SCALE_SPEED: f32 = 5.0;

pub const RATE_END_MARGIN: f32 = 0.1;

pub const TRANSITION_MIN_SPEED: f32 = 1.0;

pub const TRANSITION_RESIDUAL: f32 = 2.0;

pub const TRANSITION_STALL_LIMIT: f32 = 120.0;

pub const CLIMB_LIMIT_DEFAULT: f32 = 100.0;

pub const FOLLOW_OFF_HEIGHT: f32 = -1.0e7;

pub const SLIDE_REJECT_LOW: f32 = 1.2217305;

pub const SLIDE_REJECT_HIGH: f32 = 1.9198622;

pub const SLIDE_BIAS: f32 = 0.15;

pub const MAX_POINTS: usize = 85;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum RotateCapture {
    Vector([f32; 3]),
    Character {
        character: u32,
        variant: u32,
        offset: [f32; 3],
        copy_posture: bool,
    },
    Posture(crate::placement::Posture),
    Node {
        target: connect::CaptureTarget,
        name: [u8; 16],
        offset: [f32; 3],
        /// Character/map-object target flags: 8 copies posture, 16 rotates
        /// the position offset, 32 premultiplies the posture offset.
        flags: u8,
    },
    /// Face the character's own movement (its position differ). `lanes` is
    /// the rotate mode's bits 2..4 (pitch, yaw, roll).
    Differ {
        character: u32,
        variant: u32,
        lanes: u8,
    },
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CharacterRotate {
    pub capture: Option<RotateCapture>,
    pub target: crate::placement::Posture,
    pub current: crate::placement::Posture,
    // The target and current quaternions persist across Runs. The public Euler
    // postures are views; rebuilding the quaternions from them each Run loses
    // the sign and introduces repeated decomposition error.
    target_quaternion: [f32; 4],
    current_quaternion: [f32; 4],
    pub duration: Option<f32>,
    pub axis_mask: u8,
    pub offset: crate::placement::Posture,
    pub rate: f32,
    pub active: bool,
    timed: Option<TimedRotate>,
    speed_limited: bool,
    angular_speed: f32,
    speed_ramp: Option<RotateSpeedRamp>,
    /// Rotate type 3 (command 0x2D operation 6): the body rotation takes the
    /// target from the left stick. Any other type write ends it.
    #[serde(default)]
    stick: bool,
    /// Body slope: the rotate mode's bits 5..6, then the slope target,
    /// current, rate and frame clock.
    slope_mode: u8,
    slope_target: [f32; 4],
    slope_current: [f32; 4],
    slope_rate: f32,
    slope_clock: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
struct RotateSpeedRamp {
    from: f32,
    to: f32,
    frames: f32,
    elapsed: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
struct TimedRotate {
    from: [f32; 4],
    to: [f32; 4],
    frames: f32,
    elapsed: f32,
    controller: PostureController,
}

impl CharacterRotate {
    #[must_use]
    pub fn target_euler_for_save(&self) -> [f32; 3] {
        let matrix = crate::dynamics::quaternion_rows(self.target_quaternion, [0.0; 3]);
        crate::node_billboard::matrix_to_euler(&matrix)
    }

    pub fn new(posture: crate::placement::Posture) -> Self {
        Self {
            capture: None,
            target: posture,
            current: posture,
            target_quaternion: posture_quaternion(posture),
            current_quaternion: posture_quaternion(posture),
            duration: None,
            axis_mask: 0,
            offset: crate::placement::Posture::default(),
            rate: 0.2,
            active: false,
            timed: None,
            speed_limited: false,

            angular_speed: std::f32::consts::PI,
            speed_ramp: None,
            stick: false,
            // The constructor zeroes the mode and the quaternions; rate 0.2.
            slope_mode: 0,
            slope_target: [0.0, 0.0, 0.0, 1.0],
            slope_current: [0.0, 0.0, 0.0, 1.0],
            slope_rate: 0.2,
            slope_clock: 0.0,
        }
    }

    /// Character setup sets the slope mode (bits 5..6) from RCAD byte 9 bit
    /// 6. The same writes clear the bit-7 snap, which nothing here sets.
    pub fn set_body_slope_mode(&mut self, mode: u8) {
        self.slope_mode = mode & 3;
    }

    /// Body slope. `land` is the collision's land word and normal, `None`
    /// without a collision class.
    /// Mode 2 always follows the normal, mode 1 only on land type 2.
    pub fn body_slope(&mut self, land: Option<(u32, [f32; 3])>, sync: f32) {
        let normal = match (self.slope_mode, land) {
            (2, Some((_, normal))) => Some(normal),
            (1, Some((word, normal))) if (word >> 8) & 0xFF == 2 => Some(normal),
            _ => None,
        };
        self.slope_target = normal
            .and_then(|normal| {
                crate::particles::frame::euler_quaternion(look_at_y_axis([
                    -normal[0], -normal[1], normal[2],
                ]))
                .ok()
            })
            .unwrap_or([0.0, 0.0, 0.0, 1.0]);
        self.slope_clock += sync;
        while self.slope_clock >= 1.0 {
            self.slope_current =
                crate::dynamics::fast_slerp(self.slope_current, self.slope_target, self.slope_rate);
            self.slope_clock -= 1.0;
        }
    }

    /// The current slope, which Run multiplies after the facing.
    pub fn body_slope_quaternion(&self) -> [f32; 4] {
        self.slope_current
    }

    /// Fold the complete cross-frame controller state. Equal drawn postures
    /// can still have different future turns when their keys or clocks differ.
    pub(crate) fn fold_digest(&self, sink: &mut impl FnMut(u32)) {
        let posture = |value: crate::placement::Posture, sink: &mut dyn FnMut(u32)| {
            sink(value.pitch.to_bits());
            sink(value.yaw.to_bits());
            sink(value.roll.to_bits());
        };
        posture(self.current, sink);
        posture(self.target, sink);
        posture(self.offset, sink);
        for value in self
            .current_quaternion
            .into_iter()
            .chain(self.target_quaternion)
        {
            sink(value.to_bits());
        }
        sink(self.axis_mask.into());
        sink(self.rate.to_bits());
        // Bit 1 is the type-3 mode; without it the word is as it was.
        sink(u32::from(self.active) | (u32::from(self.stick) << 1));
        sink(u32::from(self.speed_limited));
        sink(self.angular_speed.to_bits());
        sink(u32::from(self.duration.is_some()));
        if let Some(value) = self.duration {
            sink(value.to_bits());
        }
        match &self.capture {
            None => sink(0),
            Some(RotateCapture::Vector(point)) => {
                sink(1);
                for value in point {
                    sink(value.to_bits());
                }
            }
            Some(RotateCapture::Character {
                character,
                variant,
                offset,
                copy_posture,
            }) => {
                sink(2);
                sink(*character);
                sink(*variant);
                for value in offset {
                    sink(value.to_bits());
                }
                sink(u32::from(*copy_posture));
            }
            Some(RotateCapture::Posture(value)) => {
                sink(3);
                posture(*value, sink);
            }
            Some(RotateCapture::Node {
                target,
                name,
                offset,
                flags,
            }) => {
                sink(4);
                match target {
                    connect::CaptureTarget::Character { number, variant } => {
                        sink(0);
                        sink(u32::from(*number));
                        sink(u32::from(*variant));
                    }
                    connect::CaptureTarget::Map => sink(1),
                    connect::CaptureTarget::Camera => sink(2),
                }
                for bytes in name.as_chunks::<4>().0 {
                    sink(u32::from_le_bytes(*bytes));
                }
                for value in offset {
                    sink(value.to_bits());
                }
                sink(u32::from(*flags));
            }
            Some(RotateCapture::Differ {
                character,
                variant,
                lanes,
            }) => {
                sink(5);
                sink(*character);
                sink(*variant);
                sink(u32::from(*lanes));
            }
        }
        sink(u32::from(self.timed.is_some()));
        if let Some(timed) = self.timed {
            for value in timed.from.into_iter().chain(timed.to) {
                sink(value.to_bits());
            }
            sink(timed.frames.to_bits());
            sink(timed.elapsed.to_bits());
            sink(timed.controller as u32);
        }
        sink(u32::from(self.speed_ramp.is_some()));
        if let Some(ramp) = self.speed_ramp {
            for value in [ramp.from, ramp.to, ramp.frames, ramp.elapsed] {
                sink(value.to_bits());
            }
        }
        sink(u32::from(self.slope_mode));
        for value in self
            .slope_target
            .into_iter()
            .chain(self.slope_current)
            .chain([self.slope_rate, self.slope_clock])
        {
            sink(value.to_bits());
        }
    }

    pub fn arm(
        &mut self,
        capture: RotateCapture,
        duration: f32,
        axis_mask: u8,
        offset: crate::placement::Posture,
        current: crate::placement::Posture,
    ) {
        self.current = current;
        self.current_quaternion = posture_quaternion(current);
        self.capture = Some(capture);
        self.duration = (duration >= 0.0).then_some(duration);
        self.axis_mask = axis_mask;
        self.offset = offset;
        self.rate = 0.2;
        self.active = true;
        self.timed = None;

        self.speed_limited = false;
        // Every target setter stores its own rotate type.
        self.stick = false;
    }

    pub fn reset(&mut self) {
        self.capture = None;
        self.duration = None;
        self.active = false;
        self.timed = None;
        self.speed_limited = false;
        // Command 0x2D resets the rotate type to 0.
        self.stick = false;
    }

    /// Command 0x2D operation 6: rotate type 3, after the prologue resets the
    /// capture and sets rate 0.2. The target and current quaternions keep
    /// their values.
    pub fn set_stick_turn(&mut self) {
        self.reset();
        self.rate = 0.2;
        self.active = true;
        self.stick = true;
    }

    /// Whether the rotate type is 3 (stick turn).
    pub fn stick_turn(&self) -> bool {
        self.stick
    }

    /// The body rotation's stick target: the quaternion of Euler
    /// (0, yaw, 0) becomes the target.
    pub fn set_stick_yaw(&mut self, yaw: f32) {
        self.target = crate::placement::Posture {
            pitch: 0.0,
            yaw,
            roll: 0.0,
        };
        self.target_quaternion = posture_quaternion(self.target);
    }

    pub fn rotation_pending(&self) -> bool {
        !self.movement_allowed(f32::from_bits(0x3c8e_fa35))
    }

    pub(crate) fn movement_allowed(&self, max_remaining_angle: f32) -> bool {
        quaternion_facing_angle(self.current_quaternion, self.target_quaternion)
            < max_remaining_angle
    }

    pub fn set_chara_posture_smooth(&mut self, posture: crate::placement::Posture) {
        self.capture = None;
        self.target = posture;
        self.target_quaternion = posture_quaternion(posture);
        self.duration = None;
        self.axis_mask = 0;
        self.offset = crate::placement::Posture::default();
        self.rate = 0.2;
        self.active = true;
        self.timed = None;

        self.speed_limited = false;
        // A smooth posture set resets the rotate type to 0.
        self.stick = false;
    }

    pub fn set_speed_limit(&mut self, speed: f32, frames: f32, default_speed: Option<f32>) {
        self.speed_ramp = None;
        self.speed_limited = true;
        let speed = if speed < 0.0 {
            let Some(speed) = default_speed else {
                return;
            };
            speed
        } else if speed <= std::f32::consts::PI {
            speed
        } else {
            std::f32::consts::PI
        };
        if speed == self.angular_speed {
            return;
        }
        if frames <= 0.0 {
            self.angular_speed = speed;
        } else {
            self.speed_ramp = Some(RotateSpeedRamp {
                from: self.angular_speed,
                to: speed,
                frames,
                elapsed: 0.0,
            });
        }
    }

    pub fn set_chara_posture(&mut self, posture: crate::placement::Posture) {
        self.target = posture;
        self.current = posture;
        let quaternion = posture_quaternion(posture);
        self.target_quaternion = quaternion;
        self.current_quaternion = quaternion;
    }

    /// Copies the supplied quaternion to both kept
    /// rotation fields without replacing the existing capture or mode.
    pub(crate) fn set_chara_quaternion(&mut self, quaternion: [f32; 4]) {
        self.target_quaternion = quaternion;
        self.current_quaternion = quaternion;
        let posture = quaternion_posture(quaternion);
        self.target = posture;
        self.current = posture;
    }

    pub(crate) fn current_quaternion(&self) -> [f32; 4] {
        self.current_quaternion
    }

    pub(crate) fn freeze_current(&mut self) {
        self.target = self.current;
        self.target_quaternion = self.current_quaternion;
    }

    pub fn absorb_root_rotation(
        &mut self,
        object_posture: crate::placement::Posture,
        differ: [f32; 4],
    ) -> bool {
        // Rotate type 3 branches past type 0's product with the rotation
        // differ.
        if self.capture.is_some() || self.timed.is_some() || self.stick {
            return false;
        }
        if !self.active {
            self.set_chara_posture(object_posture);
            self.active = true;
        }
        self.target_quaternion = quaternion_with_differ(self.target_quaternion, differ);
        self.current_quaternion = quaternion_with_differ(self.current_quaternion, differ);
        self.target = quaternion_posture(self.target_quaternion);
        self.current = quaternion_posture(self.current_quaternion);
        true
    }

    pub fn snap(&mut self) {
        self.current = self.target;
        self.current_quaternion = self.target_quaternion;
        self.rate = 1.0;
        // Command 0x2D publishes the posture and rate without
        // changing the capture's authored duration, including indefinite -1.
    }

    pub fn timed_linear(&mut self, frames: f32) {
        self.timed_posture(frames, PostureController::Linear);
    }

    pub fn timed_hermite(&mut self, frames: f32) {
        self.timed_posture(frames, PostureController::Hermite);
    }

    fn timed_posture(&mut self, frames: f32, controller: PostureController) {
        self.timed = Some(TimedRotate {
            from: self.current_quaternion,
            to: self.target_quaternion,
            frames,
            elapsed: 0.0,
            controller,
        });

        self.capture = None;
        self.duration = None;
        self.speed_limited = false;
        self.active = true;
        // A timed move posture sets rotate type 2.
        self.stick = false;
    }

    pub fn set_resolved_target(&mut self, posture: crate::placement::Posture) {
        self.target = mask_posture(posture, self.axis_mask, self.offset);
        self.target_quaternion = posture_quaternion(self.target);
    }

    /// The capture composes and normalizes the node quaternion before the
    /// body rotation masks any disabled axes.
    pub(crate) fn set_captured_posture(&mut self, quaternion: [f32; 4], offset_first: bool) {
        let offset = posture_quaternion(self.offset);
        let quaternion = if offset_first {
            quaternion_with_differ(offset, quaternion)
        } else {
            quaternion_with_differ(quaternion, offset)
        };
        let posture = quaternion_posture(quaternion);
        if self.axis_mask & 7 == 7 {
            self.target_quaternion = quaternion;
            self.target = posture;
        } else {
            self.target = mask_posture(posture, self.axis_mask, Default::default());
            self.target_quaternion = posture_quaternion(self.target);
        }
    }

    pub fn capture_running(&self) -> bool {
        self.capture.is_some() && self.duration.is_none_or(|remaining| remaining > 0.0)
    }

    pub fn run(&mut self, sync: f32) -> crate::placement::Posture {
        if let Some(ramp) = self.speed_ramp.as_mut() {
            let amount = (ramp.elapsed / ramp.frames).clamp(0.0, 1.0);
            self.angular_speed = crate::camera_runtime::linear_lane(ramp.from, ramp.to, amount);
            ramp.elapsed = ee::add(ramp.elapsed, sync);
            if ramp.elapsed > ramp.frames {
                self.speed_ramp = None;
            }
        }
        if !self.active {
            return self.current;
        }

        if let Some(timed) = self.timed.as_mut() {
            let linear_amount = if timed.frames > 0.0 {
                (timed.elapsed / timed.frames).clamp(0.0, 1.0)
            } else {
                1.0
            };

            let amount = if timed.controller == PostureController::Hermite {
                crate::camera_runtime::hermite_coefficients(linear_amount)[1]
            } else {
                linear_amount
            };
            self.target_quaternion = crate::dynamics::fast_slerp(timed.from, timed.to, amount);
            self.target = quaternion_posture(self.target_quaternion);
            timed.elapsed = ee::add(timed.elapsed, sync);
            if timed.elapsed <= timed.frames {
                self.current_quaternion = self.target_quaternion;
                self.current = self.target;
                return self.current;
            }
            self.timed = None;
        }
        if let Some(remaining) = self.duration.as_mut() {
            if *remaining <= 0.0 {
                self.capture = None;
                self.duration = None;
            } else {
                *remaining -= sync;
            }
        }
        // The rotate step: 1 - powf(1 - rate, sync), or the speed limit as
        // min.s(mul.s speed * sync div.s angle, 1.0) with `c.eq.s 0` giving 0.
        use crate::fall_control::ee;
        let amount = if self.speed_limited {
            let angle = quaternion_facing_angle(self.current_quaternion, self.target_quaternion);
            if ee::eq(0.0, angle) {
                0.0
            } else {
                let amount = ee::div(ee::mul(self.angular_speed, sync), angle);
                if ee::lt(1.0, amount) { 1.0 } else { amount }
            }
        } else {
            // No rate shortcut: a rate of 1 (snap, command 0x2D) takes powf(0,
            // sync) = 0 and FastSlerp by 1 like any other rate.
            ee::sub(
                1.0,
                crate::camera_runtime::libm::powf(ee::sub(1.0, self.rate), sync),
            )
        };
        self.current_quaternion =
            crate::dynamics::fast_slerp(self.current_quaternion, self.target_quaternion, amount);
        self.current = quaternion_posture(self.current_quaternion);
        self.current
    }
}

fn quaternion_facing_angle(from: [f32; 4], to: [f32; 4]) -> f32 {
    let forward = |quaternion| {
        let matrix = crate::dynamics::quaternion_rows(quaternion, [0.0; 3]);
        [matrix[0][2], matrix[1][2], matrix[2][2]]
    };
    // The quaternion difference: mul.s per lane, add.s z + (x + y),
    // `c.le.s 1.0` / `c.lt.s -1.0` clamps, then acosf. The forward columns
    // come from a VU0 microprogram, formed here on the host.
    use crate::fall_control::ee;
    let a = forward(from);
    let b = forward(to);
    let mut dot = ee::add(
        ee::mul(a[2], b[2]),
        ee::add(ee::mul(a[0], b[0]), ee::mul(a[1], b[1])),
    );
    if !ee::le(dot, 1.0) {
        dot = 1.0;
    } else if ee::lt(dot, -1.0) {
        dot = -1.0;
    }
    crate::camera_runtime::libm::acosf(dot)
}

fn posture_quaternion(posture: crate::placement::Posture) -> [f32; 4] {
    crate::dynamics::root_quaternion([posture.pitch, posture.yaw, posture.roll])
}

fn quaternion_posture(quaternion: [f32; 4]) -> crate::placement::Posture {
    let matrix = crate::dynamics::quaternion_rows(quaternion, [0.0; 3]);
    crate::placement::Placement::from_matrix(&matrix).posture
}

fn quaternion_with_differ(quaternion: [f32; 4], differ: [f32; 4]) -> [f32; 4] {
    // The VU0 quaternion normalize: a zero product stays zero.
    crate::vu0::micro_normalize4(crate::dynamics::quaternion_multiply(quaternion, differ))
}

fn mask_posture(
    posture: crate::placement::Posture,
    mask: u8,
    offset: crate::placement::Posture,
) -> crate::placement::Posture {
    crate::placement::Posture {
        pitch: (if mask & 1 != 0 { posture.pitch } else { 0.0 }) + offset.pitch,
        yaw: (if mask & 2 != 0 { posture.yaw } else { 0.0 }) + offset.yaw,
        roll: (if mask & 4 != 0 { posture.roll } else { 0.0 }) + offset.roll,
    }
}

pub const SUBMANAGER_ORDER: [(&str, u32, u32); 15] = [
    ("chara load check manager", 0x0029_6230, 0x0000_1000),
    ("chr life manager", 0x0029_C800, 0x0000_2000),
    ("chara equipment manager", 0x002A_D690, 0x0000_2800),
    ("chara auto rate manager", 0x0029_C6D0, 0x0000_3000),
    ("chara move manager", 0x0029_C060, 0x0000_5000),
    ("chr rotate manager", 0x0029_BE50, 0x0000_6000),
    ("chr effect manager", 0x002A_B360, 0x0000_6800),
    ("chara option manager", 0x0029_C320, 0x0000_7000),
    ("chr collision manager", 0x002B_70E0, 0x0000_8000),
    ("chara anm speed from differ", 0x0029_B440, 0x0000_8800),
    ("chara reflect differ", 0x0029_B390, 0x0000_9000),
    ("chara fix object manager", 0x0029_AFF0, 0x0000_9400),
    ("chara disp manager", 0x002A_8CE0, 0x0000_A000),
    ("chara comp bill board manager", 0x0029_B660, 0x0000_B000),
    ("chara make matrix manager", 0x0029_BD20, 0x8000_0000),
];

pub mod move_flags {

    pub const DROP_Y: u16 = 0x0001;

    pub const NO_FACING: u16 = 0x0002;

    pub const POINT_SPEED: u16 = 0x0004;

    pub const DRIVE_PITCH: u16 = 0x0008;

    pub const ALLOCATED: u16 = 0x4000;

    pub const PAUSED: u16 = 0x8000;
}

// ---------------------------------------------------------------------------
// Diagnostics
// ---------------------------------------------------------------------------

/// Everything this module refuses to invent, reported with the address of the
/// routine that would answer it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MovementDiagnostic {
    UnmodelledRunState(u16),
    /// State 4's descending throw needs a background height query.
    ThrowGroundUnavailable,

    VibrationRandomUnavailable,

    CatchCameraUnavailable,

    MoveStartWithoutPoints,

    MoveStartTeleportOutOfRange,

    ArrivalCallbackIgnored,

    IdleRequestUnavailable,

    TrigonometrySubstituted,

    CharacterCollisionUnported,

    FallProcUnported,
}

impl MovementDiagnostic {
    /// A stable dotted code for a structured report.
    pub fn code(self) -> &'static str {
        match self {
            Self::UnmodelledRunState(_) => "movement.run.state_unported",
            Self::ThrowGroundUnavailable => "movement.throw.ground_unavailable",
            Self::VibrationRandomUnavailable => "movement.vibration.random_unavailable",
            Self::CatchCameraUnavailable => "movement.catch_camera.frame_unavailable",
            Self::MoveStartWithoutPoints => "movement.start.no_points",
            Self::MoveStartTeleportOutOfRange => "movement.start.teleport_out_of_range",
            Self::ArrivalCallbackIgnored => "movement.point.callback_ignored",
            Self::IdleRequestUnavailable => "movement.motion.idle_request_unavailable",
            Self::TrigonometrySubstituted => "movement.trig.substituted",
            Self::CharacterCollisionUnported => "movement.ground.character_collision_unported",
            Self::FallProcUnported => "movement.run.fall_proc_unported",
        }
    }
}

/// A fixed-capacity diagnostic sink, so a tick allocates nothing.
///
/// Overflow is reported rather than dropped silently.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Diagnostics {
    items: [Option<MovementDiagnostic>; 6],
    count: usize,
    overflowed: bool,
}

impl Diagnostics {
    pub fn push(&mut self, diagnostic: MovementDiagnostic) {
        if self.items.iter().flatten().any(|held| *held == diagnostic) {
            return;
        }
        match self.items.get_mut(self.count) {
            Some(slot) => {
                *slot = Some(diagnostic);
                self.count += 1;
            }
            None => self.overflowed = true,
        }
    }

    pub fn extend(&mut self, other: Self) {
        for diagnostic in other.iter() {
            self.push(diagnostic);
        }
        self.overflowed |= other.overflowed;
    }

    pub fn iter(&self) -> impl Iterator<Item = MovementDiagnostic> + '_ {
        self.items.iter().copied().flatten()
    }

    pub fn contains(&self, diagnostic: MovementDiagnostic) -> bool {
        self.iter().any(|held| held == diagnostic)
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn overflowed(&self) -> bool {
        self.overflowed
    }
}

// ---------------------------------------------------------------------------
// Geometry, in the engine's own order
// ---------------------------------------------------------------------------

pub fn is_less(a: f32, b: f32) -> bool {
    matches!(a.partial_cmp(&b), Some(std::cmp::Ordering::Less))
}

/// The inline vector length every caller of this helper uses (path
/// distances, the move Run, its turn and the walking distance): vmul.xyz,
/// vadday.x, vmaddz.x, VSQRT.
pub fn length3(vector: [f32; 3]) -> f32 {
    crate::vu0::length(vector)
}

/// A Y-axis look-at from the origin with angle 0: the Euler triple that
/// turns +Y onto `direction`.
pub(crate) fn look_at_y_axis(direction: [f32; 3]) -> [f32; 3] {
    // mul.s squares, `c.eq.s 0`, add.s, sqrt.s, then atan2f twice.
    use crate::fall_control::ee;
    use crate::world::fall_ground::atan2f;
    let [dx, dy, dz] = direction;
    let (xx, yy) = (ee::mul(dx, dx), ee::mul(dy, dy));
    if ee::eq(0.0, xx) && ee::eq(0.0, yy) {
        let pitch = if ee::lt(dz, 0.0) {
            std::f32::consts::FRAC_PI_2
        } else {
            -std::f32::consts::FRAC_PI_2
        };
        return [pitch, 0.0, 0.0];
    }
    [
        atan2f(ee::neg(dz), ee::sqrt(ee::add(xx, yy))),
        0.0,
        atan2f(dx, dy),
    ]
}

/// A vector look-at with angle 0: sub.s deltas, mul.s squares, `c.eq.s 0`,
/// add.s, sqrt.s, then atan2f for the pitch (-dy over the root) and the yaw
/// (dx over dz).
pub fn look_at(from: [f32; 3], to: [f32; 3]) -> (f32, f32) {
    use crate::fall_control::ee;
    use crate::world::fall_ground::atan2f;
    let dx = ee::sub(to[0], from[0]);
    let dz = ee::sub(to[2], from[2]);
    let (xx, zz) = (ee::mul(dx, dx), ee::mul(dz, dz));
    let dy = ee::sub(to[1], from[1]);
    if ee::eq(0.0, xx) && ee::eq(0.0, zz) {
        return (
            if ee::lt(dy, 0.0) {
                std::f32::consts::FRAC_PI_2
            } else {
                -std::f32::consts::FRAC_PI_2
            },
            0.0,
        );
    }
    (
        atan2f(ee::neg(dy), ee::sqrt(ee::add(xx, zz))),
        atan2f(dx, dz),
    )
}

pub fn lift_yaw(yaw: f32) -> f32 {
    if yaw < 0.0 {
        yaw + std::f32::consts::TAU
    } else {
        yaw
    }
}

pub fn sin_cos(theta: f32) -> (f32, f32) {
    theta.sin_cos()
}

/// Ordinary root displacement follows the object basis. Only the point
/// controller evaluates the short sine polynomial for both rotations.
pub fn rotate_local_step(step: [f32; 3], pitch: f32, yaw: f32) -> [f32; 3] {
    rotate_step_with(step, pitch.sin_cos(), yaw.sin_cos())
}

fn rotate_point_step(step: [f32; 3], pitch: f32, yaw: f32) -> [f32; 3] {
    let [cp, sp] = crate::particles::math::fast_sincos(pitch);
    let [cy, sy] = crate::particles::math::fast_sincos(yaw);
    rotate_step_with(step, (sp, cp), (sy, cy))
}

fn rotate_step_with(
    step: [f32; 3],
    (sin_pitch, cos_pitch): (f32, f32),
    (sin_yaw, cos_yaw): (f32, f32),
) -> [f32; 3] {
    let y = ee::sub(ee::mul(step[1], cos_pitch), ee::mul(step[2], sin_pitch));
    let z = ee::add(ee::mul(step[1], sin_pitch), ee::mul(step[2], cos_pitch));
    let x = ee::add(ee::mul(step[0], cos_yaw), ee::mul(z, sin_yaw));
    let z = ee::add(ee::mul(-step[0], sin_yaw), ee::mul(z, cos_yaw));
    [x, y, z]
}

fn wrap_tau(angle: f32) -> f32 {
    let wrapped = crate::world::fall_ground::fmodf(angle, std::f32::consts::TAU);
    if wrapped < 0.0 {
        ee::add(wrapped, std::f32::consts::TAU)
    } else {
        wrapped
    }
}

pub fn signed_arc(from: f32, to: f32) -> f32 {
    let from = wrap_tau(from);
    let to = wrap_tau(to);
    let delta = ee::sub(to, from);
    let mut positive = !is_less(delta, 0.0);
    let mut magnitude = delta.abs();
    if magnitude > std::f32::consts::PI {
        positive = !positive;
        magnitude = ee::sub(std::f32::consts::TAU, magnitude);
    }
    if positive { magnitude } else { -magnitude }
}

/// Rate key bits: the second byte of a rate record's key, kept in bits 8..15.
/// Bits 8..9 pick the Hermite curve, bits 10..12 name the vector lanes the
/// record writes, bit 14 loops it and bit 15 copies it to a clone.
pub const RATE_KEY_HERMITE: u32 = 0x0300;
pub const RATE_KEY_LANE_SHIFT: u32 = 10;
pub const RATE_KEY_LOOP: u32 = 0x4000;
pub const RATE_KEY_CLONE_COPY: u32 = 0x8000;

/// Writes the lanes a rate key names; the other lanes keep their value.
pub fn write_key_lanes(key: u32, value: [f32; 3], into: &mut [f32; 3]) {
    let lanes = key >> RATE_KEY_LANE_SHIFT;
    for (lane, (slot, value)) in into.iter_mut().zip(value).enumerate() {
        if lanes & (1 << lane) != 0 {
            *slot = value;
        }
    }
}

fn hermite_zero_tangent(from: f32, to: f32, s: f32, vector: bool) -> f32 {
    crate::camera_runtime::hermite_lane(
        crate::camera_runtime::hermite_coefficients(s),
        [from, to, 0., 0.],
        vector,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AutoRate {
    flags: u32,
    from: f32,
    to: f32,
    duration: f32,
    time: f32,
    speed: f32,
    end: f32,
}

impl AutoRate {
    pub fn set_param(flags: u32, duration: f32, from: f32, to: f32) -> Self {
        Self {
            flags,
            from,
            to,
            duration,
            time: 0.0,
            speed: 1.0,
            end: ee::add(RATE_END_MARGIN, duration),
        }
    }

    pub fn hermite(self) -> bool {
        (self.flags >> 8) & 3 != 0
    }

    /// The rate key the record was set up with.
    pub fn key(self) -> u32 {
        self.flags
    }

    /// Whether a clone of the character takes the record over.
    pub fn copies_to_clone(self) -> bool {
        self.flags & RATE_KEY_CLONE_COPY != 0
    }

    /// Raw state identity for checkpoint digests, including a pending curve.
    pub fn fold_digest(&self, mut emit: impl FnMut(u32)) {
        for word in [
            self.flags,
            self.from.to_bits(),
            self.to.to_bits(),
            self.duration.to_bits(),
            self.time.to_bits(),
            self.speed.to_bits(),
            self.end.to_bits(),
        ] {
            emit(word);
        }
    }

    pub fn time(self) -> f32 {
        self.time
    }

    pub fn value(self) -> f32 {
        if self.time <= 0.0 {
            return self.from;
        }
        if self.time >= self.duration {
            return self.to;
        }
        let span = if self.duration == 0.0 {
            1.0
        } else {
            self.duration
        };
        let s = self.time / span;
        if self.hermite() {
            hermite_zero_tangent(self.from, self.to, s, false)
        } else {
            crate::camera_runtime::linear_lane(self.from, self.to, s)
        }
    }

    pub fn run(&mut self, sync_count: f32) -> bool {
        crate::camera_runtime::advance_rate(
            &mut self.time,
            self.end,
            self.speed,
            sync_count,
            self.flags & RATE_KEY_LOOP != 0,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct VectorRate {
    from: [f32; 3],
    to: [f32; 3],
    duration: f32,
    time: f32,
    speed: f32,
    end: f32,
    /// Rate key: curve, lanes, loop and clone-copy bits.
    #[serde(default)]
    key: u32,
}

impl VectorRate {
    /// Raw state identity for checkpoint digests, including a pending curve.
    pub fn fold_digest(&self, mut emit: impl FnMut(u32)) {
        for lane in self.from {
            emit(lane.to_bits());
        }
        for lane in self.to {
            emit(lane.to_bits());
        }
        for word in [self.duration, self.time, self.speed, self.end] {
            emit(word.to_bits());
        }
        emit(self.key);
    }

    pub fn set_param(duration: f32, from: [f32; 3], to: [f32; 3], speed: f32) -> Self {
        Self {
            from,
            to,
            duration,
            time: 0.0,

            speed,
            end: ee::add(RATE_END_MARGIN, duration),
            key: 0,
        }
    }

    /// A rate record's vector curve: the key picks the Hermite curve, the
    /// lanes it writes, looping and copying to a clone.
    pub fn set_key_param(key: u32, duration: f32, from: [f32; 3], to: [f32; 3]) -> Self {
        Self {
            key,
            ..Self::set_param(duration, from, to, 1.0)
        }
    }

    pub fn key(self) -> u32 {
        self.key
    }

    pub fn copies_to_clone(self) -> bool {
        self.key & RATE_KEY_CLONE_COPY != 0
    }

    /// Writes the current value into the lanes the key names.
    pub fn write_lanes(self, into: &mut [f32; 3]) {
        write_key_lanes(self.key, self.value(), into);
    }

    pub fn time(self) -> f32 {
        self.time
    }

    pub fn set_time(&mut self, time: f32) {
        self.time = time;
    }

    pub fn value(self) -> [f32; 3] {
        if self.time <= 0.0 {
            return self.from;
        }
        if self.time >= self.duration {
            return self.to;
        }

        let ratio = if self.duration == 0.0 {
            0.0
        } else {
            self.time / self.duration
        };
        if self.key & RATE_KEY_HERMITE != 0 {
            return std::array::from_fn(|lane| {
                hermite_zero_tangent(self.from[lane], self.to[lane], ratio, true)
            });
        }
        std::array::from_fn(|lane| {
            crate::camera_runtime::linear_lane(self.from[lane], self.to[lane], ratio)
        })
    }

    pub fn run(&mut self, sync_count: f32) -> bool {
        crate::camera_runtime::advance_rate(
            &mut self.time,
            self.end,
            self.speed,
            sync_count,
            self.key & RATE_KEY_LOOP != 0,
        )
    }
}

// ---------------------------------------------------------------------------
// The point record
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MovePoint {
    pub x: i16,
    pub y: i16,
    pub z: i16,

    pub leg: u16,

    pub speed: u16,

    pub radius: u8,

    pub motion: u8,

    pub point_type: u8,
}

impl MovePoint {
    pub fn position(self) -> [f32; 3] {
        [f32::from(self.x), f32::from(self.y), f32::from(self.z)]
    }
}

pub fn leg_length(previous: MovePoint, point: MovePoint, drop_y: bool) -> u16 {
    let delta = [
        f32::from(point.x) - f32::from(previous.x),
        if drop_y {
            0.0
        } else {
            f32::from(point.y) - f32::from(previous.y)
        },
        f32::from(point.z) - f32::from(previous.z),
    ];
    let length = length3(delta);
    if !length.is_finite() || length <= 0.0 {
        return 0;
    }
    if length >= f32::from(u16::MAX) {
        return u16::MAX;
    }
    length as u16
}

// ---------------------------------------------------------------------------
// Requests this module hands its caller
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EzMotionRequest {
    pub request: u8,
    /// `$f12`: the point's speed divided by 1000.
    pub play_speed: f32,

    pub flags: u8,
}

pub fn idle_request_id(category: u8, real_index: u8) -> u8 {
    if category == 3 {
        return 31;
    }
    if category != 1 {
        return 0;
    }
    let mut answer = real_index / 30 == 5;
    if real_index % 30 == 11 {
        answer = !answer;
    }
    if answer { 11 } else { 0 }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Teleport {
    pub position: [f32; 3],
    /// `(0, yaw, 0)`.
    pub posture: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TickOutcome {
    pub state: u16,

    pub world_position: Option<[f32; 3]>,

    pub direct_differ: Option<[f32; 3]>,

    pub posture: Option<[f32; 3]>,
    pub motion: Option<EzMotionRequest>,

    pub motion_data_arrival: bool,
    /// The distance left after the call.
    pub remaining: f32,
    pub diagnostics: Diagnostics,
}

impl TickOutcome {
    fn idle(state: u16) -> Self {
        Self {
            state,
            world_position: None,
            direct_differ: None,
            posture: None,
            motion: None,
            motion_data_arrival: false,
            remaining: 0.0,
            diagnostics: Diagnostics::default(),
        }
    }
}

/// Everything one `Run` reads out of the world.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TickInput {
    pub sync_count: f32,

    pub position: [f32; 3],

    pub posture_yaw: f32,

    pub root_delta: [f32; 3],

    pub collision_attribute: u32,

    pub idle_request: Option<u8>,

    pub motion_switch_present: bool,
}

pub fn published_root_delta(
    counter_rotated_proxy: [f32; 3],
    blend_root_delta: [f32; 3],
) -> [f32; 3] {
    std::array::from_fn(|lane| ee::add(counter_rotated_proxy[lane], blend_root_delta[lane]))
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CharacterMove {
    /// The movement state.
    state: u16,

    points: Vec<MovePoint>,
    /// The path flags.
    flags: u16,
    /// The current point; -1 means the path is finished.
    index: i16,

    last: i16,
    /// The point buffer's capacity.
    capacity: u16,
    /// The path's total length.
    total: f32,
    /// The distance left.
    remaining: f32,
    /// The transition frames.
    transition_frames: f32,
    /// The facing rate.
    facing: Option<AutoRate>,

    last_root_speed: f32,
    /// The position rate.
    position_rate: Option<VectorRate>,
    /// The state-2 stall timer.
    stall: f32,

    vibration: Option<VibrationParams>,

    throw: Option<ThrowParams>,

    straight: Option<StraightParams>,
    /// The previous solver output, subtracted before publishing.
    special_pending: [f32; 4],

    straight_current: [f32; 4],
    /// The vector's output quad; separate from the movement pending quad.
    straight_output: [f32; 4],

    catch_camera: Option<CatchCameraParams>,

    catch_current: [f32; 4],
    catch_saved: [f32; 4],
    catch_last: [f32; 4],
    /// The embedded capture and connection parameters.
    connection: connect::MovementConnect,
    /// Whether [`MovementDiagnostic::TrigonometrySubstituted`] has been
    /// reported for this object yet.
    reported_trig: bool,
}

impl CharacterMove {
    pub fn new() -> Self {
        Self {
            index: -1,
            last: -1,
            ..Self::default()
        }
    }

    pub fn clear(&mut self) {
        self.state = 0;
        self.points.clear();
        self.index = -1;
        self.last = -1;
        self.capacity = 0;
        self.total = 0.0;
        self.remaining = 0.0;
        self.stall = 0.0;
        self.flags = 0;
        self.facing = None;
        self.position_rate = None;
        self.vibration = None;
        self.throw = None;
        self.straight = None;
        self.catch_camera = None;
    }

    pub fn state(&self) -> u16 {
        self.state
    }

    pub fn connection(&self) -> &connect::MovementConnect {
        &self.connection
    }

    pub(crate) fn connection_mut(&mut self) -> &mut connect::MovementConnect {
        &mut self.connection
    }

    pub fn running(&self) -> bool {
        self.state != 0
    }

    pub fn flags(&self) -> u16 {
        self.flags
    }

    pub fn index(&self) -> i16 {
        self.index
    }

    pub fn last(&self) -> i16 {
        self.last
    }

    pub fn total_distance(&self) -> f32 {
        self.total
    }

    pub fn remaining(&self) -> f32 {
        self.remaining
    }

    pub fn transition_frames(&self) -> f32 {
        self.transition_frames
    }

    pub fn last_root_speed(&self) -> f32 {
        self.last_root_speed
    }

    pub fn points(&self) -> &[MovePoint] {
        &self.points
    }

    pub fn facing(&self) -> Option<AutoRate> {
        self.facing
    }

    pub fn position_rate(&self) -> Option<VectorRate> {
        self.position_rate
    }

    pub fn alloc_buffer(&mut self, count: usize, flags: u8) -> io::Result<()> {
        if count == 0 || count > MAX_POINTS {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "movement point count outside the command's own range",
            ));
        }
        self.clear();
        self.points
            .try_reserve_exact(count)
            .map_err(io::Error::other)?;
        self.points.resize(count, MovePoint::default());
        self.capacity = count as u16;
        self.flags = u16::from(flags) | move_flags::ALLOCATED;
        Ok(())
    }

    pub fn set_point_data(
        &mut self,
        index: usize,
        position: Option<[f32; 3]>,
        radius: u8,
        motion: u8,
        speed: f32,
        point_type: u8,
    ) -> io::Result<()> {
        let record = self.points.get_mut(index).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "movement point index outside the allocated buffer",
            )
        })?;
        if let Some(position) = position {
            if !position.iter().all(|lane| lane.is_finite()) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "nonfinite movement point",
                ));
            }
            record.x = position[0] as i16;
            record.y = position[1] as i16;
            record.z = position[2] as i16;
        }
        // Negative inputs preserve the previous speed. Round the product
        // before converting it to the stored integer.
        if speed >= 0.0 {
            record.speed = crate::camera_runtime::r5900::mul(speed, SPEED_SCALE) as u32 as u16;
        }
        record.radius = radius;
        record.motion = motion & 0x3F;
        record.point_type = point_type & 3;
        if index as i16 > self.last {
            self.last = index as i16;
        }
        if position.is_some() {
            self.calc_total_distance();
        }
        Ok(())
    }

    pub fn calc_total_distance(&mut self) {
        let drop_y = self.flags & move_flags::DROP_Y != 0;
        let mut total = 0.0f32;
        let mut previous: Option<MovePoint> = None;
        for (index, record) in self.points.iter_mut().enumerate() {
            let point = *record;
            let leg = match previous {
                Some(previous) if index != 0 => leg_length(previous, point, drop_y),
                _ => 0,
            };
            record.leg = leg;
            total += f32::from(leg);
            previous = Some(point);
        }
        self.total = total;
    }

    pub fn progress_percentage(&self) -> f32 {
        if self.index < 0 {
            return 100.0;
        }
        if self.index == 0 {
            return 0.0;
        }
        if self.total == 0.0 {
            return 0.0;
        }
        let mut walked = 0.0f32;
        for point in self.points.iter().take(self.index as usize + 1) {
            walked += f32::from(point.leg);
        }
        let percentage = (100.0 * (walked - self.remaining)) / self.total;
        percentage.clamp(0.0, 100.0)
    }

    pub fn move_rotate(&self, from: [f32; 3], index: i16) -> f32 {
        if self.index < 0 {
            return 0.0;
        }
        let index = if index < 0 { self.index } else { index };
        let Some(point) = usize::try_from(index).ok().and_then(|i| self.points.get(i)) else {
            return 0.0;
        };
        lift_yaw(look_at(from, point.position()).1)
    }

    pub fn calc_rotate(&mut self, input: &TickInput) {
        self.calc_rotate_from(input, input.posture_yaw);
    }

    pub fn calc_rotate_from(&mut self, input: &TickInput, current: f32) {
        if self.flags & move_flags::NO_FACING != 0 {
            self.facing = None;
            return;
        }
        let mut target = self.move_rotate(input.position, -1);
        if ee::sub(target, current).abs() > std::f32::consts::PI {
            target = if current <= std::f32::consts::PI {
                ee::sub(target, std::f32::consts::TAU)
            } else {
                ee::add(target, std::f32::consts::TAU)
            };
        }
        let arc = signed_arc(target, current).abs();
        let root_speed = length3(input.root_delta);
        let mut from = current;

        let duration = if root_speed < ee::mul(TURN_STILL_SPEED, input.sync_count)
            || !is_less(arc, std::f32::consts::FRAC_PI_2)
        {
            TURN_LONG_FRAMES
        } else {
            let scaled = ee::add(
                TURN_BASE_FRAMES,
                ee::div(ee::mul(TURN_SPAN_FRAMES, arc), std::f32::consts::PI),
            );
            if root_speed <= ee::mul(TURN_SCALE_SPEED, input.sync_count) {
                scaled
            } else {
                let scaled = ee::mul(scaled, ee::div(input.sync_count, root_speed));
                if scaled < 1.0 {
                    from = target;
                    1.0
                } else {
                    scaled
                }
            }
        };
        self.facing = Some(AutoRate::set_param(0x100, duration, from, target));
        self.last_root_speed = root_speed;
    }

    pub fn move_position(&mut self, from: [f32; 3], to: [f32; 3], frames: f32, speed: f32) -> i32 {
        if self.state != 0 {
            return -1;
        }
        self.position_rate = Some(VectorRate::set_param(frames, from, to, speed));
        self.stall = 0.0;
        self.state = 2;
        0
    }

    pub fn move_start(
        &mut self,
        flags: u32,
        start_percent: f32,
        input: &TickInput,
    ) -> MoveStartOutcome {
        self.move_start_with_running_word(flags, start_percent, input, 0)
    }

    pub fn move_start_with_running_word(
        &mut self,
        flags: u32,
        start_percent: f32,
        input: &TickInput,
        running_motion_word: u32,
    ) -> MoveStartOutcome {
        let mut diagnostics = Diagnostics::default();

        if self.last < 0 {
            diagnostics.push(MovementDiagnostic::MoveStartWithoutPoints);
            return MoveStartOutcome {
                result: -1,
                motion: None,
                teleport: None,
                stop_running_animation: false,
                diagnostics,
            };
        }
        self.facing = None;
        let mut teleport = None;
        // s3 is the source record and can differ from the destination index.
        let mut source_index = 0usize;
        let seeking = !is_less(start_percent, 1.0);
        if !seeking {
            self.index = 0;
            self.remaining = 0.0;
            if flags & 0x100 != 0 {
                let start = self.points.first().copied().unwrap_or_default();
                self.index = 1;
                if self.points.len() < 2 {
                    diagnostics.push(MovementDiagnostic::MoveStartTeleportOutOfRange);
                }
                teleport = Some(Teleport {
                    position: start.position(),
                    posture: [0.0, self.move_rotate(start.position(), 1), 0.0],
                });
            }
        } else {
            // Accumulate integer leg lengths in table order.
            // The terminal record is handled by the separate endpoint arm.
            let mut cumulative = 0.0f32;
            let mut previous_percent = 0.0f32;
            let mut selected = None;
            // The move start: add.s of the leg's cvt.s.w, mul.s
            // by 100, div.s by the total (+Fmax when it is 0), `c.lt.s`, and
            // the fraction as two sub.s and a div.s.
            use crate::fall_control::ee;
            for i in 0..self.last as usize {
                cumulative = ee::add(cumulative, self.points[i].leg as f32);
                let percent = ee::div(ee::mul(100.0, cumulative), self.total);
                if ee::lt(percent, start_percent)
                    || (flags & 255 != 0 && self.points[i].point_type as u32 == flags & 255)
                {
                    previous_percent = percent;
                    continue;
                }
                let fraction = ee::div(
                    ee::sub(start_percent, previous_percent),
                    ee::sub(percent, previous_percent),
                );
                self.index = i as i16;
                if (flags & 0x200 != 0 || is_less(fraction, 0.25)) && flags & 255 == 0 {
                    source_index = i.saturating_sub(1);
                } else {
                    source_index = i;
                    self.index += 1;
                }
                if flags & 0x100 != 0 {
                    let position = self.points[source_index].position();
                    teleport = Some(Teleport {
                        position,
                        posture: [0.0, self.move_rotate(position, self.index), 0.0],
                    });
                }
                // The distance left is the next record's leg, not an
                // interpolated position or distance at the requested fraction.
                self.remaining = self
                    .points
                    .get(source_index + 1)
                    .map_or(0.0, |p| p.leg as f32);
                selected = Some(i);
                break;
            }
            if selected.is_none() {
                // Exhausted paths snap to their final point,
                // request idle, set index=-1, and leave movement state alone.
                let last = self.last as usize;
                self.index = self.last;
                let end = self.points[last];
                let previous = self.points[last.saturating_sub(1)].position();
                let yaw = self.move_rotate(previous, self.last);
                let motion = if input.motion_switch_present && end.motion != 0 {
                    input.idle_request.map(|request| EzMotionRequest {
                        request,
                        play_speed: 1.0,
                        flags: 1,
                    })
                } else {
                    None
                };
                self.index = -1;
                return MoveStartOutcome {
                    result: 0,
                    motion,
                    teleport: Some(Teleport {
                        position: end.position(),
                        posture: [0.0, yaw, 0.0],
                    }),
                    stop_running_animation: false,
                    diagnostics,
                };
            }
        }

        let point_requests_motion = self
            .points
            .get(source_index)
            .is_some_and(|point| point.motion != 0);
        let stop_running_animation =
            point_requests_motion && running_motion_word & 0x00ff_ffff != 0;
        let mut motion = self.start_motion(input, stop_running_animation, source_index);
        if seeking {
            if let Some(motion) = motion.as_mut() {
                motion.flags |= 1;
            }
        }
        let mut rotate_input = *input;
        if let Some(snap) = teleport {
            rotate_input.position = snap.position;
            rotate_input.posture_yaw = snap.posture[1];
        }
        self.calc_rotate(&rotate_input);
        self.state = 1;
        MoveStartOutcome {
            result: 0,
            motion,
            teleport,
            stop_running_animation,
            diagnostics,
        }
    }

    fn start_motion(
        &self,
        input: &TickInput,
        stop_running_animation: bool,
        source_index: usize,
    ) -> Option<EzMotionRequest> {
        if !input.motion_switch_present {
            return None;
        }
        let point = self.points.get(source_index).copied()?;
        if point.motion == 0 {
            return None;
        }
        Some(EzMotionRequest {
            request: point.motion,
            play_speed: f32::from(point.speed) / SPEED_SCALE,
            flags: if stop_running_animation { 6 } else { 7 },
        })
    }

    pub fn move_pause(&mut self, mode: i32, input: &TickInput) -> MovePauseOutcome {
        let mut diagnostics = Diagnostics::default();

        if self.state == 1 && (self.points.is_empty() || self.index < 0) {
            return MovePauseOutcome::refused(diagnostics);
        }
        if self.state == 0 {
            return MovePauseOutcome::refused(diagnostics);
        }
        match mode {
            0 => {
                if self.state == 1 {
                    self.calc_rotate(input);
                }
                self.flags &= !move_flags::PAUSED;
                MovePauseOutcome {
                    result: i32::from(self.flags & move_flags::PAUSED != 0),
                    motion: None,
                    motion_data_arrival: false,
                    diagnostics,
                }
            }
            1 => {
                let motion = if self.state == 1 {
                    self.pause_idle_motion(input, &mut diagnostics)
                } else {
                    None
                };
                self.flags |= move_flags::PAUSED;
                MovePauseOutcome {
                    result: 1,
                    motion,
                    motion_data_arrival: false,
                    diagnostics,
                }
            }
            2 => {
                let motion = if self.state == 1 {
                    self.pause_idle_motion(input, &mut diagnostics)
                } else {
                    None
                };
                self.facing = None;
                self.index = -1;
                self.state = 0;
                self.flags &= !move_flags::PAUSED;
                // Pausing the move deletes only these three special
                // controllers. Position rate, catch camera, pending output,
                // and the embedded connection survive a Stop.
                self.vibration = None;
                self.throw = None;
                self.straight = None;
                MovePauseOutcome {
                    result: -1,
                    motion_data_arrival: motion.is_some(),
                    motion,
                    diagnostics,
                }
            }
            _ => MovePauseOutcome {
                result: i32::from(self.flags & move_flags::PAUSED != 0),
                motion: None,
                motion_data_arrival: false,
                diagnostics,
            },
        }
    }

    fn pause_idle_motion(
        &self,
        input: &TickInput,
        diagnostics: &mut Diagnostics,
    ) -> Option<EzMotionRequest> {
        let point = usize::try_from(self.index)
            .ok()
            .and_then(|index| self.points.get(index))
            .copied()?;
        if point.motion == 0 || !input.motion_switch_present {
            return None;
        }
        let Some(request) = input.idle_request else {
            diagnostics.push(MovementDiagnostic::IdleRequestUnavailable);
            return None;
        };
        Some(EzMotionRequest {
            request,
            play_speed: 1.0,
            flags: 4,
        })
    }

    pub fn run(&mut self, input: &TickInput) -> TickOutcome {
        self.run_with_special(input, None, None, None)
    }

    pub fn run_with_ground(
        &mut self,
        input: &TickInput,
        ground_height: Option<&mut dyn FnMut([f32; 3]) -> Option<f32>>,
    ) -> TickOutcome {
        self.run_with_special(input, ground_height, None, None)
    }

    pub fn run_with_special(
        &mut self,
        input: &TickInput,
        ground_height: Option<&mut dyn FnMut([f32; 3]) -> Option<f32>>,
        vibration_seed: Option<&mut u32>,
        camera: Option<&crate::camera_runtime::CameraFrame>,
    ) -> TickOutcome {
        self.run_with_special_root(input, input.position, ground_height, vibration_seed, camera)
    }

    pub fn run_with_special_root(
        &mut self,
        input: &TickInput,
        root_local: [f32; 3],
        ground_height: Option<&mut dyn FnMut([f32; 3]) -> Option<f32>>,
        vibration_seed: Option<&mut u32>,
        camera: Option<&crate::camera_runtime::CameraFrame>,
    ) -> TickOutcome {
        match self.run_with_special_root_impl::<std::convert::Infallible>(
            input,
            root_local,
            ground_height,
            vibration_seed,
            camera,
            None,
        ) {
            Ok(outcome) => outcome,
            Err(never) => match never {},
        }
    }

    /// The common tail after general movement/Connect and BEFORE camera
    /// catch. The supplied Fall transaction also runs for ordinary state0.
    pub fn run_with_special_root_native(
        &mut self,
        input: &TickInput,
        root_local: [f32; 3],
        ground_height: Option<&mut dyn FnMut([f32; 3]) -> Option<f32>>,
        vibration_seed: Option<&mut u32>,
        camera: Option<&crate::camera_runtime::CameraFrame>,
        fall: Option<&mut dyn FnMut(&mut TickOutcome) -> io::Result<()>>,
    ) -> io::Result<TickOutcome> {
        self.run_with_special_root_impl(
            input,
            root_local,
            ground_height,
            vibration_seed,
            camera,
            fall,
        )
    }

    fn run_with_special_root_impl<E>(
        &mut self,
        input: &TickInput,
        root_local: [f32; 3],
        ground_height: Option<&mut dyn FnMut([f32; 3]) -> Option<f32>>,
        vibration_seed: Option<&mut u32>,
        camera: Option<&crate::camera_runtime::CameraFrame>,
        fall: Option<&mut dyn FnMut(&mut TickOutcome) -> Result<(), E>>,
    ) -> Result<TickOutcome, E> {
        if self.flags & move_flags::PAUSED != 0 {
            return Ok(TickOutcome::idle(self.state));
        }
        if self
            .catch_camera
            .is_some_and(|params| params.field_40 != 0.0)
            && camera.is_none()
        {
            let mut outcome = TickOutcome::idle(self.state);
            outcome
                .diagnostics
                .push(MovementDiagnostic::CatchCameraUnavailable);
            return Ok(outcome);
        }
        let mut outcome = match self.state {
            0 => TickOutcome::idle(0),
            1 => self.point_move(input),
            2 => self.position_move(input),
            move_state::STRAIGHT => self.straight_tick(input),
            move_state::VIBRATION => self.vibration_tick(input, root_local, vibration_seed),
            move_state::THROW | move_state::THROW_TO_POINT => {
                self.throw_tick(input, root_local, ground_height)
            }
            other => {
                let mut outcome = TickOutcome::idle(other);
                outcome
                    .diagnostics
                    .push(MovementDiagnostic::UnmodelledRunState(other));
                outcome
            }
        };

        if let Some(fall) = fall {
            fall(&mut outcome)?;
        } else {
            outcome
                .diagnostics
                .push(MovementDiagnostic::FallProcUnported);
        }
        if let Some(params) = self.catch_camera {
            let differ = if let Some(target) = outcome.world_position {
                std::array::from_fn(|lane| target[lane] - input.position[lane])
            } else {
                outcome.direct_differ.unwrap_or(input.root_delta)
            };
            let candidate = std::array::from_fn(|lane| root_local[lane] + differ[lane]);
            outcome.world_position = Some(if params.field_40 == 0.0 {
                self.catch_camera = None;
                candidate
            } else {
                self.catch_camera_tick(
                    candidate,
                    input.sync_count,
                    camera.expect("active camera catch checked above"),
                )
            });
            outcome.direct_differ = None;
        }
        outcome.state = self.state;
        outcome.remaining = self.remaining;
        Ok(outcome)
    }

    fn catch_camera_tick(
        &mut self,
        candidate: [f32; 3],
        sync_count: f32,
        camera: &crate::camera_runtime::CameraFrame,
    ) -> [f32; 3] {
        let Some(mut params) = self.catch_camera else {
            return candidate;
        };
        self.catch_current = [candidate[0], candidate[1], candidate[2], 1.0];
        if params.field_40 == 0.0 {
            self.catch_camera = None;
            return candidate;
        }
        if params.field_44 == 1 {
            self.catch_saved = self.catch_current;
            self.catch_last = self.catch_current;
            params.field_44 = 0;
        } else {
            // This computes (x*x + y*y) + z*z for each vector and
            // compares their squared-length difference, without sqrt.
            let square = |v: [f32; 3]| (v[0] * v[0] + v[1] * v[1]) + v[2] * v[2];
            let delta = (square(candidate)
                - square([self.catch_last[0], self.catch_last[1], self.catch_last[2]]))
            .abs();
            if delta < f32::from_bits(0x38d1_b717) {
                self.catch_current = self.catch_saved;
            } else {
                self.catch_saved = self.catch_current;
            }
        }

        let view = crate::dynamics::inverse_rotate(&camera.world);
        let eye = crate::dynamics::transform_point(
            &view,
            [
                self.catch_current[0],
                self.catch_current[1],
                self.catch_current[2],
            ],
        );
        let projected_x = eye[0] * (camera.scale_x / eye[2]);
        let projected_y = eye[1] * (camera.scale_x / eye[2]);
        params.field_38 += params.field_3c * sync_count;
        let mut depth = eye[2] + params.field_38;
        if depth < params.field_30 {
            depth = params.field_30;
        }
        if params.field_34 < depth {
            depth = params.field_34;
        }
        let eye = [
            projected_x * (depth / camera.scale_x),
            projected_y * (depth / camera.scale_x),
            depth,
        ];
        let world = crate::dynamics::transform_point(&camera.world, eye);
        self.catch_current = [world[0], world[1], world[2], 1.0];
        self.catch_last = self.catch_current;
        if params.field_40 > 0.0 {
            params.field_40 -= sync_count;
            if params.field_40 < 0.0 {
                params.field_40 = 0.0;
            }
        }
        self.catch_camera = Some(params);
        world
    }

    fn vibration_tick(
        &mut self,
        input: &TickInput,
        root_local: [f32; 3],
        mut vibration_seed: Option<&mut u32>,
    ) -> TickOutcome {
        let Some(mut params) = self.vibration else {
            let mut outcome = TickOutcome::idle(self.state);
            outcome
                .diagnostics
                .push(MovementDiagnostic::UnmodelledRunState(self.state));
            return outcome;
        };
        let mode = (params.attribute >> 8) & 3;
        let active = match params.count {
            VibrationCount::Frames(frames) => frames > 0.0,
            VibrationCount::Raw(count) => (count as i32) > 0,
            VibrationCount::One => true,
        };
        if !active {
            let world = std::array::from_fn(|lane| root_local[lane] - self.special_pending[lane]);
            self.special_pending = [0.0; 4];
            self.vibration = None;
            self.state = move_state::IDLE;
            return TickOutcome {
                state: self.state,
                world_position: Some(world),
                direct_differ: None,
                posture: None,
                motion: None,
                motion_data_arrival: false,
                remaining: self.remaining,
                diagnostics: Diagnostics::default(),
            };
        }
        let attr = params.attribute;
        let rate = if attr & (1 << 30) != 0 {
            0.0
        } else {
            input.sync_count
        };
        // The vibration vector: every step is a COP1 add.s/mul.s/sub.s, the
        // wrap is fmodf.
        use crate::fall_control::ee;
        let limit = if attr & 8 != 0 {
            std::f32::consts::PI
        } else {
            std::f32::consts::TAU
        };
        params.field_0c = ee::add(params.field_0c, ee::mul(params.field_10, rate));
        let old_amplitude = params.field_18;
        // `c.le.s phase, limit` true skips the wrap.
        if !ee::le(params.field_0c, limit) {
            params.field_0c = crate::world::fall_ground::fmodf(params.field_0c, limit);
            if attr & 16 != 0 {
                params.field_10 = ee::add(params.field_10, params.field_14);
            }
            if attr & 32 != 0 {
                params.field_18 = ee::add(params.field_18, params.field_1c);
            }
            if mode == 1 {
                if let VibrationCount::Raw(count) = &mut params.count {
                    *count = count.wrapping_sub(1);
                }
            }
        }
        if attr & 16 == 0 {
            params.field_10 = ee::add(params.field_10, ee::mul(params.field_14, rate));
        }
        if attr & 32 == 0 {
            params.field_18 = ee::add(params.field_18, ee::mul(params.field_1c, rate));
        }
        if mode == 0 {
            if let VibrationCount::Frames(frames) = &mut params.count {
                *frames = ee::sub(*frames, rate);
            }
        }
        if attr & 64 != 0
            && ((old_amplitude.to_bits() ^ params.field_18.to_bits()) & 0x8000_0000) != 0
        {
            params.count = match params.count {
                VibrationCount::Frames(_) => VibrationCount::Frames(0.0),
                VibrationCount::Raw(_) => VibrationCount::Raw(0),
                VibrationCount::One => VibrationCount::Raw(0),
            };
        }
        let active_after = match params.count {
            VibrationCount::Frames(frames) => frames.to_bits() & 0x7fff_ffff != 0,
            VibrationCount::Raw(count) => count & 0x7fff_ffff != 0,
            VibrationCount::One => true,
        };
        // The fast sine, or the fast cosine with bit 7 (the w and z lanes of
        // the fast sine/cosine).
        let mut wave = if !active_after {
            0.0
        } else if attr & 128 != 0 {
            crate::particles::math::fast_sincos(params.field_0c)[0]
        } else {
            crate::particles::math::fast_sincos(params.field_0c)[1]
        };
        if active_after && params.field_20 != 0.0 {
            let Some(seed) = vibration_seed.as_deref_mut() else {
                let mut outcome = TickOutcome::idle(self.state);
                outcome
                    .diagnostics
                    .push(MovementDiagnostic::VibrationRandomUnavailable);
                return outcome;
            };
            if vibration_noise_draw(seed) < params.field_24 {
                // mul.s, then add.s or sub.s.
                let kick = ee::mul(params.field_20, vibration_noise_draw(seed));
                if params.attribute & (1 << 31) != 0 {
                    wave = ee::sub(wave, kick);
                } else {
                    wave = ee::add(wave, kick);
                }
                params.attribute ^= 1 << 31;
            }
        }
        // mul.s by the amplitude read before the update.
        let value = ee::mul(wave, old_amplitude);
        let output = [
            if attr & 1 != 0 { value } else { 0.0 },
            if attr & 2 != 0 { value } else { 0.0 },
            if attr & 4 != 0 { value } else { 0.0 },
        ];
        let world = std::array::from_fn(|lane| {
            root_local[lane] + output[lane] - self.special_pending[lane]
        });
        self.special_pending[..3].copy_from_slice(&output);
        self.vibration = Some(params);
        TickOutcome {
            state: self.state,
            world_position: Some(world),
            direct_differ: None,
            posture: None,
            motion: None,
            motion_data_arrival: false,
            remaining: self.remaining,
            diagnostics: Diagnostics::default(),
        }
    }

    fn throw_tick(
        &mut self,
        input: &TickInput,
        root_local: [f32; 3],
        mut ground_height: Option<&mut dyn FnMut([f32; 3]) -> Option<f32>>,
    ) -> TickOutcome {
        let Some(mut params) = self.throw else {
            let mut outcome = TickOutcome::idle(self.state);
            outcome
                .diagnostics
                .push(MovementDiagnostic::UnmodelledRunState(self.state));
            return outcome;
        };
        let mut output = [0.0f32; 3];
        let mut running = false;
        if params.field_08 != params.field_0c {
            if params.field_0c != -1.0 && params.field_0c <= params.field_08 {
                params.field_08 = params.field_0c;
            }
            // The throw vector: every product is a plain mul.s and the height
            // is one sub.s. None overflows to Inf: the parameters' Fmax words
            // (`field_1c`/`field_20`) times the clock stay at Fmax.
            // The chain stays in register words (an Fmax rise minus a small
            // fall is still an exponent-255 word); only the stores are held
            // as host floats.
            use crate::fall_control::ee;
            let time = params.field_08;
            let along = ee::mul(params.field_20, time);
            // The fast sine/cosine, sine in w (x lane), cosine in z.
            let [cosine, sine] = crate::particles::math::fast_sincos(params.field_18);
            output[0] = ee_finite(ee::mul(along, sine));
            output[2] = ee_finite(ee::mul(along, cosine));
            let fall = ee::mul(0.5, ee::mul(time, ee::mul(params.field_10, time)));
            let rise = ee::mul(params.field_1c, time);
            output[1] = ee_finite(ee::neg(ee::sub(rise, fall)));
            if params.field_08 != params.field_0c {
                if params.attribute & (1 << 30) == 0 {
                    params.field_08 = crate::camera_runtime::r5900::add_register(
                        params.field_08,
                        crate::timing::seconds(input.sync_count),
                    );
                }
                running = true;
            }
        }
        let mut world = std::array::from_fn(|lane| {
            root_local[lane] + output[lane] - self.special_pending[lane]
        });
        if self.state == move_state::THROW {
            let descending = output[1] - self.special_pending[1] > 0.0;
            if descending {
                let Some(query) = ground_height.as_mut() else {
                    let mut outcome = TickOutcome::idle(self.state);
                    outcome
                        .diagnostics
                        .push(MovementDiagnostic::ThrowGroundUnavailable);
                    return outcome;
                };
                if let Some(height) = query(world) {
                    if height <= world[1] {
                        world[1] = height;

                        let mut vertical = params.field_1c - params.field_10 * params.field_08;
                        if vertical < 0.0 {
                            vertical = -vertical;
                        }
                        params.field_1c = vertical * params.field_24;
                        params.field_20 *= params.field_24;
                        params.field_08 = crate::timing::seconds(input.sync_count);
                        if params.field_1c < 50.0 {
                            self.state = move_state::IDLE;
                            self.throw = None;
                        } else {
                            self.throw = Some(params);
                        }
                        self.special_pending = [0.0; 4];
                        return TickOutcome {
                            state: self.state,
                            world_position: Some(world),
                            direct_differ: None,
                            posture: None,
                            motion: None,
                            motion_data_arrival: false,
                            remaining: self.remaining,
                            diagnostics: Diagnostics::default(),
                        };
                    }
                }
            }
            self.throw = Some(params);
        } else if !running {
            self.throw = None;
            self.state = move_state::IDLE;
            self.special_pending = [0.0; 4];
        } else {
            self.throw = Some(params);
        }
        if self.state != move_state::IDLE {
            self.special_pending[..3].copy_from_slice(&output);
        }
        TickOutcome {
            state: self.state,
            world_position: Some(world),
            direct_differ: None,
            posture: None,
            motion: None,
            motion_data_arrival: false,
            remaining: self.remaining,
            diagnostics: Diagnostics::default(),
        }
    }

    fn straight_tick(&mut self, input: &TickInput) -> TickOutcome {
        let Some(params) = self.straight else {
            let mut outcome = TickOutcome::idle(self.state);
            outcome
                .diagnostics
                .push(MovementDiagnostic::UnmodelledRunState(self.state));
            return outcome;
        };

        let steps = (input.sync_count as i32).max(1);
        let step = input.sync_count / steps as f32;
        let mut running = true;
        for _ in 0..steps {
            if params.duration > 0.0
                && !(length3([
                    self.straight_output[0],
                    self.straight_output[1],
                    self.straight_output[2],
                ]) < params.duration)
            {
                running = false;
                break;
            }
            for lane in 0..3 {
                self.straight_current[lane] = ee::add(
                    self.straight_current[lane],
                    ee::mul(params.second[lane], step),
                );
                if params.high[lane] < self.straight_current[lane] {
                    self.straight_current[lane] = params.high[lane];
                } else if self.straight_current[lane] < params.low[lane] {
                    self.straight_current[lane] = params.low[lane];
                }
                self.straight_output[lane] =
                    ee::add(self.straight_output[lane], self.straight_current[lane]);
            }
            self.straight_current[3] = ee::mul(params.second[3], step);
            self.straight_output[3] = self.straight_current[3];
        }
        let direct_differ = std::array::from_fn(|lane| {
            ee::sub(self.straight_output[lane], self.special_pending[lane])
        });
        self.special_pending = self.straight_output;
        if !running {
            self.straight = None;
            self.state = move_state::IDLE;
        }
        TickOutcome {
            state: self.state,
            world_position: None,
            direct_differ: Some(direct_differ),
            posture: None,
            motion: None,
            motion_data_arrival: false,
            remaining: self.remaining,
            diagnostics: Diagnostics::default(),
        }
    }

    fn point_move(&mut self, input: &TickInput) -> TickOutcome {
        let diagnostics = Diagnostics::default();

        let mflags: u8 = 6;
        let Some(index) = usize::try_from(self.index).ok() else {
            return TickOutcome::idle(self.state);
        };
        let Some(point) = self.points.get(index).copied() else {
            return TickOutcome::idle(self.state);
        };
        let radius = f32::from(point.radius);
        let live = input.position;
        let mut target = point.position();
        let mut current = live;
        if input.collision_attribute & 2 != 0 {
            target[1] = 0.0;
            current[1] = 0.0;
        }
        self.remaining = length3([
            ee::sub(target[0], current[0]),
            ee::sub(target[1], current[1]),
            ee::sub(target[2], current[2]),
        ]);

        let (motion, speed_units);
        if self.remaining <= radius {
            self.index += 1;
            if self.index > self.last {
                return self.finish(point, current, target, mflags, input, diagnostics);
            }
            let Some(next) = usize::try_from(self.index)
                .ok()
                .and_then(|index| self.points.get(index))
                .copied()
            else {
                return TickOutcome::idle(self.state);
            };
            motion = next.motion;
            speed_units = f32::from(next.speed);

            self.remaining = f32::from(next.leg);

            self.calc_rotate(input);
        } else {
            motion = point.motion;
            speed_units = f32::from(point.speed);
        }
        let speed = speed_units / SPEED_SCALE;

        let (pitch, raw_yaw) = look_at(current, target);
        let yaw = self.facing.map_or(raw_yaw, AutoRate::value);

        let (step, magnitude) = if self.flags & move_flags::POINT_SPEED != 0 {
            let forward = ee::mul(speed, input.sync_count);
            ([0.0, 0.0, forward], forward)
        } else {
            (input.root_delta, length3(input.root_delta))
        };

        let gain = ee::sub(magnitude, self.last_root_speed);

        let mut posture = [0.0f32; 3];
        let mut turn = false;
        if self.flags & move_flags::DRIVE_PITCH != 0 {
            posture[0] = pitch;
            turn = true;
        }
        if self.flags & move_flags::NO_FACING == 0 {
            posture[1] = yaw;
            turn = true;
        }

        let committed_yaw = if turn { posture[1] } else { input.posture_yaw };

        let rotated = rotate_point_step(step, pitch, yaw);

        let world = [
            ee::add(rotated[0], live[0]),
            ee::add(rotated[1], live[1]),
            ee::add(rotated[2], live[2]),
        ];

        if let Some(mut rate) = self.facing {
            let running = rate.run(input.sync_count);
            self.facing = Some(rate);
            if !running || !is_less(gain, ee::mul(REAIM_SPEED_GAIN, input.sync_count)) {
                // The step is published before the turn reads the character's
                // differ and latches its magnitude. A point speed can differ
                // from the incoming animation speed; reusing that old speed
                // restarts the turn every Run for fast paths. The turn only
                // uses the differ's length, which the rigid handler rotation
                // of the differ preserves.
                let published = TickInput {
                    root_delta: std::array::from_fn(|lane| ee::sub(world[lane], live[lane])),
                    ..*input
                };
                self.calc_rotate_from(&published, committed_yaw);
            }
        }

        let mut request = None;
        if motion != 0 {
            request = Some(EzMotionRequest {
                request: motion,
                play_speed: speed,

                flags: mflags | 0x40,
            });
        }

        let arrival = mflags & 2 == 0;
        TickOutcome {
            state: self.state,
            world_position: Some(world),
            direct_differ: None,
            posture: turn.then_some(posture),
            motion: request,
            motion_data_arrival: arrival,
            remaining: self.remaining,
            diagnostics,
        }
    }

    fn finish(
        &mut self,
        reached: MovePoint,
        current: [f32; 3],
        target: [f32; 3],
        mut mflags: u8,
        input: &TickInput,
        mut diagnostics: Diagnostics,
    ) -> TickOutcome {
        self.facing = None;
        self.index = -1;
        let mut motion = reached.motion;
        if motion != 0 {
            match input.idle_request {
                Some(idle) => motion = idle,
                None => {
                    diagnostics.push(MovementDiagnostic::IdleRequestUnavailable);
                    motion = 0;
                }
            }
            mflags &= !2;
        }
        self.state = 0;
        let mut speed = if self.flags & move_flags::POINT_SPEED != 0 {
            f32::from(reached.speed) / SPEED_SCALE
        } else {
            length3(input.root_delta)
        };
        if speed < TRANSITION_MIN_SPEED {
            speed = TRANSITION_MIN_SPEED;
        }
        let frames = self.remaining / speed;
        self.transition_frames = frames;

        if self.move_position(current, target, frames, 1.0) >= 0
            && let Some(rate) = self.position_rate.as_mut()
        {
            rate.set_time(1.0);
        }
        let request = (motion != 0).then_some(EzMotionRequest {
            request: motion,

            play_speed: 1.0,
            flags: mflags | 0x40,
        });
        TickOutcome {
            state: self.state,
            world_position: None,
            direct_differ: None,
            posture: None,
            motion: request,

            motion_data_arrival: mflags & 2 == 0 && input.motion_switch_present,
            remaining: self.remaining,
            diagnostics,
        }
    }

    fn position_move(&mut self, input: &TickInput) -> TickOutcome {
        let diagnostics = Diagnostics::default();
        let Some(mut rate) = self.position_rate else {
            self.state = 0;
            return TickOutcome::idle(0);
        };
        let current = input.position;
        let running = rate.run(input.sync_count);
        let mut value = rate.value();
        self.position_rate = Some(rate);
        if input.collision_attribute & 2 != 0 {
            value[1] = current[1];
        }
        if running {
            return TickOutcome {
                state: self.state,
                world_position: Some(value),
                direct_differ: None,
                posture: None,
                motion: None,
                motion_data_arrival: false,
                remaining: self.remaining,
                diagnostics,
            };
        }
        let residual = length3([
            ee::sub(value[0], current[0]),
            ee::sub(value[1], current[1]),
            ee::sub(value[2], current[2]),
        ]);
        if residual < TRANSITION_RESIDUAL || !is_less(self.stall, TRANSITION_STALL_LIMIT) {
            self.position_rate = None;
            self.state = 0;
        } else {
            self.stall = ee::add(self.stall, input.sync_count);
        }
        TickOutcome {
            state: self.state,
            world_position: Some(value),
            direct_differ: None,
            posture: None,
            motion: None,
            motion_data_arrival: false,
            remaining: self.remaining,
            diagnostics,
        }
    }
}

/// What [`CharacterMove::move_start`] decided.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MoveStartOutcome {
    /// `0` or `-1`, as the engine returns.
    pub result: i32,
    pub motion: Option<EzMotionRequest>,
    pub teleport: Option<Teleport>,

    pub stop_running_animation: bool,
    pub diagnostics: Diagnostics,
}

/// What [`CharacterMove::move_pause`] decided.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MovePauseOutcome {
    pub result: i32,
    pub motion: Option<EzMotionRequest>,
    pub motion_data_arrival: bool,
    pub diagnostics: Diagnostics,
}

impl MovePauseOutcome {
    fn refused(diagnostics: Diagnostics) -> Self {
        Self {
            result: -1,
            motion: None,
            motion_data_arrival: false,
            diagnostics,
        }
    }
}

// ---------------------------------------------------------------------------
// Character-to-character collision
// ---------------------------------------------------------------------------

pub const CHARACTER_PUSH_MARGIN: f32 = 0.2;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WalkVolume {
    pub centre_x: f32,
    pub height: f32,
    pub centre_z: f32,
    pub radius: f32,
    pub half_x: f32,
    pub half_z: f32,

    pub box_shape: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CollisionCandidate {
    pub slot: usize,

    pub yaw: f32,

    pub centre: [f32; 3],
    pub volume: WalkVolume,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct CharacterCollision<'a> {
    pub slot: usize,
    pub yaw: f32,
    pub volume: Option<WalkVolume>,
    pub candidates: &'a [CollisionCandidate],

    pub resolve: bool,
    /// The walker owns this Run's collision check row: its first setup
    /// enrolled its slot. An unenrolled walker skips every character check in
    /// the field character run.
    pub enrolled: bool,
}

/// The move collision position (`chr_collision::get_move_collision_position`).
#[must_use]
pub fn move_collision_position(world: [f32; 3], volume: WalkVolume, yaw: f32) -> [f32; 3] {
    chr_collision::get_move_collision_position(world, volume, yaw)
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CollisionOutcome {
    /// The differ after the call: unchanged, pushed out, or with its X and Z
    /// lanes zeroed by the hard stop.
    pub differ: [f32; 3],
    /// The engine's own `int` return: 1 when the walker was stopped, 0 when it
    /// was pushed clear or nothing was in the way.
    pub blocked: bool,

    pub hit: Option<usize>,
    pub diagnostics: Diagnostics,
}

/// The character collision check: the walker's centre `position + differ`
/// (`add.s`) against each enrolled row in row order. A row counts when the
/// `mula.s`/`madd.s` square is `c.lt.s` the squared radius sum,
/// `target.y - height` is `c.lt.s` the row's y and the target is not
/// `c.le.s` the row's y minus its height. Two circles push out to
/// r1 + r2 + 0.2 along the centre line (`sqrt.s`, a zero root taken as 1,
/// `div.s`); a box goes through the box check. The first hit is recorded.
/// Unresolved, a hit zeroes differ x/z and returns 1; resolved, the pushed
/// differ is re-checked unresolved.
pub fn collision_check_of_chara(
    collision: &CharacterCollision<'_>,
    position: [f32; 3],
    differ: [f32; 3],
    resolve: bool,
) -> CollisionOutcome {
    use crate::fall_control::ee;
    let mut diagnostics = Diagnostics::default();
    let mut outcome = CollisionOutcome {
        differ,
        blocked: false,
        hit: None,
        diagnostics,
    };

    // No collision class or no walk returns 0.
    let Some(walk) = collision.volume else {
        diagnostics.push(MovementDiagnostic::CharacterCollisionUnported);
        outcome.diagnostics = diagnostics;
        return outcome;
    };
    let stop = |mut outcome: CollisionOutcome, diagnostics: Diagnostics| {
        outcome.differ[0] = 0.0;
        outcome.differ[2] = 0.0;
        outcome.blocked = true;
        outcome.diagnostics = diagnostics;
        outcome
    };
    let target: [f32; 3] = std::array::from_fn(|lane| ee::add(position[lane], differ[lane]));
    for row in collision.candidates {
        if row.slot == collision.slot {
            continue;
        }
        let dz = ee::sub(target[2], row.centre[2]);
        let dx = ee::sub(target[0], row.centre[0]);
        let square = ee::add(ee::mul(dx, dx), ee::mul(dz, dz));
        let sum = ee::add(walk.radius, row.volume.radius);
        if !ee::lt(square, ee::mul(sum, sum)) {
            continue;
        }
        if !ee::lt(ee::sub(target[1], walk.height), row.centre[1]) {
            continue;
        }
        if ee::le(target[1], ee::sub(row.centre[1], row.volume.height)) {
            continue;
        }
        let mut pushed = outcome.differ;
        if walk.box_shape || row.volume.box_shape {
            if !chr_collision::collision_check_of_chara2(
                walk,
                collision.yaw,
                position,
                &mut pushed,
                row,
                resolve,
            ) {
                continue;
            }
        }
        if outcome.hit.is_none() {
            outcome.hit = Some(row.slot);
        }
        if !resolve {
            return stop(outcome, diagnostics);
        }
        if !walk.box_shape && !row.volume.box_shape {
            // Two circles: push out along the centre line.
            let mut distance = ee::sqrt(square);
            if ee::eq(0.0, distance) {
                distance = 1.0;
            }
            let unit_x = ee::div(dx, distance);
            let unit_z = ee::div(dz, distance);
            let reach = ee::add(sum, CHARACTER_PUSH_MARGIN);
            pushed[0] = ee::sub(ee::add(row.centre[0], ee::mul(reach, unit_x)), position[0]);
            pushed[2] = ee::sub(ee::add(row.centre[2], ee::mul(reach, unit_z)), position[2]);
        }
        outcome.differ = pushed;

        let retry = collision_check_of_chara(collision, position, pushed, false);
        diagnostics.extend(retry.diagnostics);
        if retry.blocked {
            return stop(outcome, diagnostics);
        }

        outcome.diagnostics = diagnostics;
        return outcome;
    }
    outcome.diagnostics = diagnostics;
    outcome
}

// ---------------------------------------------------------------------------
// The floor follow
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GroundHit {
    pub height: f32,
    pub accepted: bool,
    pub payload: u32,
    pub group: u8,

    pub land_event: u32,

    pub camera_payload: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CrossSegment {
    pub a: [f32; 3],
    pub b: [f32; 3],

    pub cross: [f32; 3],
}

/// The two landscape primitives the follow needs.
///
/// The engine crate owns no assets, so a session implements this over
/// `lycoris_assets::landscape::{query_background, search_cross_line}` with the
/// map's own RLF2 and its live group states.
pub trait GroundQuery {
    fn height(&mut self, point: [f32; 3]) -> io::Result<GroundHit>;

    fn cross_line(
        &mut self,
        group: u8,
        from: [f32; 3],
        to: [f32; 3],
    ) -> io::Result<Option<CrossSegment>>;

    fn has_landscape(&self) -> bool {
        true
    }

    /// A known absent/disabled cross query clears the shared query
    /// payload. Providers without a shared query payload keep it as it is.
    fn absent_cross(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn take_height(payload: u32, high: u32) -> bool {
    let first = payload & 0xFF;
    if first & 0x80 == 0 {
        return true;
    }
    if high & 1 != 0 {
        return true;
    }
    if high & 2 == 0 {
        return false;
    }
    first & 0x40 == 0
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CrossVector {
    pub out: [f32; 3],
    /// The engine's own `int` return: 1 accepted, 0 blocked.
    pub hit: bool,

    pub land_event: u32,

    pub normal_payload: u32,

    pub camera_payload: u32,
    pub diagnostics: Diagnostics,
}

pub fn cross_vector<Q: GroundQuery + ?Sized>(
    query: &mut Q,
    from: [f32; 3],
    to: [f32; 3],
    flags: u32,
) -> io::Result<CrossVector> {
    let diagnostics = Diagnostics::default();
    if !query.has_landscape() {
        query.absent_cross()?;
        return Ok(CrossVector {
            out: to,
            hit: true,
            land_event: 0,
            normal_payload: 0,
            camera_payload: 0,
            diagnostics,
        });
    }
    let high = flags >> 8;
    let destination = query.height(to)?;
    if destination.accepted && take_height(destination.payload, high) {
        return Ok(CrossVector {
            out: [to[0], destination.height, to[2]],
            hit: true,
            land_event: destination.land_event,
            normal_payload: destination.payload,
            camera_payload: destination.camera_payload,
            diagnostics,
        });
    }
    let first = (flags & 0xFF) as u8;
    let mut segment = query.cross_line(first, from, to)?;
    if segment.is_none() && first != destination.group {
        segment = query.cross_line(destination.group, from, to)?;
    }
    let blocked = |query: &mut Q, diagnostics: Diagnostics| -> io::Result<CrossVector> {
        let floor = query.height(from)?;
        Ok(CrossVector {
            out: [from[0], floor.height, from[2]],
            hit: false,
            land_event: floor.land_event,
            normal_payload: floor.payload,
            camera_payload: floor.camera_payload,
            diagnostics,
        })
    };
    let Some(segment) = segment.filter(|_| high & 4 != 0) else {
        return blocked(query, diagnostics);
    };
    // The background cross vector, the same EE-word slide the Fall ground
    // runs: atan2f/fmodf, the VU0 length with the cross point's Y and the
    // precise cosine/sine.
    let quad = |point: [f32; 3]| {
        crate::fall_control::NativeQuad::from_f32([point[0], point[1], point[2], 1.0])
    };
    let Some(slid) = crate::world::fall_ground::edge_slide(quad(from), quad(to), &segment)? else {
        return blocked(query, diagnostics);
    };
    let slid = slid.xyz();
    let height = query.height(slid)?;
    if !height.accepted || !take_height(height.payload, high) {
        return blocked(query, diagnostics);
    }
    Ok(CrossVector {
        out: [slid[0], height.height, slid[2]],
        hit: true,
        land_event: height.land_event,
        normal_payload: height.payload,
        camera_payload: height.camera_payload,
        diagnostics,
    })
}

pub const LAND_EVENT_SCRIPT_MODE: u8 = 3;

pub const LAND_EVENT_ATTRIBUTE: u32 = 0x8;

pub const LAND_EVENT_SCRIPTS: usize = 3;

#[must_use]
pub fn land_attribute_byte(
    index: u8,
    land_normal: u32,
    land_event: u32,
    land_camera: u32,
) -> Option<u32> {
    match index {
        0..=2 => Some((land_normal >> (8 * u32::from(index))) & 0xff),
        3..=5 => Some((land_event >> (8 * u32::from(index - 3))) & 0xff),
        6 => Some(land_camera & 0xff),
        // Selectors 7..15 never write the compared value, so script
        // condition 0x11 reads an uninitialised slot.
        _ => None,
    }
}

#[must_use]
pub fn check_land_event(attribute: u32, land_event: u32) -> [Option<u32>; LAND_EVENT_SCRIPTS] {
    if land_event == 0 || attribute & LAND_EVENT_ATTRIBUTE == 0 {
        return [None; LAND_EVENT_SCRIPTS];
    }
    std::array::from_fn(|lane| {
        let script = (land_event >> (8 * lane)) & 0xff;
        (script != 0).then_some(script)
    })
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FloorFollow {
    pub attribute: u32,

    pub landscape_follow: bool,

    pub touched: bool,

    pub group: u8,

    pub climb_limit: f32,

    pub unlimited_once: bool,
    /// The last cast's `out.y`.
    pub last_height: f32,

    pub land_normal: u32,
    pub land_event: u32,

    pub land_camera: u32,
    /// Published only by a completed collision Run.
    pub previous_velocity: [f32; 4],
    pub previous_posture: [f32; 4],
    /// The battle floor's full terrain snapshots and contact/correction flags.
    pub battle: battle_floor::BattleFloorState,
}

impl Default for FloorFollow {
    fn default() -> Self {
        Self {
            attribute: 0,
            landscape_follow: false,
            touched: false,
            group: 0,
            climb_limit: CLIMB_LIMIT_DEFAULT,
            unlimited_once: false,
            last_height: FOLLOW_OFF_HEIGHT,
            land_normal: 0,
            land_event: 0,
            land_camera: 0,
            previous_velocity: [0.0, 0.0, 0.0, 1.0],
            previous_posture: [0.0, 0.0, 0.0, 1.0],
            battle: battle_floor::BattleFloorState::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FloorInput {
    pub sync_count: f32,

    pub world_position: [f32; 3],

    pub differ: [f32; 3],

    pub yaw: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FloorOutcome {
    pub character_contacts: [Option<usize>; 2],
    /// The corrected position differ.
    pub differ: [f32; 3],

    pub world_position: [f32; 3],

    pub hit: bool,

    pub land_event: u32,

    pub land_camera: u32,
    pub diagnostics: Diagnostics,
}

pub fn character_run_field<Q: GroundQuery + ?Sized>(
    follow: &mut FloorFollow,
    input: &FloorInput,
    collision: &CharacterCollision<'_>,
    query: &mut Q,
) -> io::Result<FloorOutcome> {
    use crate::fall_control::ee;
    let mut diagnostics = Diagnostics::default();
    let current = input.world_position;
    let mut differ = input.differ;

    // Without the walker's own row `clear` stays false, so neither the
    // moving check nor the settle after the cross query runs. The battle
    // character run sends flag 0xDC to the battle floor, so its skip never
    // applies here.
    let mut character_contacts = [None, None];
    let clear = collision.enrolled && {
        // The standing check turns the walk by the Euler yaw of the
        // quaternion the previous Run published, fmodf-wrapped, with a zero
        // differ.
        let yaw = chr_collision::wrap_angle(
            crate::particles::frame::quaternion_to_euler(follow.previous_posture)[1],
        );
        let standing_collision = CharacterCollision { yaw, ..*collision };
        let centre = collision
            .volume
            .map_or(current, |walk| move_collision_position(current, walk, yaw));
        let standing = collision_check_of_chara(&standing_collision, centre, [0.0; 3], false);
        character_contacts[0] = standing.hit;
        diagnostics.extend(standing.diagnostics);
        !standing.blocked
    };
    // The moving check and the settle use the live yaw, fmodf-wrapped (the
    // yaw stands for the Euler yaw of the handler's rotation).
    let yaw = chr_collision::wrap_angle(input.yaw);
    let moving_collision = CharacterCollision { yaw, ..*collision };
    let collision = &moving_collision;
    let centre = collision
        .volume
        .map_or(current, |walk| move_collision_position(current, walk, yaw));
    if clear {
        let moving = collision_check_of_chara(collision, centre, differ, collision.resolve);
        character_contacts[1] = moving.hit;
        diagnostics.extend(moving.diagnostics);
        differ = moving.differ;
    }
    if !follow.landscape_follow {
        follow.last_height = FOLLOW_OFF_HEIGHT;
        follow.land_normal = 0;
        follow.group = 0;
        follow.land_event = 0;
        follow.land_camera = 0;
        return Ok(FloorOutcome {
            character_contacts,
            differ,
            // add.s per lane.
            world_position: std::array::from_fn(|lane| ee::add(current[lane], differ[lane])),
            hit: false,

            land_event: 0,
            land_camera: 0,
            diagnostics,
        });
    }
    let mut group_word = u32::from(follow.group);
    if follow.attribute & 4 == 0 {
        group_word |= 0x100;
    }
    let flags =
        group_word | (u32::from(follow.touched) << 9) | (((follow.attribute >> 8) & 1) << 10);
    // add.s/sub.s lanes around the cross query.
    let tentative = std::array::from_fn(|lane| ee::add(current[lane], differ[lane]));
    let cross = cross_vector(query, current, tentative, flags)?;
    diagnostics.extend(cross.diagnostics);
    follow.last_height = cross.out[1];

    differ[0] = ee::sub(cross.out[0], current[0]);
    differ[2] = ee::sub(cross.out[2], current[2]);
    let extra = ee::sub(ee::sub(cross.out[1], current[1]), differ[1]);
    let mut limit = follow.climb_limit;
    if follow.unlimited_once {
        limit = f32::MAX;
        follow.unlimited_once = false;
    }
    if follow.attribute & 2 == 0 {
        limit = -f32::MAX;
    }
    // div.s 1/sync; then mul.s, c.lt.s, add.s.
    if ee::lt(ee::mul(extra, ee::div(1.0, input.sync_count)), limit) {
        differ[1] = ee::add(differ[1], extra);
    }

    let mut hit = cross.hit;
    if cross.hit && clear {
        let settled = collision_check_of_chara(collision, centre, differ, false);
        diagnostics.extend(settled.diagnostics);
        differ = settled.differ;
        if settled.blocked {
            hit = false;
        }
    }

    if hit {
        follow.land_normal = cross.normal_payload;
        follow.group = (follow.land_normal >> 24) as u8;
        follow.land_event = cross.land_event;
        follow.land_camera = cross.camera_payload;
    }
    Ok(FloorOutcome {
        character_contacts,
        differ,
        // add.s per lane.
        world_position: std::array::from_fn(|lane| ee::add(current[lane], differ[lane])),
        hit,

        land_event: follow.land_event,
        land_camera: follow.land_camera,
        diagnostics,
    })
}

// ---------------------------------------------------------------------------
// The three commands that reach this module
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PointOperand {
    pub x: i16,
    pub y: i16,
    pub z: i16,

    pub stand_code: bool,

    pub speed: u16,

    pub radius: u8,

    pub motion: u8,

    pub point_type: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PointBufferRequest {
    pub flags: u8,
    pub points: Vec<PointOperand>,
}

pub fn decode_point_buffer(
    argument: u8,
    operand_count: u8,
    operands: &[u32],
) -> io::Result<PointBufferRequest> {
    let count = usize::from(operand_count) / 3;
    // Fewer than three words still allocate an empty buffer, which answers
    // -1 before it is cleared, and no point is read. An empty request
    // stands for that call, which `command_28` issues as no world call.
    if operands.len() < count * 3 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            format!(
                "opcode 0x28 sizes {count} points from its header but only {} operand words follow \
                 the character selector",
                operands.len()
            ),
        ));
    }
    let mut points = Vec::new();
    points.try_reserve_exact(count).map_err(io::Error::other)?;
    for index in 0..count {
        let base = index * 3;
        let first = operands[base];
        let second = operands[base + 1];
        let third = operands[base + 2];
        let radius_word = (third >> 16) as u16;
        points.push(PointOperand {
            x: first as u16 as i16,
            y: (first >> 16) as u16 as i16,
            z: second as u16 as i16,
            stand_code: (second >> 16) & 1 != 0,
            speed: third as u16,
            radius: (radius_word & 0xFF) as u8,
            motion: ((radius_word >> 8) & 0x3F) as u8,
            point_type: (radius_word >> 14) as u8,
        });
    }
    Ok(PointBufferRequest {
        flags: (argument >> 1) & 0xF,
        points,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum MoveStartSource {
    Literal { percent: f32, flags: u32 },

    EventValue { id: u16 },

    SchedulePercent,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MoveControlRequest {
    pub mode: u8,
    /// Present for mode 0 only; modes 3/4/5 are the vibration, throw and
    /// straight vector states.
    pub source: Option<MoveStartSource>,
}

pub fn decode_move_control(argument: u8, operands: &[u32]) -> io::Result<MoveControlRequest> {
    let mode = (argument >> 4) & 0xF;
    if mode != 0 {
        return Ok(MoveControlRequest { mode, source: None });
    }
    let word = *operands.first().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "opcode 0x2a mode 0 has no operand word",
        )
    })?;
    let source = match word & 3 {
        0 => {
            let percent = f32::from((word >> 16) as u16);
            MoveStartSource::Literal {
                percent,
                flags: if percent < 1.0 { 0 } else { 0x100 },
            }
        }
        1 => MoveStartSource::EventValue {
            id: (word >> 16) as u16,
        },
        _ => MoveStartSource::SchedulePercent,
    };
    Ok(MoveControlRequest {
        mode,
        source: Some(source),
    })
}

pub fn decode_move_pause(argument: u8) -> i32 {
    i32::from((argument >> 1) & 3)
}

pub mod move_state {
    /// Nothing running.
    pub const IDLE: u16 = 0;

    pub const POINT: u16 = 1;

    pub const POSITION: u16 = 2;

    pub const VIBRATION: u16 = 3;

    pub const THROW: u16 = 4;

    pub const STRAIGHT: u16 = 5;

    pub const THROW_TO_POINT: u16 = 6;
}

pub const STRAIGHT_LIMIT_LOW: f32 = f32::MIN;
/// See [`STRAIGHT_LIMIT_LOW`].
pub const STRAIGHT_LIMIT_HIGH: f32 = f32::MAX;

pub const THROW_PITCH_LIMIT: f32 = std::f32::consts::FRAC_PI_2;

pub const CONNECT_ANGLE_LIMIT: f32 = std::f32::consts::PI;

pub const CONNECT_RATE: f32 = 0.05;

pub const CONNECT_SPEED: f32 = 0.1;

pub fn float_to_u32(value: f32) -> u32 {
    // `c.le.s f0, f1` with `f0 = 2^31`; `bc1t` takes the high arm.
    const SPLIT: f32 = 2147483648.0;
    // `c.le.s` is false for an unordered pair, so a NaN takes the low arm.
    if value < SPLIT || value.is_nan() {
        value as i32 as u32
    } else {
        ((value - SPLIT) as i32 as u32) | 0x8000_0000
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct VibrationParams {
    /// The vibration attribute word, verbatim.
    pub attribute: u32,

    pub count: VibrationCount,

    pub field_0c: f32,

    pub field_10: f32,
    /// Argument 2, verbatim.
    pub field_14: f32,
    /// Argument 3, verbatim.
    pub field_18: f32,
    /// Argument 4, verbatim.
    pub field_1c: f32,

    pub field_20: f32,

    pub field_24: f32,
}

fn vibration_noise_draw(seed: &mut u32) -> f32 {
    *seed = seed
        .wrapping_mul(crate::camera_runtime::VIBRATION_NOISE_MULTIPLIER)
        .wrapping_add(crate::camera_runtime::VIBRATION_NOISE_INCREMENT);
    f32::from_bits((*seed & 0x007f_ffff) | 0x3f80_0000) - 1.0
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum VibrationCount {
    Frames(f32),

    Raw(u32),

    One,
}

pub fn vibration_set_param(attribute: u32, count: u32, lanes: [f32; 6]) -> VibrationParams {
    VibrationParams {
        attribute,
        count: match (attribute >> 8) & 3 {
            0 => VibrationCount::Frames(count as f32),
            1 => VibrationCount::Raw(count),
            _ => VibrationCount::One,
        },
        field_0c: 0.0,
        field_10: lanes[0].abs(),
        field_14: lanes[1],
        field_18: lanes[2],
        field_1c: lanes[3],
        field_20: lanes[4].abs(),
        field_24: lanes[5].abs(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ThrowParams {
    pub attribute: u32,

    pub field_08: f32,

    pub field_0c: f32,

    pub field_10: f32,

    pub field_14: f32,

    pub field_18: f32,
    /// The rise speed.
    pub field_1c: f32,
    /// The horizontal speed.
    pub field_20: f32,

    pub field_24: f32,
}

pub fn throw_set_param(
    attribute: u32,
    heading: f32,
    magnitude: f32,
    pitch: f32,
    field_10: f32,
    field_24: f32,
) -> ThrowParams {
    // `c.le.s f14, f0` with `f0 = pi/2`: false (or unordered) keeps `+pi/2`.
    let pitch = if pitch <= THROW_PITCH_LIMIT {
        // `c.lt.s f14, f0` with `f0 = -pi/2`.
        if is_less(pitch, -THROW_PITCH_LIMIT) {
            -THROW_PITCH_LIMIT
        } else {
            pitch
        }
    } else {
        THROW_PITCH_LIMIT
    };
    // `c.lt.s f13, f0` with `f0 = 0.0`, then `neg.s`.
    let magnitude = if is_less(magnitude, 0.0) {
        -magnitude
    } else {
        magnitude
    };
    // The fast sine/cosine, then mul.s of the w (sine) and z (cosine) lanes
    // by the magnitude.
    let [cosine, sine] = crate::particles::math::fast_sincos(pitch);
    ThrowParams {
        attribute,
        field_08: 0.0,
        field_0c: -1.0,
        field_10,
        field_14: pitch,
        field_18: heading,
        field_1c: crate::fall_control::ee::mul(sine, magnitude),
        field_20: crate::fall_control::ee::mul(cosine, magnitude),
        field_24,
    }
}

/// A COP1 word as a host float: an exponent-255 word (Fmax, past every host
/// finite number) is held as +/-`f32::MAX`.
fn ee_finite(value: f32) -> f32 {
    if value.to_bits() & 0x7f80_0000 == 0x7f80_0000 {
        f32::from_bits((value.to_bits() & 0x8000_0000) | f32::MAX.to_bits())
    } else {
        value
    }
}

/// The throw parameters toward a point. None of its four div.s tests its
/// divisor and its sqrt.s does not test its operand: a jump straight up or
/// down, or a zero speed, leaves Fmax words where the host would store Inf or
/// NaN.
pub fn throw_set_param_to_point(
    attribute: u32,
    target: [f32; 3],
    solve_from_speed: bool,
    speed: f32,
    rise: f32,
    field_24: f32,
) -> ThrowParams {
    use crate::fall_control::ee;
    // VU0 length of (x, 0, z) — vmul, vadday, vmaddz, VSQRT.
    let horizontal = crate::vu0::length([target[0], 0.0, target[2]]);
    // `c.eq.s 0, z`; both arms call atan2f with x first.
    let heading = if ee::eq(0.0, target[2]) {
        crate::world::fall_ground::atan2f(target[0], 0.0)
    } else {
        crate::world::fall_ground::atan2f(target[0], target[2])
    };
    // abs.s.
    let speed = f32::from_bits(speed.to_bits() & 0x7fff_ffff);
    let height = target[1];
    let (field_1c, field_20);
    if solve_from_speed {
        // mula.s height * (-speed * speed), madd.s 0.5 *
        // (horizontal * (rise * horizontal)), div.s by speed * horizontal.
        let along = ee::mul(horizontal, ee::mul(rise, horizontal));
        let square = ee::mul(ee::neg(speed), speed);
        field_20 = speed;
        field_1c = ee::div(
            ee::add(ee::mul(height, square), ee::mul(0.5, along)),
            ee::mul(speed, horizontal),
        );
    } else if ee::eq(0.0, height) {
        // div.s by 2.0 * speed.
        field_20 = ee::div(ee::mul(rise, horizontal), ee::mul(2.0, speed));
        field_1c = speed;
    } else {
        // Solve the quadratic for the horizontal speed.
        let along = ee::mul(horizontal, ee::mul(rise, horizontal));
        let half = ee::neg(ee::mul(0.5, along));
        let discriminant = ee::mul(ee::mul(4.0, height), half);
        let linear = ee::mul(speed, horizontal);
        // sqrt.s of a negative operand (a height the speed cannot
        // reach) is the root of its magnitude, not NaN.
        let root = ee::sqrt(ee::sub(ee::mul(linear, linear), discriminant));
        field_20 = ee::div(ee::add(ee::neg(linear), root), ee::mul(2.0, height));
        field_1c = speed;
    }
    ThrowParams {
        attribute,
        field_08: 0.0,
        // div.s by the `field_20` word itself, so horizontal / Fmax
        // underflows to zero; the stores hold Fmax as f32::MAX.
        field_0c: ee_finite(ee::div(horizontal, field_20)),
        field_10: rise,
        field_14: 0.0,
        field_18: heading,
        field_1c: ee_finite(field_1c),
        field_20: ee_finite(field_20),
        field_24,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StraightParams {
    pub start: [f32; 4],

    pub second: [f32; 4],

    pub low: [f32; 4],

    pub high: [f32; 4],

    pub duration: f32,
}

pub fn straight_set_param(
    start: [f32; 4],
    second: Option<[f32; 4]>,
    low: Option<[f32; 4]>,
    high: Option<[f32; 4]>,
    duration: f32,
) -> StraightParams {
    StraightParams {
        start,
        second: second.unwrap_or([0.0, 0.0, 0.0, 1.0]),
        low: low.unwrap_or([
            STRAIGHT_LIMIT_LOW,
            STRAIGHT_LIMIT_LOW,
            STRAIGHT_LIMIT_LOW,
            1.0,
        ]),
        high: high.unwrap_or([
            STRAIGHT_LIMIT_HIGH,
            STRAIGHT_LIMIT_HIGH,
            STRAIGHT_LIMIT_HIGH,
            1.0,
        ]),
        duration,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CatchCameraParams {
    /// Argument 3.
    pub field_30: f32,
    /// Argument 4.
    pub field_34: f32,

    pub field_38: f32,
    /// Argument 2.
    pub field_3c: f32,

    pub field_40: f32,

    pub field_44: u8,
}

pub fn catch_camera_params(lanes: [f32; 4]) -> Option<CatchCameraParams> {
    if lanes[0] == 0.0 {
        return None;
    }
    Some(CatchCameraParams {
        field_30: lanes[2],
        field_34: lanes[3],
        field_38: 0.0,
        field_3c: lanes[1],
        field_40: lanes[0],
        field_44: 1,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ConnectParams {
    pub offset: [f32; 4],

    pub second: [f32; 4],
    /// Initially `pi`.
    pub angle_x: f32,
    /// Initially `pi`.
    pub angle_y: f32,
    /// Initially `0.05`.
    pub rate_a: f32,
    /// Initially `0.05`.
    pub rate_b: f32,
    /// Initially `-1.0`.
    pub limit_a: f32,
    /// Initially `0.1`.
    pub speed_a: f32,
    /// Initially `0.1`.
    pub speed_b: f32,
    /// Initially `-1.0`.
    pub limit_b: f32,

    pub priority_delta: i8,

    pub field_152: u8,
}

impl ConnectParams {
    pub fn init() -> Self {
        Self {
            offset: [0.0, 0.0, 0.0, 1.0],
            second: [0.0, 0.0, 0.0, 1.0],
            angle_x: CONNECT_ANGLE_LIMIT,
            angle_y: CONNECT_ANGLE_LIMIT,
            rate_a: CONNECT_RATE,
            rate_b: CONNECT_RATE,
            limit_a: -1.0,
            speed_a: CONNECT_SPEED,
            speed_b: CONNECT_SPEED,
            limit_b: -1.0,
            priority_delta: 0,
            field_152: 0,
        }
    }
}

impl Default for ConnectParams {
    fn default() -> Self {
        Self::init()
    }
}

/// A quaternion's look-at vector on COP1: (2(xz - wy), 2(yz + wx),
/// 1 - 2(xx + yy), 1), each pair a mula.s with madd.s/msub.s.
#[must_use]
pub fn quaternion_look_at_vector(q: [f32; 4]) -> [f32; 4] {
    use crate::fall_control::ee;
    let [x, y, z, w] = q;
    [
        ee::mul(2.0, ee::sub(ee::mul(x, z), ee::mul(w, y))),
        ee::mul(2.0, ee::add(ee::mul(y, z), ee::mul(w, x))),
        ee::sub(1.0, ee::mul(2.0, ee::add(ee::mul(x, x), ee::mul(y, y)))),
        1.0,
    ]
}

/// Command 0x2A's throw arm: `c.eq.s 0, z` of the
/// [`quaternion_look_at_vector`], then atan2f of (x, y) or (x, z), passed
/// straight to the throw with no add.s or fmodf.
pub fn throw_heading(look: [f32; 4]) -> f32 {
    use crate::world::fall_ground::atan2f;
    if crate::fall_control::ee::eq(0.0, look[2]) {
        atan2f(look[0], look[1])
    } else {
        atan2f(look[0], look[2])
    }
}

pub fn throw_target(operands: [f32; 3], root_position: [f32; 3]) -> [f32; 3] {
    [
        operands[0] - root_position[0],
        operands[1] - root_position[1],
        operands[2] - root_position[2],
    ]
}

impl CharacterMove {
    pub fn vibration_position(&mut self, params: VibrationParams) -> bool {
        if self.state != move_state::IDLE {
            return false;
        }
        self.vibration = Some(params);
        self.special_pending = [0.0; 4];
        self.state = move_state::VIBRATION;
        true
    }

    pub fn throw_position(&mut self, params: ThrowParams) -> bool {
        if self.state != move_state::IDLE {
            return false;
        }
        self.throw = Some(params);
        self.special_pending = [0.0; 4];
        self.state = move_state::THROW;
        true
    }

    pub fn straight_move(&mut self, params: StraightParams) -> bool {
        if self.state != move_state::IDLE {
            return false;
        }
        self.straight_current = params.start;
        self.straight_output = [0.0; 4];
        self.straight = Some(params);
        self.state = move_state::STRAIGHT;
        true
    }

    pub fn throw_position_to_point(&mut self, params: ThrowParams) -> bool {
        if self.state != move_state::IDLE {
            return false;
        }
        self.throw = Some(params);
        self.special_pending = [0.0; 4];
        self.state = move_state::THROW_TO_POINT;
        true
    }

    pub fn catch_camera_position(&mut self, params: Option<CatchCameraParams>) {
        self.catch_camera = params;
        self.catch_current = [0.0; 4];
        self.catch_saved = [0.0; 4];
        self.catch_last = [0.0; 4];
    }

    /// The vibration controller's parameters.
    pub fn vibration(&self) -> Option<VibrationParams> {
        self.vibration
    }

    pub fn throw(&self) -> Option<ThrowParams> {
        self.throw
    }

    /// The straight controller's parameters.
    pub fn straight(&self) -> Option<StraightParams> {
        self.straight
    }

    /// The catch camera's parameters.
    pub fn catch_camera(&self) -> Option<CatchCameraParams> {
        self.catch_camera
    }

    /// Fold every mutable value the special movement solvers retain across
    /// frames. The world checkpoint clones this object; its digest must
    /// distinguish two saved states that the next Run would move differently.
    pub fn fold_special_digest(&self, word: &mut dyn FnMut(u32)) {
        word(u32::from(self.state));
        for lane in self.special_pending {
            word(lane.to_bits());
        }
        if let Some(params) = self.vibration {
            word(1);
            word(params.attribute);
            match params.count {
                VibrationCount::Frames(value) => {
                    word(0);
                    word(value.to_bits());
                }
                VibrationCount::Raw(value) => {
                    word(1);
                    word(value);
                }
                VibrationCount::One => {
                    word(2);
                    word(1);
                }
            }
            for lane in [
                params.field_0c,
                params.field_10,
                params.field_14,
                params.field_18,
                params.field_1c,
                params.field_20,
                params.field_24,
            ] {
                word(lane.to_bits());
            }
        } else {
            word(0);
        }
        if let Some(params) = self.throw {
            word(1);
            word(params.attribute);
            for lane in [
                params.field_08,
                params.field_0c,
                params.field_10,
                params.field_14,
                params.field_18,
                params.field_1c,
                params.field_20,
                params.field_24,
            ] {
                word(lane.to_bits());
            }
        } else {
            word(0);
        }
        if let Some(params) = self.straight {
            word(1);
            for quad in [
                params.start,
                params.second,
                params.low,
                params.high,
                self.straight_current,
                self.straight_output,
            ] {
                for lane in quad {
                    word(lane.to_bits());
                }
            }
            word(params.duration.to_bits());
        } else {
            word(0);
        }
        if let Some(params) = self.catch_camera {
            word(1);
            for quad in [self.catch_current, self.catch_saved, self.catch_last] {
                for lane in quad {
                    word(lane.to_bits());
                }
            }
            for lane in [
                params.field_30,
                params.field_34,
                params.field_38,
                params.field_3c,
                params.field_40,
            ] {
                word(lane.to_bits());
            }
            word(u32::from(params.field_44));
        } else {
            word(0);
        }
        if self.connection.has_retained_state() {
            word(0xc011_ec70);
            self.connection.fold_digest(word);
        }
    }

    pub fn has_special_state(&self) -> bool {
        self.vibration.is_some()
            || self.throw.is_some()
            || self.straight.is_some()
            || self.catch_camera.is_some()
            || self.special_pending != [0.0; 4]
            || self.connection.has_retained_state()
    }
}

pub fn rotate_posture_product(target: [f32; 4], source: [f32; 4]) -> [f32; 4] {
    let (qx, qy, qz, qw) = (target[0], target[1], target[2], target[3]);
    let (px, py, pz, pw) = (source[0], source[1], source[2], source[3]);
    [
        (qy * pz + (qw * px + pw * qx)) - qz * py,
        (qz * px + (qw * py + pw * qy)) - qx * pz,
        (qx * py + (qw * pz + pw * qz)) - qy * px,
        ((qw * pw - qx * px) - qy * py) - qz * pz,
    ]
}

pub fn rotate_posture_normalize(q: [f32; 4]) -> io::Result<[f32; 4]> {
    // The VU0 quaternion normalize never refuses: a zero quaternion
    // normalises to zero.
    Ok(crate::vu0::micro_normalize4(q))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PostureController {
    Linear,

    Hermite,

    Squad,

    Keep,
}

pub fn posture_controller(flags: u32) -> PostureController {
    match (flags >> 3) & 3 {
        0 => PostureController::Linear,
        1 => PostureController::Hermite,
        2 => PostureController::Squad,
        _ => PostureController::Keep,
    }
}

pub fn move_posture_flags(postprocess: u8, flags: u32) -> u32 {
    (flags & 7) | if postprocess == 3 { 8 } else { 0 }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MovePosture {
    pub keys: [[f32; 4]; 2],

    pub times: [f32; 2],

    pub flags: u32,
    pub controller: PostureController,
}

pub fn move_posture(
    postprocess: u8,
    flags: u32,
    current: [f32; 4],
    target: [f32; 4],
    frames: f32,
) -> Option<MovePosture> {
    if postprocess < 2 {
        return None;
    }
    let flags = move_posture_flags(postprocess, flags);
    Some(MovePosture {
        keys: [current, target],
        times: [0.0, frames],
        flags,
        controller: posture_controller(flags),
    })
}
#[cfg(test)]
#[path = "../tests/unit/movement/usa_rotate_tests.rs"]
mod usa_rotate_tests;

#[cfg(test)]
#[path = "../tests/unit/movement/special_movement_tests.rs"]
mod special_movement_tests;

#[cfg(test)]
#[path = "../tests/unit/movement/usa_field_wall_tests.rs"]
mod usa_field_wall_tests;

#[cfg(test)]
#[path = "../tests/unit/movement/box_collision_tests.rs"]
mod box_collision_tests;
