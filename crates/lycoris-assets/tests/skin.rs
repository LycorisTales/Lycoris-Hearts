use lycoris_assets::skin::{MatrixRows, SkinMatrix, deform_block};
use lycoris_assets::skin::{build_palette, inverse_rotate_matrix};
use lycoris_formats::physique::Header;

const IDENTITY: MatrixRows = [
    [1., 0., 0., 0.],
    [0., 1., 0., 0.],
    [0., 0., 1., 0.],
    [0., 0., 0., 1.],
];

#[test]
fn inverse_rotate_preserves_engine_scale_behavior() {
    let matrix = [
        [0., -1., 0., 10.],
        [1., 0., 0., 20.],
        [0., 0., 1., 30.],
        [0., 0., 0., 1.],
    ];
    assert_eq!(
        inverse_rotate_matrix(&matrix),
        [
            [0., 1., 0., -20.],
            [-1., 0., 0., 10.],
            [0., 0., 1., -30.],
            [0., 0., 0., 1.],
        ]
    );
    let scaled = [
        [2., 0., 0., 3.],
        [0., 4., 0., 5.],
        [0., 0., 8., 7.],
        [0., 0., 0., 1.],
    ];
    // A general inverse would divide by scale; the recovered function transposes it.
    assert_eq!(
        inverse_rotate_matrix(&scaled),
        [
            [2., 0., 0., -6.],
            [0., 4., 0., -20.],
            [0., 0., 8., -56.],
            [0., 0., 0., 1.],
        ]
    );
}

#[test]
fn palette_resolves_node_indices_and_mesh_inverse() -> std::io::Result<()> {
    let bytes = block_data(&[0.]);
    let mut modifier = header(&bytes);
    modifier.bone_nodes = vec![1];
    modifier.inverse_bind = vec![[1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0.]];
    let world = [
        [0., -1., 0., 10.],
        [1., 0., 0., 20.],
        [0., 0., 1., 30.],
        [0., 0., 0., 1.],
    ];
    let worlds = [Some(IDENTITY), Some(world)];
    let palette = build_palette(&modifier, &world, &worlds, 1)?;
    let blocks = modifier.influence_blocks(1, 1)?;
    assert_eq!(
        deform_block(&blocks[0], &palette, &[[4., 5., 6.]], None, 1)?.positions,
        [[4., 5., 6.]]
    );
    assert!(build_palette(&modifier, &world, &worlds, 0).is_err());
    assert!(build_palette(&modifier, &world, &worlds[..1], 1).is_err());
    assert!(build_palette(&modifier, &world, &[Some(IDENTITY), None], 1).is_err());
    modifier.inverse_bind.clear();
    assert!(build_palette(&modifier, &world, &worlds, 1).is_err());
    Ok(())
}

fn block_data(weights: &[f32]) -> Vec<u8> {
    let mut bytes = vec![0u8; 48];
    bytes[0..2].copy_from_slice(&48u16.to_le_bytes());
    bytes[2..4].copy_from_slice(&1u16.to_le_bytes());
    bytes[4..6].copy_from_slice(&(weights.len() as u16).to_le_bytes());
    bytes[8..12].copy_from_slice(&20u32.to_le_bytes());
    bytes[12..16].copy_from_slice(&32u32.to_le_bytes());
    bytes[16] = weights.len() as u8 - 1;
    bytes[20..24].copy_from_slice(&[16, 1, 2, 3]);
    for (index, weight) in weights.iter().enumerate() {
        bytes[32 + index * 4..36 + index * 4].copy_from_slice(&weight.to_le_bytes());
    }
    bytes
}

fn header(bytes: &[u8]) -> Header<'_> {
    Header {
        block_count: 1,
        bone_nodes: vec![],
        inverse_bind: vec![],
        double_buffered: false,
        blocks: bytes,
    }
}

#[test]
fn noncommuting_palette_product_and_single_influence() -> std::io::Result<()> {
    let inverse_mesh = [
        [2., 0., 0., 1.],
        [0., 3., 0., 2.],
        [0., 0., 4., 3.],
        [0., 0., 0., 1.],
    ];
    let bone = [
        [0., -1., 0., 10.],
        [1., 0., 0., 20.],
        [0., 0., 1., 30.],
        [0., 0., 0., 1.],
    ];
    let bind = [
        [1., 0., 0., 1.],
        [0., 1., 0., 2.],
        [0., 0., 1., 3.],
        [0., 0., 0., 1.],
    ];
    let palette = [SkinMatrix::from_engine_rows(&inverse_mesh, &bone, &bind)];
    let bytes = block_data(&[f32::NAN]);
    let blocks = header(&bytes).influence_blocks(1, 1)?;
    let result = deform_block(
        &blocks[0],
        &palette,
        &[[4., 5., 6.]],
        Some(&[[1., 0., 0.]]),
        1,
    )?;
    // Bind -> (5,7,9), bone -> (3,25,39), inverse mesh -> (7,77,159).
    assert_eq!(result.positions, [[7., 77., 159.]]);
    assert_eq!(result.normals, Some(vec![[0., 3., 0.]]));
    assert!(deform_block(&blocks[0], &[], &[[0.; 3]], None, 1).is_err());
    assert!(deform_block(&blocks[0], &palette, &[[0.; 3]], None, 0).is_err());
    assert!(deform_block(&blocks[0], &palette, &[], None, 1).is_err());
    assert!(deform_block(&blocks[0], &palette, &[[0.; 3]], Some(&[]), 1).is_err());
    Ok(())
}

#[test]
fn multi_influence_paths_preserve_coefficients_and_normal_magnitude() -> std::io::Result<()> {
    let palette: Vec<_> = (1..=4)
        .map(|translation| {
            let mut bone = IDENTITY;
            bone[0][3] = translation as f32;
            SkinMatrix::from_engine_rows(&IDENTITY, &bone, &IDENTITY)
        })
        .collect();
    for count in 2..=4 {
        let weights = &([1., 2., 3., 4.])[..count];
        let bytes = block_data(weights);
        let blocks = header(&bytes).influence_blocks(1, 4)?;
        let result = deform_block(
            &blocks[0],
            &palette,
            &[[1., 0., 0.]],
            Some(&[[2., 0., 0.]]),
            1,
        )?;
        let (position, normal) = match count {
            2 => (8., 6.),
            3 => (20., 12.),
            _ => (40., 20.),
        };
        assert_eq!(result.positions, [[position, 0., 0.]]);
        assert_eq!(result.normals, Some(vec![[normal, 0., 0.]]));
    }
    Ok(())
}

/// The in-place deformation is the same arithmetic as the allocating one:
/// every output vertex is a function of the input vertex of the same index, so
/// writing the result back over its input cannot change it. Checked as bit
/// patterns, not approximately.
#[test]
fn deforming_in_place_reproduces_the_allocating_deformation() -> std::io::Result<()> {
    use lycoris_assets::skin::{deform_block_in_place, deform_meshes, deform_meshes_in_place};
    use lycoris_formats::{fps::Geometry, model::Mesh};

    let palette: Vec<_> = (1..=4)
        .map(|translation| {
            let mut bone = IDENTITY;
            bone[0][3] = translation as f32;
            bone[1][3] = -(translation as f32);
            SkinMatrix::from_engine_rows(&IDENTITY, &bone, &IDENTITY)
        })
        .collect();
    let positions = [[1.5, -2.25, 0.75], [0.0, 4.0, -1.0], [-3.5, 0.5, 2.0]];
    let normals = [[2.0, 0.0, 1.0], [0.0, -1.0, 0.5], [1.0, 1.0, -1.0]];
    for count in 1..=4 {
        let weights = &([1., 2., 3., 4.])[..count];
        let bytes = block_data(weights);
        let blocks = header(&bytes).influence_blocks(1, 4)?;
        let reference = deform_block(
            &blocks[0],
            &palette,
            &positions[..1],
            Some(&normals[..1]),
            1,
        )?;
        let mut in_place = positions[..1].to_vec();
        let mut moved = normals[..1].to_vec();
        deform_block_in_place(&blocks[0], &palette, &mut in_place, Some(&mut moved), 1)?;
        assert_eq!(
            in_place
                .iter()
                .map(|value| value.map(f32::to_bits))
                .collect::<Vec<_>>(),
            reference
                .positions
                .iter()
                .map(|value| value.map(f32::to_bits))
                .collect::<Vec<_>>(),
            "{count} influence(s): the in-place positions are the allocating ones, bit for bit"
        );
        assert_eq!(
            moved
                .iter()
                .map(|value| value.map(f32::to_bits))
                .collect::<Vec<_>>(),
            reference
                .normals
                .unwrap_or_default()
                .iter()
                .map(|value| value.map(f32::to_bits))
                .collect::<Vec<_>>(),
            "{count} influence(s): the in-place normals too"
        );
    }

    // The whole-modifier entry point, with the record count the header states.
    let bytes = block_data(&[1., 2.]);
    let modifier = header(&bytes);
    let blocks = modifier.influence_blocks(1, 4)?;
    let mesh = |normals: Option<Vec<[f32; 3]>>| Mesh {
        geometry: Geometry {
            record_offset: 0,
            positions: positions[..1].to_vec(),
            triangles: Vec::new(),
            colours: None,
            normals,
            uvs: None,
        },
        material: None,
    };
    for carries_normals in [true, false] {
        let source = carries_normals.then(|| normals[..1].to_vec());
        let meshes = [mesh(source.clone())];
        let reference = deform_meshes(&modifier, &palette, &meshes, 1, 16)?;
        let mut in_place = [mesh(source)];
        deform_meshes_in_place(&modifier, &palette, &mut in_place, 1, 16)?;
        assert_eq!(
            in_place[0].geometry.positions, reference[0].positions,
            "carries_normals {carries_normals}"
        );
        assert_eq!(
            in_place[0].geometry.normals, reference[0].normals,
            "an absent normal stream stays absent, and a present one is deformed"
        );
    }
    // The refusals are the allocating path's, in the same order.
    let mut short = [[0.0f32; 3]];
    assert!(deform_block_in_place(&blocks[0], &palette, &mut short, None, 0).is_err());
    let mut none: [[f32; 3]; 0] = [];
    assert!(deform_block_in_place(&blocks[0], &palette, &mut none, None, 1).is_err());
    let mut empty_normals: Vec<[f32; 3]> = Vec::new();
    assert!(
        deform_block_in_place(
            &blocks[0],
            &palette,
            &mut short,
            Some(&mut empty_normals),
            1
        )
        .is_err()
    );
    let mut two = [mesh(None), mesh(None)];
    assert!(
        deform_meshes_in_place(&modifier, &palette, &mut two, 1, 16).is_err(),
        "a record count the header does not state is refused, as it is for `deform_meshes`"
    );
    Ok(())
}

#[test]
fn record_skin_deforms_from_its_authored_two_influence_stream() -> std::io::Result<()> {
    use lycoris_assets::skin::deform_record_skin_in_place;
    use lycoris_formats::fps::RecordSkin;
    let mut second = IDENTITY;
    second[0][3] = 8.0;
    let palette = [
        SkinMatrix::from_engine_rows(&IDENTITY, &IDENTITY, &IDENTITY),
        SkinMatrix::from_engine_rows(&IDENTITY, &second, &IDENTITY),
    ];
    let record = RecordSkin {
        slots: vec![[0, 1], [0, 0]],
        weights: vec![[0.25, 0.75], [0.0, 0.0]],
    };
    let mut positions = [[2.0, 1.0, 0.0], [9.0, 3.0, 1.0]];
    let mut normals = vec![[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    deform_record_skin_in_place(&record, &palette, &mut positions, Some(&mut normals), 2)?;
    assert_eq!(positions, [[8.0, 1.0, 0.0], [9.0, 3.0, 1.0]]);
    assert_eq!(normals, [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    Ok(())
}
