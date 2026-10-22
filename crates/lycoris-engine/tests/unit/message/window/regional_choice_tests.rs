use super::*;
use lycoris_core::GameBuild;

#[test]
fn japanese_choice_decoration_uses_measured_rows_without_the_usa_lift() {
    let main = BoxTextBlock {
        width: 180,
        lines: 2,
        first_line_height: 26,
    };
    let options = BoxTextBlock {
        width: 130,
        lines: 3,
        first_line_height: 26,
    };
    let metrics = BoxTextMetrics::for_build(GameBuild::Japan, main, options, [52, 78]);
    for row in 0..3 {
        let layout = message_box_layout_with_metrics(
            main,
            options,
            0,
            false,
            BOX_EMBLEM_SIZE,
            BOX_DECORATION_SIZE,
            row,
            metrics,
        );
        assert_eq!(layout.text_height, 52 + BOX_TEXT_GAP + 78);
        assert_eq!(layout.frame[1], layout.text_height + BOX_MARGIN);
        assert_eq!(
            layout.decoration_origin[1],
            layout.option_origin[1] - 22 + i32::from(row) * 26
        );
        assert_eq!(
            layout.cursor_anchor[1],
            layout.decoration_origin[1] + BOX_CURSOR_ORBIT_OFFSET
        );
    }
    // Text bounds are independent of the cursor pitch, including authored
    // dimensions that do not divide the total measured extent evenly.
    let metrics = BoxTextMetrics::for_build(GameBuild::Japan, main, options, [53, 79]);
    assert_eq!(
        [
            metrics.main_height,
            metrics.option_height,
            metrics.line_pitch
        ],
        [53, 79, 26]
    );
}

#[test]
fn regional_text_metrics_affect_the_cursor_digest_before_any_movement() {
    let main = BoxTextBlock {
        width: 120,
        lines: 1,
        first_line_height: 26,
    };
    let options = BoxTextBlock {
        width: 100,
        lines: 3,
        first_line_height: 26,
    };
    let mut window = MessageBoxWindow::default();
    window.main_block = main;
    window.option_block = options;
    let words = |window: &MessageBoxWindow| {
        let mut words = Vec::new();
        window.fold_cursor_digest(&mut |word| words.push(word));
        words
    };
    let legacy = words(&window);
    window.attach_text(main, options);
    assert_eq!(words(&window), legacy, "USA keeps the established digest");
    let japanese = BoxTextMetrics::for_build(GameBuild::Japan, main, options, [26, 78]);
    window.attach_text_with_metrics(main, options, japanese);
    let native = words(&window);
    assert_ne!(native, legacy);
    for metrics in [
        BoxTextMetrics {
            main_height: 27,
            ..japanese
        },
        BoxTextMetrics {
            option_height: 79,
            ..japanese
        },
        BoxTextMetrics {
            line_pitch: 27,
            ..japanese
        },
        BoxTextMetrics {
            decoration_lift: 1,
            ..japanese
        },
    ] {
        window.attach_text_with_metrics(main, options, metrics);
        assert_ne!(words(&window), native);
    }
}
