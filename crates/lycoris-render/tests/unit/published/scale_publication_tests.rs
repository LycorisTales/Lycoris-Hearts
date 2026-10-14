use super::*;
use lycoris_formats::ssf::TransformChannels;

#[test]
fn kamikaze_line_scale_reaches_the_rendered_runtime_root() -> io::Result<()> {
    let placement = lycoris_engine::placement::Placement {
        position: lycoris_engine::placement::Vector3::new(100.0, 20.0, 50.0),
        posture: lycoris_engine::placement::Posture {
            yaw: 300.0_f32.atan2(400.0),
            ..Default::default()
        },
    };
    let supplied = placement_matrix(placement)?;
    let mut pose = ScenePose::stored();
    assert_eq!(pose.runtime_root_matrix(0, supplied)?.base, supplied.base);
    assert_eq!(pose.runtime_root_matrix(0, supplied)?.world, supplied.world);
    pose.set_node_scales(0, 1, [(0, [1.0, 1.0, 500.0])])?;
    let root = pose.runtime_root_matrix(0, supplied)?;
    for matrix in [root.base, root.world] {
        assert!((matrix[0][3] + matrix[0][2] - 400.0).abs() < 0.01);
        assert!((matrix[2][3] + matrix[2][2] - 450.0).abs() < 0.01);
        assert_eq!(matrix[1][3], 20.0);
    }
    // Coincident endpoints are a genuine zero length, not an unset scale.
    pose.set_node_scales(0, 1, [(0, [1.0, 1.0, 0.0])])?;
    assert_eq!(pose.runtime_root_matrix(0, supplied)?.base[2][2], 0.0);
    Ok(())
}

#[test]
fn published_partial_scale_reaches_node_transform() -> io::Result<()> {
    let mut pose = ScenePose::stored();
    pose.set_node_scales(0, 1, [(0, [2.0, 3.0, 4.0])])?;
    let mut track = TrackPose::default();
    track.scale_axis[1] = Some(9.0);
    apply_track(&mut pose, 0, &track, &mut PublishedPoseStats::default())?;
    let authored = TransformChannels {
        position: [0.0; 3],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
    };
    assert_eq!(
        pose.node(0).local_transform(authored).scale,
        [2.0, 9.0, 4.0]
    );
    track.scale = Some([5.0, 6.0, 7.0]);
    track.scale_axis = [None; 3];
    apply_track(&mut pose, 0, &track, &mut PublishedPoseStats::default())?;
    assert_eq!(
        pose.node(0).local_transform(authored).scale,
        [5.0, 6.0, 7.0]
    );
    Ok(())
}
