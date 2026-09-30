use super::*;
use lycoris_formats::paf::{Primitive, Sequence};

fn plate(alpha: u8, duration: u16) -> Arc<Paf> {
    let mut paf = Sequence {
        clock: 0.0,
        offset: [0, 0],
        primitives: vec![
            Primitive {
                colours: Some([u32::from(alpha) << 24 | 0x0037_291b; 4]),
                ..Primitive::default()
            };
            3
        ],
        scratch_records: 0,
    }
    .snapshot();
    paf.duration = duration;
    Arc::new(paf)
}

fn alpha(parent: &CampItemsParent, index: usize) -> u8 {
    (parent.pose().evaluate(0.0, [0, 0]).primitives[index]
        .colours
        .unwrap()[0]
        >> 24) as u8
}

#[test]
fn footer_waits_for_source_handles_then_fades_only_message_objects() {
    let mut parent = CampItemsParent::new(plate(0, 1), plate(37, 3), 1.0).unwrap();
    parent.run_window(Some((7, 24)), 1.0);
    assert_eq!(alpha(&parent, 0), 0, "entry is still queued behind setup");
    for frame in 1..=4 {
        parent.run_primitives(1.0);
        parent.run_window(Some((7, 24)), 1.0);
        assert_eq!(alpha(&parent, 0), if frame == 4 { 46 } else { 37 });
    }
    for _ in 0..15 {
        parent.run_primitives(1.0);
        parent.run_window(Some((7, 24)), 1.0);
    }
    assert_eq!(alpha(&parent, 0), 128);
    assert_eq!(alpha(&parent, 1), 128);
    assert_eq!(alpha(&parent, 2), 37, "decoration keeps its authored alpha");
    let colours = parent.pose().evaluate(0.0, [0, 0]).primitives[0]
        .colours
        .unwrap();
    assert_eq!(
        colours, [0x8037_291b; 4],
        "the adapter retains the source RGB"
    );

    let mut checkpoint = parent.clone();
    for parent in [&mut parent, &mut checkpoint] {
        parent.run_window(Some((8, 24)), 0.5);
        assert_eq!(alpha(parent, 0), 128, "unchanged label does not fade again");
        assert_eq!(alpha(parent, 1), 4, "changed number resets before fading");
    }
    assert_eq!(parent, checkpoint);
    let digest = |parent: &CampItemsParent| {
        let mut result = Vec::new();
        parent.fold_digest(&mut |word| result.push(word));
        result
    };
    assert_eq!(digest(&parent), digest(&checkpoint));
    checkpoint.run_window(Some((9, 24)), 0.5);
    assert_ne!(
        digest(&parent),
        digest(&checkpoint),
        "content identity is checkpointed"
    );
}

#[test]
fn message_fade_rounds_each_run_and_clamps_to_opaque() {
    assert_eq!(message_alpha(37, 0.5), 41);
    assert_eq!(message_alpha(37, 1.5), 51);
    assert_eq!(message_alpha(125, 1.0), 128);
    assert_eq!(message_alpha(128, 1.0), 128);
    assert_eq!(message_alpha(37, 0.0), 37);
    assert_eq!(message_alpha(200, 1.0), 128);
}
