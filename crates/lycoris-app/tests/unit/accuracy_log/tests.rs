use super::*;

fn recovery(code: &str, reason: &str, tick: u64) -> String {
    format!(
        "accuracy limitation mode=preview code={code} tick={tick} map=Some(248) count=1 reason={reason} continuation=keep playing after owner recovery qualification=preview-fallback-not-engine-accurate"
    )
}

#[test]
fn recovery_notices_cover_all_subsystems_without_repeats_extending_lifetime() {
    let mut notices = Notices::default();
    let start = Instant::now();
    notices.record(&recovery("SC17", "music source repaired", 12), start);
    notices.record(
        &recovery("SC17", "music source repaired", 99),
        start + Duration::from_secs(7),
    );
    assert_eq!(notices.0.len(), 1);
    notices.expire(start + NOTICE_LIFETIME);
    assert!(notices.0.is_empty());
    for code in ["SC17", "CB07", "MA01", "FL02"] {
        notices.record(&recovery(code, "recovered", 200), start + NOTICE_LIFETIME);
    }
    assert_eq!(notices.0.len(), NOTICE_LIMIT);
    assert!(notices.0.front().unwrap().0.starts_with("[CB07]"));
}

/// Session notes are written only on a `--playtest` launch, only for a
/// `session.*` code, first in full and then at counts 2, 4, 8, ...
#[test]
fn session_notes_print_only_on_playtest_first_then_at_powers_of_two() {
    let code = "session.particles.diagnostic";
    let note = |tick: u64| format!("emitter 3 at tick {tick} left out");
    let mut counts = FaultLog::default();
    // An ordinary launch writes nothing, and counts nothing.
    for tick in 1..=4 {
        assert_eq!(
            session_note_line(false, &mut counts, code, &note(tick)),
            None
        );
    }
    // Other codes are never session notes, whatever the launch.
    let mut counts = FaultLog::default();
    for other in ["accuracy.preview.fallback", "picture.test", "sessions.x"] {
        assert_eq!(session_note_line(true, &mut counts, other, &note(1)), None);
    }
    let mut printed = Vec::new();
    for tick in 1..=17u64 {
        if let Some(line) = session_note_line(true, &mut counts, code, &note(100 + tick)) {
            printed.push((tick, line));
        }
    }
    let occurrences: Vec<u64> = printed.iter().map(|(tick, _)| *tick).collect();
    assert_eq!(occurrences, [1, 2, 4, 8, 16]);
    assert_eq!(
        printed[0].1,
        "session note: session.particles.diagnostic: emitter 3 at tick 101 left out"
    );
    assert_eq!(
        printed[4].1,
        "session note: session.particles.diagnostic: emitter 3 at tick 116 left out [x16]"
    );
    // A different note under the same code prints its own first line.
    let other = session_note_line(true, &mut counts, code, "no emitter table");
    assert_eq!(
        other.as_deref(),
        Some("session note: session.particles.diagnostic: no emitter table")
    );
}

#[test]
fn test_diagnostics_do_not_select_or_probe_the_user_profile() {
    assert_eq!(
        choose_log_path(None, || panic!(
            "default profile must not be touched in tests"
        )),
        None
    );
    let explicit = PathBuf::from("owned-fixture/accuracy.log");
    assert_eq!(
        choose_log_path(Some(explicit.clone()), || panic!("explicit path wins")),
        Some(explicit)
    );
}
