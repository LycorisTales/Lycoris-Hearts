use super::*;

/// Signed zeros, subnormals, NaN payloads, infinities, multiples of pi and
/// angles too large for the precise sincos.
fn special_angles() -> Vec<f32> {
    let pi = std::f32::consts::PI;
    [
        0x0000_0000,
        0x8000_0000,
        0x0000_0001,
        0x8000_0001,
        0x007f_ffff,
        0x7fc0_0000,
        0x7fc0_1234,
        0xffa0_0001,
        0x7f80_0001,
        0x7f80_0000,
        0xff80_0000,
        0x7f7f_ffff,
        0xff7f_ffff,
    ]
    .into_iter()
    .map(f32::from_bits)
    .chain([
        pi,
        -pi,
        0.5 * pi,
        2.0 * pi,
        -3.0 * pi,
        0.4,
        -1.25,
        1.0e10,
        -1.0e18,
    ])
    .collect()
}

/// Another key that lands in the same table slot.
fn colliding_key(key: [u32; 3]) -> [u32; 3] {
    let slot = root_quaternion_slot(key);
    (1..=u32::MAX)
        .map(|step| [key[0], key[1], key[2].wrapping_add(step)])
        .find(|other| root_quaternion_slot(*other) == slot)
        .expect("some key shares the slot")
}

fn cached(key: [u32; 3]) -> RootQuaternionEntry {
    ROOT_QUATERNIONS.with(|table| table[root_quaternion_slot(key)].get())
}

fn check(euler: [f32; 3]) {
    let euler = std::hint::black_box(euler);
    let key = euler.map(f32::to_bits);
    let expected = root_quaternion_uncached(euler).map(f32::to_bits);
    assert_eq!(
        root_quaternion(euler).map(f32::to_bits),
        expected,
        "angles {key:x?}"
    );
    assert_eq!(cached(key), Some((key, expected)), "angles {key:x?}");
}

#[test]
fn root_quaternion_repeats_match_a_fresh_evaluation() {
    let angles = special_angles();
    for (index, &first) in angles.iter().enumerate() {
        for &second in &angles {
            let euler = [first, second, angles[(index * 7 + 3) % angles.len()]];
            let rival = colliding_key(euler.map(f32::to_bits)).map(f32::from_bits);
            // A miss fills the slot, the repeat hits it, the rival evicts it
            // and the first angles miss again.
            check(euler);
            check(euler);
            check(rival);
            check(rival);
            check(euler);
        }
    }
}
