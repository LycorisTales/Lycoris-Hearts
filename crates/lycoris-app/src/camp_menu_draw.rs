use crate::item_window_draw::replay_paf_animation;
use crate::live_message::GlyphRaster;
use crate::live_message::{MAX_PAGE_BYTES, MAX_PAGE_TEXELS};
use lycoris_core::GameBuild;
use lycoris_engine::world::camp_presentation::CampPresentation;
use lycoris_engine::world::game_mode::{CampMenu, CampPage};
use lycoris_formats::font::Font;
use lycoris_formats::{paf, source::AssetSource};
use lycoris_render::{
    overlay::{OverlayImage, OverlayItem, OverlayKind, Space, TextureKey},
    paf_draw, view,
};
use lycoris_session_assets::item_window::read_texture_page;
use std::{io, sync::Mutex};

/// Immutable Camp page pixels survive animation frames. A page owner drops
/// this cache with its source; moving a PAF object does not change its texels.
#[derive(Default)]
pub(crate) struct CampTextureCache {
    images: Mutex<Vec<OverlayImage>>,
}

impl CampTextureCache {
    pub(crate) fn publish(
        &self,
        images: &mut Vec<OverlayImage>,
        key: TextureKey,
        page: &paf::TexturePageImage,
        binding: &paf::PageBinding,
    ) -> io::Result<[u32; 2]> {
        if let Some(image) = images.iter().find(|image| image.key == key) {
            return Ok(image.dimensions);
        }
        let mut cached = self
            .images
            .lock()
            .map_err(|_| io::Error::other("Camp texture cache poisoned"))?;
        if let Some(image) = cached.iter().find(|image| image.key == key) {
            let dimensions = image.dimensions;
            images.push(image.clone());
            return Ok(dimensions);
        }
        let rgba = page.rgba(binding, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_PAGE_BYTES)?;
        let image = OverlayImage::new(key, &rgba)?;
        let bytes = image.pixels.len() * std::mem::size_of::<[u8; 4]>();
        const LIMIT: usize = 16 * 1024 * 1024;
        if bytes <= LIMIT {
            let mut retained: usize = cached
                .iter()
                .map(|image| image.pixels.len() * std::mem::size_of::<[u8; 4]>())
                .sum();
            while retained.saturating_add(bytes) > LIMIT {
                let oldest = cached.remove(0);
                retained -= oldest.pixels.len() * std::mem::size_of::<[u8; 4]>();
            }
            cached.push(image.clone());
        }
        images.push(image);
        Ok(rgba.dimensions)
    }
}

pub struct CampMenuPage {
    pub(crate) cursor_layout: lycoris_engine::world::camp_cursor_layout::CampCursorLayout,
    rows: [paf::Paf; 6],
    back: paf::Paf,
    cursor_feather: paf::Paf,

    cursor_line: paf::Paf,
    cursor_line_anim: paf::Paf,
    money_plate: paf::Paf,
    money_entry: paf::Paf,
    clock_plate: paf::Paf,
    clock_entry: paf::Paf,
    vp_gauge: paf::Paf,
    vp_entry: paf::Paf,
    vp_exit: paf::Paf,
    money_exit: paf::Paf,
    party_positions: paf::Paf,
    card_setup: paf::Paf,
    card_entry: paf::Paf,
    status_ctrl: paf::Paf,
    status_enter: paf::Paf,
    personal: Option<crate::camp_personal_draw::CampPersonalPage>,
    personal_error: Option<String>,
    pages: [(u16, paf::TexturePageImage); 7],
    texture_cache: CampTextureCache,
    aliases: Vec<i16>,
    dynamic: Option<crate::camp_dynamic_draw::CampDynamicPage>,
    dynamic_error: Option<String>,
    pub summary: String,
}

impl CampMenuPage {
    pub(crate) fn validate_required_sources(
        &self,
        menu: &CampMenu,
        presentation: Option<&CampPresentation>,
    ) -> io::Result<()> {
        if !menu.active
            || menu.settings_child_active()
            || menu.page == CampPage::Map
            || (menu.page == CampPage::Dictionary
                && menu.dictionary.is_some_and(|wrapper| wrapper.constructed))
        {
            return Ok(());
        }
        if menu.page == CampPage::PersonalStatus {
            if self.personal.is_none() {
                return Err(io::Error::other(format!(
                    "active PersonalStatus source page unavailable: {}",
                    self.personal_error
                        .as_deref()
                        .unwrap_or("personal page absent")
                )));
            }
            if menu.personal_facts.is_none() || menu.status_personal.is_none() {
                return Err(io::Error::other(
                    "active PersonalStatus requires its live facts and retained child",
                ));
            }
        }
        let draws_party_card = presentation.is_some_and(|facts| {
            facts
                .party
                .iter()
                .take(4)
                .enumerate()
                .any(|(slot, card)| card.is_some() && menu.party_card_windows[slot].is_some())
        });
        if draws_party_card && (self.dynamic.is_none() || self.page(11).is_none()) {
            return Err(io::Error::other(format!(
                "retained Camp party cards require the source dynamic page and slot11: {}",
                self.dynamic_error
                    .as_deref()
                    .unwrap_or("Camp slot11 absent")
            )));
        }
        Ok(())
    }

    pub(crate) fn alias(&self, id: u16, mode: view::DisplayMode) -> i16 {
        if mode == view::DisplayMode::SixteenNine {
            self.aliases.get(usize::from(id)).copied().unwrap_or(0)
        } else {
            0
        }
    }

    pub fn load(source: &dyn AssetSource, build: GameBuild) -> io::Result<Self> {
        let archive = paf::read_archive(source, 5, MAX_PAGE_BYTES)?
            .ok_or_else(|| io::Error::other("camp PAF archive 5 is absent"))?;
        let limits = paf::Limits::default();
        let cursor_layout =
            lycoris_engine::world::camp_cursor_layout::CampCursorLayout::load(&archive)?;

        let kods = archive.kods()?;
        let aliases = (0..kods.count)
            .map(|id| {
                if kods.has_second_table {
                    kods.raw(id, true).map(|value| value as i16)
                } else {
                    Ok(0)
                }
            })
            .collect::<io::Result<Vec<_>>>()?;
        let mut rows = Vec::new();
        for id in (20..=30).step_by(2) {
            rows.push(
                archive
                    .member(id, &limits)?
                    .ok_or_else(|| io::Error::other(format!("camp PAF member {id} is absent")))?,
            );
        }
        let rows: [paf::Paf; 6] = rows
            .try_into()
            .map_err(|_| io::Error::other("six camp rows required"))?;
        let back = archive
            .member(18, &limits)?
            .ok_or_else(|| io::Error::other("camp back PAF member 18 absent"))?;
        let cursor_feather = archive
            .member(2, &limits)?
            .ok_or_else(|| io::Error::other("camp cursor PAF member 2 absent"))?;
        let cursor_line = archive
            .member(4, &limits)?
            .ok_or_else(|| io::Error::other("camp cursor line PAF member 4 absent"))?;
        let cursor_line_anim = archive
            .member(500, &limits)?
            .ok_or_else(|| io::Error::other("camp cursor line PAF member 500 absent"))?;
        let money_plate = archive
            .member(10, &limits)?
            .ok_or_else(|| io::Error::other("camp money PAF member 10 absent"))?;
        let money_entry = archive
            .member(508, &limits)?
            .ok_or_else(|| io::Error::other("camp money entry PAF member 508 absent"))?;
        let clock_plate = archive
            .member(12, &limits)?
            .ok_or_else(|| io::Error::other("camp clock PAF member 12 absent"))?;
        let clock_entry = archive
            .member(14, &limits)?
            .ok_or_else(|| io::Error::other("camp clock entry PAF member 14 absent"))?;
        let vp_gauge = archive
            .member(502, &limits)?
            .ok_or_else(|| io::Error::other("camp VP gauge PAF member 502 absent"))?;
        let vp_entry = archive
            .member(504, &limits)?
            .ok_or_else(|| io::Error::other("camp VP gauge entry PAF member 504 absent"))?;

        let vp_exit = archive
            .member(506, &limits)?
            .ok_or_else(|| io::Error::other("camp VP gauge exit PAF member 506 absent"))?;
        let money_exit = archive
            .member(510, &limits)?
            .ok_or_else(|| io::Error::other("camp money exit PAF member 510 absent"))?;
        let party_positions = archive
            .member(250, &limits)?
            .ok_or_else(|| io::Error::other("camp party anchors PAF member 250 absent"))?;
        let card_setup = archive
            .member(252, &limits)?
            .ok_or_else(|| io::Error::other("camp party card PAF member 252 absent"))?;
        let card_entry = archive
            .member(254, &limits)?
            .ok_or_else(|| io::Error::other("camp party card entry PAF member 254 absent"))?;
        let status_ctrl = archive
            .member(514, &limits)?
            .ok_or_else(|| io::Error::other("camp Status controller PAF member 514 absent"))?;
        let status_enter = archive.member(284, &limits)?.ok_or_else(|| {
            io::Error::other("camp Status controller entry PAF member 284 absent")
        })?;
        let pages = [
            (1, read_texture_page(source, 1, 1)?),
            (10, read_texture_page(source, 0, 31)?),
            (11, read_texture_page(source, 0, 35)?),
            (12, read_texture_page(source, 0, 36)?),
            // CCampBookViewWindow::Init 0x3F79D8..0x3F7A08: files 0x2B..0x2D.
            (13, read_texture_page(source, 0, 0x2B)?),
            (14, read_texture_page(source, 0, 0x2C)?),
            (15, read_texture_page(source, 0, 0x2D)?),
        ];
        let (dynamic, dynamic_error) =
            match crate::camp_dynamic_draw::CampDynamicPage::load(source, build) {
                Ok(dynamic) => (Some(dynamic), None),
                Err(error) => (None, Some(error.to_string())),
            };
        let (personal, personal_error) =
            match crate::camp_personal_draw::CampPersonalPage::load(source, build) {
                Ok(page) => (Some(page), None),
                Err(error) => (None, Some(error.to_string())),
            };
        Ok(Self { cursor_layout, rows, back, cursor_feather, cursor_line, cursor_line_anim, money_plate, money_entry, clock_plate, clock_entry, vp_gauge, vp_entry, vp_exit, money_exit, party_positions, card_setup, card_entry, status_ctrl, status_enter, personal, personal_error, pages, texture_cache: CampTextureCache::default(), aliases, dynamic, dynamic_error, summary: "camp menu archive 5: back18, feather2, clock12+14, VP502+504, money10+508, retained rows20..30 with queued32/34/36/38/40, retained cards252 with queued254/260/262 and exit258, Status controller514+284 and personal child512+280; texture slot1 disc190/1 and slots10/11/12 disc189/31/35/36".to_owned() })
    }

    pub(crate) fn page(&self, slot: u16) -> Option<&paf::TexturePageImage> {
        self.pages
            .iter()
            .find(|(held, _)| *held == slot)
            .map(|(_, image)| image)
    }
    pub(crate) fn personal(&self) -> Option<&crate::camp_personal_draw::CampPersonalPage> {
        self.personal.as_ref()
    }
    pub(crate) fn dynamic(&self) -> Option<&crate::camp_dynamic_draw::CampDynamicPage> {
        self.dynamic.as_ref()
    }
    pub(crate) fn cursor_feather(&self) -> &paf::Paf {
        &self.cursor_feather
    }
    pub(crate) fn cursor_line(&self) -> (&paf::Paf, &paf::Paf) {
        (&self.cursor_line, &self.cursor_line_anim)
    }
}

pub(crate) fn top_tag_object(
    page: &CampMenuPage,
    menu: &CampMenu,
    tag: u8,
    mode: view::DisplayMode,
) -> Option<crate::camp_cursor_draw::CursorObject> {
    page.cursor_layout.point_object(
        menu,
        lycoris_engine::world::game_mode::CampCursorPoint::TopTag(tag),
        mode == view::DisplayMode::SixteenNine,
    )
}

pub(crate) fn status_card_object(
    page: &CampMenuPage,
    menu: &CampMenu,
    presentation: &CampPresentation,
    slot: u8,
    mode: view::DisplayMode,
) -> Option<crate::camp_cursor_draw::CursorObject> {
    presentation.party.get(usize::from(slot))?.as_ref()?;
    page.cursor_layout
        .party_card_object(menu, slot, mode == view::DisplayMode::SixteenNine)
}

pub(crate) fn emit_source_member(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampMenuPage,
    member: &paf::Paf,
    id: u16,
    sequence: &mut u32,
    priority: u16,
    translate: [i16; 2],
    mode: view::DisplayMode,
    shown: &[usize],
    suppressed: &[usize],
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    emit_source_member_at(
        items,
        images,
        page,
        member,
        id,
        sequence,
        priority,
        translate,
        mode,
        shown,
        suppressed,
        0.0,
        diagnostics,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_source_member_at(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampMenuPage,
    member: &paf::Paf,
    id: u16,
    sequence: &mut u32,
    priority: u16,
    translate: [i16; 2],
    mode: view::DisplayMode,
    shown: &[usize],
    suppressed: &[usize],
    clock: f32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    emit_source_member_rotated(
        items,
        images,
        page,
        member,
        id,
        sequence,
        priority,
        translate,
        mode,
        shown,
        suppressed,
        clock,
        &[],
        diagnostics,
    )
}

/// The attribute seed a camp PAF member's frames merge over. Item Use's
/// OrderGet (460) and Warning (758) windows take the camp window wide seed
/// too (console 16:9 shows both squeezed), and so do PlayUseEffect's
/// CCampPlayPafAnim windows (456 grow, 458 recovery): SetEffect 40D520 places
/// them on a squeezed window object, and their own masks (0xD0000000) leave
/// bit 27 to the seed. Unsqueezed, the 16:9 sparkle sat off the screen edge.
/// The discard Count window (370, CItemCountWindowBase) masks 0xF7FFFFFF, so
/// its plate and number take bit 27 from CCampWindow::Setup 321020, which
/// sets it on every window sprite in 16:9.
pub(crate) fn camp_window_seed(id: u16) -> u32 {
    paf::SEED_ATTRIBUTE
        | if (20..=30).contains(&id) || matches!(id, 2 | 350 | 370 | 456 | 458 | 460 | 758) {
            paf::ATTRIBUTE_WIDE_SCALE
        } else {
            0
        }
}

/// [`emit_source_member_at`] with owner `SetRotation` angles per object index.
#[allow(clippy::too_many_arguments)]
fn emit_source_member_rotated(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampMenuPage,
    member: &paf::Paf,
    id: u16,
    sequence: &mut u32,
    priority: u16,
    translate: [i16; 2],
    mode: view::DisplayMode,
    shown: &[usize],
    suppressed: &[usize],
    clock: f32,
    angles: &[(usize, f32)],
    _diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    let evaluated = member.evaluate(clock, [0, 0]);
    let translate = [
        translate[0].saturating_add(page.alias(id, mode)),
        translate[1],
    ];
    let seed = camp_window_seed(id);
    let mut bindings = Vec::with_capacity(evaluated.primitives.len());
    for (index, primitive) in evaluated.primitives.iter().enumerate() {
        if suppressed.contains(&index) || (primitive.hidden(seed) && !shown.contains(&index)) {
            bindings.push(paf_draw::PrimitiveOverride {
                hide: true,
                ..Default::default()
            });
            continue;
        }
        let Some(word) = primitive.page() else {
            bindings.push(paf_draw::PrimitiveOverride::default());
            continue;
        };
        let slot = word.texture_slot(0, 10);
        let Some(source) = page.page(slot) else {
            return Err(io::Error::other(format!(
                "emitted Camp PAF member {id} requires missing 2-D slot {slot}"
            )));
        };
        let binding = word.binding(paf::PSMT8H);
        let key = TextureKey {
            id: 0xC500_0000_0000_0000
                | (u64::from(slot) << 32)
                | (u64::from(binding.clut_block) << 16)
                | (u64::from(binding.psm) << 8)
                | u64::from(binding.csa),
            revision: 1,
        };
        let dimensions = page.texture_cache.publish(images, key, source, &binding)?;

        bindings.push(paf_draw::PrimitiveOverride {
            page: Some(paf_draw::PageRef { key, dimensions }),
            ..Default::default()
        });
    }

    for (index, primitive) in evaluated.primitives.iter().enumerate() {
        if bindings[index].hide || suppressed.contains(&index) {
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
        single[index].show = shown.contains(&index);
        if let Some(&(_, angle)) = angles.iter().find(|(object, _)| *object == index) {
            single[index].angle = Some(angle);
        }
        let draw = paf_draw::SequenceDraw {
            paf: member,
            clock,
            offset: [0, 0],
            seed,
            priority: primitive
                .depth
                .and_then(|depth| u16::try_from(depth).ok())
                .unwrap_or(priority),
            colour: None,
            scale: None,
            translate,
        };
        let composed = paf_draw::sequence_items_with(&draw, None, *sequence, &single)?;
        *sequence = paf_draw::next_sequence(*sequence, &composed);
        for mut item in composed.items {
            if mode.overlay_horizontal_scale() != 1.0
                && primitive.attribute(seed) & paf::ATTRIBUTE_WIDE_SCALE != 0
                && item.space == Space::Plane
            {
                item.rect = view::overlay_wide_plane_rect(mode, item.rect);
                if let OverlayKind::ScriptSprite { points, .. } = &mut item.kind {
                    for point in points {
                        point[0] = (f64::from_bits(point[0])
                            * f64::from(mode.overlay_horizontal_scale()))
                        .to_bits();
                    }
                }
            }
            items.push(item);
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_line_sprite(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampMenuPage,
    member: &paf::Paf,
    position: [i16; 2],
    origin: [i16; 2],
    scale: [f32; 2],
    colours: Option<[u32; 4]>,
    priority: u16,
    mode: view::DisplayMode,
    sequence: &mut u32,
    _diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    let evaluated = member.evaluate(0.0, [0, 0]);
    let Some(primitive) = evaluated.primitives.first() else {
        return Ok(());
    };
    let Some(word) = primitive.page() else {
        return Ok(());
    };
    let slot = word.texture_slot(0, 10);
    let Some(source) = page.page(slot) else {
        return Err(io::Error::other(format!(
            "emitted Camp cursor line requires missing 2-D slot {slot}"
        )));
    };
    let binding = word.binding(paf::PSMT8H);
    let key = TextureKey {
        id: 0xC500_0000_0000_0000
            | (u64::from(slot) << 32)
            | (u64::from(binding.clut_block) << 16)
            | (u64::from(binding.psm) << 8)
            | u64::from(binding.csa),
        revision: 1,
    };
    let dimensions = page.texture_cache.publish(images, key, source, &binding)?;
    let over = paf_draw::PrimitiveOverride {
        show: true,
        scale: Some(scale),
        corner_colours: colours,
        page: Some(paf_draw::PageRef { key, dimensions }),
        ..Default::default()
    };
    let draw = paf_draw::SequenceDraw {
        paf: member,
        clock: 0.0,
        offset: [0, 0],
        seed: paf::ATTRIBUTE_WIDE_SCALE,
        priority,
        colour: None,
        scale: None,
        translate: [
            position[0].saturating_sub(origin[0]),
            position[1].saturating_sub(origin[1]),
        ],
    };
    let composed = paf_draw::sequence_items_with(&draw, None, *sequence, &[over])?;
    *sequence = paf_draw::next_sequence(*sequence, &composed);
    for mut item in composed.items {
        if mode.overlay_horizontal_scale() != 1.0 && item.space == Space::Plane {
            item.rect = view::overlay_wide_plane_rect(mode, item.rect);
            if let OverlayKind::ScriptSprite { points, .. } = &mut item.kind {
                for point in points {
                    point[0] = (f64::from_bits(point[0])
                        * f64::from(mode.overlay_horizontal_scale()))
                    .to_bits();
                }
            }
        }
        items.push(item);
    }
    Ok(())
}

#[must_use]
pub(crate) fn clock_dial(clock: i32) -> (usize, f32) {
    let time = (clock as u32) % 5_184_000;
    let hidden = if (1_296_001..3_888_001).contains(&time) {
        5
    } else {
        4
    };
    let hour = (time / 216_000) % 12;
    let tau = f32::from_bits(0x40C9_0FDB);
    let mut angle = (tau - f32::from_bits(0x3F06_0A92) * hour as f32) % tau;
    if angle < 0.0 {
        angle += tau;
    }
    (hidden, angle)
}

#[must_use]
pub(crate) fn back_tint(clock: i32) -> u32 {
    let time = (clock as u32) % 5_184_000;
    match time {
        1_296_000..1_512_000 => 0x5A3C_3A06,
        1_512_000..3_780_000 => 0,
        3_780_000..3_996_000 => 0x5A12_406E,
        _ => 0x5A38_1000,
    }
}

fn party_list_clocks(menu: &CampMenu) -> Option<(f32, Option<f32>)> {
    const EXIT_FRAMES: f32 = 4.0;
    let exiting = |clock: f32| (clock < EXIT_FRAMES).then_some((f32::MAX, Some(clock)));
    match menu.page {
        // Dictionary keeps Top's windows until its post-fade Clear(true).
        CampPage::Top | CampPage::Dictionary => Some((menu.party_back_clock(), None)),
        CampPage::Status => Some((
            menu.status_party
                .map_or(menu.party_back_clock(), |cursor| cursor.entry_clock()),
            None,
        )),
        CampPage::PersonalStatus => menu
            .status_personal
            .and_then(|personal| exiting(personal.entry_clock())),
        CampPage::Items | CampPage::Link => exiting(menu.child_rows_clock()),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_vp_money(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampMenuPage,
    presentation: Option<&CampPresentation>,
    mode: view::DisplayMode,
    entry_clock: f32,
    exit_clock: Option<f32>,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    let mut vp_gauge = page.vp_gauge.clone();
    replay_paf_animation(&mut vp_gauge, &page.vp_entry, entry_clock);
    let vp_alias = page.alias(504, mode);
    if let Some(clock) = exit_clock {
        replay_paf_animation(&mut vp_gauge, &page.vp_exit, clock);
    }
    let vp_alias = if exit_clock.is_some() {
        page.alias(506, mode)
    } else {
        vp_alias
    };
    emit_source_member(
        items,
        images,
        page,
        &vp_gauge,
        502,
        sequence,
        41,
        [vp_alias, 0],
        mode,
        &[],
        &[2, 3],
        diagnostics,
    )?;
    if let (Some(presentation), Some(page11)) = (presentation, page.page(11)) {
        crate::camp_dynamic_draw::draw_vp_gauge(
            items,
            images,
            page11,
            &vp_gauge,
            presentation.vp_gauge,
            mode,
            [page.alias(502, mode) + vp_alias, 0],
            sequence,
            diagnostics,
        )?;
    } else {
        diagnostics.push("[overlay.camp-vp-facts-missing] source bar and number need live personal byte +0x24 and slot11".to_owned());
    }
    let mut money_plate = page.money_plate.clone();
    replay_paf_animation(&mut money_plate, &page.money_entry, entry_clock);
    let money_alias = if let Some(clock) = exit_clock {
        replay_paf_animation(&mut money_plate, &page.money_exit, clock);
        page.alias(510, mode)
    } else {
        page.alias(508, mode)
    };
    emit_source_member(
        items,
        images,
        page,
        &money_plate,
        10,
        sequence,
        41,
        [money_alias, 0],
        mode,
        &[],
        &[2],
        diagnostics,
    )?;
    if let (Some(presentation), Some(page11)) = (presentation, page.page(11)) {
        crate::camp_dynamic_draw::draw_money(
            items,
            images,
            page11,
            &money_plate,
            presentation.money,
            mode,
            [page.alias(10, mode) + money_alias, 0],
            sequence,
            diagnostics,
        )?;
    } else {
        diagnostics.push("[overlay.camp-money-facts-missing] source number object is hidden until live money and slot11 exist".to_owned());
    }
    Ok(())
}

pub fn draw(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampMenuPage,
    menu: &CampMenu,
    presentation: Option<&CampPresentation>,
    mode: view::DisplayMode,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    draw_full(
        items,
        images,
        page,
        None,
        menu,
        presentation,
        mode,
        font,
        raster,
        diagnostics,
    )
}

/// [`draw`] with the Items page, whose list rows and tabs are camp cursor
/// stops too.
#[allow(clippy::too_many_arguments)]
pub fn draw_full(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampMenuPage,
    items_page: Option<&crate::camp_items_draw::CampItemsPage>,
    menu: &CampMenu,
    presentation: Option<&CampPresentation>,
    mode: view::DisplayMode,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    let before = items.len();
    let pages = draw_pages(
        items,
        images,
        page,
        menu,
        presentation,
        mode,
        font,
        raster,
        diagnostics,
    );
    // The feather and orbit are the camp cursor's own windows; a failed
    // child page must not take them with it.
    crate::camp_cursor_draw::draw(
        items,
        images,
        page,
        items_page,
        menu,
        presentation,
        mode,
        diagnostics,
    )?;
    pages?;
    Ok(items.len() - before)
}

#[allow(clippy::too_many_arguments)]
fn draw_pages(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampMenuPage,
    menu: &CampMenu,
    presentation: Option<&CampPresentation>,
    mode: view::DisplayMode,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    if !menu.active || menu.settings_child_active() || menu.page == CampPage::Map {
        return Ok(0);
    }

    if menu.page == CampPage::Dictionary
        && menu.dictionary.is_some_and(|wrapper| wrapper.constructed)
    {
        return Ok(0);
    }
    let before = items.len();
    let mut sequence = 0x18000;

    emit_source_member(
        items,
        images,
        page,
        &page.back,
        18,
        &mut sequence,
        40,
        [0, 0],
        mode,
        &[],
        &[2, 3],
        diagnostics,
    )?;

    match presentation.map(|facts| back_tint(facts.clock)) {
        Some(0) => {}
        Some(tint) => {
            let start = items.len();
            emit_source_member(
                items,
                images,
                page,
                &page.back,
                18,
                &mut sequence,
                40,
                [0, 0],
                mode,
                &[2, 3],
                &[0, 1],
                diagnostics,
            )?;
            for item in &mut items[start..] {
                item.corners = [tint; 4];
            }
        }
        None => diagnostics.push(
            "[overlay.camp-back-tint-missing] camp back window's objects 3/4 need the game clock"
                .to_owned(),
        ),
    }
    let mut clock_plate = page.clock_plate.clone();
    replay_paf_animation(&mut clock_plate, &page.clock_entry, menu.entry_clock());
    match presentation.map(|facts| clock_dial(facts.clock)) {
        Some((hidden, angle)) => emit_source_member_rotated(
            items,
            images,
            page,
            &clock_plate,
            12,
            &mut sequence,
            41,
            [0, 0],
            mode,
            &[],
            &[hidden],
            0.0,
            &[(3, angle)],
            diagnostics,
        )?,
        None => diagnostics.push(
            "[overlay.camp-clock-dial-missing] camp clock window's face and hand need the game clock"
                .to_owned(),
        ),
    }

    if let Some((entry_clock, exit_clock)) = party_list_clocks(menu) {
        draw_vp_money(
            items,
            images,
            page,
            presentation,
            mode,
            entry_clock,
            exit_clock,
            &mut sequence,
            diagnostics,
        )?;
    }
    {
        // Row callbacks edit a retained pool. Presentation and cursor target
        // resolution read that same pool; neither rebuilds animation history.
        for (row, member) in page.rows.iter().enumerate() {
            if menu.tag_row_exists((row + 1) as u8) == Some(false)
                && menu.top_row_windows[row].is_none()
            {
                continue;
            }
            let settled = menu.top_row_windows[row]
                .as_ref()
                .map_or(member, |window| window.pose());
            emit_source_member(
                items,
                images,
                page,
                settled,
                20 + row as u16 * 2,
                &mut sequence,
                42,
                [0, 0],
                mode,
                &[],
                &[],
                diagnostics,
            )?;
        }
    }

    if let Some(presentation) = presentation {
        let anchors = page
            .party_positions
            .evaluate(0.0, [page.alias(250, mode), 0]);
        for (slot, card) in presentation.party.iter().take(4).enumerate() {
            let Some(window) = menu.party_card_windows[slot].as_ref() else {
                continue;
            };
            if card.is_none() {
                continue;
            }
            let Some(anchor) = anchors
                .primitives
                .get(slot)
                .and_then(|primitive| primitive.position)
            else {
                diagnostics.push(format!("[overlay.camp-party-anchor-missing] slot {slot}"));
                continue;
            };
            // The engine owns queued entry/focus/release and the nine-frame
            // card exit. VP/money's separate four-frame exit cannot clip it.
            let plate = window.pose();
            let card = card.as_ref().expect("checked occupied slot");
            let mut suppressed = vec![3, 5, 6, 8, 9, 11, 12, 13, 14, 15, 16, 17, 18, 20];

            if !card.leader {
                suppressed.push(4);
            }

            if card.hp != 0 {
                suppressed.push(22);
            }
            emit_source_member(
                items,
                images,
                page,
                &plate,
                252,
                &mut sequence,
                900,
                anchor,
                mode,
                &[4],
                &suppressed,
                diagnostics,
            )?;
            match (page.dynamic.as_ref(), page.page(11)) {
                (Some(dynamic), Some(page11)) => {
                    crate::camp_dynamic_draw::draw_card(
                        items,
                        images,
                        page11,
                        dynamic,
                        font,
                        raster,
                        &plate,
                        anchor,
                        [page.alias(252, mode), 0],
                        card,
                        mode,
                        &mut sequence,
                        diagnostics,
                    )?;
                }
                _ => diagnostics.push(format!(
                    "[overlay.camp-card-dynamic-unreadable] slot {slot}: {}",
                    page.dynamic_error
                        .as_deref()
                        .unwrap_or("camp slot11 absent")
                )),
            }
        }
    }
    if matches!(menu.page, CampPage::Top | CampPage::Dictionary) {
        // The controller's PAF514 watermark (Init: Setup(514), PAF284) is
        // live on Top whichever tag the cursor is on, and through the
        // Dictionary fade until the wrapper's post-fade Clear(true).
        let mut controller = page.status_ctrl.clone();
        replay_paf_animation(&mut controller, &page.status_enter, menu.party_back_clock());
        emit_source_member(
            items,
            images,
            page,
            &controller,
            514,
            &mut sequence,
            900,
            [0, 0],
            mode,
            &[],
            &[],
            diagnostics,
        )?;
    }
    if menu.page == CampPage::Status {
        let mut controller = page.status_ctrl.clone();
        replay_paf_animation(&mut controller, &page.status_enter, menu.party_back_clock());
        emit_source_member(
            items,
            images,
            page,
            &controller,
            514,
            &mut sequence,
            900,
            [0, 0],
            mode,
            &[],
            &[],
            diagnostics,
        )?;
        diagnostics.push(format!("[overlay.camp-status-first] source controller PAF514+284, four PAF252 party cards; selected index {:?}, separate PersonalStatus child available",
            menu.status_party.map(|cursor| cursor.selected)));
        return Ok(items.len() - before);
    }
    if menu.page == CampPage::PersonalStatus {
        match (page.personal.as_ref(), menu.personal_facts.as_ref()) {
            (Some(personal), Some(facts)) => {
                crate::camp_personal_draw::draw(
                    items,
                    images,
                    personal,
                    menu,
                    facts,
                    mode,
                    font,
                    raster,
                    diagnostics,
                )?;
            }
            _ => diagnostics.push(format!(
                "[overlay.camp-personal-unreadable] source Status personal page: {}",
                page.personal_error
                    .as_deref()
                    .unwrap_or("live personal facts absent")
            )),
        }
        return Ok(items.len() - before);
    }
    if menu.page != CampPage::Top {
        return Ok(items.len() - before);
    }
    diagnostics.push(format!("[overlay.camp-top] kind {} tag {} source PAF5 back18 clock12+14 money10+508 rows20..30+32/36, {} quads", menu.kind, menu.selection, items.len()-before));
    Ok(items.len() - before)
}

/// The camp's windows as they stand once their entry animation has ended, in
/// 4:3 and away from the menu, for the macOS Touch Bar (`touch_bar_art`).
/// Each draws exactly what [`draw_pages`] draws for that window.
impl CampMenuPage {
    fn settled(setup: &paf::Paf, entry: &paf::Paf) -> paf::Paf {
        let mut pose = setup.clone();
        replay_paf_animation(&mut pose, entry, f32::from(entry.duration));
        pose
    }

    fn slot11(&self) -> io::Result<&paf::TexturePageImage> {
        self.page(11)
            .ok_or_else(|| io::Error::other("camp texture slot11 absent"))
    }

    /// The VP window, PAF502 after 504, and its bar and number.
    pub(crate) fn draw_settled_vp(
        &self,
        items: &mut Vec<OverlayItem>,
        images: &mut Vec<OverlayImage>,
        value: u8,
        sequence: &mut u32,
        diagnostics: &mut Vec<String>,
    ) -> io::Result<()> {
        let mode = view::DisplayMode::FourThree;
        let gauge = Self::settled(&self.vp_gauge, &self.vp_entry);
        emit_source_member(
            items,
            images,
            self,
            &gauge,
            502,
            sequence,
            41,
            [0, 0],
            mode,
            &[],
            &[2, 3],
            diagnostics,
        )?;
        crate::camp_dynamic_draw::draw_vp_gauge(
            items,
            images,
            self.slot11()?,
            &gauge,
            value,
            mode,
            [0, 0],
            sequence,
            diagnostics,
        )?;
        Ok(())
    }

    /// The clock window, PAF12 after 14: the day or night face and the hour
    /// hand, as [`clock_dial`] sets them.
    pub(crate) fn draw_settled_clock(
        &self,
        items: &mut Vec<OverlayItem>,
        images: &mut Vec<OverlayImage>,
        clock: i32,
        sequence: &mut u32,
        diagnostics: &mut Vec<String>,
    ) -> io::Result<()> {
        let plate = Self::settled(&self.clock_plate, &self.clock_entry);
        let (hidden, angle) = clock_dial(clock);
        emit_source_member_rotated(
            items,
            images,
            self,
            &plate,
            12,
            sequence,
            41,
            [0, 0],
            view::DisplayMode::FourThree,
            &[],
            &[hidden],
            0.0,
            &[(3, angle)],
            diagnostics,
        )
    }

    /// One Status party card, PAF252 after 254, placed at the origin, and the
    /// plate's primitives (object `n` is index `n - 1`) to crop it by.
    pub(crate) fn draw_settled_card(
        &self,
        items: &mut Vec<OverlayItem>,
        images: &mut Vec<OverlayImage>,
        card: &lycoris_engine::world::camp_presentation::CampPartyCard,
        font: &Font,
        sequence: &mut u32,
        diagnostics: &mut Vec<String>,
    ) -> io::Result<Vec<crate::item_window_draw::CardPrimitive>> {
        let mode = view::DisplayMode::FourThree;
        let plate = Self::settled(&self.card_setup, &self.card_entry);
        let mut suppressed = vec![3, 5, 6, 8, 9, 11, 12, 13, 14, 15, 16, 17, 18, 20];
        if !card.leader {
            suppressed.push(4);
        }
        if card.hp != 0 {
            suppressed.push(22);
        }
        emit_source_member(
            items,
            images,
            self,
            &plate,
            252,
            sequence,
            900,
            [0, 0],
            mode,
            &[4],
            &suppressed,
            diagnostics,
        )?;
        let dynamic = self.dynamic.as_ref().ok_or_else(|| {
            io::Error::other(
                self.dynamic_error
                    .clone()
                    .unwrap_or_else(|| "camp dynamic page absent".to_owned()),
            )
        })?;
        crate::camp_dynamic_draw::draw_card(
            items,
            images,
            self.slot11()?,
            dynamic,
            font,
            None,
            &plate,
            [0, 0],
            [0, 0],
            card,
            mode,
            sequence,
            diagnostics,
        )?;
        Ok(crate::item_window_draw::primitives(&plate))
    }
}

#[cfg(test)]
#[path = "../tests/unit/camp_menu_draw/tests.rs"]
mod tests;
