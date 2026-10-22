use super::*;

fn caller() -> ScriptSlot {
    let mut slot = ScriptSlot::empty(4);
    slot.defaults.status = 0x80;
    slot.defaults.object_name = *b"ABCDEFGHIJKLMNOP";
    slot.values.local = std::array::from_fn(|i| 0x7fc0_0000 + i as u32);
    slot.float_slot = [1, 2, 3, 4];
    slot.angle_slot = [5, 6, 7, 8];
    slot
}

#[test]
fn ring_and_running_blocks_keep_distinct_context_across_clone() {
    use crate::complement::{AnimationRequest, CharacterAnim, ClipFacts, SwitchArm};
    let mut caller = caller();
    let all = AnimDatCopies {
        object_name: true,
        event_floats: true,
        slot_quads: true,
    };
    let first = AnimDatContext::from_slot(&caller, all);
    caller.values.local[0] = 0xdead_beef;
    caller.float_slot[0] = 999;
    let second = AnimDatContext::from_slot(&caller, all);
    let mut anim = CharacterAnim::new();
    anim.set_data_attached();
    anim.set_animation(AnimationRequest {
        index: 1,
        context: first,
        ..Default::default()
    })
    .unwrap();
    anim.set_animation(AnimationRequest {
        index: 2,
        context: second,
        ..Default::default()
    })
    .unwrap();
    let saved = anim.clone();
    assert_eq!(saved.next_parked().unwrap().context, first);
    assert_eq!(
        anim.switch(
            SwitchArm::NothingRunning,
            &ClipFacts {
                length: 5.0,
                ..Default::default()
            },
            1.0
        )
        .unwrap()
        .request
        .context,
        first
    );
    assert_eq!(anim.running().unwrap().context, first);
    assert_eq!(anim.next_parked().unwrap().context, second);
    assert_eq!(
        anim.switch(
            SwitchArm::ForcedReplace,
            &ClipFacts {
                length: 5.0,
                ..Default::default()
            },
            1.0
        )
        .unwrap()
        .request
        .context,
        second
    );
    assert_eq!(anim.running().unwrap().context, second);
    assert_eq!(saved.next_parked().unwrap().context, first);
}
