use super::*;

#[test]
fn normal_field_step0_consumes_the_mode_bit_and_replaces_saved_flag_zero() -> io::Result<()> {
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

/// The warp location code and script global 35 are one word: a sync from the
/// live globals keeps a stored code only when the interpreter carries it.
#[test]
fn the_warp_location_code_is_script_global_35() -> io::Result<()> {
    let mut state = PersistentGameState::blank()?;
    let flags = state.flags.clone();
    let mut live = state.global_values;
    live[WARP_LOCATION_GLOBAL] = 2038;
    state.update_script_domains(&flags, live);
    assert_eq!(state.config.warp_location_code(), 2038);

    state.set_warp_location_code(2042);
    assert_eq!(state.config.warp_location_code(), 2042);
    assert_eq!(state.global_values[WARP_LOCATION_GLOBAL], 2042);

    // A stale interpreter writes its old global back over the code.
    state.update_script_domains(&flags, live);
    assert_eq!(state.config.warp_location_code(), 2038);

    live[WARP_LOCATION_GLOBAL] = 2042;
    state.update_script_domains(&flags, live);
    assert_eq!(state.config.warp_location_code(), 2042);
    Ok(())
}

#[test]
fn lottery_events_survive_publication_and_reuse_live_writes() -> io::Result<()> {
    let mut state = PersistentGameState::blank()?;
    let mut live = state.global_values;
    live[91] = 4;
    live[92] = i32::MAX as u32;
    state.increment_lottery_counters(Some(&mut live), true, false);
    state.increment_lottery_counters(Some(&mut live), false, true);
    state.update_script_domains(&state.flags.clone(), live);
    assert_eq!(&state.config.global_values()[91..93], &[5, i32::MAX as u32]);
    state.increment_lottery_counters(None, true, false);
    assert_eq!(state.global_values[91], 6);
    assert_eq!(state.config.global_values()[91], 6);
    Ok(())
}

#[test]
fn selection_reflects_empty_active_rows_and_clock_keeps_map_byte() -> io::Result<()> {
    let mut config = ConfigState::cleared()?;
    config.set_party([1, 62, 215, 230, 9]);
    config.reflect_party_selection([1, 62, 215, 0, 0]);
    assert_eq!(config.party_words(), [1, 62, 215, 1 << 16, 9]);
    config.add_party(3, false);
    assert_eq!(config.party_words()[3], (1 << 16) | 3);
    config.set_target_time(0, 1, 77);
    config.set_clock_target(6, 55);
    assert_eq!(config.target_time(), [6, 55, 77]);
    Ok(())
}
