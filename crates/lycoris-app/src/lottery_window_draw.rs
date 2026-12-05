//! Native Lottery card and hit artwork; no fabricated labels or cards.
use crate::item_window_draw::{
    CARD_FIRST_SEQUENCE, CARD_PLATE_PRIORITY, CampCardPage, animated_setup, camp_page_reference,
    primitives,
};
use lycoris_engine::message::lottery_window::{LotteryPhase, LotterySnapshot};
use lycoris_formats::paf;
use lycoris_render::{
    overlay::{OverlayImage, OverlayItem},
    paf_draw,
};
use std::io;

#[allow(clippy::too_many_arguments)]
pub fn draw_lottery(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampCardPage,
    state: &LotterySnapshot,
    widescreen: bool,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    if matches!(state.phase, LotteryPhase::Waiting | LotteryPhase::Finished) {
        return Ok(());
    }
    let revise = |id| {
        if widescreen && page.member(id + 1).is_some_and(|p| p.duration != u16::MAX) {
            id + 1
        } else {
            id
        }
    };
    let mut seq = CARD_FIRST_SEQUENCE + 0x30000;
    // A card deleted before its outcome has gone without its exit.
    if !state.card_left() {
        draw_card(items, images, page, state, widescreen, &mut seq)?;
    }
    if state.phase == LotteryPhase::Hit
        || (state.phase == LotteryPhase::Exiting && (state.result >= 2 || state.card_left()))
    {
        if let Some(hit) = page.member(revise(204)) {
            let hit = animated_setup(
                page,
                hit,
                revise(206),
                revise(208),
                state.phase_clock(),
                state.phase == LotteryPhase::Exiting,
            );
            draw_pool(
                items,
                images,
                page,
                &hit,
                page.setup_offset(revise(204), widescreen),
                &mut seq,
            )?;
        }
    }
    diagnostics.push(format!(
        "[overlay.lottery] revealed {} phase {:?} result {}",
        state.revealed, state.phase, state.result
    ));
    Ok(())
}
/// The card with its flipped faces.
fn draw_card(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampCardPage,
    state: &LotterySnapshot,
    widescreen: bool,
    seq: &mut u32,
) -> io::Result<()> {
    let revise = |id| {
        if widescreen && page.member(id + 1).is_some_and(|p| p.duration != u16::MAX) {
            id + 1
        } else {
            id
        }
    };
    let Some(base) = page.member(revise(190)) else {
        return Ok(());
    };
    let clock = if state.phase == LotteryPhase::Entering {
        state.phase_clock()
    } else {
        f32::MAX
    };
    let mut setup = animated_setup(page, base, revise(192), revise(194), clock, false);
    // Flip animations share the card pool. Preserve the finished earlier flips.
    for card in 0..state.revealed {
        let clock = if state.phase == LotteryPhase::Revealing && card + 1 == state.revealed {
            state.phase_clock()
        } else {
            f32::MAX
        };
        append(
            &mut setup,
            page.member(revise(196 + 2 * u16::from(card))),
            clock,
        );
    }
    if state.phase == LotteryPhase::Exiting {
        append(&mut setup, page.member(revise(194)), state.phase_clock());
    }

    for block in &mut setup.blocks {
        for record in &mut block.records {
            if (2..2 + u16::from(state.revealed)).contains(&record.primitive) {
                let card = usize::from(record.primitive - 2);
                for command in &mut record.commands {
                    if command.field == paf::Field::SourceUv {
                        let u = 31u16 * u16::from(state.face_map[usize::from(state.faces[card])]);
                        command.operand = [u.to_le_bytes(), 210u16.to_le_bytes()].concat();
                    }
                }
            }
        }
    }
    draw_pool(
        items,
        images,
        page,
        &setup,
        page.setup_offset(revise(190), widescreen),
        seq,
    )
}
fn append(setup: &mut paf::Paf, animation: Option<&paf::Paf>, clock: f32) {
    if let Some(animation) = animation {
        setup.compose_animation(animation, clock);
    }
}
fn draw_pool(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampCardPage,
    setup: &paf::Paf,
    shift: [i16; 2],
    seq: &mut u32,
) -> io::Result<()> {
    let prims = primitives(setup);
    let mut overrides = Vec::with_capacity(prims.len());
    for primitive in prims {
        overrides.push(paf_draw::PrimitiveOverride {
            page: primitive
                .page
                .map(|word| camp_page_reference(page, word, images))
                .transpose()?,
            ..Default::default()
        });
    }
    let draw = paf_draw::SequenceDraw {
        paf: setup,
        clock: 0.0,
        offset: [0, 0],
        seed: 0,
        priority: CARD_PLATE_PRIORITY,
        colour: None,
        scale: None,
        translate: shift,
    };
    let output = paf_draw::sequence_items_with(&draw, None, *seq, &overrides)?;
    *seq += output.items.len() as u32;
    items.extend(output.items);
    Ok(())
}
