use super::*;

#[test]
fn main_loop_coefficients_warp_quantization_and_alpha_cap_are_source_exact() -> io::Result<()> {
    let state = PersistenceState::ordinary_main_loop();
    let plan = state.compile(false, 0x61)?;
    assert!(plan.initialize);
    assert!(plan.sampling.linear);
    assert_eq!(plan.capture_alpha, 23);
    assert_eq!(plan.warp_xy, [-3, -14, 3, 0]);
    assert_eq!(plan.layers[0].rgba, 0x6680_8080);
    assert!(!state.compile(true, 0x61)?.initialize);
    assert_eq!(prepare_alpha(true, Some(1), 1.0).to_bits(), 0x3f7e_353f);
    assert_eq!(prepare_alpha(true, Some(3), 1.0), 1.0);
    assert_eq!(prepare_alpha(true, None, 1.0), 1.0);
    assert_eq!(prepare_alpha(false, Some(1), 1.0), 1.0);
    assert_eq!(prepare_alpha(true, Some(1), 0.25), 0.25);
    // MXL 0 ignores MMIN; otherwise LCM 1's K picks the filter, and a
    // positive K with a mipmapped MMIN reads inherited mip levels.
    assert!(!state.compile(true, 0x101)?.sampling.linear);
    assert!(state.compile(true, 0x25)?.sampling.linear);
    assert!(!state.compile(true, 0x1_0000_0025)?.sampling.linear);
    assert!(state.compile(true, 0x1_0000_0085).is_err());
    assert!(state.compile(true, 0x24).is_err());
    Ok(())
}

#[test]
fn layer_coefficient_recurrence_and_authored_alpha_or_survive_checkpoint() -> io::Result<()> {
    let mut state = PersistenceState::ordinary_main_loop();
    state.layer_count = 2;
    state.layer_rgba[0] = 0x8080_8080;
    let plan = state.compile(true, 0x61)?;
    assert_eq!(plan.layers[0].rgba >> 24, 128 | 85);
    assert_eq!(plan.layers[1].rgba >> 24, 51);
    assert_eq!(
        PersistenceState::from_words(&state.words())?.compile(true, 0x61)?,
        plan
    );
    Ok(())
}

#[test]
fn ninth_row_aliases_its_neighbours_and_any_coefficient_compiles() -> io::Result<()> {
    // USA2D7B98: row 8 lands on +D8, +FC and +11C; rows past thirteen
    // would write past the 0x130-byte object and stay refused.
    let mut words = vec![0x9000_0000];
    for row in 0..9u32 {
        words.extend([
            0x100 + row,
            (row as f32).to_bits(),
            ((row + 10) as f32).to_bits(),
        ]);
    }
    let mut state = PersistenceState::ordinary_main_loop();
    assert!(state.command(&words)?);
    assert_eq!(state.layer_count, 9);
    assert_eq!(state.image_coefficient_bits, 0x108);
    assert_eq!(state.layer_offsets[0], [0, 8f32.to_bits()]);
    assert_eq!(state.capture_coefficient_bits, 18f32.to_bits());
    let plan = PersistenceState::from_words(&state.words())?.compile(true, 0x61)?;
    assert_eq!(plan.layers[8].rgba, 0x108);
    assert_eq!(plan.layers[8].offset_xy, [128, 288]);
    let before = state;
    words[0] = 0xe000_0000;
    assert_eq!(
        state.command(&words).unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(state, before);
    let mut bright = PersistenceState::ordinary_main_loop();
    bright.image_coefficient_bits = 2f32.to_bits();
    assert_eq!(bright.compile(true, 0x61)?.layers[0].rgba, 0x0080_8080);
    Ok(())
}

#[test]
fn tenth_row_reads_its_y_from_the_dma_size_until_the_next_paint() -> io::Result<()> {
    // USA2D7CFC: row 9's y lands on +120, which PrepareForRendering208B48
    // replaces with its packet size (read as +0.0) once it has drawn.
    let mut words = vec![0xa000_0000];
    for row in 0..10u32 {
        words.extend([
            0x100 + row,
            (row as f32).to_bits(),
            ((row + 10) as f32).to_bits(),
        ]);
    }
    let mut state = PersistenceState::ordinary_main_loop();
    assert!(state.command(&words)?);
    assert_eq!(state.layer_offsets[0], [0x109, 8f32.to_bits()]);
    assert_eq!(state.layer_offsets[1][1], 9f32.to_bits());
    assert_eq!(state.tail_rows, [Some(19f32.to_bits()), None, None, None]);
    let plan = PersistenceState::from_words(&state.words())?.compile(true, 0x61)?;
    assert_eq!(plan.layers[9].offset_xy, [144, 304]);
    state.painted();
    assert_eq!(state.tail_rows, [None; TAIL_WORDS]);
    assert_eq!(state.compile(true, 0x61)?.layers[9].offset_xy, [144, 0]);
    Ok(())
}

#[test]
fn rows_past_ten_store_the_tail_and_refuse_only_its_paint() -> io::Result<()> {
    // Rows ten to twelve put their y on +124/+128/+12C; PrepareForRendering
    // dereferences +12C first (207458), so only an enabled paint refuses.
    let mut words = vec![0xd000_0001];
    for row in 0..13u32 {
        words.extend([row, 0, (row as f32).to_bits()]);
    }
    let mut state = PersistenceState::ordinary_main_loop();
    assert!(state.command(&words)?);
    assert!(!state.enabled);
    assert_eq!(
        state.tail_rows,
        [9f32, 10f32, 11f32, 12f32].map(|value| Some(value.to_bits()))
    );
    state.compile(true, 0x61)?;
    assert_eq!(PersistenceState::from_words(&state.words())?, state);
    state.enabled = true;
    assert_eq!(
        state.compile(true, 0x61).unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    Ok(())
}

#[test]
fn packed_xyz2_refuses_exactly_where_a_vertex_spills() -> io::Result<()> {
    // 208998..208A78: strip X runs 0x6E00+x..0x6E00+9216+x and Y
    // 0x7300+y..0x7300+6656+y; each must stay within 0..=0xFFFF.
    let mut state = PersistenceState::ordinary_main_loop();
    state.layer_offsets[0] = [(28159f32 / 16.0).to_bits(), (-1840f32).to_bits()];
    assert_eq!(
        state.compile(true, 0x61)?.layers[0].offset_xy,
        [28159, -29440]
    );
    state.layer_offsets[0][0] = 1760f32.to_bits();
    assert_eq!(
        state.compile(true, 0x61).unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    Ok(())
}

#[test]
fn a_restart_count_extends_the_descriptor_only_once_nonzero() -> io::Result<()> {
    // InitializePersist 2B5A40 restarts are counted for the +97 owner; the
    // MainLoop's own setup keeps the 38-word descriptor.
    let mut state = PersistenceState::ordinary_main_loop();
    assert_eq!(state.words().len(), STATE_WORDS);
    state.restarts = 2;
    assert_eq!(state.words().len(), STATE_WORDS + 2 * TAIL_WORDS + 1);
    assert_eq!(PersistenceState::from_words(&state.words())?, state);
    let mut zero = state.words();
    *zero.last_mut().unwrap() = 0;
    assert!(PersistenceState::from_words(&zero).is_err());
    Ok(())
}
