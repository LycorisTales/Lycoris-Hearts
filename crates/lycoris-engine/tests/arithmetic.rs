use lycoris_engine::{
    arithmetic::command_14,
    event_values::{EventValues, ScriptValues},
    flags::EventFlags,
};
use lycoris_formats::evd::Instruction;

#[test]
fn arithmetic_preserves_signed_edges_flag_packing_and_read_side_effects() -> std::io::Result<()> {
    let mut flags = EventFlags::from_words([0; 256]);
    let mut values = EventValues { global: [0; 256] };
    let mut slot = ScriptValues {
        local: [0; 10],
        mode: 0,
    };
    for (op, left, right, expected) in [
        (0, 1, 9, 9),
        (1, u32::MAX, 1, 0),
        (2, 0, 1, u32::MAX),
        (3, 0x80000000, 2, 0),
        (4, 0x80000000, u32::MAX, 0x80000000),
        (4, 5, 0, 0),
        (5, (-7i32) as u32, 3, u32::MAX),
        (5, 1, 0, 0),
        (6, 3, 5, 1),
        (7, 3, 5, 7),
    ] {
        values.global[1] = left;
        let bytes: Vec<_> = [0xf10 | op, 1, right]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        command_14(
            &Instruction {
                offset: 12,
                header: 0x314,
                operands: &bytes,
            },
            &mut flags,
            &mut values,
            &mut slot,
            || unreachable!(),
        )?;
        assert_eq!(values.global[1], expected);
    }
    flags.set(32, true);
    let bytes: Vec<_> = [0x10u32, 1009, 32 << 16]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    command_14(
        &Instruction {
            offset: 12,
            header: 0x314,
            operands: &bytes,
        },
        &mut flags,
        &mut values,
        &mut slot,
        || unreachable!(),
    )?;
    assert_eq!(slot.local[9], 1); // bit32 wraps to bit0 on the read.
    let bytes: Vec<_> = [0xf10u32, 0, 99]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let mut calls = 0;
    command_14(
        &Instruction {
            offset: 12,
            header: 0x314,
            operands: &bytes,
        },
        &mut flags,
        &mut values,
        &mut slot,
        || {
            calls += 1;
            Ok(123)
        },
    )?;
    assert_eq!(calls, 1);
    assert_eq!(values.global[0], 99);
    Ok(())
}
