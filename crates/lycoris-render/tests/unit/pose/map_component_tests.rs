use super::*;

#[test]
fn fire_cell_reflect_guard_selects_only_affected_records() -> io::Result<()> {
    use lycoris_formats::{
        chain, model,
        source::{DEFAULT_READ_LIMIT, open_source},
        ssf,
        vfs::Vfs,
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        eprintln!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let source = open_source(&std::path::PathBuf::from(path), DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let address = "1657#0.1/1~0".parse()?;
    let package = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize).read(&address)?;
    let segments = chain::segments(&package, 4096)?;
    let mut checked = 0;
    for (tree_segment, fss) in segments
        .iter()
        .enumerate()
        .filter(|(_, s)| s.magic == *b"FSS\0")
    {
        let tree = ssf::parse(fss, 65536, 65536)?;
        for attached in model::modifiers(&tree, &segments, Default::default())? {
            let model::Modifier::Reflect(reflect) = attached.modifier else {
                continue;
            };
            let node = attached.node.mesh_node.expect("Reflect parent mesh");
            let actual = reflect_selected_records(
                &segments,
                lycoris_assets::assembly::AttachmentSource { tree_segment, node },
            )?;
            assert_eq!(actual, reflect.selection.selected()?);
            assert_eq!(actual, (6..12).collect::<Vec<_>>());
            checked += 1;
        }
    }
    assert_eq!(checked, 1);
    source.validate_revision(&revision)?;
    Ok(())
}

#[test]
fn measured_nuevo_moon_rotation_reproduces_native_basis() -> io::Result<()> {
    let rotation = [-0.052_411_918, -0.547_763_6, 0.037_116_49, 0.834_164_5];
    let pose = ScenePose::stored().with_measured_node_rotation(16, 272, 271, rotation)?;
    assert_eq!(pose.node(271).rotation, Some(rotation));
    let matrix = lycoris_engine::dynamics::quaternion_rows(rotation, [0.0; 3]);
    let expected = [
        [0.397_154_87, 0.119_341_195, 0.909_959_14],
        [-0.004_503_839, 0.991_750_66, -0.128_102_44],
        [-0.917_740_46, 0.046_778_2, 0.394_416_1],
    ];
    for row in 0..3 {
        for column in 0..3 {
            assert!((matrix[row][column] - expected[row][column]).abs() <= 2.0e-6);
        }
    }
    Ok(())
}

#[test]
fn command_visibility_grows_a_stored_pose_and_changes_only_its_node() -> io::Result<()> {
    let mut pose = ScenePose::stored();
    pose.set_node_visibilities(3, [(1, 0.0)])?;
    assert_eq!(pose.node_count(), 3);
    assert_eq!(pose.node(0).visibility, None);
    assert_eq!(pose.node(1).visibility, Some(0.0));
    assert_eq!(pose.node(2).visibility, None);
    Ok(())
}

#[test]
fn wave_handlers_0023a030_0023a110_follow_vtable_00159cd4() -> io::Result<()> {
    // Vtable+A4 word0x00159CD4 is SetAmps0x001D52E0;
    // +A8 word0x00159CD8 is SetAngles0x001D5320.
    let mut pose = ScenePose::stored();
    pose.nodes.push(NodePose::default());
    let before = pose.paint_identity();
    pose.apply_row(0, 0, 218, Row::Vector([1., 2., 3.]), 0, None)?;
    pose.apply_row(0, 1, 220, Row::Vector([4., 5., 6.]), 0, None)?;
    pose.apply_row(0, 2, 228, Row::Scalar(0.25), 0, None)?;
    assert_eq!(pose.node(0).wave_filter.amplitudes, Some([1., 2., 3.]));
    assert_eq!(pose.node(0).wave_filter.angles, Some([4., 5., 6.]));
    assert_eq!(pose.node(0).wave_filter.inner_alpha, Some(0.25));
    // FrameFilter is submitted through its own pass; these stores do not
    // alter the scene package's retained command plan.
    assert_eq!(before, pose.paint_identity());
    Ok(())
}

fn channel(type_id: i16, axis: u8) -> Channel<'static> {
    Channel {
        offset: 0,
        raw_out_of_range: [0; 2],
        axis,
        slot: 0,
        type_id,
        key_count: 0,
        size: 16,
        per_object_flag: 0,
        parameter_kind: 0,
        unknown_0e: [0; 2],
        class: None,
        parameter: Vec::new().into(),
        keys: lycoris_formats::fas::Keys::Undecoded,
        spare: Vec::new().into(),
        data: Vec::new().into(),
    }
}

#[test]
fn component_stores_preserve_untouched_lanes_and_later_full_writes() -> io::Result<()> {
    let mut pose = ScenePose::stored();
    pose.nodes.push(NodePose::default());
    pose.apply_row(0, 0, 41, Row::Scalar(0.25), 0, Some(&channel(41, 0x11)))?;
    assert_eq!(pose.node(0).colour_rate, [1.0, 0.25, 1.0, 1.0]);
    let before = pose.paint_identity();
    pose.apply_row(0, 1, 72, Row::Scalar(0.5), 0, Some(&channel(72, 2)))?;
    assert_eq!(
        pose.node(0).rgba_scale([0.2, 0.3, 0.4, 0.8]),
        [0.2, 0.3, 0.5, 0.8]
    );

    assert_eq!(before, pose.paint_identity());
    pose.apply_row(0, 2, 70, Row::Vector([0.6, 0.7, 0.8]), 0, None)?;
    assert_eq!(
        pose.node(0).rgba_scale([0.2, 0.3, 0.4, 0.9]),
        [0.6, 0.7, 0.8, 0.9]
    );
    pose.apply_row(0, 3, 72, Row::Scalar(0.2), 0, Some(&channel(72, 3)))?;
    pose.apply_row(0, 4, 75, Row::Scalar(0.75), 0, None)?;
    assert_eq!(pose.node(0).rgba_scale([1.0; 4]), [0.6, 0.7, 0.8, 0.75]);
    Ok(())
}

#[test]
fn paint_identity_tracks_only_engine_command_plan_boundaries() -> io::Result<()> {
    let mut pose = ScenePose::stored();
    pose.nodes.push(NodePose::default());
    let authored = pose.paint_identity();

    pose.node_mut(0)
        .ok_or_else(|| invalid("test node"))?
        .visibility = Some(0.8);
    let visible = pose.paint_identity();
    assert_ne!(authored, visible);
    pose.node_mut(0)
        .ok_or_else(|| invalid("test node"))?
        .visibility = Some(0.6);
    assert_eq!(visible, pose.paint_identity());
    pose.node_mut(0)
        .ok_or_else(|| invalid("test node"))?
        .visibility = Some(0.4);
    assert_ne!(visible, pose.paint_identity());

    pose.node_mut(0)
        .ok_or_else(|| invalid("test node"))?
        .colour_rate[3] = 0.75;
    let transparent = pose.paint_identity();
    pose.node_mut(0)
        .ok_or_else(|| invalid("test node"))?
        .colour_rate[3] = 0.25;
    assert_eq!(transparent, pose.paint_identity());
    pose.node_mut(0)
        .ok_or_else(|| invalid("test node"))?
        .colour_rate[3] = 1.0;
    assert_ne!(transparent, pose.paint_identity());
    Ok(())
}

#[test]
fn retained_uv_modifier_checks_tree_and_preserves_polygon_shift() -> io::Result<()> {
    let mut pose = ScenePose::stored();
    pose.set_node_uv_modifier(0x120, 3, 2, [0.25, -0.5])?;
    assert_eq!(pose.node(2).uv_modifier, [Some(0.25), Some(-0.5)]);
    assert_eq!(pose.node(2).texture_shift, [None; 4]);
    assert!(pose.set_node_uv_modifier(0x130, 3, 2, [1.0, 1.0]).is_err());
    assert!(pose.set_node_uv_modifier(0x120, 3, 3, [1.0, 1.0]).is_err());
    assert_eq!(pose.node(2).uv_modifier, [Some(0.25), Some(-0.5)]);
    pose.set_node_colour_rate(0x120, 3, 2, [1.0; 4])?;
    assert_eq!(pose.node(2).colour_rate, [1.0; 4]);
    assert!(pose.node(2).colour_rate_written);
    assert!(pose.set_node_colour_rate(0x130, 3, 2, [0.5; 4]).is_err());
    assert_eq!(pose.node(2).colour_rate, [1.0; 4]);
    Ok(())
}

#[test]
fn direct_palette_channel_scales_and_invalidates_paint_with_written_zero() -> io::Result<()> {
    let mut pose = ScenePose::stored();
    pose.nodes.push(NodePose::default());
    let mut record = channel(78, 0);
    let mut parameter = Vec::new();
    for word in [12u32, 34, (-2i32) as u32] {
        parameter.extend_from_slice(&word.to_le_bytes());
    }
    record.parameter = parameter.into();
    let before = pose.paint_identity();
    pose.apply_row(0, 0, 78, Row::Scalar(25.0), 0, Some(&record))?;
    assert_eq!(pose.palette_writes().len(), 1);
    assert_eq!(pose.palette_writes()[0].name, [12, 34]);
    assert_eq!(pose.palette_writes()[0].variant, -2);
    assert_eq!(
        pose.palette_writes()[0].value.to_bits(),
        (25.0 * f32::from_bits(0x3c23_d70a)).to_bits()
    );
    assert_ne!(before, pose.paint_identity());
    pose.apply_row(0, 1, 78, Row::Scalar(0.0), 0, Some(&record))?;
    assert_eq!(pose.palette_writes()[1].value, 0.0);
    pose.clear_palette_writes_for_inspection();
    assert!(pose.palette_writes().is_empty());
    pose.apply_row(0, 2, 78, Row::Scalar(25.0), 0, Some(&record))?;
    pose.restart_stored();
    assert!(pose.palette_writes().is_empty());
    Ok(())
}

#[test]
fn target_roll_and_uv_modifier_have_distinct_object_stores() -> io::Result<()> {
    let mut pose = ScenePose::stored();
    pose.nodes.push(NodePose::default());
    pose.apply_row(0, 0, 16, Row::Scalar(0.25), 0, None)?;
    pose.apply_row(0, 1, 67, Row::Scalar(0.5), 0, Some(&channel(67, 1)))?;
    assert_eq!(pose.node(0).target_roll, Some(0.25));
    assert_eq!(pose.node(0).uv_modifier, [None, Some(0.5)]);
    assert_eq!(pose.node(0).texture_shift, [None; 4]);

    pose.apply_row(0, 2, 17, Row::Scalar(0.75), 0, None)?;
    assert_eq!(pose.node(0).target_roll, Some(0.75));
    pose.apply_row(0, 3, 18, Row::Scalar(0.0), 0, None)?;
    assert_eq!(pose.node(0).target_roll, Some(0.0));
    assert_eq!(pose.node(0).uv_modifier, [None, Some(0.5)]);
    Ok(())
}
#[test]
fn scalar_scale_patches_only_its_axis_and_obeys_whole_write_order() -> io::Result<()> {
    let mut pose = ScenePose::stored();
    pose.nodes.push(NodePose::default());
    let authored = TransformChannels {
        position: [0.0; 3],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [2.0, 3.0, 4.0],
    };
    let axis = channel(15, 1);
    pose.apply_row(0, 0, 15, Row::Scalar(9.0), 0, Some(&axis))?;
    assert_eq!(
        pose.node(0).local_transform(authored).scale,
        [2.0, 9.0, 4.0]
    );
    pose.apply_row(0, 1, 7, Row::Vector([5.0, 6.0, 7.0]), 0, None)?;
    assert_eq!(
        pose.node(0).local_transform(authored).scale,
        [5.0, 6.0, 7.0]
    );
    pose.apply_row(0, 2, 14, Row::Scalar(8.0), 0, Some(&channel(14, 2)))?;
    assert_eq!(
        pose.node(0).local_transform(authored).scale,
        [5.0, 6.0, 8.0]
    );
    Ok(())
}

#[test]
fn inherited_visibility_resolves_later_runtime_parents_and_rejects_cycles() -> io::Result<()> {
    let mut records = [[0u8; 0x90]; 3];
    for (index, record) in records.iter_mut().enumerate() {
        record[4..8].copy_from_slice(&(if index == 1 { 0_i32 } else { -1 }).to_le_bytes());
        record[15] = if index == 1 { 1 } else { 9 };
        record[0x14..0x16].copy_from_slice(&0x3ff_u16.to_le_bytes());
        record[0x20..0x24].copy_from_slice(&(if index == 2 { 0.0_f32 } else { 1.0 }).to_le_bytes());
    }
    let tree = ssf::Tree {
        flags: 0,
        commands: vec![],
        nodes: records
            .iter()
            .enumerate()
            .map(|(offset, data)| ssf::Node {
                offset,
                data,
                name: None,
            })
            .collect(),
    };
    let mut pose = ScenePose::stored();
    assert_eq!(pose.inherited_visibilities(&tree)?, [1.0, 1.0, 0.0]);
    pose.nodes.resize(3, NodePose::default());
    pose.nodes[1].link_parent = Some(2);
    assert_eq!(pose.inherited_visibilities(&tree)?, [1.0, 0.0, 0.0]);
    pose.nodes[2].link_parent = Some(1);
    assert!(pose.inherited_visibilities(&tree).is_err());
    pose.nodes[2].link_parent = None;
    pose.nodes[1].link_parent = Some(3);
    assert!(pose.inherited_visibilities(&tree).is_err());
    Ok(())
}
