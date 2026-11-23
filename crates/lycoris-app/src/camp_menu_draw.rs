use crate::item_window_draw::replay_paf_animation;
use crate::live_message::GlyphRaster;
use crate::live_message::{MAX_PAGE_BYTES, MAX_PAGE_TEXELS};
use lycoris_core::GameBuild;
use lycoris_engine::world::camp_presentation::CampPresentation;
use lycoris_engine::world::game_mode::{CampMenu, CampPage};
use lycoris_formats::font::Font;
use lycoris_formats::{paf, source::AssetSource};
use lycoris_render::{
    overlay::{
        self, Axis, OverlayImage, OverlayItem, OverlayKind, PlaneRect, Reach, Space, TextureKey,
    },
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
    /// The rows' set-in-place and focus animations, for the Data Feed's tab
    /// plates; a disc without them only loses those plates.
    row_set: Option<std::sync::Arc<paf::Paf>>,
    row_focus: Option<std::sync::Arc<paf::Paf>>,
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
    status_exit: paf::Paf,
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
            || menu.child_owns_screen()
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
        let row_set = archive
            .member(32, &limits)
            .ok()
            .flatten()
            .map(std::sync::Arc::new);
        let row_focus = archive
            .member(36, &limits)
            .ok()
            .flatten()
            .map(std::sync::Arc::new);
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
        let status_exit = archive
            .member(286, &limits)?
            .ok_or_else(|| io::Error::other("camp Status controller exit PAF member 286 absent"))?;
        let pages = [
            (1, read_texture_page(source, 1, 1)?),
            (10, read_texture_page(source, 0, 31)?),
            (11, read_texture_page(source, 0, 35)?),
            (12, read_texture_page(source, 0, 36)?),
            // The book view window's pages: files 0x2B..0x2D.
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
        Ok(Self { cursor_layout, rows, row_set, row_focus, back, cursor_feather, cursor_line, cursor_line_anim, money_plate, money_entry, clock_plate, clock_entry, vp_gauge, vp_entry, vp_exit, money_exit, party_positions, card_setup, card_entry, status_ctrl, status_enter, status_exit, personal, personal_error, pages, texture_cache: CampTextureCache::default(), aliases, dynamic, dynamic_error, summary: "camp menu archive 5: back18, feather2, clock12+14, VP502+504, money10+508, retained rows20..30 with queued32/34/36/38/40, retained cards252 with queued254/260/262 and exit258, Status controller514+284/286 and personal child512+280; texture slot1 disc190/1 and slots10/11/12 disc189/31/35/36".to_owned() })
    }

    pub(crate) fn page(&self, slot: u16) -> Option<&paf::TexturePageImage> {
        self.pages
            .iter()
            .find(|(held, _)| *held == slot)
            .map(|(_, image)| image)
    }
    pub(crate) fn dynamic(&self) -> Option<&crate::camp_dynamic_draw::CampDynamicPage> {
        self.dynamic.as_ref()
    }
    /// A top row as it rests once set in place, or focused.
    pub(crate) fn row_pose(&self, row: usize, focused: bool) -> Option<paf::Paf> {
        use lycoris_engine::world::camp_paf_window::CampPafWindow;
        let mut window = CampPafWindow::new(self.rows.get(row)?);
        let mut queue = vec![(32, self.row_set.as_ref()?)];
        if focused {
            queue.push((36, self.row_focus.as_ref()?));
        }
        for (id, source) in queue {
            window.play(id, std::sync::Arc::clone(source), false, 1.0);
            for _ in 0..600 {
                if window.idle() {
                    break;
                }
                window.run_primitives(1.0);
                window.run_window(1.0);
            }
        }
        Some(window.pose().clone())
    }
    pub(crate) fn back(&self) -> &paf::Paf {
        &self.back
    }
    pub(crate) fn cursor_feather(&self) -> &paf::Paf {
        &self.cursor_feather
    }
    pub(crate) fn cursor_line(&self) -> (&paf::Paf, &paf::Paf) {
        (&self.cursor_line, &self.cursor_line_anim)
    }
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

/// Draw order for the windows the camp makes on a return from Items while
/// that page's windows still play their exits; a new Items page opened in the
/// meantime follows at [`CAMP_ITEMS_REOPEN_SEQUENCE`].
pub(crate) const CAMP_RETURN_SEQUENCE: u32 = 0x1B000;
pub(crate) const CAMP_ITEMS_REOPEN_SEQUENCE: u32 = 0x1B800;
/// Money and VP follow the status controller and cards in their ranges.
const CAMP_MONEY_SEQUENCE: u32 = 0x18E00;
const CAMP_RETURN_MONEY_SEQUENCE: u32 = 0x1B700;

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
/// order (460) and warning (758) windows take the wide camp window seed too
/// (16:9 shows both squeezed), and so do the use-effect animations (456 grow,
/// 458 recovery), which sit on a squeezed window object and whose masks
/// (0xD0000000) leave bit 27 to the seed. The discard count window (370)
/// masks 0xF7FFFFFF, so its plate and number take bit 27 from the window
/// setup, which sets it on every window sprite in 16:9.
pub(crate) fn camp_window_seed(id: u16) -> u32 {
    paf::SEED_ATTRIBUTE
        | if (20..=30).contains(&id) || matches!(id, 2 | 350 | 370 | 456 | 458 | 460 | 758) {
            paf::ATTRIBUTE_WIDE_SCALE
        } else {
            0
        }
}

/// [`emit_source_member_at`] with owner-set rotation angles per object index.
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
    if !menu.active || menu.child_owns_screen() || menu.page == CampPage::Map {
        return Ok(0);
    }

    if menu.page == CampPage::Dictionary
        && menu.dictionary.is_some_and(|wrapper| wrapper.constructed)
    {
        return Ok(0);
    }
    let before = items.len();
    let mut sequence = 0x18000;

    // The back's two panels are one texel window turned 180° against each
    // other; in Fit to window they tile out to the canvas (decision 8).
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
        &[],
        &[2, 3],
        diagnostics,
    )?;
    join_turned_panels(items, start, &mut sequence);
    tile_full_screen(items, start, TileSeam::Turn, &mut sequence);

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
            // The full-screen wash follows the back out to the canvas at its
            // edges' shade; its lit middle is not repeated.
            tile_full_screen(items, start, TileSeam::Hold, &mut sequence);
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
        // The party list makes money and VP after the status controller and
        // the cards, so they draw over those where depths tie.
        let mut late = if menu.items_closing.is_some() {
            CAMP_RETURN_MONEY_SEQUENCE
        } else {
            CAMP_MONEY_SEQUENCE
        };
        draw_vp_money(
            items,
            images,
            page,
            presentation,
            mode,
            entry_clock,
            exit_clock,
            &mut late,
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

    // The status controller and cards made on the return from Items are newer
    // than that page's exiting windows, so they win where depths tie.
    if menu.items_closing.is_some() {
        sequence = sequence.max(CAMP_RETURN_SEQUENCE);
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
                    // The card window's messages as the engine's text pool
                    // left them after the status window's update.
                    let text = {
                        use lycoris_engine::world::game_mode::{
                            CARD_NAME_TEXT, CARD_SKILL_TEXT, CampWindowKey,
                        };
                        menu.text
                            .window(CampWindowKey::Card(slot as u8))
                            .filter(|state| state.subject == u32::from(card.character))
                            .map(|state| crate::camp_dynamic_draw::CardText {
                                name: state.window.message(CARD_NAME_TEXT),
                                skill: state.window.message(CARD_SKILL_TEXT),
                            })
                    };
                    crate::camp_dynamic_draw::draw_card_with_text(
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
                        None,
                        text.as_ref(),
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
        // The controller's PAF514 watermark (set up at init, with PAF284) is
        // live on Top whichever tag the cursor is on, and through the
        // Dictionary fade until the wrapper's post-fade clear.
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
    if let Some(exit) = menu.party_back_exit_clock() {
        // Deleted by a Cross into Items or Link, the controller plays its
        // exit from where its entry stood.
        let mut controller = page.status_ctrl.clone();
        replay_paf_animation(&mut controller, &page.status_enter, menu.party_back_clock());
        replay_paf_animation(&mut controller, &page.status_exit, exit);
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
        self.draw_settled_card_with_hp(items, images, card, None, font, sequence, diagnostics)
    }

    /// The same, with the HP number replaced (a negative HP leaves it out).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_settled_card_with_hp(
        &self,
        items: &mut Vec<OverlayItem>,
        images: &mut Vec<OverlayImage>,
        card: &lycoris_engine::world::camp_presentation::CampPartyCard,
        hp_number: Option<lycoris_engine::world::camp_item_use::CampUseHpNumber>,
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
        crate::camp_dynamic_draw::draw_card_with_hp(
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
            hp_number,
            mode,
            sequence,
            diagnostics,
        )?;
        Ok(crate::item_window_draw::primitives(&plate))
    }
}

// ------------------------------------------------------------ Fit to window --

/// How a tiled full-screen layer meets its copies above and below. Across, a
/// layer always repeats by its own width: the camp back's panels meet as a
/// half-turn pair, so the next pair meets the last one the same way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TileSeam {
    /// The whole layer half-turned about the middle of the shared edge, the
    /// way the camp back's own panels meet, so diagonal strokes keep their
    /// direction. The edges then don't match texel for texel (the back's
    /// outer edge against itself turned differs three times as much as two
    /// neighbouring rows), so these copies overlap what they continue by
    /// [`TILE_FEATHER`] and fade in over it.
    Turn,
    /// No copies: the layer's outermost texels are stretched out to the
    /// canvas, so a wash that darkens toward its edges (the camp back's
    /// night tint) stays at its edge's shade beyond them instead of repeating
    /// its lit middle at each side of a wide window.
    Hold,
}

/// How deep a [`TileSeam::Hold`] strip reaches into the layer's own edge, in
/// plane units: under one texel of the camp back tint (5.44 units each), so
/// the strip carries the edge's shade and nothing of what lies inside it.
const HOLD_DEPTH: f64 = 0.5;

/// How far a sprite's edge may lie inside the layer's and still count as on
/// it: the camp back's panels are ragged by a unit or two.
const HOLD_EDGE_SLACK: f64 = 2.0;

/// Half the widest and the tallest Fit to window canvas, in plane units about
/// the plane centre.
const TILE_REACH: [f64; 2] = [
    (overlay::PLANE_WIDTH / 2) as f64 * view::FIT_EXTENSION_MAX as f64,
    (overlay::PLANE_HEIGHT / 2) as f64 * view::FIT_EXTENSION_MAX as f64,
];

/// Copies tried per direction. A layer as wide as the plane needs one.
const TILE_STEPS: u32 = 4;

/// How far a [`TileSeam::Turn`] copy overlaps the art it continues, in plane
/// units: about 18 texels of the camp back across. A 19-unit fade still
/// showed a soft band at 1080p; 40 did not.
const TILE_FEATHER: f64 = 48.0;

/// Linear slices a fade band is drawn in, following a smoothstep.
const FEATHER_SLICES: u32 = 4;

/// Fit to window: the full-screen layer `items[start..]`, script sprites such
/// as the camp back's two panels, fills the canvas by tiling.
///
/// The layer draws unscissored ([`Reach::World`]) and gains copies outside
/// it: across, the layer repeated; above and below, the whole layer by
/// `seam`. Copies are [`Reach::Side`], drawn only while the canvas extends
/// along their axis. A [`TileSeam::Turn`] copy overlaps what it continues by
/// [`TILE_FEATHER`] and fades in across that band by vertex alpha. Every
/// piece keeps its source's priority and takes the next free `sequence`;
/// corners take the layer's colour at their own x, held at its edges, so a
/// shaded edge continues. A layer with any other kind of item is left as
/// authored.
pub(crate) fn tile_full_screen(
    items: &mut Vec<OverlayItem>,
    start: usize,
    seam: TileSeam,
    sequence: &mut u32,
) {
    let Some(layer) = items.get(start..) else {
        return;
    };
    let authored: Vec<(OverlayItem, [[f64; 2]; 4])> = layer
        .iter()
        .filter_map(|item| sprite_points(item).map(|points| (item.clone(), points)))
        .collect();
    if authored.is_empty() || authored.len() != layer.len() {
        return;
    }
    let field: Vec<EdgeColour> = authored
        .iter()
        .map(|(item, points)| EdgeColour::of(points, item.corners))
        .collect();
    let [x0, y0, x1, y1] = authored.iter().map(|(_, points)| bounds(points)).fold(
        [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ],
        |[a, b, c, d], [e, f, g, h]| [a.min(e), b.min(f), c.max(g), d.max(h)],
    );
    let (low, high) = ([x0, y0], [x1, y1]);
    let size = [x1 - x0, y1 - y0];
    if size.iter().any(|span| !span.is_finite() || *span <= 0.0) {
        return;
    }
    let centre = [(x0 + x1) / 2.0, (y0 + y1) / 2.0];
    let feathered =
        seam == TileSeam::Turn && authored.iter().all(|(item, _)| fades_by_vertex_alpha(item));
    let mut pieces = Vec::new();
    for (axis, side) in [(0, Axis::Across), (1, Axis::Down)] {
        if seam == TileSeam::Hold {
            for piece in hold_pieces(&authored, axis, low[axis], high[axis]) {
                pieces.push((piece, side));
            }
            continue;
        }
        let feather = if feathered {
            TILE_FEATHER.min(size[axis] / 4.0)
        } else {
            0.0
        };
        let period = size[axis] - feather;
        // The fade ends where the art it covers is whole: the panels' edges
        // are ragged by a unit or two (the back's are 2 apart above and
        // below), so the band stops at the innermost edge on either side.
        let band = feather - ragged_edge(&authored, axis, low[axis], high[axis], feather);
        for step in 1..=TILE_STEPS {
            // Down, every other copy is the layer turned or mirrored about
            // its centre, then moved; across, the layer only moves.
            let turned = axis == 1 && step % 2 == 1;
            for sign in [-1.0, 1.0] {
                let shift = sign * f64::from(step) * period;
                // The copy's end nearest the layer, where its fade starts.
                let inner = if sign < 0.0 { high[axis] } else { low[axis] } + shift;
                for (item, points) in &authored {
                    let moved = points.map(|[x, y]| {
                        let mut point = if turned {
                            [2.0 * centre[0] - x, 2.0 * centre[1] - y]
                        } else {
                            [x, y]
                        };
                        point[axis] += shift;
                        point
                    });
                    for piece in feather_pieces(item, &moved, axis, inner, sign, band) {
                        if reaches_canvas(&piece.1) {
                            pieces.push((piece, side));
                        }
                    }
                }
            }
        }
    }
    for item in &mut items[start..] {
        item.reach = Reach::World;
    }
    for ((mut item, points, opacity), side) in pieces {
        let [x0, y0, x1, y1] = bounds(&points);
        // The colour follows the layer at the copy's own x; the alpha is the
        // copied sprite's own, corner for corner (moving, turning and the
        // fade-band cut keep the corners in place), so a layer that already
        // fades inside, like the parchment's joined panels, keeps its fades.
        let own = item.corners;
        item.corners = std::array::from_fn(|corner| {
            let mut channels = overlay::corner_channels(colour_at(&field, points[corner][0]));
            let alpha = overlay::corner_channels(own[corner])[3];
            channels[3] = (f64::from(alpha) * opacity[corner]).round() as u8;
            overlay::corner_word(channels)
        });
        item.rect = [x0, y0, x1 - x0, y1 - y0];
        if let OverlayKind::ScriptSprite { points: held, .. } = &mut item.kind {
            *held = points.map(|point| point.map(f64::to_bits));
        }
        item.reach = Reach::Side(side);
        item.sequence = *sequence;
        *sequence = sequence.wrapping_add(1);
        items.push(item);
    }
}

/// [`TileSeam::Hold`] along `axis`: for every sprite on the layer's `low` or
/// `high` edge, its last [`HOLD_DEPTH`] stretched from that edge out to the
/// widest canvas, so it samples only the edge's own texels.
fn hold_pieces(
    authored: &[(OverlayItem, [[f64; 2]; 4])],
    axis: usize,
    low: f64,
    high: f64,
) -> Vec<(OverlayItem, [[f64; 2]; 4], [f64; 4])> {
    let mut pieces = Vec::new();
    for sign in [-1.0, 1.0] {
        let bound = if sign < 0.0 { low } else { high };
        let reach = sign * TILE_REACH[axis];
        for (item, points) in authored {
            let [x0, y0, x1, y1] = bounds(points);
            let edge = match (axis, sign < 0.0) {
                (0, true) => x0,
                (0, false) => x1,
                (_, true) => y0,
                (_, false) => y1,
            };
            if sign * (bound - edge) > HOLD_EDGE_SLACK || sign * (reach - edge) <= 0.0 {
                continue;
            }
            let inner = edge - sign * HOLD_DEPTH;
            let Some((piece, sliced)) =
                slice_sprite(item, points, axis, inner.min(edge), inner.max(edge))
            else {
                continue;
            };
            // The cut's inner end moves to the edge and its outer end to the
            // canvas: the strip draws only outside the layer.
            let stretched = sliced.map(|mut point| {
                point[axis] = if sign * (point[axis] - inner) > HOLD_DEPTH / 2.0 {
                    reach
                } else {
                    edge
                };
                point
            });
            if reaches_canvas(&stretched) {
                pieces.push((piece, stretched, [1.0; 4]));
            }
        }
    }
    pieces
}

/// The parchment's two panels, `items[start..]`: the camp back's (archive 5
/// member 18, objects 0 and 1) and the Settings background's (member 0x1B0,
/// objects 0 and 3). They are one texel window turned 180° against each
/// other, at the same depth, overlapping across the middle by about six
/// units (-2..4).
///
/// The left panel draws over the right, and neither edge draws hard (the
/// panels are translucent): the right fades in over the overlap's first
/// quarter and the left fades out over the rest, so one panel is always
/// whole there. A layer whose panels don't blend by vertex alpha only takes
/// the draw order. Must run before [`tile_full_screen`], so the copies repeat
/// the join.
pub(crate) fn join_turned_panels(items: &mut Vec<OverlayItem>, start: usize, sequence: &mut u32) {
    let Some(layer) = items.get(start..) else {
        return;
    };
    let panels: Vec<(OverlayItem, [[f64; 2]; 4])> = layer
        .iter()
        .filter_map(|item| sprite_points(item).map(|points| (item.clone(), points)))
        .collect();
    let [first, second] = panels.as_slice() else {
        return;
    };
    if layer.len() != 2 {
        return;
    }
    let (left, right) = if bounds(&first.1)[0] <= bounds(&second.1)[0] {
        (first, second)
    } else {
        (second, first)
    };
    // The panels' facing ends, where the slices below cut them.
    let (Some(left_ends), Some(right_ends)) = (across_ends(&left.1), across_ends(&right.1)) else {
        return;
    };
    let left_edge = left_ends.0.max(left_ends.1);
    let right_edge = right_ends.0.min(right_ends.1);
    let overlap = left_edge - right_edge;
    if !overlap.is_finite() || overlap <= 0.0 {
        return;
    }
    let fade = fades_by_vertex_alpha(&left.0) && fades_by_vertex_alpha(&right.0);
    let lead = overlap / 4.0;
    let panels = [
        (right.clone(), right_edge, 1.0, lead),
        (left.clone(), left_edge, -1.0, overlap - lead),
    ];
    items.truncate(start);
    for ((item, points), edge, sign, band) in panels {
        let field = [EdgeColour::of(&points, item.corners)];
        for (mut piece, points, opacity) in edge_fade(&item, &points, edge, sign, band, fade) {
            let [x0, y0, x1, y1] = bounds(&points);
            piece.corners = std::array::from_fn(|corner| {
                let mut channels = overlay::corner_channels(colour_at(&field, points[corner][0]));
                channels[3] = (f64::from(channels[3]) * opacity[corner]).round() as u8;
                overlay::corner_word(channels)
            });
            piece.rect = [x0, y0, x1 - x0, y1 - y0];
            if let OverlayKind::ScriptSprite { points: held, .. } = &mut piece.kind {
                *held = points.map(|point| point.map(f64::to_bits));
            }
            piece.sequence = *sequence;
            *sequence = sequence.wrapping_add(1);
            items.push(piece);
        }
    }
}

/// The average `x` of a sprite's two ends along the texture direction that
/// runs across it, as [`slice_sprite`] measures them (a quarter-turned panel
/// runs across by v). `None` when it doesn't run across at all.
fn across_ends(points: &[[f64; 2]; 4]) -> Option<(f64, f64)> {
    let [p0, p1, p2, p3] = *points;
    let along_u = (p1[0] + p3[0] - p0[0] - p2[0]) / 2.0;
    let along_v = (p2[0] + p3[0] - p0[0] - p1[0]) / 2.0;
    let ends = if along_v.abs() >= along_u.abs() {
        ((p0[0] + p1[0]) / 2.0, (p2[0] + p3[0]) / 2.0)
    } else {
        ((p0[0] + p2[0]) / 2.0, (p1[0] + p3[0]) / 2.0)
    };
    (ends.0 != ends.1).then_some(ends)
}

/// A panel as drawn pieces with their corners' opacity, fading out toward
/// `edge` (the panel lies toward `sign` from it) over `band`, in
/// [`FEATHER_SLICES`] slices along a smoothstep. Opacity is taken where the
/// slices cut, the cut ends' average `x`, so a panel whose edge leans keeps
/// its whole part whole. Without `fade`, the panel as it is.
fn edge_fade(
    item: &OverlayItem,
    points: &[[f64; 2]; 4],
    edge: f64,
    sign: f64,
    band: f64,
    fade: bool,
) -> Vec<(OverlayItem, [[f64; 2]; 4], [f64; 4])> {
    if !fade || band <= 0.0 {
        return vec![(item.clone(), *points, [1.0; 4])];
    }
    let [p0, p1, p2, p3] = *points;
    let by_v = ((p2[0] + p3[0] - p0[0] - p1[0]) / 2.0).abs()
        >= ((p1[0] + p3[0] - p0[0] - p2[0]) / 2.0).abs();
    let opacity = |at: f64| {
        let t = (sign * (at - edge) / band).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let mut depths = vec![f64::INFINITY];
    depths.extend(
        (0..=FEATHER_SLICES)
            .rev()
            .map(|slice| band * f64::from(slice) / f64::from(FEATHER_SLICES)),
    );
    depths
        .windows(2)
        .filter_map(|pair| {
            let (a, b) = (edge + sign * pair[0], edge + sign * pair[1]);
            slice_sprite(item, points, 0, a.min(b), a.max(b))
        })
        .map(|(piece, sliced)| {
            // Corners 0 and 1 (by u: 0 and 2) share one cut, the others the
            // other.
            let (first, second) = if by_v {
                (
                    (sliced[0][0] + sliced[1][0]) / 2.0,
                    (sliced[2][0] + sliced[3][0]) / 2.0,
                )
            } else {
                (
                    (sliced[0][0] + sliced[2][0]) / 2.0,
                    (sliced[1][0] + sliced[3][0]) / 2.0,
                )
            };
            let (a, b) = (opacity(first), opacity(second));
            let alpha = if by_v { [a, a, b, b] } else { [a, b, a, b] };
            (piece, sliced, alpha)
        })
        .collect()
}

/// How far inside the layer's `low`/`high` bounds along `axis` its art is
/// whole, the larger side: of the sprites that reach within `feather` of a
/// bound, the innermost edge's distance from it. Clamped to `feather`.
fn ragged_edge(
    authored: &[(OverlayItem, [[f64; 2]; 4])],
    axis: usize,
    low: f64,
    high: f64,
    feather: f64,
) -> f64 {
    let mut ragged = 0.0f64;
    for (_, points) in authored {
        let [x0, y0, x1, y1] = bounds(points);
        let (start, end) = if axis == 0 { (x0, x1) } else { (y0, y1) };
        for inset in [start - low, high - end] {
            if inset < feather {
                ragged = ragged.max(inset);
            }
        }
    }
    ragged.clamp(0.0, feather)
}

/// Whether a sprite's vertex alpha scales how it blends: MODULATE with the
/// texture's alpha, no fixed alpha, and `(Cs - Cd) * As + Cd`.
fn fades_by_vertex_alpha(item: &OverlayItem) -> bool {
    let alpha = item.alpha;
    item.blend == lycoris_render::blend::BlendMode::Alpha
        && (alpha.a, alpha.b, alpha.c, alpha.d) == (0, 1, 0, 1)
        && matches!(
            item.kind,
            OverlayKind::ScriptSprite {
                tfx: 0,
                tcc: 1,
                alpha_fix: None,
                ..
            }
        )
}

/// One copy of a sprite as drawn pieces with their corners' opacity: the
/// part past its fade band whole, and the band, `feather` deep from `inner`
/// (the copy's end nearest the art it continues; the copy lies toward
/// `sign`), in [`FEATHER_SLICES`] slices along a smoothstep from 0 at `inner`
/// to 1. With no band, the copy as it is.
fn feather_pieces(
    item: &OverlayItem,
    points: &[[f64; 2]; 4],
    axis: usize,
    inner: f64,
    sign: f64,
    feather: f64,
) -> Vec<(OverlayItem, [[f64; 2]; 4], [f64; 4])> {
    if feather <= 0.0 {
        return vec![(item.clone(), *points, [1.0; 4])];
    }
    let opacity = |at: f64| {
        let t = (sign * (at - inner) / feather).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let at_depth = |depth: f64| inner + sign * depth;
    let mut depths = vec![f64::INFINITY];
    depths.extend(
        (0..=FEATHER_SLICES)
            .rev()
            .map(|slice| feather * f64::from(slice) / f64::from(FEATHER_SLICES)),
    );
    depths
        .windows(2)
        .filter_map(|pair| {
            let (a, b) = (at_depth(pair[0]), at_depth(pair[1]));
            slice_sprite(item, points, axis, a.min(b), a.max(b))
        })
        .map(|(piece, sliced)| {
            let alpha = sliced.map(|point| opacity(point[axis]));
            (piece, sliced, alpha)
        })
        .collect()
}

/// The part of a sprite whose `axis` coordinate lies in `lo..=hi`, cut along
/// the texture direction that runs that way (the camp back's panels are
/// quarter-turned, so across is the texture's v). A cut piece keeps sampling
/// inside its source's UV window. `None` when nothing is left.
fn slice_sprite(
    item: &OverlayItem,
    points: &[[f64; 2]; 4],
    axis: usize,
    lo: f64,
    hi: f64,
) -> Option<(OverlayItem, [[f64; 2]; 4])> {
    let [p0, p1, p2, p3] = *points;
    // How far `axis` moves as u (points 0 to 1, 2 to 3) or v (0 to 2, 1 to
    // 3) runs across the sprite.
    let along_u = (p1[axis] + p3[axis] - p0[axis] - p2[axis]) / 2.0;
    let along_v = (p2[axis] + p3[axis] - p0[axis] - p1[axis]) / 2.0;
    let by_v = along_v.abs() >= along_u.abs();
    let (origin, span) = if by_v {
        ((p0[axis] + p1[axis]) / 2.0, along_v)
    } else {
        ((p0[axis] + p2[axis]) / 2.0, along_u)
    };
    if span.abs() < f64::EPSILON {
        return None;
    }
    let ends = [(lo - origin) / span, (hi - origin) / span].map(|t| t.clamp(0.0, 1.0));
    let (a, b) = (ends[0].min(ends[1]), ends[0].max(ends[1]));
    if b - a <= 1e-9 {
        return None;
    }
    if a <= 0.0 && b >= 1.0 {
        return Some((item.clone(), *points));
    }
    let lerp =
        |p: [f64; 2], q: [f64; 2], t: f64| [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t];
    let sliced = if by_v {
        [
            lerp(p0, p2, a),
            lerp(p1, p3, a),
            lerp(p0, p2, b),
            lerp(p1, p3, b),
        ]
    } else {
        [
            lerp(p0, p1, a),
            lerp(p0, p1, b),
            lerp(p2, p3, a),
            lerp(p2, p3, b),
        ]
    };
    let mut piece = item.clone();
    if let Some(texture) = &mut piece.texture {
        let source = texture.uv;
        let [u0, v0, u1, v1] = source.map(f64::from);
        let at = |from: f64, to: f64, t: f64| (from + (to - from) * t) as f32;
        texture.uv = if by_v {
            [source[0], at(v0, v1, a), source[2], at(v0, v1, b)]
        } else {
            [at(u0, u1, a), source[1], at(u0, u1, b), source[3]]
        };
        if let OverlayKind::ScriptSprite { window, .. } = &mut piece.kind
            && window.is_none()
        {
            *window = Some(source.map(f32::to_bits));
        }
    }
    Some((piece, sliced))
}

/// Fit to window: black around the composed frame, beneath full-screen art
/// that does not tile (Camp Map, the Friend Dictionary, the book view).
///
/// Four zero-area [`Reach::Fill`] quads on the plane's edges. With the plane
/// inset, `Placement::fill_rect` carries each one's outer edges to the canvas,
/// so together they cover the side areas and never the picture, whatever the
/// art's alpha. With the plane filling the frame they stay empty and the
/// overlay pass skips them. Each takes the next free `sequence` (the overlay
/// pass refuses two items with one submission key); pushed before the art,
/// they draw first in its priority band.
pub(crate) fn push_side_bars(items: &mut Vec<OverlayItem>, priority: u16, sequence: &mut u32) {
    let x = (overlay::PLANE_WIDTH / 2) as i32;
    let y = (overlay::PLANE_HEIGHT / 2) as i32;
    for (left, top, width, height) in [
        (-x, -y, 0, 2 * y),
        (x, -y, 0, 2 * y),
        (-x, -y, 2 * x, 0),
        (-x, y, 2 * x, 0),
    ] {
        let rect = PlaneRect {
            x: left,
            y: top,
            width,
            height,
        };
        let mut bar = overlay::plane_quad(rect, [0x8000_0000; 4], None, priority, *sequence);
        *sequence = sequence.wrapping_add(1);
        bar.reach = Reach::Fill;
        items.push(bar);
    }
}

fn sprite_points(item: &OverlayItem) -> Option<[[f64; 2]; 4]> {
    match item.kind {
        OverlayKind::ScriptSprite { points, .. } if item.space == Space::Plane => {
            Some(points.map(|point| point.map(f64::from_bits)))
        }
        _ => None,
    }
}

/// `[x0, y0, x1, y1]` of four corners.
fn bounds(points: &[[f64; 2]; 4]) -> [f64; 4] {
    points.iter().fold(
        [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ],
        |[x0, y0, x1, y1], &[x, y]| [x0.min(x), y0.min(y), x1.max(x), y1.max(y)],
    )
}

fn reaches_canvas(points: &[[f64; 2]; 4]) -> bool {
    let [x0, y0, x1, y1] = bounds(points);
    x1 > -TILE_REACH[0] && x0 < TILE_REACH[0] && y1 > -TILE_REACH[1] && y0 < TILE_REACH[1]
}

/// One authored sprite's x span and the corner colours at its two ends.
struct EdgeColour {
    x0: f64,
    x1: f64,
    left: u32,
    right: u32,
}

impl EdgeColour {
    fn of(points: &[[f64; 2]; 4], corners: [u32; 4]) -> Self {
        let [x0, _, x1, _] = bounds(points);
        let at = |x: f64| {
            points
                .iter()
                .position(|point| point[0] == x)
                .map_or(corners[0], |index| corners[index])
        };
        Self {
            x0,
            x1,
            left: at(x0),
            right: at(x1),
        }
    }

    fn gap(&self, x: f64) -> f64 {
        (self.x0 - x).max(x - self.x1).max(0.0)
    }
}

/// The layer's colour at `x`: from the topmost (last drawn) authored sprite
/// spanning it, else the nearest, interpolated along its span and held at its
/// ends.
fn colour_at(field: &[EdgeColour], x: f64) -> u32 {
    let Some(edge) = field
        .iter()
        .rev()
        .find(|edge| edge.gap(x) == 0.0)
        .or_else(|| field.iter().min_by(|a, b| a.gap(x).total_cmp(&b.gap(x))))
    else {
        return 0x8080_8080;
    };
    let t = if edge.x1 > edge.x0 {
        ((x - edge.x0) / (edge.x1 - edge.x0)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let left = overlay::corner_channels(edge.left);
    let right = overlay::corner_channels(edge.right);
    overlay::corner_word(std::array::from_fn(|channel| {
        let (a, b) = (f64::from(left[channel]), f64::from(right[channel]));
        (a + (b - a) * t).round() as u8
    }))
}

#[cfg(test)]
#[path = "../tests/unit/camp_menu_draw/tests.rs"]
mod tests;
