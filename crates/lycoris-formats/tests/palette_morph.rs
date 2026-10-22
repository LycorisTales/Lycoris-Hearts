use lycoris_formats::{
    chain::{Segment, segments},
    palette_morph::{self, Limits},
};
use std::io;

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn first<'a>(package: &'a [u8]) -> io::Result<Segment<'a>> {
    segments(package, 4)?
        .into_iter()
        .next()
        .ok_or_else(|| invalid("missing segment"))
}
fn put(package: &mut [u8], at: usize, bytes: &[u8]) {
    package[at..at + bytes.len()].copy_from_slice(bytes);
}
fn colour(package: &mut [u8], at: usize, rgba: [f32; 4]) {
    for (lane, value) in rgba.iter().enumerate() {
        put(package, at + lane * 4, &value.to_le_bytes());
    }
}

fn package() -> Vec<u8> {
    let mut data = vec![0u8; 0x600];
    put(&mut data, 0, b"FPS\0");
    put(&mut data, 4, &0x5f0u32.to_le_bytes());
    // Palette-morph table pointer at payload +0x4C, table at payload 0x100.
    put(&mut data, 0x5c, &0x100u32.to_le_bytes());
    data
}

/// One record at payload `at`, with its float blocks placed `param` bytes on.
#[allow(clippy::too_many_arguments)]
fn record(
    data: &mut [u8],
    at: usize,
    slot: i16,
    base: i16,
    morph: i16,
    parameter: f32,
    param_offset: u32,
    stride: u32,
) {
    let start = 0x10 + at;
    put(data, start + 0x08, &0xa5a5a5a5u32.to_le_bytes());
    put(data, start + 0x0c, &parameter.to_le_bytes());
    put(data, start + 0x10, &slot.to_le_bytes());
    put(data, start + 0x12, &base.to_le_bytes());
    put(data, start + 0x14, &morph.to_le_bytes());
    put(data, start + 0x16, &7i16.to_le_bytes());
    put(data, start + 0x18, &param_offset.to_le_bytes());
    put(data, start + 0x1c, &stride.to_le_bytes());
}

/// The write-back converts with `vftoi0` and keeps the low byte, so it truncates
/// toward zero and wraps outside 0..255 wherever the engine does not clamp.
#[test]
fn base_write_back_truncates_and_is_flat_in_stored_order() -> io::Result<()> {
    let mut data = package();
    put(&mut data, 0x110, &1u32.to_le_bytes());
    record(&mut data, 0x104, 5, 4, 0, 0.0, 0x40, 0x20);
    let base = 0x10 + 0x144;
    colour(&mut data, base, [127.9, 0.5, 254.999, 128.0]);
    colour(&mut data, base + 16, [-1.0, -0.5, 300.0, 255.0]);
    colour(&mut data, base + 32, [0.0, 1.0, 2.0, 3.0]);
    colour(&mut data, base + 48, [10.0, 20.0, 30.0, 40.0]);
    let segment = first(&data)?;
    let all = palette_morph::records(&segment, 16)?;
    let mut storage = vec![0xeeu8; 32];
    let applied =
        palette_morph::apply(segment.payload(), &all[0], &mut storage, Limits::default())?;
    assert_eq!(applied.entries_written, 4);
    assert_eq!(applied.entries_past_storage, 0);
    assert_eq!(applied.non_finite_lanes, 0);
    // Truncation, not rounding: 127.9 -> 127 where a round would give 128.
    assert_eq!(&storage[0..4], &[127, 0, 254, 128]);
    // Unclamped: -1.0 wraps to 0xFF and 300 wraps to 0x2C. The engine's plain
    // base copy has no vmini/vmax, unlike its morph paths.
    assert_eq!(&storage[4..8], &[0xff, 0, 0x2c, 255]);
    assert_eq!(&storage[8..12], &[0, 1, 2, 3]);
    assert_eq!(&storage[12..16], &[10, 20, 30, 40]);
    // Entry i lands at byte i*4 in raw stored order; nothing else is touched.
    assert!(storage[16..].iter().all(|b| *b == 0xee));

    let mut short = vec![0u8; 8];
    let clipped = palette_morph::apply(segment.payload(), &all[0], &mut short, Limits::default())?;
    assert_eq!(clipped.entries_written, 2);
    assert_eq!(clipped.entries_past_storage, 2);
    Ok(())
}

/// Malformed tables fail explicitly instead of degrading to "no palette morph".
#[test]
fn malformed_tables_are_rejected_rather_than_silently_empty() -> io::Result<()> {
    let empty = package();
    let mut no_table = empty.clone();
    put(&mut no_table, 0x5c, &0u32.to_le_bytes());
    assert!(palette_morph::records(&first(&no_table)?, 16)?.is_empty());
    // A zero or negative count is what `slt at, zero, count` skips.
    for count in [0u32, 0xffff_ffff] {
        let mut data = empty.clone();
        put(&mut data, 0x110, &count.to_le_bytes());
        assert!(palette_morph::records(&first(&data)?, 16)?.is_empty());
    }
    let mut budget = empty.clone();
    put(&mut budget, 0x110, &9u32.to_le_bytes());
    assert!(palette_morph::records(&first(&budget)?, 4).is_err());
    // A stride that cannot pass the fields the engine reads never advances.
    for stride in [0u32, 0x1f] {
        let mut data = empty.clone();
        put(&mut data, 0x110, &1u32.to_le_bytes());
        record(&mut data, 0x104, 5, 1, 0, 0.0, 0x40, stride);
        assert!(palette_morph::records(&first(&data)?, 16).is_err());
    }
    // Negative entry counts and out-of-payload blocks are errors, not zeros.
    let mut negative = empty.clone();
    put(&mut negative, 0x110, &1u32.to_le_bytes());
    record(&mut negative, 0x104, 5, -1, 0, 0.0, 0x40, 0x20);
    assert!(palette_morph::records(&first(&negative)?, 16).is_err());
    let mut outside = empty.clone();
    put(&mut outside, 0x110, &1u32.to_le_bytes());
    record(&mut outside, 0x104, 5, 1, 0, 0.0, 0x0080_0000, 0x20);
    assert!(palette_morph::records(&first(&outside)?, 16).is_err());
    let mut past_end = empty.clone();
    put(&mut past_end, 0x5c, &0x5f0u32.to_le_bytes());
    assert!(palette_morph::records(&first(&past_end)?, 16).is_err());
    let mut long_block = empty;
    put(&mut long_block, 0x110, &1u32.to_le_bytes());
    record(&mut long_block, 0x104, 5, 0x2000, 0, 0.0, 0x40, 0x20);
    assert!(palette_morph::records(&first(&long_block)?, 16).is_err());
    Ok(())
}

#[test]
fn duplicate_palette_ids_keep_distinct_live_record_values() -> io::Result<()> {
    let mut data = package();
    put(&mut data, 0x110, &2u32.to_le_bytes());
    record(&mut data, 0x104, 5, 1, 1, 0.0, 0x100, 0x20);
    record(&mut data, 0x124, 5, 0, 1, 0.0, 0x140, 0x20);
    // Both records have the same +0x3C ID, but each has a distinct +0x5C.
    colour(&mut data, 0x10 + 0x204, [10.0; 4]);
    colour(&mut data, 0x10 + 0x214, [20.0; 4]);
    put(&mut data, 0x10 + 0x224, &[0]);
    colour(&mut data, 0x10 + 0x264, [30.0; 4]);
    put(&mut data, 0x10 + 0x274, &[0]);
    let segment = first(&data)?;
    let all = palette_morph::records(&segment, 16)?;
    assert_eq!(all[0].morph_index(), all[1].morph_index());
    let stored = [0u8; 4];
    let apply = |values: &[palette_morph::RecordLiveValue]| {
        palette_morph::effective_clut_with_record_values(
            segment.payload(),
            &all,
            5,
            &stored,
            Limits::default(),
            &palette_morph::LiveParameters::default(),
            values,
        )
        .map(|(bytes, _)| bytes)
    };
    assert_eq!(apply(&[])?, [10; 4]);
    assert_eq!(
        apply(&[palette_morph::RecordLiveValue::new(all[0].offset, 1.0)])?,
        [30; 4]
    );
    assert_eq!(
        apply(&[palette_morph::RecordLiveValue::new(all[1].offset, 1.0)])?,
        [40; 4]
    );
    assert_eq!(
        apply(&[
            palette_morph::RecordLiveValue::new(all[0].offset, 1.0),
            palette_morph::RecordLiveValue::new(all[1].offset, 1.0),
        ])?,
        [60; 4]
    );
    Ok(())
}
