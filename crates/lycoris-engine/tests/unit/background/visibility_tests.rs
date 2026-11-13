use super::*;
use crate::commands::DecodedCommand;

fn command(opcode: u8, argument: u8, operands: Vec<u32>) -> DecodedCommand {
    DecodedCommand {
        offset: 0,
        header: u32::from(opcode) | (u32::from(argument) << 16),
        opcode,
        argument,
        operand_count: operands.len() as u8,
        keep_going: false,
        operands,
    }
}

#[test]
fn command_47_keeps_overlapping_writes_in_stream_order() -> io::Result<()> {
    let mut state = BackgroundVisibility::default();
    let broad = command(0x47, 0x43, vec![u32::from_le_bytes(*b"EVA_")]);
    let narrow = command(0x47, 0x42, vec![u32::from_le_bytes(*b"EVA_")]);
    state.push(command_47(&broad, None)?, 8)?;
    state.push(command_47(&narrow, None)?, 8)?;
    assert_eq!(state.ops().len(), 2);
    assert_eq!(state.resolved(0, b"EVA_DOOR"), Some(1.0));

    // The shipped `arg 0x53` form (events 414/1, 502/3, 508/1): hide the named
    // object and disable its light shadow (0, name). The name compare is exact
    // over 16 bytes, and a name stops at the first light it matches.
    let shadow = command_47(
        &command(0x47, 0x53, vec![u32::from_le_bytes(*b"Lt01"), 0]),
        None,
    )?;
    assert_eq!(shadow.light_shadow_mode, Some(0));
    let request = LightShadowRequest {
        value: 0,
        name: shadow.name,
        name_len: shadow.name_len,
    };
    let names: [&[u8]; 4] = [b"Lt010", b"Lt01", b"Lt01\0junk", b"Lt02"];
    let mut casts = [true; 4];
    request.apply(names.iter().copied().zip(casts.iter_mut()));
    assert_eq!(casts, [true, false, true, true]);
    // A null name (the unnamed arm) walks every light.
    let all = LightShadowRequest {
        value: 1,
        name: [0; VISIBILITY_NAME_BYTES],
        name_len: 0,
    };
    all.apply(names.iter().copied().zip(casts.iter_mut()));
    assert_eq!(casts, [true; 4]);
    state.push_light_shadow(request, 8)?;
    assert_eq!(state.light_shadows(), &[request]);
    Ok(())
}

#[test]
fn command_4d_takes_an_explicit_start_vector_and_reports_the_other_elements() -> io::Result<()> {
    let word0 = u32::from_le_bytes([0x43, 0x00, 0x02, 0x00]);
    let request = command_4d(&command(
        0x4d,
        0x00,
        vec![
            word0,
            12,
            1.0f32.to_bits(),
            1.0f32.to_bits(),
            1.0f32.to_bits(),
            0.5f32.to_bits(),
            0.25f32.to_bits(),
            0.125f32.to_bits(),
            0.75f32.to_bits(),
            0.0f32.to_bits(),
        ],
    ))?;
    let arm = request.colour.ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "the colour arm was not decoded")
    })?;
    assert_eq!(arm.from, Some([1.0; 3]));
    assert_eq!(arm.to, [0.5, 0.25, 0.125]);
    assert_eq!(arm.flags & 1, 0);
    // transparency (bit 0) and visibility (bit 3) reported, not run on the
    // unnamed path; each reads its target after the colour arm, with the
    // absent start as -1.0.
    assert_eq!(request.unowned_elements, 0b1001);
    assert_eq!(
        request.transparency,
        Some(BackgroundScalarRateArm {
            flags: 0,
            index: 0,
            from: -1.0,
            to: 0.75,
        })
    );
    assert_eq!(
        request.visibility.map(|arm| (arm.from, arm.to)),
        Some((-1.0, 0.0))
    );
    assert_eq!(request.scale, None);
    assert_eq!(request.palette_morph, None);
    Ok(())
}

#[test]
fn command_4d_stop_reads_no_elements_and_selects_by_the_start_bits() -> io::Result<()> {
    // Colour index 2 (byte 0 bits 3..4), transparency, scale and visibility.
    let word0 = u32::from_le_bytes([0x01 | 0x10 | 0x20 | 0x02, 0x04, 0x01, 0x00]);
    let request = command_4d(&command(0x4d, 0x00, vec![word0, (-1i32) as u32]))?;
    assert!(request.stop);
    assert_eq!(
        request.colour, None,
        "the stop arm reads no element operand"
    );
    assert_eq!(
        request.stop_elements,
        Some(BackgroundAutoRateStop {
            colour: Some(Some(2)),
            transparency: Some(None),
            scale: true,
            palette_morph: false,
            visibility: true,
        })
    );
    // Argument bit 4 takes the rate from the resolved event value.
    let event = command(0x4d, 0x10, vec![0x01, 5]);
    assert!(command_4d(&event).is_err());
    let request = command_4d_with_event_value(&event, Some((-3i32) as u32))?;
    assert_eq!(
        request.stop_elements.map(|stop| stop.colour),
        Some(Some(None))
    );
    Ok(())
}

#[test]
fn command_49_sets_one_group_origin_and_keeps_the_last_writer() -> io::Result<()> {
    let words = |id: u32, position: [f32; 3]| {
        let mut words = vec![id];
        words.extend(position.map(f32::to_bits));
        words
    };
    let first = command_49(&command(0x49, 0x02, words(0x0305, [1.0, 2.0, 3.0])))?;
    assert_eq!((first.slot, first.kind, first.id), (0, 2, 5));
    assert_eq!(first.position(), [1.0, 2.0, 3.0]);
    let mut table = LandscapeVisibility::default();
    table.push_position(first, 8)?;
    table.push_position(
        command_49(&command(0x49, 0x02, words(5, [4.0, 5.0, 6.0])))?,
        8,
    )?;
    assert_eq!(table.positions().len(), 1);
    assert_eq!(table.positions()[0].position(), [4.0, 5.0, 6.0]);
    table.clear();
    assert!(table.positions().is_empty());
    assert!(command_49(&command(0x49, 0, vec![1, 0])).is_err());
    Ok(())
}

/// Command 0x4e selector 0 reads object flag bit 0. The no-render flag reaches
/// categories 0/2/3 except types 0x17/0x0A; the background zone change every
/// "Zone" object, showing those whose digits before '_' name the zone. The
/// later of the two writers holds.
#[test]
fn zone_and_display_writes_order_an_objects_no_render_bit() {
    let mut state = BackgroundVisibility::default();
    assert!(!state.object_no_render(0, b"Zone12_a", 0, 1));
    state.change_zone(0, 2);
    assert_eq!(state.zone(0), 2);
    assert!(!state.object_no_render(0, b"Zone12_a", 0, 1));
    assert!(state.object_no_render(0, b"Zone3_2", 0, 1));
    assert!(!state.object_no_render(0, b"Floor", 0, 1));
    state.set_display(0, false);
    assert!(state.object_no_render(0, b"Zone12_a", 0, 1));
    assert!(!state.object_no_render(0, b"Zone12_a", 1, 1));
    assert!(!state.object_no_render(0, b"Light", 0, 0x0a));
    state.change_zone(0, 3);
    assert!(!state.object_no_render(0, b"Zone3_2", 0, 1));
    assert!(state.object_no_render(0, b"Floor", 0, 1));
    assert_eq!(state.zone_hidden(0, b"Zone12_a"), Some(true));
    state.clear();
    assert_eq!(state.zone(0), 0);
}
