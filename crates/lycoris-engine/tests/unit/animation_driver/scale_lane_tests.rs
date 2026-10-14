use super::{ActorPose, PoseSnapshot, TrackPose};
use crate::dynamics::{IDENTITY, NodeChannels};
use std::io;

#[test]
fn runtime_root_scale_starts_at_identity_and_survives_retention_until_model_detach()
-> io::Result<()> {
    let names = [[0; 16]];
    let authored = [NodeChannels {
        position: [7.0, 8.0, 9.0],
        rotation: [0.5; 4],
        scale: [0.0; 3],
        pivot: IDENTITY,
        runtime_root: true,
    }];
    let mut applied = PoseSnapshot::default();
    applied.prepare_nodes(&names, &authored)?;
    assert_eq!(applied.point(0), Some(super::StampedTransform::default()));
    assert_eq!(applied.scale_runtime_root(IDENTITY), IDENTITY);
    assert!(applied.set_node_scale(0, [2.0, 3.0, 4.0]));
    applied.prepare_nodes(&names, &authored)?;
    let mut captured = PoseSnapshot::default();
    captured.prepare_nodes(&names, &authored)?;
    captured.copy_from(&applied)?;
    captured.clear_stamps();
    assert_eq!(captured.scale_runtime_root(IDENTITY)[2][2], 4.0);
    assert!(captured.set_node_scale(0, [0.0; 3]));
    assert_eq!(captured.scale_runtime_root(IDENTITY)[0][0], 0.0);
    captured.invalidate_nodes();
    assert_eq!(captured.scale_runtime_root(IDENTITY), IDENTITY);
    captured.prepare_nodes(&names, &authored)?;
    assert_eq!(captured.node_scale(0), Some([1.0; 3]));
    Ok(())
}

#[test]
fn partial_scale_survives_overlay_snapshot_and_digest() -> io::Result<()> {
    let mut base = ActorPose::default();
    base.prepare(1)?;
    base.set_name(0, b"scale");
    base.row_mut(0).unwrap().scale = Some([2.0, 3.0, 4.0]);
    let mut sub = ActorPose::default();
    sub.prepare(1)?;
    sub.set_name(0, b"scale");
    sub.row_mut(0).unwrap().scale_axis[1] = Some(9.0);
    base.overlay(&sub, (None, None))?;
    assert_eq!(base.row(0).unwrap().scale, Some([2.0, 3.0, 4.0]));
    assert_eq!(base.row(0).unwrap().scale_axis, [None, Some(9.0), None]);

    let mut name = [0; 16];
    name[..5].copy_from_slice(b"scale");
    let mut snapshot = PoseSnapshot::default();
    snapshot.prepare_nodes(
        &[name],
        &[NodeChannels {
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 5.0, 1.0],
            pivot: IDENTITY,
            runtime_root: false,
        }],
    )?;
    snapshot.apply_pose(&base);
    assert_eq!(snapshot.point(0).unwrap().scale, [2.0, 9.0, 4.0]);

    let empty = TrackPose::default().lanes();
    let partial = TrackPose {
        scale_axis: [None, Some(9.0), None],
        ..TrackPose::default()
    }
    .lanes();
    assert_ne!(empty, partial);
    let mut digest_before = Vec::new();
    let mut digest_after = Vec::new();
    sub.row_mut(0).unwrap().scale_axis = [None; 3];
    sub.fold_sample_digest(&mut |word| digest_before.push(word));
    sub.row_mut(0).unwrap().scale_axis[1] = Some(9.0);
    sub.fold_sample_digest(&mut |word| digest_after.push(word));
    assert_ne!(digest_before, digest_after);
    Ok(())
}
