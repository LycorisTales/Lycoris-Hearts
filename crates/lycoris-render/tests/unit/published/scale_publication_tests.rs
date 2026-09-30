use super::*;
use lycoris_formats::ssf::TransformChannels;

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
