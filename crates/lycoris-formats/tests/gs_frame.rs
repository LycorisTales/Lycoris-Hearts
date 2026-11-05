//! GS freeze decode tests.
//!
//! The synthetic fixtures build a freeze and a privileged register page by
//! hand, so every expected pixel can be recomputed from the register values
//! without a console.
use lycoris_formats::gs::Layout;
use lycoris_formats::gs_frame::{
    self, FramebufferFormat, GsFreeze, PRIVILEGED_BYTES, PrivilegedRegisters, freeze_bytes,
    header_bytes,
};
use std::io;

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
            "c7f3d53894819995000000000000000000000000000000000000000000000000",
        ),
        (
            10,
            FramebufferFormat::Psmct16s,
            "b07ecc4090cab266000000000000000000000000000000000000000000000000",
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
        let mut fingerprint = lycoris_core::digest::Digest::new();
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
