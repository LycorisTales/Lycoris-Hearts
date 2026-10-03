use super::*;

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
