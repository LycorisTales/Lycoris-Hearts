use std::io;

use lycoris_engine::message::warp::WarpSnapshot;
use lycoris_formats::{paf, source::AssetSource};
use lycoris_render::{
    overlay::{OverlayImage, OverlayItem, TextureKey},
    paf_draw,
};
use lycoris_session_assets::item_window::read_texture_page;

use crate::live_message::{MAX_PAGE_BYTES, MAX_PAGE_TEXELS};

const MAP_MEMBERS: [usize; 3] = [422, 410, 622];
const PAGE_SLOTS: [[u16; 3]; 3] = [[29, 30, 31], [32, 33, 34], [26, 27, 28]];
const PAGE_MEMBERS: [[usize; 3]; 3] = [[50, 51, 52], [53, 54, 55], [56, 57, 58]];
/// The castle floor map's PAF5 plan by `floor + 2`; it plays `plan + 2`, the
/// fade-in that settles at alpha 0x80.
const CASTLE_FLOOR_PLANS: [usize; 9] = [0x270, 0x276, 0, 0x27C, 0x282, 0x288, 0x28E, 0x294, 0x29A];
/// The castle floor number opens PAF5 0x2A0 and writes object 1's source
/// `U0`/`V0` from this table by `floor + 2`.
const CASTLE_FLOOR_NUMBER: usize = 0x2A0;
const CASTLE_FLOOR_NUMBER_UV: [[u16; 2]; 9] = [
    [0x1BE, 0xA0],
    [0x1C0, 0xC0],
    [0, 0],
    [0x140, 0x80],
    [0x160, 0x80],
    [0x180, 0x80],
    [0x1A0, 0x80],
    [0x1C0, 0x80],
    [0x1E0, 0x80],
];

pub struct WarpWindowPage {
    names: [std::collections::BTreeMap<u16, lycoris_engine::message::MessageAsset>; 3],
    maps: [paf::Paf; 3],
    icon: paf::Paf,
    ring: paf::Paf,

    cursor: paf::Paf,

    marks: Vec<(u16, paf::Paf)>,
    /// Castle floor plans and their `plan + 2` fades by `floor + 2`; index 2
    /// (floor 0) is none.
    castle_floors: [Option<(paf::Paf, paf::Paf)>; 9],
    castle_floor_number: paf::Paf,
    /// The number's slides, PAF5 0x2A2/0x2A4/0x2A6/0x2A8.
    castle_floor_slides: Vec<(u16, paf::Paf)>,
    pages: [(u16, paf::TexturePageImage); 10],
    pub summary: String,
}

impl WarpWindowPage {
    pub fn load(source: &dyn AssetSource, build: lycoris_core::GameBuild) -> io::Result<Self> {
        let mut names = std::array::from_fn(|_| std::collections::BTreeMap::new());
        if let Some(warp_source) = lycoris_session_assets::WarpSource::load(source)? {
            for (index, region) in warp_source.regions.into_iter().enumerate() {
                let region =
                    lycoris_engine::message::warp::WarpRegion::parse(&region.points, region.names)?;
                for point in region
                    .points
                    .iter()
                    .filter(|point| matches!(point.kind, 2 | 3))
                {
                    if let Some(asset) = lycoris_session_assets::message_asset_from_rmf(
                        &region.name_rmf,
                        lycoris_engine::message::warp::name_packet(point.map),
                        build,
                    )? {
                        names[index].insert(point.map, asset);
                    }
                }
            }
        }
        let archive = paf::read_archive(source, 5, MAX_PAGE_BYTES)?
            .ok_or_else(|| io::Error::other("warp PAF archive 5 is absent"))?;
        let limits = paf::Limits::default();
        let member = |id: usize| -> io::Result<paf::Paf> {
            archive
                .member(id, &limits)?
                .ok_or_else(|| io::Error::other(format!("warp PAF5 member {id} is absent")))
        };
        let maps = [member(422)?, member(410)?, member(622)?];
        let icon = member(730)?;
        let ring = member(420)?;
        let cursor = member(2)?;
        let mut marks = Vec::new();
        for id in [
            416u16, 418, 428, 690, 692, 694, 696, 698, 732, 734, 736, 738, 740, 742, 744, 746, 748,
            750,
        ] {
            marks.push((id, member(usize::from(id))?));
        }
        let mut castle_floors: [Option<(paf::Paf, paf::Paf)>; 9] = Default::default();
        for (slot, &plan) in CASTLE_FLOOR_PLANS.iter().enumerate() {
            if plan == 0 {
                continue;
            }
            castle_floors[slot] = Some((member(plan)?, member(plan + 2)?));
        }
        let castle_floor_number = member(CASTLE_FLOOR_NUMBER)?;
        let mut castle_floor_slides = Vec::with_capacity(4);
        for id in [0x2A2u16, 0x2A4, 0x2A6, 0x2A8] {
            castle_floor_slides.push((id, member(usize::from(id))?));
        }
        let mut pages = Vec::with_capacity(10);
        pages.push((1, read_texture_page(source, 1, 1)?));
        for region in 0..3 {
            for index in 0..3 {
                pages.push((
                    PAGE_SLOTS[region][index],
                    read_texture_page(source, 0, PAGE_MEMBERS[region][index])?,
                ));
            }
        }
        let pages: [(u16, paf::TexturePageImage); 10] = pages
            .try_into()
            .map_err(|_| io::Error::other("warp's cursor page and nine 2-D pages are required"))?;
        Ok(Self {
            names, maps, icon, ring, cursor, marks, castle_floors, castle_floor_number,
            castle_floor_slides, pages,
            summary: "warp internal regions 0 town/422, 1 world/410, 2 castle/622; world icon730/ring420; disc189 pages 50..58 in native slots26..34".to_owned(),
        })
    }

    fn mark(&self, id: u16) -> Option<&paf::Paf> {
        self.marks
            .iter()
            .find(|(held, _)| *held == id)
            .map(|(_, paf)| paf)
    }

    fn page(&self, slot: u16) -> Option<&paf::TexturePageImage> {
        self.pages
            .iter()
            .find(|(held, _)| *held == slot)
            .map(|(_, page)| page)
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_member(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    source: &WarpWindowPage,
    member: &paf::Paf,
    member_id: usize,
    sequence: &mut u32,
    position: [i16; 2],
    visible: impl FnMut(usize) -> bool,
    angles: &[(usize, f32)],
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    emit_member_with_uv(
        items,
        images,
        source,
        member,
        member_id,
        sequence,
        position,
        visible,
        angles,
        &[],
        diagnostics,
    )
}

/// [`emit_member`] with owner-written source `U0`/`V0` per primitive.
#[allow(clippy::too_many_arguments)]
fn emit_member_with_uv(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    source: &WarpWindowPage,
    member: &paf::Paf,
    member_id: usize,
    sequence: &mut u32,
    position: [i16; 2],
    mut visible: impl FnMut(usize) -> bool,
    angles: &[(usize, f32)],
    source_uvs: &[(usize, [u16; 2])],
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    let evaluated = member.evaluate(0.0, [0, 0]);
    let mut bindings = Vec::with_capacity(evaluated.primitives.len());
    for (index, primitive) in evaluated.primitives.iter().enumerate() {
        if !visible(index) {
            bindings.push(paf_draw::PrimitiveOverride {
                hide: true,
                ..Default::default()
            });
            continue;
        }
        let Some(word) = primitive.page() else {
            bindings.push(paf_draw::PrimitiveOverride {
                show: true,
                translate: position,
                ..Default::default()
            });
            continue;
        };
        let slot = word.texture_slot(0, 10);
        let Some(page) = source.page(slot) else {
            diagnostics.push(format!(
                "[overlay.warp-page-missing] PAF5 member {member_id} names 2-D slot {slot}"
            ));
            bindings.push(paf_draw::PrimitiveOverride {
                hide: true,
                ..Default::default()
            });
            continue;
        };
        let binding = word.binding(paf::PSMT8H);
        let key = TextureKey {
            id: 0xC518_0000_0000_0000
                | (u64::from(slot) << 32)
                | (u64::from(binding.clut_block) << 16)
                | (u64::from(binding.psm) << 8)
                | u64::from(binding.csa),
            revision: 1,
        };
        let dimensions = if let Some(image) = images.iter().find(|image| image.key == key) {
            image.dimensions
        } else {
            let rgba = page.rgba(&binding, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_PAGE_BYTES)?;
            let dimensions = rgba.dimensions;
            images.push(OverlayImage::new(key, &rgba)?);
            dimensions
        };
        bindings.push(paf_draw::PrimitiveOverride {
            page: Some(paf_draw::PageRef { key, dimensions }),
            show: true,
            translate: position,
            ..Default::default()
        });
    }
    for (index, primitive) in evaluated.primitives.iter().enumerate() {
        if bindings[index].hide {
            continue;
        }
        let mut single = vec![
            paf_draw::PrimitiveOverride {
                hide: true,
                ..Default::default()
            };
            bindings.len()
        ];
        single[index] = bindings[index];
        if let Some(&(_, uv)) = source_uvs.iter().find(|(object, _)| *object == index) {
            single[index].source_uv = Some(uv);
        }
        if let Some(&(_, angle)) = angles.iter().find(|(object, _)| *object == index) {
            single[index].angle = Some(angle);
        }
        let draw = paf_draw::SequenceDraw {
            paf: member,
            clock: 0.0,
            offset: [0, 0],
            seed: 0,
            priority: primitive
                .depth
                .and_then(|depth| u16::try_from(depth).ok())
                .unwrap_or(900),
            colour: None,
            scale: None,
            translate: [0, 0],
        };
        let composed = paf_draw::sequence_items_with(&draw, None, *sequence, &single)?;
        *sequence = paf_draw::next_sequence(*sequence, &composed);
        items.extend(composed.items);
    }
    Ok(())
}

/// Draw source map planes and the world map's admitted destination icons.
/// The PAF setup marks most base fragments hidden; an ON map display has
/// activated its own background planes. The world map's covers (410
/// primitives 7..22) follow their flags; primitives 23..47 keep the setup's
/// hidden bit. The world display draws its base and goal icons but no
/// current-location marker.
pub fn draw(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    source: &WarpWindowPage,
    warp: &WarpSnapshot,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    let region = usize::from(warp.region);
    if region >= 3 {
        diagnostics.push(format!("[overlay.warp-region-invalid] {}", warp.region));
        return Ok(0);
    };
    let before = items.len();
    let mut sequence = 0x1A000;
    // The map planes are one picture, not a repeating texture: in Fit to
    // window the sides are black (decision 8). 1000 is the maps' deepest
    // layer, their edge strips.
    crate::camp_menu_draw::push_side_bars(items, 1000, &mut sequence);
    let map = &source.maps[region];
    let base_end = match region {
        0 => 7,
        1 => 7,
        _ => 9,
    };
    emit_member(
        items,
        images,
        source,
        map,
        MAP_MEMBERS[region],
        &mut sequence,
        [0, 0],
        |index| {
            index < base_end
                || (region == 1
                    && lycoris_engine::message::warp::WORLD_MAP_COVERS
                        .iter()
                        .enumerate()
                        .any(|(bit, (object, _))| {
                            usize::from(*object) == index + 1 && warp.covers & (1 << bit) != 0
                        }))
        },
        &[],
        diagnostics,
    )?;
    if region == 1 {
        for (index, point) in warp
            .points
            .iter()
            .take(24)
            .enumerate()
            .filter(|(_, point)| point.kind == 1 && (1..=25).contains(&point.id))
        {
            let mut icon = source.icon.clone();
            if warp.navigable_mask & (1 << index) != 0 {
                let member = if point.id == warp.origin_point {
                    734
                } else {
                    732
                };
                let animation = source.mark(member).ok_or_else(|| {
                    io::Error::other(format!("warp icon animation {member} absent"))
                })?;
                let clock = f32::from_bits(warp.animation_clock_bits)
                    % f32::from(animation.duration.max(1));
                crate::item_window_draw::replay_paf_animation(&mut icon, animation, clock);
            }
            emit_member(
                items,
                images,
                source,
                &icon,
                730,
                &mut sequence,
                [point.x, point.y],
                |_| true,
                &[],
                diagnostics,
            )?;
        }
        if let Some(selected) = warp.points.get(usize::from(warp.selected_index)) {
            emit_member(
                items,
                images,
                source,
                &source.ring,
                420,
                &mut sequence,
                [selected.x, selected.y],
                |_| true,
                &[],
                diagnostics,
            )?;
        }
    } else if !warp.points.is_empty() {
        diagnostics.push(format!("[overlay.warp-region-icon-pending] region {region} has {} admitted points, but its map-display icon owner is not qualified", warp.points.len()));
    }
    if let Some(base) = &warp.base {
        draw_map_camp_marks(items, images, source, warp.region, base, diagnostics)?;
    } else {
        emit_map_icons(
            items,
            images,
            source,
            &warp.icons.slots,
            warp.icons.floor,
            f32::from_bits(warp.animation_clock_bits),
            &mut sequence,
            diagnostics,
        )?;
    }

    if let Some(position) = warp.cursor {
        let priority = source
            .cursor
            .evaluate(0.0, [0, 0])
            .primitives
            .first()
            .and_then(|primitive| primitive.depth)
            .and_then(|value| u16::try_from(value).ok())
            .unwrap_or(869);
        crate::cursor_orbit_draw::draw(
            items,
            &warp.cursor_orbit,
            priority.saturating_add(1),
            lycoris_render::view::DisplayMode::FourThree,
            &mut sequence,
        );
        emit_member(
            items,
            images,
            source,
            &source.cursor,
            2,
            &mut sequence,
            position,
            |_| true,
            &[],
            diagnostics,
        )?;
    }
    diagnostics.push(format!(
        "[overlay.warp-source] region {region}, PAF5 map {}, {} admitted points, {} quads",
        MAP_MEMBERS[region],
        warp.points.len(),
        items.len() - before
    ));
    Ok(items.len() - before)
}

const MAP_CAMP_CLUT_NUM: u8 = 0;

/// The warp map's name in modes 2/3 takes the hovered map's RMF packet and
/// clears object 2 off a point. Packets/tiles are prepared at load.
#[allow(clippy::too_many_arguments)]
pub fn draw_warp_name(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    source: &WarpWindowPage,
    warp: &WarpSnapshot,
    font: &lycoris_formats::font::Font,
    raster: Option<&crate::live_message::GlyphRaster<'_>>,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    draw_warp_name_pooled(items, images, source, warp, font, raster, diagnostics, None)
}

/// [`draw_warp_name`] with the warp map name's object-2 message as the text
/// pool left it (`field_text`).
#[allow(clippy::too_many_arguments)]
pub fn draw_warp_name_pooled(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    source: &WarpWindowPage,
    warp: &WarpSnapshot,
    font: &lycoris_formats::font::Font,
    raster: Option<&crate::live_message::GlyphRaster<'_>>,
    diagnostics: &mut Vec<String>,
    pool: Option<&lycoris_engine::message::text_pool::CampMsgText>,
) -> io::Result<usize> {
    let Some(map) = warp.name_map else {
        return Ok(0);
    };
    let Some(asset) = source
        .names
        .get(usize::from(warp.region))
        .and_then(|names| names.get(&map))
    else {
        diagnostics.push(format!(
            "[overlay.warp-name-missing] region {} map {}",
            warp.region, map
        ));
        return Ok(0);
    };
    draw_map_camp_name_message(
        items,
        images,
        source,
        warp.region,
        &asset.packet,
        asset.local_tiles.as_deref(),
        pool,
        font,
        raster,
        diagnostics,
    )
}

/// A nonzero castle floor creates the floor number display, which owns the
/// floor map. The plan plays its `plan + 2` fade from creation; the number
/// replays its slides (0x2A2..0x2A8) over the primitive pool, which PAF
/// playback edits in place.
pub fn draw_castle_floor(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    source: &WarpWindowPage,
    number: &lycoris_engine::world::game_mode::FloorNumber,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    let slot_of = |floor: i8| {
        usize::try_from(i32::from(floor) + 2)
            .ok()
            .filter(|slot| *slot < CASTLE_FLOOR_PLANS.len() && *slot != 2)
    };
    let mut sequence = 0x1B000;
    if let Some((floor, clock)) = number.plan() {
        let Some(slot) = slot_of(floor) else {
            diagnostics.push(format!("[overlay.castle-floor-invalid] plan floor {floor}"));
            return Ok(());
        };
        if let Some((plan, fade)) = &source.castle_floors[slot] {
            let mut posed = plan.clone();
            posed.compose_animation(fade, clock.min(f32::from(fade.duration)));
            emit_member(
                items,
                images,
                source,
                &posed,
                CASTLE_FLOOR_PLANS[slot],
                &mut sequence,
                [0, 0],
                |_| true,
                &[],
                diagnostics,
            )?;
        }
    }
    let Some(slot) = slot_of(number.shown) else {
        diagnostics.push(format!(
            "[overlay.castle-floor-invalid] number floor {}",
            number.shown
        ));
        return Ok(());
    };
    let slide = |id: u16| {
        source
            .castle_floor_slides
            .iter()
            .find(|(held, _)| *held == id)
            .map(|(_, paf)| paf)
    };
    let mut posed = source.castle_floor_number.clone();
    if let Some(settled) = number.settled_slide.and_then(slide) {
        posed.compose_animation(settled, f32::from(settled.duration));
    }
    if let Some((id, clock)) = number.slide()
        && let Some(running) = slide(id)
    {
        posed.compose_animation(running, clock.min(f32::from(running.duration)));
    }
    emit_member_with_uv(
        items,
        images,
        source,
        &posed,
        CASTLE_FLOOR_NUMBER,
        &mut sequence,
        [0, 0],
        |_| true,
        &[],
        &[(0, CASTLE_FLOOR_NUMBER_UV[slot])],
        diagnostics,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn draw_map_camp_name(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    source: &WarpWindowPage,
    region: u8,
    packet: &[u8],
    local_tiles: Option<&lycoris_formats::font::TilePage>,
    font: &lycoris_formats::font::Font,
    raster: Option<&crate::live_message::GlyphRaster<'_>>,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    draw_map_camp_name_pooled(
        items,
        images,
        source,
        region,
        packet,
        local_tiles,
        None,
        font,
        raster,
        diagnostics,
    )
}

/// [`draw_map_camp_name`] with the map camp's text (`menu.text`): the map
/// name's object-2 message as the engine's text pool left it.
#[allow(clippy::too_many_arguments)]
pub fn draw_map_camp_name_pooled(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    source: &WarpWindowPage,
    region: u8,
    packet: &[u8],
    local_tiles: Option<&lycoris_formats::font::TilePage>,
    text: Option<&lycoris_engine::world::game_mode::CampText>,
    font: &lycoris_formats::font::Font,
    raster: Option<&crate::live_message::GlyphRaster<'_>>,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    let pool = text
        .and_then(|text| text.message(lycoris_engine::world::game_mode::CampWindowKey::MapName, 2));
    draw_map_camp_name_message(
        items,
        images,
        source,
        region,
        packet,
        local_tiles,
        pool.as_ref(),
        font,
        raster,
        diagnostics,
    )
}

/// The map name of a map display (the camp's or the field warp window's)
/// with its object-2 message as the text pool left it:
/// no slot draws nothing, dropped glyphs have no sprite.
#[allow(clippy::too_many_arguments)]
pub fn draw_map_camp_name_message(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    source: &WarpWindowPage,
    region: u8,
    packet: &[u8],
    local_tiles: Option<&lycoris_formats::font::TilePage>,
    pool: Option<&lycoris_engine::message::text_pool::CampMsgText>,
    font: &lycoris_formats::font::Font,
    raster: Option<&crate::live_message::GlyphRaster<'_>>,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    use lycoris_engine::message::{MessagePacket, layout::SpacingTable};
    if pool.is_some_and(|text| !text.shown()) {
        return Ok(0);
    }
    let Some(map) = source.maps.get(usize::from(region)) else {
        return Ok(0);
    };
    let primitives = crate::item_window_draw::primitives(map);
    let Some(object) = primitives.get(1) else {
        return Ok(0);
    };
    let style = crate::item_window_draw::camp_text_style(object.scale);
    let parsed = MessagePacket::parse(0, packet, style, crate::live_message::MAX_TOKENS)?;
    let metrics = SpacingTable::new(font);
    let laid = match pool {
        Some(text) => parsed.simple_page_dropping([0, 0], style, &metrics, &text.dropped_set()),
        None => parsed.simple_page_with_style([0, 0], style, &metrics),
    };
    let Some([first, _]) = lycoris_engine::message::camp_windows::first_glyph_sprite(&laid) else {
        return Ok(0);
    };
    let Some(right) = laid
        .lines
        .iter()
        .flat_map(|line| &line.glyphs)
        .filter(|glyph| glyph.kind == lycoris_engine::message::layout::DrawKind::Glyph)
        .max_by_key(|glyph| glyph.x)
        .map(|glyph| glyph.x + lycoris_engine::message::layout::glyph_box(glyph.dimensions)[0])
    else {
        return Ok(0);
    };
    let box_right = f32::from(object.position[0]) + f32::from(object.size[0]) * object.scale[0];
    let right_after_reflect = i32::from(object.position[0]) + right - first;
    let shift = (box_right - right_after_reflect as f32).round_ties_even() as i32;
    let mut sequence = 0x1B800;
    crate::camp_dynamic_draw::draw_laid_with_local(
        items,
        images,
        font,
        local_tiles,
        raster,
        map,
        1,
        [i16::try_from(shift).unwrap_or(0), 0],
        laid,
        0xC51A_0A00 + u64::from(region),
        None,
        lycoris_engine::message::camp_windows::clut_bank(MAP_CAMP_CLUT_NUM),
        &mut sequence,
        diagnostics,
    )
}

/// The two base icons, main goal and sub goal, each playing its looping
/// animation, drawn in the order their windows were made (record order).
/// An icon shows only on its own floor, except the second base icon, which a
/// floor change never hides.
#[allow(clippy::too_many_arguments)]
fn emit_map_icons(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    source: &WarpWindowPage,
    icons: &[Option<lycoris_engine::world::game_mode::MapIcon>; 4],
    floor: i8,
    clock: f32,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    for (slot, icon) in lycoris_engine::world::game_mode::MapIcon::draw_order(icons)
        .into_iter()
        .flatten()
    {
        if slot != 1 && icon.floor != floor {
            continue;
        }
        let (Some(setup), Some(anim)) = (source.mark(icon.setup), source.mark(icon.anim)) else {
            diagnostics.push(format!(
                "[overlay.map-icon-member-missing] {} {}",
                icon.setup, icon.anim
            ));
            continue;
        };
        let mut member = setup.clone();
        let duration = f32::from(anim.duration.max(1));
        crate::item_window_draw::replay_paf_animation(&mut member, anim, clock % duration);
        emit_member(
            items,
            images,
            source,
            &member,
            usize::from(icon.setup),
            sequence,
            icon.position,
            |_| true,
            &[],
            diagnostics,
        )?;
    }
    Ok(())
}

pub fn draw_map_camp_marks(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    source: &WarpWindowPage,
    region: u8,
    map: &lycoris_engine::world::game_mode::MapCamp,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    let before = items.len();
    let mut sequence = 0x1B000;
    let clock = map.anim_clock();
    let looped = |anim: &paf::Paf| {
        let duration = f32::from(anim.duration.max(1));
        clock % duration
    };
    if region == 1 {
        for position in map.warp_icons.iter().flatten() {
            emit_member(
                items,
                images,
                source,
                &source.icon,
                730,
                &mut sequence,
                *position,
                |_| true,
                &[],
                diagnostics,
            )?;
        }
    }
    emit_map_icons(
        items,
        images,
        source,
        &map.icons,
        map.floor,
        clock,
        &mut sequence,
        diagnostics,
    )?;
    if let Some(marker) = map.marker
        && marker.floor == map.floor
    {
        let setup = match region {
            1 => 418,
            0 => 428,
            _ => 690,
        };
        if let (Some(setup_member), Some(anim)) = (source.mark(setup), source.mark(416)) {
            let mut member = setup_member.clone();
            crate::item_window_draw::replay_paf_animation(&mut member, anim, looped(anim));
            let arrow = marker.arrow();
            let angles: Vec<(usize, f32)> =
                arrow.map(|angle| (1usize, angle)).into_iter().collect();
            emit_member(
                items,
                images,
                source,
                &member,
                usize::from(setup),
                &mut sequence,
                marker.position,
                |index| index == 0 || (index == 1 && arrow.is_some()),
                &angles,
                diagnostics,
            )?;
        }
    }
    Ok(items.len() - before)
}
