use super::*;
use crate::camera_runtime::TickInput;
use crate::world::{PlaybackPolicy, camera::DisplayOption, global_visual::CopyConfig};
use crate::{flags::EventFlags, interpreter::Interpreter, rng::EngineRandom};
use lycoris_core::GameBuild;

struct NoSources;
impl EventAssets for NoSources {}

fn window_layout(count: usize) -> Arc<paf::Paf> {
    Arc::new(
        paf::Sequence {
            clock: 0.0,
            offset: [0; 2],
            primitives: vec![paf::Primitive::default(); count],
            scratch_records: 0,
        }
        .snapshot(),
    )
}

fn interpreter() -> Interpreter {
    Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    )
}

fn battle_in_command(
    world: &mut World,
    interpreter: &mut Interpreter,
    control: u16,
    duration: u16,
    external: bool,
) -> io::Result<()> {
    let payload: Arc<[u8]> = [
        0x0144_5645,
        0,
        0,
        0x8020_0167,
        u32::from(duration) | (u32::from(control) << 16),
        0,
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect::<Vec<_>>()
    .into();
    let mut host = crate::world::WorldHost {
        world,
        assets: &mut NoSources,
    };
    if external {
        // The actual private SAF SCR_DATA is temporarily appended to the
        // interpreter, and must borrow the same RNG as an ordinary slot.
        let mut slot = interpreter.slot(0).unwrap().clone();
        slot.defaults.status = 2;
        slot.cursor = crate::script::Cursor(Some(12));
        slot.payload = Some(payload);
        interpreter.step_animation(&mut host, &mut slot)?;
    } else {
        let started =
            interpreter.set_prepared_script_number(&mut host, payload, 1, 1, 0, 0, 0.0)?;
        interpreter.step_process(&mut host, started.slot.unwrap())?;
    }
    Ok(())
}

#[test]
fn strict_command67_battle_in_preserves_capture_flags_shared_rng_and_checkpoint() -> io::Result<()>
{
    use crate::checkpoint::SessionCheckpoint;
    for external in [false, true] {
        for progressive in [false, true] {
            let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
            world.global_visual.install_persistence_main_loop(
                crate::world::global_visual::ORDINARY_USA_PERSISTENCE,
            )?;
            if progressive {
                world
                    .global_visual
                    .install_config(CopyConfig::ordinary(true))?;
            }
            world.fade.replace(
                0,
                crate::fade::ColorFade::new(0x8000_0000, 0, 1000.0, 1, 0)?,
            )?;
            world.dissolve = Some(crate::fade::DissolveFade::new(
                9,
                0,
                0x8080_8080,
                1000.0,
                0,
                0.0,
            )?);
            let mut interpreter = interpreter();
            interpreter.context.build = GameBuild::Usa;
            let before = interpreter.random.clone();
            // The setter ignores duration even for the largest native u16.
            battle_in_command(&mut world, &mut interpreter, 0x8400, u16::MAX, external)?;
            let frame = world.battle.presentation.battle_in_frame().unwrap();
            assert_eq!(
                frame.display_size,
                [640, if progressive { 448 } else { 224 }]
            );
            assert_eq!(frame.capture_size, [640, 224]);
            assert_eq!((frame.sequence, frame.state), (0, 0));
            assert!(frame.capture_pending);
            assert_eq!(interpreter.random, before);
            assert_eq!(world.fade.get(0).unwrap().working(), 1);
            assert_eq!(world.dissolve.as_ref().unwrap().working(), 5);
            assert_eq!(world.fade_colors[0], Some([0x8000_0000; 4]));
            assert!(world.accuracy_fault.is_none());
            assert!(!world.diagnostics().iter().any(|event| matches!(
                event.code.as_str(),
                "script.command.submode_unimplemented" | "session.fade.effect_unowned"
            )));
            let saved = SessionCheckpoint::capture(
                lycoris_core::SessionGeneration(1),
                &interpreter,
                &world,
                "battle-in request",
            );
            let mut expected = None;
            for _ in 0..2 {
                world.battle_capture_ready(frame.id.wrapping_add(1));
                world.run_battle_presentation_fade(15.0, &mut interpreter.random)?;
                assert_eq!(
                    world
                        .battle
                        .presentation
                        .battle_in_frame()
                        .unwrap()
                        .sequence,
                    0
                );
                assert_eq!(interpreter.random, before);
                assert_eq!(world.fade.get(0).unwrap().working(), 1);
                world.battle_capture_ready(frame.id);
                world.run_battle_presentation_fade(15.0, &mut interpreter.random)?;
                let mut two_draws = before.clone();
                two_draws.draw_float();
                two_draws.draw_float();
                assert_eq!(interpreter.random, two_draws);
                assert_eq!(world.fade.get(0).unwrap().working(), 0);
                assert_eq!(world.dissolve.as_ref().unwrap().working(), 0);
                assert_eq!(world.fade_colors[0], None);
                assert_eq!(
                    world
                        .battle
                        .presentation
                        .battle_in_frame()
                        .unwrap()
                        .sequence,
                    1
                );
                world.run_battle_presentation_fade(90.0, &mut interpreter.random)?;
                world.run_battle_presentation_fade(1.0, &mut interpreter.random)?;
                assert_eq!(
                    world.battle.presentation.battle_in_frame().unwrap().state,
                    5
                );
                // Release retains the original capture and does not re-arm
                // exclusivity from Command67's newly supplied OR0x10.
                world.fade.replace(
                    0,
                    crate::fade::ColorFade::new(0x8000_0000, 0, 1000.0, 1, 0)?,
                )?;
                world.dissolve = Some(crate::fade::DissolveFade::new(
                    10,
                    0,
                    0x8080_8080,
                    1000.0,
                    0,
                    0.0,
                )?);
                battle_in_command(&mut world, &mut interpreter, 0x0011, 60, external)?;
                let released = world.battle.presentation.battle_in_frame().unwrap();
                assert_eq!(
                    (released.id, released.sequence, released.state),
                    (frame.id, 4, 6)
                );
                assert!(released.restore_scene);
                assert_eq!(
                    world
                        .battle
                        .presentation
                        .battle_in
                        .as_ref()
                        .unwrap()
                        .timer(),
                    23.0
                );
                assert_eq!(world.fade.get(0).unwrap().working(), 1);
                assert_eq!(world.dissolve.as_ref().unwrap().working(), 5);
                assert_eq!(interpreter.random, two_draws);
                for delta in [23.0, 15.0, 1.0, 1.0] {
                    world.run_battle_presentation_fade(delta, &mut interpreter.random)?;
                }
                assert!(world.battle.presentation.battle_in_frame().is_none());
                let mut words = Vec::new();
                world
                    .battle
                    .presentation
                    .fold_digest(&mut |word| words.push(word));
                let actual = (
                    words,
                    interpreter.random.clone(),
                    world.fade_colors,
                    world.dissolve_frame,
                );
                if let Some(expected) = &expected {
                    assert_eq!(&actual, expected);
                } else {
                    expected = Some(actual);
                }
                saved.restore(&mut interpreter, &mut world)?;
            }
        }
    }
    Ok(())
}

#[test]
fn strict_command67_rejects_unqualified_dimensions_before_a_request_is_applied() {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.global_visual.config = Some(CopyConfig::ordinary(false));
    let mut interpreter = interpreter();
    interpreter.context.build = GameBuild::Usa;
    let before = interpreter.random.clone();
    let error = battle_in_command(&mut world, &mut interpreter, 0, 60, false).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert!(error.to_string().contains("CB06"));
    assert!(world.battle.presentation.battle_in_frame().is_none());
    assert_eq!(interpreter.random, before);
    assert_eq!(world.stats().requests_seen, 0);
}

#[test]
fn native_fade_slot_order_stops_battle_for_exclusive_colour_and_dissolve() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world
        .global_visual
        .install_persistence_main_loop(crate::world::global_visual::ORDINARY_USA_PERSISTENCE)?;
    let mut random = EngineRandom::from_seed(17);
    world.battle.presentation.set_battle_in(0, [640, 224])?;
    let capture = world.battle.presentation.battle_in_frame().unwrap().id;
    world.battle_capture_ready(capture);
    let before = random.clone();
    world.fade.replace(
        0,
        crate::fade::ColorFade::new(0x8000_0000, 0, 100.0, 0x10, 0)?,
    )?;
    world.run_battle_presentation_fade(1.0, &mut random)?;
    assert!(world.battle.presentation.battle_in_frame().is_none());
    assert_eq!(
        random, before,
        "Color0 stops BattleIn1 before its first RNG draw"
    );
    world.battle.presentation.set_battle_in(0x10, [640, 224])?;
    let capture = world.battle.presentation.battle_in_frame().unwrap().id;
    world.dissolve = Some(crate::fade::DissolveFade::new(
        23,
        0,
        0x8080_8080,
        100.0,
        0x10,
        0.0,
    )?);
    world.dissolve.as_mut().unwrap().capture_ready(23);
    world.run_battle_presentation_fade(1.0, &mut random)?;
    assert!(world.battle.presentation.battle_in_frame().is_none());
    assert_eq!(
        random, before,
        "Dissolve2 stops the still-pending BattleIn1 capture"
    );
    assert_eq!(world.fade.get(0).unwrap().working(), 0);
    world.battle_capture_ready(capture);
    assert!(world.battle.presentation.battle_in_frame().is_none());
    Ok(())
}

#[test]
fn battle_fade_uses_native_display_dimensions_without_an_aa_owner() -> io::Result<()> {
    let effect = BattleEffect::BattleInFade {
        kind: 0,
        value: 0.0,
    };
    let mut unqualified = World::new(GameBuild::Usa, PlaybackPolicy::default());
    unqualified.global_visual.config = Some(CopyConfig::ordinary(false));
    assert_eq!(
        unqualified
            .battle_presentation_lifecycle_effect(&mut NoSources, Some(&mut interpreter()), &effect)
            .unwrap_err()
            .kind(),
        io::ErrorKind::Unsupported
    );
    assert!(unqualified.battle.presentation.battle_in_frame().is_none());
    for progressive in [false, true] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        world
            .global_visual
            .install_persistence_main_loop(crate::world::global_visual::ORDINARY_USA_PERSISTENCE)?;
        if progressive {
            world
                .global_visual
                .install_config(CopyConfig::ordinary(true))?;
        }
        let mut interpreter = interpreter();
        let random = interpreter.random.clone();
        assert!(matches!(
            world.battle_presentation_lifecycle_effect(
                &mut NoSources,
                Some(&mut interpreter),
                &effect
            )?,
            Some(BattleReply::Done)
        ));
        let frame = world.battle.presentation.battle_in_frame().unwrap();
        let height = if progressive { 448 } else { 224 };
        assert_eq!(frame.display_size, [640, height]);
        assert_eq!(frame.capture_size, [640, 224]);
        assert_eq!(frame.center, [320.0, f32::from(height / 2)]);
        assert!(frame.capture_pending);
        assert_eq!(interpreter.random, random);
        assert_eq!(world.global_visual.video_provider, None);
        if !progressive {
            assert_eq!(world.global_visual.config, None);
        }
    }
    Ok(())
}

#[test]
fn battle_damage_projection_reads_the_live_display_option() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world
        .global_visual
        .install_persistence_main_loop(crate::world::global_visual::ORDINARY_USA_PERSISTENCE)?;
    assert_eq!(world.global_visual.config, None);
    world
        .camera_system
        .system
        .set_target_position([0.0, 0.0, 1.0]);
    let mut camera = world.camera_system.system.frame(&TickInput::default())?;
    camera.world = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    camera.near_z = 10.0;
    camera.viewport_2a0[2] = 0.0;
    world.camera_system.frame = Some(camera);
    let point = [20.0, 15.0, 100.0];
    world.set_display_option(DisplayOption::from_config_byte(1));
    let ordinary = world.battle_project_primitive_point(point, true)?;
    let plain = world.battle_project_primitive_point(point, false)?;
    assert_ne!(ordinary[0], 0.0);
    assert_eq!(ordinary, plain);

    // Damage's TransPers(true) compensates the live primitive-group squeeze.
    // Status/conversation's false path and the depth law remain unchanged.
    world.set_display_option(DisplayOption::from_config_byte(3));
    let wide = world.battle_project_primitive_point(point, true)?;
    let factor = world.display_option().overlay_horizontal_scale();
    assert_ne!(factor, 1.0);
    // Native30B258/28C puts the squeeze inside the denominator before
    // multiplying projected X; post-scaling the ordinary result can round
    // differently and overflows at the camera plane.
    let draw_width = f32::from(world.global_visual.native_dimensions().unwrap().draw[0]);
    let native_x = (point[0] * camera.scale_x + point[2] * (2048.0 - camera.shake_3f0))
        * (1.0 / point[2])
        - 2048.0;
    assert_eq!(wide[0], native_x * (640.0 / (draw_width * factor)));
    assert_eq!(wide[1..], ordinary[1..]);
    assert_eq!(world.battle_project_primitive_point(point, false)?, plain);
    assert_eq!(world.global_visual.config, None);
    assert_eq!(world.global_visual.video_provider, None);
    Ok(())
}

#[test]
fn camp_projection_uses_the_new_native_camera_while_the_field_controller_is_halted()
-> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world
        .global_visual
        .install_persistence_main_loop(crate::world::global_visual::ORDINARY_USA_PERSISTENCE)?;
    world
        .camera_system
        .system
        .set_camera_position([50.0, -20.0, -500.0]);
    world
        .camera_system
        .system
        .set_target_position([0.0, 0.0, 100.0]);
    world.camera_system.frame = Some(world.camera_system.system.frame(&TickInput::default())?);
    let point = [20.0, -15.0, 300.0];
    let previous = world.battle_project_primitive_point(point, true)?;
    let parked = super::super::camp_camera::CampCameraSnapshot::push(&mut world.camera_system)?;
    world.clock_environment.camera_halted = true;
    let projected = world.battle_project_primitive_point(point, true)?;
    assert!(projected.iter().all(|lane| lane.is_finite()));
    assert_ne!(projected, previous);
    assert_eq!(world.camera_system.stats.frames, 0);
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    world.camera_system = Default::default();
    checkpoint.restore(&mut world)?;
    assert_eq!(
        world.battle_project_primitive_point(point, true)?,
        projected
    );
    parked.pop(&mut world.camera_system);
    assert_eq!(world.battle_project_primitive_point(point, true)?, previous);
    Ok(())
}

#[test]
fn camp_suspend_halts_existing_damage_animation_handles_and_resume_replays_the_same_clock()
-> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.battle_window_message(0xe, 1)?;
    let mut source = (*window_layout(8)).clone();
    source.duration = 100;
    world.battle.presentation.damage_windows[0].live = Some(BattleDamageNumber::new(
        BattleDamageRequest {
            actor: ActorId {
                index: 1,
                generation: 1,
            },
            value: 12,
            style: 0,
            delay: 0.0,
            capture_time: -1.0,
        },
        Arc::new(source),
        1.0,
    )?);
    let animation_words = |world: &World| {
        let mut words = Vec::new();
        world.battle.presentation.damage_windows[0]
            .live
            .as_ref()
            .unwrap()
            .window
            .fold_digest(&mut |word| words.push(word));
        words
    };
    let previous = animation_words(&world);
    let suspended = super::super::camp_window_status::CampWindowStatus::push(&mut world)?;
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    let mut expected = None;
    for _ in 0..2 {
        world.battle.presentation.run_primitives(20.0)?;
        assert_eq!(animation_words(&world), previous);
        assert!(world.battle.presentation.damage_windows[0].live.is_some());
        suspended.clone().restore(&mut world)?;
        world.battle.presentation.run_primitives(3.0)?;
        let resumed = animation_words(&world);
        assert_ne!(resumed, previous);
        if let Some(expected) = &expected {
            assert_eq!(&resumed, expected);
        } else {
            expected = Some(resumed);
        }
        checkpoint.restore(&mut world)?;
    }
    Ok(())
}

#[test]
fn native_end_destroys_active_and_closing_hud_and_volty_children() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let layout = window_layout(17);
    world.battle.presentation.hud = Some(HeroHud::new(layout.clone(), 0.0));
    world
        .battle
        .presentation
        .retiring_huds
        .push(HeroHud::new(layout.clone(), 0.0));
    world.battle.presentation.hud_meters.hp = 73;
    let damage = BattleVoltyDamage::new(
        BattleVoltyParameter {
            amount: 25,
            style: 1,
        },
        layout.clone(),
        layout,
        0.0,
    )?;
    world.battle.presentation.volty_damage = Some(damage.clone());
    world.battle.presentation.retiring_volty_damage.push(damage);
    world.battle.presentation.volty_parameter.amount = 25;
    world.battle_window_message(8, 1)?;
    world.battle_window_message(0x1B, 1)?;
    // Preserve a nondefault manager value after native Start initializes it.
    world.battle.presentation.hud_meters.hp = 73;
    world.battle_window_message(8, 2)?;
    world.battle_window_message(0x1B, 2)?;
    assert!(world.battle.presentation.hud.is_none());
    assert!(world.battle.presentation.retiring_huds.is_empty());
    assert!(world.battle.presentation.volty_damage.is_none());
    assert!(world.battle.presentation.retiring_volty_damage.is_empty());
    assert_eq!(
        world.battle.presentation.hud_meters,
        HeroHudMeters::default()
    );
    assert_eq!(
        world.battle.presentation.volty_parameter,
        BattleVoltyParameter::default()
    );
    assert!(!world.battle.presentation.windows.contains_key(&8));
    assert!(!world.battle.presentation.windows.contains_key(&0x1B));
    Ok(())
}

#[test]
fn native_frame_out_keeps_hud_and_volty_exit_children_until_end() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    admit_hud_and_volty_exit_source(&mut world)?;
    let layout = window_layout(17);
    world.battle_window_message(8, 1)?;
    world.battle_window_message(0x1B, 1)?;
    world.battle.presentation.hud = Some(HeroHud::new(layout.clone(), 0.0));
    world.battle.presentation.volty_damage = Some(BattleVoltyDamage::new(
        BattleVoltyParameter::default(),
        layout.clone(),
        layout,
        0.0,
    )?);
    world.battle_window_message(8, 12)?;
    world.battle_window_message(0x1B, 12)?;
    assert!(world.battle.presentation.hud.is_none());
    assert!(world.battle.presentation.volty_damage.is_none());
    assert!(world.battle.presentation.retiring_huds[0].exit_requested);
    assert!(world.battle.presentation.retiring_volty_damage[0].exiting);
    assert!(
        world.battle.presentation.retiring_volty_damage[0]
            .window
            .contains(0x112)
    );
    world.battle_window_message(8, 2)?;
    world.battle_window_message(0x1B, 2)?;
    assert!(world.battle.presentation.retiring_huds.is_empty());
    assert!(world.battle.presentation.retiring_volty_damage.is_empty());
    Ok(())
}

fn admit_hud_and_volty_exit_source(world: &mut World) -> io::Result<()> {
    // A real, bounded Kods/PAF archive admits both exit IDs; every slot
    // aliases the same two-tick animation. No provider reads occur in Run.
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&0x114u32.to_le_bytes());
    bytes.extend_from_slice(&vec![0; 0x114 * 4]);
    bytes.extend_from_slice(b"PAF1");
    bytes.extend_from_slice(&[0; 4]);
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&17u16.to_le_bytes());
    bytes.extend_from_slice(&[0; 16]);
    world.script_sprites.admit_prepared_paf(
        0x18,
        Arc::new(paf::PafArchive {
            id: 4,
            span: 0..bytes.len() as u64,
            bytes,
        }),
    )
}

#[test]
fn native_show_hide_reaches_active_and_closing_hud_and_volty_children() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.battle_window_message(8, 1)?;
    world.battle_window_message(0x1B, 1)?;
    let layout = window_layout(17);
    let hud = HeroHud::new(layout.clone(), 0.0);
    let volty = BattleVoltyDamage::new(
        BattleVoltyParameter {
            amount: 25,
            style: 1,
        },
        layout.clone(),
        layout,
        0.0,
    )?;
    world.battle.presentation.hud = Some(hud.clone());
    world.battle.presentation.retiring_huds.push(hud);
    world.battle.presentation.volty_damage = Some(volty.clone());
    world.battle.presentation.retiring_volty_damage.push(volty);
    world.battle_window_message(8, 4)?;
    world.battle_window_message(0x1B, 4)?;
    assert!(world.battle_hud_frames().is_empty());
    assert!(!world.battle.presentation.hud.as_ref().unwrap().visible);
    assert!(!world.battle.presentation.retiring_huds[0].visible);
    assert!(
        !world
            .battle
            .presentation
            .volty_damage
            .as_ref()
            .unwrap()
            .visible
    );
    assert!(!world.battle.presentation.retiring_volty_damage[0].visible);
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    let mut expected = None;
    for _ in 0..2 {
        world.battle_window_message(8, 3)?;
        world.battle_window_message(0x1B, 3)?;
        assert_eq!(world.battle_hud_frames().len(), 2);
        assert!(
            world
                .battle
                .presentation
                .volty_damage
                .as_ref()
                .unwrap()
                .visible
        );
        assert!(world.battle.presentation.retiring_volty_damage[0].visible);
        let frames = world.battle_floating_frames();
        assert_eq!(frames.len(), 2);
        assert!(frames.iter().all(|frame| frame.visible));
        if let Some(expected) = &expected {
            assert_eq!(&frames, expected);
        } else {
            expected = Some(frames);
        }
        checkpoint.restore(&mut world)?;
    }
    Ok(())
}

#[test]
fn native_battle_facade_constructor_visibility_survives_camp_status_roundtrip() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    for number in [8, 0xE, 0x10, 0x1B] {
        world.battle_window_message(number, 1)?;
        assert_eq!(world.battle_window_message(number, 13)? & 3, 1);
    }
    world.battle.presentation.hud = Some(HeroHud::new(window_layout(17), 0.0));
    let saved = super::super::camp_window_status::CampWindowStatus::push(&mut world)?;
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    for _ in 0..2 {
        for number in [8, 0xE, 0x10, 0x1B] {
            assert_eq!(world.battle_window_message(number, 13)? & 3, 3);
        }
        saved.clone().restore(&mut world)?;
        for number in [8, 0xE, 0x10, 0x1B] {
            assert_eq!(world.battle_window_message(number, 13)? & 3, 1);
        }
        assert_eq!(world.battle_hud_frames().len(), 1);
        // Repeated Start1 is not another construction and preserves Hide.
        world.battle_window_message(8, 4)?;
        world.battle_window_message(8, 1)?;
        assert_eq!(world.battle_window_message(8, 13)? & 1, 0);
        checkpoint.restore(&mut world)?;
    }
    Ok(())
}

#[test]
fn camp_stop_defers_hud_exit_body_and_retains_finished_children_until_resume() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.battle_window_message(8, 1)?;
    world.battle.presentation.hud = Some(HeroHud::new(window_layout(17), 0.0));
    world.battle_window_message(8, 8)?;
    world.battle_window_message(8, 12)?;
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    for _ in 0..2 {
        // No exit source is admitted: stopped child Run must not try to
        // allocate the deferred exit or retire its already-idle window.
        world.run_battle_presentation_windows(1.0)?;
        world.battle.presentation.run_primitives(20.0)?;
        assert_eq!(world.battle.presentation.retiring_huds.len(), 1);
        assert!(world.battle.presentation.retiring_huds[0].exit_requested);
        assert!(world.battle.presentation.retiring_huds[0].window.idle());
        admit_hud_and_volty_exit_source(&mut world)?;
        world.battle_window_message(8, 9)?;
        world.run_battle_presentation_windows(1.0)?;
        let hud = &world.battle.presentation.retiring_huds[0];
        assert!(!hud.exit_requested);
        assert!(hud.exiting);
        assert!(hud.window.contains(0x54));
        world.battle_window_message(8, 8)?;
        world.battle.presentation.run_primitives(20.0)?;
        world.battle.presentation.run_primitives(1.0)?;
        world.run_battle_presentation_windows(1.0)?;
        assert_eq!(world.battle.presentation.retiring_huds.len(), 1);
        assert!(world.battle.presentation.retiring_huds[0].window.idle());
        world.battle_window_message(8, 9)?;
        world.run_battle_presentation_windows(1.0)?;
        assert!(world.battle.presentation.retiring_huds.is_empty());
        checkpoint.restore(&mut world)?;
    }
    Ok(())
}

#[test]
fn stopped_volty_starts_exit_immediately_but_manager_retirement_waits_for_resume() -> io::Result<()>
{
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.battle.presentation.set_sync(1.0)?;
    admit_hud_and_volty_exit_source(&mut world)?;
    world.battle_window_message(0x1B, 1)?;
    world.battle.presentation.volty_damage = Some(BattleVoltyDamage::new(
        BattleVoltyParameter::default(),
        window_layout(17),
        window_layout(17),
        0.0,
    )?);
    world.battle_window_message(0x1B, 8)?;
    world.battle_window_message(0x1B, 12)?;
    let damage = &world.battle.presentation.retiring_volty_damage[0];
    assert!(!damage.exit_requested);
    assert!(damage.exiting);
    assert!(damage.window.contains(0x112));
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    for _ in 0..2 {
        world.battle.presentation.run_primitives(20.0)?;
        world.battle.presentation.run_primitives(1.0)?;
        world.run_battle_presentation_windows(1.0)?;
        assert_eq!(world.battle.presentation.retiring_volty_damage.len(), 1);
        assert!(
            world.battle.presentation.retiring_volty_damage[0]
                .window
                .idle()
        );
        world.battle_window_message(0x1B, 9)?;
        world.run_battle_presentation_windows(1.0)?;
        assert!(world.battle.presentation.retiring_volty_damage.is_empty());
        checkpoint.restore(&mut world)?;
    }
    Ok(())
}

#[test]
fn hidden_hud_and_volty_exit_does_not_request_a_paf_source() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.battle_window_message(8, 1)?;
    world.battle_window_message(0x1B, 1)?;
    world.battle.presentation.hud = Some(HeroHud::new(window_layout(17), 0.0));
    world.battle.presentation.volty_damage = Some(BattleVoltyDamage::new(
        BattleVoltyParameter::default(),
        window_layout(17),
        window_layout(17),
        0.0,
    )?);
    world.battle_window_message(8, 4)?;
    world.battle_window_message(0x1B, 4)?;
    world.battle_window_message(8, 12)?;
    world.battle_window_message(0x1B, 12)?;
    assert_eq!(world.battle.presentation.retiring_huds.len(), 1);
    assert_eq!(world.battle.presentation.retiring_volty_damage.len(), 1);
    assert!(
        world.battle.presentation.retiring_volty_damage[0]
            .window
            .idle()
    );
    world.run_battle_presentation_windows(1.0)?;
    assert!(world.battle.presentation.retiring_huds.is_empty());
    assert!(world.battle.presentation.retiring_volty_damage.is_empty());
    Ok(())
}

#[test]
fn camp_restart_retires_hero_and_flushes_damage_until_native_frame_in() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    admit_hud_and_volty_exit_source(&mut world)?;
    for number in [8, 0xE, 0x1B] {
        world.battle_window_message(number, 1)?;
    }
    world.battle.presentation.hud = Some(HeroHud::new(window_layout(17), 0.0));
    let request = BattleDamageRequest {
        actor: ActorId {
            index: 1,
            generation: 1,
        },
        value: -1,
        style: 0,
        delay: 4.0,
        capture_time: -1.0,
    };
    world.battle.presentation.damage_windows[0].pending = Some(request);
    world.battle.presentation.damage_windows[1].live =
        Some(BattleDamageNumber::new(request, window_layout(2), 0.0)?);
    world.battle_window_message(0xE, 4)?;
    world.battle_window_message(0xE, 8)?;
    world.battle_window_message(8, 10)?;
    world.battle_window_message(0xE, 10)?;
    assert!(world.battle.presentation.hud.is_none());
    assert_eq!(world.battle.presentation.windows[&8].framing, -2);
    assert_eq!(world.battle.presentation.retiring_huds.len(), 1);
    assert!(
        world
            .battle
            .presentation
            .damage_windows
            .iter()
            .all(|slot| { slot.pending.is_none() && slot.live.is_none() })
    );
    assert!(world.battle.presentation.windows[&0xE].shown);
    assert!(!world.battle.presentation.windows[&0xE].stopped);
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    for _ in 0..2 {
        world.run_battle_presentation_windows(1.0)?;
        world.battle.presentation.run_primitives(3.0)?;
        world.battle.presentation.run_primitives(1.0)?;
        world.run_battle_presentation_windows(1.0)?;
        assert!(world.battle_hud_frames().is_empty());
        world.battle_window_message(8, 11)?;
        assert!(world.battle.presentation.hud.is_some());
        assert_eq!(world.battle.presentation.windows[&8].framing, 1);
        checkpoint.restore(&mut world)?;
    }
    // An inherited OnRestart is a no-op; no Volty source is requested.
    world.battle_window_message(0x1B, 10)?;
    assert!(world.battle.presentation.volty_damage.is_none());
    Ok(())
}

#[test]
fn native_command_marker_requires_nonleader_hero_and_active_think_target() -> io::Result<()> {
    use crate::combat::{
        action::ActionState,
        character::{BattleCharacter, CharacterParameters},
        setup::{BattleOrder, OrderFlags},
        tactics::{TacticsHistory, TacticsHistoryKind, TacticsOrder, TacticsUser},
    };
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut actors = Vec::new();
    for (number, team, leader) in [(1, 0, true), (2, 0, true), (3, 1, true)] {
        let crate::actors::CreateOutcome::Created(actor) =
            world.actors.create(number, 0, None, 0)?
        else {
            return Err(io::Error::other("marker fixture actor absent"));
        };
        let order = BattleOrder {
            character: number,
            instance: 0,
            stand: 0,
            placement_a: 0,
            placement_b: 0,
            placement_c: 0,
            flags: OrderFlags(team | 0x10),
        };
        let mut character = BattleCharacter::new(
            actor,
            order,
            CharacterParameters {
                hp: 100,
                hp_max: 100,
                ..Default::default()
            },
            ActionState::new(number == 1, [0; 5], 0),
        )?;
        character.leader = leader;
        world.battle.characters.push(character);
        actors.push(actor);
    }
    let [hero, leader, target] = [actors[0], actors[1], actors[2]];
    let mut plugins = super::super::battle_actors::BattlePlugins::default();
    plugins.ids[0] = 0x101;
    plugins.ids[3] = 0x401;
    world.battle.plugins.insert(hero, plugins);
    world.battle.character_mut(hero).unwrap().target = Some(target);
    let mut cursors = [TargetCursor::new(0x1029), TargetCursor::new(0xfc3)];
    for cursor in &mut cursors {
        let crate::actors::CreateOutcome::Created(actor) =
            world.actors.create(cursor.number, 0, None, 0)?
        else {
            return Err(io::Error::other("marker fixture model absent"));
        };
        cursor.actor = Some(actor);
        cursor.state = TargetCursorState::Run;
        cursor.hidden = false;
    }
    world.battle.presentation.cursors = Some(cursors);
    let mut user = TacticsUser::default();
    user.permanent.push(TacticsHistory {
        serial: 1,
        order: TacticsOrder {
            id: 1,
            sender: leader,
            target: Some(target),
            lifetime: f32::MAX,
        },
        active: true,
        finished: false,
        kind: TacticsHistoryKind::Once,
    });
    world.battle.progression.tactics_users.insert(hero, user);
    world.run_battle_target_cursors(&mut NoSources, None)?;
    assert_eq!(
        world.battle.presentation.cursors.as_ref().unwrap()[0].target,
        None
    );
    assert_eq!(
        world.battle.presentation.cursors.as_ref().unwrap()[1].target,
        Some(target)
    );
    world.battle.character_mut(hero).unwrap().leader = false;
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    for _ in 0..2 {
        world.run_battle_target_cursors(&mut NoSources, None)?;
        assert_eq!(
            world.battle.presentation.cursors.as_ref().unwrap()[0].target,
            Some(target)
        );
        assert_ne!(target, leader);
        world
            .battle
            .progression
            .tactics_users
            .get_mut(&hero)
            .unwrap()
            .permanent
            .clear();
        world.run_battle_target_cursors(&mut NoSources, None)?;
        assert_eq!(
            world.battle.presentation.cursors.as_ref().unwrap()[0].target,
            None
        );
        assert!(world.battle.presentation.cursors.as_ref().unwrap()[0].model_hidden);
        assert_eq!(
            world.battle.presentation.cursors.as_ref().unwrap()[1].target,
            Some(target)
        );
        checkpoint.restore(&mut world)?;
    }
    world.battle.character_mut(leader).unwrap().leader = false;
    world.run_battle_target_cursors(&mut NoSources, None)?;
    assert_eq!(
        world.battle.presentation.cursors.as_ref().unwrap()[0].target,
        None
    );
    Ok(())
}

#[test]
fn native_projection_saturates_camera_plane_points_without_aborting_banter() -> io::Result<()> {
    use super::super::battle_conversation::project_native_point;
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world
        .global_visual
        .install_persistence_main_loop(crate::world::global_visual::ORDINARY_USA_PERSISTENCE)?;
    world
        .camera_system
        .system
        .set_target_position([0.0, 0.0, 1.0]);
    let mut camera = world.camera_system.system.frame(&TickInput::default())?;
    camera.world = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    camera.scale_x = 100.0;
    camera.scale_y = 80.0;
    camera.shake_3f0 = 3.0;
    camera.shake_3f4 = 5.0;
    camera.near_z = 10.0;
    camera.viewport_2a0[2] = 10_000.0;
    assert_eq!(
        project_native_point(&camera, [0.0; 3], [640.0, 480.0])?,
        [-2048.0; 2]
    );
    for (point, expected) in [
        ([10.0, 20.0, 100.0], [7.0, 11.0]),
        ([10.0, 20.0, -100.0], [-13.0, -21.0]),
    ] {
        let actual = project_native_point(&camera, point, [640.0, 480.0])?;
        for axis in 0..2 {
            assert!((actual[axis] - expected[axis]).abs() < 0.001);
        }
    }
    world.camera_system.frame = Some(camera);
    for widescreen in [false, true] {
        // Exercise FourThree and SixteenNine through the production true
        // and false paths, including the post-saturation squeeze boundary.
        world.set_display_option(DisplayOption::from_policy(widescreen));
        for z in [0.0, -0.0, f32::from_bits(1), -f32::from_bits(1)] {
            let xy = project_native_point(&camera, [1.0, -1.0, z], [576.0, 416.0])?;
            assert!(xy.iter().all(|value| value.is_finite()));
            assert!(xy[0].abs() > 1024.0 && xy[1].abs() > 1024.0);
            assert!(!crate::combat::conversation::overlaps_forbidden_area([
                xy, xy
            ]));
            for true_path in [false, true] {
                let xyz = world.battle_project_primitive_point([1.0, -1.0, z], true_path)?;
                assert!(xyz.iter().all(|value| value.is_finite()));
                // Dot-product flushing can change the zero sign before DIV;
                // both signs must remain saturated finite coordinates.
                assert_eq!(xyz[0].abs(), f32::MAX);
                assert_eq!(xyz[1].abs(), f32::MAX);
            }
        }
    }
    assert!(project_native_point(&camera, [f32::NAN, 0.0, 1.0], [640.0, 480.0]).is_err());
    for (near, far) in [
        (f32::NAN, 10_000.0),
        (f32::INFINITY, 10_000.0),
        (10.0, f32::NAN),
        (10.0, f32::INFINITY),
    ] {
        let mut invalid = camera;
        invalid.near_z = near;
        invalid.viewport_2a0[2] = far;
        world.camera_system.frame = Some(invalid);
        assert!(
            world
                .battle_project_primitive_point([1.0, -1.0, 0.0], true)
                .is_err()
        );
    }
    Ok(())
}

#[test]
fn volty_count_up_uses_last_paf_when_optional_widescreen_member_is_out_of_range() -> io::Result<()>
{
    // USA archive4 has277 slots: CountUp0x114 is valid, adjacent0x115 is not.
    // Keep the same boundary, with a bounded minimal PAF for the window path.
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&0x115u32.to_le_bytes());
    bytes.extend_from_slice(&vec![0; 0x115 * 4]);
    bytes.extend_from_slice(b"PAF1");
    bytes.extend_from_slice(&[0; 4]);
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&9u16.to_le_bytes());
    bytes.extend_from_slice(&[0; 16]);
    let archive = Arc::new(paf::PafArchive {
        id: 4,
        span: 0..bytes.len() as u64,
        bytes,
    });
    assert!(archive.member(0x115, &paf::Limits::default()).is_err());
    for wide in [false, true] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        world.set_wide_display(wide);
        world
            .script_sprites
            .admit_prepared_paf(0x18, archive.clone())?;
        world.battle_window_message(0x1B, 1)?;
        world.battle_window_message(0x1B, 11)?;
        world.battle_window_parameter(
            &mut NoSources,
            0x1B,
            &crate::message::window::WindowParam::VoltyDamage {
                amount: 37,
                field_06: 0,
                amount_from_event_value: false,
            },
        )?;
        let damage = world.battle.presentation.volty_damage.as_ref().unwrap();
        assert_eq!(damage.total, 37);
        assert!(damage.window.contains(0x114));
    }
    Ok(())
}
