use super::*;
use std::collections::HashMap;

#[test]
fn dashes_and_apostrophes_draw_as_the_fonts_own() {
    let drawn: String = "target\u{00B4}s Jack\u{2019}s \u{2013}\u{2014} A1!\u{3000}é"
        .chars()
        .filter_map(font_byte)
        .map(char::from)
        .collect();
    // Spaces are laid out apart from the glyphs; the rest has no glyph.
    assert_eq!(drawn, "target'sJack's--A1!");
}

#[test]
fn shortcut_lines_read_the_owned_tier_or_the_empty_slot_after_the_button() {
    let shortcuts = Shortcuts {
        slots: [Some(0), Some(1), Some(2), None],
    };
    // Fire at its second tier, Blizzard not learned, Thunder at its first.
    let tiers = [2, 0, 1, 0, 0, 0];
    crate::kh2_text::set(HashMap::from([
        ("spell_0".to_owned(), "Firaga".to_owned()),
        ("spell_0_2".to_owned(), "Fira".to_owned()),
        ("spell_1".to_owned(), "Blizzaga".to_owned()),
        (
            "customize_empty".to_owned(),
            "\u{2013}\u{2013}\u{2013}".to_owned(),
        ),
    ]));
    let lines: Vec<_> = (0..5)
        .map(|slot| shortcut_line(&shortcuts, &tiers, slot))
        .collect();
    crate::kh2_text::set(HashMap::new());
    assert_eq!(
        lines,
        [
            Some("{circle} Fira".to_owned()),
            // A spell not learned yet reads as an empty slot.
            Some("{triangle} \u{2013}\u{2013}\u{2013}".to_owned()),
            // A spell without a name shows its button alone.
            Some("{square}".to_owned()),
            Some("{cross} \u{2013}\u{2013}\u{2013}".to_owned()),
            None,
        ]
    );
}
