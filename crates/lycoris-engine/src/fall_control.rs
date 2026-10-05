//! Retained USA CCharaMove::FallControl state and ordered calculations.
//!
//! Addresses and operation order are transcribed from SLUS_212.62
//! 002B1BE0..002B30C4. Raw quad lanes preserve the selector alias at +2C.
//! Host f32 arithmetic is an explicit portable arithmetic policy; EE/VU
//! exceptional/denormal behavior is not inferred from the recovered control flow.
use crate::animation_driver::MotionSpeedState;
use std::io;

const ONE: u32 = 0x3f80_0000;
const DT: f32 = f32::from_bits(0x3991_a2b4);
const GRAVITY: f32 = f32::from_bits(0x4475_2a8f);
const DRAG: f32 = f32::from_bits(0x3e42_8f5c);
const DAMP: f32 = f32::from_bits(0x3f3d_70a4);
const MIN_SPEED: f32 = f32::from_bits(0x3d4c_cccd);
pub const MAX_FALL_STEPS: usize = 65_536;
pub const DEFINED_ACCUMULATED: u8 = 1;
pub const DEFINED_JUMP_SPEED: u8 = 2;
pub const DEFINED_JUMP_TERM: u8 = 4;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RigidHandlerFrame {
    pub position: NativeQuad,
    pub yaw: f32,
    pub world_to_local: crate::dynamics::Matrix,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CollisionFallView {
    pub attribute: u32,
    pub group: u8,
    pub climb_limit: f32,
    pub last_height: f32,
    pub unlimited_once: bool,
    pub previous_velocity: NativeQuad,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FallContext {
    pub main_counter: f32,
    pub handler: Option<RigidHandlerFrame>,
    pub character_flags08: u32,
    pub character_flags0c: u32,
    /// USA character+34 is a CharacterBone parent, not a background attachment.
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutomaticMotion {
    pub kind: u8,
    /// CMotionAtrb+8 bit0: actual retained active set member14, not HFAS flags.
    pub clip7: Option<bool>,
}
#[derive(Debug, Clone, Copy, PartialEq)]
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

/// Every field that can affect a later FallControl Run is retained.
#[derive(Debug, Clone, PartialEq, Eq)]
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
    /// Fresh native storage leaves accumulated/jump fields undefined. Their
    /// canonical zero storage is distinguished from subsequent native writers.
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
    /// USA2B2CC0 polar overload. Unlike vector inertia, this retains the
    /// launch parameters, divides by +7C weight and has a zero-weight gate.
    pub fn set_polar_inertia(
        &mut self,
        magnitude: f32,
        pitch: f32,
        yaw: f32,
        bounce: bool,
    ) -> io::Result<()> {
        let weight = f32::from_bits(self.drag_scale_bits);
        if weight == 0.0 {
            self.flags |= 16;
            return Ok(());
        }
        finite(weight, "fall inertia weight")?;
        finite(magnitude, "fall inertia magnitude")?;
        finite(pitch, "fall inertia pitch")?;
        finite(yaw, "fall inertia yaw")?;
        // Rotate [0,0,magnitude,1] about X by -pitch, then about Y by
        // yaw. Native negative Y is upward: an authored negative launch
        // pitch must remain negative after the X rotation.
        let [pitch_cos, pitch_sin] = crate::particles::math::fast_sincos(-pitch);
        let [yaw_cos, yaw_sin] = crate::particles::math::fast_sincos(yaw);
        let z = magnitude * pitch_cos;
        let inverse_weight = 1.0 / weight;
        let vector = NativeQuad::from_f32([
            (z * yaw_sin) * inverse_weight,
            (magnitude * -pitch_sin) * inverse_weight,
            (z * yaw_cos) * inverse_weight,
            inverse_weight,
        ]);
        finite_quad(vector, "fall polar inertia")?;
        self.parameter = NativeQuad::from_f32([pitch, yaw, 0.0, magnitude]);
        self.inertia = vector;
        self.flags = (self.flags & !(4 | 16)) | 8 | if bounce { 4 } else { 0 };
        Ok(())
    }
    /// VectorInertia writes all lanes before optional handler-yaw rotation.
    pub fn set_inertia(
        &mut self,
        vector: NativeQuad,
        rotate: bool,
        bounce: bool,
        context: &FallContext,
    ) -> io::Result<()> {
        finite_quad(vector, "fall inertia")?;
        let mut vector = vector;
        if rotate {
            let yaw = context.handler.map_or(0.0, |h| h.yaw);
            finite(yaw, "fall handler yaw")?;
            let (sin, cos) = yaw.sin_cos();
            let v = vector.to_f32();
            vector.set_lane(0, v[0] * cos + v[2] * sin);
            vector.set_lane(2, v[0] * (-sin) + v[2] * cos);
            self.parameter = NativeQuad::from_f32([0.0, yaw, 0.0, 1.0]);
        } else {
            self.parameter.set_lane(3, -1.0);
        }
        self.inertia = vector;
        self.flags = (self.flags & !4) | if bounce { 4 } else { 0 };
        self.flags |= 8;
        Ok(())
    }
    /// USA Start builds [live main counter, authored words1..4].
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
            // Native loads/copies these raw words before the arm gate. They
            // are not compared or subtracted until the nonzero-Y branch.
            times[0] = context.main_counter;
            times[1..].copy_from_slice(&params);
        }
        if self.flags & 8 == 0 {
            return Ok(());
        }
        self.flags &= !8;
        self.flags = (self.flags & !2) | ((self.flags & 4) >> 1);
        self.velocity = self.inertia; // BEFORE the selector low-byte alias is written.
        if self.velocity.lane(1) != 0.0 {
            self.set_selector(context.collision.map_or(0, |c| c.group));
            if params.is_some() {
                finite(times[0], "fall main animation counter")?;
                for value in times[1..].iter().copied() {
                    finite(value, "fall authored parameter")?;
                }
                for index in 0..4 {
                    if times[index] < times[index + 1] {
                        self.duration_bits[index] = (times[index + 1] - times[index]).to_bits();
                    } else {
                        self.duration_bits[index] = (-1.0_f32).to_bits();
                        self.flags &= !2;
                    }
                }
            } else {
                self.duration_bits = [(-1.0_f32).to_bits(); 4];
            }
            let section = if self.velocity.lane(1) <= 0.0 { 2 } else { 3 };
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
        self.section = section; // Native publishes this before CalculateAnimSpeed.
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
            finite(duration, "fall animation duration")?;
            if duration < 0.0 {
                return Ok(0.0);
            }
            if matches!(section, 2 | 4) {
                let count = self.progress_to_over(context, false, 0.0, queries)?;
                return Ok(duration / count);
            }
            if matches!(section, 3 | 5) {
                let height = queries.height(context.position())?;
                finite(height, "fall predicted height")?;
                let count = self.progress_to_over(context, true, height, queries)?;
                return Ok(duration / count);
            }
            return Ok(0.0);
        }
        if section != 12 || self.jump_speed() <= 0.0 {
            return Ok(0.0);
        }
        finite(self.jump_speed(), "fall jump speed")?;
        let point = context.position();
        let height = queries.height(point)?;
        finite(height, "fall jump height")?;
        let distance = height - point.lane(1);
        if distance < 0.0 {
            self.jump_term_bits = 0;
            self.definition_mask |= DEFINED_JUMP_TERM;
            return Ok(0.0);
        }
        let speed = self.jump_speed() / (distance / 3.0);
        if speed > 1.5 {
            self.jump_term_bits = (distance / (self.jump_speed() / 1.5)).to_bits();
            self.definition_mask |= DEFINED_JUMP_TERM;
            Ok(1.5)
        } else {
            self.jump_term_bits = 0;
            self.definition_mask |= DEFINED_JUMP_TERM;
            Ok(speed)
        }
    }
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
        let mut count = 0usize;
        while if position_end {
            position.lane(1) < target
        } else {
            velocity.lane(1) < target
        } {
            if count == MAX_FALL_STEPS {
                return Err(unsupported(
                    "fall prediction exceeds the qualified discrete-step budget",
                ));
            }
            let old = position;
            let p = position.to_f32();
            let v = velocity.to_f32();
            position = NativeQuad::from_f32([p[0] + v[0], p[1] + v[1], p[2] + v[2], v[3]]);
            self.progress_one(&mut velocity, false)?;
            if follows {
                let result = queries.cross(u32::from(selector) | 0x400, old, position)?;
                if result.accepted {
                    position.0[0] = result.out.0[0];
                    position.0[2] = result.out.0[2];
                    // f20 is the threshold, not the simulated position Y.
                    if target != 0.0 {
                        target = result.out.lane(1);
                    }
                }
                selector = result.selector; // Reload native1433 even after rejection.
            }
            // The native no-follow path reads undefined local X/Z and1433.
            // Only the returned vertical step count escapes this routine;
            // canonical unused coordinates do not invent a terrain query.
            count += 1;
            finite(position.lane(1), "fall prediction position")?;
            finite(velocity.lane(1), "fall prediction velocity")?;
        }
        Ok(count.max(1) as f32)
    }
    fn progress_one(&self, velocity: &mut NativeQuad, damping: bool) -> io::Result<()> {
        let mut v = velocity.to_f32();
        if damping {
            v[0] *= DAMP;
            v[2] *= DAMP;
        } else {
            v[1] += 2.0 * (DT * GRAVITY);
        }
        let norm2 = (v[0] * v[0] + v[1] * v[1]) + v[2] * v[2];
        let drag_scale = f32::from_bits(self.drag_scale_bits);
        finite(drag_scale, "fall drag scale")?;
        let factor = (1.0 - DT * (DRAG * (drag_scale * norm2))).max(0.0);
        for lane in &mut v {
            *lane *= factor;
        }
        let length = ((v[0] * v[0] + v[1] * v[1]) + v[2] * v[2]).sqrt();
        if length < MIN_SPEED {
            v[0] = 0.0;
            v[2] = 0.0;
        }
        let quad = NativeQuad::from_f32(v);
        finite_quad(quad, "fall progressed velocity")?;
        *velocity = quad;
        Ok(())
    }
    /// Process remains independent of CharacterMove's ordinary section/state.
    pub fn process(
        &mut self,
        sync: f32,
        context: &mut FallContext,
        queries: &mut dyn FallQueries,
    ) -> io::Result<()> {
        if self.flags & 32 != 0 {
            return Ok(());
        }
        finite(sync, "fall sync")?;
        let clock = self.clock() + sync;
        finite(clock, "fall clock")?;
        self.clock_bits = clock.to_bits();
        self.output = NativeQuad::IDENTITY;
        let old = self.accumulated;
        // Sony EE CVT.W.S explicitly rounds toward zero, independently of FCSR.
        // Rust's finite saturating cast supplies the same signed range endpoints.
        let steps = (clock as i32).max(0) as usize;
        if steps > MAX_FALL_STEPS {
            return Err(unsupported(
                "fall process exceeds the qualified discrete-step budget",
            ));
        }
        for _ in 0..steps {
            let p = self.accumulated.to_f32();
            let v = self.velocity.to_f32();
            self.accumulated = NativeQuad::from_f32([p[0] + v[0], p[1] + v[1], p[2] + v[2], v[3]]);
            let damping = !(2..=6).contains(&self.section) || self.flags & 1 != 0;
            let mut velocity = self.velocity;
            self.progress_one(&mut velocity, damping)?;
            self.velocity = velocity;
            self.clock_bits = (self.clock() - 1.0).to_bits();
        }
        let p = self.accumulated.to_f32();
        let previous = old.to_f32();
        self.output = NativeQuad::from_f32([
            p[0] - previous[0],
            p[1] - previous[1],
            p[2] - previous[2],
            1.0,
        ]);
        if self.section == 2 && self.velocity.lane(1) >= 0.0 {
            self.change_section(3, context, queries)?;
        } else if self.section == 4 && self.velocity.lane(1) >= 0.0 {
            self.change_section(5, context, queries)?;
        }
        if self.section == 12 {
            finite(self.jump_term(), "fall jump term")?;
            self.output
                .set_lane(1, self.output.lane(1) + self.jump_term() * sync);
        }
        finite_quad(self.output, "fall output")?;
        Ok(())
    }
    /// Option tail, consuming the PREVIOUS completed CollisionRunField state.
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
        let height = if context.follows_landscape() {
            if collision.last_height.to_bits() == 0xcb18_9680 {
                return Ok(None);
            }
            collision.last_height - y
        } else {
            if y < 0.0 { -y } else { 0.0 }
        };
        finite(height, "fall option height")?;
        if self.section == 10 && (height > 5.0 || !context.follows_landscape()) {
            self.change_section(11, context, queries)?;
        }
        if height < f32::from_bits(0x3dcc_cccd) {
            if matches!(self.section, 3 | 5) {
                self.velocity.set_lane(0, self.velocity.lane(0) * 0.5);
                self.velocity.set_lane(2, self.velocity.lane(2) * 0.5);
                if self.section == 3 && self.flags & 2 != 0 {
                    self.velocity.set_lane(1, self.velocity.lane(1) * -0.5);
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
        // Native reloads Collision after the landing/section reset above.
        let collision = context.collision.expect("admitted collision retained");
        if !(collision.climb_limit < height) || self.section != 0 || collision.attribute & 2 == 0 {
            return Ok(None);
        }
        let motion = motion()?;
        let mut request = None;
        if motion.kind == 3 {
            if self.flags & 8 == 0 {
                let present = motion.clip7.ok_or_else(|| {
                    unsupported(
                        "automatic kind3 fall requires retained active-set clip7 qualification",
                    )
                })?;
                let mut v = collision.previous_velocity.to_f32();
                let length = ((v[0] * v[0] + v[1] * v[1]) + v[2] * v[2]).sqrt();
                if length > 15.0 {
                    let inverse = 1.0 / length;
                    for lane in &mut v {
                        *lane = (*lane * inverse) * 15.0;
                    }
                }
                self.set_inertia(NativeQuad::from_f32(v), false, false, context)?;
                if present {
                    self.change_section(0, context, queries)?;
                    request = Some(MotionGroupRequest::automatic_fall());
                } else {
                    self.start(None, context, queries)?;
                }
            }
        } else {
            let present = if motion.kind == 1 {
                Some(motion.clip7.ok_or_else(|| {
                    unsupported(
                        "automatic kind1 fall requires retained active-set clip7 qualification",
                    )
                })?)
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
fn finite(value: f32, reason: &str) -> io::Result<()> {
    if value.is_finite() {
        Ok(())
    } else {
        Err(unsupported(&format!(
            "{reason}: exceptional EE/VU arithmetic is unqualified"
        )))
    }
}
fn finite_quad(value: NativeQuad, reason: &str) -> io::Result<()> {
    for lane in value.to_f32() {
        finite(lane, reason)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/fall_control/tests.rs"]
mod tests;
