//! Variable-length code tables of ITU-T H.262 Annex B, transcribed from the
//! specification, and the lookup structures that decode them.
//!
//! Each table is a list of [`Code`]s exactly as Annex B prints it: the code
//! word right-aligned in `bits`, its length, and the decoded value. Lookup
//! tables are built from these lists once, so the unit tests check the same
//! data the decoder uses. DCT coefficient codes are listed without their
//! trailing sign bit `s`.

// Code words keep Annex B's grouping of four bits from the left, so the last
// group is often shorter.
#![allow(clippy::unusual_byte_groupings)]

use std::sync::LazyLock;

/// One code word of a table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Code<T> {
    pub bits: u32,
    pub len: u8,
    pub value: T,
}

const fn c<T>(bits: u32, len: u8, value: T) -> Code<T> {
    Code { bits, len, value }
}

/// A decoded entry; `len` 0 marks a word no code matches.
#[derive(Debug, Clone, Copy, Default)]
pub struct Entry<T> {
    pub value: T,
    pub len: u8,
}

/// Lookup indexed by the next `width` bits, for tables whose longest code is
/// short.
#[derive(Debug, Clone)]
pub struct Direct<T> {
    width: u32,
    entries: Vec<Entry<T>>,
}

impl<T: Copy + Default> Direct<T> {
    pub fn new(codes: &[Code<T>]) -> Self {
        let width = codes
            .iter()
            .map(|code| u32::from(code.len))
            .max()
            .unwrap_or(1);
        let mut entries = vec![Entry::default(); 1 << width];
        for code in codes {
            let spare = width - u32::from(code.len);
            let first = (code.bits << spare) as usize;
            for entry in entries.iter_mut().skip(first).take(1 << spare) {
                if entry.len == 0 {
                    *entry = Entry {
                        value: code.value,
                        len: code.len,
                    };
                }
            }
        }
        Self { width, entries }
    }

    /// Decodes the code at the top of `word` (the next 32 bits, MSB first).
    #[inline]
    pub fn get(&self, word: u32) -> Entry<T> {
        self.entries
            .get((word >> (32 - self.width)) as usize)
            .copied()
            .unwrap_or_default()
    }
}

/// Lookup split by the number of leading zero bits, for the long DCT
/// coefficient tables. Every code must contain a one bit.
#[derive(Debug, Clone)]
pub struct ByZeros<T> {
    /// Per leading-zero count: first entry and index width after the one.
    groups: Vec<(usize, u32)>,
    entries: Vec<Entry<T>>,
}

impl<T: Copy + Default> ByZeros<T> {
    pub fn new(codes: &[Code<T>]) -> Self {
        let zeros = |code: &Code<T>| u32::from(code.len) - (32 - code.bits.leading_zeros());
        let max_zeros = codes.iter().map(zeros).max().unwrap_or(0);
        let mut groups = Vec::new();
        let mut entries = Vec::new();
        for group in 0..=max_zeros {
            let width = codes
                .iter()
                .filter(|code| zeros(code) == group)
                .map(|code| u32::from(code.len) - group - 1)
                .max()
                .unwrap_or(0);
            let start = entries.len();
            entries.resize(start + (1 << width), Entry::default());
            for code in codes.iter().filter(|code| zeros(code) == group) {
                let suffix_len = u32::from(code.len) - group - 1;
                let suffix = code.bits & ((1 << suffix_len) - 1);
                let spare = width - suffix_len;
                let first = start + (suffix << spare) as usize;
                for entry in entries.iter_mut().skip(first).take(1 << spare) {
                    if entry.len == 0 {
                        *entry = Entry {
                            value: code.value,
                            len: code.len,
                        };
                    }
                }
            }
            groups.push((start, width));
        }
        Self { groups, entries }
    }

    #[inline]
    pub fn get(&self, word: u32) -> Entry<T> {
        let zeros = word.leading_zeros();
        let Some(&(start, width)) = self.groups.get(zeros as usize) else {
            return Entry::default();
        };
        let index = if width == 0 {
            0
        } else {
            ((u64::from(word) << (zeros + 1)) as u32 >> (32 - width)) as usize
        };
        self.entries.get(start + index).copied().unwrap_or_default()
    }
}

/// `macroblock_address_increment` value of `macroblock_escape`.
pub const MBA_ESCAPE: u8 = 0;

/// Table B-1, `macroblock_address_increment`; [`MBA_ESCAPE`] is the
/// 11-bit escape that adds 33.
pub const MACROBLOCK_ADDRESS_INCREMENT: [Code<u8>; 34] = [
    c(0b1, 1, 1),
    c(0b011, 3, 2),
    c(0b010, 3, 3),
    c(0b0011, 4, 4),
    c(0b0010, 4, 5),
    c(0b0001_1, 5, 6),
    c(0b0001_0, 5, 7),
    c(0b0000_111, 7, 8),
    c(0b0000_110, 7, 9),
    c(0b0000_1011, 8, 10),
    c(0b0000_1010, 8, 11),
    c(0b0000_1001, 8, 12),
    c(0b0000_1000, 8, 13),
    c(0b0000_0111, 8, 14),
    c(0b0000_0110, 8, 15),
    c(0b0000_0101_11, 10, 16),
    c(0b0000_0101_10, 10, 17),
    c(0b0000_0101_01, 10, 18),
    c(0b0000_0101_00, 10, 19),
    c(0b0000_0100_11, 10, 20),
    c(0b0000_0100_10, 10, 21),
    c(0b0000_0100_011, 11, 22),
    c(0b0000_0100_010, 11, 23),
    c(0b0000_0100_001, 11, 24),
    c(0b0000_0100_000, 11, 25),
    c(0b0000_0011_111, 11, 26),
    c(0b0000_0011_110, 11, 27),
    c(0b0000_0011_101, 11, 28),
    c(0b0000_0011_100, 11, 29),
    c(0b0000_0011_011, 11, 30),
    c(0b0000_0011_010, 11, 31),
    c(0b0000_0011_001, 11, 32),
    c(0b0000_0011_000, 11, 33),
    c(0b0000_0001_000, 11, MBA_ESCAPE),
];

/// `macroblock_type` flags (Tables B-2 to B-4).
pub mod mb {
    pub const QUANT: u8 = 1;
    pub const MOTION_FORWARD: u8 = 2;
    pub const MOTION_BACKWARD: u8 = 4;
    pub const PATTERN: u8 = 8;
    pub const INTRA: u8 = 16;
}

/// Table B-2, `macroblock_type` in I pictures.
pub const MACROBLOCK_TYPE_I: [Code<u8>; 2] =
    [c(0b1, 1, mb::INTRA), c(0b01, 2, mb::INTRA | mb::QUANT)];

/// Table B-3, `macroblock_type` in P pictures.
pub const MACROBLOCK_TYPE_P: [Code<u8>; 7] = [
    c(0b1, 1, mb::MOTION_FORWARD | mb::PATTERN),
    c(0b01, 2, mb::PATTERN),
    c(0b001, 3, mb::MOTION_FORWARD),
    c(0b0001_1, 5, mb::INTRA),
    c(0b0001_0, 5, mb::QUANT | mb::MOTION_FORWARD | mb::PATTERN),
    c(0b0000_1, 5, mb::QUANT | mb::PATTERN),
    c(0b0000_01, 6, mb::QUANT | mb::INTRA),
];

/// Table B-4, `macroblock_type` in B pictures.
pub const MACROBLOCK_TYPE_B: [Code<u8>; 11] = [
    c(0b10, 2, mb::MOTION_FORWARD | mb::MOTION_BACKWARD),
    c(
        0b11,
        2,
        mb::MOTION_FORWARD | mb::MOTION_BACKWARD | mb::PATTERN,
    ),
    c(0b010, 3, mb::MOTION_BACKWARD),
    c(0b011, 3, mb::MOTION_BACKWARD | mb::PATTERN),
    c(0b0010, 4, mb::MOTION_FORWARD),
    c(0b0011, 4, mb::MOTION_FORWARD | mb::PATTERN),
    c(0b0001_1, 5, mb::INTRA),
    c(
        0b0001_0,
        5,
        mb::QUANT | mb::MOTION_FORWARD | mb::MOTION_BACKWARD | mb::PATTERN,
    ),
    c(0b0000_11, 6, mb::QUANT | mb::MOTION_FORWARD | mb::PATTERN),
    c(0b0000_10, 6, mb::QUANT | mb::MOTION_BACKWARD | mb::PATTERN),
    c(0b0000_01, 6, mb::QUANT | mb::INTRA),
];

/// Table B-9, `coded_block_pattern`.
pub const CODED_BLOCK_PATTERN: [Code<u8>; 64] = [
    c(0b111, 3, 60),
    c(0b1101, 4, 4),
    c(0b1100, 4, 8),
    c(0b1011, 4, 16),
    c(0b1010, 4, 32),
    c(0b1001_1, 5, 12),
    c(0b1001_0, 5, 48),
    c(0b1000_1, 5, 20),
    c(0b1000_0, 5, 40),
    c(0b0111_1, 5, 28),
    c(0b0111_0, 5, 44),
    c(0b0110_1, 5, 52),
    c(0b0110_0, 5, 56),
    c(0b0101_1, 5, 1),
    c(0b0101_0, 5, 61),
    c(0b0100_1, 5, 2),
    c(0b0100_0, 5, 62),
    c(0b0011_11, 6, 24),
    c(0b0011_10, 6, 36),
    c(0b0011_01, 6, 3),
    c(0b0011_00, 6, 63),
    c(0b0010_111, 7, 5),
    c(0b0010_110, 7, 9),
    c(0b0010_101, 7, 17),
    c(0b0010_100, 7, 33),
    c(0b0010_011, 7, 6),
    c(0b0010_010, 7, 10),
    c(0b0010_001, 7, 18),
    c(0b0010_000, 7, 34),
    c(0b0001_1111, 8, 7),
    c(0b0001_1110, 8, 11),
    c(0b0001_1101, 8, 19),
    c(0b0001_1100, 8, 35),
    c(0b0001_1011, 8, 13),
    c(0b0001_1010, 8, 49),
    c(0b0001_1001, 8, 21),
    c(0b0001_1000, 8, 41),
    c(0b0001_0111, 8, 14),
    c(0b0001_0110, 8, 50),
    c(0b0001_0101, 8, 22),
    c(0b0001_0100, 8, 42),
    c(0b0001_0011, 8, 15),
    c(0b0001_0010, 8, 51),
    c(0b0001_0001, 8, 23),
    c(0b0001_0000, 8, 43),
    c(0b0000_1111, 8, 25),
    c(0b0000_1110, 8, 37),
    c(0b0000_1101, 8, 26),
    c(0b0000_1100, 8, 38),
    c(0b0000_1011, 8, 29),
    c(0b0000_1010, 8, 45),
    c(0b0000_1001, 8, 53),
    c(0b0000_1000, 8, 57),
    c(0b0000_0111, 8, 30),
    c(0b0000_0110, 8, 46),
    c(0b0000_0101, 8, 54),
    c(0b0000_0100, 8, 58),
    c(0b0000_0011_1, 9, 31),
    c(0b0000_0011_0, 9, 47),
    c(0b0000_0010_1, 9, 55),
    c(0b0000_0010_0, 9, 59),
    c(0b0000_0001_1, 9, 27),
    c(0b0000_0001_0, 9, 39),
    c(0b0000_0000_1, 9, 0),
];

/// Table B-10, `motion_code`.
pub const MOTION_CODE: [Code<i8>; 33] = [
    c(0b0000_0011_001, 11, -16),
    c(0b0000_0011_011, 11, -15),
    c(0b0000_0011_101, 11, -14),
    c(0b0000_0011_111, 11, -13),
    c(0b0000_0100_001, 11, -12),
    c(0b0000_0100_011, 11, -11),
    c(0b0000_0100_11, 10, -10),
    c(0b0000_0101_01, 10, -9),
    c(0b0000_0101_11, 10, -8),
    c(0b0000_0111, 8, -7),
    c(0b0000_1001, 8, -6),
    c(0b0000_1011, 8, -5),
    c(0b0000_111, 7, -4),
    c(0b0001_1, 5, -3),
    c(0b0011, 4, -2),
    c(0b011, 3, -1),
    c(0b1, 1, 0),
    c(0b010, 3, 1),
    c(0b0010, 4, 2),
    c(0b0001_0, 5, 3),
    c(0b0000_110, 7, 4),
    c(0b0000_1010, 8, 5),
    c(0b0000_1000, 8, 6),
    c(0b0000_0110, 8, 7),
    c(0b0000_0101_10, 10, 8),
    c(0b0000_0101_00, 10, 9),
    c(0b0000_0100_10, 10, 10),
    c(0b0000_0100_010, 11, 11),
    c(0b0000_0100_000, 11, 12),
    c(0b0000_0011_110, 11, 13),
    c(0b0000_0011_100, 11, 14),
    c(0b0000_0011_010, 11, 15),
    c(0b0000_0011_000, 11, 16),
];

/// Table B-11, `dmvector`.
pub const DMVECTOR: [Code<i8>; 3] = [c(0b11, 2, -1), c(0b0, 1, 0), c(0b10, 2, 1)];

/// Table B-12, `dct_dc_size_luminance`.
pub const DCT_DC_SIZE_LUMINANCE: [Code<u8>; 12] = [
    c(0b100, 3, 0),
    c(0b00, 2, 1),
    c(0b01, 2, 2),
    c(0b101, 3, 3),
    c(0b110, 3, 4),
    c(0b1110, 4, 5),
    c(0b1111_0, 5, 6),
    c(0b1111_10, 6, 7),
    c(0b1111_110, 7, 8),
    c(0b1111_1110, 8, 9),
    c(0b1111_1111_0, 9, 10),
    c(0b1111_1111_1, 9, 11),
];

/// Table B-13, `dct_dc_size_chrominance`.
pub const DCT_DC_SIZE_CHROMINANCE: [Code<u8>; 12] = [
    c(0b00, 2, 0),
    c(0b01, 2, 1),
    c(0b10, 2, 2),
    c(0b110, 3, 3),
    c(0b1110, 4, 4),
    c(0b1111_0, 5, 5),
    c(0b1111_10, 6, 6),
    c(0b1111_110, 7, 7),
    c(0b1111_1110, 8, 8),
    c(0b1111_1111_0, 9, 9),
    c(0b1111_1111_10, 10, 10),
    c(0b1111_1111_11, 10, 11),
];

/// A DCT coefficient code's meaning: `run` zeros, then a coefficient of
/// magnitude `level`, or one of the markers [`EOB`] and [`ESCAPE`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RunLevel {
    pub run: u8,
    pub level: u8,
}

/// End of block.
pub const EOB: RunLevel = RunLevel { run: 64, level: 0 };
/// Escape: a 6-bit run and a 12-bit signed level follow (§7.2.2.3).
pub const ESCAPE: RunLevel = RunLevel { run: 65, level: 0 };

const fn rl(run: u8, level: u8) -> RunLevel {
    RunLevel { run, level }
}

/// The codes Tables B-14 and B-15 share: every code of 14 or more bits.
pub const DCT_COEFFICIENTS_LONG: [Code<RunLevel>; 48] = [
    c(0b0000_0000_0111_11, 14, rl(0, 16)),
    c(0b0000_0000_0111_10, 14, rl(0, 17)),
    c(0b0000_0000_0111_01, 14, rl(0, 18)),
    c(0b0000_0000_0111_00, 14, rl(0, 19)),
    c(0b0000_0000_0110_11, 14, rl(0, 20)),
    c(0b0000_0000_0110_10, 14, rl(0, 21)),
    c(0b0000_0000_0110_01, 14, rl(0, 22)),
    c(0b0000_0000_0110_00, 14, rl(0, 23)),
    c(0b0000_0000_0101_11, 14, rl(0, 24)),
    c(0b0000_0000_0101_10, 14, rl(0, 25)),
    c(0b0000_0000_0101_01, 14, rl(0, 26)),
    c(0b0000_0000_0101_00, 14, rl(0, 27)),
    c(0b0000_0000_0100_11, 14, rl(0, 28)),
    c(0b0000_0000_0100_10, 14, rl(0, 29)),
    c(0b0000_0000_0100_01, 14, rl(0, 30)),
    c(0b0000_0000_0100_00, 14, rl(0, 31)),
    c(0b0000_0000_0011_000, 15, rl(0, 32)),
    c(0b0000_0000_0010_111, 15, rl(0, 33)),
    c(0b0000_0000_0010_110, 15, rl(0, 34)),
    c(0b0000_0000_0010_101, 15, rl(0, 35)),
    c(0b0000_0000_0010_100, 15, rl(0, 36)),
    c(0b0000_0000_0010_011, 15, rl(0, 37)),
    c(0b0000_0000_0010_010, 15, rl(0, 38)),
    c(0b0000_0000_0010_001, 15, rl(0, 39)),
    c(0b0000_0000_0010_000, 15, rl(0, 40)),
    c(0b0000_0000_0011_111, 15, rl(1, 8)),
    c(0b0000_0000_0011_110, 15, rl(1, 9)),
    c(0b0000_0000_0011_101, 15, rl(1, 10)),
    c(0b0000_0000_0011_100, 15, rl(1, 11)),
    c(0b0000_0000_0011_011, 15, rl(1, 12)),
    c(0b0000_0000_0011_010, 15, rl(1, 13)),
    c(0b0000_0000_0011_001, 15, rl(1, 14)),
    c(0b0000_0000_0001_0011, 16, rl(1, 15)),
    c(0b0000_0000_0001_0010, 16, rl(1, 16)),
    c(0b0000_0000_0001_0001, 16, rl(1, 17)),
    c(0b0000_0000_0001_0000, 16, rl(1, 18)),
    c(0b0000_0000_0001_0100, 16, rl(6, 3)),
    c(0b0000_0000_0001_1010, 16, rl(11, 2)),
    c(0b0000_0000_0001_1001, 16, rl(12, 2)),
    c(0b0000_0000_0001_1000, 16, rl(13, 2)),
    c(0b0000_0000_0001_0111, 16, rl(14, 2)),
    c(0b0000_0000_0001_0110, 16, rl(15, 2)),
    c(0b0000_0000_0001_0101, 16, rl(16, 2)),
    c(0b0000_0000_0001_1111, 16, rl(27, 1)),
    c(0b0000_0000_0001_1110, 16, rl(28, 1)),
    c(0b0000_0000_0001_1101, 16, rl(29, 1)),
    c(0b0000_0000_0001_1100, 16, rl(30, 1)),
    c(0b0000_0000_0001_1011, 16, rl(31, 1)),
];

/// Table B-14 below 14 bits, as `dct_coeff_next`. As `dct_coeff_first`
/// the code `1s` means run 0, level 1 instead (the decoder handles that).
pub const DCT_COEFFICIENTS_ZERO: [Code<RunLevel>; 65] = [
    c(0b10, 2, EOB),
    c(0b11, 2, rl(0, 1)),
    c(0b011, 3, rl(1, 1)),
    c(0b0100, 4, rl(0, 2)),
    c(0b0101, 4, rl(2, 1)),
    c(0b0010_1, 5, rl(0, 3)),
    c(0b0011_1, 5, rl(3, 1)),
    c(0b0011_0, 5, rl(4, 1)),
    c(0b0001_10, 6, rl(1, 2)),
    c(0b0001_11, 6, rl(5, 1)),
    c(0b0001_01, 6, rl(6, 1)),
    c(0b0001_00, 6, rl(7, 1)),
    c(0b0000_110, 7, rl(0, 4)),
    c(0b0000_100, 7, rl(2, 2)),
    c(0b0000_111, 7, rl(8, 1)),
    c(0b0000_101, 7, rl(9, 1)),
    c(0b0000_01, 6, ESCAPE),
    c(0b0010_0110, 8, rl(0, 5)),
    c(0b0010_0001, 8, rl(0, 6)),
    c(0b0010_0101, 8, rl(1, 3)),
    c(0b0010_0100, 8, rl(3, 2)),
    c(0b0010_0111, 8, rl(10, 1)),
    c(0b0010_0011, 8, rl(11, 1)),
    c(0b0010_0010, 8, rl(12, 1)),
    c(0b0010_0000, 8, rl(13, 1)),
    c(0b0000_0010_10, 10, rl(0, 7)),
    c(0b0000_0011_00, 10, rl(1, 4)),
    c(0b0000_0010_11, 10, rl(2, 3)),
    c(0b0000_0011_11, 10, rl(4, 2)),
    c(0b0000_0010_01, 10, rl(5, 2)),
    c(0b0000_0011_10, 10, rl(14, 1)),
    c(0b0000_0011_01, 10, rl(15, 1)),
    c(0b0000_0010_00, 10, rl(16, 1)),
    c(0b0000_0001_1101, 12, rl(0, 8)),
    c(0b0000_0001_1000, 12, rl(0, 9)),
    c(0b0000_0001_0011, 12, rl(0, 10)),
    c(0b0000_0001_0000, 12, rl(0, 11)),
    c(0b0000_0001_1011, 12, rl(1, 5)),
    c(0b0000_0001_0100, 12, rl(2, 4)),
    c(0b0000_0001_1100, 12, rl(3, 3)),
    c(0b0000_0001_0010, 12, rl(4, 3)),
    c(0b0000_0001_1110, 12, rl(6, 2)),
    c(0b0000_0001_0101, 12, rl(7, 2)),
    c(0b0000_0001_0001, 12, rl(8, 2)),
    c(0b0000_0001_1111, 12, rl(17, 1)),
    c(0b0000_0001_1010, 12, rl(18, 1)),
    c(0b0000_0001_1001, 12, rl(19, 1)),
    c(0b0000_0001_0111, 12, rl(20, 1)),
    c(0b0000_0001_0110, 12, rl(21, 1)),
    c(0b0000_0000_1101_0, 13, rl(0, 12)),
    c(0b0000_0000_1100_1, 13, rl(0, 13)),
    c(0b0000_0000_1100_0, 13, rl(0, 14)),
    c(0b0000_0000_1011_1, 13, rl(0, 15)),
    c(0b0000_0000_1011_0, 13, rl(1, 6)),
    c(0b0000_0000_1010_1, 13, rl(1, 7)),
    c(0b0000_0000_1010_0, 13, rl(2, 5)),
    c(0b0000_0000_1001_1, 13, rl(3, 4)),
    c(0b0000_0000_1001_0, 13, rl(5, 3)),
    c(0b0000_0000_1000_1, 13, rl(9, 2)),
    c(0b0000_0000_1000_0, 13, rl(10, 2)),
    c(0b0000_0000_1111_1, 13, rl(22, 1)),
    c(0b0000_0000_1111_0, 13, rl(23, 1)),
    c(0b0000_0000_1110_1, 13, rl(24, 1)),
    c(0b0000_0000_1110_0, 13, rl(25, 1)),
    c(0b0000_0000_1101_1, 13, rl(26, 1)),
];

/// Table B-15 below 14 bits. It is used only for intra blocks with
/// `intra_vlc_format` 1.
pub const DCT_COEFFICIENTS_ONE: [Code<RunLevel>; 65] = [
    c(0b0110, 4, EOB),
    c(0b10, 2, rl(0, 1)),
    c(0b010, 3, rl(1, 1)),
    c(0b110, 3, rl(0, 2)),
    c(0b0010_1, 5, rl(2, 1)),
    c(0b0111, 4, rl(0, 3)),
    c(0b0011_1, 5, rl(3, 1)),
    c(0b0001_10, 6, rl(4, 1)),
    c(0b0011_0, 5, rl(1, 2)),
    c(0b0001_11, 6, rl(5, 1)),
    c(0b0000_110, 7, rl(6, 1)),
    c(0b0000_100, 7, rl(7, 1)),
    c(0b1110_0, 5, rl(0, 4)),
    c(0b0000_111, 7, rl(2, 2)),
    c(0b0000_101, 7, rl(8, 1)),
    c(0b1111_000, 7, rl(9, 1)),
    c(0b0000_01, 6, ESCAPE),
    c(0b1110_1, 5, rl(0, 5)),
    c(0b0001_01, 6, rl(0, 6)),
    c(0b1111_001, 7, rl(1, 3)),
    c(0b0010_0110, 8, rl(3, 2)),
    c(0b1111_010, 7, rl(10, 1)),
    c(0b0010_0001, 8, rl(11, 1)),
    c(0b0010_0101, 8, rl(12, 1)),
    c(0b0010_0100, 8, rl(13, 1)),
    c(0b0001_00, 6, rl(0, 7)),
    c(0b0010_0111, 8, rl(1, 4)),
    c(0b1111_1100, 8, rl(2, 3)),
    c(0b1111_1101, 8, rl(4, 2)),
    c(0b0000_0010_0, 9, rl(5, 2)),
    c(0b0000_0010_1, 9, rl(14, 1)),
    c(0b0000_0011_1, 9, rl(15, 1)),
    c(0b0000_0011_01, 10, rl(16, 1)),
    c(0b1111_011, 7, rl(0, 8)),
    c(0b1111_100, 7, rl(0, 9)),
    c(0b0010_0011, 8, rl(0, 10)),
    c(0b0010_0010, 8, rl(0, 11)),
    c(0b0010_0000, 8, rl(1, 5)),
    c(0b0000_0011_00, 10, rl(2, 4)),
    c(0b0000_0001_1100, 12, rl(3, 3)),
    c(0b0000_0001_0010, 12, rl(4, 3)),
    c(0b0000_0001_1110, 12, rl(6, 2)),
    c(0b0000_0001_0101, 12, rl(7, 2)),
    c(0b0000_0001_0001, 12, rl(8, 2)),
    c(0b0000_0001_1111, 12, rl(17, 1)),
    c(0b0000_0001_1010, 12, rl(18, 1)),
    c(0b0000_0001_1001, 12, rl(19, 1)),
    c(0b0000_0001_0111, 12, rl(20, 1)),
    c(0b0000_0001_0110, 12, rl(21, 1)),
    c(0b1111_1010, 8, rl(0, 12)),
    c(0b1111_1011, 8, rl(0, 13)),
    c(0b1111_1110, 8, rl(0, 14)),
    c(0b1111_1111, 8, rl(0, 15)),
    c(0b0000_0000_1011_0, 13, rl(1, 6)),
    c(0b0000_0000_1010_1, 13, rl(1, 7)),
    c(0b0000_0000_1010_0, 13, rl(2, 5)),
    c(0b0000_0000_1001_1, 13, rl(3, 4)),
    c(0b0000_0000_1001_0, 13, rl(5, 3)),
    c(0b0000_0000_1000_1, 13, rl(9, 2)),
    c(0b0000_0000_1000_0, 13, rl(10, 2)),
    c(0b0000_0000_1111_1, 13, rl(22, 1)),
    c(0b0000_0000_1111_0, 13, rl(23, 1)),
    c(0b0000_0000_1110_1, 13, rl(24, 1)),
    c(0b0000_0000_1110_0, 13, rl(25, 1)),
    c(0b0000_0000_1101_1, 13, rl(26, 1)),
];

/// Every lookup the slice decoder uses.
#[derive(Debug)]
pub struct Tables {
    pub macroblock_address_increment: Direct<u8>,
    pub macroblock_type_i: Direct<u8>,
    pub macroblock_type_p: Direct<u8>,
    pub macroblock_type_b: Direct<u8>,
    pub coded_block_pattern: Direct<u8>,
    pub motion_code: Direct<i8>,
    pub dmvector: Direct<i8>,
    pub dct_dc_size_luminance: Direct<u8>,
    pub dct_dc_size_chrominance: Direct<u8>,
    pub dct_zero: ByZeros<RunLevel>,
    pub dct_one: ByZeros<RunLevel>,
}

impl Tables {
    fn build() -> Self {
        let zero: Vec<_> = DCT_COEFFICIENTS_ZERO
            .iter()
            .chain(&DCT_COEFFICIENTS_LONG)
            .copied()
            .collect();
        let one: Vec<_> = DCT_COEFFICIENTS_ONE
            .iter()
            .chain(&DCT_COEFFICIENTS_LONG)
            .copied()
            .collect();
        Self {
            macroblock_address_increment: Direct::new(&MACROBLOCK_ADDRESS_INCREMENT),
            macroblock_type_i: Direct::new(&MACROBLOCK_TYPE_I),
            macroblock_type_p: Direct::new(&MACROBLOCK_TYPE_P),
            macroblock_type_b: Direct::new(&MACROBLOCK_TYPE_B),
            coded_block_pattern: Direct::new(&CODED_BLOCK_PATTERN),
            motion_code: Direct::new(&MOTION_CODE),
            dmvector: Direct::new(&DMVECTOR),
            dct_dc_size_luminance: Direct::new(&DCT_DC_SIZE_LUMINANCE),
            dct_dc_size_chrominance: Direct::new(&DCT_DC_SIZE_CHROMINANCE),
            dct_zero: ByZeros::new(&zero),
            dct_one: ByZeros::new(&one),
        }
    }
}

pub static TABLES: LazyLock<Tables> = LazyLock::new(Tables::build);

#[cfg(test)]
#[path = "../tests/unit/vlc/tests.rs"]
mod tests;
