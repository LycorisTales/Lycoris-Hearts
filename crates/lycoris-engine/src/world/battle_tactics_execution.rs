//! Battle action startup, tactics reception, histories and effect delivery.
use super::battle_formation::BattleFormationRuntime;
use super::*;
use crate::{
    combat::{action::ActionEffect, effects::EffectRequest, tactics::*},
    interpreter::Interpreter,
    rng::EngineRandom,
};
use lycoris_formats::{
    apc::ApcLimits,
    battle_sets::{BattleSetFile, BattleSetKind, TacticsMetadata},
};

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn tactics_file(world: &World) -> io::Result<BattleSetFile> {
    BattleSetFile::parse(
        &world.battle_effect_tables()?.tactics,
        BattleSetKind::Tactics,
        ApcLimits::default(),
    )
}

/// The same-team sieve over every battle character, walked in slot order (one
/// entry per character slot). A neutral (team 15) owner is sieved by its
/// character class and keeps only itself. Otherwise every same-team character
/// is kept; argument -1 (`exclude_owner`) drops the owner.
pub(super) fn same_team_sieve(
    characters: &[crate::combat::character::BattleCharacter],
    owner: ActorId,
    team: u8,
    exclude_owner: bool,
) -> Vec<ActorId> {
    let mut kept: Vec<ActorId> = characters
        .iter()
        .filter(|character| {
            if team == 0xf {
                character.actor == owner
            } else {
                character.team == team && !(exclude_owner && character.actor == owner)
            }
        })
        .map(|character| character.actor)
        .collect();
    kept.sort_by_key(|actor| actor.index);
    kept
}

#[cfg(test)]
mod same_team_sieve_tests {
    use super::*;
    use crate::combat::{
        action::ActionState,
        character::{BattleCharacter, CharacterParameters},
        setup::{BattleOrder, OrderFlags},
    };

    fn character(index: u16, team: u8) -> io::Result<BattleCharacter> {
        let mut character = BattleCharacter::new(
            ActorId {
                index,
                generation: 1,
            },
            BattleOrder {
                character: 2000 + u32::from(index),
                instance: 0,
                stand: 0,
                placement_a: 0,
                placement_b: 0,
                placement_c: 0,
                flags: OrderFlags(0),
            },
            CharacterParameters::default(),
            ActionState::new(false, [0xff; 5], 0),
        )?;
        character.team = team;
        Ok(character)
    }

    #[test]
    fn same_team_sieve_keeps_only_a_neutral_owner() -> io::Result<()> {
        let characters = vec![character(1, 0xf)?, character(2, 0xf)?, character(3, 1)?];
        let owner = characters[0].actor;
        // Team 15 sieves by the owner's class, even for argument -2.
        assert_eq!(same_team_sieve(&characters, owner, 0xf, false), vec![owner]);
        // Argument -2 keeps the owner; -1 drops it.
        let ally = characters[2].actor;
        assert_eq!(same_team_sieve(&characters, ally, 1, false), vec![ally]);
        assert!(same_team_sieve(&characters, ally, 1, true).is_empty());
        Ok(())
    }
}

#[cfg(test)]
mod receiver_tests {
    use super::*;
    use crate::{
        combat::{
            action::ActionState,
            assets::BattleSourceTables,
            character::{BattleCharacter, CharacterParameters},
            parameters::BattleParameters,
            setup::{BattleOrder, OrderFlags},
        },
        game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
    };
    use lycoris_core::GameBuild;
    use std::sync::Arc;

    #[test]
    fn receiver_forbids_set_type_bits_and_inserts_clear_type_histories() -> io::Result<()> {
        let sender = ActorId {
            index: 1,
            generation: 1,
        };
        let recipient = ActorId {
            index: 2,
            generation: 1,
        };
        let items: Arc<[u8]> = Arc::from(vec![0; ITEM_PARAMETER_BYTES]);
        let mut seed = SessionSeed::blank(GameBuild::Usa, "tactics-types".into(), items.clone())?;
        let person = seed.ready_mut().unwrap().state.people.get_mut(2).unwrap();
        for offset in [0, 4, 12] {
            person.prefix_mut()[offset..offset + 4].copy_from_slice(&100i32.to_le_bytes());
        }
        let order = BattleOrder {
            character: 2,
            instance: 0,
            stand: 0,
            placement_a: 0,
            placement_b: 0,
            placement_c: 0,
            flags: OrderFlags(0),
        };
        let tables = BattleSourceTables {
            item_parameters: items,
            ..Default::default()
        };
        let parameters = BattleParameters::initialize(order, Some(person), &tables)?;
        let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
        world.battle.characters.push(BattleCharacter::new(
            recipient,
            order,
            CharacterParameters {
                hp: 100,
                hp_max: 100,
                ..Default::default()
            },
            ActionState::new(false, [0xff; 5], 1),
        )?);
        world.battle.parameters.insert(recipient, parameters);
        let mut plugins = super::super::battle_actors::BattlePlugins::default();
        plugins.ids[3] = 0x401;
        world.battle.plugins.insert(recipient, plugins);
        world
            .battle
            .progression
            .tactics_acceptance
            .insert(recipient, (true, Some(1 << 27)));

        // The CureHP100% tactic 27 has flags 0 and lifetime 0. Its implicit
        // 0x400 excludes type 10; ordinary people have type 0. The raw type
        // byte selects its bit with a five-bit shift (`sllv`).
        for (personal_type, flags, expected) in
            [(0, 0, 0), (10, 0, -4), (1, 2, -4), (2, 2, 0), (32, 1, -4)]
        {
            world.battle.parameters.get_mut(&recipient).unwrap().life[0x74] = personal_type;
            world
                .battle
                .progression
                .tactics_users
                .insert(recipient, TacticsUser::default());
            let metadata = TacticsMetadata {
                cost: 1,
                value_11: 1,
                value_12: 0,
                value_13: 0,
                lifetime_seconds: 0,
                flags,
            };
            assert_eq!(
                world.battle_receive_tactics(
                    &mut NoAssets,
                    sender,
                    recipient,
                    27,
                    None,
                    metadata
                )?,
                expected
            );
            let histories = &world.battle.progression.tactics_users[&recipient].temporary;
            if expected == 0 {
                assert_eq!(histories.len(), 1);
                assert_eq!(histories[0].order.id, 27);
                assert_eq!(histories[0].order.sender, sender);
                assert!(matches!(histories[0].kind, TacticsHistoryKind::Once));
            } else {
                assert!(
                    histories.is_empty(),
                    "forbidden types must not allocate a history"
                );
            }
        }
        // Class admission still precedes even a self order's type checks.
        world.battle.plugins.get_mut(&recipient).unwrap().ids[3] = 0x402;
        assert_eq!(
            world.battle_receive_tactics(
                &mut NoAssets,
                recipient,
                recipient,
                27,
                None,
                TacticsMetadata {
                    cost: 1,
                    value_11: 1,
                    value_12: 0,
                    value_13: 0,
                    lifetime_seconds: 0,
                    flags: 0
                }
            )?,
            -1
        );
        Ok(())
    }
}

pub(super) struct BattleTacticsHost<'a> {
    world: &'a mut World,
    assets: Option<&'a mut dyn EventAssets>,
}
impl World {
    /// What the tactics history reads of one battle character. The role is
    /// the live leader flag, not the order the character spawned with.
    pub(super) fn battle_tactics_actor(&self, id: ActorId) -> Option<TacticsActorFacts> {
        let c = self.battle.character(id)?;
        Some(TacticsActorFacts {
            live: c.live(),
            team: c.team,
            role: u8::from(c.leader),
            controlled_hero: c.controlled_hero,
            hp_percent: c.hp_percent(),
            ailment: c.ailment,
            support_count: Some(c.damage_serial),
            position: c.position,
        })
    }
}
impl TacticsHost for BattleTacticsHost<'_> {
    fn actor(&self, id: ActorId) -> Option<TacticsActorFacts> {
        self.world.battle_tactics_actor(id)
    }
    fn other_team_characters(&self, id: ActorId) -> Vec<ActorId> {
        let Some(owner) = self.world.battle.character(id) else {
            return Vec::new();
        };
        self.world
            .battle
            .characters
            .iter()
            .filter(|c| c.team != owner.team && !c.effect)
            .map(|c| c.actor)
            .collect()
    }
    fn closest_point(&mut self, id: ActorId, point: [f32; 3]) -> io::Result<[f32; 3]> {
        let assets = self
            .assets
            .as_deref_mut()
            .ok_or_else(|| invalid("tactics geometry needs the prepared asset owner"))?;
        self.world
            .battle_shortest_point(assets, id, point, 0x20)
            .map(|answer| answer.0)
    }
    fn breach_investigator(&mut self, id: ActorId) -> io::Result<Option<bool>> {
        let character = self
            .world
            .battle
            .character_mut(id)
            .ok_or_else(|| invalid("tactics breach actor absent"))?;
        Ok(Some(*character.tactics_breach.get_or_insert(false)))
    }
    fn execute(&mut self, command: TacticsCommand) -> io::Result<()> {
        match command {
            TacticsCommand::AbortEffectGroup { actor, group } => {
                let output = self.world.battle_abort_special_effect_group(
                    actor,
                    group,
                    self.world
                        .battle
                        .plugins
                        .get(&actor)
                        .is_some_and(|p| p.attached),
                )?;
                self.world
                    .battle_apply_effect_output_with_random(output, None)?;
            }
            TacticsCommand::ThinkChanged { actor, order } => {
                self.world.battle_ai_tactics_received(actor);
                if let Some(order) = order {
                    let sender = self
                        .world
                        .battle
                        .character(actor)
                        .map_or(actor, |c| c.actor);
                    self.world.battle.progression.tactics.insert(
                        actor,
                        super::battle_effects::BattleTactic {
                            id: order.id,
                            sender,
                            recipient: Some(actor),
                            target: order.target,
                            once: false,
                            eternal: true,
                        },
                    );
                } else {
                    self.world.battle.progression.tactics.remove(&actor);
                }
            }
            TacticsCommand::ResetBreachInvestigator { actor } => {
                if let Some(breached) = self
                    .world
                    .battle
                    .character_mut(actor)
                    .and_then(|c| c.tactics_breach.as_mut())
                {
                    *breached = false;
                }
            }
            TacticsCommand::DeleteBreachInvestigator { actor } => {
                if let Some(character) = self.world.battle.character_mut(actor) {
                    character.tactics_breach = None;
                }
            }
            TacticsCommand::BreachLine { actor } => {
                let team = self
                    .world
                    .battle
                    .character(actor)
                    .ok_or_else(|| invalid("tactics breach owner absent"))?
                    .team;
                if let Some(leader) = self
                    .world
                    .battle
                    .characters
                    .iter()
                    .find(|c| c.actor != actor && c.team == team && c.leader && !c.effect)
                {
                    self.world
                        .battle
                        .plugins
                        .get_mut(&leader.actor)
                        .ok_or_else(|| invalid("tactics breach leader plugin absent"))?
                        .pending_conversations
                        .push(0xc9);
                }
            }
        }
        Ok(())
    }
}

impl World {
    /// The standard and shot parameter plugins keep the new leader's own
    /// status parameter in their separate leader-status slot. Attack-select
    /// info remains actor-owned.
    #[cfg(test)]
    pub(crate) fn battle_parameter_leader_changed(
        &mut self,
        _assets: &mut dyn EventAssets,
        actor: ActorId,
        leader: ActorId,
        _random: &mut EngineRandom,
    ) -> io::Result<()> {
        self.battle_parameter_leader_changed_value(actor, leader)
    }
    fn battle_parameter_leader_changed_value(
        &mut self,
        actor: ActorId,
        leader: ActorId,
    ) -> io::Result<()> {
        if !self
            .battle
            .plugins
            .get(&actor)
            .is_some_and(|plugin| matches!(plugin.ids[3], 0x401 | 0x402))
        {
            // The base parameter plugin (0x400) ignores a leader change.
            return Ok(());
        }
        if !self.battle.parameters.contains_key(&leader) {
            return Err(invalid("new leader native StatusParameter is absent"));
        }
        let status = self.battle_own_status_owner(leader)?;
        let own = self.battle_own_status_owner(actor)?;
        self.battle
            .plugins
            .get_mut(&actor)
            .ok_or_else(|| invalid("LeaderChanged parameter owner absent"))?
            .leader_status_owner = (status != own).then_some(status);
        self.battle_sync_shared_volty()
    }

    /// Changes the flag, retires the previous leader's formation, then
    /// notifies every same-team parameter plugin in physical pool order.
    pub(crate) fn battle_change_leader_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut Interpreter>,
        actor: ActorId,
        enabled: bool,
    ) -> io::Result<()> {
        let subject = self
            .battle
            .character(actor)
            .ok_or_else(|| invalid("ChangeLeader actor absent"))?;
        if subject.leader == enabled {
            return Ok(());
        }
        let team = subject.team;
        let mut same_team = self
            .battle
            .characters
            .iter()
            .filter(|character| {
                character.actor != actor && character.team == team && !character.effect
            })
            .collect::<Vec<_>>();
        same_team.sort_by_key(|character| character.actor.index);
        let (leader, old_leader) = if team == 0xf {
            (actor, None)
        } else if enabled {
            (
                actor,
                same_team
                    .iter()
                    .find(|character| character.leader)
                    .map(|character| character.actor),
            )
        } else {
            let Some(replacement) = same_team
                .iter()
                .find(|character| character.attach_status == 4)
            else {
                return Ok(());
            };
            (replacement.actor, Some(actor))
        };
        let old_formation = old_leader.filter(|old| {
            self.battle
                .formations
                .managers
                .iter()
                .any(|manager| manager.leader.actor == *old)
        });
        if old_formation.is_some() && interpreter.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "ChangeLeader formation cleanup requires the live script owner",
            ));
        }
        self.battle
            .character_mut(leader)
            .ok_or_else(|| invalid("new leader retired during ChangeLeader"))?
            .leader = true;
        if let Some(old) = old_leader {
            if old_formation.is_some() {
                self.battle_end_formation_with_scripts(
                    assets,
                    old,
                    false,
                    interpreter.ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::Unsupported,
                            "ChangeLeader formation cleanup requires the live script owner",
                        )
                    })?,
                )?;
            }
            self.battle
                .character_mut(old)
                .ok_or_else(|| invalid("former leader retired during ChangeLeader"))?
                .leader = false;
        }
        // The same-team sieve (-2) keeps the subject too; a neutral subject
        // sieves to itself by class, so it is still notified with itself as
        // the new leader.
        for recipient in same_team_sieve(&self.battle.characters, actor, team, false) {
            self.battle_parameter_leader_changed_value(recipient, leader)?;
        }
        Ok(())
    }

    pub(super) fn battle_set_tactics_acceptance(
        &mut self,
        actor: ActorId,
        enabled: bool,
        mask: Option<u32>,
    ) -> io::Result<()> {
        if self.battle.character(actor).is_none() {
            return Err(invalid("tactics acceptance actor absent"));
        }
        if enabled && mask.is_none() {
            return Err(invalid(
                "enabled native tactics target has an unqualified acceptance mask",
            ));
        }
        self.battle
            .progression
            .tactics_acceptance
            .insert(actor, (enabled, mask));
        Ok(())
    }
    pub(super) fn battle_start_tactics(
        &mut self,
        assets: &mut dyn EventAssets,
        sender: ActorId,
        id: u8,
        recipient: Option<ActorId>,
        target: Option<ActorId>,
        random: &mut EngineRandom,
    ) -> io::Result<bool> {
        let file = tactics_file(self)?;
        let cost = file
            .tactics_metadata(u16::from(id))
            .ok_or_else(|| invalid("tactics ID has no prepared APT metadata"))?
            .cost;
        let someone = self
            .battle
            .characters
            .iter()
            .any(|c| c.actor != sender && c.action.tactic.is_some());
        let result = self.dispatch_battle_action(assets, sender, random, |character, _, _| {
            character.action.start_tactics(
                id,
                recipient,
                target,
                cost,
                someone,
                character.action_parameters(),
            )
        });
        match result {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(false),
            Err(e) => Err(e),
        }
    }
    pub(super) fn battle_send_tactics(
        &mut self,
        assets: &mut dyn EventAssets,
        sender: ActorId,
        recipient: Option<ActorId>,
        id: u8,
        target: Option<ActorId>,
        random: &mut EngineRandom,
    ) -> io::Result<bool> {
        self.battle_start_tactics(assets, sender, id, recipient, target, random)
    }
    pub(super) fn battle_remove_tactics(&mut self, actor: ActorId, id: u32) -> io::Result<()> {
        self.battle_delete_tactics(actor, id as i32)
    }
    pub(super) fn battle_delete_tactics(
        &mut self,
        actor: ActorId,
        selector: i32,
    ) -> io::Result<()> {
        if !self
            .battle
            .plugins
            .get(&actor)
            .is_some_and(|plugin| plugin.ids[3] == 0x401)
        {
            return Ok(()); // Base and shot plugins ignore a tactics delete.
        }
        self.battle_delete_owned_tactics(actor, selector)
    }
    /// D6 may address a cached parameter object instead of its group's active
    /// object. The selected class, not the current getter view, owns this call.
    pub(crate) fn battle_delete_selected_tactics(
        &mut self,
        actor: ActorId,
        selected: u16,
        selector: i32,
    ) -> io::Result<()> {
        if selected != 0x401
            || !self.battle.plugins.get(&actor).is_some_and(|plugin| {
                plugin.ids[3] == selected || plugin.retained_parameters.contains_key(&selected)
            })
        {
            return Ok(());
        }
        self.battle_delete_owned_tactics(actor, selector)
    }
    /// Actual Standard-object destruction disposes its histories even when
    /// another cached class is active on the character being retired.
    pub(super) fn battle_delete_owned_tactics(
        &mut self,
        actor: ActorId,
        selector: i32,
    ) -> io::Result<()> {
        let permanent = if selector < 0 {
            false
        } else {
            let id = u16::try_from(selector)
                .map_err(|_| invalid("native tactics selector addresses beyond prepared APT"))?;
            tactics_file(self)?
                .tactics_metadata(id)
                .ok_or_else(|| invalid("tactics selector has no prepared APT metadata"))?
                .lifetime_frames()
                == f32::MAX
        };
        let Some(mut user) = self.battle.progression.tactics_users.remove(&actor) else {
            return Ok(());
        };
        let result = user.delete(
            actor,
            selector,
            permanent,
            &mut BattleTacticsHost {
                world: self,
                assets: None,
            },
        );
        self.battle.progression.tactics_users.insert(actor, user);
        result
    }
    pub(super) fn battle_active_tactics(
        &self,
        actor: ActorId,
        group: u8,
    ) -> Option<TacticsOrderKey> {
        if !self
            .battle
            .plugins
            .get(&actor)
            .is_some_and(|plugin| plugin.ids[3] == 0x401)
        {
            // Base400 and Shot402 return null from history virtuals. Their
            // cached Standard object retains its histories independently.
            return None;
        }
        let user = self.battle.progression.tactics_users.get(&actor)?;
        match group {
            0 => user.active_think(),
            1 => user.active_permanent().map(|h| TacticsOrderKey {
                id: h.order.id,
                target: h.order.target,
            }),
            2 => user.active_temporary().map(|h| TacticsOrderKey {
                id: h.order.id,
                target: h.order.target,
            }),
            _ => None,
        }
    }
    fn battle_receive_tactics(
        &mut self,
        assets: &mut dyn EventAssets,
        sender: ActorId,
        recipient: ActorId,
        id: u8,
        target: Option<ActorId>,
        metadata: TacticsMetadata,
    ) -> io::Result<i32> {
        let c = self
            .battle
            .character(recipient)
            .ok_or_else(|| invalid("tactics recipient absent"))?;
        if c.team == 0xf
            || !self
                .battle
                .progression
                .tactics_users
                .contains_key(&recipient)
            || !self
                .battle
                .plugins
                .get(&recipient)
                .is_some_and(|plugin| plugin.ids[3] == 0x401)
        {
            // Base and shot plugins refuse tactics with -1, before even the
            // sender == recipient shortcut the standard plugin (0x401) uses.
            return Ok(-1);
        }
        if sender != recipient {
            let (enabled, mask) = self
                .battle
                .progression
                .tactics_acceptance
                .get(&recipient)
                .copied()
                .unwrap_or((false, None));
            if !enabled {
                return Ok(-2);
            }
            let mask = mask
                .ok_or_else(|| invalid("native tactics acceptance mask was never initialized"))?;
            if mask & (1u32 << (u32::from(id) & 31)) == 0 {
                return Ok(-2);
            }
        }
        if id == 2 {
            let select = self
                .battle
                .plugins
                .get(&recipient)
                .filter(|p| p.ids[3] == 0x401)
                .and_then(|p| p.ai_aux.attack_select.as_ref());
            let can = select.is_some_and(|select| {
                if target == Some(recipient) {
                    select.heal_hp[0] != 0
                } else {
                    select.heal_others[0] != 0
                }
            });
            if !can {
                return Ok(-3);
            }
        } else if id == 8 {
            if !c.action.can_volty_break() {
                return Ok(-3);
            }
            if c.volty.percent() < 1.0 {
                return Ok(-4);
            }
        } else if id == 18 && c.hp_percent() <= 0.3 {
            return Ok(-4);
        }
        let personal_type = self.battle.parameters[&recipient]
            .life
            .get(0x74)
            .copied()
            .ok_or_else(|| invalid("tactics life type byte absent"))?;
        // These are forbidden recipient types. A set bit returns -4; a clear
        // bit proceeds to adding the tactics. The implicit 0x400 bit
        // therefore excludes type 10, rather than admitting only it.
        if u32::from(metadata.runtime_flags()) & (1u32 << (u32::from(personal_type) & 31)) != 0 {
            return Ok(-4);
        }
        self.battle_tactics_ok(assets, recipient)?;
        let mut user = self
            .battle
            .progression
            .tactics_users
            .remove(&recipient)
            .unwrap_or_default();
        let result = user.add(
            recipient,
            TacticsOrder {
                id,
                sender,
                target,
                lifetime: metadata.lifetime_frames(),
            },
            &mut BattleTacticsHost {
                world: self,
                assets: Some(assets),
            },
        );
        self.battle
            .progression
            .tactics_users
            .insert(recipient, user);
        result?;
        Ok(0)
    }
    pub(super) fn battle_progression_action_effect(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        effect: &ActionEffect,
        random: &mut EngineRandom,
    ) -> io::Result<bool> {
        self.battle_progression_action_effect_runtime(
            assets,
            actor,
            effect,
            &mut BattleFormationRuntime::Random(random),
        )
    }
    pub(super) fn battle_progression_action_effect_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        effect: &ActionEffect,
        interpreter: &mut Interpreter,
    ) -> io::Result<bool> {
        self.battle_progression_action_effect_runtime(
            assets,
            actor,
            effect,
            &mut BattleFormationRuntime::Full(interpreter),
        )
    }
    fn battle_progression_action_effect_runtime(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        effect: &ActionEffect,
        runtime: &mut BattleFormationRuntime<'_>,
    ) -> io::Result<bool> {
        match *effect {
            ActionEffect::CheckSuddenDeath => {
                self.battle_check_sudden_death_runtime(assets, actor, runtime)?;
            }
            ActionEffect::Revive { fraction } => {
                self.battle_rebirth_start(assets, actor, fraction, runtime)?;
            }
            ActionEffect::ReviveFinished => {
                self.battle_rebirth_finish(assets, actor, runtime)?;
            }
            ActionEffect::TacticsAnnouncement { id, recipient, .. } => {
                let line = u16::from(id)
                    + if recipient
                        .and_then(|id| self.battle.character(id))
                        .is_some_and(|c| c.order.character == 1)
                    {
                        300
                    } else {
                        0
                    };
                // Starting tactics clears the team's waiting order lines and
                // adds the request at once, under the sender's current
                // prohibit mode (a script may restore prohibition next).
                self.battle_tactics_announcement(assets, runtime.interpreter(), actor, line)?;
            }
            ActionEffect::CancelTactics => {
                if let Some(line) = self
                    .battle
                    .progression
                    .pending_tactics_announcements
                    .remove(&actor)
                {
                    self.battle
                        .progression
                        .pending_tactics_cancellations
                        .push((actor, line));
                } else if let Some(request) = self
                    .battle
                    .conversation
                    .search(Some(actor), None)
                    .filter(|r| crate::combat::conversation::ConversationParam::tactics(r.id))
                {
                    self.battle
                        .progression
                        .pending_tactics_cancellations
                        .push((actor, request.id));
                }
            }
            ActionEffect::TacticsReady {
                id,
                recipient,
                target,
            } => {
                self.battle_execute_tactics(assets, actor, id, recipient, target, runtime)?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
    fn battle_execute_tactics(
        &mut self,
        assets: &mut dyn EventAssets,
        sender: ActorId,
        id: u8,
        recipient: Option<ActorId>,
        mut target: Option<ActorId>,
        runtime: &mut BattleFormationRuntime<'_>,
    ) -> io::Result<()> {
        let file = tactics_file(self)?;
        let metadata = *file
            .tactics_metadata(u16::from(id))
            .ok_or_else(|| invalid("executing tactics metadata absent"))?;
        let set = file
            .set(u16::from(id))
            .ok_or_else(|| invalid("executing tactics set absent"))?;
        let owner = self
            .battle
            .character(sender)
            .ok_or_else(|| invalid("executing tactics issuer absent"))?
            .clone();
        let mut recipients = if let Some(recipient) = recipient {
            self.battle
                .character(recipient)
                .map(|_| vec![recipient])
                .unwrap_or_default()
        } else {
            // The same-team sieve (-2), then drop effect characters.
            same_team_sieve(&self.battle.characters, sender, owner.team, false)
                .into_iter()
                .filter(|actor| self.battle.character(*actor).is_some_and(|c| !c.effect))
                .collect::<Vec<_>>()
        };
        // Shuffle: ascending Fisher-Yates, Random(i+1) per element
        // after the first; singleton/empty searches consume no RNG.
        for index in 1..recipients.len() {
            let selected = runtime.random().draw_modulo((index + 1) as u32) as usize;
            recipients.swap(index, selected);
        }
        if target.is_none() {
            target = match metadata.value_12 {
                2 => Some(sender),
                3 => owner.target,
                _ => None,
            };
        }
        let mut selected_reply = None;
        let mut accepted = Vec::new();
        for recipient in recipients {
            let result =
                self.battle_receive_tactics(assets, sender, recipient, id, target, metadata)?;
            if recipient != sender
                && let Some((line, priority)) = reply_for(result)
                && self.battle_tactics_reply_eligible(assets, recipient)?
                && selected_reply.is_none_or(|(_, _, old)| priority > old)
            {
                selected_reply = Some((recipient, line, priority));
            }
            if result >= 0 {
                accepted.push(recipient);
            }
        }
        if let Some((recipient, line, _)) = selected_reply {
            self.battle
                .progression
                .pending_tactics_replies
                .push((recipient, line));
        }
        if id == 27 {
            accepted.retain(|actor| {
                self.battle
                    .character(*actor)
                    .is_some_and(|c| (202..232).contains(&c.order.character))
            });
        }
        if id == 23 {
            accepted.retain(|actor| *actor != sender);
        }
        match id {
            13 | 15 | 16 | 18 | 20..=27 => {
                if set.value_08 != 0 {
                    for recipient in accepted {
                        if let Some(effect) = self.battle_make_tactics_effect_with_scripts(
                            assets,
                            runtime.interpreter(),
                            sender,
                            u32::from(id),
                            u32::from(set.value_08),
                            u32::from(set.value_0a),
                        )? {
                            self.battle
                                .character_mut(effect)
                                .ok_or_else(|| {
                                    invalid("allocated tactics effect has no battle character")
                                })?
                                .target = Some(recipient);
                            if id == 23 {
                                let mut position = owner.position;
                                position[1] -= 100.0;
                                self.battle_set_character_position(effect, position)?;
                            }
                        }
                    }
                }
            }
            29 => {
                self.battle
                    .progression
                    .earth_unrest
                    .insert(sender, EarthUnrest::default());
                self.battle
                    .character_mut(sender)
                    .ok_or_else(|| invalid("Earth Unrest sender retired during tactics execution"))?
                    .action
                    .sequencer_running = true;
            }
            30 => {
                let effects = self
                    .battle
                    .progression
                    .tactics_attacks
                    .get(&30)
                    .and_then(|a| a.first())
                    .ok_or_else(|| invalid("tactic30 has no prepared parameter0"))?
                    .add_effects
                    .clone();
                let recipients = self
                    .battle
                    .characters
                    .iter()
                    .filter(|c| !c.effect && c.action.grab.is_none())
                    .map(super::battle_effects::effect_identity)
                    .collect::<Vec<_>>();
                for target in recipients {
                    for effect in &effects {
                        self.battle_execute_special_effect_runtime(
                            assets,
                            EffectRequest {
                                id: effect.id & 0xfff,
                                value: effect.value,
                                executor: None,
                                target,
                                damage: 0,
                                aux: -1,
                                result_flags: [0; 2],
                            },
                            runtime,
                        )?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
    pub(super) fn battle_tick_tactics(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        sync: f32,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        if !self
            .battle
            .plugins
            .get(&actor)
            .is_some_and(|plugin| plugin.ids[3] == 0x401)
        {
            return Ok(());
        }
        if let Some(mut user) = self.battle.progression.tactics_users.remove(&actor) {
            let result = user.process(
                actor,
                sync,
                &mut BattleTacticsHost {
                    world: self,
                    assets: Some(assets),
                },
            );
            self.battle.progression.tactics_users.insert(actor, user);
            result?;
        }
        self.battle_flush_effects(assets, random)
    }
    /// Action sequencer399380 runs after tactics readiness, before formation.
    pub(super) fn battle_action_tactics_run_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        if let Some(mut state) = self.battle.progression.earth_unrest.remove(&actor) {
            let result = state.process(
                self,
                assets,
                actor,
                &mut BattleFormationRuntime::Full(interpreter),
            );
            if state.step < 2 {
                self.battle.progression.earth_unrest.insert(actor, state);
            } else if let Some(c) = self.battle.character_mut(actor) {
                c.action.sequencer_running = false;
            }
            result?;
        }
        self.battle_flush_effects_with_scripts(assets, interpreter)
    }
    pub(super) fn battle_flush_tactics_lines(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        actor: ActorId,
    ) -> io::Result<()> {
        if let Some(line) = self
            .battle
            .progression
            .pending_tactics_announcements
            .remove(&actor)
        {
            self.battle_tactics_announcement(assets, Some(interpreter), actor, line)?;
        }
        let mut index = 0;
        while index < self.battle.progression.pending_tactics_cancellations.len() {
            if self.battle.progression.pending_tactics_cancellations[index].0 == actor {
                let (_, line) = self
                    .battle
                    .progression
                    .pending_tactics_cancellations
                    .remove(index);
                self.battle_cancel_tactics_announcement(assets, Some(interpreter), actor, line)?;
            } else {
                index += 1;
            }
        }
        // A selected reply belongs to the recipient, and can be flushed by
        // whichever actor currently owns the shared interpreter callback.
        for (recipient, line) in
            std::mem::take(&mut self.battle.progression.pending_tactics_replies)
        {
            self.battle_tactics_reply(assets, Some(interpreter), recipient, line)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct EarthUnrest {
    pub step: u8,
}
impl EarthUnrest {
    fn process(
        &mut self,
        world: &mut World,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        runtime: &mut BattleFormationRuntime<'_>,
    ) -> io::Result<()> {
        let owner = world
            .battle
            .character(actor)
            .ok_or_else(|| invalid("EarthUnrest issuer absent"))?
            .clone();
        if self.step == 0 {
            let recipients = world
                .battle
                .characters
                .iter()
                .filter(|c| {
                    c.actor != actor
                        && c.team == owner.team
                        && !c.effect
                        && c.action.public_status() != 10
                })
                .map(|c| c.actor)
                .collect::<Vec<_>>();
            let mut any = false;
            for recipient in recipients {
                let yaw = world
                    .battle
                    .character(recipient)
                    .ok_or_else(|| invalid("EarthUnrest recipient vanished"))?
                    .yaw;
                if world.battle_damage_motion_only(
                    assets,
                    recipient,
                    5.0,
                    -crate::particles::math::HALF_PI,
                    crate::particles::math::PI + yaw,
                    0xff,
                    false,
                    runtime.random(),
                )? >= 0
                {
                    any = true;
                }
            }
            if any {
                world.battle_damage_motion_only(
                    assets,
                    actor,
                    5.0,
                    -crate::particles::math::HALF_PI,
                    crate::particles::math::PI + owner.yaw,
                    0xff,
                    false,
                    runtime.random(),
                )?;
                self.step = 1;
            } else {
                self.step = 100;
            }
        } else if self.step == 1 {
            let field = world
                .actors
                .get(actor)
                .ok_or_else(|| invalid("EarthUnrest issuer field actor absent"))?;
            if field.fall.is_none() {
                self.step = 100;
                return Ok(());
            }
            // The move plugin embeds the fall control; its landing byte's
            // bit 0 is the previous Option tail's landing pulse, rather
            // than the independent Collision ground contact flag.
            if field.fall.as_ref().is_some_and(|fall| fall.flags & 1 != 0) {
                world.battle_make_tactics_effect_with_scripts(
                    assets,
                    runtime.interpreter(),
                    actor,
                    29,
                    0x1028,
                    2,
                )?;
                self.step += 1;
            }
            if world
                .battle
                .character(actor)
                .is_some_and(|c| c.action.public_status() != 9)
            {
                self.step += 1;
            }
        } else {
            self.step = 100;
        }
        Ok(())
    }
}
