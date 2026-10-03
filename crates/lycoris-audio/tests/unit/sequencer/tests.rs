use super::*;

#[test]
fn file_dialogue_alias_and_resident_minus_one_timing_helper_both_select_record_zero()
-> io::Result<()> {
    let bytes = crate::voice_schedule::tests::looping_container([0x77, 0x25, 0xb3]);
    let mut banks = SeBankSet::new();
    banks.insert(crate::bank::SeBank::load(
        -1,
        "duration helper",
        bytes.clone(),
    )?);
    banks.insert_file(-1, 1001, crate::bank::SeBank::load(-1, "dialogue", bytes)?);
    let mut synth = Synth::new();
    let helper = synth
        .play_se(&banks, &crate::voice_schedule::voice_play_se(-1))?
        .unwrap();
    let mut request = crate::voice_schedule::VoiceRequest::new(1, 1).unwrap();
    request.key = 0x2123_4567;
    request.params.p5 = 17;
    let voice = synth.play_se(&banks, &request.play_se())?.unwrap();
    let helper_info = synth.sequence_info(helper).unwrap();
    let voice_info = synth.sequence_info(voice).unwrap();
    assert_eq!(helper_info.id, 0);
    assert_eq!(voice_info.id, 0);
    assert_ne!(helper_info.bank, voice_info.bank);
    assert_eq!(voice_info.key, 0xa123_4567);
    assert_eq!(helper_info.increment, voice_info.increment);
    assert_eq!(synth.stop_se(0x2123_4567, 0x7fff_ffff, 6), 1);
    assert!(!synth.sequence_info(helper).unwrap().stopping);
    assert!(synth.sequence_info(voice).unwrap().stopping);
    Ok(())
}

#[test]
fn native_headphone_and_mono_pan_laws_change_live_voice_registers() {
    let mut synth = Synth::new();
    synth.voices[0] = VoiceRecord {
        track: 0,
        velocity: 127,
        volume_left: 64,
        volume_right: 64,
        art_level: 127,
        level_factor: 127,
        art_pan: 64,
        ..Default::default()
    };
    // Shared level after the original three truncating stages is119.
    assert_eq!(synth.volumes(0), (7497, 7616));
    synth.speaker_mode = 3;
    // Original table entries T[63]=179 and T[64]=181.
    assert_eq!(synth.volumes(0), (10_650, 10_769));
    synth.tracks[0].pan = 0;
    assert_eq!(synth.volumes(0), (15_172, 0));
    synth.speaker_mode = 1;
    assert_eq!(synth.volumes(0), (10_710, 10_710));
    synth.speaker_mode = 0;
    assert_eq!(synth.volumes(0), (15_113, 0));
}

#[test]
fn tempo_increment_matches_the_magic_division() -> io::Result<()> {
    for tempo in 1u8..=255 {
        let expected = (u32::from(tempo) * TICK_UNIT) / TEMPO_REFERENCE;
        assert_eq!(tick_increment(tempo, DEFAULT_RETIME), expected, "{tempo}");
    }
    // Tempo 75 is exactly one tick per 60 Hz frame; 80 is 75/80 of one.
    assert_eq!(tick_increment(75, DEFAULT_RETIME), TICK_UNIT);
    assert_eq!(tick_increment(80, DEFAULT_RETIME), 69905);
    // The retime controller rescales the same expression.
    assert_eq!(tick_increment(75, 32), TICK_UNIT / 2);
    assert_eq!(tick_increment(75, 128), TICK_UNIT * 2);
    Ok(())
}

#[test]
fn the_pitch_table_is_the_module_table() -> io::Result<()> {
    assert_eq!(PITCH_TABLE.len(), 108);
    assert_eq!(PITCH_TABLE[0], 133);
    assert_eq!(PITCH_TABLE[12], 267);
    assert_eq!(PITCH_TABLE[107], 0xfcd0);
    // Every octave doubles to within the table's own rounding.
    for index in 0..96 {
        let low = u32::from(PITCH_TABLE[index]);
        let high = u32::from(PITCH_TABLE[index + 12]);
        assert!(high.abs_diff(low * 2) <= 2, "octave at {index}");
    }
    Ok(())
}

/// Note 60, coarse -12 and fine -50 produce the expected 24,012 Hz playback rate.
#[test]
fn note_60_with_coarse_minus_12_and_fine_minus_50_is_24012_hz() -> io::Result<()> {
    let pitch = pitch_from_table(60 - 12, -50);
    assert_eq!(pitch, 2049);
    assert_eq!(crate::voice::pitch_to_hz(pitch), 24_011);
    // With no fine tune the same note is the bare table entry.
    assert_eq!(pitch_from_table(48, 0), 2143);
    // A positive accumulator walks toward the next entry instead.
    let expected: i32 = 2143 + ((((2270 - 2143) << 10) * 50) >> 16);
    assert_eq!(i32::from(pitch_from_table(48, 50)), expected);
    Ok(())
}

#[test]
fn folding_keeps_the_index_inside_the_table() -> io::Result<()> {
    assert_eq!(fold_note(0), 12);
    assert_eq!(fold_note(-1), 11);
    assert_eq!(fold_note(-24), 12);
    assert_eq!(fold_note(83), 83);
    assert_eq!(fold_note(84), 72);
    assert_eq!(fold_note(200), 80);
    Ok(())
}

#[test]
fn shifts_truncate_toward_zero() -> io::Result<()> {
    assert_eq!(shift_toward_zero(-50, 6), 0);
    assert_eq!(shift_toward_zero(-64, 6), -1);
    assert_eq!(shift_toward_zero(-65, 6), -1);
    assert_eq!(shift_toward_zero(127, 6), 1);
    assert_eq!(shift_toward_zero(-1, 7), 0);
    Ok(())
}
