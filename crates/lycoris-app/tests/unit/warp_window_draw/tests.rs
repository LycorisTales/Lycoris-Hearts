use super::*;

use lycoris_engine::message::warp::WarpPoint;

#[test]
fn original_usa_warp_map_uses_region_pages_and_only_admitted_point_icons() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_SOURCE")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .or_else(|| std::env::var_os("LYCORIS_USA_ISO"))
        .map(std::path::PathBuf::from)
    else {
        eprintln!("skipped: set LYCORIS_GAME_SOURCE, LYCORIS_GAME_PATH or LYCORIS_USA_ISO");
        return Ok(());
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let artwork = WarpWindowPage::load(source.as_ref(), lycoris_core::GameBuild::Usa)?;
    let font = lycoris_formats::font::Font::load(
        source.as_ref(),
        lycoris_core::GameBuild::Usa,
        &Default::default(),
    )?;
    assert!(
        !artwork.names[1].is_empty(),
        "original USA world has Warp destinations"
    );
    let mut rendered_names = 0;
    for (region, names) in artwork.names.iter().enumerate() {
        for (map, asset) in names {
            let (mut items, mut images, mut notes) = (Vec::new(), Vec::new(), Vec::new());
            draw_map_camp_name(
                &mut items,
                &mut images,
                &artwork,
                region as u8,
                &asset.packet,
                asset.local_tiles.as_deref(),
                &font,
                None,
                &mut notes,
            )?;
            if items.is_empty() {
                println!(
                    "source empty Warp name region={region} map={map} packet={:02x?}",
                    asset.packet
                );
            } else {
                rendered_names += 1;
            }
        }
    }
    assert!(
        rendered_names > 0,
        "original native names must produce glyphs"
    );
    let archive = paf::read_archive(source.as_ref(), 5, MAX_PAGE_BYTES)?
        .ok_or_else(|| io::Error::other("warp PAF archive absent"))?;
    for (region, member) in MAP_MEMBERS.into_iter().enumerate() {
        assert_eq!(
            artwork.maps[region],
            archive
                .member(member, &paf::Limits::default())?
                .ok_or_else(|| io::Error::other("warp map member absent"))?,
            "internal region {region} must use native PAF member {member}"
        );
    }
    let mut state = WarpSnapshot {
        base: None,
        region: 1,
        points: Vec::new(),
        selected_index: 0,
        name: None,
        name_map: None,
        location_code: 0,
        cursor: None,
        cursor_orbit: Default::default(),
        covers: 0,
        origin_point: 0,
        navigable_mask: 0,
        animation_clock_bits: 0,
    };
    let mut plain = (Vec::new(), Vec::new(), Vec::new());
    draw(&mut plain.0, &mut plain.1, &artwork, &state, &mut plain.2)?;
    assert!(
        !plain.0.is_empty(),
        "world map has source-backed background planes"
    );

    state.covers = lycoris_engine::message::warp::world_map_covers(|_| false);
    let mut covered = (Vec::new(), Vec::new(), Vec::new());
    draw(
        &mut covered.0,
        &mut covered.1,
        &artwork,
        &state,
        &mut covered.2,
    )?;
    assert!(
        covered.0.len() > plain.0.len(),
        "flag-gated world objects draw"
    );
    state.covers = 0;
    let mut town = (Vec::new(), Vec::new(), Vec::new());
    state.region = 0;
    state.location_code = 1000;
    draw(&mut town.0, &mut town.1, &artwork, &state, &mut town.2)?;
    assert!(!town.0.is_empty());
    assert_ne!(
        plain.1, town.1,
        "town must upload its own native 29..31 pages"
    );
    state.region = 1;
    state.location_code = 0;
    state.points.push(WarpPoint {
        id: 1,
        map: 1001,
        x: -136,
        y: -130,
        radius: 8,
        kind: 1,
        bearing: 0,
        floor: 0,
        arrow: 0,
        cover: 0,
    });
    let mut admitted = (Vec::new(), Vec::new(), Vec::new());
    draw(
        &mut admitted.0,
        &mut admitted.1,
        &artwork,
        &state,
        &mut admitted.2,
    )?;
    assert!(
        admitted.0.len() > plain.0.len(),
        "an admitted record adds PAF730 and selected PAF420"
    );
    state.points.clear();
    let mut cleared = (Vec::new(), Vec::new(), Vec::new());
    draw(
        &mut cleared.0,
        &mut cleared.1,
        &artwork,
        &state,
        &mut cleared.2,
    )?;
    assert_eq!(
        cleared.0, plain.0,
        "removed point must leave no invented destination icon"
    );
    Ok(())
}

/// The engine's free-cursor clamp and snap target read these source
/// facts (`lycoris_engine::message::warp::FREE_CURSOR_EXTENT` and
/// `CampStyleWindow::place_warp_cursor_at_point`).
#[test]
fn original_usa_warp_cursor_members_match_engine_constants() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_SOURCE") else {
        return Ok(());
    };
    let source = lycoris_formats::source::open_source(
        std::path::Path::new(&path),
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let archive = paf::read_archive(source.as_ref(), 5, MAX_PAGE_BYTES)?
        .ok_or_else(|| io::Error::other("PAF5 absent"))?;
    let kods = archive.kods()?;
    let alias = |id: usize| -> io::Result<i16> {
        Ok(if kods.has_second_table {
            kods.raw(id, true)? as i16
        } else {
            0
        })
    };
    let object = |id: usize| -> io::Result<paf::Primitive> {
        archive
            .member(id, &paf::Limits::default())?
            .and_then(|member| member.evaluate(0.0, [0, 0]).primitives.first().copied())
            .ok_or_else(|| io::Error::other(format!("PAF{id} object 1 absent")))
    };
    let cursor = object(2)?;
    let extent = lycoris_engine::message::warp::FREE_CURSOR_EXTENT;
    let scale = cursor.scale.unwrap_or([1.0, 1.0]);
    let size = cursor.size.unwrap_or([0, 0]);
    assert_eq!(
        [
            (f32::from(size[0]) * scale[0]) as i32,
            (f32::from(size[1]) * scale[1]) as i32
        ],
        extent,
        "camp free cursor run clamps with the cursor sprite's (int)(size * scale)"
    );
    assert_eq!(alias(2)?, 0);
    let icon = object(730)?;
    assert_eq!(
        icon.position,
        Some([0, 0]),
        "warp icon object 1 sits on the record x/y"
    );
    assert_eq!(alias(730)?, 0);

    let artwork = WarpWindowPage::load(source.as_ref(), lycoris_core::GameBuild::Usa)?;
    let state = WarpSnapshot {
        base: None,
        region: 1,
        points: Vec::new(),
        selected_index: u8::MAX,
        name: None,
        name_map: None,
        location_code: 0,
        cursor: Some([72, -147]),
        cursor_orbit: Default::default(),
        covers: 0,
        origin_point: 0,
        navigable_mask: 0,
        animation_clock_bits: 0,
    };
    let mut drawn = (Vec::new(), Vec::new(), Vec::new());
    draw(&mut drawn.0, &mut drawn.1, &artwork, &state, &mut drawn.2)?;
    let origin = cursor.origin.unwrap_or([0, 0]);
    assert!(
        drawn
            .0
            .iter()
            .any(|item| item.rect[0] == f64::from(72 - i32::from(origin[0]))
                && item.rect[1] == f64::from(-147 - i32::from(origin[1]))
                && item.rect[2] == 42.0),
        "the cursor sprite's tip sits on the truncated cursor floats: {:?}",
        drawn.2
    );
    Ok(())
}

#[test]
fn original_usa_warp_point_animation_samples() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_SOURCE") else {
        return Ok(());
    };
    let source = lycoris_formats::source::open_source(
        std::path::Path::new(&path),
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let page = WarpWindowPage::load(source.as_ref(), lycoris_core::GameBuild::Usa)?;
    for id in [732, 734] {
        let animation = page.mark(id).unwrap();
        let mut distinct = Vec::new();
        for frame in 0..animation.duration.max(1) {
            let mut member = page.icon.clone();
            crate::item_window_draw::replay_paf_animation(&mut member, animation, f32::from(frame));
            let primitives = member.evaluate(0.0, [0, 0]).primitives;
            if distinct.last() != Some(&primitives) {
                println!(
                    "PAF{id} duration={} frame={frame} primitives={primitives:?}",
                    animation.duration
                );
                distinct.push(primitives);
            }
        }
        assert!(!distinct.is_empty());
        if id == 734 {
            assert!(
                distinct.len() > 1,
                "current-location source PAF must animate"
            );
        }
    }
    Ok(())
}
