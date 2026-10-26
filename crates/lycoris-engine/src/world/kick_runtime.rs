use super::{
    EventAssets, PendingScriptStart, World,
    audio::{AudioRequestKind, SeParams},
};
use crate::{
    actors::ActorId,
    animation_driver::{EzProcessor, EzResolution, FieldLasting},
    complement::EzRequest,
    movement::{WalkVolume, move_collision_position, sin_cos},
    pad::{CROSS, Ps2PadState},
};
use std::io;

impl World {
    /// USA step1_01 CFieldEffectManager::Initilize389010..389050. These
    /// permanent DataCenter references precede ordinary impact creation;
    /// private CreateChrEffect adds/releases its own counted references.
    pub(crate) fn initialize_field_effect_resources(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<()> {
        if self.field_active || !assets.character_file_source_owned() {
            return Ok(());
        }
        // This is the field bootstrap's host preparation boundary. Native
        // DataCenter indexing precedes Initialize; direct common admissions
        // cannot rely on an earlier hero package read having warmed the index.
        assets.prepare_script_resource_metadata()?;
        use crate::model_resources::{Key, SourceLocator};
        let mut locator = SourceLocator {
            assets,
            packing: &self.packing_files,
        };
        self.model_resources.load_model(
            Key {
                character: 4013,
                selector: 1,
            },
            0,
            0x8000_0000,
            &mut locator,
        )?;
        self.model_resources.load_animation(
            Key {
                character: 4013,
                selector: 0x1401,
            },
            0x8000_0000,
            false,
            None,
            &mut locator,
        )?;
        Ok(())
    }

    /// USA step1_01 Exit388FCC..388FF4 clears only this manager's permanent
    /// model1/animation1401 bits. Counted live actor owners remain admitted.
    /// No map/Camp boundary substitutes for the not-yet-owned field task Exit.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn exit_field_effect_resources(&mut self) {
        use crate::model_resources::Key;
        self.model_resources.release_model(
            Key {
                character: 4013,
                selector: 1,
            },
            0x8000_0000,
        );
        self.model_resources.release_animation(
            Key {
                character: 4013,
                selector: 0x1401,
            },
            0x8000_0000,
        );
    }

    /// Runs before field locomotion. True means the native kick-motion branch
    /// owns the hero this Run; neither heading nor another interaction runs.
    pub(crate) fn run_field_kick(
        &mut self,
        assets: &mut dyn EventAssets,
        hero: ActorId,
        pad: Ps2PadState,
        modal: bool,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
    ) -> io::Result<bool> {
        let Some(actor) = self.actors.get(hero) else {
            return Ok(false);
        };
        let kicking = actor.anim.running().is_some_and(|clip| clip.index == 8);
        if kicking {
            if actor.anim.counter() < 0.0 {
                return Ok(true);
            }
            let swing = actor.kick_requested;
            if let Some(actor) = self.actors.get_mut(hero) {
                actor.kick_requested = false;
            }
            if swing {
                self.kick_sound(51, 0);
            }
            if self
                .actors
                .get(hero)
                .is_some_and(|actor| actor.kick_contact)
            {
                let allowed =
                    self.persons
                        .get(self.policy.current_character)
                        .is_none_or(|person| {
                            (person.flags[0] & 3).max((person.flags[0] >> 2) & 3) != 3
                        });
                if allowed && self.process_kick_contact(assets, hero, interpreter)? {
                    if let Some(actor) = self.actors.get_mut(hero) {
                        actor.kick_contact = false;
                    }
                }
            }
            return Ok(true);
        }
        if modal || !pad.connected || pad.pressed & CROSS == 0 {
            return Ok(false);
        }
        let disabled = self
            .session_seed
            .as_ref()
            .is_some_and(|seed| seed.state.flags.get(892));
        let fade = self
            .dissolve
            .as_ref()
            .is_some_and(|fade| fade.working() != 0)
            || self
                .fade
                .get(0)
                .is_some_and(|fade| crate::fade::FadeEffect::working(fade) != 0);
        if disabled || fade {
            return Ok(false);
        }
        let actor = self.actors.get(hero).unwrap();
        let Some(file) = actor.file else {
            return Ok(false);
        };
        let Some((slot, set)) = actor
            .animation_sets
            .iter()
            .enumerate()
            .find_map(|(slot, set)| set.filter(|set| set >> 10 == 1).map(|set| (slot, set)))
        else {
            return Ok(false);
        };
        if assets.field_action_present(file.disk, set, 8)? != Some(true) {
            return Ok(false);
        }
        self.animation.move_end_differ_bits(&mut self.actors, hero);
        if let Some(actor) = self.actors.get_mut(hero) {
            actor.kick_requested = true;
            crate::animation_request_scheduler::admit_immediate(
                &mut actor.animation.field_immediate,
                5,
                FieldLasting {
                    resolution: EzResolution {
                        processor: EzProcessor::Field,
                        motion: 4,
                        group: 0,
                        index: 8,
                        set,
                        slot: slot as u8,
                    },
                    request: EzRequest {
                        request: 4,
                        play_speed: 1.,
                        flags: 6,
                        pending_blend: None,
                    },
                    pending_blend: None,
                },
            );
            // The lasting request survives the immediate kick and selects the
            // authored successor when actual motion 8 finishes.
            actor.animation.field_lasting = Some(FieldLasting {
                resolution: EzResolution {
                    processor: EzProcessor::Field,
                    motion: 1,
                    group: 0,
                    index: 1,
                    set,
                    slot: slot as u8,
                },
                request: EzRequest {
                    request: 1,
                    play_speed: 1.,
                    flags: 6,
                    pending_blend: None,
                },
                pending_blend: None,
            });
            actor.anim.set_play_speed(1.);
        }
        Ok(true)
    }

    fn process_kick_contact(
        &mut self,
        assets: &mut dyn EventAssets,
        hero: ActorId,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
    ) -> io::Result<bool> {
        let Some(actor) = self.actors.get(hero) else {
            return Ok(false);
        };
        let origin = actor.placement.position.as_array();
        let yaw = actor.placement.posture.yaw;
        let character = actor.number as u16;
        let variant = (actor.packed & 255) as u16;
        let current_events = actor.floor.land_event;
        let restricted = self
            .session_seed
            .as_ref()
            .is_some_and(|seed| seed.state.flags.get(0) || seed.state.flags.get(99));
        let mut physical_hit = None;
        if !restricted {
            // Native scans actor slots, not distance order. Three parallel
            // segments have lateral offsets -14,+14,+28 and reach 75 units.
            let candidates: Vec<_> = self
                .actors
                .iter()
                .filter(|target| {
                    target.id != hero
                        && target.clone_of.is_none()
                        && target.render.drawn(target.data_attached)
                        && target.floor.attribute & 0x40 != 0
                        && !target.anim.running().is_some_and(|clip| {
                            clip.index / 30 == 5
                                && target.animation_sets[usize::from(clip.slot)]
                                    .is_some_and(|set| set >> 10 == 1)
                        })
                })
                .filter_map(|target| {
                    target.camera_walk.map(|walk| {
                        (
                            target.id,
                            target.number as u16,
                            (target.packed & 255) as u16,
                            target.action,
                            target.placement.position.as_array(),
                            target.placement.posture.yaw,
                            walk.volume(),
                        )
                    })
                })
                .collect();
            for (_, number, sub, action, position, target_yaw, volume) in candidates {
                if !kick_hits(origin, yaw, position, target_yaw, volume) {
                    continue;
                }
                physical_hit = Some(number);
                let accepted = if number < 0x131 && sub == 0 {
                    self.request_person_reaction(assets, number, 0x0c, interpreter.as_deref_mut())?
                } else if number < 0x08cb {
                    if let Some(action) = action {
                        if self
                            .action_script_for_selection(assets, number, sub, action, 5, None)?
                            .is_some()
                        {
                            let start = PendingScriptStart {
                                mode: 12,
                                script: 0,
                                character: number,
                                variant: sub,
                            };
                            if let Some(interpreter) = interpreter.as_deref_mut() {
                                !self.start_field_script(assets, interpreter, start)?.failed
                            } else {
                                self.pending_script_starts.push(start);
                                true
                            }
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                } else {
                    false
                };
                if accepted {
                    if let Some(interpreter) = interpreter.as_deref_mut() {
                        self.dispatch_pending_script_starts(assets, interpreter)?;
                    }
                    self.play_field_kick_contact(assets, hero, number, interpreter.as_deref_mut())?;
                    return Ok(true);
                }
            }
            if let Some(number) = physical_hit {
                self.play_field_kick_contact(assets, hero, number, interpreter.as_deref_mut())?;
            }

            let (s, c) = sin_cos(yaw);
            let point = [origin[0] + 55. * s, origin[1], origin[2] + 55. * c];
            if let Some(hit) = assets.ground_height(self.map.data_map(), point)? {
                let mut started = false;
                for lane in 0..3 {
                    let event = (hit.land_event >> (8 * lane)) & 255;
                    if event != 0 && event != (current_events >> (8 * lane)) & 255 {
                        if let Some(map) = self.map.data_map() {
                            if assets.map_script(map, event)?.is_some() {
                                let start = PendingScriptStart {
                                    mode: 3,
                                    script: event,
                                    character,
                                    variant,
                                };
                                if let Some(interpreter) = interpreter.as_deref_mut() {
                                    let result =
                                        self.start_field_script(assets, interpreter, start)?;

                                    started |= !result.failed || result.duplicate_refused;
                                } else {
                                    if !self
                                        .pending_script_starts
                                        .iter()
                                        .any(|pending| pending.mode == 3 && pending.script == event)
                                    {
                                        self.pending_script_starts.push(start);
                                    }
                                    started = true;
                                }
                            }
                        }
                    }
                }
                if started {
                    return Ok(true);
                }
            }
        }
        self.check_kick_wall(assets, hero, interpreter)
    }

    fn check_kick_wall(
        &mut self,
        assets: &mut dyn EventAssets,
        hero: ActorId,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
    ) -> io::Result<bool> {
        let Some(actor) = self.actors.get(hero) else {
            return Ok(false);
        };
        let from = actor.placement.position.as_array();
        let (s, c) = sin_cos(actor.placement.posture.yaw);
        let to = [from[0] + 10. * s, from[1], from[2] + 10. * c];
        let own_group = (actor.floor.land_normal >> 24) as u8;
        let Some(hit) = assets.ground_height(self.map.data_map(), to)? else {
            return Ok(false);
        };
        if hit.payload & 0x40 == 0 {
            return Ok(false);
        }
        let mut edge = assets.kick_cross_line(self.map.data_map(), own_group, from, to)?;
        let mut group = own_group;
        if edge.is_none() && own_group != hit.group {
            group = hit.group;
            edge = assets.kick_cross_line(self.map.data_map(), group, from, to)?;
        }
        let Some(edge) = edge else { return Ok(false) };
        if !wall_faces_kick(edge.a, edge.b, from, to) {
            return Ok(false);
        }
        let edge_angle = (edge.b[2] - edge.a[2]).atan2(edge.b[0] - edge.a[0]);
        let (s, c) = sin_cos(1.5 * std::f32::consts::PI - edge_angle);
        for direction in [1., -1.] {
            let side = [
                to[0] + direction * 55. * s,
                to[1],
                to[2] + direction * 55. * c,
            ];
            if let Some(edge) = assets.kick_cross_line(self.map.data_map(), group, side, to)? {
                if wall_faces_kick(edge.a, edge.b, side, to) {
                    return Ok(false);
                }
            }
        }
        self.play_field_kick_contact(assets, hero, 1, interpreter)?;
        Ok(true)
    }

    /// CheckKickChara 3870F8..387118 and CheckKickWall 3868C0..3868E0: the
    /// rumble follows PlayEffectKick unconditionally, including when its
    /// live-duplicate gate creates nothing.
    fn play_field_kick_contact(
        &mut self,
        assets: &mut dyn EventAssets,
        hero: ActorId,
        target: u16,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
    ) -> io::Result<()> {
        self.play_field_kick_effect(assets, hero, target, interpreter)?;
        self.vibration.direct_play(10, 200, 0);
        Ok(())
    }

    fn play_field_kick_effect(
        &mut self,
        assets: &mut dyn EventAssets,
        hero: ActorId,
        target: u16,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
    ) -> io::Result<()> {
        use crate::commands::{
            actor_semantics::{ActorRef, Call, ModellingSelector},
            request::RequestOrigin,
        };
        let packed = (u32::from(target & 15) << 24) | 0x100;
        if self.actors.iter().any(|actor| {
            actor.number == 4013 && actor.field_effect && actor.packed & 0xffff_ff00 == packed
        }) {
            return Ok(());
        }
        let matrix = match self.actor_node_matrix(assets, hero, b"FootBox_R1\0\0\0\0\0\0")? {
            Some(matrix) => Some(matrix),
            None => self.actor_node_matrix(assets, hero, b"FootBox_R\0\0\0\0\0\0\0")?,
        };
        let Some(matrix) = matrix else { return Ok(()) };
        let position = crate::placement::Vector3 {
            x: matrix[0][3] + matrix[0][2],
            y: matrix[1][3] + matrix[1][2],
            z: matrix[2][3] + matrix[2][2],
        };
        let posture = self.actors.get(hero).unwrap().placement.posture;
        let variant = self.actors.empty_variant(4013, 1, 255)?;
        let actor = ActorRef {
            index: u16::MAX,
            number: 4013,
            variant,
        };
        let calls = [
            Call::CreateCharacter {
                number: 4013,
                variant,
                mask: 255,
            },
            Call::LoadModelingData {
                actor,
                modelling: ModellingSelector::Literal(1),
                second: 0,
                attach: false,
            },
            Call::LoadAnimationData {
                actor,
                slot: 3,
                set: 0x1401,
            },
            Call::AttachData {
                actor,
                no_render: false,
            },
        ];
        let origin = RequestOrigin {
            tick: self.tick,
            slot: 0,
            mode: 0,
            script: 0,
        };
        let mut created = None;
        let mut attached = true;
        for call in calls {
            if !self.apply_call_with_scripts(
                assets,
                origin,
                0x20,
                call,
                &mut created,
                None,
                interpreter.as_deref_mut(),
            )? {
                // USA CreateChrEffect293550 sends failed model/animation
                // admission or AttachData293684 to DeleteCharacter293968.
                // A queued, unattached effect must not become the duplicate
                // tested by the next contact at step1_01:388E94.
                attached = false;
                break;
            }
        }
        if !attached && created.is_some() {
            self.apply_call_with_scripts(
                assets,
                origin,
                0x20,
                Call::DeleteCharacter { actor, flags: 0 },
                &mut created,
                None,
                interpreter.as_deref_mut(),
            )?;
        }
        if let Some(id) = created.filter(|_| attached) {
            if let Some(actor) = self.actors.get_mut(id) {
                actor.packed = packed | variant;
                actor.field_effect = true;
                actor.placement.position = position;
                actor.placement.posture = posture;
                actor.rotate.set_chara_posture(posture);
            }
            self.animation.park_direct(
                &mut self.actors,
                id,
                crate::complement::AnimationRequest {
                    slot: 3,
                    index: 1,
                    behaviour: 1,
                    repeats: 0,
                    play_speed: 1.,
                    ..Default::default()
                },
            );
            // USA PlayCharacterEffect29372C..293958 installs the native
            // Life manager after this nonlooping motion. Bit0 selects all:
            // neither the animation nor the previous particle draw may hold.
            // Main's normal Stop clears FINISHED, so a later field reaper
            // cannot substitute for CharacterRun286120/298110.
            let life = self.equipment_fades.life.ensure(id)?;
            life.flags |= 1;
            life.conditions.try_reserve(2).map_err(io::Error::other)?;
            life.conditions.extend(
                [1, 0x80].map(|flags| crate::life_controller::LifeCondition {
                    kind: 6,
                    subkind: 0,
                    flags,
                    value: 4013 | ((variant & 255) << 16),
                }),
            );
        }
        // The contact caller emits its cue at388F90 after CreateChrEffect
        // returns, including the native null result. The live-duplicate gate
        // above still skips both effect creation and this cue.
        let alternate = self
            .session_seed
            .as_ref()
            .is_some_and(|seed| seed.state.flags.get(888) || seed.state.flags.get(889));
        self.kick_sound(if alternate { 22 } else { 50 }, 0x8000_0000);
        Ok(())
    }

    fn kick_sound(&mut self, id: u32, packed: u32) {
        self.push_audio_request(AudioRequestKind::SePlay {
            bank: 0,
            id,
            packed,
            positional: true,
            spatial: None,
            params: SeParams {
                p5: 0,
                p6: 0x30,
                p7: 0x40,
                p8: 0,
            },
        });
    }
}

fn kick_hits(
    origin: [f32; 3],
    yaw: f32,
    position: [f32; 3],
    target_yaw: f32,
    volume: WalkVolume,
) -> bool {
    let tip_y = origin[1] - 5.;
    if tip_y > position[1] + 30. || tip_y < position[1] - volume.height {
        return false;
    }
    let centre = move_collision_position(position, volume, target_yaw);
    let (s, c) = sin_cos(yaw);
    [-14., 14., 28.].into_iter().any(|side| {
        let from = [origin[0] + side * c, origin[2] - side * s];
        let to = [from[0] + 75. * s, from[1] + 75. * c];
        if !volume.box_shape {
            line_circle(from, to, [centre[0], centre[2]], volume.radius)
        } else {
            let (s, c) = sin_cos(target_yaw);
            let local = |p: [f32; 2]| {
                let x = p[0] - centre[0];
                let z = p[1] - centre[2];
                [x * c - z * s, x * s + z * c]
            };
            let a = local(from);
            let b = local(to);
            let corners = [
                [-volume.half_x, -volume.half_z],
                [-volume.half_x, volume.half_z],
                [volume.half_x, volume.half_z],
                [volume.half_x, -volume.half_z],
            ];
            (0..4).any(|i| line_segments(a, b, corners[i], corners[(i + 1) % 4]))
        }
    })
}
fn line_circle(a: [f32; 2], b: [f32; 2], centre: [f32; 2], radius: f32) -> bool {
    let d = [b[0] - a[0], b[1] - a[1]];
    let inside =
        |p: [f32; 2]| (p[0] - centre[0]).powi(2) + (p[1] - centre[1]).powi(2) < radius * radius;
    if inside(a) && inside(b) {
        return false;
    }
    let n = d[0] * d[0] + d[1] * d[1];
    if n == 0. {
        return false;
    }
    let t = (((centre[0] - a[0]) * d[0] + (centre[1] - a[1]) * d[1]) / n).clamp(0., 1.);
    let x = a[0] + t * d[0] - centre[0];
    let z = a[1] + t * d[1] - centre[1];
    x * x + z * z <= radius * radius
}
fn line_segments(a: [f32; 2], b: [f32; 2], c: [f32; 2], d: [f32; 2]) -> bool {
    let u = [b[0] - a[0], b[1] - a[1]];
    let v = [d[0] - c[0], d[1] - c[1]];
    let cross = |p: [f32; 2], q: [f32; 2]| p[0] * q[1] - p[1] * q[0];
    let denominator = cross(u, v);
    if denominator == 0. {
        return false;
    }
    let offset = [c[0] - a[0], c[1] - a[1]];
    let t = cross(offset, v) / denominator;
    let s = cross(offset, u) / denominator;
    (0. ..=1.).contains(&t) && (0. ..=1.).contains(&s)
}

fn wall_faces_kick(a: [f32; 3], b: [f32; 3], from: [f32; 3], to: [f32; 3]) -> bool {
    let edge = (b[2] - a[2]).atan2(b[0] - a[0]);
    let ray = (to[2] - from[2]).atan2(to[0] - from[0]);
    let angle = ((edge - ray + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
        - std::f32::consts::PI)
        .abs();
    angle > f32::from_bits(0x3f5f66f3) && angle < f32::from_bits(0x4011361e)
}

#[cfg(test)]
#[path = "../../tests/unit/world/kick_runtime/tests.rs"]
mod tests;
