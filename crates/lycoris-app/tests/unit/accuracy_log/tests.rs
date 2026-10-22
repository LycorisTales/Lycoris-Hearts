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
