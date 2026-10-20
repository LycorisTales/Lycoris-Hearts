use super::*;

fn rotated_corners(item: &OverlayItem) -> Option<[[f64; 2]; 4]> {
    match &item.kind {
        overlay::OverlayKind::ScriptSprite { points, .. } => {
            Some(points.map(|point| point.map(f64::from_bits)))
        }
        _ => None,
    }
}
fn rotated_bounds(item: &OverlayItem) -> Option<[f64; 2]> {
    let corners = rotated_corners(item)?;
    let span = |axis: usize| {
        let values = corners.map(|point| point[axis]);
        values.iter().copied().fold(f64::MIN, f64::max)
            - values.iter().copied().fold(f64::MAX, f64::min)
    };
    Some([span(0), span(1)])
}
fn rotated_origin(item: &OverlayItem) -> Option<[f64; 2]> {
    let corners = rotated_corners(item)?;
    let low = |axis: usize| {
        corners
            .map(|point| point[axis])
            .into_iter()
            .fold(f64::MAX, f64::min)
    };
    Some([low(0), low(1)])
}

#[test]
fn actual_native_window_friend_dictionary_assets() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_SOURCE") else {
        return Ok(());
    };
    let path = PathBuf::from(path);
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let build = lycoris_formats::build::identify(source.as_ref())?.build;
    let page = FriendDictionaryPage::load(source.as_ref(), build, path)?;
    for id in [700, 702, 704, 706, 708, 710, 712, 714, 716, 718, 726] {
        assert!(page.members.contains_key(&id), "dictionary PAF{id}");
    }
    for id in 46..=53 {
        assert!(page.packet(id).is_some(), "dictionary label{id}");
    }
    assert!(
        page.profiles.packet_count() > 900,
        "native three-fields-per-character profile RMF"
    );
    let list = page.posed(714, 9.0, false, false).unwrap();
    let exited = page.posed(714, 9.0, true, false).unwrap();
    assert_ne!(
        primitives(&list)[0].position,
        primitives(&exited)[0].position
    );
    let font = Font::load(
        source.as_ref(),
        build,
        &lycoris_formats::font::Limits::default(),
    )?;
    for (messages, packet_ids) in [
        (&page.labels, vec![46, 47, 48, 49, 50, 51, 52, 53]),
        (&page.profiles, vec![3, 4, 5]),
    ] {
        for packet_id in packet_ids {
            let bytes = messages
                .packet(packet_id)
                .expect("source dictionary packet");
            let style = camp_text_style([1.0, 1.0]);
            let packet = lycoris_engine::message::MessagePacket::parse(
                usize::from(packet_id),
                bytes,
                style,
                MAX_TOKENS,
            )?;
            let laid = packet.simple_page_with_style(
                [0, 0],
                style,
                &lycoris_engine::message::layout::SpacingTable::new(&font),
            );
            let bank = camp_text_bank();
            let slots = page_slots(&laid, laid.drawn, bank);
            let (atlases, _) = build_atlases(&font, messages.local_tiles(), &slots, KEY, None)?;
            let mut missing = Vec::new();
            text_layout::page_quads_in_bank(&laid, &atlases, laid.drawn, bank, &mut missing)?;
            assert!(
                missing.is_empty(),
                "dictionary packet {packet_id}: {missing:?}"
            );
        }
    }
    let mut window =
        lycoris_engine::message::friend_dictionary_window::FriendDictionaryWindow::default();
    window.set_rows(&[
        lycoris_engine::message::friend_dictionary_window::DictionaryRow {
            character: 1,
            state: 1,
            name_sort: 1,
            race_sort: 1,
        },
    ]);
    window.send(lycoris_engine::message::window::message::OPEN);
    window.run(1.0, None);
    window.run(9.0, None);
    let mut items = Vec::new();
    let mut images = Vec::new();
    draw_friend_dictionary(
        &mut items,
        &mut images,
        &page,
        &font,
        None,
        &window.publish(),
        &Default::default(),
        false,
        &mut Vec::new(),
    )?;
    assert!(!items.is_empty() && !images.is_empty());
    assert!(
        items
            .iter()
            .any(|item| rotated_bounds(item) == Some([256.0, 512.0])),
        "native landscape book art is turned into its portrait bounds once"
    );
    window.run(
        1.0,
        Some(lycoris_engine::message::window::WindowInput::Confirm),
    );
    assert_eq!(window.publish().outgoing_phase, Some(DictionaryPhase::List));
    items.clear();
    images.clear();
    draw_friend_dictionary(
        &mut items,
        &mut images,
        &page,
        &font,
        None,
        &window.publish(),
        &Default::default(),
        false,
        &mut Vec::new(),
    )?;
    assert!(!items.is_empty());
    Ok(())
}

#[test]
fn source_dictionary_detail_gpu_capture() -> io::Result<()> {
    use crate::overlay_pass::{COLOUR_FORMAT, OverlayDraw, OverlayPass, read_texture};
    use egui_wgpu::wgpu;
    use lycoris_engine::message::friend_dictionary_window::{
        DictionaryRow, FriendDictionaryWindow,
    };
    use lycoris_engine::message::window::{WindowInput, message};
    use lycoris_render::overlay::Placement;
    use lycoris_render::view::DisplayMode;
    let Some(path) = std::env::var_os("LYCORIS_GAME_SOURCE").map(PathBuf::from) else {
        return Ok(());
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let build = lycoris_formats::build::identify(source.as_ref())?.build;
    let page = FriendDictionaryPage::load(source.as_ref(), build, path)?;
    let font = Font::load(
        source.as_ref(),
        build,
        &lycoris_formats::font::Limits::default(),
    )?;
    // Jack first of 177 known friends, as the original's "1/177". The native
    // completion entry has sort key 0 and precedes those character rows.
    let rows: Vec<_> = (1..=177u16)
        .map(|character| DictionaryRow {
            character,
            state: 2,
            name_sort: character,
            race_sort: u32::from(character),
        })
        .collect();
    let mut window = FriendDictionaryWindow::default();
    window.set_rows(&rows);
    window.send(message::OPEN);
    window.run(1.0, None);
    window.run(9.0, None);
    assert_eq!(window.publish().rows[0].state, 0xfe);
    window.run(1.0, Some(WindowInput::Down));
    window.run(6.0, None);
    window.run(1.0, Some(WindowInput::Confirm));
    window.run(9.0, None);
    window.run(9.0, None);
    let state = window.publish();
    assert_eq!(state.phase, DictionaryPhase::Detail);
    assert_eq!(state.selected_character, Some(1));
    let mut items = Vec::new();
    let mut images = Vec::new();
    for _ in 0..200 {
        items.clear();
        images.clear();
        let mut notes = Vec::new();
        draw_friend_dictionary(
            &mut items,
            &mut images,
            &page,
            &font,
            None,
            &state,
            &Default::default(),
            true,
            &mut notes,
        )?;
        if images
            .iter()
            .any(|image| image.key.id.wrapping_sub(KEY) >> 24 == 0x10001)
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // Obj13 portrait: landscape page at +pi/2 about (-317, 286), so it
    // spans x -317..-61 and y -226..286 as the live sprite does.
    let portrait = items
        .iter()
        .find(|item| {
            item.texture
                .is_some_and(|texture| texture.key.id.wrapping_sub(KEY) >> 24 == 0x10001)
        })
        .ok_or_else(|| io::Error::other("Jack portrait did not load"))?;
    assert_eq!(rotated_bounds(portrait), Some([256.0, 512.0]));
    assert_eq!(rotated_origin(portrait), Some([-317.0, -226.0]));
    // Up/down icons: shadow (anchor - 4) and face at the anchor, from the
    // slot-1 page (identity 1), never the anchors' own sheet art.
    let icon_rects: Vec<_> = items
        .iter()
        .filter(|item| {
            item.texture
                .is_some_and(|texture| texture.key.id.wrapping_sub(KEY) >> 24 == 1)
        })
        .map(|item| item.rect)
        .collect();
    assert_eq!(icon_rects.len(), 4, "two change icons, two sprites each");
    for anchor in [[284.0, -229.0], [284.0, 206.0]] {
        assert!(
            icon_rects
                .iter()
                .any(|rect| rect[0] == anchor[0] && (rect[1] - anchor[1]).abs() <= 4.0),
            "change icon at anchor {anchor:?}: {icon_rects:?}"
        );
    }
    crate::camp_dynamic_draw::widen_plane_items(&mut items, DisplayMode::SixteenNine);
    lycoris_render::overlay::submission_order(&mut items);
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
        return Ok(());
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))
        .map_err(io::Error::other)?;
    let mut pass = OverlayPass::new(&device, &queue)?;
    let (width, height) = (1280, 720);
    let placement = Placement::draw_target([width, height])?;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("P16 Friends detail capture"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: COLOUR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let target_view = target.create_view(&Default::default());
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("P16 black backdrop"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target_view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
    }
    queue.submit([encoder.finish()]);
    pass.composite(
        &device,
        &queue,
        OverlayDraw {
            target: &target_view,
            canvas: [width, height],
            placement: &placement,
            items: &items,
            images: &images,
        },
    )?;
    let pixels = read_texture(&device, &queue, &target, width, height)?;
    if let Some(dir) = std::env::var_os("LYCORIS_P16_CAPTURE_DIR") {
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir)?;
        let file = std::fs::File::create(dir.join(format!(
            "camp-friends-detail-jack-full-{width}x{height}.png"
        )))?;
        let mut encoder = png::Encoder::new(file, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header()?.write_image_data(&pixels)?;
    }
    Ok(())
}
