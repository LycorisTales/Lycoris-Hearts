use super::*;

#[test]
fn names_that_escape_the_directory_are_refused() {
    assert!(validate_name("fresh").is_ok());
    assert!(validate_name("").is_err());
    assert!(validate_name("../evil").is_err());
    assert!(validate_name("a/b").is_err());
    assert!(validate_name("trailing ").is_err());
}

#[test]
fn a_stat_outside_the_engine_clamp_is_refused() {
    let mut profile = GameProfile::default();
    assert!(set_stat(&mut profile, 1, "money", Some(100_000_000)).is_err());
    assert!(set_stat(&mut profile, 1, "money", Some(99_999_999)).is_ok());
    assert_eq!(
        profile
            .characters
            .get(&1)
            .and_then(|c| c.fields.get("money")),
        Some(&99_999_999)
    );
}
