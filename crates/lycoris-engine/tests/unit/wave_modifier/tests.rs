use super::*;

fn owner(kind: WaveKind, mask: Vec<u32>, unmasked: bool) -> WaveOwner {
    WaveOwner {
        mesh: ColourObjectId {
            tree_offset: 0,
            node: 1,
        },
        modifier_node: 2,
        kind,
        width: 3,
        height: 3,
        scale: 2.0,
        speed: 6.0,
        drop: 0.5,
        random_drop: false,
        unmasked,
        mask: mask.into(),
        seed: (kind == WaveKind::Normal).then(|| {
            let mut seed = vec![[0.0; 4]; 25];
            seed[12] = [0.0, 1.0, 0.0, 0.0];
            seed.into()
        }),
    }
}

#[test]
fn a_raised_cell_pulls_its_neighbours_and_masks_gate_the_integration() {
    let one = 1.0f32.to_bits();
    let mut mask = vec![one; 25];
    // -0.0 masks a cell for Wave's float compare.
    mask[7] = (-0.0f32).to_bits();
    let owner = owner(WaveKind::Height, mask, false);
    let mut state = WaveState::new(&owner);
    state.field[12][0] = 1.0;
    let mut random = EngineRandom::from_seed(1);
    state.run(&owner, 0.5, &mut random);
    // Centre: v = 1 * (0 + (0 - 4) * 3) = -12; h = 1 + 0.5 * -12 = -5.
    assert_eq!(state.velocity[12][0], -12.0);
    assert_eq!(state.field[12][0], -5.0);
    // Right neighbour: v = 3, h = 1.5.
    assert_eq!(state.field[13][0], 1.5);
    // The -0.0 cell above never moves.
    assert_eq!(state.velocity[7][0], 0.0);
    assert_eq!(state.field[7][0], 0.0);
    // Normals: n = (h13 - h11, -2, h17 - h7) = (0, -2, 1.5) normalised.
    assert_eq!(state.normals[12], [0.0, -0.8, 0.6, 0.0]);
}

#[test]
fn normal_wave_seeds_from_the_mesh_then_simulates_from_the_next_run() {
    let owner = owner(WaveKind::Normal, vec![1; 25], true);
    let mut state = WaveState::new(&owner);
    let mut random = EngineRandom::from_seed(1);
    state.run(&owner, 0.5, &mut random);
    assert!(state.armed && !state.active);
    assert!(WavePresentation::publish(&owner, &state).is_none());
    assert_eq!(state.field[12], [0.0, 1.0, 0.0, 0.0]);
    state.run(&owner, 0.5, &mut random);
    assert!(state.active);
    // Centre y: v = 0 + (0 - 1 * 4 * 3) = -12, field = 1 + 0.5 * -12 = -5.
    assert_eq!(state.velocity[12][1], -12.0);
    assert_eq!(state.field[12][1], -5.0);
    assert!(WavePresentation::publish(&owner, &state).is_some());
}

#[test]
fn random_drops_consume_the_shared_generator_in_native_order() {
    let mut owner = owner(WaveKind::Height, vec![0; 25], true);
    owner.random_drop = true;
    let mut state = WaveState::new(&owner);
    let mut random = EngineRandom::from_seed(7);
    let mut expected = EngineRandom::from_seed(7);
    let x = expected.draw_modulo(3) as usize + 1;
    let y = expected.draw_modulo(3) as usize + 1;
    state.run(&owner, 0.0, &mut random);
    assert_eq!(random.state(), expected.state());
    assert_eq!(state.velocity[y * 5 + x][0], 0.5);
}
