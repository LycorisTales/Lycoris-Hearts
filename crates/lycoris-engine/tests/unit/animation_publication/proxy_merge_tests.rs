use super::*;
use crate::animation_driver::ActorPose;
use std::io;

#[test]
fn sparse_root_writes_preserve_non_target_rows_and_channels() -> io::Result<()> {
    let mut persistent = ActorPose::default();
    persistent.prepare(2)?;
    persistent.row_mut(0).unwrap().position = Some([1.0, 2.0, 3.0]);
    persistent.row_mut(0).unwrap().visibility = Some(0.25);
    persistent.row_mut(1).unwrap().position = Some([9.0, 9.0, 9.0]);
    let mut sparse = ActorPose::default();
    sparse.prepare(2)?;
    sparse.row_mut(0).unwrap().position = Some([4.0, 5.0, 6.0]);
    sparse.row_mut(0).unwrap().rotation = Some([0.0, 0.0, 0.0, 1.0]);
    sparse.row_mut(0).unwrap().visibility = Some(0.75);
    sparse.row_mut(1).unwrap().position = Some([8.0, 8.0, 8.0]);
    merge_root_only_proxy(&mut persistent, &sparse, &[(0, 0)], Some(0), Some(0));
    assert_eq!(persistent.row(0).unwrap().position, Some([4.0, 5.0, 6.0]));
    assert_eq!(
        persistent.row(0).unwrap().rotation,
        Some([0.0, 0.0, 0.0, 1.0])
    );
    assert_eq!(persistent.row(0).unwrap().visibility, Some(0.25));
    assert_eq!(persistent.row(1).unwrap().position, Some([9.0, 9.0, 9.0]));
    Ok(())
}
#[test]
fn later_movebox_entry_wins_in_sparse_and_full_list_publication() -> io::Result<()> {
    let mut persistent = ActorPose::default();
    persistent.prepare(3)?;
    persistent.row_mut(0).unwrap().position = Some([1.0, 0.0, 0.0]);
    persistent.row_mut(1).unwrap().position = Some([9.0, 9.0, 9.0]);
    let mut sampled = ActorPose::default();
    sampled.prepare(3)?;
    sampled.row_mut(0).unwrap().position = Some([2.0, 0.0, 0.0]);
    sampled.row_mut(0).unwrap().rotation = Some([0.0, 0.0, 0.0, 1.0]);
    sampled.row_mut(2).unwrap().position = Some([7.0, 0.0, 0.0]);
    sampled.row_mut(2).unwrap().rotation = Some([0.0, 1.0, 0.0, 0.0]);
    merge_root_only_proxy(
        &mut persistent,
        &sampled,
        &[(0, 0), (2, 0)],
        Some(0),
        Some(0),
    );
    assert_eq!(persistent.row(0).unwrap().position, Some([7.0, 0.0, 0.0]));
    assert_eq!(
        persistent.row(0).unwrap().rotation,
        Some([0.0, 1.0, 0.0, 0.0])
    );
    assert_eq!(persistent.row(1).unwrap().position, Some([9.0, 9.0, 9.0]));

    let layout =
        std::sync::Arc::new(crate::animation_colour::ColourModelLayout { nodes: Vec::new() });
    let mut model = ModelColourState::new(layout)?;
    model.main_entries = Some(vec![
        crate::animation_colour::ControllerEntry {
            track: 0,
            channel: 0,
            interface: ControllerInterface::Present,
            target: ControllerTarget::Differential,
        },
        crate::animation_colour::ControllerEntry {
            track: 1,
            channel: 0,
            interface: ControllerInterface::Present,
            target: ControllerTarget::Node(0),
        },
        crate::animation_colour::ControllerEntry {
            track: 2,
            channel: 0,
            interface: ControllerInterface::Present,
            target: ControllerTarget::Differential,
        },
    ]);
    assert_eq!(
        final_full_list_proxy_values(&sampled, &model),
        Some((Some([7.0, 0.0, 0.0]), Some([0.0, 1.0, 0.0, 0.0])))
    );
    sampled.row_mut(2).unwrap().position = None;
    sampled.row_mut(2).unwrap().rotation = None;
    assert_eq!(
        final_full_list_proxy_values(&sampled, &model),
        Some((Some([2.0, 0.0, 0.0]), Some([0.0, 0.0, 0.0, 1.0])))
    );
    Ok(())
}
