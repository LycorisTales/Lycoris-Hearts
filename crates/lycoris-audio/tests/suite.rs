//! Consolidated integration tests. Keep declarations unconditional and explicit.
//! Cargo/rustfmt follow every module; the guard detects unregistered sources.

#[path = "../../../test-support/suites.rs"]
mod test_support;

mod adpcm;
mod bgm_field_lifecycle;
mod clock;
mod movie_pcm;
mod recovery;
mod resample;
mod sequencer;
mod timeline;

#[test]
fn all_integration_sources_are_registered() -> std::io::Result<()> {
    test_support::verify(
        env!("CARGO_MANIFEST_DIR"),
        "suite.rs",
        &["playback_service.rs", "robustness.rs", "transport.rs"],
    )
}
