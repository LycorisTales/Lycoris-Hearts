//! Retail pad control decisions (USA 0x3A3300) and target selection (0x3A2560).
//! The action owner applies `process` before calling `finish_input`: native
//! auto-targeting observes the action status resulting from that dispatch.
use crate::{
    actors::{ACTOR_SLOTS, ActorId},
    pad::{self, Ps2PadState},
    particles::{
        math::{HALF_PI, PI, fast_sincos},
        random::FastRandom,
    },
    rng::EngineRandom,
};
use std::io;

const TAU: f32 = f32::from_bits(0x40c9_0fdb);
const ANALOG_SCALE: f32 = f32::from_bits(0x3c36_0b61);

pub mod disable {
    pub const COMBO: u32 = 1;
    pub const VOLTY_ATTACK: u32 = 2;
    pub const VOLTY_BREAK: u32 = 4;
    pub const MOVEMENT: u32 = 8;
    pub const GUARD: u32 = 0x10;
    pub const BACKSTEP: u32 = 0x20;
    pub const SEARCH_TARGET: u32 = 0x40;
    pub const LOCK_ON: u32 = 0x80;
    pub const CAMERA: u32 = 0x100;
    pub const QUICK_TACTICS: u32 = 0x200;
    pub const CAMP: u32 = 0x400;
    pub const PAUSED_TACTICS: u32 = 0x800;
    pub const STRUGGLE: u32 = 0x1000;
    pub const REFUSAL_SOUND: u32 = 0x8000_0000;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PadAction {
    BackStep,
    Forward,
    Guard {
        initial: bool,
    },
    /// USA DoAttack(-3), the fixed id10 attack.
    VoltyAttack,
    /// USA DoAttack(-1), the next combo step.
    ComboAttack,
    VoltyBreak,
    ItemTacticsMenu,
    FormationMenu,
    Camp,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PadFacts {
    pub public_status: u8,
    pub effective_ailment: u8,
    pub can_rotate: bool,
    pub can_first_attack: bool,
    pub chain_number: u8,
    pub scripted_movement: bool,
    pub volty_percent: f32,
    pub character_number: u32,
    pub weapon_type: Option<u8>,
    /// Config flag 0x20A + the equipped weapon type.
    pub volty_skill: bool,
    pub can_use_item: bool,
    pub active_formation: u16,
    /// CCamera::GetCameraLookAt. With no field camera native keeps [LY,0,LX].
    pub camera_look: Option<[f32; 3]>,
}
impl Default for PadFacts {
    fn default() -> Self {
        Self {
            public_status: 1,
            effective_ailment: 0,
            can_rotate: false,
            can_first_attack: false,
            chain_number: 0,
            scripted_movement: false,
            volty_percent: 0.0,
            character_number: 1,
            weapon_type: None,
            volty_skill: false,
            can_use_item: false,
            active_formation: 0,
            camera_look: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PadFrame {
    /// Native CharacterMove/Action.DoMove input; animation owns root motion.
    pub movement: Option<[f32; 3]>,
    pub action: Option<PadAction>,
    pub guard_facing: Option<[f32; 3]>,
    pub unrequest_chain: bool,
    pub get_up: bool,
    /// Only meaningful for effective ailment2. Resolve against the native
    /// SieveByCanTarget snapshot before starting the selected attack.
    pub change_random_target: bool,
    pub camera_enabled: bool,
    pub refusal_sounds: u8,
    /// Per-frame amount consumed by grab/ailment owners, not an accumulator.
    pub struggle: f32,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PadControl {
    pub disable_mask: u32,
    /// Native FunctionHalt's two independently replaced masks (+64/+68).
    function_halt_masks: [u32; 2],
    pub locked: bool,
    previous_lock: bool,
    square_window: f32,
    cross_window: f32,
    double_cross_window: f32,
    cross_press_timer: f32,
    confusion_angle: f32,
    confusion_elapsed: f32,
    struggle: f32,
    previous_stick: [f32; 2],
    /// CRadiPad's previous left-stick words (+0x14/+0x18).
    previous_words: [i32; 2],
    retarget_cooldown: f32,
    body_remaining: f32,
    body_offset: f32,
    body_frequency: f32,
    hit_feedback: bool,
    hit_camera_hold: f32,
    hit_camera_level: u8,
}

impl PadControl {
    /// USA3A2480 replaces the selected signal mask, then ORs both masks.
    pub fn function_halt(&mut self, mask: u32, signal: u8) -> io::Result<()> {
        let selected = self
            .function_halt_masks
            .get_mut(usize::from(signal))
            .ok_or_else(|| invalid("pad FunctionHalt signal exceeds its two native slots"))?;
        *selected = mask;
        self.disable_mask = self.function_halt_masks[0] | self.function_halt_masks[1];
        Ok(())
    }

    /// Control vt+40 (USA3A24D0). A pulse already in progress is retained.
    pub fn struggle_feedback(&mut self) {
        if self.body_remaining == 0.0 {
            // 3A24E8..3A2520: cvt.s.w(6); `mul.s` 0x3C8EFA35 by `div.s` 360 / 6.
            use crate::fall_control::ee;
            self.body_remaining = ee::cvt_s_w(6);
            self.body_frequency =
                ee::mul(f32::from_bits(0x3c8e_fa35), ee::div(360.0, ee::cvt_s_w(6)));
        }
    }

    /// Native BodyProc adds each sine increment to Bip01, then removes the
    /// entire accumulated offset on expiry (USA3A31C0).
    pub fn body_feedback_tick(&mut self, sync: f32) -> io::Result<f32> {
        valid_sync(sync)?;
        if self.body_remaining == 0.0 {
            return Ok(0.0);
        }
        // VibrationCharacterBodyProc 3A31E4..3A3250: `sub.s` gfSyncCount while
        // above 0; at or below 0 the offset is returned negated; otherwise
        // `mul.s` 4 * fast_sinf(`mul.s` frequency * remaining) and `add.s`.
        use crate::fall_control::ee;
        if !ee::le(self.body_remaining, 0.0) {
            self.body_remaining = ee::sub(self.body_remaining, sync);
        }
        if ee::le(self.body_remaining, 0.0) {
            self.body_remaining = 0.0;
            let delta = ee::neg(self.body_offset);
            self.body_offset = 0.0;
            Ok(delta)
        } else {
            let delta = ee::mul(
                4.0,
                fast_sincos(ee::mul(self.body_frequency, self.body_remaining))[1],
            );
            self.body_offset = ee::add(self.body_offset, delta);
            Ok(delta)
        }
    }

    /// Control vt+48 only latches a hit. Disabled camera processing retains it.
    pub fn hit_feedback(&mut self) {
        self.hit_feedback = true;
    }

    /// Pad+5C: Deactivate3A4460 restores the camera scale only when set.
    pub fn hit_camera_active(&self) -> bool {
        self.hit_camera_level != 0
    }

    /// USA3A2B70's source camera scale/capture-offset request.
    pub fn hit_camera_tick(&mut self, chain: u8, sync: f32) -> io::Result<Option<HitCameraEffect>> {
        valid_sync(sync)?;
        let mut changed = false;
        if self.hit_feedback && chain > 0 && chain < 6 {
            if chain < self.hit_camera_level {
                self.hit_camera_level = chain - 1;
            }
            self.hit_camera_hold = 18.0;
            changed = true;
        } else if !self.hit_feedback && chain == 0 && self.hit_camera_hold > 0.0 {
            self.hit_camera_hold -= sync;
            changed = self.hit_camera_hold <= 0.0;
        }
        self.hit_feedback = false;
        if !changed {
            return Ok(None);
        }
        let frames = if chain != 0 {
            if self.hit_camera_level != 5 {
                self.hit_camera_level += 1;
            }
            12.0
        } else {
            self.hit_camera_level = 0;
            24.0
        };
        let level = usize::from(self.hit_camera_level);
        Ok(Some(HitCameraEffect {
            scale: [1.0, 1.0, 1.08, 1.24, 1.56, 2.1][level],
            offset_z: [0.0, 0.0, 15.0, 40.0, 70.0, 120.0][level],
            frames,
        }))
    }

    pub fn struggle(&self) -> f32 {
        self.struggle
    }

    pub fn process(
        &mut self,
        pad: Ps2PadState,
        facts: PadFacts,
        sync: f32,
        random: &mut FastRandom,
    ) -> io::Result<PadFrame> {
        valid_sync(sync)?;
        if !facts.volty_percent.is_finite() || facts.camera_look.is_some_and(|v| !finite3(v)) {
            return Err(invalid("non-finite pad control facts"));
        }
        // This shared FastRandom draw happens every90 ticks even when neither
        // confused nor accepting input (0x3A334C..0x3A33F4).
        // 3A334C..3A33F4: `add.s`, `c.lt.s` 90, `mul.s` 2pi * unit.
        self.confusion_elapsed = crate::fall_control::ee::add(self.confusion_elapsed, sync);
        if !crate::fall_control::ee::lt(self.confusion_elapsed, 90.0) {
            self.confusion_angle = crate::fall_control::ee::mul(TAU, random.next_unit());
            self.confusion_elapsed = 0.0;
        }
        let held = if pad.connected { pad.held } else { 0 };
        let pressed = if pad.connected { pad.pressed } else { 0 };
        // ControlPad::Process 3A3450..3A35D4 reads CRadiPad's lanes rather
        // than the raw axes: GetAnalogDistanceDiffer 2BDCF0 (integer word
        // differences), the clamped radius +0x40 and its previous copy +0x48
        // (0 for a disconnected pad), and the cvt.w.s words +4/+8.
        let stick = pad.native_stick_position();
        let words = pad.native_analog_words();
        let analog_difference = if pad.connected {
            word_distance(self.previous_words, [words[0], words[1]])
        } else {
            0.0
        };
        let (magnitude, previous_magnitude) = if pad.connected {
            (stick_radius(stick), stick_radius(self.previous_stick))
        } else {
            (0.0, 0.0)
        };
        self.previous_stick = stick;
        self.previous_words = [words[0], words[1]];
        let word_stick = [
            crate::fall_control::ee::cvt_s_w(words[0]),
            crate::fall_control::ee::cvt_s_w(words[1]),
        ];

        let mut square = false;
        let mut chord = false;
        let mut double_cross = false;
        if pressed & pad::SQUARE != 0 {
            self.square_window = 6.0;
        }
        if pressed & pad::CROSS != 0 {
            self.cross_window = 6.0;
            if self.double_cross_window == 0.0 {
                self.double_cross_window = 18.0;
            } else {
                double_cross = true;
                self.double_cross_window = 0.0;
            }
            self.cross_press_timer = 4.0; // USA rodata0x3F1EE0 = 0x40800000.
        }
        if held & pad::SQUARE != 0 {
            if self.square_window > 0.0 {
                if self.cross_window > 0.0 {
                    chord = true;
                    self.square_window = 0.0;
                    self.cross_window = 0.0;
                } else {
                    self.square_window -= sync;
                    if self.square_window <= 0.0 {
                        square = true;
                        self.square_window = 0.0;
                        self.cross_window = 0.0;
                    }
                }
            }
        } else if self.square_window > 0.0 {
            square = true;
            self.square_window = 0.0;
            self.cross_window = 0.0;
        }
        native_countdown(&mut self.cross_window, sync);
        let guard = held & pad::CROSS != 0 && !chord && !double_cross;
        let initial_guard = self.cross_press_timer != 0.0;
        native_countdown(&mut self.double_cross_window, sync);
        native_countdown(&mut self.cross_press_timer, sync);

        // 3A38F8..3A3968: `mul.s` scale * difference, then `add.s` 1 per
        // Cross and Circle press.
        self.struggle = if self.disable_mask & disable::STRUGGLE != 0 {
            0.0
        } else {
            use crate::fall_control::ee;
            ee::add(
                ee::add(
                    ee::mul(ANALOG_SCALE, analog_difference),
                    if pressed & pad::CROSS != 0 { 1.0 } else { 0.0 },
                ),
                if pressed & pad::CIRCLE != 0 { 1.0 } else { 0.0 },
            )
        };
        let mut out = PadFrame {
            get_up: facts.public_status == 10,
            camera_enabled: self.disable_mask & disable::CAMERA == 0,
            struggle: self.struggle,
            ..PadFrame::default()
        };

        // The guard refusal is edge-triggered before movement/dispatch. All
        // other disabled actions remain eligible to consume dispatch priority.
        if guard && pressed & pad::CROSS != 0 && self.refuses(disable::GUARD) {
            out.refusal_sounds += 1;
        }
        let direction = camera_relative(word_stick, facts.camera_look);
        if self.disable_mask & disable::MOVEMENT != 0 {
            if self.refuses(disable::MOVEMENT) {
                out.refusal_sounds += 1;
            }
        } else if !facts.scripted_movement {
            // ControlPad::CharacterMove 3A2D78..3A2E3C: VU0 (x*x + y*y) +
            // z*z; above 1 (`c.le.s`), w = 0 and the COP1 length
            // sqrt.s(w*w + (z*z + (x*x + y*y))), `div.s` 1 by it, VU0 `vmulx`.
            use crate::fall_control::ee;
            let mut move_direction = direction;
            let [x, y, z] = move_direction;
            let square = crate::vu0::length2([x, y, z]);
            if !ee::le(square, 1.0) {
                let length = ee::sqrt(ee::add(
                    0.0,
                    ee::add(ee::mul(z, z), ee::add(ee::mul(x, x), ee::mul(y, y))),
                ));
                let inverse = ee::div(1.0, length);
                for lane in &mut move_direction {
                    *lane = crate::vu0::mul(*lane, inverse);
                }
            }
            if facts.effective_ailment == 2 {
                move_direction = libm_turn_y(move_direction, self.confusion_angle);
            }
            out.movement = Some(move_direction);
        }
        // 3A3988..3A39B0: radius above the previous one by more than 40.
        let flick = !crate::fall_control::ee::le(magnitude, previous_magnitude)
            && !crate::fall_control::ee::le(
                crate::fall_control::ee::sub(magnitude, previous_magnitude),
                40.0,
            )
            && matches!(facts.public_status, 3 | 4);
        let attempt = if double_cross {
            Some((disable::BACKSTEP, PadAction::BackStep))
        } else if flick {
            Some((disable::MOVEMENT, PadAction::Forward))
        } else if guard {
            Some((
                disable::GUARD,
                PadAction::Guard {
                    initial: initial_guard,
                },
            ))
        } else if chord {
            Some((disable::VOLTY_BREAK, PadAction::VoltyBreak))
        } else if square {
            Some((disable::VOLTY_ATTACK, PadAction::VoltyAttack))
        } else if pressed & pad::CIRCLE != 0 {
            Some((disable::COMBO, PadAction::ComboAttack))
        } else if pressed & pad::L1 != 0 {
            Some((disable::QUICK_TACTICS, PadAction::ItemTacticsMenu))
        } else if pressed & (pad::UP | pad::RIGHT | pad::DOWN | pad::LEFT) != 0 {
            Some((disable::PAUSED_TACTICS, PadAction::FormationMenu))
        } else if pressed & pad::TRIANGLE != 0 {
            Some((disable::CAMP, PadAction::Camp))
        } else {
            None
        };
        if let Some((mask, action)) = attempt {
            if self.disable_mask & mask != 0 {
                if mask != disable::GUARD && self.refuses(mask) {
                    out.refusal_sounds += 1;
                }
            } else {
                let allowed = match action {
                    PadAction::VoltyBreak => {
                        facts.volty_percent >= 1.0
                            && facts.can_first_attack
                            && (facts.character_number != 1
                                || (facts.weapon_type.is_some_and(|t| (1..=4).contains(&t))
                                    && facts.volty_skill))
                    }
                    PadAction::Camp => {
                        facts.can_use_item
                            && facts.active_formation == 0
                            && matches!(facts.public_status, 1 | 2)
                    }
                    _ => true,
                };
                if allowed {
                    out.action = Some(action);
                    if matches!(
                        action,
                        PadAction::ComboAttack | PadAction::VoltyAttack | PadAction::VoltyBreak
                    ) {
                        out.change_random_target =
                            facts.can_first_attack && facts.effective_ailment == 2;
                    }
                    if matches!(action, PadAction::Guard { .. }) {
                        out.unrequest_chain = pressed & pad::CROSS != 0 && facts.chain_number > 0;
                        if facts.effective_ailment != 2
                            && facts.can_rotate
                            // 3A3BF4..3A3C24: VU length of the stick
                            // direction, skipped on `c.eq.s` 0.
                            && !crate::fall_control::ee::eq(0.0, vu_length(direction))
                        {
                            out.guard_facing = Some(direction);
                        }
                    }
                } else if action == PadAction::Camp {
                    out.refusal_sounds += 1;
                }
            }
        }
        Ok(out)
    }

    fn refuses(&self, mask: u32) -> bool {
        self.disable_mask & (mask | disable::REFUSAL_SOUND) == mask | disable::REFUSAL_SOUND
    }

    /// Called after the frame's action dispatch/GetUp. A changed/missing target
    /// drops lock and skips R1 entirely, even if R1 was pressed this frame.
    pub fn finish_input(
        &mut self,
        pressed: u16,
        facts: TargetFacts,
        candidates: &[TargetCandidate],
        sync: f32,
    ) -> io::Result<TargetFrame> {
        valid_sync(sync)?;
        let (search, target) = if self.disable_mask & disable::SEARCH_TARGET == 0 {
            self.search_target(facts, candidates, sync)?
        } else {
            (TargetSearch::Kept, facts.current_target)
        };
        let mut refusal_sounds = 0;
        if search != TargetSearch::Kept {
            self.locked = false;
        } else if pressed & pad::R1 != 0 {
            if self.disable_mask & disable::LOCK_ON == 0 {
                self.locked = !self.locked;
            } else if self.refuses(disable::LOCK_ON) {
                refusal_sounds = 1;
            }
        }
        let lock_changed = (self.locked != self.previous_lock).then_some(self.locked);
        self.previous_lock = self.locked;
        Ok(TargetFrame {
            search,
            target,
            lock_changed,
            target_sound: search == TargetSearch::Changed,
            refusal_sounds,
        })
    }

    pub fn search_target(
        &mut self,
        facts: TargetFacts,
        candidates: &[TargetCandidate],
        sync: f32,
    ) -> io::Result<(TargetSearch, Option<ActorId>)> {
        valid_sync(sync)?;
        let force = facts.current_target.is_none() || !facts.current_live;
        if !force {
            if self.locked {
                return Ok((TargetSearch::Kept, facts.current_target));
            }
            if self.retarget_cooldown > 0.0 {
                self.retarget_cooldown -= sync;
                return Ok((TargetSearch::Kept, facts.current_target));
            }
            if !matches!(facts.public_status, 1 | 2 | 5) {
                return Ok((TargetSearch::Kept, facts.current_target));
            }
        }
        if candidates.len() > ACTOR_SLOTS
            || !finite3(facts.position)
            || !facts.facing_yaw.is_finite()
        {
            return Err(invalid("invalid automatic target snapshot"));
        }
        let mut sorted = Vec::with_capacity(candidates.len());
        for candidate in candidates {
            if usize::from(candidate.actor.index) >= ACTOR_SLOTS || !finite3(candidate.position) {
                return Err(invalid("invalid automatic target candidate"));
            }
            if candidate.can_target && candidate.actor != facts.owner {
                // SortByDistanceNear 3B6F80 -> QuickSort 3BAAF0: VU0 `vsub`
                // origin - candidate, (x*x + y*y) + z*z, VSQRT.
                let distance = vu_length(ee_delta(facts.position, candidate.position));
                if !distance.is_finite() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "automatic target distance overflow: owner={:?} position={:?}; candidate={:?} position={:?}",
                            facts.owner, facts.position, candidate.actor, candidate.position,
                        ),
                    ));
                }
                sorted.push((*candidate, distance));
            }
        }
        if sorted.is_empty() {
            return Ok((TargetSearch::Nothing, None));
        }
        // Retain the native sort's candidate order, including pivot swaps.
        native_distance_sort(&mut sorted);
        let nearest = sorted[0].0.actor;
        let pick = sorted
            .iter()
            .find_map(|(candidate, distance)| {
                use crate::fall_control::ee;
                let delta = ee_delta(facts.position, candidate.position);
                // SieveByDistance(1500, false) 3A2750 -> 3B65F0/3B7170: Y
                // zeroed, VU (x*x + 0) + z*z against `mul.s` 1500*1500,
                // kept on `c.lt.s`.
                let horizontal = ee::add(
                    ee::add(ee::mul(delta[0], delta[0]), 0.0),
                    ee::mul(delta[2], delta[2]),
                );
                if !ee::lt(horizontal, ee::mul(1500.0, 1500.0)) {
                    return None;
                }
                // SearchTarget 3A2880..3A2A34: pi + atan2f(dx, dz), the
                // fmodf-folded difference to the facing, and the cone
                // 0x3C0EFA35 + (0x3F84EC9E - sqrt.s(0x3A2EC33E * (0x3F8A09BB * d))).
                let bearing = ee::add(PI, crate::world::fall_ground::atan2f(delta[0], delta[2]));
                let cone = ee::add(
                    f32::from_bits(0x3c0e_fa35),
                    ee::sub(
                        f32::from_bits(0x3f84_ec9e),
                        ee::sqrt(ee::mul(
                            f32::from_bits(0x3a2e_c33e),
                            ee::mul(f32::from_bits(0x3f8a_09bb), *distance),
                        )),
                    ),
                );
                ee::lt(folded_difference(facts.facing_yaw, bearing), cone)
                    .then_some(candidate.actor)
            })
            .or_else(|| force.then_some(nearest));
        let Some(pick) = pick else {
            return Ok((TargetSearch::Kept, facts.current_target));
        };
        if Some(pick) == facts.current_target {
            return Ok((TargetSearch::Kept, facts.current_target));
        }
        self.retarget_cooldown = 10.0;
        Ok((TargetSearch::Changed, Some(pick)))
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.disable_mask);
        for mask in self.function_halt_masks {
            fold(mask);
        }
        fold(u32::from(self.hit_feedback));
        fold(u32::from(self.hit_camera_level));
        fold(u32::from(self.locked));
        fold(u32::from(self.previous_lock));
        for v in [
            self.square_window,
            self.cross_window,
            self.double_cross_window,
            self.cross_press_timer,
            self.confusion_angle,
            self.confusion_elapsed,
            self.struggle,
            self.previous_stick[0],
            self.previous_stick[1],
            self.retarget_cooldown,
            self.body_remaining,
            self.body_offset,
            self.body_frequency,
            self.hit_camera_hold,
        ] {
            fold(v.to_bits());
        }
        for word in self.previous_words {
            fold(word as u32);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HitCameraEffect {
    pub scale: f32,
    pub offset_z: f32,
    pub frames: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TargetFacts {
    pub owner: ActorId,
    pub current_target: Option<ActorId>,
    pub current_live: bool,
    pub position: [f32; 3],
    pub facing_yaw: f32,
    pub public_status: u8,
}
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TargetCandidate {
    pub actor: ActorId,
    pub position: [f32; 3],
    /// Prepared CBtlCharacterSearcher::SieveByCanTarget membership.
    pub can_target: bool,
}

/// CRadiPad::ReadPad 2BE190..2BE1E8, the left radius stored at +0x40:
/// `mul.s`, `add.s` x*x + y*y of the normalized floats, `sqrt.s`, 90 unless
/// below it (`c.lt.s`).
fn stick_radius([x, y]: [f32; 2]) -> f32 {
    use crate::fall_control::ee;
    let root = ee::sqrt(ee::add(ee::mul(x, x), ee::mul(y, y)));
    if ee::lt(root, 90.0) { root } else { 90.0 }
}
/// CRadiPad::GetAnalogDistanceDiffer 2BDD28..2BDD60: previous - current word
/// (`subu`), `cvt.s.w`, squares, `add.s`, `sqrt.s`.
fn word_distance(previous: [i32; 2], current: [i32; 2]) -> f32 {
    use crate::fall_control::ee;
    let x = ee::cvt_s_w(previous[0].wrapping_sub(current[0]));
    let y = ee::cvt_s_w(previous[1].wrapping_sub(current[1]));
    ee::sqrt(ee::add(ee::mul(x, x), ee::mul(y, y)))
}
/// `sub.s` (or VU `vsub`) per lane, `a - b`.
fn ee_delta(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|axis| crate::fall_control::ee::sub(a[axis], b[axis]))
}
/// The searcher's inline VU0 length: `vmul`, `vadday`/`vmaddz` giving
/// (x*x + y*y) + z*z, then VSQRT.
fn vu_length(v: [f32; 3]) -> f32 {
    crate::vu0::length(v)
}
/// SearchTarget 3A2908..3A2A04: fmodf both angles by 2pi (`add.s` 2pi below
/// zero), `sub.s` bearing - facing (facing - bearing when negative), 2pi - d
/// above pi, absolute value.
pub(crate) fn folded_difference(facing: f32, bearing: f32) -> f32 {
    use crate::{fall_control::ee, world::fall_ground::fmodf};
    let wrap = |angle: f32| {
        let value = fmodf(angle, TAU);
        if ee::lt(value, 0.0) {
            ee::add(value, TAU)
        } else {
            value
        }
    };
    let facing = wrap(facing);
    let bearing = wrap(bearing);
    let mut difference = ee::sub(bearing, facing);
    if ee::lt(difference, 0.0) {
        difference = ee::sub(facing, bearing);
    }
    if ee::lt(PI, difference) {
        difference = ee::sub(TAU, difference);
    }
    f32::from_bits(difference.to_bits() & 0x7fff_ffff)
}

// USA searcher QuickSort 3BAAF0 (SortByDistanceNear 3B9370 instance): first
// element pivot, two/three element networks, and a swap only on a strict
// `c.lt.s` (equal distances keep their order). The pivot partition can change the order of
// equal distances in a pool larger than three; Rust's stable sort cannot stand
// in for the native candidate order.
fn native_distance_sort(values: &mut [(TargetCandidate, f32)]) {
    let pair = |values: &mut [(TargetCandidate, f32)], a: usize, b: usize| {
        if crate::fall_control::ee::lt(values[b].1, values[a].1) {
            values.swap(a, b);
        }
    };
    match values.len() {
        0 | 1 => (),
        2 => pair(values, 0, 1),
        3 => {
            pair(values, 0, 1);
            pair(values, 0, 2);
            pair(values, 1, 2);
        }
        _ => {
            let mut partition = 0;
            for candidate in 1..values.len() {
                if crate::fall_control::ee::lt(values[candidate].1, values[0].1) {
                    partition += 1;
                    values.swap(partition, candidate);
                }
            }
            values.swap(0, partition);
            let (before, after) = values.split_at_mut(partition);
            native_distance_sort(before);
            native_distance_sort(&mut after[1..]);
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[repr(i8)]
pub enum TargetSearch {
    Kept = 0,
    Changed = -1,
    Nothing = -2,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TargetFrame {
    pub search: TargetSearch,
    pub target: Option<ActorId>,
    pub lock_changed: Option<bool>,
    pub target_sound: bool,
    pub refusal_sounds: u8,
}

/// `ChangeRandomTarget` is an ailment2-only operation. The caller supplies the
/// current SieveByCanTarget result in native pool order. Empty lists clear the
/// target without consuming Random(n); ordinary attacks consume no draw.
pub fn confusion_target(
    ailment: u8,
    candidates: &[ActorId],
    random: &mut EngineRandom,
) -> io::Result<Option<Option<ActorId>>> {
    if ailment != 2 {
        return Ok(None);
    }
    if candidates.len() > ACTOR_SLOTS
        || candidates
            .iter()
            .any(|id| usize::from(id.index) >= ACTOR_SLOTS)
    {
        return Err(invalid("invalid confusion target snapshot"));
    }
    Ok(Some(if candidates.is_empty() {
        None
    } else {
        Some(candidates[random.draw_modulo(candidates.len() as u32) as usize])
    }))
}

fn native_countdown(value: &mut f32, sync: f32) {
    // Retail retains a negative overshoot until the following Process. The
    // double-tap detector deliberately tests equality with0, not <=0.
    if *value > 0.0 {
        *value -= sync;
    } else {
        *value = 0.0;
    }
}
/// ControlPad::Process 3A35B8..3A38D8: `mul.s` by the analog scale, then
/// atan2f(look.z, look.x), fmodf(0x4096CBE4 - angle, 2pi) with `add.s` 2pi
/// below zero, `sub.s` pi/2, fast_sincosf, and the `mula.s`/`madd.s` pairs
/// (taken as product then sum, each an EE operation).
fn camera_relative([x, y]: [f32; 2], look: Option<[f32; 3]>) -> [f32; 3] {
    use crate::{
        fall_control::ee,
        world::fall_ground::{atan2f, fmodf},
    };
    let [mut x_out, z_in] = [ee::mul(y, ANALOG_SCALE), ee::mul(x, ANALOG_SCALE)];
    let mut z_out = z_in;
    if let Some(look) = look {
        let mut yaw = fmodf(
            ee::sub(f32::from_bits(0x4096_cbe4), atan2f(look[2], look[0])),
            TAU,
        );
        if ee::lt(yaw, 0.0) {
            yaw = ee::add(yaw, TAU);
        }
        let [cos, sin] = fast_sincos(ee::sub(yaw, HALF_PI));
        let x_in = x_out;
        x_out = ee::add(ee::mul(x_in, cos), ee::mul(z_in, sin));
        z_out = ee::add(ee::mul(x_in, ee::neg(sin)), ee::mul(z_in, cos));
    }
    [x_out, 0.0, z_out]
}
/// The battle Y turn: libm sinf 1214D0 and cosf 1212F8 of the angle into an
/// identity matrix at (0,0) = c, (0,2) = -s (`neg.s`), (2,0) = s, (2,2) = c,
/// then VU0 `vmulax`, `vmadday`, `vmaddaz`, `vmaddw` of the vector (its w
/// lane 0). ControlPad::CharacterMove 3A2EA8..3A3068 (confusion, angle
/// +0x30); MoveStandard State_Run_MoveToDirection 3A89E4..3A8AF8,
/// MoveToPoint 3A8F0C.., MoveToChara 3A9314..3A9404 (angle +0x50).
pub(crate) fn libm_turn_y([x, y, z]: [f32; 3], angle: f32) -> [f32; 3] {
    use crate::vu0;
    let sine = crate::libm_trig::sinf(angle);
    let cosine = crate::libm_trig::cosf(angle);
    let rows = [
        [cosine, 0.0, -sine],
        [0.0, 1.0, 0.0],
        [sine, 0.0, cosine],
        [0.0, 0.0, 0.0],
    ];
    let lane = |i: usize| {
        let acc = vu0::madd(vu0::mul(rows[0][i], x), rows[1][i], y);
        vu0::madd(vu0::madd(acc, rows[2][i], z), rows[3][i], 0.0)
    };
    [lane(0), lane(1), lane(2)]
}
pub(crate) fn finite3(v: [f32; 3]) -> bool {
    v.into_iter().all(f32::is_finite)
}
pub(crate) fn valid_sync(sync: f32) -> io::Result<()> {
    if sync.is_finite() && sync >= 0.0 {
        Ok(())
    } else {
        Err(invalid("invalid combat sync count"))
    }
}
fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Escape controller's60-tick departure is independent of animation timing.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct EscapeControl {
    phase: u8,
    remaining: f32,
}
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EscapeFrame {
    pub direction: Option<f32>,
    pub get_up: bool,
    pub escaped: bool,
}
impl EscapeControl {
    pub fn phase(&self) -> u8 {
        self.phase
    }
    pub fn escaped(&self) -> bool {
        self.phase == 2
    }
    pub fn process(
        &mut self,
        position: [f32; 3],
        facing: f32,
        nearest_landscape: Option<[f32; 3]>,
        public_status: u8,
        sync: f32,
    ) -> io::Result<EscapeFrame> {
        valid_sync(sync)?;
        if !finite3(position)
            || !facing.is_finite()
            || nearest_landscape.is_some_and(|v| !finite3(v))
        {
            return Err(invalid("invalid escape geometry"));
        }
        let mut direction = None;
        if self.phase == 0 {
            // ControlEscape::Process 3A0E18..3A0E30: atan2f of the `sub.s`
            // deltas to the nearest landscape point.
            direction = Some(nearest_landscape.map_or(facing, |point| {
                crate::world::fall_ground::atan2f(
                    crate::fall_control::ee::sub(point[0], position[0]),
                    crate::fall_control::ee::sub(point[2], position[2]),
                )
            }));
            self.remaining = 60.0;
            self.phase = 1;
        } else if self.phase == 1 {
            // 3A0F3C..3A0F40: `sub.s` sync, then `c.le.s` against 0.
            self.remaining = crate::fall_control::ee::sub(self.remaining, sync);
            if crate::fall_control::ee::le(self.remaining, 0.0) {
                self.phase = 2;
            }
        }
        Ok(EscapeFrame {
            direction,
            get_up: public_status == 10,
            escaped: self.escaped(),
        })
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.phase));
        fold(self.remaining.to_bits());
    }
}

/// Formation and inactive/paused ComThink controllers make this same request.
pub fn automatic_get_up(public_status: u8) -> bool {
    public_status == 10
}

/// Action +294/+298/+29C keeps a requested character turn through motions
/// that temporarily prohibit rotation. The action's finite facing timer is
/// a separate request and takes precedence when it is nonzero.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BattleRotationControl {
    pub target: Option<ActorId>,
    pub angle: f32,
    /// 0 absent, 1 captured, 2 waiting for IsCanRotate.
    pub state: u8,
}
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum RotationEffect {
    Capture { target: ActorId, angle: f32 },
    Freeze,
}
impl BattleRotationControl {
    pub fn stop(&mut self) {
        self.target = None;
        self.state = 0;
    }
    pub fn request(
        &mut self,
        target: ActorId,
        angle: f32,
        can_rotate: bool,
    ) -> io::Result<Option<RotationEffect>> {
        if usize::from(target.index) >= ACTOR_SLOTS || !angle.is_finite() {
            return Err(invalid("invalid retained battle rotation request"));
        }
        self.target = Some(target);
        self.angle = angle;
        self.state = if can_rotate { 1 } else { 2 };
        Ok(can_rotate.then_some(RotationEffect::Capture { target, angle }))
    }
    pub fn process(&mut self, can_rotate: bool, target_holding: bool) -> Option<RotationEffect> {
        let target = self.target?;
        if target_holding {
            self.stop();
            return Some(RotationEffect::Freeze);
        }
        if self.state == 1 && !can_rotate {
            self.state = 2;
            Some(RotationEffect::Freeze)
        } else if self.state == 2 && can_rotate {
            self.state = 1;
            Some(RotationEffect::Capture {
                target,
                angle: self.angle,
            })
        } else {
            None
        }
    }
    pub fn character_deleted(&mut self, deleted: ActorId) {
        if self.target == Some(deleted) {
            self.stop();
        }
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        super::character::fold_actor(self.target, fold);
        fold(self.angle.to_bits());
        fold(u32::from(self.state));
    }
}

/// Battle camera controller (USA 0x388B10). Field camera ownership remains in
/// the world; these commands retain its separate stored/request accelerations.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BattleCameraControl {
    timer: f32,
    previous_analog: f32,
}
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CameraFacts {
    pub yaw: f32,
    pub pending_yaw: Option<f32>,
    pub rotating: bool,
    pub locked: bool,
    pub mode: u8,
    pub player_yaw: Option<f32>,
    pub target_yaw: Option<f32>,
}
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum CameraEffect {
    Snap {
        yaw: f32,
    },
    Rotate {
        yaw: f32,
        max_speed: f32,
        stored_acceleration: f32,
        request_acceleration: f32,
    },
    /// Clears pending yaw and camera byte0x61; AddAcceleration(delta,true).
    Orbit {
        delta: f32,
        max_speed: f32,
        stored_acceleration: f32,
    },
}
/// CBtlCamera::Run's angle wrap (388BD4..388C04 and its copies): `fmodf`
/// by 2pi (0x40C90FDB), then `add.s` 2pi when `c.lt.s` 0.
fn camera_wrap(angle: f32) -> f32 {
    use crate::{fall_control::ee, world::fall_ground::fmodf};
    let value = fmodf(angle, TAU);
    if ee::lt(value, 0.0) {
        ee::add(value, TAU)
    } else {
        value
    }
}

/// CBtlCamera::Run 388C48..388CC4 (and 388EF8.., 3890C8..): with a =
/// wrap(target) and c = wrap(current), d = `sub.s` c - a, or a - c when that
/// is negative; past pi (`c.lt.s`) d = `sub.s` 2pi - d; the sign flips are
/// dropped by the `abs.s` every caller takes.
fn camera_difference(target: f32, current: f32) -> f32 {
    use crate::fall_control::ee;
    let a = camera_wrap(target);
    let c = camera_wrap(current);
    let mut d = ee::sub(c, a);
    if ee::lt(d, 0.0) {
        d = ee::sub(a, c);
    }
    if ee::lt(PI, d) {
        d = ee::sub(TAU, d);
    }
    d.abs()
}

impl BattleCameraControl {
    pub fn process(
        &mut self,
        pad: Ps2PadState,
        mut facts: CameraFacts,
        sync: f32,
    ) -> io::Result<Vec<CameraEffect>> {
        use crate::fall_control::ee;
        valid_sync(sync)?;
        if !facts.yaw.is_finite()
            || [facts.pending_yaw, facts.player_yaw, facts.target_yaw]
                .into_iter()
                .flatten()
                .any(|v| !v.is_finite())
        {
            return Err(invalid("non-finite battle camera facts"));
        }
        // CBtlCamera::Run 388B78..388B94: the CRadiPad radius +0x40, 0 for a
        // disconnected pad.
        let analog = if pad.connected {
            stick_radius(pad.native_stick_position())
        } else {
            0.0
        };
        let pressed = if pad.connected { pad.pressed } else { 0 };
        let held = if pad.connected { pad.held } else { 0 };
        let mut effects = Vec::with_capacity(3);
        if facts.locked {
            if let Some(target) = facts.target_yaw {
                // 388BC0..388CC8: both angles wrapped, the folded difference
                // `c.lt.s` 0x3C567750; the snap stores the wrapped target.
                if ee::lt(
                    camera_difference(target, facts.yaw),
                    f32::from_bits(0x3c56_7750),
                ) {
                    effects.push(CameraEffect::Snap {
                        yaw: camera_wrap(target),
                    });
                } else {
                    effects.push(CameraEffect::Rotate {
                        yaw: target,
                        max_speed: f32::from_bits(0x3e0e_fa35),
                        stored_acceleration: f32::from_bits(0x3b2b_92a6),
                        // f13 retains the0.75-degree comparison constant at
                        // USA388CC0..388D54; +1C stores0.15 separately.
                        request_acceleration: f32::from_bits(0x3c56_7750),
                    });
                }
            }
            self.previous_analog = analog;
            return Ok(effects);
        }
        let snap = match pressed & (pad::L3 | pad::R3) {
            pad::L3 => facts.target_yaw,
            pad::R3 => facts.player_yaw,
            _ => None,
        };
        if let Some(yaw) = snap {
            effects.push(CameraEffect::Rotate {
                yaw,
                max_speed: f32::from_bits(0x3d56_7750),
                stored_acceleration: f32::from_bits(0x3a37_02d3),
                request_acceleration: f32::from_bits(0x3ae4_c388),
            });
            facts.pending_yaw = Some(yaw);
            facts.rotating = true;
            self.timer = -120.0;
        }
        let auto = match facts.mode {
            0 => None,
            1 => facts.player_yaw,
            _ => facts.target_yaw,
        };
        if let Some(yaw) = auto {
            // 388E54..388F80: the pending yaw (+8, -100 = none) or +4.
            let difference = camera_difference(yaw, facts.pending_yaw.unwrap_or(facts.yaw));
            let mut rotate = false;
            if ee::lt(self.timer, 0.0) {
                // 389208..389260: `sub.s` previous - analog, `neg.s` when
                // negative, `c.le.s` 20; `add.s` gfSyncCount.
                let mut moved = ee::sub(self.previous_analog, analog);
                if ee::lt(moved, 0.0) {
                    moved = ee::neg(moved);
                }
                if ee::le(moved, 20.0) {
                    self.timer = ee::add(self.timer, sync);
                } else {
                    self.timer = 0.0;
                }
            } else if facts.rotating
                || (ee::lt(f32::from_bits(0x3edf_66f3), difference)
                    && ee::lt(difference, f32::from_bits(0x4032_b8c2)))
            {
                rotate = true;
            } else if ee::lt(difference, f32::from_bits(0x3edf_66f3)) {
                self.timer = 0.0;
            } else {
                // 389008..38902C: `add.s`, stored, then `c.lt.s` 120.
                self.timer = ee::add(self.timer, sync);
                rotate = !ee::lt(self.timer, 120.0);
            }
            if rotate {
                // 389040..3891D4: the difference again, against +4 (the
                // current yaw, not the pending one), then `c.le.s` bands;
                // the middle band `sub.s`, `mul.s` 0x3902B8E0, `add.s`.
                let difference = camera_difference(yaw, facts.yaw);
                let (max_speed, request_acceleration) =
                    if !ee::le(difference, f32::from_bits(0x4006_0a92)) {
                        (f32::from_bits(0x3cd6_7750), f32::from_bits(0x3a37_02d3))
                    } else if !ee::le(difference, f32::from_bits(0x3f5f_66f3)) {
                        (
                            ee::add(
                                f32::from_bits(0x3c8e_fa35),
                                ee::mul(
                                    f32::from_bits(0x3902_b8e0),
                                    ee::sub(difference, f32::from_bits(0x3f5f_66f3)),
                                ),
                            ),
                            f32::from_bits(0x3a37_02d3),
                        )
                    } else {
                        (f32::from_bits(0x3c8e_fa35), f32::from_bits(0x39b7_02d3))
                    };
                effects.push(CameraEffect::Rotate {
                    yaw,
                    max_speed,
                    stored_acceleration: f32::from_bits(0x3a37_02d3),
                    request_acceleration,
                });
            }
        }
        let orbit = match held & (pad::L2 | pad::R2) {
            pad::R2 => Some(1.0),
            pad::L2 => Some(-1.0),
            _ => None,
        };
        if let Some(sign) = orbit {
            self.timer = -120.0;
            effects.push(CameraEffect::Orbit {
                delta: sign * f32::from_bits(0x3c0e_fa35),
                max_speed: f32::from_bits(0x3d0e_fa35),
                stored_acceleration: f32::from_bits(0x3ae4_c388),
            });
        }
        self.previous_analog = analog;
        Ok(effects)
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.timer.to_bits());
        fold(self.previous_analog.to_bits());
    }
}

#[cfg(test)]
#[path = "../../tests/unit/combat/control.rs"]
mod tests;
