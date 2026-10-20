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
    Ok(())
}

#[test]
fn command_4d_reads_the_colour_rate_arm_the_two_shipped_events_play() -> io::Result<()> {
    // 500/4 tick 1861 and 516/2 tick 3, byte for byte out of the shipped
    // USA event scripts: a forty-frame and a six-hundred-frame ramp of the
    // background's programmable colour rate to black.
    let short = command_4d(&command(0x4d, 0x00, vec![0x0A, 40, 0, 0, 0]))?;
    assert_eq!(short.duration, 40.0);
    assert!(!short.stop);
    assert_eq!(short.name_mode, 0);
    assert_eq!(short.unowned_elements, 0);
    assert_eq!(
        short.colour,
        Some(BackgroundColourRateArm {
            // 0x0E with every conditional bit clear.
            flags: 0xE,
            // (0x0A >> 3) & 3.
            index: 1,
            from: None,
            to: [0.0; 3],
        })
    );
    let slow = command_4d(&command(0x4d, 0x00, vec![0x02, 600, 0, 0, 0]))?;
    assert_eq!(slow.duration, 600.0);
    assert_eq!(
        slow.colour.map(|arm| (arm.index, arm.to)),
        Some((0, [0.0; 3]))
    );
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
fn command_4d_stops_on_a_negative_rate_and_refuses_an_event_value_rate() {
    let stop = command_4d(&command(0x4d, 0x00, vec![0x02, 0xFFFF_FFFF, 0, 0, 0]));
    match stop {
        Ok(request) => {
            assert!(request.stop);
            assert_eq!(request.duration, -1.0);
        }
        Err(error) => panic!("a negative rate is the engine's stop arm: {error}"),
    }

    assert!(command_4d(&command(0x4d, 0x10, vec![0x02, 40, 0, 0, 0])).is_err());
}

#[test]
fn command_48_decodes_group_id_and_hidden_bit() -> io::Result<()> {
    assert_eq!(
        command_48(&command(0x48, 0x81, vec![0x1234_5605]))?,
        LandscapeVisibilityRequest {
            slot: 0,
            kind: 1,
            id: 5,
            hidden: true,
        }
    );
    Ok(())
}
