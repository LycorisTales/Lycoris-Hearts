//! USA active Wave, Wide, Arrow and Square managers (3C4240, 3C2490,
//! 3C1A20, 3C0D00), including Wave's summon owner (3C0320).
//!
//! Calls with native return values are synchronous. The host consumes prepared
//! motion/terrain/effect resources, updates its owners and records commands; it
//! must not manufacture successful allocations or defer a reply to another tick.

use super::formation::{CONTROL_FORMATION, FormationActor, FormationManager, FormationState};
use crate::{
    actors::ActorId,
    particles::math::{HALF_PI, PI, fast_sincos},
};
use std::{io, mem::size_of};

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FormationActionFacts {
    pub actor: FormationActor,
    pub attack_refused: bool,
    pub can_first_attack: bool,
    pub can_rotate: bool,
    pub target: Option<ActorId>,
    pub attack_hits: u32,
    pub attack_guards: u32,
    pub attack_parameter: i32,
    /// Native player character id and instance-low-byte comparison, not team.
    pub pad_controlled: bool,
    /// Collision class +68 bit 3; absence of a collision class is false.
    pub touching_wall: bool,
    /// Sampled node Euler posture, preserving pitch/roll when changing yaw.
    pub posture: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FormationEffectFacts {
    pub actor: ActorId,
    pub owner: Option<ActorId>,
    pub position: [f32; 3],
    pub attack_hits: u32,
    pub attack_guards: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FormationCameraFacts {
    pub target: Option<ActorId>,
    pub coefficient: f32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FormationActionFrame {
    pub sync: f32,
    /// USA 3C0F64 reads sp+410 before a local initializing store; DEBUG has
    /// the same read at 408B7C. A supplied native scratch value is preserved.
    /// Otherwise the portable implementation initializes the sum to zero.
    pub square_accumulator: Option<[f32; 3]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FormationTacticsEnd {
    ArrowScript2,
    SquareStopScript1,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum FormationActionCommand {
    FunctionHalt {
        actor: ActorId,
        mask: u32,
        signal: u8,
    },
    ProhibitAttack {
        actor: ActorId,
        value: bool,
    },
    MoveReflect {
        actor: ActorId,
        value: bool,
    },
    SummonInvincible {
        actor: ActorId,
        value: bool,
    },
    CollisionAttribute {
        actor: ActorId,
        mask: u32,
        value: u32,
    },
    ClearFall {
        actor: ActorId,
    },
    ClearAttackDisplacement {
        actor: ActorId,
    },
    SuckEnd {
        actor: ActorId,
        damaged: bool,
    },
    StopRotation {
        actor: ActorId,
    },
    Idle {
        actor: ActorId,
        force: bool,
    },
    RotateTo {
        actor: ActorId,
        yaw: f32,
        force: bool,
    },
    SetPosition {
        actor: ActorId,
        position: [f32; 3],
    },
    SetPosture {
        actor: ActorId,
        posture: [f32; 3],
    },
    SetDiffer {
        actor: ActorId,
        delta: [f32; 3],
    },
    MoveToDirection {
        actor: ActorId,
        direction: i32,
        speed: f32,
        yaw: f32,
        flags: u32,
    },
    MoveStop {
        actor: ActorId,
    },
    Forward {
        actor: ActorId,
        direction: i32,
        speed: f32,
        reverse: bool,
    },
    Bend {
        actor: ActorId,
        kind: u8,
        first: f32,
        second: f32,
        third: f32,
    },
    RushFlag {
        actor: ActorId,
        value: bool,
    },
    Attack {
        actor: ActorId,
        attack: i16,
        target: Option<ActorId>,
    },
    MagicCharge {
        actor: ActorId,
        kind: u8,
        target: Option<ActorId>,
    },
    SelectFormationAttack {
        actor: ActorId,
    },
    TacticsEffect {
        owner: ActorId,
        attack_type: u32,
        character: u32,
        sub_type: u32,
    },
    EndTactics {
        effect: ActorId,
        mode: FormationTacticsEnd,
    },
    PutHitmark {
        kind: u32,
        position: [f32; 3],
        yaw: f32,
        random_rotate: bool,
    },
    /// SwitchMotionDirect with the owner's saved motion or current slot;
    /// remaining parameters are the native zero/zero/zero/one values.
    StopHitmark {
        effect: ActorId,
    },
    Shockwave {
        leader: ActorId,
        owner: ActorId,
        radius: f32,
        attack_type: u32,
        sub_type: i32,
    },
    TerrainHeight {
        position: [f32; 3],
    },
    NearestTerrainPoint {
        position: [f32; 3],
    },
    CrossTerrainLine {
        from: [f32; 3],
        to: [f32; 3],
    },
    CameraFacts,
    CameraCoefficient {
        coefficient: f32,
        frames: f32,
    },
    ReserveWaveSummon {
        actor: ActorId,
    },
    AllocateHermite,
    /// Three zero-tangent AddControlPoint calls, then CalcTangent(true,true).
    ConfigureHermite {
        controller: u32,
        times: [f32; 3],
        points: [[f32; 3]; 3],
    },
    SampleHermite {
        controller: u32,
        time: f32,
    },
    ReleaseHermite {
        controller: u32,
    },
    SummonEffect {
        actor: ActorId,
    },
    DeleteSummonEffect {
        effect: u32,
        finish: bool,
    },
    ProcessSummonEffect {
        effect: u32,
    },
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum FormationActionReply {
    None,
    Bool(bool),
    Int(i32),
    Float(f32),
    Actor(Option<ActorId>),
    Controller(Option<u32>),
    Vector([f32; 3]),
    Point(Option<[f32; 3]>),
    Camera(Option<FormationCameraFacts>),
}

pub trait FormationActionHost {
    fn actor(&self, actor: ActorId) -> io::Result<FormationActionFacts>;
    /// Native SieveByEffect order. A deleted effect must disappear immediately.
    fn effects(&self) -> &[FormationEffectFacts];
    fn execute(&mut self, command: FormationActionCommand) -> io::Result<FormationActionReply>;
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum WaveMemberStage {
    #[default]
    WaitingAttack,
    WaitingContact,
    Summoning,
    Rotating,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum WaveSummonStage {
    #[default]
    Delayed,
    Moving,
    Finishing,
    Finished,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct WaveSummonState {
    pub stage: WaveSummonStage,
    pub target: [f32; 3],
    pub delay: f32,
    pub remaining: f32,
    pub controller: Option<u32>,
    pub effect: Option<u32>,
    pub posture: [f32; 3],
}
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct WaveMemberState {
    pub stage: WaveMemberStage,
    pub yaw: f32,
    pub summon: Option<WaveSummonState>,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct WideMemberState {
    pub stage: u8,
    pub start_yaw: f32,
    pub target_yaw: f32,
    pub effect_count: Option<u8>,
    pub shockwave: bool,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ArrowState {
    pub active: bool,
    pub timer: f32,
    pub wall_carry: f32,
    pub rush: Option<ActorId>,
    pub hitmark: Option<ActorId>,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SquareStage {
    #[default]
    Ready,
    Spinning,
    Cooldown,
}
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SquareState {
    pub ready: [bool; 4],
    pub active: [bool; 4],
    pub stage: SquareStage,
    pub spin: Option<ActorId>,
    pub center: [f32; 3],
    pub radius: f32,
    pub angles: [f32; 4],
    pub timer: f32,
    pub cooldown: f32,
    pub camera_coefficient: Option<f32>,
}
impl Default for SquareState {
    fn default() -> Self {
        Self {
            ready: [false; 4],
            active: [false; 4],
            stage: SquareStage::Ready,
            spin: None,
            center: [0.0; 3],
            radius: 0.0,
            angles: [0.0; 4],
            timer: 0.0,
            cooldown: 0.0,
            camera_coefficient: None,
        }
    }
}
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FormationActionState {
    pub wave: [WaveMemberState; 4],
    pub wide: [WideMemberState; 4],
    pub arrow: ArrowState,
    pub square: SquareState,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn vector(value: [f32; 3]) -> io::Result<[f32; 3]> {
    if value.iter().any(|v| !v.is_finite()) {
        Err(invalid("non-finite native formation vector"))
    } else {
        Ok(value)
    }
}
// Wave 3C464C divides by the XZ length; Summon 3C0448 calls Normalize3,
// whose RSQRT.S is at 1EB6C8. Neither has a zero-vector branch. EE division
// and reciprocal-square-root saturate instead of producing IEEE infinity,
// so multiplying their finite result by a zero lane leaves that lane zero.
// This uses the same finite f32 representation as battle_geometry::ee_div;
// PCSX2 FPU.cpp checkDivideByZero/RSQRT_S qualify the exponent-zero case.
/// `div.s` 1 / length (3C464C): an EE quotient; a zero or denormal length
/// gives the host's finite maximum standing in for the EE's +/-Fmax word.
fn ee_normalization_reciprocal(length: f32) -> f32 {
    if length.to_bits() & 0x7f80_0000 == 0 {
        f32::MAX.copysign(length)
    } else {
        crate::fall_control::ee::div(1.0, length)
    }
}
/// `min.s`.
fn ee_min(a: f32, b: f32) -> f32 {
    if crate::fall_control::ee::lt(b, a) {
        b
    } else {
        a
    }
}
fn emit(host: &mut impl FormationActionHost, command: FormationActionCommand) -> io::Result<()> {
    if host.execute(command)? == FormationActionReply::None {
        Ok(())
    } else {
        Err(invalid("formation command returned an unexpected reply"))
    }
}
fn actor_reply(
    host: &mut impl FormationActionHost,
    command: FormationActionCommand,
) -> io::Result<Option<ActorId>> {
    match host.execute(command)? {
        FormationActionReply::Actor(value) => Ok(value),
        _ => Err(invalid("formation creation requires a native actor reply")),
    }
}
fn point_reply(
    host: &mut impl FormationActionHost,
    command: FormationActionCommand,
) -> io::Result<Option<[f32; 3]>> {
    match host.execute(command)? {
        FormationActionReply::Point(value) => value.map(vector).transpose(),
        _ => Err(invalid(
            "formation terrain query requires a native point reply",
        )),
    }
}
fn height(host: &mut impl FormationActionHost, position: [f32; 3]) -> io::Result<f32> {
    match host.execute(FormationActionCommand::TerrainHeight { position })? {
        FormationActionReply::Float(value) if value.is_finite() => Ok(value),
        _ => Err(invalid(
            "formation height query has no finite native result",
        )),
    }
}
fn sample_hermite(
    host: &mut impl FormationActionHost,
    controller: u32,
    time: f32,
) -> io::Result<[f32; 3]> {
    match host.execute(FormationActionCommand::SampleHermite { controller, time })? {
        FormationActionReply::Vector(value) => vector(value),
        _ => Err(invalid("Wave Hermite sample returned no vector")),
    }
}
fn rotate(host: &mut impl FormationActionHost, actor: ActorId, yaw: f32) -> io::Result<bool> {
    if !yaw.is_finite() {
        return Err(invalid("non-finite formation direction"));
    }
    match host.execute(FormationActionCommand::RotateTo {
        actor,
        yaw,
        force: false,
    })? {
        FormationActionReply::Int(value) => Ok(value >= 0),
        _ => Err(invalid(
            "formation rotation requires its native acceptance result",
        )),
    }
}
fn halt(host: &mut impl FormationActionHost, actor: ActorId, active: bool) -> io::Result<()> {
    emit(
        host,
        FormationActionCommand::FunctionHalt {
            actor,
            mask: if active { 0x7f } else { 0 },
            signal: 1,
        },
    )
}
fn contacts(hits: u32, guards: u32) -> bool {
    hits.wrapping_add(guards) != 0
}
fn effect(host: &impl FormationActionHost, id: ActorId) -> Option<FormationEffectFacts> {
    host.effects()
        .iter()
        .find(|effect| effect.actor == id)
        .copied()
}
/// The managers' bearings (Square 3C10A8, Arrow 3C1B30/3C1D58, Wave
/// 3C4518/3C4898): atan2f 121678 of the `sub.s` deltas to - from.
fn direction(to: [f32; 3], from: [f32; 3]) -> f32 {
    use crate::fall_control::ee;
    crate::world::fall_ground::atan2f(ee::sub(to[0], from[0]), ee::sub(to[2], from[2]))
}
/// Wave 3C4960..3C4A6C / Wide 3C2704..3C27E8: fmodf both yaws by 2pi
/// (`add.s` 2pi below zero), the folded `sub.s` difference, `abs.s`, and
/// `c.lt.s` against 5 degrees.
fn close_yaw(target: f32, current: f32) -> bool {
    crate::fall_control::ee::lt(
        super::control::folded_difference(target, current),
        f32::from_bits(0x3db2_b8c2),
    )
}
fn previous(manager: &FormationManager, slot: usize) -> Option<usize> {
    (1..4)
        .map(|offset| (slot + 4 - offset) % 4)
        .find(|slot| manager.members[*slot].is_some())
}
fn link_cost(amount: f32, revision: i16) -> f32 {
    amount * ((100 - i32::from(revision.min(100))) as f32 / 100.0)
}

impl FormationActionState {
    pub fn retained_bytes(&self) -> usize {
        size_of::<Self>()
    }
    pub fn can_finish(&self, id: i32) -> bool {
        match id {
            1 => self.wave.iter().all(|member| member.summon.is_none()),
            7 => !self.arrow.active,
            9 => self.square.stage != SquareStage::Spinning,
            _ => true,
        }
    }
    pub fn mark_square_ready(&mut self, slot: u8, ready: bool) -> io::Result<()> {
        let target = self
            .square
            .ready
            .get_mut(usize::from(slot))
            .ok_or_else(|| invalid("Square readiness slot is outside 0..3"))?;
        *target = ready;
        Ok(())
    }
    fn sync_flags(&self, manager: &mut FormationManager) {
        manager.wave_effects = self.wave.map(|member| member.summon.is_some());
        manager.rush_active = self.arrow.active;
        manager.spin_active = self.square.stage == SquareStage::Spinning;
    }
    pub fn pre_base(
        &mut self,
        manager: &mut FormationManager,
        host: &mut impl FormationActionHost,
        frame: FormationActionFrame,
    ) -> io::Result<()> {
        Self::validate_frame(frame)?;
        if manager.id == 7 && manager.state == FormationState::Active {
            self.tick_arrow(manager, host, frame.sync)?;
        }
        self.sync_flags(manager);
        Ok(())
    }
    pub fn post_base(
        &mut self,
        manager: &mut FormationManager,
        host: &mut impl FormationActionHost,
        frame: FormationActionFrame,
    ) -> io::Result<()> {
        Self::validate_frame(frame)?;
        if manager.state == FormationState::Active {
            match manager.id {
                1 => self.tick_wave(manager, host, frame.sync)?,
                6 => self.tick_wide(manager, host)?,
                9 => self.tick_square(manager, host, frame)?,
                _ => {}
            }
        }
        self.sync_flags(manager);
        Ok(())
    }
    fn validate_frame(frame: FormationActionFrame) -> io::Result<()> {
        if !frame.sync.is_finite() || frame.sync < 0.0 {
            return Err(invalid("invalid formation action sync count"));
        }
        if let Some(seed) = frame.square_accumulator {
            vector(seed)?;
        }
        Ok(())
    }

    fn tick_wave(
        &mut self,
        manager: &FormationManager,
        host: &mut impl FormationActionHost,
        sync: f32,
    ) -> io::Result<()> {
        for slot in 0..4 {
            let Some(member) = manager.members[slot] else {
                continue;
            };
            let id = member.actor;
            let facts = host.actor(id)?;
            match self.wave[slot].stage {
                WaveMemberStage::WaitingAttack => {
                    if matches!(facts.actor.action_status, 13 | 15) {
                        halt(host, id, true)?;
                        self.wave[slot].stage = WaveMemberStage::WaitingContact;
                    }
                }
                WaveMemberStage::WaitingContact => {
                    let contact = contacts(facts.attack_hits, facts.attack_guards);
                    let finished = !matches!(facts.actor.action_status, 13 | 15);
                    if finished || contact {
                        if let Some(prev_slot) = previous(manager, slot) {
                            let prev = manager.members[prev_slot]
                                .ok_or_else(|| {
                                    invalid("Wave predecessor slot is no longer occupied")
                                })?
                                .actor;
                            let prev_facts = host.actor(prev)?;
                            if !matches!(prev_facts.actor.action_status, 13 | 15) {
                                let origin = self.wave[prev_slot]
                                    .summon
                                    .map_or(prev_facts.actor.position, |summon| summon.target);
                                let target_id = facts.target.unwrap_or(id);
                                let target = host.actor(target_id)?.actor.position;
                                let yaw = direction(target, origin);
                                let [cos, sin] = fast_sincos(yaw);
                                // Wave Process 3C4530..3C4594: (0, -gap) turned
                                // by fast_sincosf (`mula.s`/`madd.s`), `add.s`
                                // the origin.
                                use crate::fall_control::ee;
                                let gap = ee::add(
                                    20.0,
                                    ee::add(prev_facts.actor.radius, facts.actor.radius),
                                );
                                let mut point = [
                                    ee::add(
                                        ee::add(ee::mul(0.0, cos), ee::mul(ee::neg(gap), sin)),
                                        origin[0],
                                    ),
                                    origin[1],
                                    ee::add(
                                        ee::add(
                                            ee::mul(0.0, ee::neg(sin)),
                                            ee::mul(ee::neg(gap), cos),
                                        ),
                                        origin[2],
                                    ),
                                ];
                                if slot == 0 {
                                    // 3C45D8..3C46BC: `sub.s` point - own, Y
                                    // zeroed, VU0 length (VSQRT), `div.s` 1 by
                                    // it, `min.s` 550 then `max.s` 400.
                                    let delta = [
                                        ee::sub(point[0], facts.actor.position[0]),
                                        0.0,
                                        ee::sub(point[2], facts.actor.position[2]),
                                    ];
                                    let distance = crate::vu0::length([delta[0], 0.0, delta[2]]);
                                    let length = ee::max(ee_min(distance, 550.0), 400.0);
                                    let scale = ee_normalization_reciprocal(distance);
                                    point = [
                                        ee::add(
                                            ee::mul(ee::mul(delta[0], scale), length),
                                            facts.actor.position[0],
                                        ),
                                        facts.actor.position[1],
                                        ee::add(
                                            ee::mul(ee::mul(delta[2], scale), length),
                                            facts.actor.position[2],
                                        ),
                                    ];
                                }
                                self.delete_wave_summon(slot, id, host)?;
                                let allocated = match host.execute(
                                    FormationActionCommand::ReserveWaveSummon { actor: id },
                                )? {
                                    FormationActionReply::Bool(value) => value,
                                    _ => {
                                        return Err(invalid(
                                            "Wave summon reservation needs its allocation result",
                                        ));
                                    }
                                };
                                if allocated {
                                    self.wave[slot].summon = Some(WaveSummonState {
                                        target: vector(point)?,
                                        delay: if !finished && contact { 30.0 } else { 0.0 },
                                        ..WaveSummonState::default()
                                    });
                                }
                                self.wave[slot].stage = WaveMemberStage::Summoning;
                            }
                        } else {
                            self.wave[slot].stage = WaveMemberStage::Summoning;
                        }
                    }
                }
                WaveMemberStage::Summoning => {
                    if self.wave[slot]
                        .summon
                        .is_none_or(|summon| summon.stage == WaveSummonStage::Finished)
                    {
                        self.delete_wave_summon(slot, id, host)?;
                        let target = facts.target.or_else(|| {
                            previous(manager, slot)
                                .and_then(|prev| manager.members[prev])
                                .map(|prev| prev.actor)
                        });
                        if let Some(target) = target {
                            let yaw =
                                direction(host.actor(target)?.actor.position, facts.actor.position);
                            self.wave[slot].yaw = yaw;
                            if rotate(host, id, yaw)? {
                                self.wave[slot].stage = WaveMemberStage::Rotating;
                            } else {
                                halt(host, id, false)?;
                                self.wave[slot].stage = WaveMemberStage::WaitingAttack;
                            }
                        } else {
                            halt(host, id, false)?;
                            self.wave[slot].stage = WaveMemberStage::WaitingAttack;
                        }
                    }
                }
                WaveMemberStage::Rotating => {
                    if !facts.can_rotate || close_yaw(self.wave[slot].yaw, facts.actor.yaw) {
                        halt(host, id, false)?;
                        self.wave[slot].stage = WaveMemberStage::WaitingAttack;
                    }
                }
            }
            if let Some(mut summon) = self.wave[slot].summon {
                summon.tick(id, host, sync)?;
                self.wave[slot].summon = Some(summon);
            }
        }
        Ok(())
    }

    fn tick_wide(
        &mut self,
        manager: &mut FormationManager,
        host: &mut impl FormationActionHost,
    ) -> io::Result<()> {
        // Exact retail table at 3F244C. State pairs 4/5 and 6/7 use these
        // offsets; pair 2/3 and pair 8/9 face the captured start yaw.
        const DIRECTIONS: [[u32; 2]; 4] = [
            [0x4006_0a92, 0xc006_0a92],
            [0xc006_0a92, 0x4006_0a92],
            [0xc006_0a92, 0x4006_0a92],
            [0x4006_0a92, 0xc006_0a92],
        ];
        for (slot, directions) in DIRECTIONS.iter().enumerate() {
            let Some(member) = manager.members[slot] else {
                continue;
            };
            let id = member.actor;
            let facts = host.actor(id)?;
            let stage = self.wide[slot].stage;
            match stage {
                0 if facts.attack_refused => {
                    if facts.actor.control_id != CONTROL_FORMATION {
                        halt(host, id, true)?;
                    }
                    emit(
                        host,
                        FormationActionCommand::ProhibitAttack {
                            actor: id,
                            value: false,
                        },
                    )?;
                    self.wide[slot].start_yaw = host.actor(id)?.actor.yaw;
                    self.wide[slot].stage = 1;
                }
                1 if facts.actor.action_status == 1 => self.wide[slot].stage = 2,
                2 | 4 | 6 | 8 => {
                    let phase = (stage - 2) / 2;
                    let offset = if matches!(phase, 1 | 2) {
                        f32::from_bits(directions[usize::from(phase - 1)])
                    } else {
                        0.0
                    };
                    let yaw = offset + self.wide[slot].start_yaw;
                    if rotate(host, id, yaw)? {
                        self.wide[slot].target_yaw = yaw;
                        self.wide[slot].stage += 1;
                    }
                }
                3 | 5 | 7
                    if close_yaw(self.wide[slot].target_yaw, facts.actor.yaw)
                        && facts.can_first_attack =>
                {
                    let attack = if facts.pad_controlled {
                        Some(-1)
                    } else {
                        match host
                            .execute(FormationActionCommand::SelectFormationAttack { actor: id })?
                        {
                            FormationActionReply::Int(value) => Some(value as i16),
                            FormationActionReply::None => None,
                            _ => {
                                return Err(invalid(
                                    "Wide formation attack selector returned an invalid result",
                                ));
                            }
                        }
                    };
                    if let Some(attack) = attack {
                        let target = host.actor(id)?.target;
                        if attack == -2 {
                            let _ = host.execute(FormationActionCommand::MagicCharge {
                                actor: id,
                                kind: 1,
                                target,
                            })?;
                        } else {
                            let _ = host.execute(FormationActionCommand::Attack {
                                actor: id,
                                attack,
                                target,
                            })?;
                        }
                    }
                    self.wide[slot].stage += 1;
                }
                9 if close_yaw(self.wide[slot].target_yaw, facts.actor.yaw)
                    && facts.actor.action_status == 1 =>
                {
                    self.finish_wide(slot, id, host)?
                }
                _ => {}
            }
            if self.wide[slot].stage != 0 && matches!(host.actor(id)?.actor.action_status, 8 | 9) {
                self.finish_wide(slot, id, host)?;
            }
        }
        for slot in 0..4 {
            let Some(member) = manager.members[slot] else {
                continue;
            };
            let id = member.actor;
            let facts = host.actor(id)?;
            if !matches!(facts.actor.action_status, 13 | 15) {
                self.wide[slot].effect_count = None;
                self.wide[slot].shockwave = false;
                continue;
            }
            // USA 3C2CFC indexes manager members by effect index, not by the
            // outer member slot. Preserve this retail comparison rather than
            // replacing it with an owner count for the attacking member.
            let count = host
                .effects()
                .iter()
                .zip(manager.members)
                .filter(|(effect, member)| {
                    member.is_some_and(|member| effect.owner == Some(member.actor))
                })
                .count() as u8;
            let Some(previous) = self.wide[slot].effect_count.replace(count) else {
                continue;
            };
            if self.wide[slot].shockwave {
                continue;
            }
            if count <= previous && facts.attack_parameter == -1 {
                continue;
            }
            self.wide[slot].shockwave = true;
            let made = actor_reply(
                host,
                FormationActionCommand::Shockwave {
                    leader: manager.leader.actor,
                    owner: id,
                    radius: 250.0,
                    attack_type: 3,
                    sub_type: 2,
                },
            )?;
            if let Some(made) = made {
                let position = host.actor(id)?.actor.position;
                let ground = height(host, position)?;
                emit(
                    host,
                    FormationActionCommand::SetPosition {
                        actor: made,
                        position: [position[0], ground - 85.0, position[2]],
                    },
                )?;
            }
            // Retail deducts this even if MakeShockWaveEffect returned null.
            manager.carry -= link_cost(0.5, host.actor(manager.leader.actor)?.actor.save_volty);
        }
        self.clear_displacement(manager, host)
    }
    fn finish_wide(
        &mut self,
        slot: usize,
        actor: ActorId,
        host: &mut impl FormationActionHost,
    ) -> io::Result<()> {
        halt(host, actor, false)?;
        emit(
            host,
            FormationActionCommand::ProhibitAttack { actor, value: true },
        )?;
        self.wide[slot].stage = 0;
        Ok(())
    }

    fn tick_arrow(
        &mut self,
        manager: &mut FormationManager,
        host: &mut impl FormationActionHost,
        sync: f32,
    ) -> io::Result<()> {
        let leader = manager.leader.actor;
        let facts = host.actor(leader)?;
        if !self.arrow.active && facts.attack_refused && facts.can_first_attack {
            self.arrow.active = true;
            self.arrow.timer = 0.0;
            let yaw = if let Some(target) = facts.target {
                direction(host.actor(target)?.actor.position, facts.actor.position)
            } else {
                facts.actor.yaw
            };
            halt(host, leader, true)?;
            emit(
                host,
                FormationActionCommand::MoveToDirection {
                    actor: leader,
                    direction: -1,
                    speed: 1.5,
                    yaw,
                    flags: 0,
                },
            )?;
            emit(
                host,
                FormationActionCommand::RushFlag {
                    actor: leader,
                    value: true,
                },
            )?;
            self.arrow.rush = actor_reply(
                host,
                FormationActionCommand::TacticsEffect {
                    owner: leader,
                    attack_type: 1,
                    character: 4234,
                    sub_type: 1,
                },
            )?;
        }
        if !self.arrow.active {
            return Ok(());
        }
        let facts = host.actor(leader)?;
        if facts.touching_wall {
            self.arrow.wall_carry += f32::from_bits(0x3e4c_cccd) * sync;
            if self.arrow.wall_carry >= 1.0 {
                let amount = self.arrow.wall_carry.trunc();
                manager.carry -= amount;
                self.arrow.wall_carry -= amount;
                if self.arrow.hitmark.is_none() {
                    let position = facts.actor.position;
                    let nearest = point_reply(
                        host,
                        FormationActionCommand::NearestTerrainPoint { position },
                    )?;
                    let yaw = nearest.map_or(facts.actor.yaw, |point| direction(point, position));
                    let [cos, sin] = fast_sincos(yaw);
                    let distance = 30.0 + facts.actor.radius;
                    self.arrow.hitmark = actor_reply(
                        host,
                        FormationActionCommand::PutHitmark {
                            kind: 6,
                            position: [
                                position[0] + distance * sin,
                                position[1] - 75.0,
                                position[2] + distance * cos,
                            ],
                            yaw: PI + yaw,
                            random_rotate: true,
                        },
                    )?;
                }
            }
        } else {
            self.stop_hitmark(host)?;
        }
        let facts = host.actor(leader)?;
        let mut timer = self.arrow.timer;
        if matches!(facts.actor.action_status, 8 | 9) {
            timer = f32::from_bits(0x3dcc_cccd);
        }
        if timer <= 0.0 {
            if self
                .arrow
                .rush
                .and_then(|rush| effect(host, rush))
                .is_some_and(|rush| contacts(rush.attack_hits, rush.attack_guards))
            {
                timer = 120.0;
            }
            if facts.touching_wall {
                timer = 120.0;
            }
        } else {
            timer -= sync;
            if timer <= 0.0 {
                self.end_arrow_effect(host)?;
                self.stop_hitmark(host)?;
                emit(host, FormationActionCommand::MoveStop { actor: leader })?;
                emit(
                    host,
                    FormationActionCommand::Bend {
                        actor: leader,
                        kind: 1,
                        first: 5.0,
                        second: 10.0,
                        third: 15.0,
                    },
                )?;
                halt(host, leader, false)?;
                emit(
                    host,
                    FormationActionCommand::RushFlag {
                        actor: leader,
                        value: false,
                    },
                )?;
                self.arrow.active = false;
            }
        }
        self.arrow.timer = timer;
        Ok(())
    }
    fn end_arrow_effect(&mut self, host: &mut impl FormationActionHost) -> io::Result<()> {
        if let Some(effect) = self.arrow.rush.take() {
            emit(
                host,
                FormationActionCommand::EndTactics {
                    effect,
                    mode: FormationTacticsEnd::ArrowScript2,
                },
            )?;
        }
        Ok(())
    }
    fn stop_hitmark(&mut self, host: &mut impl FormationActionHost) -> io::Result<()> {
        if let Some(effect) = self.arrow.hitmark.take() {
            emit(host, FormationActionCommand::StopHitmark { effect })?;
        }
        Ok(())
    }

    fn tick_square(
        &mut self,
        manager: &mut FormationManager,
        host: &mut impl FormationActionHost,
        frame: FormationActionFrame,
    ) -> io::Result<()> {
        self.square.ready[0] = true;
        match self.square.stage {
            SquareStage::Ready => {
                let mut count = 0;
                for slot in 0..4 {
                    if let Some(member) = manager.members[slot] {
                        let status = host.actor(member.actor)?.actor.action_status;
                        if slot == 0 && status != 1 {
                            break;
                        }
                        if matches!(status, 1 | 2 | 13 | 15) && self.square.ready[slot] {
                            count += 1;
                        }
                    }
                }
                let ready = count >= manager.member_count();
                emit(
                    host,
                    FormationActionCommand::ProhibitAttack {
                        actor: manager.leader.actor,
                        value: ready,
                    },
                )?;
                if ready && host.actor(manager.leader.actor)?.attack_refused {
                    self.start_square(manager, host, frame.square_accumulator)?;
                }
            }
            SquareStage::Spinning => {
                let mut end = false;
                for slot in 0..4 {
                    if let Some(member) = manager.members[slot]
                        && self.square.active[slot]
                    {
                        self.square.angles[slot] -= f32::from_bits(0x3e20_d97c) * frame.sync;
                        let yaw = self.square.angles[slot];
                        let [cos, sin] = fast_sincos(yaw);
                        let point = [
                            self.square.center[0] + self.square.radius * sin,
                            self.square.center[1],
                            self.square.center[2] + self.square.radius * cos,
                        ];
                        emit(
                            host,
                            FormationActionCommand::SetPosition {
                                actor: member.actor,
                                position: vector(point)?,
                            },
                        )?;
                        let mut posture = host.actor(member.actor)?.posture;
                        posture[1] = yaw - HALF_PI;
                        emit(
                            host,
                            FormationActionCommand::SetPosture {
                                actor: member.actor,
                                posture: vector(posture)?,
                            },
                        )?;
                        let _ = host.execute(FormationActionCommand::Forward {
                            actor: member.actor,
                            direction: -1,
                            speed: 2.0,
                            reverse: false,
                        })?;
                        if matches!(host.actor(member.actor)?.actor.action_status, 8 | 9)
                            || self.square.spin.is_none()
                        {
                            end = true;
                        }
                    }
                }
                self.square.timer -= frame.sync;
                if self.square.timer <= 0.0 {
                    end = true;
                }
                if end {
                    self.finish_square(manager, host)?;
                }
            }
            SquareStage::Cooldown => {
                self.square.cooldown -= frame.sync;
                if self.square.cooldown <= 0.0 {
                    self.square.stage = SquareStage::Ready;
                }
            }
        }
        self.clear_displacement(manager, host)
    }
    fn start_square(
        &mut self,
        manager: &mut FormationManager,
        host: &mut impl FormationActionHost,
        seed: Option<[f32; 3]>,
    ) -> io::Result<()> {
        // USA 3C0D00 allocates 0x420 stack bytes, then 3C0F64/6C/74 read the
        // accumulator at +0x410 without initializing it. The caller's frame
        // also supplies no value: these addresses are outside its frame and
        // depend on previous callees. Zero is the explicit portable default
        // for this undefined native scratch, rather than an authored constant.
        let mut sum = seed.unwrap_or([0.0; 3]);
        vector(sum)?;
        let mut count = 0;
        for slot in 0..4 {
            if let Some(member) = manager.members[slot]
                && self.square.ready[slot]
            {
                self.square.active[slot] = true;
                count += 1;
                emit(
                    host,
                    FormationActionCommand::CollisionAttribute {
                        actor: member.actor,
                        mask: 5,
                        value: 0,
                    },
                )?;
                halt(host, member.actor, true)?;
                emit(
                    host,
                    FormationActionCommand::Idle {
                        actor: member.actor,
                        force: false,
                    },
                )?;
                // Square Process 3C0F80..3C0F88: `add.s` sum + position.
                let point = vector(host.actor(member.actor)?.actor.position)?;
                for axis in 0..3 {
                    sum[axis] = crate::fall_control::ee::add(sum[axis], point[axis]);
                }
            }
        }
        // 3C0FBC..3C1048: `div.s` 1 / cvt(count) (a zero count divides too),
        // `mul.s` the sum, then the radius `sqrt.s` of the `sub.s` XZ deltas
        // centre - leader (z*z then x*x, `add.s` x*x + z*z).
        use crate::fall_control::ee;
        let inverse = ee::div(1.0, ee::cvt_s_w(count as i32));
        self.square.center = vector(sum.map(|value| ee::mul(value, inverse)))?;
        let leader = manager.leader.actor;
        let lead_position = host.actor(leader)?.actor.position;
        let dx = ee::sub(self.square.center[0], lead_position[0]);
        let dz = ee::sub(self.square.center[2], lead_position[2]);
        self.square.radius = ee::sqrt(ee::add(ee::mul(dx, dx), ee::mul(dz, dz)));
        for slot in 0..4 {
            if let Some(member) = manager.members[slot]
                && self.square.active[slot]
            {
                self.square.angles[slot] =
                    direction(host.actor(member.actor)?.actor.position, self.square.center);
            }
        }
        self.square.spin = actor_reply(
            host,
            FormationActionCommand::TacticsEffect {
                owner: leader,
                attack_type: 4,
                character: 4238,
                sub_type: 1,
            },
        )?;
        if let Some(spin) = self.square.spin {
            emit(
                host,
                FormationActionCommand::SetPosition {
                    actor: spin,
                    position: self.square.center,
                },
            )?;
            manager.carry -= link_cost(10.0, host.actor(leader)?.actor.save_volty);
        }
        emit(
            host,
            FormationActionCommand::MoveReflect {
                actor: leader,
                value: false,
            },
        )?;
        match host.execute(FormationActionCommand::CameraFacts)? {
            FormationActionReply::Camera(Some(camera)) => {
                if !camera.coefficient.is_finite() {
                    return Err(invalid("non-finite native Square camera coefficient"));
                }
                if manager.members.iter().enumerate().any(|(slot, member)| {
                    self.square.active[slot]
                        && member.is_some_and(|member| camera.target == Some(member.actor))
                }) {
                    self.square.camera_coefficient = Some(1.0 - camera.coefficient);
                    emit(
                        host,
                        FormationActionCommand::CameraCoefficient {
                            coefficient: 0.0,
                            frames: 0.0,
                        },
                    )?;
                }
            }
            FormationActionReply::Camera(None) => {}
            _ => return Err(invalid("Square camera query returned an unexpected reply")),
        }
        self.square.timer = 120.0;
        self.square.stage = SquareStage::Spinning;
        Ok(())
    }
    fn finish_square(
        &mut self,
        manager: &FormationManager,
        host: &mut impl FormationActionHost,
    ) -> io::Result<()> {
        self.end_square_effect(host)?;
        for slot in 0..4 {
            if let Some(member) = manager.members[slot]
                && self.square.active[slot]
            {
                self.square.active[slot] = false;
                emit(
                    host,
                    FormationActionCommand::CollisionAttribute {
                        actor: member.actor,
                        mask: 5,
                        value: 5,
                    },
                )?;
                halt(host, member.actor, false)?;
            }
        }
        let leader = manager.leader.actor;
        emit(
            host,
            FormationActionCommand::MoveReflect {
                actor: leader,
                value: true,
            },
        )?;
        let yaw = HALF_PI + host.actor(leader)?.actor.yaw;
        let _ = rotate(host, leader, yaw)?;
        self.restore_square_camera(host)?;
        self.square.cooldown = 60.0;
        self.square.stage = SquareStage::Cooldown;
        Ok(())
    }
    fn end_square_effect(&mut self, host: &mut impl FormationActionHost) -> io::Result<()> {
        if let Some(effect) = self.square.spin.take() {
            emit(
                host,
                FormationActionCommand::EndTactics {
                    effect,
                    mode: FormationTacticsEnd::SquareStopScript1,
                },
            )?;
        }
        Ok(())
    }
    fn restore_square_camera(&mut self, host: &mut impl FormationActionHost) -> io::Result<()> {
        if let Some(coefficient) = self.square.camera_coefficient.take()
            && coefficient >= 0.0
        {
            emit(
                host,
                FormationActionCommand::CameraCoefficient {
                    coefficient,
                    frames: 60.0,
                },
            )?;
        }
        Ok(())
    }
    fn clear_displacement(
        &self,
        manager: &FormationManager,
        host: &mut impl FormationActionHost,
    ) -> io::Result<()> {
        for member in manager.members.iter().flatten() {
            emit(
                host,
                FormationActionCommand::ClearAttackDisplacement {
                    actor: member.actor,
                },
            )?;
        }
        Ok(())
    }
    fn delete_wave_summon(
        &mut self,
        slot: usize,
        actor: ActorId,
        host: &mut impl FormationActionHost,
    ) -> io::Result<()> {
        if let Some(mut summon) = self.wave[slot].summon.take() {
            summon.delete(actor, host, false)?;
        }
        Ok(())
    }

    /// Call before the base member removal; its slot and live owners still exist.
    pub fn member_removed(
        &mut self,
        manager: &mut FormationManager,
        slot: u8,
        host: &mut impl FormationActionHost,
    ) -> io::Result<()> {
        let slot = usize::from(slot);
        let member = manager
            .members
            .get(slot)
            .copied()
            .flatten()
            .ok_or_else(|| invalid("formation action removal references an absent member"))?;
        match manager.id {
            1 => {
                halt(host, member.actor, false)?;
                self.delete_wave_summon(slot, member.actor, host)?;
            }
            6 => {
                halt(host, member.actor, false)?;
                self.wide[slot] = WideMemberState::default();
            }
            7 if slot == 0 => {
                emit(
                    host,
                    FormationActionCommand::MoveStop {
                        actor: member.actor,
                    },
                )?;
                halt(host, member.actor, false)?;
                emit(
                    host,
                    FormationActionCommand::RushFlag {
                        actor: member.actor,
                        value: false,
                    },
                )?;
            }
            9 => {
                emit(
                    host,
                    FormationActionCommand::CollisionAttribute {
                        actor: member.actor,
                        mask: 5,
                        value: 5,
                    },
                )?;
                halt(host, member.actor, false)?;
                self.square.active[slot] = false;
                if slot == 0 {
                    emit(
                        host,
                        FormationActionCommand::MoveReflect {
                            actor: member.actor,
                            value: true,
                        },
                    )?;
                }
            }
            _ => {}
        }
        self.sync_flags(manager);
        Ok(())
    }
    /// Native CharacterDeleted subclass tail; invoke for effects as well as members.
    pub fn character_deleted(
        &mut self,
        manager: &mut FormationManager,
        actor: ActorId,
        character: u32,
        owner: Option<ActorId>,
    ) {
        if manager.id == 6 && character >= 2000 {
            for slot in 0..4 {
                if manager.members[slot].is_some_and(|member| owner == Some(member.actor))
                    && let Some(count) = self.wide[slot].effect_count
                {
                    let next = count.wrapping_sub(1);
                    self.wide[slot].effect_count = (next != 0xff).then_some(next);
                }
            }
        }
        if self.arrow.rush == Some(actor) {
            self.arrow.rush = None;
        }
        if self.square.spin == Some(actor) {
            self.square.spin = None;
        }
        if matches!(manager.id, 6 | 7 | 9)
            && manager.members[1..]
                .iter()
                .flatten()
                .any(|member| member.actor == actor)
        {
            manager.state = FormationState::Broken;
            manager.broken = true;
        }
        self.sync_flags(manager);
    }
    pub fn delete(
        &mut self,
        manager: &mut FormationManager,
        host: &mut impl FormationActionHost,
    ) -> io::Result<()> {
        // CBtlFormationManager::DeleteThis 3C61A0..3C61B4 runs DeleteMember
        // for all four slots, and DeleteMember(int) 3C5D58..3C5D74 gives a
        // started manager (+0x13 == 1) its own DeleteMemberEffect (vt+0x20)
        // for the member: Wave's 3C4B70 releases the member's FunctionHalt
        // (mask 0, signal 1, 3C4B8C..3C4BA0) and deletes its summon. Without
        // it a formation ended in the middle of a member's wave left that
        // member's controls halted: the leader could no longer move.
        if manager.started {
            for slot in 0..4u8 {
                if manager.members[usize::from(slot)].is_some() {
                    self.member_removed(manager, slot, host)?;
                }
            }
        }
        for slot in 0..4 {
            if let Some(member) = manager.members[slot] {
                self.delete_wave_summon(slot, member.actor, host)?;
            }
        }
        self.end_arrow_effect(host)?;
        self.stop_hitmark(host)?;
        self.end_square_effect(host)?;
        self.restore_square_camera(host)?;
        self.arrow.active = false;
        self.square.stage = SquareStage::Ready;
        self.sync_flags(manager);
        Ok(())
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for member in self.wave {
            fold(member.stage as u32);
            fold(member.yaw.to_bits());
            fold(u32::from(member.summon.is_some()));
            if let Some(s) = member.summon {
                fold(s.stage as u32);
                for v in s.target.into_iter().chain(s.posture) {
                    fold(v.to_bits());
                }
                fold(s.delay.to_bits());
                fold(s.remaining.to_bits());
                fold(s.controller.unwrap_or(u32::MAX));
                fold(u32::from(s.effect.is_some()));
                if let Some(effect) = s.effect {
                    fold(effect);
                }
            }
        }
        for s in self.wide {
            fold(u32::from(s.stage));
            fold(s.start_yaw.to_bits());
            fold(s.target_yaw.to_bits());
            fold(s.effect_count.map_or(u32::MAX, u32::from));
            fold(u32::from(s.shockwave));
        }
        fold(u32::from(self.arrow.active));
        fold(self.arrow.timer.to_bits());
        fold(self.arrow.wall_carry.to_bits());
        fold_handle(self.arrow.rush, fold);
        fold_handle(self.arrow.hitmark, fold);
        for flag in self.square.ready.into_iter().chain(self.square.active) {
            fold(u32::from(flag));
        }
        fold(self.square.stage as u32);
        fold_handle(self.square.spin, fold);
        for value in self.square.center.into_iter().chain(self.square.angles) {
            fold(value.to_bits());
        }
        fold(self.square.radius.to_bits());
        fold(self.square.timer.to_bits());
        fold(self.square.cooldown.to_bits());
        fold(u32::from(self.square.camera_coefficient.is_some()));
        fold(self.square.camera_coefficient.unwrap_or(0.0).to_bits());
    }
}
fn fold_handle(value: Option<ActorId>, fold: &mut impl FnMut(u32)) {
    fold(u32::from(value.is_some()));
    if let Some(value) = value {
        fold(u32::from(value.index));
        fold(value.generation);
    }
}

impl WaveSummonState {
    pub fn tick(
        &mut self,
        actor: ActorId,
        host: &mut impl FormationActionHost,
        sync: f32,
    ) -> io::Result<()> {
        if !sync.is_finite() || sync < 0.0 {
            return Err(invalid("invalid Wave summon sync count"));
        }
        match self.stage {
            WaveSummonStage::Delayed => {
                self.delay -= sync;
                if self.delay > 0.0 {
                    return Ok(());
                }
                let allocated = match host.execute(FormationActionCommand::AllocateHermite)? {
                    FormationActionReply::Controller(value) => value,
                    _ => return Err(invalid("Wave Hermite pool returned no allocation result")),
                };
                let Some(controller) = allocated else {
                    self.stage = WaveSummonStage::Finishing;
                    return Ok(());
                };
                self.controller = Some(controller);
                let facts = host.actor(actor)?;
                let start = vector(facts.actor.position)?;
                let mut target = self.target;
                target[1] = height(host, target)?;
                if let Some(cross) = point_reply(
                    host,
                    FormationActionCommand::CrossTerrainLine {
                        from: start,
                        to: target,
                    },
                )? {
                    // FormationSummon::Process 3C0428..3C047C: `sub.s`
                    // start - cross with Y zeroed, Normalize3 1EB6A0 (rsqrt.s
                    // of (x*x + y*y) + z*z), `mul.s` by the radius, `add.s`
                    // the cross point.
                    use crate::fall_control::ee;
                    let delta = [ee::sub(start[0], cross[0]), ee::sub(start[2], cross[2])];
                    let scale = ee::rsqrt(1.0, ee::length2([delta[0], 0.0, delta[1], 0.0]));
                    target[0] = ee::add(
                        cross[0],
                        ee::mul(ee::mul(delta[0], scale), facts.actor.radius),
                    );
                    target[2] = ee::add(
                        cross[2],
                        ee::mul(ee::mul(delta[1], scale), facts.actor.radius),
                    );
                }
                // 3C0480..3C0558: `sqrt.s` of the start - target XZ deltas,
                // remaining = 0.04 * d, middle = (start + target) * 0.5 with
                // Y lowered by 0.7 * max(min(d, 1000), 100).
                use crate::fall_control::ee;
                let dx = ee::sub(start[0], target[0]);
                let dz = ee::sub(start[2], target[2]);
                let distance = ee::sqrt(ee::add(ee::mul(dx, dx), ee::mul(dz, dz)));
                self.remaining = ee::mul(f32::from_bits(0x3d23_d70a), distance);
                let middle = [
                    ee::mul(ee::add(start[0], target[0]), 0.5),
                    ee::sub(
                        ee::mul(ee::add(start[1], target[1]), 0.5),
                        ee::mul(
                            f32::from_bits(0x3f33_3333),
                            ee::max(ee_min(distance, 1000.0), 100.0),
                        ),
                    ),
                    ee::mul(ee::add(start[2], target[2]), 0.5),
                ];
                emit(
                    host,
                    FormationActionCommand::ConfigureHermite {
                        controller,
                        times: [0.0, 0.5 * self.remaining, self.remaining],
                        points: [target, middle, start],
                    },
                )?;
                self.effect = match host.execute(FormationActionCommand::SummonEffect { actor })? {
                    FormationActionReply::Controller(value) => value,
                    _ => {
                        return Err(invalid(
                            "Wave summon requires a native CChrEffect pool reply",
                        ));
                    }
                };
                emit(
                    host,
                    FormationActionCommand::SuckEnd {
                        actor,
                        damaged: false,
                    },
                )?;
                emit(host, FormationActionCommand::ClearFall { actor })?;
                emit(host, FormationActionCommand::MoveStop { actor })?;
                emit(host, FormationActionCommand::StopRotation { actor })?;
                emit(
                    host,
                    FormationActionCommand::Idle {
                        actor,
                        force: false,
                    },
                )?;
                emit(
                    host,
                    FormationActionCommand::SummonInvincible { actor, value: true },
                )?;
                self.posture = vector(host.actor(actor)?.posture)?;
                self.stage = WaveSummonStage::Moving;
            }
            WaveSummonStage::Moving => {
                if host.actor(actor)?.actor.action_status == 9 {
                    self.stage = WaveSummonStage::Finishing;
                }
                emit(
                    host,
                    FormationActionCommand::CollisionAttribute {
                        actor,
                        mask: 2,
                        value: 0,
                    },
                )?;
                let full = f32::from_bits(0x40c9_0fdb);
                self.posture[1] = (self.posture[1] + f32::from_bits(0x3f86_0a92)) % full;
                if self.posture[1] < 0.0 {
                    self.posture[1] += full;
                }
                emit(
                    host,
                    FormationActionCommand::SetPosture {
                        actor,
                        posture: self.posture,
                    },
                )?;
                if self.remaining < 0.0 {
                    self.stage = WaveSummonStage::Finishing;
                    self.finish(actor, host)?;
                } else {
                    let controller = self
                        .controller
                        .ok_or_else(|| invalid("moving Wave summon has no Hermite owner"))?;
                    let before = sample_hermite(host, controller, self.remaining)?;
                    self.remaining -= sync;
                    let after = sample_hermite(host, controller, self.remaining)?;
                    let delta = std::array::from_fn(|axis| after[axis] - before[axis]);
                    emit(
                        host,
                        FormationActionCommand::SetDiffer {
                            actor,
                            delta: vector(delta)?,
                        },
                    )?;
                }
            }
            WaveSummonStage::Finishing => self.finish(actor, host)?,
            WaveSummonStage::Finished => {}
        }
        if let Some(effect) = self.effect {
            emit(host, FormationActionCommand::ProcessSummonEffect { effect })?;
        }
        Ok(())
    }
    fn finish(&mut self, actor: ActorId, host: &mut impl FormationActionHost) -> io::Result<()> {
        if let Some(controller) = self.controller.take() {
            emit(host, FormationActionCommand::ReleaseHermite { controller })?;
        }
        if let Some(effect) = self.effect.take() {
            emit(
                host,
                FormationActionCommand::DeleteSummonEffect {
                    effect,
                    finish: true,
                },
            )?;
        }
        emit(
            host,
            FormationActionCommand::CollisionAttribute {
                actor,
                mask: 2,
                value: 2,
            },
        )?;
        emit(
            host,
            FormationActionCommand::SummonInvincible {
                actor,
                value: false,
            },
        )?;
        self.stage = WaveSummonStage::Finished;
        Ok(())
    }
    pub fn delete(
        &mut self,
        actor: ActorId,
        host: &mut impl FormationActionHost,
        finish: bool,
    ) -> io::Result<()> {
        if let Some(controller) = self.controller.take() {
            emit(host, FormationActionCommand::ReleaseHermite { controller })?;
        }
        emit(
            host,
            FormationActionCommand::CollisionAttribute {
                actor,
                mask: 2,
                value: 2,
            },
        )?;
        emit(
            host,
            FormationActionCommand::SummonInvincible {
                actor,
                value: false,
            },
        )?;
        if let Some(effect) = self.effect.take() {
            emit(
                host,
                FormationActionCommand::DeleteSummonEffect { effect, finish },
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/combat/formation_actions.rs"]
mod tests;
