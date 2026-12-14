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
        tree: 0,
        name: [0; 16],
        category: 0,
        node_type: 1,
        instanced: false,
        facing: Default::default(),
        sphere: ([0.0; 3], 1.0),
        static_world: None,
        root: None,
    }
}

#[test]
fn impact_distributes_only_inside_the_interior_grid() {
    let mesh = owner(WaveKind::Normal, vec![1f32.to_bits(); 25], true);
    let mut state = WaveState::new(&mesh);
    state.impact(&mesh, [1., 1.], [4., 0., 8.]);
    state.impact(&mesh, [5., 1.], [100., 0., 100.]);
    for i in [6, 7, 11, 12] {
        assert_eq!(state.velocity[i], [1., 0., 2., 0.]);
    }
    assert_eq!(state.velocity.iter().map(|v| v[0]).sum::<f32>(), 4.);
}

#[test]
fn disturbances_consume_random_even_without_elapsed_time() {
    for kind in [WaveKind::Height, WaveKind::Normal] {
        let mut mesh = owner(kind, vec![1f32.to_bits(); 25], true);
        mesh.random_drop = true;
        let mut state = WaveState::new(&mesh);
        let mut draws = EngineRandom::from_seed(23);
        let mut expected = draws.clone();
        if kind == WaveKind::Normal {
            state.run(&mesh, 0., &mut draws);
            assert_eq!(draws.state(), expected.state());
        }
        let field = state.field.clone();
        state.run(&mesh, 0., &mut draws);
        expected.draw_modulo(mesh.width);
        expected.draw_modulo(mesh.height);
        if kind == WaveKind::Normal {
            for _ in 0..3 {
                expected.draw_float();
            }
        }
        assert_eq!(draws.state(), expected.state());
        if kind == WaveKind::Height {
            assert_eq!(state.field, field);
        }
    }
}

/// A 160-byte FSS node record named `name`, with unit rotations and scales.
fn record(parent: i32, category: u8, kind: u8, name: &[u8]) -> [u8; 160] {
    let mut bytes = [0; 160];
    bytes[..2].copy_from_slice(&160u16.to_le_bytes());
    bytes[2..4].copy_from_slice(&0x90u16.to_le_bytes());
    bytes[4..8].copy_from_slice(&parent.to_le_bytes());
    bytes[14] = category;
    bytes[15] = kind;
    for offset in [0x30, 0x44, 0x48, 0x4c, 0x60, 0x74, 0x78, 0x7c] {
        bytes[offset..offset + 4].copy_from_slice(&1.0f32.to_le_bytes());
    }
    bytes[0x90..0x90 + name.len()].copy_from_slice(name);
    bytes
}

fn with_word(mut bytes: [u8; 160], at: usize, value: u32) -> [u8; 160] {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    bytes
}

/// One chain segment: the 16-byte header, then the payload; `next` links the
/// segment that follows.
fn chunk(magic: &[u8; 4], payload: &[u8], next: bool) -> Vec<u8> {
    let length = (payload.len() + 16) as u32;
    let mut bytes = magic.to_vec();
    bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&if next { length } else { 0 }.to_le_bytes());
    bytes.extend_from_slice(payload);
    bytes
}

/// A named FSS tree: 36 bytes plus 160 per node.
fn fss(nodes: &[[u8; 160]]) -> Vec<u8> {
    let mut payload = Vec::new();
    for word in [2u32, 1, nodes.len() as u32, 3] {
        payload.extend_from_slice(&word.to_le_bytes());
    }
    for node in nodes {
        payload.extend_from_slice(node);
    }
    payload.extend_from_slice(&1u32.to_le_bytes());
    chunk(b"FSS\0", &payload, true)
}

/// A 1 x 1 height wave record.
fn wave_segment() -> Vec<u8> {
    let mut payload = vec![0u8; 0x20 + 12 * 4];
    payload[0..4].copy_from_slice(&1u32.to_le_bytes());
    payload[4..8].copy_from_slice(&1u32.to_le_bytes());
    chunk(b"IDOM", &payload, false)
}

/// Each owner records its mesh's tree, name and class. A type-1/8 node whose
/// `+0x18` names the mesh marks it instanced; only that one hop counts, so a
/// type-1 node behind a type-9 link leaves the mesh unmarked.
#[test]
fn from_package_records_tree_name_class_and_instancing() -> io::Result<()> {
    let wave_at = 676 + 836;
    let first = fss(&[
        record(-1, 3, 6, b"Root"),
        record(0, 0, 1, b"Water"),
        with_word(record(1, 0, physique::NODE_WAVE, b"Wave"), 8, wave_at),
        with_word(record(0, 0, 8, b"Copy"), 0x18, 1),
    ]);
    let second = fss(&[
        record(-1, 3, 6, b"Root"),
        record(0, 2, 1, b"Pool"),
        with_word(record(1, 2, physique::NODE_WAVE, b"Wave"), 8, wave_at),
        with_word(record(0, 2, 9, b"Link"), 0x18, 1),
        with_word(record(0, 2, 1, b"Far"), 0x18, 3),
    ]);
    assert_eq!((first.len(), second.len()), (676, 836));
    let package = [first, second, wave_segment()].concat();
    let layout = WaveLayout::from_package(&package)?;
    let [water, pool] = layout.owners.as_slice() else {
        panic!("expected two wave owners, got {:?}", layout.owners.len());
    };
    assert_eq!(
        (water.tree, water.mesh.node, water.modifier_node),
        (0, 1, 2)
    );
    assert_eq!(&water.name[..6], b"Water\0");
    assert_eq!((water.category, water.node_type), (0, 1));
    assert!(water.instanced);
    assert_eq!(water.root, Some(0));
    assert!(water.static_world.is_some());
    assert_eq!(
        water.sphere,
        ([0.0; 3], crate::clip_out_model::DEFAULT_RADIUS)
    );
    assert_eq!(
        (pool.tree, pool.mesh.tree_offset, pool.mesh.node),
        (1, 676, 1)
    );
    assert_eq!(&pool.name[..5], b"Pool\0");
    assert_eq!((pool.category, pool.node_type), (2, 1));
    assert!(!pool.instanced);
    Ok(())
}

/// An owner marked in the skip list keeps its grid and draws no Random; the
/// other owner runs as it would alone.
#[test]
fn run_skips_marked_owners() {
    let mut first = owner(WaveKind::Height, vec![1.0f32.to_bits(); 25], true);
    first.random_drop = true;
    let second = first.clone();
    let layout = Arc::new(WaveLayout {
        owners: vec![first, second],
        ..WaveLayout::default()
    });
    let mut random = EngineRandom::from_seed(3);
    let mut runtime = WaveRuntime::new(lycoris_core::DiskIndex(0), None, layout, &mut random);
    let before = runtime.states[0].clone();
    let mut expected = random.clone();
    let mut control = runtime.states[1].clone();
    control.run(&runtime.layout.owners[1], 0.5, &mut expected);
    runtime.run(0.5, &mut random, &[true, false]);
    assert_eq!(runtime.states[0], before);
    assert_eq!(runtime.states[1], control);
    assert_eq!(random.state(), expected.state());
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
fn random_drops_draw_x_then_y_from_the_shared_generator() {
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
