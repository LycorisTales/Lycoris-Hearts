use super::*;
use crate::{
    message::window::{Overlay, WindowCursor, message},
    world::{
        PlaybackPolicy, camp_cursor_layout::CampCursorLayout, card_cursor_layout::CardCursorLayout,
    },
};
use lycoris_core::GameBuild;
use lycoris_formats::paf::PafArchive;

fn archive(id: u32, x: i16, records: u16) -> PafArchive {
    // Real Kods and PAF1 structure, with source-authored position operands.
    const COUNT: usize = 800;
    let mut bytes = vec![0; 8 + COUNT * 8];
    bytes[..4].copy_from_slice(b"Kods");
    bytes[4..8].copy_from_slice(&(0x2000_0000 | COUNT as u32).to_le_bytes());
    for member in 0..COUNT {
        bytes[8 + member * 4..12 + member * 4].copy_from_slice(&u32::MAX.to_le_bytes());
    }
    for member in [10, 20] {
        bytes[8 + member * 4..12 + member * 4].copy_from_slice(&0u32.to_le_bytes());
    }
    bytes.extend_from_slice(b"PAF1");
    for half in [0u16, 0, 1, 1] {
        bytes.extend_from_slice(&half.to_le_bytes());
    }
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&records.to_le_bytes());
    bytes.extend_from_slice(&[0; 8]);
    for _ in 0..records {
        bytes.extend_from_slice(&[0; 4]);
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&x.to_le_bytes());
        bytes.extend_from_slice(&9i16.to_le_bytes());
    }
    PafArchive {
        id,
        span: 512..1_024,
        bytes,
    }
}

fn world() -> World {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world
        .messages
        .windows
        .set_overlay_running(Overlay::Field, true);
    world
}

fn open_card_window(world: &mut World) -> Vec<WindowCursor> {
    world.set_tick(253);
    assert!(world.messages.windows.send(253, 24, message::START, None));
    if let Some(layout) = &world.card_cursor_layout {
        let failures = world.messages.windows.run_card_cursors(layout, 1.0);
        assert!(failures.is_empty());
    }
    world.messages.windows.publish().card_cursors
}

#[test]
fn restore_before_first_geometry_admission_preserves_the_opening_cursor_boundary() -> io::Result<()>
{
    let mut world = world();
    let before_open = WorldState::capture(&world);
    let original = open_card_window(&mut world);
    assert!(original.is_empty());
    let original_digest = world.seeded_digest("opening-boundary".into());

    // The abandoned future has finished source preparation. Its mere presence
    // would create an extra zero/default cursor on the first opening Run.
    let card = Arc::new(CardCursorLayout::load(&archive(8, 30, 1))?);
    world.card_cursor_layout = Some(Arc::clone(&card));
    world.camp_cursor_layout = Some(Arc::new(CampCursorLayout::load(&archive(5, 30, 1))?));
    assert!(
        world
            .messages
            .windows
            .run_card_cursors(&card, 1.0)
            .is_empty()
    );
    assert_eq!(world.messages.windows.card_cursors().len(), 1);
    assert_eq!(world.messages.windows.card_cursors()[0].window, 24);
    assert_ne!(
        world.seeded_digest("opening-boundary".into()),
        original_digest
    );

    for _ in 0..2 {
        before_open.restore(&mut world)?;
        assert!(world.card_cursor_layout.is_none());
        assert!(world.camp_cursor_layout.is_none());
        assert_eq!(open_card_window(&mut world), original);
        assert_eq!(world.messages.windows.card_cursors(), original);
        assert_eq!(
            world.seeded_digest("opening-boundary".into()),
            original_digest
        );
        world.card_cursor_layout = Some(Arc::clone(&card));
        world.camp_cursor_layout = Some(Arc::new(CampCursorLayout::load(&archive(5, 30, 1))?));
    }
    Ok(())
}

#[test]
fn restore_after_geometry_admission_retains_both_shared_sources_and_budget() -> io::Result<()> {
    let mut original = world();
    let empty_bytes = WorldState::capture(&original).retained_bytes();
    let camp = Arc::new(CampCursorLayout::load(&archive(5, 40, 1))?);
    let card = Arc::new(CardCursorLayout::load(&archive(8, 40, 1))?);
    original.camp_cursor_layout = Some(Arc::clone(&camp));
    original.card_cursor_layout = Some(Arc::clone(&card));
    let saved = WorldState::capture(&original);
    assert_eq!(
        saved.retained_bytes(),
        empty_bytes + camp.retained_bytes() + card.retained_bytes()
    );
    let expected = original.seeded_digest("admitted-sources".into());

    let mut restored = world();
    saved.restore(&mut restored)?;
    assert!(Arc::ptr_eq(
        restored.camp_cursor_layout.as_ref().unwrap(),
        &camp
    ));
    assert!(Arc::ptr_eq(
        restored.card_cursor_layout.as_ref().unwrap(),
        &card
    ));
    assert_eq!(restored.seeded_digest("admitted-sources".into()), expected);
    assert_eq!(
        open_card_window(&mut restored),
        open_card_window(&mut original)
    );
    assert_eq!(
        WorldState::capture(&restored).retained_bytes(),
        WorldState::capture(&original).retained_bytes()
    );

    // Neither layout retains the original archive bytes just for its hash;
    // additional decoded records/commands/operands are still budgeted.
    let larger_camp = CampCursorLayout::load(&archive(5, 40, 2))?;
    let larger_card = CardCursorLayout::load(&archive(8, 40, 2))?;
    assert!(larger_camp.retained_bytes() > camp.retained_bytes());
    assert!(larger_card.retained_bytes() > card.retained_bytes());
    Ok(())
}

#[test]
fn admitted_geometry_fingerprint_uses_content_and_archive_identity() -> io::Result<()> {
    let mut original = world();
    let absent = original.seeded_digest("geometry-identity".into());
    let camp_archive = archive(5, 50, 1);
    let card_archive = archive(8, 50, 1);
    original.camp_cursor_layout = Some(Arc::new(CampCursorLayout::load(&camp_archive)?));
    let camp_only = original.seeded_digest("geometry-identity".into());
    assert_ne!(camp_only, absent);
    original.card_cursor_layout = Some(Arc::new(CardCursorLayout::load(&card_archive)?));
    let both = original.seeded_digest("geometry-identity".into());
    assert_ne!(both, camp_only);

    let mut independent = world();
    independent.camp_cursor_layout = Some(Arc::new(CampCursorLayout::load(&camp_archive)?));
    independent.card_cursor_layout = Some(Arc::new(CardCursorLayout::load(&card_archive)?));
    assert!(!Arc::ptr_eq(
        original.card_cursor_layout.as_ref().unwrap(),
        independent.card_cursor_layout.as_ref().unwrap()
    ));
    assert_eq!(independent.seeded_digest("geometry-identity".into()), both);

    for layout_id in [5, 8] {
        for change in 0..3 {
            let mut changed = if layout_id == 5 {
                camp_archive.clone()
            } else {
                card_archive.clone()
            };
            match change {
                0 => changed.id += 1,
                1 => changed.span.end += 512,
                _ => {
                    let operand = changed.bytes.len() - 4;
                    changed.bytes[operand..operand + 2].copy_from_slice(&51i16.to_le_bytes());
                }
            }
            if layout_id == 5 {
                independent.camp_cursor_layout = Some(Arc::new(CampCursorLayout::load(&changed)?));
                independent.card_cursor_layout =
                    Some(Arc::new(CardCursorLayout::load(&card_archive)?));
            } else {
                independent.camp_cursor_layout =
                    Some(Arc::new(CampCursorLayout::load(&camp_archive)?));
                independent.card_cursor_layout = Some(Arc::new(CardCursorLayout::load(&changed)?));
            }
            assert_ne!(
                independent.seeded_digest("geometry-identity".into()),
                both,
                "layout {layout_id} change {change}"
            );
        }
    }
    Ok(())
}
