use super::*;

#[test]
fn sorted_inherited_camera_node_scores_its_own_eye_and_keeps_record_order() -> io::Result<()> {
    let ordinary = item(2, 0, at(100.0));
    let mut inherited = item(2, 1, at(1.0));
    // Native clone retains the camera pointer, but its renderer constructor
    // clears the screen bucket bit; this is still a normal sorted bucket2.
    inherited.screen_locked = true;
    let mut second_record = inherited.clone();
    second_record.record_index = 1;
    let mut list = PaintList {
        items: vec![ordinary, inherited, second_record],
    };
    let registrations = BTreeMap::new();
    let policy = DepthPolicy::default();
    assert_eq!(list.paint_order([0.0; 3], policy)?, [0, 1, 2]);
    assert_eq!(
        list.paint_order_with_camera_eyes(
            [0.0; 3],
            Some([0.0, 0.0, -320.0]),
            policy,
            &registrations,
        )?,
        [1, 2, 0],
    );
    // Supplying no ordinary assigned-camera context preserves the explicit
    // portrait/multipass/inspection eye, even on nodes with inherited pointers.
    assert_eq!(
        list.paint_order_with_camera_eyes([0.0; 3], None, policy, &registrations)?,
        [0, 1, 2],
    );
    // The owner-written depth wins before either camera is consulted.
    list.items
        .get_mut(1)
        .ok_or_else(|| io::Error::other("test node missing"))?
        .forced_sort_depth = Some(25.0);
    assert_eq!(
        list.paint_order_with_camera_eyes(
            [0.0; 3],
            Some([0.0, 0.0, -320.0]),
            policy,
            &registrations,
        )?,
        [0, 1, 2],
    );
    Ok(())
}

fn item(bucket: u8, node: u32, sphere: Option<BoundingSphere>) -> DrawItem {
    DrawItem {
        name: None,
        model_index: 0,
        node_index: node,
        record_index: 0,
        render_pass: 0,
        clone_passes: 0,
        bucket,
        blend: BlendMode::Opaque,
        texture: None,
        triangles: 1,
        inherits_state: false,
        textured: true,
        two_sided: false,
        zmsk: Some(false),
        lit: false,
        second_pass: false,
        sphere_map: false,
        shadow: false,
        screen_locked: false,
        colour_sum: 0.0,
        sphere,
        forced_sort_depth: None,
    }
}

fn at(distance: f32) -> Option<BoundingSphere> {
    Some(BoundingSphere {
        center: [0.0, 0.0, distance],
        radius: 0.0,
    })
}

#[test]
fn buckets_concatenate_ascending_and_only_sorted_ones_reorder() -> io::Result<()> {
    // Bucket 0 keeps list order even with depths that would reorder it;
    // bucket 2 is sorted back to front; bucket 12 comes last.
    let list = PaintList {
        items: vec![
            item(2, 10, at(10.0)),
            item(2, 11, at(50.0)),
            item(0, 12, at(50.0)),
            item(0, 13, at(10.0)),
            item(12, 14, at(1.0)),
        ],
    };
    let order = list.paint_order([0.0; 3], DepthPolicy::default())?;
    assert_eq!(order, vec![2, 3, 1, 0, 4]);
    Ok(())
}

#[test]
fn ties_resolve_on_model_then_node_then_index() -> io::Result<()> {
    let mut items = Vec::new();
    for (model, node) in [(1u32, 5u32), (0, 9), (0, 4)] {
        let mut first = item(2, node, at(20.0));
        first.model_index = model;
        let mut second = first.clone();
        second.record_index = 1;
        items.push(first);
        items.push(second);
    }
    let list = PaintList { items };
    let order = list.paint_order([0.0; 3], DepthPolicy::default())?;
    // (0,4) then (0,9) then (1,5); each node's two records keep file order.
    assert_eq!(order, vec![4, 5, 2, 3, 0, 1]);
    Ok(())
}

#[test]
fn live_admission_order_precedes_reused_model_slot_identity() -> io::Result<()> {
    let mut older = item(8, 4, at(100.0));
    older.model_index = 17;
    let mut newer = item(8, 1, at(1.0));
    newer.model_index = 2;
    let duplicate = older.clone();
    let list = PaintList {
        items: vec![newer, older, duplicate],
    };
    assert_eq!(
        list.paint_order([0.0; 3], DepthPolicy::default())?,
        [0, 1, 2]
    );
    let registrations = BTreeMap::from([(17, 10), (2, 30)]);
    assert_eq!(
        list.paint_order_with_registration([0.0; 3], DepthPolicy::default(), &registrations)?,
        [1, 2, 0]
    );
    Ok(())
}

#[test]
fn an_engine_written_depth_of_float_max_sorts_first() -> io::Result<()> {
    let mut bar = item(2, 1, at(1.0));
    bar.forced_sort_depth = Some(f32::MAX);
    let list = PaintList {
        items: vec![item(2, 0, at(1000.0)), bar],
    };
    let order = list.paint_order([0.0; 3], DepthPolicy::default())?;
    assert_eq!(order, vec![1, 0]);
    Ok(())
}

#[test]
fn a_nonfinite_depth_stays_in_one_deterministic_permutation() -> io::Result<()> {
    let mut broken = item(2, 1, at(1.0));
    broken.forced_sort_depth = Some(f32::NAN);
    let list = PaintList {
        items: vec![item(2, 0, at(5.0)), broken, item(2, 2, at(50.0))],
    };
    let first = list.paint_order([0.0; 3], DepthPolicy::default())?;
    let second = list.paint_order([0.0; 3], DepthPolicy::default())?;
    assert_eq!(first, second);
    assert_eq!(first.len(), 3);
    Ok(())
}

#[test]
fn the_engine_default_sphere_is_the_global_one() -> io::Result<()> {
    assert_eq!(BoundingSphere::DEFAULT.radius, 1.0e6);
    assert_eq!(f32::to_bits(BoundingSphere::DEFAULT.radius), 0x4974_2400);
    let fitted = BoundingSphere::from_world_box([-1.0, -2.0, -2.0], [1.0, 2.0, 2.0]);
    assert_eq!(fitted.center, [0.0; 3]);
    assert_eq!(fitted.radius, 3.0);
    Ok(())
}

#[test]
fn no_receiver_means_no_shadow_resolve() -> io::Result<()> {
    let list = PaintList {
        items: vec![item(0, 0, at(1.0)), item(0, 1, at(1.0))],
    };
    let order = list.paint_order([0.0; 3], DepthPolicy::default())?;
    assert_eq!(list.shadow_resolve_index(&order, &[]), None);
    // One receiver model covering everything: the resolve lands at the end
    // of bucket 0.
    assert_eq!(list.shadow_resolve_index(&order, &[0]), Some(2));
    Ok(())
}

#[test]
fn the_resolve_goes_after_receivers_and_before_casters() -> io::Result<()> {
    let mut caster = item(0, 0, at(1.0));
    caster.model_index = 1;
    let mut second = item(2, 1, at(1.0));
    second.model_index = 0;
    let list = PaintList {
        items: vec![item(0, 0, at(1.0)), caster, second],
    };
    let order = list.paint_order([0.0; 3], DepthPolicy::default())?;
    assert_eq!(list.shadow_resolve_index(&order, &[0]), Some(1));
    Ok(())
}
