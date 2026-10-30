use super::*;

#[test]
fn native_helper_display_gate_preserves_sprite_and_animation_state() -> io::Result<()> {
    let mut state = State::default();
    state.sprites[1][0] = Sprite {
        attribute: 0,
        size: [4, 4],
        ..Sprite::default()
    };
    state.moves.push(Move {
        order: 0,
        group: 1,
        slot: 0,
        kind: 8,
        property: Property::Position(0),
        parameter: 0x4000,
        duration: 4.0,
        time: 0.0,
        starts: [0.0; 4],
        ends: [8.0; 4],
        quantization: 1,
        repeat: 0,
        finished: false,
    });
    assert_eq!(state.published().len(), 1);
    let mut visible_digest = Vec::new();
    state.fold_digest(|word| visible_digest.push(word));
    state.set_helper_display(1, false);
    let hidden = state.clone();
    assert!(state.published().is_empty());
    assert_eq!(state.sprites[1][0].attribute, 0);
    state.run(1.0)?;
    assert_eq!(state.active_moves(), 1);
    // Native Run samples the current clock before adding sync. A hidden
    // helper advances that clock just like a displayed one.
    assert_eq!(state.sprites[1][0].position[0], 0);
    assert_eq!(state.moves[0].time, 1.0);
    state.run(1.0)?;
    assert_eq!(state.sprites[1][0].position[0], 2);
    assert_eq!(state.moves[0].time, 2.0);
    state = hidden;
    assert_eq!(state.helper_display(1), Some(false));
    let mut hidden_digest = Vec::new();
    state.fold_digest(|word| hidden_digest.push(word));
    assert_ne!(hidden_digest, visible_digest);
    state.set_helper_display(1, true);
    assert_eq!(state.published().len(), 1);
    assert_eq!(state.sprites[1][0].attribute, 0);
    assert_eq!(state.active_moves(), 1);
    state.set_helper_display(GROUP_COUNT, false);
    assert_eq!(state.helper_display(GROUP_COUNT), None);
    Ok(())
}

fn command(opcode: u8, argument: u8, operands: &[u32]) -> DecodedCommand {
    DecodedCommand {
        offset: 0,
        header: u32::from(opcode) | ((operands.len() as u32) << 8) | (u32::from(argument) << 16),
        opcode,
        argument,
        operand_count: operands.len() as u8,
        keep_going: false,
        operands: operands.to_vec(),
    }
}

fn move_words(parameter: u32, duration: f32, delta: f32, last: u32) -> [u32; 4] {
    [parameter << 16, duration.to_bits(), delta.to_bits(), last]
}

#[test]
fn move_boundary_modes_repeats_and_lanes_follow_cprimanim_run() -> io::Result<()> {
    let mut state = State::default();
    // Wrap mode with one repeat left returns -1 at its first boundary, so
    // the manager deletes it before the end key is sampled.
    state.command(&command(
        0x6a,
        0x20,
        &move_words(0x4000, 2.0, 10.0, 0x1_0001),
    ))?;
    state.run(1.0)?;
    state.run(1.0)?;
    assert_eq!(state.sprites[0][0].position[0], 5);
    assert_eq!(state.active_moves(), 0);
    // Mode 3 keeps clocking past the keys and holds the end value.
    state.command(&command(
        0x6a,
        0x20,
        &move_words(0xc000, 2.0, 10.0, 0xffff_0001),
    ))?;
    // A zero quantum keeps an integer lane at its time-zero origin.
    state.command(&command(0x6a, 0x20, &move_words(0x4001, 1.0, 10.0, 0)))?;
    // Hermite lanes ease with zero tangents; reverse starts at duration - 1.
    state.command(&command(0x6a, 0x31, &move_words(0x5000, 4.0, 1.0, 1)))?;
    state.command(&command(0x6a, 0x41, &move_words(0x6000, 4.0, 8.0, 1)))?;
    state.run(1.0)?;
    assert_eq!(state.sprites[1][0].rotation, 6.0);
    for _ in 0..3 {
        state.run(1.0)?;
    }
    assert_eq!(state.sprites[0][0].position, [15, 0]);
    // h00(0.75) * 1 + h01(0.75) * 2; a linear lane would give 1.75.
    assert_eq!(state.sprites[1][0].scale[0], 1.84375);
    assert_eq!(state.sprites[1][0].rotation, 0.0);
    assert_eq!(state.active_moves(), 2);
    Ok(())
}

#[test]
fn oversized_sprite_slots_alias_later_groups_and_helper_four_is_helper_zero() -> io::Result<()> {
    let mut state = State::default();
    assert_eq!(state.helper_pages, [5, 6, 7]);
    // Command62 group 0 slot 51 is sprite (1, 1); flag 2 writes the depth.
    state.command(&command(0x62, 0, &[0x3300_0002, 77, 0]))?;
    assert_eq!(state.sprites[1][1].depth, 77);
    assert_eq!(
        state
            .command(&command(0x62, 2, &[0x3200_0002, 77, 0]))
            .err()
            .map(|error| error.kind()),
        Some(io::ErrorKind::Unsupported)
    );
    assert_eq!(helper(4)?, 0);
    assert!(helper(3).is_err());
    Ok(())
}

#[test]
fn helper_five_rewrites_sprite_zero_gif_descriptors_eight_and_nine() -> io::Result<()> {
    // Command_69 2D79EC stores arg>>3 at sprite (0,0)'s packet +0xC, the
    // REGS byte of descriptors 8 (vertex 1's XYZ) and 9 (vertex 2's RGBAQ).
    let mut state = State::default();
    state.command(&command(0x62, 0, &[0x0000_0041, 0, 0x0010_0010, 0]))?;
    let draw = |state: &State, x: i32| state.published()[0].packet_draw(x, false);
    assert_eq!(draw(&state, 0)?, PacketDraw::Strip);
    // Descriptor 8 = UV: vertex 1 never queues, leaving triangle v0 v2 v3.
    state.command_with_assets(
        &command(0x69, (0x13 << 3) | 5, &[]),
        &mut crate::world::NoAssets,
    )?;
    assert_eq!(state.published()[0].packet_descriptors, Some(0x13));
    assert_eq!(draw(&state, 0)?, PacketDraw::WithoutVertex1);
    // Descriptor 8 = PRIM takes vertex 1's GS X: 36 * 14.4 + 0.5 is 0x206,
    // a context-2 SPRITE of v2 and v3.
    state.store_packet_descriptors(0x10)?;
    assert_eq!(draw(&state, 36)?, PacketDraw::Sprite { prim: 0x206 });
    // Descriptor 9 = PRIM takes v2's colour: 0x80808080 is an AA1 point.
    state.store_packet_descriptors(0x05)?;
    assert!(draw(&state, 0).is_err());
    state.command(&command(0x62, 0, &[0x0000_0080, 0x0000_0203, 0]))?;
    assert_eq!(draw(&state, 0)?, PacketDraw::Nothing);
    // Descriptors 6..9 reach TEX0/CLAMP, the GS drawing environment.
    assert!(state.store_packet_descriptors(0x17).is_err());
    assert_eq!(state.published()[0].packet_descriptors, Some(0x05));
    Ok(())
}
