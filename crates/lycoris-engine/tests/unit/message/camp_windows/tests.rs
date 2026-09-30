use super::*;

#[test]
fn the_glyph_box_is_the_primitives_own_scale() {
    // Camp archive 8 member 180 primitives 4 and 5: scale 0.7, 1.4.
    let box_pair = glyph_box([0.7, 1.4]);
    assert_eq!(box_pair.width, 0x0B33, "usa:0x00324510");
    assert_eq!(box_pair.height, 0x1666, "usa:0x00324518");
    // Which is the message box's own pair, so a camp line and a box line
    // share one pen.
    assert_eq!(box_pair, Dimensions::DIALOGUE_2005);
    assert_eq!(box_pair.box_size(), [22, 44]);
    // Primitive 2, the quantity object: 0.8125 both ways.
    assert_eq!(glyph_box([0.8125, 0.8125]).width, 0x0D00);
    assert_eq!(glyph_box([0.8125, 0.8125]).box_size(), [26, 26]);
}

#[test]
fn camp_text_is_bank_two_and_the_warp_window_is_bank_one() {
    assert_eq!(clut_bank(CAMP_STYLE_CLUT_NUM), 2, "usa:0x0038D880");
    assert_eq!(clut_bank(WARP_CLUT_NUM), 1, "usa:0x003A4090");
    assert_eq!(CAMP_TEXT_COLOUR, 0x8080_8080, "usa:0x003244EC");
    assert_eq!(CAMP_TEXT_SHADOW, 0, "usa:0x00324500");
}

#[test]
fn every_card_names_its_own_campwindat_and_objects() {
    for card in CAMP_CARDS {
        assert!(!card.campwindat_pairs.is_empty(), "{}", card.class);
        assert!(!card.objects.is_empty(), "{}", card.class);
        // Every kind the table names must match the object row.
        for (object, kind) in card.campwindat_pairs {
            let row = card
                .objects
                .iter()
                .find(|row| row.object == *object)
                .unwrap_or_else(|| panic!("{} object {object}", card.class));
            assert_eq!(row.kind, *kind, "{} object {object}", card.class);
        }
        // Every object the table does not name takes kind 1.
        for row in card.objects {
            if !card
                .campwindat_pairs
                .iter()
                .any(|(object, _)| *object == row.object)
            {
                assert_eq!(row.kind, DEFAULT_OBJECT_KIND, "{}", card.class);
            }
        }
    }
}

#[test]
fn the_five_classes_and_the_list_all_have_a_card() {
    assert!(card(24, 0).is_some());
    assert!(card(23, 0).is_some());
    assert!(card(2, 0).is_some());
    for variant in 0..=3 {
        assert!(card(20, variant).is_some(), "variant {variant}");
    }
    assert_eq!(
        card(20, PARTY_LIST_VARIANT).map(|row| row.class),
        Some("party now list window")
    );

    assert!(card(18, 0).is_none());
}

#[test]
fn the_centering_row_is_the_two_run_law() {
    // Plate at x -232, width 473; a 96-unit name and a 128-unit caption.
    let row = centering_row(-232, 473, 96, Some(128));
    assert_eq!(row.row_width, 224);
    // (473 - 224) / 2 = 124.5 -> 124, + (-232) = -108.
    assert_eq!(row.first_x, -108);
    assert_eq!(row.second_x, Some(-108 + 96 + CENTERING_GAP));
    // One run: no gap, no second x.
    let single = centering_row(-232, 473, 200, None);
    assert_eq!(single.first_x, ((473 - 200) as f32 / 2.0) as i32 - 232);
    assert_eq!(single.second_x, None);
}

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
fn the_party_list_stops_at_the_first_zero() {
    assert_eq!(party_list(&[1, 2, 0, 4, 5]), vec![1, 2]);
    assert_eq!(party_list(&[1, 2, 3, 4, 5]), vec![1, 2, 3, 4]);
    assert!(party_list(&[0, 2, 3]).is_empty());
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

#[test]
fn hp_fraction_keeps_native_four_column_fields_and_slash() {
    let digits = number_fraction(89, 9004, 4, 0.75);
    assert_eq!(digits.len(), 9);
    assert!(digits[0].hidden && digits[1].hidden);
    assert_eq!((digits[2].value, digits[2].x), (8, 30));
    assert_eq!((digits[4].u, digits[4].v, digits[4].x), (200, 224, 60));
    assert_eq!((digits[5].value, digits[5].x), (9, 75));
    assert_eq!((digits[8].value, digits[8].x), (4, 120));
    assert!(number_fraction(-1, 89, 4, 0.75).is_empty());
}

#[test]
fn the_digit_strip_is_the_camp_frame_sheets_own_row() {
    assert_eq!(NUMBER_TEX_INFO.slot, 14);
    assert_eq!(NUMBER_TEX_INFO.v, 224);
    assert_eq!(NUMBER_TEX_INFO.width, 20);
    assert_eq!(NUMBER_TEX_INFO.height, 31);
    assert_eq!(NUMBER_TEX_INFO.clut, 7);
    let digits = number_digits(1234, MONEY_DIGITS, 1.0);
    assert_eq!(digits.len(), usize::from(MONEY_DIGITS));
    // The four significant digits are drawn, the four leading zeros hidden.
    assert_eq!(digits.iter().filter(|digit| !digit.hidden).count(), 4);
    let last = digits.last().copied().unwrap_or(NumberDigit {
        value: 0,
        x: 0,
        u: 0,
        v: 0,
        hidden: true,
    });
    assert_eq!(last.value, 4);
    assert_eq!(last.u, u16::from(4u8) * NUMBER_TEX_INFO.width);
    assert_eq!(last.x, 7 * i32::from(NUMBER_TEX_INFO.width));
    // Zero keeps its ones digit.
    let zero = number_digits(0, MONEY_DIGITS, 1.0);
    assert_eq!(zero.iter().filter(|digit| !digit.hidden).count(), 1);

    assert!(number_digits(-1, MONEY_DIGITS, 1.0).is_empty());
}

#[test]
fn revise_paf_id_is_the_widescreen_rule() {
    assert_eq!(revise_paf_id(420, false, true), 420);
    assert_eq!(revise_paf_id(420, true, false), 420);
    assert_eq!(revise_paf_id(420, true, true), 421);
}

/// Camp message 7 packet **62**, byte for byte off the USA disc
/// (`read_message_data(source, 7)` then packet 62): the caption the friend
/// card prints is `" added to Friend List"` — a **leading `01` space**
/// before the first glyph. Packet **23**, the item card's caption, is the
/// converse: `"Obtained"` and then a **trailing** `01`.
const FRIEND_CAPTION_STREAM: &[u8] = &[
    0x01, 0x00, 0x7D, 0x00, 0x80, 0x00, 0x80, 0x00, 0x81, 0x00, 0x80, 0x00, 0x01, 0x00, 0x90, 0x00,
    0x8B, 0x00, 0x01, 0x00, 0x68, 0x00, 0x8E, 0x00, 0x85, 0x00, 0x81, 0x00, 0x8A, 0x00, 0x80, 0x00,
    0x01, 0x00, 0x6E, 0x00, 0x85, 0x00, 0x8F, 0x00, 0x90, 0x00, 0x00, 0x00,
];
const ITEM_CAPTION_STREAM: &[u8] = &[
    0x71, 0x00, 0x7E, 0x00, 0x90, 0x00, 0x7D, 0x00, 0x85, 0x00, 0x8A, 0x00, 0x81, 0x00, 0x80, 0x00,
    0x01, 0x00, 0x00, 0x00,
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

/// The item card is the control: its caption's `01` is at the **end**, so
/// the anchor is already the pen the row law placed and nothing moves.
#[test]
fn a_trailing_space_moves_nothing() {
    let caption = lay(ITEM_CAPTION_STREAM);
    let Some(first) = first_glyph_sprite(&caption) else {
        panic!("the item caption draws eight glyphs")
    };
    assert_eq!(first[0], 0);
    let shift = reflect_sprite_shift(&caption, [-690, -20], MSG_ALIGN_OFFSET_X);
    assert_eq!(shift[0], -690, "the run is placed exactly where it was");
    assert_eq!(
        caption.extent[0],
        8 * 16 + 8,
        "the trailing 01 still counts"
    );
}

#[test]
fn a_name_run_is_unmoved() {
    // C l i v e, in the English glyph table packet 62 itself fixes:
    // 'A' is 0x63 ("Friend"'s F is 0x68) and 'a' is 0x7D ("added").
    let name = lay(&[
        0x65, 0x00, 0x88, 0x00, 0x85, 0x00, 0x92, 0x00, 0x81, 0x00, 0x00, 0x00,
    ]);
    let shift = reflect_sprite_shift(&name, [-158, -20], MSG_ALIGN_OFFSET_X);
    assert_eq!(shift[0], -158);
}

#[test]
fn the_anchor_puts_the_first_boxs_top_on_the_sprite_y() {
    let caption = lay(FRIEND_CAPTION_STREAM);
    let Some(first) = first_glyph_sprite(&caption) else {
        panic!("the caption draws seventeen glyphs")
    };
    // Laid at origin y 0, the baseline is 0 and the box is 44 tall.
    assert_eq!(first[1], -44);
    let shift = reflect_sprite_shift(&caption, [-94, -20], MSG_ALIGN_OFFSET_X);
    assert_eq!(first[1] + shift[1], -20);
}
