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

/// The overlay pass refuses a list whose submission keys are not strictly
/// increasing once sorted, so no two items may share one.
fn assert_strict_submission_order(items: &[OverlayItem]) {
    let mut sorted = items.to_vec();
    overlay::submission_order(&mut sorted);
    for pair in sorted.windows(2) {
        assert!(
            pair[0].submission_key() < pair[1].submission_key(),
            "two items share priority {} sequence {}",
            pair[1].priority,
            pair[1].sequence
        );
    }
}

fn panel(points: [[f64; 2]; 4], corners: [u32; 4], sequence: u32) -> OverlayItem {
    let rect = PlaneRect {
        x: 0,
        y: 0,
        width: 1,
        height: 1,
    };
    let texture = overlay::TextureRef {
        key: TextureKey { id: 1, revision: 1 },
        uv: [0.5, 0.5, 1.0, 1.0],
    };
    let mut item = overlay::plane_quad(rect, corners, Some(texture), 1000, sequence);
    item.kind = OverlayKind::ScriptSprite {
        points: points.map(|point| point.map(f64::to_bits)),
        tfx: 0,
        tcc: 1,
        filter: 1,
        alpha_fix: None,
        window: None,
    };
    // The camp back's own blend: ALPHA 0x44, (Cs - Cd) * As + Cd.
    item.blend = lycoris_render::blend::BlendMode::Alpha;
    item.alpha = lycoris_render::blend::GsAlpha::from_raw(0x44);
    item
}

/// Camp back member 18's panels as `paf_item` places them: one texel window
/// at ±90°, the left one shaded toward its outer edge.
fn camp_back(seam: TileSeam) -> Vec<OverlayItem> {
    const DARK: u32 = 0x8064_6464;
    const LIT: u32 = 0x8080_8080;
    let left = [
        [-339.0, 242.0],
        [-339.0, -244.0],
        [4.0, 242.0],
        [4.0, -244.0],
    ];
    let right = [
        [341.0, -242.0],
        [341.0, 244.0],
        [-2.0, -242.0],
        [-2.0, 244.0],
    ];
    let mut items = vec![
        panel(left, [DARK, DARK, LIT, LIT], 1),
        panel(right, [LIT; 4], 2),
    ];
    let mut sequence = 3;
    tile_full_screen(&mut items, 0, seam, &mut sequence);
    assert_eq!(sequence as usize, 1 + items.len());
    assert_strict_submission_order(&items);
    items
}

#[test]
fn camp_back_tiles_to_the_largest_canvas_with_faded_seams() {
    const DARK: u32 = 0x8064_6464;
    const LIT: u32 = 0x8080_8080;
    let items = camp_back(TileSeam::Turn);
    assert!(items[..2].iter().all(|item| item.reach == Reach::World));
    assert!(
        items[2..]
            .iter()
            .all(|item| matches!(item.reach, Reach::Side(_)))
    );
    let pieces: Vec<([f64; 4], [[f64; 2]; 4], &OverlayItem)> = items
        .iter()
        .filter_map(|item| sprite_points(item).map(|points| (bounds(&points), points, item)))
        .collect();
    let whole = |item: &OverlayItem| item.corners.iter().all(|word| word >> 24 == 0x80);
    // Nothing shows through anywhere on the largest canvases: the panels
    // and the copies' parts past their fade bands cover them.
    let covered = |x: f64, y: f64, axis: Axis| {
        pieces.iter().any(|([x0, y0, x1, y1], _, item)| {
            *x0 <= x
                && x <= *x1
                && *y0 <= y
                && y <= *y1
                && (item.reach == Reach::World || (item.reach == Reach::Side(axis) && whole(item)))
        })
    };
    for step in 0..1280 {
        let x = -639.5 + f64::from(step);
        for y in [-239.5, 0.0, 239.5] {
            assert!(covered(x, y, Axis::Across), "32:9 gap at {x} {y}");
        }
    }
    for step in 0..960 {
        let y = -479.5 + f64::from(step);
        for x in [-319.5, 0.0, 319.5] {
            assert!(covered(x, y, Axis::Down), "8:9 gap at {x} {y}");
        }
    }
    // Across, each copy fades in over the 48 units it overlaps the panels:
    // clear at its inner end, whole at the panels' edge.
    let bands: Vec<_> = pieces
        .iter()
        .filter(|(_, _, item)| item.reach == Reach::Side(Axis::Across) && !whole(item))
        .collect();
    for ([x0, _, x1, _], _, _) in &bands {
        let in_left = *x0 >= -339.0 - 1e-9 && *x1 <= -291.0 + 1e-9;
        let in_right = *x0 >= 293.0 - 1e-9 && *x1 <= 341.0 + 1e-9;
        assert!(in_left || in_right, "band piece at {x0}..{x1}");
    }
    let alpha_at = |x: f64| -> Vec<u32> {
        bands
            .iter()
            .flat_map(|(_, points, item)| {
                points
                    .iter()
                    .zip(item.corners)
                    .filter(move |(point, _)| (point[0] - x).abs() < 1e-9)
                    .map(|(_, word)| word >> 24)
            })
            .collect()
    };
    for (inner, edge) in [(-291.0, -339.0), (293.0, 341.0)] {
        assert!(!alpha_at(inner).is_empty() && alpha_at(inner).iter().all(|a| *a == 0));
        assert!(!alpha_at(edge).is_empty() && alpha_at(edge).iter().all(|a| *a == 0x80));
    }
    // Cut pieces sample through the panel's whole UV window.
    let window = Some([0.5f32, 0.5, 1.0, 1.0].map(f32::to_bits));
    for (_, _, item) in &pieces[2..] {
        let Some(texture) = item.texture else {
            unreachable!()
        };
        if let OverlayKind::ScriptSprite { window: held, .. } = item.kind
            && texture.uv != [0.5, 0.5, 1.0, 1.0]
        {
            assert_eq!(held, window);
        }
    }
    // The darker left edge carries on to the left; the lit right edge right.
    let side = |x: f64| {
        pieces
            .iter()
            .find(|(b, _, item)| {
                item.reach != Reach::World && b[0] < x && x < b[2] && b[1] < 0.0 && 0.0 < b[3]
            })
            .map(|(_, _, item)| item.corners)
    };
    assert_eq!(side(-500.0), Some([DARK; 4]));
    assert_eq!(side(500.0), Some([LIT; 4]));
    // No copy shows while the plane fills the frame on its axis.
    let box_of = |x, y, width, height| overlay::PixelBox {
        x,
        y,
        width,
        height,
    };
    let Ok(sixteen_nine) = overlay::Placement::draw_target([1600, 900]) else {
        unreachable!()
    };
    let wide = overlay::Placement {
        canvas: [3200, 900],
        frame: box_of(0, 0, 3200, 900),
        plane: box_of(800, 0, 1600, 900),
    };
    for item in &items[2..] {
        assert!(!sixteen_nine.shows(item.reach));
        assert_eq!(
            wide.shows(item.reach),
            item.reach == Reach::Side(Axis::Across)
        );
    }
}

/// The back tint makes no copy of its middle: only its outermost texels,
/// stretched from its edges out to the widest and tallest canvases, whole,
/// each side keeping its own shade.
#[test]
fn held_layers_stretch_their_edges_out_to_the_canvas() {
    const DARK: u32 = 0x8064_6464;
    const LIT: u32 = 0x8080_8080;
    let items = camp_back(TileSeam::Hold);
    assert!(items[..2].iter().all(|item| item.reach == Reach::World));
    let pieces: Vec<([f64; 4], &OverlayItem)> = items
        .iter()
        .filter_map(|item| sprite_points(item).map(|points| (bounds(&points), item)))
        .collect();
    assert!(pieces.len() > 2);
    for ([x0, y0, x1, y1], item) in &pieces[2..] {
        assert!(item.corners.iter().all(|word| word >> 24 == 0x80));
        match item.reach {
            Reach::Side(Axis::Across) => assert!(
                *x1 <= -339.0 + 1e-9 || *x0 >= 341.0 - 1e-9,
                "across strip inside the layer at {x0}..{x1}"
            ),
            Reach::Side(Axis::Down) => assert!(
                *y1 <= -242.0 + 1e-9 || *y0 >= 242.0 - 1e-9,
                "down strip inside the layer at {y0}..{y1}"
            ),
            other => unreachable!("held strip with reach {other:?}"),
        }
    }
    let covered = |x: f64, y: f64, axis: Axis| {
        pieces.iter().any(|([x0, y0, x1, y1], item)| {
            *x0 <= x
                && x <= *x1
                && *y0 <= y
                && y <= *y1
                && (item.reach == Reach::World || item.reach == Reach::Side(axis))
        })
    };
    for step in 0..1280 {
        let x = -639.5 + f64::from(step);
        for y in [-239.5, 0.0, 239.5] {
            assert!(covered(x, y, Axis::Across), "32:9 gap at {x} {y}");
        }
    }
    for step in 0..960 {
        let y = -479.5 + f64::from(step);
        for x in [-319.5, 0.0, 319.5] {
            assert!(covered(x, y, Axis::Down), "8:9 gap at {x} {y}");
        }
    }
    // The darker left edge carries on to the left; the lit right edge right.
    let side = |x: f64| {
        pieces
            .iter()
            .find(|(b, item)| {
                item.reach != Reach::World && b[0] < x && x < b[2] && b[1] < 0.0 && 0.0 < b[3]
            })
            .map(|(_, item)| item.corners)
    };
    assert_eq!(side(-500.0), Some([DARK; 4]));
    assert_eq!(side(500.0), Some([LIT; 4]));
}

/// The parchment's turned pair: right first, as retail draws it, and neither
/// panel's edge drawn hard: each piece's alpha is whole outside the overlap
/// (-2..4) and the overlap is always covered by one whole panel.
#[test]
fn turned_panels_join_without_a_hard_edge() {
    const LIT: u32 = 0x8080_8080;
    let left = [
        [-339.0, 242.0],
        [-339.0, -244.0],
        [4.0, 242.0],
        [4.0, -244.0],
    ];
    let right = [
        [341.0, -242.0],
        [341.0, 244.0],
        [-2.0, -242.0],
        [-2.0, 244.0],
    ];
    let mut items = vec![panel(left, [LIT; 4], 1), panel(right, [LIT; 4], 2)];
    let mut sequence = 3;
    join_turned_panels(&mut items, 0, &mut sequence);
    assert_strict_submission_order(&items);
    let pieces: Vec<([f64; 4], [[f64; 2]; 4], &OverlayItem)> = items
        .iter()
        .filter_map(|item| sprite_points(item).map(|points| (bounds(&points), points, item)))
        .collect();
    // Right panel pieces first: every one of them starts right of -2.
    let first_left = pieces
        .iter()
        .position(|(b, _, _)| b[0] < -2.0 - 1e-9)
        .unwrap_or(pieces.len());
    assert!(first_left > 0 && first_left < pieces.len());
    assert!(
        pieces[first_left..]
            .iter()
            .all(|(b, _, _)| b[0] < -2.0 - 1e-9 || b[2] <= 4.0 + 1e-9)
    );
    // Alpha at a point: the opacity a piece's corners give there.
    let alpha_at = |x: f64, from: &[([f64; 4], [[f64; 2]; 4], &OverlayItem)]| -> Vec<u32> {
        from.iter()
            .flat_map(|(_, points, item)| {
                points
                    .iter()
                    .zip(item.corners)
                    .filter(move |(point, _)| (point[0] - x).abs() < 1e-6)
                    .map(|(_, word)| word >> 24)
            })
            .collect()
    };
    let (right_pieces, left_pieces) = pieces.split_at(first_left);
    // Neither edge is hard: each panel is clear at its own edge.
    assert!(alpha_at(-2.0, right_pieces).iter().all(|a| *a == 0));
    assert!(alpha_at(4.0, left_pieces).iter().all(|a| *a == 0));
    // Outside the overlap both panels are whole.
    for (_, points, item) in &pieces {
        for (point, word) in points.iter().zip(item.corners) {
            if point[0] < -2.0 - 1e-6 || point[0] > 4.0 + 1e-6 {
                assert_eq!(word >> 24, 0x80, "faded corner at {point:?}");
            }
        }
    }
    // The left one is whole until the right one is (a quarter in), so the
    // overlap never thins out.
    assert!(alpha_at(-0.5, left_pieces).iter().all(|a| *a == 0x80));
    assert!(alpha_at(-0.5, right_pieces).iter().all(|a| *a == 0x80));
}

#[test]
fn side_bars_cover_only_the_side_areas_and_vanish_without_an_inset() {
    let mut bars = Vec::new();
    let mut sequence = 7;
    push_side_bars(&mut bars, 1000, &mut sequence);
    assert_eq!(bars.len(), 4);
    assert_eq!(sequence, 11);
    assert_strict_submission_order(&bars);
    let box_of = |x, y, width, height| overlay::PixelBox {
        x,
        y,
        width,
        height,
    };
    let fit = overlay::Placement {
        canvas: [3200, 900],
        frame: box_of(0, 0, 3200, 900),
        plane: box_of(800, 0, 1600, 900),
    };
    let spans: Vec<_> = bars
        .iter()
        .map(|bar| bar.pixels(&fit).span(3200, 900))
        .collect();
    assert_eq!(spans[0], Some([0, 900, 0, 800]));
    assert_eq!(spans[1], Some([0, 900, 2400, 3200]));
    assert!(spans[2..].iter().all(Option::is_none));
    let Ok(sixteen_nine) = overlay::Placement::draw_target([1600, 900]) else {
        unreachable!()
    };
    let hidden = |bar: &OverlayItem| bar.pixels(&sixteen_nine).span(1600, 900).is_none();
    assert!(bars.iter().all(hidden));
}

/// Source-backed: book 0 (item 0x2A1, message data 10) draws its window, its
/// page text and the next-page arrow. Every page's text stays inside the
/// frame and the art spans the frame's width, unstretched in 4:3 and filling
/// the 16:9 frame once squeezed.
#[test]
#[ignore]
fn book_view_draws_window_text_and_arrow_inside_the_picture() -> io::Result<()> {
    use lycoris_engine::world::camp_book::{CampBook, CampBookEffect};
    use lycoris_render::overlay::OverlayKind;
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
        let mut art = [f64::MAX, f64::MIN, f64::MAX, f64::MIN];
        for leaf in 0..3 {
            book.page = leaf;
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
            // Three panels, an arrow and at least a line of glyphs.
            assert!(drawn > 10, "{mode:?} page {leaf} drew {drawn}");
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
            for item in &items {
                match item.kind {
                    OverlayKind::ScriptSprite { points, .. } => {
                        for [x, y] in points.map(|point| point.map(f64::from_bits)) {
                            art = [art[0].min(x), art[1].max(x), art[2].min(y), art[3].max(y)];
                        }
                    }
                    OverlayKind::Glyph => {
                        let [x, y, w, h] = item.rect;
                        // English glyph boxes at the USA camp text scale: twice
                        // as tall as wide, once the frame's squeeze is undone.
                        let squeeze = if mode == view::DisplayMode::SixteenNine {
                            0.75
                        } else {
                            1.0
                        };
                        assert!(
                            (h / (w / squeeze) - 2.0).abs() < 0.05,
                            "{mode:?} page {leaf}: glyph {:?} is not 1:2",
                            item.rect
                        );
                        assert!(
                            x >= -320.0 && x + w <= 320.0 && y >= -240.0 && y + h <= 240.0,
                            "{mode:?} page {leaf}: glyph {:?} outside the frame",
                            item.rect
                        );
                    }
                    _ => {}
                }
            }
        }
        assert!(art[0] <= -320.0 && art[1] >= 320.0, "{mode:?} art {art:?}");
        let [width, height] = [art[1] - art[0], art[3] - art[2]];
        match mode {
            // Unstretched: the art keeps its 855:480.
            view::DisplayMode::FourThree => {
                assert!((width / height - 855.0 / 480.0).abs() < 0.01, "{art:?}");
            }
            // Squeezed by 3/4 to fill the frame, a pixel over each edge.
            view::DisplayMode::SixteenNine => {
                assert!(
                    width <= 646.0 && (481.0..=484.0).contains(&height),
                    "{art:?}"
                );
                assert!(art[2] <= -240.0 && art[3] >= 240.0, "{art:?}");
            }
        }
    }
    Ok(())
}
