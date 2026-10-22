//! Decodes the synthetic fixtures in `test-support/mpeg2/` (see its README)
//! and compares every picture with FFmpeg's reference decode.

use super::*;
use std::path::PathBuf;

fn fixture(name: &str) -> Option<(Vec<u8>, Vec<u8>)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../test-support/mpeg2");
    let stream = std::fs::read(dir.join(format!("{name}.m2v"))).ok()?;
    let reference = std::fs::read(dir.join(format!("{name}.yuv"))).ok()?;
    Some((stream, reference))
}

struct Decoded {
    frames: Vec<Vec<u8>>,
    types: Vec<PictureCodingType>,
    size: (u16, u16),
}

fn decode(stream: &[u8], chunk: usize) -> Decoded {
    let mut decoded = Decoded {
        frames: Vec::new(),
        types: Vec::new(),
        size: (0, 0),
    };
    let mut emit = |picture: Picture<'_>| {
        assert_eq!(picture.index, decoded.frames.len() as u64);
        decoded.size = (picture.width, picture.height);
        decoded.frames.push(picture.yuv420p.to_vec());
        decoded.types.push(picture.picture_type);
        ControlFlow::Continue(())
    };
    let mut decoder = Decoder::new(DecoderLimits::MAIN_LEVEL);
    for bytes in stream.chunks(chunk) {
        if let Err(error) = decoder.push(bytes, &mut emit) {
            panic!("{error}");
        }
    }
    if let Err(error) = decoder.finish(&mut emit) {
        panic!("{error}");
    }
    decoded
}

fn psnr(ours: &[u8], theirs: &[u8]) -> f64 {
    let squares: u64 = ours
        .iter()
        .zip(theirs)
        .map(|(&a, &b)| u64::from(a.abs_diff(b)).pow(2))
        .sum();
    if squares == 0 {
        return f64::INFINITY;
    }
    10.0 * (255.0_f64 * 255.0 * ours.len() as f64 / squares as f64).log10()
}

fn check(name: &str, floor: f64) {
    let Some((stream, reference)) = fixture(name) else {
        eprintln!("{name}: fixture missing; skipped");
        return;
    };
    let decoded = decode(&stream, 4096);
    let (width, height) = (usize::from(decoded.size.0), usize::from(decoded.size.1));
    let frame_bytes = width * height + 2 * width.div_ceil(2) * height.div_ceil(2);
    let expected: Vec<_> = reference.chunks(frame_bytes).collect();
    assert_eq!(
        decoded.frames.len(),
        expected.len(),
        "{name}: picture count"
    );
    for (index, (ours, theirs)) in decoded.frames.iter().zip(&expected).enumerate() {
        assert_eq!(ours.len(), frame_bytes, "{name}: picture {index} size");
        let luma = width * height;
        let chroma = width.div_ceil(2) * height.div_ceil(2);
        for (plane, range) in [
            ("Y", 0..luma),
            ("Cb", luma..luma + chroma),
            ("Cr", luma + chroma..frame_bytes),
        ] {
            let value = psnr(&ours[range.clone()], &theirs[range]);
            assert!(
                value >= floor,
                "{name}: picture {index} ({:?}) {plane} PSNR {value:.2} dB",
                decoded.types[index]
            );
        }
    }
}

#[test]
fn intra_with_default_tools_matches_reference() {
    check("intra-default", 50.0);
}

#[test]
fn progressive_ipb_matches_reference() {
    check("ipb-progressive", 50.0);
}

#[test]
fn interlaced_corpus_tools_match_reference() {
    check("ipb-corpus-tools", 50.0);
}

#[test]
fn odd_size_is_cropped_and_matches_reference() {
    check("ipb-odd-size", 50.0);
}

#[test]
fn skipped_p_macroblocks_match_reference() {
    check("p-only-skips", 50.0);
}

#[test]
fn output_does_not_depend_on_chunking_and_break_resumes() {
    let Some((stream, _)) = fixture("ipb-corpus-tools") else {
        return;
    };
    let whole = decode(&stream, stream.len());
    let bytewise = decode(&stream, 1);
    assert_eq!(whole.frames, bytewise.frames);

    // Stopping after every picture and resuming yields the same pictures.
    let mut frames = Vec::new();
    let mut decoder = Decoder::new(DecoderLimits::MAIN_LEVEL);
    let mut emit = |picture: Picture<'_>| {
        frames.push(picture.yuv420p.to_vec());
        ControlFlow::Break(())
    };
    let mut flow = decoder.push(&stream, &mut emit);
    while matches!(flow, Ok(ControlFlow::Break(()))) {
        flow = decoder.push(&[], &mut emit);
    }
    let mut flow = decoder.finish(&mut emit);
    while matches!(flow, Ok(ControlFlow::Break(()))) {
        flow = decoder.finish(&mut emit);
    }
    assert!(flow.is_ok());
    assert_eq!(frames, whole.frames);
}
