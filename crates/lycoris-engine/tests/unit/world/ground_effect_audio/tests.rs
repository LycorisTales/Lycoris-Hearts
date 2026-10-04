use super::*;

struct FootAssets {
    tree: std::sync::Arc<crate::particles::tree::Hierarchy>,
    probes: Vec<[f32; 3]>,
}

impl EventAssets for FootAssets {
    fn actor_node_tree(
        &mut self,
        _: lycoris_core::DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<std::sync::Arc<crate::particles::tree::Hierarchy>>> {
        Ok(Some(self.tree.clone()))
    }

    fn ground_effect_height(
        &mut self,
        _: Option<u32>,
        point: [f32; 3],
        _: f32,
    ) -> io::Result<Option<f32>> {
        self.probes.push(point);
        Ok(Some(1.0))
    }
}

fn foot_fixture() -> io::Result<(World, ActorId, FootAssets)> {
    use crate::{
        actors::{AttributeFacts, CreateOutcome},
        world::PlaybackPolicy,
    };
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.field_active = true;
    world.map.displayed = Some(14);
    let file = crate::placement::character_file(1062, lycoris_core::GameBuild::Usa);
    let CreateOutcome::Created(id) = world.actors.create(1062, 0, file, 0)? else {
        return Err(io::Error::other("footstep fixture actor refused"));
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.collision_present = true;
    actor.render.differential_motion = true;
    actor.floor.attribute = 2;
    actor.floor.landscape_follow = false;
    actor.floor.land_normal = 1;
    actor.floor_hit = true;
    actor.ground_effect_enabled = true;
    actor.ground_airborne_mask = 1;
    actor.attributes = Some(AttributeFacts {
        ground_effect: true,
        ground_sound_flags: 0,
        ..Default::default()
    });
    let tree = std::sync::Arc::new((
        vec![FOOT_NODES[0]],
        vec![crate::dynamics::NodeChannels {
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            pivot: crate::dynamics::IDENTITY,
            runtime_root: true,
        }],
        vec![None],
        vec![0],
    ));
    Ok((
        world,
        id,
        FootAssets {
            tree,
            probes: Vec::new(),
        },
    ))
}

fn native_walk(world: &mut World, assets: &mut FootAssets, sync: f32) -> io::Result<()> {
    use crate::animation_driver::AnimationStage::*;
    // Native movement and ground audio share gfSyncCount. Move's input reads
    // the world clock; keep it equal to this explicitly selected stage clock.
    world.game_speed = sync / world.policy.frame_scale;
    world.run_actor_stages(
        assets,
        sync,
        None,
        &[Move, Rotate, HeadLookStep, HeadLookApply, Collision, Differ],
        false,
    )
}

#[test]
fn native_walk_sounds_pending_step_before_collision_and_consumes_differ() -> io::Result<()> {
    let (mut world, id, mut assets) = foot_fixture()?;
    assert!(world.actors.get_mut(id).unwrap().movement.straight_move(
        crate::movement::straight_set_param([6.0, 0.0, 0.0, 1.0], None, None, None, 100.0),
    ));
    let saved = crate::checkpoint::WorldState::capture(&world);
    let mut traces = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
            assets.probes.clear();
        }
        native_walk(&mut world, &mut assets, 2.0)?;
        // GroundEffect6800 reads the previous collision contact and the
        // pre-reflection foot node. Differ12 / sync2 is walking speed6.
        assert_eq!(assets.probes, vec![[0.0; 3]]);
        let steps: Vec<_> = world
            .audio_requests
            .iter()
            .filter_map(|request| {
                if let audio::AudioRequestKind::SePlay { bank: 8, id, .. } = request.kind {
                    Some(id)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            steps,
            vec![0],
            "one walk sound, no duplicate global ground pass"
        );
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.placement.position.x, 12.0);
        assert_eq!(actor.animation.root_delta, [0.0; 3]);
        assert_eq!(actor.ground_airborne_mask, 0);
        traces.push(world.seeded_digest("native ground before differ".into()));
    }
    assert_eq!(traces[0], traces[1]);
    Ok(())
}

#[test]
fn native_ground_warmup_runs_once_and_respects_character_manager_admission() -> io::Result<()> {
    for mode in 0..4 {
        let (mut world, id, mut assets) = foot_fixture()?;
        let actor = world.actors.get_mut(id).unwrap();
        actor.ground_effect_warmup = 3;
        match mode {
            1 => actor.data_attached = false,
            2 => actor.render.no_render = true,
            3 => actor.halt_mask = 8,
            _ => {}
        }
        native_walk(&mut world, &mut assets, 1.0)?;
        assert_eq!(
            world.actors.get(id).unwrap().ground_effect_warmup,
            if mode == 0 { 2 } else { 3 }
        );
        assert!(assets.probes.is_empty());
    }
    Ok(())
}

#[test]
fn ground_run_keeps_disabled_cleanup_inside_the_outer_mode_gate() -> io::Result<()> {
    let (mut world, id, mut assets) = foot_fixture()?;
    let actor = world.actors.get_mut(id).unwrap();
    actor.ground_effect_enabled = false;
    actor.ground_effect_warmup = 3;
    actor.ground_navigator_pulse = true;
    actor.collision_present = false;
    actor.ground_water = Some(crate::actors::GroundWaterEffectState {
        scale: [1.0; 4],
        instance: Some(7),
    });
    world.map.transition = Some(crate::world::MapTransition {
        from_slot: 0,
        to_slot: 0,
        map: 14,
        started_tick: 0,
        fade_frames: 0,
        state: 3,
        flags: 0,
        script_file_wait_remaining: 0,
        saved_model_fast: false,
    });
    world.ground_effects_stage_selected(&mut assets, None, 1.0, Some(id))?;
    assert_eq!(
        world.actors.get(id).unwrap().ground_water.unwrap().instance,
        Some(7)
    );
    world.map.transition = None;
    world.map.slots = crate::background::BackgroundSlots::from_slots(std::array::from_fn(|_| {
        crate::background::BackgroundSlot {
            map: 0,
            status: 0x2000,
            flags: 0,
            resource: None,
        }
    }));
    // Outside mode3..8, disabled cleanup precedes the unavailable slot0,
    // absent Collision and warmup gates. An absent instance still unlatches.
    world.ground_effects_stage_selected(&mut assets, None, 1.0, Some(id))?;
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.ground_water.unwrap().instance, None);
    assert_eq!(actor.ground_effect_warmup, 3);
    assert!(actor.ground_navigator_pulse);
    // An enabled effect must retain warmup while slot0 is unavailable,
    // even when MapState still has its displayed-map identifier.
    let actor = world.actors.get_mut(id).unwrap();
    actor.ground_effect_enabled = true;
    actor.collision_present = true;
    world.ground_effects_stage_selected(&mut assets, None, 1.0, Some(id))?;
    assert_eq!(world.actors.get(id).unwrap().ground_effect_warmup, 3);
    assert!(assets.probes.is_empty());
    Ok(())
}

#[test]
fn ground_run_uses_current_hierarchy_and_sounds_before_navigator_pulse() -> io::Result<()> {
    let (mut world, id, mut assets) = foot_fixture()?;
    let actor = world.actors.get_mut(id).unwrap();
    actor.set_local_position(crate::placement::Vector3::new(900.0, 90.0, 800.0));
    actor.run_display_matrix();
    actor.set_local_position(crate::placement::Vector3::new(30.0, 0.0, 40.0));
    actor.animation.root_delta = [6.0, 0.0, 0.0];
    actor.ground_navigator_pulse = true;
    actor.ground_effect_warmup = 1;
    let origin = world.ground_effect_origin(&mut assets, id)?;
    assert_eq!(origin.position.as_array(), [30.0, 0.0, 40.0]);
    // The final warmup decrement suppresses every effect in this Run.
    world.ground_effects_stage_selected(&mut assets, None, 1.0, Some(id))?;
    assert_eq!(world.actors.get(id).unwrap().ground_effect_warmup, 0);
    assert!(world.actors.get(id).unwrap().ground_navigator_pulse);
    assert!(world.audio_requests.is_empty());
    assert!(assets.probes.is_empty());
    // Observe native callback order at a real pulse dependency failure:
    // foot audio/history have committed before the navigator pulse runs.
    let error = world
        .ground_effects_stage_selected(&mut assets, None, 1.0, Some(id))
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("ground smoke requires the session interpreter")
    );
    assert_eq!(assets.probes, vec![[30.0, 0.0, 40.0]]);
    assert!(world.audio_requests.iter().any(|request| matches!(
        request.kind,
        audio::AudioRequestKind::SePlay { bank: 8, id: 0, .. }
    )));
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.ground_airborne_mask, 0);
    assert!(!actor.ground_navigator_pulse);
    assert_eq!(actor.animation.root_delta, [6.0, 0.0, 0.0]);
    assert_eq!(
        actor.display_world.unwrap().position.as_array(),
        [900.0, 90.0, 800.0]
    );
    Ok(())
}

#[test]
fn ground_foot_query_refreshes_attached_hierarchy_after_an_earlier_pose() -> io::Result<()> {
    use crate::placement::{AttachedTransform, Attachment, Placement, Vector3};
    let (mut world, id, mut assets) = foot_fixture()?;
    let crate::actors::CreateOutcome::Created(parent) = world.actors.create(1063, 0, None, 0)?
    else {
        return Err(io::Error::other("foot parent fixture refused"));
    };
    let actor = world.actors.get_mut(parent).unwrap();
    actor.data_attached = true;
    actor.set_local_position(Vector3::new(10.0, 0.0, 20.0));
    let child = world.actors.get_mut(id).unwrap();
    child.placement.position = Vector3::new(900.0, 0.0, 800.0);
    child.attachment = Some(Attachment::CharacterBone {
        parent,
        bone: [0; 16],
        transform: AttachedTransform {
            local: Placement {
                position: Vector3::new(3.0, 0.0, 4.0),
                ..Default::default()
            },
            ..Default::default()
        },
    });
    child.animation.root_delta = [6.0, 0.0, 0.0];
    let first = world
        .position_character_matrix(
            &mut assets,
            id,
            crate::commands::actor_semantics::NodeName::Inline(FOOT_NODES[0]),
            &mut Vec::new(),
        )?
        .unwrap();
    assert_eq!([first[0][3], first[1][3], first[2][3]], [13.0, 0.0, 24.0]);
    world
        .actors
        .get_mut(parent)
        .unwrap()
        .set_local_position(Vector3::new(30.0, 0.0, 40.0));
    world
        .actors
        .get_mut(id)
        .unwrap()
        .set_local_position(Vector3::new(5.0, 0.0, 7.0));
    world.ground_effects_stage_selected(&mut assets, None, 1.0, Some(id))?;
    assert_eq!(assets.probes, vec![[35.0, 0.0, 47.0]]);
    assert_eq!(world.actors.get(id).unwrap().ground_airborne_mask, 0);
    Ok(())
}

#[test]
fn a_foot_sounds_once_when_an_authored_node_returns_to_the_landscape() {
    let foot = [Some([0.0, 10.0, 0.0]), None, None, None];
    let missed = contact_transitions(0, foot, [None; 4]);
    assert_eq!(
        missed,
        ContactResult {
            airborne: 1,
            landed: 0
        }
    );
    let approaching = contact_transitions(missed.airborne, foot, [Some(3.0), None, None, None]);
    assert_eq!(
        approaching,
        ContactResult {
            airborne: 1,
            landed: 0
        }
    );
    let landed = contact_transitions(approaching.airborne, foot, [Some(11.0), None, None, None]);
    assert_eq!(
        landed,
        ContactResult {
            airborne: 0,
            landed: 1
        }
    );
    let held = contact_transitions(landed.airborne, foot, [Some(11.0), None, None, None]);
    assert_eq!(
        held,
        ContactResult {
            airborne: 0,
            landed: 0
        }
    );
}

#[test]
fn retail_surface_gait_and_speed_choose_the_bank_eight_sequence_id() {
    assert_eq!(footstep_id(1, 3, 7.99), Some(3));
    assert_eq!(footstep_id(2, 3, 8.0), Some(21));
    assert_eq!(footstep_id(0, 3, 99.0), None);
}

#[test]
fn only_native_ground_effect_owners_retain_foot_contact_history() -> io::Result<()> {
    use crate::{
        actors::{AttributeFacts, CreateOutcome},
        world::{NoAssets, PlaybackPolicy},
    };
    for build in [lycoris_core::GameBuild::Usa, lycoris_core::GameBuild::Japan] {
        for (enabled, clone, expected) in [(true, false, 3), (false, false, 0), (true, true, 0)] {
            let mut world = World::new(build, PlaybackPolicy::default());
            world.field_active = true;
            world.map.displayed = Some(14);
            let CreateOutcome::Created(id) = world.actors.create(1062, 0, None, 0)? else {
                return Err(io::Error::other("actor fixture failed"));
            };
            let actor = world.actors.get_mut(id).unwrap();
            actor.data_attached = true;
            actor.floor.attribute = 2;
            actor.floor_hit = true;
            actor.attributes = Some(AttributeFacts {
                ground_effect: enabled,
                ..Default::default()
            });
            actor.clone_of = clone.then_some(id);
            // SettingCharacter281990..2819D4 enables an actual record.
            // Absent and cloned records start without foot history.
            actor.ground_effect_enabled = enabled && !clone;
            actor.ground_airborne_mask = if enabled && !clone { 3 } else { 0 };
            world.ground_effect_audio_stage(&mut NoAssets)?;
            assert_eq!(
                world.actors.get(id).unwrap().ground_airborne_mask,
                expected,
                "{build:?} enable={enabled} clone={clone}"
            );
        }
    }
    Ok(())
}
