//! Action/plugin and motion-controller state.
//! Motion starts require source availability. Their end/branch/countdown events
//! come from the field animation driver; no fallback animation timer is invented.
use super::character::fold_actor;
use crate::{actors::ActorId, flags::EventFlags, rng::EngineRandom};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
};

pub const ACTION_KIND_COUNT: usize = 19;
const KIND_STATUS: [u8; 19] = [
    0, 1, 5, 2, 13, 19, 6, 21, 20, 14, 16, 15, 18, 7, 11, 8, 9, 10, 12,
];
/// Motion kinds that may turn: idle, guard, move, attack and magic charge.
const fn motion_can_rotate(kind: u8) -> bool {
    matches!(kind, 1 | 2 | 3 | 4 | 9)
}
const INTERRUPTS: [u32; 19] = [
    0x7ffff,
    (1 << 0) | (1 << 1) | (1 << 2) | (1 << 3),
    (1 << 0) | (1 << 1) | (1 << 2) | (1 << 10),
    (1 << 0) | (1 << 1) | (1 << 2) | (1 << 3) | (1 << 10),
    (1 << 0) | (1 << 1) | (1 << 3) | (1 << 4) | (1 << 10),
    (1 << 0) | (1 << 1) | (1 << 3) | (1 << 10),
    (1 << 0) | (1 << 1) | (1 << 2) | (1 << 3) | (1 << 10),
    (1 << 0)
        | (1 << 1)
        | (1 << 2)
        | (1 << 3)
        | (1 << 4)
        | (1 << 5)
        | (1 << 6)
        | (1 << 10)
        | (1 << 11)
        | (1 << 12)
        | (1 << 13)
        | (1 << 14),
    (1 << 0) | (1 << 1) | (1 << 3),
    (1 << 0) | (1 << 1) | (1 << 3),
    (1 << 0) | (1 << 1) | (1 << 3),
    (1 << 0) | (1 << 1) | (1 << 3) | (1 << 9) | (1 << 10),
    (1 << 0) | (1 << 1) | (1 << 3),
    (1 << 0) | (1 << 1) | (1 << 2),
    (1 << 0) | (1 << 17),
    0x0ffff,
    0x3ffff,
    (1 << 0) | (1 << 17),
    0x3ffff,
];
const CAN_ATTACK: [bool; 11] = [
    true, true, true, false, true, false, true, false, true, false, false,
];
const CAN_GUARD: [bool; 11] = [
    true, true, true, false, false, false, true, false, true, true, false,
];
const CAN_TACTICS: [bool; 11] = [
    true, true, false, false, true, false, true, true, true, true, false,
];
const CAN_ITEM: [bool; 11] = [
    true, true, false, false, true, false, true, false, true, true, false,
];
pub fn ailment_can_attack(ailment: u8) -> bool {
    CAN_ATTACK
        .get(usize::from(ailment))
        .copied()
        .unwrap_or(false)
}
pub fn ailment_can_guard(ailment: u8) -> bool {
    CAN_GUARD
        .get(usize::from(ailment))
        .copied()
        .unwrap_or(false)
}
pub fn ailment_can_tactics(ailment: u8) -> bool {
    CAN_TACTICS
        .get(usize::from(ailment))
        .copied()
        .unwrap_or(false)
}
pub fn ailment_can_item(ailment: u8) -> bool {
    CAN_ITEM.get(usize::from(ailment)).copied().unwrap_or(false)
}
pub fn ailment_cure_by_damage(ailment: u8) -> bool {
    matches!(ailment, 2 | 3 | 4 | 5 | 7 | 8)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AttackRequest {
    NextCombo,
    VoltyAttack,
    GrabLoop,
    Explicit { id: u8, wide_member_zero: bool },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AttackProperties {
    pub class: u8,
    pub target_filter: u8,
    pub script: u16,
}

/// Prepared action data is immutable for a request/tick. The world owner may
/// implement this directly from its loaded APC and motion presence cache.
pub trait ActionSource {
    fn motion_exists(&self, motion: u8) -> bool;
    fn attack_properties(&self, motion: u8) -> Option<AttackProperties>;
    /// Posing temporarily selects the actual animation-set slot 3. Its
    /// presence cannot be inferred from a similarly numbered main motion.
    fn pose_motion_exists(&self, _motion: u8) -> bool {
        false
    }
    /// The animation owner's playing motion, including zero when that owner exists
    /// but has no playing motion. None means the animation owner is absent.
    fn playing_motion(&self) -> Option<u8> {
        None
    }
    fn compensation_frame(&self, _previous_step: u8, _next_step: u8) -> f32 {
        0.0
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ActionCatalog {
    pub motions: BTreeSet<u8>,
    pub pose_motions: BTreeSet<u8>,
    pub playing_motion: Option<u8>,
    pub attacks: BTreeMap<u8, AttackProperties>,
    pub compensation_frames: BTreeMap<(u8, u8), u8>,
}
impl ActionSource for ActionCatalog {
    fn motion_exists(&self, motion: u8) -> bool {
        self.motions.contains(&motion)
    }
    fn attack_properties(&self, motion: u8) -> Option<AttackProperties> {
        self.attacks.get(&motion).copied()
    }
    fn pose_motion_exists(&self, motion: u8) -> bool {
        self.pose_motions.contains(&motion)
    }
    fn playing_motion(&self) -> Option<u8> {
        self.playing_motion
    }
    fn compensation_frame(&self, previous: u8, next: u8) -> f32 {
        self.compensation_frames
            .get(&(previous, next))
            .copied()
            .map_or(0.0, f32::from)
    }
}

/// Explicit arguments to a direct motion set. The base and variant keep their
/// u8 encoding; slowdown tests the base before encoding.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DirectMotionRequest {
    pub motion: u8,
    pub variant: u8,
    pub action_kind: u8,
    pub slot: Option<u8>,
    pub speed: f32,
    /// None uses the compensation frame for this actual motion transition.
    pub compensation: Option<f32>,
    /// Zero selects the source clip's full duration; a bend holds frame 1.
    pub end_frame: f32,
    pub repeats: i32,
    pub restart: bool,
}
impl DirectMotionRequest {
    pub fn encoded_motion(self) -> u8 {
        self.motion.wrapping_add(50u8.wrapping_mul(self.variant))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ActionEffect {
    DirectMotion(DirectMotionRequest),
    /// Forcing idle stops the real main animation before storing idle.
    ResetMotion,
    MotionRequest {
        motion: u8,
        action_kind: u8,
        compensation: f32,
    },
    QueueMotion {
        motion: u8,
        action_kind: u8,
        compensation: f32,
    },
    SetMotionSpeed(f32),
    CheckSuddenDeath,
    Approach {
        target: ActorId,
        attack_motion: u8,
    },
    StopMovement,
    RotateTo {
        target: ActorId,
        frames: f32,
    },
    StopRotation,
    /// Expire the finite facing timer while retaining an AI turn request.
    FreezeRotation,
    /// Turn smoothly to a yaw at the damage turn speed.
    TurnToYaw(f32),
    /// Set both rotate postures to the model's current facing, ending any
    /// turn in progress.
    SnapPosture,
    AddVolty(f32),
    AttackStarted {
        index: u8,
        special: bool,
    },
    /// Every exit from the attack status, a chained attack included.
    /// `chain_ended` is false when the next attack of the chain starts.
    AttackFinished {
        special: bool,
        chain_ended: bool,
    },
    SetAttackParameter {
        motion: u8,
        parameter: u8,
    },
    SetAttackBypass {
        animation: u8,
        source: u8,
    },
    StartScript {
        number: u16,
    },
    GuardCounter,
    StartFullVoltyAura,
    EndFullVoltyAura,
    TacticsAnnouncement {
        id: u8,
        recipient: Option<ActorId>,
        target: Option<ActorId>,
    },
    CancelTactics,
    TacticsReady {
        id: u8,
        recipient: Option<ActorId>,
        target: Option<ActorId>,
    },
    GrabStarted {
        victim: ActorId,
    },
    GrabReleased {
        victim: ActorId,
    },
    DeathAnnouncement,
    Conversation(u16),
    PartyDownConversation,
    StartDeathFade,
    DeleteRequest,
    Revive {
        fraction: f32,
    },
    ReviveFinished,
}

/// Events translated by the source FAS/EVD owner, never by elapsed-time
/// guesses. Kind values use the 19-byte status table, not motion numbers.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ActionAnimationEvent {
    ChangeKind(u8),
    ComboAccept,
    ComboBranch,
    MagicCountdownStart,
    MotionAttribute {
        flags: u32,
        collision_attribute: u32,
        priority_floor: Option<u8>,
    },
    Freeze(bool),
    MotionLock(bool),
    Switched(bool),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ActionParameters {
    pub ailment: u8,
    pub luck: u16,
    pub volty: u8,
    pub save_volty: i16,
    pub short_time_magic: i16,
    pub short_time_miracle: i16,
    pub live: bool,
    pub attack_hits: u32,
    pub attack_guards: u32,
}

/// Starting the aura reads the live parameter getters and the stored class
/// pointer. The visual code reports presence only after an effect was actually
/// created, never from elapsed time.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FullVoltyAuraFacts {
    pub team: u8,
    pub volty_percent: f32,
    pub ailment: u8,
    pub present: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ActionCapabilities {
    pub can_rotate: bool,
    pub can_first_attack: bool,
    pub can_chain_attack: bool,
    pub can_guard: bool,
    pub can_backstep: bool,
    pub can_magic_charge: bool,
    pub can_item: bool,
    pub can_tactics: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ApproachStatus {
    #[default]
    Moving,
    Arrived,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ActionFrameFacts {
    pub delta: f32,
    pub attach_status: u8,
    pub target: Option<ActorId>,
    /// An active move's moving state takes precedence over its stored stop status.
    pub approach: ApproachStatus,
    pub detouring: bool,
    pub direction_difference: f32,
    pub target_holding: bool,
    pub airborne: bool,
    pub tactics_line_waiting: bool,
    pub death_line_waiting: bool,
    pub death_fade_working: bool,
    pub model_ready: bool,
    pub revive_colour_working: bool,
    pub grabbed_victim_allowed: bool,
    pub grabbed_victim_pad_controlled: bool,
    pub grabbed_victim_struggle: f32,
    /// Whether the battle task has its conversation manager.
    pub conversation_manager: bool,
    /// The model's motion counter is below zero: the motion is still blending in.
    #[serde(default)]
    pub motion_blending: bool,
}
impl Default for ActionFrameFacts {
    fn default() -> Self {
        Self {
            delta: 0.0,
            attach_status: 4,
            target: None,
            approach: ApproachStatus::Moving,
            detouring: false,
            direction_difference: 0.0,
            target_holding: false,
            airborne: false,
            tactics_line_waiting: false,
            death_line_waiting: false,
            death_fade_working: false,
            model_ready: false,
            revive_colour_working: false,
            grabbed_victim_allowed: true,
            grabbed_victim_pad_controlled: false,
            grabbed_victim_struggle: 0.0,
            conversation_manager: true,
            motion_blending: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RehitLock {
    pub attacker: ActorId,
    pub remaining: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PendingTactic {
    pub id: u8,
    pub recipient: Option<ActorId>,
    pub target: Option<ActorId>,
    pub remaining: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GrabState {
    pub victim: ActorId,
    pub remaining: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SuddenDeathTarget {
    pub actor: ActorId,
    pub rate: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ItemUse {
    pub number: u32,
    pub target_type: u8,
    pub motion_variant: u8,
    pub target: Option<ActorId>,
    pub revive_identity: Option<(u16, u16)>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ActionState {
    pub hero: bool,
    pub kind: u8,
    pub base_status: u8,
    pub animation_type: u8,
    pub pending_kind: Option<u8>,
    /// Overrides the current kind for interrupt lookup. It is independent of the
    /// queued successor.
    pub interrupt_kind_override: Option<u8>,
    pub priority_floor: Option<u8>,
    pub frozen: bool,
    /// The final freeze-mask bit was removed.
    pub unfreeze_requested: bool,
    /// Holds a damage clip when no down clip exists.
    pub no_down_freeze: bool,
    /// Constructor idle request, cleared by the next process.
    pub initial_idle_request: bool,
    /// A direct request was accepted (even a duplicate).
    pub direct_motion_requested: bool,
    pub motion_locked: bool,
    pub motion_attribute: u32,
    pub collision_attribute: u32,
    pub attack_phase: u8,
    pub attack_index: u8,
    pub attack_target: Option<ActorId>,
    pub attack_not_move: u8,
    pub attack_volty: bool,
    pub special_attack: u8,
    pub combo: [u8; 5],
    pub chain_step: u8,
    pub chain_requested: bool,
    pub chain_volty: bool,
    pub combo_accept: bool,
    pub chain_prohibited: bool,
    pub criticaled: bool,
    pub prohibit_attack: bool,
    pub prohibit_chain: bool,
    pub prohibit_guard: bool,
    pub link_refusal: u8,
    pub guard_latch: u8,
    pub guard_succeeded: bool,
    pub guard_refreshed: bool,
    pub guard_counter_source: f32,
    pub guard_counter_window: f32,
    pub revenge_window: f32,
    pub post_get_up_window: f32,
    pub status_invincibility: u8,
    pub untargetable: bool,
    pub super_armour: bool,
    pub damage_chain: u32,
    pub damage_chain_time: f32,
    /// Mod feature `kh2-combo`: the KH2 revenge counter, raised by each KH2
    /// hit's revenge value and drained by 1 a tick.
    #[serde(default)]
    pub kh2_revenge: f32,
    pub guard_chain: u32,
    pub guard_chain_time: f32,
    pub juggle_count: u32,
    pub juggle_time: f32,
    pub rehit_locks: Vec<RehitLock>,
    pub detour_time: f32,
    pub rotation_time: f32,
    pub down_time: f32,
    pub dying_stage: u8,
    pub dying_time: f32,
    pub charge_state: u8,
    pub prayer: bool,
    pub magic_level: u8,
    pub prayer_id: u8,
    pub charge_elapsed: f32,
    pub charge_needed: f32,
    pub miracle_cooldown: f32,
    /// A 32-bit count.
    pub prayer_count: u32,
    pub item_state: u8,
    pub item: Option<ItemUse>,
    pub backstep_state: u8,
    pub formation_member: bool,
    pub formation_active: bool,
    pub sequencer_running: bool,
    pub tactic: Option<PendingTactic>,
    pub grab: Option<GrabState>,
    pub volty_cooldown: f32,
    pub revive_state: u8,
    pub special_pose: Option<u8>,
    /// Mirrors the model's motion counter being below zero; the special pose
    /// shows only while it is.
    #[serde(default)]
    pub motion_blending: bool,
    pub switched: bool,
    pub damage_side: u8,
    pub sudden_death: Vec<SuddenDeathTarget>,
    pub prohibit_conversation: u8,
    pub fake_death: bool,
    pub last_bustup_base_signal: f32,
    /// The damage-to-target check compares this timestamp to the current battle clock.
    pub damage_to_target_time: f32,
    pub freeze_flags: u8,
    pub use_fb_request: bool,
    pub attack_speed: f32,
    pub damage_yaw: f32,
    /// An attack request (-3) writes the selected runtime set before later checks.
    /// The World consumes this write even when the request returns -1.
    pub runtime_set_write: Option<(u8, u8)>,
}

impl ActionState {
    pub fn new(hero: bool, combo: [u8; 5], animation_type: u8) -> Self {
        Self {
            hero,
            kind: 0,
            base_status: 0,
            animation_type,
            pending_kind: None,
            interrupt_kind_override: None,
            priority_floor: None,
            frozen: false,
            unfreeze_requested: false,
            no_down_freeze: false,
            initial_idle_request: true,
            direct_motion_requested: false,
            motion_locked: false,
            motion_attribute: 0,
            collision_attribute: 0,
            attack_phase: 0,
            attack_index: 0,
            attack_target: None,
            attack_not_move: 0,
            attack_volty: false,
            special_attack: 0,
            combo,
            chain_step: 0,
            chain_requested: false,
            chain_volty: false,
            combo_accept: false,
            chain_prohibited: false,
            criticaled: false,
            prohibit_attack: false,
            prohibit_chain: false,
            prohibit_guard: false,
            link_refusal: 0,
            guard_latch: 0,
            guard_succeeded: false,
            guard_refreshed: false,
            guard_counter_source: 0.0,
            guard_counter_window: 0.0,
            revenge_window: 0.0,
            post_get_up_window: 0.0,
            status_invincibility: 0,
            untargetable: false,
            super_armour: false,
            damage_chain: 0,
            damage_chain_time: 0.0,
            kh2_revenge: 0.0,
            guard_chain: 0,
            guard_chain_time: 0.0,
            juggle_count: 0,
            juggle_time: 0.0,
            rehit_locks: Vec::new(),
            detour_time: 0.0,
            rotation_time: 0.0,
            down_time: 0.0,
            dying_stage: 0,
            dying_time: 0.0,
            charge_state: 0,
            prayer: false,
            magic_level: 0,
            prayer_id: 0,
            charge_elapsed: 0.0,
            charge_needed: 0.0,
            miracle_cooldown: 0.0,
            prayer_count: 0,
            item_state: 0,
            item: None,
            backstep_state: 0,
            formation_member: false,
            formation_active: false,
            sequencer_running: false,
            tactic: None,
            grab: None,
            volty_cooldown: 0.0,
            revive_state: 0,
            special_pose: None,
            motion_blending: false,
            switched: false,
            damage_side: 0xff,
            sudden_death: Vec::new(),
            prohibit_conversation: 0,
            fake_death: false,
            last_bustup_base_signal: 0.0,
            damage_to_target_time: -1.0,
            freeze_flags: 0,
            use_fb_request: false,
            attack_speed: 1.0,
            damage_yaw: 0.0,
            runtime_set_write: None,
        }
    }
    pub fn public_status(&self) -> u8 {
        if self.attack_phase == 3 {
            13
        } else if matches!(self.attack_phase, 1 | 2) {
            3
        } else if self.charge_state == 1 {
            4
        } else if (2..=4).contains(&self.charge_state) {
            if self.prayer { 16 } else { 14 }
        } else if self.item_state != 0 {
            18
        } else if self.backstep_state != 0 {
            6
        } else if self.guard_latch != 0 {
            5
        } else if let Some(pose) = self.special_pose
            && self.motion_blending
        {
            pose
        } else if self.kind == 0 && self.no_down_freeze {
            10
        } else {
            self.base_status
        }
    }
    pub fn can_interrupt(&self, requested: u8) -> bool {
        let current = self.interrupt_kind_override.unwrap_or(self.kind);
        !self.motion_locked
            && !self.frozen
            && self.freeze_flags == 0
            && self.priority_floor.is_none_or(|floor| requested >= floor)
            && self.animation_type != 0
            && (self.animation_type != 1 || matches!(requested, 1 | 3))
            && INTERRUPTS
                .get(usize::from(requested))
                .is_some_and(|row| current < 19 && row & (1u32 << current) != 0)
    }
    /// Turning needs a turnable motion; attacking, charging, casting and
    /// praying keep the current facing.
    pub fn can_rotate(&self) -> bool {
        motion_can_rotate(self.kind) && !(13..=16).contains(&self.public_status())
    }
    pub fn can_volty_break(&self) -> bool {
        self.motion_attribute & 2 != 0 && self.volty_cooldown <= 0.0
    }
    pub fn full_volty_aura_request(
        &self,
        facts: FullVoltyAuraFacts,
    ) -> io::Result<Option<ActionEffect>> {
        if !facts.volty_percent.is_finite() {
            return Err(invalid("non-finite full-Volty aura gauge"));
        }
        let eligible = self.motion_attribute & 2 != 0
            && facts.team & 15 != 0
            && facts.volty_percent >= 1.0
            && !matches!(facts.ailment, 9 | 10)
            && !matches!(self.public_status(), 0 | 9 | 10 | 11 | 12);
        Ok(match (eligible, facts.present) {
            (true, false) => Some(ActionEffect::StartFullVoltyAura),
            (false, true) => Some(ActionEffect::EndFullVoltyAura),
            _ => None,
        })
    }
    /// Writes 300 only after the aura's initialization returned >= 0.
    pub fn full_volty_aura_created(&mut self) {
        self.volty_cooldown = 300.0;
    }
    pub fn full_volty_aura_deleted(&mut self) {
        self.volty_cooldown = 0.0;
    }
    /// This subtraction follows creation/deletion in the same process, and keeps
    /// a negative overshoot until a later write.
    pub fn advance_full_volty_cooldown(&mut self, delta: f32) -> io::Result<()> {
        if !delta.is_finite() || delta < 0.0 || !self.volty_cooldown.is_finite() {
            return Err(invalid("invalid full-Volty aura clock"));
        }
        if self.volty_cooldown > 0.0 {
            self.volty_cooldown -= delta;
        }
        Ok(())
    }
    pub fn next_attack_id(&self) -> u8 {
        if self.chain_volty || self.grab.is_some() {
            10
        } else {
            self.combo
                .get(usize::from(self.chain_step))
                .copied()
                .unwrap_or(0xff)
        }
    }
    /// Checks the authored marker before the control callback is allowed to
    /// request a successor.
    pub fn check_combo_branch(&self, id: u8) -> bool {
        let next = if self.chain_volty {
            10
        } else {
            self.combo
                .get(usize::from(self.chain_step))
                .copied()
                .unwrap_or(u8::MAX)
        };
        id == u8::MAX || id == next
    }
    pub fn can_chain_attack(&self, force: bool, ailment: u8) -> bool {
        self.kind == 4
            && self.combo_accept
            && !self.chain_requested
            && !self.chain_prohibited
            && (force || (self.chain_step < 5 && self.next_attack_id() != 0xff))
            && ailment_can_attack(ailment)
    }
    pub fn capabilities(
        &self,
        parameters: ActionParameters,
        source: &impl ActionSource,
    ) -> ActionCapabilities {
        ActionCapabilities {
            can_rotate: self.can_rotate(),
            can_first_attack: self.can_interrupt(4) && self.kind != 4 && self.attack_phase == 0,
            can_chain_attack: self.can_chain_attack(false, parameters.ailment),
            can_guard: !self.prohibit_guard
                && source.motion_exists(8)
                && ailment_can_guard(parameters.ailment),
            can_backstep: self.can_interrupt(6) && source.motion_exists(10),
            can_magic_charge: self.charge_state == 0
                && self.item_state == 0
                && self.backstep_state == 0
                && self.can_interrupt(9),
            can_item: matches!(self.public_status(), 1 | 2)
                && self.can_interrupt(12)
                && ailment_can_item(parameters.ailment),
            can_tactics: self.tactic.is_none()
                && !self.sequencer_running
                && !self.tactics_failure(parameters.ailment),
        }
    }
    pub fn is_dying_process_finished(&self) -> bool {
        self.dying_stage == 4
    }
    pub fn is_invincible(&self, attacker: Option<ActorId>, pierce: bool) -> bool {
        attacker.is_some_and(|attacker| {
            self.rehit_locks
                .iter()
                .any(|entry| entry.attacker == attacker)
        }) || self.grab.is_some()
            || (!pierce
                && (self.guard_counter_window > 0.0
                    || self.post_get_up_window > 0.0
                    || self.status_invincibility != 0))
    }
    pub fn set_rehit_lock(&mut self, attacker: ActorId, time: f32) {
        if time <= 0.0 {
            if let Some(index) = self
                .rehit_locks
                .iter()
                .position(|entry| entry.attacker == attacker)
            {
                self.rehit_locks.remove(index);
            }
        } else if self.rehit_locks.len() < 30 {
            self.rehit_locks.push(RehitLock {
                attacker,
                remaining: time,
            });
        }
    }
    pub fn annul_chain(&mut self) {
        self.chain_prohibited = true;
        self.chain_requested = false;
        self.chain_volty = false;
    }
    pub fn tactics_failure(&self, ailment: u8) -> bool {
        (7..=12).contains(&self.public_status())
            || !ailment_can_tactics(ailment)
            || self.formation_active
    }
    pub fn using_item_number(&self) -> u32 {
        self.item.as_ref().map_or(0, |item| item.number)
    }
    pub fn using_item_target(&self) -> Option<ActorId> {
        self.item.as_ref().and_then(|item| item.target)
    }
    /// Returns the effects of stopping an approach on the deleted character.
    pub fn character_deleted(&mut self, deleted: ActorId) -> Vec<ActionEffect> {
        let mut effects = Vec::new();
        if self.attack_target == Some(deleted) {
            self.stop_attack_move(false, &mut effects);
            self.attack_target = None;
        }
        self.rehit_locks.retain(|entry| entry.attacker != deleted);
        self.sudden_death.retain(|entry| entry.actor != deleted);
        if self.grab.is_some_and(|grab| grab.victim == deleted) {
            self.grab = None;
        }
        if let Some(item) = self.item.as_mut()
            && item.target == Some(deleted)
        {
            item.target = None;
        }
        if let Some(tactic) = self.tactic.as_mut() {
            if tactic.recipient == Some(deleted) {
                tactic.recipient = None;
            }
            if tactic.target == Some(deleted) {
                tactic.target = None;
            }
        }
        effects
    }

    fn change_kind(
        &mut self,
        new: u8,
        parameters: ActionParameters,
        effects: &mut Vec<ActionEffect>,
    ) {
        let old = self.kind;
        if old == 4 {
            let special = !matches!(self.special_attack, 0 | 0xff);
            if new != 4 {
                effects.push(ActionEffect::CheckSuddenDeath);
                self.attack_phase = 0;
                self.rotation_time = -1.0;
                self.attack_volty = false;
                self.attack_target = None;
                self.chain_step = 0;
                self.chain_requested = false;
                self.chain_volty = false;
                self.combo_accept = false;
                self.chain_prohibited = false;
            }
            // Each attack of a chain is judged and cleared on its own.
            effects.push(ActionEffect::AttackFinished {
                special,
                chain_ended: new != 4,
            });
            self.revenge_window = 0.0;
            if self.special_attack != 0xff {
                self.special_attack = 0;
            }
        }
        if new == 4 {
            if self.special_attack == 0xff {
                self.special_attack = 1;
                effects.push(ActionEffect::AddVolty(-volty_cost(
                    10,
                    parameters.save_volty,
                )));
            }
            self.chain_step = self.chain_step.wrapping_add(1);
            self.chain_requested = false;
            self.chain_volty = false;
            self.combo_accept = !self.hero;
            self.attack_phase = 3;
            effects.push(ActionEffect::AttackStarted {
                index: self.attack_index,
                special: self.special_attack != 0,
            });
            effects.push(ActionEffect::SetAttackParameter {
                motion: u8::MAX,
                parameter: u8::MAX,
            });
        }
        if old == 18 {
            effects.push(ActionEffect::DeleteRequest);
        }
        if old == 2 {
            self.guard_chain = 0;
            self.guard_chain_time = 0.0;
        }
        if old == 12 {
            self.item_state = 0;
            self.item = None;
        }
        if old == 6 {
            self.backstep_state = 0;
        }
        if old == 14 && new == 1 && self.hero {
            self.post_get_up_window = 20.0;
        }
        if old == 17 || new == 17 {
            self.down_time = 0.0;
        }
        if new == 17 && self.hero && parameters.live {
            effects.push(ActionEffect::PartyDownConversation);
        }
        if matches!(old, 9 | 10) {
            self.charge_state = if new == 11 { 5 } else { 0 };
            if new == 11 && self.prayer {
                // The prayer count is a word that counts up only while
                // unsigned-below 0x7FFFFFFF.
                if self.prayer_count < 0x7fff_ffff {
                    self.prayer_count += 1;
                }
                self.miracle_cooldown = 210.0;
            }
        }
        if old == 11 {
            self.charge_state = 0;
        }
        self.kind = new;
        self.base_status = KIND_STATUS[usize::from(new)];
        if new == 11 && self.prayer {
            self.base_status = 17;
        }
        self.special_pose = if !self.hero && new == 1 && matches!(old, 15 | 13) {
            Some(KIND_STATUS[usize::from(old)])
        } else {
            None
        };
        if !motion_can_rotate(new) {
            effects.push(ActionEffect::SnapPosture);
        }
        self.criticaled = false;
    }

    fn start_motion(
        &mut self,
        kind: u8,
        motion: u8,
        compensation: f32,
        parameters: ActionParameters,
        source: &impl ActionSource,
        effects: &mut Vec<ActionEffect>,
    ) -> bool {
        if !compensation.is_finite() || !self.can_interrupt(kind) || !source.motion_exists(motion) {
            return false;
        }
        let _ = parameters;
        self.priority_floor = Some(kind);
        self.pending_kind = Some(1);
        effects.push(ActionEffect::MotionRequest {
            motion,
            action_kind: kind,
            compensation,
        });
        true
    }

    /// Starts the ex-die motion. When it ends the action drops to kind 0,
    /// and leaving kind 18 requests the character's deletion.
    pub fn set_ex_die(&mut self, effects: &mut Vec<ActionEffect>) -> bool {
        if !self.can_interrupt(18) {
            return false;
        }
        self.priority_floor = Some(18);
        self.pending_kind = Some(0);
        effects.push(ActionEffect::MotionRequest {
            motion: 19,
            action_kind: 18,
            compensation: 0.0,
        });
        true
    }

    /// Clears freeze bits; clearing the last one asks the motion to resume.
    pub fn off_freeze_flag(&mut self, mask: u8) -> bool {
        let old = self.freeze_flags;
        self.freeze_flags &= !mask;
        let released = old != 0 && self.freeze_flags == 0;
        if released {
            self.unfreeze_requested = true;
        }
        released
    }

    /// The damage clip on `side`, or on the other side when that one is
    /// absent, with the down clip queued behind it when there is one.
    fn set_damage_motion(
        &mut self,
        side: u8,
        parameters: ActionParameters,
        source: &impl ActionSource,
        effects: &mut Vec<ActionEffect>,
    ) -> bool {
        let chosen = if source.motion_exists(16 + 50 * side) {
            side
        } else {
            1 - side
        };
        if !self.start_motion(16, 16 + 50 * chosen, 0.0, parameters, source, effects) {
            return false;
        }
        self.damage_side = chosen;
        self.pending_kind = Some(17);
        self.no_down_freeze = !source.motion_exists(17 + 50 * chosen);
        if !self.no_down_freeze {
            effects.push(ActionEffect::QueueMotion {
                motion: 17 + 50 * chosen,
                action_kind: 17,
                compensation: source.compensation_frame(16, 17),
            });
        }
        true
    }

    pub fn apply_animation_event(
        &mut self,
        event: ActionAnimationEvent,
        parameters: ActionParameters,
        source: &impl ActionSource,
    ) -> io::Result<Vec<ActionEffect>> {
        let mut effects = Vec::new();
        match event {
            ActionAnimationEvent::ChangeKind(kind) => {
                if kind >= 19 {
                    return Err(invalid("animation action kind outside native table"));
                }
                self.change_kind(kind, parameters, &mut effects);
                self.priority_floor = None;
            }
            ActionAnimationEvent::ComboAccept => self.combo_accept = true,
            ActionAnimationEvent::ComboBranch => {
                self.combo_accept = false;
                if self.chain_requested {
                    let id = self.next_attack_id();
                    let motion = attack_motion(id);
                    let compensation =
                        source.compensation_frame(self.chain_step.wrapping_sub(1), self.chain_step);
                    if id != 0xff
                        && (!self.chain_volty || parameters.volty >= 10)
                        && self.can_interrupt(4)
                        && source.motion_exists(motion)
                    {
                        self.attack_index = id;
                        self.attack_volty = self.chain_volty;
                        if self.attack_volty && id == 10 {
                            self.special_attack = 0xff;
                        }
                        if self.start_motion(
                            4,
                            motion,
                            compensation,
                            parameters,
                            source,
                            &mut effects,
                        ) {
                            self.rotation_time = compensation;
                        }
                    }
                } else {
                    effects.push(ActionEffect::CheckSuddenDeath);
                }
            }
            ActionAnimationEvent::MagicCountdownStart => {
                if self.charge_state == 3 {
                    self.charge_state = 4;
                }
            }
            ActionAnimationEvent::MotionAttribute {
                flags,
                collision_attribute,
                priority_floor,
            } => {
                if priority_floor.is_some_and(|kind| kind >= 19) {
                    return Err(invalid("motion priority outside native table"));
                }
                self.motion_attribute = flags;
                self.collision_attribute = collision_attribute;
                self.priority_floor = priority_floor;
            }
            ActionAnimationEvent::Freeze(frozen) => {
                self.frozen = frozen;
                if frozen {
                    self.stop_attack_move(true, &mut effects);
                }
            }
            ActionAnimationEvent::MotionLock(locked) => self.motion_locked = locked,
            ActionAnimationEvent::Switched(switched) => self.switched = switched,
        }
        Ok(effects)
    }

    /// Keeps up to 24 distinct targets and raises a duplicate's rate only when the
    /// new signed rate is greater.
    pub fn queue_sudden_death(&mut self, actor: ActorId, rate: i32) -> bool {
        if let Some(old) = self
            .sudden_death
            .iter_mut()
            .find(|entry| entry.actor == actor)
        {
            old.rate = old.rate.max(rate);
            return true;
        }
        if self.sudden_death.len() >= 24 {
            return false;
        }
        self.sudden_death.push(SuddenDeathTarget { actor, rate });
        true
    }
    pub fn do_switch(
        &mut self,
        parameters: ActionParameters,
        source: &impl ActionSource,
    ) -> io::Result<Vec<ActionEffect>> {
        let mut effects = Vec::new();
        if !self.start_motion(8, 20, 0.0, parameters, source, &mut effects) {
            return Err(refused("switch motion unavailable"));
        }
        self.pending_kind = Some(1);
        Ok(effects)
    }
    /// A fake down; this gesture is separate from the AI's damage-motion-only plus
    /// fake-death command.
    pub fn do_fake_down(
        &mut self,
        parameters: ActionParameters,
        source: &impl ActionSource,
        conversation_ready: bool,
    ) -> io::Result<Vec<ActionEffect>> {
        if self.item_state != 0 {
            return Err(refused("item prevents fake-down gesture"));
        }
        let mut effects = Vec::new();
        if !self.start_motion(7, 21, -1.0, parameters, source, &mut effects) {
            return Err(refused("fake-down motion unavailable"));
        }
        self.stop_attack_move(true, &mut effects);
        if conversation_ready {
            effects.push(ActionEffect::Conversation(0xe0));
        }
        Ok(effects)
    }
    pub fn do_fire_jump(
        &mut self,
        parameters: ActionParameters,
        source: &impl ActionSource,
    ) -> io::Result<Vec<ActionEffect>> {
        self.do_fake_down(parameters, source, false)
    }
    pub fn do_idle(
        &mut self,
        forced: bool,
        parameters: ActionParameters,
        source: &impl ActionSource,
    ) -> io::Result<Vec<ActionEffect>> {
        let mut effects = Vec::new();
        if !forced && !self.can_interrupt(1) {
            return Err(refused("idle motion unavailable"));
        }
        if forced {
            effects.push(ActionEffect::ResetMotion);
        }
        self.queue_idle(parameters, source, &mut effects);
        self.stop_attack_move(forced, &mut effects);
        Ok(effects)
    }
    /// The get-up also queues idle directly when its clip is absent. It stores the
    /// group request without the idle interrupt gate.
    fn queue_idle(
        &mut self,
        parameters: ActionParameters,
        source: &impl ActionSource,
        effects: &mut Vec<ActionEffect>,
    ) {
        let motion = if matches!(parameters.ailment, 6 | 9) && source.motion_exists(51) {
            51
        } else {
            1
        };
        self.pending_kind = Some(1);
        self.priority_floor = Some(1);
        effects.push(ActionEffect::MotionRequest {
            motion,
            action_kind: 1,
            compensation: 0.0,
        });
    }
    pub fn do_pose(
        &mut self,
        pose: u8,
        forced: bool,
        parameters: ActionParameters,
        source: &impl ActionSource,
    ) -> io::Result<Vec<ActionEffect>> {
        if !forced && (self.item_state != 0 || self.backstep_state != 0) {
            return Err(refused("item or back step prevents pose"));
        }
        if !forced && !self.can_interrupt(5) {
            return Err(refused("pose cannot interrupt"));
        }
        let motion = if source.pose_motion_exists(pose) {
            pose
        } else {
            let alternative = match pose {
                5 => 6,
                6 => 5,
                _ => return Err(refused("pose source motion unavailable")),
            };
            if !source.pose_motion_exists(alternative) {
                return Err(refused("pose source motion unavailable"));
            }
            alternative
        };
        let _ = parameters;
        let mut effects = Vec::new();
        self.priority_floor = Some(5);
        self.pending_kind = Some(1);
        effects.push(ActionEffect::DirectMotion(DirectMotionRequest {
            motion,
            variant: 0,
            action_kind: 5,
            slot: Some(3),
            speed: 1.0,
            compensation: None,
            end_frame: 0.0,
            repeats: if motion == 8 { 0 } else { -1 },
            restart: false,
        }));
        self.stop_attack_move(true, &mut effects);
        Ok(effects)
    }
    /// The motion part of a damage-motion-only request. The World bridge owns the
    /// fall inertia writes after this source-backed motion succeeds.
    pub fn do_damage_motion_only(
        &mut self,
        magnitude: f32,
        side: u8,
        force_fall: bool,
        parameters: ActionParameters,
        source: &impl ActionSource,
    ) -> io::Result<Vec<ActionEffect>> {
        if !magnitude.is_finite() || side > 1 {
            return Err(invalid("damage-motion arguments invalid"));
        }
        // Every request ends fake death, even a refused one.
        self.fake_death = false;
        if magnitude == 0.0 && self.public_status() == 9 {
            return Err(refused("zero launch cannot interrupt damage"));
        }
        let mut effects = Vec::new();
        if !self.set_damage_motion(side, parameters, source, &mut effects) && !force_fall {
            return Err(refused("damage source motion unavailable"));
        }
        self.stop_attack_move(true, &mut effects);
        Ok(effects)
    }
    /// A spoil that killed: the ex-die clip when the character has one,
    /// whether or not it starts; otherwise the dying process starts and the
    /// damage clip plays, or the dying wait is cut to its last tick when the
    /// clip cannot start. Every such death ends fake death and stops the
    /// attack move. The World gives a body without the ex-die clip its facing
    /// and knock-back first.
    pub fn do_damage_spoil_reaction(
        &mut self,
        parameters: ActionParameters,
        source: &impl ActionSource,
    ) -> io::Result<Vec<ActionEffect>> {
        if parameters.live {
            return Ok(Vec::new());
        }
        let mut effects = Vec::new();
        if source.motion_exists(19) {
            // A refused ex-die motion does not fall back to the damage fall.
            self.set_ex_die(&mut effects);
        } else {
            if self.dying_stage == 0 {
                self.dying_stage = 1;
            }
            if !self.set_damage_motion(0, parameters, source, &mut effects)
                && matches!(self.dying_stage, 1 | 2)
            {
                self.dying_stage = 2;
                self.dying_time = 1.0;
            }
        }
        self.fake_death = false;
        self.stop_attack_move(true, &mut effects);
        Ok(effects)
    }
    pub fn do_provoke(
        &mut self,
        parameters: ActionParameters,
        source: &impl ActionSource,
    ) -> io::Result<Vec<ActionEffect>> {
        if self.item_state != 0 || self.backstep_state != 0 {
            return Err(refused("item or back step in progress"));
        }
        let mut effects = Vec::new();
        if !self.can_interrupt(5) || !source.motion_exists(23) {
            return Err(refused("provoke motion unavailable"));
        }
        let _ = parameters;
        self.priority_floor = Some(5);
        self.pending_kind = Some(1);
        effects.push(ActionEffect::DirectMotion(DirectMotionRequest {
            motion: 23,
            variant: 0,
            action_kind: 5,
            slot: None,
            speed: 1.0,
            compensation: Some(15.0),
            end_frame: 0.0,
            repeats: 0,
            restart: false,
        }));
        self.stop_attack_move(true, &mut effects);
        Ok(effects)
    }
    pub fn do_get_up(
        &mut self,
        parameters: ActionParameters,
        source: &impl ActionSource,
    ) -> io::Result<Vec<ActionEffect>> {
        if !parameters.live || self.public_status() != 10 {
            return Err(refused("get up requires a live down character"));
        }
        // Getting up releases the missing-down freeze before checking
        // whether the get-up request can interrupt. Other freeze bits survive.
        if self.no_down_freeze {
            let old = self.freeze_flags;
            self.freeze_flags &= !1;
            if old != 0 && self.freeze_flags == 0 {
                self.unfreeze_requested = true;
            }
            self.no_down_freeze = false;
        }
        // Getting up clears fake death after the get-up request, including a
        // refused motion request. The initial live/down gates still retain it.
        self.fake_death = false;
        if !self.can_interrupt(14) {
            return Err(refused("get up cannot interrupt current motion"));
        }
        let motion = 18u8.wrapping_add(50u8.wrapping_mul(self.damage_side));
        let mut effects = Vec::new();
        if !source.motion_exists(motion) {
            self.queue_idle(parameters, source, &mut effects);
        } else if !self.start_motion(14, motion, 0.0, parameters, source, &mut effects) {
            return Err(refused("get up and idle motions unavailable"));
        } else {
            self.pending_kind = Some(1);
        }
        // Getting up consumes the stored damage side after either success.
        self.damage_side = 0xff;
        Ok(effects)
    }
    /// The movement owner resolves the actual motion variant and speed from
    /// motion attributes and revisions; animation still owns root motion.
    pub fn do_forward(
        &mut self,
        motion: u8,
        speed: f32,
        force_stop: bool,
        parameters: ActionParameters,
        source: &impl ActionSource,
    ) -> io::Result<Vec<ActionEffect>> {
        if !speed.is_finite() {
            return Err(invalid("non-finite move speed"));
        }
        let mut effects = Vec::new();
        if force_stop {
            self.stop_attack_move(false, &mut effects);
        }
        if !self.can_interrupt(3) {
            return Err(refused("move motion unavailable"));
        }
        // Moving submits a motion-group request without probing literal
        // clip 3; the group's attributes may select clip 4 or clip 2.
        let _ = (parameters, source);
        self.priority_floor = Some(3);
        effects.push(ActionEffect::MotionRequest {
            motion,
            action_kind: 3,
            compensation: 0.0,
        });
        self.pending_kind = Some(1);
        effects.push(ActionEffect::SetMotionSpeed(speed));
        Ok(effects)
    }

    /// A looping bend replays once its first two stiffness intervals expire; the
    /// World retains that motion-controller timer.
    pub fn do_bend(
        &mut self,
        side: u8,
        stiffness: [f32; 3],
        parameters: ActionParameters,
        source: &impl ActionSource,
    ) -> io::Result<Vec<ActionEffect>> {
        if stiffness.iter().any(|value| !value.is_finite()) {
            return Err(invalid("non-finite bend stiffness"));
        }
        let motion = |side: u8| 24u8.wrapping_add(50u8.wrapping_mul(side));
        let side = if source.motion_exists(motion(side)) {
            side
        } else {
            side ^ 1
        };
        let mut effects = Vec::new();
        if !self.start_motion(
            15,
            motion(side),
            -stiffness[0],
            parameters,
            source,
            &mut effects,
        ) {
            return Err(refused("bend motion unavailable"));
        }
        self.pending_kind = Some(1);
        self.stop_attack_move(true, &mut effects);
        Ok(effects)
    }

    pub fn do_attack(
        &mut self,
        request: AttackRequest,
        target: Option<ActorId>,
        parameters: ActionParameters,
        source: &impl ActionSource,
    ) -> io::Result<Vec<ActionEffect>> {
        if self.item_state != 0 || self.backstep_state != 0 {
            return Err(refused("item or back step in progress"));
        }
        if self.prohibit_attack {
            self.link_refusal = 1;
            return Err(refused("formation prohibits attack"));
        }
        if request == AttackRequest::GrabLoop {
            if self.grab.is_none() {
                return Err(refused("grab loop has no victim"));
            }
            let mut effects = Vec::new();
            // This increments the actual playing motion, then decomposes its
            // low byte into base/variant operands.
            let motion = source
                .playing_motion()
                .ok_or_else(|| refused("grab attack animation owner absent"))?
                .wrapping_add(1);
            if !self.can_interrupt(4) || !source.motion_exists(motion) {
                return Err(refused("grab attack motion unavailable"));
            }
            self.priority_floor = Some(4);
            self.pending_kind = Some(1);
            effects.push(ActionEffect::DirectMotion(DirectMotionRequest {
                motion: motion % 50,
                variant: motion / 50,
                action_kind: 4,
                slot: None,
                speed: 1.0,
                compensation: Some(5.0),
                end_frame: 0.0,
                repeats: -1,
                restart: true,
            }));
            return Ok(effects);
        }
        let (id, volty, explicit_allowed) = match request {
            AttackRequest::NextCombo => {
                let id = self.next_attack_id();
                if matches!(id, 0xff | 10) {
                    return Err(refused("no next normal combo attack"));
                }
                (id, false, true)
            }
            AttackRequest::VoltyAttack => (10, true, true),
            AttackRequest::Explicit {
                id,
                wide_member_zero,
            } => (id, false, !wide_member_zero),
            AttackRequest::GrabLoop => unreachable!(),
        };
        let motion = attack_motion(id);
        let properties = source
            .attack_properties(motion)
            .ok_or_else(|| refused("attack parameter not loaded"))?;
        if volty {
            self.runtime_set_write = Some((motion, 1));
        }
        if !ailment_can_attack(parameters.ailment) && matches!(properties.class, 0 | 1 | 10) {
            return Err(refused("ailment prohibits this attack class"));
        }
        let mut effects = Vec::new();
        if self.kind == 4 {
            if self.prohibit_chain {
                self.link_refusal = 1;
                return Err(refused("formation prohibits chain"));
            }
            if !explicit_allowed || !self.can_chain_attack(id == 10, parameters.ailment) {
                return Err(refused("combo accept window closed"));
            }
            self.chain_requested = true;
            self.chain_volty = id == 10;
        } else {
            if !self.can_interrupt(4) || self.attack_phase != 0 || !source.motion_exists(motion) {
                return Err(refused("first attack cannot interrupt current motion"));
            }
            let in_place = target.is_none()
                || properties.target_filter == 1
                || !matches!(properties.class, 0 | 1)
                || self.attack_not_move == 2;
            // The gauge is checked only before an approach; an in-place
            // request reaches the attack directly.
            if !in_place && volty && parameters.volty < 10 {
                return Err(refused("Volty attack cannot pay10"));
            }
            self.attack_index = id;
            self.attack_volty = volty;
            if in_place {
                if volty {
                    self.special_attack = 0xff;
                }
                if !self.start_motion(4, motion, -1.0, parameters, source, &mut effects) {
                    return Err(refused("attack motion refused"));
                }
                effects.push(ActionEffect::SnapPosture);
            } else {
                self.attack_target = target;
                if self.attack_not_move == 0 {
                    self.attack_phase = 1;
                    self.detour_time = 0.0;
                    if let Some(target) = target {
                        effects.push(ActionEffect::Approach {
                            target,
                            attack_motion: motion,
                        });
                    }
                } else {
                    self.attack_phase = 2;
                    self.rotation_time = f32::MAX;
                }
            }
        }
        self.check_guard_counter(&mut effects);
        self.attack_volty = volty;
        Ok(effects)
    }

    pub fn do_guard(
        &mut self,
        refresh_only: bool,
        parameters: ActionParameters,
        source: &impl ActionSource,
    ) -> io::Result<Vec<ActionEffect>> {
        if self.prohibit_guard
            || !source.motion_exists(8)
            || !ailment_can_guard(parameters.ailment)
            || self.item_state != 0
            || self.backstep_state != 0
        {
            return Err(refused("guard unavailable"));
        }
        let mut effects = Vec::new();
        if !refresh_only || self.guard_succeeded {
            let compensation = if self.guard_succeeded { 0.0 } else { -1.0 };
            let started = self.start_motion(2, 8, compensation, parameters, source, &mut effects);
            if started {
                self.guard_refreshed = true;
            }
            self.stop_attack_move(started, &mut effects);
            if !started {
                return Err(refused("guard motion cannot interrupt"));
            }
        } else {
            if !self.can_interrupt(2) {
                return Err(refused("guard refresh cannot interrupt"));
            }
            self.guard_refreshed = true;
            self.guard_latch = 2;
        }
        Ok(effects)
    }
    pub fn do_backstep(
        &mut self,
        target: Option<ActorId>,
        parameters: ActionParameters,
        _source: &impl ActionSource,
    ) -> io::Result<Vec<ActionEffect>> {
        // The turn toward the target starts in the next process; a missing
        // back-step motion ends the step there.
        if self.attack_phase != 0 || self.item_state != 0 || !self.can_interrupt(6) {
            return Err(refused("back step unavailable"));
        }
        let mut effects = Vec::new();
        self.stop_attack_move(false, &mut effects);
        self.attack_target = target;
        self.backstep_state = 1;
        let _ = parameters;
        Ok(effects)
    }

    pub fn magic_charge_time(level: u8, reduction: i16) -> Option<f32> {
        [0.0, 60.0, 120.0]
            .get(usize::from(level.wrapping_sub(1)))
            .map(|time| (*time - f32::from(reduction)).max(0.0))
    }
    pub fn do_magic_charge(
        &mut self,
        level: u8,
        target: Option<ActorId>,
        parameters: ActionParameters,
        source: &impl ActionSource,
        random: &mut EngineRandom,
    ) -> io::Result<Vec<ActionEffect>> {
        if self.prohibit_attack {
            // The link refusal is set to 1 only while it is 0 (`bnez` skips
            // the store).
            if self.link_refusal == 0 {
                self.link_refusal = 1;
            }
            return Err(refused("formation prohibits magic"));
        }
        if self.charge_state != 0 || self.item_state != 0 || self.backstep_state != 0 {
            return Err(refused("pending action prevents charge"));
        }
        let attack = source
            .attack_properties(14)
            .ok_or_else(|| refused("magic parameter not loaded"))?;
        if !ailment_can_attack(parameters.ailment) && matches!(attack.class, 0 | 1 | 10) {
            return Err(refused("ailment prevents magic class"));
        }
        let max_level = 1 + u8::from(parameters.luck >= 71) + u8::from(parameters.luck >= 161);
        let level = if level == 0 {
            (1 + random.draw_modulo(u32::from(max_level))) as u8
        } else {
            level.min(max_level)
        };
        self.prayer = false;
        self.magic_level = level;
        self.charge_elapsed = 0.0;
        self.charge_needed =
            Self::magic_charge_time(level, parameters.short_time_magic).unwrap_or(0.0);
        self.attack_target = if self.attack_not_move == 2 {
            None
        } else {
            target
        };
        self.charge_state = 2;
        let mut effects = Vec::new();
        if self.attack_not_move == 0
            && attack.target_filter != 1
            && let Some(target) = target
        {
            self.charge_state = 1;
            self.detour_time = 0.0;
            effects.push(ActionEffect::Approach {
                target,
                attack_motion: 14,
            });
        }
        self.check_guard_counter(&mut effects);
        Ok(effects)
    }
    pub fn do_magic(&mut self, level: u8, parameters: ActionParameters) {
        if self.charge_state != 4 {
            return;
        }
        let max = 1 + u8::from(parameters.luck >= 71) + u8::from(parameters.luck >= 161);
        let level = level.max(1).min(max);
        if let Some(time) = Self::magic_charge_time(level, parameters.short_time_magic)
            && time <= self.charge_elapsed
        {
            self.magic_level = level;
            self.charge_needed = time;
        }
    }
    pub fn do_pray(
        &mut self,
        id: u8,
        parameters: ActionParameters,
        source: &impl ActionSource,
    ) -> io::Result<Vec<ActionEffect>> {
        if self.charge_state != 0
            || self.item_state != 0
            || self.backstep_state != 0
            || self.miracle_cooldown > 0.0
        {
            return Err(refused("prayer unavailable"));
        }
        if !ailment_can_attack(parameters.ailment) {
            let attack = source
                .attack_properties(if id == 0 { 14 } else { id })
                .unwrap_or_default();
            if matches!(attack.class, 0 | 1 | 6 | 10) {
                return Err(refused("ailment prevents prayer class"));
            }
        }
        self.prayer = true;
        self.prayer_id = id;
        self.charge_elapsed = 0.0;
        self.charge_needed = (120.0 - f32::from(parameters.short_time_miracle)).max(0.0);
        self.charge_state = 2;
        self.attack_target = None;
        let mut effects = vec![ActionEffect::SetAttackBypass {
            animation: 14,
            source: id,
        }];
        self.check_guard_counter(&mut effects);
        Ok(effects)
    }
    pub fn do_use_item(
        &mut self,
        item: ItemUse,
        interrupt_override: bool,
    ) -> io::Result<Vec<ActionEffect>> {
        if !matches!(self.public_status(), 1 | 2)
            || (!interrupt_override && !self.can_interrupt(12))
        {
            return Err(refused("item requires idle or move"));
        }
        let mut effects = Vec::new();
        self.stop_attack_move(false, &mut effects);
        self.item_state = if item.target_type == 3 && item.motion_variant == 1 {
            1
        } else {
            2
        };
        self.attack_target = if item.target_type == 4 {
            None
        } else {
            item.target
        };
        self.item = Some(item);
        Ok(effects)
    }
    pub fn start_tactics(
        &mut self,
        id: u8,
        recipient: Option<ActorId>,
        target: Option<ActorId>,
        cost: u8,
        someone_starting: bool,
        parameters: ActionParameters,
    ) -> io::Result<Vec<ActionEffect>> {
        if self.tactic.is_some()
            || someone_starting
            || self.sequencer_running
            || self.tactics_failure(parameters.ailment)
            || parameters.volty < cost
        {
            return Err(refused("tactics cannot start"));
        }
        self.tactic = Some(PendingTactic {
            id,
            recipient,
            target,
            remaining: 120.0,
        });
        Ok(vec![
            ActionEffect::AddVolty(-volty_cost(cost, parameters.save_volty)),
            ActionEffect::TacticsAnnouncement {
                id,
                recipient,
                target,
            },
        ])
    }
    pub fn start_grab(
        &mut self,
        victim: ActorId,
        victim_status: u8,
        victim_live: bool,
        victim_pad_controlled: bool,
        victim_is_volty_user: bool,
    ) -> io::Result<Vec<ActionEffect>> {
        if self.grab.is_some()
            || matches!(victim_status, 9 | 10)
            || !victim_live
            || victim_is_volty_user
        {
            return Err(refused("victim cannot be grabbed"));
        }
        if self.formation_member {
            return Ok(Vec::new());
        }
        self.grab = Some(GrabState {
            victim,
            remaining: if victim_pad_controlled { 30.0 } else { 120.0 },
        });
        Ok(vec![ActionEffect::GrabStarted { victim }])
    }

    pub fn stop_attack_move(&mut self, force: bool, effects: &mut Vec<ActionEffect>) {
        if matches!(self.attack_phase, 1 | 2) || (force && self.attack_phase != 0) {
            self.attack_phase = 0;
            self.attack_target = None;
            self.attack_volty = false;
            self.rotation_time = -1.0;
            effects.push(ActionEffect::StopMovement);
        }
        if self.charge_state == 1 || (force && (1..=4).contains(&self.charge_state)) {
            self.charge_state = 0;
            self.attack_target = None;
            self.rotation_time = -1.0;
            effects.push(ActionEffect::StopMovement);
        }
        if force {
            // A forced stop also ends an item or back-step turn and drops its target.
            if self.item_state != 0 {
                self.item_state = 0;
                self.rotation_time = -1.0;
                self.attack_target = None;
            }
            self.item = None;
            if self.backstep_state != 0 {
                self.backstep_state = 0;
                self.rotation_time = -1.0;
                self.attack_target = None;
            }
        }
    }

    /// Resetting the action resets the motion, which preserves the running
    /// animation and its script. The world clears the separate group latch.
    pub fn reset_action(&mut self) -> Vec<ActionEffect> {
        let mut effects = Vec::new();
        self.stop_attack_move(true, &mut effects);
        self.pending_kind = Some(0);
        self.priority_floor = Some(0);
        self.freeze_flags &= !1;
        self.unfreeze_requested = false;
        self.no_down_freeze = false;
        // The motion reset locks the controller; the action's kind and its public
        // base status change through the next ordinary process callback. The
        // constructor-idle and direct-request flags remain untouched.
        self.motion_locked = true;
        effects
    }
    pub fn check_guard_counter(&mut self, effects: &mut Vec<ActionEffect>) {
        if self.guard_counter_source > 0.0 {
            self.guard_counter_source = 0.0;
            self.guard_counter_window = 30.0;
            self.revenge_window = 60.0;
            effects.push(ActionEffect::GuardCounter);
        }
    }

    /// Process the action plugin after field animation events have been read.
    /// Geometry/movement and actual FAS advancement remain in the field owner.
    pub fn advance(
        &mut self,
        facts: ActionFrameFacts,
        parameters: ActionParameters,
        source: &impl ActionSource,
        random: &mut EngineRandom,
    ) -> io::Result<Vec<ActionEffect>> {
        let mut effects = self.advance_before_colour(facts, parameters, source, random)?;
        effects.extend(self.advance_after_colour(facts, parameters)?);
        Ok(effects)
    }
    pub fn advance_before_colour(
        &mut self,
        facts: ActionFrameFacts,
        parameters: ActionParameters,
        source: &impl ActionSource,
        random: &mut EngineRandom,
    ) -> io::Result<Vec<ActionEffect>> {
        self.advance_latches(facts)?;
        self.advance_requests_before_colour(facts, parameters, source, random)
    }
    /// Runs before the motion controller's process and idle. The production owner
    /// calls this before advancing that controller.
    pub(crate) fn advance_latches(&mut self, facts: ActionFrameFacts) -> io::Result<()> {
        if !facts.delta.is_finite()
            || facts.delta < 0.0
            || !facts.direction_difference.is_finite()
            || !facts.grabbed_victim_struggle.is_finite()
            || facts.grabbed_victim_struggle < 0.0
        {
            return Err(invalid("invalid action frame facts"));
        }
        if facts.attach_status < 4 {
            return Ok(());
        }
        self.link_refusal = match self.link_refusal {
            1 => 2,
            2 => 0,
            value => value,
        };
        // Load the guard latch byte, decrement and store only while
        // 0 < value, so the byte stops at 0.
        self.guard_latch = self.guard_latch.saturating_sub(1);
        if !self.guard_refreshed {
            self.guard_succeeded = false;
        }
        self.guard_refreshed = false;
        // The post-get-up window is lowered by an EE `sub.s` while
        // above 0 and stored without a clamp.
        tick_unclamped(&mut self.post_get_up_window, facts.delta);
        Ok(())
    }
    pub(crate) fn advance_requests_before_colour(
        &mut self,
        facts: ActionFrameFacts,
        parameters: ActionParameters,
        source: &impl ActionSource,
        random: &mut EngineRandom,
    ) -> io::Result<Vec<ActionEffect>> {
        let mut effects = Vec::new();
        if facts.attach_status < 4 {
            return Ok(effects);
        }
        if self.attack_phase == 1 {
            if facts.target != self.attack_target
                || (self.attack_volty && parameters.volty < 10)
                || self.approach_failed(facts)
            {
                self.stop_attack_move(true, &mut effects);
            } else if facts.approach == ApproachStatus::Arrived {
                self.rotation_time = f32::MAX;
                self.attack_phase = 2;
            }
        } else if self.attack_phase == 2 && facing_ready(facts, self.attack_target) {
            // This block is skipped once the first approach step hands over to
            // the second. Facing and the attack are considered on the following process only.
            if self.attack_volty {
                self.special_attack = 0xff;
            }
            if self.start_motion(
                4,
                attack_motion(self.attack_index),
                -1.0,
                parameters,
                source,
                &mut effects,
            ) {
                self.rotation_time = 2.0;
                self.attack_phase = 3;
            } else {
                self.stop_attack_move(true, &mut effects);
            }
        }
        let initial_charge_state = self.charge_state;
        if self.charge_state == 1 {
            if facts.target != self.attack_target || self.approach_failed(facts) {
                self.stop_attack_move(true, &mut effects);
            } else if facts.approach == ApproachStatus::Arrived {
                self.charge_state = 2;
            }
        }
        // This deliberately falls through to the magic charge: arrival
        // starts charging immediately, unlike a physical attack.
        if self.charge_state == 2 {
            let kind = if self.prayer { 10 } else { 9 };
            // The magic charge requires motion-attribute bit 2, which is set
            // only when both charge motion 13 and casting motion 14 exist.
            if source.motion_exists(13)
                && source.motion_exists(14)
                && self.start_motion(kind, 13, 0.0, parameters, source, &mut effects)
            {
                self.charge_state = 3;
                // Both lines need the conversation manager; without it no
                // Random(100) is drawn.
                if facts.conversation_manager {
                    if self.prayer {
                        effects.push(ActionEffect::Conversation(0xd7));
                    } else if random.draw_modulo(100) < 50 {
                        effects.push(ActionEffect::Conversation(0xd6));
                    }
                }
            } else {
                self.stop_attack_move(true, &mut effects);
            }
        }
        // The state-3 facing write is skipped after starting the charge.
        // States 3/4 execute only when present at block entry.
        if matches!(initial_charge_state, 3 | 4) {
            self.rotation_time = 0.01;
        }
        if initial_charge_state == 4 {
            self.charge_elapsed += facts.delta;
            // Strict >, including level1: an event with delta0 cannot cast.
            if self.charge_elapsed > self.charge_needed
                && (facing_ready(facts, self.attack_target)
                    || self.charge_elapsed >= self.charge_needed + 600.0)
            {
                if self.start_motion(11, 14, 0.0, parameters, source, &mut effects) {
                    if let Some(attack) = source.attack_properties(14)
                        && attack.script != 0
                    {
                        effects.push(ActionEffect::StartScript {
                            number: attack.script,
                        });
                    }
                    self.charge_elapsed = 0.0;
                } else {
                    self.stop_attack_move(true, &mut effects);
                }
            }
        }
        // A throw still turning toward its target keeps rotating (at FLT_MAX
        // turn speed) until facing; the throw itself waits a process.
        if self.item_state == 1 {
            if facing_ready(facts, self.attack_target) {
                self.item_state = 2;
                self.rotation_time = -1.0;
            } else {
                self.rotation_time = f32::MAX;
            }
        } else if self.item_state == 2
            && let Some(item) = self.item
            && self.start_motion(
                12,
                15u8.wrapping_add(50u8.wrapping_mul(item.motion_variant)),
                0.0,
                parameters,
                source,
                &mut effects,
            )
        {
            self.item_state = 3;
        }
        if self.backstep_state == 1 {
            if facing_ready(facts, self.attack_target) {
                if self.start_motion(6, 10, 0.0, parameters, source, &mut effects) {
                    self.backstep_state = 2;
                    self.rotation_time = -1.0;
                } else {
                    self.stop_attack_move(true, &mut effects);
                }
            } else {
                self.rotation_time = f32::MAX;
            }
        }
        tick_positive(&mut self.miracle_cooldown, facts.delta);
        if self.public_status() != 9 {
            if self.rotation_time < 0.0 {
                effects.push(ActionEffect::FreezeRotation);
                self.rotation_time = 0.0;
            } else if self.rotation_time > 0.0 {
                // The timer runs down even with no target to face.
                if let Some(target) = self.attack_target {
                    effects.push(ActionEffect::RotateTo {
                        target,
                        frames: self.rotation_time,
                    });
                }
                if self.rotation_time != f32::MAX {
                    self.rotation_time =
                        crate::camera_runtime::r5900::sub(self.rotation_time, facts.delta);
                }
                if self.rotation_time <= 0.0 {
                    self.rotation_time = -1.0;
                }
            }
        } else {
            // A damaged body turns toward its damage yaw instead of its target.
            effects.push(ActionEffect::TurnToYaw(self.damage_yaw));
        }
        if self.public_status() == 10 {
            self.down_time += facts.delta;
        }
        // The counter source, counter window and revenge window are each
        // lowered by `sub.s` while above 0, with no clamp.
        for timer in [
            &mut self.guard_counter_source,
            &mut self.guard_counter_window,
            &mut self.revenge_window,
        ] {
            tick_unclamped(timer, facts.delta);
        }
        for lock in &mut self.rehit_locks {
            lock.remaining -= facts.delta;
        }
        self.rehit_locks.retain(|lock| lock.remaining > 0.0);
        if let Some(grab) = self.grab.as_mut() {
            grab.remaining -= if facts.grabbed_victim_pad_controlled {
                facts.grabbed_victim_struggle
            } else {
                facts.delta
            };
            if grab.remaining <= 0.0 || !facts.grabbed_victim_allowed {
                effects.push(ActionEffect::GrabReleased {
                    victim: grab.victim,
                });
                self.grab = None;
            }
        }
        tick_chain(
            &mut self.damage_chain_time,
            &mut self.damage_chain,
            facts.delta,
        );
        tick_chain(
            &mut self.guard_chain_time,
            &mut self.guard_chain,
            facts.delta,
        );
        tick_chain(&mut self.juggle_time, &mut self.juggle_count, facts.delta);
        if self.kh2_revenge > 0.0 {
            self.kh2_revenge = (self.kh2_revenge - facts.delta).max(0.0);
        }
        if !facts.airborne {
            self.juggle_count = 0;
            self.juggle_time = 0.0;
        }
        // Dying: down, ten ticks, line C8, fade, deletion.
        match self.dying_stage {
            1 if self.public_status() == 10 => {
                self.dying_time = 10.0;
                self.dying_stage = 2;
                if !self.hero {
                    effects.push(ActionEffect::DeathAnnouncement);
                }
            }
            2 => {
                self.dying_time -= facts.delta;
                if self.dying_time <= 0.0 && !facts.death_line_waiting {
                    if self.hero {
                        self.dying_stage = 4;
                    } else {
                        self.dying_stage = 3;
                        effects.push(ActionEffect::StartDeathFade);
                    }
                }
            }
            3 if !facts.death_fade_working => {
                self.dying_stage = 4;
                effects.push(ActionEffect::DeleteRequest);
            }
            _ => {}
        }
        Ok(effects)
    }
    /// The production owner processes the colour controller between these halves,
    /// then refreshes its readiness facts for revival.
    pub fn advance_after_colour(
        &mut self,
        facts: ActionFrameFacts,
        parameters: ActionParameters,
    ) -> io::Result<Vec<ActionEffect>> {
        let mut effects = self.advance_tactics_after_colour(facts, parameters)?;
        if facts.attach_status >= 4 {
            self.advance_full_volty_cooldown(facts.delta)?;
        }
        effects.extend(self.advance_revival_tail(facts)?);
        Ok(effects)
    }
    /// The World executes actual tactics/formation effects before the aura
    /// tail, then observes that tail's successful visual creation reply.
    pub(crate) fn advance_tactics_after_colour(
        &mut self,
        facts: ActionFrameFacts,
        parameters: ActionParameters,
    ) -> io::Result<Vec<ActionEffect>> {
        let mut effects = Vec::new();
        if facts.attach_status < 4 {
            return Ok(effects);
        }
        if let Some(mut tactic) = self.tactic {
            if self.tactics_failure(parameters.ailment) {
                self.tactic = None;
                effects.push(ActionEffect::CancelTactics);
            } else if !facts.tactics_line_waiting {
                tactic.remaining -= facts.delta;
                if tactic.remaining <= 0.0 {
                    self.tactic = None;
                    effects.push(ActionEffect::TacticsReady {
                        id: tactic.id,
                        recipient: tactic.recipient,
                        target: tactic.target,
                    });
                } else {
                    self.tactic = Some(tactic);
                }
            }
        }
        Ok(effects)
    }
    pub(crate) fn advance_revival_tail(
        &mut self,
        facts: ActionFrameFacts,
    ) -> io::Result<Vec<ActionEffect>> {
        let mut effects = Vec::new();
        if facts.attach_status < 4 {
            return Ok(effects);
        }
        if self.revive_state == 1 && facts.model_ready {
            self.revive_state = 2;
            effects.push(ActionEffect::Revive { fraction: 0.2 });
        }
        // The end check follows in the same frame, and state 1 without a
        // loaded model reaches it as well.
        if matches!(self.revive_state, 1 | 2) && !facts.revive_colour_working {
            self.revive_state = 0;
            self.status_invincibility &= !4;
            effects.push(ActionEffect::ReviveFinished);
        }
        // The special pose ends once the motion has finished blending in.
        self.motion_blending = facts.motion_blending;
        if self.special_pose.is_some() && !self.motion_blending {
            self.special_pose = None;
        }
        Ok(effects)
    }
    /// Dead, short of the dying wait, and standing idle.
    pub fn dead_stander(&self, parameters: ActionParameters) -> bool {
        !parameters.live && self.dying_stage < 2 && self.public_status() == 1
    }
    fn approach_failed(&mut self, facts: ActionFrameFacts) -> bool {
        if !self.hero {
            self.detour_time = if facts.detouring {
                self.detour_time + facts.delta
            } else {
                0.0
            };
            if self.detour_time >= 180.0 {
                return true;
            }
        }
        facts.approach == ApproachStatus::Failed
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for value in [
            self.kind,
            self.base_status,
            self.animation_type,
            self.attack_phase,
            self.attack_index,
            self.attack_not_move,
            self.special_attack,
            self.chain_step,
            self.link_refusal,
            self.guard_latch,
            self.dying_stage,
            self.charge_state,
            self.magic_level,
            self.prayer_id,
        ] {
            fold(u32::from(value));
        }
        fold(self.prayer_count);
        for value in [
            self.item_state,
            self.backstep_state,
            self.revive_state,
            self.status_invincibility,
        ] {
            fold(u32::from(value));
        }
        fold(self.pending_kind.map_or(u32::MAX, u32::from));
        fold(self.interrupt_kind_override.map_or(u32::MAX, u32::from));
        fold(self.priority_floor.map_or(u32::MAX, u32::from));
        fold(self.special_pose.map_or(u32::MAX, u32::from));
        for flag in [
            self.hero,
            self.frozen,
            self.motion_locked,
            self.attack_volty,
            self.chain_requested,
            self.chain_volty,
            self.combo_accept,
            self.chain_prohibited,
            self.criticaled,
            self.prohibit_attack,
            self.prohibit_chain,
            self.prohibit_guard,
            self.guard_succeeded,
            self.guard_refreshed,
            self.untargetable,
            self.super_armour,
            self.prayer,
            self.formation_member,
            self.formation_active,
            self.sequencer_running,
            self.switched,
        ] {
            fold(u32::from(flag));
        }
        fold(u32::from(self.damage_side));
        fold(self.sudden_death.len() as u32);
        for target in &self.sudden_death {
            fold_actor(Some(target.actor), fold);
            fold(target.rate as u32);
        }
        fold(u32::from(self.prohibit_conversation));
        fold(u32::from(self.fake_death));
        fold(self.last_bustup_base_signal.to_bits());
        fold(self.damage_to_target_time.to_bits());
        fold(u32::from(self.freeze_flags));
        fold(u32::from(self.unfreeze_requested));
        fold(u32::from(self.no_down_freeze));
        fold(u32::from(self.initial_idle_request));
        fold(u32::from(self.direct_motion_requested));
        fold(u32::from(self.use_fb_request));
        fold(self.attack_speed.to_bits());
        fold(self.damage_yaw.to_bits());
        fold(u32::from(self.runtime_set_write.is_some()));
        if let Some((motion, flag)) = self.runtime_set_write {
            fold(u32::from(motion));
            fold(u32::from(flag));
        }
        fold(self.motion_attribute);
        fold(self.collision_attribute);
        for value in self.combo {
            fold(u32::from(value));
        }
        fold_actor(self.attack_target, fold);
        for value in [self.damage_chain, self.guard_chain, self.juggle_count] {
            fold(value);
        }
        // Folded only while it runs, so sessions without KH2 hits keep their
        // digests.
        if self.kh2_revenge > 0.0 {
            fold(0x4b32_5256);
            fold(self.kh2_revenge.to_bits());
        }
        for value in [
            self.guard_counter_source,
            self.guard_counter_window,
            self.revenge_window,
            self.post_get_up_window,
            self.damage_chain_time,
            self.guard_chain_time,
            self.juggle_time,
            self.detour_time,
            self.rotation_time,
            self.down_time,
            self.dying_time,
            self.charge_elapsed,
            self.charge_needed,
            self.miracle_cooldown,
            self.volty_cooldown,
        ] {
            fold(value.to_bits());
        }
        fold(self.rehit_locks.len() as u32);
        for entry in &self.rehit_locks {
            fold_actor(Some(entry.attacker), fold);
            fold(entry.remaining.to_bits());
        }
        fold(u32::from(self.item.is_some()));
        if let Some(item) = self.item {
            fold(item.number);
            fold(u32::from(item.target_type));
            fold(u32::from(item.motion_variant));
            fold_actor(item.target, fold);
            fold(u32::from(item.revive_identity.is_some()));
            if let Some((character, instance)) = item.revive_identity {
                fold(u32::from(character));
                fold(u32::from(instance));
            }
        }
        fold(u32::from(self.tactic.is_some()));
        if let Some(tactic) = self.tactic {
            fold(u32::from(tactic.id));
            fold_actor(tactic.recipient, fold);
            fold_actor(tactic.target, fold);
            fold(tactic.remaining.to_bits());
        }
        fold(u32::from(self.grab.is_some()));
        if let Some(grab) = self.grab {
            fold_actor(Some(grab.victim), fold);
            fold(grab.remaining.to_bits());
        }
    }
}

/// Motion-controller facts used by the motion blend. Combo compensation is a
/// separate APC lookup; this function supplies the ordinary motion blends.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MotionBlendFacts {
    pub current_motion: u32,
    pub unfreeze_requested: bool,
    pub bend_end_compensation: f32,
    pub use_fb_request: bool,
    pub initial_idle_request: bool,
}

pub fn motion_compensation(previous: u8, next: u8, facts: MotionBlendFacts) -> f32 {
    if next == 16 {
        return 4.0;
    }
    if facts.unfreeze_requested {
        return 8.0;
    }
    if next == 15 {
        return if previous == 15 { 4.0 } else { 0.0 };
    }
    if previous == 15 {
        return facts.bend_end_compensation;
    }
    if next == 1 {
        if previous == 17 {
            return 15.0;
        }
        if previous == 2 || facts.current_motion % 50 == 8 {
            return 5.0;
        }
    }
    if next == 3 && previous == 2 {
        return 4.0;
    }
    match next {
        2 => return 5.0,
        6 => return 3.0,
        4 => return 4.0,
        13 => return 6.0,
        7 => return 5.0,
        18 => return 5.0,
        8 | 12 | 9 | 10 => return 4.0,
        _ => {}
    }
    if previous == 9 && next != 11 {
        return 6.0;
    }
    if next == 11 {
        return if matches!(previous, 9 | 10) { 2.0 } else { 6.0 };
    }
    if previous == 5 {
        return 10.0;
    }
    if facts.use_fb_request || facts.initial_idle_request && facts.current_motion != 0 {
        return 8.0;
    }
    0.0
}

pub fn attack_motion(id: u8) -> u8 {
    25u8.wrapping_add(id % 10)
        .wrapping_add(50u8.wrapping_mul(id / 10))
}

/// Replaces the two Jack APC owners' five combo bytes at attachment. Each
/// prepared u16 is a base for four individual config flags. The nibble value
/// 15 and a zero base both produce the FF end-of-chain sentinel.
pub fn reflect_hero_combo(
    owner: u16,
    style: u8,
    original: [u8; 5],
    presets: &[[u16; 5]; 4],
    flags: &EventFlags,
) -> io::Result<[u8; 5]> {
    if !matches!(owner, 1 | 0x108) {
        return Ok(original);
    }
    let row = style
        .checked_sub(1)
        .and_then(|index| presets.get(usize::from(index)))
        .ok_or_else(|| invalid("hero APC style lies outside the four source preset rows"))?;
    Ok(row.map(|base| {
        if base == 0 {
            return u8::MAX;
        }
        let mut value = 0u8;
        for bit in 0..4 {
            value |= u8::from(flags.get(u32::from(base) + bit)) << bit;
        }
        if value == 15 { u8::MAX } else { value }
    }))
}
pub fn volty_cost(cost: u8, reduction: i16) -> f32 {
    (f32::from_bits(0x3f7d_70a4)
        + f32::from(cost) * (100 - i32::from(reduction.min(100))) as f32 / 100.0)
        .trunc()
}
fn facing_ready(facts: ActionFrameFacts, target: Option<ActorId>) -> bool {
    target.is_none()
        || facts.target_holding
        || facts.direction_difference.abs() < f32::from_bits(0x3db2_b8c2)
}
fn tick_positive(timer: &mut f32, delta: f32) {
    if *timer > 0.0 {
        // `sub.s`, then 0 when below 0.
        *timer = crate::camera_runtime::r5900::sub(*timer, delta).max(0.0);
    }
}
/// `if 0 < t { t = t - sync }` as an EE `sub.s`, no lower clamp.
fn tick_unclamped(timer: &mut f32, delta: f32) {
    if *timer > 0.0 {
        *timer = crate::camera_runtime::r5900::sub(*timer, delta);
    }
}
fn tick_chain(timer: &mut f32, count: &mut u32, delta: f32) {
    if *timer != f32::MAX && *timer > 0.0 {
        *timer -= delta;
        if *timer <= 0.0 {
            *count = 0;
        }
    }
}
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn refused(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::WouldBlock, message)
}

#[path = "kh2_combo_action.rs"]
mod kh2_combo_action;

#[cfg(test)]
#[path = "../../tests/unit/combat/action.rs"]
mod tests;
