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
