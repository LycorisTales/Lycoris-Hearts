//! SC11 type-6 composite wait acceptance at the actual wait-record consumer.
use lycoris_engine::wait::{
    CharacterWaitPredicates, ScriptQuery, TRIGGER_SLOTS, TriggerHost, TriggerRecord, WaitState,
    character_wait_pending, character_wait_pending_with, waiting,
};

#[derive(Default)]
struct CharacterHost {
    predicates: CharacterWaitPredicates,
    hold_unresolved: bool,
}

impl TriggerHost for CharacterHost {
    fn search_script_slot(&self, _: ScriptQuery, _: i32) -> Option<usize> {
        None
    }
    fn check(&mut self, record: TriggerRecord) -> Option<bool> {
        character_wait_pending(record.flags, self.predicates)
    }
    fn unresolved_host_triggers_hold(&self) -> bool {
        self.hold_unresolved
    }
}

fn record(flags: u16) -> TriggerRecord {
    TriggerRecord {
        kind: 6,
        argument: 0,
        flags,
        payload: 1141,
        loading: Default::default(),
    }
}

fn run(
    flags: u16,
    predicates: CharacterWaitPredicates,
    strict_hold: bool,
) -> (WaitState, bool, bool) {
    let mut records: [Option<TriggerRecord>; TRIGGER_SLOTS] = [None; TRIGGER_SLOTS];
    records[0] = Some(record(flags));
    let report = waiting(
        &mut records,
        1.0,
        &mut CharacterHost {
            predicates,
            hold_unresolved: strict_hold,
        },
    );
    (
        report.state,
        records[0].is_some(),
        !report.diagnostics.is_empty(),
    )
}

#[test]
fn every_native_character_arm_holds_or_releases_the_record() {
    let arms = [
        0x0001, 0x0002, 0x0004, 0x0008, 0x0010, 0x0020, 0x0040, 0x0080, 0x0100,
    ];
    for flag in arms {
        let mut predicates = CharacterWaitPredicates::default();
        match flag {
            0x0001 => predicates.main_animation = Some(true),
            0x0002 => predicates.movement = Some(true),
            0x0004 | 0x0008 => predicates.status_bit_one = Some(true),
            0x0010 => predicates.transparent_rate = Some(true),
            0x0020 => predicates.colour_rate = Some(true),
            0x0040 => predicates.visibility_rate = Some(true),
            0x0080 => predicates.drawn_particles = Some(true),
            0x0100 => predicates.sub_animation = Some(true),
            _ => unreachable!(),
        }
        assert_eq!(
            run(flag, predicates, true),
            (WaitState::Blocked, true, false),
            "flag {flag:#x}"
        );
        let mut idle = CharacterWaitPredicates::default();
        // Supply a known idle answer for exactly the same selected arm.
        match flag {
            0x0001 => idle.main_animation = Some(false),
            0x0002 => idle.movement = Some(false),
            0x0004 | 0x0008 => idle.status_bit_one = Some(false),
            0x0010 => idle.transparent_rate = Some(false),
            0x0020 => idle.colour_rate = Some(false),
            0x0040 => idle.visibility_rate = Some(false),
            0x0080 => idle.drawn_particles = Some(false),
            0x0100 => idle.sub_animation = Some(false),
            _ => unreachable!(),
        }
        assert_eq!(
            run(flag, idle, true),
            (WaitState::Idle, false, false),
            "flag {flag:#x}"
        );
    }
}

#[test]
fn idle_known_arm_does_not_erase_unknown_or_active_sibling() {
    let mut predicates = CharacterWaitPredicates {
        main_animation: Some(false),
        movement: Some(false),
        ..Default::default()
    };
    assert_eq!(
        run(0x0083, predicates, true),
        (WaitState::Blocked, true, true)
    );
    assert_eq!(
        run(0x0083, predicates, false),
        (WaitState::Idle, false, true)
    );
    predicates.drawn_particles = Some(true);
    assert_eq!(
        run(0x0083, predicates, false),
        (WaitState::Blocked, true, false)
    );
    predicates.drawn_particles = Some(false);
    assert_eq!(
        run(0x0083, predicates, true),
        (WaitState::Idle, false, false)
    );
}

#[test]
fn stalled_movement_still_holds_with_idle_animation() {
    let predicates = CharacterWaitPredicates {
        main_animation: Some(false),
        movement: Some(true),
        ..Default::default()
    };
    assert_eq!(
        run(0x0003, predicates, false),
        (WaitState::Blocked, true, false)
    );
}

#[test]
fn native_untested_bits_do_not_hold_without_selected_predicates() {
    assert_eq!(
        run(0x0600, CharacterWaitPredicates::default(), true),
        (WaitState::Idle, false, false)
    );
}

#[test]
fn native_branch_order_does_not_query_later_owner_after_pending() {
    let mut queried = Vec::new();
    let result = character_wait_pending_with(0x0181, |flag| {
        queried.push(flag);
        match flag {
            0x0001 => Some(true),
            _ => panic!("later predicate must not be queried after main holds"),
        }
    });
    assert_eq!(result, Some(true));
    assert_eq!(queried, vec![0x0001]);

    queried.clear();
    let result = character_wait_pending_with(0x0181, |flag| {
        queried.push(flag);
        match flag {
            0x0001 => None,
            0x0100 => Some(false),
            0x0080 => Some(true),
            _ => unreachable!(),
        }
    });
    assert_eq!(result, Some(true));
    assert_eq!(queried, vec![0x0001, 0x0100, 0x0080]);
}
