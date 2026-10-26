use super::*;

#[test]
fn camp_clock_dial_follows_native_init_and_update() {
    let at = |hour: i32, minute: i32| hour * 216_000 + minute * 3_600;
    let tau = f32::from_bits(0x40C9_0FDB);
    // Object 6 (index 5) hidden by day, object 5 (index 4) otherwise; the
    // window starts one frame after 6:00 and after 18:00.
    assert_eq!(clock_dial(at(15, 0)).0, 5);
    assert_eq!(clock_dial(at(6, 0)).0, 4);
    assert_eq!(clock_dial(at(6, 0) + 1).0, 5);
    assert_eq!(clock_dial(at(18, 0)).0, 5);
    assert_eq!(clock_dial(at(18, 0) + 1).0, 4);
    assert_eq!(clock_dial(at(23, 59)).0, 4);
    // Whole hours only: 15:59 still reads 3.
    assert_eq!(clock_dial(at(0, 0)).1, 0.0);
    assert_eq!(clock_dial(at(12, 30)).1, 0.0);
    let three = tau - f32::from_bits(0x3F06_0A92) * 3.0;
    assert_eq!(clock_dial(at(15, 0)).1, three);
    assert_eq!(clock_dial(at(15, 59)).1, three);
    assert_eq!(clock_dial(at(3, 0) + 5_184_000).1, three);
}
#[test]
fn camp_back_tint_follows_native_time_of_day() {
    let at = |hour: i32, minute: i32| hour * 216_000 + minute * 3_600;
    assert_eq!(back_tint(at(5, 59)), 0x5A38_1000);
    assert_eq!(back_tint(at(6, 0)), 0x5A3C_3A06);
    assert_eq!(back_tint(at(7, 0)), 0);
    assert_eq!(back_tint(at(17, 29)), 0);
    assert_eq!(back_tint(at(17, 30)), 0x5A12_406E);
    assert_eq!(back_tint(at(18, 30)), 0x5A38_1000);
    assert_eq!(back_tint(5_184_000 * 3 + at(12, 0)), 0, "days wrap by divu");
}

/// Source-backed: book 0 (item 0x2A1, message data 10) draws its window, its
/// page text and the next-page arrow, and fits the 4:3 plane.
#[test]
#[ignore]
fn book_view_draws_window_text_and_arrow_inside_the_picture() -> io::Result<()> {
    use lycoris_engine::world::camp_book::{CampBook, CampBookEffect};
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        return Ok(());
    };
    let source = lycoris_formats::source::open_source(
        std::path::Path::new(&path),
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let build = lycoris_core::GameBuild::Usa;
    let page = CampMenuPage::load(source.as_ref(), build)?;
    let items_page = crate::camp_items_draw::CampItemsPage::load(source.as_ref(), build)?;
    let font = lycoris_formats::font::Font::load(
        source.as_ref(),
        build,
        &lycoris_formats::font::Limits::default(),
    )?;
    let Some((mut book, _)) = CampBook::open(0x2A1, 4, true) else {
        unreachable!()
    };
    assert_eq!(book.run(false, 0, 1.0)?.0, vec![CampBookEffect::Created]);
    book.admit_pages(3);
    book.run(false, 0, 1.0)?;
    for mode in [view::DisplayMode::FourThree, view::DisplayMode::SixteenNine] {
        let (mut items, mut images, mut diagnostics) = (Vec::new(), Vec::new(), Vec::new());
        let drawn = crate::camp_items_draw::draw_book(
            &mut items,
            &mut images,
            &items_page,
            &page,
            &book,
            mode,
            &font,
            None,
            &mut diagnostics,
        )?;
        // Rotated panels carry explicit corners; others are [x, y, w, h]
        // about the plane centre.
        let extent = items
            .iter()
            .flat_map(|item| match item.kind {
                lycoris_render::overlay::OverlayKind::ScriptSprite { points, .. } => {
                    points.map(|point| f64::from_bits(point[0])).to_vec()
                }
                _ => vec![item.rect[0], item.rect[0] + item.rect[2]],
            })
            .fold(0.0f64, |max, value| max.max(value.abs()));
        println!("{mode:?}: {drawn} items, extent {extent}, {diagnostics:?}");
        // Three panels, the arrow and at least a line of glyphs.
        assert!(drawn > 10, "{mode:?} drew {drawn}");
        if mode == view::DisplayMode::FourThree {
            assert!(
                extent <= 321.0,
                "the 4:3 book stays inside the plane: {extent}"
            );
        }
    }
    Ok(())
}
