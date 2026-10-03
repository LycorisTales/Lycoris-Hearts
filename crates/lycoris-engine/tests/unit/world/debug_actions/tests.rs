use super::*;
use crate::{
    actors::{ActorId, CreateOutcome},
    background::{BackgroundSlot, BackgroundSlots},
    checkpoint::WorldState,
    flags::EventFlags,
    game_state::SessionSeed,
    rng::EngineRandom,
    trigger_entry::StandPose,
    world::{MapResource, PlaybackPolicy},
};
use lycoris_core::GameBuild;

#[derive(Default)]
struct Assets {
    maps: Vec<u16>,
    checked: Vec<u16>,
    stands: std::collections::BTreeMap<u32, StandPose>,
}
impl EventAssets for Assets {
    // Debug stand/map fixtures supply no raw RBAD or SAF controllers.
    crate::world::background_global::empty_controller_fixture!();
    fn debug_map_exists(&mut self, map: u16) -> io::Result<bool> {
        self.checked.push(map);
        Ok(self.maps.contains(&map))
    }
    fn map_stand_position(&mut self, _: u32, index: u32) -> io::Result<Option<StandPose>> {
        Ok(self.stands.get(&index).copied())
    }
    fn script_file_ready(&mut self, _: i32) -> io::Result<Option<bool>> {
        Ok(Some(true))
    }
}

fn fixture() -> io::Result<(World, Interpreter, ActorId)> {
    let seed = SessionSeed::blank(
        GameBuild::Debug,
        "debug-runtime-test".into(),
        vec![0; crate::game_state::ITEM_PARAMETER_BYTES].into(),
    )?;
    let mut world = World::new(GameBuild::Debug, PlaybackPolicy::default());
    world.install_session_seed(seed.ready().unwrap().clone());
    world.policy.current_character = 1;
    world.map.displayed = Some(754);
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
        map: if index == 0 { 754 } else { 0 },
        status: if index == 0 { 0x40 } else { 0 },
        flags: 0,
        resource: (index == 0).then_some(MapResource {
            map: 754,
            disk: None,
            serial: 1,
        }),
    }));
    crate::world::background_global::attach_owner(
        &mut world.map.background_globals,
        world.map.slots.slots()[0].resource.unwrap(),
        &crate::world::background_global::PreparedRbad::Absent,
    )?;
    let CreateOutcome::Created(hero) = world.actors.create(1, 0, None, 0)? else {
        panic!("hero");
    };
    let actor = world.actors.get_mut(hero).unwrap();
    actor.placement.position = Vector3::new(123.75, -45.5, 789.9);
    actor.placement.posture = Posture {
        pitch: 0.4,
        yaw: 0.8,
        roll: -0.3,
    };
    actor.rotate.set_chara_posture(actor.placement.posture);
    let interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    Ok((world, interpreter, hero))
}

#[test]
fn map_action_stages_then_enters_owned_field_transition_and_saves_debug_return() -> io::Result<()> {
    let (mut world, mut interpreter, _) = fixture()?;
    let mut assets = Assets {
        maps: vec![994],
        ..Default::default()
    };
    world.apply_debug_menu_command(
        &mut assets,
        &mut interpreter,
        DebugMenuCommand::ChangeMap(994),
    )?;
    assert_eq!(assets.checked, [994]);
    assert_eq!(world.map.displayed, Some(754), "callback only stages slot1");
    assert_eq!(world.map.slots.slots()[1].map, 994);
    assert_eq!(world.map.slots.slots()[1].status, 2);
    assert!(world.field_transition.is_none());
    assert_eq!(
        world.debug_runtime.native_flags & MAP_CHANGE_FLAG,
        MAP_CHANGE_FLAG
    );
    world.poll_debug_map_change();
    assert_eq!(world.debug_runtime.native_flags & MAP_CHANGE_FLAG, 0);
    assert_eq!(world.debug_runtime.map_change_pending, None);
    assert_eq!(world.entry_context.word, 0x400);
    assert_eq!(world.application.flags_174 & 1, 1);
    let transition = world.field_transition.unwrap();
    assert_eq!((transition.state, transition.staged_map), (1, Some(994)));
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .config
            .return_location(),
        ReturnLocation {
            map: 754,
            position: [123, -45, 789],
        }
    );
    Ok(())
}

#[test]
fn map_action_rejects_missing_loading_or_duplicate_and_admits_reserved_ids() -> io::Result<()> {
    let (mut world, mut interpreter, _) = fixture()?;
    let mut assets = Assets::default();
    world.apply_debug_menu_command(
        &mut assets,
        &mut interpreter,
        DebugMenuCommand::ChangeMap(777),
    )?;
    assert_eq!(assets.checked, [777]);
    assert_eq!(world.map.slots.slots()[1].map, 0);
    world.apply_debug_menu_command(
        &mut assets,
        &mut interpreter,
        DebugMenuCommand::ChangeMap(1000),
    )?;
    assert_eq!(assets.checked, [777]);
    world.apply_debug_menu_command(
        &mut assets,
        &mut interpreter,
        DebugMenuCommand::ChangeMap(999),
    )?;
    assert_eq!(
        assets.checked,
        [777],
        "native skips directory validation for995..999"
    );
    assert_eq!(world.map.slots.slots()[1].map, 999);
    world.apply_debug_menu_command(
        &mut assets,
        &mut interpreter,
        DebugMenuCommand::ChangeMap(995),
    )?;
    assert_eq!(
        world.map.slots.slots()[1].map,
        999,
        "bit12 refuses duplicate callbacks"
    );
    world.poll_debug_map_change();
    world.apply_debug_menu_command(
        &mut assets,
        &mut interpreter,
        DebugMenuCommand::ChangeMap(995),
    )?;
    assert_eq!(
        world.map.slots.slots()[1].map,
        999,
        "slot1 loading refuses replacement"
    );
    Ok(())
}

#[test]
fn stand_preview_uses_full_authored_posture_and_cancel_restores_yaw_only() -> io::Result<()> {
    let (mut world, mut interpreter, hero) = fixture()?;
    let saved_position = world.actors.get(hero).unwrap().placement.position;
    let mut assets = Assets::default();
    assets.stands.insert(
        0,
        StandPose {
            authored: [5.0, 6.0, 7.0],
            rotation: [0.1, 0.2, 0.3],
            empty: false,
        },
    );
    assets.stands.insert(
        255,
        StandPose {
            authored: [50.0, 60.0, 70.0],
            rotation: [-0.1, -0.2, -0.3],
            empty: false,
        },
    );
    world.apply_debug_menu_command(
        &mut assets,
        &mut interpreter,
        DebugMenuCommand::BeginStandPositions,
    )?;
    world.apply_debug_menu_command(
        &mut assets,
        &mut interpreter,
        DebugMenuCommand::PreviewStandPosition(0),
    )?;
    let actor = world.actors.get(hero).unwrap();
    assert_eq!(actor.placement.position.as_array(), [5.0, 6.0, 7.0]);
    assert_eq!(
        actor.placement.posture.bits(),
        [0.1f32.to_bits(), 0.2f32.to_bits(), 0.3f32.to_bits()]
    );
    assert_eq!(
        world
            .debug_runtime
            .stand_positions
            .as_ref()
            .unwrap()
            .poses
            .len(),
        256
    );
    world.apply_debug_menu_command(
        &mut assets,
        &mut interpreter,
        DebugMenuCommand::PreviewStandPosition(255),
    )?;
    assert!(world.pending_rail_arm);
    assert_eq!(
        world
            .actors
            .get(hero)
            .unwrap()
            .placement
            .position
            .as_array(),
        [50.0, 60.0, 70.0]
    );
    world.apply_debug_menu_command(
        &mut assets,
        &mut interpreter,
        DebugMenuCommand::PreviewStandPosition(254),
    )?;
    assert_eq!(
        world
            .actors
            .get(hero)
            .unwrap()
            .placement
            .position
            .as_array(),
        [50.0, 60.0, 70.0],
        "empty stand retains preview"
    );
    world.apply_debug_menu_command(
        &mut assets,
        &mut interpreter,
        DebugMenuCommand::EndStandPositions { restore: true },
    )?;
    let actor = world.actors.get(hero).unwrap();
    assert_eq!(actor.placement.position, saved_position);
    assert_eq!(actor.placement.posture, Posture::from_yaw(0.8));
    assert!(world.debug_runtime.stand_positions.is_none());
    Ok(())
}

#[test]
fn stand_cross_keeps_preview_without_resetting_motion() -> io::Result<()> {
    let (mut world, mut interpreter, hero) = fixture()?;
    let before = &world.actors.get(hero).unwrap().anim;
    let before = (
        before.running(),
        before.counter().to_bits(),
        before.flags(),
        before.cursors(),
        before.parked(),
    );
    let mut assets = Assets::default();
    assets.stands.insert(
        0,
        StandPose {
            authored: [1.0, 2.0, 3.0],
            rotation: [0.5, 0.6, 0.7],
            empty: false,
        },
    );
    world.apply_debug_menu_command(
        &mut assets,
        &mut interpreter,
        DebugMenuCommand::BeginStandPositions,
    )?;
    world.apply_debug_menu_command(
        &mut assets,
        &mut interpreter,
        DebugMenuCommand::PreviewStandPosition(0),
    )?;
    world.apply_debug_menu_command(
        &mut assets,
        &mut interpreter,
        DebugMenuCommand::EndStandPositions { restore: false },
    )?;
    assert_eq!(
        world
            .actors
            .get(hero)
            .unwrap()
            .placement
            .position
            .as_array(),
        [1.0, 2.0, 3.0]
    );
    let after = &world.actors.get(hero).unwrap().anim;
    assert_eq!(
        (
            after.running(),
            after.counter().to_bits(),
            after.flags(),
            after.cursors(),
            after.parked()
        ),
        before
    );
    Ok(())
}

#[test]
fn script_execute_uses_loading_slot_and_config8000_and_zero_requests_native_unload()
-> io::Result<()> {
    let (mut world, mut interpreter, _) = fixture()?;
    world.policy.accuracy = crate::accuracy::AccuracyPolicy::Strict;
    let mut assets = Assets::default();
    world.apply_debug_menu_command(
        &mut assets,
        &mut interpreter,
        DebugMenuCommand::ExecuteScript {
            file: 800,
            script: 5,
        },
    )?;
    assert_eq!(world.script_files.requested, [Some(800), None]);
    assert_eq!(world.event_file, Some(800));
    let slot = interpreter.slot(0).unwrap();
    assert_eq!(slot.script_number, 5);
    assert_eq!(
        slot.defaults.status & 0x4f,
        0x41,
        "script waits for normal file Run commit"
    );
    assert_eq!((slot.defaults.character, slot.defaults.variant), (0, 0));
    assert!(interpreter.flags.get(8000));
    assert!(world.session_seed.as_ref().unwrap().state.flags.get(8000));
    world.script_files.commit(0, Some(800));
    world.apply_debug_menu_command(
        &mut assets,
        &mut interpreter,
        DebugMenuCommand::LoadScript { file: 0 },
    )?;
    assert_eq!(world.script_files.requested, [Some(-1), None]);
    assert_eq!(world.script_files.loaded[0], Some(800));
    Ok(())
}

#[test]
fn speed_toggle_updates_both_live_and_persistent_event_flag507() -> io::Result<()> {
    let (mut world, mut interpreter, _) = fixture()?;
    let mut assets = Assets::default();
    world.apply_debug_menu_command(
        &mut assets,
        &mut interpreter,
        DebugMenuCommand::ToggleHeroSpeed,
    )?;
    assert!(interpreter.flags.get(507));
    assert!(world.session_seed.as_ref().unwrap().state.flags.get(507));
    assert_eq!(
        crate::field_control::hero_speed_percent(120, false, interpreter.flags.get(507)),
        200
    );
    world.apply_debug_menu_command(
        &mut assets,
        &mut interpreter,
        DebugMenuCommand::ToggleHeroSpeed,
    )?;
    assert!(!interpreter.flags.get(507));
    assert!(!world.session_seed.as_ref().unwrap().state.flags.get(507));
    Ok(())
}

#[test]
fn free_camera_moves_copied_camera_and_restores_live_scene_pose() -> io::Result<()> {
    let (mut world, mut interpreter, _) = fixture()?;
    let mut assets = Assets::default();
    world
        .camera_system
        .system
        .set_camera_position([0.0, 0.0, -9000.0]);
    world.camera_system.system.set_target_position([0.0; 3]);
    world.apply_debug_menu_command(
        &mut assets,
        &mut interpreter,
        DebugMenuCommand::ToggleFreeCamera,
    )?;
    assert_eq!(
        world.active_camera_lens().field_250,
        f32::from_bits(0x40333333)
    );
    world.run_debug_free_camera(Ps2PadState::default(), 1.0);
    world.run_debug_free_camera(
        Ps2PadState {
            connected: true,
            held: pad::R1 | pad::L1,
            ..Default::default()
        },
        1.0,
    );
    world.publish_debug_camera_output(1.0)?;
    assert_eq!(world.camera.position.as_array(), [0.0, 0.0, -8936.0]);
    assert_eq!(world.camera.target.as_array(), [0.0, 0.0, 64.0]);
    assert_eq!(
        world.camera_system.system.camera().world_position(),
        [0.0, 0.0, -9000.0]
    );
    world.apply_debug_menu_command(
        &mut assets,
        &mut interpreter,
        DebugMenuCommand::ToggleFreeCamera,
    )?;
    assert_eq!(world.camera.position.as_array(), [0.0, 0.0, -9000.0]);
    assert_eq!(world.camera.target.as_array(), [0.0; 3]);
    assert_eq!(world.debug_runtime.native_flags & FREE_CAMERA_FLAG, 0);
    Ok(())
}

#[test]
fn free_camera_lens_uses_native_buttons_priority_roll_and_reset() -> io::Result<()> {
    let (mut world, mut interpreter, _) = fixture()?;
    let mut assets = Assets::default();
    world
        .camera_system
        .system
        .set_camera_position([0.0, 0.0, -9000.0]);
    world.camera_system.system.set_target_position([0.0; 3]);
    world.apply_debug_menu_command(
        &mut assets,
        &mut interpreter,
        DebugMenuCommand::ToggleFreeCamera,
    )?;
    world.run_debug_free_camera(Ps2PadState::default(), 1.0);
    world.run_debug_free_camera(
        Ps2PadState {
            connected: true,
            held: pad::L3,
            pressed: pad::L3,
            ..Default::default()
        },
        1.0,
    );
    let held = pad::LEFT | pad::RIGHT | pad::UP | pad::R1 | pad::TRIANGLE | pad::L1;
    world.run_debug_free_camera(Ps2PadState::default(), 1.0);
    world.run_debug_free_camera(
        Ps2PadState {
            connected: true,
            held,
            pressed: held,
            sticks: [255, 128, 128, 128],
            ..Default::default()
        },
        2.0,
    );
    let camera = world.debug_runtime.free_camera.as_ref().unwrap();
    assert!(camera.lens_mode);
    assert!((camera.lens.field_250 - 2.72).abs() < 0.00001);
    assert!((camera.lens.scale_254 - 0.92).abs() < 0.00001);
    assert_eq!(camera.lens.distance_244, -4.0);
    assert!(camera.lens.manager_3e0);
    assert!((camera.lens.roll_214 - 0.017453293 * (90.0 / 128.0)).abs() < 0.000001);
    world.run_debug_free_camera(Ps2PadState::default(), 1.0);
    world.run_debug_free_camera(
        Ps2PadState {
            connected: true,
            held: pad::R3,
            pressed: pad::R3,
            ..Default::default()
        },
        1.0,
    );
    let camera = world.debug_runtime.free_camera.as_ref().unwrap();
    assert_eq!(camera.lens.roll_214, 0.0);
    assert_eq!(camera.lens.scale_254, 1.0);
    Ok(())
}

#[test]
fn runtime_checkpoint_restores_camera_stand_and_pending_map_digest() -> io::Result<()> {
    let (mut world, mut interpreter, _) = fixture()?;
    let mut assets = Assets::default();
    assets.stands.insert(
        0,
        StandPose {
            authored: [1.0, 2.0, 3.0],
            rotation: [0.0; 3],
            empty: false,
        },
    );
    world
        .camera_system
        .system
        .set_camera_position([0.0, 0.0, -9000.0]);
    world.camera_system.system.set_target_position([0.0; 3]);
    for command in [
        DebugMenuCommand::BeginStandPositions,
        DebugMenuCommand::ToggleFreeCamera,
        DebugMenuCommand::ChangeMap(999),
        DebugMenuCommand::ToggleProcessingStatus,
    ] {
        world.apply_debug_menu_command(&mut assets, &mut interpreter, command)?;
    }
    world.run_debug_free_camera(Ps2PadState::default(), 1.0);
    world.run_debug_free_camera(
        Ps2PadState {
            connected: true,
            held: pad::UP,
            ..Default::default()
        },
        1.0,
    );
    let before = world.seeded_digest("debug-actions".into());
    let checkpoint = WorldState::capture(&world);
    assert!(
        checkpoint.debug_runtime.retained_bytes() >= 256 * std::mem::size_of::<Option<StandPose>>()
    );
    world.debug_runtime = Default::default();
    assert_ne!(before, world.seeded_digest("debug-actions".into()));
    checkpoint.restore(&mut world)?;
    assert_eq!(world.debug_runtime, checkpoint.debug_runtime);
    assert_eq!(before, world.seeded_digest("debug-actions".into()));
    Ok(())
}

#[test]
fn stand_initialization_holds_owners_then_preview_advances_background_before_script_camera_edit()
-> io::Result<()> {
    let (mut world, mut interpreter, _) = fixture()?;
    struct CameraScriptAssets;
    impl EventAssets for CameraScriptAssets {
        // This camera script uses the fixture's already-owned empty map.
        crate::world::background_global::empty_controller_fixture!();
        fn event_script(&mut self, _: i32, _: u32) -> io::Result<Option<std::sync::Arc<[u8]>>> {
            Ok(Some(
                [
                    0x01445645u32,
                    0,
                    0,
                    0x00010352,
                    10.0f32.to_bits(),
                    20.0f32.to_bits(),
                    (-100.0f32).to_bits(),
                    0,
                ]
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
                .into(),
            ))
        }
    }
    let mut assets = CameraScriptAssets;
    world.map.animation.setting_map();
    world.map.animation.frame = 40.0;
    world.map.world_clock.counters = [500, 700];
    world.map.world_clock.running = [true, true];
    let clock = world.map.world_clock;
    world
        .camera_system
        .system
        .set_camera_position([0.0, 0.0, -9000.0]);
    world.camera_system.system.set_target_position([0.0; 3]);
    world.apply_debug_menu_command(
        &mut assets,
        &mut interpreter,
        DebugMenuCommand::BeginStandPositions,
    )?;
    world.set_tick(12);
    let first = world.run_debug_stand_preview(&mut assets, &mut interpreter, 2.0)?;
    assert_eq!(first.tick, 12);
    assert_eq!(first.active, interpreter.active_slots());
    assert_eq!(first.commands, 0);
    assert_eq!(
        world.map.animation.frame, 40.0,
        "native state0 only saves pose"
    );
    assert!(world.camera_system.frame.is_none());
    assert_eq!(interpreter.tick(), 0);
    interpreter.set_script_number(
        &mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        },
        1,
        42,
        0,
        0,
        0.0,
    )?;
    world.apply_debug_menu_command(
        &mut assets,
        &mut interpreter,
        DebugMenuCommand::PreviewStandPosition(0),
    )?;
    let report = world.run_debug_stand_preview(&mut assets, &mut interpreter, 2.0)?;
    assert_eq!(report.commands, 1);
    assert_eq!(world.map.animation.frame, 42.0);
    assert_eq!(world.map.animation.evaluated_frame(), Some(40.0));
    assert_eq!(world.camera_system.stats.frames, 1);
    assert_eq!(
        world.camera_system.frame.unwrap().eye,
        [0.0, 0.0, -9000.0],
        "camera processed before script changes pose"
    );
    assert_eq!(
        world.camera_system.system.camera().world_position(),
        [10.0, 20.0, -100.0]
    );
    assert_eq!(
        world.map.world_clock, clock,
        "manual preview does not advance field time"
    );
    assert!(!world.debug_runtime.stand_preview_pending);
    // Exit keeps the manual owner call for this last native callback frame.
    world.apply_debug_menu_command(
        &mut assets,
        &mut interpreter,
        DebugMenuCommand::PreviewStandPosition(0),
    )?;
    world.apply_debug_menu_command(
        &mut assets,
        &mut interpreter,
        DebugMenuCommand::EndStandPositions { restore: false },
    )?;
    world.run_debug_stand_preview(&mut assets, &mut interpreter, 1.0)?;
    assert_eq!(world.map.animation.frame, 43.0);
    assert_eq!(world.camera_system.frame.unwrap().eye, [10.0, 20.0, -100.0]);
    assert_eq!(world.map.world_clock, clock);
    Ok(())
}

#[test]
fn free_camera_waits_for_release_after_menu_and_does_not_consume_menu_navigation() -> io::Result<()>
{
    let (mut world, mut interpreter, _) = fixture()?;
    let mut assets = Assets::default();
    world
        .camera_system
        .system
        .set_camera_position([0.0, 0.0, -9000.0]);
    world.camera_system.system.set_target_position([0.0; 3]);
    world.apply_debug_menu_command(
        &mut assets,
        &mut interpreter,
        DebugMenuCommand::ToggleFreeCamera,
    )?;
    let up = Ps2PadState {
        connected: true,
        held: pad::UP,
        pressed: pad::UP,
        ..Default::default()
    };
    world.run_debug_free_camera(up, 1.0);
    assert_eq!(
        world.debug_runtime.free_camera.as_ref().unwrap().eye,
        [0.0, 0.0, -9000.0]
    );
    world.run_debug_free_camera(Ps2PadState::default(), 1.0);
    world.run_debug_free_camera(up, 1.0);
    assert_eq!(
        world.debug_runtime.free_camera.as_ref().unwrap().eye,
        [0.0, -48.0, -9000.0]
    );
    let select = Ps2PadState {
        connected: true,
        held: pad::SELECT,
        pressed: pad::SELECT,
        ..Default::default()
    };
    world.debug_menu_run_pad(&mut assets, &mut interpreter, select, true)?;
    assert!(world.debug_menu.is_open());
    world.run_debug_free_camera(select, 1.0);
    let before = world.debug_runtime.free_camera.as_ref().unwrap().eye;
    world.run_debug_free_camera(up, 1.0);
    assert_eq!(
        world.debug_runtime.free_camera.as_ref().unwrap().eye,
        before
    );
    world.debug_menu_run_pad(&mut assets, &mut interpreter, select, true)?;
    assert!(!world.debug_menu.is_open());
    world.run_debug_free_camera(up, 1.0);
    assert_eq!(
        world.debug_runtime.free_camera.as_ref().unwrap().eye,
        before,
        "closing does not release previous-ready gate"
    );
    world.run_debug_free_camera(Ps2PadState::default(), 1.0);
    world.run_debug_free_camera(up, 1.0);
    assert_ne!(
        world.debug_runtime.free_camera.as_ref().unwrap().eye,
        before
    );
    Ok(())
}

#[test]
fn native_reset_default_enables_processing_only_within_supported_subset() {
    let mut state = crate::debug_actions::DebugRuntimeState::default();
    assert_eq!(
        state.native_flags,
        crate::debug_actions::PROCESSING_STATUS_FLAG
    );
    assert!(state.is_pristine());
    state.native_flags = 0;
    assert!(
        !state.is_pristine(),
        "turning native default off is retained state"
    );
}

#[test]
fn map_zero_failed_native_host_read_retains_resources_and_clears_request() -> io::Result<()> {
    let (mut world, mut interpreter, _) = fixture()?;
    let mut assets = Assets::default();
    let mut slots = world.map.slots.slots().clone();
    slots[1] = BackgroundSlot {
        map: 777,
        status: 0x40,
        flags: 0x5,
        resource: Some(MapResource {
            map: 777,
            disk: None,
            serial: 6,
        }),
    };
    world.map.slots = BackgroundSlots::from_slots(slots);
    world.apply_debug_menu_command(
        &mut assets,
        &mut interpreter,
        DebugMenuCommand::ChangeMap(0),
    )?;
    assert!(
        assets.checked.is_empty(),
        "native skips the disc map lookup for0"
    );
    assert_eq!(world.map.displayed, Some(754));
    let slot = &world.map.slots.slots()[1];
    assert_eq!((slot.map, slot.status, slot.flags), (1000, 0x40, 0x5));
    assert_eq!(slot.resource.as_ref().unwrap().serial, 6);
    assert_eq!(world.debug_runtime.native_flags & MAP_CHANGE_FLAG, 0);
    assert!(world.debug_runtime.map_change_pending.is_none());
    world.poll_debug_map_change();
    assert!(world.field_transition.is_none());
    Ok(())
}

fn camera_fixture() -> io::Result<(World, Interpreter, Assets)> {
    let (mut world, mut interpreter, _) = fixture()?;
    let mut assets = Assets::default();
    world.application.installed = true;
    world.application.flags_176 = 0x20;
    world
        .camera_system
        .system
        .set_camera_position([0.0, 0.0, -9000.0]);
    world.camera_system.system.set_target_position([0.0; 3]);
    world.apply_debug_menu_command(
        &mut assets,
        &mut interpreter,
        DebugMenuCommand::ToggleFreeCamera,
    )?;
    Ok((world, interpreter, assets))
}

fn camera_run(world: &mut World, held: u16, sync: f32) -> io::Result<DebugFreeCameraFrame> {
    world.run_debug_free_camera(
        Ps2PadState {
            connected: true,
            held,
            pressed: held,
            ..Default::default()
        },
        sync,
    );
    world.run_debug_free_camera_target()?;
    world.publish_debug_camera_output(sync)?;
    Ok(world.debug_free_camera_frame().unwrap())
}

#[test]
fn captured_free_camera_hud_keeps_native_typo_integer_truncation_and_lens_units() {
    let hud = DebugFreeCameraHud::Position {
        eye: [-990.54126, -391.08502, -950.67725],
        target: [-691.3335, -48.35367, 176.87024],
        scene_cut: 0,
        export_number: 1,
    };
    assert_eq!(
        hud.lines(),
        [
            "Camera(-990,-391,-950)",
            "Terget(-691,-48,176)",
            "SceneCut(0,1)"
        ]
    );
    let hud = DebugFreeCameraHud::Lens {
        roll: f32::from_bits(0x4049_0fdb) / 4.0,
        zoom: 1.125,
        focus: 2.875,
        focus_depth: -3.75,
    };
    assert_eq!(
        hud.lines(),
        ["Roll(45)", "Zoom(112)", "Focus(287)", "FocusDepth(-3)"]
    );
    assert_eq!(crate::debug_actions::HUD_POSITION, [420, 8]);
    assert_eq!(crate::debug_actions::HUD_SIZE, [16, 16]);
    assert_eq!(crate::debug_actions::HUD_SHADOW, 0x8010_1010);
}

#[test]
fn native_target_compares_lengths_and_accumulates_small_radial_moves_against_last_reset()
-> io::Result<()> {
    let (mut world, _, _) = camera_fixture()?;
    let camera = world.debug_runtime.free_camera.as_mut().unwrap();
    camera.target = [3.0, 4.0, 0.0];
    camera.previous_target = [0.0, 5.0, 0.0];
    camera.previous_eye = camera.eye;
    camera.target_alpha = 1.0;
    world.run_debug_free_camera_target()?;
    let camera = world.debug_runtime.free_camera.as_ref().unwrap();
    assert_eq!(
        camera.target_alpha, 0.95,
        "large tangential displacement has equal vector length"
    );
    assert_eq!(camera.previous_target, [0.0, 5.0, 0.0]);
    world.debug_runtime.free_camera.as_mut().unwrap().target = [0.0, 5.05, 0.0];
    world.run_debug_free_camera_target()?;
    assert!(
        (world
            .debug_runtime
            .free_camera
            .as_ref()
            .unwrap()
            .target_alpha
            - 0.9)
            .abs()
            < 0.000001
    );
    world.debug_runtime.free_camera.as_mut().unwrap().target = [0.0, 5.11, 0.0];
    world.run_debug_free_camera_target()?;
    let camera = world.debug_runtime.free_camera.as_ref().unwrap();
    assert_eq!(camera.target_alpha, 2.0);
    assert_eq!(camera.previous_target, [0.0, 5.11, 0.0]);
    Ok(())
}

#[test]
fn native_camera_text_precedes_controls_and_next_paint_marker_uses_pre_spin_pose() -> io::Result<()>
{
    let (mut world, _, _) = camera_fixture()?;
    camera_run(&mut world, 0, 1.0)?;
    let before = world.debug_runtime.free_camera.as_ref().unwrap().clone();
    let moved = camera_run(&mut world, pad::R1 | pad::L1, 2.0)?;
    let camera = world.debug_runtime.free_camera.as_ref().unwrap();
    assert_eq!(camera.target, [0.0, 0.0, 128.0]);
    assert_eq!(camera.eye, [0.0, 0.0, -8872.0]);
    assert_eq!(moved.marker_position, camera.target);
    assert_eq!(moved.marker_quaternion, before.marker_quaternion);
    assert_eq!(moved.marker_alpha, camera.target_alpha);
    assert_eq!(
        moved.hud,
        Some(DebugFreeCameraHud::Position {
            eye: before.eye,
            target: before.target,
            scene_cut: 0,
            export_number: 1,
        })
    );
    let current_rotation = camera.marker_quaternion;
    assert_ne!(
        moved.marker_quaternion, current_rotation,
        "level10 kicker precedes the target's spin"
    );
    let next = camera_run(&mut world, 0, 1.0)?;
    assert_eq!(next.marker_position, [0.0, 0.0, 128.0]);
    assert_eq!(next.marker_quaternion, current_rotation);
    assert_eq!(next.hud.unwrap().lines()[0], "Camera(0,0,-8872)");
    assert_eq!(next.hud.unwrap().lines()[1], "Terget(0,0,128)");
    Ok(())
}

#[test]
fn target_fades_per_run_without_sync_scaling_and_pause_restores_text_only() -> io::Result<()> {
    let (mut world, _, _) = camera_fixture()?;
    camera_run(&mut world, 0, 1.0)?;
    let mut alpha = 2.0f32;
    for frame in 1..=41 {
        let drawn = camera_run(&mut world, 0, if frame % 2 == 0 { 0.0 } else { 12.0 })?;
        assert!(
            drawn.hud.is_some(),
            "HUD tests alpha before target Run {frame}"
        );
        alpha -= f32::from_bits(0x3d4c_cccd);
        assert_eq!(drawn.marker_alpha.to_bits(), alpha.to_bits());
        assert_eq!(
            world
                .debug_runtime
                .free_camera
                .as_ref()
                .unwrap()
                .target_alpha
                .to_bits(),
            alpha.to_bits()
        );
    }
    assert!(
        alpha < 0.0,
        "native subtraction crosses zero instead of clamping"
    );
    assert!(camera_run(&mut world, 0, 1.0)?.hud.is_none());
    let rotation = world
        .debug_runtime
        .free_camera
        .as_ref()
        .unwrap()
        .marker_quaternion;
    assert!(world.run_native_pause(true).holds_simulation());
    let paused = camera_run(&mut world, pad::START, 1.0)?;
    assert!(paused.hud.is_some());
    assert!(
        paused.marker_alpha <= 0.0,
        "manual pause has no target opacity override"
    );
    assert_eq!(
        world
            .debug_runtime
            .free_camera
            .as_ref()
            .unwrap()
            .target_alpha
            .to_bits(),
        alpha.to_bits()
    );
    assert_ne!(
        world
            .debug_runtime
            .free_camera
            .as_ref()
            .unwrap()
            .marker_quaternion,
        rotation
    );
    let moved = camera_run(&mut world, pad::R1, 1.0)?;
    assert_eq!(
        moved.marker_alpha, 2.0,
        "next Paint sees the revived marker"
    );
    assert_eq!(
        world
            .debug_runtime
            .free_camera
            .as_ref()
            .unwrap()
            .target_alpha,
        2.0
    );
    let visible = camera_run(&mut world, 0, 1.0)?;
    assert_eq!(visible.marker_alpha, 1.95);
    assert_eq!(visible.marker_position, [0.0, 0.0, 64.0]);
    assert_eq!(
        world
            .debug_runtime
            .free_camera
            .as_ref()
            .unwrap()
            .target_alpha,
        1.95
    );
    assert!(world.in_game_pause.holds_simulation());
    Ok(())
}

#[test]
fn menu_and_bit27_hide_hud_without_stopping_target_and_scene_cut_uses_staged_values()
-> io::Result<()> {
    let (mut world, mut interpreter, mut assets) = camera_fixture()?;
    world.debug_menu.set_debug_script_selection(-2, Some(17));
    let first = camera_run(&mut world, 0, 1.0)?;
    assert_eq!(first.hud.unwrap().lines()[2], "SceneCut(-183,1)");
    world.debug_runtime.native_flags |= 1 << 27;
    let hidden = camera_run(&mut world, pad::R1, 1.0)?;
    assert!(hidden.hud.is_none());
    assert_eq!(
        world.debug_runtime.free_camera.as_ref().unwrap().target,
        [0.0, 0.0, 64.0]
    );
    world.debug_runtime.native_flags &= !(1 << 27);
    world.debug_menu_run_pad(
        &mut assets,
        &mut interpreter,
        Ps2PadState {
            connected: true,
            held: pad::SELECT,
            pressed: pad::SELECT,
            ..Default::default()
        },
        true,
    )?;
    let before = world.debug_runtime.free_camera.as_ref().unwrap().clone();
    let menu = camera_run(&mut world, pad::SELECT, 1.0)?;
    assert!(menu.hud.is_none());
    assert_ne!(
        world
            .debug_runtime
            .free_camera
            .as_ref()
            .unwrap()
            .marker_quaternion,
        before.marker_quaternion
    );
    Ok(())
}

#[test]
fn checkpoint_restores_prepared_marker_fade_cache_hud_and_script_staging() -> io::Result<()> {
    let (mut world, _, _) = camera_fixture()?;
    world.debug_menu.set_debug_script_selection(800, Some(5));
    camera_run(&mut world, 0, 1.0)?;
    camera_run(&mut world, pad::R1, 1.0)?;
    camera_run(&mut world, 0, 1.0)?;
    let checkpoint = WorldState::capture(&world);
    let frame = world.debug_free_camera_frame();
    let digest = world.seeded_digest("camera-followup".into());
    for _ in 0..50 {
        camera_run(&mut world, 0, 1.0)?;
    }
    world.debug_menu.set_debug_script_selection(7, Some(11));
    checkpoint.restore(&mut world)?;
    assert_eq!(world.debug_runtime, checkpoint.debug_runtime);
    assert_eq!(world.debug_free_camera_frame(), frame);
    assert_eq!(world.debug_menu.debug_script_selection(), (800, 5));
    assert_eq!(world.seeded_digest("camera-followup".into()), digest);
    let mut resumed = world.clone();
    for held in [0, pad::R1, pad::L3, 0, pad::UP] {
        assert_eq!(
            camera_run(&mut world, held, 1.0)?,
            camera_run(&mut resumed, held, 1.0)?
        );
    }
    Ok(())
}

#[test]
fn newly_selected_source_camera_adopts_after_hud_and_skips_controls_on_that_run() -> io::Result<()>
{
    let (mut world, _, _) = camera_fixture()?;
    camera_run(&mut world, 0, 1.0)?;
    world.camera_system.scene_map = Some(754);
    world
        .camera_system
        .system
        .set_camera_position([10.0, 20.0, -100.0]);
    world
        .camera_system
        .system
        .set_target_position([40.0, 50.0, 60.0]);
    let hud = camera_run(&mut world, pad::R1 | pad::L3 | pad::R3, 1.0)?;
    assert_eq!(
        hud.hud.unwrap().lines(),
        ["Camera(0,0,-9000)", "Terget(0,0,0)", "SceneCut(0,1)"]
    );
    let camera = world.debug_runtime.free_camera.as_ref().unwrap();
    assert_eq!(camera.eye, [10.0, 20.0, -100.0]);
    assert_eq!(camera.target, [40.0, 50.0, 60.0]);
    assert!(!camera.lens_mode);
    assert_eq!(camera.export_number, 1);
    assert_eq!(hud.marker_position, [40.0, 50.0, 60.0]);
    assert_eq!(
        hud.marker_alpha, 2.0,
        "target12 still detects the adopted camera"
    );
    camera_run(&mut world, 0, 1.0)?;
    camera_run(&mut world, pad::R1 | pad::L3, 1.0)?;
    assert!(world.debug_runtime.free_camera.as_ref().unwrap().lens_mode);
    assert_ne!(
        world.debug_runtime.free_camera.as_ref().unwrap().target,
        [40.0, 50.0, 60.0]
    );
    Ok(())
}
