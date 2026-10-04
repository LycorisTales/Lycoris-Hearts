use super::*;

const WORK_COUNTS: [u32; 10] = [2, 1240, 1000, 2312, 3580, 5564, 7896, 12296, 12296, 1920];
// Numerical source facts from the actual USA libsd row4C14/parameters4C18.
// Production profiles must pass the full IRX identity; this is only a fixture.
const HALL: [u16; 32] = [
    0x01a5, 0x0139, 0x6000, 0x5000, 0x4c00, 0xb800, 0xbc00, 0xc000, 0x6000, 0x5c00, 0x15ba, 0x11bb,
    0x14c2, 0x10bd, 0x11bc, 0x0dc1, 0x11c0, 0x0dc3, 0x0dc0, 0x09c1, 0x0bc4, 0x07c1, 0x0a00, 0x06cd,
    0x09c2, 0x05c1, 0x05c0, 0x041a, 0x0274, 0x013a, 0x8000, 0x8000,
];
const ECHO: [u16; 32] = [
    0x0003, 0x0003, 0x7fff, 0x7fff, 0x0000, 0x0000, 0x0000, 0x8100, 0x0000, 0x0000, 0x1ffd, 0x0ffd,
    0x1009, 0x0009, 0x0000, 0x0000, 0x1009, 0x0009, 0x1fff, 0x1fff, 0x1ffe, 0x1ffe, 0x1ffe, 0x1ffe,
    0x1ffe, 0x1ffe, 0x1008, 0x1004, 0x0008, 0x0004, 0x8000, 0x8000,
];

fn fixture_bytes() -> Vec<u8> {
    let mut bytes = vec![0; PRESETS_FILE_OFFSET + MODE_COUNT * PRESET_BYTES];
    for (mode, count) in WORK_COUNTS.into_iter().enumerate() {
        let at = WORK_COUNTS_FILE_OFFSET + mode * 4;
        bytes[at..at + 4].copy_from_slice(&count.to_le_bytes());
    }
    let mut off = [0u16; 32];
    for destination in [10, 11, 18, 19] {
        off[destination] = 1;
    }
    for (mode, parameters) in [(0, off), (5, HALL), (7, ECHO), (8, ECHO)] {
        let at = PRESETS_FILE_OFFSET + mode * PRESET_BYTES + 4;
        for (index, parameter) in parameters.into_iter().enumerate() {
            bytes[at + index * 2..at + index * 2 + 2].copy_from_slice(&parameter.to_le_bytes());
        }
    }
    bytes
}

pub(crate) fn profile() -> Arc<QualifiedReverbProfile> {
    Arc::new(QualifiedReverbProfile::read_tables(&fixture_bytes(), [0x35; 32]).unwrap())
}

fn hall() -> ReverbCore {
    let mut core = ReverbCore::new(profile(), 0).unwrap();
    core.apply(EffectWrite::SetEffectAttr {
        mode: 5,
        depth: [8063, 8191],
        delay: 0,
        feedback: 0,
    })
    .unwrap();
    core.apply(EffectWrite::Enable(true)).unwrap();
    core
}

fn digest(core: &ReverbCore) -> [u8; 32] {
    let mut sha = Sha256::new();
    core.fold_future(&mut |word| sha.update(&word.to_le_bytes()));
    sha.finish()
}

#[test]
fn usa_irx_identity_and_bounded_stride68_tables_are_required() {
    assert_eq!(
        QualifiedReverbProfile::from_usa_libsd(&[])
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
    let forged = vec![0; USA_LIBSD_BYTES];
    assert_eq!(
        QualifiedReverbProfile::from_usa_libsd(&forged)
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
    let mut bytes = fixture_bytes();
    let at = PRESETS_FILE_OFFSET + 5 * PRESET_BYTES;
    bytes[at..at + 4].copy_from_slice(&0x8000_0001u32.to_le_bytes());
    let admitted = QualifiedReverbProfile::read_tables(&bytes, [7; 32]).unwrap();
    assert_eq!(admitted.source_identity(), [7; 32]);
    assert_eq!(admitted.presets[5].update_mask, 0x8000_0001);
    assert_eq!(admitted.hardware_parameters(5).unwrap(), &HALL);
    assert_eq!(admitted.work_bytes(0).unwrap(), 16);
    assert_eq!(admitted.work_bytes(5).unwrap(), 44_512);
    assert_eq!(admitted.work_bytes(7).unwrap(), 98_368);
    assert!(admitted.work_bytes(10).is_err());
    assert!(QualifiedReverbProfile::read_tables(&bytes[..bytes.len() - 1], [0; 32]).is_err());
    for count in [0u32, u32::MAX, 12_297] {
        bytes[WORK_COUNTS_FILE_OFFSET..WORK_COUNTS_FILE_OFFSET + 4]
            .copy_from_slice(&count.to_le_bytes());
        assert!(QualifiedReverbProfile::read_tables(&bytes, [0; 32]).is_err());
    }
}

#[test]
fn usa_csm_3d94_signed_pan_phase_and_low_halfword_are_preserved() {
    assert_eq!(effect_output_levels([8191; 2], 64, 0), [8063, 8191]);
    assert_eq!(effect_output_levels([8191; 2], 64, 1), [-8063, 8191]);
    assert_eq!(effect_output_levels([8191; 2], 64, 2), [8063, -8191]);
    assert_eq!(effect_output_levels([8191; 2], 64, 3), [-8063, -8191]);
    assert_eq!(effect_output_levels([8191; 2], 64, 4), [8063, 8191]);
    assert_eq!(effect_output_levels([-1; 2], 1, 0), [-1, 0]);
    assert_eq!(effect_output_levels([-1; 2], 126, 0), [0, -1]);
    // The raw byte can exceed127. Hardware halfword writes wrap, not clamp.
    assert_eq!(effect_output_levels([32767; 2], 255, 0), [2, -516]);
    assert_eq!(effect_output_levels([-32768; 2], 255, 0), [0, 512]);
}

#[test]
fn usa_libsd_e40_f5c_echo_attributes_keep_raw_words_and_wrap_parameters() {
    let mut core = ReverbCore::new(profile(), 1).unwrap();
    core.apply(EffectWrite::SetEffectAttr {
        mode: 0x207,
        depth: [-32768, 32767],
        delay: 0x1234_ffff,
        feedback: 0xffff_ffff,
    })
    .unwrap();
    assert_eq!(core.mode, 7);
    assert_eq!(core.delay, 0x1234_ffff);
    assert_eq!(core.feedback, u32::MAX);
    assert_eq!(core.levels, [-32768, 32767]);
    assert_eq!(core.parameters[10], 0xfffd);
    assert_eq!(core.parameters[11], 0xfffd);
    assert_eq!(core.parameters[16], 9);
    assert_eq!(core.parameters[12], 9);
    assert_eq!(core.parameters[27], 4);
    assert_eq!(core.parameters[26], 8);
    assert_eq!(core.parameters[7], 0xfefe);
    core.apply(EffectWrite::OutputLevel([11, -12])).unwrap();
    assert_eq!(core.levels, [11, -12]);
    core.apply(EffectWrite::SetEffectAttr {
        mode: 8,
        depth: [13, 14],
        delay: u32::MAX,
        feedback: 0,
    })
    .unwrap();
    assert_eq!(core.parameters[10], 0xfffd);
    assert_eq!(core.parameters[7], 0);
    core.apply(EffectWrite::SetEffectAttr {
        mode: 5,
        depth: [15, 16],
        delay: u32::MAX,
        feedback: u32::MAX,
    })
    .unwrap();
    assert_eq!(core.parameters, HALL);
    assert_eq!([core.delay, core.feedback], [0; 2]);
    assert_eq!(core.levels, [15, 16]);
}

#[test]
fn native_clear_end_alignment_and_effect_enable_preserve_overlapping_ram() {
    let mut core = hall();
    core.memory.fill(71);
    core.samples = 93;
    core.history_position = 29;
    core.input_history[0][12] = 512;
    core.output_history[1][31] = -219;
    let retained_phase = (
        core.samples,
        core.history_position,
        core.input_history,
        core.output_history,
    );
    core.apply(EffectWrite::Enable(false)).unwrap();
    core.apply(EffectWrite::SetEffectAttr {
        mode: 0x101,
        depth: [0; 2],
        delay: 0,
        feedback: 0,
    })
    .unwrap();
    let new_start = core.memory.len() - 4_960;
    assert!(core.memory[..new_start].iter().all(|word| *word == 71));
    assert!(core.memory[new_start..].iter().all(|word| *word == 0));
    assert_eq!(
        (
            core.samples,
            core.history_position,
            core.input_history,
            core.output_history
        ),
        retained_phase
    );

    core.apply(EffectWrite::SetEffectAttr {
        mode: 5,
        depth: [0; 2],
        delay: 0,
        feedback: 0,
    })
    .unwrap();
    core.memory.fill(-43);
    core.apply(EffectWrite::Enable(true)).unwrap();
    core.apply(EffectWrite::SetEffectAttr {
        mode: 0x101,
        depth: [0; 2],
        delay: 0,
        feedback: 0,
    })
    .unwrap();
    let old_start = core.memory.len() - 22_256;
    assert!(core.memory[..old_start].iter().all(|word| *word == -43));
    assert!(core.memory[old_start..].iter().all(|word| *word == 0));
    core.memory.fill(33);
    core.apply(EffectWrite::ClearWorkArea { mode: 0 }).unwrap();
    assert!(core.memory.iter().all(|word| *word == 33));
    core.apply(EffectWrite::ClearWorkArea { mode: 7 }).unwrap();
    assert!(core.memory.iter().all(|word| *word == 0));
    assert_eq!(
        (
            core.samples,
            core.history_position,
            core.input_history,
            core.output_history
        ),
        retained_phase
    );
}

#[test]
fn native_dma_partial_zero_copies_keep_uncopied_words_and_filter_phase() {
    let mut core = hall();
    core.memory.fill(813);
    core.samples = 12091;
    core.history_position = 17;
    core.output_history[0][3] = -273;
    let phase = (core.samples, core.history_position, core.output_history);
    // Functional normal-DMA law for512 halfwords: copy277 on launch,
    // copy235 when6648 IOP cycles drain, then finalIRQ after5640 cycles.
    core.apply(EffectWrite::ClearWorkRange {
        offset: 0,
        halfwords: 277,
    })
    .unwrap();
    assert!(core.memory[..277].iter().all(|sample| *sample == 0));
    assert!(core.memory[277..].iter().all(|sample| *sample == 813));
    core.apply(EffectWrite::ClearWorkRange {
        offset: 277,
        halfwords: 235,
    })
    .unwrap();
    assert!(core.memory[..512].iter().all(|sample| *sample == 0));
    assert!(core.memory[512..].iter().all(|sample| *sample == 813));
    core.apply(EffectWrite::ClearWorkRange {
        offset: 49152,
        halfwords: 32,
    })
    .unwrap();
    assert!(core.memory[49152..].iter().all(|sample| *sample == 0));
    assert_eq!(core.memory[49151], 813);
    assert_eq!(
        (core.samples, core.history_position, core.output_history),
        phase
    );
    let before = digest(&core);
    for (offset, halfwords) in [(49184, 1), (49185, 0), (u32::MAX, u32::MAX)] {
        assert!(
            core.apply(EffectWrite::ClearWorkRange { offset, halfwords })
                .is_err()
        );
        assert_eq!(digest(&core), before);
    }
}

fn staged_network() -> ReverbCore {
    let mut profile = (*profile()).clone();
    let p = &mut profile.presets[1];
    p.work_halfwords = 128;
    p.parameters = [0; 32];
    for (index, value) in [
        (0, 1),
        (1, 1),
        (2, 0x4000),
        (3, 0x4000),
        (7, 0x4000),
        (8, 0x4000),
        (9, 0x4000),
        (10, 1),
        (12, 5),
        (16, 3),
        (18, 2),
        (25, 4),
        (26, 7),
        (28, 9),
        (30, 0x8000),
    ] {
        p.parameters[index] = value;
    }
    let mut core = ReverbCore::new(Arc::new(profile), 0).unwrap();
    core.apply(EffectWrite::SetEffectAttr {
        mode: 1,
        depth: [32767; 2],
        delay: 0,
        feedback: 0,
    })
    .unwrap();
    core.apply(EffectWrite::Enable(true)).unwrap();
    for (offset, value) in [
        (0, 700),
        (3, -300),
        (7, 100),
        (12, 2000),
        (16, 1000),
        (20, 2000),
        (24, 400),
        (32, -200),
    ] {
        let index = core.index(offset);
        core.memory[index] = value;
    }
    core
}

#[test]
fn scalar_network_stages_cross_channel_reflections_and_both_allpass_writes() {
    let mut core = staged_network();
    // Independently calculated from the annotated transfer function:
    // injection−1000; SAME−150; DIFF−200 (opposite source16, not0);
    // comb1000; APF1stored800/out800; APF2stored900/out250.
    assert_eq!(core.network(0, 1000), 250);
    for (offset, expected) in [(4, -150), (8, -200), (28, 800), (36, 900)] {
        assert_eq!(
            core.read(offset),
            expected,
            "native halfword offset{offset}"
        );
    }
}

#[test]
fn disabling_effect_stops_ram_writes_but_still_reads_the_existing_tail() {
    let mut core = staged_network();
    core.apply(EffectWrite::Enable(false)).unwrap();
    let memory = core.memory.clone();
    assert_eq!(core.network(0, 1000), 250);
    assert_eq!(core.memory, memory);
    let mut audible = false;
    for _ in 0..100 {
        audible |= core.process([0; 2]) != [0; 2];
    }
    assert!(audible, "EVOL stays active while FX writes are disabled");
    assert_eq!(core.memory, memory);
}

#[test]
fn scalar_filter_has_39_past_samples_ring_wrap_and_q15_floor() {
    for next in [0usize, 17, 63] {
        let mut history = [0; HISTORY];
        history[next.wrapping_sub(20) & 63] = 32767;
        assert_eq!(convolution(&history, next, false), 16383);
        assert_eq!(convolution(&history, next, true), 32766);
        history.fill(0);
        history[next] = 32767;
        assert_eq!(
            convolution(&history, next, false),
            0,
            "the just-written input is excluded"
        );
        history[next.wrapping_sub(1) & 63] = 1;
        assert_eq!(
            convolution(&history, next, false),
            -1,
            "signed DSP products floor"
        );
    }
    assert_eq!(q15(-1, 1), -1);
    assert_eq!(q15(32767, 32767), 32766);
    assert_eq!(q15(-32768, -32768), 32768);
}

#[test]
fn input_bus_clamps_before_filter_and_native_cold_or_invalid_state_is_explicit() {
    let profile = profile();
    assert!(ReverbCore::new(profile.clone(), 2).is_err());
    let mut core = ReverbCore::new(profile, 0).unwrap();
    assert_eq!(core.process([i32::MAX, i32::MIN]), [0; 2]);
    assert_eq!(core.input_history[0][0], 32767);
    assert_eq!(core.input_history[1][0], -32768);
    let before = digest(&core);
    assert!(
        core.apply(EffectWrite::SetEffectAttr {
            mode: 10,
            depth: [1; 2],
            delay: 2,
            feedback: 3
        })
        .is_err()
    );
    assert_eq!(digest(&core), before);
    assert!(core.apply(EffectWrite::ClearWorkArea { mode: 10 }).is_err());
    assert_eq!(digest(&core), before);
    assert_eq!(core.memory.len(), MAX_WORK_HALFWORDS);
    assert!(core.retained_bytes() >= size_of::<ReverbCore>() + 98_368);
    let allocation = core.memory.capacity();
    for _ in 0..1000 {
        core.process([1, -1]);
    }
    assert_eq!(
        core.memory.capacity(),
        allocation,
        "processing retains its original work allocation"
    );
}

#[test]
fn cloning_preserves_half_channel_phase_full_ram_and_future_writes() {
    let mut core = hall();
    for sample in 0..2031 {
        core.process(if sample == 0 { [16384, -8192] } else { [0; 2] });
    }
    let mut restored = core.clone();
    assert_eq!(digest(&core), digest(&restored));
    for sample in 0..5000 {
        let write = match sample {
            37 => Some(EffectWrite::OutputLevel([-32768, 18291])),
            418 => Some(EffectWrite::Enable(false)),
            700 => Some(EffectWrite::SetEffectAttr {
                mode: 7,
                depth: [-8191, 3017],
                delay: 17,
                feedback: 91,
            }),
            967 => Some(EffectWrite::Enable(true)),
            1781 => Some(EffectWrite::ClearWorkArea { mode: 5 }),
            2277 => Some(EffectWrite::SetEffectAttr {
                mode: 0x105,
                depth: [8063, 8191],
                delay: 0,
                feedback: 0,
            }),
            _ => None,
        };
        if let Some(write) = write {
            core.apply(write).unwrap();
            restored.apply(write).unwrap();
            assert_eq!(digest(&core), digest(&restored));
        }
        let input = [sample * 39 % 65536 - 32768, sample * 77 % 65536 - 32768];
        assert_eq!(
            core.process(input),
            restored.process(input),
            "sample{sample}"
        );
    }
    assert_eq!(digest(&core), digest(&restored));
    let original = digest(&restored);
    restored.memory[0] = 17; // Outside HALL, but a later ECHO mode can read it.
    assert_ne!(digest(&restored), original);
    restored = core.clone();
    restored.samples ^= 1;
    assert_ne!(digest(&restored), digest(&core));
}

#[test]
fn usa_hall_scalar_impulse_matches_independent_48000_sample_integer_oracle() {
    // artifacts/combat_reverb_integer_oracle.py reads the actual4C18 row,
    // uses chronological39-sample lists and separate network equations.
    // This qualifies our scalar law; it is not a measured-console waveform.
    let mut core = hall();
    let mut hash = Sha256::new();
    let mut first = None;
    let mut peak = [0i32; 2];
    for time in 0..48_000 {
        let input = match time {
            0 => [16384, 0],
            1 => [0, -12288],
            _ => [0; 2],
        };
        let output = core.process(input);
        if output != [0; 2] && first.is_none() {
            first = Some((time, output));
        }
        for lane in 0..2 {
            hash.update(&output[lane].to_le_bytes());
            peak[lane] = peak[lane].max(output[lane].abs());
        }
    }
    assert_eq!(first, Some((2006, [-1, 0])));
    assert_eq!(peak, [510, 387]);
    assert_eq!(
        hash.finish_hex(),
        "840178122d32554d802ca799d97d476ee5e29471fa701e3b3205653bcae0722e"
    );
}
