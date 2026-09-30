use super::*;
#[test]
fn material_gap_requires_same_bound_node_name_attachment_and_palette_index() {
    let mut node = MaterialNode::default();
    node.name = Some(b"ActorMesh".to_vec());
    node.hash = Some(signed_name_hash(b"ActorMesh"));
    node.scroll.push([1, 2]);
    node.order.push([3, 4]);
    node.palette.push(([5, 6], 7));
    let index = ModelMaterialIndex {
        trees: vec![vec![node]],
    };
    let mut track = SampledTrack {
        name: *b"ActorMesh\0\0\0\0\0\0\0",
        hash: 0,
        first_slot: 0,
        candidates: vec![],
    };
    let candidate = |finding, type_id, name, palette_index| Candidate {
        finding,
        type_id,
        channel_index: 0,
        name,
        palette_index,
    };
    track.candidates.push(candidate("AC03", 30, [9, 9], None));
    assert!(index.active_gap(std::slice::from_ref(&track)).is_none());
    let mut track = SampledTrack {
        name: *b"ActorMesh\0\0\0\0\0\0\0",
        hash: 0,
        first_slot: 0,
        candidates: vec![candidate("AC03", 30, [1, 2], None)],
    };
    assert_eq!(
        index
            .active_gap(std::slice::from_ref(&track))
            .map(|gap| gap.finding),
        Some("AC03")
    );
    track.candidates = vec![candidate("AC04", 76, [5, 6], Some(8))];
    assert!(index.active_gap(std::slice::from_ref(&track)).is_none());
    track.candidates = vec![candidate("AC04", 76, [5, 6], Some(7))];
    assert_eq!(
        index
            .active_gap(std::slice::from_ref(&track))
            .map(|gap| gap.finding),
        Some("AC04")
    );
    let supported = std::collections::BTreeSet::from([(0usize, 0usize)]);
    assert!(
        index
            .active_gap_except(std::slice::from_ref(&track), &supported)
            .is_none()
    );
    let mut second = candidate("AC04", 76, [5, 6], Some(7));
    second.channel_index = 1;
    track.candidates.push(second);
    assert_eq!(
        index
            .active_gap_except(std::slice::from_ref(&track), &supported)
            .map(|gap| gap.finding),
        Some("AC04"),
        "a nearby bound entry cannot clear an unqualified channel"
    );
    track.name = *b"Missing\0\0\0\0\0\0\0\0\0";
    assert!(index.active_gap(std::slice::from_ref(&track)).is_none());
}
