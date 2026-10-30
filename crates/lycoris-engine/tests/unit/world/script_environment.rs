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
    // InitBgCamera27AA20 clears all eight controllers and capture state. It
    // news a CCamera, whose +0x210 is the constructor's 0 (1B5364), so the
    // view is the camera's own posture until a SetCameraTarget.
    let mut fresh = CameraSystem::default();
    fresh.set_camera_look(crate::camera_runtime::CameraLook::Posture);
    assert_eq!(world.camera_system.system, fresh);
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
