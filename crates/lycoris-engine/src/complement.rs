use std::io;

pub const RING_SLOTS: usize = 8;

pub const MAX_SLOT: u8 = 9;

pub const EZ_LASTING_DEFAULT_BLEND: f32 = 10.0;

pub const NO_PENDING_BLEND: f32 = f32::MAX;

// ---------------------------------------------------------------------------
// The block
// ---------------------------------------------------------------------------

pub mod behaviour {

    pub const REPLACE: u16 = 1 << 0;

    pub const POSITION_DIFFER: u16 = 1 << 1;

    pub const ROTATION_DIFFER: u16 = 1 << 2;

    pub const DEDUPE: u16 = 1 << 3;
}

pub mod running_flags {
    /// A frame has been set on the controller.
    pub const FRAME_SET: u8 = 1 << 0;

    pub const POSITIVE_BLEND: u8 = 1 << 1;

    pub const ROOT_POSITION_TYPE_ZERO: u8 = 1 << 2;
    /// The root rotation channel's gate, the same shape.
    pub const ROOT_ROTATION_GATE: u8 = 1 << 3;

    pub const SCRIPT_ACTIVE: u8 = 1 << 4;

    pub const RING_CLEARED: u8 = 1 << 5;
    /// The clip reached its end frame with no repeat and nothing parked.
    pub const FINISHED: u8 = 1 << 6;
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AnimationRequest {
    pub index: u32,
    /// `+0x03`: the animation-set slot.
    pub slot: u8,
    /// `+0x04 & 0xFFFF`.
    pub behaviour: u16,
    /// `+0x08`: 0 plays once, -1 loops for ever, N wraps N times.
    pub repeats: i32,

    pub start_frame: f32,

    pub end_frame: f32,
    /// `+0x14`: the play speed, default 1.0.
    pub play_speed: f32,
    /// `+0x18`: the blend `T`. Positive blends with root-velocity integration,
    /// negative blends without it, zero is a hard cut.
    pub blend: f32,
    /// Command23's zero-initialized tail, retained with this exact ring entry.
    pub context: crate::animation_context::AnimDatContext,
}
impl Default for AnimationRequest {
    fn default() -> Self {
        Self {
            index: 0,
            slot: 0,
            behaviour: 0,
            repeats: 0,
            start_frame: 0.0,
            end_frame: 0.0,
            play_speed: 1.0,
            blend: 0.0,
            context: crate::animation_context::AnimDatContext::default(),
        }
    }
}
impl AnimationRequest {
    pub fn replaces(self) -> bool {
        self.behaviour & behaviour::REPLACE != 0
    }
    pub fn loops_forever(self) -> bool {
        self.repeats == -1
    }

    pub fn park_rule(mut self) -> Self {
        if self.start_frame != 0.0 {
            self.blend = 0.0;
        }
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Command23 {
    pub animation_word: u32,
    /// The behaviour word; the direct block takes `& 0xFFFF`, the Ez arm
    /// `& 0xFF`.
    pub behaviour_word: u32,
    /// `optional_float0` = `anim_float_a`, the blend `T`.
    pub optional_float0: Option<f32>,
    /// `optional_float1`, the start frame.
    pub optional_float1: Option<f32>,
    /// `optional_float2`, the end frame.
    pub optional_float2: Option<f32>,

    pub play_speed: Option<f32>,
    /// `extra`, the repeat count.
    pub extra: Option<i32>,
}
impl Command23 {
    pub fn floats(self) -> (f32, f32, f32, f32) {
        let mut blend = self.optional_float0.unwrap_or(0.0);
        let start = self.optional_float1.unwrap_or(0.0);
        if self.optional_float1.is_some() {
            blend = 0.0;
        }
        (
            blend,
            start,
            self.optional_float2.unwrap_or(0.0),
            self.play_speed.unwrap_or(1.0),
        )
    }

    pub fn is_direct(self) -> bool {
        (self.animation_word >> 24) & 0xFF != 0
    }
    /// The typed request the interpreter emits.
    pub fn request(self) -> SwitchRequest {
        let (blend, start, end, speed) = self.floats();
        if self.is_direct() {
            let slot = (((self.animation_word >> 24) & 0xFF) as u8).saturating_sub(1);
            SwitchRequest::Direct(
                AnimationRequest {
                    index: self.animation_word & 0x00FF_FFFF,
                    slot,
                    behaviour: (self.behaviour_word & 0xFFFF) as u16,
                    repeats: self.extra.unwrap_or(0),
                    start_frame: start,
                    end_frame: end,
                    play_speed: speed,
                    blend,
                    context: crate::animation_context::AnimDatContext::default(),
                }
                .park_rule(),
            )
        } else {
            SwitchRequest::Ez(EzRequest {
                request: (self.animation_word & 0xFF) as u8,
                flags: (self.behaviour_word & 0xFF) as u8,

                pending_blend: (blend != 0.0).then_some(blend),
                play_speed: speed,
            })
        }
    }
}

/// The Ez (walk / abstraction) arm: a parked `MOTION_REQUEST`, not a block.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EzRequest {
    pub request: u8,

    pub flags: u8,
    /// `[msd+0x374]`, when the script overrode the 10-frame default.
    pub pending_blend: Option<f32>,
    pub play_speed: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum SwitchRequest {
    Direct(AnimationRequest),

    Ez(EzRequest),

    Stop,

    PlaySpeed(f32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ParkError {
    SlotOutOfRange,

    ZeroIndex,

    Duplicate,

    RingFull,
}
impl ParkError {
    pub fn message(self) -> &'static str {
        match self {
            Self::SlotOutOfRange => "animation-set slot byte is 9 or more",
            Self::ZeroIndex => "animation index 0 is not a clip",
            Self::Duplicate => {
                "behaviour bit 3 rejects a request for the running clip or one already queued"
            }
            Self::RingFull => "all eight ring slots are occupied",
        }
    }
}
impl std::fmt::Display for ParkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}
impl From<ParkError> for io::Error {
    fn from(error: ParkError) -> Self {
        io::Error::new(io::ErrorKind::InvalidInput, error.message())
    }
}

// ---------------------------------------------------------------------------
// What the switch reads out of the incoming clip
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ClipFacts {
    pub length: f32,

    pub root_position_type: Option<i16>,

    pub root_rotation_type: Option<i16>,

    pub root_velocity: [f32; 3],

    pub had_controller: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SwitchArm {
    NothingRunning,
    /// A successor supplied by the finish path after the no-successor
    /// decision; f24 carries into its counter (2A3D40..54,2A40F4). An already
    /// parked ordinary successor uses arm2 instead, even for a finite clip.
    NaturalSuccession,

    ForcedReplace,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum TickState {
    /// Nothing is running and nothing is parked.
    Idle,
    /// The clip is playing.
    Playing,
    /// A parked block takes over this tick; call [`CharacterAnim::switch`].
    Switch(SwitchArm),

    Looped,
    /// The clip reached its end with no repeat and nothing parked.
    Finished,
}

/// What [`CharacterAnim::switch`] did.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SwitchOutcome {
    pub arm: SwitchArm,
    /// The block now running.
    pub request: AnimationRequest,
    /// The counter after the switch: the start frame for a hard cut, `-|T|`
    /// (plus the natural-succession overshoot) for a blend.
    pub counter: f32,

    pub blend: f32,

    pub stamp_complement: bool,

    pub root_sample_frame: Option<f32>,
}

// ---------------------------------------------------------------------------
// The velocity ramp
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct VelocityRamp {
    points: [([f32; 3], f32); 2],
    count: usize,
    duration: f32,
}
impl VelocityRamp {
    pub fn new() -> Self {
        Self::default()
    }
    /// `ResetControlPoint`: the count goes to zero, the buffer is not cleared.
    pub fn reset(&mut self) {
        self.count = 0;
    }

    pub fn add(&mut self, time: f32, value: [f32; 3]) -> bool {
        if self.count >= self.points.len() {
            return false;
        }
        if let Some(slot) = self.points.get_mut(self.count) {
            *slot = (value, time);
        }
        self.count += 1;
        if self.count >= 2 {
            self.duration = time - self.points[0].1;
        }
        true
    }
    pub fn points(&self) -> &[([f32; 3], f32)] {
        self.points.get(..self.count).unwrap_or(&[])
    }

    pub fn value(&self, t: f32) -> [f32; 3] {
        match self.count {
            0 => [0.0; 3],
            1 => self.points[0].0,
            _ => {
                let (v0, t0) = self.points[0];
                let (v1, t1) = self.points[1];
                if self.duration == 0.0 || !self.duration.is_finite() {
                    // `NormalizeFrameNumber` would divide by zero and the loop
                    // count is whatever `cvt.w.s` makes of the result; UNKNOWN,
                    // so the ramp answers its first point rather than guessing.
                    return v0;
                }
                let mut quotient = (t - t0) / self.duration;
                if t < t0 {
                    quotient -= 1.0;
                }
                if !quotient.is_finite() {
                    return v0;
                }
                let loops = quotient as i32;
                if loops < 0 {
                    return v0;
                }
                if loops > 0 {
                    return v1;
                }
                let span = t1 - t0;
                let weight = if span == 0.0 { 0.0 } else { (t - t0) / span };
                std::array::from_fn(|lane| v0[lane] + weight * (v1[lane] - v0[lane]))
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The character
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
struct RunningBlock {
    request: AnimationRequest,
    /// `+0xD0` after the clamp against the controller length.
    end_frame: f32,
    /// `+0xC8`, decremented per lap.
    remaining: i32,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CharacterAnim {
    ring: [Option<AnimationRequest>; RING_SLOTS],
    read_cursor: usize,
    write_cursor: usize,
    running: Option<RunningBlock>,
    counter: f32,
    previous_counter: f32,
    /// `+0x9C`, the second speed multiplier.
    speed_multiplier: f32,

    play_speed: f32,

    differ_defaults: u8,

    data_attached: bool,
    /// `+0xD8` magnitude.
    blend: f32,
    flags: u8,
    velocity: VelocityRamp,
    /// `+0x1A0`, the last tick's root displacement.
    root_delta: [f32; 3],
    /// One serial per switch that armed a complement point, so the caller's
    /// render layer knows when to re-stamp its snapshot.
    serial: u64,
}
impl CharacterAnim {
    pub fn new() -> Self {
        Self {
            speed_multiplier: 1.0,
            play_speed: 1.0,
            differ_defaults: 3,
            ..Self::default()
        }
    }
    pub(crate) fn request_frame(&mut self, frame: f32) {
        self.counter = frame;
        self.flags |= running_flags::FRAME_SET;
    }
    pub(crate) fn frame_pending(&self) -> bool {
        self.flags & running_flags::FRAME_SET != 0
    }
    pub(crate) fn consume_frame_request(&mut self) {
        self.flags &= !running_flags::FRAME_SET;
    }
    /// Main's scalar store, without creating or consuming a script frame request.
    pub(crate) fn set_phase_counter(&mut self, frame: f32) {
        self.counter = frame;
    }
    pub fn counter(&self) -> f32 {
        self.counter
    }
    /// `|T|`; zero when no blend is armed.
    pub fn blend(&self) -> f32 {
        self.blend
    }
    /// True while the counter has not reached zero: the complement segment.
    pub fn blending(&self) -> bool {
        self.counter < 0.0
    }
    /// The switch serial; a change means "stamp a new complement snapshot".
    pub fn serial(&self) -> u64 {
        self.serial
    }

    pub fn data_attached(&self) -> bool {
        self.data_attached
    }

    pub fn set_data_attached(&mut self) {
        self.data_attached = true;
    }
    pub fn flags(&self) -> u8 {
        self.flags
    }
    pub fn running(&self) -> Option<AnimationRequest> {
        self.running.map(|block| block.request)
    }
    pub fn end_frame(&self) -> Option<f32> {
        self.running.map(|block| block.end_frame)
    }
    pub fn parked(&self) -> usize {
        self.ring.iter().filter(|slot| slot.is_some()).count()
    }
    /// Context bytes participate in the playback digest while queued or live.
    pub fn has_context(&self) -> bool {
        self.ring
            .iter()
            .flatten()
            .any(|entry| entry.context != Default::default())
            || self
                .running
                .is_some_and(|entry| entry.request.context != Default::default())
    }
    pub fn fold_context_digest(&self, mut emit: impl FnMut(u32)) {
        emit(self.read_cursor as u32);
        emit(self.write_cursor as u32);
        for entry in self.ring {
            emit(u32::from(entry.is_some()));
            if let Some(entry) = entry {
                emit(entry.index);
                emit(u32::from(entry.slot));
                entry.context.fold_words(&mut emit);
            }
        }
        emit(u32::from(self.running.is_some()));
        if let Some(entry) = self.running {
            emit(entry.request.index);
            emit(u32::from(entry.request.slot));
            entry.request.context.fold_words(&mut emit);
        }
    }

    /// The block at the ring's read cursor, without taking it.
    ///
    /// Additive accessor for [`crate::animation_driver`]: a switch has to
    /// address the incoming clip — resolve its animation-set slot to a package
    /// member and ask the session's provider for its [`ClipFacts`] — *before*
    /// [`CharacterAnim::switch`] consumes the block, and a provider that
    /// resolves nothing must leave the block parked. Nothing here changes the
    /// cursor or the ring.
    pub fn next_parked(&self) -> Option<AnimationRequest> {
        self.peek()
    }

    pub fn refuse_parked(&mut self) -> Option<AnimationRequest> {
        self.take()
    }

    pub fn retarget_parked(&mut self, index: u32, blend: f32) -> bool {
        let Some(Some(entry)) = self.ring.get_mut(self.read_cursor) else {
            return false;
        };
        entry.index = index;
        entry.blend = blend;
        true
    }

    pub fn cursors(&self) -> (usize, usize) {
        (self.read_cursor, self.write_cursor)
    }
    /// Mutable current-block +C8, used by the virtual finish repeat gate.
    pub(crate) fn remaining_repeats(&self) -> Option<i32> {
        self.running.map(|running| running.remaining)
    }

    /// The counter as it stood before the last [`CharacterAnim::advance`] —
    /// `$f22`, the previous counter the blend trapezoid reads.
    pub fn previous_counter(&self) -> f32 {
        self.previous_counter
    }
    pub fn velocity_ramp(&self) -> &VelocityRamp {
        &self.velocity
    }
    pub fn root_delta(&self) -> [f32; 3] {
        self.root_delta
    }
    pub fn set_root_delta(&mut self, delta: [f32; 3]) {
        self.root_delta = delta;
    }

    pub fn set_play_speed(&mut self, speed: f32) {
        self.play_speed = speed;

        if let Some(block) = self.running.as_mut() {
            block.request.play_speed = speed;
        }
    }
    pub fn play_speed(&self) -> f32 {
        self.play_speed
    }

    /// Effective native clock rate: D4 times the independent9C multiplier.
    pub fn map_animation_rate(&self) -> f32 {
        self.play_speed * self.speed_multiplier
    }

    pub fn set_speed_multiplier(&mut self, speed: f32) {
        self.speed_multiplier = speed;
    }

    pub fn reaction_differ_bits(&mut self) {
        if let Some(block) = self.running.as_mut() {
            if block.request.index & 0x00ff_ffff != 0 {
                block.request.behaviour &=
                    !(behaviour::POSITION_DIFFER | behaviour::ROTATION_DIFFER);
            }
        }
    }

    pub(crate) fn differ_defaults(&self) -> u8 {
        self.differ_defaults
    }
    pub(crate) fn clear_clone_differ_defaults(&mut self) {
        self.differ_defaults = 0;
    }
    /// CBtlMotionCtrl::SetMoveReflect (USA3931F0) updates native91 and all
    /// eight queued FAS blocks as well as the currently running block.
    pub(crate) fn set_move_reflect(&mut self, enabled: bool) {
        self.differ_defaults = (self.differ_defaults & !3) | u8::from(enabled) | 2;
        let bits = if enabled {
            behaviour::POSITION_DIFFER
        } else {
            0
        } | behaviour::ROTATION_DIFFER;
        for request in self.ring.iter_mut().flatten() {
            request.behaviour = (request.behaviour & !6) | bits;
        }
        if let Some(block) = self.running.as_mut() {
            block.request.behaviour = (block.request.behaviour & !6) | bits;
        }
    }
    /// Command24 at2F23A0..2420: selector0 uses91, otherwise (selector-1)&1.
    /// No clip number means no write; unrelated behaviour bits are preserved.
    pub(crate) fn set_differ_modes(&mut self, position: u8, rotation: u8) -> bool {
        let Some(block) = self.running.as_mut() else {
            return false;
        };
        if block.request.index & 0x00ff_ffff == 0 {
            return false;
        }
        let select = |mode: u8, lane: u8| {
            if mode == 0 {
                (self.differ_defaults >> lane) & 1
            } else {
                (mode - 1) & 1
            }
        };
        let bits = (u16::from(select(position, 0)) << 1) | (u16::from(select(rotation, 1)) << 2);
        block.request.behaviour = (block.request.behaviour & !6) | bits;
        true
    }

    pub fn move_end_differ_bits(&mut self) -> bool {
        let Some(block) = self.running.as_mut() else {
            return false;
        };

        if block.request.index & 0x00FF_FFFF == 0 {
            return false;
        }
        // Both stores are `sb`, so only the low byte of `+0xC4` moves.
        let low = (block.request.behaviour & 0xFF & !behaviour::POSITION_DIFFER)
            | behaviour::ROTATION_DIFFER;
        block.request.behaviour = (block.request.behaviour & !0xFF) | low;
        true
    }

    pub fn set_animation(&mut self, request: AnimationRequest) -> Result<usize, ParkError> {
        if request.slot >= MAX_SLOT {
            return Err(ParkError::SlotOutOfRange);
        }
        if request.index == 0 {
            return Err(ParkError::ZeroIndex);
        }
        let request = request.park_rule();
        let same =
            |other: &AnimationRequest| other.index == request.index && other.slot == request.slot;
        // SetAnimation 28E0FC..28E144 compares word 0 with the queued blocks
        // first: only while the read cursor is below the write cursor (a
        // wrapped or full ring is not scanned), and the walk stops at the
        // first empty entry. 28E148..28E154 then compares the running block.
        let queued = self.read_cursor < self.write_cursor
            && self.ring[self.read_cursor..self.write_cursor]
                .iter()
                .map_while(Option::as_ref)
                .any(same);
        if request.behaviour & behaviour::DEDUPE != 0
            && (queued || self.running.is_some_and(|block| same(&block.request)))
        {
            return Err(ParkError::Duplicate);
        }
        if request.replaces() {
            self.ring = [None; RING_SLOTS];
            self.read_cursor = 0;
            self.write_cursor = 0;
            self.flags |= running_flags::RING_CLEARED;
        }
        if self
            .ring
            .get(self.write_cursor)
            .is_some_and(Option::is_some)
        {
            return Err(ParkError::RingFull);
        }
        let slot = self.write_cursor;
        if let Some(entry) = self.ring.get_mut(slot) {
            *entry = Some(request);
        }
        self.write_cursor = (self.write_cursor + 1) % RING_SLOTS;
        Ok(slot)
    }

    pub(crate) fn begin_script_step(&mut self) {
        self.flags |= running_flags::SCRIPT_ACTIVE;
    }

    pub(crate) fn end_script_step(&mut self) {
        self.flags &= !running_flags::SCRIPT_ACTIVE;
    }

    pub(crate) fn defer_script_stop(&mut self) -> bool {
        if self.flags & running_flags::SCRIPT_ACTIVE == 0 {
            return false;
        }
        self.ring = [None; RING_SLOTS];
        self.flags |= running_flags::FINISHED;
        true
    }

    pub fn stop(&mut self) {
        self.clear_stop_ring();
        self.finish_stop();
    }

    pub(crate) fn clear_stop_ring(&mut self) {
        self.ring = [None; RING_SLOTS];
    }

    pub(crate) fn finish_stop(&mut self) {
        self.read_cursor = 0;
        self.write_cursor = 0;
        self.running = None;
        self.blend = 0.0;
        self.flags = 0;
        self.counter = 0.0;
        self.previous_counter = 0.0;
        self.play_speed = 1.0;
    }

    fn peek(&self) -> Option<AnimationRequest> {
        self.ring.get(self.read_cursor).copied().flatten()
    }
    fn take(&mut self) -> Option<AnimationRequest> {
        let slot = self.ring.get_mut(self.read_cursor)?;
        let request = slot.take()?;
        self.read_cursor = (self.read_cursor + 1) % RING_SLOTS;
        Some(request)
    }

    pub fn advance(&mut self, sync_count: f32) -> TickState {
        self.advance_clock(sync_count);
        self.resolve_boundary()
    }

    pub(crate) fn advance_clock(&mut self, sync_count: f32) {
        self.flags &= !(running_flags::FINISHED | running_flags::RING_CLEARED);
        self.previous_counter = self.counter;
        // An admitted idle handler also counts. Preserve the standalone state
        // owner's existing no-handler gate; manager admission is outside it.
        if self.running.is_some() || self.data_attached {
            self.counter += (sync_count * self.play_speed) * self.speed_multiplier;
        }
    }

    /// Provisional ring/end decision, without consuming a lap or finish flag.
    /// Native callbacks can change frame/ring state before the eventual commit.
    pub(crate) fn transition_state(&self) -> TickState {
        let Some(block) = self.running else {
            return if self.peek().is_some() {
                TickState::Switch(SwitchArm::NothingRunning)
            } else {
                TickState::Idle
            };
        };
        if self.peek().is_some_and(AnimationRequest::replaces) {
            return TickState::Switch(SwitchArm::ForcedReplace);
        }
        if self.counter < block.end_frame {
            return TickState::Playing;
        }
        let repeats_left = block.remaining != 0;
        // Retail28CD20..28CD40: only -1 or0 may yield to an ordinary
        // queued successor. Positive repeats take the loop arm instead.
        if self.peek().is_some() && matches!(block.remaining, -1 | 0) {
            return TickState::Switch(SwitchArm::ForcedReplace);
        }
        if repeats_left {
            TickState::Looped
        } else {
            TickState::Finished
        }
    }

    /// Controller-only decision/commit adapter. Interpreter-aware Main retains
    /// its provisional arm and f24 while callbacks run, then commits explicitly.
    pub(crate) fn resolve_boundary(&mut self) -> TickState {
        let state = self.transition_state();
        let overshoot = self.end_frame().map_or(0.0, |end| self.counter - end);
        self.commit_boundary(state, overshoot)
    }

    pub(crate) fn commit_boundary(&mut self, state: TickState, overshoot: f32) -> TickState {
        match state {
            TickState::Looped => {
                if let Some(running) = self.running.as_mut() {
                    if running.remaining > 0 {
                        running.remaining -= 1;
                    }

                    self.counter = running.request.start_frame + overshoot;
                    // Main2A412C resets f22 before re-entering at2A43B0.
                    // Marker/complement bounds now belong to the new lap.
                    self.previous_counter = running.request.start_frame;
                }
            }
            TickState::Finished => self.flags |= running_flags::FINISHED,
            _ => {}
        }
        state
    }

    pub fn switch(
        &mut self,
        arm: SwitchArm,
        facts: &ClipFacts,
        sync_count: f32,
    ) -> io::Result<SwitchOutcome> {
        let Some(mut request) = self.take() else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "no block is parked at the ring's read cursor",
            ));
        };
        if arm == SwitchArm::NothingRunning {
            request.behaviour |= behaviour::REPLACE;
        }
        let overshoot = match (arm, self.running) {
            (SwitchArm::NaturalSuccession, Some(block)) => self.counter - block.end_frame,
            _ => 0.0,
        };
        let root_sample_frame = self.running.map(|block| match arm {
            SwitchArm::NaturalSuccession => block.end_frame,
            _ => self.counter.min(block.end_frame),
        });

        let end_frame = if request.end_frame == 0.0 {
            if facts.length == 0.0 {
                1.0
            } else {
                facts.length
            }
        } else if facts.length != 0.0 && request.end_frame > facts.length {
            facts.length
        } else {
            request.end_frame
        };

        self.flags &= !(running_flags::POSITIVE_BLEND
            | running_flags::ROOT_POSITION_TYPE_ZERO
            | running_flags::ROOT_ROTATION_GATE
            | running_flags::FINISHED);
        if facts.root_position_type.is_none_or(|type_id| type_id == 0) {
            self.flags |= running_flags::ROOT_POSITION_TYPE_ZERO;
        }
        if facts.root_rotation_type.is_none_or(|type_id| type_id == 3) {
            self.flags |= running_flags::ROOT_ROTATION_GATE;
        }

        let signed = request.blend;
        let blend = signed.abs();
        if signed > 0.0 {
            self.flags |= running_flags::POSITIVE_BLEND;

            self.velocity.reset();
            let point_a = if facts.had_controller {
                let scale = if sync_count == 0.0 {
                    0.0
                } else {
                    1.0 / sync_count
                };
                std::array::from_fn(|lane| self.root_delta[lane] * scale)
            } else {
                [0.0; 3]
            };
            self.velocity.add(blend, point_a);
            self.velocity.add(0.0, facts.root_velocity);
        }
        let switch_start = if signed == 0.0 {
            request.start_frame
        } else {
            -blend
        };

        self.counter = switch_start + overshoot;

        self.previous_counter = if signed == 0.0 {
            switch_start
        } else {
            request.start_frame - blend
        };
        self.blend = blend;

        self.play_speed = request.play_speed;
        self.running = Some(RunningBlock {
            request,
            end_frame,
            remaining: request.repeats,
        });
        if signed != 0.0 {
            self.serial += 1;
        }
        Ok(SwitchOutcome {
            arm,
            request,
            counter: self.counter,
            blend,
            stamp_complement: signed != 0.0,
            root_sample_frame,
        })
    }

    pub fn blend_root_delta(&self) -> [f32; 3] {
        let Some(block) = self.running else {
            return [0.0; 3];
        };
        if block.request.behaviour & behaviour::POSITION_DIFFER == 0
            || self.flags & running_flags::POSITIVE_BLEND == 0
            || self.previous_counter >= 0.0
        {
            return [0.0; 3];
        }
        let t_prev = -self.previous_counter;
        let t_now = if self.counter > 0.0 {
            0.0
        } else {
            -self.counter
        };
        let a = self.velocity.value(t_prev);
        let b = self.velocity.value(t_now);
        let span = (t_prev - t_now).abs();
        std::array::from_fn(|lane| ((a[lane] + b[lane]) * 0.5) * span)
    }

    pub fn crossed_zero(&self) -> bool {
        self.running
            .is_some_and(|block| block.request.behaviour & behaviour::POSITION_DIFFER != 0)
            && self.previous_counter < 0.0
            && self.counter >= 0.0
    }
}

// ---------------------------------------------------------------------------
// The second controller
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SubAnimationData {
    pub index: u32,
    /// The clip word's byte 3, the animation-set slot.
    pub slot: u8,

    pub behaviour: u32,

    pub repeats: i32,

    pub start_frame: f32,

    pub end_frame: f32,

    pub play_speed: f32,

    pub blend: f32,
}

impl Default for SubAnimationData {
    fn default() -> Self {
        Self {
            index: 0,
            slot: 0,
            behaviour: 0,
            repeats: 0,
            start_frame: 0.0,
            end_frame: 0.0,
            play_speed: 1.0,
            blend: 0.0,
        }
    }
}

impl SubAnimationData {
    pub fn attach_data_block() -> Self {
        Self {
            index: 1,
            slot: ATTACH_SUB_ANIMATION_SLOT,
            behaviour: 0,
            repeats: -1,
            start_frame: 0.0,
            end_frame: 0.0,
            play_speed: 1.0,
            blend: 0.0,
        }
    }

    pub fn clip_word(self) -> u32 {
        (u32::from(self.slot) << 24) | (self.index & 0x00FF_FFFF)
    }
}

pub const ATTACH_SUB_ANIMATION_SLOT: u8 = 7;

pub const ATTACH_SUB_ANIMATION_KIND: u32 = 6;

pub const ATTACH_SUB_ANIMATION_INDEX: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SubParkError {
    NoHandler,

    SlotOutOfRange,

    ZeroIndex,
}

impl SubParkError {
    pub fn message(self) -> &'static str {
        match self {
            Self::NoHandler => "no animation data is attached (0x002A4E74)",
            Self::SlotOutOfRange => "animation-set slot 9 or above (0x002A4EA4)",
            Self::ZeroIndex => "animation number zero (0x002A4EC4)",
        }
    }
}

impl std::fmt::Display for SubParkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for SubParkError {}

impl From<SubParkError> for io::Error {
    fn from(value: SubParkError) -> Self {
        io::Error::new(io::ErrorKind::InvalidInput, value.message())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SubAdvance {
    pub sample_frame: f32,

    pub looped: bool,

    pub stopped: bool,
    /// True when the wrap loop hit [`SUB_WRAP_LIMIT`] without settling, which
    /// a clip whose end frame is not above its start frame would spin on for
    /// ever. The counter is left clamped at the end frame and the caller
    /// reports it rather than hanging.
    pub wrap_exhausted: bool,
}

pub const SUB_WRAP_LIMIT: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SubAnimation {
    running: Option<SubAnimationData>,
    /// `+0x308`.
    counter: f32,

    speed_multiplier: f32,
    /// One serial per arm, so a consumer knows when the clip changed.
    serial: u64,
}

impl Default for SubAnimation {
    fn default() -> Self {
        Self {
            running: None,
            counter: 0.0,
            speed_multiplier: 1.0,
            serial: 0,
        }
    }
}

impl SubAnimation {
    pub fn new() -> Self {
        Self::default()
    }
    /// The block running, or `None` when `+0x304` is null.
    pub fn running(&self) -> Option<SubAnimationData> {
        self.running
    }
    /// `+0x308`, the live counter — one step ahead of the sampled pose.
    pub fn counter(&self) -> f32 {
        self.counter
    }
    pub fn speed_multiplier(&self) -> f32 {
        self.speed_multiplier
    }
    pub fn serial(&self) -> u64 {
        self.serial
    }
    /// `+0x310`, the clip word, or `None` when nothing is armed.
    pub fn clip_word(&self) -> Option<u32> {
        self.running.map(SubAnimationData::clip_word)
    }

    pub fn set_play_speed(&mut self, speed: f32) -> bool {
        let Some(block) = self.running.as_mut() else {
            return false;
        };
        block.play_speed = speed;
        true
    }

    pub fn set(
        &mut self,
        data: SubAnimationData,
        length: f32,
        handler_attached: bool,
    ) -> Result<SubAnimationData, SubParkError> {
        if !handler_attached {
            return Err(SubParkError::NoHandler);
        }
        if data.slot >= MAX_SLOT {
            return Err(SubParkError::SlotOutOfRange);
        }
        if data.index & 0x00FF_FFFF == 0 {
            return Err(SubParkError::ZeroIndex);
        }
        if self.running.is_some() {
            self.stop();
        }
        let mut block = data;
        block.index &= 0x00FF_FFFF;
        if block.start_frame != 0.0 {
            block.blend = 0.0;
        }

        let length = if length == 0.0 { 1.0 } else { length };
        if block.end_frame == 0.0 || block.end_frame > length {
            block.end_frame = length;
        }
        self.counter = if block.blend == 0.0 {
            block.start_frame
        } else {
            -block.blend.abs()
        };
        self.running = Some(block);
        self.serial = self.serial.wrapping_add(1);
        Ok(block)
    }

    pub fn stop(&mut self) {
        self.running = None;
        self.counter = 0.0;
    }

    pub fn advance(&mut self, sync_count: f32) -> Option<SubAdvance> {
        let block = self.running?;
        let sample_frame = self.counter;
        self.counter = sample_frame + sync_count * block.play_speed * self.speed_multiplier;
        let mut advance = SubAdvance {
            sample_frame,
            looped: false,
            stopped: false,
            wrap_exhausted: false,
        };
        if sample_frame == block.end_frame && block.repeats == 0 {
            self.stop();
            advance.stopped = true;
            return Some(advance);
        }
        if self.counter < block.end_frame {
            return Some(advance);
        }
        if block.repeats == 0 {
            self.counter = block.end_frame;
            return Some(advance);
        }
        let mut laps = 0usize;
        while self.counter > block.end_frame {
            if laps >= SUB_WRAP_LIMIT {
                self.counter = block.end_frame;
                advance.wrap_exhausted = true;
                return Some(advance);
            }
            self.counter = block.start_frame + (self.counter - block.end_frame);
            advance.looped = true;
            laps += 1;
        }
        if let Some(running) = self.running.as_mut()
            && running.repeats != -1
        {
            running.repeats -= 1;
        }
        Some(advance)
    }
}

// ---------------------------------------------------------------------------
// The Ez path's blend length
// ---------------------------------------------------------------------------

/// One row of a field transition sub-table: the motion actually started, the
/// blend flags and the blend frame count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TransitionRow {
    pub start_motion: u8,
    pub blend_flags: u8,
    pub blend_frames: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FieldMotionPlan {
    pub row: TransitionRow,
    pub group: u8,
}

pub fn field_finished_plan(now: u8, now_group: u8, next_presence: u8) -> Option<FieldMotionPlan> {
    if now > 11 {
        return None;
    }
    let mut successor = match now {
        2 | 4 => 3,
        3 => 4,
        5 | 6 | 7 | 8 | 9 | 11 => 1,
        _ => return None,
    };
    let group = if now == 11 {
        if now_group == 5 { 0 } else { 5 }
    } else if now >= 5 {
        if now_group == 5 { 5 } else { 0 }
    } else {
        now_group
    };
    if successor == 4 && next_presence & 3 == 2 {
        successor = 3;
    }
    Some(FieldMotionPlan {
        row: TransitionRow {
            start_motion: successor,
            blend_flags: 0,
            blend_frames: 0,
        },
        group,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn field_locomotion_plan(
    now: u8,
    now_group: u8,
    wanted: u8,
    group: u8,
    flags: u8,
    current_presence: u8,
    next_presence: u8,
    finished: bool,
) -> Option<FieldMotionPlan> {
    field_locomotion_plan_on_slot(
        now,
        now_group,
        wanted,
        group,
        flags,
        current_presence,
        next_presence,
        finished,
        true,
    )
}

/// `same_slot`: the running clip plays from the request's slot. Only then
/// does an unchanged real index keep it (SetAnimationToMotionSwitch2BCC78).
#[allow(clippy::too_many_arguments)]
pub fn field_locomotion_plan_on_slot(
    now: u8,
    now_group: u8,
    wanted: u8,
    group: u8,
    flags: u8,
    current_presence: u8,
    next_presence: u8,
    finished: bool,
    same_slot: bool,
) -> Option<FieldMotionPlan> {
    field_locomotion_plan_pending(
        now,
        now_group,
        wanted,
        group,
        flags,
        current_presence,
        next_presence,
        finished,
        same_slot,
        None,
    )
}

/// [`field_locomotion_plan_on_slot`] with the script's pending blend
/// (`msd+0x374`, as [`pending_blend_flags`] reads it). StartingProcess
/// 2BD4C8..2BD5B0 ORs its sign bit into the row's flags and replaces the
/// frames before SetAnimationToMotionSwitch 2BCBC8 runs CheckNoMotion_Move
/// and CheckNoMotion_MoveStop, so it survives unless one of them rewrites
/// the row's blend (a missing start or stop). Ignored for a finished clip.
#[allow(clippy::too_many_arguments)]
pub fn field_locomotion_plan_pending(
    now: u8,
    now_group: u8,
    wanted: u8,
    group: u8,
    flags: u8,
    current_presence: u8,
    next_presence: u8,
    finished: bool,
    same_slot: bool,
    pending: Option<(u8, u8)>,
) -> Option<FieldMotionPlan> {
    if finished {
        return field_finished_plan(now, now_group, next_presence);
    }
    // MakeNext2BD290..2BD2D8 selects row zero for a forced request before
    // indexing the field table. A completed direct clip can have a motion
    // number outside that table while still returning to a valid field idle.
    let table_now = if flags & 1 != 0 { 0 } else { now };
    if table_now > 11 || wanted == 0 || wanted > 7 || now_group > 6 || group > 6 {
        return None;
    }

    let (wanted, group) = if (now_group == 5) != (group == 5) {
        (7, if now_group == 5 { 5 } else { 0 })
    } else {
        (wanted, group)
    };

    let keep_cycle = (2..=6).contains(&now) && now_group == group && wanted == 2 && flags & 1 == 0;
    let row = (!keep_cycle)
        .then(|| transition_row(table_now, wanted))
        .flatten();
    let (mut row, group) = (row?, group);
    if let Some((bits, frames)) = pending {
        row.blend_flags |= bits;
        row.blend_frames = frames;
    }

    if row.start_motion == 2 && current_presence & 0xf0 == 0 {
        row = TransitionRow {
            start_motion: 3,
            blend_flags: 1,
            blend_frames: 4,
        };
    }
    if row.start_motion == 4 && next_presence & 3 == 2 {
        row.start_motion = 3;
    }
    let FieldMotionPlan { row, group } =
        field_stop_presence_plan(FieldMotionPlan { row, group }, now_group, current_presence);
    if same_slot
        && row.start_motion == now
        && group == now_group
        && flags & 1 == 0
        && row.blend_flags & 8 == 0
    {
        return None;
    }
    Some(FieldMotionPlan { row, group })
}

/// USA MotionFinished2BCFAC..2BCFD0 releases the held transition before
/// CheckNoMotion_MoveStop selects the stop from the live field presence byte.
pub fn field_stop_finished_plan(
    mut plan: FieldMotionPlan,
    now_group: u8,
    current_presence: u8,
) -> FieldMotionPlan {
    plan.row.blend_flags &= !4;
    field_stop_presence_plan(plan, now_group, current_presence)
}

fn field_stop_presence_plan(
    mut plan: FieldMotionPlan,
    now_group: u8,
    current_presence: u8,
) -> FieldMotionPlan {
    let row = &mut plan.row;
    if row.start_motion == 5 || row.start_motion == 6 {
        match (current_presence >> 2) & 3 {
            0 => {
                *row = TransitionRow {
                    start_motion: 1,
                    blend_flags: 2,
                    blend_frames: 10,
                };
                plan.group = 0;
            }
            // 2BCA30..2BCA60 stores the 2 left in v1 by the case tests.
            1 => {
                *row = TransitionRow {
                    start_motion: 5,
                    blend_flags: 2,
                    blend_frames: 10,
                };
                plan.group = now_group;
            }
            2 if row.blend_flags & 4 == 0 => {
                *row = TransitionRow {
                    start_motion: 6,
                    blend_flags: 0,
                    blend_frames: 0,
                };
                plan.group = now_group;
            }
            3 if row.blend_flags & 4 == 0 => plan.group = now_group,
            _ => {}
        }
    }
    plan
}

pub const FIELD_MOTION_SUBTABLES: [[TransitionRow; 7]; 12] = {
    const fn row(start_motion: u8, blend_flags: u8, blend_frames: u8) -> TransitionRow {
        TransitionRow {
            start_motion,
            blend_flags,
            blend_frames,
        }
    }
    const NONE: TransitionRow = row(0, 0, 0);
    [
        // 0
        [
            row(0x01, 0, 0),
            row(0x03, 0, 0),
            row(0x07, 0, 0),
            row(0x08, 0, 0),
            row(0x09, 0, 0),
            row(0x0A, 0, 0),
            row(0x0B, 0, 0),
        ],
        // 1
        [
            row(0x01, 0x01, 0x0A),
            row(0x02, 0x02, 0x03),
            row(0x07, 0x02, 0x04),
            row(0x08, 0x01, 0x06),
            row(0x09, 0x01, 0x02),
            row(0x0A, 0x01, 0x02),
            row(0x0B, 0x01, 0x02),
        ],
        // 2
        [
            row(0x01, 0x02, 0x0A),
            row(0x03, 0x01, 0x04),
            row(0x07, 0x02, 0x04),
            row(0x08, 0x01, 0x06),
            row(0x09, 0x01, 0x0A),
            row(0x0A, 0x01, 0x0A),
            row(0x0B, 0x01, 0x0A),
        ],
        // 3
        [
            row(0x06, 0x04, 0x00),
            row(0x04, 0x05, 0x04),
            row(0x07, 0x02, 0x04),
            row(0x08, 0x01, 0x06),
            row(0x09, 0x01, 0x0A),
            row(0x0A, 0x01, 0x0A),
            row(0x0B, 0x01, 0x0A),
        ],
        // 4
        [
            row(0x05, 0x04, 0x00),
            row(0x03, 0x05, 0x04),
            row(0x07, 0x02, 0x04),
            row(0x08, 0x01, 0x06),
            row(0x09, 0x01, 0x0A),
            row(0x0A, 0x01, 0x0A),
            row(0x0B, 0x01, 0x0A),
        ],
        [
            NONE,
            NONE,
            row(0x07, 0x02, 0x04),
            row(0x08, 0x01, 0x06),
            row(0x09, 0x01, 0x0A),
            row(0x0A, 0x01, 0x0A),
            row(0x0B, 0x01, 0x0A),
        ],
        [
            NONE,
            NONE,
            row(0x07, 0x02, 0x04),
            row(0x08, 0x01, 0x06),
            row(0x09, 0x01, 0x0A),
            row(0x0A, 0x01, 0x0A),
            row(0x0B, 0x01, 0x0A),
        ],
        // 7: no sub-table
        [NONE; 7],
        // 8
        [
            NONE,
            NONE,
            row(0x07, 0x02, 0x04),
            NONE,
            row(0x09, 0x01, 0x0A),
            row(0x0A, 0x01, 0x0A),
            NONE,
        ],
        // 9
        [
            NONE,
            NONE,
            row(0x07, 0x02, 0x04),
            NONE,
            row(0x09, 0x01, 0x0A),
            NONE,
            NONE,
        ],
        // 10
        [
            row(0x01, 0x02, 0x05),
            row(0x01, 0x02, 0x05),
            row(0x07, 0x02, 0x04),
            row(0x08, 0x01, 0x06),
            row(0x09, 0x01, 0x0A),
            row(0x0A, 0x01, 0x0A),
            NONE,
        ],
        // 11: no sub-table
        [NONE; 7],
    ]
};

pub fn transition_row(now_motion: u8, requested_motion: u8) -> Option<TransitionRow> {
    if now_motion == 7 || now_motion == 11 {
        return None;
    }
    let table = FIELD_MOTION_SUBTABLES.get(usize::from(now_motion))?;
    let row = *table.get(usize::from(requested_motion.checked_sub(1)?))?;
    (row.start_motion != 0).then_some(row)
}

pub fn pending_blend_flags(pending: f32) -> Option<(u8, u8)> {
    if pending == NO_PENDING_BLEND || !pending.is_finite() {
        return None;
    }
    let magnitude = pending.abs();
    let frames = if magnitude >= 255.0 {
        255
    } else {
        magnitude as u8
    };
    Some(if pending >= 0.0 {
        (1, frames)
    } else {
        (2, frames)
    })
}

pub fn ez_blend_frames(request_flags: u8, blend_flags: u8, blend_frames: u8) -> f32 {
    let frames = f32::from(blend_frames);
    if request_flags & 2 != 0 {
        if blend_flags & 1 != 0 {
            frames
        } else if blend_flags & 2 != 0 {
            -frames
        } else {
            0.0
        }
    } else if blend_flags & 3 != 0 {
        frames
    } else {
        0.0
    }
}

pub const CHAIN_TRANSITION_BLEND: f32 = 0.0;

#[cfg(test)]
#[path = "../tests/unit/complement/main_phase_tests.rs"]
mod main_phase_tests;

#[cfg(test)]
#[path = "../tests/unit/complement/set_animation_dedupe_tests.rs"]
mod set_animation_dedupe_tests;

#[cfg(test)]
#[path = "../tests/unit/complement/helpers.rs"]
mod test_helpers;
