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

fn map_initializer_world() -> io::Result<World> {
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "native map initializer flags".into(),
        vec![0; crate::game_state::ITEM_PARAMETER_BYTES].into(),
    )?;
    for flag in [
        266, 267, 268, 269, 270, 275, 921, 4696, 99, 220, 271, 276, 922, 4697,
    ] {
        seed.ready_mut()
            .unwrap()
            .state
            .set_config_event_flag(flag, true);
    }
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(seed.ready().unwrap().clone());
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
        map: if index == 0 { 241 } else { 0 },
        status: if index == 0 { 0x40 } else { 0 },
        flags: 0,
        resource: (index == 0).then_some(crate::world::MapResource {
            serial: 1,
            map: 241,
            disk: None,
        }),
    }));
    Ok(world)
}

fn completed_map_initializer() -> MapTransition {
    MapTransition {
        from_slot: 0,
        to_slot: 0,
        map: 241,
        started_tick: 0,
        fade_frames: 0,
        state: 8,
        flags: 0x7f,
        script_file_wait_remaining: 0,
        saved_model_fast: false,
    }
}

#[test]
fn native_map_initializer_flag_owner_writes_ordered_low_bit_and_persistent_mirror() -> io::Result<()>
{
    for argument in [0, 1, 2, 0x8000_0001] {
        let mut world = map_initializer_world()?;
        clear_map_init_script_flags(&mut world, None, argument);
        let expected = argument & 1 != 0;
        let flags = [266, 267, 268, 269, 270, 275, 921, 4696];
        assert_eq!(
            world.field_transition_flags,
            flags.map(|flag| (flag, expected))
        );
        let seed = world.session_seed.as_ref().unwrap();
        for flag in flags {
            assert_eq!(seed.state.flags.get(flag), expected, "flag {flag}");
            assert_eq!(seed.state.config.flags().get(flag), expected);
        }
        for flag in [99, 220, 271, 276, 922, 4697] {
            assert!(seed.state.flags.get(flag), "unrelated flag {flag}");
        }
    }
    Ok(())
}

#[test]
fn state_eight_clears_map_init_flags_after_script_completion_and_replays_checkpoint()
-> io::Result<()> {
    use crate::{checkpoint::SessionCheckpoint, interpreter::Interpreter, rng::EngineRandom};
    let mut world = map_initializer_world()?;
    world.map.transition = Some(completed_map_initializer());
    world.model_resources.set_fast(true);
    let mut interpreter = Interpreter::new(
        world.session_seed.as_ref().unwrap().state.flags.clone(),
        EngineRandom::from_seed(19),
    );
    // A live mode3/script0 survives the checkpoint. Its End is consumed by
    // the next real script Run before Background derives the running latch.
    let started = interpreter.set_prepared_script_number(
        &mut crate::world::WorldHost {
            world: &mut world,
            assets: &mut NoAssets,
        },
        [0x0144_5645u32, 0, 0, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>()
            .into(),
        MAP_SCRIPT_MODE,
        MAP_SCRIPT_NUMBER,
        0,
        0,
        0.0,
    )?;
    assert!(!started.failed);
    assert!(started.slot.is_some());
    world.map_script_running = interpreter.script_running(MAP_SCRIPT_MODE, MAP_SCRIPT_NUMBER);
    assert!(world.map_script_running);
    let random = interpreter.random.state();
    process_with_scripts(&mut world, &mut NoAssets, Some(&mut interpreter))?;
    assert_eq!(world.map.transition.unwrap().state, 8);
    assert!(world.model_resources.fast());
    assert!(world.field_transition_flags.is_empty());
    for flag in MAP_INIT_SCRIPT_FLAGS {
        assert!(interpreter.flags.get(flag));
        assert!(world.session_seed.as_ref().unwrap().state.flags.get(flag));
    }
    let checkpoint = SessionCheckpoint::capture(
        lycoris_core::SessionGeneration(1),
        &interpreter,
        &world,
        "map initializer completion",
    );
    let complete = |world: &mut World, interpreter: &mut Interpreter| -> io::Result<_> {
        let report = interpreter.run(&mut crate::world::WorldHost {
            world,
            assets: &mut NoAssets,
        })?;
        assert_eq!(report.commands, 1);
        world.set_tick(interpreter.tick());
        world.map_script_running = interpreter.script_running(MAP_SCRIPT_MODE, MAP_SCRIPT_NUMBER);
        assert!(!world.map_script_running);
        process_with_scripts(world, &mut NoAssets, Some(&mut *interpreter))?;
        assert_eq!(world.map.transition.unwrap().state, 9);
        assert!(!world.model_resources.fast());
        assert!(world.field_transition_flags.is_empty());
        for flag in MAP_INIT_SCRIPT_FLAGS {
            assert!(!interpreter.flags.get(flag), "live flag {flag}");
            let seed = world.session_seed.as_ref().unwrap();
            assert!(!seed.state.flags.get(flag), "persistent flag {flag}");
            assert!(!seed.state.config.flags().get(flag));
        }
        for flag in [99, 220, 271, 276, 922, 4697] {
            assert!(interpreter.flags.get(flag), "unrelated flag {flag}");
        }
        Ok((
            world.seeded_digest("map initializer completion".into()),
            interpreter.flags.clone(),
            interpreter.random.state(),
        ))
    };
    let future = complete(&mut world, &mut interpreter)?;
    assert_eq!(
        future.2, random,
        "native flag writes consume no random draws"
    );
    checkpoint.restore(&mut interpreter, &mut world)?;
    assert!(
        !world.map_script_running,
        "restore clears the per-Run latch"
    );
    world.map_script_running = interpreter.script_running(MAP_SCRIPT_MODE, MAP_SCRIPT_NUMBER);
    assert!(world.map_script_running);
    process_with_scripts(&mut world, &mut NoAssets, Some(&mut interpreter))?;
    assert_eq!(world.map.transition.unwrap().state, 8);
    assert!(world.model_resources.fast());
    for flag in MAP_INIT_SCRIPT_FLAGS {
        assert!(interpreter.flags.get(flag));
    }
    assert_eq!(complete(&mut world, &mut interpreter)?, future);
    Ok(())
}

#[test]
fn completed_battle_map_allows_authored_field_fade_in_and_checkpoint_replay() -> io::Result<()> {
    use crate::{checkpoint::SessionCheckpoint, interpreter::Interpreter, rng::EngineRandom};
    use std::sync::Arc;
    struct FieldInitializer;
    impl crate::world::EventAssets for FieldInitializer {
        fn map_script(&mut self, map: u32, script: u32) -> io::Result<Option<Arc<[u8]>>> {
            assert_eq!((map, script), (163, 0));
            // Original USA RLF369, nested map script0 offsets294..2AC:
            // if flag270==1 skip Command67(F010000A), otherwise FadeIn
            // from the current fade's RGB to transparent over ten Runs.
            // The excerpt retains the native condition/displacement words.
            Ok(Some(
                [
                    0x0144_5645u32,
                    0,
                    0,
                    0x8000_0302,
                    0x0100_0002,
                    270,
                    1,
                    0x8000_0167,
                    0xf010_000a,
                    0,
                ]
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
                .into(),
            ))
        }
    }
    for complete_battle_map in [false, true] {
        let mut world = map_initializer_world()?;
        world.map.transition = Some(completed_map_initializer());
        world.model_resources.set_fast(true);
        world
            .session_seed
            .as_mut()
            .unwrap()
            .state
            .set_config_event_flag(220, false);
        world
            .fade
            .replace(0, ColorFade::new(0, 0x8000_0000, 1.0, 1, 0)?)?;
        world.run_fade(1.0)?;
        world.run_fade(1.0)?;
        assert_eq!(world.fade.get(0).unwrap().working(), 3);
        let mut interpreter = Interpreter::new(
            world.session_seed.as_ref().unwrap().state.flags.clone(),
            EngineRandom::from_seed(23),
        );
        interpreter.context.build = GameBuild::Usa;
        let checkpoint = SessionCheckpoint::capture(
            lycoris_core::SessionGeneration(1),
            &interpreter,
            &world,
            "battle to visible field",
        );
        let advance = |world: &mut World, interpreter: &mut Interpreter| -> io::Result<_> {
            if complete_battle_map {
                process_with_scripts(world, &mut NoAssets, Some(&mut *interpreter))?;
            }
            // Admit the returning field's attached source for the actual
            // mode3 address lookup. This fixture isolates the prior map's
            // completion edge and the original field initializer's fade law.
            world.map.slots =
                BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
                    map: if index == 0 { 163 } else { 0 },
                    status: if index == 0 { 0x40 } else { 0 },
                    flags: 0,
                    resource: (index == 0).then_some(crate::world::MapResource {
                        serial: 2,
                        map: 163,
                        disk: None,
                    }),
                }));
            world.map.displayed = Some(163);
            let previous_fades = interpreter.opcode_counts()[0x67];
            let mut assets = FieldInitializer;
            let mut host = crate::world::WorldHost {
                world,
                assets: &mut assets,
            };
            let started = interpreter.set_script_number(&mut host, 3, 0, 0, 0, 0.0)?;
            assert!(!started.failed);
            let report = interpreter.run(&mut host)?;
            let world = host.world;
            world.set_tick(interpreter.tick());
            assert!(world.accuracy_fault.is_none());
            assert_eq!(
                interpreter.opcode_counts()[0x67] - previous_fades,
                u64::from(complete_battle_map)
            );
            for _ in 0..11 {
                world.run_fade(1.0)?;
            }
            assert_eq!(
                world.fade.get(0).unwrap().working(),
                if complete_battle_map { 0 } else { 3 }
            );
            assert_eq!(world.fade_colors[0].is_none(), complete_battle_map);
            Ok((
                report.commands,
                world.fade_colors,
                world.seeded_digest("battle to visible field".into()),
                interpreter.flags.clone(),
                interpreter.random.state(),
            ))
        };
        let future = advance(&mut world, &mut interpreter)?;
        checkpoint.restore(&mut interpreter, &mut world)?;
        assert_eq!(advance(&mut world, &mut interpreter)?, future);
    }
    Ok(())
}

#[test]
fn map_refusal_and_native_skipped_initializer_clear_flags_but_startup_event_preserves_them()
-> io::Result<()> {
    for (slot, in_flight, expected) in [
        (0, true, ChangeMapResult::AlreadyInFlight),
        (4, false, ChangeMapResult::SlotOutOfRange),
        (1, false, ChangeMapResult::NoStagedMap),
    ] {
        let mut world = map_initializer_world()?;
        if in_flight {
            world.map.transition = Some(completed_map_initializer());
        }
        assert_eq!(change_map(&mut world, slot, 0x7f), expected);
        assert_eq!(
            world.field_transition_flags,
            MAP_INIT_SCRIPT_FLAGS.map(|flag| (flag, false))
        );
        assert_eq!(world.map.transition.is_some(), in_flight);
    }
    let mut world = map_initializer_world()?;
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .set_config_event_flag(220, false);
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .config
        .set_startup_script(500, 1);
    assert_eq!(setting_map(&mut world, &mut NoAssets, 0)?, -2);
    assert!(world.field_transition_flags.is_empty());
    for flag in MAP_INIT_SCRIPT_FLAGS {
        assert!(world.session_seed.as_ref().unwrap().state.flags.get(flag));
    }
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .config
        .take_startup_script();
    assert_eq!(setting_map(&mut world, &mut NoAssets, 0)?, -2);
    assert_eq!(
        world.field_transition_flags,
        MAP_INIT_SCRIPT_FLAGS.map(|flag| (flag, false))
    );
    assert!(world.pending_script_starts.is_empty());
    Ok(())
}

#[test]
fn battle_map_initializer_preserves_but_does_not_wait_for_the_field_return_event() -> io::Result<()>
{
    // USA274884 skips cfg+84C only in battle. The map-script argument bit
    // still controls initializer admission, and the return event is retained.
    for (battle, argument, result, starts) in [(false, 2, -2, 0), (true, 2, 0, 1), (true, 0, -2, 0)]
    {
        let mut world = map_initializer_world()?;
        let state = &mut world.session_seed.as_mut().unwrap().state;
        state.set_config_event_flag(220, battle);
        state.config.set_startup_script(500, 3);
        assert_eq!(setting_map(&mut world, &mut NoAssets, argument)?, result);
        assert_eq!(world.pending_script_starts.len(), starts);
        if let Some(start) = world.pending_script_starts.first() {
            assert_eq!(
                (start.mode, start.script, start.character, start.variant),
                (3, 0, 0, 0)
            );
        }
        assert_eq!(
            world
                .session_seed
                .as_ref()
                .unwrap()
                .state
                .config
                .startup_script(),
            Some((500, 3))
        );
        let expected_flags = if battle && argument & 2 == 0 {
            MAP_INIT_SCRIPT_FLAGS.map(|flag| (flag, false)).to_vec()
        } else {
            Vec::new()
        };
        assert_eq!(world.field_transition_flags, expected_flags);
    }
    Ok(())
}
