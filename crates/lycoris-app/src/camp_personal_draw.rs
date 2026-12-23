use std::io;

use lycoris_core::GameBuild;
use lycoris_engine::{
    message::{MessagePacket, layout::SpacingTable},
    world::{camp_personal::CampPersonalPresentation, game_mode::CampMenu},
};
use lycoris_formats::{camp_technique::TechniqueArchive, font::Font, paf, source::AssetSource};
use lycoris_render::{
    overlay::{self, OverlayImage, OverlayItem, TextureKey, TextureRef},
    sprites,
    view::DisplayMode,
};
use lycoris_session_assets::item_window::{
    ItemDescriptions, ItemIcons, ItemNameWords, read_icon_page, read_texture_page,
};

use crate::{
    camp_dynamic_draw::{self, CampSkillMessages},
    item_window_draw::{camp_text_style, primitives, replay_paf_animation},
    live_message::{GlyphRaster, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_TOKENS},
};

#[path = "camp_abilities_draw.rs"]
pub(crate) mod abilities;
use abilities::{draw_abilities, draw_customize};

const FIRST_KEY: u64 = 0xC51A_0000_0000_0000;
/// PAF290 objects 0x18/0x19 (primitives 23 and 24): where the Commands
/// window's L1/R1 change icons stand.
const COMMAND_CHANGE_ICONS: usize = 23;
/// The Commands list's entry, in list ticks: its input gate opens here
/// (`PersonalList::accepts_input`), as its animations stop.
const COMMAND_LIST_ENTRY: f32 = 9.0;
const PERSONAL_LIVE_INDICES: &[usize] = &[
    1, 3, 4, 6, 8, 9, 10, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 24, 25, 26, 27, 28, 29, 30, 31,
];

pub struct CampPersonalPage {
    shell: paf::Paf,
    entry: paf::Paf,
    gear: paf::Paf,
    gear_entry: paf::Paf,
    attacks: paf::Paf,
    attacks_entry: paf::Paf,
    commands: paf::Paf,
    commands_entry: paf::Paf,
    volty: paf::Paf,
    volty_entry: paf::Paf,

    section_exits: [paf::Paf; 3],
    volty_lift: paf::Paf,
    volty_drop: paf::Paf,

    sinfo: paf::Paf,
    sinfo_entry: paf::Paf,
    sinfo_exit: paf::Paf,
    sinfo_alias: i16,
    personal_info: [paf::Paf; 3],
    personal_info_alias: i16,
    skill_descriptions: lycoris_session_assets::item_window::ItemDescriptions,
    item_descriptions: lycoris_session_assets::item_window::ItemDescriptions,

    tec_list: paf::Paf,
    tec_list_entry: paf::Paf,
    tec_list_exit: paf::Paf,
    tec_list_alias: i16,
    equip_list: paf::Paf,
    equip_entry: paf::Paf,
    equip_exit: paf::Paf,
    equip_alias: i16,
    equip_scroll: [paf::Paf; 3],
    equip_hand: [paf::Paf; 3],
    equip_hand_alpha: u32,

    tag: paf::Paf,
    tag_entry: paf::Paf,
    /// The face swap's members 0x38..0x40, by member id.
    tag_face_swap: Vec<(u16, paf::Paf)>,

    change_icons: [(paf::Paf, paf::Paf); 2],
    faces: lycoris_session_assets::item_window::FaceIcons,

    aliases: [i16; 6],
    item_names: ItemNameWords,
    item_icons: ItemIcons,
    icon_page: paf::TexturePageImage,
    sword_page: paf::TexturePageImage,
    pages: [(u16, paf::TexturePageImage); 3],
    texture_cache: crate::camp_menu_draw::CampTextureCache,
    skills: CampSkillMessages,
    labels: ItemDescriptions,
    tactics_names: ItemDescriptions,
    tactics_descriptions: ItemDescriptions,
    skill_list: [paf::Paf; 3],
    skill_scroll: [paf::Paf; 3],
    skill_info: [paf::Paf; 3],
    skill_info_alias: i16,
    skill_list_alias: i16,
    command_lift: paf::Paf,
    command_drop: paf::Paf,
    command_page: paf::Paf,
    command_scroll: [paf::Paf; 3],
    command_detail: [paf::Paf; 3],
    command_detail_alias: i16,
    thresholds: Vec<i32>,
    queer_icons: camp_dynamic_draw::QueerIcons,
    technique_archive: TechniqueArchive,
    build: GameBuild,
}
impl CampPersonalPage {
    pub fn load(source: &dyn AssetSource, build: GameBuild) -> io::Result<Self> {
        let archive = paf::read_archive(source, 5, MAX_PAGE_BYTES)?
            .ok_or_else(|| io::Error::other("camp personal PAF5 absent"))?;
        let limits = paf::Limits::default();
        let shell = archive
            .member(512, &limits)?
            .ok_or_else(|| io::Error::other("camp personal PAF512 absent"))?;
        let entry = archive
            .member(280, &limits)?
            .ok_or_else(|| io::Error::other("camp personal PAF280 absent"))?;
        let gear = archive
            .member(170, &limits)?
            .ok_or_else(|| io::Error::other("camp gear PAF170 absent"))?;
        let gear_entry = archive
            .member(172, &limits)?
            .ok_or_else(|| io::Error::other("camp gear PAF172 absent"))?;
        let attacks = archive
            .member(190, &limits)?
            .ok_or_else(|| io::Error::other("camp attacks PAF190 absent"))?;
        let attacks_entry = archive
            .member(192, &limits)?
            .ok_or_else(|| io::Error::other("camp attacks PAF192 absent"))?;
        let commands = archive
            .member(290, &limits)?
            .ok_or_else(|| io::Error::other("camp commands PAF290 absent"))?;
        let commands_entry = archive
            .member(292, &limits)?
            .ok_or_else(|| io::Error::other("camp commands PAF292 absent"))?;
        let kods = archive.kods()?;
        let mut aliases = [0i16; 6];
        for (slot, id) in [512usize, 170, 190, 290, 210, 50].into_iter().enumerate() {
            if kods.has_second_table {
                aliases[slot] = kods.raw(id, true)? as i16;
            }
        }
        let member = |id: usize| {
            archive
                .member(id, &limits)?
                .ok_or_else(|| io::Error::other(format!("camp Personal PAF{id} absent")))
        };

        let equip_hand_alpha = member(2)?.evaluate(0.0, [0, 0]).primitives[0]
            .colours
            .ok_or_else(|| io::Error::other("PAF2 cursor colour absent"))?[0]
            & 0xff00_0000;
        let tag = member(50)?;
        let tag_entry = member(52)?;
        let mut tag_face_swap = Vec::new();
        for id in [0x38u16, 0x3a, 0x3c, 0x3e, 0x40] {
            if let Some(swap) = archive.member(usize::from(id), &limits)? {
                tag_face_swap.push((id, swap));
            }
        }
        let section_exits = [member(174)?, member(194)?, member(294)?];
        let (volty_lift, volty_drop) = (member(216)?, member(218)?);
        let (sinfo, sinfo_entry, sinfo_exit) = (member(200)?, member(202)?, member(204)?);
        let sinfo_alias = if kods.has_second_table {
            kods.raw(200, true)? as i16
        } else {
            0
        };
        let (tec_list, tec_list_entry, tec_list_exit) = (member(180)?, member(182)?, member(184)?);
        let tec_list_alias = if kods.has_second_table {
            kods.raw(180, true)? as i16
        } else {
            0
        };
        let change_icons = [(member(516)?, member(520)?), (member(518)?, member(522)?)];
        let (equip_list, equip_entry, equip_exit) = (member(140)?, member(142)?, member(144)?);
        let equip_alias = if kods.has_second_table {
            kods.raw(140, true)? as i16
        } else {
            0
        };
        let equip_scroll = [member(146)?, member(148)?, member(150)?];
        let equip_hand = [member(360)?, member(362)?, member(364)?];
        let volty = archive
            .member(210, &limits)?
            .ok_or_else(|| io::Error::other("camp Volty PAF210 absent"))?;
        let volty_entry = archive
            .member(212, &limits)?
            .ok_or_else(|| io::Error::other("camp Volty PAF212 absent"))?;

        let label_rmf = lycoris_session_assets::item_window::read_message_data(source, 5)?;
        let labels = ItemDescriptions::from_rmf(&label_rmf, build)?;
        let tactics_names = ItemDescriptions::load_member(source, build, 1, 3)?;
        Ok(Self {
            shell,
            entry,
            gear,
            gear_entry,
            attacks,
            attacks_entry,
            commands,
            commands_entry,
            volty,
            volty_entry,
            section_exits,
            volty_lift,
            volty_drop,
            sinfo,
            sinfo_entry,
            sinfo_exit,
            sinfo_alias,
            personal_info: [member(272)?, member(274)?, member(276)?],
            personal_info_alias: if kods.has_second_table {
                kods.raw(272, true)? as i16
            } else {
                0
            },
            skill_descriptions: lycoris_session_assets::item_window::ItemDescriptions::load_member(
                source, build, 1, 6,
            )?,
            item_descriptions: lycoris_session_assets::item_window::ItemDescriptions::load(
                source, build,
            )?,
            tec_list,
            tec_list_entry,
            tec_list_exit,
            tec_list_alias,
            equip_list,
            equip_entry,
            equip_exit,
            equip_alias,
            equip_scroll,
            equip_hand,
            equip_hand_alpha,
            tag,
            tag_entry,
            tag_face_swap,
            change_icons,
            faces: lycoris_session_assets::item_window::FaceIcons::load(source)?,
            aliases,
            item_names: ItemNameWords::load(source, build)?,
            item_icons: ItemIcons::load(source)?,
            icon_page: read_icon_page(source)?,
            sword_page: read_texture_page(source, 0, 36)?,
            pages: [
                // The character tag's PAF 50 portrait frames sample slot 1 (disc 190/1),
                // as CampMenuPage binds it for the clock.
                (1, read_texture_page(source, 1, 1)?),
                (10, read_texture_page(source, 0, 31)?),
                (11, read_texture_page(source, 0, 35)?),
            ],
            skills: CampSkillMessages::load(source, build)?,
            labels,
            tactics_names,
            tactics_descriptions: ItemDescriptions::load_member(source, build, 1, 4)?,
            skill_list: [member(530)?, member(532)?, member(534)?],
            skill_scroll: [member(536)?, member(538)?, member(540)?],
            skill_info: [member(132)?, member(100)?, member(102)?],
            skill_info_alias: if kods.has_second_table {
                kods.raw(132, true)? as i16
            } else {
                0
            },
            skill_list_alias: if kods.has_second_table {
                kods.raw(530, true)? as i16
            } else {
                0
            },
            texture_cache: crate::camp_menu_draw::CampTextureCache::default(),
            command_lift: member(296)?,
            command_page: member(316)?,
            // The Commands list's scroll animations: reset 314, down 300,
            // up 302.
            command_scroll: [member(314)?, member(300)?, member(302)?],
            command_detail: [member(524)?, member(6)?, member(8)?],
            command_detail_alias: if kods.has_second_table {
                kods.raw(524, true)? as i16
            } else {
                0
            },
            command_drop: member(298)?,
            thresholds: camp_dynamic_draw::load_experience_thresholds(source)?,
            queer_icons: camp_dynamic_draw::QueerIcons::builtin(),
            technique_archive: TechniqueArchive::load(source)?,
            build,
        })
    }
    fn page(&self, slot: u16) -> Option<&paf::TexturePageImage> {
        self.pages
            .iter()
            .find(|(held, _)| *held == slot)
            .map(|(_, page)| page)
    }
    fn next_experience(&self, facts: &CampPersonalPresentation) -> i64 {
        if facts.stats.level >= 99 {
            return 0;
        }
        let threshold = if facts.experience_group >= 3 {
            0
        } else {
            self.thresholds
                [usize::from(facts.experience_group) * 99 + usize::from(facts.stats.level)]
        };
        i64::from(threshold.wrapping_sub(facts.total_experience))
    }
}

fn draw_shell(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampPersonalPage,
    plate: &paf::Paf,
    mode: DisplayMode,
    suppressed: &[usize],
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    draw_shell_at(
        items,
        images,
        page,
        plate,
        mode,
        suppressed,
        &[],
        [0, 0],
        sequence,
        diagnostics,
    )
}

#[allow(clippy::too_many_arguments)]
fn draw_shell_at(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampPersonalPage,
    plate: &paf::Paf,
    mode: DisplayMode,
    suppressed: &[usize],
    shown: &[usize],
    translate: [i16; 2],
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    let before = items.len();
    let evaluated = plate.evaluate(0.0, [0, 0]);
    for (index, primitive) in evaluated.primitives.iter().enumerate() {
        if suppressed.contains(&index)
            || (primitive.hidden(paf::SEED_ATTRIBUTE) && !shown.contains(&index))
        {
            continue;
        }
        let Some(word) = primitive.page() else {
            continue;
        };
        let slot = word.texture_slot(0, 10);
        let Some(source) = page.page(slot) else {
            diagnostics.push(format!(
                "[overlay.personal-page-missing] PAF512 object{} slot {slot}",
                index + 1
            ));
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
        let dimensions = page.texture_cache.publish(images, key, source, &binding)?;
        let (Some(uv), Some(size)) = (primitive.source_uv, primitive.size) else {
            continue;
        };
        if size.contains(&0) {
            continue;
        }
        let texture = TextureRef {
            key,
            uv: sprites::page_uv(uv, size, dimensions)?,
        };
        let mut placed = *primitive;
        if let Some(position) = placed.position {
            placed.position = Some([
                position[0].wrapping_add(translate[0]),
                position[1].wrapping_add(translate[1]),
            ]);
        }
        let priority = primitive
            .depth
            .and_then(|depth| u16::try_from(depth).ok())
            .unwrap_or(950);
        if let Some(mut item) = sprites::paf_item(&placed, 0, Some(texture), priority, *sequence)? {
            if primitive.attribute(0) & paf::ATTRIBUTE_WIDE_SCALE != 0 {
                camp_dynamic_draw::widen_plane_items(std::slice::from_mut(&mut item), mode);
            }
            items.push(item);
            *sequence = sequence.saturating_add(1);
        }
    }
    Ok(items.len() - before)
}

/// Applies one member's Kods 16:9 alias after its quads were composed and
/// squeezed. Every primitive of PAF512/170/190/290/210 carries bit27, so the
/// pre-squeeze X alias lands as `alias * wide scale` in the plane.
fn shift_member(items: &mut [OverlayItem], alias: i16, mode: DisplayMode) {
    if mode != DisplayMode::SixteenNine || alias == 0 {
        return;
    }
    let dx = f64::from(alias) * f64::from(mode.overlay_horizontal_scale());
    for item in items {
        if item.space != lycoris_render::overlay::Space::Plane {
            continue;
        }
        // `rect` is [x, y, width, height]; only the origin moves.
        item.rect[0] += dx;
        if let lycoris_render::overlay::OverlayKind::ScriptSprite { points, .. } = &mut item.kind {
            for point in points {
                point[0] = (f64::from_bits(point[0]) + dx).to_bits();
            }
        }
    }
}

/// The additive offset an animation member has reached at `clock`: every
/// Personal window animation moves all of its objects together.
fn paf_offset(animation: &paf::Paf, clock: f32) -> [i16; 2] {
    animation
        .evaluate(clock.min(f32::from(animation.duration)), [0, 0])
        .primitives
        .first()
        .and_then(|primitive| primitive.position)
        .unwrap_or([0, 0])
}

/// Move composed plane items by a plane offset; x takes the 16:9 squeeze.
fn translate_items(items: &mut [OverlayItem], offset: [i16; 2], mode: DisplayMode) {
    if offset == [0, 0] {
        return;
    }
    let dx = f64::from(offset[0]) * f64::from(mode.overlay_horizontal_scale());
    let dy = f64::from(offset[1]);
    for item in items {
        if item.space != lycoris_render::overlay::Space::Plane {
            continue;
        }
        item.rect[0] += dx;
        item.rect[1] += dy;
        if let lycoris_render::overlay::OverlayKind::ScriptSprite { points, .. } = &mut item.kind {
            for point in points {
                point[0] = (f64::from_bits(point[0]) + dx).to_bits();
                point[1] = (f64::from_bits(point[1]) + dy).to_bits();
            }
        }
    }
}

/// The nested Volty view's lift (PAF216) and, once Circle closed it, drop
/// (PAF218) over the settled entry.
fn volty_nested_offset(
    page: &CampPersonalPage,
    child: &lycoris_engine::world::game_mode::StatusPersonalChild,
) -> [i16; 2] {
    let Some(volty) = child.volty else {
        return [0, 0];
    };
    let lift = paf_offset(&page.volty_lift, volty.lift_clock());
    let drop = volty
        .drop_clock()
        .map_or([0, 0], |clock| paf_offset(&page.volty_drop, clock));
    [lift[0] + drop[0], lift[1] + drop[1]]
}

fn section_exit_offset(
    exit: &paf::Paf,
    child: &lycoris_engine::world::game_mode::StatusPersonalChild,
    section: PersonalSection,
) -> Option<[i16; 2]> {
    match child.section_exit_clock(section) {
        Some(clock) if clock >= f32::from(exit.duration) => None,
        Some(clock) => Some(paf_offset(exit, clock)),
        None => Some([0, 0]),
    }
}

fn section_entry_clock(
    child: &lycoris_engine::world::game_mode::StatusPersonalChild,
    section: PersonalSection,
) -> f32 {
    match child.sections_rebuild_clock() {
        Some(clock) if child.rebuilt_target != Some(section) => clock,
        _ => child.entry_clock(),
    }
}

fn recolour_corners(items: &mut [OverlayItem], corners: [u32; 4]) {
    for item in items {
        item.corners = corners;
    }
}

fn recolour(items: &mut [OverlayItem], colour: u32) {
    for item in items {
        item.corners = [colour; 4];
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_technique_text(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    plate: &paf::Paf,
    index: usize,
    rmf: Option<&[u8]>,
    packet_id: u16,
    build: GameBuild,
    blank: bool,
    pitch: Option<i32>,
    pool: Option<&lycoris_engine::message::text_pool::CampMsgText>,
    mode: DisplayMode,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    // `None`: an empty technique slot. The game still sets the technique
    // message to whatever message the lookup holds; which text that shows is
    // unknown, so it is left out.
    let Some(rmf) = rmf else {
        return Ok(());
    };
    // The engine's text pool gave the message no slot: no sprites.
    if pool.is_some_and(|text| !text.shown()) {
        return Ok(());
    }
    let dropped = pool.map(|text| text.dropped_set());
    let primitive = primitives(plate).get(index).copied().ok_or_else(|| {
        io::Error::other(format!("camp technique text object {} absent", index + 1))
    })?;
    let asset = lycoris_session_assets::message_asset_from_rmf(rmf, packet_id, build)?
        .ok_or_else(|| io::Error::other(format!("camp technique packet {packet_id} absent")))?;
    let style = camp_text_style(primitive.scale);
    let metrics = SpacingTable::new(font);
    let packet = MessagePacket::parse(usize::from(packet_id), &asset.packet, style, MAX_TOKENS)?;
    let mut laid = match (&dropped, blank) {
        (Some(dropped), false) => packet.simple_page_dropping([0, 0], style, &metrics, dropped),
        _ => packet.simple_page_with_style([0, 0], style, &metrics),
    };
    if blank {
        let Some(question) = font.glyph_for_shift_jis(0x4881) else {
            return Err(io::Error::other("font has no 0x8148 question glyph"));
        };
        let count = laid
            .lines
            .iter()
            .map(|line| line.glyphs.len())
            .sum::<usize>()
            .min(20);
        // The rewritten packet keeps the RMF packet header: glyph count, then
        // an empty speaker table.
        let mut masked = Vec::with_capacity(8 + 2 * (count + 1));
        masked.extend_from_slice(&(count as u32).to_le_bytes());
        masked.extend_from_slice(&0u32.to_le_bytes());
        for _ in 0..count {
            masked.extend_from_slice(&question.to_le_bytes());
        }
        masked.extend_from_slice(&[0, 0]);
        let packet = MessagePacket::parse(usize::from(packet_id), &masked, style, MAX_TOKENS)?;
        // The question-mark SJIS message as the pool left it: its question
        // marks with no cell are left out.
        laid = match &dropped {
            Some(dropped) => packet.simple_page_dropping([0, 0], style, &metrics, dropped),
            None => packet.simple_page_with_style([0, 0], style, &metrics),
        };
    }
    if let Some(pitch) = pitch {
        lycoris_engine::message::camp_windows::change_lines_pitch(&mut laid, pitch);
    }
    let start = items.len();
    camp_dynamic_draw::draw_laid_with_local(
        items,
        images,
        font,
        asset.local_tiles.as_deref(),
        raster,
        plate,
        index,
        [0, 0],
        laid,
        FIRST_KEY + 0x0900_0000 + (((u64::from(packet_id) << 1) + u64::from(blank)) << 4),
        None,
        crate::item_window_draw::camp_text_bank(),
        sequence,
        diagnostics,
    )?;
    camp_dynamic_draw::widen_native_primitive(&mut items[start..], mode, plate, index);
    Ok(())
}

#[allow(clippy::too_many_arguments)]

fn draw_equipment_list(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampPersonalPage,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    list: &lycoris_engine::world::camp_equipment::PersonalEquipment,
    text: &lycoris_engine::world::game_mode::CampText,
    mode: DisplayMode,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    // The equipment list's rows as the engine's text pool left them
    // (object = index + 1).
    let pool = |object| {
        text.message(
            lycoris_engine::world::game_mode::CampWindowKey::EquipList,
            object,
        )
    };
    let start = items.len();
    let mut plate = page.equip_list.clone();
    replay_paf_animation(&mut plate, &page.equip_entry, list.clock());
    let mut rows: Vec<_> = list.rows[usize::from(list.top)..usize::from(list.count)]
        .iter()
        .take(8)
        .collect();
    if let Some((top, down, clock)) = list.scroll {
        plate = page.equip_scroll[0].clone();
        replay_paf_animation(
            &mut plate,
            &page.equip_scroll[if down { 1 } else { 2 }],
            f32::from_bits(clock),
        );
        rows = list.rows[usize::from(top)..usize::from(list.count)]
            .iter()
            .take(8)
            .collect();
        let incoming = if down { list.top + 7 } else { list.top };
        rows.push(&list.rows[usize::from(incoming)]);
    }
    let mut hidden: Vec<usize> = (4..=39).collect();
    hidden.push(2);
    let shown: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter_map(|(i, row)| row.equipped.then_some(31 + i))
        .collect();
    hidden.retain(|index| !shown.contains(index));
    draw_shell_at(
        items,
        images,
        page,
        &plate,
        mode,
        &hidden,
        &shown,
        [0, 0],
        sequence,
        diagnostics,
    )?;
    draw_label_pooled(
        items,
        images,
        page,
        &plate,
        font,
        raster,
        mode,
        sequence,
        diagnostics,
        2,
        14,
        pool(3).as_ref(),
    )?;
    for (row, item) in rows.into_iter().enumerate() {
        let text_start = items.len();
        camp_dynamic_draw::draw_pool_words(
            items,
            images,
            font,
            raster,
            &plate,
            4 + row,
            [0, 0],
            &page.item_names.words(item.item),
            pool(5 + row).as_ref(),
            FIRST_KEY + 0x0C00_0000 + (u64::from(item.item) << 4),
            sequence,
            diagnostics,
        )?;
        camp_dynamic_draw::widen_native_primitive(&mut items[text_start..], mode, &plate, 4 + row);
        if item.equipped {
            recolour(&mut items[text_start..], 0x8028_2828);
        }
        draw_equipment_icon(
            items,
            images,
            page,
            &plate,
            mode,
            13 + row,
            item.item,
            sequence,
        )?;
    }
    draw_list_hand(items, images, page, &plate, &list.hand, 4, mode, sequence)?;
    let exit = list
        .exit_clock()
        .map_or([0, 0], |clock| paf_offset(&page.equip_exit, clock));
    translate_items(&mut items[start..], exit, mode);
    shift_member(&mut items[start..], page.equip_alias, mode);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn draw_list_hand(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampPersonalPage,
    list_plate: &paf::Paf,
    hand_state: &lycoris_engine::world::camp_equipment::EquipmentScrollHand,
    first_index: usize,
    mode: DisplayMode,
    sequence: &mut u32,
) -> io::Result<()> {
    let x = f32::from_bits(hand_state.x_bits);
    if x == -42.0 {
        return Ok(());
    }
    let mut hand = page.equip_hand[2].clone();
    if hand_state.animation != 4 {
        replay_paf_animation(
            &mut hand,
            &page.equip_hand[usize::from(hand_state.animation / 2)],
            f32::from_bits(hand_state.clock_bits) % 4.0,
        );
    }
    let hand_prims = hand.evaluate(0.0, [0, 0]);
    let primitive = &hand_prims.primitives[1];
    let window_prims = primitives(list_plate);
    let window = window_prims[1];
    let first = window_prims[first_index];
    let size = primitive
        .size
        .ok_or_else(|| io::Error::other("PAF364 hand size absent"))?;
    let scale = primitive.scale.unwrap_or([1.0; 2]);
    let position = [
        (f32::from(window.position[0]) + f32::from(window.size[0]) * window.scale[0] - 10.0 + x)
            .trunc() as i16,
        (f32::from(first.position[1])
            - (((f32::from(first.size[1]) * first.scale[1]) as i32) >> 2) as f32
            + f32::from_bits(hand_state.y_bits))
        .trunc() as i16,
    ];
    let word = primitive
        .page()
        .ok_or_else(|| io::Error::other("PAF364 hand texture absent"))?;
    let source = page
        .page(word.texture_slot(0, 10))
        .ok_or_else(|| io::Error::other("hand page absent"))?;
    let binding = word.binding(paf::PSMT8H);
    let key = TextureKey {
        id: FIRST_KEY
            | (u64::from(word.texture_slot(0, 10)) << 32)
            | (u64::from(binding.clut_block) << 16)
            | (u64::from(binding.psm) << 8)
            | u64::from(binding.csa),
        revision: 1,
    };
    let dimensions = if let Some(image) = images.iter().find(|image| image.key == key) {
        image.dimensions
    } else {
        let rgba = source.rgba(&binding, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_PAGE_BYTES)?;
        let dimensions = rgba.dimensions;
        images.push(OverlayImage::new(key, &rgba)?);
        dimensions
    };
    let uv = sprites::page_uv(primitive.source_uv.unwrap_or([0, 0]), size, dimensions)?;
    let mut colours = primitive.colours.unwrap_or([0x8080_8080; 4]);
    for colour in &mut colours {
        *colour = (*colour & 0x00ff_ffff) | page.equip_hand_alpha;
    }
    let mut quad = overlay::plane_quad(
        sprites::plane_sprite(position, [0, 0], size, scale).rect,
        colours,
        Some(TextureRef { key, uv }),
        (window.depth + 2) as u16,
        *sequence,
    );
    quad.alpha = overlay::fade_alpha();
    quad.blend = lycoris_render::blend::BlendMode::Alpha;
    let start = items.len();
    items.push(quad);
    // Setup sets bit 27 before the PAF's masked writes. PAF 364 does not
    // clear it; its raw word alone omits this inherited flag.
    if primitive.attribute(paf::ATTRIBUTE_WIDE_SCALE) & paf::ATTRIBUTE_WIDE_SCALE != 0 {
        camp_dynamic_draw::widen_plane_items(&mut items[start..], mode);
    }
    *sequence = sequence.saturating_add(1);
    Ok(())
}

/// The Tec record's cost byte `+0xA + id` as the Camp technique windows read
/// it: 0xFF for a null record (an empty slot) or an id from 12 on.
fn technique_cost(
    technique: Option<&lycoris_formats::camp_technique::TechniqueData>,
    id: u8,
) -> u8 {
    technique
        .and_then(|technique| technique.costs.get(usize::from(id)).copied())
        .unwrap_or(0xff)
}

fn draw_tec_list(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampPersonalPage,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    facts: &CampPersonalPresentation,
    tec: &lycoris_engine::world::game_mode::PersonalTec,
    technique: Option<&lycoris_formats::camp_technique::TechniqueData>,
    text: &lycoris_engine::world::game_mode::CampText,
    mode: DisplayMode,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    use lycoris_engine::world::game_mode::CampWindowKey;
    // The technique list and its simple info as the engine's text pool left
    // them.
    let list_text = |object| text.message(CampWindowKey::TecList, object);
    let rmf = technique.map(|technique| technique.rmf.as_slice());
    let Some(requirements) = facts.technique_requirements else {
        diagnostics.push("[overlay.tec-list-unowned] hero skill table not supplied".to_owned());
        return Ok(());
    };
    const DIM: u32 = 0x8028_2828;
    let start = items.len();
    let mut list = page.tec_list.clone();
    replay_paf_animation(&mut list, &page.tec_list_entry, tec.list_clock());
    let prims = list.evaluate(0.0, [0, 0]).primitives;
    // Message objects 3, 5..15 and anchors 16..26 are not plate art.
    let mut hidden: Vec<usize> = (2..=25).filter(|index| *index != 3).collect();
    hidden.extend(26..36);
    hidden.retain(|index| *index < prims.len());
    draw_shell(
        items,
        images,
        page,
        &list,
        mode,
        &hidden,
        sequence,
        diagnostics,
    )?;
    draw_label_pooled(
        items,
        images,
        page,
        &list,
        font,
        raster,
        mode,
        sequence,
        diagnostics,
        2,
        16,
        list_text(3).as_ref(),
    )?;
    for id in 0..10u8 {
        let unlocked = lycoris_engine::world::camp_personal::TecEdit::available(
            &requirements,
            facts.weapon_level,
            id,
        );
        let cost = i32::from(technique_cost(technique, id));
        let dim = tec.edit.row_dimmed(cost, unlocked);
        let text_start = items.len();
        draw_technique_text(
            items,
            images,
            font,
            raster,
            &list,
            4 + usize::from(id),
            rmf,
            u16::from(id) * 2,
            page.build,
            !unlocked,
            None,
            list_text(5 + usize::from(id)).as_ref(),
            mode,
            sequence,
            diagnostics,
        )?;
        if dim {
            recolour(&mut items[text_start..], DIM);
        }
        if unlocked {
            draw_sword_line_icon(
                items,
                images,
                page,
                &list,
                mode,
                // index 22 + row = object 27 + id.
                4 + usize::from(id),
                facts.attacks.weapon_class,
                id,
                sequence,
            )?;
        }
    }
    let decide_start = items.len();
    draw_label_pooled(
        items,
        images,
        page,
        &list,
        font,
        raster,
        mode,
        sequence,
        diagnostics,
        14,
        40,
        list_text(0x0F).as_ref(),
    )?;
    if tec.edit.total & 0xff == 0 {
        recolour(&mut items[decide_start..], DIM);
    }
    let exit = tec
        .list_exit_clock()
        .map_or([0, 0], |clock| paf_offset(&page.tec_list_exit, clock));
    translate_items(&mut items[start..], exit, mode);
    shift_member(&mut items[start..], page.tec_list_alias, mode);

    let sinfo_start = items.len();
    draw_shell(
        items,
        images,
        page,
        &page.sinfo,
        mode,
        &[1, 2],
        sequence,
        diagnostics,
    )?;
    // The info's technique as the engine keeps it (technique 0 until the
    // cursor first moves, then the switched message's row or -1).
    if let Some(technique) = tec.info_technique(|row| {
        lycoris_engine::world::camp_personal::TecEdit::available(
            &requirements,
            facts.weapon_level,
            row,
        )
    }) {
        draw_technique_text(
            items,
            images,
            font,
            raster,
            &page.sinfo,
            2,
            rmf,
            1 + 2 * u16::from(technique),
            page.build,
            false,
            Some(28),
            text.message(CampWindowKey::TecInfo, 3).as_ref(),
            mode,
            sequence,
            diagnostics,
        )?;
    }
    let entry = paf_offset(&page.sinfo_entry, tec.list_clock());
    let leave = tec
        .list_exit_clock()
        .map_or([0, 0], |clock| paf_offset(&page.sinfo_exit, clock));
    translate_items(
        &mut items[sinfo_start..],
        [entry[0] + leave[0], entry[1] + leave[1]],
        mode,
    );
    shift_member(&mut items[sinfo_start..], page.sinfo_alias, mode);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn draw_character_tag(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampPersonalPage,
    clock: f32,
    icons_deleted: bool,
    face_change: Option<&lycoris_engine::world::game_mode::TagFaceChange>,
    facts: &CampPersonalPresentation,
    mode: DisplayMode,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    let mut tag = page.tag.clone();
    replay_paf_animation(&mut tag, &page.tag_entry, clock);
    let mut face = (facts.character, facts.attacks.style);
    let mut leader = facts.leader;
    if let Some(change) = face_change {
        let swap = |id: u16| {
            page.tag_face_swap
                .iter()
                .find(|(member, _)| *member == id)
                .map(|(_, swap)| swap)
        };
        // The relative swap tracks build on the pose the last one left.
        if let Some(out) = change.preceding().and_then(swap) {
            replay_paf_animation(&mut tag, out, f32::MAX);
        }
        if let Some(current) = swap(change.animation) {
            replay_paf_animation(&mut tag, current, change.clock());
        }
        if !change.swapped() {
            face = (change.shown_character, change.shown_style);
            leader = change.shown_leader;
        }
    }

    let shown: &[usize] = if leader { &[3] } else { &[] };
    draw_shell_at(
        items,
        images,
        page,
        &tag,
        mode,
        &[2, 4, 5],
        shown,
        [0, 0],
        sequence,
        diagnostics,
    )?;
    let start = items.len();
    camp_dynamic_draw::draw_face_icon(
        items,
        images,
        &page.faces,
        &tag,
        2,
        [0, 0],
        face.0,
        face.1,
        sequence,
        diagnostics,
    )?;
    camp_dynamic_draw::widen_native_primitive(&mut items[start..], mode, &tag, 2);
    if facts.party_count >= 2 && !icons_deleted {
        let anchors = primitives(&tag);
        for (side, (setup, loop_anim)) in page.change_icons.iter().enumerate() {
            let Some(anchor) = anchors.get(4 + side) else {
                continue;
            };
            let mut icon = setup.clone();
            let period = f32::from(loop_anim.duration.max(1));
            replay_paf_animation(&mut icon, loop_anim, clock.rem_euclid(period));
            // The member arrows, L1 and R1, for touch.
            crate::touch_camp::tag_prompt(
                [lycoris_engine::pad::L1, lycoris_engine::pad::R1][side & 1],
                &icon,
                anchor.position,
                mode,
                true,
            );
            draw_shell_at(
                items,
                images,
                page,
                &icon,
                mode,
                &[],
                &[],
                anchor.position,
                sequence,
                diagnostics,
            )?;
        }
    }
    Ok(())
}

fn draw_personal_number(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page11: &paf::TexturePageImage,
    prims: &[crate::item_window_draw::CardPrimitive],
    plate: &paf::Paf,
    mode: DisplayMode,
    sequence: &mut u32,
    index: usize,
    value: i64,
    width: u8,
    max: Option<i64>,
) -> io::Result<()> {
    if let Some(primitive) = prims.get(index) {
        let start = items.len();
        camp_dynamic_draw::draw_number(
            items,
            images,
            page11,
            primitive,
            [0, 0],
            value,
            width,
            max,
            sequence,
        )?;
        camp_dynamic_draw::widen_native_primitive(&mut items[start..], mode, plate, index);
    }
    Ok(())
}

/// The ailment name searches a table of (state, Camp message packet) shorts.
/// State zero clears the message; unlisted states have no label.
fn ailment_name_packet(ailment: u8) -> Option<u16> {
    match ailment {
        1 => Some(9),
        2 => Some(8),
        3 => Some(7),
        4 => Some(6),
        5 => Some(5),
        6 => Some(11),
        7 => Some(13),
        8 => Some(10),
        9 => Some(12),
        _ => None,
    }
}

fn draw_label(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampPersonalPage,
    plate: &paf::Paf,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    mode: DisplayMode,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
    index: usize,
    packet_id: u16,
) -> io::Result<()> {
    draw_label_pooled(
        items,
        images,
        page,
        plate,
        font,
        raster,
        mode,
        sequence,
        diagnostics,
        index,
        packet_id,
        None,
    )
}

/// [`draw_label`] for a Camp message object the engine ran through the text
/// pool: no slot, no sprites; a glyph with no cell is laid with no sprite,
/// advancing one glyph box.
#[allow(clippy::too_many_arguments)]
fn draw_label_pooled(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampPersonalPage,
    plate: &paf::Paf,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    mode: DisplayMode,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
    index: usize,
    packet_id: u16,
    pool: Option<&lycoris_engine::message::text_pool::CampMsgText>,
) -> io::Result<()> {
    if pool.is_some_and(|text| !text.shown()) {
        return Ok(());
    }
    let Some(primitive) = primitives(plate).get(index).copied() else {
        return Err(io::Error::other(format!(
            "camp label object {} absent",
            index + 1
        )));
    };
    let raw = page
        .labels
        .packet(packet_id)
        .ok_or_else(|| io::Error::other(format!("camp label packet {packet_id} absent")))?;
    let style = camp_text_style(primitive.scale);
    let packet = MessagePacket::parse(usize::from(packet_id), raw, style, MAX_TOKENS)?;
    let metrics = SpacingTable::new(font);
    let laid = match pool {
        Some(text) => packet.simple_page_dropping([0, 0], style, &metrics, &text.dropped_set()),
        None => packet.simple_page_with_style([0, 0], style, &metrics),
    };
    let start = items.len();
    camp_dynamic_draw::draw_laid_with_local(
        items,
        images,
        font,
        page.labels.local_tiles(),
        raster,
        plate,
        index,
        [0, 0],
        laid,
        FIRST_KEY + 0x0400_0000 + (u64::from(packet_id) << 4),
        None,
        crate::item_window_draw::camp_text_bank(),
        sequence,
        diagnostics,
    )?;
    camp_dynamic_draw::widen_native_primitive(&mut items[start..], mode, plate, index);
    Ok(())
}

fn draw_gear_icon(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampPersonalPage,
    plate: &paf::Paf,
    mode: DisplayMode,
    row: usize,
    item: u16,
    sequence: &mut u32,
) -> io::Result<()> {
    draw_equipment_icon(items, images, page, plate, mode, 8 + row, item, sequence)
}

fn draw_equipment_icon(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampPersonalPage,
    plate: &paf::Paf,
    mode: DisplayMode,
    index: usize,
    item: u16,
    sequence: &mut u32,
) -> io::Result<()> {
    let icon = page
        .item_icons
        .icon(item)
        .ok_or_else(|| io::Error::other(format!("camp gear item {item} icon record absent")))?;
    let primitive = primitives(plate)
        .get(index)
        .copied()
        .ok_or_else(|| io::Error::other(format!("camp gear icon object {} absent", index + 1)))?;
    let image = page.icon_page.image(MAX_PAGE_BYTES)?;
    let binding = paf::PageBinding {
        psm: u8::try_from(image.psm).map_err(io::Error::other)?,
        tcc: 1,
        tfx: 0,
        four_bit: true,
        clut_block: 0,
        csa: icon.palette,
        nibble: None,
    };
    let key = TextureKey {
        id: FIRST_KEY + 0x0500_0000 + u64::from(icon.palette),
        revision: 1,
    };
    let dimensions = page
        .texture_cache
        .publish(images, key, &page.icon_page, &binding)?;
    let uv = sprites::page_uv(icon.source_uv, icon.size, dimensions)?;
    let rect = sprites::plane_sprite(primitive.position, [0, 0], icon.size, primitive.scale).rect;
    let mut quad = overlay::plane_quad(
        rect,
        [primitive.colour; 4],
        Some(TextureRef { key, uv }),
        u16::try_from(primitive.depth).unwrap_or(924),
        *sequence,
    );
    quad.alpha = overlay::fade_alpha();
    quad.blend = lycoris_render::blend::BlendMode::Alpha;
    items.push(quad);
    let last = items.len() - 1;
    camp_dynamic_draw::widen_native_primitive(&mut items[last..], mode, plate, index);
    *sequence = sequence.saturating_add(1);
    Ok(())
}

const SWORD_LINE_IDS: [[u8; 10]; 4] = [
    [5, 4, 0, 6, 9, 0, 9, 1, 5, 6],
    [5, 9, 0, 6, 3, 1, 2, 10, 7, 2],
    [0, 3, 5, 0, 1, 0, 9, 2, 1, 7],
    [9, 3, 4, 3, 9, 10, 0, 2, 2, 8],
];

fn draw_sword_line_icon(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampPersonalPage,
    plate: &paf::Paf,
    mode: DisplayMode,
    row: usize,
    class: u8,
    technique_id: u8,
    sequence: &mut u32,
) -> io::Result<()> {
    let line = if (1..=4).contains(&class) {
        SWORD_LINE_IDS[usize::from(class - 1)]
            .get(usize::from(technique_id))
            .copied()
            .unwrap_or(0)
    } else {
        0
    };
    let index = 22 + row;
    let primitive = primitives(plate)
        .get(index)
        .copied()
        .ok_or_else(|| io::Error::other(format!("camp sword icon object {} absent", index + 1)))?;

    let psm = page
        .sword_page
        .image(MAX_PAGE_BYTES)
        .map(|image| u8::try_from(image.psm).unwrap_or(paf::PSMT4HL))
        .unwrap_or(paf::PSMT4HL);
    let binding = paf::PageBinding {
        psm,
        tcc: 1,
        tfx: 0,
        four_bit: true,
        clut_block: 0,
        csa: 0,
        nibble: None,
    };
    let key = TextureKey {
        id: FIRST_KEY + 0x0800_0000 + (u64::from(binding.csa) << 16),
        revision: 1,
    };
    let dimensions = page
        .texture_cache
        .publish(images, key, &page.sword_page, &binding)?;
    let uv = sprites::page_uv(
        [160 + u16::from(line) * 32, 224],
        primitive.size,
        dimensions,
    )?;
    let rect =
        sprites::plane_sprite(primitive.position, [0, 0], primitive.size, primitive.scale).rect;
    let colour = (primitive.colour & 0x00ff_ffff) | 0x8000_0000;
    let mut quad = overlay::plane_quad(
        rect,
        [colour; 4],
        Some(TextureRef { key, uv }),
        u16::try_from(primitive.depth).unwrap_or(924),
        *sequence,
    );
    quad.alpha = overlay::fade_alpha();
    quad.blend = lycoris_render::blend::BlendMode::Alpha;
    items.push(quad);
    let last = items.len() - 1;
    camp_dynamic_draw::widen_native_primitive(&mut items[last..], mode, plate, index);
    *sequence = sequence.saturating_add(1);
    Ok(())
}

use lycoris_engine::world::camp_personal::admitted_attack_slots;
use lycoris_engine::world::game_mode::{CampCursorPoint, PersonalSection};

pub fn focus_cursor_target(
    page: &CampPersonalPage,
    menu: &CampMenu,
    mode: DisplayMode,
) -> Option<[i16; 2]> {
    let child = menu.status_personal?;

    let point = if let Some(tec) = child.tec {
        CampCursorPoint::TecRow(tec.row)
    } else if let Some(volty) = child.volty {
        CampCursorPoint::Volty(volty.row)
    } else {
        CampCursorPoint::Personal(child.focus)
    };
    point_cursor_object(page, menu, point, mode).and_then(|object| object.target())
}

pub(crate) fn point_cursor_object(
    page: &CampPersonalPage,
    menu: &CampMenu,
    point: CampCursorPoint,
    mode: DisplayMode,
) -> Option<crate::camp_cursor_draw::CursorObject> {
    let child = menu.status_personal?;
    if let CampCursorPoint::EquipmentRow(row) = point {
        let list = child.equipment?;
        let mut plate = page.equip_list.clone();
        replay_paf_animation(&mut plate, &page.equip_entry, list.clock());
        let object = plate
            .evaluate(0.0, [0, 0])
            .primitives
            .get(22 + usize::from(row))?
            .clone();
        let alias = if mode == DisplayMode::SixteenNine {
            page.equip_alias
        } else {
            0
        };
        return crate::camp_cursor_draw::CursorObject::from_primitive(&object, [alias, 0]);
    }
    let (nested, focus, listed) = match point {
        CampCursorPoint::SkillRow(row) | CampCursorPoint::CommandRow(row) => {
            let list = child.list?;
            let mut member = if list.skills {
                page.skill_list[0].clone()
            } else {
                page.commands.clone()
            };
            let (alias, index) = if list.skills {
                replay_paf_animation(&mut member, &page.skill_list[1], list.clock());
                (page.skill_list_alias, 4 + usize::from(row))
            } else {
                replay_paf_animation(&mut member, &page.commands_entry, child.entry_clock());
                replay_paf_animation(&mut member, &page.command_lift, list.clock());
                (page.aliases[3], 14 + usize::from(row))
            };
            let object = member.evaluate(0.0, [0, 0]).primitives.get(index)?.clone();
            return crate::camp_cursor_draw::CursorObject::from_primitive(
                &object,
                [
                    if mode == DisplayMode::SixteenNine {
                        alias
                    } else {
                        0
                    },
                    0,
                ],
            );
        }
        CampCursorPoint::Personal(focus) => (None, focus, None),
        CampCursorPoint::Volty(row) => (Some(row), 13, None),

        CampCursorPoint::TecRow(row) => (None, child.focus, Some(row)),
        _ => return None,
    };
    if listed.is_some() && child.tec.is_none() {
        return None;
    }
    let (plate, entry, alias, index) = match (listed, focus) {
        (Some(row), _) => (
            &page.tec_list,
            &page.tec_list_entry,
            page.tec_list_alias,
            15 + usize::from(row),
        ),
        (None, focus) => match focus {
            1 => (&page.shell, &page.entry, page.aliases[0], 2),
            2 => (&page.shell, &page.entry, page.aliases[0], 32),
            3..=6 => (
                &page.gear,
                &page.gear_entry,
                page.aliases[1],
                16 + usize::from(focus - 3),
            ),
            7..=11 => (
                &page.attacks,
                &page.attacks_entry,
                page.aliases[2],
                32 + usize::from(focus - 7),
            ),
            12 => (&page.commands, &page.commands_entry, page.aliases[3], 1),

            13 => (
                &page.volty,
                &page.volty_entry,
                page.aliases[4],
                match nested {
                    Some(2) => 8,
                    Some(_) => 6,
                    None => 1,
                },
            ),
            _ => return None,
        },
    };
    let mut member = plate.clone();
    let clock = match (listed, child.tec) {
        (Some(_), Some(tec)) => tec.list_clock(),
        _ => child.entry_clock(),
    };
    replay_paf_animation(&mut member, entry, clock);
    let object = member
        .evaluate(0.0, [0, 0])
        .primitives
        .get(index)
        .cloned()?;
    let alias = if mode == DisplayMode::SixteenNine {
        alias
    } else {
        0
    };
    let lift = volty_nested_offset(page, &child);
    crate::camp_cursor_draw::CursorObject::from_primitive(
        &object,
        [alias.saturating_add(lift[0]), lift[1]],
    )
}

pub fn draw(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampPersonalPage,
    menu: &CampMenu,
    facts: &CampPersonalPresentation,
    mode: DisplayMode,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    let Some(child) = menu.status_personal else {
        return Ok(0);
    };
    if child.character != facts.character {
        return Err(io::Error::other(
            "personal Status snapshot character mismatch",
        ));
    }
    let before = items.len();
    let mut sequence = 0x1A000;
    let mut stats = facts.stats;
    let equipment_preview = child
        .equipment
        .filter(|list| list.working)
        .and_then(|list| list.selected());
    let skill_preview = child
        .list
        .filter(|list| list.skills && list.exit_bits.is_none() && list.id().is_some());
    // Selecting an item runs the same higher/lower display path as
    // equipment. Drop the preview on close so a committed bonus is not added
    // to the newly equipped stats a second time during the exit animation.
    let preview = equipment_preview
        .map(|row| row.delta)
        .or_else(|| skill_preview.map(|list| list.stat_delta));
    let delta = preview.flatten().unwrap_or([0; 5]);
    if equipment_preview.is_some_and(|row| row.delta.is_none()) {
        diagnostics.push("[overlay.equipment-preview-unowned] P24 effect preview unavailable; showing current stats".into());
    }
    stats.max_hp = (i64::from(stats.max_hp) + i64::from(delta[0])).max(0) as u32;
    stats.strength = (i64::from(stats.strength) + i64::from(delta[1])).max(0) as u32;
    stats.defense = (i64::from(stats.defense) + i64::from(delta[2])).max(0) as u32;
    stats.evasion = (i64::from(stats.evasion) + i64::from(delta[3])).max(0) as u32;
    stats.luck = (i64::from(stats.luck) + i64::from(delta[4])).max(0) as u32;
    let mut plate = page.shell.clone();
    replay_paf_animation(&mut plate, &page.entry, child.entry_clock());
    draw_shell(
        items,
        images,
        page,
        &plate,
        mode,
        PERSONAL_LIVE_INDICES,
        &mut sequence,
        diagnostics,
    )?;

    let underline: Vec<usize> = (0..plate.evaluate(0.0, [0, 0]).primitives.len())
        .filter(|index| *index != 26)
        .collect();
    let start = items.len();
    draw_shell(
        items,
        images,
        page,
        &plate,
        mode,
        &underline,
        &mut sequence,
        diagnostics,
    )?;
    // The equipment selection's refresh: flag 0x212 or a member other than
    // the current character.
    if facts.equipment_greyed {
        recolour_corners(
            &mut items[start..],
            [0x6414_4B50, 0x0A14_4B50, 0x6414_4B50, 0x0A14_4B50],
        );
    }

    // The personal status's messages as the engine's text pool left them
    // (object n is index n - 1 here).
    let pooled = |index: usize| {
        menu.text
            .window(lycoris_engine::world::game_mode::CampWindowKey::PersonalStatus)
            .filter(|state| state.subject == u32::from(facts.character))
            .map(|state| state.window.message(index + 1))
    };
    // The section windows' messages (equipment, techniques, Commands and
    // volty) as the pool left them, by the game's object number.
    let section = |key, object: usize| menu.text.message(key, object);
    use lycoris_engine::world::game_mode::CampWindowKey;
    for (index, packet) in [(10, 4), (14, 0), (15, 1), (16, 2), (17, 3), (24, 33)] {
        draw_label_pooled(
            items,
            images,
            page,
            &plate,
            font,
            raster,
            mode,
            &mut sequence,
            diagnostics,
            index,
            packet,
            pooled(index).as_ref(),
        )?;
    }
    // Object 5 takes the ailment name, independently of the neighbouring
    // object 4 icon.
    if let Some(packet) = ailment_name_packet(facts.ailment) {
        draw_label_pooled(
            items,
            images,
            page,
            &plate,
            font,
            raster,
            mode,
            &mut sequence,
            diagnostics,
            4,
            packet,
            pooled(4).as_ref(),
        )?;
    }
    let Some(page11) = page.page(11) else {
        return Err(io::Error::other("personal Status slot11 missing"));
    };
    let prims = primitives(&plate);
    // Object 2 shows the selected personal name, rather than a
    // static disc-18 roster label. The prefix holds exactly these glyphs.
    let start = items.len();
    camp_dynamic_draw::draw_pool_words(
        items,
        images,
        font,
        raster,
        &plate,
        1,
        [0, 0],
        &facts.name_words,
        pooled(1).as_ref(),
        FIRST_KEY + 0x0100_0000 + (u64::from(facts.character) << 4),
        &mut sequence,
        diagnostics,
    )?;
    camp_dynamic_draw::widen_native_primitive(&mut items[start..], mode, &plate, 1);
    draw_personal_number(
        items,
        images,
        page11,
        &prims,
        &plate,
        mode,
        &mut sequence,
        6,
        i64::from(facts.stats.level),
        2,
        None,
    )?;
    draw_personal_number(
        items,
        images,
        page11,
        &prims,
        &plate,
        mode,
        &mut sequence,
        8,
        page.next_experience(facts),
        7,
        None,
    )?;
    draw_personal_number(
        items,
        images,
        page11,
        &prims,
        &plate,
        mode,
        &mut sequence,
        9,
        i64::from(facts.total_experience),
        8,
        None,
    )?;
    // Object 13 (PAF index 12) shows the current/max bar; object 14 carries
    // both numeric values. `draw_number` preserves the source slash law.
    let ratio = if stats.max_hp == 0 {
        0.0
    } else {
        (stats.hp as f32 / stats.max_hp as f32).clamp(0.0, 1.0)
    };
    let start = items.len();
    camp_dynamic_draw::draw_source_object(
        items,
        images,
        page11,
        &plate,
        12,
        [0, 0],
        Some(ratio),
        None,
        &mut sequence,
        diagnostics,
    )?;
    camp_dynamic_draw::widen_native_primitive(&mut items[start..], mode, &plate, 12);
    // Object 4 (index 3) shows the character's ailment as its icon.
    let start = items.len();
    camp_dynamic_draw::draw_queer_icon(
        items,
        images,
        page11,
        &page.queer_icons,
        &plate,
        3,
        [0, 0],
        facts.ailment,
        &mut sequence,
        diagnostics,
    )?;
    camp_dynamic_draw::widen_native_primitive(&mut items[start..], mode, &plate, 3);
    let hp_start = items.len();
    draw_personal_number(
        items,
        images,
        page11,
        &prims,
        &plate,
        mode,
        &mut sequence,
        13,
        i64::from(facts.stats.hp),
        4,
        Some(i64::from(stats.max_hp)),
    )?;
    let preview_colour = |difference| {
        if difference < 0 {
            0x8050_0A00
        } else if difference > 0 {
            0x8005_0F69
        } else {
            0x8000_0000
        }
    };
    if preview.is_some() {
        recolour(&mut items[hp_start..], preview_colour(delta[0]));
    }
    for (index, value, difference) in [
        (18, stats.strength, delta[1]),
        (19, stats.defense, delta[2]),
        (20, stats.evasion, delta[3]),
        (21, stats.luck, delta[4]),
    ] {
        let stat_start = items.len();
        draw_personal_number(
            items,
            images,
            page11,
            &prims,
            &plate,
            mode,
            &mut sequence,
            index,
            i64::from(value),
            3,
            None,
        )?;
        if preview.is_some() {
            recolour(&mut items[stat_start..], preview_colour(difference));
        }
    }
    let skill_text = pooled(25);
    if let Some(raw) = u8::try_from(facts.stats.skill)
        .ok()
        .filter(|_| skill_text.as_ref().is_none_or(|text| text.shown()))
        .and_then(|skill| page.skills.packet(skill))
    {
        if let Some(primitive) = prims.get(25) {
            let style = camp_text_style(primitive.scale);
            let packet =
                MessagePacket::parse(usize::from(facts.stats.skill - 1), raw, style, MAX_TOKENS)?;
            let metrics = SpacingTable::new(font);
            let laid = match &skill_text {
                Some(text) => {
                    packet.simple_page_dropping([0, 0], style, &metrics, &text.dropped_set())
                }
                None => packet.simple_page_with_style([0, 0], style, &metrics),
            };
            let start = items.len();
            camp_dynamic_draw::draw_laid_with_local(
                items,
                images,
                font,
                page.skills.local_tiles(),
                raster,
                &plate,
                25,
                [0, 0],
                laid,
                FIRST_KEY + 0x0200_0000 + (u64::from(facts.character) << 4),
                None,
                crate::item_window_draw::camp_text_bank(),
                &mut sequence,
                diagnostics,
            )?;
            camp_dynamic_draw::widen_native_primitive(&mut items[start..], mode, &plate, 25);
        }
    }
    for star in 0..5usize {
        let colour = if facts.stats.skill_rank == 5 {
            Some(0x8005_3264)
        } else if star < usize::from(facts.stats.skill_rank) {
            Some(0x8000_6480)
        } else {
            None
        };
        let start = items.len();
        camp_dynamic_draw::draw_source_object(
            items,
            images,
            page11,
            &plate,
            27 + star,
            [0, 0],
            None,
            colour,
            &mut sequence,
            diagnostics,
        )?;
        camp_dynamic_draw::widen_native_primitive(&mut items[start..], mode, &plate, 27 + star);
    }

    shift_member(&mut items[before..], page.aliases[0], mode);
    let member_start = items.len();

    draw_character_tag(
        items,
        images,
        page,
        child.entry_clock(),
        child.sections_exit_clock().is_some(),
        child.face_change.as_ref(),
        facts,
        mode,
        &mut sequence,
        diagnostics,
    )?;
    shift_member(&mut items[member_start..], page.aliases[5], mode);
    let member_start = items.len();
    let mut gear = page.gear.clone();
    replay_paf_animation(
        &mut gear,
        &page.gear_entry,
        section_entry_clock(&child, PersonalSection::Equipment),
    );
    const GEAR_LIVE_INDICES: &[usize] =
        &[3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19];
    draw_shell(
        items,
        images,
        page,
        &gear,
        mode,
        GEAR_LIVE_INDICES,
        &mut sequence,
        diagnostics,
    )?;

    draw_label_pooled(
        items,
        images,
        page,
        &gear,
        font,
        raster,
        mode,
        &mut sequence,
        diagnostics,
        3,
        15,
        section(CampWindowKey::EquipSelect, 4).as_ref(),
    )?;
    for (row, item) in facts.equipment.iter().enumerate() {
        let Some(item) = item else {
            continue;
        };
        draw_gear_icon(items, images, page, &gear, mode, row, *item, &mut sequence)?;
        let words = page.item_names.words(*item);
        if words.is_empty() {
            diagnostics.push(format!("[overlay.personal-gear-name-missing] item {item}"));
            continue;
        }
        let index = 4 + row;
        let start = items.len();
        camp_dynamic_draw::draw_pool_words(
            items,
            images,
            font,
            raster,
            &gear,
            index,
            [0, 0],
            &words,
            section(CampWindowKey::EquipSelect, 5 + row).as_ref(),
            FIRST_KEY + 0x0300_0000 + (u64::from(*item) << 4),
            &mut sequence,
            diagnostics,
        )?;
        camp_dynamic_draw::widen_native_primitive(&mut items[start..], mode, &gear, index);
        let start = items.len();
        camp_dynamic_draw::draw_source_object(
            items,
            images,
            page11,
            &gear,
            12 + row,
            [0, 0],
            None,
            None,
            &mut sequence,
            diagnostics,
        )?;
        camp_dynamic_draw::widen_native_primitive(&mut items[start..], mode, &gear, 12 + row);
    }
    // The same Personal window constructs the Tec and OrderList children.
    // Until their live row projections are published, draw only original
    // shell and entry art; every per-row placeholder is suppressed.
    match section_exit_offset(&page.section_exits[0], &child, PersonalSection::Equipment) {
        Some(offset) => translate_items(&mut items[member_start..], offset, mode),
        None => items.truncate(member_start),
    }
    shift_member(&mut items[member_start..], page.aliases[1], mode);
    let member_start = items.len();
    let mut attacks = page.attacks.clone();
    replay_paf_animation(
        &mut attacks,
        &page.attacks_entry,
        section_entry_clock(&child, PersonalSection::Tec),
    );
    const ATTACKS_PENDING_INDICES: &[usize] = &[
        3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26,
        27, 28, 29, 30, 31, 32, 33, 34, 35, 36,
    ];
    draw_shell(
        items,
        images,
        page,
        &attacks,
        mode,
        ATTACKS_PENDING_INDICES,
        &mut sequence,
        diagnostics,
    )?;

    draw_label_pooled(
        items,
        images,
        page,
        &attacks,
        font,
        raster,
        mode,
        &mut sequence,
        diagnostics,
        3,
        17,
        section(CampWindowKey::TecWindow, 4).as_ref(),
    )?;

    // An empty technique slot (a null record) is no fault: the game carries
    // on. The technique window's refresh returns before filling the rows, and
    // every row's cost reads as 0xFF, which for a companion takes the
    // empty-row path (number, name and icon cleared). The rows and the hero's
    // total are left out.
    let technique = page.technique_archive.select_slot(
        facts.character,
        facts.attacks.style,
        facts.attacks.weapon_class,
    )?;
    let technique_rmf = technique.as_ref().map(|technique| technique.rmf.as_slice());
    let (mut attack_ids, mut total_cost) = match &technique {
        Some(technique) => admitted_attack_slots(
            facts.attacks.configured,
            &technique.costs,
            facts.attacks.capacity,
        )?,
        None => ([15; 5], 0),
    };
    let mut pending = [false; 5];
    if let Some(tec) = child.tec {
        attack_ids = tec.edit.working;
        if let Some(technique) = technique.as_ref() {
            total_cost = i64::from(tec.edit.shown_total(&technique.costs));
        }
        pending = tec.edit.pending;
    }
    let attack_prims = primitives(&attacks);
    for (row, id) in attack_ids.iter().enumerate() {
        let Some(technique) = technique.as_ref() else {
            break;
        };
        if *id == 15 {
            continue;
        }
        let row_start = items.len();
        let cost = *technique.costs.get(usize::from(*id)).ok_or_else(|| {
            io::Error::other(format!("camp technique ID {id} exceeds source costs"))
        })?;
        if cost == 0xff {
            return Err(io::Error::other(format!(
                "camp configured technique ID {id} has no source cost"
            )));
        }
        draw_personal_number(
            items,
            images,
            page11,
            &attack_prims,
            &attacks,
            mode,
            &mut sequence,
            7 + row,
            (row + 1) as i64,
            1,
            None,
        )?;
        let index = 12 + row;
        let primitive = attack_prims.get(index).copied().ok_or_else(|| {
            io::Error::other(format!("camp technique name object {} absent", index + 1))
        })?;
        let packet_id = u16::from(*id) * 2;
        let asset =
            lycoris_session_assets::message_asset_from_rmf(&technique.rmf, packet_id, page.build)?
                .ok_or_else(|| {
                    io::Error::other(format!("camp technique name packet {packet_id} absent"))
                })?;
        let style = camp_text_style(primitive.scale);
        let packet =
            MessagePacket::parse(usize::from(packet_id), &asset.packet, style, MAX_TOKENS)?;
        let name_text = section(CampWindowKey::TecWindow, 13 + row);
        let laid = match &name_text {
            Some(text) => packet.simple_page_dropping(
                [0, 0],
                style,
                &SpacingTable::new(font),
                &text.dropped_set(),
            ),
            None => packet.simple_page_with_style([0, 0], style, &SpacingTable::new(font)),
        };
        let start = items.len();
        if name_text.as_ref().is_some_and(|text| !text.shown()) {
            // No slot for the name: nothing is laid.
        } else {
            camp_dynamic_draw::draw_laid_with_local(
                items,
                images,
                font,
                asset.local_tiles.as_deref(),
                raster,
                &attacks,
                index,
                [0, 0],
                laid,
                FIRST_KEY + 0x0700_0000 + (u64::from(packet_id) << 4),
                None,
                crate::item_window_draw::camp_text_bank(),
                &mut sequence,
                diagnostics,
            )?;
        }
        camp_dynamic_draw::widen_native_primitive(&mut items[start..], mode, &attacks, index);
        // The technique window clears object 18+i for companions. Only the
        // current hero sets its source cost; a legitimate zero still draws
        // for that owner.
        if facts.current_hero {
            draw_personal_number(
                items,
                images,
                page11,
                &attack_prims,
                &attacks,
                mode,
                &mut sequence,
                17 + row,
                i64::from(cost),
                1,
                None,
            )?;
        }
        let icon_start = items.len();
        draw_sword_line_icon(
            items,
            images,
            page,
            &attacks,
            mode,
            row,
            facts.attacks.weapon_class,
            *id,
            &mut sequence,
        )?;
        if pending[row] {
            recolour(&mut items[row_start..icon_start], 0x2300_0000);
            recolour(&mut items[icon_start..], 0x2380_8080);
        }
    }

    if facts.current_hero && technique.is_some() {
        draw_personal_number(
            items,
            images,
            page11,
            &attack_prims,
            &attacks,
            mode,
            &mut sequence,
            5,
            total_cost,
            2,
            Some(i64::from(facts.attacks.capacity)),
        )?;
    }
    match section_exit_offset(&page.section_exits[1], &child, PersonalSection::Tec) {
        Some(offset) => translate_items(&mut items[member_start..], offset, mode),
        None => items.truncate(member_start),
    }
    shift_member(&mut items[member_start..], page.aliases[2], mode);
    if facts.attacks_hidden {
        items.truncate(member_start);
    }
    let member_start = items.len();
    let mut commands = page.commands.clone();
    replay_paf_animation(
        &mut commands,
        &page.commands_entry,
        section_entry_clock(&child, PersonalSection::Commands),
    );
    // Objects 0x18/0x19 (23 and 24) are the window's own L1 and R1 plates:
    // nothing in the Commands list hides them, so they draw with it.
    const COMMANDS_PENDING_INDICES: &[usize] = &[
        3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22,
    ];
    if let Some(list) = child.list.filter(|list| !list.skills) {
        if let Some((_, down, clock)) = list.scroll {
            replay_paf_animation(&mut commands, &page.command_scroll[0], 0.0);
            replay_paf_animation(
                &mut commands,
                &page.command_scroll[if down { 1 } else { 2 }],
                f32::from_bits(clock),
            );
        }
        replay_paf_animation(&mut commands, &page.command_lift, list.clock());
        if let Some(clock) = list.page_bits {
            replay_paf_animation(&mut commands, &page.command_page, f32::from_bits(clock));
        }
        if let Some(clock) = list.exit_clock() {
            replay_paf_animation(&mut commands, &page.command_drop, clock);
        }
    }
    draw_shell(
        items,
        images,
        page,
        &commands,
        mode,
        COMMANDS_PENDING_INDICES,
        &mut sequence,
        diagnostics,
    )?;
    // With a Keyblade, Jack's entry is Customize with his shortcut slots.
    let customize = facts.customize_entry();
    if customize {
        abilities::draw_customize_entry(
            items,
            images,
            font,
            raster,
            &commands,
            &facts.kh2_shortcuts,
            &facts.kh2_spell_tiers,
            mode,
            &mut sequence,
            diagnostics,
        )?;
    } else {
        // The order list binds the generic camp heading packet 41 to object 4.
        draw_label_pooled(
            items,
            images,
            page,
            &commands,
            font,
            raster,
            mode,
            &mut sequence,
            diagnostics,
            3,
            41,
            section(CampWindowKey::OrderList, 4).as_ref(),
        )?;

        draw_label_pooled(
            items,
            images,
            page,
            &commands,
            font,
            raster,
            mode,
            &mut sequence,
            diagnostics,
            4,
            if facts.commands.page != 0 { 42 } else { 43 },
            section(CampWindowKey::OrderList, 5).as_ref(),
        )?;
        let mut command_rows: Vec<_> = (usize::from(facts.commands.scroll)
            ..usize::from(facts.commands.count))
            .take(8)
            .collect();
        if let Some(list) = child.list.filter(|list| !list.skills)
            && let Some((old_top, down, _)) = list.scroll
        {
            command_rows = (usize::from(old_top)..usize::from(list.count))
                .take(8)
                .collect();
            command_rows.push(usize::from(if down { list.top + 7 } else { list.top }));
        }
        for (row, list_index) in command_rows.into_iter().enumerate() {
            if list_index >= usize::from(facts.commands.count) {
                break;
            }
            let id = facts.commands.ids[list_index];
            if id == 0 {
                return Err(io::Error::other(
                    "camp Commands source list contains zero ID",
                ));
            }
            let raw = page
                .tactics_names
                .packet(u16::from(id))
                .ok_or_else(|| io::Error::other(format!("camp tactics name ID {id} absent")))?;
            let index = 5 + row;
            let primitive = primitives(&commands).get(index).copied().ok_or_else(|| {
                io::Error::other(format!("camp Commands object {} absent", index + 1))
            })?;
            let style = camp_text_style(primitive.scale);
            let packet = MessagePacket::parse(usize::from(id), raw, style, MAX_TOKENS)?;
            // The row's message as the pool left it; the OrderList makes rows
            // only while it works.
            let row_text = section(CampWindowKey::OrderList, index + 1);
            if row_text.as_ref().is_some_and(|text| !text.shown()) {
                continue;
            }
            let laid = match &row_text {
                Some(text) => packet.simple_page_dropping(
                    [0, 0],
                    style,
                    &SpacingTable::new(font),
                    &text.dropped_set(),
                ),
                None => packet.simple_page_with_style([0, 0], style, &SpacingTable::new(font)),
            };
            let start = items.len();
            camp_dynamic_draw::draw_laid_with_local(
                items,
                images,
                font,
                page.tactics_names.local_tiles(),
                raster,
                &commands,
                index,
                [0, 0],
                laid,
                FIRST_KEY + 0x0600_0000 + (u64::from(id) << 4),
                None,
                crate::item_window_draw::camp_text_bank(),
                &mut sequence,
                diagnostics,
            )?;
            camp_dynamic_draw::widen_native_primitive(&mut items[start..], mode, &commands, index);
        }
    }
    // L1 and R1 are two display-change icon windows at objects 0x18/0x19
    // (sides 0 and 1). The list makes them once its animations stop, deletes
    // them while it leaves or a detail window is open, and makes them again
    // when the detail closes. Each starts its loop when it is made.
    if let Some(list) = child.list.filter(|list| {
        !list.skills
            && list.clock() >= COMMAND_LIST_ENTRY
            && list.exit_bits.is_none()
            && list.detail_bits.is_none()
    }) {
        let anchors = primitives(&commands);
        for (side, (setup, loop_anim)) in page.change_icons.iter().enumerate() {
            let Some(anchor) = anchors.get(COMMAND_CHANGE_ICONS + side) else {
                continue;
            };
            let mut icon = setup.clone();
            let period = f32::from(loop_anim.duration.max(1));
            let shown = list.clock() - COMMAND_LIST_ENTRY;
            replay_paf_animation(&mut icon, loop_anim, shown.rem_euclid(period));
            // The command pages, L1 and R1, for touch.
            crate::touch_camp::tag_prompt(
                [lycoris_engine::pad::L1, lycoris_engine::pad::R1][side & 1],
                &icon,
                anchor.position,
                mode,
                true,
            );
            draw_shell_at(
                items,
                images,
                page,
                &icon,
                mode,
                &[],
                &[],
                anchor.position,
                &mut sequence,
                diagnostics,
            )?;
        }
    }
    if let Some(list) = child.list.filter(|list| !list.skills) {
        draw_list_hand(
            items,
            images,
            page,
            &commands,
            &list.hand,
            5,
            mode,
            &mut sequence,
        )?;
    }
    match section_exit_offset(&page.section_exits[2], &child, PersonalSection::Commands) {
        Some(offset) => translate_items(&mut items[member_start..], offset, mode),
        None => items.truncate(member_start),
    }
    shift_member(&mut items[member_start..], page.aliases[3], mode);
    if !facts.commands_available && !customize {
        items.truncate(member_start);
    }
    let member_start = items.len();
    let mut volty = page.volty.clone();
    replay_paf_animation(
        &mut volty,
        &page.volty_entry,
        section_entry_clock(&child, PersonalSection::Volty),
    );

    let hero = facts.current_hero;
    // With a Keyblade, Jack's entry is the Abilities heading alone.
    let abilities_entry = facts.abilities_entry();
    let mut volty_hidden = vec![2, 4, 7];
    if !hero || abilities_entry {
        volty_hidden.extend([5, 8, 9]);
    }
    draw_shell(
        items,
        images,
        page,
        &volty,
        mode,
        &volty_hidden,
        &mut sequence,
        diagnostics,
    )?;
    if !hero && !abilities_entry {
        let prims = volty.evaluate(0.0, [0, 0]).primitives;
        if let (Some(six), Some(ten)) = (
            prims.get(5).and_then(|p| p.position),
            prims.get(9).and_then(|p| p.position),
        ) {
            let only_ten: Vec<usize> = (0..prims.len()).filter(|index| *index != 9).collect();
            draw_shell_at(
                items,
                images,
                page,
                &volty,
                mode,
                &only_ten,
                &[],
                [six[0] - ten[0], six[1] - ten[1]],
                &mut sequence,
                diagnostics,
            )?;
        }
    }
    if abilities_entry {
        abilities::draw_title(
            items,
            images,
            font,
            raster,
            &volty,
            2,
            mode,
            &mut sequence,
            diagnostics,
        )?;
    } else {
        // The Volty window binds the generic camp heading packet 18 to object 3.
        draw_label_pooled(
            items,
            images,
            page,
            &volty,
            font,
            raster,
            mode,
            &mut sequence,
            diagnostics,
            2,
            18,
            section(CampWindowKey::Volty, 3).as_ref(),
        )?;

        draw_technique_text(
            items,
            images,
            font,
            raster,
            &volty,
            4,
            technique_rmf,
            if hero { 22 } else { 20 },
            page.build,
            false,
            None,
            section(CampWindowKey::Volty, 5).as_ref(),
            mode,
            &mut sequence,
            diagnostics,
        )?;
        if hero {
            match facts.volty_second_row {
                Some(shown) => draw_technique_text(
                    items,
                    images,
                    font,
                    raster,
                    &volty,
                    7,
                    technique_rmf,
                    20,
                    page.build,
                    !shown,
                    None,
                    section(CampWindowKey::Volty, 8).as_ref(),
                    mode,
                    &mut sequence,
                    diagnostics,
                )?,
                None => diagnostics.push(
                    "[overlay.personal-volty-row2-unowned] technique selector not supplied"
                        .to_owned(),
                ),
            }
        }
    }
    translate_items(
        &mut items[member_start..],
        volty_nested_offset(page, &child),
        mode,
    );

    match section_exit_offset(&page.section_exits[0], &child, PersonalSection::Volty) {
        Some(offset) => translate_items(&mut items[member_start..], offset, mode),
        None => items.truncate(member_start),
    }
    shift_member(&mut items[member_start..], page.aliases[4], mode);
    // A null record reads cost slot 10 as 0xFF like every other cost reader
    // (see `technique_cost`): no Volty member.
    if !abilities_entry && (technique_cost(technique.as_ref(), 10) == 0xff || facts.attacks_hidden)
    {
        items.truncate(member_start);
    }

    if let Some(nested) = child.volty {
        let sinfo_start = items.len();
        draw_shell(
            items,
            images,
            page,
            &page.sinfo,
            mode,
            &[1, 2],
            &mut sequence,
            diagnostics,
        )?;

        let (category, blank) = if nested.row == 2 {
            (10u16, facts.volty_second_row != Some(true))
        } else if hero {
            (11, false)
        } else {
            (10, false)
        };
        draw_technique_text(
            items,
            images,
            font,
            raster,
            &page.sinfo,
            2,
            technique_rmf,
            1 + 2 * category,
            page.build,
            blank,
            Some(28),
            section(CampWindowKey::VoltyInfo, 3).as_ref(),
            mode,
            &mut sequence,
            diagnostics,
        )?;
        let entry = paf_offset(&page.sinfo_entry, nested.lift_clock());
        let exit = nested
            .drop_clock()
            .map_or([0, 0], |clock| paf_offset(&page.sinfo_exit, clock));
        translate_items(
            &mut items[sinfo_start..],
            [entry[0] + exit[0], entry[1] + exit[1]],
            mode,
        );
        shift_member(&mut items[sinfo_start..], page.sinfo_alias, mode);
    }
    if let Some(tec) = child.tec {
        draw_tec_list(
            items,
            images,
            page,
            font,
            raster,
            facts,
            &tec,
            technique.as_ref(),
            &menu.text,
            mode,
            &mut sequence,
            diagnostics,
        )?;
    }
    if let Some(screen) = child.abilities {
        draw_abilities(
            items,
            images,
            page,
            &screen,
            mode,
            font,
            raster,
            &mut sequence,
            diagnostics,
        )?;
    }
    if let Some(screen) = child.customize {
        draw_customize(
            items,
            images,
            page,
            &screen,
            &facts.kh2_spell_tiers,
            mode,
            font,
            raster,
            &mut sequence,
            diagnostics,
        )?;
    }
    if let Some(list) = child.equipment {
        draw_equipment_list(
            items,
            images,
            page,
            font,
            raster,
            &list,
            &menu.text,
            mode,
            &mut sequence,
            diagnostics,
        )?;
    }
    if let Some(list) = child.list.filter(|list| list.skills) {
        draw_skill_list(
            items,
            images,
            page,
            font,
            raster,
            list,
            &menu.text,
            mode,
            &mut sequence,
            diagnostics,
        )?;
        if let Some(id) = list.id() {
            let start = items.len();
            let mut plate = page.skill_info[0].clone();
            replay_paf_animation(&mut plate, &page.skill_info[1], list.clock());
            if let Some(clock) = list.exit_clock() {
                replay_paf_animation(&mut plate, &page.skill_info[2], clock);
            }
            draw_shell(
                items,
                images,
                page,
                &plate,
                mode,
                &[2],
                &mut sequence,
                diagnostics,
            )?;
            // The skill's simple info message as the engine's text pool left
            // it.
            let pool = menu
                .text
                .window(lycoris_engine::world::game_mode::CampWindowKey::SkillSimpleInfo)
                .filter(|state| state.subject == u32::from(id))
                .map(|state| state.window.message(3));
            crate::camp_items_draw::draw_packet_pooled(
                items,
                images,
                font,
                raster,
                &plate,
                3,
                page.skill_descriptions.packet(u16::from(id - 1)),
                page.skill_descriptions.local_tiles(),
                [0, 0],
                FIRST_KEY + 0x1e00_0000 + (u64::from(id) << 8),
                mode,
                Some(28),
                None,
                pool.as_ref(),
                &mut sequence,
                diagnostics,
            )?;
            shift_member(&mut items[start..], page.skill_info_alias, mode);
        }
    }
    if let Some(list) = child.list.filter(|list| !list.skills)
        && let Some(id) = list.id()
    {
        // Every detail window in the list (see the Square guard): exiting ones,
        // older first, under the open one. An exit plays on from where its
        // entry stood when the detail was deleted.
        let [older_entry, exit_entry] = list.detail_exit_entries();
        let states = [
            list.detail_exit_older_bits
                .map(|clock| (older_entry, Some(f32::from_bits(clock)))),
            list.detail_exit_bits
                .map(|clock| (exit_entry, Some(f32::from_bits(clock)))),
            list.detail_bits.map(|clock| (f32::from_bits(clock), None)),
        ];
        use lycoris_engine::world::game_mode::CampWindowKey;
        let keys = [
            CampWindowKey::OrderDetailExit(list.detail_serials[2]),
            CampWindowKey::OrderDetailExit(list.detail_serials[1]),
            CampWindowKey::OrderDetail(list.detail_serials[0]),
        ];
        for (state, key) in states.into_iter().zip(keys) {
            let Some((entry, exit)) = state else {
                continue;
            };
            let detail_text = menu
                .text
                .window(key)
                .filter(|state| state.subject == u32::from(id));
            let mut detail = page.command_detail[0].clone();
            replay_paf_animation(&mut detail, &page.command_detail[1], entry);
            if let Some(clock) = exit {
                replay_paf_animation(&mut detail, &page.command_detail[2], clock);
            }
            let start = items.len();
            draw_shell(
                items,
                images,
                page,
                &detail,
                mode,
                &[2, 4, 5, 6],
                &mut sequence,
                diagnostics,
            )?;
            for (object, messages, pitch) in [
                (3, &page.tactics_names, None),
                (5, &page.tactics_descriptions, Some(32)),
            ] {
                // The command detail's messages as the engine's text pool
                // left them.
                crate::camp_items_draw::draw_packet_pooled(
                    items,
                    images,
                    font,
                    raster,
                    &detail,
                    object,
                    messages.packet(u16::from(id)),
                    messages.local_tiles(),
                    [0, 0],
                    FIRST_KEY + 0x1d00_0000 + (u64::from(id) << 8) + object as u64,
                    mode,
                    pitch,
                    None,
                    detail_text
                        .map(|state| state.window.message(object))
                        .as_ref(),
                    &mut sequence,
                    diagnostics,
                )?;
            }
            shift_member(&mut items[start..], page.command_detail_alias, mode);
        }
    }
    let keys = [
        lycoris_engine::world::game_mode::CampWindowKey::ChrSInfoExit,
        lycoris_engine::world::game_mode::CampWindowKey::ChrSInfo,
    ];
    for (info, key) in [child.info.departing, child.info.active]
        .into_iter()
        .zip(keys)
    {
        let Some(info) = info else {
            continue;
        };
        draw_personal_info(
            items,
            images,
            page,
            font,
            raster,
            info,
            menu.text.message(key, 2).as_ref(),
            mode,
            &mut sequence,
            diagnostics,
        )?;
    }
    diagnostics.push(format!("[overlay.personal-status-live] character {} HP {}/{} STR {} DEF {} EVA {} LCK {}, {} quads; Volty source binding pending",
        facts.character,facts.stats.hp,facts.stats.max_hp,facts.stats.strength,facts.stats.defense,
        facts.stats.evasion,facts.stats.luck,items.len()-before));
    Ok(items.len() - before)
}

#[allow(clippy::too_many_arguments)]
fn draw_skill_list(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampPersonalPage,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    list: lycoris_engine::world::camp_status_lists::PersonalList,
    text: &lycoris_engine::world::game_mode::CampText,
    mode: DisplayMode,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    // The skill list's rows as the engine's text pool left them.
    let pool = |object| {
        text.message(
            lycoris_engine::world::game_mode::CampWindowKey::SkillList,
            object,
        )
    };
    let start = items.len();
    let mut plate = page.skill_list[0].clone();
    replay_paf_animation(&mut plate, &page.skill_list[1], list.clock());
    let mut rows: Vec<_> = (usize::from(list.top)..usize::from(list.count))
        .take(8)
        .collect();
    if let Some((old_top, down, clock)) = list.scroll {
        replay_paf_animation(&mut plate, &page.skill_scroll[0], 0.0);
        replay_paf_animation(
            &mut plate,
            &page.skill_scroll[if down { 1 } else { 2 }],
            f32::from_bits(clock),
        );
        rows = (usize::from(old_top)..usize::from(list.count))
            .take(8)
            .collect();
        rows.push(usize::from(if down { list.top + 7 } else { list.top }));
    }
    if let Some(clock) = list.exit_clock() {
        replay_paf_animation(&mut plate, &page.skill_list[2], clock);
    }
    // Names are objects 14..21, five rank stars per row start at object 23.
    // Objects 4/68 bind the camp headings 34/35.
    let mut hidden: Vec<_> = (13..67).collect();
    hidden.extend([3, 67]);
    draw_shell(
        items,
        images,
        page,
        &plate,
        mode,
        &hidden,
        sequence,
        diagnostics,
    )?;
    for (index, packet) in [(3, 34), (67, 35)] {
        draw_label_pooled(
            items,
            images,
            page,
            &plate,
            font,
            raster,
            mode,
            sequence,
            diagnostics,
            index,
            packet,
            pool(index + 1).as_ref(),
        )?;
    }
    for (row, index) in rows.into_iter().enumerate() {
        let id = list.ids[index];
        crate::camp_items_draw::draw_packet_pooled(
            items,
            images,
            font,
            raster,
            &plate,
            14 + row,
            page.skills.packet(id),
            page.skills.local_tiles(),
            [0, 0],
            FIRST_KEY + 0x1c00_0000 + (u64::from(id) << 8),
            mode,
            None,
            None,
            pool(14 + row).as_ref(),
            sequence,
            diagnostics,
        )?;
        for star in 0..5usize {
            let colour = if list.ranks[index] >= 5 {
                Some(0x8005_3264)
            } else if star < usize::from(list.ranks[index]) {
                Some(0x8000_6480)
            } else {
                None
            };
            let before = items.len();
            camp_dynamic_draw::draw_source_object(
                items,
                images,
                page.page(11)
                    .ok_or_else(|| io::Error::other("skill star texture absent"))?,
                &plate,
                22 + row * 5 + star,
                [0, 0],
                None,
                colour,
                sequence,
                diagnostics,
            )?;
            camp_dynamic_draw::widen_native_primitive(
                &mut items[before..],
                mode,
                &plate,
                22 + row * 5 + star,
            );
        }
    }
    draw_list_hand(items, images, page, &plate, &list.hand, 13, mode, sequence)?;
    shift_member(&mut items[start..], page.skill_list_alias, mode);
    Ok(())
}

/// Object 2 shows skill/item/technique descriptions at pitch 28.
#[allow(clippy::too_many_arguments)]
fn draw_personal_info(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampPersonalPage,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    info: lycoris_engine::world::camp_personal_info::PersonalInfoWindow,
    pool: Option<&lycoris_engine::message::text_pool::CampMsgText>,
    mode: DisplayMode,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    use lycoris_engine::world::camp_personal_info::PersonalInfoMessage;
    let start = items.len();
    let mut plate = page.personal_info[0].clone();
    replay_paf_animation(&mut plate, &page.personal_info[1], info.entry_clock());
    if let Some(clock) = info.exit_clock() {
        replay_paf_animation(&mut plate, &page.personal_info[2], clock);
    }
    draw_shell(
        items,
        images,
        page,
        &plate,
        mode,
        &[1],
        sequence,
        diagnostics,
    )?;
    let owned_asset;
    let (packet, local) = match info.message {
        PersonalInfoMessage::Skill(id) => (
            id.checked_sub(1)
                .and_then(|id| page.skill_descriptions.packet(id)),
            page.skill_descriptions.local_tiles(),
        ),
        PersonalInfoMessage::Equipment(id) => (
            if id == 0 {
                None
            } else {
                page.item_descriptions.packet(id)
            },
            page.item_descriptions.local_tiles(),
        ),
        PersonalInfoMessage::Technique {
            character,
            style,
            weapon,
            id,
        } => {
            // An empty technique slot has no
            // record to describe: the description is left out, as for an
            // id past the table.
            let technique = if id < 12 {
                page.technique_archive
                    .select_slot(character, style, weapon)?
            } else {
                None
            };
            match technique {
                Some(technique) => {
                    owned_asset = lycoris_session_assets::message_asset_from_rmf(
                        &technique.rmf,
                        u16::from(id) * 2 + 1,
                        page.build,
                    )?
                    .ok_or_else(|| {
                        io::Error::other("Personal Status technique description absent")
                    })?;
                    (
                        Some(owned_asset.packet.as_ref()),
                        owned_asset.local_tiles.as_deref(),
                    )
                }
                None => (None, None),
            }
        }
    };
    let colour = primitives(&plate)
        .get(1)
        .ok_or_else(|| io::Error::other("Personal Status info object2 absent"))?
        .colour;

    let colour = (colour & 0x00ff_ffff) | (u32::from(info.alpha) << 24);
    plate.blocks.push(paf::FrameBlock {
        offset: 0,
        timestamp: 0,
        record_count: 1,
        back_words: 0,
        forward_words: 0,
        records: vec![paf::Record {
            offset: 0,
            primitive: 1,
            unknown: 0,
            mask: 1 << 14,
            bytes: 12,
            commands: vec![paf::Command {
                slot: 7,
                field: paf::Field::Colour,
                kind: paf::CommandKind::Absolute,
                operand: colour.to_le_bytes().to_vec(),
            }],
        }],
        consumed: 24,
    });
    // The character info window's message as the engine's text pool left
    // it.
    crate::camp_items_draw::draw_packet_pooled(
        items,
        images,
        font,
        raster,
        &plate,
        2,
        packet,
        local,
        [0, 0],
        FIRST_KEY + 0x0B00_0000 + u64::from(info.exit_clock().is_some()) * 0x1_0000,
        mode,
        Some(28),
        None,
        pool,
        sequence,
        diagnostics,
    )?;
    shift_member(&mut items[start..], page.personal_info_alias, mode);
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/camp_personal_draw/tests.rs"]
mod tests;
