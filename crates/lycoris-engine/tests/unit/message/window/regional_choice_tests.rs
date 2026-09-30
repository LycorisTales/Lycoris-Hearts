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
fn japanese_choice_slide_finishes_at_each_measured_row_and_cancel_holds_it() {
    for height in [20, 26, 32] {
        let main = BoxTextBlock::default();
        let options = BoxTextBlock {
            width: 100,
            lines: 3,
            first_line_height: height,
        };
        let metrics = BoxTextMetrics::for_build(GameBuild::Japan, main, options, [0, height * 3]);
        let mut window = MessageBoxWindow::new(MessageBoxParam {
            kind: box_kind::CHOICE_CANCELABLE,
            field_15: 0,
            ..MessageBoxParam::defaults()
        });
        window.attach_text_with_metrics(main, options, metrics);
        let mut sounds = Vec::new();
        window.send(message::OPEN);
        for _ in 0..24 {
            window.run(1.0, None, &mut sounds);
        }
        let initial = window.layout().decoration_origin[1];
        for row in 1..3 {
            window.run(1.0, Some(WindowInput::Down), &mut sounds);
            for _ in 0..7 {
                window.run(1.0, None, &mut sounds);
            }
            assert_eq!(window.cursor, row);
            assert_eq!(
                window.layout().decoration_origin[1],
                initial + i32::from(row) * height
            );
        }
        window.run(1.0, Some(WindowInput::Up), &mut sounds);
        for _ in 0..7 {
            window.run(1.0, None, &mut sounds);
        }
        assert_eq!(window.layout().decoration_origin[1], initial + height);
        window.run(1.0, Some(WindowInput::Cancel), &mut sounds);
        assert_eq!(window.cursor, BOX_CURSOR_CANCELLED);
        assert_eq!(window.layout().decoration_origin[1], initial + height);
    }
}

#[test]
fn usa_choice_geometry_keeps_its_fixed_pitch_tail_and_lift() {
    let main = BoxTextBlock {
        width: 220,
        lines: 2,
        first_line_height: 44,
    };
    let options = BoxTextBlock {
        width: 70,
        lines: 4,
        first_line_height: 44,
    };
    for row in 0..4 {
        let legacy = message_box_layout(
            main,
            options,
            2,
            true,
            BOX_EMBLEM_SIZE,
            BOX_DECORATION_SIZE,
            row,
        );
        let regional = message_box_layout_with_metrics(
            main,
            options,
            2,
            true,
            BOX_EMBLEM_SIZE,
            BOX_DECORATION_SIZE,
            row,
            BoxTextMetrics::for_build(GameBuild::Usa, main, options, [88, 176]),
        );
        assert_eq!(regional, legacy);
        assert_eq!(regional.text_height, 60 + 12 + 116);
        assert_eq!(
            regional.decoration_origin[1],
            regional.option_origin[1] - 22 - 14 + i32::from(row) * 28
        );
    }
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
