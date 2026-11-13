//! Character fall control: retained state and ordered calculations.
//!
//! Operation order is kept exactly, and raw quad lanes preserve the selector
//! byte aliased into the inertia quad's w lane. Every FPU and VU0 operation is
//! the EE's own (see [`ee`]): stored words never become IEEE infinities or
//! NaNs, and every loop runs its full count.
use crate::animation_driver::MotionSpeedState;
use std::io;

const ONE: u32 = 0x3f80_0000;
const DT: f32 = f32::from_bits(0x3991_a2b4);
/// Gravity acceleration; nothing changes it at run time.
const GRAVITY: f32 = f32::from_bits(0x4475_2a8f);
const DRAG: f32 = f32::from_bits(0x3e42_8f5c);
const DAMP: f32 = f32::from_bits(0x3f3d_70a4);
const MIN_SPEED: f32 = f32::from_bits(0x3d4c_cccd);
pub const DEFINED_ACCUMULATED: u8 = 1;
pub const DEFINED_JUMP_SPEED: u8 = 2;
pub const DEFINED_JUMP_TERM: u8 = 4;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NativeQuad(pub [u32; 4]);
impl NativeQuad {
    pub const ZERO: Self = Self([0; 4]);
    pub const IDENTITY: Self = Self([0, 0, 0, ONE]);
    pub fn from_f32(values: [f32; 4]) -> Self {
        Self(values.map(f32::to_bits))
    }
    pub fn to_f32(self) -> [f32; 4] {
        self.0.map(f32::from_bits)
    }
    pub fn xyz(self) -> [f32; 3] {
        let v = self.to_f32();
        [v[0], v[1], v[2]]
    }
    pub fn lane(self, lane: usize) -> f32 {
        f32::from_bits(self.0[lane])
    }
    pub fn set_lane(&mut self, lane: usize, value: f32) {
        self.0[lane] = value.to_bits();
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FallCross {
    pub out: NativeQuad,
    pub accepted: bool,
    pub selector: u8,
}
/// Queries mutate only the caller's transaction shadow. An error never commits it.
pub trait FallQueries {
    fn height(&mut self, point: NativeQuad) -> io::Result<f32>;
    fn cross(&mut self, selector: u32, from: NativeQuad, to: NativeQuad) -> io::Result<FallCross>;
}
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RigidHandlerFrame {
    pub position: NativeQuad,
    pub yaw: f32,
    pub world_to_local: crate::dynamics::Matrix,
}
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CollisionFallView {
    pub attribute: u32,
    pub group: u8,
    pub climb_limit: f32,
    pub last_height: f32,
    pub unlimited_once: bool,
    pub previous_velocity: NativeQuad,
}
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FallContext {
    pub main_counter: f32,
    pub handler: Option<RigidHandlerFrame>,
    pub character_flags08: u32,
    pub character_flags0c: u32,
    /// The character hangs from a bone parent (not a background attachment).
    pub blocking_owner_present: bool,
    pub collision: Option<CollisionFallView>,
    pub motion_speed: MotionSpeedState,
}
impl FallContext {
    fn position(&self) -> NativeQuad {
        self.handler.map_or(NativeQuad::ZERO, |h| h.position)
    }
    fn follows_landscape(&self) -> bool {
        self.character_flags08 & (1 << 19) != 0
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AutomaticMotion {
    pub kind: u8,
    /// The active motion set's attribute bit 0 (not the HFAS flags); `None`
    /// when the set has no attribute.
    pub clip7: Option<bool>,
}
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MotionGroupRequest {
    pub motion: u8,
    pub group: u8,
    pub priority: u8,
    pub speed: f32,
    pub flags: u8,
}
impl MotionGroupRequest {
    fn automatic_fall() -> Self {
        Self {
            motion: 3,
            group: 0,
            priority: 8,
            speed: 1.0,
            flags: 0x16,
        }
    }
}

/// Every field that can affect a later fall-control run is retained.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FallController {
    pub output: NativeQuad,
    pub inertia: NativeQuad,
    pub parameter: NativeQuad,
    pub accumulated: NativeQuad,
    pub velocity: NativeQuad,
    pub clock_bits: u32,
    pub duration_bits: [u32; 4],
    pub jump_speed_bits: u32,
    pub jump_term_bits: u32,
    pub gravity_scale_bits: u32,
    pub drag_scale_bits: u32,
    pub section: u8,
    pub flags: u8,
    /// Fresh storage leaves the accumulated and jump fields undefined. Their
    /// canonical zero storage is distinguished from later writes.
    pub definition_mask: u8,
}
impl Default for FallController {
    fn default() -> Self {
        Self::fresh()
    }
}
impl FallController {
    pub fn fresh() -> Self {
        Self {
            output: NativeQuad::IDENTITY,
            inertia: NativeQuad::IDENTITY,
            parameter: NativeQuad([0, 0, 0, (-1.0_f32).to_bits()]),
            accumulated: NativeQuad::IDENTITY,
            velocity: NativeQuad::IDENTITY,
            clock_bits: 0,
            duration_bits: [(-1.0_f32).to_bits(); 4],
            jump_speed_bits: 0,
            jump_term_bits: 0,
            gravity_scale_bits: ONE,
            drag_scale_bits: ONE,
            section: 0,
            flags: 0,
            definition_mask: 0,
        }
    }
    pub fn clock(&self) -> f32 {
        f32::from_bits(self.clock_bits)
    }
    pub fn durations(&self) -> [f32; 4] {
        self.duration_bits.map(f32::from_bits)
    }
    pub fn jump_speed(&self) -> f32 {
        f32::from_bits(self.jump_speed_bits)
    }
    pub fn jump_term(&self) -> f32 {
        f32::from_bits(self.jump_term_bits)
    }
    pub fn selector(&self) -> u8 {
        self.inertia.0[3] as u8
    }
    pub fn set_selector(&mut self, selector: u8) {
        self.inertia.0[3] = (self.inertia.0[3] & !0xff) | u32::from(selector);
    }
    pub fn set_jump_speed(&mut self, speed: f32) {
        self.jump_speed_bits = speed.to_bits();
        self.definition_mask |= DEFINED_JUMP_SPEED;
    }
    pub fn destructor_character_bits(bits: &mut u32) {
        *bits &= !((1 << 0) | (1 << 5));
    }
    pub fn clear(&mut self, context: &mut FallContext) {
        self.output = NativeQuad::IDENTITY;
        self.inertia = NativeQuad::IDENTITY;
        self.parameter = NativeQuad([0, 0, 0, (-1.0_f32).to_bits()]);
        self.velocity = NativeQuad::IDENTITY;
        self.clock_bits = 0;
        self.duration_bits = [(-1.0_f32).to_bits(); 4];
        self.section = 0;
        self.flags = 0;
        context.motion_speed.fall = 0.0;
        Self::destructor_character_bits(&mut context.character_flags0c);
    }
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        for q in [
            self.output,
            self.inertia,
            self.parameter,
            self.accumulated,
            self.velocity,
        ] {
            for lane in q.0 {
                word(lane);
            }
        }
        word(self.clock_bits);
        for lane in self.duration_bits {
            word(lane);
        }
        word(self.jump_speed_bits);
        word(self.jump_term_bits);
        word(self.gravity_scale_bits);
        word(self.drag_scale_bits);
        word(u32::from(self.section));
        word(u32::from(self.flags));
        word(u32::from(self.definition_mask));
    }
    /// The polar overload. Unlike vector inertia, this retains the launch
    /// parameters, divides by the weight and has a zero-weight gate.
    pub fn set_polar_inertia(
        &mut self,
        magnitude: f32,
        pitch: f32,
        yaw: f32,
        bounce: bool,
    ) -> io::Result<()> {
        // The weight is the gravity scale (an action can set it to 0); the
        // drag scale is separate.
        let weight = f32::from_bits(self.gravity_scale_bits);
        if ee::eq(0.0, weight) {
            self.flags |= 16;
            return Ok(());
        }
        self.flags &= !16;
        self.parameter = NativeQuad::from_f32([pitch, yaw, 0.0, magnitude]);
        // Rotate [0,0,magnitude,1] about X by -pitch, then about Y by yaw,
        // each lane a multiply-add pair. Negative Y is upward: a negative
        // launch pitch stays negative.
        let [pitch_cos, pitch_sin] = crate::particles::math::fast_sincos(ee::mul(pitch, -1.0));
        let y = ee::add(
            ee::mul(0.0, pitch_cos),
            ee::mul(magnitude, ee::neg(pitch_sin)),
        );
        let z = ee::add(ee::mul(0.0, pitch_sin), ee::mul(magnitude, pitch_cos));
        let [yaw_cos, yaw_sin] = crate::particles::math::fast_sincos(yaw);
        let x = ee::add(ee::mul(0.0, yaw_cos), ee::mul(z, yaw_sin));
        let z = ee::add(ee::mul(0.0, ee::neg(yaw_sin)), ee::mul(z, yaw_cos));
        // All four lanes, w included, times 1/weight.
        let inverse = ee::div(1.0, weight);
        self.inertia = NativeQuad::from_f32([x, y, z, 1.0].map(|lane| ee::mul(lane, inverse)));
        self.flags = (self.flags & !4) | 8 | if bounce { 4 } else { 0 };
        Ok(())
    }
    /// Vector inertia writes all lanes before the optional rotation by the
    /// handler's yaw (zero without a handler), each lane a multiply-add pair.
    pub fn set_inertia(
        &mut self,
        vector: NativeQuad,
        rotate: bool,
        bounce: bool,
        context: &FallContext,
    ) -> io::Result<()> {
        let mut vector = vector;
        if rotate {
            let yaw = context.handler.map_or(0.0, |h| h.yaw);
            let [cos, sin] = crate::particles::math::fast_sincos(yaw);
            let v = vector.to_f32();
            vector.set_lane(0, ee::add(ee::mul(v[0], cos), ee::mul(v[2], sin)));
            vector.set_lane(2, ee::add(ee::mul(v[0], ee::neg(sin)), ee::mul(v[2], cos)));
            self.parameter = NativeQuad::from_f32([0.0, yaw, 0.0, 1.0]);
        } else {
            self.parameter.set_lane(3, -1.0);
        }
        self.inertia = vector;
        self.flags = (self.flags & !4) | if bounce { 4 } else { 0 };
        self.flags |= 8;
        Ok(())
    }
    /// Start builds [live main counter, authored words 1..4].
    pub fn start(
        &mut self,
        params: Option<[f32; 4]>,
        context: &mut FallContext,
        queries: &mut dyn FallQueries,
    ) -> io::Result<()> {
        if context.blocking_owner_present {
            return Ok(());
        }
        if self.flags & 16 != 0 {
            self.flags &= !16;
            return Ok(());
        }
        let mut times = [0.0; 5];
        if let Some(params) = params {
            // These raw words are copied before the arm gate, and not compared
            // or subtracted until the nonzero-Y branch.
            times[0] = context.main_counter;
            times[1..].copy_from_slice(&params);
        }
        if self.flags & 8 == 0 {
            return Ok(());
        }
        self.flags &= !8;
        self.flags = (self.flags & !2) | ((self.flags & 4) >> 1);
        self.velocity = self.inertia; // BEFORE the selector low-byte alias is written.
        // A nonzero velocity Y sets the selector and section durations.
        if !ee::eq(0.0, self.velocity.lane(1)) {
            self.set_selector(context.collision.map_or(0, |c| c.group));
            if params.is_some() {
                // Each duration is the next time less this one, or -1.
                for index in 0..4 {
                    if ee::lt(times[index], times[index + 1]) {
                        self.duration_bits[index] =
                            ee::sub(times[index + 1], times[index]).to_bits();
                    } else {
                        self.duration_bits[index] = (-1.0_f32).to_bits();
                        self.flags &= !2;
                    }
                }
            } else {
                self.duration_bits = [(-1.0_f32).to_bits(); 4];
            }
            // Velocity Y <= 0 (upward or still) starts section 2, else 3.
            let section = if ee::le(self.velocity.lane(1), 0.0) {
                2
            } else {
                3
            };
            self.change_section(section, context, queries)?;
            if let Some(collision) = &mut context.collision {
                collision.climb_limit = 0.0;
            }
        }
        self.accumulated = NativeQuad::IDENTITY;
        self.definition_mask |= DEFINED_ACCUMULATED;
        self.clock_bits = 0;
        Ok(())
    }
    pub fn change_section(
        &mut self,
        section: u8,
        context: &mut FallContext,
        queries: &mut dyn FallQueries,
    ) -> io::Result<()> {
        let old = self.section;
        self.section = section; // Published before `calculate_anim_speed`.
        context.motion_speed.fall = self.calculate_anim_speed(section, context, queries)?;
        if section == 0 || ((2..=6).contains(&old) && (10..=12).contains(&section)) {
            self.velocity = NativeQuad::IDENTITY;
            self.output = NativeQuad::IDENTITY;
            context.motion_speed.restore = 1.0;
            if let Some(collision) = &mut context.collision {
                collision.climb_limit = 100.0;
            }
        }
        context.character_flags0c = (context.character_flags0c & !((1 << 0) | (1 << 5)))
            | if (2..=6).contains(&section) { 1 } else { 0 }
            | if (10..=12).contains(&section) {
                1 << 5
            } else {
                0
            };
        Ok(())
    }
    fn calculate_anim_speed(
        &mut self,
        section: u8,
        context: &FallContext,
        queries: &mut dyn FallQueries,
    ) -> io::Result<f32> {
        if (2..=6).contains(&section) {
            let duration = if section == 6 {
                self.jump_speed()
            } else {
                f32::from_bits(self.duration_bits[usize::from(section - 2)])
            };
            // A negative duration gives no speed.
            if !ee::le(0.0, duration) {
                return Ok(0.0);
            }
            if matches!(section, 2 | 4) {
                let count = self.progress_to_over(context, false, 0.0, queries)?;
                return Ok(ee::div(duration, count));
            }
            if matches!(section, 3 | 5) {
                let height = queries.height(context.position())?;
                let count = self.progress_to_over(context, true, height, queries)?;
                return Ok(ee::div(duration, count));
            }
            return Ok(0.0);
        }
        // Only section 12 with a positive jump speed has a speed.
        if section != 12 || !ee::lt(0.0, self.jump_speed()) {
            return Ok(0.0);
        }
        let point = context.position();
        let height = queries.height(point)?;
        let distance = ee::sub(height, point.lane(1));
        if ee::lt(distance, 0.0) {
            self.jump_term_bits = 0;
            self.definition_mask |= DEFINED_JUMP_TERM;
            return Ok(0.0);
        }
        let speed = ee::div(self.jump_speed(), ee::div(distance, 3.0));
        if ee::lt(1.5, speed) {
            self.jump_term_bits = ee::div(distance, ee::div(self.jump_speed(), 1.5)).to_bits();
            self.definition_mask |= DEFINED_JUMP_TERM;
            Ok(1.5)
        } else {
            // The uncapped term is the 3.0 divisor: an uncapped jump descends
            // three units per sync.
            self.jump_term_bits = 3.0f32.to_bits();
            self.definition_mask |= DEFINED_JUMP_TERM;
            Ok(speed)
        }
    }
    /// Counts the steps until the fall passes its target. The loop runs every
    /// step; only a state that provably repeats, and so would never return, is
    /// refused.
    fn progress_to_over(
        &self,
        context: &FallContext,
        position_end: bool,
        threshold: f32,
        queries: &mut dyn FallQueries,
    ) -> io::Result<f32> {
        let mut position = context.position();
        let mut velocity = self.velocity;
        let mut selector = self.selector();
        let follows = context.follows_landscape();
        let mut target = if follows { threshold } else { 0.0 };
        // The step count is a 32-bit word.
        let mut count = 0u32;
        // Everything the exit test depends on. A velocity exit (zero target,
        // never rewritten) depends on the velocity alone; without landscape
        // follow, X/Z and the selector feed no query, so only Y carries over.
        let state = |position: NativeQuad, velocity: NativeQuad, target: f32, selector: u8| {
            let position = match (position_end, follows) {
                (false, _) => [0; 4],
                (true, false) => [0, position.0[1], 0, 0],
                (true, true) => position.0,
            };
            let query = if position_end && follows {
                (target.to_bits(), selector)
            } else {
                (0, 0)
            };
            (position, velocity.0, query)
        };
        // Brent's cycle search: a repeat before the exit test passes means
        // the loop never ends.
        let mut saved = state(position, velocity, target, selector);
        let (mut power, mut length) = (1u64, 0u64);
        while ee::lt(
            if position_end {
                position.lane(1)
            } else {
                velocity.lane(1)
            },
            target,
        ) {
            let old = position;
            let (p, v) = (position.to_f32(), velocity.to_f32());
            position = NativeQuad([
                ee::add(p[0], v[0]).to_bits(),
                ee::add(p[1], v[1]).to_bits(),
                ee::add(p[2], v[2]).to_bits(),
                velocity.0[3],
            ]);
            self.progress_one(&mut velocity, false);
            if follows {
                let result = queries.cross(u32::from(selector) | 0x400, old, position)?;
                if result.accepted {
                    position.0[0] = result.out.0[0];
                    position.0[2] = result.out.0[2];
                    // The target is the threshold, not the simulated position
                    // Y; a zero target stays zero.
                    if !ee::eq(0.0, target) {
                        target = result.out.lane(1);
                    }
                }
                selector = result.selector; // Reload the selector even after rejection.
            }
            // The no-follow path reads undefined local X/Z and selector.
            // Only the returned vertical step count escapes this routine;
            // canonical unused coordinates do not invent a terrain query.
            count = count.wrapping_add(1);
            let current = state(position, velocity, target, selector);
            if current == saved {
                return Err(unsupported(
                    "fall prediction repeats its state before reaching the target: the game's prediction loop never ends",
                ));
            }
            length += 1;
            if length == power {
                saved = current;
                power *= 2;
                length = 0;
            }
        }
        // Zero reads as one; a negative word converts unsigned, as
        // (n>>1 | n&1) doubled.
        let count = count.max(1);
        Ok(if (count as i32) >= 0 {
            ee::cvt_s_w(count as i32)
        } else {
            let half = ee::cvt_s_w(((count >> 1) | (count & 1)) as i32);
            ee::add(half, half)
        })
    }
    /// One velocity step. Both squared lengths are VU0 (x*x+y*y)+z*z; the
    /// length is VSQRT.
    fn progress_one(&self, velocity: &mut NativeQuad, damping: bool) {
        let mut v = velocity.to_f32();
        if damping {
            v[0] = ee::mul(v[0], DAMP);
            v[2] = ee::mul(v[2], DAMP);
        } else {
            v[1] = ee::add(v[1], ee::mul(2.0, ee::mul(DT, GRAVITY)));
        }
        // max(1 - DT*(DRAG*(drag scale*norm2)), 0).
        let drag_scale = f32::from_bits(self.drag_scale_bits);
        let drag = ee::mul(DT, ee::mul(DRAG, ee::mul(drag_scale, ee::length2(v))));
        let factor = ee::max(ee::sub(1.0, drag), 0.0);
        for lane in &mut v {
            *lane = ee::mul(*lane, factor);
        }
        if ee::lt(ee::vsqrt(ee::length2(v)), MIN_SPEED) {
            v[0] = 0.0;
            v[2] = 0.0;
        }
        *velocity = NativeQuad::from_f32(v);
    }
    /// Process remains independent of the character move's ordinary section
    /// and state.
    pub fn process(
        &mut self,
        sync: f32,
        context: &mut FallContext,
        queries: &mut dyn FallQueries,
    ) -> io::Result<()> {
        if self.flags & 32 != 0 {
            return Ok(());
        }
        // The clock advances by the sync count; output is zeroed.
        self.clock_bits = ee::add(self.clock(), sync).to_bits();
        self.output = NativeQuad::ZERO;
        let old = self.accumulated;
        // The step count truncates and saturates (cvt.w.s); every step runs.
        let steps = ee::cvt_w_s(self.clock());
        for _ in 0..steps.max(0) {
            let (p, v) = (self.accumulated.to_f32(), self.velocity.to_f32());
            self.accumulated = NativeQuad([
                ee::add(p[0], v[0]).to_bits(),
                ee::add(p[1], v[1]).to_bits(),
                ee::add(p[2], v[2]).to_bits(),
                self.velocity.0[3],
            ]);
            let damping = !(2..=6).contains(&self.section) || self.flags & 1 != 0;
            let mut velocity = self.velocity;
            self.progress_one(&mut velocity, damping);
            self.velocity = velocity;
            self.clock_bits = ee::sub(self.clock(), 1.0).to_bits();
        }
        let p = self.accumulated.to_f32();
        let previous = old.to_f32();
        self.output = NativeQuad::from_f32([
            ee::sub(p[0], previous[0]),
            ee::sub(p[1], previous[1]),
            ee::sub(p[2], previous[2]),
            1.0,
        ]);
        // Once velocity Y is no longer upward, sections 2 and 4 move on.
        if self.section == 2 && ee::le(0.0, self.velocity.lane(1)) {
            self.change_section(3, context, queries)?;
        } else if self.section == 4 && ee::le(0.0, self.velocity.lane(1)) {
            self.change_section(5, context, queries)?;
        }
        if self.section == 12 {
            // Output Y += jump term * sync count.
            self.output.set_lane(
                1,
                ee::add(self.output.lane(1), ee::mul(self.jump_term(), sync)),
            );
        }
        Ok(())
    }
    /// Option tail, consuming the previous completed collision run's state.
    pub fn check_start(
        &mut self,
        context: &mut FallContext,
        motion: AutomaticMotion,
        queries: &mut dyn FallQueries,
    ) -> io::Result<Option<MotionGroupRequest>> {
        self.check_start_with_motion(context, &mut || Ok(motion), queries)
    }
    pub fn check_start_with_motion(
        &mut self,
        context: &mut FallContext,
        motion: &mut dyn FnMut() -> io::Result<AutomaticMotion>,
        queries: &mut dyn FallQueries,
    ) -> io::Result<Option<MotionGroupRequest>> {
        self.flags &= !1;
        if context.blocking_owner_present || context.character_flags0c & (1 << 10) != 0 {
            return Ok(None);
        }
        let Some(collision) = context.collision else {
            return Ok(None);
        };
        if collision.unlimited_once {
            return Ok(None);
        }
        let y = context.position().lane(1);
        // Height above the surface: none at the -10000000 no-surface mark, or
        // the negated Y of a negative unfollowed position.
        let height = if context.follows_landscape() {
            if ee::eq(f32::from_bits(0xcb18_9680), collision.last_height) {
                return Ok(None);
            }
            ee::sub(collision.last_height, y)
        } else if ee::lt(y, 0.0) {
            ee::neg(y)
        } else {
            0.0
        };
        if self.section == 10 && (ee::lt(5.0, height) || !context.follows_landscape()) {
            self.change_section(11, context, queries)?;
        }
        if ee::lt(height, f32::from_bits(0x3dcc_cccd)) {
            if matches!(self.section, 3 | 5) {
                self.velocity
                    .set_lane(0, ee::mul(self.velocity.lane(0), 0.5));
                self.velocity
                    .set_lane(2, ee::mul(self.velocity.lane(2), 0.5));
                if self.section == 3 && self.flags & 2 != 0 {
                    self.velocity
                        .set_lane(1, ee::mul(self.velocity.lane(1), -0.5));
                    self.change_section(4, context, queries)?;
                } else {
                    self.change_section(0, context, queries)?;
                }
                self.flags |= 1;
            } else if self.section == 12 {
                self.change_section(0, context, queries)?;
                if let Some(c) = &mut context.collision {
                    c.attribute |= 2;
                }
            }
        }
        // Collision is reloaded after the landing/section reset above.
        let collision = context.collision.expect("admitted collision retained");
        if !ee::lt(collision.climb_limit, height)
            || self.section != 0
            || collision.attribute & 2 == 0
        {
            return Ok(None);
        }
        let motion = motion()?;
        let mut request = None;
        if motion.kind == 3 {
            if self.flags & 8 == 0 {
                // The previous collision velocity; past length 15, XYZ is
                // scaled by rsqrt.s of (x*x+y*y)+z*z, then all four lanes, w
                // included, are multiplied by 15.
                let mut v = collision.previous_velocity.to_f32();
                if ee::lt(15.0, ee::vsqrt(ee::length2(v))) {
                    let inverse = ee::rsqrt(1.0, ee::length2(v));
                    for lane in &mut v[..3] {
                        *lane = ee::mul(*lane, inverse);
                    }
                    for lane in &mut v {
                        *lane = ee::mul(*lane, 15.0);
                    }
                }
                self.set_inertia(NativeQuad::from_f32(v), false, false, context)?;
                // Then the active motion set's attribute decides.
                let present = motion.clip7.ok_or_else(|| unattached_motion_attribute(3))?;
                if present {
                    self.change_section(0, context, queries)?;
                    request = Some(MotionGroupRequest::automatic_fall());
                } else {
                    self.start(None, context, queries)?;
                }
            }
        } else {
            let present = if motion.kind == 1 {
                Some(motion.clip7.ok_or_else(|| unattached_motion_attribute(1))?)
            } else {
                None
            };
            if present == Some(true) {
                request = Some(MotionGroupRequest::automatic_fall());
            }
            self.set_inertia(
                NativeQuad::from_f32([0.0, -7.0, 5.0, 1.0]),
                true,
                false,
                context,
            )?;
            if present != Some(true) {
                self.start(None, context, queries)?;
            }
        }
        if let Some(c) = &mut context.collision {
            c.climb_limit = 0.0;
        }
        Ok(request)
    }
}
fn unsupported(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, reason)
}
/// A motion set gets its attribute only when kind 1/3 animation data is
/// attached; a set that never had one holds a null attribute, and reading it
/// has no defined result, so it is an error.
fn unattached_motion_attribute(kind: u8) -> io::Error {
    unsupported(&format!(
        "automatic kind{kind} fall reads address 8: its active set slot never attached a motion attribute"
    ))
}

/// R5900 COP1 on stored words, also used for the VU0 macro lanes Fall runs:
/// no Inf or NaN, an exponent-255 word is an ordinary number, a denormal
/// operand reads as signed zero, and results clamp to +/-0x7FFFFFFF. The
/// arithmetic is `camera_runtime::r5900`'s register forms; compares and
/// `max.s` are added here.
///
/// Rounding: `add.s`, `sub.s`, `mul.s` truncate; `div.s` and `sqrt.s` round
/// to nearest; `rsqrt.s` truncates both its root and its divide. The VU0
/// macro VDIV, VSQRT and VRSQRT use the truncating model ([`vdiv`],
/// [`vsqrt`], [`vrsqrt`]).
pub(crate) mod ee {
    use crate::camera_runtime::r5900;

    pub(crate) fn add(a: f32, b: f32) -> f32 {
        r5900::add_register(a, b)
    }
    pub(crate) fn sub(a: f32, b: f32) -> f32 {
        r5900::add_register(a, neg(b))
    }
    pub(crate) fn mul(a: f32, b: f32) -> f32 {
        r5900::mul_register(a, b)
    }
    /// `div.s`: rounded to nearest (`r5900::div_register`).
    pub(crate) fn div(a: f32, b: f32) -> f32 {
        r5900::div_register(a, b)
    }
    /// VU0 VDIV: `crate::vu0::div` (truncated, a zero divisor +/-Fmax).
    pub(crate) fn vdiv(a: f32, b: f32) -> f32 {
        crate::vu0::div(a, b)
    }
    /// `neg.s` flips the sign bit.
    pub(crate) fn neg(a: f32) -> f32 {
        f32::from_bits(a.to_bits() ^ 0x8000_0000)
    }
    /// The word's EE value (`f64` holds 1.f x 2^128).
    fn value(a: f32) -> f64 {
        let bits = r5900::operand(a).to_bits();
        let exponent = ((bits >> 23) & 0xff) as i32;
        let magnitude = if exponent == 0 {
            0.0
        } else {
            f64::from((bits & 0x7f_ffff) | 0x80_0000) * 2f64.powi(exponent - 150)
        };
        if bits & 0x8000_0000 != 0 {
            -magnitude
        } else {
            magnitude
        }
    }
    /// `c.lt.s`: every word is ordered by its value.
    pub(crate) fn lt(a: f32, b: f32) -> bool {
        value(a) < value(b)
    }
    /// `c.le.s`.
    pub(crate) fn le(a: f32, b: f32) -> bool {
        value(a) <= value(b)
    }
    /// `c.eq.s`: signed zeros are equal.
    pub(crate) fn eq(a: f32, b: f32) -> bool {
        value(a) == value(b)
    }
    /// `max.s`.
    pub(crate) fn max(a: f32, b: f32) -> f32 {
        if lt(a, b) { b } else { a }
    }
    /// `sqrt.s`: the root of |x| rounded to nearest (`r5900::sqrt_register`).
    pub(crate) fn sqrt(a: f32) -> f32 {
        r5900::sqrt_register(a)
    }
    /// VU0 VSQRT: `crate::vu0::sqrt` (the root of |x| truncated).
    pub(crate) fn vsqrt(a: f32) -> f32 {
        crate::vu0::sqrt(a)
    }
    /// `rsqrt.s fd, fs, ft`: fs / sqrt(ft) with its own truncating root and
    /// truncating divide (`r5900::rsqrt_register`), not the `div.s` mode.
    pub(crate) fn rsqrt(a: f32, b: f32) -> f32 {
        r5900::rsqrt_register(a, b)
    }
    /// VU0 VRSQRT: `crate::vu0::rsqrt` (fs / sqrt(ft), each step truncated).
    pub(crate) fn vrsqrt(a: f32, b: f32) -> f32 {
        crate::vu0::rsqrt(a, b)
    }
    /// The (x*x + y*y) + z*z that both the VU0 (vmul/vadda/vmadd) and the FPU
    /// normalisation (mul/adda/madd) chains form.
    pub(crate) fn length2(v: [f32; 4]) -> f32 {
        add(add(mul(v[0], v[0]), mul(v[1], v[1])), mul(v[2], v[2]))
    }
    pub(crate) fn cvt_s_w(value: i32) -> f32 {
        r5900::cvt_s_w(value)
    }
    pub(crate) fn cvt_w_s(value: f32) -> i32 {
        r5900::cvt_w_s(value)
    }
}

#[cfg(test)]
#[path = "../tests/unit/fall_control/tests.rs"]
mod tests;
