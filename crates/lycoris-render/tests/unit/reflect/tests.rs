use super::*;
#[test]
fn fire_cell_source_probe() -> io::Result<()> {
    use lycoris_formats::{
        chain, fas,
        source::{DEFAULT_READ_LIMIT, open_source},
        ssf,
        vfs::Vfs,
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        return Ok(());
    };
    let source = open_source(&std::path::PathBuf::from(path), DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let mut vfs = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let package = vfs.read(&"1657#0.1/1~0".parse()?)?;
    let animation_bytes = vfs.read(&"1657#6.1/2".parse()?)?;
    let segments = chain::segments(&package, 4096)?;
    assert!(package_has_reflect(&segments)?);
    let ordinary = vfs.read(&"1207#0.1/1~0".parse()?)?;
    let ordinary_segments = chain::segments(&ordinary, 4096)?;
    assert!(
        !package_has_reflect(&ordinary_segments)?,
        "control model unexpectedly carries a Reflect modifier"
    );
    let (_tree_segment, fss) = segments
        .iter()
        .enumerate()
        .find(|(_, segment)| segment.magic == *b"FSS\0")
        .ok_or_else(|| invalid("Fire Cell tree missing"))?;
    let tree = ssf::parse(fss, 65536, 65536)?;
    let animation = fas::parse(&animation_bytes, 4096, fas::Limits::default())?
        .ok_or_else(|| invalid("Fire Cell clip missing"))?;
    let pose = crate::pose::ScenePose::sample(&tree, fss.offset, &animation, 36.0, false)?;

    let matrix = [
        [-1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., -1., 0.],
        [0., 0., 0., 1.],
    ];
    let root = lycoris_assets::transform::NodeMatrices {
        base: matrix,
        world: matrix,
    };
    let instances = crate::pose::prepare_posed(
        &segments,
        root,
        lycoris_assets::transform::ScaleFlagMode::ForceInherit,
        lycoris_formats::model::Limits {
            records: 65536,
            vertices: 4 * 1024 * 1024,
            triangles: 4 * 1024 * 1024,
        },
        &pose,
    )?;
    let native = std::env::var_os("LYCORIS_REFLECT_MEMORY")
        .map(std::path::PathBuf::from)
        .map(std::fs::read)
        .transpose()?;
    let mut checked = false;
    for instance in &instances {
        let Some(attachment) = instance.attachment else {
            continue;
        };
        if instance.prepared.meshes.len() < 12 {
            continue;
        }
        let blocks = record_blocks(&segments, attachment, 6)?;
        if blocks.is_empty() {
            continue;
        }
        let pairs = &blocks[0];
        let hierarchy = tree.hierarchy()?;
        let source_node = tree.spf_attachment_source(attachment.node)?;
        let sibling_modifiers: Vec<u8> = tree
            .nodes
            .iter()
            .enumerate()
            .filter(|(child, node)| {
                hierarchy.parents.get(*child).copied().flatten() == Some(source_node)
                    && (0x40..=0x47).contains(&node.node_type())
            })
            .map(|(_, node)| node.node_type())
            .collect();
        println!(
            "Fire Cell source modifier types {sibling_modifiers:?}; special texture flags 0x{:x}",
            crate::uv_shift::special_texture_flags(segments[instance.segment_index].data)
        );
        let worlds = crate::pose::evaluate_tree_posed(
            &tree,
            fss.offset,
            root,
            lycoris_assets::transform::ScaleFlagMode::ForceInherit,
            65536,
            &pose,
        )?;
        let world = worlds[attachment.node]
            .ok_or_else(|| invalid("world missing"))?
            .world;
        let mut native_record = 0x009a3560usize;
        for record in 0..12 {
            let mesh = &instance.prepared.meshes[record];
            let blocks = record_blocks(&segments, attachment, record)?;
            let original = mesh
                .geometry
                .uvs
                .clone()
                .ok_or_else(|| invalid("uv missing"))?;
            let mut uvs = original.clone();
            let normals = mesh
                .geometry
                .normals
                .as_deref()
                .ok_or_else(|| invalid("normal missing"))?;
            for pairs in &blocks {
                apply_record(
                    pairs,
                    &mesh.geometry.positions,
                    normals,
                    &mut uvs,
                    &world,
                    [0.0, -72.61201477, -400.0],
                )?;
            }
            if record < 6 {
                assert!(blocks.is_empty());
                assert_eq!(uvs, original, "unselected record {record} moved");
            } else {
                assert!(!blocks.is_empty(), "record {record} missing Reflect block");
                assert_ne!(uvs, original, "record {record} remained at file UV");
            }
            if let Some(native) = &native {
                let count = u16::from_le_bytes(
                    native[native_record + 0x16..native_record + 0x18]
                        .try_into()
                        .map_err(io::Error::other)?,
                ) as usize;
                let uv_offset = u16::from_le_bytes(
                    native[native_record + 0x1c..native_record + 0x1e]
                        .try_into()
                        .map_err(io::Error::other)?,
                ) as usize;
                assert_eq!(count, uvs.len(), "native record {record} count");
                let mut worst = 0.0f32;
                let mut wrapped_worst = 0.0f32;
                for vertex in 0..count {
                    let at = native_record + uv_offset + vertex * 4;
                    let expected = [
                        i16::from_le_bytes(native[at..at + 2].try_into().map_err(io::Error::other)?)
                            as f32
                            / 4096.0,
                        i16::from_le_bytes(
                            native[at + 2..at + 4]
                                .try_into()
                                .map_err(io::Error::other)?,
                        ) as f32
                            / 4096.0,
                    ];
                    for lane in 0..2 {
                        let delta = uvs[vertex][lane] - expected[lane];
                        worst = worst.max(delta.abs());
                        wrapped_worst = wrapped_worst.max(if lane == 0 {
                            (delta - delta.round()).abs()
                        } else {
                            delta.abs()
                        });
                    }
                }
                assert!(
                    worst <= 2.0 / 4096.0,
                    "record {record} differs from native packed UV: {worst}"
                );
                println!(
                    "Fire Cell record {record}: {count} verts, worst packed difference {worst}, repeat-equivalent error {wrapped_worst}"
                );
            }
            if let Some(native) = &native {
                let delta = i16::from_le_bytes(
                    native[native_record + 4..native_record + 6]
                        .try_into()
                        .map_err(io::Error::other)?,
                ) as usize;
                native_record += delta;
            }
        }
        let mesh = &instance.prepared.meshes[6];
        let normals = mesh
            .geometry
            .normals
            .as_deref()
            .ok_or_else(|| invalid("normal missing"))?;
        let mut fixed = mesh
            .geometry
            .uvs
            .clone()
            .ok_or_else(|| invalid("uv missing"))?;
        let mut camera_moved = fixed.clone();
        apply_record(
            pairs,
            &mesh.geometry.positions,
            normals,
            &mut fixed,
            &world,
            [0.0, -72.61201477, -400.0],
        )?;
        apply_record(
            pairs,
            &mesh.geometry.positions,
            normals,
            &mut camera_moved,
            &world,
            [30.0, -72.61201477, -400.0],
        )?;
        assert_ne!(
            fixed, camera_moved,
            "camera-only movement did not update Reflect UV"
        );
        let next_pose = crate::pose::ScenePose::sample(&tree, fss.offset, &animation, 37.0, false)?;
        let next = crate::pose::prepare_posed(
            &segments,
            root,
            lycoris_assets::transform::ScaleFlagMode::ForceInherit,
            lycoris_formats::model::Limits {
                records: 65536,
                vertices: 4 * 1024 * 1024,
                triangles: 4 * 1024 * 1024,
            },
            &next_pose,
        )?;
        let next_instance = next
            .iter()
            .find(|item| item.attachment == Some(attachment))
            .ok_or_else(|| invalid("next Fire Cell instance missing"))?;
        let next_worlds = crate::pose::evaluate_tree_posed(
            &tree,
            fss.offset,
            root,
            lycoris_assets::transform::ScaleFlagMode::ForceInherit,
            65536,
            &next_pose,
        )?;
        let next_world = next_worlds[attachment.node]
            .ok_or_else(|| invalid("next world missing"))?
            .world;
        let next_mesh = &next_instance.prepared.meshes[6];
        let next_normals = next_mesh
            .geometry
            .normals
            .as_deref()
            .ok_or_else(|| invalid("next normal missing"))?;
        let mut animation_moved = next_mesh
            .geometry
            .uvs
            .clone()
            .ok_or_else(|| invalid("next UV missing"))?;
        apply_record(
            pairs,
            &next_mesh.geometry.positions,
            next_normals,
            &mut animation_moved,
            &next_world,
            [0.0, -72.61201477, -400.0],
        )?;
        assert_ne!(
            fixed, animation_moved,
            "animation-only movement did not update Reflect UV"
        );
        checked = true;
        break;
    }
    assert!(checked, "Fire Cell Reflect attachment not found");
    source.validate_revision(&revision)?;
    Ok(())
}

#[test]
fn live_basis_changes_azimuth_and_strips_nonuniform_scale() -> io::Result<()> {
    // Local D points +Z and N points +Y: native reflector yields -Z.
    // Identity therefore emits U=1; rotating local Z onto world X emits
    // U=1/4. These quadrant endpoints come directly from ENG328660/6D0,
    // independently of reflected_uv and its polynomial implementation.
    for (world, expected_u) in [
        (
            [
                [2., 0., 0., 4.],
                [0., 3., 0., 5.],
                [0., 0., 4., 6.],
                [0., 0., 0., 1.],
            ],
            1.0,
        ),
        (
            [
                [0., 0., 4., 4.],
                [0., 3., 0., 5.],
                [-2., 0., 0., 6.],
                [0., 0., 0., 1.],
            ],
            0.25,
        ),
    ] {
        let mut uv = [[0.; 2]];
        apply_record(
            &[[0, 1]],
            &[transform(&world, [0.; 3], true)],
            &[transform(&world, [0., 1., 0.], false)],
            &mut uv,
            &world,
            transform(&world, [0., 0., 10.], true),
        )?;
        assert!((uv[0][0] - expected_u).abs() <= 2.0 / 4096.0, "{uv:?}");
        assert!((uv[0][1] - 0.5).abs() <= 2.0 / 4096.0, "{uv:?}");
    }
    Ok(())
}

#[test]
fn identity_reflector_uses_native_vector_sign_and_quadrants() -> io::Result<()> {
    for (eye, u) in [
        ([1., 0., 0.], 0.25),
        ([-1., 0., 0.], 0.75),
        ([0., 0., 1.], 1.0),
        ([0., 0., -1.], 0.5),
    ] {
        assert_eq!(reflected_uv([0.; 3], [0., 1., 0.], eye)?, [u, 0.5]);
    }
    Ok(())
}

#[test]
fn ee_packed_uv_truncates_then_keeps_the_low_halfword() {
    assert_eq!(packed(1.75 / 4096.0), 1.0 / 4096.0);
    assert_eq!(packed(-1.75 / 4096.0), -1.0 / 4096.0);
    assert_eq!(packed(9.25), -6.75);
}

#[test]
fn seam_carry_tracks_the_authored_group() {
    let (mut group, mut last_u, mut carry) = (0, 0.0, 0.0);
    assert!((seam_u(0.510_766, 1, &mut group, &mut last_u, &mut carry) - 0.510_766).abs() < 1e-6);
    // The preceding value is compared to wrapped raw U, so crossing the
    // zero azimuth subtracts one turn from the subsequent strip vertices.
    assert!((seam_u(0.948_594, 1, &mut group, &mut last_u, &mut carry) + 0.051_406).abs() < 1e-6);
    assert!((seam_u(0.760_723, 1, &mut group, &mut last_u, &mut carry) + 0.239_277).abs() < 1e-6);
    assert!((seam_u(0.970_739, 2, &mut group, &mut last_u, &mut carry) - 0.970_739).abs() < 1e-6);
    // Native initializes group and previous U to zero, so a first group
    // numbered zero is compared rather than unconditionally reset.
    let (mut group, mut last_u, mut carry) = (0, 0.0, 0.0);
    assert!((seam_u(0.75, 0, &mut group, &mut last_u, &mut carry) + 0.25).abs() < 1e-6);
}
