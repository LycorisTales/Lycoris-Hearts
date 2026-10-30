use super::{CONSOLE_DRAW_TARGET, CONSOLE_SAMPLE_COUNT, CaptureTarget, SAMPLE_COUNT};

/// The console draw target is 576x416 at 1x and nothing else. Every other
/// picture is a 16:9 size, 64-pixel aligned, at 1, 2, 4 or 8 samples (the
/// Anti-Aliasing and Resolution settings, §90); the shadow volume, counter,
/// stencil and resolve pipelines are built for the count the view was created
/// with, so anything else is refused here rather than reaching a pipeline.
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

    for (width, height, samples) in [
        (1280, 720, 1),
        (1280, 720, 2),
        (1280, 720, 8),
        (1920, 1080, 4),
    ] {
        let target = CaptureTarget {
            width,
            height,
            sample_count: samples,
        };
        assert!(target.validate().is_ok(), "{width}x{height} at {samples}x");
    }
    // The console size only travels at 1x, and no other count is drawn.
    for (width, height, samples) in [
        (CONSOLE_DRAW_TARGET.0, CONSOLE_DRAW_TARGET.1, SAMPLE_COUNT),
        (CONSOLE_DRAW_TARGET.0, CONSOLE_DRAW_TARGET.1, 2),
        (1280, 720, 3),
        (1280, 720, 16),
        (1000, 720, 4),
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
