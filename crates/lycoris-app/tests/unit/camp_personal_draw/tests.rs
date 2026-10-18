use super::*;
use lycoris_engine::message::camp_windows::PartyCharacterInfo;

#[test]
fn source_technique_text_keeps_its_local_glyphs() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_SOURCE") else {
        return Ok(());
    };
    let source = lycoris_formats::source::open_source(
        std::path::Path::new(&path),
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let build = lycoris_formats::build::identify(source.as_ref())?.build;
    let page = CampPersonalPage::load(source.as_ref(), build)?;
    let font = Font::load(
        source.as_ref(),
        build,
        &lycoris_formats::font::Limits::default(),
    )?;
    let technique = page.technique_archive.select(1, 17, 1)?;
    for packet_id in 0..24 {
        let mut items = Vec::new();
        let mut images = Vec::new();
        let mut diagnostics = Vec::new();
        draw_technique_text(
            &mut items,
            &mut images,
            &font,
            None,
            &page.attacks,
            12,
            &technique.rmf,
            packet_id,
            build,
            false,
            None,
            DisplayMode::FourThree,
            &mut 0,
            &mut diagnostics,
        )?;
        assert!(!items.is_empty(), "packet {packet_id} drew no glyphs");
        assert!(
            diagnostics
                .iter()
                .all(|line| !line.contains("glyph-missing")),
            "{diagnostics:?}"
        );
    }
    for item in [866, 867] {
        let mut items = Vec::new();
        let mut images = Vec::new();
        let mut diagnostics = Vec::new();
        let mut plate = page.personal_info[0].clone();
        replay_paf_animation(&mut plate, &page.personal_info[1], 9.0);
        let mut sequence = 0;
        draw_shell(
            &mut items,
            &mut images,
            &page,
            &plate,
            DisplayMode::FourThree,
            &[1],
            &mut sequence,
            &mut diagnostics,
        )?;
        let before = items.len();
        let quads = crate::camp_items_draw::draw_packet_coloured(
            &mut items,
            &mut images,
            &font,
            None,
            &plate,
            2,
            page.item_descriptions.packet(item),
            page.item_descriptions.local_tiles(),
            [0, 0],
            FIRST_KEY + u64::from(item),
            DisplayMode::FourThree,
            Some(28),
            None,
            &mut sequence,
            &mut diagnostics,
        )?;
        assert!(
            quads > 0 && items.len() > before,
            "description {item} is blank"
        );
        assert!(
            diagnostics
                .iter()
                .all(|line| !line.contains("glyph-missing")),
            "{diagnostics:?}"
        );
        if let Some(dir) = std::env::var_os("LYCORIS_CAMP_TEXT_CAPTURE_DIR") {
            let dir = std::path::PathBuf::from(dir);
            std::fs::create_dir_all(&dir)?;
            crate::window_visual_verification::compose(&items, &images)?
                .save(&dir.join(format!("item-description-{item}.png")))?;
        }
    }

    Ok(())
}

fn source_path() -> Option<std::path::PathBuf> {
    std::env::var_os("LYCORIS_GAME_SOURCE")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .or_else(|| std::env::var_os("LYCORIS_USA_ISO"))
        .map(std::path::PathBuf::from)
}

#[test]
fn source_personal_status_draws_ailment_names_at_native_message_object() -> io::Result<()> {
    let Some(path) = source_path() else {
        return Ok(());
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let build = lycoris_formats::build::identify(source.as_ref())?.build;
    let page = CampPersonalPage::load(source.as_ref(), build)?;
    let font = Font::load(source.as_ref(), build, &Default::default())?;
    let mut menu = CampMenu::default();
    assert!(menu.start(3));
    assert!(menu.select_tag(1));
    assert!(menu.confirm());
    assert!(menu.start_status_party(4, 0));
    assert!(menu.start_status_personal(1));
    menu.tick_animation(9.0);
    let mut facts = tekton_performance::status_facts();
    let mut plate = page.shell.clone();
    replay_paf_animation(&mut plate, &page.entry, 9.0);
    // USA3732D0's packet order, independently of the runtime selection helper.
    let packets = [9u16, 8, 7, 6, 5, 11, 13, 10, 12];
    for mode in [DisplayMode::FourThree, DisplayMode::SixteenNine] {
        for ailment in 0..=10u8 {
            facts.ailment = ailment;
            let (mut items, mut images, mut notes) = (Vec::new(), Vec::new(), Vec::new());
            draw(
                &mut items,
                &mut images,
                &page,
                &menu,
                &facts,
                mode,
                &font,
                None,
                &mut notes,
            )?;
            assert!(notes.iter().all(|note| !note.contains("glyph-missing")));
            let label_base = FIRST_KEY + 0x0400_0000;
            let names: Vec<_> = items
                .iter()
                .filter(|item| {
                    item.texture.as_ref().is_some_and(|texture| {
                        (label_base + (5 << 4)..label_base + (14 << 4)).contains(&texture.key.id)
                    })
                })
                .collect();
            if matches!(ailment, 0 | 10) {
                assert!(names.is_empty(), "no name for healthy or down state");
                continue;
            }
            let packet = packets[usize::from(ailment - 1)];
            let (mut expected, mut expected_images) = (Vec::new(), Vec::new());
            draw_label(
                &mut expected,
                &mut expected_images,
                &page,
                &plate,
                &font,
                None,
                mode,
                &mut 0,
                &mut notes,
                4,
                packet,
            )?;
            shift_member(&mut expected, page.aliases[0], mode);
            assert!(
                !expected.is_empty(),
                "ailment {ailment} source name is empty"
            );
            assert_eq!(names.len(), expected.len(), "ailment {ailment} name absent");
            for (actual, expected) in names.into_iter().zip(expected) {
                assert_eq!(actual.rect, expected.rect, "native object5 position");
                assert_eq!(actual.texture, expected.texture, "native name packet");
                assert_eq!(actual.corners, expected.corners, "native text colour");
                assert!(actual.corners.iter().all(|colour| colour >> 24 != 0));
            }
        }
    }
    Ok(())
}

#[test]
fn technique_rows_preserve_native_holes_and_running_capacity_clip() -> io::Result<()> {
    let costs = [1, 1, 2, 2, 3, 3, 3, 4, 4, 4, 0, 0];
    let (holes, total) = admitted_attack_slots(Some([0, 15, 3, 15, 0]), &costs, 9)?;
    assert_eq!(holes, [0, 15, 3, 15, 0]);
    assert_eq!(total, 4);
    let configured = [0, 3, 0, 3, 15];
    let (clipped, total) = admitted_attack_slots(Some(configured), &costs, 2)?;
    assert_eq!(
        clipped,
        [0, 15, 15, 15, 15],
        "3FCF94 retains rejected costs in the requested prefix, so the later cheap slot cannot bypass clipping"
    );
    assert_eq!(
        total, 1,
        "3FCFD4 and display3FE258..268 sum only admitted rows; requested cost6 is not displayed used AP"
    );
    assert_eq!(
        admitted_attack_slots(Some(configured), &costs, 6)?,
        (configured, 6),
        "restoring capacity preserves the configured slots and their original positions"
    );
    Ok(())
}

#[test]
fn source_personal_status_uses_source_panels_and_live_facts() -> io::Result<()> {
    use crate::overlay_pass::{COLOUR_FORMAT, OverlayDraw, OverlayPass, read_texture};
    use egui_wgpu::wgpu;
    use lycoris_render::overlay::{Placement, submission_order};
    let Some(path) = source_path() else {
        eprintln!("skipped: set LYCORIS_GAME_SOURCE, LYCORIS_GAME_PATH or LYCORIS_USA_ISO");
        return Ok(());
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let build = lycoris_formats::build::identify(source.as_ref())?.build;
    let page = CampPersonalPage::load(source.as_ref(), build)?;
    let font = Font::load(
        source.as_ref(),
        build,
        &lycoris_formats::font::Limits::default(),
    )?;
    let mut menu = CampMenu::default();
    assert!(menu.start(3));
    assert!(menu.select_tag(1));
    assert!(menu.confirm());
    assert!(menu.start_status_party(4, 0));
    assert!(menu.start_status_personal(1));
    menu.tick_animation(9.0);
    let mut facts = CampPersonalPresentation {
        character: 1,
        // Frozen Main Camp cfg+0x834 words 0x10001/0xF7/0xDA/0x2: Jack leads.
        leader: true,
        party_count: 4,
        technique_costs: None,
        // Main Camp shows Commands: Jack is cfg+0x830 with flag 319.
        commands_available: true,
        current_hero: true,
        volty_second_row: None,
        ailment: 0,
        weapon_level: 0,
        technique_requirements: None,
        name_words: [108, 125, 127, 135, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        total_experience: 548444,
        experience_group: 1,
        equipment: [Some(165), Some(331), Some(628), Some(583)],
        attacks: lycoris_engine::world::camp_personal::CampAttackFacts {
            style: 17,
            weapon_class: 1,
            capacity: 9,
            configured: Some([0, 3, 0, 3, 15]),
        },
        commands: lycoris_engine::world::camp_personal::CampCommandFacts {
            page: 0,
            scroll: 0,
            ids: [
                1, 2, 3, 4, 5, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0,
            ],
            count: 6,
        },
        stats: PartyCharacterInfo {
            character: 1,
            level: 52,
            experience_left: -1,
            hp: 1032,
            max_hp: 1398,
            strength: 321,
            defense: 301,
            evasion: 222,
            luck: 228,
            skill: 39,
            skill_rank: 5,
            skill_known: true,
            face_variant: 0,
        },
    };
    let name = lycoris_session_assets::item_window::CharaNameWords::load(source.as_ref(), build)?
        .words(facts.character);
    facts.name_words.fill(0);
    let count = name.len().min(facts.name_words.len());
    facts.name_words[..count].copy_from_slice(&name[..count]);
    assert_eq!(page.next_experience(&facts), 16536);
    let render =
        |facts: &CampPersonalPresentation| -> io::Result<(Vec<OverlayItem>, Vec<OverlayImage>, Vec<String>)> {
            let (mut items, mut images, mut notes) = (Vec::new(), Vec::new(), Vec::new());
            let mut selected_menu = menu.clone();
            selected_menu
                .status_personal
                .as_mut()
                .ok_or_else(|| io::Error::other("personal status child absent"))?
                .character = facts.character;
            let count = draw(
                &mut items,
                &mut images,
                &page,
                &selected_menu,
                facts,
                DisplayMode::SixteenNine,
                &font,
                None,
                &mut notes,
            )?;
            assert!(
                count > 20,
                "personal PAF512 and PAF170 should compose source panels and facts"
            );
            assert!(!images.is_empty());
            let mut by_id = std::collections::BTreeMap::new();
            for image in &images {
                if let Some(previous) = by_id.insert(image.key.id, image) {
                    assert!(previous == image,
                        "texture ID {:#x} has conflicting revisions {} and {} in one frame",
                        image.key.id, previous.key.revision, image.key.revision);
                }
            }
            assert!(
                !notes
                    .iter()
                    .any(|note| note.contains("page-missing") || note.contains("dynamic-slot")),
                "source panels must resolve native texture pages: {notes:?}"
            );
            for item in &items { if let Some(reference) = &item.texture { assert!(images.iter().any(|image| image.key == reference.key), "unpublished {:?} object {:?} key {:?}", item.kind, item.sequence, reference.key); } }
            Ok((items, images, notes))
        };
    let (base, base_images, _) = render(&facts)?;
    for item in [165, 331, 628, 583] {
        let icon = page
            .item_icons
            .icon(item)
            .ok_or_else(|| io::Error::other("frozen Jack equipment icon absent"))?;
        let key = TextureKey {
            id: FIRST_KEY + 0x0500_0000 + u64::from(icon.palette),
            revision: 1,
        };
        assert!(base_images.iter().any(|image| image.key == key));
        assert!(
            base.iter()
                .any(|quad| quad.texture.as_ref().is_some_and(|tex| tex.key == key)),
            "source icon for equipped item {item} must be drawn"
        );
    }
    let sword_icons = base
        .iter()
        .filter(|quad| {
            quad.texture
                .as_ref()
                .is_some_and(|texture| texture.key.id & 0xff00_0000 == 0x0800_0000)
        })
        .count();
    assert_eq!(
        sword_icons, 4,
        "Jack has four configured native technique icons"
    );

    // USA 0x003FDC60 compares the selected character with cfg+0x830.
    // Companion cost objects are cleared, independently of source zero costs.
    let personal_child = menu
        .status_personal
        .ok_or_else(|| io::Error::other("personal status child absent"))?;
    let page11 = page
        .page(11)
        .ok_or_else(|| io::Error::other("personal number texture page absent"))?;
    let mut attacks = page.attacks.clone();
    replay_paf_animation(
        &mut attacks,
        &page.attacks_entry,
        section_entry_clock(&personal_child, PersonalSection::Tec),
    );
    let attack_prims = primitives(&attacks);
    let same_sprite = |items: &[OverlayItem], expected: &OverlayItem| {
        items.iter().any(|item| {
            item.kind == expected.kind
                && item.rect == expected.rect
                && item.corners == expected.corners
                && item.priority == expected.priority
                && item.texture.as_ref().map(|texture| texture.uv)
                    == expected.texture.as_ref().map(|texture| texture.uv)
        })
    };
    let number_at = |index, value| -> io::Result<Vec<OverlayItem>> {
        let (mut items, mut images) = (Vec::new(), Vec::new());
        draw_personal_number(
            &mut items,
            &mut images,
            page11,
            &attack_prims,
            &attacks,
            DisplayMode::SixteenNine,
            &mut 0,
            index,
            value,
            1,
            None,
        )?;
        shift_member(&mut items, page.aliases[2], DisplayMode::SixteenNine);
        assert_eq!(items.len(), 1, "source row number must draw one digit");
        Ok(items)
    };
    let check_attack_rows = |items: &[OverlayItem],
                             technique: &lycoris_formats::camp_technique::TechniqueData,
                             ids: [u8; 5],
                             show_costs: bool|
     -> io::Result<()> {
        for (row, id) in ids.into_iter().enumerate().filter(|(_, id)| *id != 15) {
            let cost = number_at(17 + row, i64::from(technique.costs[usize::from(id)]))?;
            assert_eq!(same_sprite(items, &cost[0]), show_costs, "cost row {row}");
            if !show_costs {
                assert!(
                    !items.iter().any(|quad| {
                        quad.kind == cost[0].kind
                            && quad.rect == cost[0].rect
                            && quad.texture.as_ref().map(|texture| texture.key)
                                == cost[0].texture.as_ref().map(|texture| texture.key)
                    }),
                    "companion cost row {row} must contain no replacement digit"
                );
            }
            let ordinal = number_at(7 + row, (row + 1) as i64)?;
            assert!(same_sprite(items, &ordinal[0]), "ordinal row {row}");
            let (mut name, mut images, mut notes) = (Vec::new(), Vec::new(), Vec::new());
            draw_technique_text(
                &mut name,
                &mut images,
                &font,
                None,
                &attacks,
                12 + row,
                &technique.rmf,
                u16::from(id) * 2,
                build,
                false,
                None,
                DisplayMode::SixteenNine,
                &mut 0,
                &mut notes,
            )?;
            shift_member(&mut name, page.aliases[2], DisplayMode::SixteenNine);
            assert!(!name.is_empty(), "source technique {id} must have a name");
            assert!(
                name.iter().all(|quad| same_sprite(items, quad)),
                "name row {row}"
            );
        }
        Ok(())
    };
    let jack_technique = page.technique_archive.select(1, 17, 1)?;
    let jack_rows = [0, 3, 0, 3, 15];
    check_attack_rows(&base, &jack_technique, jack_rows, true)?;
    let mut jack_nonhero = facts;
    jack_nonhero.current_hero = false;
    let (jack_nonhero_items, _, _) = render(&jack_nonhero)?;
    check_attack_rows(&jack_nonhero_items, &jack_technique, jack_rows, false)?;

    // Native Ganz (character 2/style 11) has three available zero-cost moves.
    let mut ganz = facts;
    ganz.character = 2;
    ganz.stats.character = 2;
    ganz.current_hero = false;
    ganz.attacks.style = 11;
    ganz.attacks.weapon_class = 0;
    ganz.attacks.capacity = 0;
    ganz.attacks.configured = None;
    let ganz_technique = page.technique_archive.select(2, 11, 0)?;
    assert_eq!(&ganz_technique.costs[..3], &[0, 0, 0]);
    let ganz_rows = admitted_attack_slots(None, &ganz_technique.costs, 0)?.0;
    assert_eq!(ganz_rows, [0, 1, 2, 15, 15]);
    let (companion_items, _, _) = render(&ganz)?;
    check_attack_rows(&companion_items, &ganz_technique, ganz_rows, false)?;
    ganz.current_hero = true;
    ganz.attacks.weapon_class = 1;
    ganz.attacks.capacity = 9;
    ganz.attacks.configured = Some(ganz_rows);
    let (hero_ganz_items, _, _) = render(&ganz)?;
    check_attack_rows(&hero_ganz_items, &ganz_technique, ganz_rows, true)?;

    facts.attacks.configured = Some([3, 0, 3, 0, 15]);
    let (reordered_attacks, _, _) = render(&facts)?;
    assert_ne!(
        base, reordered_attacks,
        "technique source names and costs follow live configured order"
    );
    facts.attacks.configured = Some([0, 3, 0, 3, 15]);
    facts.commands.page = 1;
    facts.commands.ids = [
        9, 13, 15, 16, 18, 20, 21, 22, 25, 27, 30, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0,
    ];
    facts.commands.count = 11;
    let (other_commands, _, _) = render(&facts)?;
    assert_ne!(
        base, other_commands,
        "Commands names and page heading follow source flag list"
    );
    facts.commands.page = 0;
    facts.commands.ids = [
        1, 2, 3, 4, 5, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    facts.commands.count = 6;
    facts.stats.hp = 777;
    facts.stats.strength = 333;
    facts.equipment[0] = None;
    let (changed, changed_images, _) = render(&facts)?;
    assert_ne!(
        base, changed,
        "live stats and gear rows must change authored quads"
    );
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
        eprintln!("skipped: no GPU adapter for Personal Status capture");
        return Ok(());
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))
        .map_err(io::Error::other)?;
    let mut pass = OverlayPass::new(&device, &queue)?;
    let (width, height) = (1280, 720);
    let placement = Placement::draw_target([width, height])?;
    let mut captures = Vec::new();
    for (label, mut items, images) in [
        ("native", base, base_images),
        ("changed", changed, changed_images),
    ] {
        submission_order(&mut items);
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("P26 original-USA Personal Status source capture"),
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
                label: Some("P26 Personal Status neutral backdrop"),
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
        if let Some(dir) = std::env::var_os("LYCORIS_P26_CAPTURE_DIR") {
            let dir = std::path::PathBuf::from(dir);
            std::fs::create_dir_all(&dir)?;
            let file = std::fs::File::create(dir.join(format!("personal-status-{label}.png")))?;
            let mut encoder = png::Encoder::new(file, width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.write_header()?.write_image_data(&pixels)?;
        }
        captures.push(pixels);
    }
    assert_ne!(captures[0], captures[1], "live facts must alter GPU pixels");
    Ok(())
}

#[path = "tekton_performance.rs"]
mod tekton_performance;

#[path = "transitions.rs"]
mod transitions;

#[path = "skill_preview.rs"]
mod skill_preview;
