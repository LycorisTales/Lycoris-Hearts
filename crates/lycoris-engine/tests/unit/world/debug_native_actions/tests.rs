use super::*;
use crate::{
    flags::EventFlags,
    game_state::SessionSeed,
    interpreter::Interpreter,
    rng::EngineRandom,
    world::{EventAssets, PlaybackPolicy, ground::AssetGround},
};
use lycoris_core::GameBuild;

fn fixture() -> io::Result<(World, Interpreter)> {
    let seed = SessionSeed::blank(
        GameBuild::Debug,
        "debug-native-actions-test".into(),
        vec![0; crate::game_state::ITEM_PARAMETER_BYTES].into(),
    )?;
    let mut world = World::new(GameBuild::Debug, PlaybackPolicy::default());
    world.install_session_seed(seed.ready().unwrap().clone());
    let interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    Ok((world, interpreter))
}

#[test]
fn clock_edits_replace_clock_zero_drop_frame_and_leave_schedules_unchanged() -> io::Result<()> {
    let (mut world, mut interpreter) = fixture()?;
    world.map.world_clock.counters = [
        3 * DAY_TICKS + 15 * HOUR_TICKS + 21 * MINUTE_TICKS + 32 * SECOND_TICKS + 49,
        888_999,
    ];
    world.map.world_clock.selected = 1;
    world.map.world_clock.running = [true, true];
    let person = world.persons.get_mut(17).unwrap();
    person.current_time = 789;
    person.last_clock = 456;
    world.apply_debug_native_action(
        &mut interpreter,
        DebugMenuCommand::SetClockComponent {
            component: DebugClockComponent::Hour,
            value: 2,
        },
    )?;
    assert_eq!(
        world.map.world_clock.counters,
        [
            3 * DAY_TICKS + 2 * HOUR_TICKS + 21 * MINUTE_TICKS + 32 * SECOND_TICKS,
            888_999
        ]
    );
    assert_eq!(world.debug_clock_parts().frame, 0);
    assert_eq!(world.map.world_clock.selected, 1);
    assert_eq!(world.map.world_clock.running, [true, true]);
    assert_eq!(
        (
            world.persons.get(17).unwrap().current_time,
            world.persons.get(17).unwrap().last_clock
        ),
        (789, 456)
    );
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .config
            .world_clock(),
        world.map.world_clock
    );
    Ok(())
}

#[test]
fn native_clock_getter_splits_high_bit_counters_as_unsigned() -> io::Result<()> {
    let (mut world, _) = fixture()?;
    world.map.world_clock.counters[0] = -1;
    let parts = world.debug_clock_parts();
    assert_eq!(
        (
            parts.day,
            parts.hour,
            parts.minute,
            parts.second,
            parts.frame
        ),
        (828, 12, 6, 28, 15)
    );
    Ok(())
}

#[test]
fn stop_time_changes_only_the_selected_counter_running_bit() -> io::Result<()> {
    let (mut world, mut interpreter) = fixture()?;
    world.map.world_clock.counters = [321, 654];
    world.map.world_clock.running = [true, true];
    world.map.world_clock.enabled = true;
    world.map.world_clock.selected = 1;
    world.apply_debug_native_action(&mut interpreter, DebugMenuCommand::SetTimeRunning(false))?;
    assert_eq!(world.map.world_clock.running, [true, false]);
    assert_eq!(world.map.world_clock.counters, [321, 654]);
    assert!(world.map.world_clock.enabled);
    world.apply_debug_native_action(&mut interpreter, DebugMenuCommand::SetTimeRunning(true))?;
    assert_eq!(world.map.world_clock.running, [true, true]);
    Ok(())
}

#[test]
fn new_day_preserves_config_mode_and_arms_the_ordinary_transition() -> io::Result<()> {
    let (mut world, mut interpreter) = fixture()?;
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .config
        .set_target_time(13, 25, 0xc9);
    world.application.flags_174 = 0xa3;
    world.map.world_clock.counters[0] = DAY_TICKS + 12 * HOUR_TICKS;
    let before = world.map.world_clock;
    world.apply_debug_native_action(&mut interpreter, DebugMenuCommand::StartNewDay)?;
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .config
            .target_time(),
        [0, 1, 0xc9]
    );
    assert_eq!(world.application.flags_174, 0xaf);
    assert_eq!(world.map.world_clock, before);
    let transition = world.map.time_transition.unwrap();
    assert_eq!(
        (
            transition.mode,
            transition.target_hour,
            transition.target_minute,
            transition.step,
            transition.sub_state
        ),
        (3, 0, 1, 2, 0)
    );
    assert_eq!(
        transition.target_counter(before.counters[0]),
        2 * DAY_TICKS + MINUTE_TICKS
    );
    world.map.time_transition.as_mut().unwrap().step = 4;
    world.map.time_transition.as_mut().unwrap().sub_state = 12;
    world.run_time_transition()?;
    assert!(world.map.time_transition.is_none());
    assert_eq!(world.application.flags_174, 0xa3);
    Ok(())
}

#[test]
fn native_toggles_are_transient_and_friend_override_does_not_recruit() -> io::Result<()> {
    let (mut world, mut interpreter) = fixture()?;
    let before = world.session_seed.as_ref().unwrap().state.clone();
    world.debug_runtime.native_flags = 1 << 9;
    for command in [
        DebugMenuCommand::ToggleWalkFreely,
        DebugMenuCommand::ToggleAvoidEnemies,
        DebugMenuCommand::ToggleShowAllFriends,
    ] {
        world.apply_debug_native_action(&mut interpreter, command)?;
    }
    assert_eq!(world.debug_native_snapshot_flags(), (true, true, true));
    assert_eq!(world.debug_friend_dictionary_state(0), 2);
    assert_eq!(world.session_seed.as_ref().unwrap().state, before);
    world.apply_debug_native_action(&mut interpreter, DebugMenuCommand::ToggleShowAllFriends)?;
    assert_eq!(world.debug_friend_dictionary_state(1), 1);
    assert_ne!(world.debug_runtime.native_flags & (1 << 9), 0);
    Ok(())
}

#[derive(Default)]
struct RejectedTerrain {
    sweeps: usize,
}
impl EventAssets for RejectedTerrain {
    fn has_landscape(&mut self, _: u32) -> bool {
        true
    }
    fn ground_height(
        &mut self,
        _: Option<u32>,
        point: [f32; 3],
    ) -> io::Result<Option<crate::movement::GroundHit>> {
        Ok(Some(crate::movement::GroundHit {
            height: if point[0] == 0.0 { 4.0 } else { 9.0 },
            accepted: false,
            payload: 0x1234_00c0,
            group: 0x12,
            land_event: 0x1234,
            camera_payload: 0x67,
        }))
    }
    fn ground_cross_line(
        &mut self,
        _: Option<u32>,
        _: u8,
        _: [f32; 3],
        _: [f32; 3],
    ) -> io::Result<Option<crate::movement::CrossSegment>> {
        self.sweeps += 1;
        Ok(None)
    }
}

#[test]
fn walk_freely_uses_destination_height_and_skips_barrier_sweeps() -> io::Result<()> {
    let mut terrain = RejectedTerrain::default();
    let mut normal = AssetGround::new(&mut terrain, Some(1));
    let blocked = crate::movement::cross_vector(&mut normal, [0.0; 3], [6.0, 8.0, 7.0], 0)?;
    assert!(!blocked.hit);
    assert_eq!(blocked.out, [0.0, 4.0, 0.0]);
    assert!(terrain.sweeps != 0);
    let calls = terrain.sweeps;
    let mut free = AssetGround::new(&mut terrain, Some(1));
    free.set_debug_walk_freely(true);
    let accepted = crate::movement::cross_vector(&mut free, [0.0; 3], [6.0, 8.0, 7.0], 0)?;
    assert!(accepted.hit);
    assert_eq!(accepted.out, [6.0, 9.0, 7.0]);
    assert_eq!(accepted.normal_payload, 0x1234_0040);
    assert_eq!(accepted.land_event, 0x1234);
    assert_eq!(accepted.camera_payload, 0x67);
    assert_eq!(terrain.sweeps, calls);
    Ok(())
}

#[test]
fn avoid_enemies_skips_character_collision_and_contact_marking() -> io::Result<()> {
    use crate::{actors::CreateOutcome, character_display::CharacterWalk, world::NoAssets};
    let (mut world, mut interpreter) = fixture()?;
    world.policy.current_character = 1;
    let CreateOutcome::Created(hero) = world.actors.create(1, 0, None, 0)? else {
        return Err(io::Error::other("hero creation refused"));
    };
    let CreateOutcome::Created(other) = world.actors.create(2, 0, None, 0)? else {
        return Err(io::Error::other("other character creation refused"));
    };
    for (id, x) in [(hero, 0.0), (other, 3.0)] {
        let actor = world.actors.get_mut(id).unwrap();
        // FirstSetting admits only a real native Collision class. This test
        // exercises the debug bypass after normal class/handler admission.
        actor.attach_move_collision_classes()?;
        actor.data_attached = true;
        actor.placement.position.x = x;
        actor.floor.attribute = 1;
        actor.floor.landscape_follow = false;
        actor.camera_walk = Some(CharacterWalk {
            height: 10.0,
            radius: 1.0,
            half_x: 0.0,
            half_z: 0.0,
            kind: 1,
            centre_x: 0.0,
            centre_z: 0.0,
        });
    }
    world.actors.get_mut(hero).unwrap().animation.root_delta = [2.0, 0.0, 0.0];
    world.floor_stage(&mut NoAssets, 1.0)?;
    assert_eq!(
        world.actors.get(hero).unwrap().animation.root_delta,
        [0.0; 3]
    );
    assert!(world.actors.get(other).unwrap().floor.touched);

    world.apply_debug_native_action(&mut interpreter, DebugMenuCommand::ToggleAvoidEnemies)?;
    world.actors.get_mut(hero).unwrap().animation.root_delta = [2.0, 0.0, 0.0];
    world.actors.get_mut(other).unwrap().floor.touched = false;
    world.floor_stage(&mut NoAssets, 1.0)?;
    assert_eq!(
        world.actors.get(hero).unwrap().animation.root_delta,
        [2.0, 0.0, 0.0]
    );
    assert!(!world.actors.get(other).unwrap().floor.touched);
    Ok(())
}

#[test]
fn processing_field_step_uses_live_transition_and_background_owners() -> io::Result<()> {
    use crate::world::{MapTransition, field_transition_runtime::FieldTransition};
    let (mut world, mut interpreter) = fixture()?;
    world.field_active = true;
    world.debug_runtime.native_flags = PROCESSING_STATUS_FLAG;
    world.map.displayed = Some(754);
    assert_eq!(world.debug_processing_field_step(), None);

    world.field_transition = Some(FieldTransition {
        state: 3,
        staged_map: Some(755),
        fade_seen_held: false,
        attach_data_held: true,
    });
    world.map.transition = Some(MapTransition {
        from_slot: 0,
        to_slot: 1,
        map: 755,
        started_tick: 0,
        fade_frames: 0,
        state: 7,
        flags: 0,
        script_file_wait_remaining: 0,
        saved_model_fast: false,
    });
    assert_eq!(world.debug_processing_field_step(), Some((3, 307)));

    world.apply_debug_native_action(&mut interpreter, DebugMenuCommand::StartNewDay)?;
    assert_eq!(world.map.time_transition.unwrap().step, 2);
    assert_eq!(world.debug_processing_field_step(), Some((3, 307)));
    world.field_transition = None;
    assert_eq!(world.debug_processing_field_step(), None);

    let time = world.map.time_transition.as_mut().unwrap();
    time.step = 4;
    time.sub_state = 5;
    assert_eq!(world.debug_processing_field_step(), Some((4, 507)));
    world.map.transition = None;
    assert_eq!(world.debug_processing_field_step(), Some((4, 500)));
    world.map.displayed = None;
    assert_eq!(world.debug_processing_field_step(), None);
    Ok(())
}

#[test]
fn processing_field_step_obeys_native_visibility_and_precedes_pause() -> io::Result<()> {
    use crate::world::{
        field_transition_runtime::FieldTransition, system_parameters::SystemParameterState,
    };
    let (mut world, _) = fixture()?;
    world.field_active = true;
    world.debug_runtime.native_flags = PROCESSING_STATUS_FLAG;
    world.map.displayed = Some(754);
    world.field_transition = Some(FieldTransition {
        state: 4,
        staged_map: None,
        fade_seen_held: false,
        attach_data_held: false,
    });
    assert_eq!(world.debug_processing_field_step(), Some((3, 400)));
    world.system_parameters = SystemParameterState::from_app_flags_177(0x40);
    world.in_game_pause.last_mask = 1;
    assert_eq!(world.debug_processing_field_step(), Some((3, 400)));
    world.system_parameters = SystemParameterState::from_app_flags_177(0xc0);
    assert_eq!(world.debug_processing_field_step(), None);
    world.system_parameters = SystemParameterState::default();
    world.debug_runtime.native_flags &= !PROCESSING_STATUS_FLAG;
    assert_eq!(world.debug_processing_field_step(), None);
    world.debug_runtime.native_flags |= PROCESSING_STATUS_FLAG;
    world.field_active = false;
    assert_eq!(world.debug_processing_field_step(), None);
    Ok(())
}

#[test]
fn processing_field_step_keeps_the_pre_dispatch_clock_value_until_the_next_run() -> io::Result<()> {
    let (mut world, interpreter) = fixture()?;
    world.field_active = true;
    world.debug_runtime.native_flags = PROCESSING_STATUS_FLAG;
    world.map.displayed = Some(754);
    world.map.time_transition = Some(TimeTransition {
        mode: 1,
        target_hour: 0,
        target_minute: 1,
        step: 4,
        sub_state: 12,
        started_tick: 0,
        applied_tick: None,
        load_hold: 0,
    });

    // The Background boundary submits CGame's text before Step4 runs.
    world.debug_menu_latch_field_step();
    world.run_time_transition()?;
    assert!(world.map.time_transition.is_none());
    assert_eq!(world.debug_processing_field_step(), None);
    // Publication refreshes other diagnostics but cannot replace the submitted
    // FieldStep with the Step2 state produced later in this same Run.
    world.debug_menu_refresh_processing(&interpreter);
    assert_eq!(
        world
            .debug_menu_frame()
            .unwrap()
            .processing
            .unwrap()
            .field_step,
        Some((4, 1200))
    );

    world.debug_menu_latch_field_step();
    assert_eq!(
        world
            .debug_menu_frame()
            .unwrap()
            .processing
            .unwrap()
            .field_step,
        None
    );
    Ok(())
}

#[test]
fn processing_field_step_keeps_the_pre_dispatch_field_substep() -> io::Result<()> {
    use crate::{
        actors::CreateOutcome,
        world::{NoAssets, field_transition_runtime::FieldTransition},
    };
    let (mut world, interpreter) = fixture()?;
    world.field_active = true;
    world.debug_runtime.native_flags = PROCESSING_STATUS_FLAG;
    world.map.displayed = Some(754);
    world.field_transition = Some(FieldTransition {
        state: 4,
        staged_map: None,
        fade_seen_held: false,
        attach_data_held: false,
    });
    let CreateOutcome::Created(player) = world.actors.create(1, 0, None, 0)? else {
        return Err(io::Error::other("field transition player creation refused"));
    };
    world.debug_menu_latch_field_step();
    world.run_field_transition(&mut NoAssets, player, 1, |_, _, _| Ok(false))?;
    assert_eq!(world.field_transition.unwrap().state, 5);
    assert_eq!(world.debug_processing_field_step(), Some((3, 500)));
    world.debug_menu_refresh_processing(&interpreter);
    assert_eq!(
        world
            .debug_menu_frame()
            .unwrap()
            .processing
            .unwrap()
            .field_step,
        Some((3, 400))
    );
    world.debug_menu_latch_field_step();
    world.run_field_transition(&mut NoAssets, player, 1, |_, _, _| Ok(false))?;
    assert!(world.field_transition.is_none());
    world.debug_menu_refresh_processing(&interpreter);
    assert_eq!(
        world
            .debug_menu_frame()
            .unwrap()
            .processing
            .unwrap()
            .field_step,
        Some((3, 500))
    );
    world.debug_menu_latch_field_step();
    assert_eq!(
        world
            .debug_menu_frame()
            .unwrap()
            .processing
            .unwrap()
            .field_step,
        None
    );
    Ok(())
}
