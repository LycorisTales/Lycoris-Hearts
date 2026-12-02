use super::{
    EventAssets, PendingScriptStart, World,
    audio::{AudioRequestKind, SeParams},
};
use crate::{
    actors::ActorId,
    animation_driver::{EzProcessor, EzResolution, FieldLasting},
    complement::EzRequest,
    fall_control::ee,
    movement::{WalkVolume, chr_collision},
    pad::{CROSS, Ps2PadState},
};
use std::io;

impl World {
    /// The field effect manager's initialization. These permanent data-center
    /// references precede ordinary impact creation; each private character
    /// effect adds/releases its own counted references.
    pub(crate) fn initialize_field_effect_resources(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<()> {
        if self.field_active || !assets.character_file_source_owned() {
            return Ok(());
        }
        // This is the field bootstrap's host preparation boundary. Data-center
        // indexing precedes initialization; direct common admissions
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

    /// The field effect manager's exit clears only its permanent model 1 /
    /// animation 1401 bits. Counted live actor owners remain admitted.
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

    /// Runs before field locomotion. True means the kick-motion branch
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
        // The kick branch needs a land collision class and a running motion
        // whose low 24 bits are 8.
        let kicking = actor.collision_present
            && actor
                .anim
                .running()
                .is_some_and(|clip| clip.index & 0x00ff_ffff == 8);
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
        // The fade test asks slot 0 only, the colour fade (battle-in is slot
        // 1, dissolves slot 2).
        let fade = self
            .fade
            .get(0)
            .is_some_and(|fade| crate::fade::FadeEffect::working(fade) != 0);
        // The game's kick wait must be 0.
        if disabled || fade || self.application.field_game.kick_wait != 0.0 {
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
            // The lasting request is the Run's
            // own motion/group with play speed 1.0, which the caller
            // (`run_field_control`) installs.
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
        // The kicker's model position and its yaw (the Euler yaw of its
        // handler's rotation).
        let origin = actor.placement.position.as_array();
        let yaw = super::fall_control::chara_rotate2(actor)[1];
        let character = actor.number as u16;
        let variant = (actor.packed & 255) as u16;
        let current_events = actor.floor.land_event;
        let restricted = self
            .session_seed
            .as_ref()
            .is_some_and(|seed| seed.state.flags.get(0) || seed.state.flags.get(99));
        let mut physical_hit = None;
        if !restricted {
            // The scan follows actor slots, not distance order. Three parallel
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
                            // The target's position is its handler's
                            // translation; the collision line test turns by
                            // the target's yaw.
                            super::fall_control::handler_translation(target),
                            super::fall_control::chara_rotate2(target)[1],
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

            // The kick event probe: the model object's matrix rows times (0, 0,
            // 55, 1) on VU0 — `vmul` each row, `vadday`, `vmaddaz` by 1,
            // `vmaddw` by 1.
            let root = self
                .actors
                .get(hero)
                .map_or(crate::dynamics::IDENTITY, |actor| actor.hierarchy_root());
            let point = kick_event_probe(&root);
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
        // The wall probe: fast sine/cosine of the yaw, then
        // the mula.s/madd.s turn of (0, 0, 10) and add.s of the position.
        let to = kick_probe(from, actor.placement.posture.yaw, 10.0);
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
        // Fast sine/cosine of wrap(3pi/2 - edge) turns (0, 0, 55) onto `to`;
        // the mirror through `to` takes two sub.s.
        let edge_angle = wall_edge_angle(edge.a, edge.b);
        let first = kick_probe(
            to,
            wrap_tau(ee::sub(f32::from_bits(0x4096_cbe4), edge_angle)),
            55.0,
        );
        let second: [f32; 3] =
            std::array::from_fn(|lane| ee::sub(to[lane], ee::sub(first[lane], to[lane])));
        for side in [first, second] {
            if let Some(edge) = assets.kick_cross_line(self.map.data_map(), group, side, to)? {
                if wall_faces_kick(edge.a, edge.b, side, to) {
                    return Ok(false);
                }
            }
        }
        self.play_field_kick_contact(assets, hero, 1, interpreter)?;
        Ok(true)
    }

    /// Character and wall kicks alike: the rumble follows the kick effect
    /// unconditionally, including when its live-duplicate gate creates nothing.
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
                // A failed model/animation admission or attach deletes the
                // effect character. A queued, unattached effect must not
                // become the duplicate tested by the next contact.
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
            // Playing the effect installs the Life manager after this
            // nonlooping motion. Bit 0 selects all: neither the animation nor
            // the previous particle draw may hold. The normal Stop clears
            // FINISHED, so a later field reaper cannot substitute for the
            // effect's own run.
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
        // The contact caller emits its cue after effect creation returns,
        // including a null result. The live-duplicate gate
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
            in_world: true,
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

/// The kick event's probe point: lane i = ((m[i][0] * 0 + m[i][1] * 0) +
/// 1 * (m[i][2] * 55)) + 1 * (m[i][3] * 1), VU0.
fn kick_event_probe(root: &crate::dynamics::Matrix) -> [f32; 3] {
    use crate::vu0;
    let probe = [0.0, 0.0, 55.0, 1.0];
    std::array::from_fn(|lane| {
        let row: [f32; 4] =
            std::array::from_fn(|column| vu0::mul(root[lane][column], probe[column]));
        vu0::madd(
            vu0::madd(vu0::add(row[0], row[1]), 1.0, row[2]),
            1.0,
            row[3],
        )
    })
}

/// The three kick lines. Each starts at the kicker's position and ends at the
/// tip: (0, 0, 75) turned by the fast sine/cosine of the yaw
/// (`mula.s`/`madd.s`), `add.s` of the position, y less 5. The lines are
/// offset by -1, +1 and +2 times (0, 0, 14) turned by pi/2 + yaw
/// (`sub.s`/`add.s` lanes). Returns the lines' x/z and the tip's y.
fn kick_lines(origin: [f32; 3], yaw: f32) -> ([[chr_collision::Point; 2]; 3], f32) {
    let [cosine, sine] = crate::particles::math::fast_sincos(yaw);
    let reach_x = ee::add(ee::mul(0.0, cosine), ee::mul(75.0, sine));
    let reach_z = ee::add(ee::mul(0.0, ee::neg(sine)), ee::mul(75.0, cosine));
    let tip = [
        ee::add(reach_x, origin[0]),
        ee::sub(ee::add(0.0, origin[1]), 5.0),
        ee::add(reach_z, origin[2]),
    ];
    let [cosine, sine] =
        crate::particles::math::fast_sincos(ee::add(f32::from_bits(0x3fc9_0fdb), yaw));
    let side_x = ee::add(ee::mul(0.0, cosine), ee::mul(14.0, sine));
    let side_z = ee::add(ee::mul(0.0, ee::neg(sine)), ee::mul(14.0, cosine));
    let twice_x = ee::add(side_x, side_x);
    let twice_z = ee::add(side_z, side_z);
    let line = |op: fn(f32, f32) -> f32, x: f32, z: f32| {
        [
            [op(origin[0], x), op(origin[2], z)],
            [op(tip[0], x), op(tip[2], z)],
        ]
    };
    (
        [
            line(ee::sub, side_x, side_z),
            line(ee::add, side_x, side_z),
            line(ee::add, twice_x, twice_z),
        ],
        tip[1],
    )
}

/// The tip's y must not be `c.lt.s` above 30 + the target's y nor below its
/// y less the walk height; then the lines go in order through the collision
/// line test until one crosses. `position` is the target model's translation.
fn kick_hits(
    origin: [f32; 3],
    yaw: f32,
    position: [f32; 3],
    target_yaw: f32,
    volume: WalkVolume,
) -> bool {
    let (lines, tip_y) = kick_lines(origin, yaw);
    if ee::lt(ee::add(30.0, position[1]), tip_y) {
        return false;
    }
    if ee::lt(tip_y, ee::sub(position[1], volume.height)) {
        return false;
    }
    lines.into_iter().any(|[start, end]| {
        chr_collision::check_collision_and_line(position, target_yaw, volume, start, end)
    })
}

/// Fast sine/cosine of `yaw`, (0, 0, `reach`) turned by mula.s/madd.s (0 * cos + reach * sin,
/// 0 * -sin + reach * cos), then add.s of `origin`.
fn kick_probe(origin: [f32; 3], yaw: f32, reach: f32) -> [f32; 3] {
    let [cosine, sine] = crate::particles::math::fast_sincos(yaw);
    let x = ee::add(ee::mul(0.0, cosine), ee::mul(reach, sine));
    let z = ee::add(ee::mul(0.0, ee::neg(sine)), ee::mul(reach, cosine));
    [
        ee::add(x, origin[0]),
        ee::add(0.0, origin[1]),
        ee::add(z, origin[2]),
    ]
}

/// `fmodf` by 2pi, add.s 2pi when negative.
fn wrap_tau(angle: f32) -> f32 {
    const TAU: f32 = f32::from_bits(0x40c9_0fdb);
    let angle = super::fall_ground::fmodf(angle, TAU);
    if ee::lt(angle, 0.0) {
        ee::add(angle, TAU)
    } else {
        angle
    }
}

/// `atan2f(z, x)` of the crossed edge's sub.s direction.
fn wall_edge_angle(a: [f32; 3], b: [f32; 3]) -> f32 {
    super::fall_ground::atan2f(ee::sub(b[2], a[2]), ee::sub(b[0], a[0]))
}

/// Edge and ray headings by atan2f, each wrapped into [0, 2pi), the sub.s arc
/// folded past pi, abs.s, then strictly between 0x3F5F66F3 and 0x4011361E.
fn wall_faces_kick(a: [f32; 3], b: [f32; 3], from: [f32; 3], to: [f32; 3]) -> bool {
    const PI: f32 = f32::from_bits(0x4049_0fdb);
    const TAU: f32 = f32::from_bits(0x40c9_0fdb);
    let edge = wrap_tau(wall_edge_angle(a, b));
    let ray = wrap_tau(super::fall_ground::atan2f(
        ee::sub(to[2], from[2]),
        ee::sub(to[0], from[0]),
    ));
    let mut angle = ee::sub(edge, ray);
    if ee::lt(angle, 0.0) {
        angle = ee::sub(ray, edge);
    }
    if ee::lt(PI, angle) {
        angle = ee::sub(TAU, angle);
    }
    ee::lt(f32::from_bits(0x3f5f66f3), angle) && ee::lt(angle, f32::from_bits(0x4011361e))
}

#[cfg(test)]
#[path = "../../tests/unit/world/kick_runtime/tests.rs"]
mod tests;
