use super::*;
use std::collections::BTreeSet;
use std::fmt::Debug;

/// Kraft sum in units of 2^-20.
fn kraft<T>(codes: &[Code<T>]) -> u64 {
    codes.iter().map(|code| 1_u64 << (20 - code.len)).sum()
}

fn assert_prefix_free<T: Debug>(name: &str, codes: &[Code<T>]) {
    for (i, a) in codes.iter().enumerate() {
        assert!(
            a.len > 0 && a.bits < (1 << a.len),
            "{name}: {a:?} overflows"
        );
        for b in &codes[i + 1..] {
            let len = a.len.min(b.len);
            assert_ne!(
                a.bits >> (a.len - len),
                b.bits >> (b.len - len),
                "{name}: {a:?} and {b:?} share a prefix"
            );
        }
    }
}

/// Every code, followed by all-ones and by all-zeros padding, decodes to
/// its own value and length.
fn assert_decodes<T: Copy + Debug + PartialEq>(
    name: &str,
    codes: &[Code<T>],
    get: impl Fn(u32) -> Entry<T>,
) {
    for code in codes {
        let top = code.bits << (32 - code.len);
        for word in [top, top | (u32::MAX >> code.len)] {
            let entry = get(word);
            assert_eq!(
                (entry.value, entry.len),
                (code.value, code.len),
                "{name}: {code:?} in word {word:#034b}"
            );
        }
    }
}

#[test]
fn short_tables_are_prefix_free_and_decode() {
    let t = &*TABLES;
    assert_prefix_free("B-1", &MACROBLOCK_ADDRESS_INCREMENT);
    assert_decodes("B-1", &MACROBLOCK_ADDRESS_INCREMENT, |w| {
        t.macroblock_address_increment.get(w)
    });
    assert_prefix_free("B-2", &MACROBLOCK_TYPE_I);
    assert_decodes("B-2", &MACROBLOCK_TYPE_I, |w| t.macroblock_type_i.get(w));
    assert_prefix_free("B-3", &MACROBLOCK_TYPE_P);
    assert_decodes("B-3", &MACROBLOCK_TYPE_P, |w| t.macroblock_type_p.get(w));
    assert_prefix_free("B-4", &MACROBLOCK_TYPE_B);
    assert_decodes("B-4", &MACROBLOCK_TYPE_B, |w| t.macroblock_type_b.get(w));
    assert_prefix_free("B-9", &CODED_BLOCK_PATTERN);
    assert_decodes("B-9", &CODED_BLOCK_PATTERN, |w| {
        t.coded_block_pattern.get(w)
    });
    assert_prefix_free("B-10", &MOTION_CODE);
    assert_decodes("B-10", &MOTION_CODE, |w| t.motion_code.get(w));
    assert_prefix_free("B-11", &DMVECTOR);
    assert_decodes("B-11", &DMVECTOR, |w| t.dmvector.get(w));
    assert_prefix_free("B-12", &DCT_DC_SIZE_LUMINANCE);
    assert_decodes("B-12", &DCT_DC_SIZE_LUMINANCE, |w| {
        t.dct_dc_size_luminance.get(w)
    });
    assert_prefix_free("B-13", &DCT_DC_SIZE_CHROMINANCE);
    assert_decodes("B-13", &DCT_DC_SIZE_CHROMINANCE, |w| {
        t.dct_dc_size_chrominance.get(w)
    });

    // Completeness: only the all-zeros word is missing where Annex B
    // forbids it, and the DC size and dmvector tables are complete.
    let full = 1 << 20;
    assert_eq!(kraft(&MACROBLOCK_TYPE_B), full - (full >> 6));
    assert_eq!(kraft(&CODED_BLOCK_PATTERN), full - (full >> 9));
    assert_eq!(kraft(&DMVECTOR), full);
    assert_eq!(kraft(&DCT_DC_SIZE_LUMINANCE), full);
    assert_eq!(kraft(&DCT_DC_SIZE_CHROMINANCE), full);

    // Values: each listed once.
    let values = |codes: &[Code<u8>]| codes.iter().map(|code| code.value).collect::<BTreeSet<_>>();
    assert_eq!(values(&MACROBLOCK_ADDRESS_INCREMENT), (0..=33).collect());
    assert_eq!(values(&CODED_BLOCK_PATTERN), (0..=63).collect());
    assert_eq!(values(&DCT_DC_SIZE_LUMINANCE), (0..=11).collect());
    assert_eq!(values(&DCT_DC_SIZE_CHROMINANCE), (0..=11).collect());
    let motion: BTreeSet<_> = MOTION_CODE.iter().map(|code| code.value).collect();
    assert_eq!(motion, (-16..=16).collect());
}

#[test]
fn dct_tables_are_prefix_free_and_decode() {
    let t = &*TABLES;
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
    assert_prefix_free("B-14", &zero);
    assert_decodes("B-14", &zero, |w| t.dct_zero.get(w));
    assert_prefix_free("B-15", &one);
    assert_decodes("B-15", &one, |w| t.dct_one.get(w));

    // B-14 lacks only the twelve-zero prefix. B-15 also leaves six 12-bit
    // and four 13-bit words unused.
    let full = 1 << 20;
    assert_eq!(kraft(&zero), full - (full >> 12));
    assert_eq!(
        kraft(&one),
        full - (full >> 12) - 6 * (full >> 12) - 4 * (full >> 13)
    );

    // Both tables code the same run/level pairs, each once.
    let pairs = |codes: &[Code<RunLevel>]| {
        let set: BTreeSet<_> = codes
            .iter()
            .map(|code| (code.value.run, code.value.level))
            .collect();
        assert_eq!(set.len(), codes.len());
        set
    };
    assert_eq!(pairs(&zero), pairs(&one));
    assert_eq!(pairs(&zero).len(), 113);

    // Unused words decode to nothing rather than a neighbour.
    assert_eq!(t.dct_zero.get(0).len, 0);
    assert_eq!(t.dct_one.get(0b0000_0001_1101 << 20).len, 0);
    assert_eq!(t.dct_one.get(0b0000_0000_1101_0 << 19).len, 0);
}
