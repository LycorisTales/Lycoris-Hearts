use super::*;

#[test]
fn native_helper_display_gate_preserves_sprite_and_animation_state() -> io::Result<()> {
    let mut state = State::default();
    state.sprites[1][0] = Sprite {
        attribute: 0,
        size: [4, 4],
        ..Sprite::default()
    };
    state.moves.push(Move {
        order: 0,
        group: 1,
        slot: 0,
        kind: 8,
        property: Property::Position(0),
        duration: 4.0,
        elapsed: 0.0,
        starts: [0.0; 4],
        delta: 8.0,
        quantization: 1,
    });
    assert_eq!(state.published().len(), 1);
    let mut visible_digest = Vec::new();
    state.fold_digest(|word| visible_digest.push(word));
    state.set_helper_display(1, false);
    let hidden = state.clone();
    assert!(state.published().is_empty());
    assert_eq!(state.sprites[1][0].attribute, 0);
    state.run(1.0)?;
    assert_eq!(state.active_moves(), 1);
    // Native Run samples the current clock before adding sync. A hidden
    // helper advances that clock just like a displayed one.
    assert_eq!(state.sprites[1][0].position[0], 0);
    assert_eq!(state.moves[0].elapsed, 1.0);
    state.run(1.0)?;
    assert_eq!(state.sprites[1][0].position[0], 2);
    assert_eq!(state.moves[0].elapsed, 2.0);
    state = hidden;
    assert_eq!(state.helper_display(1), Some(false));
    let mut hidden_digest = Vec::new();
    state.fold_digest(|word| hidden_digest.push(word));
    assert_ne!(hidden_digest, visible_digest);
    state.set_helper_display(1, true);
    assert_eq!(state.published().len(), 1);
    assert_eq!(state.sprites[1][0].attribute, 0);
    assert_eq!(state.active_moves(), 1);
    state.set_helper_display(GROUP_COUNT, false);
    assert_eq!(state.helper_display(GROUP_COUNT), None);
    Ok(())
}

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
