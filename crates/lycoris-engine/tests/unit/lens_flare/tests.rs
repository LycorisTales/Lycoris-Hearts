use super::*;

/// A package whose only FSS node is a lens flare referencing a segment that
/// holds just the 16-byte flare header; `tail` follows the last segment.
fn flare_package(tail: &[u8]) -> Vec<u8> {
    const TREE_BYTES: usize = 32 + 160 + 4;
    let mut node = [0u8; 160];
    node[0..2].copy_from_slice(&160u16.to_le_bytes());
    node[2..4].copy_from_slice(&0x90u16.to_le_bytes());
    node[4..8].copy_from_slice(&(-1i32).to_le_bytes());
    node[8..12].copy_from_slice(&(TREE_BYTES as u32).to_le_bytes());
    node[15] = lens_flare::NODE_LENS_FLARE;
    let mut package = b"FSS\0".to_vec();
    package.extend_from_slice(&((TREE_BYTES - 16) as u32).to_le_bytes());
    package.extend_from_slice(&0u32.to_le_bytes());
    package.extend_from_slice(&(TREE_BYTES as u32).to_le_bytes());
    // Opcode 2 (names on, one node), opcode 3 (the record), opcode 1 (end).
    for word in [2u32, 1, 1, 3] {
        package.extend_from_slice(&word.to_le_bytes());
    }
    package.extend_from_slice(&node);
    package.extend_from_slice(&1u32.to_le_bytes());
    assert_eq!(package.len(), TREE_BYTES);
    // The flare segment: chain header, then colour/intensity/count only.
    package.extend_from_slice(b"LFLR");
    package.extend_from_slice(&16u32.to_le_bytes());
    package.extend_from_slice(&0u32.to_le_bytes());
    package.extend_from_slice(&0u32.to_le_bytes());
    package.extend_from_slice(&0u32.to_le_bytes());
    package.extend_from_slice(&0x0080_8080u32.to_le_bytes());
    package.extend_from_slice(&1f32.to_le_bytes());
    package.extend_from_slice(&1u16.to_le_bytes());
    package.extend_from_slice(&[0, 1]);
    package.extend_from_slice(tail);
    package
}

#[test]
fn a_flare_element_past_its_segment_is_read_from_the_bytes_after_it() -> io::Result<()> {
    // One iris ghost: type 2, position, alpha, colour, sides, radius, soft.
    let mut iris = Vec::new();
    for word in [2u32, 0.5f32.to_bits(), 1f32.to_bits(), 0x00FF_FFFF, 6] {
        iris.extend_from_slice(&word.to_le_bytes());
    }
    iris.extend_from_slice(&20f32.to_le_bytes());
    iris.extend_from_slice(&4f32.to_le_bytes());
    let owners = owners_from_package(&flare_package(&iris))?;
    assert_eq!(owners.len(), 1);
    assert!(matches!(
        owners[0].definition.elements[..],
        [lycoris_formats::lens_flare::Element {
            shape: Shape::Iris { sides: 6, .. },
            ..
        }]
    ));
    // Nothing after the header: the node gets no flare, the package loads.
    assert!(owners_from_package(&flare_package(&[]))?.is_empty());
    Ok(())
}

fn shape(streaks: i32, rays: i32) -> FlareShape {
    FlareShape {
        centre: 0x00FF_FFFF,
        edge: 0x0080_8080,
        streaks,
        rays,
        length: [30.0, 40.0],
        width: [2.0, 3.0],
        length_jitter: 6.0,
        width_jitter: 1.0,
        step: 0.25,
    }
}

#[test]
fn first_streak_takes_one_angle_draw_then_base_and_per_ray_jitter() {
    let mut random = EngineRandom::from_seed(0x1234_5678);
    let mut expected = random.clone();
    let layout = make_flare(&shape(1, 2), &mut random);

    let pi = f32::from_bits(0x4049_0fdb);
    let angle = mul(pi, mul(2.0, expected.draw_float()));
    let length = add(30.0, mul(10.0, expected.draw_float()));
    let width = add(2.0, mul(1.0, expected.draw_float()));
    let lengths = [add(length, mul(6.0, expected.draw_float())), 0.0];
    let widths_0 = add(width, mul(1.0, expected.draw_float()));
    let length_1 = add(length, mul(6.0, expected.draw_float()));
    let width_1 = add(width, mul(1.0, expected.draw_float()));

    assert_eq!(layout.streaks.len(), 1);
    let streak = layout.streaks[0];
    // The stored angle is offset by half the two-ray fan, 0.5 * 0.25 * 2.
    assert_eq!(streak.angle, sub(angle, 0.25));
    assert_eq!(streak.lengths[0], lengths[0]);
    assert_eq!(streak.widths[0], widths_0);
    assert_eq!(streak.lengths[1], length_1);
    assert_eq!(streak.widths[1], width_1);
    assert_eq!(&streak.lengths[2..], &[0.0; 6]);
    assert_eq!(layout.extent, streak.lengths[0].max(streak.lengths[1]));
    // Exactly seven draws: the next one matches.
    assert_eq!(random.draw(), expected.draw());
}

#[test]
fn later_streaks_keep_the_folded_gap_from_stored_angles() {
    let mut random = EngineRandom::from_seed(0x0BAD_F00D);
    let layout = make_flare(&shape(4, 1), &mut random);
    assert_eq!(layout.streaks.len(), 4);
    let pi = f32::from_bits(0x4049_0fdb);
    let two_pi = f32::from_bits(0x40c9_0fdb);
    let fan = mul(0.5, 0.25);
    for (index, streak) in layout.streaks.iter().enumerate() {
        let drawn = add(streak.angle, fan);
        // Every gap the search can settle on is pi/2 halved some times.
        let nearest = layout.streaks[..index]
            .iter()
            .map(|earlier| {
                let mut difference = sub(earlier.angle, drawn);
                if !(difference <= pi) {
                    difference = sub(difference, two_pi);
                }
                difference.abs()
            })
            .fold(f32::INFINITY, f32::min);
        assert!(nearest > 0.0, "streak {index} repeats an earlier angle");
    }
    let extent = layout
        .streaks
        .iter()
        .flat_map(|streak| [streak.lengths[0], streak.widths[0]])
        .fold(0.0f32, f32::max);
    assert_eq!(layout.extent, extent);
}

#[test]
fn no_streaks_draw_nothing() {
    let mut random = EngineRandom::from_seed(7);
    let mut expected = random.clone();
    let layout = make_flare(&shape(0, 3), &mut random);
    assert!(layout.streaks.is_empty());
    assert_eq!(layout.extent, 0.0);
    assert_eq!(random.draw(), expected.draw());
}
