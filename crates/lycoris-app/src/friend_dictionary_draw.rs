//! The Friend Dictionary: its artwork, archive 5 and texture slots 36..38.
use crate::item_window_draw::{
    CardRun, camp_text_bank, camp_text_style, primitives, replay_paf_animation,
    select_packet_run_pooled,
};
use crate::live_message::{
    GlyphRaster, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_TOKENS, build_atlases, page_slots,
};
use lycoris_core::GameBuild;
use lycoris_engine::message::camp_windows::PersonalNames;
use lycoris_engine::message::friend_dictionary_window::{
    DictionaryPhase, FriendDictionarySnapshot,
};
use lycoris_engine::message::text_pool::CampMsgText;
use lycoris_engine::message::window_manager::field_text::{FieldTextSnapshot, FieldWindowKey};
use lycoris_formats::{font::Font, paf, source::AssetSource};
use lycoris_render::{
    overlay::{self, OverlayImage, OverlayItem, TextureKey, TextureRef},
    sprites, text_layout,
};
use lycoris_session_assets::item_window::{
    CharaNameWords, ItemDescriptions, read_message_data, read_texture_page,
};
use std::{
    collections::BTreeMap,
    io,
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
};

const KEY: u64 = 0x4644_4900_0000_0000;
type TextureResult = Result<Arc<paf::TexturePageImage>, String>;
struct Portraits {
    request: mpsc::SyncSender<usize>,
    results: Mutex<mpsc::Receiver<(usize, TextureResult)>>,
    cache: Mutex<BTreeMap<usize, Option<TextureResult>>>,
}
impl Portraits {
    fn new(path: PathBuf) -> Self {
        let (request, receive) = mpsc::sync_channel(8);
        let (send, results) = mpsc::sync_channel(8);
        std::thread::spawn(move || {
            let source = lycoris_formats::source::open_source(
                &path,
                lycoris_formats::source::DEFAULT_READ_LIMIT,
            )
            .map_err(|e| e.to_string());
            while let Ok(member) = receive.recv() {
                let result = source.as_ref().map_err(Clone::clone).and_then(|source| {
                    read_texture_page(source.as_ref(), 3, member)
                        .map(Arc::new)
                        .map_err(|e| e.to_string())
                });
                if send.send((member, result)).is_err() {
                    break;
                }
            }
        });
        Self {
            request,
            results: Mutex::new(results),
            cache: Mutex::new(BTreeMap::new()),
        }
    }
    fn get(&self, member: usize) -> io::Result<Option<Arc<paf::TexturePageImage>>> {
        let mut cache = self
            .cache
            .lock()
            .map_err(|_| io::Error::other("dictionary portrait cache poisoned"))?;
        let results = self
            .results
            .lock()
            .map_err(|_| io::Error::other("dictionary portrait results poisoned"))?;
        while let Ok((key, result)) = results.try_recv() {
            cache.insert(key, Some(result));
        }
        if !cache.contains_key(&member) {
            if cache.len() >= 8 {
                cache.retain(|_, value| value.is_none());
            }
            if self.request.try_send(member).is_ok() {
                cache.insert(member, None);
            }
        }
        match cache.get(&member) {
            Some(Some(Ok(page))) => Ok(Some(page.clone())),
            Some(Some(Err(error))) => Err(io::Error::other(error.clone())),
            _ => Ok(None),
        }
    }
}

pub struct FriendDictionaryPage {
    cursor_layout: lycoris_engine::world::camp_cursor_layout::CampCursorLayout,
    members: BTreeMap<u16, paf::Paf>,
    aliases: Vec<i16>,
    sheets: [paf::TexturePageImage; 2],
    /// The camp sheet the list's scroll hand samples (slot 10).
    hand_sheet: paf::TexturePageImage,
    tops: [paf::TexturePageImage; 2],
    completion: [paf::TexturePageImage; 3],
    names: CharaNameWords,
    labels: ItemDescriptions,
    profiles: ItemDescriptions,
    profile_pitch: Option<i32>,
    portraits: Portraits,

    change_icons: [(paf::Paf, paf::Paf); 4],
    icon_page: paf::TexturePageImage,
}
impl FriendDictionaryPage {
    pub fn load(source: &dyn AssetSource, build: GameBuild, path: PathBuf) -> io::Result<Self> {
        let archive = paf::read_archive(source, 5, MAX_PAGE_BYTES)?
            .ok_or_else(|| io::Error::other("dictionary archive5 absent"))?;
        let kods = archive.kods()?;
        let aliases = (0..kods.count)
            .map(|id| {
                if kods.has_second_table {
                    kods.raw(id, true).map(|v| v as i16)
                } else {
                    Ok(0)
                }
            })
            .collect::<io::Result<Vec<_>>>()?;
        let mut members = BTreeMap::new();
        for id in (700..=727).chain([2, 360, 362, 364]) {
            if let Some(member) = archive.member(id, &paf::Limits::default())? {
                members.insert(id as u16, member);
            }
        }
        let icon = |id: usize| {
            archive
                .member(id, &paf::Limits::default())?
                .ok_or_else(|| io::Error::other(format!("dictionary change icon PAF{id} absent")))
        };
        let change_icons = [
            (icon(516)?, icon(520)?),
            (icon(518)?, icon(522)?),
            (icon(682)?, icon(684)?),
            (icon(686)?, icon(688)?),
        ];
        // The providers: labels from talk slot 1/data 5; profiles from talk slot 2/data 60.
        let labels = ItemDescriptions::from_rmf(&read_message_data(source, 5)?, build)?;
        let profiles = ItemDescriptions::from_rmf(&read_message_data(source, 60)?, build)?;
        Ok(Self {
            cursor_layout: lycoris_engine::world::camp_cursor_layout::CampCursorLayout::load(
                &archive,
            )?,
            members,
            aliases,
            sheets: [
                read_texture_page(source, 0, 46)?,
                read_texture_page(source, 0, 47)?,
            ],
            hand_sheet: read_texture_page(source, 0, 31)?,
            tops: [
                read_texture_page(source, 3, 1003)?,
                read_texture_page(source, 3, 1004)?,
            ],
            completion: [
                read_texture_page(source, 3, 1000)?,
                read_texture_page(source, 3, 1001)?,
                read_texture_page(source, 3, 1002)?,
            ],
            names: CharaNameWords::load(source, build)?,
            labels,
            profiles,
            profile_pitch: (build != GameBuild::Japan).then_some(28),
            portraits: Portraits::new(path),
            change_icons,
            icon_page: read_texture_page(source, 1, 1)?,
        })
    }
    fn posed(&self, id: u16, clock: f32, exiting: bool, wide: bool) -> Option<paf::Paf> {
        let revise = |id| {
            if wide
                && self
                    .members
                    .get(&(id + 1))
                    .is_some_and(|m| m.duration != u16::MAX)
            {
                id + 1
            } else {
                id
            }
        };
        let mut result = self.members.get(&revise(id))?.clone();
        if let Some(entry) = self.members.get(&revise(id + 2)) {
            replay_paf_animation(&mut result, entry, if exiting { f32::MAX } else { clock });
        }
        if exiting && let Some(exit) = self.members.get(&revise(id + 4)) {
            replay_paf_animation(&mut result, exit, clock);
        }
        Some(result)
    }
    fn offset(&self, id: u16, wide: bool) -> [i16; 2] {
        [
            if wide {
                self.aliases.get(usize::from(id)).copied().unwrap_or(0)
            } else {
                0
            },
            0,
        ]
    }

    fn entry_frames(&self, id: u16, wide: bool) -> f32 {
        let entry = if wide
            && self
                .members
                .get(&(id + 3))
                .is_some_and(|m| m.duration != u16::MAX)
        {
            id + 3
        } else {
            id + 2
        };
        self.members
            .get(&entry)
            .map_or(0.0, |member| f32::from(member.duration))
    }
    fn packet(&self, id: u16) -> Option<&[u8]> {
        self.labels.packet(id)
    }

    /// The character name words: the live personal name, or the disc roster when
    /// the session publishes no personal record for the character.
    fn chara_name(&self, names: &PersonalNames, character: u16) -> Vec<u16> {
        names
            .words(character)
            .map_or_else(|| self.names.words(character), <[u16]>::to_vec)
    }
}

fn image_ref(
    images: &mut Vec<OverlayImage>,
    page: &paf::TexturePageImage,
    identity: u32,
    word: paf::TexturePage,
) -> io::Result<(TextureKey, [u32; 2])> {
    let binding = word.binding(paf::PSMT8H);
    let key = TextureKey {
        id: KEY
            + (u64::from(identity) << 24)
            + (u64::from(binding.clut_block) << 12)
            + (u64::from(binding.psm) << 4)
            + u64::from(binding.csa),
        revision: 1,
    };
    if let Some(image) = images.iter().find(|image| image.key == key) {
        return Ok((key, image.dimensions));
    }
    let rgba = page.rgba(&binding, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_PAGE_BYTES)?;
    let dimensions = rgba.dimensions;
    images.push(OverlayImage::new(key, &rgba)?);
    Ok((key, dimensions))
}
fn sprite(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &paf::TexturePageImage,
    identity: u32,
    primitive: &paf::Primitive,
    offset: [i16; 2],
    sequence: &mut u32,
) -> io::Result<()> {
    let Some(word) = primitive.page() else {
        return Ok(());
    };
    let (key, dimensions) = image_ref(images, page, identity, word)?;
    let (Some(uv), Some(size)) = (primitive.source_uv, primitive.size) else {
        return Ok(());
    };
    let mut p = *primitive;
    p.masked_word &= !paf::ATTRIBUTE_HIDDEN;
    p.attribute_mask |= paf::ATTRIBUTE_HIDDEN;
    if let Some(position) = p.position.as_mut() {
        position[0] += offset[0];
        position[1] += offset[1];
    }
    let priority = p.depth.unwrap_or(990).saturating_sub(950) as u16;

    if let Some(item) = sprites::paf_item(
        &p,
        0,
        Some(TextureRef {
            key,
            uv: sprites::page_uv(uv, size, dimensions)?,
        }),
        priority,
        *sequence,
    )? {
        items.push(item);
        *sequence += 1;
    }
    Ok(())
}

/// The deepest band `setup`'s sprites draw in, by [`sprite`]'s depth rule.
fn art_priority(setup: &paf::Paf) -> u16 {
    setup
        .evaluate(0.0, [0, 0])
        .primitives
        .iter()
        .map(|p| p.depth.unwrap_or(990).saturating_sub(950) as u16)
        .max()
        .unwrap_or(40)
}

fn art(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &FriendDictionaryPage,
    setup: &paf::Paf,
    objects: &[usize],
    offset: [i16; 2],
    sequence: &mut u32,
) -> io::Result<()> {
    let values = setup.evaluate(0.0, [0, 0]);
    for object in objects {
        if let Some(p) = values.primitives.get(object - 1) {
            let slot = p.page().map_or(37, |word| word.texture_slot(0, 37));
            if let Some(sheet) = slot
                .checked_sub(36)
                .and_then(|index| page.sheets.get(usize::from(index)))
            {
                sprite(items, images, sheet, u32::from(slot), p, offset, sequence)?;
            }
        }
    }
    Ok(())
}
/// The list's scroll hand: PAF 364, with 360/362 replayed while it moves,
/// 10 left of the list window's (object 1) right edge and level with row 8.
fn list_hand(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &FriendDictionaryPage,
    list: &paf::Paf,
    state: &lycoris_engine::world::camp_equipment::EquipmentScrollHand,
    offset: [i16; 2],
    sequence: &mut u32,
) -> io::Result<()> {
    let x = f32::from_bits(state.x_bits);
    if x == -42.0 {
        return Ok(());
    }
    let (Some(base), Some(cursor)) = (page.members.get(&364), page.members.get(&2)) else {
        return Ok(());
    };
    let mut hand = base.clone();
    if state.animation != 4
        && let Some(animation) = page.members.get(&(360 + u16::from(state.animation)))
    {
        crate::item_window_draw::replay_paf_animation(
            &mut hand,
            animation,
            f32::from_bits(state.clock_bits) % 4.0,
        );
    }
    let list_prims = primitives(list);
    let (Some(window), Some(first)) = (list_prims.first(), list_prims.get(7)) else {
        return Ok(());
    };
    let position = [
        (f32::from(window.position[0]) + f32::from(window.size[0]) * window.scale[0] - 10.0 + x)
            .trunc() as i16,
        (f32::from(first.position[1])
            - (((f32::from(first.size[1]) * first.scale[1]) as i32) >> 2) as f32
            + f32::from_bits(state.y_bits))
        .trunc() as i16,
    ];
    let alpha = cursor
        .evaluate(0.0, [0, 0])
        .primitives
        .first()
        .and_then(|primitive| primitive.colours)
        .map_or(0x8000_0000, |colours| colours[0] & 0xff00_0000);
    let pool = hand.evaluate(0.0, [0, 0]);
    let Some(mut sprite_primitive) = pool.primitives.get(1).copied() else {
        return Ok(());
    };
    sprite_primitive.position = Some(position);
    if let Some(colours) = sprite_primitive.colours.as_mut() {
        for colour in colours {
            *colour = (*colour & 0x00ff_ffff) | alpha;
        }
    }
    sprite_primitive.depth = Some(window.depth + 2);
    sprite(
        items,
        images,
        &page.hand_sheet,
        10,
        &sprite_primitive,
        offset,
        sequence,
    )
}

fn words_run(
    runs: &mut Vec<CardRun>,
    font: &Font,
    setup: &paf::Paf,
    object: usize,
    words: &[u16],
    offset: [i16; 2],
    pool: Option<&CampMsgText>,
) -> io::Result<()> {
    // A message with no slot draws nothing; dropped glyphs have no sprite.
    if pool.is_some_and(|pool| !pool.shown()) {
        return Ok(());
    }
    let p = primitives(setup);
    let Some(p) = p.get(object - 1) else {
        return Ok(());
    };
    let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    let tokens = lycoris_engine::message::tokens::walk_tokens(&bytes, 0, MAX_TOKENS)?;
    let mut laid = lycoris_engine::message::layout::layout_page_dropping(
        &tokens,
        camp_text_style(p.scale),
        [0, 0],
        &lycoris_engine::message::layout::SpacingTable::new(font),
        &pool.map(CampMsgText::dropped_set).unwrap_or_default(),
    );
    let delta = lycoris_engine::message::camp_windows::reflect_sprite_shift(
        &laid,
        [i32::from(p.position[0]), i32::from(p.position[1])],
        lycoris_engine::message::camp_windows::MSG_ALIGN_OFFSET_X,
    );
    lycoris_engine::message::window::translate_page(
        &mut laid,
        [
            delta[0] + i32::from(offset[0]),
            delta[1] + i32::from(offset[1]),
        ],
    );
    runs.push(CardRun {
        local_tiles: None,
        priority: crate::item_window_draw::select_priority(p),
        object: object as u8,
        width: laid.extent[0],
        page: laid,
        colour: p.colour,
    });
    Ok(())
}

fn fraction(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &FriendDictionaryPage,
    setup: &paf::Paf,
    object: usize,
    numerator: usize,
    denominator: usize,
    offset: [i16; 2],
    sequence: &mut u32,
) -> io::Result<()> {
    let values = setup.evaluate(0.0, [0, 0]);
    let Some(template) = values.primitives.get(object - 1) else {
        return Ok(());
    };
    let scale = template.scale.unwrap_or([1.0, 1.0]);
    for digit in lycoris_engine::message::camp_windows::number_fraction(
        numerator as i64,
        denominator as i64,
        3,
        scale[1],
    ) {
        if digit.hidden {
            continue;
        }
        let mut p = *template;
        p.size = Some([20, 31]);
        p.source_uv = Some([256 + digit.u, 128]);
        if let Some(position) = p.position.as_mut() {
            position[0] += digit.x as i16;
        }
        sprite(items, images, &page.sheets[1], 37, &p, offset, sequence)?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn change_icon(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &FriendDictionaryPage,
    kind: usize,
    anchor: Option<[i16; 2]>,
    offset: [i16; 2],
    clock: f32,
    widescreen: bool,
    sequence: &mut u32,
) -> io::Result<()> {
    let (Some((setup, loop_anim)), Some(anchor)) = (page.change_icons.get(kind), anchor) else {
        return Ok(());
    };
    // `clock` runs from when the icon appeared and is never held: the view's
    // entry clock stops at its end, which would leave the icons standing still.
    let mut icon = setup.clone();
    let period = f32::from(loop_anim.duration.max(1));
    replay_paf_animation(&mut icon, loop_anim, clock.rem_euclid(period));
    // The list's L1/R1 sort tabs and the detail's Up/Down arrows, for touch.
    // The icons are drawn with the 16:9 window squeeze, so the targets are too.
    use lycoris_engine::pad::{DOWN, L1, R1, UP};
    use lycoris_render::view::DisplayMode;
    crate::touch_camp::tag_prompt(
        [L1, R1, UP, DOWN][kind & 3],
        &icon,
        [anchor[0] + offset[0], anchor[1] + offset[1]],
        if widescreen {
            DisplayMode::SixteenNine
        } else {
            DisplayMode::FourThree
        },
        true,
    );
    for p in icon.evaluate(0.0, [0, 0]).primitives {
        sprite(
            items,
            images,
            &page.icon_page,
            1,
            &p,
            [anchor[0] + offset[0], anchor[1] + offset[1]],
            sequence,
        )?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn draw_cursor(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &FriendDictionaryPage,
    camp: &crate::camp_menu_draw::CampMenuPage,
    state: &FriendDictionarySnapshot,
    mode: lycoris_render::view::DisplayMode,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    if state.phase != DictionaryPhase::List || state.cursor >= state.rows.len() {
        return Ok(());
    }
    let widescreen = mode == lycoris_render::view::DisplayMode::SixteenNine;
    let clock = state.entry_clock();
    if clock < page.entry_frames(714, widescreen) {
        return Ok(());
    }
    let Some(to) = page.cursor_layout.dictionary_object(
        state.cursor.saturating_sub(state.first).min(9),
        clock,
        widescreen,
    ) else {
        return Ok(());
    };
    let start = items.len();
    crate::camp_cursor_draw::draw_retained(
        items,
        images,
        camp,
        &state.native_cursor,
        to,
        true,
        mode,
        diagnostics,
    )?;
    // `Camp - Friends - Extra` holds the feather at depth 869 and the line at
    // 989 in the dictionary's own group, beside the book's 990..1000; this
    // module maps that group's depths with `sprite`'s `depth - 950`, and the
    // cursor submits after the book art at equal numbers.
    for item in &mut items[start..] {
        item.priority = item.priority.saturating_sub(950);
        item.sequence += 0x00E0_0000;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn draw_friend_dictionary(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &FriendDictionaryPage,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    state: &FriendDictionarySnapshot,
    names: &PersonalNames,
    widescreen: bool,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    draw_friend_dictionary_pooled(
        items,
        images,
        page,
        font,
        raster,
        state,
        names,
        widescreen,
        diagnostics,
        None,
    )
}

/// [`draw_friend_dictionary`] with the text pool's answers for the
/// dictionary windows' messages (`field_text`).
#[allow(clippy::too_many_arguments)]
pub fn draw_friend_dictionary_pooled(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &FriendDictionaryPage,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    state: &FriendDictionarySnapshot,
    names: &PersonalNames,
    widescreen: bool,
    diagnostics: &mut Vec<String>,
    text: Option<&FieldTextSnapshot>,
) -> io::Result<usize> {
    let pool = |key: FieldWindowKey, object: usize| {
        text.and_then(|text| text.find(key, u8::try_from(object).ok()?))
    };
    if matches!(
        state.phase,
        // Finished keeps its base until Camp's post-fade close/stop deletes
        // the window; the views have already played their exits.
        DictionaryPhase::WaitingFrame | DictionaryPhase::Loading
    ) {
        return Ok(0);
    }
    let start = items.len();
    let mut seq = 0x000d_0000;
    let mut runs = Vec::new();
    let mut profile_runs = Vec::new();
    let complete = state.rows.iter().any(|row| row.state == 0xfe);
    let total = state.rows.iter().filter(|row| row.state != 0xfe).count();
    let known = state
        .rows
        .iter()
        .filter(|row| row.state != 0 && row.state != 0xfe)
        .count();
    // The book and completion art are pictures, not repeating textures: in
    // Fit to window the sides are black (decision 8), in each one's band.
    if state.phase == DictionaryPhase::Complete {
        if let Some(setup) = page.members.get(&726) {
            crate::camp_menu_draw::push_side_bars(items, art_priority(setup), &mut seq);
            for p in setup.evaluate(0.0, [0, 0]).primitives {
                let slot = p.page().map_or(37, |word| word.texture_slot(0, 37));
                let index = match slot {
                    37 => 0,
                    36 => 1,
                    38 => 2,
                    _ => continue,
                };
                sprite(
                    items,
                    images,
                    &page.completion[index],
                    1000 + index as u32,
                    &p,
                    page.offset(726, widescreen),
                    &mut seq,
                )?;
            }
        }
        return Ok(items.len() - start);
    }
    if let Some(base) = page.members.get(&700) {
        crate::camp_menu_draw::push_side_bars(items, art_priority(base), &mut seq);
        let objects: Vec<_> = (1..=usize::from(base.primitive_count)).collect();
        art(
            items,
            images,
            page,
            base,
            &objects,
            page.offset(700, widescreen),
            &mut seq,
        )?;
    }
    let views = [
        (state.phase != DictionaryPhase::Exiting).then_some((
            state.phase,
            state.entry_clock(),
            false,
            state.selected_character,
        )),
        state.outgoing_phase.map(|phase| {
            (
                phase,
                state.outgoing_clock(),
                true,
                state.outgoing_character,
            )
        }),
    ];
    for (phase, clock, exiting, character) in views.into_iter().flatten() {
        let detail = phase == DictionaryPhase::Detail;
        if !matches!(
            phase,
            DictionaryPhase::Entering | DictionaryPhase::List | DictionaryPhase::Detail
        ) {
            continue;
        }
        if !detail {
            if let Some(top) = page.posed(702, clock, exiting, widescreen) {
                let offset = page.offset(702, widescreen);
                // The picture shows once its texture is attached and its colour
                // gives it the fading alpha; nothing before the attach.
                if let Some(alpha) = state.top_alpha
                    && let Some(p) = top.evaluate(0.0, [0, 0]).primitives.first()
                {
                    let mut p = *p;
                    if alpha < 0x80 {
                        p.colours = Some([u32::from(alpha) << 24 | 0x0080_8080; 4]);
                    }
                    let p = &p;
                    sprite(
                        items,
                        images,
                        &page.tops[usize::from(complete)],
                        1003 + u32::from(complete),
                        p,
                        offset,
                        &mut seq,
                    )?;
                }
                select_packet_run_pooled(
                    &mut runs,
                    font,
                    &primitives(&top),
                    3,
                    page.packet(46),
                    offset,
                    None,
                    pool(FieldWindowKey::DictionaryTop, 3),
                )?;
                fraction(items, images, page, &top, 2, known, total, offset, &mut seq)?;
            }
            if let Some(list) = page.posed(714, clock, exiting, widescreen) {
                let offset = page.offset(714, widescreen);
                art(items, images, page, &list, &[1, 2, 3], offset, &mut seq)?;
                list_hand(items, images, page, &list, &state.hand, offset, &mut seq)?;
                let settle = page.entry_frames(714, widescreen);
                if !exiting && clock >= settle {
                    let anchors = list.evaluate(0.0, [0, 0]).primitives;
                    for (kind, object) in [(0, 5), (1, 6)] {
                        change_icon(
                            items,
                            images,
                            page,
                            kind,
                            anchors.get(object).and_then(|p| p.position),
                            offset,
                            state.view_clock() - settle,
                            widescreen,
                            &mut seq,
                        )?;
                    }
                }
                let p = primitives(&list);
                let list_pool = |object: usize| pool(FieldWindowKey::DictionaryList, object);
                select_packet_run_pooled(
                    &mut runs,
                    font,
                    &p,
                    4,
                    page.packet(47),
                    offset,
                    None,
                    list_pool(4),
                )?;
                select_packet_run_pooled(
                    &mut runs,
                    font,
                    &p,
                    5,
                    page.packet(if state.sort_mode == 0 { 51 } else { 52 }),
                    offset,
                    None,
                    list_pool(5),
                )?;
                for (visible, row) in state.rows.iter().skip(state.first).take(10).enumerate() {
                    if row.state == 0xfe {
                        select_packet_run_pooled(
                            &mut runs,
                            font,
                            &p,
                            8 + visible,
                            page.packet(53),
                            offset,
                            None,
                            list_pool(8 + visible),
                        )?;
                    } else {
                        let mut words = page.chara_name(names, row.character);

                        if row.state == 0
                            && let Some(question) = font.glyph_for_shift_jis(0x4881)
                        {
                            let count = words.iter().take_while(|word| **word != 0).count().min(20);
                            words = vec![question; count];
                        }
                        words_run(
                            &mut runs,
                            font,
                            &list,
                            8 + visible,
                            &words,
                            offset,
                            list_pool(8 + visible),
                        )?;
                    }
                    if row.state == 1 {
                        art(
                            items,
                            images,
                            page,
                            &list,
                            &[19 + visible],
                            offset,
                            &mut seq,
                        )?;
                    }
                }
            }
        } else if let Some(detail) = page.posed(708, clock, exiting, widescreen) {
            let offset = page.offset(708, widescreen);
            let p = primitives(&detail);
            let detail_pool = |object: usize| {
                if exiting {
                    None
                } else {
                    pool(FieldWindowKey::DictionaryDetail, object)
                }
            };
            for (object, packet) in [(1, 48), (2, 49), (3, 50)] {
                select_packet_run_pooled(
                    &mut runs,
                    font,
                    &p,
                    object,
                    page.packet(packet),
                    offset,
                    None,
                    detail_pool(object),
                )?;
            }
            // Clearing the change message empties objects 4..7 until the next
            // update; the leaving detail keeps its texts.
            let texts = exiting || !state.detail_message_hidden;
            if let Some(character) = character {
                if texts {
                    words_run(
                        &mut runs,
                        font,
                        &detail,
                        4,
                        &page.chara_name(names, character),
                        offset,
                        detail_pool(4),
                    )?;
                }
                for field in (0..3).filter(|_| texts) {
                    let bytes = page.profiles.packet(character * 3 + field as u16);
                    select_packet_run_pooled(
                        &mut profile_runs,
                        font,
                        &p,
                        5 + field,
                        bytes,
                        offset,
                        if field == 2 { page.profile_pitch } else { None },
                        detail_pool(5 + field),
                    )?;
                }
                // Object 11 (window data type 0x85, the top's fraction kind) shows
                // the selected page (cursor + 1, less 1 with the completion entry)
                // over the entry count (less the completion entry), 3 digits.
                if texts {
                    fraction(
                        items,
                        images,
                        page,
                        &detail,
                        11,
                        (state.cursor + 1).saturating_sub(usize::from(complete)),
                        total,
                        offset,
                        &mut seq,
                    )?;
                }
                match page.portraits.get(usize::from(character)) {
                    Ok(Some(portrait)) => {
                        if let Some(p) = detail.evaluate(0.0, [0, 0]).primitives.get(12) {
                            let alpha = if exiting {
                                0x80
                            } else {
                                (16.0 * (state.clock() - 1.0).floor()).clamp(0.0, 128.0) as u32
                            };
                            let mut p = *p;
                            p.colours = Some([alpha << 24 | 0x0080_8080; 4]);
                            sprite(
                                items,
                                images,
                                &portrait,
                                0x10000 + u32::from(character),
                                &p,
                                offset,
                                &mut seq,
                            )?;
                        }
                    }
                    Ok(None) => {}
                    Err(error) => diagnostics.push(format!(
                        "[overlay.friend-dictionary] portrait{character}: {error}"
                    )),
                }
            }

            let new = state
                .rows
                .get(state.cursor)
                .is_some_and(|row| row.state == 1);
            let shown: &[usize] = if new { &[10, 12, 14] } else { &[12, 14] };
            art(items, images, page, &detail, shown, offset, &mut seq)?;
            let settle = page.entry_frames(708, widescreen);
            if !exiting && clock >= settle && known >= 2 {
                let anchors = detail.evaluate(0.0, [0, 0]).primitives;
                for (kind, object) in [(2, 7), (3, 8)] {
                    change_icon(
                        items,
                        images,
                        page,
                        kind,
                        anchors.get(object).and_then(|p| p.position),
                        offset,
                        state.view_clock() - settle,
                        widescreen,
                        &mut seq,
                    )?;
                }
            }
            fraction(
                items,
                images,
                page,
                &detail,
                11,
                // The selected page: cursor+1, less one when the completion entry
                // occupies a list row.
                (state.cursor + 1).saturating_sub(usize::from(total != state.rows.len())),
                total,
                offset,
                &mut seq,
            )?;
        }
    }
    for (runs, local, key) in [
        (runs, page.labels.local_tiles(), KEY + 0x00f0_0000),
        (profile_runs, page.profiles.local_tiles(), KEY + 0x00e0_0000),
    ] {
        let bank = camp_text_bank();
        let slots: Vec<_> = runs
            .iter()
            .flat_map(|run| page_slots(&run.page, run.page.drawn, bank))
            .collect();
        if !slots.is_empty() {
            let (atlases, textures) = build_atlases(font, local, &slots, key, raster)?;
            for texture in textures {
                if !images.iter().any(|held| held.key == texture.key) {
                    images.push(texture);
                }
            }
            for run in runs {
                for quad in text_layout::page_quads_in_bank(
                    &run.page,
                    &atlases,
                    run.page.drawn,
                    bank,
                    &mut Vec::new(),
                )? {
                    items.push(overlay::glyph_quad_at(
                        quad.rect,
                        run.colour,
                        quad.texture,
                        35,
                        seq,
                    ));
                    seq += 1;
                }
            }
        }
    }
    diagnostics.push(format!(
        "[overlay.friend-dictionary] {:?} rows{} first{} cursor{}",
        state.phase,
        state.rows.len(),
        state.first,
        state.cursor
    ));
    Ok(items.len() - start)
}
