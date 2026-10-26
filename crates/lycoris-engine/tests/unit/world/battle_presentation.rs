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
            // CrossFaderBase sizes itself from DB+0x3C6C/+0x3C6E, the draw
            // buffer, whichever display height the CRTC uses.
            assert_eq!(frame.display_size, [576, 416]);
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

/// Event 32773 script 1 (the battle tutorial's lead-in), its Command 1B words
/// in order: `(message << 16) | window`. The battle runtime opened the
/// managers first; the tutorial frames them in, frames them out and ends them.
#[test]
fn the_battle_tutorial_window_words_reach_each_battle_manager() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    for window in [0x0E, 0x10, 0x15] {
        world.battle_window_message(window, 1)?;
    }
    for word in [0x000B_000Eu32, 0x000B_0010, 0x000B_0015] {
        world.battle_window_message((word & 0xffff) as u16, word >> 16)?;
    }
    assert_eq!(world.battle.presentation.windows[&0x0E].framing, 1);
    assert_eq!(world.battle.presentation.windows[&0x10].framing, 1);
    let tactics = world
        .battle
        .presentation
        .tactics
        .as_ref()
        .expect("tactics open");
    assert!(tactics.framing && tactics.pending_frame);
    // The later 1B 5 query on 0x15 answers the manager's own result word.
    let result = world.battle_window_message(0x15, 5)?;
    assert_eq!(result, world.battle.presentation.tactics_result);
    for word in [
        0x000C_0008u32,
        0x0002_000E,
        0x000C_0010,
        0x000C_0015,
        0x0002_0008,
        0x0002_0010,
        0x0002_0015,
    ] {
        world.battle_window_message((word & 0xffff) as u16, word >> 16)?;
    }
    assert!(world.battle.presentation.windows.is_empty());
    assert!(world.battle.presentation.tactics.is_none());
    assert!(world.battle_window_frame().is_none());
    Ok(())
}
