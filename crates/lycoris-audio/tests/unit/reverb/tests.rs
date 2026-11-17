use super::*;
use lycoris_core::digest::Digest;

const WORK_COUNTS: [u32; 10] = [2, 1240, 1000, 2312, 3580, 5564, 7896, 12296, 12296, 1920];
// The hall preset's row of the sound library's reverb table.
// Production profiles parse the embedded tables; this is only a fixture.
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
    let mut bytes = vec![0; PRESETS_OFFSET + MODE_COUNT * PRESET_BYTES];
    for (mode, count) in WORK_COUNTS.into_iter().enumerate() {
        let at = WORK_COUNTS_OFFSET + mode * 4;
        bytes[at..at + 4].copy_from_slice(&count.to_le_bytes());
    }
    let mut off = [0u16; 32];
    for destination in [10, 11, 18, 19] {
        off[destination] = 1;
    }
    for (mode, parameters) in [(0, off), (5, HALL), (7, ECHO), (8, ECHO)] {
        let at = PRESETS_OFFSET + mode * PRESET_BYTES + 4;
        for (index, parameter) in parameters.into_iter().enumerate() {
            bytes[at + index * 2..at + index * 2 + 2].copy_from_slice(&parameter.to_le_bytes());
        }
    }
    bytes
}

pub(crate) fn profile() -> Arc<QualifiedReverbProfile> {
    Arc::new(QualifiedReverbProfile::read_tables(&fixture_bytes()).unwrap())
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
    let mut sha = Digest::new();
    core.fold_future(&mut |word| sha.update(&word.to_le_bytes()));
    sha.finish()
}

#[test]
fn embedded_usa_libsd_tables_parse_with_the_irx_identity() {
    let embedded = QualifiedReverbProfile::usa_libsd().unwrap();
    for (mode, count) in WORK_COUNTS.into_iter().enumerate() {
        assert_eq!(embedded.work_bytes(mode as u8).unwrap(), count as usize * 8);
    }
    assert_eq!(embedded.hardware_parameters(5).unwrap(), &HALL);
    assert_eq!(embedded.hardware_parameters(7).unwrap(), &ECHO);
    assert!(
        embedded
            .presets
            .iter()
            .all(|preset| preset.update_mask == 0)
    );
    assert_eq!(
        fixture_bytes().len(),
        crate::embedded::LIBSD_REVERB_TABLES.len()
    );
}

#[test]
fn libsd_echo_attributes_keep_raw_words_and_wrap_parameters() {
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
fn clear_end_alignment_and_effect_enable_preserve_overlapping_ram() {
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
    let sites = core.sites(0);
    assert_eq!(core.network(0, 1000, &sites), 250);
    for (offset, expected) in [(4, -150), (8, -200), (28, 800), (36, 900)] {
        assert_eq!(
            core.read(offset),
            expected,
            "native halfword offset{offset}"
        );
    }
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
fn input_bus_clamps_before_filter_and_cold_or_invalid_state_is_explicit() {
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
fn hall_scalar_impulse_matches_independent_48000_sample_integer_oracle() {
    // artifacts/combat_reverb_integer_oracle.py computes the same row with
    // separate network equations; this checks the scalar law, not a measured
    // waveform. The pin below is the project digest of the oracle's samples.
    let mut core = hall();
    let mut hash = Digest::new();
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
        "e31c5599ff17b890000000000000000000000000000000000000000000000000"
    );
}

/// Deterministic xorshift test noise.
struct Noise(u64);

impl Noise {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    /// Bus sums, including the extremes the input clamp saturates.
    fn input(&mut self) -> i32 {
        match self.next() % 16 {
            0 => i32::MAX,
            1 => i32::MIN,
            2 => 0,
            _ => (self.next() as i32) >> (self.next() % 24),
        }
    }
    fn halfword(&mut self) -> i16 {
        self.next() as i16
    }
}

// The effect path before reduced addressing and zero-tap skipping, kept to
// pin the rewritten one to the same samples and state.

fn reference_index(core: &ReverbCore, offset: i64) -> usize {
    let count = core.profile.presets[usize::from(core.mode)].work_halfwords;
    let relative = ((core.samples >> 1) % count as u64) as i64;
    core.memory.len() - count + (relative + offset).rem_euclid(count as i64) as usize
}

fn reference_read(core: &ReverbCore, offset: i64) -> i64 {
    i64::from(core.memory[reference_index(core, offset)])
}

fn reference_convolution(history: &[i16; HISTORY], next: usize, upsample: bool) -> i16 {
    let start = next.wrapping_sub(FILTER.len()) & (HISTORY - 1);
    let sum: i64 = FILTER
        .iter()
        .enumerate()
        .map(|(tap, coefficient)| {
            let coefficient = if upsample {
                (i32::from(*coefficient) * 2).clamp(i32::from(i16::MIN), i32::from(i16::MAX))
            } else {
                i32::from(*coefficient)
            };
            i64::from(history[(start + tap) & (HISTORY - 1)]) * i64::from(coefficient)
        })
        .sum();
    saturate(sum >> 15)
}

/// The network's reads, returned with its four pending writes.
fn reference_network_reads(
    core: &ReverbCore,
    lane: usize,
    filtered: i16,
) -> ([(usize, i16); 4], i64) {
    let gain = |index: usize| core.parameters[index] as i16;
    let input = q15(i64::from(filtered), gain(30 + lane));
    let mut writes = [(0, 0); 4];
    for (reflection, (destination, source)) in
        [(10 + lane, 16 + lane), (18 + lane, 24 + (lane ^ 1))]
            .into_iter()
            .enumerate()
    {
        let previous = reference_read(core, i64::from(core.parameters[destination]) * 4 - 1);
        let reflected = q15(
            reference_read(core, i64::from(core.parameters[source]) * 4),
            gain(7),
        );
        let blended = previous + q15(input + reflected - previous, gain(2));
        writes[reflection] = (
            reference_index(core, i64::from(core.parameters[destination]) * 4),
            saturate(blended),
        );
    }
    let mut signal: i64 = [12, 14, 20, 22]
        .into_iter()
        .enumerate()
        .map(|(tap, base)| {
            q15(
                reference_read(core, i64::from(core.parameters[base + lane]) * 4),
                gain(3 + tap),
            )
        })
        .sum();
    for stage in 0..2 {
        let destination = core.parameters[26 + stage * 2 + lane];
        let delayed = reference_read(
            core,
            (i64::from(destination) - i64::from(core.parameters[stage])) * 4,
        );
        let stored = signal - q15(delayed, gain(8 + stage));
        signal = delayed + q15(stored, gain(8 + stage));
        writes[2 + stage] = (
            reference_index(core, i64::from(destination) * 4),
            saturate(stored),
        );
    }
    (writes, signal)
}

fn reference_process(core: &mut ReverbCore, input: [i32; 2]) -> [i32; 2] {
    let position = usize::from(core.history_position);
    for (lane, sample) in input.into_iter().enumerate() {
        core.input_history[lane][position] = saturate(sample as i64);
    }
    let lane = (core.samples & 1) as usize;
    let filtered = reference_convolution(&core.input_history[lane], position, false);
    let (writes, signal) = reference_network_reads(core, lane, filtered);
    if core.write_enabled {
        for (index, value) in writes {
            core.memory[index] = value;
        }
    }
    core.output_history[lane][position] = saturate(signal);
    core.output_history[lane ^ 1][position] = 0;
    core.samples = core.samples.wrapping_add(1);
    core.history_position = ((position + 1) & (HISTORY - 1)) as u8;
    std::array::from_fn(|lane| {
        let filtered = reference_convolution(
            &core.output_history[lane],
            usize::from(core.history_position),
            true,
        );
        q15(i64::from(filtered), core.levels[lane]) as i32
    })
}

fn assert_same_state(left: &ReverbCore, right: &ReverbCore) {
    assert_eq!(
        (left.core, left.mode, left.delay, left.feedback),
        (right.core, right.mode, right.delay, right.feedback)
    );
    assert_eq!(
        (left.write_enabled, left.samples, left.history_position),
        (right.write_enabled, right.samples, right.history_position)
    );
    assert_eq!(left.parameters, right.parameters);
    assert_eq!(left.levels, right.levels);
    assert!(left.memory == right.memory, "work RAM differs");
    assert_eq!(left.input_history, right.input_history);
    assert_eq!(left.output_history, right.output_history);
}

/// Runs the reference, `process` and `process_with` side by side; every
/// output sample and the whole core state must agree.
fn drive(cores: &mut [ReverbCore; 3], noise: &mut Noise, samples: usize) {
    let taps = cores[2].taps();
    for time in 0..samples {
        let input = [noise.input(), noise.input()];
        let expected = reference_process(&mut cores[0], input);
        assert_eq!(cores[1].process(input), expected, "sample {time}");
        assert_eq!(
            cores[2].process_with(&taps, input),
            expected,
            "sample {time}"
        );
    }
    assert_same_state(&cores[1], &cores[0]);
    assert_same_state(&cores[2], &cores[0]);
}

fn apply_all(cores: &mut [ReverbCore; 3], write: EffectWrite) {
    let applied = cores.each_mut().map(|core| core.apply(write).is_ok());
    assert!(applied.iter().all(|ok| *ok == applied[0]), "{write:?}");
}

#[test]
fn nonzero_tap_filters_match_the_full_39_tap_sums() {
    let mut noise = Noise(0x9e37_79b9_7f4a_7c15);
    assert_eq!(INPUT_FILTER[10], (19, 16384));
    assert_eq!(
        UPSAMPLE_FILTER[10],
        (19, 32767),
        "the doubled centre saturates"
    );
    for round in 0..64 {
        let mut history = [0i16; HISTORY];
        for (index, sample) in history.iter_mut().enumerate() {
            *sample = match round % 4 {
                0 => i16::MAX,
                1 => i16::MIN,
                2 if index.is_multiple_of(2) => i16::MAX,
                2 => i16::MIN,
                _ => noise.halfword(),
            };
        }
        for next in 0..HISTORY {
            for upsample in [false, true] {
                assert_eq!(
                    convolution(&history, next, upsample),
                    reference_convolution(&history, next, upsample),
                    "round {round} next {next} upsample {upsample}"
                );
            }
        }
    }
}

#[test]
fn reduced_addressing_matches_the_unreduced_network_in_every_mode() -> io::Result<()> {
    let mut noise = Noise(0x2545_f491_4f6c_dd1d);
    let embedded = Arc::new(QualifiedReverbProfile::usa_libsd()?);
    // Offsets far past the area and below zero after a stage delay, an area
    // of one word, and one as large as the work RAM.
    let mut wild = (*embedded).clone();
    for preset in &mut wild.presets {
        for parameter in &mut preset.parameters {
            *parameter = noise.next() as u16;
        }
    }
    wild.presets[3].work_halfwords = 1;
    wild.presets[4].work_halfwords = MAX_WORK_HALFWORDS;
    for (effect, core) in [(embedded, 0), (Arc::new(wild), 1), (profile(), 0)] {
        for mode in 0..MODE_COUNT as u32 {
            for (delay, feedback) in [(0, 0), (0x7f, 127), (u32::MAX, 0xffff)] {
                if !matches!(mode, 7 | 8) && delay != 0 {
                    continue;
                }
                let mut start = ReverbCore::new(effect.clone(), core)?;
                start.apply(EffectWrite::SetEffectAttr {
                    mode,
                    depth: [noise.halfword(), noise.halfword()],
                    delay,
                    feedback,
                })?;
                start.apply(EffectWrite::Enable(true))?;
                for word in &mut start.memory {
                    *word = noise.halfword();
                }
                for history in start
                    .input_history
                    .iter_mut()
                    .chain(&mut start.output_history)
                {
                    for sample in history {
                        *sample = noise.halfword();
                    }
                }
                start.history_position = (noise.next() % HISTORY as u64) as u8;
                // Start just before the position wraps the area, or before
                // the sample counter itself wraps.
                let count = effect.presets[mode as usize].work_halfwords as u64;
                start.samples = match noise.next() % 3 {
                    0 => u64::MAX - 300,
                    _ => (count * 2 * (noise.next() % 64 + 1)).wrapping_sub(300),
                };
                let mut cores = [start.clone(), start.clone(), start];
                drive(&mut cores, &mut noise, 900);
                let other = (mode + 3) % MODE_COUNT as u32;
                for write in [
                    EffectWrite::SetEffectAttr {
                        mode: mode | 0x100,
                        depth: [noise.halfword(), noise.halfword()],
                        delay: noise.next() as u32,
                        feedback: noise.next() as u32,
                    },
                    EffectWrite::Enable(false),
                    EffectWrite::SetEffectAttr {
                        mode: other,
                        depth: [noise.halfword(), noise.halfword()],
                        delay,
                        feedback,
                    },
                    EffectWrite::Enable(true),
                    EffectWrite::ClearWorkRange {
                        offset: (noise.next() % 40_000) as u32,
                        halfwords: (noise.next() % 9_000) as u32,
                    },
                    EffectWrite::ClearWorkRange {
                        offset: 49_000,
                        halfwords: 500,
                    },
                    EffectWrite::OutputLevel([noise.halfword(), noise.halfword()]),
                    EffectWrite::ClearWorkArea {
                        mode: (noise.next() % 10) as u8,
                    },
                    EffectWrite::SetEffectAttr {
                        mode,
                        depth: [noise.halfword(), noise.halfword()],
                        delay,
                        feedback,
                    },
                ] {
                    apply_all(&mut cores, write);
                    drive(&mut cores, &mut noise, 300);
                }
                let digests = cores.each_ref().map(digest);
                assert_eq!(digests[1], digests[0], "mode {mode} delay {delay:#x}");
                assert_eq!(digests[2], digests[0], "mode {mode} delay {delay:#x}");
            }
        }
    }
    Ok(())
}

#[test]
#[should_panic(expected = "remainder with a divisor of zero")]
fn an_empty_work_area_still_fails_at_its_first_network_read() {
    let mut empty = (*profile()).clone();
    empty.presets[2].work_halfwords = 0;
    let Ok(mut core) = ReverbCore::new(Arc::new(empty), 0) else {
        return;
    };
    if core
        .apply(EffectWrite::SetEffectAttr {
            mode: 2,
            depth: [1; 2],
            delay: 0,
            feedback: 0,
        })
        .is_ok()
    {
        core.process([1, -1]);
    }
}
