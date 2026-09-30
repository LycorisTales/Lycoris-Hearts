use lycoris_formats::{
    chain::{Segment, segments},
    palette_morph::{self, Limits, MORPH_EPSILON, Record},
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

#[test]
fn records_chain_three_blocks_and_mark_the_first_record_per_slot() -> io::Result<()> {
    let mut data = package();
    put(&mut data, 0x110, &3u32.to_le_bytes());
    record(&mut data, 0x104, 5, 4, 2, 0.0, 0x40, 0x20);
    record(&mut data, 0x124, 5, 2, 1, 0.5, 0x80, 0x20);
    record(&mut data, 0x144, 9, 1, 0, 0.25, 0x100, 0x20);
    let segment = first(&data)?;
    let all = palette_morph::records(&segment, 16)?;
    assert_eq!(all.len(), 3);
    assert_eq!(all[0].slot, 5);
    assert_eq!(all[0].offset, 0x104);
    assert_eq!(all[0].base_entries, 4);
    assert_eq!(all[0].morph_entries, 2);
    assert_eq!(all[0].variant, 7);
    assert_eq!(all[0].word_08, 0xa5a5_a5a5);
    assert_eq!(all[0].size, 0x20);
    // obj+0x48 = record + record[0x18]; obj+0x4C and obj+0x50 follow by count.
    assert_eq!(all[0].base_at, 0x144);
    assert_eq!(all[0].morph_at, 0x144 + 4 * 16);
    assert_eq!(all[0].index_at, 0x144 + 4 * 16 + 2 * 16);
    assert!(all[0].first_for_slot);
    // Same slot again: the engine leaves obj+0x66 zero and accumulates.
    assert!(!all[1].first_for_slot);
    assert!(all[2].first_for_slot);
    assert_eq!(all[2].slot, 9);
    assert_eq!(all[0].parameter(), 0.0);
    assert_eq!(all[1].parameter(), 0.5);
    Ok(())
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

/// The morph path adds `delta * t` for listed entries only and clamps to 0..255
/// before converting; unlisted entries keep the unclamped base copy.
#[test]
fn morph_path_clamps_only_listed_entries() -> io::Result<()> {
    let mut data = package();
    put(&mut data, 0x110, &1u32.to_le_bytes());
    record(&mut data, 0x104, 5, 3, 2, 0.5, 0x40, 0x20);
    let base = 0x10 + 0x144;
    colour(&mut data, base, [100.0, 100.0, 100.0, 100.0]);
    colour(&mut data, base + 16, [300.0, 10.0, 10.0, 10.0]);
    colour(&mut data, base + 32, [10.0, 10.0, 10.0, 10.0]);
    let morph = base + 3 * 16;
    colour(&mut data, morph, [100.0, -400.0, 400.0, 0.0]);
    colour(&mut data, morph + 16, [2.0, 2.0, 2.0, 2.0]);
    put(&mut data, morph + 32, &[0, 2]);
    let segment = first(&data)?;
    let all = palette_morph::records(&segment, 16)?;
    let mut storage = vec![0u8; 16];
    palette_morph::apply(segment.payload(), &all[0], &mut storage, Limits::default())?;
    // Entry 0 is listed: 100 + delta*0.5, clamped to 0..255.
    assert_eq!(&storage[0..4], &[150, 0, 255, 100]);
    // Entry 1 is not listed, so it takes the unclamped base copy and wraps.
    assert_eq!(&storage[4..8], &[0x2c, 10, 10, 10]);
    // Entry 2 is the second listed one; the cursor only advances on a match.
    assert_eq!(&storage[8..12], &[11, 11, 11, 11]);
    Ok(())
}

#[test]
fn accumulating_records_read_back_current_clut_bytes() -> io::Result<()> {
    let mut data = package();
    put(&mut data, 0x110, &2u32.to_le_bytes());
    record(&mut data, 0x104, 5, 1, 0, 0.0, 0x40, 0x20);
    record(&mut data, 0x124, 5, 0, 1, 1.0, 0x40, 0x20);
    // The second record's blocks: no base entries, one morph delta, one index.
    let blocks = 0x10 + 0x164;
    colour(&mut data, blocks, [10.0, -6.0, 1000.0, 0.0]);
    put(&mut data, blocks + 16, &[1]);
    let segment = first(&data)?;
    let all = palette_morph::records(&segment, 16)?;
    assert!(!all[1].first_for_slot);
    let mut storage = vec![0u8; 12];
    storage[4..8].copy_from_slice(&[5, 5, 5, 5]);
    let applied =
        palette_morph::apply(segment.payload(), &all[1], &mut storage, Limits::default())?;
    assert_eq!(applied.entries_written, 1);
    // 5 + delta, clamped: 15, 0 (clamped from -1), 255 (clamped), 5.
    assert_eq!(&storage[4..8], &[15, 0, 255, 5]);
    assert!(storage[0..4].iter().all(|b| *b == 0));
    // At or below the threshold an accumulating record does nothing at all.
    let mut quiet = data.clone();
    put(
        &mut quiet,
        0x10 + 0x124 + 0x0c,
        &MORPH_EPSILON.to_le_bytes(),
    );
    let quiet_segment = first(&quiet)?;
    let quiet_records = palette_morph::records(&quiet_segment, 16)?;
    let mut untouched = vec![7u8; 12];
    let none = palette_morph::apply(
        quiet_segment.payload(),
        &quiet_records[1],
        &mut untouched,
        Limits::default(),
    )?;
    assert_eq!(none, Default::default());
    assert!(untouched.iter().all(|b| *b == 7));
    Ok(())
}

#[test]
fn effective_clut_applies_every_record_for_one_slot_in_order() -> io::Result<()> {
    let mut data = package();
    put(&mut data, 0x110, &3u32.to_le_bytes());
    record(&mut data, 0x104, 5, 2, 0, 0.0, 0x100, 0x20);
    record(&mut data, 0x124, 5, 0, 1, 1.0, 0x100, 0x20);
    record(&mut data, 0x144, 6, 1, 0, 0.0, 0x100, 0x20);
    let base = 0x10 + 0x204;
    colour(&mut data, base, [1.0, 2.0, 3.0, 4.0]);
    colour(&mut data, base + 16, [5.0, 6.0, 7.0, 8.0]);
    let second = 0x10 + 0x224;
    colour(&mut data, second, [100.0, 0.0, 0.0, 0.0]);
    put(&mut data, second + 16, &[1]);
    let third = 0x10 + 0x244;
    colour(&mut data, third, [9.0, 9.0, 9.0, 9.0]);
    let original = data.clone();
    let segment = first(&data)?;
    let all = palette_morph::records(&segment, 16)?;
    let stored = vec![0u8; 12];
    let (after, applied) =
        palette_morph::effective_clut(segment.payload(), &all, 5, &stored, Limits::default())?;
    assert_eq!(applied.entries_written, 3);
    assert_eq!(&after[0..4], &[1, 2, 3, 4]);
    assert_eq!(&after[4..8], &[105, 6, 7, 8]);
    assert_eq!(&after[8..12], &[0, 0, 0, 0]);
    let (other, _) =
        palette_morph::effective_clut(segment.payload(), &all, 6, &stored, Limits::default())?;
    assert_eq!(&other[0..4], &[9, 9, 9, 9]);
    assert_eq!(data, original);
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

fn textured_package() -> Vec<u8> {
    let mut data = vec![0u8; 0x600];
    put(&mut data, 0, b"FPS\0");
    put(&mut data, 4, &0x5f0u32.to_le_bytes());
    put(&mut data, 0x18, &0x100u32.to_le_bytes()); // first texture, payload-relative
    put(&mut data, 0x50, &1u32.to_le_bytes()); // texture count
    put(&mut data, 0x5c, &0x300u32.to_le_bytes());

    put(&mut data, 0x114, &0u16.to_le_bytes());
    put(&mut data, 0x116, &5u16.to_le_bytes());

    put(&mut data, 0x140, b"FIS\0");
    put(&mut data, 0x152, &32u16.to_le_bytes());
    put(&mut data, 0x15c, &0x110u32.to_le_bytes()); // image header at 0x260
    put(&mut data, 0x160, &0x80u32.to_le_bytes());
    put(&mut data, 0x164, &0x10u32.to_le_bytes());
    put(&mut data, 0x260, &[4, 0, 4, 0]); // 4x4
    put(&mut data, 0x264, &8u32.to_le_bytes()); // 8 stored bytes
    put(&mut data, 0x268, &0x210u32.to_le_bytes()); // image at 0x2e0
    put(&mut data, 0x26c, &0x14u16.to_le_bytes());
    // Palette-morph table at payload 0x300 with one record for slot 5.
    put(&mut data, 0x310, &1u32.to_le_bytes());
    let start = 0x314;
    put(&mut data, start + 0x10, &5i16.to_le_bytes());
    put(&mut data, start + 0x12, &2i16.to_le_bytes());
    put(&mut data, start + 0x18, &0x40u32.to_le_bytes());
    put(&mut data, start + 0x1c, &0x20u32.to_le_bytes());
    colour(&mut data, start + 0x40, [1.0, 2.0, 3.0, 128.0]);
    colour(&mut data, start + 0x50, [4.0, 5.0, 6.0, 64.0]);
    data
}

#[test]
fn package_overrides_name_the_fis_clut_the_engine_replaces() -> io::Result<()> {
    let mut data = textured_package();

    put(&mut data, 0x1e0, &[9, 9, 9, 9, 8, 8, 8, 8]);
    let segment = first(&data)?;
    let rows = palette_morph::package_overrides(&data, &segment, Limits::default())?;
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.slot, 5);
    assert_eq!(row.records, 1);
    assert_eq!(row.texture_offset, Some(0x110));
    assert_eq!(row.fis_offset, Some(0x140));
    assert_eq!(row.storage_entries, 32);
    assert_eq!(row.applied.entries_written, 2);
    assert_eq!(row.changed_entries, 2);
    assert_eq!(row.unresolved, None);

    let image = lycoris_formats::fis::parse(&data, 0x140, 4096)?;
    let (after, _) = palette_morph::effective_clut(
        segment.payload(),
        &palette_morph::records(&segment, 16)?,
        5,
        image.palette_storage,
        Limits::default(),
    )?;
    assert_eq!(&after[0..8], &[1, 2, 3, 128, 4, 5, 6, 64]);
    let overridden = image.indexed_rgba_with_storage(&data, &after, 0, 16, 0);
    let stored_only = image.indexed_rgba(&data, 0, 16, 0);
    // Both paths agree about the upload gate; only the colours can differ.
    assert_eq!(overridden.is_err(), stored_only.is_err());
    assert!(
        image
            .indexed_rgba_with_storage(&data, &after[..16], 0, 16, 0)
            .is_err()
    );
    // A record whose slot names no texture is reported, never guessed.
    let mut missing = data.clone();
    put(&mut missing, 0x116, &6u16.to_le_bytes());
    let unresolved =
        palette_morph::package_overrides(&missing, &first(&missing)?, Limits::default())?;
    assert!(unresolved[0].unresolved.is_some());
    assert_eq!(unresolved[0].fis_offset, None);
    Ok(())
}

/// Real-asset coverage. Skips with a printed reason when `LYCORIS_GAME_PATH` is
/// unset; no game bytes are copied into the repository and there is no default
/// source. Ridley's face carries the ten palette-morph records the model /
/// animation formats audit records for it.
#[test]
fn ridley_face_reports_ten_palette_morph_records() -> io::Result<()> {
    use lycoris_formats::{
        chain::segments,
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs::Vfs,
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let path = std::path::PathBuf::from(path);
    if !path.exists() {
        println!(
            "skipped: LYCORIS_GAME_PATH {} does not exist",
            path.display()
        );
        return Ok(());
    }
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let address = "1209#0.1/1~0".parse()?;
    let package = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize).read(&address)?;
    let chain = segments(&package, 4096)?;
    let mut totals: Vec<(usize, usize)> = Vec::new();
    let mut records = 0usize;
    let mut overridden = 0usize;
    for segment in chain.iter().filter(|s| &s.magic == b"FPS\0") {
        let found: Vec<Record> = palette_morph::records(segment, 4096)?;
        if found.is_empty() {
            continue;
        }
        records += found.len();
        let rows = palette_morph::package_overrides(&package, segment, Limits::default())?;
        for row in &rows {
            assert_eq!(row.unresolved, None, "segment {:#x}", segment.offset);
            assert_eq!(row.applied.entries_past_storage, 0);
            assert_eq!(row.applied.non_finite_lanes, 0);
            overridden += 1;
        }
        totals.push((segment.offset, found.len()));
    }
    println!("1209#0.1/1~0 palette-morph segments: {totals:?}");
    assert!(
        totals.iter().any(|(_, count)| *count == 10),
        "expected a segment with ten palette-morph records, saw {totals:?}"
    );
    assert!(records >= 10);
    assert!(overridden > 0);
    source.validate_revision(&revision)?;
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
