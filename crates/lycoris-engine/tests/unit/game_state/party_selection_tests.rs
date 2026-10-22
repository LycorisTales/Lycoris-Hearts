use super::*;

#[test]
fn normal_field_step0_consumes_native_mode_bit_and_replaces_saved_flag_zero() -> io::Result<()> {
    for (byte, expected) in [(0xA0, false), (0xA1, true)] {
        let mut state = PersistentGameState::blank()?;
        state.config.bytes[2] = byte;
        state.set_config_event_flag(0, !expected);
        state.set_config_event_flag(99, true);
        state.config.set_field_map_and_stand(328, 0);
        state.config.set_hero_position([19.0, 0.0, 275.0, 1.0]);
        state.enter_normal_field_step0();
        assert_eq!(state.flags.get(0), expected);
        assert_eq!(state.config.flags().get(0), expected);
        assert_eq!(state.config.bytes[2], 0xA0);
        assert!(state.flags.get(99));
        assert_eq!(state.config.field_map_and_stand(), (328, 0));
        assert_eq!(state.config.hero_position()[0], 19.0f32.to_bits());
    }
    Ok(())
}
