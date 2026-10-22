use lycoris_formats::sac::pcm_window::{OutputMarker, sample_range};

#[test]
fn ranges_validate_only_used_fields() {
    assert_eq!(
        sample_range(OutputMarker::Ordinary, 0, 1024).ok(),
        Some(0..1024)
    );
    assert_eq!(sample_range(OutputMarker::Final, 1, 1024).ok(), Some(0..1));
    assert_eq!(
        sample_range(OutputMarker::Final, 1024, 0).ok(),
        Some(0..1024)
    );
    assert_eq!(
        sample_range(OutputMarker::LoopEntry, 0, 0).ok(),
        Some(0..1024)
    );
    assert_eq!(
        sample_range(OutputMarker::LoopEntry, 1, 1023).ok(),
        Some(1023..1024)
    );
    assert!(sample_range(OutputMarker::Final, 0, 0).is_err());
    assert!(sample_range(OutputMarker::LoopEntry, 0, 1024).is_err());
}
