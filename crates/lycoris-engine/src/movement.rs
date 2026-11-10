use std::cmp::Ordering;
use std::io;

pub mod battle_floor;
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
        /// SetTargetCharacter/MapObject flags:8 copies posture,16 rotates
        /// the position offset,32 premultiplies the posture offset.
        flags: u8,
    },
    /// SetTargetCharacterDiffer29E220: face the character's own movement
    /// (Character+0x10). `lanes` is rotate+0x10 bits 2..4 (pitch, yaw, roll).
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
    // Native +0x20/+0x30 retain quaternions across Runs. The public Euler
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
    /// Rotate+0x08 == 3 (Command_2d operation 6, 2D1C58): BodyRotateProcess
    /// 29EE30 takes the target from the left stick. Any other +0x08 write
    /// ends it.
    #[serde(default)]
    stick: bool,
    /// BodySlopeProcess29EF70: rotate+0x10 bits 5..6, +0x70 target, +0x80
    /// current, +0x90 rate and +0x94 frame clock.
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
            // CCharacterRotate29F670 zeroes +0x10 and the quaternions; +0x90 0.2.
            slope_mode: 0,
            slope_target: [0.0, 0.0, 0.0, 1.0],
            slope_current: [0.0, 0.0, 0.0, 1.0],
            slope_rate: 0.2,
            slope_clock: 0.0,
        }
    }

    /// SettingCharacter281A00..281A38: rotate+0x10 bits 5..6 from RCAD+09
    /// bit 6. The same writes clear the bit-7 snap, which nothing here sets.
    pub fn set_body_slope_mode(&mut self, mode: u8) {
        self.slope_mode = mode & 3;
    }

    /// BodySlopeProcess29EF70. `land` is GetCharaLandAtari: the collision's
    /// land word (+0x10) and normal (+0x30), `None` without a collision class.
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

    /// Rotate+0x80, which Run 29F3A8..29F488 multiplies after the facing.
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
        // SetTarget* 29E1E4/29E37C/29E5BC/29E7E0/29E978 store their own +0x08.
        self.stick = false;
    }

    pub fn reset(&mut self) {
        self.capture = None;
        self.duration = None;
        self.active = false;
        self.timed = None;
        self.speed_limited = false;
        // Command_2d 2D16B4/2D18A8: +0x08 = 0.
        self.stick = false;
    }

    /// Command_2d operation 6 (jump table 372BB0 entry 6), 2D1C58..2D1C64:
    /// +0x08 = 3, +0x0C = 0, after the prologue's CaptureInitialize and
    /// +0x40 = 0.2 (2D1840..2D18B8). +0x20/+0x30 keep their values.
    pub fn set_stick_turn(&mut self) {
        self.reset();
        self.rate = 0.2;
        self.active = true;
        self.stick = true;
    }

    /// Rotate+0x08 == 3.
    pub fn stick_turn(&self) -> bool {
        self.stick
    }

    /// BodyRotateProcess 29EF28..29EF50: CQuaternion::Euler 1EA830 of
    /// (0, yaw, 0) into +0x20.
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
        // SetCharaPostureSmooth 29E9E8: +0x08 = 0.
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

    /// USA290C04..290C10 copies the supplied quaternion to both retained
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
        // BodyRotateProcess 29EA1C: type 3 branches past type 0's product
        // with the rotation differ (29EA48..29EA80).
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
        // Command2D2D1D34..2D1E70 publishes the posture and rate without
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
        // SetMovePosture 29DFB8: +0x08 = 2.
        self.stick = false;
    }

    pub fn set_resolved_target(&mut self, posture: crate::placement::Posture) {
        self.target = mask_posture(posture, self.axis_mask, self.offset);
        self.target_quaternion = posture_quaternion(self.target);
    }

    /// Capture.Calculate29178C..2918BC composes and normalizes the node
    /// quaternion before BodyRotateProcess29EBA8 masks any disabled axes.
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
            self.angular_speed = ramp.from + (ramp.to - ramp.from) * amount;
            ramp.elapsed += sync;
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
                linear_amount * linear_amount * (3.0 - 2.0 * linear_amount)
            } else {
                linear_amount
            };
            self.target_quaternion = crate::dynamics::fast_slerp(timed.from, timed.to, amount);
            self.target = quaternion_posture(self.target_quaternion);
            timed.elapsed += sync;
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
        let amount = if self.speed_limited {
            let angle = quaternion_facing_angle(self.current_quaternion, self.target_quaternion);
            if angle == 0.0 {
                0.0
            } else {
                (self.angular_speed * sync / angle).min(1.0)
            }
        } else if self.rate >= 1.0 {
            1.0
        } else {
            1.0 - (1.0 - self.rate).powf(sync)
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
    let a = forward(from);
    let b = forward(to);
    (a[2] * b[2] + (a[0] * b[0] + a[1] * b[1]))
        .clamp(-1.0, 1.0)
        .acos()
}

fn posture_quaternion(posture: crate::placement::Posture) -> [f32; 4] {
    crate::dynamics::root_quaternion([posture.pitch, posture.yaw, posture.roll])
}

fn quaternion_posture(quaternion: [f32; 4]) -> crate::placement::Posture {
    let matrix = crate::dynamics::quaternion_rows(quaternion, [0.0; 3]);
    crate::placement::Placement::from_matrix(&matrix).posture
}

fn quaternion_with_differ(quaternion: [f32; 4], differ: [f32; 4]) -> [f32; 4] {
    let value = crate::dynamics::quaternion_multiply(quaternion, differ);
    let length = value.iter().map(|lane| lane * lane).sum::<f32>().sqrt();
    if length > 0.0 && length.is_finite() {
        value.map(|lane| lane / length)
    } else {
        quaternion
    }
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

    LandscapeEnableIgnored(u8),

    CharacterCollisionUnported,

    FallProcUnported,

    SlideUnverified,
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
            Self::LandscapeEnableIgnored(_) => "movement.ground.landscape_enable_ignored",
            Self::CharacterCollisionUnported => "movement.ground.character_collision_unported",
            Self::FallProcUnported => "movement.run.fall_proc_unported",
            Self::SlideUnverified => "movement.ground.slide_unverified",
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

pub fn length3(vector: [f32; 3]) -> f32 {
    ((vector[0] * vector[0] + vector[1] * vector[1]) + vector[2] * vector[2]).sqrt()
}

/// CVector::LookAtYAxis1EADF0 from the origin with angle 0: the Euler
/// triple that turns +Y onto `direction`.
pub(crate) fn look_at_y_axis(direction: [f32; 3]) -> [f32; 3] {
    let [dx, dy, dz] = direction;
    if dx * dx == 0.0 && dy * dy == 0.0 {
        let pitch = if dz < 0.0 {
            std::f32::consts::FRAC_PI_2
        } else {
            -std::f32::consts::FRAC_PI_2
        };
        return [pitch, 0.0, 0.0];
    }
    [(-dz).atan2((dx * dx + dy * dy).sqrt()), 0.0, dx.atan2(dy)]
}

pub fn look_at(from: [f32; 3], to: [f32; 3]) -> (f32, f32) {
    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    let dz = to[2] - from[2];
    if dx * dx == 0.0 && dz * dz == 0.0 {
        return (
            if dy < 0.0 {
                std::f32::consts::FRAC_PI_2
            } else {
                -std::f32::consts::FRAC_PI_2
            },
            0.0,
        );
    }
    ((-dy).atan2((dx * dx + dz * dz).sqrt()), dx.atan2(dz))
}

pub fn lift_yaw(yaw: f32) -> f32 {
    if yaw < 0.0 {
        yaw + std::f32::consts::TAU
    } else {
        yaw
    }
}

pub fn sin_cos(theta: f32) -> (f32, f32) {
    (theta.sin(), theta.cos())
}

pub fn rotate_local_step(step: [f32; 3], pitch: f32, yaw: f32) -> [f32; 3] {
    let (sin_pitch, cos_pitch) = sin_cos(pitch);
    let y = step[1] * cos_pitch - step[2] * sin_pitch;
    let z = step[1] * sin_pitch + step[2] * cos_pitch;
    let (sin_yaw, cos_yaw) = sin_cos(yaw);
    let x = step[0] * cos_yaw + z * sin_yaw;
    let z = -step[0] * sin_yaw + z * cos_yaw;
    [x, y, z]
}

fn wrap_tau(angle: f32) -> f32 {
    let wrapped = angle % std::f32::consts::TAU;
    if wrapped < 0.0 {
        wrapped + std::f32::consts::TAU
    } else {
        wrapped
    }
}

pub fn signed_arc(from: f32, to: f32) -> f32 {
    let from = wrap_tau(from);
    let to = wrap_tau(to);
    let delta = to - from;
    let mut positive = !is_less(delta, 0.0);
    let mut magnitude = delta.abs();
    if magnitude > std::f32::consts::PI {
        positive = !positive;
        magnitude = std::f32::consts::TAU - magnitude;
    }
    if positive { magnitude } else { -magnitude }
}

fn hermite_zero_tangent(from: f32, to: f32, s: f32) -> f32 {
    let two_s = 2.0 * s;
    let minus_one = s - 1.0;
    let h0 = (minus_one * minus_one) * (1.0 + two_s);
    let h1 = (s * s) * (3.0 - two_s);
    h0 * from + h1 * to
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
            end: RATE_END_MARGIN + duration,
        }
    }

    pub fn hermite(self) -> bool {
        (self.flags >> 8) & 3 != 0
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
            hermite_zero_tangent(self.from, self.to, s)
        } else {
            self.from + s * (self.to - self.from)
        }
    }

    pub fn run(&mut self, sync_count: f32) -> bool {
        if self.time < self.end {
            if self.time >= 0.0 {
                self.time += self.speed * sync_count;
            }
            return true;
        }
        (self.flags >> 8) & 0x40 != 0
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
    }

    pub fn set_param(duration: f32, from: [f32; 3], to: [f32; 3], speed: f32) -> Self {
        Self {
            from,
            to,
            duration,
            time: 0.0,

            speed,
            end: RATE_END_MARGIN + duration,
        }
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
        std::array::from_fn(|lane| self.from[lane] + ratio * (self.to[lane] - self.from[lane]))
    }

    pub fn run(&mut self, sync_count: f32) -> bool {
        if self.time < self.end {
            if self.time >= 0.0 {
                self.time += self.speed * sync_count;
            }
            return true;
        }
        false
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
    /// `[move+0x28]` after the call.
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
    std::array::from_fn(|lane| counter_rotated_proxy[lane] + blend_root_delta[lane])
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CharacterMove {
    /// `+0x14`.
    state: u16,

    points: Vec<MovePoint>,
    /// `+0x1C`.
    flags: u16,
    /// `+0x1E`; -1 means the path is finished.
    index: i16,

    last: i16,
    /// `+0x22`.
    capacity: u16,
    /// `+0x24`.
    total: f32,
    /// `+0x28`.
    remaining: f32,
    /// `+0x2C`.
    transition_frames: f32,
    /// `+0x34`.
    facing: Option<AutoRate>,

    last_root_speed: f32,
    /// `+0x3C`.
    position_rate: Option<VectorRate>,
    /// `+0x40`, the state-2 stall timer.
    stall: f32,

    vibration: Option<VibrationParams>,

    throw: Option<ThrowParams>,

    straight: Option<StraightParams>,
    /// [move+0x00], the previous solver output subtracted before publishing.
    special_pending: [f32; 4],

    straight_current: [f32; 4],
    /// The vector's +0x00 output quad; separate from the movement pending quad.
    straight_output: [f32; 4],

    catch_camera: Option<CatchCameraParams>,

    catch_current: [f32; 4],
    catch_saved: [f32; 4],
    catch_last: [f32; 4],
    /// Native embedded Capture+60 and connection parameters+110..152.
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
        seconds: f32,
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
        let scaled = seconds * SPEED_SCALE;
        record.speed = if !scaled.is_finite() || scaled <= 0.0 {
            0
        } else if scaled >= f32::from(u16::MAX) {
            u16::MAX
        } else {
            scaled as u16
        };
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
        if (target - current).abs() > std::f32::consts::PI {
            target = if current <= std::f32::consts::PI {
                target - std::f32::consts::TAU
            } else {
                target + std::f32::consts::TAU
            };
        }
        let arc = signed_arc(target, current).abs();
        let root_speed = length3(input.root_delta);
        let mut from = current;

        let duration = if root_speed < TURN_STILL_SPEED * input.sync_count
            || !is_less(arc, std::f32::consts::FRAC_PI_2)
        {
            TURN_LONG_FRAMES
        } else {
            let scaled = TURN_BASE_FRAMES + (TURN_SPAN_FRAMES * arc) / std::f32::consts::PI;
            if root_speed <= TURN_SCALE_SPEED * input.sync_count {
                scaled
            } else {
                let scaled = scaled * (input.sync_count / root_speed);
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
            // 2B26E8..2B28B0: accumulate integer leg lengths in table order.
            // The terminal record is handled by the separate endpoint arm.
            let mut cumulative = 0.0f32;
            let mut previous_percent = 0.0f32;
            let mut selected = None;
            for i in 0..self.last as usize {
                cumulative += self.points[i].leg as f32;
                let percent = 100.0 * cumulative / self.total;
                if is_less(percent, start_percent)
                    || (flags & 255 != 0 && self.points[i].point_type as u32 == flags & 255)
                {
                    previous_percent = percent;
                    continue;
                }
                let fraction = (start_percent - previous_percent) / (percent - previous_percent);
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
                // Native +12 relative to s3 is the next record's leg, not an
                // interpolated position or distance at the requested fraction.
                self.remaining = self
                    .points
                    .get(source_index + 1)
                    .map_or(0.0, |p| p.leg as f32);
                selected = Some(i);
                break;
            }
            if selected.is_none() {
                // 2B28B8..2B29C8: exhausted paths snap to their final point,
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
                // MovePause29B0F8..29B158 deletes only these three special
                // controllers. Position rate, catch camera, pending output,
                // and the embedded connection survive a native Stop.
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

    /// Native common tail after general movement/Connect and BEFORE camera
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
            // Native computes (x*x + y*y) + z*z for each vector and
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
        let limit = if attr & 8 != 0 {
            std::f32::consts::PI
        } else {
            std::f32::consts::TAU
        };
        params.field_0c += params.field_10 * rate;
        let old_amplitude = params.field_18;
        if params.field_0c > limit {
            params.field_0c %= limit;
            if attr & 16 != 0 {
                params.field_10 += params.field_14;
            }
            if attr & 32 != 0 {
                params.field_18 += params.field_1c;
            }
            if mode == 1 {
                if let VibrationCount::Raw(count) = &mut params.count {
                    *count = count.wrapping_sub(1);
                }
            }
        }
        if attr & 16 == 0 {
            params.field_10 += params.field_14 * rate;
        }
        if attr & 32 == 0 {
            params.field_18 += params.field_1c * rate;
        }
        if mode == 0 {
            if let VibrationCount::Frames(frames) = &mut params.count {
                *frames -= rate;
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
        let mut wave = if !active_after {
            0.0
        } else if attr & 128 != 0 {
            params.field_0c.cos()
        } else {
            params.field_0c.sin()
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
                let kick = params.field_20 * vibration_noise_draw(seed);
                if params.attribute & (1 << 31) != 0 {
                    wave -= kick;
                } else {
                    wave += kick;
                }
                params.attribute ^= 1 << 31;
            }
        }
        let value = wave * old_amplitude;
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
            // CThrowVector::Run 2BF060: every product is a plain mul.s
            // (2BF0D4, 2BF0E8, 2BF100..2BF10C, 2BF124) and the height is one
            // sub.s (2BF110). None overflows to Inf: SetParam's Fmax words in
            // [+0x1C]/[+0x20] times the clock stay at Fmax.
            let time = params.field_08;
            let along = ee_mul(params.field_20, time);
            let (sine, cosine) = sin_cos(params.field_18);
            output[0] = ee_mul(along, sine);
            output[2] = ee_mul(along, cosine);
            let fall = ee_mul(0.5, ee_mul(time, ee_mul(params.field_10, time)));
            let rise = ee_mul(params.field_1c, time);
            output[1] = -ee_sub(rise, fall);
            if params.field_08 != params.field_0c {
                if params.attribute & (1 << 30) == 0 {
                    params.field_08 += input.sync_count / 60.0;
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
                        params.field_08 = input.sync_count / 60.0;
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
                self.straight_current[lane] += params.second[lane] * step;
                if params.high[lane] < self.straight_current[lane] {
                    self.straight_current[lane] = params.high[lane];
                } else if self.straight_current[lane] < params.low[lane] {
                    self.straight_current[lane] = params.low[lane];
                }
                self.straight_output[lane] += self.straight_current[lane];
            }
            self.straight_current[3] = params.second[3] * step;
            self.straight_output[3] = self.straight_current[3];
        }
        let direct_differ =
            std::array::from_fn(|lane| self.straight_output[lane] - self.special_pending[lane]);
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
        let mut diagnostics = Diagnostics::default();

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
            target[0] - current[0],
            target[1] - current[1],
            target[2] - current[2],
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
            let forward = speed * input.sync_count;
            ([0.0, 0.0, forward], forward)
        } else {
            (input.root_delta, length3(input.root_delta))
        };

        let gain = magnitude - self.last_root_speed;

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

        if !self.reported_trig {
            self.reported_trig = true;
            diagnostics.push(MovementDiagnostic::TrigonometrySubstituted);
        }
        let rotated = rotate_local_step(step, pitch, yaw);

        let world = [
            rotated[0] + live[0],
            rotated[1] + live[1],
            rotated[2] + live[2],
        ];

        if let Some(mut rate) = self.facing {
            let running = rate.run(input.sync_count);
            self.facing = Some(rate);
            if !running || !is_less(gain, REAIM_SPEED_GAIN * input.sync_count) {
                // USA299BC8 publishes the step before CalcRotate299C10 reads
                // character+10 and latches its magnitude at2995F4. A point
                // speed can differ from the incoming animation speed. Reusing
                // that old speed restarts the turn every Run for fast paths.
                // CalcRotate only uses the differ's length; the rigid handler
                // rotation performed by SetCharaDiffer preserves that length.
                let published = TickInput {
                    root_delta: std::array::from_fn(|lane| world[lane] - live[lane]),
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
            value[0] - current[0],
            value[1] - current[1],
            value[2] - current[2],
        ]);
        if residual < TRANSITION_RESIDUAL || !is_less(self.stall, TRANSITION_STALL_LIMIT) {
            self.position_rate = None;
            self.state = 0;
        } else {
            self.stall += input.sync_count;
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
    /// The walker owns this Run's `CHRCOL_CHECKDATA` row: FirstSetting
    /// enrolled its slot (USA `0x002A2700..0x002A2710`). An unenrolled walker
    /// skips every character check in `CharacterRun_Field` (`0x002A29F0`).
    pub enrolled: bool,
}

#[must_use]
pub fn move_collision_position(world: [f32; 3], volume: WalkVolume, yaw: f32) -> [f32; 3] {
    if volume.centre_x == 0.0 && volume.centre_z == 0.0 {
        return world;
    }
    let (sine, cosine) = sin_cos(yaw);
    [
        volume
            .centre_x
            .mul_add(cosine, volume.centre_z.mul_add(sine, world[0])),
        world[1],
        volume
            .centre_z
            .mul_add(cosine, (-volume.centre_x).mul_add(sine, world[2])),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CollisionOutcome {
    /// The differ after the call: unchanged, pushed out, or with its X and Z
    /// lanes zeroed by the hard stop at `0x002BB B20`.
    pub differ: [f32; 3],
    /// The engine's own `int` return: 1 when the walker was stopped, 0 when it
    /// was pushed clear or nothing was in the way.
    pub blocked: bool,

    pub hit: Option<usize>,
    pub diagnostics: Diagnostics,
}

type CollisionPoint = [f32; 2];

fn collision_point_sub(a: CollisionPoint, b: CollisionPoint) -> CollisionPoint {
    [a[0] - b[0], a[1] - b[1]]
}

fn collision_point_add(a: CollisionPoint, b: CollisionPoint) -> CollisionPoint {
    [a[0] + b[0], a[1] + b[1]]
}

fn collision_point_scale(a: CollisionPoint, scale: f32) -> CollisionPoint {
    [a[0] * scale, a[1] * scale]
}

fn collision_point_square(a: CollisionPoint) -> f32 {
    a[0].mul_add(a[0], a[1] * a[1])
}

fn collision_point_cross(a: CollisionPoint, b: CollisionPoint) -> f32 {
    a[0] * b[1] - a[1] * b[0]
}

fn collision_box_corners(
    volume: WalkVolume,
    centre: CollisionPoint,
    yaw: f32,
) -> [CollisionPoint; 4] {
    let (sine, cosine) = sin_cos(wrap_tau(std::f32::consts::TAU - yaw));
    let x_cos = volume.half_x * cosine;
    let x_sin = volume.half_x * sine;
    let z_cos = volume.half_z * cosine;
    let z_sin = volume.half_z * sine;
    [
        [centre[0] + (x_cos - z_sin), centre[1] + (x_sin + z_cos)],
        [centre[0] + (-x_cos - z_sin), centre[1] + (-x_sin + z_cos)],
        [centre[0] + (-x_cos + z_sin), centre[1] + (-x_sin - z_cos)],
        [centre[0] + (x_cos + z_sin), centre[1] + (x_sin - z_cos)],
    ]
}

fn collision_box_contains(corners: &[CollisionPoint; 4], point: CollisionPoint) -> bool {
    (0..4).all(|edge| {
        let start = corners[edge];
        collision_point_cross(
            collision_point_sub(corners[(edge + 1) & 3], start),
            collision_point_sub(point, start),
        ) >= 0.0
    })
}

/// Segment endpoints and parallel edges do not count as crossings.
fn collision_segment_crossing(
    a: CollisionPoint,
    b: CollisionPoint,
    c: CollisionPoint,
    d: CollisionPoint,
) -> Option<CollisionPoint> {
    let ab = collision_point_sub(b, a);
    let cd = collision_point_sub(d, c);
    let c_side = collision_point_cross(ab, collision_point_sub(c, a));
    let d_side = collision_point_cross(ab, collision_point_sub(d, a));
    if !is_less(c_side * d_side, 0.0) {
        return None;
    }
    let a_side = collision_point_cross(cd, collision_point_sub(a, c));
    let b_side = collision_point_cross(cd, collision_point_sub(b, c));
    if !is_less(a_side * b_side, 0.0) {
        return None;
    }
    let divisor = collision_point_cross(ab, cd);
    if divisor == 0.0 {
        return None;
    }
    let along = collision_point_cross(collision_point_sub(c, a), cd) / divisor;
    Some(collision_point_add(a, collision_point_scale(ab, along)))
}

/// Finds the first circle boundary crossing from the outside endpoint.
fn collision_circle_crossing(
    mut a: CollisionPoint,
    mut b: CollisionPoint,
    centre: CollisionPoint,
    radius: f32,
) -> Option<CollisionPoint> {
    let radius_square = radius * radius;
    if collision_point_square(collision_point_sub(a, centre)) < radius_square {
        if collision_point_square(collision_point_sub(b, centre)) < radius_square {
            return None;
        }
        std::mem::swap(&mut a, &mut b);
    }
    let step = collision_point_sub(b, a);
    let relative = collision_point_sub(a, centre);
    let square = collision_point_square(step);
    let linear = 2.0 * (step[0] * relative[0] + step[1] * relative[1]);
    let constant = collision_point_square(relative) - radius_square;
    let discriminant = linear * linear - 4.0 * square * constant;
    if discriminant < 0.0 || square == 0.0 {
        return None;
    }
    let along = (-linear - discriminant.sqrt()) / (2.0 * square);
    if !(along > 0.0 && along < 1.0) {
        return None;
    }
    Some(collision_point_add(a, collision_point_scale(step, along)))
}

fn character_box_push(
    walk: WalkVolume,
    yaw: f32,
    target: [f32; 3],
    other: &CollisionCandidate,
    resolve: bool,
) -> Option<CollisionPoint> {
    let centre = [target[0], target[2]];
    let other_centre = [other.centre[0], other.centre[2]];
    let corners = collision_box_corners(walk, centre, yaw);
    let other_corners = collision_box_corners(other.volume, other_centre, other.yaw);
    let mut edges = 0_u8;
    if walk.box_shape && other.volume.box_shape {
        for edge in 0..4 {
            for other_edge in 0..4 {
                if collision_segment_crossing(
                    corners[edge],
                    corners[(edge + 1) & 3],
                    other_corners[other_edge],
                    other_corners[(other_edge + 1) & 3],
                )
                .is_some()
                {
                    edges |= 1 << other_edge;
                }
            }
        }
    } else {
        let (box_corners, circle_centre, radius) = if walk.box_shape {
            (&corners, other_centre, other.volume.radius)
        } else {
            (&other_corners, centre, walk.radius)
        };
        for edge in 0..4 {
            if collision_circle_crossing(
                box_corners[edge],
                box_corners[(edge + 1) & 3],
                circle_centre,
                radius,
            )
            .is_some()
            {
                edges |= 1 << edge;
            }
        }
    }
    if edges == 0
        && ((walk.box_shape && collision_box_contains(&corners, other_centre))
            || (other.volume.box_shape && collision_box_contains(&other_corners, centre)))
    {
        edges = 15;
    }
    if edges == 0 {
        return None;
    }
    if !resolve {
        return Some([0.0; 2]);
    }

    // Add the outward normals of the intersected edges. Opposing edges use
    // the line between the centres instead of choosing an arbitrary side.
    let normal_x = i32::from(edges & 8 != 0) - i32::from(edges & 2 != 0);
    let normal_z = i32::from(edges & 1 != 0) - i32::from(edges & 4 != 0);
    let direction = if normal_x == 0 && normal_z == 0 {
        collision_point_sub(centre, other_centre)
    } else {
        let box_yaw = if walk.box_shape && !other.volume.box_shape {
            yaw
        } else {
            other.yaw
        };
        let edge_angle = (normal_z as f32).atan2(normal_x as f32);
        let (sine, cosine) = sin_cos(wrap_tau(
            edge_angle + wrap_tau(std::f32::consts::TAU - box_yaw),
        ));
        collision_point_scale([cosine, sine], 2.0 * other.volume.radius)
    };

    let mut push = [0.0; 2];
    let mut push_square = 0.0;
    let mut keep_farthest = |candidate: CollisionPoint| {
        let square = collision_point_square(candidate);
        if square > push_square {
            push = candidate;
            push_square = square;
        }
    };
    if walk.box_shape && other.volume.box_shape {
        for corner in corners {
            for edge in 0..4 {
                if let Some(hit) = collision_segment_crossing(
                    corner,
                    collision_point_add(corner, direction),
                    other_corners[edge],
                    other_corners[(edge + 1) & 3],
                ) {
                    keep_farthest(collision_point_sub(hit, corner));
                }
            }
        }
        for corner in other_corners {
            for edge in 0..4 {
                if let Some(hit) = collision_segment_crossing(
                    corner,
                    collision_point_sub(corner, direction),
                    corners[edge],
                    corners[(edge + 1) & 3],
                ) {
                    keep_farthest(collision_point_sub(corner, hit));
                }
            }
        }
    } else if !walk.box_shape {
        for edge in 0..4 {
            let inward =
                collision_point_sub(other_corners[(edge + 2) & 3], other_corners[(edge + 1) & 3]);
            let probe = collision_point_add(centre, collision_point_scale(inward, walk.radius));
            if let Some(hit) = collision_segment_crossing(
                probe,
                centre,
                other_corners[edge],
                other_corners[(edge + 1) & 3],
            ) {
                if let Some(boundary) =
                    collision_circle_crossing(probe, centre, centre, walk.radius)
                {
                    push = collision_point_sub(hit, boundary);
                    push_square = collision_point_square(push);
                    break;
                }
            }
        }
        if push_square == 0.0 {
            for corner in other_corners {
                if collision_point_square(collision_point_sub(centre, corner))
                    <= walk.radius * walk.radius
                {
                    if let Some(hit) = collision_circle_crossing(
                        collision_point_sub(corner, direction),
                        corner,
                        centre,
                        walk.radius,
                    ) {
                        let candidate = collision_point_sub(corner, hit);
                        let square = collision_point_square(candidate);
                        if square > push_square {
                            push = candidate;
                            push_square = square;
                        }
                    }
                }
            }
        }
    } else {
        for edge in 0..4 {
            let inward = collision_point_sub(corners[(edge + 2) & 3], corners[(edge + 1) & 3]);
            let probe = collision_point_add(
                other_centre,
                collision_point_scale(inward, other.volume.radius),
            );
            if let Some(boundary) =
                collision_circle_crossing(probe, other_centre, other_centre, other.volume.radius)
            {
                let probe = collision_point_add(
                    boundary,
                    collision_point_scale(collision_point_sub(other_centre, boundary), walk.radius),
                );
                if let Some(hit) = collision_segment_crossing(
                    probe,
                    boundary,
                    corners[edge],
                    corners[(edge + 1) & 3],
                ) {
                    let candidate = collision_point_sub(boundary, hit);
                    let square = collision_point_square(candidate);
                    if push_square == 0.0 || square < push_square {
                        push = candidate;
                        push_square = square;
                    }
                }
            }
        }
        if push_square == 0.0 {
            for corner in corners {
                if collision_point_square(collision_point_sub(other_centre, corner))
                    <= other.volume.radius * other.volume.radius
                {
                    if let Some(hit) = collision_circle_crossing(
                        collision_point_sub(corner, direction),
                        corner,
                        other_centre,
                        other.volume.radius,
                    ) {
                        let candidate = collision_point_sub(hit, corner);
                        let square = collision_point_square(candidate);
                        if square > push_square {
                            push = candidate;
                            push_square = square;
                        }
                    }
                }
            }
        }
    }
    if push_square > 0.0 {
        let distance = push_square.sqrt();
        let reach = distance + 0.04;
        Some([reach * (push[0] / distance), reach * (push[1] / distance)])
    } else {
        let distance = collision_point_square(direction).sqrt();
        Some(if distance > 0.0 {
            [direction[0] / distance, direction[1] / distance]
        } else {
            [0.0; 2]
        })
    }
}

pub fn collision_check_of_chara(
    collision: &CharacterCollision<'_>,
    position: [f32; 3],
    differ: [f32; 3],
    resolve: bool,
) -> CollisionOutcome {
    let mut diagnostics = Diagnostics::default();
    let mut outcome = CollisionOutcome {
        differ,
        blocked: false,
        hit: None,
        diagnostics,
    };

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
    let target: [f32; 3] = std::array::from_fn(|lane| position[lane] + differ[lane]);
    for row in collision.candidates {
        if row.slot == collision.slot {
            continue;
        }
        let dx = target[0] - row.centre[0];
        let dz = target[2] - row.centre[2];
        let square = dx.mul_add(dx, dz * dz);
        let sum = walk.radius + row.volume.radius;

        if !matches!(square.partial_cmp(&(sum * sum)), Some(Ordering::Less)) {
            continue;
        }

        if !matches!(
            (target[1] - walk.height).partial_cmp(&row.centre[1]),
            Some(Ordering::Less)
        ) {
            continue;
        }
        if target[1] <= row.centre[1] - row.volume.height {
            continue;
        }
        let box_push = if walk.box_shape || row.volume.box_shape {
            let Some(push) = character_box_push(walk, collision.yaw, target, row, resolve) else {
                continue;
            };
            Some(push)
        } else {
            None
        };

        if outcome.hit.is_none() {
            outcome.hit = Some(row.slot);
        }
        if !resolve {
            return stop(outcome, diagnostics);
        }
        let pushed = if let Some(push) = box_push {
            [
                outcome.differ[0] + push[0],
                outcome.differ[1],
                outcome.differ[2] + push[1],
            ]
        } else {
            let mut distance = square.sqrt();
            if distance == 0.0 {
                distance = 1.0;
            }
            let reach = sum + CHARACTER_PUSH_MARGIN;
            [
                (reach * (dx / distance)) + row.centre[0] - position[0],
                outcome.differ[1],
                (reach * (dz / distance)) + row.centre[2] - position[2],
            ]
        };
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

    /// A qualified native absent/disabled GetCross clears the shared query
    /// payload. Legacy providers may have no such owner and preserve it.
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
    let mut diagnostics = Diagnostics::default();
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
    diagnostics.push(MovementDiagnostic::SlideUnverified);
    let motion = (to[2] - from[2]).atan2(to[0] - from[0]);
    let mut line = (segment.b[2] - segment.a[2]).atan2(segment.b[0] - segment.a[0]);
    let mut arc = signed_arc(motion, line);
    if SLIDE_REJECT_LOW < arc.abs() && arc.abs() < SLIDE_REJECT_HIGH {
        return blocked(query, diagnostics);
    }
    if arc.abs() > std::f32::consts::FRAC_PI_2 {
        line += std::f32::consts::PI;
        arc = signed_arc(motion, line);
    }
    line += if arc > 0.0 { SLIDE_BIAS } else { -SLIDE_BIAS };
    let dx = segment.cross[0] - to[0];
    let dz = segment.cross[2] - to[2];
    let distance = (dx * dx + dz * dz).sqrt();
    let (sin_line, cos_line) = sin_cos(line);
    let slid = [
        segment.cross[0] + distance * cos_line,
        from[1],
        segment.cross[2] + distance * sin_line,
    ];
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
        // USA 2C89B8/2C8A90 (`sltiu a1,7`): selectors 7..15 never write the
        // compared value, so CheckCondition_11 reads an uninitialised slot.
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
    /// `[col+0x64]`, the last cast's `out.y`.
    pub last_height: f32,

    pub land_normal: u32,
    pub land_event: u32,

    pub land_camera: u32,
    /// Collision+40/+50, published only by a completed native collision Run.
    pub previous_velocity: [f32; 4],
    pub previous_posture: [f32; 4],
    /// Native Battle2 full terrain snapshots and contact/correction flags.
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
    /// The corrected `[ch+0x10]`.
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
    let mut diagnostics = Diagnostics::default();
    let current = input.world_position;
    let mut differ = input.differ;

    let centre = collision.volume.map_or(current, |walk| {
        move_collision_position(current, walk, input.yaw)
    });
    // USA 0x002A271C branches to 0x002A29F0 without the walker's own row:
    // `clear` stays false, so neither the moving check (0x002A28C4) nor the
    // settle after GetCrossVector (0x002A2B98) runs. CharacterRun 0x002A2D98
    // sends flag 0xDC to Battle2, so its 0x002A272C skip never applies here.
    let mut character_contacts = [None, None];
    let clear = collision.enrolled && {
        let standing = collision_check_of_chara(collision, centre, [0.0; 3], false);
        character_contacts[0] = standing.hit;
        diagnostics.extend(standing.diagnostics);
        !standing.blocked
    };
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
            world_position: std::array::from_fn(|lane| current[lane] + differ[lane]),
            hit: false,

            land_event: 0,
            land_camera: 0,
            diagnostics,
        });
    }
    diagnostics.push(MovementDiagnostic::LandscapeEnableIgnored(
        ((follow.attribute >> 12) & 0xF) as u8,
    ));
    let mut group_word = u32::from(follow.group);
    if follow.attribute & 4 == 0 {
        group_word |= 0x100;
    }
    let flags =
        group_word | (u32::from(follow.touched) << 9) | (((follow.attribute >> 8) & 1) << 10);
    let tentative = std::array::from_fn(|lane| current[lane] + differ[lane]);
    let cross = cross_vector(query, current, tentative, flags)?;
    diagnostics.extend(cross.diagnostics);
    follow.last_height = cross.out[1];

    differ[0] = cross.out[0] - current[0];
    differ[2] = cross.out[2] - current[2];
    let extra = (cross.out[1] - current[1]) - differ[1];
    let mut limit = follow.climb_limit;
    if follow.unlimited_once {
        limit = f32::MAX;
        follow.unlimited_once = false;
    }
    if follow.attribute & 2 == 0 {
        limit = -f32::MAX;
    }
    if extra * (1.0 / input.sync_count) < limit {
        differ[1] += extra;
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
        world_position: std::array::from_fn(|lane| current[lane] + differ[lane]),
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
    // USA 2D31BC still calls AllocBuffer(0) for fewer than three words; it
    // returns -1 before Clear (29BA50) and no point is read. An empty request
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
    /// `+0x04`, the `POSVIB_ATTR` word verbatim.
    pub attribute: u32,

    pub count: VibrationCount,

    pub field_0c: f32,

    pub field_10: f32,
    /// `+0x14`, arg 2 verbatim.
    pub field_14: f32,
    /// `+0x18`, arg 3 verbatim.
    pub field_18: f32,
    /// `+0x1C`, arg 4 verbatim.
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
    /// `+0x1C`.
    pub field_1c: f32,
    /// `+0x20`.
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
    let (sine, cosine) = sin_cos(pitch);
    ThrowParams {
        attribute,
        field_08: 0.0,
        field_0c: -1.0,
        field_10,
        field_14: pitch,
        field_18: heading,
        field_1c: sine * magnitude,
        field_20: cosine * magnitude,
        field_24,
    }
}

/// `div.s` for a solve whose divisor can be zero. A quotient the host holds
/// as a normal number is kept as it is; anything else (a zero or exponent-255
/// operand, an overflow, an underflow) is the COP1 divide on the words. That
/// has no Inf or NaN: a zero divisor, 0/0 included, gives +/-Fmax by the
/// operands' sign product, and an exponent-255 word is an ordinary number.
fn ee_div(a: f32, b: f32) -> f32 {
    let quotient = a / b;
    if quotient.is_normal() {
        quotient
    } else {
        crate::camera_runtime::r5900::div_register(a, b)
    }
}

/// `mul.s` for a product that can leave the host's finite range. A product
/// the host holds as a normal number is kept as it is; anything else is the
/// COP1 multiply on the words, which clamps at +/-Fmax (held as `f32::MAX`)
/// and flushes an underflow to signed zero.
fn ee_mul(a: f32, b: f32) -> f32 {
    let product = a * b;
    if product.is_normal() {
        product
    } else {
        ee_finite(crate::camera_runtime::r5900::mul_register(a, b))
    }
}

/// `sub.s` under the same rule as [`ee_mul`]: COP1 subtracts by adding the
/// negated word.
fn ee_sub(a: f32, b: f32) -> f32 {
    let difference = a - b;
    if difference.is_normal() {
        difference
    } else {
        ee_finite(crate::camera_runtime::r5900::add_register(a, -b))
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

/// CThrowVector::SetParam 2BEDC0, the CVector overload. None of its four
/// div.s (2BEEB4, 2BEF1C, 2BEF48 and the shared 2BEF50) tests its divisor and
/// sqrt.s 2BEF04 does not test its operand: a jump straight up or down, or a
/// zero speed, leaves Fmax words where the host would store Inf or NaN.
pub fn throw_set_param_to_point(
    attribute: u32,
    target: [f32; 3],
    solve_from_speed: bool,
    speed: f32,
    rise: f32,
    field_24: f32,
) -> ThrowParams {
    let horizontal = length3([target[0], 0.0, target[2]]);
    let heading = if target[2] == 0.0 {
        target[0].atan2(0.0)
    } else {
        target[0].atan2(target[2])
    };
    let speed = speed.abs();
    let height = target[1];
    let (field_1c, field_20);
    if solve_from_speed {
        let along = rise * horizontal;
        let along = horizontal * along;
        let square = -speed * speed;
        field_20 = speed;
        // 2BEF48: div.s by speed * horizontal.
        field_1c = ee_div(height * square + 0.5 * along, speed * horizontal);
    } else if height == 0.0 {
        // 2BEEB4: div.s by 2.0 * speed.
        field_20 = ee_div(rise * horizontal, 2.0 * speed);
        field_1c = speed;
    } else {
        let along = rise * horizontal;
        let along = horizontal * along;
        let half = 0.5 * along;
        let four = 4.0 * height;
        let discriminant = four * -half;
        let linear = speed * horizontal;
        // 2BEF04: sqrt.s of a negative operand (a height the speed cannot
        // reach) is the root of its magnitude, not NaN.
        let root = (linear * linear - discriminant).abs().sqrt();
        // 2BEF1C: div.s by 2.0 * height.
        field_20 = ee_div(-linear + root, 2.0 * height);
        field_1c = speed;
    }
    ThrowParams {
        attribute,
        field_08: 0.0,
        // 2BEF50: div.s by the [+0x20] word itself, so horizontal / Fmax
        // underflows to zero; the stores hold Fmax as f32::MAX.
        field_0c: ee_finite(ee_div(horizontal, field_20)),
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
    /// `+0x30`, argument 3.
    pub field_30: f32,
    /// `+0x34`, argument 4.
    pub field_34: f32,

    pub field_38: f32,
    /// `+0x3C`, argument 2.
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
    /// `+0x130`, `pi`.
    pub angle_x: f32,
    /// `+0x134`, `pi`.
    pub angle_y: f32,
    /// `+0x138`, `0.05`.
    pub rate_a: f32,
    /// `+0x13C`, `0.05`.
    pub rate_b: f32,
    /// `+0x140`, `-1.0`.
    pub limit_a: f32,
    /// `+0x144`, `0.1`.
    pub speed_a: f32,
    /// `+0x148`, `0.1`.
    pub speed_b: f32,
    /// `+0x14C`, `-1.0`.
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

pub fn throw_heading(look: [f32; 4]) -> f32 {
    if look[2] == 0.0 {
        look[0].atan2(look[1])
    } else {
        look[0].atan2(look[2])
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

    /// `[+0x44]`.
    pub fn vibration(&self) -> Option<VibrationParams> {
        self.vibration
    }

    pub fn throw(&self) -> Option<ThrowParams> {
        self.throw
    }

    /// `[+0x4C]`.
    pub fn straight(&self) -> Option<StraightParams> {
        self.straight
    }

    /// `[+0x50]`.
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
    let square = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
    if !square.is_finite() || square <= 0.0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the rotate post-process quaternion has no length",
        ));
    }
    let scale = 1.0 / square.sqrt();
    Ok([q[0] * scale, q[1] * scale, q[2] * scale, q[3] * scale])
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
