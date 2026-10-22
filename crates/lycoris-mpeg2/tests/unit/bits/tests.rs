use super::*;

use crate::test_support::{BitWriter, unit};

type Units = Vec<(u8, u64, Vec<u8>)>;

/// Deterministic (width, value) fields covering every width 0..=32.
fn fields() -> Vec<(u32, u32)> {
    let mut state = 0x2545_F491_u32;
    (0..600)
        .map(|index| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let width = index % 33;
            let value = if width == 32 {
                state
            } else {
                state & ((1 << width) - 1)
            };
            (width, value)
        })
        .collect()
}

#[test]
fn reads_back_written_fields_across_cache_refills() -> Result<(), OutOfData> {
    let mut writer = BitWriter::new();
    for &(width, value) in &fields() {
        writer.put(value, width);
    }
    let bytes = writer.bytes();
    let mut reader = BitReader::new(&bytes);
    let mut position = 0_u64;
    for &(width, value) in &fields() {
        assert_eq!(reader.peek(width), value);
        assert_eq!(reader.read(width)?, value);
        position += u64::from(width);
        assert_eq!(reader.position(), position);
    }
    assert_eq!(reader.remaining(), bytes.len() as u64 * 8 - position);
    Ok(())
}

#[test]
fn end_of_data_pads_peeks_and_fails_reads() -> Result<(), OutOfData> {
    let mut reader = BitReader::new(&[0xA5, 0x80]);
    assert_eq!(reader.read(3)?, 0b101);
    assert!(!reader.is_byte_aligned());
    assert_eq!(reader.align_to_byte(), 0b00101);
    assert!(!reader.rest_is_zero());
    assert_eq!(reader.peek(12), 0x800);
    assert_eq!(reader.read(9), Err(OutOfData));
    assert_eq!(reader.position(), 8, "a failed read consumes nothing");
    assert!(reader.read_bool()?);
    assert!(reader.rest_is_zero());
    assert_eq!(reader.skip(8), Err(OutOfData));
    reader.skip(7)?;
    assert_eq!(reader.remaining(), 0);
    Ok(())
}

/// Garbage, then units with zero stuffing, an embedded `00 00 02`, and an
/// empty final unit.
fn stream() -> (Vec<u8>, Units) {
    let parts = [
        (0xB3, vec![0x28, 0x01, 0xC0]),
        (0xB5, vec![0x14, 0x00, 0x00]),
        (0x00, vec![0x00, 0x0F, 0xFF, 0xF8]),
        (0x01, vec![0x13, 0x00, 0x00, 0x02, 0x00, 0x7F]),
        (0xB7, Vec::new()),
    ];
    let mut bytes = vec![0x47, 0x00];
    let mut expected = Vec::new();
    for (code, payload) in parts {
        expected.push((code, bytes.len() as u64, payload.clone()));
        bytes.extend_from_slice(&unit(code, &payload));
    }
    (bytes, expected)
}

fn scan(chunks: &[&[u8]]) -> Result<(Units, u64), UnitTooLarge> {
    let mut scanner = StartCodeScanner::default();
    let mut units = Vec::new();
    for chunk in chunks {
        scanner.push(chunk);
        while let Some(raw) = scanner.next_unit()? {
            units.push((raw.code, raw.offset, raw.payload.to_vec()));
        }
    }
    scanner.finish();
    while let Some(raw) = scanner.next_unit()? {
        units.push((raw.code, raw.offset, raw.payload.to_vec()));
    }
    Ok((units, scanner.discarded_bytes()))
}

#[test]
fn start_codes_split_across_pushes_are_found() -> Result<(), UnitTooLarge> {
    let (bytes, expected) = stream();
    for split in 0..=bytes.len() {
        let (head, tail) = bytes.split_at(split);
        assert_eq!(scan(&[head, tail])?, (expected.clone(), 2), "split {split}");
    }
    for size in 1..=bytes.len() {
        let chunks: Vec<&[u8]> = bytes.chunks(size).collect();
        assert_eq!(scan(&chunks)?, (expected.clone(), 2), "chunk {size}");
    }
    Ok(())
}

#[test]
fn stream_without_start_codes_is_discarded() -> Result<(), UnitTooLarge> {
    assert_eq!(scan(&[&[0, 0, 0x02, 0x00], &[0x00]])?, (Vec::new(), 5));
    Ok(())
}

#[test]
fn oversized_unit_is_rejected() {
    let mut scanner = StartCodeScanner::new(8);
    scanner.push(&unit(0x01, &[0x11; 9]));
    assert_eq!(
        scanner.next_unit(),
        Err(UnitTooLarge {
            offset: 0,
            limit: 8
        })
    );
}
