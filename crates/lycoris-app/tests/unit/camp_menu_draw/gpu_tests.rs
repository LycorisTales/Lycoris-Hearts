use super::*;

/// The source art enters the same GPU overlay pass as a presented frame.
/// `LYCORIS_APP_TEST_OUTPUT` writes two comparison PNGs; the activation
/// is synthetic because the frozen Main Camp savestate is not executed.
#[test]
fn actual_usa_top_menu_gpu_capture_changes_with_native_tag() -> io::Result<()> {
    use crate::overlay_pass::{COLOUR_FORMAT, OverlayDraw, OverlayPass, read_texture};
    use egui_wgpu::wgpu;
    use lycoris_render::overlay::Placement;
    let Some(references) = std::env::var_os("LYCORIS_APP_REFERENCES") else {
        eprintln!("skipped: set LYCORIS_APP_REFERENCES for the camp reference comparison");
        return Ok(());
    };
    let path = std::env::var_os("LYCORIS_GAME_SOURCE")
        .map(std::path::PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_SOURCE is required with camp references"))?;
    let facts_path = std::path::PathBuf::from(references).join("camp/facts.json");
    let raw: serde_json::Value =
        serde_json::from_slice(&std::fs::read(facts_path)?).map_err(io::Error::other)?;
    let config_hex = raw["config_hex"]
        .as_str()
        .ok_or_else(|| io::Error::other("camp fixture config_hex is required"))?;
    if config_hex.len() != 0x870 * 2 || !config_hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(io::Error::other(
            "camp fixture config_hex must encode exactly 0x870 bytes",
        ));
    }
    let byte = |offset: usize| -> io::Result<u8> {
        u8::from_str_radix(&config_hex[offset * 2..offset * 2 + 2], 16).map_err(io::Error::other)
    };
    let weapon_level = u16::from_le_bytes([byte(0x468)?, byte(0x469)?]);
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let page = CampMenuPage::load(source.as_ref(), GameBuild::Usa)?;
    let font = Font::load(
        source.as_ref(),
        GameBuild::Usa,
        &lycoris_formats::font::Limits::default(),
    )?;
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
        .map_err(io::Error::other)?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))
        .map_err(io::Error::other)?;
    let mut pass = OverlayPass::new(&device, &queue)?;
    let mut captures = Vec::new();
    for (tag, width, height, clock, status, personal, volty, tec) in [
        (1u8, 640u32, 480u32, 19.0f32, false, false, false, false),
        (2, 640, 480, 19.0, false, false, false, false),
        (1, 640, 480, 6.0, false, false, false, false),
        (1, 1280, 720, 6.0, false, false, false, false),
        (1, 1280, 720, 6.0, true, false, false, false),
        (1, 1280, 720, 6.0, false, true, false, false),
        // Settled entry for side-by-side review with `Camp - Character Status`.
        (1, 1280, 720, 30.0, false, true, false, false),
        // Nested Volty view for review with `Camp - Status Volty`.
        (1, 1280, 720, 30.0, false, true, true, false),
        // Nested attack editing after one pick (no original reference).
        (1, 1280, 720, 30.0, false, true, false, true),
    ] {
        // The live presenter maps plane quads over its whole scene
        // viewport, as the console draw target does before its final blit.
        let placement = Placement::draw_target([width, height])?;
        let mut menu = CampMenu::default();
        assert!(menu.start(3));
        menu.reset_top_row_points();
        assert!(menu.select_tag(tag));
        if status || personal {
            assert!(menu.confirm());
            assert!(menu.start_status_party(4, 0));
        }
        if personal {
            assert!(menu.start_status_personal(1));
        }
        menu.tick_animation(clock);
        if volty {
            let personal = menu.status_personal.as_mut().unwrap();
            personal.focus = 13;
            assert!(personal.open_volty());
            menu.tick_animation(12.0);
        }
        // Source costs, hero skill rows and Jack's frozen class-1 weapon
        // level (config +0x468) for the editing variant.
        let technique = lycoris_formats::camp_technique::TechniqueArchive::load(source.as_ref())?
            .select(1, 17, 1)?;
        let requirements =
            lycoris_session_assets::item_window::read_hero_skill_requirements(source.as_ref())?[0];
        if tec {
            let personal = menu.status_personal.as_mut().unwrap();
            personal.focus = 7;
            let mut edit = lycoris_engine::world::camp_personal::TecEdit::open([0, 3, 0, 3, 15], 9);
            assert!(edit.add(1, &technique.costs, &requirements, weapon_level));
            assert!(personal.open_tec(edit));
            menu.tick_animation(12.0);
        }
        // Frozen `Main Camp.p2s` personal/config words were decoded from
        // the original USA EE image. Activation is synthetic; these facts
        // are not fabricated renderer values.
        let rows = raw["party"]
            .as_array()
            .ok_or_else(|| io::Error::other("original party facts absent"))?;
        let mut party = [None; 5];
        for row in rows {
            let number = |key: &str| row[key].as_i64().unwrap_or(0);
            let slot = usize::try_from(number("slot")).map_err(io::Error::other)?;
            let mut name_words = [0u16; 16];
            if let Some(words) = row["name_words"].as_array() {
                for (index, word) in words.iter().take(16).enumerate() {
                    name_words[index] =
                        u16::try_from(word.as_u64().unwrap_or(0)).map_err(io::Error::other)?;
                }
            }
            party[slot] = Some(lycoris_engine::world::camp_presentation::CampPartyCard {
                character: u16::try_from(number("character")).map_err(io::Error::other)?,
                level: u8::try_from(number("level")).map_err(io::Error::other)?,
                hp: u32::try_from(number("hp")).map_err(io::Error::other)?,
                max_hp: u32::try_from(
                    (number("max_hp_base") + number("max_hp_modifier"))
                        .clamp(0, number("max_hp_cap")),
                )
                .map_err(io::Error::other)?,
                name_words,
                experience_group: u8::try_from(number("experience_group"))
                    .map_err(io::Error::other)?,
                total_experience: i32::try_from(number("total_experience"))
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
        let first_prefix = rows[0]["prefix_hex"]
            .as_str()
            .ok_or_else(|| io::Error::other("original hero personal prefix absent"))?;
        let vp_gauge = u8::from_str_radix(&first_prefix[0x24 * 2..0x24 * 2 + 2], 16)
            .map_err(io::Error::other)?;
        let facts = CampPresentation {
            party,
            current_character: 1,
            money: rows[0]["money"].as_i64().unwrap_or(0),

            clock: 12 * 216_000,
            vp_gauge,
        };
        if personal {
            let jack = facts.party[0].ok_or_else(|| io::Error::other("original Jack absent"))?;
            // Values recovered from Main Camp EE personal prefix and the
            // original USA item table; see reference-review receipt.
            menu.personal_facts = Some(
                lycoris_engine::world::camp_personal::CampPersonalPresentation {
                    character: jack.character,
                    // Frozen Main Camp cfg+0x834 words 0x10001/0xF7/0xDA/0x2: Jack leads.
                    leader: true,
                    party_count: 4,
                    technique_costs: None,
                    // Main Camp shows Commands: Jack is cfg+0x830 with flag 319.
                    commands_available: true,
                    current_hero: true,
                    // `Camp - Status Volty` shows Jack's second row named.
                    volty_second_row: volty.then_some(true),
                    ailment: 0,
                    weapon_level,
                    technique_requirements: Some(requirements),
                    name_words: jack.name_words,
                    experience_group: jack.experience_group,
                    total_experience: jack.total_experience,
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
                            1, 2, 3, 4, 5, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                            0, 0, 0, 0, 0, 0,
                        ],
                        count: 6,
                    },
                    stats: lycoris_engine::message::camp_windows::PartyCharacterInfo {
                        character: jack.character,
                        level: jack.level,
                        experience_left: 16536,
                        hp: jack.hp,
                        max_hp: jack.max_hp,
                        strength: 321,
                        defense: 301,
                        evasion: 222,
                        luck: 228,
                        skill: jack.skill,
                        skill_rank: jack.skill_rank,
                        skill_known: false,
                        face_variant: 0,
                    },
                },
            );
        }
        let (mut items, mut images, mut notes) = (Vec::new(), Vec::new(), Vec::new());
        draw(
            &mut items,
            &mut images,
            &page,
            &menu,
            Some(&facts),
            view::DisplayMode::SixteenNine,
            &font,
            None,
            &mut notes,
        )?;
        if personal {
            assert!(
                !notes
                    .iter()
                    .any(|note| note.starts_with("[overlay.camp-personal-unreadable]")),
                "authentic PersonalStatus source and facts must reach the full compositor"
            );
        }
        lycoris_render::overlay::submission_order(&mut items);
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("P16 synthetic camp top source capture"),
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
                label: Some("P16 neutral backdrop"),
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
            let name = if tec {
                format!("camp-personal-tec-edit-full-{width}x{height}-t{clock:.0}.png")
            } else if volty {
                format!("camp-personal-volty-full-{width}x{height}-t{clock:.0}.png")
            } else if personal {
                format!("camp-personal-full-{width}x{height}-t{clock:.0}.png")
            } else if status {
                format!("camp-status-first-{width}x{height}-t{clock:.0}.png")
            } else {
                format!("camp-top-tag-{tag}-{width}x{height}-t{clock:.0}.png")
            };
            let file = std::fs::File::create(dir.join(name))?;
            let mut encoder = png::Encoder::new(file, width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.write_header()?.write_image_data(&pixels)?;
        }
        captures.push(pixels);
    }
    assert_ne!(
        captures[0], captures[1],
        "selected source PAF layer must alter GPU pixels"
    );
    assert_ne!(
        captures[4], captures[5],
        "PersonalStatus must replace the first Status page"
    );
    Ok(())
}
