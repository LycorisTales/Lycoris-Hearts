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

fn bank_eight_steps(world: &World) -> Vec<u32> {
    world
        .audio_requests
        .iter()
        .filter_map(|request| {
            if let audio::AudioRequestKind::SePlay { bank: 8, id, .. } = request.kind {
                Some(id)
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn placed_hero_rests_so_its_previous_pose_sounds_no_step() -> io::Result<()> {
    // Control: a foot the previous pose left airborne (bed, mid-stride) lands
    // on the very next ground Run and plays a step.
    let (mut world, _, mut assets) = foot_fixture()?;
    native_walk(&mut world, &mut assets, 1.0)?;
    assert_eq!(bank_eight_steps(&world), vec![0]);

    // The time transition's ChangeMap re-runs SettingMap, whose placement arm
    // calls InhibitionCharacter on the hero (USA274A48 -> 290110).
    let (mut world, id, mut assets) = foot_fixture()?;
    world.entry_stand = Some(crate::trigger_entry::EntryStand {
        character: 1062,
        stand: 0,
        map: 14,
        position: [0.0; 3],
        rotation: [0.0; 3],
        snapped: true,
        ground: Some(crate::movement::GroundHit {
            height: 0.0,
            accepted: true,
            payload: 1,
            group: 0,
            land_event: 0,
            camera_payload: 0,
        }),
    });
    world.apply_entry_stand();
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.placement.position.x, 0.0);
    assert_eq!(actor.floor.land_normal, 1, "the step surface stays valid");
    assert_eq!(actor.ground_airborne_mask, 0);
    assert_eq!(actor.ground_effect_warmup, INHIBITION_WARMUP);
    assert_eq!(actor.floor.last_height, crate::movement::FOLLOW_OFF_HEIGHT);
    for _ in 0..=INHIBITION_WARMUP {
        native_walk(&mut world, &mut assets, 1.0)?;
    }
    assert_eq!(world.actors.get(id).unwrap().ground_effect_warmup, 0);
    assert!(
        bank_eight_steps(&world).is_empty(),
        "a placed hero plays no step from the pose it had before the placement"
    );
    Ok(())
}

#[test]
fn jump_and_fall_sections_drop_foot_history_before_landing() -> io::Result<()> {
    // USA ChrGroundEffectRun2948C8..2948F4: FallControl (Move+160) section
    // +84 in 2..6 branches to 294FD0, clearing the 4-bit foot history before
    // the foot loop; sections outside it test the feet as usual.
    for (section, steps) in [(1u8, vec![0u32]), (2, vec![]), (6, vec![]), (7, vec![0])] {
        let (mut world, id, mut assets) = foot_fixture()?;
        world.actors.get_mut(id).unwrap().fall = Some(crate::fall_control::FallController {
            section,
            ..crate::fall_control::FallController::fresh()
        });
        world.ground_effect_audio_stage(&mut assets)?;
        assert_eq!(bank_eight_steps(&world), steps, "section {section}");
        assert_eq!(assets.probes.is_empty(), steps.is_empty());
        assert_eq!(world.actors.get(id).unwrap().ground_airborne_mask, 0);
    }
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
