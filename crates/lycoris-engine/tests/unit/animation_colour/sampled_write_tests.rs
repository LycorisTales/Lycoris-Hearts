use super::*;
fn owner() -> ModelColourState {
    let nodes = [b"mesh", b"part"]
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let mut name = [0; 16];
            name[..4].copy_from_slice(*n);
            let object = ColourObjectId {
                tree_offset: 0,
                node: i,
            };
            ColourModelNode {
                source_node_type: 1,
                source_group_shadow_volume: false,
                render_flags: 0,
                name,
                name_hash: native_name_hash(&name),
                object,
                destination: if i == 0 {
                    ColourDestination::Mesh(object)
                } else {
                    ColourDestination::ParticleEngine(object)
                },
            }
        })
        .collect();
    ModelColourState::new(Arc::new(ColourModelLayout { nodes })).unwrap()
}
fn sample(rows: &[([f32; 4], u8)]) -> ActorPose {
    let mut pose = ActorPose::default();
    pose.prepare(rows.len()).unwrap();
    for (i, (value, mask)) in rows.iter().enumerate() {
        pose.set_name(i, b"mesh");
        let row = pose.row_mut(i).unwrap();
        row.colour_rate = *value;
        row.colour_rate_lanes = *mask;
        row.colour_rate_written = true;
    }
    pose
}
#[test]
fn main_then_sub_and_later_frames_patch_the_same_persistent_object() {
    let mut owner = owner();
    owner.main_targets = Some(vec![Some(0)]);
    owner.sub_targets = Some(vec![Some(0), Some(0)]);
    owner
        .apply_sample(&sample(&[([0.2, 0.3, 0.4, 99.0], 7)]), false)
        .unwrap();
    owner
        .apply_sample(
            &sample(&[([99.0, 99.0, 99.0, 0.5], 8), ([99.0, 99.0, 99.0, 0.25], 8)]),
            true,
        )
        .unwrap();
    assert_eq!(owner.values.renderers()[0].value, [0.2, 0.3, 0.4, 0.25]);
    let checkpoint = owner.clone();
    owner.apply_sample(&ActorPose::default(), false).unwrap();
    assert_eq!(owner, checkpoint);
    owner
        .apply_sample(&sample(&[([0.6, 0.7, 0.8, 99.0], 7)]), false)
        .unwrap();
    assert_eq!(owner.values.renderers()[0].value, [0.6, 0.7, 0.8, 0.25]);
    assert_eq!(
        checkpoint.values.renderers()[0].value,
        [0.2, 0.3, 0.4, 0.25]
    );
}
#[test]
fn unowned_later_destination_refuses_before_any_earlier_mesh_write() {
    let mut owner = owner();
    owner.main_targets = Some(vec![Some(0), Some(1)]);
    let mut invalid = (*owner.layout).clone();
    invalid.nodes[1].destination = ColourDestination::Unqualified {
        category: 2,
        node_type: 99,
    };
    owner.layout = Arc::new(invalid);
    let before = owner.clone();
    assert_eq!(
        owner.apply_sample(&sample(&[([0.0; 4], 15), ([0.0; 4], 15)]), false),
        Err("model node colour destination unqualified")
    );
    assert_eq!(owner, before);
    owner.main_targets = Some(vec![None]);
    owner
        .apply_sample(&sample(&[([0.0; 4], 15)]), false)
        .unwrap();
    assert_eq!(owner.values.renderers()[0], RendererColour::default());
    owner.main_targets = None;
    assert_eq!(
        owner.apply_sample(&sample(&[([0.0; 4], 15)]), false),
        Err("controller binding metadata unavailable")
    );
}
