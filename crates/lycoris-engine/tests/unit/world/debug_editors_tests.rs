use super::*;
use crate::{
    flags::EventFlags,
    game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
    rng::EngineRandom,
};
use lycoris_core::GameBuild;
use std::sync::Arc;

fn session() -> io::Result<(World, Interpreter)> {
    let mut world = World::new_session(GameBuild::Debug, super::super::PlaybackPolicy::default());
    let mut seed = SessionSeed::blank(
        GameBuild::Debug,
        "native-debug-editors".into(),
        Arc::from(vec![0; ITEM_PARAMETER_BYTES]),
    )?;
    let ready = seed.ready_mut().unwrap();
    let jack = ready.state.people.get_mut(1).unwrap().prefix_mut();
    put_i32(jack, 0, 89);
    put_i32(jack, 4, 89);
    put_i32(jack, 12, 9999);
    jack[0x25] = 1;
    jack[0x55] = 1;
    jack[0x58] = 4;
    jack[0x59] = 1;
    let interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    world.install_session_seed(ready.clone());
    Ok((world, interpreter))
}
fn press(world: &mut World, interpreter: &mut Interpreter, buttons: u16) -> bool {
    world.debug_editor_run_pad(interpreter, 0, 0, 0);
    world.debug_editor_run_pad(interpreter, buttons, buttons, 0)
}

#[test]
fn battle_editor_mutates_all_five_domains_and_synchronizes_config() -> io::Result<()> {
    let (mut world, mut interpreter) = session()?;
    interpreter.flags.set(1799, true);
    interpreter.flags.set(1917, true);
    world.debug_editor_open(DebugEditorKind::BattleParameters, 2);
    for _ in 0..3 {
        press(&mut world, &mut interpreter, DOWN);
    }
    press(&mut world, &mut interpreter, LEFT | R2 | R1);
    assert_eq!(bits(&interpreter.flags, 1809, 3), 1); // equipped skill4 stays learned
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(1)
            .unwrap()
            .prefix()[0x59],
        1
    );
    press(&mut world, &mut interpreter, L1);
    for _ in 0..3 {
        press(&mut world, &mut interpreter, DOWN);
    }
    press(&mut world, &mut interpreter, RIGHT | R2 | R1);
    assert_eq!(bits(&interpreter.flags, 4024, 8), 160);
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(1)
            .unwrap()
            .prefix()[0x5a],
        160
    );
    press(&mut world, &mut interpreter, L1);
    press(&mut world, &mut interpreter, RIGHT);
    assert!(interpreter.flags.get(951));
    for _ in 0..30 {
        press(&mut world, &mut interpreter, DOWN);
    }
    press(&mut world, &mut interpreter, RIGHT);
    assert!(interpreter.flags.get(319));
    press(&mut world, &mut interpreter, L1);
    press(&mut world, &mut interpreter, RIGHT);
    assert!(interpreter.flags.get(1700));
    for _ in 0..10 {
        press(&mut world, &mut interpreter, DOWN);
    }
    press(&mut world, &mut interpreter, RIGHT | R2 | R1);
    assert_eq!(bits(&interpreter.flags, 1582, 8), 255);
    press(&mut world, &mut interpreter, DOWN);
    press(&mut world, &mut interpreter, LEFT);
    assert_eq!(bits(&interpreter.flags, 443, 2), 3);
    press(&mut world, &mut interpreter, RIGHT);
    assert_eq!(bits(&interpreter.flags, 443, 2), 0);
    press(&mut world, &mut interpreter, L1);
    press(&mut world, &mut interpreter, RIGHT | R2 | R1);
    assert_eq!(interpreter.values.global[22], 1000);
    for _ in 0..4 {
        press(&mut world, &mut interpreter, DOWN);
    }
    press(&mut world, &mut interpreter, RIGHT);
    assert!(interpreter.flags.get(523));
    let state = &world.session_seed.as_ref().unwrap().state;
    assert_eq!(state.global_values[22], 1000);
    assert_eq!(state.config.global_values()[22], 1000);
    assert_eq!(state.flags, interpreter.flags);
    assert!(interpreter.flags.get(1799) && interpreter.flags.get(1917));
    assert!(press(&mut world, &mut interpreter, CROSS));
    assert!(!world.debug_editor_is_open());
    Ok(())
}

#[test]
fn character_editor_reaches_real_enemy_records_keeps_row_and_reflects_person_experience()
-> io::Result<()> {
    let (mut world, mut interpreter) = session()?;
    let mut enemy = vec![0; 3 * ENEMY_PARAMETER_BYTES];
    enemy[ENEMY_PARAMETER_BYTES + 0x26..ENEMY_PARAMETER_BYTES + 0x28]
        .copy_from_slice(&1001u16.to_le_bytes());
    world.debug_editor_install_source(DebugEditorSource {
        enemy_parameters: enemy,
        personal_names: vec![Vec::new(); 305],
    })?;
    world.debug_editor_open(DebugEditorKind::CharacterParameters, 304);
    for _ in 0..18 {
        press(&mut world, &mut interpreter, DOWN);
    }
    press(&mut world, &mut interpreter, L1);
    assert_eq!(world.debug_menu.selected_character, 1001);
    assert_eq!(world.debug_editors.active.as_ref().unwrap().selected, 18);
    press(&mut world, &mut interpreter, RIGHT | R2);
    assert_eq!(
        (u32_at(world.debug_editors.enemy_parameter(1001, 0).unwrap(), 0x50) >> 6) & 3,
        2
    );
    press(&mut world, &mut interpreter, L2);
    assert_eq!(world.debug_menu.selected_character, 304);
    world.debug_editor_open(DebugEditorKind::CharacterParameters, 1);
    for _ in 0..15 {
        press(&mut world, &mut interpreter, DOWN);
    }
    press(&mut world, &mut interpreter, RIGHT | R1);
    assert_eq!(world.experience.requests, vec![(1, 10)]);
    assert_eq!(
        u32_at(
            world
                .session_seed
                .as_ref()
                .unwrap()
                .state
                .people
                .get(1)
                .unwrap()
                .prefix(),
            0x50
        ),
        0
    );
    struct Assets;
    impl super::super::EventAssets for Assets {
        fn party_experience_threshold(&mut self, _group: u8, level: u8) -> io::Result<Option<i32>> {
            Ok(Some(if level == 1 { 5 } else { 100 }))
        }
        fn experience_growth(
            &mut self,
            _character: u16,
            _level: u8,
        ) -> io::Result<Option<[u8; 5]>> {
            Ok(Some([2, 3, 4, 5, 6]))
        }
    }
    for _ in 0..3 {
        world.run_experience(&mut Assets, 0.0)?;
    }
    let b = world
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(1)
        .unwrap()
        .prefix();
    assert_eq!(u32_at(b, 0x50), 10);
    assert_eq!(b[0x25], 2);
    assert_eq!(i32_at(b, 4), 91);
    assert_eq!(i16_at(b, 0x14), 3);
    press(&mut world, &mut interpreter, LEFT | R2);
    assert_eq!(
        u32_at(
            world
                .session_seed
                .as_ref()
                .unwrap()
                .state
                .people
                .get(1)
                .unwrap()
                .prefix(),
            0x50
        ),
        0
    );
    assert!(press(&mut world, &mut interpreter, CIRCLE));
    Ok(())
}

#[test]
fn friend_roster_scrolls_native_pages_and_changes_two_packed_fields() -> io::Result<()> {
    let (mut world, mut interpreter) = session()?;
    for id in 1..=40 {
        let b = world
            .session_seed
            .as_mut()
            .unwrap()
            .state
            .people
            .get_mut(id)
            .unwrap()
            .prefix_mut();
        b[0x55] = 1;
        b[0x10] = 0xa1;
        b[0x11] = 0xe7;
    }
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(2)
        .unwrap()
        .prefix_mut()[0x55] = 0;
    let mut names = vec![Vec::new(); 305];
    names[1] = vec![0x1234, 0x5678];
    world.debug_editor_install_source(DebugEditorSource {
        enemy_parameters: Vec::new(),
        personal_names: names,
    })?;
    world.debug_editor_open(DebugEditorKind::FriendList, 999);
    assert_eq!(
        world.debug_editors.active.as_ref().unwrap().roster.len(),
        39
    );
    press(&mut world, &mut interpreter, CIRCLE);
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(1)
            .unwrap()
            .prefix()[0x10],
        0xb1
    );
    press(&mut world, &mut interpreter, RIGHT);
    for _ in 0..3 {
        press(&mut world, &mut interpreter, CIRCLE);
    }
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(1)
            .unwrap()
            .prefix()[0x11],
        0xf7
    );
    press(&mut world, &mut interpreter, CROSS);
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(1)
            .unwrap()
            .prefix()[0x11],
        0xef
    );
    let frame = world.debug_editor_frame().unwrap();
    let name = frame
        .texts
        .iter()
        .find(|t| !t.name_words.is_empty())
        .unwrap();
    assert_eq!(name.name_words, [0x1234, 0x5678]);
    assert_eq!(name.native_name_position, Some([-155, -155]));
    press(&mut world, &mut interpreter, DOWN | R1);
    assert_eq!(world.debug_editors.active.as_ref().unwrap().selected, 10);
    press(&mut world, &mut interpreter, DOWN | R1 | R2);
    assert_eq!(world.debug_editors.active.as_ref().unwrap().selected, 20);
    assert_eq!(world.debug_editors.active.as_ref().unwrap().top, 3);
    press(&mut world, &mut interpreter, UP | R2);
    assert_eq!(world.debug_editors.active.as_ref().unwrap().selected, 37); // 100 rows, wrapping39
    let saved = crate::checkpoint::WorldState::capture(&world);
    assert_eq!(saved.debug_editors, world.debug_editors);
    assert!(press(&mut world, &mut interpreter, SELECT));
    assert!(world.debug_editor_source_ready());
    Ok(())
}

#[test]
fn yoko_ownership_retains_closing_run_and_restores_only_native_saved_bits() -> io::Result<()> {
    for kind in [
        DebugEditorKind::BattleParameters,
        DebugEditorKind::FriendList,
    ] {
        let (mut world, mut interpreter) = session()?;
        let original = 0x8000_0000_0003_0f00;
        world.debug_runtime.native_flags = original;
        world.system_parameters =
            super::super::system_parameters::SystemParameterState::from_app_flags_177(0x45);
        world.debug_editor_open(kind, 1);
        assert_eq!(
            world.debug_runtime.native_flags,
            (original & !0x0003_0b00) | 0x0100_0000
        );
        assert_eq!(world.system_parameters.app_flags_177(), 0xc5);
        let close = if kind == DebugEditorKind::FriendList {
            SELECT
        } else {
            CROSS
        };
        assert!(press(&mut world, &mut interpreter, close));
        assert_eq!(world.system_parameters.app_flags_177(), 0xc5);
        let saved = crate::checkpoint::WorldState::capture(&world);
        assert_eq!(saved.debug_editors, world.debug_editors);
        world.debug_editor_finish_close();
        assert_eq!(world.debug_runtime.native_flags, original & !0x0002_0a00);
        assert_eq!(world.system_parameters.app_flags_177(), 0x45);
    }
    Ok(())
}

fn event_press(world: &mut World, interpreter: &mut Interpreter, buttons: u16) -> bool {
    world.debug_editor_run_pad(interpreter, 0, 0, 0);
    world.debug_editor_run_pad(interpreter, buttons, buttons, buttons)
}

#[test]
fn event_flags_edit_live_config_with_pre_edit_drawing_and_native_invalid_tail() -> io::Result<()> {
    let (mut world, mut interpreter) = session()?;
    interpreter.flags.set(0, true);
    world.debug_editor_open(DebugEditorKind::EventFlags, 1);
    let initialized = world.debug_editor_frame().unwrap();
    assert!(initialized.texts.is_empty() && initialized.rects.is_empty());
    world.debug_editor_run_pad(&mut interpreter, 0, 0, 0);
    let frame = world.debug_editor_frame().unwrap();
    assert_eq!(frame.rects.len(), 121);
    assert_eq!(frame.rects[0].width, 15);
    assert_eq!(frame.texts[0].native_dimensions, Some([0x0a00, 0x0e00]));

    event_press(&mut world, &mut interpreter, DOWN | R1);
    event_press(&mut world, &mut interpreter, RIGHT);
    assert_eq!(
        world
            .debug_editors
            .active
            .as_ref()
            .unwrap()
            .event_flag_index(),
        101
    );
    event_press(&mut world, &mut interpreter, CIRCLE);
    assert!(interpreter.flags.get(101));
    assert!(
        !world
            .debug_editors
            .active
            .as_ref()
            .unwrap()
            .event_flags_display
            .as_ref()
            .unwrap()
            .get(101)
    );
    let seed = world.session_seed.as_ref().unwrap();
    assert!(seed.state.flags.get(101) && seed.state.config.flags().get(101));

    // No edge is needed for the native Cross clear. Its drawing still shows
    // the domain from before that Run's mutation.
    world.debug_editor_run_pad(&mut interpreter, CROSS, 0, 0);
    assert!(!interpreter.flags.get(101));
    assert!(
        world
            .debug_editors
            .active
            .as_ref()
            .unwrap()
            .event_flags_display
            .as_ref()
            .unwrap()
            .get(101)
    );
    assert!(
        !world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .config
            .flags()
            .get(101)
    );
    world.debug_editor_run_pad(&mut interpreter, CIRCLE | CROSS, CIRCLE, 0);
    assert!(!interpreter.flags.get(101));

    for _ in 0..10 {
        event_press(&mut world, &mut interpreter, DOWN | R2);
    }
    event_press(&mut world, &mut interpreter, RIGHT | R1);
    assert_eq!(
        world
            .debug_editors
            .active
            .as_ref()
            .unwrap()
            .event_flag_index(),
        8199
    );
    let before = interpreter.flags.clone();
    event_press(&mut world, &mut interpreter, CIRCLE);
    assert_eq!(interpreter.flags, before);
    let frame = world.debug_editor_frame().unwrap();
    assert_eq!(frame.rects[119].color, 0x8040_40ff);
    assert_eq!(frame.rects[119].width, 5);
    assert_eq!(frame.rects[120].x, 36);
    event_press(&mut world, &mut interpreter, RIGHT);
    assert_eq!(
        world
            .debug_editors
            .active
            .as_ref()
            .unwrap()
            .event_horizontal_offset,
        0
    );
    event_press(&mut world, &mut interpreter, UP | R1 | R2);
    assert_eq!(world.debug_editors.active.as_ref().unwrap().selected, 1);
    let saved = crate::checkpoint::WorldState::capture(&world);
    assert_eq!(saved.debug_editors, world.debug_editors);
    assert!(!world.debug_editor_run_pad(&mut interpreter, SELECT, 0, 0));
    assert!(world.debug_editor_run_pad(&mut interpreter, SELECT, SELECT, 0));
    Ok(())
}

#[test]
fn event_values_select_edit_wrap_words_and_preserve_modifier_priority() -> io::Result<()> {
    let (mut world, mut interpreter) = session()?;
    interpreter.values.global[1] = u32::MAX;
    world.debug_editor_open(DebugEditorKind::EventValues, 1);
    event_press(&mut world, &mut interpreter, DOWN);
    assert_eq!(world.debug_editors.active.as_ref().unwrap().selected, 1);
    assert_eq!(world.debug_editor_frame().unwrap().rects[0].width, -80);
    event_press(&mut world, &mut interpreter, CIRCLE);
    assert!(
        world
            .debug_editors
            .active
            .as_ref()
            .unwrap()
            .event_value_editing
    );
    assert_eq!(world.debug_editor_frame().unwrap().rects[0].width, 192);
    event_press(&mut world, &mut interpreter, UP | R2);
    assert_eq!(interpreter.values.global[1], 99);
    event_press(&mut world, &mut interpreter, UP | L2 | L1 | R2 | R1);
    assert_eq!(interpreter.values.global[1], 10_099);
    event_press(&mut world, &mut interpreter, DOWN | L2);
    assert_eq!(interpreter.values.global[1], 99);
    interpreter.values.global[1] = 0;
    event_press(&mut world, &mut interpreter, DOWN);
    assert_eq!(interpreter.values.global[1], u32::MAX);
    event_press(&mut world, &mut interpreter, UP | DOWN | CROSS);
    assert_eq!(interpreter.values.global[1], 0);
    assert!(
        !world
            .debug_editors
            .active
            .as_ref()
            .unwrap()
            .event_value_editing
    );
    let seed = world.session_seed.as_ref().unwrap();
    assert_eq!(seed.state.global_values, interpreter.values.global);
    assert_eq!(seed.state.config.global_values(), interpreter.values.global);
    assert!(!event_press(&mut world, &mut interpreter, CROSS));

    for _ in 0..26 {
        event_press(&mut world, &mut interpreter, DOWN | R1);
    }
    let editor = world.debug_editors.active.as_ref().unwrap();
    assert_eq!((editor.top, editor.selected), (246, 9));
    let frame = world.debug_editor_frame().unwrap();
    assert_eq!(frame.texts.len(), 24);
    assert_eq!(frame.texts[19].native_sjis_words, event_sjis_digits(255, 3));
    let saved = crate::checkpoint::WorldState::capture(&world);
    assert_eq!(saved.debug_editors, world.debug_editors);
    assert!(event_press(&mut world, &mut interpreter, SELECT));
    Ok(())
}
