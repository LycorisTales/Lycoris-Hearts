//! The battle Link (formation) manager and regulation points.
//! Animation completion is supplied by the motion owner; no substitute
//! delay advances the start cut-in or a member's summon.

use super::effects::EffectActor;
use crate::{
    actors::ActorId,
    fall_control::ee,
    flags::EventFlags,
    particles::math::{HALF_PI, PI, fast_sincos},
    rng::EngineRandom,
};
use std::{io, mem::size_of};

pub const CONTROL_FORMATION: u32 = 0x104;
pub const CONTROL_ESCAPE: u32 = 0x103;
pub const SLOT_FLAGS: [[u32; 4]; 10] = [
    [0x205, 0x351, 0x354, 0x35d],
    [0x360, 0x363, 0x366, 0x369],
    [0x36c, 0x36f, 0x372, 0x375],
    [0x37d, 0x380, 0x383, 0x386],
    [0x389, 0x38c, 0x38f, 0x3a4],
    [0x3a7, 0x3aa, 0x3ad, 0x3b0],
    [0x3b3, 0x601, 0x604, 0x607],
    [0x60a, 0x60d, 0x610, 0x613],
    [0x616, 0x619, 0x61c, 0x61f],
    [0x622, 0x625, 0x628, 0x62b],
];

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FormationDamage {
    pub time: f32,
    pub damage: i32,
    pub kind: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FormationActor {
    pub identity: EffectActor,
    pub team: u8,
    pub rank: u8,
    pub native_order: bool,
    pub party_index: i16,
    pub ailment: u8,
    pub volty: u8,
    pub action_status: u8,
    pub control_id: u32,
    pub previous_control: Option<u32>,
    pub control_locked: bool,
    /// Return from the active control's formation-manager initialization. The caller
    /// obtains this from the actual controller, including locked controllers.
    pub formation_init_result: i32,
    pub skill: u8,
    pub skill_level: u8,
    pub intensify_link: [i16; 4],
    pub intensify_link_max: i16,
    pub save_volty: i16,
    pub damage: Option<FormationDamage>,
    pub last_attack_frame: Option<i32>,
    pub hp: i32,
    pub hp_max: i32,
    pub position: [f32; 3],
    pub yaw: f32,
    pub radius: f32,
    pub collision_radius: Option<f32>,
    pub model_motion_running: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FormationMemberRules {
    pub formation_member: bool,
    pub used_formation: bool,
    pub attack_not_move: u8,
    pub prohibit_attack: bool,
    pub prohibit_chain_attack: bool,
    pub prohibit_guard: bool,
    pub additional_hitmark: u8,
    pub untargetable: bool,
    pub attack_speed: f32,
}

pub fn member_rules(id: i32, leader: bool) -> FormationMemberRules {
    let mut value = FormationMemberRules {
        formation_member: true,
        used_formation: true,
        attack_speed: 1.0,
        ..FormationMemberRules::default()
    };
    match id {
        2 => value.additional_hitmark = 1,
        3 => {
            value.attack_not_move = 2;
            value.prohibit_chain_attack = true;
        }
        // Followers get zero.
        4 => {
            value.attack_not_move = if leader { 2 } else { 0 };
            value.untargetable = leader;
        }
        5 | 7 => value.prohibit_attack = true,
        6 => {
            value.attack_not_move = 2;
            value.prohibit_attack = true;
            value.attack_speed = 2.0;
        }
        8 => value.attack_not_move = if leader { 2 } else { 1 },
        9 => value.attack_not_move = 2,
        10 => {
            value.prohibit_guard = true;
            value.additional_hitmark = 2;
        }
        _ => {}
    }
    value
}

pub fn member_effects(id: i32, leader: bool) -> &'static [(u32, u32)] {
    match id {
        1 => &[(0xd039, 50), (0xd080, 0)],
        4 => &[(0xd058, 20), (0xd04c, 0), (0xd04d, 100)],
        7 => &[(0xd01b, 30)],
        8 if !leader => &[(0xd01b, 50)],
        _ => &[],
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum FormationCommand {
    Action(super::formation_actions::FormationActionCommand),
    Control {
        actor: ActorId,
        id: u32,
        previous: Option<u32>,
    },
    InitControl {
        actor: ActorId,
        leader: ActorId,
        slot: u8,
    },
    MemberRules {
        actor: ActorId,
        rules: FormationMemberRules,
    },
    MemberAssigned {
        actor: ActorId,
        leader: ActorId,
        slot: u8,
        assigned: bool,
    },
    /// The manager's start runs after all slots are populated, before the
    /// cut-in adds member effects. False is the unconditional member/manager
    /// deletion fallback, including removal before `started` becomes true.
    MemberInitialization {
        actor: ActorId,
        active: bool,
    },
    ExecuteEffect {
        target: EffectActor,
        id: u32,
        value: u32,
    },
    /// Abort exactly the selected SE group, apply skills in this order, then
    /// restore the HP captured immediately before this command.
    ReplaceSkills {
        actor: EffectActor,
        skills: Vec<(u8, u8)>,
    },
    ClearEffectGroup {
        actor: ActorId,
        group: u8,
    },
    AddVolty {
        actor: ActorId,
        amount: f32,
    },
    /// The manager's process deletes the conversation manager's showing line:
    /// only a showing line ends; waiting lines stay.
    DeleteShowingBanter,
    Pause {
        leader: ActorId,
        active: bool,
    },
    StartCutIn {
        leader: EffectActor,
        effect_character: u32,
        motion: u32,
        sub_animation: u32,
        sound: u32,
        voice: Option<u32>,
    },
    FinishPresentation {
        leader: ActorId,
        broken: bool,
        forced: bool,
    },
    ClearAttackDisplacement {
        actor: ActorId,
    },
    CureHp {
        actor: ActorId,
        amount: i32,
    },
    CurePresentation {
        actor: ActorId,
    },
    SurroundWindow {
        actor: ActorId,
        active: bool,
    },
    /// Surround's member effect creates its area once for the live leader.
    /// Its PRS synchronizer snapshots these member slots at initialization.
    CreateSurroundArea {
        actor: ActorId,
        leader: ActorId,
        members: [Option<ActorId>; 4],
    },
    DeleteSurroundArea {
        handle: u32,
    },
    GuardBarrier {
        actor: ActorId,
        active: bool,
    },
    CollisionRadius {
        actor: ActorId,
        radius: f32,
    },
    /// A shockwave's creation result must be acknowledged before applying
    /// its Volty cost; an allocation or effect-init failure costs zero.
    Shockwave {
        leader: ActorId,
        position: [f32; 3],
        radius: f32,
        attack_type: u32,
        sub_type: i32,
        cost: f32,
    },
    /// Broken Link recoil, emitted only for an unforced deletion.
    BreakRecoil {
        actor: ActorId,
        speed: f32,
        angle: f32,
        yaw: f32,
    },
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FormationOutput {
    pub commands: Vec<FormationCommand>,
    pub accepted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FormationState {
    Summoning,
    Ready,
    CutIn,
    Active,
    Broken,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FormationManager {
    pub id: i32,
    pub leader: EffectActor,
    pub members: [Option<EffectActor>; 4],
    pub previous_controls: [Option<u32>; 4],
    pub state: FormationState,
    pub summon_count: u8,
    pub started: bool,
    pub broken: bool,
    pub pause_active: bool,
    pub elapsed: f32,
    pub carry: f32,
    pub seen: [f32; 4],
    pub leader_start_yaw: f32,
    pub wave_moving: bool,
    pub rush_active: bool,
    pub spin_active: bool,
    pub wave_effects: [bool; 4],
    pub circle_ready: [bool; 4],
    pub circle_was_ready: bool,
    pub circle_cure_timer: f32,
    pub circle_effect_timer: f32,
    pub surround_besiege: bool,
    pub surround_window: bool,
    pub surround_area: Option<u32>,
    pub line_shockwave: bool,
    pub line_attack_mask: u8,
    pub guard_barrier: bool,
    pub guard_original_radius: Option<f32>,
    pub actions: super::formation_actions::FormationActionState,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FormationController {
    pub managers: Vec<FormationManager>,
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct FormationFrame {
    pub sync: f32,
    pub battle_halting: bool,
    /// Timer of the pause task; None means no pause owner exists.
    pub pause_timer: Option<f32>,
    pub ground_height: Option<f32>,
    /// The leader's current attack target (for Surround's besiege test).
    pub leader_target: Option<ActorId>,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// The side of a line a point is on: the sign of the XZ cross product
/// (b-a)x(c-a).
fn point_line_side(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> i8 {
    let cross = (b[0] - a[0]) * (c[2] - a[2]) - (b[2] - a[2]) * (c[0] - a[0]);
    if cross > 0.0 {
        1
    } else if cross < 0.0 {
        -1
    } else {
        0
    }
}

pub fn formation_slot(id: i32, party_index: i16, flags: &EventFlags) -> io::Result<Option<u8>> {
    if id <= 0 || party_index < 0 {
        return Ok(None);
    }
    let row = SLOT_FLAGS
        .get((id - 1) as usize)
        .ok_or_else(|| invalid("formation slot id is outside the native 40-entry table"))?;
    let first = *row
        .get(party_index as usize)
        .ok_or_else(|| invalid("formation party index is outside the native four slots"))?;
    let slot = (0..3).fold(0u8, |value, bit| {
        value | (u8::from(flags.get(first + bit)) << bit)
    });
    Ok((slot < 4).then_some(slot))
}

fn fact(actors: &[FormationActor], id: ActorId) -> io::Result<&FormationActor> {
    actors
        .iter()
        .find(|actor| actor.identity.actor == id)
        .ok_or_else(|| invalid("formation member facts are absent from the battle roster"))
}

pub fn eligible_members(
    id: i32,
    leader: &FormationActor,
    actors: &[FormationActor],
    flags: &EventFlags,
    replacement_allowed: bool,
) -> io::Result<Option<Vec<(EffectActor, u8)>>> {
    if leader.rank == 0 || (!matches!(id, -1 | 0xffff) && !replacement_allowed) {
        return Ok(None);
    }
    if id <= 0 {
        return Ok(Some(Vec::new()));
    }
    if leader.ailment != 0 || leader.volty < 10 || !matches!(leader.action_status, 1 | 2) {
        return Ok(None);
    }
    if leader.team == 0 && id == 0xffff {
        return Ok(None);
    }
    let mut members = Vec::new();
    for actor in actors {
        // The ailment sieve shifts by (q-1), excluding all ten ailments.
        if actor.team != leader.team
            || !actor.native_order
            || (1..=10).contains(&actor.ailment)
            || actor.control_id == CONTROL_ESCAPE
        {
            continue;
        }
        if leader.team == 0 {
            if let Some(slot) = formation_slot(id, actor.party_index, flags)? {
                members.push((actor.identity, slot));
            }
        } else {
            members.push((actor.identity, members.len() as u8));
        }
    }
    if members.len() < 3 {
        return Ok(None);
    }
    if leader.team == 0 {
        let used = members
            .iter()
            .fold(0u8, |used, (_, slot)| used | (1 << slot));
        for gap in 1..4 {
            if used & (1 << gap) == 0 {
                for (_, slot) in &mut members {
                    if *slot > gap {
                        *slot -= 1;
                    }
                }
            }
        }
    } else {
        members.truncate(4);
    }
    Ok(Some(members))
}

impl FormationManager {
    pub fn can_finish(&self) -> bool {
        self.summon_count == 0
            && self.actions.can_finish(self.id)
            && match self.id {
                1 => !self.wave_effects.iter().any(|value| *value),
                7 => !self.rush_active,
                9 => !self.spin_active,
                _ => true,
            }
    }

    pub fn member_count(&self) -> usize {
        self.members.iter().flatten().count()
    }

    pub fn acknowledge_shockwave(&mut self, cost: f32, succeeded: bool) -> io::Result<()> {
        if !cost.is_finite() {
            return Err(invalid("formation shockwave cost is not finite"));
        }
        if succeeded {
            self.carry -= cost;
        }
        Ok(())
    }

    pub fn summon_started(&mut self) -> io::Result<()> {
        self.summon_count = self
            .summon_count
            .checked_add(1)
            .ok_or_else(|| invalid("formation summon count overflow"))?;
        Ok(())
    }

    pub fn summon_finished(&mut self) -> io::Result<()> {
        self.summon_count = self
            .summon_count
            .checked_sub(1)
            .ok_or_else(|| invalid("formation summon completion without an owner"))?;
        Ok(())
    }

    fn apply_member(&self, facts: &FormationActor, output: &mut FormationOutput) {
        let actor = facts.identity;
        let leader = actor.actor == self.leader.actor;
        output.commands.push(FormationCommand::MemberRules {
            actor: actor.actor,
            rules: member_rules(self.id, leader),
        });
        for &(id, value) in member_effects(self.id, leader) {
            output.commands.push(FormationCommand::ExecuteEffect {
                target: actor,
                id,
                value,
            });
        }
        if self.id == 2 && facts.rank != 0 {
            output.commands.push(FormationCommand::CreateSurroundArea {
                actor: actor.actor,
                leader: self.leader.actor,
                members: self.members.map(|member| member.map(|member| member.actor)),
            });
        }
    }

    fn remove_member_effect(&self, actor: &FormationActor, output: &mut FormationOutput) {
        output.commands.push(FormationCommand::MemberRules {
            actor: actor.identity.actor,
            rules: FormationMemberRules {
                attack_speed: 1.0,
                ..FormationMemberRules::default()
            },
        });
        output
            .commands
            .push(FormationCommand::MemberInitialization {
                actor: actor.identity.actor,
                active: false,
            });
        output.commands.push(FormationCommand::ClearEffectGroup {
            actor: actor.identity.actor,
            group: 0xd,
        });
        output.commands.push(FormationCommand::ReplaceSkills {
            actor: actor.identity,
            skills: if actor.skill == 0 {
                Vec::new()
            } else {
                vec![(actor.skill, actor.skill_level)]
            },
        });
        if self.id == 4 && actor.identity.actor == self.leader.actor {
            if let Some(radius) = self.guard_original_radius {
                output.commands.push(FormationCommand::CollisionRadius {
                    actor: actor.identity.actor,
                    radius,
                });
            }
            if self.guard_barrier {
                output.commands.push(FormationCommand::GuardBarrier {
                    actor: actor.identity.actor,
                    active: false,
                });
            }
        }
        if self.id == 2 && self.surround_window {
            output.commands.push(FormationCommand::SurroundWindow {
                actor: actor.identity.actor,
                active: false,
            });
        }
    }

    pub fn delete_member(
        &mut self,
        id: ActorId,
        actors: &[FormationActor],
    ) -> io::Result<FormationOutput> {
        let mut output = FormationOutput::default();
        let Some(slot) = self
            .members
            .iter()
            .position(|actor| actor.is_some_and(|actor| actor.actor == id))
        else {
            return Ok(output);
        };
        if slot == 0 {
            self.state = FormationState::Broken;
            self.broken = true;
            return Ok(output);
        }
        let actor = fact(actors, id)?;
        if self.started {
            self.remove_member_effect(actor, &mut output);
        } else {
            output
                .commands
                .push(FormationCommand::MemberInitialization {
                    actor: id,
                    active: false,
                });
        }
        output.commands.push(FormationCommand::MemberAssigned {
            actor: id,
            leader: self.leader.actor,
            slot: slot as u8,
            assigned: false,
        });
        if !actor.control_locked
            && let Some(previous) = self.previous_controls[slot]
        {
            output.commands.push(FormationCommand::Control {
                actor: id,
                id: previous,
                previous: None,
            });
        }
        // Removing a follower alone leaves the link standing; it is the
        // character-deleted handler that breaks it.
        self.members[slot] = None;
        Ok(output)
    }

    pub fn delete(
        &mut self,
        forced: bool,
        actors: &[FormationActor],
    ) -> io::Result<FormationOutput> {
        let mut output = FormationOutput::default();
        if self.pause_active {
            output.commands.push(FormationCommand::Pause {
                leader: self.leader.actor,
                active: false,
            });
            self.pause_active = false;
        }
        if !forced {
            if self.broken {
                for member in self.members.iter().flatten() {
                    let actor = fact(actors, member.actor)?;
                    output.commands.push(FormationCommand::BreakRecoil {
                        actor: member.actor,
                        speed: 20.0,
                        angle: f32::from_bits(0xbf49_0fdb),
                        yaw: PI + actor.yaw,
                    });
                }
            }
            output.commands.push(FormationCommand::FinishPresentation {
                leader: self.leader.actor,
                broken: self.broken,
                forced,
            });
        }
        for slot in 0..4 {
            if let Some(member) = self.members[slot] {
                let actor = fact(actors, member.actor)?;
                if self.started {
                    self.remove_member_effect(actor, &mut output);
                } else {
                    output
                        .commands
                        .push(FormationCommand::MemberInitialization {
                            actor: member.actor,
                            active: false,
                        });
                }
                output.commands.push(FormationCommand::MemberAssigned {
                    actor: member.actor,
                    leader: self.leader.actor,
                    slot: slot as u8,
                    assigned: false,
                });
                if slot != 0
                    && !actor.control_locked
                    && let Some(previous) = self.previous_controls[slot]
                {
                    output.commands.push(FormationCommand::Control {
                        actor: member.actor,
                        id: previous,
                        previous: None,
                    });
                }
            }
        }
        // Surround's destructor deletes its owned class after the base
        // manager has removed member effects. Removing a follower alone
        // leaves this class alive (its synchronizer owns the original slots).
        if let Some(handle) = self.surround_area.take() {
            output
                .commands
                .push(FormationCommand::DeleteSurroundArea { handle });
        }
        self.members = [None; 4];
        self.state = FormationState::Broken;
        Ok(output)
    }

    pub fn tick(
        &mut self,
        actors: &[FormationActor],
        frame: FormationFrame,
        random: &mut EngineRandom,
    ) -> io::Result<FormationOutput> {
        if !frame.sync.is_finite()
            || frame.sync < 0.0
            || frame.pause_timer.is_some_and(|timer| !timer.is_finite())
        {
            return Err(invalid("invalid native formation frame"));
        }
        let leader = *fact(actors, self.leader.actor)?;
        let mut output = FormationOutput::default();
        // Guard refunds four points per new guarded contact before the common
        // manager runs, including a zero-damage contact.
        if self.id == 4 && self.state == FormationState::Active {
            for slot in 0..4 {
                if let Some(member) = self.members[slot]
                    && fact(actors, member.actor)?
                        .damage
                        .is_some_and(|hit| hit.time > self.seen[slot] && hit.kind == 1)
                {
                    self.carry += 4.0;
                }
            }
        }
        match self.state {
            FormationState::Summoning if self.summon_count == 0 => {
                self.state = FormationState::Ready
            }
            FormationState::Ready if !frame.battle_halting => {
                self.pause_active = true;
                output.commands.push(FormationCommand::DeleteShowingBanter);
                output.commands.push(FormationCommand::Pause {
                    leader: self.leader.actor,
                    active: true,
                });
                output.commands.push(FormationCommand::StartCutIn {
                    leader: self.leader,
                    effect_character: 4175,
                    motion: 5,
                    sub_animation: (self.id as u32).wrapping_add(11),
                    sound: 0x85,
                    voice: (self.leader.character == 1).then_some(
                        (self.id as u32)
                            .wrapping_add(27)
                            .wrapping_mul(10_000)
                            .wrapping_add(1),
                    ),
                });
                self.state = FormationState::CutIn;
            }
            FormationState::CutIn
                if !self.pause_active || frame.pause_timer.is_some_and(|timer| timer <= 0.0) =>
            {
                if self.pause_active {
                    output.commands.push(FormationCommand::Pause {
                        leader: self.leader.actor,
                        active: false,
                    });
                    self.pause_active = false;
                }
                let mut skills: Vec<(u8, u8)> = Vec::new();
                for slot in 0..4 {
                    if let Some(member) = self.members[slot] {
                        let actor = fact(actors, member.actor)?;
                        self.apply_member(actor, &mut output);
                        self.seen[slot] = actor.damage.map_or(0.0, |damage| damage.time);
                        if actor.skill != 0 {
                            if let Some((_, level)) =
                                skills.iter_mut().find(|(row, _)| *row == actor.skill)
                            {
                                *level = (*level).max(actor.skill_level);
                            } else {
                                skills.push((actor.skill, actor.skill_level));
                            }
                        }
                    }
                }
                for member in self.members.iter().flatten() {
                    output.commands.push(FormationCommand::ReplaceSkills {
                        actor: *member,
                        skills: skills.clone(),
                    });
                }
                self.started = true;
                self.state = FormationState::Active;
            }
            FormationState::Active => {
                for slot in 0..4 {
                    if let Some(member) = self.members[slot] {
                        let actor = fact(actors, member.actor)?;
                        if let Some(hit) = actor.damage
                            && hit.time > self.seen[slot]
                        {
                            // A new record is seen whether or not it took
                            // damage; only a damaging one costs.
                            self.seen[slot] = hit.time;
                            if hit.damage <= 0 {
                                continue;
                            }
                            let mut cost = if hit.kind == 1 {
                                if self.id == 4 { 0.0 } else { 1.0 }
                            } else {
                                2.0
                            };
                            let reduction = actor.intensify_link_max.min(100);
                            if reduction != 0 {
                                cost *= f32::from(100 - reduction) / 100.0;
                            }
                            self.carry -= cost;
                        }
                    }
                }
                if self.carry.abs() >= 1.0 {
                    let amount = self.carry.trunc();
                    self.carry -= amount;
                    output.commands.push(FormationCommand::AddVolty {
                        actor: self.leader.actor,
                        amount,
                    });
                    if f32::from(leader.volty) + amount <= 0.0 {
                        self.state = FormationState::Broken;
                        self.broken = true;
                    }
                }
                self.elapsed += frame.sync;
            }
            _ => {}
        }
        // The common tail runs in every state, including positioning/cut-in.
        for member in self.members.iter().flatten() {
            if fact(actors, member.actor)?.ailment != 0 {
                self.state = FormationState::Broken;
                self.broken = true;
                break;
            }
        }
        if leader.volty == 0 {
            self.state = FormationState::Broken;
            self.broken = true;
        }
        if self.state == FormationState::Active {
            self.tick_special(actors, frame, random, &mut output)?;
        }
        Ok(output)
    }

    /// The besiege test: the target stands on no member edge's positive
    /// side (p0-p1-p3-p2 for four members, p0-p1-p2 otherwise). An absent
    /// member's point is zero, the root-less default.
    fn target_besieged(
        &self,
        actors: &[FormationActor],
        target: Option<ActorId>,
    ) -> io::Result<bool> {
        let Some(point) = target.and_then(|target| {
            actors
                .iter()
                .find(|actor| actor.identity.actor == target)
                .map(|actor| actor.position)
        }) else {
            return Ok(false);
        };
        let mut points = [[0.0f32; 3]; 4];
        for (slot, member) in self.members.iter().enumerate() {
            if let Some(member) = member {
                points[slot] = fact(actors, member.actor)?.position;
            }
        }
        let edges: &[(usize, usize)] = if self.member_count() == 4 {
            &[(0, 1), (1, 3), (3, 2), (2, 0)]
        } else {
            &[(0, 1), (1, 2), (2, 0)]
        };
        Ok(edges
            .iter()
            .all(|&(from, to)| point_line_side(points[from], points[to], point) <= 0))
    }

    fn tick_special(
        &mut self,
        actors: &[FormationActor],
        frame: FormationFrame,
        random: &mut EngineRandom,
        output: &mut FormationOutput,
    ) -> io::Result<()> {
        let leader = fact(actors, self.leader.actor)?;
        match self.id {
            2 => {
                // Surround stores the besiege test every active frame;
                // followers keep attacking only while it holds.
                self.surround_besiege = self.target_besieged(actors, frame.leader_target)?;
                let mut show = self.surround_besiege;
                for member in self.members.iter().flatten() {
                    if matches!(
                        fact(actors, member.actor)?.action_status,
                        3 | 4 | 13 | 14 | 15
                    ) {
                        show = false;
                    }
                }
                if show != self.surround_window {
                    for member in self.members.iter().flatten() {
                        output.commands.push(FormationCommand::SurroundWindow {
                            actor: member.actor,
                            active: show,
                        });
                    }
                    self.surround_window = show;
                }
            }
            3 => {
                if !matches!(leader.action_status, 13 | 15) {
                    self.line_shockwave = false;
                    self.line_attack_mask = 0;
                } else {
                    for slot in 1..4 {
                        if self.members[slot].is_none_or(|member| {
                            fact(actors, member.actor)
                                .is_ok_and(|actor| matches!(actor.action_status, 13..=15))
                        }) {
                            self.line_attack_mask |= 1 << slot;
                        }
                    }
                    if leader.last_attack_frame.is_some() && !self.line_shockwave {
                        self.line_shockwave = true;
                        if self.line_attack_mask & 14 == 14 {
                            let first = self.members[1].ok_or_else(|| {
                                invalid("native Line shockwave has no first member")
                            })?;
                            let last = self.members[3].or(self.members[2]).ok_or_else(|| {
                                invalid("native Line shockwave has no endpoint member")
                            })?;
                            let a = fact(actors, first.actor)?.position;
                            let b = fact(actors, last.actor)?.position;
                            let height = frame.ground_height.ok_or_else(|| {
                                invalid("Line shockwave requires source-backed terrain height")
                            })?;
                            // Line's shockwave: radius
                            // `sqrt.s` of the `sub.s` XZ deltas + 300; centre
                            // `add.s` then `mul.s` 0.5, Y = -85 + ground;
                            // cost 6 * (cvt(100 - min(save, 100)) / 100).
                            let dx = ee::sub(a[0], b[0]);
                            let dz = ee::sub(a[2], b[2]);
                            output.commands.push(FormationCommand::Shockwave {
                                leader: self.leader.actor,
                                position: [
                                    ee::mul(ee::add(a[0], b[0]), 0.5),
                                    ee::add(-85.0, height),
                                    ee::mul(ee::add(a[2], b[2]), 0.5),
                                ],
                                radius: ee::add(
                                    ee::sqrt(ee::add(ee::mul(dx, dx), ee::mul(dz, dz))),
                                    300.0,
                                ),
                                attack_type: 2,
                                sub_type: 1,
                                cost: ee::mul(
                                    6.0,
                                    ee::div(f32::from(100 - leader.save_volty.min(100)), 100.0),
                                ),
                            });
                        }
                    }
                }
                self.clear_displacement(output, false);
            }
            4 => {
                let guarding = leader.action_status == 5;
                if guarding != self.guard_barrier {
                    output.commands.push(FormationCommand::GuardBarrier {
                        actor: self.leader.actor,
                        active: guarding,
                    });
                    self.guard_barrier = guarding;
                }
                if let Some(radius) = leader.collision_radius {
                    let step = 10.0 * frame.sync;
                    let target = 220.0;
                    let radius = if (radius - target).abs() < step {
                        target
                    } else if radius < target {
                        radius + step
                    } else if radius > target {
                        radius - step
                    } else {
                        radius
                    };
                    output.commands.push(FormationCommand::CollisionRadius {
                        actor: self.leader.actor,
                        radius,
                    });
                }
                self.clear_displacement(output, false);
                if self.members.iter().flatten().any(|member| {
                    fact(actors, member.actor).is_ok_and(|actor| actor.action_status == 7)
                }) {
                    self.state = FormationState::Broken;
                    self.broken = true;
                }
            }
            5 => {
                let ready = (0..4).all(|slot| {
                    self.members[slot].is_none_or(|member| {
                        self.circle_ready[slot]
                            && fact(actors, member.actor).is_ok_and(|actor| {
                                !actor.model_motion_running && actor.action_status == 1
                            })
                    })
                });
                if ready {
                    self.circle_cure_timer -= frame.sync;
                    if self.circle_cure_timer <= 0.0 {
                        for member in self.members.iter().flatten() {
                            let actor = fact(actors, member.actor)?;
                            if (actor.hp as u32) < (actor.hp_max as u32) {
                                output.commands.push(FormationCommand::CureHp {
                                    actor: member.actor,
                                    amount: random.draw_modulo(10) as i32 + 1,
                                });
                            }
                        }
                        self.circle_cure_timer = 30.0;
                    }
                    if !self.circle_was_ready && self.circle_effect_timer <= 0.0 {
                        for member in self.members.iter().flatten() {
                            output.commands.push(FormationCommand::CurePresentation {
                                actor: member.actor,
                            });
                        }
                        self.circle_effect_timer = 60.0;
                    }
                } else {
                    self.circle_cure_timer = 30.0;
                }
                self.circle_was_ready = ready;
                if self.circle_effect_timer > 0.0 {
                    self.circle_effect_timer -= frame.sync;
                }
            }
            8 => self.clear_displacement(output, true),
            _ => {}
        }
        Ok(())
    }

    fn clear_displacement(&self, output: &mut FormationOutput, leader_only: bool) {
        for (slot, member) in self.members.iter().enumerate() {
            if leader_only && slot != 0 {
                break;
            }
            if let Some(member) = member {
                output
                    .commands
                    .push(FormationCommand::ClearAttackDisplacement {
                        actor: member.actor,
                    });
            }
        }
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.id as u32);
        fold_actor(self.leader, fold);
        for slot in 0..4 {
            fold(u32::from(self.members[slot].is_some()));
            if let Some(actor) = self.members[slot] {
                fold_actor(actor, fold);
            }
            fold(self.previous_controls[slot].unwrap_or(u32::MAX));
            fold(self.seen[slot].to_bits());
        }
        fold(self.state as u32);
        fold(u32::from(self.summon_count));
        fold(u32::from(self.started));
        fold(u32::from(self.broken));
        fold(u32::from(self.pause_active));
        fold(self.elapsed.to_bits());
        fold(self.carry.to_bits());
        fold(self.leader_start_yaw.to_bits());
        for flag in [
            self.wave_moving,
            self.rush_active,
            self.spin_active,
            self.circle_was_ready,
            self.surround_besiege,
            self.surround_window,
            self.line_shockwave,
            self.guard_barrier,
        ] {
            fold(u32::from(flag));
        }
        for flag in self.wave_effects.into_iter().chain(self.circle_ready) {
            fold(u32::from(flag));
        }
        fold(self.circle_cure_timer.to_bits());
        fold(self.circle_effect_timer.to_bits());
        fold(u32::from(self.line_attack_mask));
        fold(u32::from(self.surround_area.is_some()));
        fold(self.surround_area.unwrap_or(0));
        fold(u32::from(self.guard_original_radius.is_some()));
        fold(self.guard_original_radius.unwrap_or(0.0).to_bits());
        self.actions.fold_digest(fold);
    }
}

fn fold_actor(actor: EffectActor, fold: &mut impl FnMut(u32)) {
    fold(u32::from(actor.actor.index));
    fold(actor.actor.generation);
    fold(actor.character);
    fold(actor.instance);
}

impl FormationController {
    pub fn manager(&self, leader: ActorId) -> Option<&FormationManager> {
        self.managers
            .iter()
            .find(|manager| manager.leader.actor == leader)
    }
    pub fn manager_mut(&mut self, leader: ActorId) -> Option<&mut FormationManager> {
        self.managers
            .iter_mut()
            .find(|manager| manager.leader.actor == leader)
    }

    pub fn start(
        &mut self,
        id: i32,
        leader: ActorId,
        actors: &[FormationActor],
        flags: &EventFlags,
    ) -> io::Result<FormationOutput> {
        let leader_fact = *fact(actors, leader)?;
        let existing = self
            .managers
            .iter()
            .position(|manager| manager.leader.actor == leader);
        let allowed = existing.is_none_or(|index| self.managers[index].can_finish());
        let Some(members) = eligible_members(id, &leader_fact, actors, flags, allowed)? else {
            return Ok(FormationOutput::default());
        };
        let mut output = FormationOutput {
            accepted: true,
            commands: Vec::new(),
        };
        if let Some(index) = existing {
            output
                .commands
                .extend(self.managers[index].delete(id != 0, actors)?.commands);
            self.managers.remove(index);
        }
        if id <= 0 {
            return Ok(output);
        }
        let mut manager = FormationManager {
            id,
            leader: leader_fact.identity,
            members: [Some(leader_fact.identity), None, None, None],
            previous_controls: [None; 4],
            state: FormationState::Summoning,
            summon_count: 0,
            started: false,
            broken: false,
            pause_active: false,
            elapsed: 0.0,
            carry: 0.0,
            seen: [0.0; 4],
            leader_start_yaw: leader_fact.yaw,
            wave_moving: false,
            rush_active: false,
            spin_active: false,
            wave_effects: [false; 4],
            circle_ready: [false; 4],
            circle_was_ready: false,
            circle_cure_timer: 30.0,
            circle_effect_timer: 0.0,
            surround_besiege: false,
            surround_window: false,
            surround_area: None,
            line_shockwave: false,
            line_attack_mask: 0,
            guard_barrier: false,
            guard_original_radius: leader_fact.collision_radius,
            actions: super::formation_actions::FormationActionState::default(),
        };
        let mut any = false;
        for (identity, slot) in members {
            if identity.actor == leader {
                continue;
            }
            let actor = fact(actors, identity.actor)?;
            let previous = if actor.control_id == CONTROL_FORMATION {
                actor.previous_control
            } else {
                Some(actor.control_id)
            };
            if actor.control_id != CONTROL_FORMATION && !actor.control_locked {
                output.commands.push(FormationCommand::Control {
                    actor: identity.actor,
                    id: CONTROL_FORMATION,
                    previous,
                });
            }
            output.commands.push(FormationCommand::InitControl {
                actor: identity.actor,
                leader,
                slot,
            });
            if actor.formation_init_result < 0
                || slot == 0
                || manager.members[usize::from(slot)].is_some()
            {
                if !actor.control_locked {
                    output.commands.push(FormationCommand::Control {
                        actor: identity.actor,
                        id: actor.control_id,
                        previous: None,
                    });
                }
                continue;
            }
            manager.members[usize::from(slot)] = Some(identity);
            manager.previous_controls[usize::from(slot)] = previous;
            any = true;
            output.commands.push(FormationCommand::MemberAssigned {
                actor: identity.actor,
                leader,
                slot,
                assigned: true,
            });
        }
        if !any {
            output.accepted = false;
            output
                .commands
                .extend(manager.delete(true, actors)?.commands);
            return Ok(output);
        }
        output.commands.push(FormationCommand::MemberAssigned {
            actor: leader,
            leader,
            slot: 0,
            assigned: true,
        });
        // Start is called only after a follower was added. Start visits
        // slots 0..3, independently of the order they were added in.
        for member in manager.members.iter().flatten() {
            output
                .commands
                .push(FormationCommand::MemberInitialization {
                    actor: member.actor,
                    active: true,
                });
        }
        self.managers.push(manager);
        Ok(output)
    }

    pub fn retained_bytes(&self) -> usize {
        self.managers.capacity() * size_of::<FormationManager>()
            + self
                .managers
                .iter()
                .map(|manager| manager.actions.retained_bytes())
                .sum::<usize>()
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.managers.len() as u32);
        for manager in &self.managers {
            manager.fold_digest(fold);
        }
    }
}

/// Affine move-box matrix stored in engine row-vector order. Geometry consumes
/// the model node transform actually sampled by the motion owner.
#[derive(Debug, Clone, Copy)]
pub struct FormationGeometry<'a> {
    pub manager: &'a FormationManager,
    pub actors: &'a [FormationActor],
    pub move_box: [[f32; 4]; 4],
    /// Wave's distance to the previous member's collision shortest point,
    /// supplied by the collision owner; None falls back to
    /// the centre distance.
    pub wave_distance: Option<f32>,
}

impl FormationGeometry<'_> {
    fn actor(&self, slot: usize) -> io::Result<&FormationActor> {
        let actor = self
            .manager
            .members
            .get(slot)
            .copied()
            .flatten()
            .ok_or_else(|| invalid("formation point references an absent native member"))?;
        fact(self.actors, actor.actor)
    }
    fn transform(&self, x: f32, z: f32) -> [f32; 3] {
        std::array::from_fn(|axis| {
            (x * self.move_box[0][axis] + z * self.move_box[2][axis]) + self.move_box[3][axis]
        })
    }
    fn cumulative_gap(&self, slot: usize) -> io::Result<f32> {
        let mut distance = self.actor(0)?.radius;
        for index in 1..slot {
            if let Some(member) = self.manager.members[index] {
                distance += 20.0 + 2.0 * fact(self.actors, member.actor)?.radius;
            }
        }
        Ok(distance + 20.0 + self.actor(slot)?.radius)
    }
    pub fn direction(&self, slot: u8) -> io::Result<f32> {
        if !(1..=3).contains(&slot) {
            return Err(invalid("formation navigator slot is outside 1..3"));
        }
        let index = usize::from(slot - 1);
        let base = if self.manager.id == 6 {
            self.manager.leader_start_yaw
        } else {
            self.actor(0)?.yaw
        };
        let angle = match self.manager.id {
            2 | 5 => [HALF_PI, -HALF_PI, PI][index],
            4 => [f32::from_bits(0xbf86_0a92), f32::from_bits(0x3f86_0a92), PI][index],
            6 => [HALF_PI, -HALF_PI, HALF_PI][index],
            9 => [-HALF_PI, HALF_PI, PI][index],
            _ => 0.0,
        };
        Ok(base + angle)
    }
    pub fn point(&self, slot: u8) -> io::Result<[f32; 3]> {
        if !(1..=3).contains(&slot) {
            return Err(invalid("formation navigator slot is outside 1..3"));
        }
        let slot = usize::from(slot);
        let actor = self.actor(slot)?;
        let leader = self.actor(0)?;
        let index = slot - 1;
        let point = match self.manager.id {
            2 => {
                let x = [
                    -f32::from_bits(0x43b0_c666),
                    f32::from_bits(0x43b0_c666),
                    0.0,
                ][index];
                let z = [
                    f32::from_bits(0x43b0_c666),
                    f32::from_bits(0x43b0_c666),
                    f32::from_bits(0x4430_c666),
                ][index];
                self.transform(x, z)
            }
            3 => {
                let distance = 20.0 + actor.radius + leader.radius;
                let x = match slot {
                    1 => -distance,
                    2 => distance,
                    _ => 20.0 + distance + 2.0 * self.actor(2)?.radius,
                };
                self.transform(x, 0.0)
            }
            4 => {
                let [cos, sin] = fast_sincos(self.direction(slot as u8)?);
                [
                    leader.position[0] + 200.0 * sin,
                    leader.position[1],
                    leader.position[2] + 200.0 * cos,
                ]
            }
            5 => {
                let x = [
                    -f32::from_bits(0x430d_6b85),
                    f32::from_bits(0x430d_6b85),
                    0.0,
                ][index];
                let z = [
                    f32::from_bits(0x430d_6b85),
                    f32::from_bits(0x430d_6b85),
                    f32::from_bits(0x438d_6b85),
                ][index];
                self.transform(x, z)
            }
            6 => {
                let d = self.cumulative_gap(slot)?;
                let [cos, sin] = fast_sincos(self.manager.leader_start_yaw);
                [
                    leader.position[0] - d * sin,
                    actor.position[1],
                    leader.position[2] - d * cos,
                ]
            }
            7 => {
                let first = self.actor(1)?;
                let z = -(leader.radius + 20.0 + first.radius);
                if slot == 3 {
                    self.transform(0.0, z)
                } else {
                    let length = 20.0 + actor.radius + first.radius;
                    let [cos, sin] = fast_sincos(if slot == 1 {
                        -f32::from_bits(0x4016_cbe4)
                    } else {
                        f32::from_bits(0x4016_cbe4)
                    });
                    self.transform(length * sin, z + length * cos)
                }
            }
            8 => {
                let x = if self.manager.member_count() == 4 {
                    if slot == 3 {
                        0.0
                    } else {
                        (20.0 + actor.radius + self.actor(3)?.radius)
                            * if slot == 1 { -1.0 } else { 1.0 }
                    }
                } else {
                    0.5 * (20.0 + self.actor(1)?.radius + self.actor(2)?.radius)
                        * if slot == 1 { -1.0 } else { 1.0 }
                };
                self.transform(x, 250.0)
            }
            9 => {
                let x = [
                    -f32::from_bits(0x430d_6b85),
                    f32::from_bits(0x430d_6b85),
                    0.0,
                ][index];
                let z = [
                    -f32::from_bits(0x430d_6b85),
                    -f32::from_bits(0x430d_6b85),
                    -f32::from_bits(0x438d_6b85),
                ][index];
                self.transform(x, z)
            }
            10 => self.transform([-200.0, 200.0, 0.0][index], -200.0),
            1 if !self.manager.wave_moving => self.transform(0.0, -self.cumulative_gap(slot)?),
            1 => {
                let previous = (0..slot)
                    .rev()
                    .find_map(|slot| self.manager.members[slot])
                    .ok_or_else(|| invalid("Wave has no previous member"))?;
                let previous = fact(self.actors, previous.actor)?;
                // Wave's regulation point: gap `add.s` 15 + (20 + own radius),
                // + previous radius; `placement_from` for the side;
                // `abs.s`/`c.lt.s` 3pi/4; `c.le.s` gap <= the distance.
                let gap = ee::add(ee::add(15.0, ee::add(20.0, actor.radius)), previous.radius);
                let dx = ee::sub(actor.position[0], previous.position[0]);
                let dz = ee::sub(actor.position[2], previous.position[2]);
                let placement = placement_from(actor.position, previous.position, previous.yaw);
                let front = ee::lt(
                    f32::from_bits(placement.to_bits() & 0x7fff_ffff),
                    f32::from_bits(0x4016_cbe4),
                );
                let distance = self
                    .wave_distance
                    .unwrap_or_else(|| ee::sqrt(ee::add(ee::mul(dx, dx), ee::mul(dz, dz))));
                let far = ee::le(gap, distance);
                if !front && !far {
                    actor.position
                } else if !front {
                    let [cos, sin] = fast_sincos(previous.yaw);
                    [
                        previous.position[0] - gap * sin,
                        actor.position[1],
                        previous.position[2] - gap * cos,
                    ]
                } else {
                    let angle = previous.yaw
                        + if placement < 0.0 {
                            -f32::from_bits(0x3f49_0fdb)
                        } else {
                            f32::from_bits(0x3f49_0fdb)
                        };
                    let [cos, sin] = fast_sincos(angle);
                    let a = [
                        previous.position[0] - gap * sin,
                        previous.position[2] - gap * cos,
                    ];
                    let b = [
                        previous.position[0] - (gap - 30.0) * sin,
                        previous.position[2] - (gap - 30.0) * cos,
                    ];
                    // The nearest point on the segment from b to a: behind b
                    // gives b, past a gives a.
                    let (start, end) = (b, a);
                    let length = ((start[0] - end[0]) * (start[0] - end[0])
                        + (start[1] - end[1]) * (start[1] - end[1]))
                        .sqrt();
                    let unit = [
                        (end[0] - start[0]) * (1.0 / length),
                        (end[1] - start[1]) * (1.0 / length),
                    ];
                    let t = (actor.position[0] - start[0]) * unit[0]
                        + (actor.position[2] - start[1]) * unit[1];
                    let nearest = if t < 0.0 {
                        start
                    } else {
                        let projected = [unit[0] * t + start[0], unit[1] * t + start[1]];
                        let reach = ((start[0] - projected[0]) * (start[0] - projected[0])
                            + (start[1] - projected[1]) * (start[1] - projected[1]))
                            .sqrt();
                        if length < reach { end } else { projected }
                    };
                    [nearest[0], actor.position[1], nearest[1]]
                }
            }
            _ => {
                return Err(invalid(
                    "base formation has no native regulation-point navigator",
                ));
            }
        };
        if point.iter().any(|value| !value.is_finite()) {
            return Err(invalid(
                "formation geometry produced non-finite coordinates",
            ));
        }
        Ok(point)
    }
}

/// The placement angle of `own` from `other`: atan2f of the `sub.s` deltas
/// own - other, fmodf both angles by 2pi (`add.s` 2pi below zero; the bearing
/// twice), d = bearing - yaw (yaw - bearing, negated, when negative), 2pi - d
/// above pi with the sign flipped.
pub(crate) fn placement_from(own: [f32; 3], other: [f32; 3], other_yaw: f32) -> f32 {
    use crate::world::fall_ground::{atan2f, fmodf};
    let tau = f32::from_bits(0x40c9_0fdb);
    let wrap = |angle: f32| {
        let value = fmodf(angle, tau);
        if ee::lt(value, 0.0) {
            ee::add(value, tau)
        } else {
            value
        }
    };
    let bearing = wrap(atan2f(ee::sub(own[0], other[0]), ee::sub(own[2], other[2])));
    let yaw = wrap(other_yaw);
    let bearing = wrap(bearing);
    let mut positive = true;
    let mut difference = ee::sub(bearing, yaw);
    if ee::lt(difference, 0.0) {
        difference = ee::sub(yaw, bearing);
        positive = false;
    }
    if ee::lt(PI, difference) {
        difference = ee::sub(tau, difference);
        positive = !positive;
    }
    if positive {
        difference
    } else {
        ee::neg(difference)
    }
}

pub fn dist_per_time(root_motion: Option<([f32; 3], f32)>) -> io::Result<f32> {
    let Some((delta, duration)) = root_motion else {
        return Ok(8.0);
    };
    // Distance per time: VU0 (x*x + y*y) + z*z, VSQRT,
    // `div.s` by the max frame with no test (a zero frame gives +/-Fmax).
    let rate = ee::div(crate::vu0::length([delta[0], delta[1], delta[2]]), duration);
    // The EE's exponent-255 +/-Fmax word stands as the host's finite maximum.
    Ok(if rate.to_bits() & 0x7f80_0000 == 0x7f80_0000 {
        f32::MAX.copysign(rate)
    } else {
        rate
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn actor(index: u16) -> FormationActor {
        FormationActor {
            identity: EffectActor {
                actor: ActorId {
                    index,
                    generation: 1,
                },
                character: u32::from(index) + 1,
                instance: 0,
            },
            team: 0,
            rank: if index == 0 { 1 } else { 0 },
            native_order: true,
            party_index: index as i16,
            ailment: 0,
            volty: 50,
            action_status: 1,
            control_id: 0x102,
            previous_control: None,
            control_locked: false,
            formation_init_result: 0,
            skill: if index < 2 { 1 } else { 2 },
            skill_level: index as u8 + 1,
            intensify_link: [0; 4],
            intensify_link_max: 0,
            save_volty: 0,
            damage: None,
            last_attack_frame: None,
            hp: 100,
            hp_max: 200,
            position: [0.0; 3],
            yaw: 0.0,
            radius: 30.0,
            collision_radius: Some(30.0),
            model_motion_running: false,
        }
    }
    fn flags(slots: [u8; 4], id: usize) -> EventFlags {
        let mut flags = EventFlags::from_words([0; 256]);
        for i in 0..4 {
            for bit in 0..3 {
                flags.set(SLOT_FLAGS[id - 1][i] + bit, slots[i] & (1 << bit) != 0);
            }
        }
        flags
    }
    fn setup(id: i32) -> (FormationManager, Vec<FormationActor>) {
        let actors = (0..4).map(actor).collect::<Vec<_>>();
        let mut controller = FormationController::default();
        assert!(
            controller
                .start(
                    id,
                    actors[0].identity.actor,
                    &actors,
                    &flags([0, 1, 2, 3], id as usize)
                )
                .unwrap()
                .accepted
        );
        (controller.managers.remove(0), actors)
    }
    fn frame() -> FormationFrame {
        FormationFrame {
            sync: 1.0,
            battle_halting: false,
            pause_timer: Some(0.0),
            ground_height: Some(0.0),
            leader_target: None,
        }
    }
    #[test]
    fn configured_slots_close_gaps_using_original_mask() {
        let actors = (0..4).map(actor).collect::<Vec<_>>();
        let eligible = eligible_members(1, &actors[0], &actors, &flags([0, 2, 3, 7], 1), true)
            .unwrap()
            .unwrap();
        assert_eq!(
            eligible.iter().map(|(_, slot)| *slot).collect::<Vec<_>>(),
            [0, 1, 2]
        );
        let mut leader = actors[0];
        leader.rank = 0;
        assert!(
            eligible_members(-1, &leader, &actors, &flags([0, 1, 2, 3], 1), false)
                .unwrap()
                .is_none()
        );
    }
    #[test]
    fn cutin_waits_for_actual_pause_and_shares_highest_skill_levels() {
        let (mut manager, actors) = setup(1);
        let mut random = EngineRandom::from_seed(1);
        manager.summon_started().unwrap();
        manager.tick(&actors, frame(), &mut random).unwrap();
        assert_eq!(manager.state, FormationState::Summoning);
        manager.summon_finished().unwrap();
        manager.tick(&actors, frame(), &mut random).unwrap();
        assert_eq!(manager.state, FormationState::Ready);
        let ready = manager.tick(&actors, frame(), &mut random).unwrap();
        assert_eq!(manager.state, FormationState::CutIn);
        // The ready link ends only the showing banter line.
        assert!(
            ready
                .commands
                .iter()
                .any(|command| matches!(command, FormationCommand::DeleteShowingBanter))
        );
        let mut paused = frame();
        paused.pause_timer = Some(f32::MAX);
        manager.tick(&actors, paused, &mut random).unwrap();
        assert!(!manager.started);
        let output = manager.tick(&actors, frame(), &mut random).unwrap();
        assert!(manager.started);
        assert_eq!(output.commands.iter().filter(|command|matches!(command,FormationCommand::ReplaceSkills {skills,..} if skills==&vec![(1,2),(2,4)])).count(),4);
    }
    #[test]
    fn upkeep_is_contact_driven_fractional_and_guard_refunds() {
        let (mut manager, mut actors) = setup(1);
        manager.state = FormationState::Active;
        manager.started = true;
        let mut random = EngineRandom::from_seed(1);
        manager.tick(&actors, frame(), &mut random).unwrap();
        assert_eq!(manager.carry, 0.0);
        actors[1].damage = Some(FormationDamage {
            time: 1.0,
            damage: 1,
            kind: 0,
        });
        actors[1].intensify_link_max = 75;
        assert!(
            !manager
                .tick(&actors, frame(), &mut random)
                .unwrap()
                .commands
                .iter()
                .any(|command| matches!(command, FormationCommand::AddVolty { .. }))
        );
        assert_eq!(manager.carry, -0.5);
        actors[1].damage.as_mut().unwrap().time = 2.0;
        let output = manager.tick(&actors, frame(), &mut random).unwrap();
        assert!(output.commands.contains(&FormationCommand::AddVolty {
            actor: manager.leader.actor,
            amount: -1.0
        }));
        let (mut guard, mut actors) = setup(4);
        guard.state = FormationState::Active;
        guard.started = true;
        actors[1].damage = Some(FormationDamage {
            time: 1.0,
            damage: 1,
            kind: 1,
        });
        let output = guard.tick(&actors, frame(), &mut random).unwrap();
        assert!(output.commands.contains(&FormationCommand::AddVolty {
            actor: guard.leader.actor,
            amount: 4.0
        }));
    }
    /// A guarded contact that took no damage is still a seen record, so the
    /// Guard link refunds it once, not on every later run.
    #[test]
    fn guard_refunds_a_zero_damage_contact_once() {
        let (mut guard, mut actors) = setup(4);
        guard.state = FormationState::Active;
        guard.started = true;
        let mut random = EngineRandom::from_seed(1);
        actors[1].damage = Some(FormationDamage {
            time: 1.0,
            damage: 0,
            kind: 1,
        });
        let output = guard.tick(&actors, frame(), &mut random).unwrap();
        assert!(output.commands.contains(&FormationCommand::AddVolty {
            actor: guard.leader.actor,
            amount: 4.0
        }));
        assert_eq!(guard.seen[1], 1.0);
        let output = guard.tick(&actors, frame(), &mut random).unwrap();
        assert!(
            !output
                .commands
                .iter()
                .any(|command| matches!(command, FormationCommand::AddVolty { .. }))
        );
        assert_eq!(guard.carry, 0.0);
    }
    #[test]
    fn ailment_breaks_during_positioning_and_guard_followers_keep_movement() {
        let (mut manager, mut actors) = setup(4);
        actors[1].ailment = 6;
        manager
            .tick(&actors, frame(), &mut EngineRandom::from_seed(1))
            .unwrap();
        assert_eq!(manager.state, FormationState::Broken);
        assert!(manager.broken);
        assert_eq!(member_rules(4, false).attack_not_move, 0);
        assert_eq!(
            member_effects(4, false),
            [(0xd058, 20), (0xd04c, 0), (0xd04d, 100)]
        );
    }
    #[test]
    fn surround_area_starts_after_cutin_and_survives_follower_removal() {
        let (mut manager, actors) = setup(2);
        let mut random = EngineRandom::from_seed(1);
        for _ in 0..2 {
            let output = manager.tick(&actors, frame(), &mut random).unwrap();
            assert!(
                !output
                    .commands
                    .iter()
                    .any(|command| matches!(command, FormationCommand::CreateSurroundArea { .. }))
            );
        }
        let output = manager.tick(&actors, frame(), &mut random).unwrap();
        let areas = output
            .commands
            .iter()
            .filter_map(|command| match command {
                FormationCommand::CreateSurroundArea {
                    actor,
                    leader,
                    members,
                } => Some((*actor, *leader, *members)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            areas,
            [(
                actors[0].identity.actor,
                manager.leader.actor,
                std::array::from_fn(|slot| Some(actors[slot].identity.actor))
            )]
        );
        manager.surround_area = Some(7);
        let output = manager
            .delete_member(actors[1].identity.actor, &actors)
            .unwrap();
        assert!(
            !output
                .commands
                .iter()
                .any(|command| matches!(command, FormationCommand::DeleteSurroundArea { .. }))
        );
        assert_eq!(manager.surround_area, Some(7));
        let output = manager.delete(true, &actors).unwrap();
        assert_eq!(
            output.commands.last(),
            Some(&FormationCommand::DeleteSurroundArea { handle: 7 })
        );
        assert_eq!(manager.surround_area, None);
    }
    #[test]
    fn source_start_initializes_populated_slots_before_any_member_effect() {
        let actors = (0..4).map(actor).collect::<Vec<_>>();
        let mut controller = FormationController::default();
        let output = controller
            .start(
                1,
                actors[0].identity.actor,
                &actors,
                &flags([0, 1, 2, 3], 1),
            )
            .unwrap();
        assert!(output.accepted);
        let first_initialization = output
            .commands
            .iter()
            .position(|command| {
                matches!(
                    command,
                    FormationCommand::MemberInitialization { active: true, .. }
                )
            })
            .unwrap();
        assert!(
            output.commands[..first_initialization]
                .iter()
                .any(|command| matches!(
                    command,
                    FormationCommand::MemberAssigned {
                        slot: 0,
                        assigned: true,
                        ..
                    }
                ))
        );
        assert_eq!(
            output.commands[first_initialization..],
            actors
                .iter()
                .map(|actor| FormationCommand::MemberInitialization {
                    actor: actor.identity.actor,
                    active: true
                })
                .collect::<Vec<_>>()
        );
        assert!(
            !output
                .commands
                .iter()
                .any(|command| matches!(command, FormationCommand::MemberRules { .. }))
        );
        assert_eq!(controller.managers[0].state, FormationState::Summoning);
        assert!(!controller.managers[0].started);
    }
    /// A follower that leaves on its own takes its slot with it and nothing
    /// more: Arrow and Square stand like the other links.
    #[test]
    fn a_follower_leaving_does_not_break_the_link() {
        for id in [1, 7, 9] {
            let (mut manager, actors) = setup(id);
            manager.state = FormationState::Active;
            manager.started = true;
            manager
                .delete_member(actors[1].identity.actor, &actors)
                .unwrap();
            assert_eq!(manager.members[1], None);
            assert_eq!(manager.state, FormationState::Active, "link {id}");
            assert!(!manager.broken, "link {id}");
        }
    }
    #[test]
    fn removal_clears_start_flags_even_before_cutin_and_after_member_effects() {
        for started in [false, true] {
            let (mut manager, actors) = setup(1);
            manager.started = started;
            let follower = actors[1].identity.actor;
            let output = manager.delete_member(follower, &actors).unwrap();
            let clear = output
                .commands
                .iter()
                .position(|command| {
                    *command
                        == FormationCommand::MemberInitialization {
                            actor: follower,
                            active: false,
                        }
                })
                .unwrap();
            let unassign = output
                .commands
                .iter()
                .position(|command| {
                    matches!(
                        command,
                        FormationCommand::MemberAssigned {
                            assigned: false,
                            ..
                        }
                    )
                })
                .unwrap();
            assert!(clear < unassign);
            assert_eq!(
                output
                    .commands
                    .iter()
                    .filter(|command| matches!(command, FormationCommand::MemberRules { .. }))
                    .count(),
                usize::from(started)
            );
            let output = manager.delete(true, &actors).unwrap();
            assert_eq!(
                output
                    .commands
                    .iter()
                    .filter_map(|command| match command {
                        FormationCommand::MemberInitialization {
                            actor,
                            active: false,
                        } => Some(*actor),
                        _ => None,
                    })
                    .collect::<Vec<_>>(),
                [
                    actors[0].identity.actor,
                    actors[2].identity.actor,
                    actors[3].identity.actor
                ]
            );
        }
    }
    #[test]
    fn default_pacing_and_source_root_motion_are_distinct() {
        assert_eq!(dist_per_time(None).unwrap(), 8.0);
        assert_eq!(dist_per_time(Some(([3.0, 0.0, 4.0], 2.0))).unwrap(), 2.5);
        // `div.s` divides even a zero frame: no refusal.
        assert!(
            dist_per_time(Some(([3.0, 0.0, 4.0], 0.0)))
                .unwrap()
                .is_finite()
        );
    }
}

#[cfg(test)]
mod placement_tests {
    use super::*;

    #[test]
    fn placement_from_is_signed_and_folds_like_the_navigator_utility() {
        // Own due +X of a +Z-facing other is +pi/2.
        // Due -X the bearing wraps to 3pi/2, so d = 3pi/2 > pi folds to
        // 2pi - d with the sign flipped: -pi/2.
        let east = placement_from([10.0, 0.0, 0.0], [0.0; 3], 0.0);
        let west = placement_from([-10.0, 0.0, 0.0], [0.0; 3], 0.0);
        assert!((east - HALF_PI).abs() < 1e-5);
        assert!((west + HALF_PI).abs() < 1e-5);
        // Bearing pi/2 against yaw 3pi/4: d < 0 takes yaw - bearing, negated.
        let behind = placement_from([10.0, 0.0, 0.0], [0.0; 3], 1.5 * HALF_PI);
        assert!((behind + 0.5 * HALF_PI).abs() < 1e-5);
    }
}
