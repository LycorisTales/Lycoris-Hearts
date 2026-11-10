use super::*;
use crate::message::layout::{Advance, Dimensions, glyph_box};
use crate::message::text_pool::CELL_COUNT;
use crate::message::{BalloonKind, FixedPitch};

/// A packet with no speakers and these stream words.
fn packet_words(words: &[u16]) -> Vec<u8> {
    let mut raw = Vec::new();
    raw.extend_from_slice(&1_u32.to_le_bytes());
    raw.extend_from_slice(&0_u32.to_le_bytes());
    for word in words {
        raw.extend_from_slice(&word.to_le_bytes());
    }
    raw
}

/// Spacing that is not the glyph box, so a dropped glyph's box advance shows.
struct Narrow;

impl GlyphMetrics for Narrow {
    fn glyph_advance(&self, _: u16, _: u16, _: u8) -> Advance {
        Advance {
            units: 10,
            measured: true,
        }
    }
    fn space_advance(&self, _: u16) -> Advance {
        Advance {
            units: 10,
            measured: true,
        }
    }
}

#[test]
fn each_page_takes_a_new_slot_and_frees_the_old_one() -> io::Result<()> {
    let raw = packet_words(&[0x250f, 0, 1, 0x0060, 0x250f, 0, 1, 0x0061, 0]);
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), 128)?;
    let mut talk = TalkRuntime::default();
    assert!(talk.start(&packet));
    // RmfStart 2EC4F8: the first message's slot.
    let mut slots = vec![talk.snapshot(0).text_slot];
    for _ in 0..64 {
        talk.step(&packet, &FixedPitch, PadInput::none())?;
        let slot = talk.snapshot(0).text_slot;
        if slots.last() != Some(&slot) {
            slots.push(slot);
        }
        if talk.window_state() == WindowState::Ended {
            break;
        }
    }
    // _CbSentence 2F1BF4 takes the next page's slot while the old message
    // holds its own, result 0x802 frees the old one (PutText 2B98A0), and
    // _CbEnd 2F31B0 leaves +0x24 = -1 with its slot freed.
    assert_eq!(slots, [1, 2, 1, -1]);
    assert_eq!(talk.text_pool.live_slots(), 0);
    Ok(())
}

#[test]
fn a_glyph_with_no_free_cell_is_not_drawn_and_moves_the_pen_one_box() -> io::Result<()> {
    let raw = packet_words(&[
        0x250f, 0, 3, 0x2003, 0x0B33, 0x1666, 0x0060, 0x0061, 0x0062, 0,
    ]);
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), 128)?;
    let mut talk = TalkRuntime::default();
    // Another text (id 9) holds 191 of the 192 cells.
    for code in 0..CELL_COUNT as u32 - 1 {
        assert!(matches!(
            talk.text_pool.put_glyph(9, 0x3000 + code),
            GlyphCell::Uploaded(_)
        ));
    }
    assert!(talk.start(&packet));
    for _ in 0..64 {
        talk.step(&packet, &Narrow, PadInput::none())?;
        if talk.revealed() == 3 {
            break;
        }
    }
    let page = talk.page().expect("the page is open");
    let glyph = |index| *page.placed(index).expect("laid");
    let (first, second, third) = (glyph(0), glyph(1), glyph(2));
    // The first glyph takes the last cell; the others find none (2B9408).
    assert!(!first.dropped && second.dropped && third.dropped);
    // 2B9850..2B9860: a dropped glyph moves the pen by $fp, the glyph box.
    let gap = glyph_box(Dimensions::DIALOGUE_2005)[0];
    assert_eq!(gap, 22);
    assert_eq!(second.x - first.x, 10);
    assert_eq!(third.x - second.x, gap);
    assert_eq!(page.revealed_glyphs(usize::MAX).count(), 1);
    Ok(())
}

#[test]
fn with_no_slot_the_running_message_reads_on_into_the_next_page() -> io::Result<()> {
    let raw = packet_words(&[0x250f, 0, 1, 0x0060, 0x250f, 0, 1, 0x0061, 0]);
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), 128)?;
    let mut talk = TalkRuntime::default();
    // Other text holds slots 1..0xFE; RmfStart takes 0xFF, the last one.
    for _ in 1..0xFF {
        talk.text_pool.text_out(9);
    }
    assert!(talk.start(&packet));
    assert_eq!(talk.snapshot(0).text_slot, 0xFF);
    let mut seen_both = false;
    for _ in 0..64 {
        talk.step(&packet, &FixedPitch, PadInput::none())?;
        assert!(
            !talk
                .events()
                .contains(&MessageEvent::PageStarted { page: 1 })
        );
        if talk.revealed() == 2 && !seen_both {
            // _CbSentence 2F1C00..2F1C0C: result 0xFF both times, so the
            // first message runs both pages' text as one.
            let page = talk.page().expect("the first message's text");
            assert_eq!(talk.page_index(), Some(0));
            assert_eq!(page.drawn, 2);
            assert_eq!(talk.snapshot(0).text_slot, 0xFF);
            seen_both = true;
        }
        if talk.window_state() == WindowState::Ended {
            break;
        }
    }
    assert!(seen_both);
    // _CbEnd frees slot 0xFF; the other text's slots stay.
    assert_eq!(talk.text_pool.live_slots(), 0xFE);
    Ok(())
}

#[test]
fn choices_take_their_own_size_and_a_slot_each_whatever_the_dialogue_uses() -> io::Result<()> {
    let raw = packet_words(&[0x0010, 0x0011, 0x000a, 0x0012, 0, 0x0013, 0]);
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), 128)?;
    let mut talk = TalkRuntime::default();
    // A running message that met no size record keeps RmfStart's 0x1000.
    talk.style = talk.config.initial_style;
    talk.style.font_page = 2;
    talk.balloon
        .open(BalloonKind::Balloon, 0, 0, 0, 2, Vec::new(), &raw, 8, 0);
    talk.lay_balloon_options(&packet, &FixedPitch);
    let options = talk.balloon_options();
    assert_eq!(options.len(), 2);
    // SetDefaultTextParam's balloon branch 2EB7C8..2EB86C: 0x0B33 x 0x1666,
    // shadow 0, the running message's font page.
    let mut glyphs = 0;
    for glyph in options
        .iter()
        .flat_map(|page| page.revealed_glyphs(usize::MAX))
    {
        assert_eq!(glyph.dimensions, Dimensions::DIALOGUE_2005);
        assert_eq!(glyph.font_page, 2);
        assert_eq!(glyph.shadow, 0);
        glyphs += 1;
    }
    assert_eq!(glyphs, 4);
    // CreateBalloonMessage 2F0F78: one TextOut per option;
    // ReleaseBalloonMessage 2F0CE0..2F0D00 frees them.
    assert_eq!(talk.text_pool.live_slots(), 2);
    talk.release_balloon_messages();
    assert_eq!(talk.text_pool.live_slots(), 0);
    Ok(())
}
