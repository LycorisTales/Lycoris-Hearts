use super::*;
use crate::sac::{
    arithmetic::PortableCheckpoint,
    idct::VuDotAccumulator,
    output::VuOutputArithmetic,
    pass1::{VuAccumulator, VuArithmetic},
    pass3::VuPass3Arithmetic,
    work::QualifiedTables,
};

/// Raw words Portable treats specially: the first five are finite (signed
/// zeros, subnormals, the smallest normal), the rest are the largest finite
/// values and exponent-255 words.
const SPECIAL: [u32; 12] = [
    0x0000_0000,
    0x8000_0000,
    0x0000_0001,
    0x807f_ffff,
    0x0080_0000,
    0x7f7f_ffff,
    0xff7f_ffff,
    0x7f80_0000,
    0xff80_0000,
    0x7fc0_0000,
    0xffc0_0001,
    0x7f80_0001,
];

const FRAME_CASES: u64 = 96;

/// splitmix64, so every run checks the same cases.
struct Rng(u64);

impl Rng {
    fn bits(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.bits() % bound
    }

    fn pick<T: Copy>(&mut self, values: &[T]) -> T {
        values[self.below(values.len() as u64) as usize]
    }
}

fn exponent_255(word: u32) -> bool {
    word & 0x7f80_0000 == 0x7f80_0000
}

/// A normal float with a random sign and mantissa and an exponent field from
/// 100 up to `top`; 128 keeps magnitudes below 4.
fn float(rng: &mut Rng, top: u64) -> u32 {
    let sign = (rng.below(2) as u32) << 31;
    let exponent = (100 + rng.below(top - 99)) as u32;
    sign | (exponent << 23) | (rng.bits() as u32 & 0x007f_ffff)
}

fn operand(rng: &mut Rng) -> u32 {
    match rng.below(8) {
        0 => rng.pick(&SPECIAL),
        1 => rng.bits() as u32,
        2 => float(rng, 254),
        _ => float(rng, 128),
    }
}

/// A random valid arithmetic checkpoint with `lanes` lanes.
fn checkpoint(rng: &mut Rng, lanes: u8) -> PortableCheckpoint {
    let allowed = if lanes == 0 {
        0
    } else {
        0xf0 & (0xff_u8 << (8 - lanes))
    };
    PortableCheckpoint {
        signs: rng.bits() as u8 & allowed,
        lanes,
    }
}

fn vectors<const N: usize>(rng: &mut Rng, top: u64) -> [[u32; 4]; N] {
    let mut vectors = [[0; 4]; N];
    for word in vectors.as_flattened_mut() {
        *word = float(rng, top);
    }
    vectors
}

#[test]
fn deferred_operations_match_portable_until_a_nonfinite_value_is_recorded() -> io::Result<()> {
    let mut rng = Rng(0x5ac0_0001);
    for case in 0..26_000_u32 {
        let start = checkpoint(&mut rng, (case % 5) as u8);
        let mut portable = Portable::from_snapshot(start)?;
        let mut deferred = Deferred::new(&portable);
        let [a, b, c] = std::array::from_fn(|_| operand(&mut rng));
        let operation = case / 5 % 13;
        let (expected, actual) = match operation {
            0 => (portable.add(a, b), deferred.add(a, b)),
            1 => (portable.sub(a, b), deferred.sub(a, b)),
            2 => (portable.mul(a, b), deferred.mul(a, b)),
            3 => (portable.div(a, b), deferred.div(a, b)),
            4 => (portable.mula(a, b), deferred.mula(a, b)),
            5 => (portable.madd(a, b, c), deferred.madd(a, b, c)),
            6 => (portable.msub(a, b, c), deferred.msub(a, b, c)),
            7 => (portable.madda(a, b, c), deferred.madda(a, b, c)),
            8 => (portable.mini(a, b), deferred.mini(a, b)),
            9 => (portable.max(a, b), deferred.max(a, b)),
            10 => (
                portable.ftoi0(a).map(|value| value as u32),
                deferred.ftoi0(a).map(|value| value as u32),
            ),
            11 => (portable.itof0(a as i32), deferred.itof0(a as i32)),
            _ => (
                portable.take_window_sign_mask().map(u32::from),
                deferred.take_window_sign_mask().map(u32::from),
            ),
        };
        match expected {
            Ok(value) => {
                assert_eq!(actual?, value, "case {case}");
                assert_eq!(deferred.into_portable(), Some(portable), "case {case}");
            }
            Err(_) => {
                // Only a finite quotient by an exponent-255 divisor escapes the
                // mark; in a frame every divisor is an earlier, marked result.
                let escapes = operation == 3 && exponent_255(b);
                assert!(
                    actual.is_err() || escapes || deferred.into_portable().is_none(),
                    "case {case}"
                );
            }
        }
    }
    Ok(())
}

fn check_dot_lanes<const N: usize>(rng: &mut Rng, case: u32) -> io::Result<()> {
    // Mostly finite products; some overflow, some carry a special operand.
    let top = if case % 7 == 0 { 254 } else { 128 };
    let mut a = vectors::<N>(rng, top);
    let b = vectors::<N>(rng, top);
    if rng.below(4) == 0 {
        let index = rng.below(N as u64) as usize;
        let lane = rng.below(4) as usize;
        a[index][lane] = rng.pick(&SPECIAL);
    }
    let lanes = (case / 2 % 5) as u8;
    let mut portable = Portable::from_snapshot(checkpoint(rng, lanes))?;
    let mut deferred = Deferred::new(&portable);
    let expected = portable.dot_lanes(&a, &b);
    let actual = deferred.dot_lanes(&a, &b)?;
    match expected {
        Ok(values) => {
            assert_eq!(actual, values, "case {case}");
            assert_eq!(deferred.into_portable(), Some(portable), "case {case}");
        }
        Err(_) => assert!(deferred.into_portable().is_none(), "case {case}"),
    }
    Ok(())
}

#[test]
fn deferred_dot_products_match_portable_instruction_order() -> io::Result<()> {
    let mut rng = Rng(0x5ac0_0002);
    for case in 0..6_000_u32 {
        if case % 2 == 0 {
            check_dot_lanes::<8>(&mut rng, case)?;
        } else {
            check_dot_lanes::<16>(&mut rng, case)?;
        }
    }
    Ok(())
}

/// Below 2^selector a coefficient keeps the interpolation index inside the
/// table; exactly 2^selector reaches its last entry, and more leaves it.
fn coefficient(rng: &mut Rng, selector: i16, class: u64) -> i16 {
    let limit = 1_i32 << selector.clamp(0, 15);
    let magnitude = match rng.below(16) {
        0 => 0,
        1 if class == 4 => limit,
        2 if class == 4 => 2 * limit,
        3 if class == 4 => 32_768,
        _ => rng.below(limit as u64) as i32,
    };
    let signed = if rng.below(2) == 0 {
        magnitude
    } else {
        -magnitude
    };
    signed.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
}

fn channel(rng: &mut Rng, class: u64) -> Vec<i16> {
    let mut selectors = [0_i16; 28];
    selectors[0] = rng.below(512) as i16;
    for selector in &mut selectors[1..] {
        if rng.below(3) != 0 {
            *selector = 1 + rng.below(30) as i16;
        }
    }
    if class == 7 && rng.below(3) == 0 {
        // An initial or group scale index that may lie outside the table.
        let index = rng.below(28) as usize;
        let value = rng.pick(&[-1, 384, 512, i16::MAX]);
        selectors[index] = value;
    }
    let mut values = selectors.to_vec();
    for &selector in &selectors[1..] {
        if selector != 0 {
            for _ in 0..32 {
                let value = coefficient(rng, selector, class);
                values.push(value);
            }
        }
    }
    values
}

fn history(rng: &mut Rng, class: u64) -> pass3::History {
    let mut history = pass3::History::default();
    let words = history.channels.as_flattened_mut().as_flattened_mut();
    for word in words.iter_mut() {
        *word = if rng.below(64) == 0 {
            rng.pick(&SPECIAL[..5])
        } else {
            float(rng, 128)
        };
    }
    if class == 5 {
        // The largest finite values may overflow later; the rest are refused.
        let index = rng.below(words.len() as u64) as usize;
        words[index] = rng.pick(&SPECIAL[5..]);
    }
    history
}

fn registers(rng: &mut Rng, class: u64) -> [[u32; 4]; 2] {
    let mut registers = [[0; 4]; 2];
    if class == 6 {
        for word in registers.as_flattened_mut() {
            if rng.below(3) == 0 {
                *word = if rng.below(2) == 0 {
                    rng.pick(&SPECIAL)
                } else {
                    float(rng, 254)
                };
            }
        }
    }
    registers
}

fn gain(rng: &mut Rng) -> i16 {
    match rng.below(6) {
        0 => i16::MIN,
        1 => i16::MAX,
        2 => 0,
        3 => -1,
        _ => rng.bits() as i16,
    }
}

/// Assert both outcomes are the same frame or the same error; true for a frame.
fn same_outcome(
    fast: io::Result<DecodedFrame>,
    checked: io::Result<DecodedFrame>,
    case: u64,
) -> bool {
    match (fast, checked) {
        (Ok(fast), Ok(checked)) => {
            assert_eq!(fast, checked, "case {case}");
            true
        }
        (Err(fast), Err(checked)) => {
            assert_eq!(fast.kind(), checked.kind(), "case {case}");
            assert_eq!(fast.to_string(), checked.to_string(), "case {case}");
            false
        }
        (fast, checked) => panic!("case {case}: {fast:?} against {checked:?}"),
    }
}

#[test]
fn portable_reconstruction_matches_checked_portable_on_both_paths() -> io::Result<()> {
    let tables = QualifiedTables::builtin()?.tables;
    let mut rng = Rng(0x5ac0_0003);
    let (mut deferred_runs, mut repeated_runs, mut frames) = (0, 0, 0);
    for case in 0..FRAME_CASES {
        // 0-3 ordinary, 4 extreme coefficients, 5 a special history word,
        // 6 raw entry registers, 7 part-filled lanes or scale indices.
        let class = case % 8;
        let lanes = if class == 7 {
            rng.below(5) as u8
        } else {
            4 * rng.below(2) as u8
        };
        let start = Portable::from_snapshot(checkpoint(&mut rng, lanes))?;
        let expanded = ExpandedChannels {
            channels: [channel(&mut rng, class), channel(&mut rng, class)],
            entropy_bytes_consumed: rng.below(0x8000) as usize,
        };
        let parameters = FrameParameters {
            gain: gain(&mut rng),
            pass1_entry_vf1: registers(&mut rng, class),
            pass3_entry_vf2: registers(&mut rng, class),
        };
        let state = State {
            entropy: EntropyHistory::default(),
            synthesis: history(&mut rng, class),
        };
        let sequence = rng.bits() as u16;
        if state
            .reconstruct_deferred(sequence, &expanded, &tables, &parameters, &start)
            .is_some()
        {
            deferred_runs += 1;
        } else {
            repeated_runs += 1;
        }
        let mut fast_state = state.clone();
        let mut fast_arithmetic = start.clone();
        let fast = fast_state.reconstruct_portable(
            sequence,
            &expanded,
            &tables,
            &parameters,
            &mut fast_arithmetic,
        );
        let mut checked_state = state;
        let mut checked_arithmetic = start;
        let checked = checked_state.reconstruct_expanded(
            sequence,
            &expanded,
            &tables,
            &parameters,
            &mut checked_arithmetic,
        );
        frames += u64::from(same_outcome(fast, checked, case));
        assert_eq!(
            fast_state.synthesis.channels, checked_state.synthesis.channels,
            "case {case}"
        );
        assert_eq!(fast_arithmetic, checked_arithmetic, "case {case}");
    }
    assert!(deferred_runs >= FRAME_CASES / 4, "{deferred_runs}");
    assert!(repeated_runs >= FRAME_CASES / 8, "{repeated_runs}");
    assert!(frames > 0 && frames < FRAME_CASES, "{frames}");
    Ok(())
}

#[test]
fn portable_frame_decoding_matches_checked_decoding() -> io::Result<()> {
    let tables = QualifiedTables::builtin()?.tables;
    // One certain symbol: every value of the frame is zero.
    let mut model_bytes = vec![0; 257];
    model_bytes[0] = 0xff;
    model_bytes[1] = 0x7f;
    let model = ProbabilityModel::parse(&model_bytes)?.0;
    let frame = Frame {
        dependent: false,
        sequence: 7,
        unknown: [0; 2],
        entropy: &[0; 4],
    };
    let parameters = FrameParameters {
        gain: 12402,
        pass1_entry_vf1: [[0; 4]; 2],
        pass3_entry_vf2: [[0; 4]; 2],
    };
    let mut rng = Rng(0x5ac0_0004);
    for case in 0..4 {
        let mut checked_state = State {
            entropy: EntropyHistory::default(),
            synthesis: history(&mut rng, if case == 3 { 5 } else { 0 }),
        };
        let mut fast_state = checked_state.clone();
        let mut checked_arithmetic = Portable::default();
        let mut fast_arithmetic = Portable::default();
        let checked = checked_state.decode_frame(
            &model,
            &frame,
            &tables,
            &parameters,
            &mut checked_arithmetic,
        );
        let fast = fast_state.decode_frame_portable(
            &model,
            &frame,
            &tables,
            &parameters,
            &mut fast_arithmetic,
        );
        same_outcome(fast, checked, case);
        assert_eq!(fast_state.entropy, checked_state.entropy);
        assert_eq!(
            fast_state.synthesis.channels,
            checked_state.synthesis.channels
        );
        assert_eq!(fast_arithmetic, checked_arithmetic);
    }
    Ok(())
}
