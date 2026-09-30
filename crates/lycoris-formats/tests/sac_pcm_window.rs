use lycoris_formats::sac::{
    decoder::DecodedFrame,
    pcm_window::{OutputMarker, render, sample_range},
};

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

#[test]
fn render_preserves_tail_and_rejects_without_mutation() {
    let frame = DecodedFrame {
        sequence: 0,
        channels: [[0; 2048]; 2],
        entropy_bytes_consumed: 0,
    };
    let mut output = [[7i16; 2]; 1024];
    assert_eq!(
        render(&frame, OutputMarker::Final, 3, 999, false, &mut output).ok(),
        Some(3)
    );
    assert_eq!(&output[3..], &[[7, 7]; 1021]);
    assert!(render(&frame, OutputMarker::Final, 0, 0, false, &mut output).is_err());
    assert_eq!(output[3], [7, 7]);
}
