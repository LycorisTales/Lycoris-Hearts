//! Source attack-volume filtering and hit damage resolution.
//! Collision overlap is supplied by the field geometry owner. No radius or
//! timing is guessed from an APC reach value (reach belongs to approaching).
use super::{
    action::{self, ActionCatalog, ActionEffect, ActionSource},
    character::{BattleCharacter, LastHit, damage_owner_index, fold_actor},
    damage::{DamageAttack, DamageInput, DamageMode, calculate_damage},
};
use crate::{actors::ActorId, rng::EngineRandom};
use lycoris_core::r5900 as fp;
use lycoris_formats::apc::{ApcAddEffect, ApcParameter, ApcSet};
use std::io;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RuntimeAttack {
    pub damage: DamageAttack,
    /// APC_ONE+0x0E. Collision attributes derive from this parameter byte,
    /// separately from the set class.
    pub collision_attribute: u8,
    pub target_filter: u8,
    pub stop_range: f32,
    pub reach: f32,
    pub launch_angle: f32,
    pub attack_angle: f32,
    pub knockback: f32,
    pub rehit_lock: f32,
    pub hit_stop: f32,
    /// A KH2 blow: a guard it breaks still throws the victim.
    #[serde(default)]
    pub blow: bool,
    pub hit_sound: u16,
    pub hit_effect_character: u16,
    pub hit_effect_number: u8,
    /// APC_SET_HEAD+0x0A. The preceding +0x08 u16 belongs to the
    /// effect-character field.
    pub script: u16,
    /// The set's runtime flag; an attack with -3 writes 1, ordinary Attach
    /// initializes 0. Nonzero suppresses the damage-dealt Volty gain; mode 3
    /// counts exactly 1.
    pub runtime_set_flag: u8,
    pub add_effects: Vec<ApcAddEffect>,
}
impl RuntimeAttack {
    /// The attack managers' built-in dummy, used for absent groups, sets, or
    /// parameter index -1.
    pub fn native_dummy() -> Self {
        let radians = f32::from_bits(0x3c8e_fa35);
        Self {
            damage: DamageAttack {
                power: 1.0,
                damage_type: 1,
                flags: 0,
                element: 0,
                attack_class: 0,
                sure_hit: false,
            },
            collision_attribute: 0,
            target_filter: 3,
            stop_range: 0.0,
            reach: 350.0,
            launch_angle: -45.0 * radians,
            attack_angle: 120.0 * radians,
            knockback: 20.0,
            rehit_lock: f32::MAX,
            hit_stop: 0.0,
            blow: false,
            hit_sound: 54,
            hit_effect_character: 4001,
            hit_effect_number: 1,
            script: 0,
            runtime_set_flag: 0,
            add_effects: Vec::new(),
        }
    }
    pub fn from_apc(set: &ApcSet, parameter: &ApcParameter) -> io::Result<Self> {
        Self::from_apc_category(set, parameter, 0)
    }
    pub fn from_apc_category(
        set: &ApcSet,
        parameter: &ApcParameter,
        category: u8,
    ) -> io::Result<Self> {
        if !parameter.value_10.is_finite() || !parameter.power.is_finite() {
            return Err(invalid("non-finite attack source float"));
        }
        let radians = f32::from_bits(0x3c8e_fa35);
        let add_effects = parameter
            .active_effects()
            .map(|effect| ApcAddEffect {
                id: if effect.id >> 12 == 0 {
                    effect.id | (u32::from(category) << 12)
                } else {
                    effect.id
                },
                value: effect.value,
            })
            .collect();
        Ok(Self {
            damage: DamageAttack::from_apc(set, parameter),
            collision_attribute: parameter.value_0e,
            target_filter: set.target_filter,
            stop_range: if set.value_04 == u16::MAX {
                f32::from_bits(0x4e6e_6b28)
            } else {
                f32::from(set.value_04)
            },
            reach: if parameter.reach == u16::MAX {
                f32::from_bits(0x4e6e_6b28)
            } else {
                f32::from(parameter.reach).max(f32::from_bits(0x3dcc_cccd))
            },
            launch_angle: -f32::from(parameter.direction_degrees) * radians,
            attack_angle: f32::from(parameter.angle_degrees) * radians,
            knockback: parameter.value_10.min(10.0) * 20.0,
            rehit_lock: if parameter.rehit_lock_frames == u16::MAX {
                f32::MAX
            } else {
                f32::from(parameter.rehit_lock_frames)
            },
            hit_stop: f32::from(parameter.value_1a),
            blow: false,
            hit_sound: parameter.value_18,
            hit_effect_character: parameter.hit_effect_character,
            hit_effect_number: parameter.hit_effect_number,
            // Attaching copies these fields independently. A zero
            // script clears the runtime effect character, never the converse:
            // Jack's Break set has effect character0 and event script15.
            script: u16::from(set.value_0a),
            runtime_set_flag: 0,
            add_effects,
        })
    }
    /// A missing parameter resolves to the manager's dummy AP, whose owning
    /// set is the manager's dummy set. A hole cannot inherit an authored set's
    /// class.
    pub fn from_set_dummy(_set: &ApcSet) -> Self {
        Self::native_dummy()
    }
    pub fn properties(&self) -> action::AttackProperties {
        action::AttackProperties {
            class: self.damage.attack_class,
            target_filter: self.target_filter,
            script: self.script,
        }
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for value in [
            self.damage.power,
            self.stop_range,
            self.reach,
            self.launch_angle,
            self.attack_angle,
            self.knockback,
            self.rehit_lock,
            self.hit_stop,
        ] {
            fold(value.to_bits());
        }
        for value in [
            self.damage.damage_type,
            self.damage.flags,
            self.damage.element,
            self.damage.attack_class,
            self.collision_attribute,
            self.target_filter,
            self.hit_effect_number,
            self.runtime_set_flag,
        ] {
            fold(u32::from(value));
        }
        fold(u32::from(self.hit_sound));
        fold(u32::from(self.hit_effect_character));
        fold(u32::from(self.script));
        fold(self.add_effects.len() as u32);
        for effect in &self.add_effects {
            fold(effect.id);
            fold(effect.value);
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CollisionKind {
    #[default]
    Character,
    Shot,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CollisionState {
    pub kind: CollisionKind,
    /// Set when another character provides the attack parameter (mode 2).
    pub parameter_owner: Option<ActorId>,
    pub attribute: u32,
    /// Source collision class+4 bit1; this is not inferred from a fall timer.
    pub on_ground: bool,
    pub hurt_enabled: bool,
    pub attack_range: f32,
    pub attack_angle: f32,
    pub node_four: Option<[f32; 3]>,
    pub node_eight: Option<[f32; 3]>,
}
impl CollisionState {
    pub fn fold_digest(self, fold: &mut impl FnMut(u32)) {
        fold(match self.kind {
            CollisionKind::Character => 0,
            CollisionKind::Shot => 1,
        });
        fold_actor(self.parameter_owner, fold);
        fold(self.attribute);
        fold(u32::from(self.on_ground));
        fold(u32::from(self.hurt_enabled));
        fold(self.attack_range.to_bits());
        fold(self.attack_angle.to_bits());
        for point in [self.node_four, self.node_eight] {
            fold(u32::from(point.is_some()));
            if let Some(point) = point {
                for coordinate in point {
                    fold(coordinate.to_bits());
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CollisionSource {
    pub actor: ActorId,
    pub state: CollisionState,
    pub position: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HitCandidate {
    pub victim: ActorId,
    pub point: [f32; 3],
}

/// Source hurt/attack attributes are interpreted by the actual field collision
/// implementation. Standard attacks use Y; shots use the no-Y variant.
pub trait HitGeometry {
    fn overlaps(
        &mut self,
        source: ActorId,
        victim: ActorId,
        use_y: bool,
        attack_mask: u32,
        hurt_mask: u32,
    ) -> bool;
    fn shortest_point(&mut self, victim: ActorId, centre: [f32; 3], hurt_mask: u32) -> [f32; 3];
}

pub fn collect_candidates(
    characters: &[BattleCharacter],
    source: CollisionSource,
    geometry: &mut impl HitGeometry,
) -> io::Result<Vec<HitCandidate>> {
    if source.state.attribute & 0xffc0_0000 == 0 {
        return Ok(Vec::new());
    }
    let source_index = actor_index(characters, source.actor)?;
    let parameter_owner = source.state.parameter_owner.and_then(|actor| {
        characters
            .iter()
            .position(|character| character.actor == actor)
    });
    let parameter = parameter_owner.and_then(|index| characters[index].current_attack.as_ref());
    let mut filter = parameter.map(|attack| attack.target_filter);
    if let (Some(owner), Some(value)) = (parameter_owner, filter)
        && !matches!(value, 0 | 1)
        && (characters[owner].ailment == 2 || characters[source_index].has_effect(0x19))
    {
        filter = Some(2);
    }
    let source_root =
        if filter == Some(2) || filter == Some(1) && source.state.kind == CollisionKind::Shot {
            damage_owner_index(characters, source.actor)?
        } else {
            None
        };
    let self_target = if source.state.kind == CollisionKind::Shot {
        source_root.map(|index| characters[index].actor)
    } else {
        Some(source.actor)
    };
    let centre = if source.state.kind == CollisionKind::Shot {
        source.position
    } else if source.state.attribute & 0x0040_0000 != 0 {
        source.state.node_four.unwrap_or(source.position)
    } else {
        source.state.node_eight.unwrap_or(source.position)
    };
    let mut indices: Vec<_> = (0..characters.len()).collect();
    indices.sort_by_key(|index| characters[*index].actor.index);
    let mut candidates = Vec::new();
    for index in indices {
        let victim = &characters[index];
        // A holder sieves out the actor it is sucking (its grab connection).
        // The grabbing actor is excluded while its connection is active.
        if victim.attach_status < 4 || victim.action.grab.is_some() {
            continue;
        }
        let permitted = match filter {
            Some(0) => {
                parameter_owner.is_some_and(|owner| characters[owner].target == Some(victim.actor))
            }
            Some(1) => self_target == Some(victim.actor),
            Some(2) => {
                victim.actor != source.actor
                    && damage_owner_index(characters, victim.actor)? != source_root
            }
            Some(3) => {
                if characters[source_index].team == 0xf {
                    victim.actor != source.actor
                } else {
                    victim.team != characters[source_index].team
                }
            }
            Some(4) => {
                if characters[source_index].team == 0xf {
                    victim.actor == source.actor
                } else {
                    victim.team == characters[source_index].team
                }
            }
            _ => true,
        };
        if !permitted {
            continue;
        }
        if parameter.is_some_and(|attack| attack.damage.flags & 0x20 != 0)
            && !victim.collision.on_ground
        {
            continue;
        }
        if geometry.overlaps(
            source.actor,
            victim.actor,
            source.state.kind == CollisionKind::Character,
            0x0c,
            0x20,
        ) {
            candidates.push(HitCandidate {
                victim: victim.actor,
                point: geometry.shortest_point(victim.actor, centre, 0x20),
            });
        }
    }
    Ok(candidates)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Reaction {
    #[default]
    None,
    Bend,
    Damage,
    GuardBreak,
    FireJump,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ReactionMotions {
    pub bend: [bool; 2],
    pub guard_break: bool,
    pub fire_jump: bool,
    pub ex_die: bool,
    pub damage: [bool; 2],
    pub down: [bool; 2],
    pub damage_down_compensation: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HitFacts {
    pub victim_move_available: bool,
    pub victim_collision_available: bool,
    pub victim_fall_section: u8,
    pub victim_fall_kind: u8,
    pub victim_air_hit_side: u8,
    pub can_pause: bool,
    pub reaction_motions: ReactionMotions,
    /// The creator's active think-tactics object, whose target may be null.
    pub owner_tactics_target: Option<Option<ActorId>>,
    /// Mod feature `kh2-combo`: the victim's Defender, Damage Control,
    /// Second Chance and Once More.
    #[serde(default)]
    pub protection: Option<super::kh2_abilities::Protection>,
    /// The victim is in an active Keyblade swing, including aerial swings.
    #[serde(default)]
    pub keyblade_swing: bool,
    /// Mod feature `kh2-combo`: for a hit from a KH2 swing or spell, its
    /// revenge value and the victim's revenge limit. Such a hit skips the
    /// 5 % no-stagger rule and the 7-hit chain cap; it flinches only while
    /// the victim's counter is under the limit (docs/story-integration/12,
    /// section 4.8, D7).
    #[serde(default)]
    pub kh2_revenge: Option<(u8, f32)>,
}
impl Default for HitFacts {
    fn default() -> Self {
        Self {
            victim_move_available: true,
            victim_collision_available: true,
            victim_fall_section: 0,
            victim_fall_kind: 0,
            victim_air_hit_side: 0,
            can_pause: true,
            reaction_motions: ReactionMotions::default(),
            owner_tactics_target: None,
            protection: None,
            keyblade_swing: false,
            kh2_revenge: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HitRequest {
    pub attacker: ActorId,
    pub victim: ActorId,
    pub attack: RuntimeAttack,
    pub point: [f32; 3],
    /// Some selects the Volty damage path and bypasses normal action invincibility.
    pub volty_index: Option<u8>,
    pub equipment_effects: Vec<ApcAddEffect>,
    /// Mod feature `kh2-combo`: the percentage the damage is scaled to
    /// once the formula has run (rounded up).
    pub kh2_percent: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HitEffectRequest {
    pub effect: ApcAddEffect,
    pub attacker: ActorId,
    pub victim: ActorId,
    pub owner: Option<ActorId>,
    pub damage: i32,
    pub aux: i32,
    pub result_flags: u32,
}

/// Apply each on-hit effect immediately, before the hit's HP write. This lets
/// drain, heals, ailments and fire-jump observe the game's same-hit ordering.
/// Implementations stage any external manager mutation alongside the roster.
pub trait HitEffects {
    fn execute(
        &mut self,
        request: HitEffectRequest,
        characters: &mut [BattleCharacter],
        random: &mut EngineRandom,
    ) -> io::Result<u32>;
}
pub struct NoHitEffects;
impl HitEffects for NoHitEffects {
    fn execute(
        &mut self,
        _request: HitEffectRequest,
        _characters: &mut [BattleCharacter],
        _random: &mut EngineRandom,
    ) -> io::Result<u32> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "attack special-effect owner not supplied",
        ))
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum HitEvent {
    DamageNumber {
        victim: ActorId,
        value: i32,
    },
    CriticalFlash,
    CopyAilment {
        owner: ActorId,
        ailment: u8,
        rate: f32,
    },
    ClearAilment {
        victim: ActorId,
    },
    HpDamage {
        victim: ActorId,
        amount: u32,
        removed: u32,
        died: bool,
        endured: bool,
        low_hp: bool,
    },
    DeathCredit {
        owner: ActorId,
        victim: ActorId,
        party_credit: bool,
    },
    Conversation {
        actor: ActorId,
        id: u16,
    },
    Inertia {
        victim: ActorId,
        magnitude: f32,
        launch_angle: f32,
        direction: f32,
    },
    Knockback {
        victim: ActorId,
        magnitude: f32,
        launch_angle: f32,
        direction: f32,
        stop: bool,
        half: bool,
    },
    BendStiffness([f32; 3]),
    Motion {
        actor: ActorId,
        effect: ActionEffect,
    },
    HitMark {
        character: u16,
        number: u8,
        point: [f32; 3],
        direction: f32,
    },
    AdditionalHitMark {
        kind: u8,
        point: [f32; 3],
        direction: f32,
        victim: ActorId,
    },
    HitSound(u16),
    HitFeedback(ActorId),
    HitStop(f32),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum HitDisposition {
    #[default]
    Hit,
    Invincible,
    Immune,
    Miss,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HitOutcome {
    pub disposition: HitDisposition,
    pub damage: u32,
    pub aux: i32,
    pub element: u8,
    pub critical: bool,
    pub critical_bonus_applied: bool,
    pub guarded: bool,
    pub reaction: Reaction,
    pub died: bool,
    pub owner: Option<ActorId>,
    pub hit_kind: u8,
    pub effect_flags: u32,
    pub events: Vec<HitEvent>,
}

/// A hit stages owned character/RNG writes. Special-effect adapters must stage
/// their own manager if they may reject; no source-data error publishes a
/// partial HP/chain update or consumes a caller RNG draw.
pub fn resolve_hit(
    characters: &mut [BattleCharacter],
    request: &HitRequest,
    facts: HitFacts,
    random: &mut EngineRandom,
    effects: &mut impl HitEffects,
) -> io::Result<HitOutcome> {
    let mut staged = characters.to_vec();
    let mut staged_random = random.clone();
    let outcome = resolve_hit_inner(&mut staged, request, facts, &mut staged_random, effects)?;
    characters.clone_from_slice(&staged);
    *random = staged_random;
    Ok(outcome)
}

fn resolve_hit_inner(
    characters: &mut [BattleCharacter],
    request: &HitRequest,
    facts: HitFacts,
    random: &mut EngineRandom,
    effects: &mut impl HitEffects,
) -> io::Result<HitOutcome> {
    let attacker = actor_index(characters, request.attacker)?;
    let victim = actor_index(characters, request.victim)?;
    let owner = damage_owner_index(characters, request.attacker)?;
    let owner_actor = owner.map(|index| characters[index].actor);
    let attack = &request.attack;
    let volty = request.volty_index.is_some();
    let element = if attack.damage.element == 5 {
        characters[attacker].damage_stats.equipment_element
    } else {
        attack.damage.element
    };
    if element >= 5
        || !attack.rehit_lock.is_finite()
        || attack.rehit_lock < 0.0
        || !attack.knockback.is_finite()
        || !attack.launch_angle.is_finite()
        || !attack.hit_stop.is_finite()
        || !facts.reaction_motions.damage_down_compensation.is_finite()
        || characters.iter().any(|character| {
            !character.yaw.is_finite() || character.position.iter().any(|value| !value.is_finite())
        })
        || request.point.iter().any(|value| !value.is_finite())
    {
        return Err(invalid("invalid hit source facts"));
    }
    let mut outcome = HitOutcome {
        disposition: HitDisposition::Hit,
        damage: 0,
        aux: -1,
        element,
        critical: false,
        critical_bonus_applied: false,
        guarded: false,
        reaction: Reaction::None,
        died: false,
        owner: owner_actor,
        hit_kind: 3,
        effect_flags: 0,
        events: Vec::new(),
    };
    if !volty
        && characters[victim]
            .action
            .is_invincible(Some(request.attacker), attack.damage.flags & 0x40 != 0)
    {
        outcome.disposition = HitDisposition::Invincible;
        return Ok(outcome);
    }
    characters[victim].last_intersected_point = request.point;
    let immune = characters[victim].revisions.futile_attack >= 0
        && characters[victim].revisions.futile_attack != i16::from(attack.damage.attack_class);
    let direction = hit_direction(&characters[victim], &characters[attacker], volty);
    let no_hit_back = roll_below(random, characters[victim].revisions.disable_hit_back);
    let pierce = owner.is_some_and(|index| characters[index].has_effect(0x80));
    let old_status = characters[victim].action.public_status();
    let airborne = (2..=6).contains(&facts.victim_fall_section);
    let mut air_hit = false;
    let mut reaction = if immune || attack.damage.flags & 8 != 0 {
        Reaction::None
    } else if characters[victim].action.super_armour || no_hit_back {
        Reaction::Bend
    } else if attack.damage.flags & 1 != 0 {
        Reaction::Damage
    } else {
        Reaction::Bend
    };
    let mut guarded = false;
    if !volty
        && attack.damage.flags & 0x10 == 0
        && (old_status == 5 || characters[victim].has_effect(0x61))
    {
        let arc = shortest_angle(characters[victim].yaw - direction).abs();
        if arc >= f32::from_bits(0x3f86_0a92) || characters[victim].has_effect(0x4c) {
            let broken = attack.damage.flags & 2 != 0
                && !roll_below(random, characters[victim].revisions.disable_guard_break);
            if broken {
                // A blow keeps its thrown reaction past the broken guard.
                if !attack.blow || reaction != Reaction::Damage {
                    reaction = Reaction::GuardBreak;
                }
                outcome.hit_kind = 2;
            } else {
                guarded = true;
                reaction = Reaction::None;
                outcome.hit_kind = 1;
                if let Some(owner) = owner {
                    characters[owner].action.annul_chain();
                }
                if characters[victim].action.guard_latch != 0 {
                    characters[victim].action.guard_succeeded = true;
                }
            }
        }
    }
    outcome.guarded = guarded;
    let mut damage = 0i32;
    let mut aux = -1i32;
    let mut miss = false;
    if immune {
        outcome.disposition = HitDisposition::Immune;
    } else {
        let mut target = characters[victim].damage_stats;
        if let Some(protection) = facts.protection {
            let gain = protection.abilities.defender(
                &protection.support,
                characters[victim].hp,
                characters[victim].hp_max,
            );
            target.defence = target.defence.saturating_add(gain);
        }
        let result = calculate_damage(
            &DamageInput {
                attacker: characters[attacker].damage_stats,
                target,
                owner: owner.map(|index| characters[index].damage_owner()),
                attack: attack.damage,
                mode: if guarded {
                    DamageMode::Guarded
                } else if reaction == Reaction::GuardBreak {
                    DamageMode::GuardBroken
                } else {
                    DamageMode::Normal
                },
                volty,
                damage_chain: characters[victim].action.damage_chain,
                guard_chain: characters[victim].action.guard_chain,
            },
            random,
        )?;
        aux = result.aux;
        damage = result.damage;
        miss = damage < 0;
        if miss {
            damage = 0;
            outcome.disposition = HitDisposition::Miss;
        }
        outcome.critical = result.critical;
        if result.critical && !characters[attacker].action.criticaled {
            damage = native_integer(fp::mul(fp::cvt_s_w(damage), f32::from_bits(0x3fb3_3333)))?;
            characters[attacker].action.criticaled = true;
            outcome.critical_bonus_applied = true;
            if !volty {
                outcome.events.push(HitEvent::CriticalFlash);
            }
        }
        if !guarded
            && !miss
            && let Some(owner) = owner
            && attack.damage.attack_class == 0
        {
            let ailment = characters[victim].ailment;
            if !matches!(ailment, 0 | 10)
                && roll_below(random, characters[victim].revisions.copy_status)
            {
                let actor = characters[owner].actor;
                outcome.events.push(HitEvent::CopyAilment {
                    owner: actor,
                    ailment,
                    rate: 3.0,
                });
                // The owner's ailment request (ailment, 3.0) drops its answer:
                // a state the SE manager does not take, or no manager at all,
                // carries on with the hit. Only the result flags are dropped
                // here; an Err is an invariant of this code of the effect host and
                // is returned.
                let _flags = effects.execute(
                    HitEffectRequest {
                        effect: ApcAddEffect {
                            id: u32::from(ailment),
                            value: 3.0f32.to_bits(),
                        },
                        attacker: actor,
                        victim: actor,
                        owner: Some(actor),
                        damage: 0,
                        aux: -1,
                        result_flags: 0,
                    },
                    characters,
                    random,
                )?;
            }
        }
        if guarded && roll_below(random, characters[victim].revisions.guard_damage_zero) {
            damage = 0;
        }
        let alleviation = characters[victim].revisions.elemental_alleviation[usize::from(element)];
        if alleviation != 0 {
            damage = native_integer(fp::mul(
                fp::cvt_s_w(damage),
                fp::div((100 - i32::from(alleviation)) as f32, 100.0),
            ))?;
        }
        if !miss {
            // Resist ordinary flinches during a swing without changing damage,
            // knockdowns, guard breaks, piercing hits or Volty attacks.
            let stagger_fraction = if facts.keyblade_swing && !volty && attack.damage.flags & 1 == 0
            {
                0.15
            } else {
                0.05
            };
            if !pierce
                && facts.kh2_revenge.is_none()
                && fp::cvt_s_w(damage)
                    < fp::mul(stagger_fraction, fp::cvt_s_u(characters[victim].hp_max))
                && reaction == Reaction::Bend
            {
                reaction = Reaction::None;
            }
            // A KH2 hit flinches only while the victim's revenge counter is
            // under its limit; a knock-down (a finisher) still lands.
            if let Some((_, limit)) = facts.kh2_revenge
                && reaction == Reaction::Bend
                && characters[victim].action.kh2_revenge >= limit
            {
                reaction = Reaction::None;
            }
            if attack.damage.damage_type != 0
                && action::ailment_cure_by_damage(characters[victim].ailment)
            {
                // The flag starts as reaction==Damage, then
                // a non-Volty hit on an ailment at least 180 old draws
                // Random(100) (`sltiu 0x19`) even when the flag is already set.
                let rolled = !volty
                    && characters[victim].ailment_elapsed >= 180.0
                    && random.draw_modulo(100) < 25;
                let cure = reaction == Reaction::Damage || rolled;
                if cure {
                    outcome.events.push(HitEvent::ClearAilment {
                        victim: request.victim,
                    });
                    // Ailment state 0 (rate -1.0) on the victim runs SE 0x13,
                    // answer dropped as above; an Err is an invariant of this code
                    // invariant. Each ailment effect's finish clears the
                    // ailment; an ailment with no effect behind it stays. The
                    // world deletes the ailment control.
                    let _flags = effects.execute(
                        HitEffectRequest {
                            effect: ApcAddEffect { id: 0x13, value: 0 },
                            attacker: request.victim,
                            victim: request.victim,
                            owner: Some(request.victim),
                            damage: 0,
                            aux: -1,
                            result_flags: 0,
                        },
                        characters,
                        random,
                    )?;
                    // Deleting the ailment's control lifts its motion freeze
                    // before the reaction below.
                    characters[victim].action.off_freeze_flag(2);
                }
            }
            if !volty && !guarded {
                let mut queue = attack.add_effects.clone();
                if let Some(owner) = owner
                    && owner != victim
                    && characters[owner].revisions.steal_hp > 0
                {
                    queue.push(ApcAddEffect {
                        id: 0x1018,
                        // The positive LH word is stored directly;
                        // the 0x1018 dispatcher multiplies integer damage/percent.
                        value: characters[owner].revisions.steal_hp as u32,
                    });
                }
                if attack.damage.flags & 0x80 == 0 && owner.is_some() {
                    queue.extend_from_slice(&request.equipment_effects);
                }
                if queue.len() > 16 {
                    return Err(invalid("native on-hit effect queue exceeds16"));
                }
                for effect in queue {
                    outcome.effect_flags = effects.execute(
                        HitEffectRequest {
                            effect,
                            attacker: request.attacker,
                            victim: request.victim,
                            owner: owner_actor,
                            damage,
                            aux,
                            result_flags: outcome.effect_flags,
                        },
                        characters,
                        random,
                    )?;
                }
                if outcome.effect_flags & 8 != 0
                    && !airborne
                    && characters[victim].ailment == 4
                    && matches!(reaction, Reaction::None | Reaction::Bend)
                {
                    reaction = Reaction::FireJump;
                }
                if outcome.effect_flags & 1 != 0 && owner != Some(victim) {
                    outcome.events.push(HitEvent::Conversation {
                        actor: request.victim,
                        id: 0xce,
                    });
                }
                if outcome.effect_flags & 2 != 0 {
                    outcome.events.push(HitEvent::Conversation {
                        actor: request.victim,
                        id: 0xcf,
                    });
                }
            }
            if let Some(percent) = request.kh2_percent {
                damage = ((i64::from(damage) * i64::from(percent) + 99) / 100) as i32;
            }
            if let Some(protection) = facts.protection {
                let hp = characters[victim].hp;
                damage = protection.abilities.damage_control(
                    &protection.support,
                    damage,
                    hp,
                    characters[victim].hp_max,
                );
                let reeling = matches!(characters[victim].action.kind, 13 | 15 | 16);
                damage = protection
                    .abilities
                    .hold_one_hp(hp, damage.max(0) as u32, reeling) as i32;
            }
            if attack.damage.damage_type != 0 {
                let was_dead = !characters[victim].live();
                let applied = characters[victim].set_damage(damage as u32, false, random);
                outcome.died = applied.died;
                if !volty && characters[victim].hp_writable {
                    outcome.events.push(HitEvent::DamageNumber {
                        victim: request.victim,
                        value: applied.displayed as i32,
                    });
                }
                if characters[victim].hp_writable {
                    outcome.events.push(HitEvent::HpDamage {
                        victim: request.victim,
                        amount: applied.displayed,
                        removed: applied.removed,
                        died: applied.died,
                        endured: applied.endured,
                        low_hp: applied.low_hp,
                    });
                }
                if applied.died {
                    outcome.hit_kind = 5;
                    reaction = Reaction::Damage;
                    // The KO state replaces the ailment control first, which
                    // lifts an ailment's motion freeze before the death reaction.
                    characters[victim].action.off_freeze_flag(2);
                    if facts.reaction_motions.ex_die {
                        let mut motion = Vec::new();
                        characters[victim].action.set_ex_die(&mut motion);
                        let actor = characters[victim].actor;
                        for effect in motion {
                            outcome.events.push(HitEvent::Motion { actor, effect });
                        }
                        reaction = Reaction::None;
                    } else if characters[victim].action.dying_stage == 0 {
                        characters[victim].action.dying_stage = 1;
                    }
                    if let Some(owner) = owner
                        && owner != victim
                        && (characters[owner].team != characters[victim].team
                            || characters[owner].team == 0xf)
                    {
                        outcome.events.push(HitEvent::Conversation {
                            actor: characters[owner].actor,
                            id: 0xd0,
                        });
                        outcome.events.push(HitEvent::DeathCredit {
                            owner: characters[owner].actor,
                            victim: request.victim,
                            party_credit: characters[owner].team == 0,
                        });
                    }
                } else if !was_dead && !volty && !guarded && owner != Some(victim) {
                    if let Some(owner) = owner
                        && damage < aux / 8
                        && random.draw_modulo(100) < 10
                    {
                        outcome.events.push(HitEvent::Conversation {
                            actor: characters[owner].actor,
                            id: 0xd4,
                        });
                    }
                    // Unsigned HPMax/20 (`multu`
                    // 0xCCCCCCCD, `srl 4`) compared with `sltu`.
                    if characters[victim].hp_percent() >= 0.5
                        && (damage as u32) < characters[victim].hp_max / 20
                        && random.draw_modulo(100) < 10
                    {
                        outcome.events.push(HitEvent::Conversation {
                            actor: request.victim,
                            id: 0xd5,
                        });
                    }
                }
            }
            let mut knockback = attack.knockback;
            if facts.victim_move_available {
                if knockback > f32::from_bits(0x3a83_126f) {
                    knockback += characters[attacker].revisions.shove_up * 20.0;
                }
                if airborne {
                    air_hit = true;
                    match characters[victim].action.juggle_count {
                        0 => knockback *= f32::from_bits(0x3f66_6666),
                        1 => knockback *= f32::from_bits(0x3f33_3333),
                        2 => knockback *= f32::from_bits(0x3f19_999a),
                        3 => knockback *= 0.5,
                        4 => knockback *= f32::from_bits(0x3ecc_cccd),
                        _ => {
                            knockback = 0.0;
                            if reaction == Reaction::Damage {
                                reaction = Reaction::Bend;
                            }
                        }
                    }
                    if knockback <= 0.0 {
                        knockback = f32::from_bits(0x3c23_d70a);
                    }
                }
                if reaction != Reaction::None && old_status != 9 && facts.victim_collision_available
                {
                    let promote = airborne
                        || (!(10..=12).contains(&facts.victim_fall_kind)
                            && !characters[victim].collision.on_ground);
                    if promote {
                        reaction = if characters[victim].action.super_armour {
                            Reaction::None
                        } else {
                            Reaction::Damage
                        };
                    }
                }
                if old_status == 10 {
                    reaction = Reaction::Damage;
                }
            }
            let from_behind = if air_hit {
                facts.victim_air_hit_side < 2 && facts.victim_air_hit_side != 0
            } else {
                shortest_angle(characters[victim].yaw - direction).abs() <= native_pi() / 2.0
            };
            if outcome.died {
                reaction = Reaction::Damage;
            }
            let stop = match reaction {
                Reaction::None => no_hit_back && !volty,
                Reaction::Bend | Reaction::Damage => no_hit_back,
                _ => false,
            };
            if facts.victim_move_available {
                outcome.events.push(HitEvent::Inertia {
                    victim: request.victim,
                    magnitude: knockback,
                    launch_angle: attack.launch_angle,
                    direction,
                });
            }
            let damage_started = apply_reaction(
                characters,
                victim,
                owner,
                reaction,
                from_behind,
                direction,
                facts,
                random,
                &mut outcome,
            )?;
            if facts.victim_move_available && !damage_started {
                outcome.events.push(HitEvent::Knockback {
                    victim: request.victim,
                    magnitude: knockback,
                    launch_angle: attack.launch_angle,
                    direction,
                    stop,
                    half: air_hit
                        && matches!(reaction, Reaction::None | Reaction::Bend | Reaction::Damage),
                });
            }
        }
    }
    outcome.aux = aux;
    outcome.damage = damage as u32;
    outcome.reaction = reaction;
    if !miss
        && attack.damage.damage_type != 0
        && let Some(owner) = owner
        && characters[owner].target == Some(request.victim)
    {
        // The resolved creator's action is written, including guard and
        // direct Volty hits. The miss jump skips this entire notification.
        characters[owner].action.damage_to_target_time = characters[owner].clock;
        if let Some(tactics_target) = facts.owner_tactics_target
            && tactics_target != Some(request.victim)
            && let Some(breached) = &mut characters[owner].tactics_breach
        {
            *breached = true;
        }
    }
    // Volty skips straight to the shared tail: ordinary marks, sound,
    // gauge gains, chains, AD records and script hit counts are all skipped.
    if volty {
        if attack.damage.damage_type != 0 && !guarded {
            outcome.events.push(HitEvent::HitFeedback(request.attacker));
        }
        if attack.hit_stop >= f32::from_bits(0x3c23_d70a)
            && facts.can_pause
            && (characters[victim].controlled_hero
                || owner.is_some_and(|index| characters[index].controlled_hero))
        {
            outcome.events.push(HitEvent::HitStop(attack.hit_stop));
        }
        return Ok(outcome);
    }
    if !volty {
        characters[victim]
            .action
            .set_rehit_lock(request.attacker, attack.rehit_lock);
    }
    if miss {
        outcome.events.push(HitEvent::DamageNumber {
            victim: request.victim,
            value: -1,
        });
        outcome.events.push(HitEvent::HitSound(0x11));
        // A miss bypasses every chain/record/hit/script counter.
        return Ok(outcome);
    }
    // An immune hit still reaches these mark/sound consumers. Only a miss
    // bypasses the mark.
    let mark = if outcome.effect_flags & 4 != 0 {
        Some((4064, 1))
    } else if outcome.critical_bonus_applied {
        Some((4001, 8))
    } else if guarded {
        Some((4001, 3))
    } else if reaction == Reaction::GuardBreak {
        Some((4001, 4))
    } else if attack.hit_effect_character != 0 && attack.hit_effect_number != 0 {
        Some((attack.hit_effect_character, attack.hit_effect_number))
    } else {
        None
    };
    if let Some((character, number)) = mark {
        outcome.events.push(HitEvent::HitMark {
            character,
            number,
            point: request.point,
            direction: direction + native_pi(),
        });
    }
    if let Some(owner) = owner
        && matches!(characters[owner].additional_hitmark, 1 | 2)
    {
        outcome.events.push(HitEvent::AdditionalHitMark {
            kind: characters[owner].additional_hitmark,
            point: request.point,
            direction: direction + native_pi(),
            victim: request.victim,
        });
    }
    let sound = if guarded {
        0x43
    } else if reaction == Reaction::GuardBreak {
        0x45
    } else {
        attack.hit_sound
    };
    if sound != u16::MAX {
        outcome.events.push(HitEvent::HitSound(sound));
    }
    if damage > 0 {
        if aux > 0 && attack.runtime_set_flag == 0 {
            let gain = hit_volty_gain(damage, aux, f32::from_bits(0x3f7d_70a4))?;
            let revision = characters[attacker].revisions.volty_up;
            super::character::add_shared_volty(characters, attacker, scale_volty(gain, revision))?;
        }
        if characters[victim].team != 0 {
            let gain = hit_volty_gain(
                damage,
                i32::from(characters[victim].damage_stats.defence),
                f32::from_bits(0x3ffe_b852),
            )?;
            let revision = characters[victim].revisions.volty_up;
            super::character::add_shared_volty(characters, victim, scale_volty(gain, revision))?;
        }
    }
    let mut revenge = false;
    if attack.damage.damage_type != 0 {
        if !guarded && let Some((value, _)) = facts.kh2_revenge {
            characters[victim].action.kh2_revenge += f32::from(value);
        }
        if !guarded {
            characters[victim].action.damage_chain_time = 75.0;
            characters[victim].action.damage_chain =
                characters[victim].action.damage_chain.saturating_add(1);
            if air_hit {
                characters[victim].action.juggle_time = f32::MAX;
                characters[victim].action.juggle_count =
                    characters[victim].action.juggle_count.saturating_add(1);
            }
        } else {
            characters[victim].action.guard_chain_time = 75.0;
            characters[victim].action.guard_chain =
                characters[victim].action.guard_chain.saturating_add(1);
            characters[victim].action.guard_counter_source = 45.0;
        }
        characters[attacker].last_attack = Some(LastHit {
            other: request.victim,
            owner: None,
            time: characters[attacker].attack_started_at,
            extra: characters[attacker].attack_serial as i32,
            damage: damage as u32,
            kind: outcome.hit_kind,
        });
        if !immune {
            characters[victim].damage_serial = characters[victim].damage_serial.saturating_add(1);
            characters[victim].last_damage = Some(LastHit {
                other: request.attacker,
                owner: owner_actor,
                time: characters[victim].clock,
                extra: characters[victim].damage_serial as i32,
                damage: damage as u32,
                kind: outcome.hit_kind,
            });
        }
        characters[attacker].last_attack_damage = damage as u32;
        if !guarded && let Some(owner) = owner {
            let chain = characters[owner].action.chain_step;
            if let Some(investigator) = characters[owner].investigator.as_mut()
                && chain != investigator.current_chain
            {
                if u16::from(chain) == u16::from(investigator.current_chain) + 1 {
                    investigator.current_chain = chain;
                    investigator.finish.best_chain = investigator.finish.best_chain.max(chain);
                } else {
                    investigator.current_chain = 0;
                }
            }
            if characters[owner].action.revenge_window > 0.0 {
                characters[owner].action.revenge_window = 0.0;
                if attack.damage.attack_class == 0 {
                    revenge = true;
                    if let Some(i) = characters[owner].investigator.as_mut() {
                        i.finish.guard_revenges = i.finish.guard_revenges.saturating_add(1);
                    }
                }
            }
        }
    }
    characters[attacker].last_intersected_point = request.point;
    if !guarded {
        characters[attacker].attack_hit_times =
            characters[attacker].attack_hit_times.wrapping_add(1);
    } else {
        characters[attacker].attack_guard_times =
            characters[attacker].attack_guard_times.wrapping_add(1);
    }
    if guarded {
        characters[victim].guard_times_for_script =
            characters[victim].guard_times_for_script.wrapping_add(1);
    } else if match characters[victim].damage_count_mode {
        2 => revenge,
        3 => attack.runtime_set_flag == 1,
        _ => true,
    } {
        characters[victim].damage_times_for_script =
            characters[victim].damage_times_for_script.wrapping_add(1);
    }
    if attack.damage.damage_type != 0 && !guarded {
        outcome.events.push(HitEvent::HitFeedback(request.attacker));
    }
    if attack.hit_stop >= f32::from_bits(0x3c23_d70a)
        && facts.can_pause
        && (characters[victim].controlled_hero
            || owner.is_some_and(|index| characters[index].controlled_hero))
    {
        outcome.events.push(HitEvent::HitStop(attack.hit_stop));
    }
    Ok(outcome)
}

#[expect(
    clippy::too_many_arguments,
    reason = "Native reaction inputs and mutable outcomes remain explicit and separate"
)]
fn apply_reaction(
    characters: &mut [BattleCharacter],
    victim: usize,
    owner: Option<usize>,
    reaction: Reaction,
    from_behind: bool,
    direction: f32,
    facts: HitFacts,
    _random: &mut EngineRandom,
    outcome: &mut HitOutcome,
) -> io::Result<bool> {
    let mut catalog = ActionCatalog::default();
    let side = usize::from(from_behind);
    let mut damage_side = side;
    if !facts.reaction_motions.damage[side] {
        damage_side = 1 - side;
    }
    for index in 0..2 {
        if facts.reaction_motions.bend[index] {
            catalog.motions.insert(24 + 50 * index as u8);
        }
    }
    if facts.reaction_motions.guard_break {
        catalog.motions.insert(9);
    }
    if facts.reaction_motions.fire_jump {
        catalog.motions.insert(21);
    }
    for index in 0..2 {
        if facts.reaction_motions.damage[index] {
            catalog.motions.insert(16 + 50 * index as u8);
        }
    }
    let bend_side = if facts.reaction_motions.bend[side] {
        side
    } else {
        1 - side
    };
    const STIFF: [[f32; 3]; 7] = [
        [8.0, 18.0, 28.0],
        [6.0, 14.0, 22.0],
        [5.0, 12.0, 19.0],
        [5.0, 12.0, 18.0],
        [5.0, 11.0, 16.0],
        [4.0, 9.0, 14.0],
        [3.0, 7.0, 11.0],
    ];
    // A KH2 hit is not cut off by the chain: the revenge counter stands in
    // for the cap, and the flinch keeps the last row's length.
    let chain = characters[victim].action.damage_chain as usize;
    let chain = if facts.kh2_revenge.is_some() {
        chain.min(STIFF.len() - 1)
    } else {
        chain
    };
    let stiffness = STIFF.get(chain).copied();
    let requested = match reaction {
        Reaction::None => None,
        Reaction::Bend if stiffness.is_some() => Some((15, 24 + 50 * bend_side as u8)),
        Reaction::Damage => Some((16, 16 + 50 * damage_side as u8)),
        Reaction::GuardBreak => Some((13, 9)),
        Reaction::FireJump => Some((7, 21)),
        _ => None,
    };
    let compensation = if reaction == Reaction::Bend {
        stiffness.map_or(0.0, |stiffness| -stiffness[0])
    } else {
        0.0
    };
    if let Some((kind, motion)) = requested
        && reaction_motion(
            &mut characters[victim],
            kind,
            motion,
            compensation,
            &catalog,
            &mut outcome.events,
        )?
    {
        if matches!(reaction, Reaction::Bend | Reaction::Damage) {
            outcome.hit_kind = 4;
        }
        if reaction == Reaction::Damage {
            characters[victim].action.damage_side = damage_side as u8;
            // The damage yaw follows the requested side, not the clip fallback.
            characters[victim].action.damage_yaw =
                direction + if side == 0 { native_pi() } else { 0.0 };
        }
        let mut stops = Vec::new();
        characters[victim].action.stop_attack_move(true, &mut stops);
        for effect in stops {
            outcome.events.push(HitEvent::Motion {
                actor: characters[victim].actor,
                effect,
            });
        }
        if reaction == Reaction::Bend {
            characters[victim].action.pending_kind = Some(1);
            outcome.events.push(HitEvent::BendStiffness(
                stiffness.ok_or_else(|| invalid("Bend reaction has no prepared stiffness"))?,
            ));
        }
        if reaction == Reaction::Damage {
            characters[victim].action.pending_kind = Some(17);
            characters[victim].action.no_down_freeze = !facts.reaction_motions.down[damage_side];
            if !characters[victim].action.no_down_freeze {
                outcome.events.push(HitEvent::Motion {
                    actor: characters[victim].actor,
                    effect: ActionEffect::QueueMotion {
                        motion: 17 + 50 * damage_side as u8,
                        action_kind: 17,
                        compensation: facts.reaction_motions.damage_down_compensation,
                    },
                });
            }
        }
        if reaction == Reaction::GuardBreak
            && let Some(owner) = owner
            && let Some(investigator) = characters[owner].investigator.as_mut()
        {
            investigator.finish.guard_breaks = investigator.finish.guard_breaks.saturating_add(1);
        }
        if reaction == Reaction::Damage {
            characters[victim].action.fake_death = false;
            return Ok(true);
        }
    } else if reaction == Reaction::Damage && matches!(characters[victim].action.dying_stage, 1 | 2)
    {
        characters[victim].action.dying_stage = 2;
        characters[victim].action.dying_time = 1.0;
    }
    if reaction == Reaction::Damage {
        characters[victim].action.fake_death = false;
    }
    Ok(false)
}

fn reaction_motion(
    character: &mut BattleCharacter,
    kind: u8,
    motion: u8,
    compensation: f32,
    source: &impl ActionSource,
    events: &mut Vec<HitEvent>,
) -> io::Result<bool> {
    if !character.action.can_interrupt(kind) || !source.motion_exists(motion) {
        return Ok(false);
    }
    let _ = source;
    character.action.priority_floor = Some(kind);
    events.push(HitEvent::Motion {
        actor: character.actor,
        effect: ActionEffect::MotionRequest {
            motion,
            action_kind: kind,
            compensation,
        },
    });
    Ok(true)
}
fn roll_below(random: &mut EngineRandom, revision: i16) -> bool {
    random.draw_modulo(100) < revision as i32 as u32
}
fn hit_volty_gain(damage: i32, divisor: i32, bias: f32) -> io::Result<f32> {
    use super::character::{volty_float, volty_integer};
    use crate::camera_runtime::r5900;

    // Both callers supply a nonnegative integer getter. SLL 1 precedes
    // CVT.S.W, including signed word wrap.
    let twice_damage = damage.wrapping_mul(2);
    let whole = if divisor == 0 {
        // DIV.S returns the signed EE maximum for /0; ADD.S of the
        // small bias keeps its magnitude above the CVT.W.S integer limit.
        // Collapse only that instruction chain, avoiding an IEEE Inf
        // intermediate. Defence 0 is authored behavior, not a missing stat.
        if twice_damage < 0 { i32::MIN } else { i32::MAX }
    } else {
        volty_integer(r5900::add(
            bias,
            volty_float(twice_damage) / volty_float(divisor),
        ))?
    };
    Ok(volty_float(whole))
}
fn scale_volty(gain: f32, revision: i16) -> f32 {
    if revision == 0 {
        gain
    } else {
        // The revision ratio is divided first; the following
        // MUL.S scales the converted gain.
        let ratio = (100 + i32::from(revision)) as f32 / 100.0;
        crate::camera_runtime::r5900::mul(gain, ratio)
    }
}
#[track_caller]
fn native_integer(value: f32) -> io::Result<i32> {
    if !value.is_finite() || !(-2_147_483_648.0..2_147_483_648.0).contains(&value) {
        Err(invalid(&format!(
            "hit float outside integer range; native_integer_caller={} value={value:?} value_bits={:#010x}",
            std::panic::Location::caller(),
            value.to_bits(),
        )))
    } else {
        Ok(value as i32)
    }
}
fn native_pi() -> f32 {
    f32::from_bits(0x4049_0fdb)
}
/// Hit direction: atan2f(victim.x - attacker.x,
/// victim.z - attacker.z) on `sub.s` operands, or `add.s` pi + yaw for Volty.
fn hit_direction(victim: &BattleCharacter, attacker: &BattleCharacter, volty: bool) -> f32 {
    use crate::fall_control::ee;
    if volty {
        ee::add(native_pi(), victim.yaw)
    } else {
        crate::world::fall_ground::atan2f(
            ee::sub(victim.position[0], attacker.position[0]),
            ee::sub(victim.position[2], attacker.position[2]),
        )
    }
}
fn shortest_angle(value: f32) -> f32 {
    let tau = f32::from_bits(0x40c9_0fdb);
    let mut value = value % tau;
    if value > native_pi() {
        value -= tau;
    } else if value < -native_pi() {
        value += tau;
    }
    value
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn actor_index(characters: &[BattleCharacter], actor: ActorId) -> io::Result<usize> {
    characters
        .iter()
        .position(|character| character.actor == actor)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "stale battle actor"))
}

#[cfg(test)]
#[path = "../../tests/unit/combat/collision.rs"]
mod tests;
