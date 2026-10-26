use super::{CONSOLE_DRAW_TARGET, CONSOLE_SAMPLE_COUNT, CaptureTarget, SAMPLE_COUNT};

/// Exactly two configurations are accepted, and the sample count is part of
/// the identity of each: the gate's 1280x720 at 4x and the console draw
/// target's 576x416 at 1x. The shadow volume, counter, stencil and resolve
/// pipelines are built for whichever of the two the view was created with,
/// so a size at the wrong count is refused here rather than reaching a
/// pipeline that cannot render it.
#[test]
fn only_the_gate_and_the_console_sample_counts_are_accepted() {
    let gate = CaptureTarget::default();
    assert_eq!(
        (gate.width, gate.height, gate.sample_count),
        (1280, 720, SAMPLE_COUNT)
    );
    assert!(gate.validate().is_ok());
    assert!(!gate.is_console_draw_target());

    let console = CaptureTarget::console_draw_target();
    assert_eq!(
        (console.width, console.height, console.sample_count),
        (CONSOLE_DRAW_TARGET.0, CONSOLE_DRAW_TARGET.1, 1)
    );
    assert_eq!(CONSOLE_SAMPLE_COUNT, 1);
    assert!(console.validate().is_ok());
    assert!(console.is_console_draw_target());

    // The two counts do not travel: the console size at 4x and the gate
    // size at 1x are both refused, and so is any other count.
    for (width, height, samples) in [
        (CONSOLE_DRAW_TARGET.0, CONSOLE_DRAW_TARGET.1, SAMPLE_COUNT),
        (CONSOLE_DRAW_TARGET.0, CONSOLE_DRAW_TARGET.1, 2),
        (1280, 720, 1),
        (1280, 720, 2),
        (1280, 720, 8),
        (640, 360, 1),
    ] {
        let target = CaptureTarget {
            width,
            height,
            sample_count: samples,
        };
        assert!(
            target.validate().is_err(),
            "{width}x{height} at {samples}x must be refused, not reduced"
        );
        assert!(!target.is_console_draw_target());
    }
}

#[test]
fn light_filter_events_split_spans_before_their_draw_and_wait_at_span_ends() {
    use super::{LightEffect, light_flush, light_segments};
    let mut events = vec![(4, LightEffect::Prepare), (9, LightEffect::Prepare)];
    // A span ending exactly at an event leaves it for the next span.
    let first = light_segments(&mut events, 0..4);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].0, 0..4);
    assert!(first[0].1.is_empty());
    // The next span draws it before draw 4, then splits again at 9.
    let second = light_segments(&mut events, 4..12);
    assert_eq!(
        second
            .iter()
            .map(|(range, before)| (range.clone(), before.len()))
            .collect::<Vec<_>>(),
        vec![(4..9, 1), (9..12, 1)]
    );
    assert!(events.is_empty());
    let mut late = vec![(20, LightEffect::Prepare)];
    assert!(light_flush(&mut late, 19).is_empty());
    assert_eq!(light_flush(&mut late, usize::MAX).len(), 1);
}
