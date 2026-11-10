//! Owned USA battle-character parameter state (0x38A8E0, 0x3AEFD0).
//! Field actors retain geometry and animation ownership; these snapshots retain
//! battle decisions and native parameter writes across checkpoints.
use super::{
    action::{
        ActionAnimationEvent, ActionEffect, ActionFrameFacts, ActionParameters, ActionSource,
        ActionState,
    },
    collision::{CollisionState, RuntimeAttack},
    damage::{DamageOwner, DamageStats},
    effects::EffectRevisions,
    finish::{FinishCharacter, FinishInvestigator},
    setup::BattleOrder,
};
use crate::{actors::ActorId, rng::EngineRandom};
use std::{collections::BTreeSet, io};

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct VoltyGauge {
    pub value: u8,
    pub carry: f32,
}

impl VoltyGauge {
    pub fn set(&mut self, value: i32) {
        self.value = value.clamp(0, 100) as u8;
        self.carry = 0.0;
    }
    /// Positive additions retain fractional carry even at the gauge cap.
    /// Non-positive additions leave that carry untouched (USA 0x3ADED0).
    pub fn add(&mut self, value: f32) -> io::Result<()> {
        if !value.is_finite() || !self.carry.is_finite() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "non-finite Volty addition",
            ));
        }
        let positive = value > 0.0;
        let value = if positive {
            crate::camera_runtime::r5900::add(value, self.carry)
        } else {
            value
        };
        // CVT.W.S saturates before ADDU32 at 3ADEF4..3ADF00. A large
        // positive gain can therefore wrap the signed sum before the gauge
        // clamp. The same sequence is used for nonpositive input at 3ADF54.
        let whole = volty_integer(value)?;
        self.value = i32::from(self.value).wrapping_add(whole).clamp(0, 100) as u8;
        if positive {
            self.carry = crate::camera_runtime::r5900::sub(value, volty_float(whole));
        }
        Ok(())
    }
    pub fn percent(self) -> f32 {
        if self.value >= 100 {
            1.0
        } else {
            f32::from(self.value) / 100.0
        }
    }
}

/// EE CVT.W.S in the qualified Volty arithmetic chain (39D384/39D43C,
/// 3ADEF4/3ADF54). Finite overflow saturates to the signed endpoint. Host
/// nonfinite values still indicate an unsupported upstream arithmetic path.
pub(super) fn volty_integer(value: f32) -> io::Result<i32> {
    if !value.is_finite() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "non-finite Volty integer conversion",
        ));
    }
    Ok(value as i32)
}

/// EE CVT.S.W at 39D38C/39D444/3ADF40 discards low significand bits.
/// In particular INT_MAX becomes 0x4EFFFFFF, not the host cast's 2^31.
pub(super) fn volty_float(word: i32) -> f32 {
    let converted = word as f32;
    if f64::from(converted).abs() > f64::from(word).abs() {
        f32::from_bits(converted.to_bits() - 1)
    } else {
        converted
    }
}

/// Resolved person/enemy/shot parameters. The loader, not combat, chooses the
/// native record and equipment. Enemy and person levels must remain explicit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CharacterParameters {
    pub hp: u32,
    pub hp_max: u32,
    pub damage: DamageStats,
    pub volty: u8,
    pub ailment: u8,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BattleInvestigator {
    pub finish: FinishInvestigator,
    pub current_chain: u8,
    pub tactics_breached: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LastHit {
    pub other: ActorId,
    pub owner: Option<ActorId>,
    pub time: f32,
    pub extra: i32,
    pub damage: u32,
    /// Native: 1 guard, 2 guard break, 3 plain, 4 reaction, 5 KO.
    pub kind: u8,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct HpDamageResult {
    pub displayed: u32,
    pub removed: u32,
    pub died: bool,
    pub endured: bool,
    pub low_hp: bool,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BattleCharacter {
    pub actor: ActorId,
    pub order: BattleOrder,
    pub owner: Option<ActorId>,
    pub target: Option<ActorId>,
    pub team: u8,
    pub leader: bool,
    pub party_slot: Option<u8>,
    pub attach_status: u8,
    pub controlled_hero: bool,
    pub effect: bool,
    pub delete_requested: bool,
    pub hp: u32,
    pub hp_max: u32,
    /// Only ParamStandard owns HP mutations. Base/Shot expose constant1
    /// HP/max/live virtuals and their SetHp/SetDamage/SetCure are stubs.
    pub hp_writable: bool,
    pub damage_stats: DamageStats,
    /// Shot Param+1C captures its creator's canonical StatusParameter.
    /// None identifies this actor's own Standard status (or Base dummy).
    pub status_reference: Option<ActorId>,
    pub volty: VoltyGauge,
    /// Active Param401/402 virtuals expose a gauge; base Param400 returns zero.
    pub volty_enabled: bool,
    /// Own StatusParameter+8C gauge, retained even while +90 borrows a leader.
    pub owned_volty: VoltyGauge,
    /// Canonical StatusParameter key. None means this character's own +8C.
    pub volty_reference: Option<ActorId>,
    pub ailment: u8,
    pub ailment_elapsed: f32,
    pub revisions: EffectRevisions,
    /// Exact SE keys. A type query searches the low twelve bits, as the native
    /// IsEffectiveSpecialEffect overload without a category does.
    pub active_effects: BTreeSet<u32>,
    pub action: ActionState,
    pub current_attack: Option<RuntimeAttack>,
    pub collision: CollisionState,
    pub position: [f32; 3],
    pub yaw: f32,
    pub airborne: bool,
    pub held_by: Option<ActorId>,
    pub escaped: bool,
    pub investigator: Option<BattleInvestigator>,
    /// Native +B4 is a separate one-byte allocation from finish +B0.
    pub tactics_breach: Option<bool>,
    pub additional_hitmark: u8,
    pub summon_invincible: bool,
    /// Native battle-character+AE bit4, set by Arrow formation.
    pub rushing: bool,
    /// Native +AE bit3 suppresses contact with members of the same non-F team.
    pub teammate_collision_disabled: bool,
    pub attack_hit_times: u32,
    pub attack_guard_times: u32,
    pub damage_times_for_script: u32,
    pub guard_times_for_script: u32,
    pub damage_count_mode: u8,
    pub last_attack_damage: u32,
    pub clock: f32,
    pub attack_started_at: f32,
    pub attack_serial: u32,
    pub damage_serial: u32,
    pub last_attack: Option<LastHit>,
    pub last_damage: Option<LastHit>,
    pub last_intersected_point: [f32; 3],
}

impl BattleCharacter {
    pub fn new(
        actor: ActorId,
        order: BattleOrder,
        parameters: CharacterParameters,
        action: ActionState,
    ) -> io::Result<Self> {
        if usize::from(actor.index) >= crate::actors::ACTOR_SLOTS || parameters.ailment > 10 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid battle character slot or ailment",
            ));
        }
        let team = order.flags.team();
        Ok(Self {
            actor,
            order,
            owner: None,
            target: None,
            team,
            leader: team == 0xf || order.flags.is_leader(),
            party_slot: None,
            attach_status: 2,
            controlled_hero: action.hero,
            effect: order.character >= 2000,
            delete_requested: false,
            hp: parameters.hp.min(parameters.hp_max),
            hp_max: parameters.hp_max,
            hp_writable: true,
            damage_stats: parameters.damage,
            status_reference: None,
            volty: VoltyGauge {
                value: parameters.volty.min(100),
                carry: 0.0,
            },
            volty_enabled: true,
            owned_volty: VoltyGauge {
                value: parameters.volty.min(100),
                carry: 0.0,
            },
            volty_reference: None,
            ailment: parameters.ailment,
            ailment_elapsed: 0.0,
            revisions: EffectRevisions::default(),
            active_effects: BTreeSet::new(),
            action,
            current_attack: None,
            collision: CollisionState::default(),
            position: [0.0; 3],
            yaw: 0.0,
            airborne: false,
            held_by: None,
            escaped: false,
            investigator: None,
            tactics_breach: None,
            additional_hitmark: 0,
            summon_invincible: false,
            rushing: false,
            teammate_collision_disabled: false,
            attack_hit_times: 0,
            attack_guard_times: 0,
            damage_times_for_script: 0,
            guard_times_for_script: 0,
            damage_count_mode: 0,
            last_attack_damage: 0,
            clock: 0.0,
            attack_started_at: -1.0,
            attack_serial: 0,
            damage_serial: 0,
            last_attack: None,
            last_damage: None,
            last_intersected_point: [0.0; 3],
        })
    }
    pub fn live(&self) -> bool {
        !self.hp_writable || self.hp != 0
    }
    pub fn has_effect(&self, kind: u16) -> bool {
        self.active_effects
            .iter()
            .any(|key| key & 0xfff == u32::from(kind))
    }
    pub fn targetable(&self) -> bool {
        self.hp_writable && !self.action.untargetable && !self.has_effect(0x5d)
    }
    pub fn damage_owner(&self) -> DamageOwner {
        DamageOwner {
            never_miss: self.order.flags.never_miss(),
            volty_damage_bonus: self.revisions.volty_damage_bonus,
            critical_bonus: self.revisions.critical_bonus,
        }
    }
    pub fn investigator_mut(&mut self) -> &mut BattleInvestigator {
        self.investigator
            .get_or_insert_with(BattleInvestigator::default)
    }
    pub fn hp_percent(&self) -> f32 {
        if !self.hp_writable {
            1.0
        } else if self.hp_max == 0 {
            0.0
        } else {
            self.hp as f32 / self.hp_max as f32
        }
    }

    /// SetHp refuses dead characters and a literal zero (USA 0x3ADB00).
    pub fn set_hp(&mut self, hp: i32) {
        if self.hp_writable && self.live() && hp != 0 {
            self.hp = hp.max(0) as u32;
            self.hp = self.hp.min(self.hp_max);
        }
    }

    /// Caller publishes the damage-number/voice/effect events from this result.
    /// Survival checks consume their native RNG draw only after lethal damage.
    pub fn set_damage(
        &mut self,
        amount: u32,
        forced: bool,
        random: &mut EngineRandom,
    ) -> HpDamageResult {
        if !self.hp_writable {
            return HpDamageResult::default();
        }
        let amount = if forced { amount } else { amount.min(9999) };
        let mut result = HpDamageResult {
            displayed: amount,
            ..HpDamageResult::default()
        };
        if !self.live() {
            return result;
        }
        let old = self.hp;
        let actual = if self.order.flags.invulnerable() {
            0
        } else {
            amount
        };
        if actual != 0
            && let Some(investigator) = self.investigator.as_mut()
        {
            investigator.finish.flags |= 1;
        }
        // USA SetDamage 3AF0B8..3AF16C: `negu` then signed `addu` (wrapping),
        // above the maximum stores the maximum, below zero stores zero. Only a
        // forced amount can exceed 9999, so a huge one wraps back upward.
        let next = (self.hp as i32).wrapping_sub(actual as i32);
        self.hp = if (self.hp_max as i32) < next {
            self.hp_max
        } else {
            next.max(0) as u32
        };
        if self.hp == 0 && self.has_effect(0x60) {
            self.hp = if forced { old } else { 1 }.min(self.hp_max);
        }
        if self.hp == 0
            && !forced
            && random.draw_modulo(100) < self.revisions.stand_hp_one as i32 as u32
        {
            self.hp = 1.min(self.hp_max);
            result.endured = true;
        }
        if self.hp == 0 {
            self.ailment = 10;
            self.ailment_elapsed = 0.0;
            result.died = true;
        }
        result.removed = old.saturating_sub(self.hp);
        result.low_hp = !forced && self.hp != 0 && self.hp_percent() <= f32::from_bits(0x3e19_999a);
        result
    }

    /// A normal heal cannot revive. Both modes cap the requested amount at9999.
    pub fn set_cure(&mut self, amount: u32, forced: bool) -> u32 {
        if !self.hp_writable {
            return 0;
        }
        let amount = amount.min(9999);
        if !forced && !self.live() {
            return 0;
        }
        if self.hp == 0 && amount > 0 {
            self.ailment = 0;
            self.ailment_elapsed = 0.0;
        }
        let old = self.hp;
        self.hp = self.hp.saturating_add(amount).min(self.hp_max);
        self.hp - old
    }
    pub fn finish_character(&self) -> FinishCharacter {
        FinishCharacter {
            team: self.team,
            leader: self.leader,
            effect: self.effect,
            hero: self.controlled_hero,
            dying_process_finished: self.action.is_dying_process_finished(),
            escaped: self.escaped,
            hp: self.hp,
            hp_max: self.hp_max,
        }
    }

    pub fn action_parameters(&self) -> ActionParameters {
        ActionParameters {
            ailment: self.ailment,
            luck: self.damage_stats.luck,
            volty: self.volty.value,
            save_volty: self.revisions.save_volty,
            short_time_magic: self.revisions.short_time_magic,
            short_time_miracle: self.revisions.short_time_miracle,
            live: self.live(),
            attack_hits: self.attack_hit_times,
            attack_guards: self.attack_guard_times,
        }
    }
    pub fn apply_action_effects(&mut self, effects: &[ActionEffect]) -> io::Result<()> {
        for effect in effects {
            match *effect {
                ActionEffect::AddVolty(value) if self.volty_enabled => {
                    self.volty.add(value)?;
                    if self.volty_reference.is_none_or(|owner| owner == self.actor) {
                        self.owned_volty = self.volty;
                    }
                }
                ActionEffect::AttackStarted { index, special } => {
                    self.last_attack = None;
                    self.attack_started_at = self.clock;
                    self.attack_serial = self.attack_serial.saturating_add(1);
                    if let Some(i) = self.investigator.as_mut() {
                        // ChangeStatus USA 0x396F70..0x396FAC: a special
                        // (+0x29D != 0) sets byte0 0x10; only a normal
                        // attack sets word+8 bit `+0x284`.
                        if special {
                            i.finish.flags |= 0x10;
                        } else {
                            i.finish.used_attacks |= 1u32.wrapping_shl(u32::from(index));
                        }
                    }
                }
                ActionEffect::AttackFinished { special } => {
                    if let Some(i) = self.investigator.as_mut() {
                        if i.finish.best_chain < i.current_chain {
                            i.finish.best_chain = i.current_chain;
                        }
                        i.current_chain = 0;
                        if self.attack_hit_times == 0 && self.attack_guard_times == 0 {
                            i.finish.flags |= if special { 4 } else { 2 };
                        }
                    }
                    self.attack_hit_times = 0;
                    self.attack_guard_times = 0;
                }
                ActionEffect::DeleteRequest => self.delete_requested = true,
                ActionEffect::GrabStarted {
                    clear_own_ailment: true,
                    ..
                } => {
                    self.ailment = 0;
                    self.ailment_elapsed = 0.0;
                }
                ActionEffect::Revive { fraction } => {
                    self.set_cure((fraction * self.hp_max as f32) as u32, true);
                }
                _ => {}
            }
        }
        Ok(())
    }
    pub fn advance_action(
        &mut self,
        facts: ActionFrameFacts,
        source: &impl ActionSource,
        random: &mut EngineRandom,
    ) -> io::Result<Vec<ActionEffect>> {
        let parameters = self.action_parameters();
        let effects = self.action.advance(facts, parameters, source, random)?;
        self.apply_action_effects(&effects)?;
        Ok(effects)
    }
    pub fn animation_event(
        &mut self,
        event: ActionAnimationEvent,
        source: &impl ActionSource,
    ) -> io::Result<Vec<ActionEffect>> {
        let parameters = self.action_parameters();
        let effects = self
            .action
            .apply_animation_event(event, parameters, source)?;
        self.apply_action_effects(&effects)?;
        Ok(effects)
    }

    pub fn character_deleted(&mut self, deleted: ActorId, inherited_owner: Option<ActorId>) {
        if self.owner == Some(deleted) {
            self.owner = inherited_owner.filter(|owner| *owner != self.actor);
        }
        if self.target == Some(deleted) {
            self.target = None;
        }
        if self.held_by == Some(deleted) {
            self.held_by = None;
        }
        self.action.character_deleted(deleted);
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.actor.index));
        fold(self.actor.generation);
        fold(self.order.character);
        fold(self.order.instance);
        fold(u32::from(self.order.stand));
        fold(self.order.placement_a as u32);
        fold(u32::from(self.order.placement_b));
        fold(u32::from(self.order.placement_c));
        fold(self.order.flags.0);
        for actor in [self.owner, self.target, self.held_by, self.status_reference] {
            fold_actor(actor, fold);
        }
        for value in [
            self.team,
            self.attach_status,
            self.damage_stats.level,
            self.damage_stats.dexterous,
            self.damage_stats.equipment_element,
            self.damage_stats.defence_element,
            self.volty.value,
            self.ailment,
            self.damage_count_mode,
        ] {
            fold(u32::from(value));
        }
        for flag in [
            self.leader,
            self.controlled_hero,
            self.effect,
            self.delete_requested,
            self.airborne,
            self.escaped,
            self.volty_enabled,
            self.hp_writable,
        ] {
            fold(u32::from(flag));
        }
        fold(self.party_slot.map_or(u32::MAX, u32::from));
        for value in [
            self.hp,
            self.hp_max,
            u32::from(self.damage_stats.luck),
            u32::from(self.damage_stats.avoidance),
            u32::from(self.damage_stats.attack),
            u32::from(self.damage_stats.defence),
            self.attack_hit_times,
            self.attack_guard_times,
            self.damage_times_for_script,
            self.guard_times_for_script,
            self.last_attack_damage,
        ] {
            fold(value);
        }
        for value in [self.volty.carry, self.ailment_elapsed, self.yaw] {
            fold(value.to_bits());
        }
        for value in self.position.into_iter().chain(self.last_intersected_point) {
            fold(value.to_bits());
        }
        self.revisions.fold_digest(fold);
        fold(self.active_effects.len() as u32);
        for key in &self.active_effects {
            fold(*key);
        }
        fold(u32::from(self.investigator.is_some()));
        if let Some(i) = self.investigator {
            fold(u32::from(i.finish.flags));
            fold(u32::from(i.finish.guard_breaks));
            fold(u32::from(i.finish.guard_revenges));
            fold(u32::from(i.finish.best_chain));
            fold(i.finish.used_attacks);
            fold(u32::from(i.current_chain));
            fold(u32::from(i.tactics_breached));
        }
        fold(self.tactics_breach.map_or(2, u32::from));
        fold(u32::from(self.additional_hitmark));
        fold(u32::from(self.summon_invincible));
        fold(u32::from(self.rushing));
        fold(u32::from(self.teammate_collision_disabled));
        for value in [
            self.clock.to_bits(),
            self.attack_started_at.to_bits(),
            self.attack_serial,
            self.damage_serial,
        ] {
            fold(value);
        }
        for hit in [self.last_attack, self.last_damage] {
            fold(u32::from(hit.is_some()));
            if let Some(hit) = hit {
                fold_actor(Some(hit.other), fold);
                fold_actor(hit.owner, fold);
                fold(hit.time.to_bits());
                fold(hit.extra as u32);
                fold(hit.damage);
                fold(u32::from(hit.kind));
            }
        }
        self.action.fold_digest(fold);
        fold(u32::from(self.owned_volty.value));
        fold(self.owned_volty.carry.to_bits());
        fold_actor(self.volty_reference, fold);
        self.collision.fold_digest(fold);
        fold(u32::from(self.current_attack.is_some()));
        if let Some(attack) = &self.current_attack {
            attack.fold_digest(fold);
        }
    }
}

pub(crate) fn fold_actor(actor: Option<ActorId>, fold: &mut impl FnMut(u32)) {
    fold(u32::from(actor.is_some()));
    if let Some(actor) = actor {
        fold(u32::from(actor.index));
        fold(actor.generation);
    }
}

/// AddVolty mutates the referenced StatusParameter immediately. Mirroring the
/// aliases after each write preserves carry when both ends of one hit share
/// the same team gauge. A retired owner retains its gauge in alias snapshots;
/// the World commits that key to its retained status object after the hit.
pub fn add_shared_volty(
    characters: &mut [BattleCharacter],
    index: usize,
    amount: f32,
) -> io::Result<()> {
    let character = characters
        .get(index)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Volty character outside roster"))?;
    if !character.volty_enabled {
        return Ok(());
    }
    let key = character.volty_reference.unwrap_or(character.actor);
    let mut gauge = characters
        .iter()
        .find(|character| character.actor == key)
        .map_or(character.volty, |owner| {
            if owner.volty_enabled
                && owner
                    .volty_reference
                    .is_none_or(|reference| reference == key)
            {
                owner.volty
            } else {
                owner.owned_volty
            }
        });
    gauge.add(amount)?;
    for character in characters {
        if character.actor == key {
            character.owned_volty = gauge;
        }
        if character.volty_enabled && character.volty_reference.unwrap_or(character.actor) == key {
            character.volty = gauge;
        }
    }
    Ok(())
}

/// Native owner walk: the first creator whose order id is below2000.
/// Stale links stop the walk; cycles are refused rather than looping forever.
pub fn damage_owner_index(
    characters: &[BattleCharacter],
    attacker: ActorId,
) -> io::Result<Option<usize>> {
    let mut actor = Some(attacker);
    let mut seen = BTreeSet::new();
    while let Some(id) = actor {
        if !seen.insert(id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "cyclic battle creator chain",
            ));
        }
        let Some(index) = characters
            .iter()
            .position(|character| character.actor == id)
        else {
            return Ok(None);
        };
        if characters[index].order.character < 2000 {
            return Ok(Some(index));
        }
        actor = characters[index].owner;
    }
    Ok(None)
}

#[cfg(test)]
#[path = "../../tests/unit/combat/character.rs"]
mod tests;
