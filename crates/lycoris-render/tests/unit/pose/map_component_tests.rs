use super::*;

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

/// CSsfHandler::CreateTree USA 23BFF8 serves types 6 and 9 alike and calls
/// SetVisibility(+0x20) (23C094), so a type-6 parent's authored 0.0 hides an
/// inheriting child. Type 10 (23C0C8) never calls it and keeps 1.0.
#[test]
fn type_six_reads_authored_visibility_and_emitters_keep_one() -> io::Result<()> {
    let mut records = [[0u8; 0x90]; 3];
    for (index, record) in records.iter_mut().enumerate() {
        record[4..8].copy_from_slice(&(if index == 1 { 0_i32 } else { -1 }).to_le_bytes());
        record[15] = [6, 1, 10][index];
        record[0x14..0x16].copy_from_slice(&0x3ff_u16.to_le_bytes());
        record[0x20..0x24].copy_from_slice(&(if index == 1 { 1.0_f32 } else { 0.0 }).to_le_bytes());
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
    let pose = ScenePose::stored();
    assert_eq!(pose.inherited_visibilities(&tree)?, [0.0, 0.0, 1.0]);
    Ok(())
}
