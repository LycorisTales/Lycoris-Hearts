use lycoris_engine::defaults::ScriptDefaults;
use lycoris_formats::evd::Instruction;

#[test]
fn default_targets_preserve_gates_and_fixed_width_names() -> std::io::Result<()> {
    let mut state = ScriptDefaults {
        status: 0,
        character: 0,
        variant: 0,
        object_name: [1; 16],
    };
    let mut bytes = 0xff030123u32.to_le_bytes().to_vec();
    bytes.extend_from_slice(b"abcdefghijklmnop");
    let mut command = Instruction {
        offset: 12,
        header: 0x00030515,
        operands: &bytes,
    };
    state.command_15(&command, false, |_| unreachable!())?;
    assert_eq!(state.character, 0);
    state.command_15(&command, true, |_| unreachable!())?;
    assert_eq!((state.character, state.variant), (0x123, 3));
    assert_eq!(state.object_name, *b"abcdefghijklmnop");
    assert_eq!(state.status, 128);
    state.status = 2;
    state.command_15(&command, true, |_| unreachable!())?; // unchanged character allowed
    state.character = 9;
    state.object_name = [0; 16];
    // USA SetDefaultCharacter 2C69A0 ignores a mode-2/4 change and the name
    // half still runs (2CC128).
    state.command_15(&command, true, |_| unreachable!())?;
    assert_eq!(state.character, 9);
    assert_eq!(state.object_name, *b"abcdefghijklmnop");
    state.status = 0x40;
    command.header = 0x00810115;
    state.command_15(&command, false, |id| {
        assert_eq!(id, 0xff030123u32 as i32);
        Ok(0x40007)
    })?;
    assert_eq!((state.character, state.variant), (7, 4));
    command.header = 0x00020115;
    command.operands = &[0; 4];
    state.command_15(&command, false, |_| unreachable!())?;
    assert_eq!(state.object_name, [0; 16]);
    assert_eq!(state.status, 0x40);
    command.operands = b"abc\0";
    state.command_15(&command, false, |_| unreachable!())?;
    assert_eq!(&state.object_name[..4], b"abc\0");
    command.operands = b"abcd";
    assert!(
        state
            .command_15(&command, false, |_| unreachable!())
            .is_err()
    );
    Ok(())
}
