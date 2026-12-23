use super::super::{PlaybackPolicy, World};
use super::*;
use lycoris_core::GameBuild;

#[test]
fn keep_going_command0a_updates_flag99_before_next_condition() -> io::Result<()> {
    let policy = PlaybackPolicy {
        accuracy: crate::accuracy::AccuracyPolicy::Preview,
        ..PlaybackPolicy::default()
    };
    let mut world = World::new_session(GameBuild::Usa, policy);
    world.field_active = true;
    world.map.displayed = Some(5);
    assert!(world.install_field_application_task(TaskArtifact {
        number: 2,
        disk: 28,
        overlay_index: 3,
        sha256: "field".into(),
        decoded: vec![1, 2, 3].into()
    }));
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );

    let words = [
        0x0144_5645u32,
        0,
        0,
        0x8003_000a,
        0x8000_0302,
        0x0100_0001,
        99,
        1,
        0,
        0x0000_000f,
    ];
    let payload: std::sync::Arc<[u8]> = words
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>()
        .into();
    let mut slots = interpreter.slots_snapshot();
    slots[0].defaults.status = 0x80;
    slots[0].script_number = 77;
    slots[0].payload = Some(payload);
    slots[0].cursor = crate::script::Cursor(Some(12));
    interpreter.restore_slots(slots)?;
    let mut assets = super::super::NoAssets;
    let mut host = super::super::WorldHost {
        world: &mut world,
        assets: &mut assets,
    };
    interpreter.run(&mut host)?;
    assert!(interpreter.flags.get(0));
    assert!(interpreter.flags.get(99));
    assert_eq!(world.game_mode.pending, 3);
    assert!(interpreter.trace().iter().any(|entry| entry.opcode == 0x02));
    assert!(interpreter.trace().iter().any(|entry| entry.opcode == 0x0f));
    assert!(!interpreter.trace().iter().any(|entry| entry.opcode == 0x00));
    Ok(())
}

#[test]
fn items_child_source_binding_uses_current_personal_inventory() -> io::Result<()> {
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "items-source".into(),
        std::sync::Arc::from(vec![0u8; crate::game_state::ITEM_PARAMETER_BYTES]),
    )?;
    let ready = seed
        .ready_mut()
        .ok_or_else(|| io::Error::other("missing ready seed"))?;
    ready.state.config.set_current_character(2);
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    assert!(world.game_mode.menu.start(3));
    assert!(world.game_mode.menu.select_tag(2));
    assert!(world.game_mode.menu.confirm());
    let child = world.prepare_camp_items_child()?;
    assert!(world.game_mode.menu.start_items_child(child));
    world.refresh_camp_presentations(None)?;
    assert_eq!(world.game_mode.menu.items_rows.as_ref().unwrap(), &[]);
    assert_eq!(world.game_mode.menu.items_normal_usage, Some((0, 200)));
    let record = world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(2)
        .unwrap();
    record.inventory.second[0] = crate::inventory::ItemInfo([1, 0, 1, 0]);
    world.refresh_camp_presentations(None)?;
    assert_eq!(world.game_mode.menu.items_rows.as_ref().unwrap().len(), 1);
    assert_eq!(world.game_mode.menu.items_rows.as_ref().unwrap()[0].item, 1);
    assert_eq!(world.game_mode.menu.items_normal_usage, Some((1, 200)));
    world.game_mode.menu.items.as_mut().unwrap().selected_row = 5;
    let record = world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(2)
        .unwrap();
    record.inventory.second[0] = crate::inventory::ItemInfo([0; 4]);
    world.refresh_camp_presentations(None)?;
    assert!(world.game_mode.menu.items_rows.as_ref().unwrap().is_empty());
    assert_eq!(world.game_mode.menu.items.as_ref().unwrap().selected_row, 0);
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    world.game_mode.menu.items_rows = None;
    world.game_mode.menu.items = None;
    checkpoint.restore(&mut world)?;
    assert!(world.game_mode.menu.items.is_some());
    assert_eq!(world.game_mode.menu.items_rows.as_ref().unwrap(), &[]);
    // A live invalid item must fail publication and leave the previous
    // checkpointed projection intact, not silently become an empty row.
    let record = world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(2)
        .unwrap();
    record.inventory.second[0] = crate::inventory::ItemInfo([0xff, 0xff, 1, 0]);
    assert!(world.refresh_camp_presentations(None).is_err());
    assert_eq!(world.game_mode.menu.items_rows.as_ref().unwrap(), &[]);
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );
    let pad = |pressed| Ps2PadState {
        connected: true,
        pressed,
        ..Default::default()
    };
    use super::super::game_mode::CampItemsFocus;

    assert_eq!(world.game_mode.menu.items_focus, Some(CampItemsFocus::List));
    world.run_application_mode(&mut interpreter, pad(crate::pad::LEFT), 1.)?;
    assert_eq!(world.game_mode.menu.items_focus, Some(CampItemsFocus::List));
    for _ in 0..9 {
        world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    }
    assert!(!world.game_mode.menu.items_list_moving());

    world.run_application_mode(&mut interpreter, pad(crate::pad::LEFT), 1.)?;
    assert_eq!(world.game_mode.menu.items_focus, Some(CampItemsFocus::Tabs));
    world.run_application_mode(&mut interpreter, pad(crate::pad::RIGHT), 1.)?;
    assert_eq!(world.game_mode.menu.items_focus, Some(CampItemsFocus::List));
    world.run_application_mode(&mut interpreter, pad(crate::pad::LEFT), 1.)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::CROSS), 1.)?;
    assert_eq!(world.game_mode.menu.items_focus, Some(CampItemsFocus::List));

    world.run_application_mode(&mut interpreter, pad(0), 9.)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::R1), 1.)?;
    assert!(world.game_mode.menu.items.as_ref().unwrap().special_bank);
    world.run_application_mode(&mut interpreter, pad(0), 9.)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::LEFT), 1.)?;
    assert_eq!(world.game_mode.menu.items_focus, Some(CampItemsFocus::List));
    world.run_application_mode(&mut interpreter, pad(0), 9.)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::R1), 1.)?;
    assert!(!world.game_mode.menu.items.as_ref().unwrap().special_bank);
    // Tab Circle stops the tab; the list is already idle, so Items ends.
    world.run_application_mode(&mut interpreter, pad(0), 9.)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::LEFT), 1.)?;

    world.run_application_mode(&mut interpreter, pad(0), 6.)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::CIRCLE), 1.)?;
    assert_eq!(
        world.game_mode.menu.items.as_ref().unwrap().phase,
        crate::message::window_items::ItemsPhase::Returning
    );
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(2)
        .unwrap()
        .inventory
        .second[0] = crate::inventory::ItemInfo([0; 4]);
    world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    assert_eq!(world.game_mode.menu.page, CampPage::Top);
    assert_eq!(world.game_mode.menu.items_focus, None);
    assert!(world.game_mode.menu.items.is_none());
    Ok(())
}
#[test]
fn discard_waits_for_count_action_and_list_parent_work() -> io::Result<()> {
    use super::super::game_mode::CampItemsFocus;
    let mut table = vec![0u8; crate::game_state::ITEM_PARAMETER_BYTES];
    table[28 + 0x14] = 0x10;
    table[28 + 0x15] = 0x80;
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "items-discard".into(),
        std::sync::Arc::from(table),
    )?;
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_current_character(1);
    ready.state.people.get_mut(1).unwrap().inventory.second[0] =
        crate::inventory::ItemInfo([1, 0, 5, 0]);
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    assert!(world.game_mode.menu.start(3));
    assert!(world.game_mode.menu.select_tag(2));
    assert!(world.game_mode.menu.confirm());
    let child = world.prepare_camp_items_child()?;
    assert!(world.game_mode.menu.start_items_child(child));
    world.game_mode.menu.items_focus = Some(CampItemsFocus::List);
    world.refresh_camp_presentations(None)?;
    let mut interpreter = Interpreter::new(
        ready.state.flags.clone(),
        crate::rng::EngineRandom::from_seed(1),
    );
    let pad = |pressed| Ps2PadState {
        connected: true,
        pressed,
        ..Default::default()
    };
    for _ in 0..9 {
        world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    }
    world.run_application_mode(&mut interpreter, pad(crate::pad::CROSS), 1.)?;
    assert_eq!(
        world.game_mode.menu.items_focus,
        Some(CampItemsFocus::Action)
    );
    assert_eq!(world.game_mode.menu.items_action.unwrap().selected, 1);
    world.run_application_mode(&mut interpreter, pad(crate::pad::DOWN), 1.)?;
    assert_eq!(world.game_mode.menu.items_action.unwrap().selected, 2);
    world.run_application_mode(&mut interpreter, pad(crate::pad::CROSS), 1.)?;
    assert_eq!(
        world.game_mode.menu.items_focus,
        Some(CampItemsFocus::Count)
    );
    // Count PAF370 entry duration11 blocks directions, but not Cross/Circle.
    for _ in 0..11 {
        world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    }
    assert!(!world.game_mode.menu.items_action.unwrap().count_moving());
    world.run_application_mode(&mut interpreter, pad(crate::pad::UP), 1.)?;
    assert_eq!(world.game_mode.menu.items_action.unwrap().count, 2);
    world.run_application_mode(&mut interpreter, pad(crate::pad::CROSS), 1.)?;
    assert_eq!(
        world.game_mode.menu.items_focus,
        Some(CampItemsFocus::LastAsk)
    );
    assert!(!world.game_mode.menu.items_action.unwrap().ask_yes);
    world.run_application_mode(&mut interpreter, pad(crate::pad::UP), 1.)?;
    assert!(!world.game_mode.menu.items_action.unwrap().ask_yes);
    for _ in 0..8 {
        world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    }
    world.run_application_mode(&mut interpreter, pad(crate::pad::UP), 1.)?;
    assert!(world.game_mode.menu.items_action.unwrap().ask_yes);
    world.run_application_mode(&mut interpreter, pad(crate::pad::CROSS), 1.)?;
    assert_eq!(
        world.game_mode.menu.items_focus,
        Some(CampItemsFocus::AskResult)
    );
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    let quantity = |world: &World| {
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(1)
            .unwrap()
            .inventory
            .get(0)
            .unwrap()
            .quantity()
    };
    let no_pad = Ps2PadState::default();
    world.run_application_mode(&mut interpreter, no_pad, 1.)?;
    assert_eq!(
        world.game_mode.menu.items_focus,
        Some(CampItemsFocus::CountResult)
    );
    assert_eq!(quantity(&world), 5);
    world.run_application_mode(&mut interpreter, no_pad, 1.)?;
    assert_eq!(
        world.game_mode.menu.items_focus,
        Some(CampItemsFocus::ActionResult)
    );
    assert_eq!(quantity(&world), 5);
    world.run_application_mode(&mut interpreter, no_pad, 1.)?;
    assert_eq!(world.game_mode.menu.items_focus, Some(CampItemsFocus::List));
    assert_eq!(quantity(&world), 3);
    assert!(interpreter.flags.get(437));
    assert_eq!(
        world.game_mode.menu.items_rows.as_ref().unwrap()[0].quantity,
        3
    );
    checkpoint.restore(&mut world)?;
    assert_eq!(
        world.game_mode.menu.items_focus,
        Some(CampItemsFocus::AskResult)
    );
    assert_eq!(quantity(&world), 5);
    Ok(())
}

#[test]
fn held_count_direction_uses_the_shared_repeat_and_checkpoint() -> io::Result<()> {
    use super::super::game_mode::CampItemsFocus;
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "items-repeat".into(),
        std::sync::Arc::from(vec![0u8; crate::game_state::ITEM_PARAMETER_BYTES]),
    )?;
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_current_character(1);
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    assert!(world.game_mode.menu.start(3));
    assert!(world.game_mode.menu.select_tag(2));
    assert!(world.game_mode.menu.confirm());
    let child = world.prepare_camp_items_child()?;
    assert!(world.game_mode.menu.start_items_child(child));
    world.game_mode.menu.items_focus = Some(CampItemsFocus::List);
    let facts = super::super::camp_item_actions::CampItemActions {
        item: 1,
        inventory_index: 0,
        quantity: 20,
        can_discard: true,
        can_use: false,
        kind: 1,
        target_mode: 0,
        effect: 0,
    };
    assert!(world.game_mode.menu.start_items_action(facts));
    world
        .game_mode
        .menu
        .items_action
        .as_mut()
        .unwrap()
        .select_action(true);
    assert!(world.game_mode.menu.start_items_count());
    let mut interpreter = Interpreter::new(
        ready.state.flags.clone(),
        crate::rng::EngineRandom::from_seed(1),
    );
    for _ in 0..11 {
        world.run_application_mode(&mut interpreter, Ps2PadState::default(), 1.)?;
    }
    assert!(!world.game_mode.menu.items_action.unwrap().count_moving());
    let mut hold = |world: &mut World, edge: u16| -> io::Result<()> {
        let pad = Ps2PadState {
            connected: true,
            held: crate::pad::UP,
            pressed: edge,
            ..Default::default()
        };
        let repeat = world.pad.window_direction_edges(crate::pad::UP, edge);
        world.run_application_mode_with_repeat(&mut interpreter, pad, repeat, edge, 1.)?;
        Ok(())
    };
    hold(&mut world, crate::pad::UP)?;
    assert_eq!(world.game_mode.menu.items_action.unwrap().count, 2);
    for _ in 0..6 {
        hold(&mut world, 0)?;
    }
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    for _ in 0..6 {
        hold(&mut world, 0)?;
    }
    assert_eq!(world.game_mode.menu.items_action.unwrap().count, 2);
    hold(&mut world, 0)?;
    assert_eq!(world.game_mode.menu.items_action.unwrap().count, 3);
    checkpoint.restore(&mut world)?;
    assert_eq!(world.game_mode.menu.items_action.unwrap().count, 2);
    for _ in 0..7 {
        hold(&mut world, 0)?;
    }
    assert_eq!(world.game_mode.menu.items_action.unwrap().count, 3);
    Ok(())
}

#[test]
fn checkpoint_midcamp_restores_application_and_environment() -> io::Result<()> {
    let policy = PlaybackPolicy {
        accuracy: crate::accuracy::AccuracyPolicy::Preview,
        ..PlaybackPolicy::default()
    };
    let mut world = World::new_session(GameBuild::Usa, policy);
    world.field_active = true;
    world.map.displayed = Some(5);
    let file = crate::placement::character_file(1, GameBuild::Usa);
    let crate::actors::CreateOutcome::Created(hero) = world.actors.create(1, 0, file, 0)? else {
        return Err(io::Error::other("hero creation refused"));
    };
    world.actors.get_mut(hero).unwrap().halt_mask = 2;
    world.actors.get_mut(hero).unwrap().data_attached = true;
    world.map.visibility.set_display(0, true);
    world.map.world_clock.selected = 1;
    world.camera_system.system.lens_mut().angle_260 = 47.5;
    world.camera_system.rail_frame = 8.25;
    world.application.stick_as_dpad = 0xa5;
    let field_camera = world.camera_system.clone();
    world.script_pause = super::super::script_pause::ScriptPauseFloat::from_bits(4.0f32.to_bits());
    let bytes: std::sync::Arc<[u8]> = vec![1, 2, 3].into();
    assert!(world.install_field_application_task(TaskArtifact {
        number: 2,
        disk: 28,
        overlay_index: 3,
        sha256: "field".into(),
        decoded: bytes.clone()
    }));
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );
    assert_eq!(
        world.game_mode.request(3, &mut world.application, 0),
        super::super::game_mode::ModeRequest::Accepted
    );
    let first = world.run_application_mode(&mut interpreter, Ps2PadState::default(), 1.)?;
    assert!(first.contains(&ModeEffect::SaveAndHalt));
    assert_eq!(world.map.world_clock.selected, 0);
    assert_eq!(world.actors.get(hero).unwrap().halt_mask, 10);
    assert_eq!(f32::from_bits(world.script_pause.bits()), 3.);
    assert!(world.publish_camp_application_artifact(TaskArtifact {
        number: 3,
        disk: 30,
        overlay_index: 5,
        sha256: "camp".into(),
        decoded: bytes
    }));
    world.fade.replace(0, ColorFade::new(0, 0, 0., 17, 0)?)?;
    assert!(
        world
            .run_application_mode(&mut interpreter, Ps2PadState::default(), 1.)?
            .contains(&ModeEffect::RunCampTask)
    );
    world.run_application_mode(&mut interpreter, Ps2PadState::default(), 1.)?;
    assert!(world.game_mode.menu.active);
    assert_eq!(world.game_mode.menu.saved_pause_byte, Some(0xa5));
    assert_eq!(world.application.stick_as_dpad, 1);
    for group in 0..crate::script_sprites::GROUP_COUNT {
        assert_eq!(world.script_sprites.helper_display(group), Some(false));
    }
    assert_eq!(world.map.visibility.display(0), Some(false));
    assert!(world.actors.get(hero).unwrap().render.no_render);
    assert!(
        world
            .game_mode
            .environment
            .as_ref()
            .unwrap()
            .display
            .is_some()
    );
    assert!(
        world
            .game_mode
            .environment
            .as_ref()
            .unwrap()
            .windows
            .is_some()
    );

    assert_eq!(
        world
            .game_mode
            .environment
            .as_ref()
            .and_then(|environment| environment.camera.as_ref())
            .map(|camera| camera.saved()),
        Some(&field_camera)
    );
    assert_ne!(world.camera_system.rail_frame, 8.25);
    world.camera_system.system.lens_mut().angle_260 = 13.0;
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    world.game_mode = Default::default();
    world.application = Default::default();
    world.map.world_clock.selected = 1;
    world.actors.get_mut(hero).unwrap().halt_mask = 0;
    world.actors.get_mut(hero).unwrap().render.no_render = false;
    world.map.visibility.set_display(0, true);
    world.script_pause = Default::default();
    world.camera_system = Default::default();
    checkpoint.restore(&mut world)?;
    assert!(world.game_mode.menu.active);
    assert_eq!(world.camera_system.system.lens().angle_260, 13.0);
    world.camera_system.system.lens_mut().angle_260 = field_camera.system.lens().angle_260 + 1.0;
    let mut changed = world.clone();
    if let Some(camera) = changed
        .game_mode
        .environment
        .as_mut()
        .and_then(|environment| environment.camera.take())
    {
        let mut saved = camera.saved().clone();
        saved.rail_frame = 9.0;
        changed.game_mode.environment.as_mut().unwrap().camera = Some(
            super::super::camp_camera::CampCameraSnapshot::push(&mut saved)?,
        );
    }
    assert_ne!(
        changed.seeded_digest(String::new()),
        world.seeded_digest(String::new())
    );

    assert_eq!(world.application.task_readiness(3), 4);
    assert_eq!(world.actors.get(hero).unwrap().halt_mask, 10);
    assert!(world.actors.get(hero).unwrap().render.no_render);
    assert_eq!(world.map.visibility.display(0), Some(false));
    assert_eq!(f32::from_bits(world.script_pause.bits()), 1.);

    assert!(world.actors.remove(hero));
    let crate::actors::CreateOutcome::Created(replacement) = world.actors.create(2, 0, None, 0)?
    else {
        return Err(io::Error::other("replacement creation refused"));
    };
    let crate::actors::CreateOutcome::Created(new_slot) = world.actors.create(3, 0, None, 0)?
    else {
        return Err(io::Error::other("new-slot creation refused"));
    };
    assert_eq!(replacement.index, hero.index);
    assert_ne!(replacement.generation, hero.generation);
    world.actors.get_mut(replacement).unwrap().halt_mask = 0x55;
    world.actors.get_mut(new_slot).unwrap().halt_mask = 0x33;
    let exit = Ps2PadState {
        connected: true,
        pressed: crate::pad::CIRCLE,
        ..Default::default()
    };

    for _ in 0..128 {
        if world.fade.get(0).is_none_or(|fade| fade.working() != 1) {
            break;
        }
        world.fade.run(1.0, false)?;
    }
    assert_ne!(world.fade.get(0).map(|fade| fade.working()), Some(1));
    world.run_application_mode(&mut interpreter, Ps2PadState { pressed: 0, ..exit }, 6.)?;
    assert_eq!(
        world.run_application_mode(&mut interpreter, exit, 1.)?,
        vec![ModeEffect::BeginExitFade]
    );
    assert!(
        world
            .run_application_mode(&mut interpreter, Ps2PadState::default(), 1.)?
            .is_empty()
    );
    world.fade.replace(0, ColorFade::new(0, 0, 0., 17, 0)?)?;
    assert!(
        world
            .run_application_mode(&mut interpreter, Ps2PadState::default(), 1.)?
            .is_empty()
    );
    assert_eq!(world.application.task_readiness(3), 7);
    let release_checkpoint = crate::checkpoint::WorldState::capture(&world);
    world.application.records[1] = Default::default();
    release_checkpoint.restore(&mut world)?;
    assert_eq!(world.application.task_readiness(3), 7);
    let mut assets = super::super::NoAssets;
    world.run_battle_task_watcher(&mut assets, &mut interpreter)?;
    assert_eq!(world.application.task_readiness(3), 6);
    assert_eq!(world.application.stick_as_dpad, 0xa5);
    for group in 0..crate::script_sprites::GROUP_COUNT {
        assert_eq!(world.script_sprites.helper_display(group), Some(true));
    }
    assert_eq!(
        world.run_application_mode(&mut interpreter, Ps2PadState::default(), 1.)?,
        vec![ModeEffect::RestoreField]
    );
    assert_eq!(world.map.world_clock.selected, 1);
    assert_eq!(world.actors.get(replacement).unwrap().halt_mask, 2);
    assert_eq!(world.actors.get(new_slot).unwrap().halt_mask, 0);
    assert!(!world.actors.get(replacement).unwrap().render.no_render);
    assert!(!world.actors.get(new_slot).unwrap().render.no_render);
    assert_eq!(world.map.visibility.display(0), Some(true));

    assert_eq!(world.camera_system, field_camera);
    assert!(!world.game_mode.menu.active);
    assert_eq!(world.application.task_readiness(3), 6);
    assert!(world.application.artifacts.iter().any(|artifact| {
        artifact
            .as_ref()
            .is_some_and(|artifact| artifact.number == 3)
    }));
    Ok(())
}

#[test]
fn camp_task_only_starts_after_source_artifact_and_run_stage() -> io::Result<()> {
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.field_active = true;
    let bytes: std::sync::Arc<[u8]> = vec![1, 2, 3].into();
    let field = TaskArtifact {
        number: 2,
        disk: 28,
        overlay_index: 3,
        sha256: "field".to_owned(),
        decoded: bytes.clone(),
    };
    assert!(world.install_field_application_task(field));
    assert_eq!(world.application.task_readiness(2), 4);
    assert!(world.messages.windows.overlay_running(Overlay::Field));
    assert_eq!(
        world.game_mode.request(3, &mut world.application, 0),
        super::super::game_mode::ModeRequest::Accepted
    );
    let effects = world.advance_application_mode(true);
    assert_eq!(
        effects,
        vec![
            ModeEffect::SaveAndHalt,
            ModeEffect::BeginCamp,
            ModeEffect::StopMapNameAndLoadCampAssets
        ]
    );
    assert_eq!(world.application.task_readiness(3), 1);
    let camp = TaskArtifact {
        number: 3,
        disk: 30,
        overlay_index: 5,
        sha256: "camp".to_owned(),
        decoded: bytes,
    };
    assert!(world.publish_camp_application_artifact(camp));
    assert_eq!(world.application.task_readiness(3), 3);
    assert!(
        world
            .advance_application_mode(false)
            .contains(&ModeEffect::RunCampTask)
    );
    assert_eq!(world.application.task_readiness(3), 3);
    assert_eq!(
        world.advance_application_mode(false),
        vec![ModeEffect::CampFadeIn]
    );
    assert_eq!(world.application.task_readiness(3), 4);
    assert!(world.game_mode.menu.active);
    assert!(world.messages.windows.overlay_running(Overlay::Camp));
    assert!(world.game_mode.menu.cancel());
    assert_eq!(
        world.advance_application_mode(false),
        vec![ModeEffect::BeginExitFade]
    );
    assert!(world.advance_application_mode(true).is_empty());
    assert!(world.advance_application_mode(false).is_empty());
    assert_eq!(world.application.task_readiness(3), 7);
    assert!(world.battle.runtime.is_none());
    let mut assets = super::super::NoAssets;
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );
    world.run_battle_task_watcher(&mut assets, &mut interpreter)?;
    assert_eq!(world.application.task_readiness(3), 6);
    assert_eq!(
        world.advance_application_mode(false),
        vec![ModeEffect::RestoreField]
    );
    assert!(!world.messages.windows.overlay_running(Overlay::Camp));
    assert!(world.messages.windows.overlay_running(Overlay::Field));
    let retained = world
        .application
        .artifacts
        .iter()
        .find_map(|artifact| artifact.as_ref().filter(|artifact| artifact.number == 3))
        .cloned()
        .unwrap();
    assert_eq!(
        world.game_mode.request(3, &mut world.application, 0),
        super::super::game_mode::ModeRequest::Accepted
    );
    world.advance_application_mode(true);
    // Setting the process task reuses the kept decoded image at raw 5 /
    // readiness 3; a fresh disk-read stage 3 / readiness 2 is not repeated.
    assert_eq!(world.application.task_readiness(3), 3);
    assert_eq!(
        world
            .application
            .records
            .iter()
            .find(|row| row.number == 3)
            .unwrap()
            .status,
        5
    );
    assert_eq!(
        world
            .application
            .artifacts
            .iter()
            .find_map(|artifact| { artifact.as_ref().filter(|artifact| artifact.number == 3) }),
        Some(&retained)
    );
    Ok(())
}

#[test]
fn field_start_reopens_world_clock_saved_under_pushed_time_enable() -> io::Result<()> {
    use crate::game_state::{ITEM_PARAMETER_BYTES, SessionSeed};
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    let seed = SessionSeed::blank(
        GameBuild::Usa,
        "saved clock enable".into(),
        vec![0; ITEM_PARAMETER_BYTES].into(),
    )?;
    world.install_session_seed(seed.ready().unwrap().clone());
    let seed = world.session_seed.as_mut().unwrap();
    seed.state.config.update_application_flag_byte(3, 0x10, 0)?;
    world.map.world_clock = seed.state.config.world_clock();
    assert!(!world.map.world_clock.enabled);
    world.field_active = true;
    assert!(world.install_field_application_task(TaskArtifact {
        number: 2,
        disk: 28,
        overlay_index: 3,
        sha256: "field".into(),
        decoded: vec![1, 2, 3].into()
    }));
    // Every field start enables the world clock in the config.
    assert!(world.map.world_clock.enabled);
    let config = &world.session_seed.as_ref().unwrap().state.config;
    assert!(config.world_clock().enabled);
    Ok(())
}
// The camp item list's Select sorts every possession by its OtherData 1
// member 9 key, keeps the cursor index and plays the sort sound (SE 8); the
// special bank takes the press and changes nothing.
#[test]
fn items_select_sorts_the_possessions_and_keeps_the_cursor_index() -> io::Result<()> {
    use super::super::game_mode::CampItemsFocus;
    let mut table = vec![0u8; crate::game_state::ITEM_PARAMETER_BYTES];
    for item in 1..=3 {
        table[28 * item + 0x14] = 0x10;
    }
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "items-sort".into(),
        std::sync::Arc::from(table),
    )?;
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_current_character(1);
    let inventory = &mut ready.state.people.get_mut(1).unwrap().inventory;
    for (slot, item) in [3u8, 1, 2].into_iter().enumerate() {
        inventory.second[slot] = crate::inventory::ItemInfo([item, 0, item, 0]);
    }
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    world.camp_item_sort_keys = Some(std::sync::Arc::from([0u16, 10, 20, 30]));
    assert!(world.game_mode.menu.start(3));
    assert!(world.game_mode.menu.select_tag(2));
    assert!(world.game_mode.menu.confirm());
    let child = world.prepare_camp_items_child()?;
    assert!(world.game_mode.menu.start_items_child(child));
    world.game_mode.menu.items_focus = Some(CampItemsFocus::List);
    world.refresh_camp_presentations(None)?;
    let mut interpreter = Interpreter::new(
        ready.state.flags.clone(),
        crate::rng::EngineRandom::from_seed(1),
    );
    let pad = |pressed| Ps2PadState {
        connected: true,
        pressed,
        ..Default::default()
    };
    for _ in 0..9 {
        world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    }
    world.run_application_mode(&mut interpreter, pad(crate::pad::DOWN), 1.)?;
    let _ = world.take_audio_publication(1, 1.0);
    let order = |world: &World| {
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(1)
            .unwrap()
            .inventory
            .second[..3]
            .iter()
            .map(|entry| (entry.item(), entry.quantity()))
            .collect::<Vec<_>>()
    };
    let selected = world.game_mode.menu.items.as_ref().unwrap().selected_row;
    world.run_application_mode(&mut interpreter, pad(crate::pad::SELECT), 1.)?;
    assert_eq!(order(&world), [(1, 1), (2, 2), (3, 3)]);
    assert_eq!(
        world.game_mode.menu.items.as_ref().unwrap().selected_row,
        selected
    );
    assert!(
        world
            .take_audio_publication(1, 1.0)
            .requests
            .iter()
            .any(|request| matches!(
                request.kind,
                crate::world::audio::AudioRequestKind::SePlay { bank: 0, id: 8, .. }
            ))
    );

    // The special bank ignores Select.
    let inventory = &mut world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(1)
        .unwrap()
        .inventory;
    inventory.second.swap(0, 2);
    world.game_mode.menu.items.as_mut().unwrap().special_bank = true;
    let before = order(&world);
    world.run_application_mode(&mut interpreter, pad(crate::pad::SELECT), 1.)?;
    assert_eq!(order(&world), before);
    assert!(world.take_audio_publication(1, 1.0).requests.is_empty());
    Ok(())
}

// A button newly pressed in the same frame as a direction masks the camp
// cursor's pad words with 0xFF0F, so the cursor stays.
#[test]
fn camp_new_button_drops_the_same_run_direction() -> io::Result<()> {
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "camp-direction-mask".into(),
        std::sync::Arc::from(vec![0u8; crate::game_state::ITEM_PARAMETER_BYTES]),
    )?;
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_current_character(1);
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    assert!(world.game_mode.menu.start(3));
    let mut interpreter = Interpreter::new(
        ready.state.flags.clone(),
        crate::rng::EngineRandom::from_seed(1),
    );
    let pad = |pressed| Ps2PadState {
        connected: true,
        pressed,
        ..Default::default()
    };
    for _ in 0..9 {
        world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    }
    assert_eq!(world.game_mode.menu.selection, 1);
    let both = crate::pad::DOWN | crate::pad::SQUARE;
    world.run_application_mode(&mut interpreter, pad(both), 1.)?;
    assert_eq!(world.game_mode.menu.selection, 1);
    world.run_application_mode(&mut interpreter, pad(crate::pad::DOWN), 1.)?;
    assert_eq!(world.game_mode.menu.selection, 2);
    Ok(())
}

// After the exit fade ends the camp waits on black for the equipment return.
// Its cursor and windows are gone by then, so a held stick moves nothing and
// plays no cursor sound, and the stick no longer acts as the D-pad.
#[test]
fn camp_exit_reads_no_pad_while_the_black_holds() -> io::Result<()> {
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "camp-exit-hold".into(),
        std::sync::Arc::from(vec![0u8; crate::game_state::ITEM_PARAMETER_BYTES]),
    )?;
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_current_character(1);
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    assert!(world.game_mode.menu.start(3));
    world.game_mode.stage = 3;
    assert!(world.game_mode.menu.confirm());
    assert!(world.game_mode.menu.start_status_party(2, 0));
    world.application.stick_as_dpad = 1;
    world.game_mode.menu.saved_pause_byte = Some(0);
    let mut interpreter = Interpreter::new(
        ready.state.flags.clone(),
        crate::rng::EngineRandom::from_seed(1),
    );
    let pad = |pressed| Ps2PadState {
        connected: true,
        pressed,
        ..Default::default()
    };
    for _ in 0..9 {
        world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    }
    let down = crate::pad::DOWN;
    let held = Ps2PadState {
        connected: true,
        held: down,
        ..Default::default()
    };
    let cursor_sounds = |world: &World, from: usize| {
        world.audio_requests[from..]
            .iter()
            .filter(|request| {
                matches!(
                    request.kind,
                    super::super::audio::AudioRequestKind::SePlay { bank: 0, id: 0, .. }
                )
            })
            .count()
    };

    // Before the exit the held stick moves the party cursor.
    let mut open = world.clone();
    let mut open_interpreter = Interpreter::new(
        ready.state.flags.clone(),
        crate::rng::EngineRandom::from_seed(1),
    );
    let sounds = open.audio_requests.len();
    open.run_application_mode_with_repeat(&mut open_interpreter, held, down, down, 1.)?;
    assert_eq!(open.game_mode.menu.status_party.unwrap().selected, 1);
    assert_eq!(cursor_sounds(&open, sounds), 1);

    assert_eq!(
        world.run_application_mode(&mut interpreter, pad(crate::pad::TRIANGLE), 1.)?,
        vec![ModeEffect::BeginExitFade]
    );
    world.game_mode.equipment_return_pending = true;
    for _ in 0..64 {
        if world.fade.get(0).is_none_or(|fade| fade.working() != 1) {
            break;
        }
        world.fade.run(1.0, false)?;
    }
    assert_eq!(world.fade.get(0).map(|fade| fade.working()), Some(3));
    let sounds = world.audio_requests.len();
    for _ in 0..3 {
        world.run_application_mode_with_repeat(&mut interpreter, held, down, down, 1.)?;
        assert_eq!(world.game_mode.menu.exit_stage, 1);
        assert!(world.game_mode.menu.active);
        assert_eq!(world.game_mode.menu.saved_pause_byte, None);
        assert_eq!(world.application.stick_as_dpad, 0);
    }
    assert_eq!(world.game_mode.menu.status_party.unwrap().selected, 0);
    assert_eq!(cursor_sounds(&world, sounds), 0);

    world.game_mode.equipment_return_pending = false;
    world.run_application_mode_with_repeat(&mut interpreter, held, down, down, 1.)?;
    assert_eq!(world.game_mode.menu.exit_stage, 2);
    assert!(!world.game_mode.menu.active);
    assert_eq!(cursor_sounds(&world, sounds), 0);
    Ok(())
}

// The Link cursor moves from the pad's repeat word: a held Down moves on the
// press, again on the 13th frame after it (delay 12) and then every fourth
// frame (interval 3).
#[test]
fn link_list_cursor_repeats_a_held_direction() -> io::Result<()> {
    use crate::message::window_link::LinkStage;
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "link-repeat".into(),
        std::sync::Arc::from(vec![0u8; crate::game_state::ITEM_PARAMETER_BYTES]),
    )?;
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_current_character(1);
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    assert!(world.game_mode.menu.start(3));
    assert!(world.game_mode.menu.select_tag(3));
    assert!(world.game_mode.menu.confirm());
    let mut interpreter = Interpreter::new(
        ready.state.flags.clone(),
        crate::rng::EngineRandom::from_seed(1),
    );
    let cross = Ps2PadState {
        connected: true,
        pressed: crate::pad::CROSS,
        ..Default::default()
    };
    world.run_application_mode(&mut interpreter, cross, 1.)?;
    let link = |world: &World| world.game_mode.menu.link.clone().unwrap();
    assert_eq!(link(&world).stage, LinkStage::List);
    assert_eq!(link(&world).list_cursor, 0);
    let mut hold = |world: &mut World, edge: u16| -> io::Result<()> {
        let pad = Ps2PadState {
            connected: true,
            held: crate::pad::DOWN,
            pressed: edge,
            ..Default::default()
        };
        let repeat = world.pad.window_repeat_edges(crate::pad::DOWN, edge);
        world.run_application_mode_with_repeat(&mut interpreter, pad, repeat, edge, 1.)?;
        Ok(())
    };
    hold(&mut world, crate::pad::DOWN)?;
    assert_eq!(link(&world).list_cursor, 1);
    for _ in 0..12 {
        hold(&mut world, 0)?;
        assert_eq!(link(&world).list_cursor, 1);
    }
    hold(&mut world, 0)?;
    assert_eq!(link(&world).list_cursor, 2);
    for _ in 0..3 {
        hold(&mut world, 0)?;
        assert_eq!(link(&world).list_cursor, 2);
    }
    hold(&mut world, 0)?;
    assert_eq!(link(&world).list_cursor, 3);
    Ok(())
}

// On the castle map a D-pad Up or Down in the frame's words steps the floor
// and the base map's buttons (Circle, R1, L1) are not read, so Up and Circle
// pressed together do not leave the map.
#[test]
fn castle_map_direction_precedes_the_leave_button() -> io::Result<()> {
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    let mut map = crate::world::game_mode::MapCamp::new(0);
    map.region = Some(2);
    map.floor = 1;
    map.place_cursor([0.0; 2]);
    world.game_mode.menu.kind = 4;
    world.game_mode.menu.map = Some(map);
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );
    let pad = |buttons| Ps2PadState {
        connected: true,
        held: buttons,
        pressed: buttons,
        ..Default::default()
    };
    let up = crate::pad::UP;
    let both = pad(up | crate::pad::CIRCLE);
    world.run_application_mode_with_repeat(&mut interpreter, both, up, up, 1.)?;
    let map = world.game_mode.menu.map.as_ref().unwrap();
    assert_eq!(map.floor, 2);
    assert!(map.working);
    let circle = pad(crate::pad::CIRCLE);
    world.run_application_mode_with_repeat(&mut interpreter, circle, 0, 0, 1.)?;
    assert!(!world.game_mode.menu.map.as_ref().unwrap().working);
    Ok(())
}

// While the castle map's floor-number window is moving, input is ignored, so
// neither a floor step nor Circle is taken during the exit and entry slides.
#[test]
fn castle_map_ignores_input_while_the_floor_number_slides() -> io::Result<()> {
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    let mut map = crate::world::game_mode::MapCamp::new(0);
    map.region = Some(2);
    map.floor = 1;
    map.floor_number = Some(crate::world::game_mode::FloorNumber::new(1));
    map.place_cursor([0.0; 2]);
    world.game_mode.menu.kind = 4;
    world.game_mode.menu.map = Some(map);
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );
    let pad = |buttons| Ps2PadState {
        connected: true,
        held: buttons,
        pressed: buttons,
        ..Default::default()
    };
    let up = crate::pad::UP;
    world.run_application_mode_with_repeat(&mut interpreter, pad(up), up, up, 1.)?;
    let map = world.game_mode.menu.map.as_ref().unwrap();
    assert_eq!(map.floor, 2);
    assert_eq!(map.floor_number.unwrap().slide().map(|s| s.0), Some(0x2A4));
    // The next Run's Up and Circle land in the exit slide: both are dropped.
    let both = pad(up | crate::pad::CIRCLE);
    world.run_application_mode_with_repeat(&mut interpreter, both, up, up, 1.)?;
    let map = world.game_mode.menu.map.as_ref().unwrap();
    assert_eq!(map.floor, 2);
    assert!(map.working);
    // Two 7-frame slides later the number rests on floor 2 and Circle leaves.
    for _ in 0..12 {
        world.run_application_mode_with_repeat(&mut interpreter, pad(0), 0, 0, 1.)?;
    }
    let number = world
        .game_mode
        .menu
        .map
        .as_ref()
        .unwrap()
        .floor_number
        .unwrap();
    assert_eq!((number.shown, number.wanted), (2, 2));
    let circle = pad(crate::pad::CIRCLE);
    world.run_application_mode_with_repeat(&mut interpreter, circle, 0, 0, 1.)?;
    assert!(!world.game_mode.menu.map.as_ref().unwrap().working);
    Ok(())
}

// The camp's top loop tests Cross before Circle. On a denied tag (tag menu
// state 2, flags 439/440) Cross plays the warning and Circle in the same
// frame is never read, so Camp does not start its exit.
#[test]
fn camp_top_cross_is_read_before_circle() -> io::Result<()> {
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "camp-top-order".into(),
        std::sync::Arc::from(vec![0u8; crate::game_state::ITEM_PARAMETER_BYTES]),
    )?;
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_current_character(1);
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    assert!(world.game_mode.menu.start(3));
    let mut flags = ready.state.flags.clone();
    flags.set(439, false);
    flags.set(440, true);
    let mut interpreter = Interpreter::new(flags, crate::rng::EngineRandom::from_seed(1));
    let pad = |pressed| Ps2PadState {
        connected: true,
        pressed,
        ..Default::default()
    };
    for _ in 0..9 {
        world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    }
    assert_eq!(world.game_mode.menu.selection, 1);
    assert_eq!(world.game_mode.menu.selected_tag_state(), Some(2));
    let sounds = world.audio_requests.len();
    let both = crate::pad::CROSS | crate::pad::CIRCLE;
    world.run_application_mode(&mut interpreter, pad(both), 1.)?;
    assert_ne!(world.game_mode.menu.request, Some(CampRequest::Exit));
    assert_eq!(world.game_mode.menu.page, CampPage::Top);
    let ids: Vec<u32> = world.audio_requests[sounds..]
        .iter()
        .filter_map(|request| match &request.kind {
            super::super::audio::AudioRequestKind::SePlay { bank: 0, id, .. } => Some(*id),
            _ => None,
        })
        .collect();
    assert_eq!(ids, vec![3]);
    Ok(())
}

// The free map cursor runs with or without point records: a map whose cursor
// was never placed takes a stick push without refusing the frame, and Circle
// still leaves.
#[test]
fn map_without_point_records_carries_on() -> io::Result<()> {
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    let map = crate::world::game_mode::MapCamp::new(0);
    world.game_mode.menu.kind = 4;
    world.game_mode.menu.map = Some(map);
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );
    let stick = Ps2PadState {
        connected: true,
        sticks: [255, 128, 128, 128],
        ..Default::default()
    };
    world.run_application_mode_with_repeat(&mut interpreter, stick, 0, 0, 1.)?;
    assert!(world.game_mode.menu.map.as_ref().unwrap().working);
    let circle = Ps2PadState {
        connected: true,
        held: crate::pad::CIRCLE,
        pressed: crate::pad::CIRCLE,
        ..Default::default()
    };
    world.run_application_mode_with_repeat(&mut interpreter, circle, 0, 0, 1.)?;
    assert!(!world.game_mode.menu.map.as_ref().unwrap().working);
    Ok(())
}

/// Mod feature `camp-save`: the Load row opens a Save/Load choice read like
/// the Use/Discard window (Up/Down without wrapping, Circle closes); Save
/// opens window 19 in Save mode and returns to the rows as a cancelled Load
/// does. Off, the row is the plain Load.
#[test]
fn camp_save_choice_opens_the_save_screen_and_returns_to_the_rows() -> io::Result<()> {
    use super::super::game_mode::CampCursorPoint;
    use crate::message::save_load_window::{self as model, Mode, SlotKind};
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "camp-save".into(),
        std::sync::Arc::from(vec![0u8; crate::game_state::ITEM_PARAMETER_BYTES]),
    )?;
    let ready = seed.ready_mut().unwrap().clone();
    let pad = |pressed| Ps2PadState {
        connected: true,
        pressed,
        ..Default::default()
    };
    let open = |camp_save: bool| -> io::Result<(World, Interpreter)> {
        let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
        world.install_session_seed(ready.clone());
        world.set_camp_save(camp_save);
        world
            .messages
            .windows
            .set_overlay_running(Overlay::Field, true);
        assert!(world.game_mode.menu.start(3));
        assert!(world.game_mode.menu.select_tag(6));
        let mut interpreter = Interpreter::new(
            ready.state.flags.clone(),
            crate::rng::EngineRandom::from_seed(1),
        );
        for _ in 0..9 {
            world.run_application_mode(&mut interpreter, pad(0), 1.)?;
        }
        Ok((world, interpreter))
    };
    let sounds = |world: &World, from: usize| -> Vec<u32> {
        world.audio_requests[from..]
            .iter()
            .filter_map(|request| match &request.kind {
                super::super::audio::AudioRequestKind::SePlay { bank: 0, id, .. } => Some(*id),
                _ => None,
            })
            .collect()
    };

    // Off: Cross on Load requests Load.
    let (mut world, mut interpreter) = open(false)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::CROSS), 1.)?;
    assert_eq!(world.game_mode.menu.request, Some(CampRequest::Load));
    assert!(world.game_mode.menu.save_load_choice.is_none());
    world.fade.stop(0);
    world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    assert!(world.game_mode.menu.load_started);
    assert_eq!(
        world
            .messages
            .windows
            .save_load_snapshot()
            .unwrap()
            .model
            .mode(),
        Mode::Load
    );

    // On: Cross on Load opens the choice on Save.
    let (mut world, mut interpreter) = open(true)?;
    let mark = world.audio_requests.len();
    world.run_application_mode(&mut interpreter, pad(crate::pad::CROSS), 1.)?;
    assert_eq!(world.game_mode.menu.request, None);
    assert_eq!(world.game_mode.menu.save_load_choice.unwrap().selected, 1);
    assert_eq!(
        world.game_mode.menu.cursor_point(),
        Some(CampCursorPoint::TopSaveLoad(1))
    );
    assert_eq!(sounds(&world, mark), vec![1]);
    // Down to Load, Down again stays (no wrap), Up back to Save.
    let mark = world.audio_requests.len();
    for (press, selected) in [
        (crate::pad::DOWN, 2),
        (crate::pad::DOWN, 2),
        (crate::pad::UP, 1),
    ] {
        world.run_application_mode(&mut interpreter, pad(press), 1.)?;
        assert_eq!(
            world.game_mode.menu.save_load_choice.unwrap().selected,
            selected
        );
    }
    assert_eq!(sounds(&world, mark), vec![0, 0]);
    assert_eq!(world.game_mode.menu.selection, 6, "the rows stay put");
    // Circle closes the choice and leaves the camp open.
    let mark = world.audio_requests.len();
    world.run_application_mode(&mut interpreter, pad(crate::pad::CIRCLE), 1.)?;
    assert!(world.game_mode.menu.save_load_choice.is_none());
    assert_eq!(world.game_mode.menu.request, None);
    assert_eq!(sounds(&world, mark), vec![2]);
    assert_eq!(
        world.game_mode.menu.cursor_point(),
        Some(CampCursorPoint::TopTag(6))
    );

    // Cross on Load in the choice requests Load.
    let mut load = world.clone();
    let mut load_interpreter = interpreter.clone();
    load.run_application_mode(&mut load_interpreter, pad(crate::pad::CROSS), 1.)?;
    load.run_application_mode(&mut load_interpreter, pad(crate::pad::DOWN), 1.)?;
    load.run_application_mode(&mut load_interpreter, pad(crate::pad::CROSS), 1.)?;
    assert_eq!(load.game_mode.menu.request, Some(CampRequest::Load));
    assert!(load.game_mode.menu.save_load_choice.is_none());

    // Cross on Save requests Save behind the Load row's fade.
    world.run_application_mode(&mut interpreter, pad(crate::pad::CROSS), 1.)?;
    world.run_application_mode(&mut interpreter, pad(crate::pad::CROSS), 1.)?;
    assert_eq!(world.game_mode.menu.request, Some(CampRequest::Save));
    assert!(world.game_mode.menu.save_load_choice.is_none());
    assert!(world.camp_save_in_progress());
    assert!(
        !world.game_mode.menu.exit_shortcut(),
        "Triangle is locked out"
    );
    world.fade.stop(0);
    world.run_application_mode(&mut interpreter, pad(crate::pad::TRIANGLE), 1.)?;
    assert_eq!(world.game_mode.menu.request, Some(CampRequest::Save));
    assert!(world.game_mode.menu.load_started);
    assert_eq!(
        world
            .messages
            .windows
            .save_load_snapshot()
            .unwrap()
            .model
            .mode(),
        Mode::Save,
        "Window19 opened with load byte 0"
    );

    // Leave the save screen without saving: result 1.
    let windows = &mut world.messages.windows;
    let catalog = windows.save_load_request().unwrap();
    windows.complete_save_load_catalog(catalog.sequence, Ok([SlotKind::Empty; 99]))?;
    for (tick, pressed) in [
        (100, model::PAD_CANCEL),
        (101, model::PAD_UP),
        (102, model::PAD_CONFIRM),
        (103, 0),
    ] {
        let sequence = windows.save_load_snapshot().unwrap().animation_sequence;
        windows.set_save_load_animation_settled(sequence, true)?;
        windows.set_save_load_pad(pressed, 0);
        windows.run(tick, 1.0, None, None);
    }
    let close = windows.save_load_request().unwrap();
    windows.complete_save_load_close(close.sequence)?;
    assert_eq!(windows.save_load_snapshot().unwrap().result, 1);
    world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    assert_eq!(world.game_mode.menu.request, None);
    assert!(!world.game_mode.menu.load_started);
    assert!(!world.camp_save_in_progress());
    assert_eq!(world.game_mode.menu.page, CampPage::Top);
    assert_eq!(
        world.game_mode.menu.cursor_point(),
        Some(CampCursorPoint::TopTag(6))
    );
    Ok(())
}

/// Mod feature `kh2-combo`: with a Keyblade, Jack's Status page shows
/// Abilities on the Volty entry; it opens the screen, whose Cross turns High
/// Jump on in the game's abilities, and Circle goes back to the entry.
#[test]
fn kh2_status_abilities_entry_edits_the_abilities_and_returns_to_it() -> io::Result<()> {
    use super::super::game_mode::{CampCursorPoint, PersonalSection};
    use crate::combat::kh2_abilities::Ability;
    // Item 33 is a Keyblade (class 9), item 81 a one-handed sword.
    let mut items = vec![0u8; crate::game_state::ITEM_PARAMETER_BYTES];
    for (item, class) in [(33usize, 9u16), (34, 9), (81, 1)] {
        let record = &mut items[item * 28..item * 28 + 28];
        record[0x14] = 0x10;
        record[0x16] = 0x08;
        record[0x18..0x1a].copy_from_slice(&(class << 7).to_le_bytes());
    }
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "kh2-abilities".into(),
        std::sync::Arc::from(items),
    )?;
    let mut ready = seed.ready_mut().unwrap().clone();
    let jack = &mut ready.state.people.get_mut(1).unwrap().inventory;
    jack.first[0] = crate::inventory::ItemInfo([81, 0, 1, 1]);
    let pad = |pressed| Ps2PadState {
        connected: true,
        pressed,
        ..Default::default()
    };
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    world.set_kh2_combo(Some(crate::combat::kh2_combo::Data {
        motions: Vec::new(),
        limit: 3,
        defense: None,
        air: None,
        levels: None,
        support: None,
        cues: Default::default(),
        trail: None,
        casters: None,
        shapes: Default::default(),
        knock: None,
        keyblade: Some(crate::combat::kh2_combo::Keyblades {
            class: 9,
            set: 9,
            outfit_set: 10,
            first_item: 33,
            last_item: 80,
            base_class: 1,
        }),
        keyblade_sets: [(
            34,
            crate::combat::kh2_combo::KeybladeSet {
                ability: 162,
                ..Default::default()
            },
        )]
        .into_iter()
        .collect(),
        magic: None,
        limit_attack: None,
        ether: None,
        scan: None,
    }));
    // A sword keeps Jack vanilla; the Keyblade switches the mod on and reads
    // as the sword's class.
    assert!(!world.kh2_keyblade_equipped());
    assert_eq!(world.field_kick_button(), crate::pad::CROSS);
    let seed = world.session_seed.as_mut().unwrap();
    seed.state.people.get_mut(1).unwrap().inventory.first[0] =
        crate::inventory::ItemInfo([33, 0, 1, 1]);
    assert!(world.kh2_keyblade_equipped());
    assert_eq!(world.field_kick_button(), crate::pad::SQUARE);
    assert!(world.field_kick_pressed(pad(crate::pad::SQUARE)));
    assert!(!world.field_kick_pressed(pad(crate::pad::L3)));
    assert!(!world.field_kick_pressed(pad(crate::pad::CROSS)));
    assert!(!world.field_kick_pressed(Ps2PadState {
        sticks: [255, 128, 128, 128],
        ..pad(crate::pad::SQUARE)
    }));
    world.application.kh2_field = Some(crate::combat::kh2_combo::State {
        flight: Some(Default::default()),
        ..Default::default()
    });
    assert!(!world.field_kick_pressed(pad(crate::pad::SQUARE)));
    world.application.kh2_field = None;
    assert_eq!(world.kh2_class_alias(9), 1);
    assert_eq!(world.kh2_class_alias(2), 2);
    assert_eq!(world.kh2_keyblade_item(), Some(33));
    // A second Keyblade switches the same way and adds its own ability on
    // top of the chosen ones.
    let seed = world.session_seed.as_mut().unwrap();
    seed.state.people.get_mut(1).unwrap().inventory.first[0] =
        crate::inventory::ItemInfo([34, 0, 1, 1]);
    assert!(world.kh2_keyblade_equipped());
    assert_eq!(world.kh2_keyblade_item(), Some(34));
    assert_eq!(world.kh2_abilities().ground_limit(), 4);
    assert_eq!(world.kh2_chosen_abilities().ground_limit(), 3);
    // The debug row gives each Keyblade row and refuses rows without one.
    #[cfg(feature = "step2-debug")]
    {
        assert_eq!(world.debug_keyblade_row(1), Some(33));
        assert_eq!(world.debug_keyblade_row(2), Some(34));
        assert_eq!(world.debug_keyblade_row(3), None);
        assert_eq!(world.debug_keyblade_row(0), None);
        assert_eq!(world.debug_keyblade_row(49), None);
    }
    world
        .messages
        .windows
        .set_overlay_running(Overlay::Field, true);
    let seed = world.session_seed.as_mut().unwrap();
    seed.state.config.set_party([1, 0, 0, 0, 0]);
    seed.state.config.set_current_character(1);
    // Every story grant given, so the whole kit is listed.
    for beat in crate::combat::kh2_progress::BEATS {
        seed.state.flags.set(beat.record, true);
    }
    assert!(world.game_mode.menu.start(3));
    assert!(world.game_mode.menu.confirm());
    assert!(world.game_mode.menu.start_status_party(1, 0));
    assert!(world.game_mode.menu.start_status_personal(1));
    world.refresh_camp_presentations(None)?;
    let facts = world.game_mode.menu.personal_facts.clone().unwrap();
    assert!(facts.abilities_entry());
    assert_eq!(
        super::super::camp_personal::personal_focus_points(&facts)?
            .unwrap()
            .last(),
        Some(&13)
    );
    world.game_mode.menu.status_personal.as_mut().unwrap().focus = 13;
    let mut interpreter = Interpreter::new(
        ready.state.flags.clone(),
        crate::rng::EngineRandom::from_seed(1),
    );
    let mut run = |world: &mut World, pressed| -> io::Result<()> {
        world.run_application_mode(&mut interpreter, pad(pressed), 1.)?;
        for _ in 0..9 {
            world.run_application_mode(&mut interpreter, pad(0), 1.)?;
        }
        Ok(())
    };
    let mark = world.audio_requests.len();
    run(&mut world, crate::pad::CROSS)?;
    assert!(world.audio_requests.len() > mark, "OK plays");
    let personal = world.game_mode.menu.status_personal.unwrap();
    assert!(personal.volty.is_none());
    assert!(personal.abilities.is_some());
    assert_eq!(
        world.game_mode.menu.cursor_point(),
        Some(CampCursorPoint::AbilityRow(0))
    );
    // R1: the growth page, High Jump first.
    run(&mut world, crate::pad::R1)?;
    assert_eq!(world.kh2_abilities().value(Ability::HighJump), 0);
    let mark = world.audio_requests.len();
    run(&mut world, crate::pad::CROSS)?;
    assert_eq!(world.kh2_abilities().value(Ability::HighJump), 1);
    assert!(world.audio_requests.len() > mark, "OK plays");
    run(&mut world, crate::pad::CIRCLE)?;
    let personal = world.game_mode.menu.status_personal.unwrap();
    assert!(personal.abilities.is_none());
    assert_eq!(personal.rebuilt_target, Some(PersonalSection::Abilities));
    assert_eq!(world.game_mode.menu.page, CampPage::PersonalStatus);
    assert_eq!(
        world.game_mode.menu.cursor_point(),
        Some(CampCursorPoint::Personal(13))
    );
    assert_eq!(world.kh2_abilities().value(Ability::HighJump), 1);
    // Point 12 is Customize: its slots step through the spells.
    assert!(facts.customize_entry());
    world.game_mode.menu.status_personal.as_mut().unwrap().focus = 12;
    run(&mut world, crate::pad::CROSS)?;
    assert!(
        world
            .game_mode
            .menu
            .status_personal
            .unwrap()
            .customize
            .is_some()
    );
    assert_eq!(
        world.game_mode.menu.cursor_point(),
        Some(CampCursorPoint::ShortcutRow(0))
    );
    run(&mut world, crate::pad::DOWN)?;
    run(&mut world, crate::pad::LEFT)?;
    // The slots start empty; Left from empty is the last spell.
    assert_eq!(world.kh2_shortcuts().slots, [None, Some(5), None, None]);
    run(&mut world, crate::pad::CIRCLE)?;
    assert!(
        world
            .game_mode
            .menu
            .status_personal
            .unwrap()
            .customize
            .is_none()
    );
    assert_eq!(
        world.game_mode.menu.cursor_point(),
        Some(CampCursorPoint::Personal(12))
    );
    Ok(())
}

/// Camp Load: window 19 opens over the emptied camp, under the Load row's
/// held black, and a cancelled Load comes back through the camp's init state
/// with the loading state's 15-frame fade in from that black. No camp frame
/// under or after the save screen shows the camp before that fade in.
#[test]
fn camp_load_cancel_returns_from_black_through_state_init() -> io::Result<()> {
    use super::super::game_mode::{CampCursorPoint, CampRowPhase};
    use crate::message::save_load_window::{self as model, SlotKind};
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "camp-load-return".into(),
        std::sync::Arc::from(vec![0u8; crate::game_state::ITEM_PARAMETER_BYTES]),
    )?;
    let ready = seed.ready_mut().unwrap().clone();
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    world
        .messages
        .windows
        .set_overlay_running(Overlay::Field, true);
    assert!(world.game_mode.menu.start(3));
    assert!(world.game_mode.menu.select_tag(6));
    let mut interpreter = Interpreter::new(
        ready.state.flags.clone(),
        crate::rng::EngineRandom::from_seed(1),
    );
    let pad = |pressed| Ps2PadState {
        connected: true,
        pressed,
        ..Default::default()
    };
    for _ in 0..9 {
        world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    }
    // The fade colour the next picture is drawn with.
    let frame =
        |world: &mut World| -> io::Result<Option<[u32; 4]>> { Ok(world.fade.run(1.0, false)?[0]) };
    let black = Some([0x8000_0000u32; 4]);
    let row = |world: &World| world.game_mode.menu.row_point(6).unwrap().phase;

    world.run_application_mode(&mut interpreter, pad(crate::pad::CROSS), 1.)?;
    assert_eq!(world.game_mode.menu.request, Some(CampRequest::Load));
    // The save-menu window waits for the Load row's fade to hold black.
    loop {
        frame(&mut world)?;
        if world.fade.get(0).is_some_and(|fade| fade.working() != 1) {
            break;
        }
        world.run_application_mode(&mut interpreter, pad(0), 1.)?;
        assert!(!world.game_mode.menu.load_started);
    }
    assert_eq!(world.fade.get(0).map(|fade| fade.working()), Some(3));
    world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    assert!(world.game_mode.menu.load_started);
    assert!(world.messages.windows.save_load_snapshot().is_some());
    // Clear(false): the camp has no windows, cursor or presentation.
    assert!(world.game_mode.menu.child_owns_screen());
    assert_eq!(world.game_mode.menu.cursor_point(), None);
    assert!(world.camp_presentation().is_none());
    assert_eq!(row(&world), CampRowPhase::Unregistered);
    // Under the save screen every camp frame is black, and nothing rebuilds
    // the cleared camp.
    for _ in 0..5 {
        assert_eq!(frame(&mut world)?, black);
        world.run_application_mode(&mut interpreter, pad(0), 1.)?;
        assert_eq!(row(&world), CampRowPhase::Unregistered);
    }

    // Leave the save screen without loading: result 1.
    let windows = &mut world.messages.windows;
    let catalog = windows.save_load_request().unwrap();
    windows.complete_save_load_catalog(catalog.sequence, Ok([SlotKind::Empty; 99]))?;
    for (tick, pressed) in [
        (100, model::PAD_CANCEL),
        (101, model::PAD_UP),
        (102, model::PAD_CONFIRM),
        (103, 0),
    ] {
        let sequence = windows.save_load_snapshot().unwrap().animation_sequence;
        windows.set_save_load_animation_settled(sequence, true)?;
        windows.set_save_load_pad(pressed, 0);
        windows.run(tick, 1.0, None, None);
    }
    let close = windows.save_load_request().unwrap();
    windows.complete_save_load_close(close.sequence)?;
    assert_eq!(windows.save_load_snapshot().unwrap().result, 1);
    assert_eq!(frame(&mut world)?, black);

    // The camp's own return: its init and loading states rebuild Top.
    world.run_application_mode(&mut interpreter, pad(0), 1.)?;
    assert_eq!(world.game_mode.menu.request, None);
    assert!(!world.game_mode.menu.load_started);
    assert!(!world.game_mode.menu.child_owns_screen());
    assert_eq!(world.game_mode.menu.page, CampPage::Top);
    assert_eq!(
        world.game_mode.menu.cursor_point(),
        Some(CampCursorPoint::TopTag(6))
    );
    assert_eq!(row(&world), CampRowPhase::Set);
    assert!(world.camp_presentation().is_some());
    // The loading state's fade in starts at black and clears over 15 frames,
    // then releases (mode 0x10 does not hold).
    assert_eq!(world.fade.get(0).map(|fade| fade.working()), Some(1));
    // The setter has already drawn the first sample.
    let mut alphas = vec![world.fade_colors[0].unwrap()[0] >> 24];
    while let Some(colors) = frame(&mut world)? {
        alphas.push(colors[0] >> 24);
    }
    assert_eq!(alphas.first(), Some(&0x80));
    assert!(alphas.windows(2).all(|pair| pair[1] < pair[0]));
    assert_eq!(alphas.len(), 15);
    assert_eq!(world.fade.get(0).map(|fade| fade.working()), Some(0));
    Ok(())
}

#[test]
fn camp_input_observes_the_same_updates_completed_fade() -> io::Result<()> {
    let mut seed = crate::game_state::SessionSeed::blank(
        GameBuild::Debug,
        "camp-fade".into(),
        std::sync::Arc::from(vec![0u8; crate::game_state::ITEM_PARAMETER_BYTES]),
    )?;
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_current_character(1);
    let mut world = World::new_session(GameBuild::Debug, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    assert!(world.game_mode.menu.start(3));
    let mut scripts = Interpreter::new(
        ready.state.flags.clone(),
        crate::rng::EngineRandom::from_seed(1),
    );
    for _ in 0..9 {
        world.run_camp_task(&mut scripts, Default::default(), 0, 0, 1.)?;
    }
    world
        .fade
        .replace(0, ColorFade::new(0, 0x80000000, 1., 17, 0)?)?;
    let down = crate::pad::DOWN;
    let pad = Ps2PadState {
        connected: true,
        pressed: down,
        ..Default::default()
    };
    let mut early = world.clone();
    early.run_camp_task(&mut scripts.clone(), pad, down, down, 1.)?;
    assert_eq!(early.game_mode.menu.selection, 1);
    world.run_fade(1.)?;
    world.run_camp_task(&mut scripts, pad, down, down, 1.)?;
    assert_eq!(world.game_mode.menu.selection, 2);
    Ok(())
}
