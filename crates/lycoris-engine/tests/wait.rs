use lycoris_engine::wait::{
    ScriptQuery, TRIGGER_SLOTS, TriggerHost, TriggerRecord, WaitState, checking, waiting,
};

#[derive(Default)]
struct Host {
    answer: Option<bool>,
    slots: Vec<(Option<u8>, Option<u16>)>,
    hold_unresolved: bool,
}

impl TriggerHost for Host {
    fn search_script_slot(&self, query: ScriptQuery, start: i32) -> Option<usize> {
        let start = usize::try_from(start.saturating_add(1)).ok()?;
        self.slots
            .iter()
            .enumerate()
            .skip(start)
            .find(|(_, (mode, script))| {
                query.mode.is_none_or(|want| *mode == Some(want))
                    && query.script.is_none_or(|want| *script == Some(want))
            })
            .map(|(index, _)| index)
    }
    fn check(&mut self, _record: TriggerRecord) -> Option<bool> {
        self.answer
    }
    fn unresolved_host_triggers_hold(&self) -> bool {
        self.hold_unresolved
    }
}

fn record(kind: u8, argument: u8, flags: u16, payload: u32) -> TriggerRecord {
    TriggerRecord {
        loading: Default::default(),
        kind,
        argument,
        flags,
        payload,
    }
}

/// Eight records, index order, with result 2 sticky and a settled record
/// cleared in place.
#[test]
fn waiting_precedence_and_clearing() -> std::io::Result<()> {
    let mut host = Host::default();
    let mut records: [Option<TriggerRecord>; TRIGGER_SLOTS] = [None; TRIGGER_SLOTS];
    // Slot 0: a type-0 record contributes nothing and does not end the scan.
    records[0] = Some(record(0x00, 0, 0, 0));
    // Slot 1: a non-blocking pending timer -> result 1.
    records[1] = Some(record(0x01, 0x40, 0, 10.0f32.to_bits()));
    // Slot 3: a blocking pending timer -> result 2, and 2 wins.
    records[3] = Some(record(0x01, 0x00, 0, 10.0f32.to_bits()));
    // Slot 5: a settled timer -> cleared.
    records[5] = Some(record(0x01, 0x00, 0, 0.5f32.to_bits()));
    let report = waiting(&mut records, 1.0, &mut host);
    assert_eq!(report.state, WaitState::Blocked);
    assert_eq!(report.cleared, vec![5]);
    assert!(records[5].is_none());
    assert!(records[1].is_some() && records[3].is_some());
    // The timer payloads were decremented in place.
    let remaining = records[1].map(|record| f32::from_bits(record.payload));
    assert_eq!(remaining, Some(9.0));

    // With only the non-blocking record pending, the result is 1.
    let mut only: [Option<TriggerRecord>; TRIGGER_SLOTS] = [None; TRIGGER_SLOTS];
    only[7] = Some(record(0x01, 0x40, 0, 10.0f32.to_bits()));
    assert_eq!(
        waiting(&mut only, 1.0, &mut host).state,
        WaitState::PendingNonBlocking
    );
    Ok(())
}

#[test]
fn script_still_running_uses_two_search_forms() -> std::io::Result<()> {
    let mut host = Host {
        answer: None,
        slots: vec![(Some(1), Some(10)), (Some(3), Some(20))],
        ..Host::default()
    };
    // selector 0xFF: wait while any slot matches at all.
    let mut any = record(0x07, 0, 0, 0x14 | (3 << 16) | (0xff << 24));
    let query = any.script_query();
    assert_eq!(query.script, Some(0x14));
    assert_eq!(query.mode, Some(3));
    assert_eq!(query.selector, 0xff);
    assert!(checking(&mut any, 1.0, &mut host).waiting);

    // The same query with nothing to find settles.
    let mut absent = record(0x07, 0, 0, 0x63 | (3 << 16) | (0xff << 24));
    assert!(!checking(&mut absent, 1.0, &mut host).waiting);

    // A concrete selector waits while the search from `selector - 1` still
    // lands on that exact slot.
    let mut exact = record(0x07, 0, 0, 0x0103_0014);
    assert_eq!(exact.script_query().selector, 1);
    assert!(checking(&mut exact, 1.0, &mut host).waiting);
    Ok(())
}

#[test]
fn unanswered_wait_policy_retains_records_and_respects_owned_answers() -> std::io::Result<()> {
    for hold in [false, true] {
        for argument in [0, 0x40] {
            let mut host = Host {
                hold_unresolved: hold,
                ..Host::default()
            };
            let original = record(0x0b, argument, 3, 17);
            let mut records = [None; TRIGGER_SLOTS];
            records[0] = Some(original);
            let outcome = waiting(&mut records, 1.0, &mut host);
            let expected = if !hold {
                WaitState::Idle
            } else if argument == 0 {
                WaitState::Blocked
            } else {
                WaitState::PendingNonBlocking
            };
            assert_eq!(outcome.state, expected);
            assert_eq!(records[0], hold.then_some(original));
            let diagnostic = outcome
                .diagnostics
                .first()
                .ok_or_else(|| std::io::Error::other("missing unresolved-wait diagnostic"))?;
            assert!(diagnostic.message.contains("trigger type 0x0b"));
            assert!(diagnostic.message.contains(&format!(
                "PlaybackPolicy::unresolved_host_triggers_hold is {hold}"
            )));
            host.answer = Some(false);
            let mut owned = original;
            let owned_outcome = checking(&mut owned, 1.0, &mut host);
            assert!(!owned_outcome.waiting);
            assert!(owned_outcome.diagnostic.is_none());
            let mut out_of_range = record(14, 0, 0, 0);
            assert!(!checking(&mut out_of_range, 1.0, &mut host).waiting);
        }
    }
    Ok(())
}
