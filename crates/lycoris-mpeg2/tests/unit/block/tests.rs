use super::*;
use crate::test_support::BitWriter;
use crate::vlc::TABLES;

#[test]
fn scans_are_permutations_in_spec_order() {
    for scan in [&ZIGZAG, &ALTERNATE] {
        let mut seen = [false; 64];
        for &position in scan.iter() {
            assert!(!seen[usize::from(position)]);
            seen[usize::from(position)] = true;
        }
    }
    // Zig-zag walks the anti-diagonals in order, alternating direction.
    let diagonal = |p: u8| (p / 8) + (p % 8);
    assert!(ZIGZAG.windows(2).all(|w| diagonal(w[0]) <= diagonal(w[1])));
    // The alternate scan starts down the first column.
    assert_eq!(&ALTERNATE[..4], &[0, 8, 16, 24]);
    assert_eq!(
        matrix_to_raster(&std::array::from_fn(|n| n as u8))[usize::from(ZIGZAG[10])],
        10
    );
    assert_eq!(quantiser_scale(31, true), 112);
    assert_eq!(quantiser_scale(31, false), 62);
}

#[test]
fn dc_differential_halves_the_range() {
    // Size 3 (`101`), then `001` = -6; size 2 (`01`), then `11` = 3.
    let bytes = BitWriter::new()
        .put(0b101, 3)
        .put(0b001, 3)
        .put(0b01, 2)
        .put(0b11, 2)
        .bytes();
    let mut bits = SliceReader::new(&bytes);
    let sizes = &TABLES.dct_dc_size_luminance;
    assert_eq!(dc_differential(&mut bits, sizes), Ok(-6));
    assert_eq!(dc_differential(&mut bits, sizes), Ok(3));
}

#[test]
fn non_intra_reconstruction_saturation_and_mismatch() {
    let flat = [16; 64];
    // First coefficient `1s` = +1, then EOB `10`.
    let bytes = BitWriter::new().put(0b10, 2).put(0b10, 2).bytes();
    let mut block = [0; 64];
    decode_non_intra(
        &mut SliceReader::new(&bytes),
        &TABLES.dct_zero,
        &ZIGZAG,
        &flat,
        2,
        &mut block,
    )
    .unwrap_or_else(|error| panic!("{error:?}"));
    // (2 + 1) * 16 * 2 / 32 = 3: odd sum, F[7][7] untouched.
    assert_eq!((block[0], block[63]), (3, 0));

    let mut block = [0; 64];
    decode_non_intra(
        &mut SliceReader::new(&bytes),
        &TABLES.dct_zero,
        &ZIGZAG,
        &flat,
        4,
        &mut block,
    )
    .unwrap_or_else(|error| panic!("{error:?}"));
    // 6 is even, so mismatch control sets F[7][7] to 1.
    assert_eq!((block[0], block[63]), (6, 1));

    // Escape run 0, level -2047 at scan 0 saturates to -2048; an escape
    // with run 62 then lands on F[7][7].
    let bytes = BitWriter::new()
        .put(0b000001, 6)
        .put(0, 6)
        .put((-2047_i32 as u32) & 0xFFF, 12)
        .put(0b000001, 6)
        .put(62, 6)
        .put(1, 12)
        .put(0b10, 2)
        .bytes();
    let mut block = [0; 64];
    decode_non_intra(
        &mut SliceReader::new(&bytes),
        &TABLES.dct_zero,
        &ZIGZAG,
        &flat,
        62,
        &mut block,
    )
    .unwrap_or_else(|error| panic!("{error:?}"));
    // (2 * 1 + 1) * 16 * 62 / 32 = 93 at F[7][7]; -2048 + 93 is odd.
    assert_eq!((block[0], block[63]), (-2048, 93));

    // A run past the 64th coefficient is an error.
    let bytes = BitWriter::new()
        .put(0b000001, 6)
        .put(63, 6)
        .put(1, 12)
        .put(0b011, 3)
        .put(0, 1)
        .bytes();
    let mut block = [0; 64];
    assert_eq!(
        decode_non_intra(
            &mut SliceReader::new(&bytes),
            &TABLES.dct_zero,
            &ZIGZAG,
            &flat,
            2,
            &mut block
        ),
        Err(BlockError::RunOverflow)
    );
}

#[test]
fn intra_uses_table_one_and_the_weight_matrix() {
    // B-15: `110s` = run 0 level 2 (negative), then EOB `0110`.
    let bytes = BitWriter::new()
        .put(0b110, 3)
        .put(1, 1)
        .put(0b0110, 4)
        .bytes();
    let mut block = [0; 64];
    decode_intra(
        &mut SliceReader::new(&bytes),
        &TABLES.dct_one,
        &ALTERNATE,
        &DEFAULT_INTRA_MATRIX,
        10,
        1024,
        &mut block,
    )
    .unwrap_or_else(|error| panic!("{error:?}"));
    // Scan 1 of the alternate scan is raster 8, weight 16: -2 * 16 * 10 / 16.
    assert_eq!((block[0], block[8]), (1024, -20));
    // 1024 - 20 is even: F[7][7] toggles.
    assert_eq!(block[63], 1);
}
