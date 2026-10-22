use super::*;

#[test]
fn the_party_list_gate_is_the_live_party_size() {
    // Three members and a new character: the plain "joined" card.
    assert_eq!(
        chr_in_out_arm(false, false, 7, &[1, 2, 3]),
        ChrInOutArm::InChrDisp
    );

    assert_eq!(
        chr_in_out_arm(false, false, 7, &[1, 2, 3, 4]),
        ChrInOutArm::Select
    );
    // Already in the party aborts.
    assert_eq!(
        chr_in_out_arm(false, false, 2, &[1, 2, 3, 4]),
        ChrInOutArm::Abort
    );
    // Leaving, present and absent.
    assert_eq!(
        chr_in_out_arm(false, true, 2, &[1, 2, 3]),
        ChrInOutArm::OutChrDisp
    );
    assert_eq!(
        chr_in_out_arm(false, true, 9, &[1, 2, 3]),
        ChrInOutArm::Abort
    );
    // The breakup bit wins over both.
    assert_eq!(
        chr_in_out_arm(true, true, 2, &[1, 2, 3, 4]),
        ChrInOutArm::PartyBreakup
    );
    assert_eq!(ChrInOutArm::Select.card_variant(), Some(0));
}

#[test]
fn the_money_roll_steps_by_a_power_of_ten() {
    // A 1,000 gain: |delta| / 10 = 100, so the step is 100.
    let step = money_step(0, 1000);
    assert_eq!(step.shown, 100);
    assert_eq!(step.se.map(|se| se.id), Some(MONEY_COUNT_UP_SE.id));
    // A 50 gain: |delta| / 10 = 5, so the step is 10 — the first power of
    // ten at or above it, which is what `while (a2 < v1) a2 *= 10` leaves
    // when it starts at 1.
    assert_eq!(money_step(950, 1000).shown, 960);
    // Under ten the step stays 1, so the roll walks the last few units
    // one at a time.
    assert_eq!(money_step(995, 1000).shown, 996);
    // The last step clamps to the target rather than overshooting.
    assert_eq!(money_step(999, 1000).shown, 1000);
    // A loss plays the other sound and clamps at zero.
    let loss = money_step(50, 0);
    assert_eq!(loss.se.map(|se| se.id), Some(MONEY_COUNT_DOWN_SE.id));
    assert_eq!(loss.shown, 40);

    assert_eq!(money_step(5, 0).shown, 4);
    assert_eq!(money_step(1, 0).shown, 0);
    // Settled: no step, no sound.
    assert_eq!(
        money_step(1000, 1000),
        MoneyStep {
            shown: 1000,
            se: None
        }
    );
}

/// Camp message 7 packet **62**, byte for byte off the USA disc
/// (`read_message_data(source, 7)` then packet 62): the caption the friend
/// card prints is `" added to Friend List"` — a **leading `01` space**
/// before the first glyph.
const FRIEND_CAPTION_STREAM: &[u8] = &[
    0x01, 0x00, 0x7D, 0x00, 0x80, 0x00, 0x80, 0x00, 0x81, 0x00, 0x80, 0x00, 0x01, 0x00, 0x90, 0x00,
    0x8B, 0x00, 0x01, 0x00, 0x68, 0x00, 0x8E, 0x00, 0x85, 0x00, 0x81, 0x00, 0x8A, 0x00, 0x80, 0x00,
    0x01, 0x00, 0x6E, 0x00, 0x85, 0x00, 0x8F, 0x00, 0x90, 0x00, 0x00, 0x00,
];

struct SixteenWide;

impl super::super::layout::GlyphMetrics for SixteenWide {
    fn glyph_advance(
        &self,
        _dimension_width: u16,
        _word: u16,
        _font_page: u8,
    ) -> super::super::layout::Advance {
        super::super::layout::Advance {
            units: 16,
            measured: true,
        }
    }
    fn space_advance(&self, dimension_width: u16) -> super::super::layout::Advance {
        super::super::layout::Advance {
            units: (((u32::from(dimension_width) * 3) << 2) >> 12) as i32,
            measured: true,
        }
    }
}

fn lay(stream: &[u8]) -> super::super::layout::LaidPage {
    let Ok(tokens) = super::super::tokens::walk_tokens(stream, 0, 256) else {
        panic!("the camp caption streams are well formed")
    };
    let end = tokens
        .iter()
        .position(super::super::tokens::Token::is_end)
        .unwrap_or(tokens.len());
    super::super::layout::layout_page(
        tokens.get(..end).unwrap_or_default(),
        super::super::layout::PageStyle {
            speed: 0,
            colour: CAMP_TEXT_COLOUR,
            shadow: CAMP_TEXT_SHADOW,
            font_page: CAMP_TEXT_FONT_PAGE,
            dimensions: glyph_box([0.7, 1.4]),
        },
        [0, 0],
        &SixteenWide,
    )
}

#[test]
fn a_runs_leading_space_is_absorbed_by_reflect_sprite_state() {
    let caption = lay(FRIEND_CAPTION_STREAM);
    let space = ((0x0B33u32 * 3) << 2) >> 12;
    assert_eq!(space, 8, "the camp box's own 01 advance");
    let Some(first) = first_glyph_sprite(&caption) else {
        panic!("the caption draws seventeen glyphs")
    };
    assert_eq!(
        first[0], 8,
        "PutText lays the first glyph after the leading 01"
    );
    // The console's own caption sprite x, and the shift that puts the
    // first glyph on it.
    let shift = reflect_sprite_shift(&caption, [-94, -20], MSG_ALIGN_OFFSET_X);
    assert_eq!(shift[0], -102, "usa:0x00325078: (0 + -94) - 8");
    assert_eq!(
        first[0] + shift[0],
        -94,
        "the first glyph lands on the object's own sprite x"
    );
    // The extent the row law reads is untouched by the anchoring: it is
    // still the whole pen, leading space and all.
    assert_eq!(
        caption.extent[0],
        8 + 17 * 16 + 3 * 8,
        "text width counts the leading 01 ( over message state+0x1C)"
    );
}
