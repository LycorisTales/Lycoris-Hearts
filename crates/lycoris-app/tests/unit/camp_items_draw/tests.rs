use super::*;

#[test]
#[ignore = "requires GPU, LYCORIS_USA_ISO, and LYCORIS_JAPAN_ISO"]
fn source_item_footer_reaches_opaque_source_colour() -> io::Result<()> {
    use crate::overlay_pass::{COLOUR_FORMAT, OverlayDraw, OverlayPass, read_texture};
    use egui_wgpu::wgpu;
    use lycoris_engine::{
        message::window_items::{CampItemsChild, ItemTab, ItemsPhase},
        world::camp_cursor_layout::CampCursorLayout,
    };
    use lycoris_render::overlay::{Placement, submission_order};

    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
        .map_err(io::Error::other)?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))
        .map_err(io::Error::other)?;
    let mut pass = OverlayPass::new(&device, &queue)?;

    for (build, variable) in [
        (GameBuild::Usa, "LYCORIS_USA_ISO"),
        (GameBuild::Japan, "LYCORIS_JAPAN_ISO"),
    ] {
        let path = std::env::var_os(variable)
            .ok_or_else(|| io::Error::other(format!("{variable} required")))?;
        let source = lycoris_formats::source::open_source(
            std::path::Path::new(&path),
            lycoris_formats::source::DEFAULT_READ_LIMIT,
        )?;
        let page = CampItemsPage::load(source.as_ref(), build)?;
        let textures = CampMenuPage::load(source.as_ref(), build)?;
        let font = Font::load(source.as_ref(), build, &Default::default())?;
        let archive = paf::read_archive(source.as_ref(), 5, crate::live_message::MAX_PAGE_BYTES)?
            .ok_or_else(|| io::Error::other("camp animation source absent"))?;
        let layout = CampCursorLayout::load(&archive)?;

        for mode in [DisplayMode::FourThree, DisplayMode::SixteenNine] {
            let wide = mode == DisplayMode::SixteenNine;
            let setup = page.member_for(134, mode)?.1.evaluate(0.0, [0, 0]);
            let depths = setup.primitives[..2]
                .iter()
                .map(|p| p.depth.unwrap())
                .collect::<Vec<_>>();
            let mut menu = CampMenu::default();
            assert!(menu.start(3));
            menu.page = CampPage::Items;
            assert!(menu.start_items_child(CampItemsChild {
                tab: ItemTab::All,
                selected_row: 0,
                first_visible_row: 0,
                special_bank: false,
                phase: ItemsPhase::Active,
            }));
            menu.items_rows = Some(Vec::new());
            menu.items_normal_usage = Some((7, 24));
            assert!(layout.run_items_parent(&mut menu, wide, 1.0));
            for _ in 0..32 {
                menu.advance_window_primitives(1.0);
                menu.tick_animation(1.0);
                assert!(layout.run_items_parent(&mut menu, wide, 1.0));
            }
            let parent = menu.items_parent.as_ref().unwrap();
            let settled = parent.pose().evaluate(0.0, [0, 0]);
            for index in 0..2 {
                let expected =
                    (setup.primitives[index].colours.unwrap()[0] & 0x00ff_ffff) | 0x8000_0000;
                assert_eq!(settled.primitives[index].colours, Some([expected; 4]));
            }
            // This comparison excludes message adapters, preserving the source
            // track's final decoration colours as an independent reference.
            let mut authored = page.member_for(134, mode)?.1.clone();
            authored.compose_animation(page.member_for(128, mode)?.1, f32::MAX);
            let authored = authored.evaluate(0.0, [0, 0]);
            for index in 2..settled.primitives.len() {
                assert_eq!(
                    settled.primitives[index].colours,
                    authored.primitives[index].colours
                );
            }

            let (mut items, mut images, mut notes) = (Vec::new(), Vec::new(), Vec::new());
            draw(
                &mut items,
                &mut images,
                &page,
                &textures,
                None,
                &menu,
                mode,
                &font,
                None,
                &mut notes,
            )?;
            items.retain(|item| depths.contains(&u32::from(item.priority)));
            assert!(
                !items.is_empty(),
                "footer glyphs must reach the renderer: {notes:?}"
            );
            for item in &items {
                let index = depths
                    .iter()
                    .position(|&depth| depth == u32::from(item.priority))
                    .unwrap();
                assert_eq!(item.corners, settled.primitives[index].colours.unwrap());
            }
            submission_order(&mut items);
            let (width, height) = (1280, 720);
            let placement = Placement::draw_target([width, height])?;
            let target = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("item footer source colour"),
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
            let view = target.create_view(&Default::default());
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("item footer backdrop"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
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
                    target: &view,
                    canvas: [width, height],
                    placement: &placement,
                    items: &items,
                    images: &images,
                },
            )?;
            let pixels = read_texture(&device, &queue, &target, width, height)?;
            assert!(
                pixels
                    .chunks_exact(4)
                    .any(|p| p[0] < 64 && p[1] < 64 && p[2] < 64),
                "opaque source text must produce dark interior pixels"
            );
            if let Some(out) = std::env::var_os("LYCORIS_APP_TEST_OUTPUT") {
                let out = std::path::PathBuf::from(out);
                std::fs::create_dir_all(&out)?;
                let file =
                    std::fs::File::create(out.join(format!("footer-{build:?}-{mode:?}.png")))?;
                let mut encoder = png::Encoder::new(file, width, height);
                encoder.set_color(png::ColorType::Rgba);
                encoder.set_depth(png::BitDepth::Eight);
                encoder.write_header()?.write_image_data(&pixels)?;
            }
            println!(
                "footer {build:?} {mode:?}: {} opaque glyph quads",
                items.len()
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_SOURCE USA source"]
fn actual_usa_item_browse_draws_live_rows_and_description() -> io::Result<()> {
    use lycoris_engine::message::window_items::{CampItemRow, CampItemsChild, ItemTab, ItemsPhase};
    let source_path = std::env::var_os("LYCORIS_GAME_SOURCE")
        .map(std::path::PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_SOURCE USA source is required"))?;
    let source = lycoris_formats::source::open_source(
        &source_path,
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let page = CampItemsPage::load(source.as_ref(), GameBuild::Usa)?;
    println!("SOURCE_ITEM673_WORDS {:?}", page.names.words(673));
    let textures = CampMenuPage::load(source.as_ref(), GameBuild::Usa)?;
    let card = CampCardPage::load(source.as_ref(), GameBuild::Usa)?;
    let font = Font::load(
        source.as_ref(),
        GameBuild::Usa,
        &lycoris_formats::font::Limits::default(),
    )?;
    let mut menu = CampMenu::default();
    menu.active = true;
    menu.kind = 3;
    menu.page = CampPage::Items;
    menu.items = Some(CampItemsChild {
        tab: ItemTab::All,
        selected_row: 0,
        first_visible_row: 0,
        special_bank: false,
        phase: ItemsPhase::Active,
    });
    menu.items_rows = Some(
        (0..9)
            .map(|index| CampItemRow {
                inventory_index: index,
                item: 673,
                quantity: index + 1,
                equipped: false,
                kind: 1,
                can_discard: true,
                can_use: true,
            })
            .collect(),
    );
    menu.items_normal_usage = Some((9, 100));
    let mut items = Vec::new();
    let mut images = Vec::new();
    let mut diagnostics = Vec::new();
    let count = draw(
        &mut items,
        &mut images,
        &page,
        &textures,
        Some(&card),
        &menu,
        DisplayMode::FourThree,
        &font,
        None,
        &mut diagnostics,
    )?;
    assert!(
        count > 20,
        "source Items plate and eight live rows must draw"
    );
    assert!(
        diagnostics
            .iter()
            .any(|line| line.contains("[overlay.camp-items-source]"))
    );
    assert!(
        images
            .iter()
            .any(|image| image.key.id >= 0xC51A_3000 && image.key.id < 0xC51A_4000),
        "parameter item icon sheet must be sampled"
    );
    println!(
        "CAMP_ITEMS_RENDER quads={count} images={} diagnostics={diagnostics:?}",
        images.len()
    );
    menu.items_focus = Some(CampItemsFocus::List);
    assert!(menu.start_items_detail(673));
    menu.tick_animation(9.0);
    let (mut detail_items, mut detail_images, mut detail_notes) =
        (Vec::new(), Vec::new(), Vec::new());
    let detail_count = draw(
        &mut detail_items,
        &mut detail_images,
        &page,
        &textures,
        Some(&card),
        &menu,
        DisplayMode::FourThree,
        &font,
        None,
        &mut detail_notes,
    )?;
    assert!(
        detail_count > count,
        "PAF524+6 and item description must add quads"
    );
    assert!(menu.finish_items_detail());
    menu.items_action = Some(lycoris_engine::world::game_mode::CampItemsAction::new(
        lycoris_engine::world::camp_item_actions::CampItemActions {
            item: 673,
            inventory_index: 0,
            quantity: 9,
            can_discard: true,
            can_use: false,
            kind: 1,
            target_mode: 1,
            effect: 0,
        },
    ));
    for focus in [
        CampItemsFocus::Action,
        CampItemsFocus::Count,
        CampItemsFocus::LastAsk,
    ] {
        menu.items_focus = Some(focus);
        let (mut child_items, mut child_images, mut child_notes) =
            (Vec::new(), Vec::new(), Vec::new());
        let child_count = draw(
            &mut child_items,
            &mut child_images,
            &page,
            &textures,
            Some(&card),
            &menu,
            DisplayMode::FourThree,
            &font,
            None,
            &mut child_notes,
        )?;
        assert!(
            child_count > count,
            "{focus:?} child source plate must add quads"
        );
        assert!(
            !child_notes.iter().any(|note| note.contains("missing")),
            "{child_notes:?}"
        );
        println!(
            "CAMP_ITEMS_CHILD {focus:?} quads={child_count} images={}",
            child_images.len()
        );
    }
    Ok(())
}
/// `Main Camp - Button Prompts animation` holds the PAF350 ticker with
/// object 1 at x -368 and object 4 at -298. PAF350 moves object 1 from
/// 421 by about 1.995 units a frame, which puts that state near t = 395.5;
/// the host bar is composed there for side-by-side review.
#[test]
fn actual_usa_camp_ctrl_info_bar_gpu_capture() -> io::Result<()> {
    use crate::overlay_pass::{COLOUR_FORMAT, OverlayDraw, OverlayPass, read_texture};
    use egui_wgpu::wgpu;
    use lycoris_render::overlay::{Placement, submission_order};
    let Some(iso) = std::env::var_os("LYCORIS_GAME_SOURCE") else {
        eprintln!("skipped: set LYCORIS_GAME_SOURCE for camp item artwork");
        return Ok(());
    };
    let iso = std::path::PathBuf::from(iso);
    let source =
        lycoris_formats::source::open_source(&iso, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let page = CampItemsPage::load(source.as_ref(), GameBuild::Usa)?;
    let textures = CampMenuPage::load(source.as_ref(), GameBuild::Usa)?;
    let font = Font::load(
        source.as_ref(),
        GameBuild::Usa,
        &lycoris_formats::font::Limits::default(),
    )?;
    let mut menu = CampMenu::default();
    assert!(menu.start(3));
    menu.reset_top_row_points();
    for _ in 0..300 {
        menu.run_idle(0, 1.0);
    }
    assert!(menu.ctrl_info.is_some());
    menu.tick_animation(395.5);
    let mut items = Vec::new();
    let mut images = Vec::new();
    let mut diagnostics = Vec::new();
    crate::camp_menu_draw::draw(
        &mut items,
        &mut images,
        &textures,
        &menu,
        None,
        DisplayMode::SixteenNine,
        &font,
        None,
        &mut diagnostics,
    )?;
    let before = items.len();
    let bar = draw_ctrl_info(
        &mut items,
        &mut images,
        &page,
        &textures,
        &menu,
        DisplayMode::SixteenNine,
        &font,
        None,
        &mut diagnostics,
    )?;
    assert!(bar > 3, "plate plus packet 27 glyphs: {diagnostics:?}");
    // Object 1 (2.8125 x 256 = 720 wide) at x -368, squeezed by 0.749415.
    let scale = f64::from(DisplayMode::SixteenNine.overlay_horizontal_scale());
    assert!(
        items[before..]
            .iter()
            .any(|item| (item.rect[0] - (-368.0 * scale)).abs() < 1.5 * scale
                && (item.rect[2] - 720.0 * scale).abs() < 1.0),
        "{:?}",
        items[before..]
            .iter()
            .map(|item| item.rect)
            .collect::<Vec<_>>()
    );
    submission_order(&mut items);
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
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("P16 CtrlInfo capture"),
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
    let view = target.create_view(&Default::default());
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("P16 CtrlInfo backdrop"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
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
            target: &view,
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
        let file = std::fs::File::create(dir.join("camp-top-ctrl-info-full-1280x720-t395.png"))?;
        let mut encoder = png::Encoder::new(file, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header()?.write_image_data(&pixels)?;
    }
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_SOURCE and LYCORIS_APP_REFERENCES camp/eeMemory.bin"]
fn actual_usa_main_camp_items_gpu_capture() -> io::Result<()> {
    use crate::overlay_pass::{COLOUR_FORMAT, OverlayDraw, OverlayPass, read_texture};
    use egui_wgpu::wgpu;
    use lycoris_engine::{inventory::PersonalInventory, message::window_items::CampItemsChild};
    use lycoris_render::overlay::{Placement, submission_order};
    let iso = std::env::var_os("LYCORIS_GAME_SOURCE")
        .map(std::path::PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_SOURCE USA source is required"))?;
    let memory = std::env::var_os("LYCORIS_APP_REFERENCES")
        .map(std::path::PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_APP_REFERENCES camp fixture is required"))?
        .join("camp/eeMemory.bin");
    let source =
        lycoris_formats::source::open_source(&iso, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let page = CampItemsPage::load(source.as_ref(), GameBuild::Usa)?;
    let textures = CampMenuPage::load(source.as_ref(), GameBuild::Usa)?;
    let card = CampCardPage::load(source.as_ref(), GameBuild::Usa)?;
    let font = Font::load(
        source.as_ref(),
        GameBuild::Usa,
        &lycoris_formats::font::Limits::default(),
    )?;
    let parameter_source = lycoris_assets::item_parameters::PreparedItemParameters::load(
        source.as_ref(),
        2 * 1024 * 1024,
        2 * 1024 * 1024,
        1024,
    )?;
    let table = parameter_source.table()?;
    let ram = std::fs::read(memory)?;
    let personal = ram
        .get(0x63DBCC..0x63DBCC + 0x23C)
        .ok_or_else(|| io::Error::other("frozen Main Camp personal record absent"))?;
    let inventory = PersonalInventory::from_personal_bytes(personal)?;
    assert_eq!(inventory.normal_count(), 68);
    let child = CampItemsChild::start(&inventory, &table)?;
    let mut rows = child.visible_rows(&inventory, &table)?;
    assert_eq!(rows.len(), 68);

    for row in &mut rows {
        let entry = inventory
            .get(u32::from(row.inventory_index))
            .copied()
            .ok_or_else(|| io::Error::other("frozen Items row entry absent"))?;
        let actions = lycoris_engine::world::camp_item_actions::CampItemActions::project(
            row.inventory_index,
            entry,
            table.record(u32::from(row.item))?,
            false,
            0,
        );
        row.can_use = actions.can_use;
        row.can_discard = actions.can_discard;
    }
    let first_item = rows[0].item;
    let mut menu = CampMenu::default();
    assert!(menu.start(3));
    menu.reset_top_row_points();
    assert!(menu.select_tag(2));
    menu.tick_animation(6.0);

    assert!(menu.confirm());
    assert!(menu.start_items_child(child));
    assert_eq!(menu.items_focus, Some(CampItemsFocus::List));
    menu.items_rows = Some(rows);
    menu.items_normal_usage = Some((68, 100));
    menu.tick_animation(12.0);
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
        .map_err(io::Error::other)?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))
        .map_err(io::Error::other)?;
    let mut pass = OverlayPass::new(&device, &queue)?;
    let mut count = 0;
    let mut images = Vec::new();
    let mut diagnostics = Vec::new();

    for (name, stage) in [
        ("camp-items-browse-full-1280x720.png", 1),
        ("camp-items-detail-full-1280x720.png", 2),
    ] {
        if stage == 2 {
            assert!(menu.start_items_detail(first_item));
            menu.tick_animation(12.0);
        }
        let mut items = Vec::new();
        images.clear();
        diagnostics.clear();
        // Compose the same parent parchment, clock and checkpointed PAF34/38
        // icon rail as the live presenter before the source Items child.
        crate::camp_menu_draw::draw(
            &mut items,
            &mut images,
            &textures,
            &menu,
            None,
            DisplayMode::SixteenNine,
            &font,
            None,
            &mut diagnostics,
        )?;
        count = draw(
            &mut items,
            &mut images,
            &page,
            &textures,
            Some(&card),
            &menu,
            DisplayMode::SixteenNine,
            &font,
            None,
            &mut diagnostics,
        )?;
        assert!(count > 20);
        let missing: Vec<_> = diagnostics
            .iter()
            .filter(|line| line.contains("missing"))
            // This fixture publishes no Top presentation, so the parent
            // back tint and clock dial have no game clock.
            .filter(|line| {
                !line.contains("camp-back-tint-missing")
                    && !line.contains("camp-clock-dial-missing")
            })
            .collect();
        assert!(missing.is_empty(), "{missing:?}");
        for item in &items {
            if let Some(reference) = &item.texture {
                assert!(images.iter().any(|image| image.key == reference.key));
            }
        }
        submission_order(&mut items);
        let (width, height) = (1280, 720);
        let placement = Placement::draw_target([width, height])?;
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("P16 original-USA Items synthetic menu capture"),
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
        let view = target.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("P16 Items neutral backdrop"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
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
                target: &view,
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
            let file = std::fs::File::create(dir.join(name))?;
            let mut encoder = png::Encoder::new(file, width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.write_header()?.write_image_data(&pixels)?;
        }
    }
    println!(
        "CAMP_ITEMS_MAIN_CAMP_SYNTHETIC_ACTIVATION rows={} quads={count} images={} diagnostics={diagnostics:?}",
        menu.items_rows.as_ref().map_or(0, Vec::len),
        images.len()
    );
    Ok(())
}

// CCampChrAbilityWindow Update40C884..40C944: objects 2..5 take camp messages
// 0..3 (SetCampMsg), the four rows the grow-mode stats window labels.
#[test]
#[ignore = "requires LYCORIS_GAME_SOURCE USA source"]
fn actual_usa_ability_window_rows_are_camp_messages_zero_to_three() -> io::Result<()> {
    let source_path = std::env::var_os("LYCORIS_GAME_SOURCE")
        .map(std::path::PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_SOURCE USA source is required"))?;
    let source = lycoris_formats::source::open_source(
        &source_path,
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let page = CampItemsPage::load(source.as_ref(), GameBuild::Usa)?;
    let font = Font::load(
        source.as_ref(),
        GameBuild::Usa,
        &lycoris_formats::font::Limits::default(),
    )?;
    let glyphs = lycoris_formats::rmf::english_glyph_table()?;
    let style = lycoris_engine::message::layout::PageStyle::default();
    let spacing = SpacingTable::new(&font);
    let rows = (0..4u16)
        .map(|packet| {
            let raw = page.label(packet).expect("camp message 5 row label");
            let packet = MessagePacket::parse(0, raw, style, MAX_TOKENS)?;
            Ok(packet
                .simple_page_with_style([0, 0], style, &spacing)
                .text(&glyphs)
                .trim()
                .to_owned())
        })
        .collect::<io::Result<Vec<_>>>()?;
    // GetStrAttack, GetDefense, status +1C/+1E and +20/+22, in object order.
    assert_eq!(rows, ["STR", "DEF", "EVA", "LCK"]);
    Ok(())
}
