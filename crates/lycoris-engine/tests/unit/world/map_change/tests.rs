#[test]
fn state_five_refuses_only_a_live_scheduled_departure() -> std::io::Result<()> {
    use super::*;
    struct NoAssets;
    impl crate::world::EventAssets for NoAssets {}

    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        crate::world::PlaybackPolicy::default(),
    );
    world.map.displayed = Some(1);
    world.persons.initialized = true;
    world.map.transition = Some(crate::world::MapTransition {
        from_slot: 0,
        to_slot: 0,
        map: 2,
        started_tick: 0,
        fade_frames: 0,
        state: 5,
        flags: 0,
        script_file_wait_remaining: 0,
        saved_model_fast: false,
    });
    let person = world.persons.get_mut(6).unwrap();
    person.map = 2;
    person.schedule_executing = true;
    // A scheduled person without an actor has no departure effect.
    // The first state-5 pass may continue into later states, so restore it
    // before testing the activated branch.
    let _ = process(&mut world, &mut NoAssets);
    assert!(world.accuracy_fault.is_none());
    world.map.transition.as_mut().unwrap().state = 5;
    world.actors.create(6, 0, None, 0)?;
    let error = process(&mut world, &mut NoAssets).unwrap_err();
    assert!(error.to_string().contains("FL04"), "{error}");
    assert_eq!(world.map.transition.unwrap().state, 5);
    Ok(())
}

use super::*;
use crate::{
    actors::ActorId,
    background::{BackgroundSlot, BackgroundSlots},
    placement::{AttachedTransform, Attachment},
    world::{MapTransition, PlaybackPolicy},
};
use lycoris_core::GameBuild;

struct NoAssets;
impl crate::world::EventAssets for NoAssets {
    // These lifecycle fixtures contain no raw/header or SAF map source.
    crate::world::background_global::empty_controller_fixture!();
}

#[test]
fn placed_map_remains_the_person_destination_for_time_resync() -> io::Result<()> {
    struct Assets;
    impl crate::world::EventAssets for Assets {
        crate::world::background_global::empty_controller_fixture!();
        fn packing_file_size(&mut self, _: u16) -> io::Result<Option<u64>> {
            Ok(Some(0))
        }
    }
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.persons.initialized = true;
    world.policy.current_character = 7;
    world.persons.get_mut(7).unwrap().map = 11;
    world.persons.get_mut(7).unwrap().flags[2] |= 16;
    world.actors.create(7, 0, None, 0)?;
    world.map.displayed = Some(11);
    world.entry_context.set_map(11);
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|index| {
        let map = match index {
            0 => 11,
            1 => 23,
            _ => 0,
        };
        BackgroundSlot {
            map,
            status: if index == 0 {
                0x40
            } else if index == 1 {
                4
            } else {
                0
            },
            flags: 0,
            resource: (index < 2).then_some(crate::world::MapResource {
                serial: index as u64 + 1,
                map: u32::from(map),
                disk: None,
            }),
        }
    }));
    assert_eq!(change_map(&mut world, 1, 0x11), ChangeMapResult::Started);
    for _ in 0..16 {
        process(&mut world, &mut Assets)?;
    }
    assert!(world.map.transition.is_none());
    assert_eq!(world.map.displayed, Some(23));
    assert_eq!(world.persons.get(7).unwrap().map, 23);
    assert_eq!(world.persons.get(7).unwrap().flags[2] & 16, 0);
    assert_eq!(world.persons.map_requests, vec![(7, 3)]);
    let destination = world.map.slots.slots()[0].resource;

    world.map.time_transition = Some(crate::world::clock::TimeTransition {
        mode: 1,
        target_hour: 7,
        target_minute: 0,
        step: 4,
        sub_state: 4,
        started_tick: 0,
        applied_tick: None,
        load_hold: 0,
    });
    let mut interpreter = crate::interpreter::Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );
    world.run_time_transition_scripts(&mut interpreter, &mut Assets)?;
    assert_eq!(world.map.slots.slots()[1].resource, destination);
    assert_eq!(world.map.slots.slots()[1].map, 23);
    assert_eq!(world.map.slots.slots()[0].map, 0);
    Ok(())
}

#[test]
fn personal_map_publication_obeys_placement_and_actor_gates() -> io::Result<()> {
    for (argument, variant, map, expected, follow) in [
        (0, Some(0), 23, 11, false),
        (1, None, 23, 11, false),
        (1, Some(1), 23, 11, false),
        (1, Some(0), 9999, 11, true),
    ] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        world.persons.initialized = true;
        world.policy.current_character = 7;
        world.persons.get_mut(7).unwrap().map = 11;
        if let Some(variant) = variant {
            world.actors.create(7, variant, None, 0)?;
        }
        world.map.slots =
            BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
                map: if index == 0 { map } else { 0 },
                status: if index == 0 { 4 } else { 0 },
                flags: 0,
                resource: (index == 0).then_some(crate::world::MapResource {
                    serial: 1,
                    map: u32::from(map),
                    disk: None,
                }),
            }));
        setting_map(&mut world, &mut NoAssets, argument)?;
        assert_eq!(world.persons.get(7).unwrap().map, expected);
        assert_eq!(world.persons.get(7).unwrap().flags[2] & 16 != 0, follow);
    }
    Ok(())
}

#[test]
fn field_map_load_waits_for_attachment_regardless_of_session_origin() -> io::Result<()> {
    use crate::{accuracy::AccuracyPolicy, game_state::SeedSource};
    struct Assets;
    impl crate::world::EventAssets for Assets {
        crate::world::background_global::empty_controller_fixture!();
        fn event_script(&mut self, _: i32, _: u32) -> io::Result<Option<std::sync::Arc<[u8]>>> {
            let mut payload = b"EVD\x01".to_vec();
            payload.extend_from_slice(&[0; 12]);
            Ok(Some(payload.into()))
        }
    }
    for source in [SeedSource::NewGame, SeedSource::DebugR2] {
        for accuracy in [AccuracyPolicy::Strict, AccuracyPolicy::Preview] {
            for mode in [1, 3] {
                let mut seed = crate::game_state::SessionSeed::blank(
                    GameBuild::Usa,
                    "synthetic-source".into(),
                    std::sync::Arc::from(vec![0; 1024 * 28]),
                )?;
                seed.ready_mut().unwrap().provenance.source = source;
                let mut world = World::new(
                    GameBuild::Usa,
                    PlaybackPolicy {
                        accuracy,
                        map_load_completes_immediately: false,
                        ..PlaybackPolicy::default()
                    },
                );
                world.install_session_seed(seed.ready().unwrap().clone());
                world.field_active = true;
                world.event_file = Some(7);
                world.background_load(
                    &mut Assets,
                    crate::commands::request::RequestOrigin {
                        tick: 1,
                        slot: 0,
                        mode,
                        script: 1,
                    },
                    crate::background::BackgroundLoad {
                        slot: 0,
                        map: 42,
                        option: false,
                    },
                )?;
                let resource = world.map.slots.slots()[0].resource.unwrap();
                world.run_background(&mut Assets, 1.0)?;
                assert_eq!(world.map.slots.slots()[0].status, 2);
                assert_eq!(world.map.displayed, None);
                world.complete_map_request(resource);
                world.run_background(&mut Assets, 1.0)?;
                assert_eq!(world.map.slots.slots()[0].status, 4);
                assert_eq!(world.map.displayed, None);
                assert!(world.pending_script_starts.is_empty());
                setting_map(&mut world, &mut Assets, 0)?;
                assert_eq!(world.map.slots.slots()[0].status, 0x40);
                assert_eq!(world.map.displayed, Some(42));
                assert!(world.pending_script_starts.is_empty());
            }
        }
    }
    Ok(())
}

#[test]
fn script_and_stand_queries_use_attached_data_before_scene_publication() -> io::Result<()> {
    use crate::interpreter::ScriptHost;
    use std::sync::Arc;
    #[derive(Default)]
    struct Assets {
        scripts: Vec<u32>,
        stands: Vec<u32>,
    }
    impl crate::world::EventAssets for Assets {
        fn map_script(&mut self, map: u32, _: u32) -> io::Result<Option<Arc<[u8]>>> {
            self.scripts.push(map);
            Ok(Some(Arc::from(map.to_le_bytes())))
        }
        fn map_stand_position(
            &mut self,
            map: u32,
            _: u32,
        ) -> io::Result<Option<crate::trigger_entry::StandPose>> {
            self.stands.push(map);
            Ok(Some(crate::trigger_entry::StandPose {
                authored: [map as f32, 2.0, 3.0],
                rotation: [0.0; 3],
                empty: false,
            }))
        }
    }
    let mut world = World::new(
        GameBuild::Usa,
        PlaybackPolicy {
            accuracy: crate::accuracy::AccuracyPolicy::Strict,
            ..PlaybackPolicy::default()
        },
    );
    world.map.displayed = Some(101);
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
        map: if index == 0 { 202 } else { 0 },
        status: 0,
        flags: 0,
        resource: (index == 0).then_some(crate::world::MapResource {
            serial: 1,
            map: 202,
            disk: None,
        }),
    }));
    world.map.transition = Some(MapTransition {
        from_slot: 0,
        to_slot: 1,
        map: 202,
        started_tick: 0,
        fade_frames: 0,
        state: 4,
        flags: 0,
        script_file_wait_remaining: 0,
        saved_model_fast: false,
    });
    let mut assets = Assets::default();
    for (state, expected) in [(4, Some(101)), (5, None), (6, None), (7, Some(202))] {
        world.map.transition.as_mut().unwrap().state = state;
        let script = crate::world::WorldHost {
            world: &mut world,
            assets: &mut assets,
        }
        .script_address(3, 22, 7, 0)?;
        assert_eq!(
            script.map(|bytes| u32::from_le_bytes(bytes.as_ref().try_into().unwrap())),
            expected
        );
        let stand = world.stand_pose(&mut assets, 96, 0x30, None)?;
        assert_eq!(stand.map(|pose| pose.authored[0] as u32), expected);
        assert_eq!(
            world.map.displayed,
            Some(101),
            "queries cannot publish a new scene"
        );
    }
    assert_eq!(assets.scripts, [101, 202]);
    assert_eq!(assets.stands, [101, 202]);
    assert!(world.accuracy_fault.is_none());
    Ok(())
}

#[test]
fn model_fast_map_save_restore_and_checkpoint() -> io::Result<()> {
    for previous in [false, true] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        world.model_resources.set_fast(previous);
        world.map.transition = Some(MapTransition {
            from_slot: 0,
            to_slot: 0,
            map: 1,
            started_tick: 0,
            fade_frames: 0,
            state: 4,
            flags: 0,
            script_file_wait_remaining: 0,
            saved_model_fast: false,
        });
        process(&mut world, &mut NoAssets)?;
        assert!(world.model_resources.fast());
        assert_eq!(world.map.transition.unwrap().saved_model_fast, previous);
        let checkpoint = crate::checkpoint::WorldState::capture(&world);
        let digest = world.seeded_digest("fast-map".into());
        world.map.transition.as_mut().unwrap().saved_model_fast = !previous;
        assert_ne!(world.seeded_digest("fast-map".into()), digest);
        checkpoint.restore(&mut world)?;
        assert_eq!(world.seeded_digest("fast-map".into()), digest);
        world.map.transition.as_mut().unwrap().state = 8;
        world.map_script_running = true;
        process(&mut world, &mut NoAssets)?;
        assert!(world.model_resources.fast());
        assert_eq!(world.map.transition.unwrap().state, 8);
        world.map_script_running = false;
        process(&mut world, &mut NoAssets)?;
        assert_eq!(world.model_resources.fast(), previous);
        assert_eq!(world.map.transition.unwrap().state, 9);
    }
    Ok(())
}

fn actor(world: &mut World, number: u32, packed: u32) -> ActorId {
    match world.actors.create(number, packed, None, 0) {
        Ok(crate::actors::CreateOutcome::Created(id)) => id,
        other => panic!("creation failed: {other:?}"),
    }
}

#[test]
fn state_three_purges_four_per_run_and_preserves_exact_exemptions() {
    let mut world = World::new(GameBuild::Debug, PlaybackPolicy::default());
    let mut interpreter = crate::interpreter::Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );
    let jack = actor(&mut world, 1, 0);
    let low_variant = actor(&mut world, 9, 1);
    let low_plain = actor(&mut world, 8, 0);
    let mut victims = Vec::new();
    for number in 2000..2005 {
        victims.push(actor(&mut world, number, 0));
    }
    let sack = actor(&mut world, 2074, 0);
    let sword = actor(&mut world, 3186, 0);
    if let Some(entry) = world.actors.get_mut(sack) {
        entry.attachment = Some(Attachment::CharacterBone {
            parent: jack,
            bone: [0; 16],
            transform: AttachedTransform::default(),
        });
    }
    if let Some(entry) = world.actors.get_mut(sword) {
        entry.attachment = Some(Attachment::CharacterBone {
            parent: sack,
            bone: [0; 16],
            transform: AttachedTransform::default(),
        });
    }
    world.map.transition = Some(MapTransition {
        from_slot: 0,
        to_slot: 0,
        map: 1,
        started_tick: 0,
        fade_frames: 0,
        state: 3,
        flags: 2,
        script_file_wait_remaining: 0,
        saved_model_fast: false,
    });
    assert!(process_with_scripts(&mut world, &mut NoAssets, Some(&mut interpreter)).is_ok());
    assert!(world.actors.get(low_plain).is_some());
    assert!(world.actors.get(low_variant).is_none());
    assert!(world.actors.get(sack).is_some());
    assert!(world.actors.get(sword).is_some());
    assert_eq!(
        victims
            .iter()
            .filter(|id| world.actors.get(**id).is_none())
            .count(),
        3
    );
    assert_eq!(world.map.transition.map(|value| value.state), Some(3));
    assert!(process_with_scripts(&mut world, &mut NoAssets, Some(&mut interpreter)).is_ok());
    assert!(victims.iter().all(|id| world.actors.get(*id).is_none()));
    assert_ne!(world.map.transition.map(|value| value.state), Some(3));
}

/// State 6 requests the slot-0 map's physical `2425 + map` disk into
/// packing row 1; state 7 then holds until that same request completes.
#[test]
fn state_six_requests_map_pack_and_state_seven_waits() -> std::io::Result<()> {
    use crate::world::packing_files::Completion;
    struct PackAssets;
    impl crate::world::EventAssets for PackAssets {
        crate::world::background_global::empty_controller_fixture!();
        fn packing_file_size(&mut self, file: u16) -> std::io::Result<Option<u64>> {
            assert_eq!(file, 303);
            Ok(Some(11))
        }
    }
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
        map: if index == 0 { 303 } else { 0 },
        status: if index == 0 { 4 } else { 0 },
        flags: 0,
        resource: (index == 0).then_some(crate::world::MapResource {
            serial: 1,
            map: 303,
            disk: None,
        }),
    }));
    world.map.transition = Some(MapTransition {
        from_slot: 0,
        to_slot: 0,
        map: 303,
        started_tick: 0,
        fade_frames: 0,
        state: 6,
        flags: 0,
        script_file_wait_remaining: 0,
        saved_model_fast: false,
    });
    let mut assets = PackAssets;
    process(&mut world, &mut assets)?;
    assert_eq!(world.map.transition.map(|value| value.state), Some(7));
    let pending: Vec<_> = world.packing_files.pending().collect();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].0, 1);
    assert_eq!(pending[0].1, 303);
    assert_eq!(pending[0].2, 2728);
    process(&mut world, &mut assets)?;
    assert_eq!(world.map.transition.map(|value| value.state), Some(7));
    assert_eq!(
        world
            .packing_files
            .complete(1, pending[0].3, std::sync::Arc::from(&b"native pack"[..]),)?,
        Completion::Installed
    );
    process(&mut world, &mut assets)?;
    assert_eq!(world.map.transition.map(|value| value.state), Some(8));
    assert_eq!(world.map.displayed, Some(303));
    Ok(())
}

#[test]
fn state_six_refuses_unowned_pack_source_before_advancing() {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
        map: if index == 0 { 303 } else { 0 },
        status: 0,
        flags: 0,
        resource: None,
    }));
    world.map.transition = Some(MapTransition {
        from_slot: 0,
        to_slot: 0,
        map: 303,
        started_tick: 0,
        fade_frames: 0,
        state: 6,
        flags: 0,
        script_file_wait_remaining: 0,
        saved_model_fast: false,
    });
    let error =
        process(&mut world, &mut NoAssets).expect_err("unowned source must refuse strictly");
    assert!(error.to_string().contains("SC20"), "{error}");
    assert_eq!(world.map.transition.map(|value| value.state), Some(6));
    assert!(world.packing_files.is_pristine());
}

/// USA state7 (271E7C onward) waits on packing row1. Slot0 has already
/// attached in state6; a different background slot may still be loading.
#[test]
fn state_seven_uses_packing_row_one_readiness() -> std::io::Result<()> {
    use crate::world::packing_files::{Completion, LoadResult};
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
        map: if index == 0 { 303 } else { 0 },
        status: if index == 0 {
            0x40
        } else if index == 1 {
            2
        } else {
            0
        },
        flags: 0,
        resource: (index == 0).then_some(crate::world::MapResource {
            serial: 1,
            map: 303,
            disk: None,
        }),
    }));
    world.map.transition = Some(MapTransition {
        from_slot: 0,
        to_slot: 0,
        map: 303,
        started_tick: 0,
        fade_frames: 0,
        state: 7,
        flags: 0,
        script_file_wait_remaining: 0,
        saved_model_fast: false,
    });
    let bytes: std::sync::Arc<[u8]> = std::sync::Arc::from(&b"native pack"[..]);
    let LoadResult::Started { generation, .. } =
        world
            .packing_files
            .load(1, 1, Some(bytes.len() as u64), true)
    else {
        panic!("pack row should start")
    };
    process(&mut world, &mut NoAssets)?;
    assert_eq!(world.map.transition.map(|value| value.state), Some(7));
    assert_eq!(world.map.displayed, None);
    assert_eq!(
        world.packing_files.complete(1, generation, bytes)?,
        Completion::Installed
    );
    process(&mut world, &mut NoAssets)?;
    assert_eq!(world.map.transition.map(|value| value.state), Some(8));
    assert_eq!(world.map.displayed, Some(303));
    Ok(())
}

#[test]
fn state_nine_does_not_poll_a_background_slot() {
    let mut world = World::new(GameBuild::Debug, PlaybackPolicy::default());
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|index| {
        BackgroundSlot {
            map: index as u16,
            // Keep the displayed background slot explicitly loading. The
            // old, wrong state-9 implementation held on this bit.
            status: if index == 0 { 1 } else { 0 },
            flags: 0,
            resource: None,
        }
    }));
    world.map.transition = Some(MapTransition {
        from_slot: 0,
        to_slot: 0,
        map: 1,
        started_tick: 0,
        fade_frames: 0,
        state: 9,
        flags: 0,
        script_file_wait_remaining: 0,
        saved_model_fast: false,
    });
    assert!(process(&mut world, &mut NoAssets).is_ok());
    assert_eq!(world.map.transition.map(|value| value.state), Some(10));
    assert!(world.diagnostics().iter().any(|event| {
        event.code == "session.map.script_file_queue_unowned"
            && event.message.contains("selected file row")
    }));
}

/// A prepared host cannot expose the native selected-row `+0x1C` and
/// status bits. `loading_wait_runs` is the existing explicit optical-drive
/// input; state 8 arms it once and state 9 consumes exactly that many Runs.
#[test]
fn state_nine_consumes_the_explicit_script_file_wait() {
    let mut world = World::new(
        GameBuild::Debug,
        PlaybackPolicy {
            loading_wait_runs: 3,
            ..PlaybackPolicy::default()
        },
    );
    world.map.transition = Some(MapTransition {
        from_slot: 0,
        to_slot: 0,
        map: 1,
        started_tick: 0,
        fade_frames: 0,
        state: 8,
        flags: 0,
        script_file_wait_remaining: 0,
        saved_model_fast: false,
    });
    assert!(process(&mut world, &mut NoAssets).is_ok());
    assert_eq!(
        world
            .map
            .transition
            .map(|value| (value.state, value.script_file_wait_remaining)),
        Some((9, 3))
    );
    for expected in [2, 1, 0] {
        assert!(process(&mut world, &mut NoAssets).is_ok());
        assert_eq!(
            world
                .map
                .transition
                .map(|value| (value.state, value.script_file_wait_remaining)),
            Some((9, expected))
        );
    }
    assert!(process(&mut world, &mut NoAssets).is_ok());
    assert_eq!(world.map.transition.map(|value| value.state), Some(10));
}

#[test]
fn setting_map_replaces_prior_fog_colour_without_discarding_later_writers() -> io::Result<()> {
    struct Assets;
    impl crate::world::EventAssets for Assets {
        // RBAD/SAF are absent; the explicit RBAN colour is the sole writer.
        crate::world::background_global::empty_controller_fixture!();
        fn map_environment_colour(&mut self, map: u32) -> io::Result<Option<u32>> {
            assert_eq!(map, 761);
            Ok(Some(0xab101617))
        }
    }
    for animated in [false, true] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let previous = 0x00cd_bc94;
        world.map.environment_colour = Some(previous);
        world.camera_system.system.set_environment_colour(previous);
        if animated {
            world.camera_system.system.play_fog_colour_anim(
                0,
                2.0,
                Some([1.0; 3]),
                [0.0; 3],
                previous,
            )?;
        }
        world.map.slots =
            BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
                map: if index == 0 { 761 } else { 0 },
                status: if index == 0 { 0x40 } else { 0 },
                flags: 0,
                resource: (index == 0).then_some(crate::world::MapResource {
                    serial: 1,
                    map: 761,
                    disk: None,
                }),
            }));
        assert_eq!(setting_map(&mut world, &mut Assets, 0)?, -2);
        assert_eq!(world.map.environment_colour, Some(0x101617));
        assert_eq!(
            world.camera_system.system.environment_colour(),
            Some(0x101617)
        );
        assert_eq!(
            world.camera_system.system.fog_colour_anim().is_some(),
            animated
        );

        let saved = crate::checkpoint::WorldState::capture(&world);
        world.map.environment_colour = Some(previous);
        world.camera_system.system.set_environment_colour(previous);
        saved.restore(&mut world)?;
        assert_eq!(world.map.environment_colour, Some(0x101617));
        assert_eq!(
            world.camera_system.system.environment_colour(),
            Some(0x101617)
        );
        if !animated {
            assert_eq!(
                world.camera_system.system.set_wld_fog_colour(None, 1.0),
                None
            );
            assert_eq!(
                world.camera_system.system.environment_colour(),
                Some(0x101617)
            );
        }
        // The next ordinary camera phase retains native priority:
        // active scripted animation, then day channel, then map install.
        let day = [1.0, 0.0, 0.0];
        let expected = if animated { 0x7f7f7f } else { 0x0000ff };
        assert_eq!(
            world
                .camera_system
                .system
                .set_wld_fog_colour(Some(day), 1.0),
            Some(expected)
        );
        assert_eq!(
            world.camera_system.system.environment_colour(),
            Some(expected)
        );
    }
    Ok(())
}

#[test]
fn pending_startup_event_suppresses_map_script_until_consumed() -> io::Result<()> {
    use crate::game_state::SessionSeed;
    use std::sync::Arc;

    let mut seed = SessionSeed::blank(
        GameBuild::Usa,
        "startup-test".to_owned(),
        Arc::from(vec![0; 1024 * 28]),
    )?;
    seed.ready_mut()
        .expect("blank seed")
        .state
        .config
        .set_startup_script(500, 1);
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(seed.ready().expect("ready seed").clone());
    // This fixture tests startup-event suppression after native attach.
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
        map: if index == 0 { 303 } else { 0 },
        status: if index == 0 { 0x40 } else { 0 },
        flags: 0,
        resource: (index == 0).then_some(crate::world::MapResource {
            serial: 1,
            map: 303,
            disk: None,
        }),
    }));
    assert_eq!(setting_map(&mut world, &mut NoAssets, 2)?, -2);
    assert!(world.pending_script_starts.is_empty());
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .and_then(|seed| seed.state.config.startup_script()),
        Some((500, 1))
    );
    assert_eq!(
        world
            .session_seed
            .as_mut()
            .and_then(|seed| seed.state.config.take_startup_script()),
        Some((500, 1))
    );
    assert_eq!(setting_map(&mut world, &mut NoAssets, 2)?, 0);
    assert_eq!(world.pending_script_starts.len(), 1);
    Ok(())
}
