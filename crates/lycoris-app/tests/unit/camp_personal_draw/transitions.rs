use super::super::*;
use lycoris_render::paf_draw;
use std::sync::Arc;

// Preserve the former per-object composition as a source-backed oracle for
// the optimization. Compare complete ordered quads and image bytes, not just
// a timing threshold or a synthetic implementation-shaped fixture.
fn original_shell(
    page: &CampPersonalPage,
    plate: &paf::Paf,
    mode: DisplayMode,
    translate: [i16; 2],
) -> io::Result<(Vec<OverlayItem>, Vec<OverlayImage>)> {
    let (mut items, mut images) = (Vec::new(), Vec::new());
    let mut sequence = 0x1a000;
    let evaluated = plate.evaluate(0.0, [0, 0]);
    for (index, primitive) in evaluated.primitives.iter().enumerate() {
        if primitive.hidden(paf::SEED_ATTRIBUTE) {
            continue;
        }
        let Some(word) = primitive.page() else {
            continue;
        };
        let slot = word.texture_slot(0, 10);
        let Some(source) = page.page(slot) else {
            continue;
        };
        let binding = word.binding(paf::PSMT8H);
        let key = TextureKey {
            id: FIRST_KEY
                | (u64::from(slot) << 32)
                | (u64::from(binding.clut_block) << 16)
                | (u64::from(binding.psm) << 8)
                | u64::from(binding.csa),
            revision: 1,
        };
        let dimensions = if let Some(image) =
            images.iter().find(|image: &&OverlayImage| image.key == key)
        {
            image.dimensions
        } else {
            let rgba = source.rgba(&binding, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_PAGE_BYTES)?;
            let dimensions = rgba.dimensions;
            images.push(OverlayImage::new(key, &rgba)?);
            dimensions
        };
        let mut overrides = vec![
            paf_draw::PrimitiveOverride {
                hide: true,
                ..Default::default()
            };
            evaluated.primitives.len()
        ];
        overrides[index] = paf_draw::PrimitiveOverride {
            page: Some(paf_draw::PageRef { key, dimensions }),
            ..Default::default()
        };
        let draw = paf_draw::SequenceDraw {
            paf: plate,
            clock: 0.,
            offset: [0, 0],
            seed: 0,
            priority: primitive
                .depth
                .and_then(|d| u16::try_from(d).ok())
                .unwrap_or(950),
            colour: None,
            scale: None,
            translate,
        };
        let composed = paf_draw::sequence_items_with(&draw, None, sequence, &overrides)?;
        sequence = paf_draw::next_sequence(sequence, &composed);
        let start = items.len();
        items.extend(composed.items);
        camp_dynamic_draw::widen_native_primitive(&mut items[start..], mode, plate, index);
    }
    Ok((items, images))
}

#[test]
fn source_personal_transitions_preserve_original_quads_and_reuse_pixels() -> io::Result<()> {
    let Some(path) = super::source_path() else {
        eprintln!("skipped: set LYCORIS_GAME_SOURCE");
        return Ok(());
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let build = lycoris_formats::build::identify(source.as_ref())?.build;
    let page = CampPersonalPage::load(source.as_ref(), build)?;
    let mut comparisons = 0;
    for (base, entry, exit) in [
        (&page.gear, &page.gear_entry, &page.section_exits[0]),
        (&page.tec_list, &page.tec_list_entry, &page.tec_list_exit),
        (&page.equip_list, &page.equip_entry, &page.equip_exit),
        (
            &page.skill_info[0],
            &page.skill_info[1],
            &page.skill_info[2],
        ),
    ] {
        for mode in [DisplayMode::FourThree, DisplayMode::SixteenNine] {
            for closing in [false, true] {
                for clock in 0..=9 {
                    let mut plate = base.clone();
                    replay_paf_animation(
                        &mut plate,
                        entry,
                        if closing { 9. } else { clock as f32 },
                    );
                    if closing {
                        replay_paf_animation(&mut plate, exit, clock as f32);
                    }
                    let translate = [23, -7];
                    let expected = original_shell(&page, &plate, mode, translate)?;
                    let mut render = || -> io::Result<_> {
                        let (mut items, mut images, mut notes) =
                            (Vec::new(), Vec::new(), Vec::new());
                        draw_shell_at(
                            &mut items,
                            &mut images,
                            &page,
                            &plate,
                            mode,
                            &[],
                            &[],
                            translate,
                            &mut 0x1a000,
                            &mut notes,
                        )?;
                        Ok((items, images))
                    };
                    page.texture_cache.clear();
                    let actual = render()?;
                    assert_eq!(
                        actual, expected,
                        "Camp source transition mode={mode:?} close={closing} clock={clock}"
                    );
                    let repeated = render()?;
                    assert_eq!(repeated, expected);
                    for (first, next) in actual.1.iter().zip(&repeated.1) {
                        assert!(
                            Arc::ptr_eq(&first.pixels, &next.pixels),
                            "static Camp page pixels rebuilt while moving"
                        );
                    }
                    comparisons += 1;
                }
            }
        }
    }
    assert_eq!(comparisons, 160);
    Ok(())
}

#[test]
fn source_skill_description_retains_frame_colour_and_local_glyphs() -> io::Result<()> {
    let Some(path) = super::source_path() else {
        return Ok(());
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let build = lycoris_formats::build::identify(source.as_ref())?.build;
    let page = CampPersonalPage::load(source.as_ref(), build)?;
    let font = Font::load(source.as_ref(), build, &Default::default())?;
    let glyphs = lycoris_formats::rmf::english_glyph_table()?;
    let style = lycoris_engine::message::layout::PageStyle::default();
    let spacing = SpacingTable::new(&font);
    let mut marked_skill = None;
    for id in 1..40 {
        if let Some(raw) = page.skills.packet(id) {
            let packet = MessagePacket::parse(usize::from(id - 1), raw, style, MAX_TOKENS)?;
            if packet
                .simple_page_with_style([0, 0], style, &spacing)
                .text(&glyphs)
                .trim()
                == "Luck Plus"
            {
                marked_skill = Some(id);
                break;
            }
        }
    }
    let id = marked_skill.expect("original USA skill names must identify marked Luck Plus");
    let mut plate = page.skill_info[0].clone();
    replay_paf_animation(&mut plate, &page.skill_info[1], 9.);
    let primitive = plate.evaluate(0., [0, 0]).primitives[2];
    assert_eq!(primitive.position, Some([43, 104]));
    assert_eq!(primitive.colours, Some([0x8007_0c14; 4]));
    let (mut items, mut images, mut notes) = (Vec::new(), Vec::new(), Vec::new());
    draw_shell(
        &mut items,
        &mut images,
        &page,
        &plate,
        DisplayMode::SixteenNine,
        &[2],
        &mut 0,
        &mut notes,
    )?;
    assert!(!items.is_empty(), "PAF132 description frame is retained");
    let before = items.len();
    crate::camp_items_draw::draw_packet_coloured(
        &mut items,
        &mut images,
        &font,
        None,
        &plate,
        3,
        page.skill_descriptions.packet(u16::from(id - 1)),
        page.skill_descriptions.local_tiles(),
        [0, 0],
        FIRST_KEY + 0x1e00_0000 + (u64::from(id) << 8),
        DisplayMode::SixteenNine,
        Some(28),
        None,
        &mut 10,
        &mut notes,
    )?;
    assert!(items.len() > before, "Luck Plus has its source description");
    assert!(
        items[before..]
            .iter()
            .all(|glyph| glyph.corners == [0x8007_0c14; 4]),
        "description cannot use leaked default white"
    );
    assert!(
        !notes.iter().any(|note| note.contains("glyph-missing")),
        "{notes:?}"
    );
    Ok(())
}

fn opened_menu(kind: u8, facts: &CampPersonalPresentation) -> CampMenu {
    use lycoris_engine::world::{
        camp_equipment::{EquipRow, PersonalEquipment},
        camp_personal::TecEdit,
        camp_status_lists::PersonalList,
    };
    let mut menu = CampMenu::default();
    assert!(menu.start(3));
    assert!(menu.select_tag(1));
    assert!(menu.confirm());
    assert!(menu.start_status_party(4, 0));
    assert!(menu.start_status_personal(1));
    menu.personal_facts = Some(facts.clone());
    menu.tick_animation(19.);
    menu.status_personal.as_mut().unwrap().focus = match kind {
        0 => 7,
        1 | 2 => 2 + kind,
        _ => 2,
    };
    // The live parent has an admitted information card before opening a
    // child. Its departing nine-Run animation overlaps the child entry.
    menu.tick_animation(9.);
    let child = menu.status_personal.as_mut().unwrap();
    if kind == 0 {
        assert!(child.open_tec(TecEdit::open([0, 3, 0, 3, 15], 9)));
    } else if kind < 3 {
        let item = if kind == 1 { 165 } else { 331 };
        let mut rows = [EquipRow::default(); 110];
        rows[0] = EquipRow {
            item,
            index: 0,
            subslot: 0,
            equipped: true,
            delta: Some([0; 5]),
        };
        child.open_equipment(PersonalEquipment {
            rows,
            count: 1,
            selected: 0,
            top: 0,
            slot: kind - 1,
            kind,
            old_item: item,
            working: true,
            commit_pending: false,
            clock_bits: 0,
            exit_bits: None,
            move_bits: 0,
            detail_bits: None,
            detail_exit_bits: None,
            scroll: None,
            hand: Default::default(),
        });
    } else {
        let mut list = PersonalList::new(
            true,
            0,
            &lycoris_engine::flags::EventFlags::from_words([0; 256]),
        );
        list.ids[0] = 39;
        list.ranks[0] = 5;
        list.count = 1;
        child.open_list(list);
    }
    menu.tick_animation(0.);
    menu
}

/// A moving-font benchmark, independent of screen placement. The uncached
/// pass drops only immutable source page pixels, retaining the same Tekton
/// glyph cache in both paths so its CPU delta belongs to this repair.
#[test]
fn source_tekton_camp_transitions_reuse_atlases_and_source_pages() -> io::Result<()> {
    use lycoris_render::font_glyphs::{
        BankPalette, CELL_ASPECT, DEFAULT_CELL_SCALE, DEFAULT_CUT, GlyphFont,
    };
    use std::{sync::Mutex, time::Instant};
    let Some(path) = super::source_path() else {
        return Ok(());
    };
    let Some(font_path) = std::env::var_os("LYCORIS_TEST_TEKTON_FONT") else {
        eprintln!("skipped: set LYCORIS_TEST_TEKTON_FONT");
        return Ok(());
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let build = lycoris_formats::build::identify(source.as_ref())?.build;
    let page = CampPersonalPage::load(source.as_ref(), build)?;
    let font = Font::load(source.as_ref(), build, &Default::default())?;
    let mut outline = GlyphFont::load(std::path::Path::new(&font_path), Some(DEFAULT_CUT))?;
    let preparation = Instant::now();
    outline.prepare_mapped_cells(
        [DEFAULT_CELL_SCALE, DEFAULT_CELL_SCALE * CELL_ASPECT],
        BankPalette::DIALOGUE,
        lycoris_render::font_glyphs::CellFormat::SignedDistance,
    )?;
    eprintln!(
        "Camp font cells prepared before entry in {:.3}ms; {}",
        preparation.elapsed().as_secs_f64() * 1000.,
        outline.summary()
    );
    let outline = Mutex::new(outline);
    let raster = GlyphRaster {
        font: &outline,
        cell_scale: [DEFAULT_CELL_SCALE, DEFAULT_CELL_SCALE * CELL_ASPECT],
        format: lycoris_render::font_glyphs::CellFormat::SignedDistance,
    };
    let mut facts = super::tekton_performance::status_facts();
    facts.weapon_level = 99;
    facts.technique_requirements = Some([0; 11]);
    facts.technique_costs = Some(page.technique_archive.select(1, 17, 1)?.costs);
    let render = |menu: &CampMenu| -> io::Result<_> {
        let (mut items, mut images, mut notes) = (Vec::new(), Vec::new(), Vec::new());
        draw(
            &mut items,
            &mut images,
            &page,
            menu,
            &facts,
            DisplayMode::SixteenNine,
            &font,
            Some(&raster),
            &mut notes,
        )?;
        Ok((items, images, notes))
    };
    for kind in 0..4 {
        let mut menu = opened_menu(kind, &facts);
        let mut previous: Option<Vec<OverlayImage>> = None;
        let mut shared = 0;
        let mut cold_times = Vec::new();
        let mut warm_times = Vec::new();
        for _ in 0..=9 {
            page.texture_cache.clear();
            let started = Instant::now();
            let cold = render(&menu)?;
            cold_times.push(started.elapsed().as_secs_f64() * 1000.);
            let started = Instant::now();
            let warm = render(&menu)?;
            warm_times.push(started.elapsed().as_secs_f64() * 1000.);
            assert_eq!(
                cold, warm,
                "texture reuse changes moving text/source pixels"
            );
            for image in &warm.1 {
                if image.sdf.is_some()
                    && let Some(first) = previous
                        .as_ref()
                        .and_then(|previous| previous.iter().find(|first| first.key == image.key))
                {
                    assert!(
                        Arc::ptr_eq(&first.pixels, &image.pixels),
                        "moving Tekton text rebuilt atlas {:#x}",
                        image.key.id
                    );
                    shared += 1;
                }
            }
            previous = Some(warm.1);
            menu.tick_animation(1.);
        }
        assert!(
            shared > 0,
            "moving entry must exercise retained Tekton glyphs"
        );
        cold_times.sort_by(f64::total_cmp);
        warm_times.sort_by(f64::total_cmp);
        eprintln!(
            "Camp transition kind={kind}: {shared} moving atlas buffers reused; source-page uncached median {:.3}ms p95 {:.3}ms; cached median {:.3}ms p95 {:.3}ms (10 frames)",
            cold_times[5], cold_times[9], warm_times[5], warm_times[9]
        );
    }
    Ok(())
}

#[test]
fn source_attack_weapon_armor_and_skill_entry_frames_gpu() -> io::Result<()> {
    use crate::overlay_pass::{COLOUR_FORMAT, OverlayDraw, OverlayPass, read_texture};
    use egui_wgpu::wgpu;
    use lycoris_render::overlay::{Placement, submission_order};
    let Some(path) = super::source_path() else {
        return Ok(());
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let build = lycoris_formats::build::identify(source.as_ref())?.build;
    let page = crate::camp_menu_draw::CampMenuPage::load(source.as_ref(), build)?;
    let items_page = crate::camp_items_draw::CampItemsPage::load(source.as_ref(), build)?;
    let font = Font::load(source.as_ref(), build, &Default::default())?;
    let mut facts = super::tekton_performance::status_facts();
    facts.weapon_level = 99;
    facts.technique_requirements = Some([0; 11]);
    facts.technique_costs = Some(
        TechniqueArchive::load(source.as_ref())?
            .select(1, 17, 1)?
            .costs,
    );
    let party = lycoris_engine::world::camp_presentation::CampPartyCard {
        character: facts.character,
        level: facts.stats.level,
        hp: facts.stats.hp,
        max_hp: facts.stats.max_hp,
        name_words: facts.name_words,
        experience_group: facts.experience_group,
        total_experience: facts.total_experience,
        skill: facts.stats.skill,
        skill_rank: facts.stats.skill_rank,
        skill_known: facts.stats.skill_known,
        face_variant: 0,
        leader: true,
        ailment: 0,
    };
    let presentation = lycoris_engine::world::camp_presentation::CampPresentation {
        party: [Some(party), None, None, None, None],
        current_character: 1,
        money: 548444,
        vp_gauge: 99,
        clock: 12 * 216_000,
    };
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
        eprintln!("skipped: no GPU adapter for source Camp entry frames");
        return Ok(());
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))
        .map_err(io::Error::other)?;
    let mut pass = OverlayPass::new(&device, &queue)?;
    let (width, height) = (1280, 720);
    let placement = Placement::draw_target([width, height])?;
    for (kind, label) in ["attack", "weapon", "armor", "skills"]
        .into_iter()
        .enumerate()
    {
        let mut menu = opened_menu(kind as u8, &facts);
        assert!(page.cursor_layout.run_top_rows(&mut menu, 19.));
        assert!(menu.run_native_cursor(&page.cursor_layout, true, 1.));
        let mut retained_corner = None;
        for clock in 0..=9 {
            let (mut items, mut images, mut notes) = (Vec::new(), Vec::new(), Vec::new());
            crate::camp_menu_draw::draw_full(
                &mut items,
                &mut images,
                &page,
                Some(&items_page),
                &menu,
                Some(&presentation),
                DisplayMode::SixteenNine,
                &font,
                None,
                &mut notes,
            )?;
            // The live presenter separately composes equipment's comment
            // and optional detail card after the Personal page.
            crate::camp_items_draw::draw(
                &mut items,
                &mut images,
                &items_page,
                &page,
                None,
                &menu,
                DisplayMode::SixteenNine,
                &font,
                None,
                &mut notes,
            )?;
            assert!(
                !notes
                    .iter()
                    .any(|note| note.contains("page-missing") || note.contains("glyph-missing")),
                "{label}/{clock}: {notes:?}"
            );
            submission_order(&mut items);
            let target = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Playtest3 source Camp transition"),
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
                    label: Some("Camp transition retained-field witness backdrop"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: 0.45,
                                g: 0.37,
                                b: 0.25,
                                a: 1.,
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
            let corner: [u8; 4] = pixels[..4].try_into().unwrap();
            if let Some(expected) = retained_corner {
                assert_eq!(
                    corner, expected,
                    "{label}/{clock}: child entry changes the full Camp parent's retained-field corner"
                );
            } else {
                retained_corner = Some(corner);
            }
            assert!(
                pixels.chunks_exact(4).any(|pixel| pixel != corner),
                "{label}/{clock}: full Camp frame is a solid colour"
            );
            if let Some(dir) = std::env::var_os("LYCORIS_PLAYTEST3_CAMP_CAPTURE_DIR") {
                let dir = std::path::PathBuf::from(dir);
                std::fs::create_dir_all(&dir)?;
                let file =
                    std::fs::File::create(dir.join(format!("{label}-entry-{clock:02}.png")))?;
                let mut png = png::Encoder::new(file, width, height);
                png.set_color(png::ColorType::Rgba);
                png.set_depth(png::BitDepth::Eight);
                png.write_header()?.write_image_data(&pixels)?;
            }
            menu.tick_animation(1.);
            assert!(page.cursor_layout.run_top_rows(&mut menu, 1.));
            assert!(menu.run_native_cursor(&page.cursor_layout, true, 1.));
        }
    }
    Ok(())
}
