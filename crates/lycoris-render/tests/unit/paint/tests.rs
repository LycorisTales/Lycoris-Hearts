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
        scissoring: false,
        second_pass: false,
        uv_source: UvSource::Stored,
        shadow: false,
        screen_locked: false,
        colour_sum: 0.0,
        sphere,
        forced_sort_depth: None,
        transparent_tail: false,
    }
}

fn at(distance: f32) -> Option<BoundingSphere> {
    Some(BoundingSphere {
        center: [0.0, 0.0, distance],
        radius: 0.0,
    })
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

#[test]
fn only_the_two_sphere_shaders_generate_coordinates() {
    assert!(UvSource::SphereVertexEye.sphere_map());
    assert!(UvSource::SphereObjectEye.sphere_map());
    assert!(!UvSource::Stored.sphere_map());
    assert!(!UvSource::Block(vec![[0.25, 0.5]].into()).sphere_map());
    assert_eq!(UvSource::default(), UvSource::Stored);
}

#[test]
fn view_depth_ignores_lateral_offset_and_uses_the_selected_camera() -> io::Result<()> {
    let mut side = item(
        2,
        0,
        Some(BoundingSphere {
            center: [100., 0., 3.],
            radius: 1.,
        }),
    );
    side.screen_locked = true;
    let list = PaintList {
        items: vec![side, item(2, 1, at(5.))],
    };
    let order = |other| {
        list.paint_order_admitted(
            SortCamera::ViewZ([0., 0., 1., 0.]),
            other,
            DepthPolicy::default(),
            &BTreeMap::new(),
            |_, _| true,
        )
    };
    assert_eq!(order(None)?, [1, 0]);
    assert_eq!(order(Some(SortCamera::ViewZ([1., 0., 0., 0.])))?, [0, 1]);
    Ok(())
}

#[test]
fn equal_depth_partition_counts_only_admitted_objects() -> io::Result<()> {
    let mut items: Vec<_> = (0..11).map(|node| item(2, node, at(10.))).collect();
    items.push(items[4].clone());
    let list = PaintList { items };
    let order = |count| {
        list.paint_order_admitted(
            SortCamera::ViewZ([0., 0., 1., 0.]),
            None,
            DepthPolicy::default(),
            &BTreeMap::new(),
            |_, p| p.node_index < count,
        )
    };
    assert_eq!(order(10)?, [0, 1, 2, 3, 4, 11, 5, 6, 7, 8, 9]);
    assert_eq!(order(11)?, [10, 9, 8, 7, 6, 5, 4, 11, 3, 2, 1, 0]);
    Ok(())
}

#[test]
fn polygon_tail_reverses_records_without_reversing_passes() -> io::Result<()> {
    let mut list = PaintList::default();
    for (record, tail) in [true, false, true, false, true].into_iter().enumerate() {
        let mut draw = item(2, 7, at(1.));
        draw.record_index = record as u32;
        draw.transparent_tail = tail;
        list.items.push(draw.clone());
        if record == 2 {
            draw.second_pass = true;
            list.items.push(draw);
        }
    }
    assert_eq!(
        list.paint_order([0.; 3], DepthPolicy::default())?,
        [1, 4, 5, 2, 3, 0]
    );
    Ok(())
}
