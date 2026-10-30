use super::*;

fn command(opcode: u8, argument: u8, operands: &[u32]) -> DecodedCommand {
    DecodedCommand {
        offset: 0,
        header: u32::from(opcode) | (u32::from(argument) << 16),
        opcode,
        argument,
        operand_count: operands.len() as u8,
        keep_going: false,
        operands: operands.to_vec(),
    }
}

#[test]
fn native_noop_classification_is_form_specific() {
    for command in [
        command(0x0d, 4, &[]),
        command(0x1e, 0x81, &[]),
        command(0x4c, 0, &[1]),
        command(0x0f, 0, &[]),
        command(0x2e, 0, &[]),
        command(0xa1, 0, &[]),
        command(0xc2, 0, &[]),
        command(0xff, 0, &[]),
        command(0x77, 0, &[]),    // unnamed native default
        command(0x18, 1, &[400]), // AddParty 2773DC refuses >=305
    ] {
        assert!(known_native_noop(&command), "{command:?}");
    }
    for command in [
        command(0x0d, 3, &[]),
        command(0x1e, 0x71, &[]),
        command(0x4c, 0, &[4]),
        command(0x79, 4, &[]),
        command(0x18, 0, &[0]),   // zero inherits the default (2C7AB0)
        command(0x18, 3, &[400]), // the active-bit loop 2CBB00 still writes
    ] {
        assert!(!known_native_noop(&command), "{command:?}");
    }
}

#[test]
fn actor_guard_requires_a_live_resolved_target() {
    let mut world = crate::world::World::new(
        lycoris_core::GameBuild::Usa,
        crate::world::PlaybackPolicy::default(),
    );
    let main_speed = command(0x24, 1, &[7, 6, 0x3f80_0000, 0x4000_0000]);
    assert_eq!(command_gap_in_world(&main_speed, &world, (0, 0)), None);
    world.actors.create(7, 0, None, 0).unwrap();
    assert_eq!(
        command_gap_in_world(&main_speed, &world, (0, 0)).map(|gap| gap.0),
        None
    );
    let move_special = command(0x2a, 0x50, &[]);
    assert_eq!(
        command_gap_in_world(&move_special, &world, (7, 0)).map(|gap| gap.0),
        None
    );
    let other = command(0x24, 1, &[8, 1, 0x3f80_0000]);
    assert_eq!(command_gap_in_world(&other, &world, (0, 0)), None);
    let abstract_target = command(0x24, 1, &[9953, 1, 0x3f80_0000]);
    assert_eq!(command_gap_in_world(&abstract_target, &world, (0, 0)), None);
    let sub_speed = command(0x24, 0x40, &[1, 0x3f80_0000]);
    assert_eq!(command_gap_in_world(&sub_speed, &world, (7, 0)), None);
    let person_entry = command(0x41, 0, &[]);
    assert_eq!(command_gap_in_world(&person_entry, &world, (0, 0)), None);
    world.persons.initialized = true;
    assert_eq!(command_gap_in_world(&person_entry, &world, (0, 0)), None);
}
