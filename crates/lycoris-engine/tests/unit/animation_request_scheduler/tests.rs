use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Row {
    motion: u8,
    group: u8,
    flags: u8,
    speed: f32,
}
const fn row(motion: u8, group: u8, flags: u8, speed: f32) -> Row {
    Row {
        motion,
        group,
        flags,
        speed,
    }
}

#[test]
fn immediate_admission_is_inclusive_and_preserves_the_whole_rejected_row() {
    let old = row(2, 3, 0x10, 2.0);
    let mut immediate = Some((5, old));
    assert!(!admit_immediate(&mut immediate, 4, row(3, 1, 0, 1.0)));
    assert_eq!(immediate, Some((5, old)));
    let equal = row(4, 2, 1, 3.0);
    assert!(admit_immediate(&mut immediate, 5, equal));
    assert_eq!(immediate, Some((5, equal)));
}

#[test]
fn negative_frame_keeps_only_strictly_higher_deferrable_immediate() {
    let low = row(1, 0, 0x10, 1.0);
    let high = row(3, 5, 0x11, 2.0);
    let mut immediate = Some((2, low));
    let mut deferred = None;
    assert_eq!(
        get_next(&mut immediate, Some(high), &mut deferred, -4.0, |r| r.flags),
        None
    );
    assert_eq!(deferred, Some((2, low)));
    immediate = Some((2, high));
    get_next(&mut immediate, None, &mut deferred, -1.0, |r| r.flags);
    assert_eq!(
        deferred,
        Some((2, low)),
        "equal priority cannot overwrite deferred"
    );
    immediate = Some((3, high));
    get_next(&mut immediate, None, &mut deferred, -1.0, |r| r.flags);
    assert_eq!(deferred, Some((3, high)));
}

#[test]
fn lasting_alone_cannot_fill_deferred_during_blend() {
    let mut immediate = None;
    let lasting = row(2, 1, 0x10, 2.0);
    let mut deferred = None;
    assert_eq!(
        get_next(&mut immediate, Some(lasting), &mut deferred, -2.0, |r| r
            .flags),
        None
    );
    assert_eq!(deferred, None);
    assert_eq!(
        get_next(&mut immediate, Some(lasting), &mut deferred, 0.0, |r| r
            .flags),
        Some(Selected {
            source: RequestSource::Lasting,
            request: lasting,
            clear_direct_count: false
        })
    );
}

#[test]
fn positive_frame_replays_higher_deferred_and_discards_lower_or_equal() {
    let old = row(1, 0, 0, 1.0);
    let replay = row(4, 2, 1, 3.0);
    let mut immediate = Some((4, old));
    let mut deferred = Some((5, replay));
    assert_eq!(
        get_next(&mut immediate, None, &mut deferred, 0.0, |r| r.flags),
        Some(Selected {
            source: RequestSource::Immediate,
            request: replay,
            clear_direct_count: true
        })
    );
    assert_eq!(immediate, Some((5, replay)));
    assert_eq!(deferred, None);
    deferred = Some((5, old));
    assert_eq!(
        get_next(&mut immediate, None, &mut deferred, 1.0, |r| r.flags)
            .unwrap()
            .request,
        replay
    );
    assert_eq!(deferred, None);
    assert_eq!(immediate, Some((5, replay)));
}

#[test]
fn deferred_replay_precedes_lasting_and_survives_absent_immediate() {
    let lasting = row(1, 0, 0, 1.0);
    let replay = row(7, 3, 0x40, 2.0);
    let mut immediate = None;
    let mut deferred = Some((1, replay));
    let selection = get_next(&mut immediate, Some(lasting), &mut deferred, 0.0, |r| {
        r.flags
    })
    .unwrap();
    assert_eq!(selection.source, RequestSource::Immediate);
    assert_eq!(selection.request, replay);
    assert_eq!(immediate, Some((1, replay)));
}
#[test]
fn zero_priority_cannot_seed_or_replay_deferred() {
    let request = row(2, 1, 0x10, 1.0);
    let mut immediate = Some((0, request));
    let mut deferred = None;
    get_next(&mut immediate, None, &mut deferred, -1.0, |r| r.flags);
    assert_eq!(deferred, None);
    immediate = None;
    deferred = Some((0, request));
    assert_eq!(
        get_next(&mut immediate, None, &mut deferred, 0.0, |r| r.flags),
        None
    );
    assert_eq!(deferred, None);
    assert_eq!(immediate, None);
}
#[test]
fn ez_slot_selects_second_battle_set_and_falls_back_to_last() {
    let slots = [
        Some((1 << 10) | 7),
        Some((3 << 10) | 9),
        None,
        Some((3 << 10) | 10),
        Some((1 << 10) | 8),
    ];
    assert_eq!(ez_active_slot(&slots, 0x10), Some((0, slots[0].unwrap())));
    assert_eq!(ez_active_slot(&slots, 0x11), Some((1, slots[1].unwrap())));
    assert_eq!(ez_active_slot(&slots, 0x3c), Some((3, slots[3].unwrap())));
    assert_eq!(
        ez_active_slot(&slots[..3], 0x41),
        Some((1, slots[1].unwrap()))
    );
    assert_eq!(ez_active_slot(&slots, 0x42), None);
    assert_eq!(ez_active_slot(&slots[..1], 0x11), None);
}
#[test]
fn live_active_slot_controls_processor_even_after_older_request_replays() {
    let slots = [Some((1 << 10) | 7), Some((3 << 10) | 9), None];
    let field = active_resolution(0, &slots, 2, 1).unwrap();
    assert_eq!(field.processor, crate::animation_driver::EzProcessor::Field);
    assert_eq!((field.slot, field.index), (0, 32));
    let battle = active_resolution(1, &slots, 2, 1).unwrap();
    assert_eq!(
        battle.processor,
        crate::animation_driver::EzProcessor::Battle
    );
    assert_eq!((battle.slot, battle.index), (1, 52));
    assert_eq!(active_resolution(2, &slots, 2, 1), None);
    assert_eq!(active_resolution(8, &slots, 2, 1), None);
}
#[test]
fn battle_processor_uses_authored_table_and_finite_successor() {
    let start = battle_motion_plan(0, 0, 2, 0, 0, false).unwrap();
    assert_eq!(
        (
            start.row.start_motion,
            start.row.blend_flags,
            start.group,
            start.repeats
        ),
        (3, 0, 0, 0)
    );
    assert_eq!(
        battle_motion_plan(2, 0, 2, 0, 0, false),
        None,
        "same-group move request waits for the authored cycle successor"
    );
    let other_group = battle_motion_plan(2, 0, 2, 1, 0, false).unwrap();
    assert_eq!(
        (other_group.row, other_group.group),
        (battle_row(2, 1, 4), 1)
    );
    let forced = battle_motion_plan(2, 0, 2, 0, 1, false).unwrap();
    assert_eq!((forced.row.start_motion, forced.group), (3, 0));
    let finite = battle_motion_plan(3, 0, 1, 0, 0, false).unwrap();
    assert_eq!((finite.row, finite.repeats), (battle_row(6, 4, 0), 0));
    let successor = battle_motion_plan(5, 0, 1, 0, 0, true).unwrap();
    assert_eq!(
        (
            successor.row.start_motion,
            successor.group,
            successor.repeats
        ),
        (1, 0, -1)
    );
    let successor = battle_motion_plan(4, 0, 1, 0, 0, true).unwrap();
    assert_eq!(
        (
            successor.row.start_motion,
            successor.group,
            successor.repeats
        ),
        (3, 0, 0)
    );
    assert_eq!(battle_motion_plan(8, 0, 1, 0, 0, false), None);
    assert_eq!(battle_motion_plan(0, 0, 4, 0, 0, false), None);
}
