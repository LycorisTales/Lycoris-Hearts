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
fn independent_flags_copy_only_selected_raw_words() {
    let slot = caller();
    assert_eq!(
        AnimDatContext::from_slot(&slot, AnimDatCopies::default()),
        AnimDatContext::default()
    );
    let name = AnimDatContext::from_slot(
        &slot,
        AnimDatCopies {
            object_name: true,
            ..Default::default()
        },
    );
    assert_eq!(name.object_name, slot.defaults.object_name);
    assert_eq!(name.event_words, [0; 10]);
    assert_eq!(name.float_slot, [0; 4]);
    let locals = AnimDatContext::from_slot(
        &slot,
        AnimDatCopies {
            event_floats: true,
            ..Default::default()
        },
    );
    assert_eq!(locals.event_words, slot.values.local);
    assert_eq!(locals.object_name, [0; 16]);
    let quads = AnimDatContext::from_slot(
        &slot,
        AnimDatCopies {
            slot_quads: true,
            ..Default::default()
        },
    );
    assert_eq!(quads.float_slot, slot.float_slot);
    assert_eq!(quads.angle_slot, slot.angle_slot);
    let all = AnimDatContext::from_slot(
        &slot,
        AnimDatCopies {
            object_name: true,
            event_floats: true,
            slot_quads: true,
        },
    );
    let mut private = ScriptSlot::empty(48);
    private.defaults.status = 14;
    all.apply_to_private_slot(&mut private);
    assert_eq!(private.values.local, slot.values.local);
    assert_eq!(private.defaults.object_name, slot.defaults.object_name);
    assert_eq!(private.float_slot, slot.float_slot);
    assert_eq!(private.angle_slot, slot.angle_slot);
    assert_eq!(private.defaults.status, 14);
}

#[test]
fn command_name_uses_strncpy_padding() {
    let mut slot = caller();
    slot.defaults.object_name = *b"A\0BCDEFGHIJKLMNO";
    let copied = AnimDatContext::from_slot(
        &slot,
        AnimDatCopies {
            object_name: true,
            ..Default::default()
        },
    );
    assert_eq!(copied.object_name, *b"A\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0");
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

#[test]
fn name_requires_caller_status_bit_even_when_requested() {
    let mut slot = caller();
    slot.defaults.status = 0;
    let context = AnimDatContext::from_slot(
        &slot,
        AnimDatCopies {
            object_name: true,
            ..Default::default()
        },
    );
    assert_eq!(context.object_name, [0; 16]);
}
