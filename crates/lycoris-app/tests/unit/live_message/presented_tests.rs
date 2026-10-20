use super::{tests::usa_font, *};
use lycoris_engine::message::{NameWindow, PageStyle};

/// The fallback session: no obi package, so the band is
/// [`overlay::obi_fallback_bars`].
fn assets(font: Font) -> OverlayAssets {
    OverlayAssets {
        font,
        pause: None,
        battle_in: None,
        #[cfg(feature = "step2-debug")]
        debug_font: None,
        roster: None,
        plate: None,
        cursor: None,
        balloon: None,
        window_frame: None,
        item_card: None,
        camp_menu: None,
        camp_items: None,
        battle_tactics: None,
        battle_results: None,
        link_camp: None,
        warp_window: None,
        clock_window: None,
        friend_dictionary: None,
        map_name_packets: None,
        obi: None,
        build: lycoris_core::GameBuild::Usa,
        message_font: lycoris_render::font_glyphs::MessageFont::GameGlyphs,
        glyph_font: None,
        message_font_cut: None,
        cell_scale: [
            lycoris_render::font_glyphs::DEFAULT_CELL_SCALE,
            lycoris_render::font_glyphs::DEFAULT_CELL_SCALE
                * lycoris_render::font_glyphs::CELL_ASPECT,
        ],
        cell_format: lycoris_render::font_glyphs::CellFormat::SignedDistance,
        message_font_status: String::new(),
        notes: Vec::new(),
    }
}

#[test]
fn actual_usa_shop_square_detail_matches_shared_source_card_after_widescreen_squeeze()
-> io::Result<()> {
    use lycoris_engine::{
        message::{
            item_select_window::{ItemSelectRow, ItemSelectWindow},
            window::{WindowParam, message},
        },
        pad::{CROSS, SQUARE},
    };
    use lycoris_render::view::DisplayMode;
    let Some(path) = super::tests::game_source_path() else {
        return Ok(());
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let font = Font::load(
        source.as_ref(),
        lycoris_core::GameBuild::Usa,
        &Default::default(),
    )?;
    let mut art = assets(font);
    art.item_card = Some(crate::item_window_draw::CampCardPage::load(
        source.as_ref(),
        art.build,
    )?);
    art.camp_menu = Some(crate::camp_menu_draw::CampMenuPage::load(
        source.as_ref(),
        art.build,
    )?);
    art.camp_items = Some(crate::camp_items_draw::CampItemsPage::load(
        source.as_ref(),
        art.build,
    )?);
    let mut comparisons = 0;
    for mode in [DisplayMode::FourThree, DisplayMode::SixteenNine] {
        for subtype in [8, 9] {
            let mut window = ItemSelectWindow::default();
            window.set_parameter(Some(&WindowParam::ItemSelect {
                character_a: 264,
                character_b: 1,
                field_08: subtype,
                field_09: 0,
            }));
            window.set_session(
                &[ItemSelectRow {
                    item: 1,
                    count: 5,
                    source_slot: 0,
                    maximum_quantity: 5,
                    kind: 7,
                    price: 50,
                    owned: 2,
                    owned_marker: false,
                    enabled: true,
                }],
                1000,
            );
            window.send(message::OPEN);
            window.send(11);
            window.run(20., None);
            assert!(window.run_with_pad(1., None, SQUARE));
            for closing in [false, true] {
                if closing {
                    assert!(window.run_with_pad(1., None, CROSS));
                    assert!(window.detail.is_none() && window.detail_exit.is_some());
                }
                for clock in 0..=9 {
                    let state = window.publish();
                    let detail = state
                        .detail
                        .map(|detail| (detail.item, detail.clock(), None))
                        .or_else(|| {
                            state
                                .detail_exit
                                .map(|detail| (detail.item, f32::MAX, Some(detail.clock())))
                        });
                    let mut snapshot = closed(PageStyle::default());
                    snapshot.windows.item_select = Some(state);
                    let actual = compose_presented(&art, &snapshot, None, None, &[None; 3], mode)?;
                    let (mut expected_items, mut expected_images, mut notes) =
                        (Vec::new(), Vec::new(), Vec::new());
                    crate::camp_items_draw::draw_item_detail(
                        &mut expected_items,
                        &mut expected_images,
                        art.camp_items.as_ref().unwrap(),
                        art.camp_menu.as_ref().unwrap(),
                        detail,
                        mode,
                        &art.font,
                        None,
                        &mut 0x1c000,
                        &mut notes,
                    )?;
                    crate::live_message::shop_detail_in_front(&mut expected_items);
                    lycoris_render::overlay::submission_order(&mut expected_items);
                    let actual_detail: Vec<_> = actual
                        .items
                        .iter()
                        .filter(|item| (0x1c000..0x20000).contains(&item.sequence))
                        .cloned()
                        .collect();
                    assert_eq!(
                        actual_detail, expected_items,
                        "shop subtype{subtype} {mode:?} closing{closing} clock{clock}: detail squeezed twice or omitted"
                    );
                    for expected in expected_images {
                        assert_eq!(
                            actual.images.iter().find(|image| image.key == expected.key),
                            Some(&expected),
                            "shop source text/picture pixels differ"
                        );
                    }
                    assert!(
                        !actual
                            .diagnostics
                            .iter()
                            .any(|note| note.contains("detail-not-drawn")
                                || note.contains("glyph-missing")),
                        "{:?}",
                        actual.diagnostics
                    );
                    // The description card opens over the shop list: every
                    // detail quad submits after (in front of) every list quad.
                    let order = |item: &lycoris_render::overlay::OverlayItem| {
                        item.helper_priority.unwrap_or(u32::from(item.priority))
                    };
                    let list_front = actual
                        .items
                        .iter()
                        .filter(|item| !(0x1c000..0x20000).contains(&item.sequence))
                        .map(order)
                        .min();
                    let detail_back = actual_detail.iter().map(order).max();
                    if let (Some(list_front), Some(detail_back)) = (list_front, detail_back) {
                        assert!(
                            detail_back < list_front,
                            "shop subtype{subtype} {mode:?}: detail priority {detail_back} is behind list {list_front}"
                        );
                    }
                    if closing && clock == 9 {
                        assert!(
                            actual_detail.is_empty(),
                            "nine-Run outgoing detail is released"
                        );
                    } else {
                        assert!(
                            !actual_detail.is_empty(),
                            "native source description remains drawable"
                        );
                    }
                    assert_eq!(window.cursor, 0);
                    assert_eq!(window.quantity, 1);
                    assert!(
                        window.take_action().is_none(),
                        "detail press cannot transact"
                    );
                    window.run(1., None);
                    comparisons += 1;
                }
            }
        }
    }
    assert_eq!(comparisons, 80);
    Ok(())
}

#[test]
fn actual_usa_tekton_shop_transitions_reuse_source_pixels_and_moving_atlases() -> io::Result<()> {
    use lycoris_engine::message::{
        item_select_window::{ItemSelectRow, ItemSelectWindow},
        window::{WindowParam, message},
    };
    use lycoris_render::{font_glyphs::MessageFont, view::DisplayMode};
    use std::{sync::Arc, time::Instant};
    let Some(path) = super::tests::game_source_path() else {
        return Ok(());
    };
    let Some(font_path) = std::env::var_os("LYCORIS_TEST_TEKTON_FONT") else {
        return Ok(());
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let font = Font::load(
        source.as_ref(),
        lycoris_core::GameBuild::Usa,
        &Default::default(),
    )?;
    let mut art = assets(font);
    art.item_card = Some(crate::item_window_draw::CampCardPage::load(
        source.as_ref(),
        art.build,
    )?);
    let preparation = Instant::now();
    art.attach_message_font(&MessageFontRequest {
        mode: MessageFont::TektonPro,
        path: Some(font_path.into()),
        ..Default::default()
    });
    assert_eq!(
        art.message_font,
        MessageFont::TektonPro,
        "{}",
        art.message_font_status
    );
    eprintln!(
        "Shop selected font assets prepared before entry in {:.3}ms; {}",
        preparation.elapsed().as_secs_f64() * 1000.,
        art.glyph_font.as_ref().unwrap().lock().unwrap().summary()
    );
    let render = |window: &ItemSelectWindow| {
        let mut snapshot = closed(PageStyle::default());
        snapshot.windows.item_select = Some(window.publish());
        compose_presented(
            &art,
            &snapshot,
            None,
            None,
            &[None; 3],
            DisplayMode::SixteenNine,
        )
    };
    for subtype in [8, 9] {
        let mut window = ItemSelectWindow::default();
        window.set_parameter(Some(&WindowParam::ItemSelect {
            character_a: 264,
            character_b: 1,
            field_08: subtype,
            field_09: 0,
        }));
        window.set_session(
            &[ItemSelectRow {
                item: 1,
                count: 5,
                source_slot: 0,
                maximum_quantity: 5,
                kind: 7,
                price: 50,
                owned: 2,
                owned_marker: false,
                enabled: true,
            }],
            1000,
        );
        window.send(message::OPEN);
        window.send(11);
        let mut previous: Option<Vec<OverlayImage>> = None;
        let (mut cold_times, mut warm_times) = (Vec::new(), Vec::new());
        let (mut source_reused, mut moving_atlases) = (0, 0);
        for _ in 0..12 {
            // Same retained glyph cache in both measurements: only the
            // immutable source texture retention differs between paths.
            art.item_card.as_ref().unwrap().texture_cache.clear();
            let started = Instant::now();
            let cold = render(&window)?;
            cold_times.push(started.elapsed().as_secs_f64() * 1000.);
            let started = Instant::now();
            let warm = render(&window)?;
            warm_times.push(started.elapsed().as_secs_f64() * 1000.);
            assert_eq!(cold.items, warm.items);
            assert_eq!(cold.images, warm.images);
            assert_eq!(cold.diagnostics, warm.diagnostics);
            for (first, image) in cold.images.iter().zip(&warm.images) {
                if image.sdf.is_none() && image.key.id < PAGE_FIRST_KEY + 0x0040_0000 {
                    assert!(
                        Arc::ptr_eq(&first.pixels, &image.pixels),
                        "shop source page rebuilt {:#x}",
                        image.key.id
                    );
                    source_reused += 1;
                } else if image.sdf.is_some()
                    && let Some(first) = previous
                        .as_ref()
                        .and_then(|images| images.iter().find(|first| first.key == image.key))
                {
                    assert!(
                        Arc::ptr_eq(&first.pixels, &image.pixels),
                        "moving Tekton shop atlas rebuilt {:#x}",
                        image.key.id
                    );
                    moving_atlases += 1;
                }
            }
            previous = Some(warm.images);
            window.run(1., None);
        }
        assert!(source_reused > 0 && moving_atlases > 0);
        cold_times.sort_by(f64::total_cmp);
        warm_times.sort_by(f64::total_cmp);
        eprintln!(
            "Shop transition subtype{subtype}: {source_reused} source page buffers and {moving_atlases} moving Tekton atlases reused; source-page uncached median {:.3}ms p95 {:.3}ms; cached median {:.3}ms p95 {:.3}ms (12 frames)",
            cold_times[6], cold_times[11], warm_times[6], warm_times[11]
        );
    }
    Ok(())
}

#[test]
fn actual_usa_selected_tekton_font_prepares_first_menu_without_changing_pixels() -> io::Result<()> {
    use lycoris_engine::message::{
        item_select_window::{ItemSelectRow, ItemSelectWindow},
        window::{WindowParam, message},
    };
    use lycoris_render::{
        font_glyphs::{GlyphFont, MessageFont},
        view::DisplayMode,
    };
    use std::{sync::Mutex, time::Instant};
    let Some(path) = super::tests::game_source_path() else {
        return Ok(());
    };
    let Some(font_path) = std::env::var_os("LYCORIS_TEST_TEKTON_FONT") else {
        return Ok(());
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let font = Font::load(
        source.as_ref(),
        lycoris_core::GameBuild::Usa,
        &Default::default(),
    )?;
    let mut prepared = assets(font.clone());
    prepared.item_card = Some(crate::item_window_draw::CampCardPage::load(
        source.as_ref(),
        prepared.build,
    )?);
    let mut window = ItemSelectWindow::default();
    window.set_parameter(Some(&WindowParam::ItemSelect {
        character_a: 264,
        character_b: 1,
        field_08: 8,
        field_09: 0,
    }));
    window.set_session(
        &[ItemSelectRow {
            item: 1,
            count: 5,
            source_slot: 0,
            maximum_quantity: 5,
            kind: 7,
            price: 50,
            owned: 2,
            owned_marker: false,
            enabled: true,
        }],
        1000,
    );
    window.send(message::OPEN);
    window.send(11);
    let mut snapshot = closed(PageStyle::default());
    snapshot.windows.item_select = Some(window.publish());
    let render = |art: &OverlayAssets| {
        compose_presented(
            art,
            &snapshot,
            None,
            None,
            &[None; 3],
            DisplayMode::SixteenNine,
        )
    };
    let native = render(&prepared)?;
    let started = Instant::now();
    prepared.attach_message_font(&MessageFontRequest {
        mode: MessageFont::TektonPro,
        path: Some(font_path.clone().into()),
        ..Default::default()
    });
    let preparation_ms = started.elapsed().as_secs_f64() * 1000.;
    assert_eq!(
        prepared.message_font,
        MessageFont::TektonPro,
        "{}",
        prepared.message_font_status
    );
    let mut original = assets(font);
    original.item_card = Some(crate::item_window_draw::CampCardPage::load(
        source.as_ref(),
        original.build,
    )?);
    original.message_font = prepared.message_font;
    original.message_font_cut = prepared.message_font_cut;
    original.cell_scale = prepared.cell_scale;
    original.cell_format = prepared.cell_format;
    original.glyph_font = Some(Mutex::new(GlyphFont::load(
        std::path::Path::new(&font_path),
        prepared.message_font_cut,
    )?));
    let started = Instant::now();
    let cold = render(&original)?;
    let original_ms = started.elapsed().as_secs_f64() * 1000.;
    prepared.item_card.as_ref().unwrap().texture_cache.clear();
    let started = Instant::now();
    let first = render(&prepared)?;
    let first_ms = started.elapsed().as_secs_f64() * 1000.;
    assert_eq!(
        first.items, cold.items,
        "prepared first menu changes glyph geometry"
    );
    assert_eq!(
        first.images, cold.images,
        "prepared first menu changes source/SDF pixels"
    );
    assert!(first.images.iter().any(|image| image.sdf.is_some()));
    assert!(
        !first
            .diagnostics
            .iter()
            .any(|note| note.contains("glyph-missing"))
    );
    eprintln!(
        "Selected Tekton first shop entry: font asset preparation {preparation_ms:.3}ms; original cold glyph composition {original_ms:.3}ms; prepared first composition {first_ms:.3}ms; {}",
        prepared
            .glyph_font
            .as_ref()
            .unwrap()
            .lock()
            .unwrap()
            .summary()
    );

    prepared.attach_message_font(&MessageFontRequest::default());
    assert_eq!(prepared.message_font, MessageFont::GameGlyphs);
    assert!(prepared.glyph_font.is_none());
    let restored_native = render(&prepared)?;
    assert_eq!(restored_native.items, native.items);
    assert_eq!(
        restored_native.images, native.images,
        "game-glyphs changed after optional preparation"
    );
    Ok(())
}

#[test]
fn original_usa_camp_tekton_parent_and_transition_fit_the_existing_texture_budget() -> io::Result<()>
{
    use crate::lycostate::research_state::{open_source_state, replay_source_step};
    use lycoris_render::{font_glyphs::MessageFont, view::DisplayMode};
    use std::{
        collections::{BTreeMap, BTreeSet},
        path::Path,
        time::Instant,
    };
    let Some(source) = super::tests::game_source_path() else {
        return Ok(());
    };
    let Some(font_path) = std::env::var_os("LYCORIS_TEST_TEKTON_FONT") else {
        return Ok(());
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("repository root");
    let input = root.join("references/playtest3/playtests/sessions/session-1790995179428-3184-0/captures/capture-0003-manual.lycostate");
    if !input.is_file() {
        eprintln!("skipped: original Playtest3 Camp capture required");
        return Ok(());
    }
    let before = std::fs::read(&input)?;
    let (mut session, request, target) = open_source_state(&input, &source)?;
    assert_eq!(target, 890, "original Camp input target");
    let assets = OverlayAssets::load_with_font(
        &source,
        &MessageFontRequest {
            mode: MessageFont::TektonPro,
            path: Some(font_path.into()),
            ..Default::default()
        },
    )?;
    assert_eq!(
        assets.message_font,
        MessageFont::TektonPro,
        "{}",
        assets.message_font_status
    );
    let mode = if request.widescreen {
        DisplayMode::SixteenNine
    } else {
        DisplayMode::FourThree
    };
    let ticks: BTreeSet<_> = (658..=670).chain(785..=797).chain(884..=890).collect();
    let mut checked = 0;
    let mut overlapping = 0;
    let mut maximum = 0;
    let mut maximum_tick = 0;
    while session.tick().0 < target {
        replay_source_step(&mut session, target)?;
        let tick = session.tick().0;
        if !ticks.contains(&tick) {
            continue;
        }
        let lease = session
            .latest()
            .expect("original Run publishes its snapshot");
        let snapshot = lease.snapshot();
        let menu = snapshot.camp_menu.as_ref().expect("original Camp owner");
        let personal = menu
            .personal_facts
            .as_ref()
            .expect("original personal facts");
        assert_eq!(personal.character, 1);
        assert_eq!(personal.attacks.weapon_class, 3, "original Behemoth class");
        let child = menu.status_personal.expect("original personal child");
        overlapping += usize::from(child.tec.is_some() && child.info.departing.is_some());
        let started = Instant::now();
        let raster = assets.glyph_raster();
        let mut composed = compose_presented(
            &assets,
            &snapshot.message,
            session.world().talk.runtime.page(),
            None,
            &snapshot.fade,
            mode,
        )?;
        let debug = crate::debug_text_draw::compose_debug_text(
            &assets.font,
            raster.as_ref(),
            &snapshot.debug_text,
            crate::debug_text_draw::DEBUG_TEXT_FIRST_SEQUENCE,
            mode,
        )?;
        composed.items.extend(debug.items);
        composed.images.extend(debug.images);
        #[cfg(feature = "step2-debug")]
        {
            let frame = snapshot
                .debug_menu
                .as_ref()
                .expect("original WorldTime/MapNum HUD owner");
            assert!(frame.processing.is_some());
            let (items, images) =
                crate::debug_menu::compose(&assets.font, assets.debug_font.as_ref(), frame, mode)?;
            assert!(!items.is_empty(), "original HUD contributes authored text");
            composed.items.extend(items);
            composed.images.extend(images);
            if let (Some(frame), Some(font)) = (
                snapshot.debug_free_camera.as_ref(),
                assets.debug_font.as_ref(),
            ) {
                let (items, images) = crate::debug_free_camera::compose_hud(font, frame);
                composed.items.extend(items);
                composed.images.extend(images);
            }
        }
        let page = assets.camp_menu.as_ref().expect("real Camp source");
        page.validate_required_sources(menu, snapshot.camp_presentation.as_ref())?;
        crate::camp_menu_draw::draw_full(
            &mut composed.items,
            &mut composed.images,
            page,
            assets.camp_items.as_ref(),
            menu,
            snapshot.camp_presentation.as_ref(),
            mode,
            &assets.font,
            raster.as_ref(),
            &mut composed.diagnostics,
        )?;
        crate::camp_items_draw::draw(
            &mut composed.items,
            &mut composed.images,
            assets.camp_items.as_ref().expect("real equipment source"),
            page,
            assets.item_card.as_ref(),
            menu,
            mode,
            &assets.font,
            raster.as_ref(),
            &mut composed.diagnostics,
        )?;
        assert!(
            !composed
                .diagnostics
                .iter()
                .any(|note| note.contains("unreadable")
                    || note.contains("page-missing")
                    || note.contains("not-drawn")),
            "{tick}: {:?}",
            composed.diagnostics
        );
        let used: BTreeSet<_> = composed
            .items
            .iter()
            .filter_map(|item| item.texture.map(|texture| texture.key.id))
            .collect();
        let mut published = BTreeMap::<u64, &OverlayImage>::new();
        for image in &composed.images {
            if !used.contains(&image.key.id) {
                continue;
            }
            if let Some(previous) = published.insert(image.key.id, image) {
                assert_eq!(previous, image, "shared publication conflicts at {tick}");
            }
        }
        let bytes: usize = published.values().map(|image| image.pixels.len() * 4).sum();
        assert!(
            bytes <= crate::overlay_pass::DEFAULT_TEXTURE_BUDGET,
            "{tick}: full original parent/child/HUD needs {bytes} bytes, exceeding the unchanged GPU budget"
        );
        if bytes > maximum {
            maximum = bytes;
            maximum_tick = tick;
        }
        eprintln!(
            "Original Camp Tekton tick={tick}: {} used images, {bytes} bytes, composition {:.3}ms",
            published.len(),
            started.elapsed().as_secs_f64() * 1000.
        );
        checked += 1;
    }
    assert_eq!(checked, 33);
    assert_eq!(
        overlapping, 14,
        "the original route's departing-info/list overlap must be retained"
    );
    assert_eq!(std::fs::read(&input)?, before, "original evidence changed");
    eprintln!(
        "Original Camp Tekton: all33 source frames fit existing {} byte budget; maximum {maximum} bytes at tick{maximum_tick}; {overlapping} overlapping child Runs",
        crate::overlay_pass::DEFAULT_TEXTURE_BUDGET
    );
    Ok(())
}

fn assets_with_obi(font: Font) -> io::Result<Option<OverlayAssets>> {
    let Some(path) = super::tests::game_source_path() else {
        return Ok(None);
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let resource = OverlayAssets::load_obi(source.as_ref())?;
    Ok(Some(OverlayAssets {
        obi: Some(resource),
        ..assets(font)
    }))
}

fn assets_with_window_frame(font: Font) -> io::Result<Option<OverlayAssets>> {
    let Some(path) = super::tests::game_source_path() else {
        return Ok(None);
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let resource = WindowFramePage::load(source.as_ref())?;
    Ok(Some(OverlayAssets {
        window_frame: Some(resource),
        ..assets(font)
    }))
}

#[test]
fn the_widescreen_squeeze_reaches_the_window_frame() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let Some(assets) = assets_with_window_frame(font)? else {
        return Ok(());
    };
    let style = PageStyle {
        colour: 0x805F_696A,
        shadow: 0,
        dimensions: Dimensions::DIALOGUE_2005,
        speed: 0,
        font_page: 1,
    };
    let mut window = lycoris_engine::message::window::MessageBoxWindow::new(
        lycoris_engine::message::window::MessageBoxParam::defaults(),
    );
    window.send(lycoris_engine::message::window::message::OPEN);
    let mut se = Vec::new();
    for _ in 0..24 {
        window.run(1.0, None, &mut se);
    }
    let mut snapshot = closed(style);
    snapshot.windows.message_box = Some(window.publish());
    let fade = [None, None, None];
    let narrow = compose_presented(
        &assets,
        &snapshot,
        None,
        None,
        &fade,
        lycoris_render::view::DisplayMode::FourThree,
    )?;
    let wide = compose_presented(
        &assets,
        &snapshot,
        None,
        None,
        &fade,
        lycoris_render::view::DisplayMode::SixteenNine,
    )?;
    assert!(
        narrow.window_frame_quads > 0,
        "the frame drew nothing to compare"
    );
    assert_eq!(narrow.window_frame_quads, wide.window_frame_quads);
    let scale =
        f64::from(lycoris_render::view::DisplayMode::SixteenNine.overlay_horizontal_scale());
    assert!((scale - 1.0).abs() > f64::EPSILON, "16:9 does squeeze");
    for (narrow, wide) in narrow.items.iter().zip(&wide.items) {
        assert!(
            (wide.rect[0] - narrow.rect[0] * scale).abs() < 1e-9,
            "x {} against {} * {scale}",
            wide.rect[0],
            narrow.rect[0]
        );
        assert!((wide.rect[2] - narrow.rect[2] * scale).abs() < 1e-9);
        assert_eq!(narrow.rect[1], wide.rect[1], "y is untouched");
        assert_eq!(narrow.rect[3], wide.rect[3]);
    }
    Ok(())
}

#[test]
fn map_name_plate_receives_widescreen_projection() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let path = super::tests::game_source_path()
        .ok_or_else(|| io::Error::other("a game source is required after loading the font"))?;
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)
            .map_err(|e| io::Error::other(e.to_string()))?;
    let mut assets = assets(font);
    assets.item_card = Some(crate::item_window_draw::CampCardPage::load(
        source.as_ref(),
        lycoris_core::GameBuild::Usa,
    )?);
    let mut window = lycoris_engine::message::window_camp::MapNameWindow::default();
    window.show(754, true, true);
    for _ in 0..32 {
        window.process(1.0);
    }
    let mut snapshot = closed(PageStyle::default());
    snapshot.windows.map_name = window.snapshot();
    let narrow = compose_presented(
        &assets,
        &snapshot,
        None,
        None,
        &[None, None, None],
        lycoris_render::view::DisplayMode::FourThree,
    )?;
    let wide = compose_presented(
        &assets,
        &snapshot,
        None,
        None,
        &[None, None, None],
        lycoris_render::view::DisplayMode::SixteenNine,
    )?;
    assert_eq!(wide.item_card_quads, 1);
    let a = narrow
        .items
        .last()
        .ok_or_else(|| io::Error::other("narrow map-name plate missing"))?;
    let b = wide
        .items
        .last()
        .ok_or_else(|| io::Error::other("wide map-name plate missing"))?;
    let scale =
        f64::from(lycoris_render::view::DisplayMode::SixteenNine.overlay_horizontal_scale());
    assert_eq!(
        b.rect,
        [a.rect[0] * scale, a.rect[1], a.rect[2] * scale, a.rect[3]]
    );
    assert!(
        b.rect[0] + b.rect[2] < 320.0,
        "native right edge remains on screen"
    );
    Ok(())
}

fn closed(style: PageStyle) -> lycoris_engine::message::MessageSnapshot {
    lycoris_engine::message::MessageSnapshot {
        tick: 0,
        file_slot: -1,
        packet: 0,
        text_slot: -1,
        page: None,
        revealed: 0,
        total: 0,
        signal: 0,
        wait_remaining: 0.0,
        wait_flags: 0,
        skip_lock: 0,
        waiting: false,
        cursor: None,
        speaker: None,
        style,
        portraits: Vec::new(),
        camera_side: Vec::new(),
        name_window: None,
        box_extent: [0, 0],
        ended: false,
        obi: lycoris_engine::message::ObiState::default(),
        windows: lycoris_engine::message::window::WindowsSnapshot::default(),
        balloon: Default::default(),
        balloon_options: Vec::new(),
        bustup: Default::default(),
    }
}

fn raised(style: PageStyle, ramp: f32) -> lycoris_engine::message::MessageSnapshot {
    let mut snapshot = closed(style);
    let mut obi = lycoris_engine::message::ObiWindow::default();
    obi.start();
    obi.send(lycoris_engine::message::obi::message::RAISE);
    obi.send(lycoris_engine::message::obi::message::SET_HEIGHT);
    let mut published = obi.publish();
    published.ramp = ramp;
    published.state = if ramp >= lycoris_engine::message::OBI_RAMP_FULL {
        lycoris_engine::message::obi::state::UP
    } else {
        lycoris_engine::message::obi::state::RAISING
    };
    snapshot.obi = published;
    snapshot
}

#[test]
fn the_band_is_one_fourteenth_of_the_picture_at_full_raise() {
    use lycoris_render::overlay as ov;
    let full = ov::obi_band_rows(8.0);
    assert!((full - 32.0 * 13.0 / 14.0).abs() < 1e-9, "{full}");
    assert!((full - 29.714_285_714_285_715).abs() < 1e-9, "{full}");
    assert_eq!(ov::obi_band_rows(0.0), 0.0);
    // 8 of the 40 units of travel are spent outside the window.
    assert_eq!(ov::obi_band_rows(1.0), 0.0);
    assert!(ov::obi_band_rows(1.6) < 1e-6, "1.6 of 8 is the sill");
    assert!((ov::obi_band_rows(4.0) - 12.0 * 13.0 / 14.0).abs() < 1e-9);
    assert!((ov::obi_band_rows(6.0) - 22.0 * 13.0 / 14.0).abs() < 1e-9);
    // The band in the console's own 224-line field.
    let lines = full * 224.0 / f64::from(ov::AA_SIZE[1]);
    assert!((lines - 16.0).abs() < 1e-9, "{lines}");
    // Plane units are the same band through the 480/416 plane mapping, and
    // one fourteenth of the plane.
    let plane = ov::obi_band_plane_height(8.0);
    assert!(
        (plane - f64::from(ov::PLANE_HEIGHT) / 14.0).abs() < 1e-9,
        "{plane}"
    );
}

/// A raised obi composites the **package's own four quads** under every
/// engine producer, with no window open and no assets beyond the font and
/// the obi package.
#[test]
fn a_raised_obi_composites_the_package_quads_with_no_dialogue_window() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let Some(assets) = assets_with_obi(font)? else {
        return Ok(());
    };
    let style = PageStyle {
        colour: 0x8080_8080,
        shadow: 0,
        dimensions: Dimensions::DIALOGUE_2005,
        speed: 0,
        font_page: 1,
    };
    let snapshot = raised(style, lycoris_engine::message::OBI_RAMP_FULL);
    let out = compose_presented(
        &assets,
        &snapshot,
        None,
        None,
        &[None; 3],
        lycoris_render::view::DisplayMode::FourThree,
    )?;
    assert!(!out.window_open, "the band is a window, not a dialogue");
    assert!(out.obi_mesh, "the package was read, so the mesh is drawn");
    // Two bars of two quads each.
    assert_eq!(out.obi_bands, 4);
    assert_eq!(out.items.len(), 4);
    // The material is published once for the pass to sample.
    assert_eq!(out.images.len(), 1);
    assert_eq!(out.images[0].key, OBI_TEXTURE_KEY);
    assert_eq!(out.images[0].dimensions, [256, 128]);
    let height = lycoris_render::overlay::obi_band_plane_height(8.0);
    let half = f64::from(lycoris_render::overlay::PLANE_HEIGHT) / 2.0;
    let half_width = f64::from(lycoris_render::overlay::PLANE_WIDTH) / 2.0;
    let mut top = f64::MIN;
    let mut bottom = f64::MAX;
    for item in &out.items {
        assert_eq!(item.kind, overlay::OverlayKind::ObiBand);
        assert_eq!(item.priority, overlay::priority::OBI_BAND);
        assert_eq!(item.space, overlay::Space::Plane);
        // Every quad is half the bar and the pair overhangs the plane, so
        // the band is full width whatever the presentation aspect.
        assert!(item.rect[2] >= half_width, "{:?}", item.rect);
        // MODULATE against the package's own material.
        assert_eq!(item.scale, overlay::ColourScale::Modulate128);
        assert!(
            item.texture
                .is_some_and(|texture| texture.key == OBI_TEXTURE_KEY)
        );
        // It is a gradient, not a fill: exactly two of the four corners are
        // black and two are the material's full value.
        assert!(!item.flat(), "the console's band is not a flat fill");
        let mut sorted = item.corners;
        sorted.sort_unstable();
        assert_eq!(sorted, [0x8000_0000, 0x8000_0000, 0x8080_8080, 0x8080_8080]);
        if item.rect[1] < 0.0 {
            top = top.max(item.rect[1] + item.rect[3]);
        } else {
            bottom = bottom.min(item.rect[1]);
        }
    }
    // Both bands reach exactly `obi_band_plane_height` into the picture.
    assert!((top + half - height).abs() < 1e-3, "top {top}");
    assert!((half - bottom - height).abs() < 1e-3, "bottom {bottom}");
    Ok(())
}

/// Without the package the band is the named stand-in, and the picture says
/// which handler it stood in for.
#[test]
fn an_unreadable_package_falls_back_to_the_named_stand_in() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let style = PageStyle {
        colour: 0x8080_8080,
        shadow: 0,
        dimensions: Dimensions::DIALOGUE_2005,
        speed: 0,
        font_page: 1,
    };
    let snapshot = raised(style, lycoris_engine::message::OBI_RAMP_FULL);
    let out = compose_presented(
        &assets(font),
        &snapshot,
        None,
        None,
        &[None; 3],
        lycoris_render::view::DisplayMode::FourThree,
    )?;
    assert!(!out.obi_mesh);
    assert_eq!(out.obi_bands, 2, "two flat rectangles, not four quads");
    assert!(out.images.is_empty());
    let height = lycoris_render::overlay::obi_band_plane_height(8.0);
    let half = f64::from(lycoris_render::overlay::PLANE_HEIGHT) / 2.0;
    let width = f64::from(lycoris_render::overlay::PLANE_WIDTH);
    for item in &out.items {
        assert_eq!(item.kind, overlay::OverlayKind::ObiBand);
        assert_eq!(item.rect[0], -width / 2.0);
        assert_eq!(item.rect[2], width);
        assert!((item.rect[3] - height).abs() < 1e-9);
        assert_eq!(item.corners, [OBI_BAND_COLOUR; 4]);
        assert!(item.flat(), "the stand-in is a fill and says so");
        assert!(
            item.note
                .is_some_and(|note| note.contains("flat rectangle"))
        );
    }
    assert_eq!(out.items[0].rect[1], -half);
    assert!((out.items[1].rect[1] - (half - height)).abs() < 1e-9);
    assert!(
        out.diagnostics
            .iter()
            .any(|line| line.contains("overlay.obi-package-absent")
                && line.contains("two flat rectangles"))
    );
    Ok(())
}

#[test]
fn the_band_is_submitted_under_the_fades_and_the_dialogue() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let Some(assets) = assets_with_obi(font)? else {
        return Ok(());
    };
    let style = PageStyle {
        colour: 0x8080_8080,
        shadow: 0,
        dimensions: Dimensions::DIALOGUE_2005,
        speed: 0,
        font_page: 1,
    };
    let snapshot = raised(style, lycoris_engine::message::OBI_RAMP_FULL);
    let out = compose_presented(
        &assets,
        &snapshot,
        None,
        None,
        &[Some([0x4000_0000; 4]), None, None],
        lycoris_render::view::DisplayMode::FourThree,
    )?;
    assert_eq!(out.obi_bands, 4);
    assert_eq!(out.fades, 1);
    let priorities: Vec<u16> = out.items.iter().map(|item| item.priority).collect();
    assert_eq!(
        priorities,
        vec![
            overlay::priority::OBI_BAND,
            overlay::priority::OBI_BAND,
            overlay::priority::OBI_BAND,
            overlay::priority::OBI_BAND,
            overlay::priority::COLOUR_FADE
        ]
    );
    Ok(())
}

#[test]
fn the_widescreen_squeeze_does_not_narrow_the_band() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let Some(assets) = assets_with_obi(font)? else {
        return Ok(());
    };
    let style = PageStyle {
        colour: 0x8080_8080,
        shadow: 0,
        dimensions: Dimensions::DIALOGUE_2005,
        speed: 0,
        font_page: 1,
    };
    let snapshot = raised(style, lycoris_engine::message::OBI_RAMP_FULL);
    let four_three = compose_presented(
        &assets,
        &snapshot,
        None,
        None,
        &[None; 3],
        lycoris_render::view::DisplayMode::FourThree,
    )?;
    let wide = compose_presented(
        &assets,
        &snapshot,
        None,
        None,
        &[None; 3],
        lycoris_render::view::DisplayMode::SixteenNine,
    )?;
    assert_eq!(four_three.items.len(), wide.items.len());
    for (narrow, wide) in four_three.items.iter().zip(&wide.items) {
        assert_eq!(narrow.rect, wide.rect);
    }
    Ok(())
}

/// A band still inside the bars' own travel draws nothing and says so, and
/// a lowered one is silent.
#[test]
fn a_band_below_the_camera_window_draws_nothing_and_names_itself() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let Some(assets) = assets_with_obi(font)? else {
        return Ok(());
    };
    let style = PageStyle {
        colour: 0x8080_8080,
        shadow: 0,
        dimensions: Dimensions::DIALOGUE_2005,
        speed: 0,
        font_page: 1,
    };
    let early = compose_presented(
        &assets,
        &raised(style, 1.0),
        None,
        None,
        &[None; 3],
        lycoris_render::view::DisplayMode::FourThree,
    )?;
    assert_eq!(early.obi_bands, 0);
    assert!(early.items.is_empty());
    assert!(
        early
            .diagnostics
            .iter()
            .any(|line| line.contains("overlay.obi-below-window"))
    );
    let down = compose_presented(
        &assets,
        &closed(style),
        None,
        None,
        &[None; 3],
        lycoris_render::view::DisplayMode::FourThree,
    )?;
    assert_eq!(down.obi_bands, 0);
    assert!(down.diagnostics.is_empty());
    Ok(())
}

#[test]
fn a_closed_window_still_composites_every_published_fade() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let style = PageStyle {
        colour: 0x8080_8080,
        shadow: 0,
        dimensions: Dimensions::DIALOGUE_2005,
        speed: 0,
        font_page: 1,
    };
    let snapshot = closed(style);
    let out = compose_presented(
        &assets(font),
        &snapshot,
        None,
        None,
        &[Some([0x4000_0000; 4]), None, Some([0x2010_0000; 4])],
        lycoris_render::view::DisplayMode::FourThree,
    )?;
    assert!(!out.window_open);
    assert_eq!(out.fades, 2, "two slots published a ColorFade frame");
    assert_eq!(out.items.len(), 2, "and nothing else is drawn");
    assert!(out.glyphs == 0 && out.images.is_empty());
    assert!(
        out.items
            .iter()
            .all(|item| item.priority == overlay::priority::COLOUR_FADE)
    );
    Ok(())
}

#[test]
fn an_open_window_draws_its_page_under_the_plate_and_over_the_fade() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let stream: Vec<u8> = vec![
        0x04, 0x20, 0xb2, 0xff, 0xbe, 0x00, 0x6c, 0x00, 0x7d, 0x00, 0x7f, 0x00, 0x87, 0x00,
    ];
    let tokens = walk_tokens(&stream, 0, MAX_TOKENS)?;
    let style = PageStyle {
        colour: 0x805F_696A,
        shadow: 0,
        dimensions: Dimensions::DIALOGUE_2005,
        speed: 0,
        font_page: 1,
    };
    let page = lycoris_engine::message::layout::layout_page(
        &tokens,
        style,
        [0, 0],
        &SpacingTable::new(&font),
    );
    let mut snapshot = closed(style);
    snapshot.file_slot = 2;
    snapshot.packet = 3;
    snapshot.text_slot = 2;
    snapshot.page = Some(0);
    snapshot.revealed = page.drawn;
    snapshot.total = page.drawn;
    snapshot.name_window = Some(NameWindow {
        mode: 1,
        window: 6,
        y: 118,
        message: 0,
        speaker: Some(0),
        name: None,
    });
    let overlay = assets(font);
    let out = compose_presented(
        &overlay,
        &snapshot,
        Some(&page),
        None,
        &[Some([0x4000_0000; 4]), None, None],
        lycoris_render::view::DisplayMode::FourThree,
    )?;
    assert!(out.window_open);
    assert_eq!(out.fades, 1);
    assert_eq!(out.glyphs, page.drawn, "every revealed glyph became a quad");
    assert_eq!(out.items.len(), out.glyphs + out.fades);
    // Submission order: descending priority, so the dialogue text is above
    // the fade and the fade is last in the list.
    let priorities: Vec<u16> = out.items.iter().map(|item| item.priority).collect();
    assert!(priorities.windows(2).all(|pair| pair[0] >= pair[1]));
    assert_eq!(
        priorities.last().copied(),
        Some(overlay::priority::COLOUR_FADE)
    );
    assert!(!out.images.is_empty(), "the glyph atlas is published");
    // No roster name is available here, so the plate's own text is absent
    // and the plate page is named rather than substituted.
    assert!(
        out.diagnostics
            .iter()
            .any(|line| line.contains("name-plate-background-page-unresolved")),
        "{:?}",
        out.diagnostics
    );
    // The command's copy of the speaker's live personal+0x2C is the plate
    // text (Rachel after ForConeria's switch), without any roster lookup.
    let mut rachel = [0; 16];
    for (target, code) in rachel
        .iter_mut()
        .zip([0x7182, 0x8182, 0x8382, 0x8882, 0x8582, 0x8c82])
    {
        *target = overlay.font.glyph_for_shift_jis(code).unwrap();
    }
    snapshot.name_window.as_mut().unwrap().name = Some(rachel);
    let out = compose_presented(
        &overlay,
        &snapshot,
        Some(&page),
        None,
        &[Some([0x4000_0000; 4]), None, None],
        lycoris_render::view::DisplayMode::FourThree,
    )?;
    assert_eq!(
        out.glyphs,
        page.drawn + 6,
        "the six-glyph live name is drawn"
    );
    Ok(())
}

#[test]
fn widescreen_squeezes_the_message_and_leaves_the_fade_alone() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let stream: Vec<u8> = vec![0x04, 0x20, 0xb2, 0xff, 0xbe, 0x00, 0x6c, 0x00];
    let tokens = walk_tokens(&stream, 0, MAX_TOKENS)?;
    let style = PageStyle {
        colour: 0x805F_696A,
        shadow: 0,
        dimensions: Dimensions::DIALOGUE_2005,
        speed: 0,
        font_page: 1,
    };
    let page = lycoris_engine::message::layout::layout_page(
        &tokens,
        style,
        [0, 0],
        &SpacingTable::new(&font),
    );
    let mut snapshot = closed(style);
    snapshot.file_slot = 2;
    snapshot.revealed = page.drawn;
    snapshot.total = page.drawn;
    let assets = assets(font);
    let fade = [Some([0x4000_0000; 4]), None, None];
    let narrow = compose_presented(
        &assets,
        &snapshot,
        Some(&page),
        None,
        &fade,
        lycoris_render::view::DisplayMode::FourThree,
    )?;
    let wide = compose_presented(
        &assets,
        &snapshot,
        Some(&page),
        None,
        &fade,
        lycoris_render::view::DisplayMode::SixteenNine,
    )?;
    let scale =
        f64::from(lycoris_render::view::DisplayMode::SixteenNine.overlay_horizontal_scale());
    assert!((scale - 1.0).abs() > f64::EPSILON, "16:9 does squeeze");
    for (narrow, wide) in narrow.items.iter().zip(&wide.items) {
        if narrow.priority == overlay::priority::COLOUR_FADE {
            assert_eq!(narrow.rect, wide.rect, "fade reads no config bit");
        } else {
            assert!((wide.rect[0] - narrow.rect[0] * scale).abs() < 1e-9);
            assert!((wide.rect[2] - narrow.rect[2] * scale).abs() < 1e-9);
            assert_eq!(narrow.rect[1], wide.rect[1], "y is untouched");
        }
    }
    Ok(())
}

/// The savestate the coordinator identifies as TalkPacket 3, Adele's
/// "Jack Russell!" — extracted beside the other console-comparison inputs.
fn savestate_five() -> io::Result<Option<Vec<u8>>> {
    super::tests::state_five()
}

fn published_from_live(
    memory: &[u8],
    font: &Font,
) -> io::Result<Option<(lycoris_engine::message::MessageSnapshot, LaidPage, Vec<u16>)>> {
    use lycoris_engine::message::live::LiveLimits;
    let image = EeMemory::new(memory)?;
    let state = LiveMessageState::read(&image, &LiveLimits::default())?;
    let (Some(talk), Some(rmf)) = (state.talk, state.rmf.as_ref()) else {
        return Ok(None);
    };
    let Some(data) = state
        .drawing_slots()
        .find(|data| data.cursor != 0 && data.owner == talk.address)
    else {
        return Ok(None);
    };
    let index = usize::try_from(talk.packet).map_err(io::Error::other)?;
    let Some(bytes) = rmf.packet(index) else {
        return Ok(None);
    };
    let style = PageStyle {
        colour: data.colour,
        shadow: data.shadow,
        dimensions: Dimensions {
            width: data.dimensions[0],
            height: data.dimensions[1],
        },
        speed: u32::from(data.speed),
        font_page: data.font_page,
    };
    let packet = MessagePacket::parse(index, bytes, style, MAX_TOKENS)?;
    let cursor = state.cursor_offset(data);
    let page_index = match cursor {
        Some(cursor) => packet
            .pages
            .iter()
            .rposition(|page| page.offset < cursor)
            .unwrap_or(0),
        None => 0,
    };
    let origin = [i32::from(data.origin[0]), i32::from(data.origin[1])];
    let Some(page) = packet.layout(page_index, origin, &SpacingTable::new(font)) else {
        return Ok(None);
    };
    let revealed = match packet.pages.get(page_index) {
        Some(spec) => revealed_before(
            packet.tokens.get(spec.tokens.clone()).unwrap_or_default(),
            cursor,
        ),
        None => page.drawn,
    };
    let spec = packet.pages.get(page_index);
    let character = spec
        .and_then(|spec| spec.records.speaker_selector)
        .and_then(|selector| packet.speaker(selector))
        .map(|(_, entry)| u32::from(entry.character));
    let name = character
        .and_then(|character| lycoris_engine::message::live::roster_name(&image, character))
        .unwrap_or_default();
    let name_window = state
        .name_windows
        .iter()
        .find(|window| window.drawing())
        .and_then(|window| {
            spec.and_then(|spec| spec.records.name_mode).map(|mode| {
                lycoris_engine::message::NameWindow {
                    mode,
                    window: 0,
                    // `compose` uses the primitive's own `+0x180` where the
                    // page's `0E 4E` record and it disagree; the published
                    // path has only the primitive-free half, so the same
                    // value is taken here and the difference is the one the
                    // test names.
                    y: i16::try_from(window.position[1]).unwrap_or_default(),
                    message: 0,
                    speaker: None,
                    name: None,
                }
            })
        });
    let snapshot = lycoris_engine::message::MessageSnapshot {
        tick: 0,
        file_slot: talk.file_slot,
        packet: u16::try_from(talk.packet).unwrap_or_default(),
        text_slot: talk.text_slot,
        page: Some(page_index),
        revealed,
        total: page.drawn,
        signal: talk.signal,
        wait_remaining: talk.wait_remaining,
        wait_flags: talk.wait_flags,
        skip_lock: talk.skip_lock,
        waiting: talk.wait_remaining > 0.0,
        cursor: None,
        speaker: None,
        style,
        portraits: Vec::new(),
        camera_side: Vec::new(),
        name_window,
        box_extent: page.extent,
        ended: false,

        obi: lycoris_engine::message::ObiState::default(),
        windows: lycoris_engine::message::window::WindowsSnapshot::default(),
        balloon: Default::default(),
        balloon_options: Vec::new(),
        bustup: Default::default(),
    };
    Ok(Some((snapshot, page, name)))
}

#[test]
fn savestate_5_publishes_the_dialogue_quads_it_recorded() -> io::Result<()> {
    let (Some(font), Some(memory)) = (usa_font()?, savestate_five()?) else {
        return Ok(());
    };
    let placement = overlay::Placement::draw_target([576, 416])?;
    let recorded = compose(&memory, &font, &placement, [0, 0], FIRST_MESSAGE_SEQUENCE)?;
    let Some((snapshot, page, name)) = published_from_live(&memory, &font)? else {
        println!("skipped: savestate 5 carries no live drawing slot");
        return Ok(());
    };
    let published = compose_published(
        &snapshot,
        Some(&page),
        &PublishedNamePlate {
            name: &name,
            simple_packet: None,
            local_tiles: None,
            mirrored: false,
            texture: None,
        },
        None,
        None,
        &font,
        ATLAS_FIRST_KEY,
        FIRST_MESSAGE_SEQUENCE,
        None,
    )?;
    let dialogue =
        |overlay: &LiveMessageOverlay| -> Vec<([f64; 4], [u32; 4], Option<overlay::TextureRef>)> {
            overlay
                .items
                .iter()
                // `TALK_CURSOR` shares the dialogue line's priority 50, and
                // the recorded path evaluates the cursor's PAF sequence while
                // the published path names it — so the comparison is over the
                // **glyph** cells, which is the run this test is about.
                .filter(|item| {
                    item.priority == overlay::priority::DIALOGUE_TEXT
                        && item.kind == overlay::OverlayKind::Glyph
                })
                .map(|item| (item.rect, item.corners, item.texture))
                .collect()
        };
    let (before, after) = (dialogue(&recorded), dialogue(&published));
    assert!(
        !before.is_empty(),
        "savestate 5 is the TalkPacket 3 state and must record a dialogue line"
    );
    assert_eq!(
        before.len(),
        after.len(),
        "the two paths reveal the same number of glyphs"
    );
    assert_eq!(
        before, after,
        "every dialogue quad's plane rectangle, corner colours and atlas window agree"
    );
    // The runs agree on what was laid out, not only on where.
    let run = |overlay: &LiveMessageOverlay| {
        overlay
            .runs
            .iter()
            .find(|run| run.priority == overlay::priority::DIALOGUE_TEXT)
            .map(|run| (run.revealed, run.total, run.text.clone(), run.quads))
    };
    assert_eq!(run(&recorded), run(&published));
    assert_eq!(
        run(&recorded).map(|(_, _, text, _)| text).as_deref(),
        Some("Jack Russell!"),
        "savestate 5 is the TalkPacket 3 state the reference README names"
    );
    // The **reported** origin is the last named difference: `compose` prints
    // `_MES_DATA+0x08`/`+0x0A`, the origin it laid the page at, while
    // `compose_published` is handed an already-laid page and the snapshot
    // carries no origin field, so its run reports the layout origin `[0, 0]`
    // it passed for the name plate. Nothing drawn depends on it — every quad
    // above already agrees — and it is asserted here so a later change that
    // made the two agree, or disagree differently, is a test failure rather
    // than a silent drift.
    let origin = |overlay: &LiveMessageOverlay| {
        overlay
            .runs
            .iter()
            .find(|run| run.priority == overlay::priority::DIALOGUE_TEXT)
            .map(|run| run.origin)
    };
    assert_eq!(origin(&recorded), Some([-78, 190]));
    assert_eq!(origin(&published), Some([0, 0]));
    Ok(())
}

#[test]
fn the_live_page_channel_answers_by_tick_and_epoch_and_stays_bounded() {
    let channel = LiveOverlayChannel::new();
    for tick in 0..(LIVE_PAGE_HISTORY as u64 + 32) {
        channel.publish(LivePage {
            epoch: 4,
            tick,
            page: None,
            name_character: Some(280),
            name_packet: None,
            local_tiles: None,
        });
    }
    assert_eq!(channel.retained(), LIVE_PAGE_HISTORY);
    let newest = LIVE_PAGE_HISTORY as u64 + 31;
    assert!(channel.page_at(4, newest).is_some());
    assert!(
        channel.page_at(5, newest).is_none(),
        "another epoch's tick is never answered"
    );
    assert!(channel.page_at(4, 0).is_none(), "the oldest was dropped");
}
