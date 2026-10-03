use super::{resolve_capture_character, resolve_capture_target};
use crate::{
    camera_runtime::CameraMode,
    commands::{DecodedCommand, request::RequestOrigin},
    world::{EventAssets, PlaybackPolicy, World},
};
use lycoris_core::GameBuild;
use std::io;

#[test]
fn capture_target_resolves_current_character_and_preserves_literals() {
    assert_eq!(resolve_capture_character(0x26AC, 1), 1);
    assert_eq!(resolve_capture_character(280, 1), 280);
    assert_eq!(resolve_capture_target((0, 0), (280, 3), 1), (280, 3));
    assert_eq!(resolve_capture_target((0, 0), (0x26AC, 0), 1), (1, 0));
    assert_eq!(resolve_capture_target((1146, 2), (280, 3), 1), (1146, 2));
}

struct NoScene;
impl EventAssets for NoScene {}

fn capture(world: &mut World, argument: u8, operands: &[u32]) -> io::Result<()> {
    world.camera_command(
        &mut NoScene,
        RequestOrigin {
            tick: 0,
            slot: 0,
            mode: 3,
            script: 1,
        },
        &DecodedCommand {
            offset: 0,
            header: 0,
            opcode: 0x55,
            argument,
            keep_going: false,
            operand_count: operands.len() as u8,
            operands: operands.to_vec(),
        },
    )
}

#[test]
fn capture_request_uses_script_defaults_and_zero_coefficient_clears_source() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.slot_defaults = (0x26AC, 0);
    // Source sand fall form: no explicit character, indefinite life and offset.
    capture(&mut world, 0, &[6, (-1.0f32).to_bits(), 0, 0, 0])?;
    assert_eq!(world.camera_system.capture_character, Some((1, 0)));
    assert!(world.camera_system.wants_capture_source());
    world.slot_defaults = (280, 3);
    capture(&mut world, 1, &[0, (-1.0f32).to_bits(), 0])?;
    assert_eq!(world.camera_system.capture_character, Some((280, 3)));
    capture(&mut world, 1, &[0, (-1.0f32).to_bits(), 0x0002_047a])?;
    assert_eq!(world.camera_system.capture_character, Some((1146, 2)));
    capture(&mut world, 0, &[0, 0])?;
    assert_eq!(world.camera_system.capture_character, None);
    assert_eq!(world.camera_system.system.capture().life_0c, 0.0);
    assert!(!world.camera_system.wants_capture_source());
    // Capture clearing does not change the separately selected camera mode.
    assert_eq!(world.camera_system.system.mode(), CameraMode::None);
    Ok(())
}
