use super::*;
#[test]
fn actual_usa_link_child_uses_source_art_and_name_packets() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_SOURCE") else {
        eprintln!("skipped: set LYCORIS_GAME_SOURCE for link menu artwork");
        return Ok(());
    };
    let path = std::path::PathBuf::from(path);
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let page = LinkCampPage::load(source.as_ref(), GameBuild::Usa)?;
    let textures = CampMenuPage::load(source.as_ref(), GameBuild::Usa)?;
    let cursor_page = CampCardPage::load(source.as_ref(), GameBuild::Usa)?;
    let font = Font::load(
        source.as_ref(),
        GameBuild::Usa,
        &lycoris_formats::font::Limits::default(),
    )?;
    assert_eq!(page.names.len(), 10);
    assert!(
        page.descriptions.iter().all(|words| !words.is_empty()),
        "ten native detail packets must render"
    );
    assert!(page.names.iter().all(|words| !words.is_empty()));
    assert!(
        page.labels.iter().all(|words| !words.is_empty()),
        "five native camp label packets must render"
    );
    let mut menu = CampMenu::default();
    assert!(menu.start(3));
    menu.page = lycoris_engine::world::game_mode::CampPage::Link;
    let mut link = lycoris_engine::message::window_link::LinkState::new();
    link.equipped_ids[0] = 1;
    link.tick_animation(9.0);
    menu.link = Some(link);
    let mut flags = lycoris_engine::flags::EventFlags::from_words([0; 256]);
    flags.set(1715, true); // Native slot0's eight-bit equipped ID is1.
    assert!(menu.run_native_cursor(&textures.cursor_layout, false, 1.0));
    let initial_position = menu.native_cursor.draw_position().unwrap();
    let mut initial_cursor = (Vec::new(), Vec::new(), Vec::new());
    crate::camp_cursor_draw::draw(
        &mut initial_cursor.0,
        &mut initial_cursor.1,
        &textures,
        None,
        &menu,
        None,
        view::DisplayMode::FourThree,
        &mut initial_cursor.2,
    )?;
    assert!(!initial_cursor.0.is_empty());
    let mut navi = (Vec::new(), Vec::new(), Vec::new());
    let navi_count = draw(
        &mut navi.0,
        &mut navi.1,
        &page,
        &textures,
        Some(&cursor_page),
        &menu,
        None,
        view::DisplayMode::FourThree,
        &font,
        None,
        &mut navi.2,
    )?;
    assert!(
        navi_count > 0 && !navi.1.is_empty(),
        "Navi source PAF and pages should draw"
    );
    menu.link
        .as_mut()
        .unwrap()
        .run_input(lycoris_engine::pad::UP, &mut flags)
        .unwrap();
    assert_eq!(menu.link.as_ref().unwrap().slot, 1);
    // The Link child owns the stop userdata; the common Camp cursor owns
    // the six-frame movement and paints its feather/orbit separately.
    assert!(menu.run_native_cursor(&textures.cursor_layout, false, 1.0));
    assert_eq!(menu.native_cursor.draw_position(), Some(initial_position));
    assert!(menu.native_cursor.moving());
    for _ in 0..6 {
        assert!(menu.run_native_cursor(&textures.cursor_layout, false, 1.0));
    }
    let selected_target = textures
        .cursor_layout
        .point_object(
            &menu,
            lycoris_engine::world::game_mode::CampCursorPoint::LinkNavi(1),
            false,
        )
        .unwrap()
        .target()
        .unwrap();
    assert_eq!(menu.native_cursor.draw_position(), Some(selected_target));
    assert_ne!(initial_position, selected_target);
    assert!(!menu.native_cursor.moving());
    let mut moved_cursor = (Vec::new(), Vec::new(), Vec::new());
    crate::camp_cursor_draw::draw(
        &mut moved_cursor.0,
        &mut moved_cursor.1,
        &textures,
        None,
        &menu,
        None,
        view::DisplayMode::FourThree,
        &mut moved_cursor.2,
    )?;
    let mut moved = (Vec::new(), Vec::new(), Vec::new());
    draw(
        &mut moved.0,
        &mut moved.1,
        &page,
        &textures,
        Some(&cursor_page),
        &menu,
        None,
        view::DisplayMode::FourThree,
        &font,
        None,
        &mut moved.2,
    )?;
    assert!(
        initial_cursor.0 != moved_cursor.0,
        "the shared native cursor art must move between sourced Navi stops"
    );
    flags.set(1715, false);
    menu.link
        .as_mut()
        .unwrap()
        .run_input(lycoris_engine::pad::LEFT, &mut flags)
        .unwrap();
    assert_eq!(menu.link.as_ref().unwrap().slot, 0);
    assert_eq!(menu.link.as_ref().unwrap().equipped_ids[0], 0);
    let mut unnamed = (Vec::new(), Vec::new(), Vec::new());
    draw(
        &mut unnamed.0,
        &mut unnamed.1,
        &page,
        &textures,
        Some(&cursor_page),
        &menu,
        None,
        view::DisplayMode::FourThree,
        &font,
        None,
        &mut unnamed.2,
    )?;
    assert_ne!(
        navi.0, unnamed.0,
        "live equipped Link ID must change the source name text"
    );
    menu.link.as_mut().unwrap().detail_id = Some(1);
    let mut detail = (Vec::new(), Vec::new(), Vec::new());
    assert!(
        draw(
            &mut detail.0,
            &mut detail.1,
            &page,
            &textures,
            Some(&cursor_page),
            &menu,
            None,
            view::DisplayMode::FourThree,
            &font,
            None,
            &mut detail.2
        )? > navi_count
    );
    assert_ne!(
        navi.0, detail.0,
        "DInfo must add source PAF and description"
    );
    menu.link.as_mut().unwrap().tick_animation(13.0);
    let mut diagram = (Vec::new(), Vec::new(), Vec::new());
    assert!(
        draw(
            &mut diagram.0,
            &mut diagram.1,
            &page,
            &textures,
            Some(&cursor_page),
            &menu,
            None,
            view::DisplayMode::FourThree,
            &font,
            None,
            &mut diagram.2
        )? > detail.0.len()
    );
    assert_ne!(
        diagram.0, detail.0,
        "DInfo Run must add its ID-specific diagram after entry"
    );
    menu.link.as_mut().unwrap().detail_id = None;
    let link = menu.link.as_mut().unwrap();
    link.stage = LinkStage::List;
    link.tick_animation(9.0);
    link.list_rows = vec![1, 2];
    let mut list = (Vec::new(), Vec::new(), Vec::new());
    assert!(
        draw(
            &mut list.0,
            &mut list.1,
            &page,
            &textures,
            Some(&cursor_page),
            &menu,
            None,
            view::DisplayMode::FourThree,
            &font,
            None,
            &mut list.2
        )? > navi_count
    );
    assert_ne!(navi.0, list.0, "list child must add authored source art");
    let link = menu.link.as_mut().unwrap();
    link.stage = LinkStage::Rank;
    link.tick_animation(9.0);
    link.candidate_id = 1;
    let mut rank = (Vec::new(), Vec::new(), Vec::new());
    assert!(
        draw(
            &mut rank.0,
            &mut rank.1,
            &page,
            &textures,
            Some(&cursor_page),
            &menu,
            None,
            view::DisplayMode::FourThree,
            &font,
            None,
            &mut rank.2
        )? > navi_count
    );
    assert_ne!(
        list.0, rank.0,
        "rank child must show its distinct source plate"
    );
    Ok(())
}

#[test]
fn actual_usa_link_gpu_capture_from_main_camp_flags() -> io::Result<()> {
    use crate::overlay_pass::{COLOUR_FORMAT, OverlayDraw, OverlayPass, read_texture};
    use egui_wgpu::wgpu;
    use lycoris_engine::flags::EventFlags;
    use lycoris_engine::pad::{CROSS, SQUARE};
    use lycoris_render::overlay::Placement;
    let Some(references) = std::env::var_os("LYCORIS_APP_REFERENCES") else {
        eprintln!("skipped: set LYCORIS_APP_REFERENCES for the camp reference comparison");
        return Ok(());
    };
    let path = std::env::var_os("LYCORIS_GAME_SOURCE")
        .map(std::path::PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_SOURCE is required with camp references"))?;
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let page = LinkCampPage::load(source.as_ref(), GameBuild::Usa)?;
    let textures = CampMenuPage::load(source.as_ref(), GameBuild::Usa)?;
    let cursor_page = CampCardPage::load(source.as_ref(), GameBuild::Usa)?;
    let font = Font::load(
        source.as_ref(),
        GameBuild::Usa,
        &lycoris_formats::font::Limits::default(),
    )?;
    let facts_path = std::path::PathBuf::from(references).join("camp/facts.json");
    let facts: serde_json::Value =
        serde_json::from_slice(&std::fs::read(facts_path)?).map_err(io::Error::other)?;
    let config_hex = facts["config_hex"]
        .as_str()
        .ok_or_else(|| io::Error::other("frozen Main Camp config absent"))?;
    if config_hex.len() != 0x870 * 2 || !config_hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(io::Error::other(
            "camp fixture config_hex must encode exactly 0x870 bytes",
        ));
    }
    let config: Vec<u8> = config_hex
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| {
            u8::from_str_radix(std::str::from_utf8(pair).unwrap_or(""), 16)
                .map_err(io::Error::other)
        })
        .collect::<io::Result<_>>()?;
    assert_eq!(config.len(), 0x870);
    let words: [u32; 256] = std::array::from_fn(|index| {
        let first = 0x10 + index * 4;
        u32::from_le_bytes(config[first..first + 4].try_into().unwrap())
    });
    let original_flags = EventFlags::from_words(words);
    assert_eq!(
        lycoris_engine::message::window_link::LinkState::slot_id(&original_flags, 1),
        Some(2)
    );

    let mut party = [None; 5];
    for row in facts["party"]
        .as_array()
        .ok_or_else(|| io::Error::other("Main Camp party absent"))?
    {
        let number = |key: &str| row[key].as_i64().unwrap_or(0);
        let slot = usize::try_from(number("slot")).map_err(io::Error::other)?;
        let mut name_words = [0u16; 16];
        for (index, word) in row["name_words"]
            .as_array()
            .into_iter()
            .flatten()
            .take(16)
            .enumerate()
        {
            name_words[index] =
                u16::try_from(word.as_u64().unwrap_or(0)).map_err(io::Error::other)?;
        }
        party[slot] = Some(lycoris_engine::world::camp_presentation::CampPartyCard {
            character: u16::try_from(number("character")).map_err(io::Error::other)?,
            name_words,
            level: u8::try_from(number("level")).map_err(io::Error::other)?,
            experience_group: u8::try_from(number("experience_group")).map_err(io::Error::other)?,
            total_experience: i32::try_from(number("total_experience"))
                .map_err(io::Error::other)?,
            hp: u32::try_from(number("hp")).map_err(io::Error::other)?,
            max_hp: u32::try_from(
                (number("max_hp_base") + number("max_hp_modifier")).clamp(0, number("max_hp_cap")),
            )
            .map_err(io::Error::other)?,
            skill: u16::try_from(number("skill")).map_err(io::Error::other)?,
            skill_rank: u8::try_from(number("skill_rank")).map_err(io::Error::other)?,
            skill_known: false,
            // Personal +0x0C+0x77 and the frozen cfg+0x834 leader word
            // (0x10001: Jack in slot 0).
            face_variant: row["prefix_hex"]
                .as_str()
                .and_then(|hex| hex.get(0x77 * 2..0x77 * 2 + 2))
                .and_then(|byte| u8::from_str_radix(byte, 16).ok())
                .unwrap_or(0),
            leader: slot == 0,
            ailment: 0,
        });
    }
    let presentation = lycoris_engine::world::camp_presentation::CampPresentation {
        party,
        current_character: 1,
        money: facts["party"][0]["money"].as_i64().unwrap_or(0),
        vp_gauge: 0,
        clock: 0,
    };
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
        .map_err(io::Error::other)?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))
        .map_err(io::Error::other)?;
    let mut pass = OverlayPass::new(&device, &queue)?;
    let (width, height) = (1280, 720);
    let placement = Placement::draw_target([width, height])?;
    let mut captures = Vec::new();
    for variant in ["navi", "list", "rank", "detail"] {
        let mut flags = original_flags.clone();
        let mut menu = CampMenu::default();
        assert!(menu.start(3));
        menu.page = lycoris_engine::world::game_mode::CampPage::Link;
        let mut link = lycoris_engine::message::window_link::LinkState::from_flags(&flags);

        link.run_input(lycoris_engine::pad::UP, &mut flags).unwrap();
        assert_eq!(link.slot, 1);
        match variant {
            "list" => {
                link.run_input(CROSS, &mut flags).unwrap();
            }
            "rank" => {
                link.run_input(CROSS, &mut flags).unwrap();
                link.run_input(CROSS, &mut flags).unwrap();
                assert!(link.advance_parent(&mut flags));
            }
            "detail" => {
                link.run_input(SQUARE, &mut flags).unwrap();
            }
            _ => {}
        }
        menu.link = Some(link);
        menu.tick_animation(13.0);
        let (mut items, mut images, mut notes) = (Vec::new(), Vec::new(), Vec::new());
        // Compose the common camp parent first, as live presentation does.
        crate::camp_menu_draw::draw(
            &mut items,
            &mut images,
            &textures,
            &menu,
            Some(&presentation),
            view::DisplayMode::SixteenNine,
            &font,
            None,
            &mut notes,
        )?;
        draw(
            &mut items,
            &mut images,
            &page,
            &textures,
            Some(&cursor_page),
            &menu,
            Some(&presentation),
            view::DisplayMode::SixteenNine,
            &font,
            None,
            &mut notes,
        )?;
        assert!(
            !items.is_empty() && !images.is_empty(),
            "{variant} source art missing"
        );
        lycoris_render::overlay::submission_order(&mut items);
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("P16 Main Camp Link source capture"),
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
                label: Some("P16 neutral backdrop"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target_view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.45,
                            g: 0.37,
                            b: 0.25,
                            a: 1.0,
                        }),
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
        if let Some(dir) = std::env::var_os("LYCORIS_APP_TEST_OUTPUT") {
            let dir = std::path::PathBuf::from(dir);
            std::fs::create_dir_all(&dir)?;
            let file = std::fs::File::create(
                dir.join(format!("camp-link-{variant}-full-{width}x{height}.png")),
            )?;
            let mut encoder = png::Encoder::new(file, width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.write_header()?.write_image_data(&pixels)?;
        }
        captures.push(pixels);
    }
    assert_ne!(captures[0], captures[1], "List must change the GPU image");
    assert_ne!(captures[0], captures[2], "Rank must change the GPU image");
    assert_ne!(captures[0], captures[3], "DInfo must change the GPU image");
    Ok(())
}
