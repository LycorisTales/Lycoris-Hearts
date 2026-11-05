// SPDX-FileCopyrightText: 2006-2026 Jean-Philip Desjardins
// SPDX-License-Identifier: BSD-2-Clause
//
// Rust adaptation of Play!'s GS pixel-address mapping:
// https://github.com/jpd002/Play-/tree/83700b2c31e593bc94e845b4b31b797be84dda59
// Source/gs/GsPixelFormats.cpp: STORAGEPSMCT32/16/16S/PSMT8/4 tables.
// Source/gs/GsPixelFormats.h: CPixelIndexor::BuildPageOffsetTable specializations.
// See THIRD_PARTY_LICENSES.md for the upstream copyright and license terms.
//
// Upstream builds page offsets at runtime. Here the same column calculations
// run at compile time and keep small block/column lookups in the decode path.
// Offsets are expressed in words, halfwords, bytes, or nibbles as indicated.

const BLOCK_32: [[usize; 8]; 4] = [
    [0, 1, 4, 5, 16, 17, 20, 21],
    [2, 3, 6, 7, 18, 19, 22, 23],
    [8, 9, 12, 13, 24, 25, 28, 29],
    [10, 11, 14, 15, 26, 27, 30, 31],
];
const BLOCK_16: [[usize; 4]; 8] = [
    [0, 2, 8, 10],
    [1, 3, 9, 11],
    [4, 6, 12, 14],
    [5, 7, 13, 15],
    [16, 18, 24, 26],
    [17, 19, 25, 27],
    [20, 22, 28, 30],
    [21, 23, 29, 31],
];
const BLOCK_16S: [[usize; 4]; 8] = [
    [0, 2, 16, 18],
    [1, 3, 17, 19],
    [8, 10, 24, 26],
    [9, 11, 25, 27],
    [4, 6, 20, 22],
    [5, 7, 21, 23],
    [12, 14, 28, 30],
    [13, 15, 29, 31],
];
const WORD_32: [[usize; 8]; 2] = [[0, 1, 4, 5, 8, 9, 12, 13], [2, 3, 6, 7, 10, 11, 14, 15]];
const HALFWORD_16: [[usize; 16]; 2] = [
    [0, 2, 8, 10, 16, 18, 24, 26, 1, 3, 9, 11, 17, 19, 25, 27],
    [4, 6, 12, 14, 20, 22, 28, 30, 5, 7, 13, 15, 21, 23, 29, 31],
];
// PSMT8 and PSMT4 use the same two word-order tables in Play!.
const INDEXED_WORD: [[[usize; 8]; 2]; 2] = [
    WORD_32,
    [[8, 9, 12, 13, 0, 1, 4, 5], [10, 11, 14, 15, 2, 3, 6, 7]],
];

const fn direct_columns<const WIDTH: usize>(
    column_units: usize,
    units: [[usize; WIDTH]; 2],
) -> [[usize; WIDTH]; 8] {
    let mut result = [[0; WIDTH]; 8];
    let mut y = 0;
    while y < 8 {
        let mut x = 0;
        while x < WIDTH {
            result[y][x] = (y / 2) * column_units + units[y & 1][x];
            x += 1;
        }
        y += 1;
    }
    result
}

const fn indexed_columns<const WIDTH: usize>(four_bit: bool) -> [[usize; WIDTH]; 16] {
    let mut result = [[0; WIDTH]; 16];
    let mut y = 0;
    while y < 16 {
        let column = y / 4;
        let sub_table = ((y & 2) >> 1) ^ (column & 1);
        let mut x = 0;
        while x < WIDTH {
            let word = INDEXED_WORD[sub_table][y & 1][x & 7];
            let byte_offset = column * 64 + word * 4;
            result[y][x] = if four_bit {
                let shift = (x & 0x18) + ((y & 2) << 1);
                byte_offset * 2 + shift / 4
            } else {
                let byte = ((x & 8) >> 2) + ((y & 2) >> 1);
                byte_offset + byte
            };
            x += 1;
        }
        y += 1;
    }
    result
}

const COLUMN_32: [[usize; 8]; 8] = direct_columns(16, WORD_32);
const COLUMN_16: [[usize; 16]; 8] = direct_columns(32, HALFWORD_16);
const COLUMN_8: [[usize; 16]; 16] = indexed_columns(false);
const COLUMN_4: [[usize; 32]; 16] = indexed_columns(true);

/// Word offset within a 64x32 PSMCT32/24 page.
pub(crate) const fn page_offset_32(x: usize, y: usize) -> usize {
    BLOCK_32[(y % 32) / 8][(x % 64) / 8] * 64 + COLUMN_32[y % 8][x % 8]
}

/// The pixel at each word of a 64x32 PSMCT32 page: the inverse of
/// [`page_offset_32`], as `[x, y]`.
pub(crate) const PAGE_POSITION_32: [[u8; 2]; 2048] = {
    let mut result = [[0u8; 2]; 2048];
    let mut y = 0;
    while y < 32 {
        let mut x = 0;
        while x < 64 {
            result[page_offset_32(x, y)] = [x as u8, y as u8];
            x += 1;
        }
        y += 1;
    }
    result
};

/// Halfword offset within a 64x64 PSMCT16/16S page.
pub(crate) const fn page_offset_16(swapped: bool, x: usize, y: usize) -> usize {
    let blocks = if swapped { &BLOCK_16S } else { &BLOCK_16 };
    blocks[(y % 64) / 8][(x % 64) / 16] * 128 + COLUMN_16[y % 8][x % 16]
}

/// Byte offset within a 128x64 PSMT8 page.
pub(crate) const fn page_offset_8(x: usize, y: usize) -> usize {
    BLOCK_32[(y % 64) / 16][(x % 128) / 16] * 256 + COLUMN_8[y % 16][x % 16]
}

/// Nibble offset within a 128x128 PSMT4 page.
pub(crate) const fn page_offset_4(x: usize, y: usize) -> usize {
    BLOCK_16[(y % 128) / 16][(x % 128) / 32] * 512 + COLUMN_4[y % 16][x % 32]
}

#[cfg(test)]
#[path = "../tests/unit/gs_tables/tests.rs"]
mod tests;
