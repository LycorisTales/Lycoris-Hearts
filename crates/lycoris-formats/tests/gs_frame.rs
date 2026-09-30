//! GS freeze decode tests.
//!
//! The synthetic fixtures build a freeze and a privileged register page by
//! hand, so every expected pixel can be recomputed from the register values
//! without a console. The one real-asset test is opt-in through
//! `LYCORIS_SAVESTATE_DIR` and prints why it skipped otherwise.
use lycoris_formats::gs::Layout;
use lycoris_formats::gs_frame::{
    self, FrameRead, FramebufferFormat, GsFreeze, PRIVILEGED_BYTES, PresentedPicture,
    PrivilegedRegisters, SUPPORTED_LAYOUTS, VRAM_BYTES, freeze_bytes, header_bytes,
};
use std::{env, fs, io, path::PathBuf};

/// The version the synthetic fixtures are built at.
const STATE_VERSION: u32 = 8;

fn missing(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("test fixture: {what}"))
}

/// The error a call was supposed to produce; a success is the test failing.
fn rejection<T>(result: io::Result<T>, what: &str) -> io::Error {
    match result {
        Err(error) => error,
        Ok(_) => panic!("{what} should have been refused"),
    }
}

fn header() -> io::Result<usize> {
    header_bytes(STATE_VERSION).ok_or_else(|| missing("version 8 has no layout"))
}

fn put_u64(bytes: &mut [u8], at: usize, value: u64) {
    bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

/// A freeze with a valid version word and a zeroed drawing environment.
fn blank_freeze() -> io::Result<Vec<u8>> {
    let total = freeze_bytes(STATE_VERSION).ok_or_else(|| missing("version 8 has no layout"))?;
    let mut bytes = vec![0u8; total];
    bytes[0..4].copy_from_slice(&STATE_VERSION.to_le_bytes());
    // Q is the last word; a live GS holds 1.0 after a flush.
    bytes[total - 4..].copy_from_slice(&1.0f32.to_le_bytes());
    Ok(bytes)
}

/// Write one PSMCT32 pixel into a freeze's VRAM through the GS address rule.
fn put_psmct32(
    bytes: &mut [u8],
    base_word: usize,
    pages: usize,
    x: usize,
    y: usize,
    rgba: [u8; 4],
) -> io::Result<()> {
    let word = base_word + Layout::Psmct32.address(x, y, pages)?;
    let at = header()? + word * 4;
    bytes[at..at + 4].copy_from_slice(&rgba);
    Ok(())
}

/// Build the DISPFB register value from its fields.
fn dispfb(fbp: u64, fbw: u64, psm: u64, dbx: u64, dby: u64) -> u64 {
    fbp | (fbw << 9) | (psm << 15) | (dbx << 32) | (dby << 43)
}

/// Build the DISPLAY register value; `dw`/`dh` are the raw fields (size - 1).
fn display(dx: u64, dy: u64, magh: u64, magv: u64, dw: u64, dh: u64) -> u64 {
    dx | (dy << 12) | (magh << 23) | (magv << 27) | (dw << 32) | (dh << 44)
}

fn blank_privileged() -> Vec<u8> {
    let mut page = vec![0u8; PRIVILEGED_BYTES];
    put_u64(&mut page, 0x00, 1 << 2);
    put_u64(&mut page, 0x1000, 0x0000_0000_5500_000C);
    page
}

#[test]
fn header_registers_decode_from_their_documented_offsets() -> io::Result<()> {
    let mut bytes = blank_freeze()?;
    put_u64(&mut bytes, 0x04, 0x356);
    put_u64(&mut bytes, 0x24, 0x0000_0080_0000_8080); // TEXA
    // Context 1 at 0x7C, context 2 at 0xDC.
    put_u64(&mut bytes, 0x7C, 0x0000_7300_0000_6E00); // XYOFFSET
    put_u64(&mut bytes, 0x7C + 0x30, 0x01BF_0000_027F_0000); // SCISSOR
    put_u64(&mut bytes, 0x7C + 0x50, 0x0000_0000_0009_0101); // FRAME
    put_u64(&mut bytes, 0x7C + 0x58, 0x0000_0001_0100_0000); // ZBUF
    put_u64(&mut bytes, 0xDC + 0x08, 0x0000_0006_2001_31E0); // TEX0 context 2
    put_u64(&mut bytes, 0x13C, 0x3F80_0000_80FF_FFFF); // RGBAQ

    let freeze = GsFreeze::parse(&bytes)?;
    assert_eq!(freeze.state_version(), STATE_VERSION);
    assert_eq!(freeze.environment().prim, 0x356);
    assert_eq!(freeze.environment().texa, 0x0000_0080_0000_8080);

    let one = &freeze.contexts()[0];
    assert_eq!(one.xyoffset.ofx, 0x6E00);
    assert_eq!(one.xyoffset.ofy, 0x7300);
    assert_eq!((one.scissor.scax0, one.scissor.scax1), (0, 0x27F));
    assert_eq!((one.scissor.scay0, one.scissor.scay1), (0, 0x1BF));
    assert_eq!(one.frame.fbp, 0x101);
    assert_eq!(one.frame.fbw, 9);
    assert_eq!(one.frame.psm, 0);
    assert_eq!(one.zbuf.psm, 1);
    assert_eq!(one.zbuf.zmsk, 1);

    let two = &freeze.contexts()[1];
    assert_eq!(two.tex0.tbp0, 0x31E0);
    assert_eq!(two.tex0.tbw, 4);
    assert_eq!(two.tex0.psm, 0);
    assert_eq!(two.tex0.tw, 8);
    assert_eq!(two.tex0.th, 8);

    assert_eq!(freeze.vertex().rgbaq, 0x3F80_0000_80FF_FFFF);
    assert!((freeze.q() - 1.0).abs() < f32::EPSILON);
    assert_eq!(freeze.vram().len(), VRAM_BYTES);
    Ok(())
}

#[test]
fn psmct32_display_frame_reads_the_pixels_the_address_rule_wrote() -> io::Result<()> {
    let mut bytes = blank_freeze()?;
    let base_word = 4 * 2048; // FBP = 4
    for y in 0..8usize {
        for x in 0..8usize {
            let value = (y * 8 + x) as u8;
            put_psmct32(
                &mut bytes,
                base_word,
                1,
                x,
                y,
                [value, value.wrapping_add(1), value.wrapping_add(2), 0x80],
            )?;
        }
    }
    let mut page = blank_privileged();
    put_u64(&mut page, 0x00, (1 << 2) | 2); // circuit 2 only
    put_u64(&mut page, 0x90, dispfb(4, 1, 0, 0, 0));
    put_u64(&mut page, 0xA0, display(0, 0, 0, 0, 7, 7)); // 8x8, MAGH/MAGV = 1

    let freeze = GsFreeze::parse(&bytes)?;
    let registers = PrivilegedRegisters::from_page(&page)?;
    let frame = gs_frame::displayed_frame(&freeze, &registers)?;

    assert_eq!((frame.width, frame.height), (8, 8));
    assert_eq!(frame.circuits.len(), 1);
    assert_eq!(frame.circuits[0].circuit, 2);
    assert_eq!(frame.circuits[0].format, FramebufferFormat::Psmct32);
    assert!(!frame.half_height_read);
    for y in 0..8usize {
        for x in 0..8usize {
            let at = (y * 8 + x) * 4;
            let value = (y * 8 + x) as u8;
            assert_eq!(
                &frame.rgba[at..at + 4],
                &[value, value.wrapping_add(1), value.wrapping_add(2), 0xFF],
                "display pixel {x},{y}"
            );
            // The raw circuit frame keeps the GS alpha byte, not an opacity.
            assert_eq!(frame.circuits[0].rgba[at + 3], 0x80);
            assert_eq!(frame.alpha[y * 8 + x], 0x80);
        }
    }
    Ok(())
}

#[test]
fn psmct16_display_frame_expands_five_bit_channels() -> io::Result<()> {
    let mut bytes = blank_freeze()?;
    // PSMCT16 pixel (0,0) of the buffer at page 4 is its halfword 0.
    let at = header()? + (4 * 2048 * 2) * 2;
    // R = 31, G = 0, B = 16, A = 1.
    let value: u16 = 31 | (16 << 10) | 0x8000;
    bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());

    let mut page = blank_privileged();
    put_u64(&mut page, 0x00, (1 << 2) | 2);
    put_u64(&mut page, 0x90, dispfb(4, 1, 2, 0, 0)); // PSM 2 = PSMCT16
    put_u64(&mut page, 0xA0, display(0, 0, 0, 0, 0, 0)); // 1x1

    let freeze = GsFreeze::parse(&bytes)?;
    let registers = PrivilegedRegisters::from_page(&page)?;
    let frame = gs_frame::displayed_frame(&freeze, &registers)?;

    assert_eq!((frame.width, frame.height), (1, 1));
    assert_eq!(frame.circuits[0].format, FramebufferFormat::Psmct16);
    assert_eq!(&frame.rgba[0..4], &[31 << 3, 0, 16 << 3, 0xFF]);
    assert_eq!(frame.alpha[0], 0x80);
    Ok(())
}

#[test]
fn psmct16_and_16s_decode_distinct_block_order_across_four_pages() -> io::Result<()> {
    // A synthetic halfword ramp encodes its own address in RGB. Decoding it
    // therefore exercises every pixel and both horizontal/vertical page strides.
    // Expected row-major address fingerprints come from the pinned Play!
    // reference identified in src/gs_tables.rs, not from our address helpers.
    let mut bytes = blank_freeze()?;
    let start = header()? + 4 * 8192;
    for address in 0..128 * 128 {
        let value = u16::try_from(address).map_err(io::Error::other)? | 0x8000;
        let at = start + address * 2;
        bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    let freeze = GsFreeze::parse(&bytes)?;
    for (psm, format, expected) in [
        (
            2,
            FramebufferFormat::Psmct16,
            "36d19d7c249dbc19cf3beaa0a00aa24eea0d65d4388befc3fe208ebda6eb775d",
        ),
        (
            10,
            FramebufferFormat::Psmct16s,
            "2b2c3a3b6edb785b76ea3fcc993ac828bc2cfa85d370d785eb0860b424ed40d4",
        ),
    ] {
        let mut page = blank_privileged();
        put_u64(&mut page, 0x00, (1 << 2) | 2);
        put_u64(&mut page, 0x90, dispfb(4, 2, psm, 0, 0));
        put_u64(&mut page, 0xA0, display(0, 0, 0, 0, 127, 127));
        let registers = PrivilegedRegisters::from_page(&page)?;
        let frame = gs_frame::displayed_frame(&freeze, &registers)?;
        assert_eq!((frame.width, frame.height), (128, 128));
        assert_eq!(frame.circuits[0].format, format);
        assert!(frame.alpha.iter().all(|alpha| *alpha == 0x80));
        let mut fingerprint = lycoris_core::sha256::Sha256::new();
        for pixel in frame.rgba.chunks_exact(4) {
            let address = u32::from(pixel[0] >> 3)
                | (u32::from(pixel[1] >> 3) << 5)
                | (u32::from(pixel[2] >> 3) << 10);
            fingerprint.update(&address.to_le_bytes());
        }
        assert_eq!(fingerprint.finish_hex(), expected, "{format:?}");
    }
    Ok(())
}

#[test]
fn pmode_merges_the_two_circuits_on_the_zero_to_0x80_alpha_scale() -> io::Result<()> {
    let mut bytes = blank_freeze()?;
    // Circuit 1 at FBP 4, circuit 2 at FBP 8; one pixel each.
    put_psmct32(&mut bytes, 4 * 2048, 1, 0, 0, [200, 100, 0, 0x40])?;
    put_psmct32(&mut bytes, 8 * 2048, 1, 0, 0, [0, 0, 200, 0x10])?;

    let mut page = blank_privileged();
    // Both circuits on, MMOD = 0 (use circuit 1's alpha), AMOD = 0, SLBG = 0.
    put_u64(&mut page, 0x00, (1 << 2) | 1 | 2);
    put_u64(&mut page, 0x70, dispfb(4, 1, 0, 0, 0));
    put_u64(&mut page, 0x80, display(0, 0, 0, 0, 0, 0));
    put_u64(&mut page, 0x90, dispfb(8, 1, 0, 0, 0));
    put_u64(&mut page, 0xA0, display(0, 0, 0, 0, 0, 0));

    let freeze = GsFreeze::parse(&bytes)?;
    let frame = gs_frame::displayed_frame(&freeze, &PrivilegedRegisters::from_page(&page)?)?;
    assert_eq!(frame.circuits.len(), 2);
    // Alpha 0x40 of 0x80 is exactly half.
    assert_eq!(&frame.rgba[0..4], &[100, 50, 100, 0xFF]);
    // AMOD = 0 keeps circuit 1's alpha byte.
    assert_eq!(frame.alpha[0], 0x40);

    // MMOD = 1 with ALP = 0x80 makes circuit 1 opaque; AMOD = 1 outputs
    // circuit 2's alpha instead.
    put_u64(
        &mut page,
        0x00,
        (1 << 2) | 1 | 2 | (1 << 5) | (1 << 6) | (0x80 << 8),
    );
    let frame = gs_frame::displayed_frame(&freeze, &PrivilegedRegisters::from_page(&page)?)?;
    assert_eq!(&frame.rgba[0..4], &[200, 100, 0, 0xFF]);
    assert_eq!(frame.alpha[0], 0x10);

    // SLBG = 1 blends circuit 1 over BGCOLOR instead of circuit 2.
    put_u64(&mut page, 0x00, (1 << 2) | 1 | 2 | (1 << 7));
    put_u64(&mut page, 0xE0, 0x00FF_FFFF); // white background
    let frame = gs_frame::displayed_frame(&freeze, &PrivilegedRegisters::from_page(&page)?)?;
    assert_eq!(&frame.rgba[0..4], &[227, 177, 127, 0xFF]);

    // Circuits that do not land on the same raster are reported, not padded.
    put_u64(&mut page, 0x00, (1 << 2) | 1 | 2);
    put_u64(&mut page, 0xA0, display(0, 0, 0, 0, 1, 0));
    let registers = PrivilegedRegisters::from_page(&page)?;
    let error = rejection(
        gs_frame::displayed_frame(&freeze, &registers),
        "a merge of two different rasters",
    );
    assert!(error.to_string().contains("different sizes"), "{error}");
    Ok(())
}

#[test]
fn interlace_with_frame_mode_reads_half_the_display_lines() -> io::Result<()> {
    let mut bytes = blank_freeze()?;
    for y in 0..32usize {
        put_psmct32(&mut bytes, 4 * 2048, 1, 0, y, [y as u8, 0, 0, 0x80])?;
    }
    let mut page = blank_privileged();
    put_u64(&mut page, 0x00, (1 << 2) | 2);
    put_u64(&mut page, 0x90, dispfb(4, 1, 0, 0, 0));
    put_u64(&mut page, 0xA0, display(0, 0, 0, 0, 0, 31)); // 1 x 32

    let freeze = GsFreeze::parse(&bytes)?;

    let frame = gs_frame::displayed_frame(&freeze, &PrivilegedRegisters::from_page(&page)?)?;
    assert_eq!((frame.width, frame.height), (1, 32));
    assert!(!frame.half_height_read);

    put_u64(&mut page, 0x20, 0b11); // SMODE2: INT = 1, FFMD = 1
    let frame = gs_frame::displayed_frame(&freeze, &PrivilegedRegisters::from_page(&page)?)?;
    assert_eq!((frame.width, frame.height), (1, 16));
    assert!(frame.half_height_read);

    assert_eq!(frame.rgba[4], 1);

    // INT = 1 alone (FFMD = 0) is a full-height read.
    put_u64(&mut page, 0x20, 0b01);
    let frame = gs_frame::displayed_frame(&freeze, &PrivilegedRegisters::from_page(&page)?)?;
    assert_eq!(frame.height, 32);
    Ok(())
}

/// A freeze whose display buffer is 128 pixels wide (`FBW` = 2) at `FBP` = 4,
/// carrying a known line pattern: buffer line `y` has red = `y` in its first
/// four columns. `frame_fbp` is where the drawing target sits, which is the only
/// thing in a freeze that bounds the display buffer from above.
///
/// The arithmetic is exact and small enough to check by hand. Base word is
/// `4 * 2048` = 8192 and a 128-pixel PSMCT32 line is 128 words, so a 16-line
/// field read ends at word 10240 (`FBP` 5) and a 32-line whole frame at 12288
/// (`FBP` 6) — the same shape as the console fixtures, where the drawing target
/// begins exactly where the field read ends.
fn line_pattern_freeze(frame_fbp: u64) -> io::Result<Vec<u8>> {
    let mut bytes = blank_freeze()?;
    put_u64(&mut bytes, 0x7C + 0x50, frame_fbp | (2 << 16)); // FRAME_1: FBW = 2
    for y in 0..32usize {
        for x in 0..4usize {
            put_psmct32(&mut bytes, 4 * 2048, 2, x, y, [y as u8, 0, 0, 0x80])?;
        }
    }
    Ok(bytes)
}

/// A privileged page displaying that buffer as 128x32 through circuit 2.
fn line_pattern_page(smode2: u64) -> Vec<u8> {
    let mut page = blank_privileged();
    put_u64(&mut page, 0x00, (1 << 2) | 2);
    put_u64(&mut page, 0x20, smode2);
    put_u64(&mut page, 0x90, dispfb(4, 2, 0, 0, 0));
    put_u64(&mut page, 0xA0, display(0, 0, 0, 0, 127, 31)); // 128 x 32, MAG 1
    page
}

/// Red channel of the first pixel of each decoded line.
fn line_values(frame: &gs_frame::DisplayedFrame) -> Vec<u8> {
    (0..frame.height as usize)
        .map(|y| frame.rgba[y * frame.width as usize * 4])
        .collect()
}

#[test]
fn the_field_read_and_the_whole_frame_read_take_different_buffer_lines() -> io::Result<()> {
    let bytes = line_pattern_freeze(5)?;
    let freeze = GsFreeze::parse(&bytes)?;
    let registers = PrivilegedRegisters::from_page(&line_pattern_page(0b11))?;

    let field = gs_frame::displayed_frame(&freeze, &registers)?;
    assert_eq!((field.width, field.height), (128, 16));
    assert_eq!(field.read, FrameRead::Field);
    assert!(field.half_height_read);
    assert_eq!(line_values(&field), (0..16u8).collect::<Vec<_>>());

    // The whole-frame read takes every line DISPLAY covers, in buffer order.
    let whole = gs_frame::displayed_frame_read(&freeze, &registers, FrameRead::WholeFrame)?;
    assert_eq!((whole.width, whole.height), (128, 32));
    assert_eq!(whole.read, FrameRead::WholeFrame);
    assert_eq!(line_values(&whole), (0..32u8).collect::<Vec<_>>());
    // The field read is exactly the first half of it, not every other line.
    assert_eq!(&whole.rgba[..field.rgba.len()], field.rgba.as_slice());
    Ok(())
}

#[test]
fn the_presented_picture_is_the_field_read_and_the_report_says_why() -> io::Result<()> {
    // FRAME_1 at FBP 5 is word 10240, exactly where the 16-line field read ends,
    // so a 32-line whole frame would overrun the drawing target: the buffer
    // holds one half-height picture, not two interleaved fields.
    let bytes = line_pattern_freeze(5)?;
    let freeze = GsFreeze::parse(&bytes)?;
    let registers = PrivilegedRegisters::from_page(&line_pattern_page(0b11))?;
    let decoded = gs_frame::full_frame(&freeze, &registers)?;

    assert_eq!(decoded.presented, PresentedPicture::FieldRead);
    assert_eq!(decoded.presented.read(), FrameRead::Field);
    assert_eq!((decoded.field.width, decoded.field.height), (128, 16));
    assert_eq!(
        (decoded.whole_frame.width, decoded.whole_frame.height),
        (128, 32)
    );
    assert!(!decoded.whole_frame_would_fit);

    let extent = decoded
        .extents
        .first()
        .ok_or_else(|| missing("no buffer extent"))?;
    assert_eq!(extent.circuit, 2);
    assert_eq!(extent.base_word, 8192);
    assert_eq!(extent.words_per_line, 128);
    assert_eq!((extent.field_lines, extent.whole_frame_lines), (16, 32));
    assert_eq!(extent.field_end_word, 10240);
    assert_eq!(extent.whole_frame_end_word, 12288);
    assert_eq!(extent.next_allocation_register.as_deref(), Some("FRAME_1"));
    assert_eq!(extent.next_allocation_word, Some(10240));
    assert_eq!(extent.whole_frame_fits, Some(false));
    assert!(decoded.reason.contains("overrun"), "{}", decoded.reason);
    assert!(decoded.reason.contains("FRAME_1"), "{}", decoded.reason);
    assert!(
        decoded
            .reason
            .contains("Half height read if FFMD + INT enabled"),
        "the reason should quote the CRTC rule: {}",
        decoded.reason
    );

    let roomy = line_pattern_freeze(6)?;
    let freeze = GsFreeze::parse(&roomy)?;
    let decoded = gs_frame::full_frame(&freeze, &registers)?;
    assert_eq!(decoded.presented, PresentedPicture::FieldRead);
    assert!(decoded.whole_frame_would_fit);
    assert_eq!(
        decoded
            .extents
            .first()
            .ok_or_else(|| missing("no buffer extent"))?
            .whole_frame_fits,
        Some(true)
    );
    assert!(
        decoded.reason.contains("room for one"),
        "{}",
        decoded.reason
    );
    Ok(())
}

#[test]
fn without_interlaced_frame_mode_the_two_reads_are_one_presented_picture() -> io::Result<()> {
    let bytes = line_pattern_freeze(6)?;
    let freeze = GsFreeze::parse(&bytes)?;
    let registers = PrivilegedRegisters::from_page(&line_pattern_page(0b10))?;
    let decoded = gs_frame::full_frame(&freeze, &registers)?;

    assert_eq!(decoded.presented, PresentedPicture::WholeFrame);
    assert!(!decoded.field.half_height_read);
    assert_eq!(decoded.field.height, 32);
    assert_eq!(decoded.whole_frame.height, 32);
    assert_eq!(decoded.field.rgba, decoded.whole_frame.rgba);
    assert!(!decoded.whole_frame_would_fit);
    assert!(
        decoded.reason.contains("same 128x32 picture"),
        "{}",
        decoded.reason
    );
    Ok(())
}

#[test]
fn a_freeze_of_another_version_or_size_is_refused() -> io::Result<()> {
    let mut bytes = blank_freeze()?;
    bytes[0..4].copy_from_slice(&7u32.to_le_bytes());
    let error = rejection(GsFreeze::parse(&bytes), "freeze version 7");
    assert!(
        error.to_string().contains("state version 7"),
        "message should name the version: {error}"
    );

    // Version 9 is an established layout, but a version-9 word on a
    // version-8-sized file is still refused: size is checked with version.
    bytes[0..4].copy_from_slice(&9u32.to_le_bytes());
    let error = rejection(GsFreeze::parse(&bytes), "a short version-9 freeze");
    assert!(error.to_string().contains("425 header"), "{error}");
    assert_eq!(header_bytes(9), Some(425));
    assert_eq!(freeze_bytes(9), Some(425 + VRAM_BYTES + 84));
    assert_eq!(SUPPORTED_LAYOUTS.len(), 2);

    let mut short = blank_freeze()?;
    short.truncate(short.len() - 8);
    let error = rejection(GsFreeze::parse(&short), "a truncated VRAM body");
    assert!(
        error.to_string().contains("exactly"),
        "message should state the required size: {error}"
    );

    // A header-only file cannot even reach VRAM.
    let whole = blank_freeze()?;
    let error = rejection(GsFreeze::parse(&whole[..header()?]), "a header-only freeze");
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    Ok(())
}

#[test]
fn an_unreadable_display_format_is_named_rather_than_approximated() -> io::Result<()> {
    let bytes = blank_freeze()?;
    let mut page = blank_privileged();
    put_u64(&mut page, 0x00, (1 << 2) | 2);
    put_u64(&mut page, 0x90, dispfb(4, 1, 0x13, 0, 0)); // PSMT8 cannot be displayed
    put_u64(&mut page, 0xA0, display(0, 0, 0, 0, 7, 7));
    let freeze = GsFreeze::parse(&bytes)?;
    let registers = PrivilegedRegisters::from_page(&page)?;
    let error = rejection(
        gs_frame::displayed_frame(&freeze, &registers),
        "a PSMT8 display buffer",
    );
    assert!(error.to_string().contains("0x13"), "{error}");
    Ok(())
}

#[test]
fn a_page_whose_crtmd_is_not_one_is_not_a_privileged_page() {
    let mut page = blank_privileged();
    put_u64(&mut page, 0x00, 0);
    let error = rejection(PrivilegedRegisters::from_page(&page), "a page with CRTMD 0");
    assert!(error.to_string().contains("CRTMD"), "{error}");
    let error = rejection(
        PrivilegedRegisters::from_page(&page[..0x100]),
        "a short privileged page",
    );
    assert!(error.to_string().contains("8192"), "{error}");
}

#[test]
fn the_privileged_page_is_located_inside_a_larger_blob_by_its_shape() -> io::Result<()> {
    let mut page = blank_privileged();
    put_u64(&mut page, 0x00, (1 << 2) | 2);
    put_u64(&mut page, 0x20, 0b10);
    put_u64(&mut page, 0x90, dispfb(117, 10, 0, 0, 0));
    put_u64(&mut page, 0xA0, display(312, 51, 1, 0, 1279, 447));

    // Deterministic non-zero filler either side, so the page is the only
    // region with the hardware's zero shape.
    let mut blob = Vec::new();
    let mut seed = 0x1234_5678u32;
    let mut noise = |count: usize, into: &mut Vec<u8>| {
        for _ in 0..count {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            into.push(((seed >> 16) as u8) | 1);
        }
    };
    noise(4096, &mut blob);
    let expected = blob.len();
    blob.extend_from_slice(&page);
    noise(4096, &mut blob);

    let (at, registers) = PrivilegedRegisters::locate(&blob)?;
    assert_eq!(at, expected);
    assert!(registers.pmode.en2 && !registers.pmode.en1);
    assert!(registers.smode2.frame_mode && !registers.smode2.interlace);
    assert!(!registers.smode2.half_height_read());
    assert_eq!(registers.dispfb[1].fbp, 117);
    assert_eq!(registers.dispfb[1].width_pixels(), 640);
    assert_eq!(registers.dispfb[1].base_word(), 117 * 2048);
    assert_eq!(registers.display[1].render_width(), 640);
    assert_eq!(registers.display[1].render_height(), 448);

    // Two copies is an ambiguity the caller is told about, not resolved.
    let mut doubled = blob.clone();
    doubled.extend_from_slice(&page);
    noise(4096, &mut doubled);
    let error = rejection(PrivilegedRegisters::locate(&doubled), "two candidate pages");
    assert!(error.to_string().contains("candidate"), "{error}");

    let error = rejection(PrivilegedRegisters::locate(&[0u8; 64]), "an empty blob");
    assert!(error.to_string().contains("no GS privileged"), "{error}");
    Ok(())
}

/// Width and height from a PNG's IHDR, without pulling in an image decoder.
fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || &bytes[0..8] != b"\x89PNG\r\n\x1a\n" || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    Some((width, height))
}

#[test]
fn real_savestate_frame_matches_the_screenshot_or_a_documented_crtc_size() -> io::Result<()> {
    const DOCUMENTED: [(u32, u32); 2] = [(640, 448), (640, 224)];
    let Some(directory) = env::var_os("LYCORIS_SAVESTATE_DIR").map(PathBuf::from) else {
        println!(
            "skipped: LYCORIS_SAVESTATE_DIR is unset; point it at a directory produced by \
             scripts/extract-savestate.py to run this against a console capture"
        );
        return Ok(());
    };
    let gs = directory.join("GS.bin");
    let structures = directory.join("PCSX2 Internal Structures.dat");
    if !gs.is_file() || !structures.is_file() {
        println!(
            "skipped: {} does not hold both GS.bin and PCSX2 Internal Structures.dat",
            directory.display()
        );
        return Ok(());
    }
    let gs_bytes = fs::read(&gs)?;
    let structure_bytes = fs::read(&structures)?;
    let freeze = GsFreeze::parse(&gs_bytes)?;
    let (_, registers) = PrivilegedRegisters::locate(&structure_bytes)?;
    let frame = gs_frame::displayed_frame(&freeze, &registers)?;

    let screenshot = fs::read(directory.join("Screenshot.png"))
        .ok()
        .and_then(|bytes| png_size(&bytes));
    println!(
        "displayed frame {}x{}; embedded screenshot {screenshot:?}",
        frame.width, frame.height
    );
    let matches_screenshot = screenshot == Some((frame.width, frame.height));
    assert!(
        matches_screenshot || DOCUMENTED.contains(&(frame.width, frame.height)),
        "displayed frame {}x{} is neither the embedded screenshot size {screenshot:?} nor a \
         documented CRTC size {DOCUMENTED:?}",
        frame.width,
        frame.height
    );
    assert_eq!(
        frame.rgba.len(),
        (frame.width as usize) * (frame.height as usize) * 4
    );
    Ok(())
}
