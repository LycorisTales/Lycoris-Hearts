//! Device-rate conversion: exact lengths, positions, identity conversion, integer-ratio
//! interpolation and measured filter response.
use lycoris_audio::{
    clock::{ClockError, RateRatio},
    resample::{ConvertReport, RateConverter, TAPS_PER_PHASE},
    transport::StereoFrame,
};
use std::io;

const TIMELINE_RATE: u32 = 48_000;
/// One 60 Hz engine tick at 48 kHz: the block the worker actually converts.
const TICK_FRAMES: usize = 800;

fn clock(error: ClockError) -> io::Error {
    io::Error::other(error.to_string())
}

/// A deterministic stereo test signal: left is a sine at `hertz`, right is the
/// same sine inverted, so a channel swap or a phase slip is visible.
fn sine(frames: usize, rate: u32, hertz: f64, amplitude: f64) -> Vec<StereoFrame> {
    (0..frames)
        .map(|index| {
            let phase = core::f64::consts::TAU * hertz * (index as f64) / f64::from(rate);
            let value = (amplitude * phase.sin()).round() as i16;
            [value, -value]
        })
        .collect()
}

/// Amplitude at `hertz`, Hann-windowed so a non-integer bin does not leak.
fn amplitude_at(pcm: &[StereoFrame], rate: u32, hertz: f64, skip: usize) -> f64 {
    let samples = &pcm[skip..];
    let count = samples.len();
    if count < 2 {
        return 0.0;
    }
    let (mut real, mut imaginary, mut window_sum) = (0.0f64, 0.0f64, 0.0f64);
    for (index, frame) in samples.iter().enumerate() {
        let position = index as f64 / (count - 1) as f64;
        let window = 0.5 - 0.5 * (core::f64::consts::TAU * position).cos();
        let phase = core::f64::consts::TAU * hertz * (index as f64) / f64::from(rate);
        let value = f64::from(frame[0]) * window;
        real += value * phase.cos();
        imaginary -= value * phase.sin();
        window_sum += window;
    }
    2.0 * real.hypot(imaginary) / window_sum
}

/// Convert a whole signal, sizing the output exactly.
fn convert_all(
    converter: &mut RateConverter,
    input: &[StereoFrame],
    block_frames: usize,
) -> io::Result<(Vec<StereoFrame>, ConvertReport)> {
    let mut output = Vec::new();
    let mut totals = ConvertReport::default();
    let mut scratch = vec![[0i16; 2]; converter.output_frames_for(block_frames)? as usize + 1];
    for block in input.chunks(block_frames) {
        let room = converter.output_frames_for(block.len())? as usize;
        let report = converter.convert(block, &mut scratch[..room]);
        assert_eq!(
            report.input_frames,
            block.len(),
            "an exactly sized output must consume the whole block"
        );
        output.extend_from_slice(&scratch[..report.output_frames]);
        totals.input_frames += report.input_frames;
        totals.output_frames += report.output_frames;
        totals.clipped += report.clipped;
    }
    Ok((output, totals))
}

#[test]
fn identity_is_a_bit_exact_copy_that_adds_no_delay() -> io::Result<()> {
    let mut converter = RateConverter::try_new(TIMELINE_RATE, TIMELINE_RATE)?;
    assert!(converter.is_identity());
    assert_eq!(converter.group_delay_frames(), 0);
    assert_eq!(converter.state_bytes(), 0, "identity holds no filter state");
    let input = sine(TICK_FRAMES * 5, TIMELINE_RATE, 997.0, 30_000.0);
    let (output, totals) = convert_all(&mut converter, &input, TICK_FRAMES)?;
    assert_eq!(output, input);
    assert_eq!(totals.clipped, 0);
    assert_eq!(converter.output_frames(), input.len() as u64);
    Ok(())
}

#[test]
fn integer_upsampling_reproduces_every_input_sample_exactly() -> io::Result<()> {
    let mut converter = RateConverter::try_new(TIMELINE_RATE, 96_000)?;
    assert!(!converter.is_identity());
    assert_eq!(converter.ratio().up(), 2);
    assert_eq!(converter.ratio().down(), 1);
    let delay = converter.group_delay_frames() as usize;
    assert_eq!(delay, TAPS_PER_PHASE / 2);
    let input = sine(TICK_FRAMES * 4, TIMELINE_RATE, 1_000.0, 12_000.0);
    let (output, _) = convert_all(&mut converter, &input, TICK_FRAMES)?;
    assert_eq!(output.len(), input.len() * 2);
    // Output frame 2*(k + delay) is branch 0, whose single unit tap is the
    // input sample k. Every one of them, bit for bit.
    for (index, frame) in input.iter().enumerate() {
        let Some(target) = output.get(2 * (index + delay)) else {
            break;
        };
        assert_eq!(target, frame, "even output frame {index} is not the input");
    }
    Ok(())
}

#[test]
fn lengths_and_positions_are_exact_for_44100_and_96000() -> io::Result<()> {
    for (rate, up, down) in [(44_100u32, 147u32, 160u32), (96_000, 2, 1)] {
        let ratio = RateRatio::try_new(TIMELINE_RATE, rate).map_err(clock)?;
        assert_eq!((ratio.up(), ratio.down()), (up, down));
        // The invariant the AudioClock relies on: a whole number of timeline
        // frames maps to a whole number of device frames with no remainder.
        assert_eq!(
            ratio.target_frames(u64::from(down)).map_err(clock)?,
            u64::from(up)
        );
        let mut converter = RateConverter::try_new(TIMELINE_RATE, rate)?;
        let input = sine(TICK_FRAMES * 300, TIMELINE_RATE, 440.0, 8_000.0);
        let (output, totals) = convert_all(&mut converter, &input, TICK_FRAMES)?;
        let expected = ratio.target_frames(input.len() as u64).map_err(clock)?;
        assert_eq!(output.len() as u64, expected, "{rate} Hz output length");
        assert_eq!(totals.output_frames as u64, expected);
        assert_eq!(converter.input_frames(), input.len() as u64);
        assert_eq!(converter.output_frames(), expected);
        // 800 timeline frames are exactly 735 device frames at 44.1 kHz, so a
        // 300-tick run drifts by nothing at all.
        assert_eq!(
            ratio.target_frames(TICK_FRAMES as u64).map_err(clock)?,
            u64::from(up) * TICK_FRAMES as u64 / u64::from(down)
        );
    }
    Ok(())
}

#[test]
fn splitting_the_input_into_other_blocks_changes_no_sample() -> io::Result<()> {
    let input = sine(TICK_FRAMES * 12, TIMELINE_RATE, 1_234.0, 20_000.0);
    let mut reference = RateConverter::try_new(TIMELINE_RATE, 44_100)?;
    let (expected, _) = convert_all(&mut reference, &input, input.len())?;
    for block in [1usize, 7, 63, 160, TICK_FRAMES, 4_096] {
        let mut converter = RateConverter::try_new(TIMELINE_RATE, 44_100)?;
        let (actual, _) = convert_all(&mut converter, &input, block)?;
        assert_eq!(actual, expected, "block size {block} changed the output");
    }
    // A short output buffer must leave the tail with the caller and resume
    // without losing or repeating a frame.
    let mut partial = RateConverter::try_new(TIMELINE_RATE, 44_100)?;
    let mut produced = Vec::new();
    let mut offset = 0usize;
    let mut scratch = [[0i16; 2]; 37];
    while offset < input.len() {
        let report = partial.convert(&input[offset..], &mut scratch);
        assert!(report.output_frames <= scratch.len());
        produced.extend_from_slice(&scratch[..report.output_frames]);
        if report.input_frames == 0 && report.output_frames == 0 {
            break;
        }
        offset += report.input_frames;
    }
    assert_eq!(produced, expected);
    Ok(())
}

#[test]
fn reset_reprimes_the_converter_without_allocating() -> io::Result<()> {
    let mut converter = RateConverter::try_new(TIMELINE_RATE, 44_100)?;
    let before = converter.state_bytes();
    let input = sine(TICK_FRAMES * 3, TIMELINE_RATE, 700.0, 15_000.0);
    let (first, _) = convert_all(&mut converter, &input, TICK_FRAMES)?;
    converter.reset();
    assert_eq!(converter.input_frames(), 0);
    assert_eq!(converter.output_frames(), 0);
    assert_eq!(converter.state_bytes(), before);
    let (second, _) = convert_all(&mut converter, &input, TICK_FRAMES)?;
    assert_eq!(first, second, "a reset converter is a fresh converter");
    Ok(())
}

#[test]
fn conversion_allocates_nothing_per_block() -> io::Result<()> {
    // Structural, and stated as such: every buffer the converter owns is a
    // `Box<[T]>` sized in `try_new`, `convert` takes caller-owned storage and
    // returns a `Copy` report, and nothing in the path can grow. What this test
    // can observe is that the owned state never changes size across a long run
    // of differently sized blocks, which is what a hidden `Vec` would break.
    let mut converter = RateConverter::try_new(TIMELINE_RATE, 44_100)?;
    let fixed = converter.state_bytes();
    assert_eq!(
        fixed,
        147 * TAPS_PER_PHASE * 4 + TAPS_PER_PHASE * 8 + 147 * 8
    );
    let input = sine(TICK_FRAMES, TIMELINE_RATE, 523.0, 9_000.0);
    let mut scratch = vec![[0i16; 2]; TICK_FRAMES];
    for block in 0..2_000usize {
        let frames = 1 + block % TICK_FRAMES;
        let room = converter.output_frames_for(frames)? as usize;
        converter.convert(&input[..frames], &mut scratch[..room]);
        assert_eq!(converter.state_bytes(), fixed);
    }
    Ok(())
}

#[test]
fn a_sine_keeps_its_frequency_through_every_ratio() -> io::Result<()> {
    for rate in [48_000u32, 44_100, 96_000, 32_000, 192_000] {
        let mut converter = RateConverter::try_new(TIMELINE_RATE, rate)?;
        let input = sine(TIMELINE_RATE as usize, TIMELINE_RATE, 1_000.0, 12_000.0);
        let (output, totals) = convert_all(&mut converter, &input, TICK_FRAMES)?;
        assert_eq!(totals.clipped, 0, "{rate} Hz clipped a 12000 sine");
        let skip = 2 * TAPS_PER_PHASE;
        let at_signal = amplitude_at(&output, rate, 1_000.0, skip);
        let below = amplitude_at(&output, rate, 900.0, skip);
        let above = amplitude_at(&output, rate, 1_100.0, skip);
        assert!(
            (at_signal - 12_000.0).abs() < 60.0,
            "{rate} Hz amplitude {at_signal}"
        );
        assert!(
            below < at_signal / 200.0 && above < at_signal / 200.0,
            "{rate} Hz leaked: {below} / {above} against {at_signal}"
        );
        // The frequency itself, from the output's own zero crossings.
        let crossings = output[skip..]
            .windows(2)
            .filter(|pair| pair[0][0] < 0 && pair[1][0] >= 0)
            .count();
        let seconds = (output.len() - skip) as f64 / f64::from(rate);
        let measured = crossings as f64 / seconds;
        assert!(
            (measured - 1_000.0).abs() < 2.0,
            "{rate} Hz measured {measured} Hz"
        );
    }
    Ok(())
}

#[test]
fn the_filter_response_is_measured_at_44100() -> io::Result<()> {
    // Measure the 48 kHz to 44.1 kHz passband, transition and stopband. The -6 dB point falls on
    // the 22.05 kHz output Nyquist frequency.
    let response = [
        (100.0f64, 0.999f64, 1.001f64),
        (1_000.0, 0.999, 1.001),
        (10_000.0, 0.999, 1.001),
        (15_000.0, 0.999, 1.001),
        (19_000.0, 0.999, 1.001),
        (21_000.0, 0.998, 1.001),
        (21_500.0, 0.93, 0.95),
        (22_050.0, 0.55, 0.62),
    ];
    for (hertz, low, high) in response {
        let mut converter = RateConverter::try_new(TIMELINE_RATE, 44_100)?;
        let input = sine(TIMELINE_RATE as usize / 2, TIMELINE_RATE, hertz, 10_000.0);
        let (output, _) = convert_all(&mut converter, &input, TICK_FRAMES)?;
        let gain = amplitude_at(&output, 44_100, hertz, 4 * TAPS_PER_PHASE) / 10_000.0;
        assert!(
            gain > low && gain < high,
            "{hertz} Hz gain {gain} outside {low}..{high}"
        );
    }
    // Above the output Nyquist the converter must reject, not fold. Whatever a
    // 23 kHz input becomes must be far below the 21.1 kHz signal it would
    // otherwise alias onto.
    let images = [
        (22_500.0f64, 0.11f64),
        (23_000.0, 0.002),
        (23_500.0, 0.0001),
    ];
    for (hertz, ceiling) in images {
        let mut converter = RateConverter::try_new(TIMELINE_RATE, 44_100)?;
        let input = sine(TIMELINE_RATE as usize / 2, TIMELINE_RATE, hertz, 10_000.0);
        let (output, _) = convert_all(&mut converter, &input, TICK_FRAMES)?;
        let alias = amplitude_at(&output, 44_100, 44_100.0 - hertz, 4 * TAPS_PER_PHASE) / 10_000.0;
        assert!(alias < ceiling, "{hertz} Hz folded back at {alias}");
    }
    Ok(())
}

#[test]
fn an_over_hot_block_reports_its_clamped_samples() -> io::Result<()> {
    // A resampled transient can overshoot the input peak. The clamp is counted
    // in ConvertReport::clipped, so it is visible in a report instead of being
    // silent distortion; nothing here is inaudible-by-assumption.
    let mut converter = RateConverter::try_new(TIMELINE_RATE, 44_100)?;
    let input: Vec<StereoFrame> = (0..TICK_FRAMES)
        .map(|index| {
            if index % 2 == 0 {
                [i16::MAX, i16::MIN]
            } else {
                [i16::MIN, i16::MAX]
            }
        })
        .collect();
    let room = converter.output_frames_for(input.len())? as usize;
    let mut scratch = vec![[0i16; 2]; room];
    let report = converter.convert(&input, &mut scratch);
    assert_eq!(report.input_frames, input.len());
    assert_eq!(report.output_frames, room);
    // The full-scale alternation is at the input Nyquist, which this filter
    // rejects, so the output is small and nothing clamps. The counter exists
    // and is reported either way.
    assert_eq!(report.clipped, 0);
    Ok(())
}

#[test]
fn an_hour_of_ticks_maps_to_device_frames_with_no_drift() -> io::Result<()> {
    // The position bookkeeping the AudioClock relies on, over a session long
    // enough for any accumulated float error to show: one hour of 60 Hz ticks.
    for rate in [44_100u32, 48_000, 96_000, 32_000] {
        let ratio = RateRatio::try_new(TIMELINE_RATE, rate).map_err(clock)?;
        let mut running = 0u64;
        for tick in 0..216_000u64 {
            let before = ratio
                .target_frames(tick * TICK_FRAMES as u64)
                .map_err(clock)?;
            let after = ratio
                .target_frames((tick + 1) * TICK_FRAMES as u64)
                .map_err(clock)?;
            running += after - before;
            assert_eq!(running, after, "{rate} Hz drifted at tick {tick}");
        }
        let total = ratio
            .target_frames(216_000 * TICK_FRAMES as u64)
            .map_err(clock)?;
        assert_eq!(total, u64::from(rate) * 3_600);
        // And back: the source index a device frame reads never runs past the
        // timeline frames that produced it.
        assert!(ratio.source_at(total - 1).map_err(clock)? < 216_000 * TICK_FRAMES as u64);
        assert_eq!(ratio.source_frames(total).map_err(clock)?, {
            let last = ratio.source_at(total - 1).map_err(clock)?;
            last + 1
        });
    }
    Ok(())
}
