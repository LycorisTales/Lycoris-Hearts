//! Consolidated integration tests. Keep declarations unconditional and explicit.
//! Cargo/rustfmt follow every module; the guard detects unregistered sources.

#[path = "../../../test-support/suites.rs"]
mod test_support;

mod condition_coverage;
mod model_selector;
mod provider;
mod rmf_names;
mod session_initializer;

#[test]
fn all_integration_sources_are_registered() -> std::io::Result<()> {
    test_support::verify(env!("CARGO_MANIFEST_DIR"), "suite.rs", &[])
}

mod p02_item_parameters;

mod p04_talk_source;

mod playtest_bgm_work;
