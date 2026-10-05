use super::*;
use crate::{
    actors::{ActorId, CreateOutcome},
    commands::DecodedCommand,
    world::PlaybackPolicy,
};
use lycoris_core::GameBuild;

fn command(pop: bool, mask: u32, control: u32) -> Command11 {
    super::super::clock::command_11(&DecodedCommand {
        offset: 0x40,
        header: 0x8000_0211 | ((pop as u32) << 16),
        opcode: 0x11,
        argument: pop as u8,
        operand_count: 2,
        keep_going: true,
        operands: vec![mask, control],
    })
    .unwrap()
}
fn actor(world: &mut World, number: u32, variant: u32) -> ActorId {
    let CreateOutcome::Created(id) = world.actors.create(number, variant, None, 0).unwrap() else {
        panic!()
    };
    world.actors.get_mut(id).unwrap().data_attached = true;
    id
}

#[test]
fn authored_jack_environment_hides_originals_and_hud_then_restores_after_checkpoint()
-> io::Result<()> {
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    let jack = actor(&mut world, 1, 0);
    let enemy = actor(&mut world, 1139, 0);
    // Outer SetVoltyBreak has already imposed its distinct halt8 bracket.
    world.actors.get_mut(jack).unwrap().halt_mask = 8;
    world.actors.get_mut(enemy).unwrap().halt_mask = 9;
    world.actors.get_mut(enemy).unwrap().render.no_render = true;
    world.map.visibility.set_display(0, true);
    world.set_wide_display(true);
    world
        .camera_system
        .system
        .set_camera_position([10.0, 20.0, 30.0]);
    // PushAmbient saves background+14B0, and PopAmbient calls its clear
    // writer (USA2C298C/2C28D8). Give both represented owners a real value;
    // None is an unpublished fixture sentinel, not a native colour word.
    let initial_clear = 0x0034_5678;
    world.map.environment_colour = Some(initial_clear);
    world
        .camera_system
        .system
        .set_environment_colour(initial_clear);
    let camera = world.camera_system.clone();
    world.map.world_clock.counters = [123, 456];
    world.map.world_clock.selected = 1;
    for id in [8, 0xe, 0x10] {
        world.battle_window_message(id, 1)?;
    }
    world.battle_window_message(0x10, 4)?;
    world.battle_window_message(0x10, 8)?;
    let layout = std::sync::Arc::new(
        lycoris_formats::paf::Sequence {
            clock: 0.0,
            offset: [0; 2],
            primitives: vec![lycoris_formats::paf::Primitive::default(); 17],
            scratch_records: 0,
        }
        .snapshot(),
    );
    world.battle.presentation.hud = Some(crate::combat::presentation::HeroHud::new(layout, 0.0));
    // Actual USA Jack kind7/20 script15 bytes0x0C and0x40.
    world.script_environment_command(command(false, 0x10, 0x0020_2000))?;
    world.script_environment_command(command(false, 0x1EF, 0x4800_0000))?;
    assert!(world.actors.get(jack).unwrap().render.no_render);
    assert!(world.actors.get(enemy).unwrap().render.no_render);
    assert_eq!(world.battle_window_message(8, 13)? & 3, 2);
    assert_eq!(world.battle_window_message(0xe, 13)? & 3, 2);
    assert!(!world.battle.presentation.hud.as_ref().unwrap().visible);
    assert_ne!(world.camera_system, camera);
    assert!(world.display_option().widescreen());
    assert_eq!(world.map.visibility.display(0), Some(true)); // selector0 only saves
    // D3 copies/reveals a later actor; it is never captured by the push.
    let clone = actor(&mut world, 1, 1);
    assert!(!world.actors.get(clone).unwrap().render.no_render);
    world.battle_window_message(0x1b, 1)?;
    // Repeat push must not capture the hidden originals or new window.
    world.script_environment_command(command(false, 0x1EF, 0x4800_0000))?;
    assert_eq!(world.battle_window_message(0x1b, 13)? & 3, 1);
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    let mut restored = None;
    for _ in 0..2 {
        world.map.visibility.set_display(0, false);
        world.map.world_clock.counters = [999, 999];
        world.set_wide_display(false);
        world.map.environment_colour = Some(0x00ab_cdef);
        world
            .camera_system
            .system
            .set_environment_colour(0x00ab_cdef);
        world.script_environment_command(command(true, 0x1FF, 0))?;
        assert!(!world.actors.get(jack).unwrap().render.no_render);
        assert!(world.actors.get(enemy).unwrap().render.no_render);
        assert_eq!(world.actors.get(jack).unwrap().halt_mask, 8);
        assert_eq!(world.actors.get(enemy).unwrap().halt_mask, 9);
        assert_eq!(world.battle_window_message(8, 13)? & 3, 1);
        assert_eq!(world.battle_window_message(0x10, 13)? & 3, 2);
        assert_eq!(world.battle_window_message(0x1b, 13)? & 3, 1);
        assert!(world.battle.presentation.hud.as_ref().unwrap().visible);
        assert_eq!(world.map.world_clock.counters, [123, 456]);
        assert_eq!(world.map.visibility.display(0), Some(true));
        assert_eq!(world.camera_system.system, camera.system);
        assert_eq!(world.map.environment_colour, Some(initial_clear));
        assert!(!world.display_option().widescreen()); // live config stays global
        assert!(world.script_environment.is_pristine());
        let digest = world.seeded_digest("same".to_owned());
        if let Some(previous) = &restored {
            assert_eq!(previous, &digest);
        } else {
            restored = Some(digest);
        }
        checkpoint.restore(&mut world)?;
    }
    Ok(())
}

#[test]
fn environment_partial_pop_preserves_other_saves_and_native_empty_slot_restore() -> io::Result<()> {
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    let old = actor(&mut world, 1, 0);
    world.script_environment_command(command(false, 0x30, 0x0820_2000))?;
    assert!(world.actors.remove(old));
    let replacement = actor(&mut world, 2, 0);
    let new_slot = actor(&mut world, 3, 0);
    assert_eq!(old.index, replacement.index);
    world.actors.get_mut(replacement).unwrap().render.no_render = true;
    world.actors.get_mut(new_slot).unwrap().render.no_render = true;
    world.script_environment_command(command(true, 0x20, 0))?;
    assert!(!world.actors.get(replacement).unwrap().render.no_render);
    assert!(!world.actors.get(new_slot).unwrap().render.no_render);
    assert!(world.script_environment.character_halts.is_some());
    assert!(world.script_environment.character_hidden.is_none());
    world.script_environment_command(command(true, 0x10, 0))?;
    assert!(world.script_environment.is_pristine());
    Ok(())
}

#[test]
fn environment_camera_halt_and_window_mode_two_do_not_invent_resume_or_visibility() -> io::Result<()>
{
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.camera_system.system.set_halt(8, 0xff);
    world.map.animation.set_halt(8, 0xff);
    world.battle_window_message(8, 1)?;
    world.battle_window_message(8, 4)?;
    // mode2 windows saves only; camera mode2 sets script halt0x10.
    world.script_environment_command(command(false, 0x102, 0x8000_0028))?;
    assert_eq!(world.camera_system.system.halt_byte(), 0x18);
    assert_eq!(world.map.animation.halt_byte(), 0x18);
    assert_eq!(world.battle_window_message(8, 13)? & 3, 0);
    world.script_environment_command(command(true, 0x102, 0))?;
    assert_eq!(world.camera_system.system.halt_byte(), 8);
    assert_eq!(world.map.animation.halt_byte(), 8);
    assert_eq!(world.battle_window_message(8, 13)? & 3, 0);
    Ok(())
}

#[test]
fn environment_camera_push_parks_active_controllers_and_restores_their_phase() -> io::Result<()> {
    use crate::camera_runtime::{CameraSystem, MoveFlags, MoveKind, TickInput};
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world
        .camera_system
        .system
        .move_camera_etc2(MoveKind::Scale254, MoveFlags(2), 1.0, 1.5, 120.0);
    world
        .camera_system
        .system
        .set_camera_target_coefficient(0.25, 80.0);
    world.camera_system.system.set_halt(8, 0xff);
    assert!(world.camera_system.system.is_movement_waiting());
    let parked = world.camera_system.clone();
    world.script_environment_command(command(false, 0x80, 0))?;
    // InitBgCamera27AA20 clears all eight controllers and capture state.
    assert_eq!(world.camera_system.system, CameraSystem::default());
    assert!(!world.camera_system.system.is_movement_waiting());
    assert!(!world.camera_system.system.is_suspended());
    world.camera_system.system.run(&TickInput::default())?;
    // A repeated push does not replace the original retained object.
    world.script_environment_command(command(false, 0x80, 0))?;
    world.script_environment_command(command(true, 0x80, 0))?;
    assert_eq!(world.camera_system, parked);
    assert!(world.camera_system.system.is_movement_waiting());
    Ok(())
}

#[test]
fn environment_window_hide_and_halt_reaches_publication_and_native_run_owners() -> io::Result<()> {
    use crate::combat::presentation::{BattleDamageNumber, BattleDamageRequest, HeroHud};
    use lycoris_formats::paf;
    use std::sync::Arc;
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    for number in [8, 0xe] {
        world.battle_window_message(number, 1)?;
    }
    let mut layout = paf::Sequence {
        clock: 0.0,
        offset: [0; 2],
        primitives: vec![paf::Primitive::default(); 17],
        scratch_records: 0,
    }
    .snapshot();
    layout.duration = 100;
    let layout = Arc::new(layout);
    world.battle.presentation.hud = Some(HeroHud::new(layout.clone(), 1.0));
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
        layout,
        1.0,
    )?);
    let damage_before = world.battle.presentation.damage_windows[0]
        .live
        .as_ref()
        .unwrap()
        .window
        .clone();
    let hud_before = world
        .battle
        .presentation
        .hud
        .as_ref()
        .unwrap()
        .window
        .clone();
    world.script_environment_command(command(false, 0x100, 0x4000_0000))?;
    assert!(world.battle_hud_frames().is_empty());
    world.battle_window_message(8, 12)?;
    // The actual primitive and SceneAfter stages advance independently.
    world.run_battle_presentation_primitives(20.0)?;
    world.run_battle_presentation_windows(20.0)?;
    assert_eq!(
        world.battle.presentation.damage_windows[0]
            .live
            .as_ref()
            .unwrap()
            .window,
        damage_before
    );
    assert!(world.battle.presentation.retiring_huds[0].exit_requested);
    assert!(!world.battle.presentation.retiring_huds[0].exiting);
    assert!(world.battle_hud_frames().is_empty());
    // BaseRun317690 stops the body, not global CPrimAnim handles. Damage's
    // SetHalt3E4700 explicitly halts those handles; HUD does not do so.
    assert_ne!(
        world.battle.presentation.retiring_huds[0].window,
        hud_before
    );
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    let mut expected = None;
    for _ in 0..2 {
        // Minimal qualified carrier for the deferred Hero exit member0x54.
        let mut bytes = b"Kods".to_vec();
        bytes.extend_from_slice(&0x55u32.to_le_bytes());
        bytes.extend_from_slice(&vec![0; 0x55 * 4]);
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
        )?;
        world.script_environment_command(command(true, 0x100, 0))?;
        assert_eq!(world.battle_hud_frames().len(), 1);
        assert_eq!(world.battle_window_message(8, 13)? & 3, 1);
        assert_eq!(world.battle_window_message(0xe, 13)? & 3, 1);
        world.run_battle_presentation_primitives(3.0)?;
        world.run_battle_presentation_windows(3.0)?;
        let damage = &world.battle.presentation.damage_windows[0]
            .live
            .as_ref()
            .unwrap()
            .window;
        assert_ne!(damage, &damage_before);
        let hud = &world.battle.presentation.retiring_huds[0];
        assert!(!hud.exit_requested);
        assert!(hud.exiting);
        assert!(hud.window.contains(0x54));
        let digest = world.seeded_digest("window-resume".to_owned());
        if let Some(previous) = &expected {
            assert_eq!(previous, &digest);
        } else {
            expected = Some(digest);
        }
        checkpoint.restore(&mut world)?;
    }
    Ok(())
}
