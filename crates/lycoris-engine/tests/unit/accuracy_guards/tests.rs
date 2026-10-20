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
fn current_color_preset_requires_a_nonblack_prior_endpoint() {
    let mut world = crate::world::World::new(
        lycoris_core::GameBuild::Usa,
        crate::world::PlaybackPolicy::default(),
    );
    let preset = command(0x67, 0, &[0xf000_0001]);
    assert_eq!(command_gap(&preset), None);
    assert_eq!(command_gap_in_world(&preset, &world, (0, 0)), None);
    world
        .fade
        .replace(
            0,
            crate::fade::ColorFade::new(0, 0x8000_0000, 1.0, 0, 0).unwrap(),
        )
        .unwrap();
    assert_eq!(command_gap_in_world(&preset, &world, (0, 0)), None);
    world
        .fade
        .replace(
            0,
            crate::fade::ColorFade::new(0, 0x8000_1234, 1.0, 0, 0).unwrap(),
        )
        .unwrap();
    assert_eq!(
        command_gap_in_world(&preset, &world, (0, 0)).map(|gap| gap.0),
        Some("CB01")
    );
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
        command(0x77, 0, &[]), // unnamed native default
    ] {
        assert!(known_native_noop(&command), "{command:?}");
    }
    for command in [
        command(0x0d, 3, &[]),
        command(0x1e, 0x71, &[]),
        command(0x4c, 0, &[4]),
        command(0x79, 4, &[]),
    ] {
        assert!(!known_native_noop(&command), "{command:?}");
    }
}

#[test]
fn persistence_zero_control_uses_the_native_cursor_and_aa_still_requires_its_owner() {
    let mut world = crate::world::World::new(
        lycoris_core::GameBuild::Usa,
        crate::world::PlaybackPolicy::default(),
    );
    let noop = command(
        0x68,
        0x22,
        &[0, 0x3e4c_cccd, 0x43c8_0000, 0, 0xc248_0000, 0],
    );
    assert!(known_native_noop(&noop));
    assert_eq!(command_gap(&noop), None);
    assert_eq!(command_gap_in_world(&noop, &world, (0, 0)), None);
    let combined = command(0x68, 3, &[0.5f32.to_bits(), u32::MAX, 0]);
    assert!(!known_native_noop(&combined));
    assert_eq!(
        command_gap_in_world(&combined, &world, (0, 0)).map(|gap| gap.0),
        Some("CB10d")
    );
    world
        .global_visual
        .install_virtual_gs(crate::world::global_visual::ORDINARY_USA_VIRTUAL_GS)
        .unwrap();
    assert_eq!(command_gap_in_world(&combined, &world, (0, 0)), None);
    for active in [
        command(0x68, 2, &[0x100]),
        command(0x68, 3, &[0, 0, 0x100]),
        command(0x68, 2, &[]),
    ] {
        assert!(!known_native_noop(&active));
        assert_eq!(
            command_gap_in_world(&active, &world, (0, 0)).map(|gap| gap.0),
            Some("CB10d")
        );
    }
}

#[test]
fn implemented_and_native_noop_forms_are_not_blocked() {
    for command in [
        command(0x24, 0x40, &[1, 0x3f80_0000]), // sub-animation speed
        command(0x24, 0, &[0]),
        command(0x4c, 0, &[1]),
        command(0x1e, 0x81, &[]), // release slot >= 8
        command(0x79, 4, &[]),
        command(0x79, 5, &[0, 0, 0]),
        command(0x0d, 4, &[]),
        command(0x0f, 0, &[]),
        command(0x2e, 0, &[]),
        command(0xa1, 0, &[]),
        command(0xc2, 0, &[]),
        command(0xff, 0, &[]),
    ] {
        assert_eq!(command_gap(&command), None, "{command:?}");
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

#[test]
fn owned_fall_and_connect_commands_reach_their_stateful_consumers() {
    let mut world = crate::world::World::new(
        lycoris_core::GameBuild::Usa,
        crate::world::PlaybackPolicy::default(),
    );
    world.actors.create(7, 0, None, 0).unwrap();
    let id = world.actors.find(7, 0).unwrap();
    for attached in [false, true] {
        if attached {
            world
                .actors
                .get_mut(id)
                .unwrap()
                .attach_move_collision_classes()
                .unwrap();
        }
        for command in [
            command(0x2a, 0x70, &[1.0f32.to_bits(), 0, 3.0f32.to_bits(), 4]),
            command(
                0xa0,
                1,
                &[
                    5.0f32.to_bits(),
                    15.0f32.to_bits(),
                    50.0f32.to_bits(),
                    (-1.0f32).to_bits(),
                    (-1.0f32).to_bits(),
                ],
            ),
            command(0xa0, 4, &[]),
            command(0xa0, 5, &[15.0f32.to_bits()]),
        ] {
            assert_eq!(
                command_gap_in_world(&command, &world, (7, 0)),
                None,
                "ordered Fall consumer owns actual admission: {command:?}"
            );
        }
        assert_eq!(
            command_gap_in_world(&command(0x2a, 0x40, &[0]), &world, (7, 0)),
            None
        );
    }
}

#[test]
fn guard_exact_missing_forms() {
    for (command, finding) in [
        (command(0x47, 0x80, &[]), "CB04"),
        (command(0x4c, 0, &[4]), "CB10c"),
        (command(0x4d, 2, &[0x4000, 1]), "CB05"),
        (command(0x4d, 2, &[0x40, u32::MAX]), "CB05"),
        (command(0x4d, 0, &[0x40, 1]), "CB05"),
        (command(0x67, 0x20, &[1]), "CB06"),
        (command(0x79, 2, &[]), "MA02"),
        (command(0x7a, 0, &[]), "MA03"),
        (command(0x83, 0, &[]), "MA01"),
    ] {
        assert_eq!(command_gap(&command).map(|gap| gap.0), Some(finding));
    }
    // The shipped named plays: map 46/256's lamp, 708/7's ground grow and
    // 990/256's caption visibility (inline names, byte layouts as shipped).
    for word0 in [0x4000_0040, 0xc60, 0x4002_0000, 0x2] {
        assert_eq!(command_gap(&command(0x4d, 2, &[word0, 200])), None);
    }
}
