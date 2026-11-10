//! Resident script helpers, qualified against USA Command_d1..d4/d6 and a0.
use super::ScriptBattleOwner;
use crate::combat::{
    action::ActionAnimationEvent,
    script::{CharacterReference, D0Owner, auxiliary::*},
};
use crate::commands::actor_semantics::{ActorRef, Call, ModellingSelector};
use crate::interpreter::Interpreter;
use crate::placement::{Attachment, Placement, Posture};
use crate::world::*;
use std::collections::BTreeMap;

fn unsupported(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message)
}
fn fixed_name(bytes: &[u8]) -> Option<[u8; 16]> {
    if bytes.len() > 16 {
        return None;
    }
    let mut name = [0; 16];
    name[..bytes.len()].copy_from_slice(bytes);
    Some(name)
}
fn packed_actor(world: &World, id: ActorId) -> u32 {
    world
        .actors
        .get(id)
        .map_or(0, |actor| actor.number | actor.packed.wrapping_shl(16))
}
/// D2 modes 0 and 4 pack only the low byte of CCharacter+4 (LBU at USA2DBEE8
/// and 2DC68C), unlike D3's full word.
fn array_actor(world: &World, id: ActorId) -> u32 {
    world
        .actors
        .get(id)
        .map_or(0, |actor| actor.number | ((actor.packed & 0xff) << 16))
}

impl World {
    /// Script counters and tactic/formation queries shared by every battle.
    /// USA2894F0/2893F0 use active Param virtuals, not a cached Standard.
    pub(in crate::world) fn battle_script_progress_parameter(
        &mut self,
        number: u32,
        variant: u32,
        code: u32,
        store: Option<u32>,
    ) -> u32 {
        let Some(actor) = self.battle_action_parameter_character(number, variant) else {
            return 0;
        };
        if matches!(code, 10 | 11) {
            if !self
                .battle
                .plugins
                .get(&actor)
                .is_some_and(|p| p.ids[3] == 0x401)
            {
                // Base and Shot share no-op setters and literal-zero getters
                // at39DAA0..39DAD4. Standard stores raw words at+B4/B8.
                return 0;
            }
            let Some(character) = self.battle.character_mut(actor) else {
                return 0;
            };
            let counter = if code == 10 {
                &mut character.guard_times_for_script
            } else {
                &mut character.damage_times_for_script
            };
            return if let Some(value) = store {
                *counter = value;
                0
            } else {
                *counter
            };
        }
        if store.is_some() {
            return 0;
        }
        if code == 70 {
            // USA286690: Param.vt164 -> active permanent history ->+14.
            return self
                .battle_active_tactics(actor, 1)
                .map_or(0, |order| u32::from(order.id));
        }
        // USA2864D0 first tests the subject's IsFormationMember (vt94),
        // then reads GetActiveFormationID (vt14C) on its same-team leader.
        if !self
            .battle
            .plugins
            .get(&actor)
            .is_some_and(|p| p.ids[2] == 0x301)
        {
            return 0;
        }
        let Some(subject) = self
            .battle
            .character(actor)
            .filter(|c| c.action.formation_active)
        else {
            return 0;
        };
        let Some(leader) = self
            .battle
            .characters
            .iter()
            .filter(|c| {
                c.leader
                    && if subject.team == 0xf {
                        // SameTeam(-2), USA3B6CA0..6CB8: neutral subjects
                        // resolve only their own CharacterClass.
                        c.actor == actor
                    } else {
                        c.team == subject.team
                    }
            })
            .min_by_key(|c| c.actor.index)
            .filter(|c| {
                self.battle
                    .plugins
                    .get(&c.actor)
                    .is_some_and(|p| p.ids[2] == 0x301)
            })
        else {
            return 0;
        };
        self.battle
            .formations
            .managers
            .iter()
            .find(|manager| manager.leader.actor == leader.actor)
            .map_or(0, |manager| manager.id as u32)
    }
}

impl ScriptBattleOwner<'_> {
    fn pair(&self) -> (u16, u16) {
        (self.defaults.character, self.defaults.variant)
    }
    fn resolve_field(&mut self, reference: CharacterReference) -> io::Result<Option<ActorId>> {
        let identity = self.resolve_character(reference)?;
        self.field_character(identity)
    }
    fn event_get(&mut self, slot: usize, id: u16) -> io::Result<u32> {
        self.interpreter
            .as_deref_mut()
            .ok_or_else(|| unsupported("battle script needs caller values"))?
            .with_script_value_access(slot, |values| {
                values
                    .ok_or_else(|| io::Error::other("script caller disappeared"))?
                    .get(i32::from(id))
            })
    }
    fn event_set(&mut self, slot: usize, id: u16, value: u32) -> io::Result<()> {
        self.interpreter
            .as_deref_mut()
            .ok_or_else(|| unsupported("battle script needs caller values"))?
            .with_script_value_access(slot, |values| {
                let values = values.ok_or_else(|| io::Error::other("script caller disappeared"))?;
                values.set(i32::from(id), value);
                Ok(())
            })
    }

    pub(super) fn execute_auxiliary(
        &mut self,
        command: &DecodedCommand,
        slot: usize,
    ) -> io::Result<i32> {
        // D6 returns before even reading selectors when its managers are absent.
        if command.opcode == 0xd6 && !self.world.battle.managers_present {
            return Ok(0);
        }
        if !matches!(command.opcode, 0xd1..=0xd4 | 0xd6) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unowned battle script command",
            ));
        }
        let mut cursor = 0;
        let subject = reference(command, &mut cursor, 1, self.pair())?;
        if command.opcode == 0xd2 {
            // USA2DB844/2DC6D8: the result starts at 0 and every early exit,
            // a missing subject included, still stores it. The indirect
            // selector is read first (2DB8C4), and D2 always returns 0.
            let parsed = ArrayCommand::decode(command, self.pair())?;
            let identity = self.resolve_character(subject)?;
            let selector = if parsed.indirect {
                self.event_get(slot, parsed.selector)?
            } else {
                u32::from(parsed.selector)
            };
            let result = match self.field_character(identity)? {
                Some(actor) => self.array_command(parsed.mode, selector, actor)?,
                None => 0,
            };
            self.event_set(slot, parsed.destination, result)?;
            return Ok(0);
        }
        let Some(actor) = self.resolve_field(subject)? else {
            return Ok(-1);
        };
        match command.opcode {
            0xd1 => self.scale_command(command, actor),
            0xd3 => {
                let copy = self.world.battle_copy_field_actor(
                    self.assets,
                    self.interpreter.as_deref_mut(),
                    actor,
                )?;
                self.event_set(
                    slot,
                    17,
                    copy.map_or(u32::MAX, |id| packed_actor(self.world, id)),
                )?;
                Ok(0)
            }
            0xd4 => {
                let parsed = DistanceCommand::decode(command, self.pair())?;
                let Some(second) = self.resolve_field(parsed.second)? else {
                    return Ok(-1);
                };
                let mut result = parsed.base;
                if self.world.application.task_readiness(4) == 4 {
                    let first_centre = self.world.battle_native_centre(self.assets, actor)?;
                    let second_centre = self.world.battle_native_centre(self.assets, second)?;
                    let geometry = self.world.battle_prepare_hit_geometry(self.assets)?;
                    let a = geometry.shortest(actor, second_centre, 0x20).point;
                    let b = geometry.shortest(second, first_centre, 0x20).point;
                    // Script_CalcVoltyDistance 3BECBC..3BED78: `sub.s`
                    // lanes with Y zeroed, (x*x + y*y) + z*z through
                    // `adda.s`/`madd.s`, `sqrt.s`, then base + (first -
                    // second) by `sub.s` and `add.s`.
                    use crate::fall_control::ee;
                    let length = |a: [f32; 3], b: [f32; 3]| {
                        let x = ee::sub(a[0], b[0]);
                        let z = ee::sub(a[2], b[2]);
                        ee::sqrt(ee::add(ee::add(ee::mul(x, x), 0.0), ee::mul(z, z)))
                    };
                    result = ee::add(
                        result,
                        ee::sub(length(first_centre, second_centre), length(a, b)),
                    );
                }
                let live = self
                    .interpreter
                    .as_deref_mut()
                    .ok_or_else(|| unsupported("battle script requires its session interpreter"))?;
                let caller = live
                    .slot_mut(slot)
                    .ok_or_else(|| io::Error::other("D4 caller disappeared"))?;
                caller.float_slot = [0.0, 0.0, result, 1.0].map(f32::to_bits);
                Ok(0)
            }
            0xd6 => self.message_command(command, actor),
            _ => unreachable!(),
        }
    }

    fn scale_command(&mut self, command: &DecodedCommand, actor: ActorId) -> io::Result<i32> {
        let parsed = ScaleCommand::decode(command, self.pair())?;
        let name = match parsed.name {
            ObjectName::Root => [0; 16],
            ObjectName::Default if self.defaults.status & 0x80 != 0 => self.defaults.object_name,
            ObjectName::Default => [0; 16],
            ObjectName::Inline(bytes) => match fixed_name(&bytes) {
                Some(name) => name,
                None => return Ok(-1),
            },
        };
        // USA2DC7F0..2DC830: without bit 3 the slot-default character is the
        // source. A missing source keeps (1,1,1) and the subject is still
        // scaled (2DC844..2DC87C, 2DC918).
        let scale = if let Some(source) = self.resolve_field(parsed.source)? {
            if let Some(node) = self.world.battle_local_node_channels(
                self.assets,
                source,
                Some(b"AutoScaleAdjust"),
            )? {
                node.scale
            } else {
                let radius = self
                    .world
                    .actors
                    .get(source)
                    .and_then(|actor| {
                        actor
                            .collision_present
                            .then_some(actor.camera_walk)
                            .flatten()
                    })
                    .map_or(30.0, |walk| walk.radius);
                [radius / 30.0; 3]
            }
        } else {
            [1.0; 3]
        };
        // CBaseObject::SetScale1AD9F0 is an absolute local scale write.
        Ok(
            if self.world.battle_set_visual_node_transform(
                self.assets,
                actor,
                &name,
                None,
                None,
                Some(scale),
            )? {
                0
            } else {
                -1
            },
        )
    }

    fn replace_array(&mut self, actor: ActorId, values: Vec<u32>) -> io::Result<u32> {
        let count = u32::try_from(values.len()).map_err(io::Error::other)?;
        self.world
            .actors
            .get_mut(actor)
            .ok_or_else(|| io::Error::other("D2 actor disappeared"))?
            .script_character_array = values;
        Ok(count)
    }
    fn array_command(&mut self, mode: u8, selector: u32, actor: ActorId) -> io::Result<u32> {
        Ok(match mode {
            0 => {
                if self.world.application.task_readiness(4) != 4
                    || self.world.battle.character(actor).is_none()
                {
                    self.replace_array(actor, vec![1])?
                } else {
                    self.array_battle_targets(actor, selector)?
                }
            }
            1 | 3 | 5 => self
                .world
                .actors
                .get(actor)
                .ok_or_else(|| io::Error::other("required battle script actor disappeared"))?
                .script_character_array
                .get(selector as usize)
                .copied()
                .unwrap_or(0),
            2 => self.array_stand(actor, selector)?,
            4 => {
                let children = self.world.actors.children_native(actor);
                if children.is_empty() {
                    0
                } else {
                    let values = children
                        .into_iter()
                        .map(|child| array_actor(self.world, child))
                        .collect();
                    self.replace_array(actor, values)?
                }
            }
            _ => 0,
        })
    }
    /// SieveBySameTeam(-2) 3B6C60 and SieveByOtherTeam(-1) 3B6BD0 over
    /// SetAll 3B6360, which visits physical character slots. The team
    /// predicates (3B8E50, 3B8DF0) keep self and neutral characters. A
    /// neutral (team 15) subject sieves by its own CharacterClass instead:
    /// itself only for "same", everyone else for "other" (inverted 3B8FF0).
    fn array_team(&self, actor: ActorId, team: u8, same: bool) -> Vec<ActorId> {
        if team == 15 && same {
            return vec![actor];
        }
        let mut candidates: Vec<ActorId> = self
            .world
            .battle
            .characters
            .iter()
            .filter(|other| {
                if team == 15 {
                    other.actor != actor
                } else {
                    (other.team == team) == same
                }
            })
            .map(|other| other.actor)
            .collect();
        candidates.sort_by_key(|id| id.index);
        candidates
    }
    fn array_battle_targets(&mut self, actor: ActorId, selector: u32) -> io::Result<u32> {
        let subject = self.character(actor)?.clone();
        let candidates: Vec<ActorId> = match selector {
            1 => self.array_team(actor, subject.team, true),
            2 => self.array_team(actor, subject.team, false),
            3 => subject.target.into_iter().collect(),
            4 => self
                .world
                .battle_ai_cure_target(actor)
                .into_iter()
                .collect(),
            5 => match subject.action.item {
                Some(item) if item.target_type == 4 => {
                    // Native rebirth identity goes straight to the array,
                    // without SieveByNotEffect or SieveByLive.
                    let values = item
                        .revive_identity
                        .into_iter()
                        .map(|(number, instance)| u32::from(number) | (u32::from(instance) << 16))
                        .collect();
                    return self.replace_array(actor, values);
                }
                Some(item) if item.target_type == 1 => self.array_team(actor, subject.team, true),
                Some(item) if item.target_type == 2 => self.array_team(actor, subject.team, false),
                Some(item) if item.target_type == 3 => item.target.into_iter().collect(),
                // USA2DBD88: other item target types leave the array empty.
                _ => Vec::new(),
            },
            // USA2DBDC8: selector 0 and 6+ leave the array empty; the push
            // at 2DBDE0 is unreachable.
            _ => Vec::new(),
        };
        // This query's Live sieve is literally HP!=0. Finish uses Action::IsDying.
        let values = candidates
            .into_iter()
            .filter(|id| {
                self.world
                    .battle
                    .character(*id)
                    .is_some_and(|other| !other.effect && other.hp != 0)
            })
            .map(|id| array_actor(self.world, id))
            .collect();
        self.replace_array(actor, values)
    }
    fn array_stand(&mut self, actor: ActorId, selector: u32) -> io::Result<u32> {
        if self.world.application.task_readiness(4) != 4 {
            return self.replace_array(actor, vec![150]);
        }
        let mut stands: Vec<u32> = match selector {
            1 => (150..170).collect(),
            2 => (240..250).collect(),
            3 => (150..170).chain(240..250).collect(),
            4 => (160..170).collect(),
            _ => return Ok(0),
        };
        if selector == 4 {
            if let Some(target) = self
                .world
                .battle
                .character(actor)
                .and_then(|character| character.target)
            {
                let root = self
                    .world
                    .battle_local_node_channels(self.assets, target, None)?;
                let point = if root.is_some() {
                    self.world
                        .actors
                        .get(target)
                        .map_or([0.0; 3], |actor| actor.local_position().as_array())
                } else {
                    [0.0; 3]
                };
                let mut scratch = target_stand_scratch();
                let mut distances = [f32::MAX; 20];
                let map = self.world.map.data_map();
                for (index, stand) in scratch.iter().copied().enumerate() {
                    if stand == u32::MAX {
                        continue;
                    }
                    if let Some(pose) = map
                        .map(|map| self.assets.map_stand_position(map, stand))
                        .transpose()?
                        .flatten()
                    {
                        // Command_d2 2DC31C..2DC344: VU0 `vsub` stand -
                        // point, (x*x + y*y) + z*z, VSQRT.
                        use crate::fall_control::ee;
                        let delta = std::array::from_fn::<_, 3, _>(|axis| {
                            ee::sub(pose.authored[axis], point[axis])
                        });
                        distances[index] = crate::vu0::length([delta[0], delta[1], delta[2]]);
                    }
                }
                sort_target_stands(&mut scratch, &mut distances);
                stands.copy_from_slice(&scratch[..10]);
            }
        } else {
            let random = &mut self
                .interpreter
                .as_deref_mut()
                .ok_or_else(|| unsupported("battle script requires its session interpreter"))?
                .random;
            for index in 1..stands.len() {
                let other = random.draw_modulo((index + 1) as u32) as usize;
                stands.swap(index, other);
            }
        }
        let Some(map) = self.world.map.data_map() else {
            return Ok(0);
        };
        for stand in stands {
            if stand == u32::MAX {
                continue;
            }
            let Some(pose) = self.assets.map_stand_position(map, stand)? else {
                continue;
            };
            let posture =
                Placement::from_matrix(&crate::dynamics::root_matrix(pose.rotation, [0.0; 3]))
                    .posture;
            let point = [pose.authored[0], pose.authored[1], pose.authored[2]];
            if self
                .world
                .battle_can_arrange_posture(self.assets, actor, point, posture, None)?
            {
                return self.replace_array(actor, vec![stand]);
            }
        }
        Ok(0)
    }
    fn message_command(&mut self, command: &DecodedCommand, actor: ActorId) -> io::Result<i32> {
        if self.world.battle.character(actor).is_none() {
            return Ok(-1);
        }
        let parsed = MessageCommand::decode(command, self.pair())?;
        let mut selected = Vec::new();
        let plugins = self.plugin(actor)?;
        for group in 0..6 {
            if parsed.group != 0 && usize::from(parsed.group) != group + 1 {
                continue;
            }
            if parsed.active_only {
                let plugin = plugins.ids[group];
                if message_matches(true, parsed.filter, plugin) {
                    selected.push((group, plugin));
                }
            } else {
                for &plugin in &plugins.cached_ids[group] {
                    if message_matches(false, parsed.filter, plugin) {
                        selected.push((group, plugin));
                    }
                }
            }
        }
        let tactics = if let MessagePayload::Tactics {
            id,
            recipient,
            target,
        } = parsed.payload
        {
            let recipient = self
                .resolve_field(recipient)?
                .filter(|id| self.world.battle.character(*id).is_some());
            let target = self
                .resolve_field(target)?
                .filter(|id| self.world.battle.character(*id).is_some());
            Some((id, recipient, target))
        } else {
            None
        };
        let payload = match parsed.payload {
            MessagePayload::Scalar(value) => value,
            MessagePayload::Tactics { id, .. } => id,
        };
        for (group, plugin) in selected {
            match group {
                0 => {
                    self.world.battle_control_message(
                        self.assets,
                        self.interpreter.as_deref_mut(),
                        actor,
                        plugin,
                        parsed.message,
                        payload,
                    )?;
                }
                2 if plugin == 0x301 => match parsed.message {
                    4 => {
                        let (id, recipient, target) = tactics.ok_or_else(|| {
                            io::Error::new(
                                io::ErrorKind::InvalidData,
                                "D6 tactics message has no structured payload",
                            )
                        })?;
                        let random = &mut self
                            .interpreter
                            .as_deref_mut()
                            .ok_or_else(|| {
                                unsupported("battle script requires its session interpreter")
                            })?
                            .random;
                        self.world.battle_send_tactics(
                            self.assets,
                            actor,
                            recipient,
                            id as u8,
                            target,
                            random,
                        )?;
                    }
                    7 => {
                        self.world.battle_start_formation_with_scripts(
                            self.assets,
                            payload as i32,
                            actor,
                            self.interpreter.as_deref_mut().ok_or_else(|| {
                                unsupported("battle script requires its session interpreter")
                            })?,
                        )?;
                    }
                    _ => {
                        self.world.battle_action_message(
                            self.assets,
                            self.interpreter.as_deref_mut(),
                            actor,
                            parsed.message,
                            payload,
                        )?;
                    }
                },
                3 if matches!(plugin, 0x401 | 0x402) => match parsed.message {
                    5 => self.world.battle_selected_parameter_damage_count(
                        actor,
                        plugin,
                        payload as u8,
                    )?,
                    6 => {
                        self.world
                            .battle_delete_selected_tactics(actor, plugin, payload as i32)?
                    }
                    _ => {}
                },
                _ => {} // Qualified base SendMessage and Loader/Move/Collision return-1.
            }
        }
        Ok(0) // CBtlCharaPluginGroup ignores individual handler returns.
    }
}

impl World {
    fn battle_local_node_channels(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        name: Option<&[u8]>,
    ) -> io::Result<Option<crate::dynamics::NodeChannels>> {
        let Some(actor) = self.actors.get(id).filter(|actor| actor.data_attached) else {
            return Ok(None);
        };
        let Some(file) = actor.file else {
            return Ok(None);
        };
        let Some(tree) = assets.actor_node_tree(file.disk, actor.modelling_selector)? else {
            return Err(unsupported(
                "script node query requires the prepared model hierarchy",
            ));
        };
        let node = if let Some(name) = name {
            tree.0.iter().position(|candidate| {
                let end = candidate.iter().position(|byte| *byte == 0).unwrap_or(16);
                &candidate[..end] == name
            })
        } else {
            (!tree.0.is_empty()).then_some(0)
        };
        let Some(node) = node else {
            return Ok(None);
        };
        let mut channels = tree.1[node];
        if actor.animation.applied.raw_name(node) == Some(tree.0[node])
            && let Some(point) = actor.animation.applied.point(node)
        {
            channels.position = point.position;
            channels.rotation = point.rotation;
            channels.scale = point.scale;
        }
        Ok(Some(channels))
    }
    /// USA Util_GetCenter38C290: Walk half-height/centre transformed by local
    /// root quaternion and actual root world translation, with unit scale.
    pub(crate) fn battle_native_centre(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
    ) -> io::Result<[f32; 3]> {
        let Some(root) = self.battle_local_node_channels(assets, id, None)? else {
            return Ok([0.0; 3]);
        };
        // GetCharaPosition38CC20 calls root MakeMatrix before reading its
        // translation. A preceding SC24/attachment setter in this same script
        // must be visible even when the display manager has not run.
        let Some(matrix) = self.position_character_matrix(
            assets,
            id,
            crate::commands::actor_semantics::NodeName::None,
            &mut Vec::new(),
        )?
        else {
            return Ok([0.0; 3]);
        };
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| io::Error::other("required battle script actor disappeared"))?;
        let translation = [matrix[0][3], matrix[1][3], matrix[2][3]];
        let Some(walk) = actor
            .collision_present
            .then_some(actor.camera_walk)
            .flatten()
        else {
            return Ok(translation);
        };
        let posture = actor.local_posture();
        let rotation = if root.runtime_root {
            crate::dynamics::root_quaternion([posture.pitch, posture.yaw, posture.roll])
        } else {
            root.rotation
        };
        let matrix = crate::dynamics::quaternion_rows(rotation, translation);
        let local = [walk.centre_x, -0.5 * walk.height, walk.centre_z];
        Ok(std::array::from_fn(|axis| {
            matrix[axis][0] * local[0]
                + matrix[axis][1] * local[1]
                + matrix[axis][2] * local[2]
                + matrix[axis][3]
        }))
    }

    /// CopyCharacter2901D0 allocates ordinary source-backed characters. It
    /// neither aliases model ownership via CreateClone nor copies a battle shell.
    fn battle_copy_field_actor(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut Interpreter>,
        source: ActorId,
    ) -> io::Result<Option<ActorId>> {
        let originals = self.actors.descendants_native(source);
        let mut copies = BTreeMap::new();
        for original in originals {
            let Some(snapshot) = self.actors.get(original).cloned() else {
                continue;
            };
            let parent = match snapshot.attachment {
                Some(Attachment::CharacterBone { parent, .. }) => copies.get(&parent).copied(),
                _ => None,
            };
            if original != source && snapshot.attachment.is_some() && parent.is_none() {
                // Native recursion does not visit children after their parent
                // copy fails. Its caller ignores an individual child's -1.
                continue;
            }
            let instance = self.actors.empty_variant(snapshot.number, 1, 255)?;
            let parent_identity = parent.and_then(|id| {
                self.actors
                    .get(id)
                    .map(|actor| (actor.number, actor.packed))
            });
            let instance = copy_character_packed(snapshot.packed, instance, parent_identity)
                .ok_or_else(|| {
                    unsupported(
                        "D3 native parent-copy identity dereferences an absent copied parent",
                    )
                })?;
            let reference = ActorRef {
                index: u16::MAX,
                number: snapshot.number,
                variant: instance,
            };
            let origin = RequestOrigin {
                tick: self.tick,
                slot: 0,
                mode: 0,
                script: 0,
            };
            let mut created = None;
            if !self.apply_call_with_scripts(
                assets,
                origin,
                0xd3,
                Call::CreateCharacter {
                    number: snapshot.number,
                    variant: instance,
                    mask: 255,
                },
                &mut created,
                None,
                interpreter.as_deref_mut(),
            )? {
                if original == source {
                    return Ok(None);
                }
                continue;
            }
            let copy = created
                .ok_or_else(|| io::Error::other("D3 creation succeeded without an actor"))?;
            let model = snapshot.modelling_selector.unwrap_or(0);
            if model != 0 {
                let mut calls = vec![Call::LoadModelingData {
                    actor: reference,
                    modelling: ModellingSelector::Literal(model),
                    second: 0,
                    attach: false,
                }];
                if snapshot.animation_sets.iter().any(Option::is_some) {
                    for (slot, set) in snapshot.animation_sets.iter().enumerate() {
                        if let Some(set) = set {
                            calls.push(Call::LoadAnimationData {
                                actor: reference,
                                slot: slot as u8,
                                set: u16::try_from(*set).map_err(io::Error::other)?,
                            });
                        }
                    }
                }
                calls.push(Call::AttachData {
                    actor: reference,
                    no_render: !snapshot.data_attached || snapshot.render.no_render,
                });
                for call in calls {
                    let result = self.apply_call_with_scripts(
                        assets,
                        origin,
                        0xd3,
                        call,
                        &mut created,
                        None,
                        interpreter.as_deref_mut(),
                    );
                    if !matches!(result, Ok(true)) {
                        self.battle_remove_visual_actor_with_scripts(
                            assets,
                            interpreter.as_deref_mut(),
                            copy,
                        )?;
                        match result {
                            Err(error) => return Err(error),
                            Ok(_) if original == source => return Ok(None),
                            Ok(_) => break,
                        }
                    }
                }
                if self.actors.get(copy).is_none() {
                    continue;
                }
                if let Some(request) = snapshot.animation.sub.running() {
                    self.animation
                        .set_sub_animation(&mut self.actors, assets, copy, request)?;
                }
            }
            let root = self.battle_local_node_channels(assets, original, None)?;
            let position = if root.is_some() {
                snapshot.local_position()
            } else {
                Vector3::default()
            };
            let posture = if root.is_some() {
                snapshot.local_posture()
            } else {
                Posture::default()
            };
            // CopyCharacter 2903DC writes the copy through SetCharaPosition.
            self.actors
                .get_mut(copy)
                .ok_or_else(|| io::Error::other("required battle script actor disappeared"))?
                .set_chara_position(position);
            self.actors
                .get_mut(copy)
                .ok_or_else(|| io::Error::other("required battle script actor disappeared"))?
                .set_local_posture(posture);
            if let Some(root) = root {
                self.battle_set_visual_node_transform(
                    assets,
                    copy,
                    &[0; 16],
                    None,
                    None,
                    Some(root.scale),
                )?;
            }
            if let (Some(parent), Some(Attachment::CharacterBone { bone, .. })) =
                (parent, snapshot.attachment)
            {
                let entry = self
                    .actors
                    .get(copy)
                    .ok_or_else(|| io::Error::other("required battle script actor disappeared"))?;
                self.actors.set_attachment_native(
                    copy,
                    Some(Attachment::CharacterBone {
                        parent,
                        bone,
                        transform: placement::AttachedTransform {
                            local: entry.placement,
                            world: entry.placement,
                            resolved: false,
                            keep_world: false,
                        },
                    }),
                )?;
                self.event_leave_parent_changed(copy, true);
            }
            copies.insert(original, copy);
        }
        Ok(copies.get(&source).copied())
    }

    pub(crate) fn battle_motion_script_command_with_interpreter(
        &mut self,
        assets: &mut dyn EventAssets,
        command: &DecodedCommand,
        origin: RequestOrigin,
        interpreter: &mut Interpreter,
    ) -> io::Result<bool> {
        if command.opcode != 0xa0 {
            return Ok(false);
        }
        let defaults = interpreter
            .slot(origin.slot)
            .ok_or_else(|| io::Error::other("A0 caller disappeared"))?
            .defaults
            .clone();
        // A0's initial subject is a literal default, without abstraction.
        let Some(initial) = self
            .actors
            .find(u32::from(defaults.character), u32::from(defaults.variant))
        else {
            return Ok(true);
        };
        let mode = command.argument & 0x3f;
        if matches!(mode, 1 | 5)
            && self
                .actors
                .get(initial)
                .ok_or_else(|| io::Error::other("required battle script actor disappeared"))?
                .fall
                .is_none()
        {
            return Ok(true);
        }
        let mut owner = ScriptBattleOwner {
            world: self,
            assets,
            defaults,
            locals: interpreter
                .slot(origin.slot)
                .ok_or_else(|| io::Error::other("A0 caller disappeared"))?
                .values
                .clone(),
            random: None,
            interpreter: Some(interpreter),
        };
        let battle_flag = owner
            .interpreter
            .as_deref()
            .ok_or_else(|| unsupported("battle script requires its session interpreter"))?
            .flags
            .get(220);
        let event = MotionCommand::decode(command)?;
        match event {
            MotionCommand::FallStart(params) => {
                owner.world.apply_fall_control_with_battle_flag(
                    owner.assets,
                    initial,
                    crate::commands::actor_requests::FallControl::FallStart { params },
                    Some(false),
                )?;
            }
            MotionCommand::Land | MotionCommand::JumpDown(_) => {
                let jump = matches!(event, MotionCommand::JumpDown(_));
                if jump
                    && !owner
                        .world
                        .actors
                        .get(initial)
                        .ok_or_else(|| {
                            io::Error::other("required battle script actor disappeared")
                        })?
                        .fall
                        .as_ref()
                        .is_some_and(|fall| matches!(fall.section, 10 | 11))
                {
                    return Ok(true);
                }
                let request = if let MotionCommand::JumpDown(speed) = event {
                    crate::commands::actor_requests::FallControl::JumpDown { speed }
                } else {
                    crate::commands::actor_requests::FallControl::Land
                };
                owner.world.apply_fall_control_with_battle_flag(
                    owner.assets,
                    initial,
                    request,
                    Some(false),
                )?;
                if battle_flag
                    && owner.world.battle.character(initial).is_some()
                    && !owner.plugin(initial)?.activation_locked
                {
                    owner.world.battle_activate_plugin(
                        owner.assets,
                        owner.interpreter.as_deref_mut(),
                        initial,
                        if jump { 0x501 } else { 0x502 },
                        0,
                    )?;
                }
            }
            MotionCommand::CharacterFlag { bit, set } => {
                let actor =
                    owner.world.actors.get_mut(initial).ok_or_else(|| {
                        io::Error::other("required battle script actor disappeared")
                    })?;
                match bit {
                    2 => actor.kick_contact = set,
                    3 => actor.event_leave_hold = set,
                    4 => actor.reaction_disabled = set,
                    _ => unreachable!(),
                }
            }
            MotionCommand::ComboBranch(marker) if battle_flag => {
                if owner.world.battle.character(initial).is_some()
                    && owner.plugin(initial)?.ids[2] == 0x301
                    && owner.character(initial)?.action.check_combo_branch(marker)
                {
                    owner.world.battle_animation_event(
                        owner.assets,
                        owner.interpreter.as_deref_mut(),
                        initial,
                        ActionAnimationEvent::ComboBranch,
                    )?;
                }
            }
            MotionCommand::Attack {
                parameter,
                subject,
                volty,
                victim,
            } => {
                let actor = if let Some(reference) = subject {
                    let Some(actor) = owner.resolve_field(reference)? else {
                        return Ok(true);
                    };
                    actor
                } else {
                    initial
                };
                if !battle_flag {
                    return Ok(true);
                }
                if volty {
                    let victim = if let Some(reference) = victim {
                        let Some(actor) = owner.resolve_field(reference)? else {
                            return Ok(true);
                        };
                        actor
                    } else {
                        initial
                    };
                    if actor != victim
                        && owner.world.battle.character(actor).is_some()
                        && owner.world.battle.character(victim).is_some()
                    {
                        let result = owner.world.battle_do_damage_for_volty(
                            owner.assets,
                            owner.interpreter.as_deref_mut().ok_or_else(|| {
                                unsupported("battle script requires its session interpreter")
                            })?,
                            actor,
                            victim,
                            parameter,
                        )?;
                        owner.event_set(origin.slot, 17, result as u32)?;
                    }
                } else if owner.world.battle.character(actor).is_some() {
                    if parameter != 255 {
                        owner.world.battle_set_attack_parameter(actor, parameter)?;
                        let attack = owner.world.battle_current_attack(actor)?;
                        let mut radius = attack.reach;
                        if attack.damage.flags & 4 != 0 {
                            radius += owner
                                .world
                                .battle
                                .parameters
                                .get(&actor)
                                .map_or(0.0, |parameters| parameters.weapon_reach);
                            if radius < 0.0 {
                                radius = 0.0;
                            }
                        }
                        owner.world.battle_set_collision_size(
                            owner.assets,
                            actor,
                            radius,
                            attack.attack_angle,
                        )?;
                        if let Some(field) = owner
                            .world
                            .actors
                            .get_mut(actor)
                            .filter(|field| field.collision_present)
                        {
                            field.floor.attribute = (field.floor.attribute & !0xffc0_0000)
                                | ((u32::from(attack.collision_attribute) >> 2) << 22);
                        }
                        if owner.plugin(actor)?.ids[2] == 0x301 {
                            owner.world.battle_animation_event(
                                owner.assets,
                                owner.interpreter.as_deref_mut(),
                                actor,
                                ActionAnimationEvent::ComboAccept,
                            )?;
                        }
                    } else {
                        if let Some(field) = owner
                            .world
                            .actors
                            .get_mut(actor)
                            .filter(|field| field.collision_present)
                        {
                            field.floor.attribute &= !0xffc0_0000;
                        }
                        // Command_a0 2DA2A0..2DA2B4 sets the searcher's invert
                        // byte (+0x318) before SieveByBtlChr(subject) 3B6E40:
                        // 3B9304..3B9310 drops the subject, so the virtual at
                        // 2DA2FC goes to every other battle character.
                        let recipients = owner
                            .world
                            .battle
                            .characters
                            .iter()
                            .map(|character| character.actor)
                            .filter(|recipient| *recipient != actor)
                            .collect::<Vec<_>>();
                        for recipient in recipients {
                            owner
                                .world
                                .battle_damage_invincibility_disable(recipient, actor)?;
                        }
                    }
                }
            }
            MotionCommand::StatusInvincible(set) if battle_flag => {
                if owner.world.battle.character(initial).is_some()
                    && owner.plugin(initial)?.ids[2] == 0x301
                {
                    let action = &mut owner.character_mut(initial)?.action;
                    action.status_invincibility =
                        (action.status_invincibility & !1) | u8::from(set);
                }
            }
            MotionCommand::MagicCountdownStart
                if battle_flag
                    && owner.world.battle.character(initial).is_some()
                    && owner.plugin(initial)?.ids[2] == 0x301 =>
            {
                owner.world.battle_animation_event(
                    owner.assets,
                    owner.interpreter.as_deref_mut(),
                    initial,
                    ActionAnimationEvent::MagicCountdownStart,
                )?;
            }
            _ => {}
        }
        owner.world.executed();
        Ok(true)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/battle_script_aux/tests.rs"]
mod tests;
