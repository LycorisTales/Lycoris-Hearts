use super::*;
use crate::{actors::CreateOutcome, field_transition::ExitRecord, world::PlaybackPolicy};
use lycoris_core::GameBuild;

struct Exits;
impl EventAssets for Exits {
    // The complete synthetic map catalog is the exit row below.
    crate::world::background_global::empty_controller_fixture!();
    fn packing_file_size(&mut self, _: u16) -> io::Result<Option<u64>> {
        Ok(Some(0))
    }
    fn map_exit_records(&mut self, _: u32) -> io::Result<Vec<ExitRecord>> {
        Ok(vec![ExitRecord {
            conditions: [ExitCondition { id: 0, operand: 0 }; 4],
            destination: 49,
            entrance: 3,
            exit_id: 1,
            script: 0,
        }])
    }
}

#[test]
fn model_fast_step3_clears_after_refused_map_start() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let player = ActorId {
        index: 0,
        generation: 0,
    };
    let transition = FieldTransition {
        state: 1,
        staged_map: None,
        fade_seen_held: false,
        attach_data_held: false,
    };

    world.application.flags_174 = 1;
    world.application.flags_176 &= !8;
    world.clock_environment.camera_halted = true;
    world.advance_field_transition(&mut Exits, player, transition)?;
    assert_eq!(world.application.flags_174 & 1, 0);
    assert!(world.clock_environment.camera_halted);
    assert!(world.model_resources.fast());
    let next = world.field_transition.unwrap();
    assert_eq!(next.state, 5);
    world.advance_field_transition(&mut Exits, player, next)?;
    assert!(!world.model_resources.fast());
    assert!(world.field_transition.is_none());
    assert_eq!(world.application.flags_176 & 8, 8);
    Ok(())
}

#[test]
fn step3_state4_registers_task4_without_actor_phase_source_read() -> io::Result<()> {
    struct NoTaskRead;
    impl EventAssets for NoTaskRead {
        fn prepare_process_task(
            &mut self,
            _: u8,
        ) -> io::Result<Option<super::super::application::TaskArtifact>> {
            panic!("Step3 Actors phase must not read a task image");
        }
    }
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.field_active = true;
    world.map.displayed = Some(5);
    let bytes: std::sync::Arc<[u8]> = vec![1, 2, 3].into();
    assert!(
        world.install_field_application_task(super::super::application::TaskArtifact {
            number: 2,
            disk: 28,
            overlay_index: 3,
            sha256: "field".into(),
            decoded: bytes.clone()
        })
    );
    let CreateOutcome::Created(player) = world.actors.create(1, 0, None, 0)? else {
        return Err(io::Error::other("player was not created"));
    };
    let seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "Step3 fixture".into(),
        vec![0; crate::game_state::ITEM_PARAMETER_BYTES].into(),
    )?;
    world.install_session_seed(seed.ready().unwrap().clone());
    map_change::resume_field_initializer(&mut world, 5);
    world.resume_field_step3_after_attachment();
    world.run_field_transition(&mut NoTaskRead, player, 1, |_, _, _| Ok(true))?;
    assert_eq!(world.field_transition.unwrap().state, 4);
    assert!(
        !world
            .application
            .records
            .iter()
            .any(|record| record.number == 4)
    );
    // Native Step3 permits the authored early clear while background is
    // still state8; registration must occur at this actual Run boundary.
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .set_config_event_flag(99, false);
    world.run_field_transition(&mut NoTaskRead, player, 1, |_, _, _| Ok(true))?;
    assert_eq!(
        world.field_transition.map(|transition| transition.state),
        Some(5)
    );
    assert_eq!(world.application.records[0].number, 4);
    assert_eq!(world.application.records[0].status, 1);
    assert!(world.application.artifacts[0].is_none());
    assert!(world.publish_battle_preload_application_artifact(
        super::super::application::TaskArtifact {
            number: 4,
            disk: 29,
            overlay_index: 4,
            sha256: "battle".into(),
            decoded: bytes
        }
    ));
    assert_eq!(world.application.records[0].status, 3);
    world.run_field_transition(&mut NoTaskRead, player, 1, |_, _, _| Ok(true))?;
    assert!(world.field_transition.is_none());
    assert!(!world.model_resources.fast());
    Ok(())
}
#[test]
fn live_reaction_blocks_contact_before_exit_records_or_conditions() -> io::Result<()> {
    struct UnexpectedExitRead;
    impl EventAssets for UnexpectedExitRead {
        fn map_exit_records(&mut self, _: u32) -> io::Result<Vec<ExitRecord>> {
            panic!("native reaction gate returns before exit records");
        }
    }

    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.displayed = Some(5);
    world.talk_action_running = true;
    let CreateOutcome::Created(player) = world.actors.create(1, 0, None, 0)? else {
        return Err(io::Error::other("player was not created"));
    };
    let actor = world.actors.get_mut(player).unwrap();
    actor.floor.attribute = 0x10;
    actor.floor.land_normal = 1 << 16;

    world.run_field_transition(&mut UnexpectedExitRead, player, 1, |_, _, _| {
        panic!("native reaction gate returns before exit conditions");
    })?;
    assert!(world.accuracy_fault.is_none());
    assert!(world.field_transition.is_none());
    assert_eq!(world.map.slots.slots()[1].map, 0);
    assert!(world.field_transition_flags.is_empty());

    world.talk_action_running = false;
    world.run_field_transition(&mut Exits, player, 1, |_, _, _| Ok(true))?;
    assert_eq!(
        world.field_transition.map(|transition| transition.state),
        Some(1)
    );
    assert_eq!(world.field_transition_flags, vec![(99, true)]);
    Ok(())
}

#[test]
fn active_transition_advances_after_reaction_acquires_field() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(player) = world.actors.create(1, 0, None, 0)? else {
        return Err(io::Error::other("player was not created"));
    };
    world.field_transition = Some(FieldTransition {
        state: 5,
        staged_map: None,
        fade_seen_held: false,
        attach_data_held: false,
    });
    world.talk_action_running = true;
    world.run_field_transition(&mut Exits, player, 1, |_, _, _| Ok(true))?;
    assert!(world.field_transition.is_none());
    Ok(())
}

#[test]
fn exit_facing_prefers_plus250_then_falls_back_to_authored_exit() -> io::Result<()> {
    struct Stands {
        first_empty: bool,
        reads: Vec<u32>,
    }
    impl EventAssets for Stands {
        fn map_stand_position(
            &mut self,
            _: u32,
            index: u32,
        ) -> io::Result<Option<crate::trigger_entry::StandPose>> {
            self.reads.push(index);
            Ok(Some(crate::trigger_entry::StandPose {
                authored: [0.0; 3],
                rotation: [0.0, if index == 251 { 0.5 } else { 1.0 }, 0.0],
                empty: index == 251 && self.first_empty,
            }))
        }
    }
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.displayed = Some(5);
    let CreateOutcome::Created(player) = world.actors.create(1, 0, None, 0)? else {
        return Err(io::Error::other("player was not created"));
    };
    let mut assets = Stands {
        first_empty: false,
        reads: Vec::new(),
    };
    world.prepare_walked_exit(&mut assets, player, 1)?;
    assert_eq!(assets.reads, vec![251]);
    assert_eq!(
        world
            .actors
            .get(player)
            .map(|actor| actor.rotate.target.yaw),
        Some(0.5 + f32::from_bits(0x4049_0fdb))
    );
    assets.first_empty = true;
    assets.reads.clear();
    world.prepare_walked_exit(&mut assets, player, 1)?;
    assert_eq!(assets.reads, vec![251, 1]);
    assert_eq!(
        world
            .actors
            .get(player)
            .map(|actor| actor.rotate.target.yaw),
        Some(1.0 + f32::from_bits(0x4049_0fdb))
    );
    Ok(())
}

#[test]
fn party_preloads_own_each_slot_and_restore_counted_references() -> io::Result<()> {
    use crate::{checkpoint::WorldState, model_resources::Key};
    struct Files;
    impl EventAssets for Files {
        fn character_file_source_owned(&self) -> bool {
            true
        }
        fn character_file_span(
            &mut self,
            character: u16,
            _: u8,
            _: u16,
        ) -> io::Result<Option<crate::character_files::SourceSpan>> {
            Ok(Some(crate::character_files::SourceSpan {
                disk: character.into(),
                offset: 0,
                length: 64,
            }))
        }
    }
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut wanted = [PartyWeaponPreload::default(); 5];
    wanted[0] = PartyWeaponPreload {
        character: 1,
        weapons: [3001, 3001],
    };
    wanted[1] = PartyWeaponPreload {
        character: 22,
        weapons: [3001, 0],
    };
    let key = Key {
        character: 3001,
        selector: 1,
    };
    let linked = Key {
        selector: 0x1801,
        ..key
    };
    world.replace_field_party_weapon_preloads(&mut Files, wanted)?;
    assert_eq!(world.model_resources.model(key).unwrap().references, 3);
    assert_eq!(
        world.model_resources.animation(linked).unwrap().references,
        3
    );
    let saved = WorldState::capture(&world);
    let digest = world.seeded_digest("preloads".into());
    // Unchanged slot identities add no references; another party member
    // with the same weapon owns an independent reference.
    world.replace_field_party_weapon_preloads(&mut Files, wanted)?;
    assert_eq!(world.model_resources.model(key).unwrap().references, 3);
    wanted[0].character = 23;
    wanted[0].weapons = [3001, 0];
    world.replace_field_party_weapon_preloads(&mut Files, wanted)?;
    assert_eq!(world.model_resources.model(key).unwrap().references, 2);
    assert_eq!(
        world.model_resources.animation(linked).unwrap().references,
        2
    );
    world.clear_field_party_weapon_slot(1);
    assert_eq!(world.model_resources.model(key).unwrap().references, 1);
    assert_eq!(
        world.model_resources.animation(linked).unwrap().references,
        1
    );
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("preloads".into()), digest);
    assert_eq!(world.model_resources.model(key).unwrap().references, 3);
    assert_eq!(
        world.model_resources.animation(linked).unwrap().references,
        3
    );
    for slot in 0..5 {
        world.clear_field_party_weapon_slot(slot);
    }
    assert_eq!(
        world.model_resources.model(key).map_or(0, |m| m.references),
        0
    );
    assert_eq!(
        world
            .model_resources
            .animation(linked)
            .map_or(0, |m| m.references),
        0
    );
    Ok(())
}

#[test]
fn actual_contact_uses_step3_without_common_script_or_schedule_substitution() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.displayed = Some(5);
    let CreateOutcome::Created(player) = world.actors.create(1, 0, None, 0)? else {
        return Err(io::Error::other("player was not created"));
    };
    let actor = world
        .actors
        .get_mut(player)
        .ok_or_else(|| io::Error::other("missing player"))?;
    actor.floor.attribute = 0x10;
    actor.floor.land_normal = 1 << 16;
    actor.data_attached = true; // The field caller already has its live hero.
    let mut assets = Exits;
    world.run_field_transition(&mut assets, player, 1, |_, _, _| Ok(true))?;
    assert_eq!(world.map.slots.slots()[1].map, 49);
    assert_eq!(world.field_transition_flags, vec![(99, true)]);
    world.clock_environment.camera_halted = true;
    world.run_field_transition(&mut assets, player, 1, |_, _, _| Ok(true))?;
    assert!(!world.clock_environment.camera_halted);
    assert_eq!(
        world.map.transition.map(|transition| transition.flags),
        Some(0x7f)
    );
    assert!(
        world
            .field_transition
            .is_some_and(|transition| transition.attach_data_held)
    );
    assert_eq!(world.event_file, None);
    assert!(
        !world
            .pending_script_starts
            .iter()
            .any(|start| start.mode == 1)
    );
    assert!(world.complete_map_load(49));
    let mut state6_held_for_preload = false;
    for _ in 0..100 {
        world.run_background(&mut assets, 1.0)?;
        if world
            .map
            .transition
            .is_some_and(|transition| transition.state == 6)
            && world
                .field_transition
                .is_some_and(|transition| transition.attach_data_held)
        {
            state6_held_for_preload = true;
        }
        world.run_fade(1.0)?;
        if world.field_transition.is_some() {
            world.run_field_transition(&mut assets, player, 1, |_, _, _| Ok(true))?;
        }
    }
    assert_eq!(world.map.displayed, Some(49));
    assert!(
        state6_held_for_preload,
        "change map process state 6 must wait for the Step3 hero/model preload transition"
    );
    assert!(world.field_transition.is_none());
    assert!(
        world
            .pending_script_starts
            .iter()
            .any(|start| start.mode == 3 && start.script == 0)
    );
    Ok(())
}
