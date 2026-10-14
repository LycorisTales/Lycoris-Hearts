use super::*;
use crate::{
    accuracy::AccuracyPolicy,
    actors::AttributeFacts,
    checkpoint::WorldState,
    world::{
        PlaybackPolicy,
        fall_ground::{
            BackgroundPayload, BackgroundWrite, GroundAdmission, GroundBinding, GroundFrame,
            GroundSourceIdentity, NativeHeight, PreparedGroundSource,
        },
        field_landscape,
    },
};
use std::{collections::VecDeque, sync::Arc};

struct Empty;
impl EventAssets for Empty {}

fn setup() -> io::Result<(World, ActorId)> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.actors.create(1, 0, None, 0)?;
    let id = world.actors.find(1, 0).unwrap();
    let actor = world.actors.get_mut(id).unwrap();
    actor.attach_move_collision_classes().unwrap();
    actor.data_attached = true;
    actor.attributes = Some(AttributeFacts {
        option_class: true,
        ..Default::default()
    });
    actor.setting_option_class();
    actor.floor.attribute = 2;
    actor.placement.position.y = -150.0;
    Ok((world, id))
}
fn attached_kods(count: usize, present: bool) -> Arc<[u8]> {
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&(count as u32).to_le_bytes());
    for index in 0..count {
        bytes.extend_from_slice(
            &(if index == 14 && present {
                0u32
            } else {
                u32::MAX
            })
            .to_le_bytes(),
        );
    }
    bytes.push(0);
    bytes.into()
}
fn actor_words(actor: &Actor) -> Vec<u32> {
    let mut words = Vec::new();
    actor.fold_fall_digest(&mut |word| words.push(word));
    words
}

#[test]
fn automatic_clip_admission_uses_actual_active_slot_and_native_missing_member() -> io::Result<()> {
    let (mut world, id) = setup()?;
    let actor = world.actors.get_mut(id).unwrap();
    actor.animation_sets[1] = Some((1 << 10) | 1111);
    actor.animation.loaded_sources[1] = Some(attached_kods(15, true));
    actor.animation_sets[6] = Some((1 << 10) | 7);
    actor.animation.motion_active_slot = 6;
    actor.animation.loaded_sources[6] = Some(attached_kods(8, false));
    assert_eq!(
        automatic_motion(actor)?,
        AutomaticMotion {
            kind: 1,
            clip7: Some(false)
        }
    );
    actor.animation.loaded_sources[6] = Some(attached_kods(15, true));
    assert_eq!(
        automatic_motion(actor)?,
        AutomaticMotion {
            kind: 1,
            clip7: Some(true)
        }
    );
    world.fall_option_stage(&mut Empty)?;
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.animation.motion_active_slot, 6);
    let (priority, row) = actor
        .animation
        .field_immediate
        .expect("logical SwitchMotionGrp row");
    assert_eq!(priority, 8);
    assert_eq!((row.resolution.motion, row.resolution.group), (3, 0));
    assert_eq!((row.request.flags, row.request.play_speed), (0x16, 1.0));
    assert_eq!(
        actor.fall.as_ref().unwrap().section,
        0,
        "Option queues; it does not run Main or A0 early"
    );
    assert_eq!(actor.fall.as_ref().unwrap().flags & 8, 8);
    assert_eq!(actor.anim.counter(), 0.0);
    Ok(())
}

#[test]
fn missing_motion_source_is_lazy_and_refusal_preserves_actor_and_immediate_row() -> io::Result<()> {
    let (mut world, id) = setup()?;
    world.actors.get_mut(id).unwrap().animation_sets[6] = Some(1 << 10);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .motion_active_slot = 6;
    // Missing RCAD/SAF answers are not required before the native branch.
    world.actors.get_mut(id).unwrap().floor.climb_limit = 200.0;
    world.fall_option_stage(&mut Empty)?;
    world.actors.get_mut(id).unwrap().floor.climb_limit = 100.0;
    let before = world.actors.get(id).unwrap().clone();
    let query = world.background_query.clone();
    let error = world.fall_option_stage(&mut Empty).unwrap_err();
    assert!(error.to_string().contains("AM02"));
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor_words(actor), actor_words(&before));
    assert_eq!(
        actor.animation.field_immediate,
        before.animation.field_immediate
    );
    assert_eq!(world.background_query, query);
    Ok(())
}

#[test]
fn land_and_jump_conditional_battle_tail_are_one_actor_transaction() -> io::Result<()> {
    let (mut world, id) = setup()?;
    let actor = world.actors.get_mut(id).unwrap();
    actor.fall.as_mut().unwrap().section = 3;
    actor.fall.as_mut().unwrap().velocity = NativeQuad::from_f32([2.0, 3.0, 4.0, 1.0]);
    let before = actor.clone();
    let query = world.background_query.clone();
    let error = world
        .apply_fall_control_with_battle_flag(&mut Empty, id, FallControl::Land, Some(true))
        .unwrap_err();
    assert!(error.to_string().contains("AM02"));
    assert!(error.to_string().contains("502"));
    assert_eq!(
        actor_words(world.actors.get(id).unwrap()),
        actor_words(&before)
    );
    assert_eq!(
        world.actors.get(id).unwrap().animation.motion_speed,
        before.animation.motion_speed
    );
    assert_eq!(
        world.actors.get(id).unwrap().floor.attribute,
        before.floor.attribute
    );
    assert_eq!(world.background_query, query);
    world.apply_fall_control_with_battle_flag(&mut Empty, id, FallControl::Land, Some(false))?;
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.floor.attribute & 2, 0);
    assert_eq!(actor.fall.as_ref().unwrap().section, 10);
    assert_eq!(actor.fall_flags_0c() & 33, 32);
    assert_eq!(actor.animation.motion_speed.restore, 1.0);
    // Disabled primary Height returns the handler Y, so distance0 takes cap1.5.
    world.apply_fall_control_with_battle_flag(
        &mut Empty,
        id,
        FallControl::JumpDown { speed: 2.0 },
        Some(false),
    )?;
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.fall.as_ref().unwrap().section, 12);
    assert_eq!(actor.animation.motion_speed.fall, 1.5);
    assert_eq!(actor.fall.as_ref().unwrap().jump_term(), 0.0);
    Ok(())
}

#[test]
fn absent_move_jump_returns_before_flag_but_land_still_reaches_flag() -> io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.actors.create(1, 0, None, 0)?;
    let id = world.actors.find(1, 0).unwrap();
    world.apply_fall_control_with_battle_flag(
        &mut Empty,
        id,
        FallControl::JumpDown { speed: f32::NAN },
        None,
    )?;
    let error = world
        .apply_fall_control_with_battle_flag(&mut Empty, id, FallControl::Land, None)
        .unwrap_err();
    assert!(error.to_string().contains("flag220"));
    assert!(world.actors.get(id).unwrap().fall.is_none());
    world.apply_fall_control_with_battle_flag(&mut Empty, id, FallControl::Land, Some(false))?;
    Ok(())
}

#[test]
fn normal_actor_route_runs_fall_with_idle_ordinary_move_and_restores_future() -> io::Result<()> {
    let (mut world, id) = setup()?;
    assert_eq!(world.actors.get(id).unwrap().movement.state(), 0);
    world.run_actors(&mut Empty, 1.0)?;
    assert_eq!(
        world.actors.get(id).unwrap().fall.as_ref().unwrap().section,
        2,
        "Option automatic no-motion arm executes after the first Move tail"
    );
    let saved = WorldState::capture(&world);
    let mut future = Vec::new();
    for _ in 0..3 {
        world.run_actors(&mut Empty, 1.0)?;
        let actor = world.actors.get(id).unwrap();
        future.push((
            world.seeded_digest("fall-future".into()),
            actor.local_position(),
            actor_words(actor),
        ));
    }
    assert!(world.actors.get(id).unwrap().local_position().y < -150.0);
    saved.restore(&mut world)?;
    for (digest, position, words) in future {
        world.run_actors(&mut Empty, 1.0)?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(world.seeded_digest("fall-future".into()), digest);
        assert_eq!(actor.local_position(), position);
        assert_eq!(actor_words(actor), words);
        assert_eq!(actor.movement.state(), 0);
    }
    Ok(())
}

#[test]
fn fall_set_and_add_differ_keep_section_specific_vertical_ownership() -> io::Result<()> {
    let (mut world, id) = setup()?;
    for (section, expected) in [
        (2, [5.0, 7.0, 9.0]),
        (12, [7.0, 7.0, 13.0]),
        (0, [7.0, 3.0, 13.0]),
    ] {
        let actor = world.actors.get_mut(id).unwrap();
        actor.animation.root_delta = [2.0, 3.0, 4.0];
        actor.animation.root_delta_world_space = false;
        let mut fall = FallController::fresh();
        fall.section = section;
        fall.output = NativeQuad::from_f32([5.0, 7.0, 9.0, 1.0]);
        let ctx = actor_context(actor);
        publish_fall_differ(actor, &fall, &ctx)?;
        assert_eq!(actor.animation.root_delta, expected);
        assert!(actor.animation.root_delta_native_frame);
    }
    Ok(())
}

#[test]
fn parented_animation_does_not_refuse_a_zero_fall_addition() -> io::Result<()> {
    use crate::placement::{AttachedTransform, Placement, Posture, Vector3};
    for background in [false, true] {
        for sync in [0.25, 0.5] {
            let (mut world, id) = setup()?;
            world.actors.create(2, 0, None, 0)?;
            let parent = world.actors.find(2, 0).unwrap();
            let actor = world.actors.get_mut(id).unwrap();
            let transform = AttachedTransform {
                local: Placement {
                    position: Vector3::new(5.0, 6.0, 7.0),
                    posture: Posture::from_yaw(0.25),
                },
                resolved: true,
                ..Default::default()
            };
            actor.attachment = Some(if background {
                Attachment::BackgroundRoot {
                    name: [0; 16],
                    transform,
                }
            } else {
                Attachment::CharacterBone {
                    parent,
                    bone: [0; 16],
                    transform,
                }
            });
            actor.placement.posture = Posture::from_yaw(0.75);
            actor.animation.root_delta = [2.0, 3.0, 4.0];
            actor.animation.root_delta_world_space = false;
            let before = actor.clone();
            // A normal Move/Fall transaction must commit even when its sole
            // movement belongs to animation on a parented actor. Previously
            // AM02 rolled back Move and Fall on every such frame.
            world.fall_move_actor(&mut Empty, id, sync)?;
            let actor = world.actors.get(id).unwrap();
            assert_eq!(actor.fall.as_ref().unwrap().clock(), sync);
            assert_eq!(actor.animation.root_delta, before.animation.root_delta);
            assert_eq!(actor.attachment, before.attachment);
            assert!(actor.animation.root_delta_native_frame);
            assert_eq!(actor.local_position(), before.local_position());
        }
    }
    Ok(())
}

#[test]
fn ordinary_fall_discards_vertical_output_before_admitting_parent_transforms() -> io::Result<()> {
    let (mut world, id) = setup()?;
    let actor = world.actors.get_mut(id).unwrap();
    actor.attachment = Some(Attachment::BackgroundRoot {
        name: [0; 16],
        transform: Default::default(),
    });
    actor.animation.root_delta = [2.0, 3.0, 4.0];
    let mut fall = FallController::fresh();
    fall.output = NativeQuad::from_f32([0.0, 12.0, 0.0, 1.0]);
    let context = actor_context(actor);
    publish_fall_differ(actor, &fall, &context)?;
    assert_eq!(actor.animation.root_delta, [2.0, 3.0, 4.0]);
    Ok(())
}

#[test]
fn zero_fall_addition_still_normalizes_an_incoming_world_space_move() -> io::Result<()> {
    let (mut world, id) = setup()?;
    let actor = world.actors.get_mut(id).unwrap();
    actor.placement.posture = crate::placement::Posture::from_yaw(std::f32::consts::FRAC_PI_2);
    actor.animation.root_delta = [2.0, 3.0, 4.0];
    actor.animation.root_delta_world_space = true;
    let context = actor_context(actor);
    publish_fall_differ(actor, &FallController::fresh(), &context)?;
    assert!(!actor.animation.root_delta_world_space);
    for (actual, expected) in actor.animation.root_delta.into_iter().zip([-4.0, 3.0, 2.0]) {
        assert!(
            (actual - expected).abs() < 0.00001,
            "{actual} != {expected}"
        );
    }
    Ok(())
}

#[test]
fn collision_publishes_reciprocal_velocity_and_full_quaternion_for_next_option() -> io::Result<()> {
    let (mut world, id) = setup()?;
    for (sync, expected) in [
        (3.0, [0.33333334, 0.6666667, 1.0, 0.0]),
        (-2.0, [-0.5, -1.0, -1.5, 0.0]),
    ] {
        let actor = world.actors.get_mut(id).unwrap();
        actor.animation.root_delta = [1.0, 2.0, 3.0];
        actor.placement.posture = crate::placement::Posture {
            pitch: 0.4,
            yaw: 0.2,
            roll: 0.1,
        };
        let quaternion = crate::dynamics::root_quaternion([0.4, 0.2, 0.1]);
        world.floor_stage(&mut Empty, sync)?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.floor.previous_velocity, expected);
        assert_eq!(actor.floor.previous_posture, quaternion);
        assert_ne!(quaternion[3], 1.0);
    }
    let before = world.actors.get(id).unwrap().floor.clone();
    let query = world.background_query.clone();
    assert!(
        world
            .floor_stage(&mut Empty, 0.0)
            .unwrap_err()
            .to_string()
            .contains("AM02")
    );
    assert_eq!(world.actors.get(id).unwrap().floor, before);
    assert_eq!(world.background_query, query);
    Ok(())
}

#[test]
fn ordinary_move_pause_and_controller_pause_have_distinct_native_effects() -> io::Result<()> {
    let (mut world, id) = setup()?;
    world.fall_option_stage(&mut Empty)?;
    world
        .actors
        .get_mut(id)
        .unwrap()
        .movement
        .straight_move(crate::movement::straight_set_param(
            [1.0, 0.0, 0.0, 1.0],
            None,
            None,
            None,
            3.0,
        ));
    let input = world.move_tick_input(id);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .movement
        .move_pause(1, &input);
    let before = world.actors.get(id).unwrap().fall.clone();
    world.move_stage(&mut Empty, 1.0)?;
    assert_eq!(world.actors.get(id).unwrap().fall, before);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .movement
        .move_pause(0, &input);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .fall
        .as_mut()
        .unwrap()
        .flags |= 32;
    world.move_stage(&mut Empty, 1.0)?;
    assert_eq!(
        world.actors.get(id).unwrap().fall.as_ref().unwrap().clock(),
        0.0
    );
    assert!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .root_delta_native_frame
    );
    Ok(())
}

#[derive(Clone)]
struct LateFailureSource {
    rows: VecDeque<NativeHeight>,
    runtime: field_landscape::Runtime,
}
fn resource() -> super::super::MapResource {
    super::super::MapResource {
        map: 8,
        serial: 17,
        disk: None,
    }
}
fn identity() -> GroundSourceIdentity {
    GroundSourceIdentity {
        resource: resource(),
        archive_digest: [5; 32],
        geometry_digest: Some([6; 32]),
    }
}
impl PreparedGroundSource for LateFailureSource {
    fn admission(&self) -> GroundAdmission {
        GroundAdmission::Enabled {
            resource: resource(),
            geometry_digest: [6; 32],
        }
    }
    fn identity(&self) -> Option<GroundSourceIdentity> {
        Some(identity())
    }
    fn height(&mut self, _: NativeQuad) -> io::Result<NativeHeight> {
        self.runtime.groups[0].origin[1] += 1.0;
        self.rows
            .pop_front()
            .ok_or_else(|| gap("fixture late prediction height refused"))
    }
    fn cross_line(
        &mut self,
        _: u8,
        _: NativeQuad,
        _: NativeQuad,
    ) -> io::Result<Option<crate::movement::CrossSegment>> {
        Ok(None)
    }
    fn runtime(&self) -> io::Result<Option<field_landscape::Runtime>> {
        Ok(Some(self.runtime.clone()))
    }
}
struct LateFailureAssets(LateFailureSource);
impl EventAssets for LateFailureAssets {
    fn prepare_native_fall_ground(
        &mut self,
        _: GroundBinding,
        _: Option<&field_landscape::Runtime>,
        _: &GroundFrame,
    ) -> io::Result<Box<dyn PreparedGroundSource>> {
        Ok(Box::new(self.0.clone()))
    }
}

#[test]
fn late_prediction_refusal_discards_actor_query_runtime_and_preview_candidate() -> io::Result<()> {
    for preview in [false, true] {
        let (mut world, id) = setup()?;
        if preview {
            world.policy.accuracy = AccuracyPolicy::Preview;
        }
        world.map.slots =
            crate::background::BackgroundSlots::from_slots(std::array::from_fn(|slot| {
                crate::background::BackgroundSlot {
                    map: if slot == 0 { 8 } else { 0 },
                    status: if slot == 0 { 0x40 } else { 0 },
                    flags: 0,
                    resource: (slot == 0).then_some(resource()),
                }
            }));
        super::super::background_global::attach_owner(
            &mut world.map.background_globals,
            resource(),
            &super::super::background_global::PreparedRbad::Absent,
        )?;
        let actor = world.actors.get_mut(id).unwrap();
        actor.floor.landscape_follow = true;
        actor.floor.group = 4;
        world.apply_fall_control_with_battle_flag(
            &mut Empty,
            id,
            FallControl::SetInertiaMove {
                velocity: [0.0, -7.0, 5.0],
                flag: false,
            },
            Some(false),
        )?;
        let before = world.actors.get(id).unwrap().clone();
        let query = world.background_query.clone();
        let rng = world.faces.fast_random_state();
        let mut runtime = field_landscape::Runtime::new(resource());
        runtime.ground_source = Some(identity());
        runtime.groups.push(field_landscape::Group {
            flags: 0x70,
            origin: [0.0; 3],
        });
        let mut payload = BackgroundPayload::reset(false);
        payload.words_1430_145f[0] = 0x0400_0021;
        let source = LateFailureSource {
            runtime,
            rows: VecDeque::from([NativeHeight {
                height: 0.0,
                cache_write: BackgroundWrite::Replace(payload),
                source: Some(identity()),
            }]),
        };
        let mut assets = LateFailureAssets(source);
        let result = world.apply_fall_control_with_battle_flag(
            &mut assets,
            id,
            FallControl::FallStart {
                params: [15.0, 50.0, -1.0, -1.0],
            },
            Some(false),
        );
        if preview {
            assert!(!result?);
        } else {
            assert!(result.unwrap_err().to_string().contains("AM02"));
        }
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor_words(actor), actor_words(&before));
        assert_eq!(
            actor.animation.field_immediate,
            before.animation.field_immediate
        );
        assert_eq!(actor.animation.motion_speed, before.animation.motion_speed);
        assert_eq!(actor.floor, before.floor);
        assert_eq!(world.background_query, query);
        assert!(world.map.landscape_runtimes.is_empty());
        assert_eq!(world.faces.fast_random_state(), rng);
        assert_eq!(assets.0.runtime.groups[0].origin, [0.0; 3]);
    }
    Ok(())
}

#[test]
fn ordinary_fall_continues_after_an_earlier_collision_owner_and_restores_both_future_poses()
-> io::Result<()> {
    let (mut world, first) = setup()?;
    let crate::actors::CreateOutcome::Created(second) = world.actors.create(2, 0, None, 0)? else {
        return Err(io::Error::other("second Fall actor creation refused"));
    };
    let actor = world.actors.get_mut(second).unwrap();
    actor.attach_move_collision_classes().unwrap();
    actor.data_attached = true;
    actor.attributes = Some(AttributeFacts {
        option_class: true,
        ..Default::default()
    });
    actor.setting_option_class();
    actor.floor.attribute = 2;
    actor.placement.position = crate::placement::Vector3::new(100.0, -150.0, 0.0);
    world.run_actors(&mut Empty, 1.0)?;
    for id in [first, second] {
        assert_eq!(
            world.actors.get(id).unwrap().fall.as_ref().unwrap().section,
            2
        );
    }
    let saved = WorldState::capture(&world);
    let mut future = Vec::new();
    for _ in 0..4 {
        world.run_actors(&mut Empty, 1.0)?;
        future.push((
            world.seeded_digest("two ordinary Fall owners".into()),
            [first, second].map(|id| world.actors.get(id).unwrap().local_position()),
        ));
    }
    assert!(
        future
            .last()
            .unwrap()
            .1
            .iter()
            .all(|position| position.y < -150.0)
    );
    saved.restore(&mut world)?;
    for (digest, positions) in future {
        world.run_actors(&mut Empty, 1.0)?;
        assert_eq!(
            world.seeded_digest("two ordinary Fall owners".into()),
            digest
        );
        assert_eq!(
            [first, second].map(|id| world.actors.get(id).unwrap().local_position()),
            positions
        );
    }
    Ok(())
}
