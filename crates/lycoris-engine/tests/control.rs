use lycoris_engine::{
    control::{command_02, value_condition},
    script::Cursor,
};
use lycoris_formats::evd::Instruction;

#[test]
fn signed_relative_branches_and_value_comparisons() -> std::io::Result<()> {
    let bytes = 0xfffffeu32.to_le_bytes();
    let mut cursor = Cursor(Some(16));
    assert_eq!(
        command_02(
            &Instruction {
                offset: 12,
                header: 0x102,
                operands: &bytes
            },
            &mut cursor,
            |_, _| unreachable!()
        )?,
        2
    );
    assert_eq!(cursor, Cursor(Some(12)));
    let bytes: Vec<_> = [0x02000479u32, 1009, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let command = Instruction {
        offset: 68,
        header: 0x302,
        operands: &bytes,
    };
    cursor = Cursor(Some(72));
    assert_eq!(
        command_02(&command, &mut cursor, |kind, operand| value_condition(
            kind,
            operand,
            |_| Ok(1)
        ))?,
        0
    );
    assert_eq!(cursor, Cursor(Some(72)));
    assert_eq!(
        command_02(&command, &mut cursor, |kind, operand| value_condition(
            kind,
            operand,
            |_| Ok(0)
        ))?,
        2
    );
    assert_eq!(cursor, Cursor(Some(4664)));
    for (code, expected) in [
        (0, false),
        (1, false),
        (2, false),
        (3, false),
        (4, true),
        (5, false),
        (6, true),
        (7, true),
    ] {
        let kind = 2 | ((code >> 2) << 7);
        let operand = 1u64 | (u64::from((code & 3) << 5) << 24);
        assert_eq!(value_condition(kind, operand, |_| Ok(u32::MAX))?, expected);
    }
    Ok(())
}

#[test]
fn short_count_branch_reads_its_condition_from_the_stream() -> std::io::Result<()> {
    // USA Command_02 loads the condition pair through the cursor (2CDCC0/C4)
    // whatever the count; the branch base follows the words it read.
    let payload: Vec<u8> = [0x0000_0102u32, 0x0200_0001, 1009, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let bare = Instruction {
        offset: 0,
        header: 0x102,
        operands: &payload[4..8],
    };
    let mut cursor = Cursor(Some(8));
    assert!(command_02(&bare, &mut cursor, |_, _| Ok(true)).is_err());
    let stream = lycoris_engine::commands::flow::stream_instruction(&bare, &payload, 3);
    assert_eq!(
        command_02(&stream, &mut cursor, |kind, operand| value_condition(
            kind,
            operand,
            |_| Ok(0)
        ))?,
        2
    );
    assert_eq!(cursor, Cursor(Some(20)));
    Ok(())
}
