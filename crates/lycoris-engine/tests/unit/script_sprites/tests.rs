use super::*;

#[test]
fn publication_orders_depth_within_each_helper() {
    let mut state = State::default();
    for (group, slot, depth) in [(0, 0, 10), (0, 1, 30), (0, 2, 20), (1, 0, 100)] {
        state.sprites[group][slot] = Sprite {
            attribute: 0,
            size: [1, 1],
            depth,
            ..Sprite::default()
        };
    }
    let rows = state.published();
    assert_eq!(
        rows.iter()
            .map(|s| (s.group, s.slot, s.sequence))
            .collect::<Vec<_>>(),
        vec![(0, 1, 0), (0, 2, 1), (0, 0, 2), (1, 0, 3)]
    );
}

#[test]
fn primitive_wait_selectors_find_only_matching_live_moves() -> std::io::Result<()> {
    let mut state = State::default();
    state.moves.push(Move {
        order: 0,
        group: 1,
        slot: 0,
        kind: 7,
        property: Property::Colour(0),
        duration: 3.0,
        elapsed: 0.0,
        starts: [128.0; 4],
        delta: -64.0,
        quantization: 1,
    });

    assert!(state.is_moving(1, 0, 7));
    assert!(state.is_moving(0xff, 0xff, 7));
    assert!(state.is_moving(1, 0xff, 0xff));
    assert!(!state.is_moving(0, 0xff, 7));
    assert!(!state.is_moving(1, 1, 7));
    assert!(!state.is_moving(1, 0, 8));

    // Native wildcard cursor visits offsets 0, 48, 96, ... while sprite
    // targets are at 0, 80, 160, ...: only the common addresses match.
    for (slot, wildcard_matches) in [(1, false), (3, true), (27, true), (30, false)] {
        state.moves[0].slot = slot;
        assert!(state.is_moving(1, slot as u8, 7));
        assert_eq!(state.is_moving(0xff, 0xff, 7), wildcard_matches);
    }
    state.moves[0].slot = 0;
    state.run(3.0)?;
    assert!(state.is_moving(0xff, 0xff, 7));
    state.run(1.0)?;
    assert!(!state.is_moving(0xff, 0xff, 7));
    Ok(())
}
