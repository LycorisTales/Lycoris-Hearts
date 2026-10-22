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
