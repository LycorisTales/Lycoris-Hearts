//! Dynamic Area08 menu helpers. Authored PAF poses, RMF packets and native
//! Shift-JIS literals are carried by the published battle window snapshot.
use crate::{
    battle_window_draw, camp_dynamic_draw, item_window_draw,
    live_message::{GlyphRaster, MAX_TOKENS},
};
use lycoris_core::GameBuild;
use lycoris_engine::{
    combat::{
        tactics_presentation::{TacticsMenuFrame, TacticsPanel, TacticsRow},
        window_frame::BattleWindowFrame,
    },
    message::{
        MessagePacket,
        layout::{LaidPage, SpacingTable},
    },
};
use lycoris_formats::{font::Font, paf, source::AssetSource};
use lycoris_render::{
    overlay::{OverlayImage, OverlayItem},
    paf_draw,
    view::DisplayMode,
};
use lycoris_session_assets::item_window::{FaceIcons, ItemDescriptions, ItemNameWords};
use std::io;

const FIRST_KEY: u64 = 0xb415_0000_0000_0000;
const NATIVE_BASE: u32 = 0x3f2cc0;

pub(crate) struct TacticsDrawPage {
    build: GameBuild,
    item_names: ItemNameWords,
    item_descriptions: ItemDescriptions,
    faces: FaceIcons,
}
impl TacticsDrawPage {
    pub(crate) fn load(source: &dyn AssetSource, build: GameBuild) -> io::Result<Self> {
        Ok(Self {
            build,
            item_names: ItemNameWords::load(source, build)?,
            item_descriptions: ItemDescriptions::load(source, build)?,
            faces: FaceIcons::load(source)?,
        })
    }
}
fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

struct Draw<'a, 'r> {
    items: &'a mut Vec<OverlayItem>,
    images: &'a mut Vec<OverlayImage>,
    frame: &'a BattleWindowFrame,
    source: &'a TacticsDrawPage,
    display: DisplayMode,
    font: &'a Font,
    raster: Option<&'a GlyphRaster<'r>>,
    diagnostics: &'a mut Vec<String>,
    sequence: u32,
    menu_index: usize,
}
impl Draw<'_, '_> {
    fn visible(&self, menu: &TacticsMenuFrame, object: usize) -> io::Result<bool> {
        let pool = menu.pose.evaluate(0.0, [0; 2]);
        let primitive = pool
            .primitives
            .get(
                object
                    .checked_sub(1)
                    .ok_or_else(|| invalid("battle UI object zero"))?,
            )
            .ok_or_else(|| {
                invalid(format!(
                    "battle {:?} source lacks object {object}",
                    menu.panel
                ))
            })?;
        Ok(!primitive.hidden(0))
    }
    fn laid(
        &mut self,
        menu: &TacticsMenuFrame,
        object: usize,
        laid: LaidPage,
        local: Option<&lycoris_formats::font::TilePage>,
        colour: Option<u32>,
        centre: bool,
    ) -> io::Result<()> {
        if !self.visible(menu, object)? {
            return Ok(());
        }
        // CBtlAnnounceDataDisp::Update3EABFC calls ChangeCenter3249C0
        // after ReflectObject has anchored the first sprite. Center inside
        // the PAF object's scaled width, after that anchoring and before
        // the primitive's wide-screen transform.
        let centre_shift = if centre {
            let primitive = item_window_draw::primitives(&menu.pose)[object - 1];
            lycoris_engine::message::camp_windows::change_center_shift(
                &laid,
                lycoris_engine::message::camp_windows::MSG_ALIGN_OFFSET_X,
                f32::from(primitive.size[0]) * primitive.scale[0],
            )
        } else {
            0
        };
        let start = self.items.len();
        camp_dynamic_draw::draw_laid_with_local(
            self.items,
            self.images,
            self.font,
            local,
            self.raster,
            &menu.pose,
            object - 1,
            [0; 2],
            laid,
            FIRST_KEY | ((self.menu_index as u64) << 24) | ((object as u64) << 8),
            colour,
            item_window_draw::camp_text_bank(),
            &mut self.sequence,
            self.diagnostics,
        )?;
        for glyph in &mut self.items[start..] {
            glyph.rect[0] += f64::from(centre_shift);
        }
        camp_dynamic_draw::widen_native_primitive(
            &mut self.items[start..],
            self.display,
            &menu.pose,
            object - 1,
        );
        Ok(())
    }
    fn words(
        &mut self,
        menu: &TacticsMenuFrame,
        object: usize,
        words: &[u16],
        colour: Option<u32>,
        centre: bool,
    ) -> io::Result<()> {
        if !self.visible(menu, object)? {
            return Ok(());
        }
        let primitives = item_window_draw::primitives(&menu.pose);
        let primitive = primitives
            .get(object - 1)
            .ok_or_else(|| invalid("battle word object missing"))?;
        let words: Vec<_> = words
            .iter()
            .copied()
            .take_while(|word| *word != 0)
            .collect();
        let laid = item_window_draw::lay_words(
            &words,
            item_window_draw::camp_text_style(primitive.scale),
            &SpacingTable::new(self.font),
        )?;
        self.laid(menu, object, laid, None, colour, centre)
    }
    fn packet(
        &mut self,
        menu: &TacticsMenuFrame,
        object: usize,
        member: u16,
        packet: u16,
        colour: Option<u32>,
        pitch: Option<i32>,
        centre: bool,
    ) -> io::Result<()> {
        if !self.visible(menu, object)? {
            return Ok(());
        }
        let source = menu.text.get(&member).ok_or_else(|| {
            invalid(format!(
                "battle menu source OtherData2 member {member} absent"
            ))
        })?;
        let message =
            lycoris_session_assets::message_asset_from_rmf(source, packet, self.source.build)?
                .ok_or_else(|| {
                    invalid(format!(
                        "battle menu source member {member} packet {packet} absent"
                    ))
                })?;
        let primitive = item_window_draw::primitives(&menu.pose)
            .get(object - 1)
            .copied()
            .ok_or_else(|| invalid("battle packet object absent"))?;
        let style = item_window_draw::camp_text_style(primitive.scale);
        let parsed = MessagePacket::parse(0, &message.packet, style, MAX_TOKENS)?;
        let mut laid = parsed.simple_page_with_style([0; 2], style, &SpacingTable::new(self.font));
        if let Some(pitch) = pitch {
            lycoris_engine::message::camp_windows::change_lines_pitch(&mut laid, pitch);
        }
        self.laid(
            menu,
            object,
            laid,
            message.local_tiles.as_deref(),
            colour,
            centre,
        )
    }
    fn raw(&mut self, menu: &TacticsMenuFrame, object: usize, bytes: &[u8]) -> io::Result<()> {
        self.raw_aligned(menu, object, bytes, false)
    }
    fn raw_aligned(
        &mut self,
        menu: &TacticsMenuFrame,
        object: usize,
        bytes: &[u8],
        centre: bool,
    ) -> io::Result<()> {
        let words = sjis_words(self.font, bytes)?;
        self.words(menu, object, &words, None, centre)
    }
    /// CCampMsgObject::SetLinkNameMsg3234F0: links 1..=10 show packet id-1;
    /// any other id clears the object.
    fn link_name(
        &mut self,
        menu: &TacticsMenuFrame,
        object: usize,
        member: u16,
        id: i32,
        colour: Option<u32>,
    ) -> io::Result<()> {
        let Some(packet) = u16::try_from(id).ok().filter(|id| (1..=10).contains(id)) else {
            return Ok(());
        };
        self.packet(menu, object, member, packet - 1, colour, None, true)
    }
    fn number(
        &mut self,
        menu: &TacticsMenuFrame,
        object: usize,
        value: u32,
        maximum: Option<u32>,
        digits: u8,
        colour: Option<u32>,
    ) -> io::Result<()> {
        if !self.visible(menu, object)? {
            return Ok(());
        }
        let pool = menu.pose.evaluate(0.0, [0; 2]);
        let mut primitive = pool.primitives[object - 1].clone();
        if let Some(colour) = colour {
            primitive.colours = Some([colour; 4]);
        }
        let start = self.items.len();
        battle_window_draw::draw_number(
            self.items,
            self.images,
            self.frame,
            &primitive,
            value,
            maximum,
            digits,
            &mut self.sequence,
        )?;
        camp_dynamic_draw::widen_native_primitive(
            &mut self.items[start..],
            self.display,
            &menu.pose,
            object - 1,
        );
        Ok(())
    }
    fn gauge(
        &mut self,
        menu: &TacticsMenuFrame,
        object: usize,
        hp: u32,
        maximum: u32,
    ) -> io::Result<()> {
        if !self.visible(menu, object)? {
            return Ok(());
        }
        let pool = menu.pose.evaluate(0.0, [0; 2]);
        let primitive = &pool.primitives[object - 1];
        let [live_width, height] = primitive.size.unwrap_or([0; 2]);
        let cached = if menu.panel == TacticsPanel::Party {
            match object {
                7..=9 => menu.party_gauge_widths[object - 7],
                16..=18 => menu.party_gauge_widths[3 + object - 16],
                _ => None,
            }
        } else {
            None
        };
        let width = cached.unwrap_or(live_width);
        let Some(width) = battle_window_draw::gauge_width(width, hp, maximum)? else {
            return Ok(());
        };
        let page = if primitive.textured(0) {
            let word = primitive
                .page()
                .ok_or_else(|| invalid("battle gauge source page absent"))?;
            Some(battle_window_draw::page(
                self.images,
                self.frame,
                word.texture_slot(0, 0x18),
                word.binding(paf::PSMT8H),
            )?)
        } else {
            None
        };
        let mut overrides = vec![
            paf_draw::PrimitiveOverride {
                hide: true,
                ..Default::default()
            };
            pool.primitives.len()
        ];
        overrides[object - 1] = paf_draw::PrimitiveOverride {
            page,
            size: Some([width, height]),
            ..Default::default()
        };
        let draw = paf_draw::SequenceDraw {
            paf: &menu.pose,
            clock: 0.0,
            offset: [0; 2],
            seed: 0,
            priority: primitive.depth.unwrap_or(995) as u16,
            colour: None,
            scale: None,
            translate: [0; 2],
        };
        let composed = paf_draw::sequence_items_with(&draw, None, self.sequence, &overrides)?;
        self.sequence = paf_draw::next_sequence(self.sequence, &composed);
        let start = self.items.len();
        self.items.extend(composed.items);
        camp_dynamic_draw::widen_native_primitive(
            &mut self.items[start..],
            self.display,
            &menu.pose,
            object - 1,
        );
        Ok(())
    }
    fn large_digit(&mut self, menu: &TacticsMenuFrame, object: usize, digit: u8) -> io::Result<()> {
        if !self.visible(menu, object)? {
            return Ok(());
        }
        if digit > 9 {
            return Err(invalid("native hit counter digit exceeds decimal column"));
        }
        let pool = menu.pose.evaluate(0.0, [0; 2]);
        let primitive = &pool.primitives[object - 1];
        // GetNumTexInfo3E5CF0: slot24, UV(digit*40,0), 40x64,
        // PSMT4HL(36), CLUT1. Hit-counter Update alone selects this strip.
        let binding = paf::TexturePage::from_word(0x0011_2418).binding(paf::PSMT8H);
        let page = battle_window_draw::page(self.images, self.frame, 0x18, binding)?;
        let size = [40, 64];
        let uv =
            lycoris_render::sprites::page_uv([u16::from(digit) * 40, 0], size, page.dimensions)?;
        let rect = lycoris_render::sprites::plane_sprite(
            primitive.position.unwrap_or([0; 2]),
            // ReflectSpriteState322470/78 copies both template origins.
            // The tens origin places that column to the left of the ones.
            primitive.origin.unwrap_or([0; 2]),
            size,
            primitive.scale.unwrap_or([1.0; 2]),
        )
        .rect;
        let mut item = lycoris_render::overlay::plane_quad(
            rect,
            primitive.colours.unwrap_or([0x8080_8080; 4]),
            Some(lycoris_render::overlay::TextureRef { key: page.key, uv }),
            primitive.depth.unwrap_or(995) as u16,
            self.sequence,
        );
        item.alpha = lycoris_render::overlay::fade_alpha();
        item.blend = lycoris_render::blend::BlendMode::Alpha;
        self.sequence = self.sequence.saturating_add(1);
        let start = self.items.len();
        self.items.push(item);
        camp_dynamic_draw::widen_native_primitive(
            &mut self.items[start..],
            self.display,
            &menu.pose,
            object - 1,
        );
        Ok(())
    }
    fn menu(&mut self, menu: &TacticsMenuFrame) -> io::Result<()> {
        match menu.panel {
            TacticsPanel::HitCounter => {
                let ones = menu.hit_count % 10;
                let tens = menu.hit_count / 10;
                self.large_digit(menu, 1, ones)?;
                self.large_digit(menu, 2, tens)?;
                self.large_digit(menu, 3, ones)?;
                self.large_digit(menu, 4, tens)?;
            }
            TacticsPanel::Cursor => {
                // Area08's ordinary cursor uses the small native strip. Only
                // CBtlHitCounter temporarily sets GetNumTexInfo's big flag.
                self.number(menu, 3, u32::from(menu.cursor_cost), None, 2, None)?;
                self.number(menu, 2, u32::from(menu.cursor_cost), None, 2, None)?;
            }
            TacticsPanel::Items => {
                self.packet(menu, 29, 5, 3, None, None, false)?;
                for (slot, row) in menu.rows.iter().skip(menu.first_row).take(8).enumerate() {
                    if let TacticsRow::Item(item) = row {
                        self.item_row(menu, *item, 2 + slot, 20 + slot)?;
                    }
                }
                // DrawScrlItem3EB490 uses name10 and quantity28 until
                // OnScrollEnd replaces the eight ordinary row objects.
                if let Some(TacticsRow::Item(item)) =
                    menu.incoming_row.and_then(|row| menu.rows.get(row))
                {
                    self.item_row(menu, *item, 10, 28)?;
                }
            }
            TacticsPanel::Tactics => {
                self.packet(menu, 20, 5, 1, None, None, false)?;
                for (slot, row) in menu.rows.iter().skip(menu.first_row).take(8).enumerate() {
                    if let TacticsRow::Tactic(id) = row {
                        self.packet(
                            menu,
                            2 + slot,
                            2,
                            u16::from(*id),
                            (!menu.affordable_tactics[usize::from(*id)]).then_some(0x8028_2828),
                            None,
                            false,
                        )?;
                    }
                }
                if let Some(TacticsRow::Tactic(id)) =
                    menu.incoming_row.and_then(|row| menu.rows.get(row))
                {
                    self.packet(
                        menu,
                        10,
                        2,
                        u16::from(*id),
                        (!menu.affordable_tactics[usize::from(*id)]).then_some(0x8028_2828),
                        None,
                        false,
                    )?;
                }
            }
            TacticsPanel::Characters => {
                self.packet(menu, 2, 5, menu.prompt_packet, None, None, false)?;
                for (slot, row) in menu.rows.iter().take(5).enumerate() {
                    match row {
                        TacticsRow::Team => self.packet(
                            menu,
                            9 + slot,
                            5,
                            12,
                            menu.character_row_colour(slot),
                            None,
                            false,
                        )?,
                        TacticsRow::Character(row) => {
                            self.words(
                                menu,
                                9 + slot,
                                &row.name,
                                menu.character_row_colour(slot),
                                false,
                            )?;
                        }
                        _ => {
                            return Err(invalid(
                                "battle character selector row has wrong native class",
                            ));
                        }
                    }
                }
            }
            TacticsPanel::Formation => {
                for slot in 0..4 {
                    let object = native_word(&menu.native, 0x3f2ed0 + 4 * slot as u32)? as usize;
                    let id = menu.shortcuts[slot];
                    // QuickMenu Update3EA620 ends every slot with ChangeCenter.
                    if id == -1 {
                        self.raw_aligned(
                            menu,
                            object,
                            native_string(&menu.native, 0x3f3d60, 8)?,
                            true,
                        )?;
                    } else {
                        let wanted = if id == menu.active_formation { 0 } else { id };
                        let allowed = usize::try_from(wanted)
                            .ok()
                            .and_then(|id| menu.can_formations.get(id))
                            .copied()
                            .unwrap_or(false);
                        let colour = (!allowed).then_some(0x8046_4646);
                        if id == menu.active_formation {
                            self.packet(menu, object, 5, 13, colour, None, true)?;
                        } else {
                            self.link_name(menu, object, 6, id, colour)?;
                        }
                    }
                }
            }
            TacticsPanel::Party => {
                for (slot, row) in menu.rows.iter().take(3).enumerate() {
                    let TacticsRow::Character(row) = row else {
                        return Err(invalid("battle party row class differs"));
                    };
                    self.gauge(menu, 7 + slot, row.hp, row.hp_max)?;
                    self.gauge(menu, 16 + slot, row.previous_hp, row.hp_max)?;
                    let object = 19 + slot;
                    if self.visible(menu, object)? {
                        if self
                            .source
                            .faces
                            .icon(row.character, row.face_variant)?
                            .is_none()
                        {
                            return Err(invalid(format!(
                                "battle party face {} absent",
                                row.character
                            )));
                        }
                        let start = self.items.len();
                        camp_dynamic_draw::draw_face_icon(
                            self.items,
                            self.images,
                            &self.source.faces,
                            &menu.pose,
                            object - 1,
                            [0; 2],
                            row.character,
                            row.face_variant,
                            &mut self.sequence,
                            self.diagnostics,
                        )?;
                        camp_dynamic_draw::widen_native_primitive(
                            &mut self.items[start..],
                            self.display,
                            &menu.pose,
                            object - 1,
                        );
                    }
                }
            }
            TacticsPanel::Announce => match menu.announce_kind {
                1 => {
                    let words = self.source.item_names.words(
                        u16::try_from(menu.announce_id)
                            .map_err(|_| invalid("battle announcement item invalid"))?,
                    );
                    self.words(menu, 2, &words, None, true)?;
                }
                2 => self.packet(
                    menu,
                    2,
                    2,
                    u16::try_from(menu.announce_id)
                        .map_err(|_| invalid("battle announcement index invalid"))?,
                    None,
                    None,
                    true,
                )?,
                // AnnounceDataDisp Update3EABB8 names a link via SetLinkNameMsg.
                3 => self.link_name(menu, 2, 6, menu.announce_id, None)?,
                _ => {}
            },
            TacticsPanel::ItemInfo => {
                if let Some(item) = menu.selected_item {
                    let bytes = self
                        .source
                        .item_descriptions
                        .packet(item.number)
                        .ok_or_else(|| invalid("battle item description absent"))?;
                    if self.visible(menu, 2)? {
                        let primitive = item_window_draw::primitives(&menu.pose)[1];
                        let style = item_window_draw::camp_text_style(primitive.scale);
                        let packet = MessagePacket::parse(0, bytes, style, MAX_TOKENS)?;
                        let mut laid = packet.simple_page_with_style(
                            [0; 2],
                            style,
                            &SpacingTable::new(self.font),
                        );
                        lycoris_engine::message::camp_windows::change_lines_pitch(&mut laid, 28);
                        // The description is retained in the prepared page, including local glyphs.
                        let local = self.source.item_descriptions.local_tiles_arc();
                        self.laid(menu, 2, laid, local.as_deref(), None, false)?;
                    }
                }
            }
            TacticsPanel::TacticsInfo => {
                if let Some(id) = menu.selected_tactic {
                    self.packet(menu, 2, 7, u16::from(id), None, Some(28), false)?;
                }
            }
            TacticsPanel::Analysis => {
                if let Some(analysis) = menu.analysis {
                    self.words(menu, 2, &analysis.row.name, None, false)?;
                    self.number(menu, 4, u32::from(analysis.level), None, 2, None)?;
                    for (object, packet) in [(5, 21), (7, 22), (9, 23)] {
                        self.packet(menu, object, 5, packet, None, None, false)?;
                    }
                    if analysis.hidden_hp {
                        self.raw(menu, 12, native_string(&menu.native, 0x3f2cf0, 64)?)?;
                    } else {
                        self.number(menu, 6, analysis.row.hp, Some(analysis.row.hp_max), 5, None)?;
                    }
                    let index = if (1..=4).contains(&analysis.defence_element) {
                        analysis.defence_element - 1
                    } else {
                        4
                    };
                    self.raw(
                        menu,
                        8,
                        native_string(&menu.native, 0x3f3cc8 + 16 * u32::from(index), 16)?,
                    )?;
                    let lines = analysis_effect_lines(&menu.native, analysis.special_effects)?;
                    self.raw(menu, 10, &lines[0])?;
                    if !lines[1].is_empty() {
                        self.raw(menu, 11, &lines[1])?;
                    }
                }
            }
            // PAF1A contains the authored controller hint. Both Init callers
            // pass a null CAMPWINDAT, so no font replacement is installed.
            TacticsPanel::Comment | TacticsPanel::Ailment => {}
        }
        Ok(())
    }
    fn item_row(
        &mut self,
        menu: &TacticsMenuFrame,
        item: lycoris_engine::combat::tactics_presentation::TacticsItemRow,
        name_object: usize,
        count_object: usize,
    ) -> io::Result<()> {
        let grey = (!menu.can_item
            || menu.restricted_item != 0 && menu.restricted_item != u32::from(item.number))
        .then_some(0x8028_2828);
        let words = self.source.item_names.words(item.number);
        if words.is_empty() {
            return Err(invalid(format!("battle item {} name absent", item.number)));
        }
        self.words(menu, name_object, &words, grey, false)?;
        self.number(menu, count_object, u32::from(item.count), None, 2, grey)
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    frame: &BattleWindowFrame,
    source: &TacticsDrawPage,
    display: DisplayMode,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    let sequence = items
        .iter()
        .map(|item| item.sequence)
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    let mut draw = Draw {
        items,
        images,
        frame,
        source,
        display,
        font,
        raster,
        diagnostics,
        sequence,
        menu_index: 0,
    };
    for (index, menu) in frame.menus.iter().enumerate() {
        if index >= 0x1_0000 {
            return Err(invalid("battle UI text atlas namespace exceeded"));
        }
        draw.menu_index = index;
        draw.menu(menu)?;
    }
    Ok(())
}

fn native_word(source: &[u8], address: u32) -> io::Result<u32> {
    let offset = usize::try_from(
        address
            .checked_sub(NATIVE_BASE)
            .ok_or_else(|| invalid("battle UI pointer precedes prepared source"))?,
    )
    .map_err(|_| invalid("battle UI offset exceeds host"))?;
    let bytes = source
        .get(offset..offset + 4)
        .ok_or_else(|| invalid("battle UI word exceeds prepared source"))?;
    Ok(u32::from_le_bytes(bytes.try_into().unwrap()))
}
fn native_string(source: &[u8], address: u32, limit: usize) -> io::Result<&[u8]> {
    let offset = usize::try_from(
        address
            .checked_sub(NATIVE_BASE)
            .ok_or_else(|| invalid("battle UI string precedes prepared source"))?,
    )
    .map_err(|_| invalid("battle UI string offset exceeds host"))?;
    let bytes = source
        .get(offset..)
        .ok_or_else(|| invalid("battle UI string exceeds prepared source"))?;
    let end = bytes
        .iter()
        .take(limit)
        .position(|byte| *byte == 0)
        .ok_or_else(|| invalid("battle UI string has no bounded terminator"))?;
    Ok(&bytes[..end])
}
fn sjis_words(font: &Font, bytes: &[u8]) -> io::Result<Vec<u16>> {
    let mut result = Vec::new();
    let mut at = 0;
    while let Some(first) = bytes.get(at).copied() {
        at += 1;
        let code = if first >= 0x80 {
            let second = *bytes
                .get(at)
                .ok_or_else(|| invalid("truncated native battle Shift-JIS"))?;
            at += 1;
            u16::from(first) | (u16::from(second) << 8)
        } else {
            u16::from(first)
        };
        result.push(if code == 0x4081 {
            1
        } else {
            font.glyph_for_shift_jis(code)
                .ok_or_else(|| invalid(format!("native battle glyph {code:04x} missing")))?
        });
    }
    Ok(result)
}
/// CAnalysisWindow Update3E2478 appends the separator before checking the
/// current buffer's remaining 0x34 bytes; that separator stays on line one
/// when the next label switches to line two.
fn analysis_effect_lines(source: &[u8], mask: u16) -> io::Result<[Vec<u8>; 2]> {
    let mut lines: [Vec<u8>; 2] = [Vec::new(), Vec::new()];
    let mut current = 0;
    for bit in 0..14 {
        if mask & (1 << bit) == 0 {
            continue;
        }
        if !lines[current].is_empty() {
            lines[current].extend_from_slice(native_string(source, 0x3f3d18, 8)?);
        }
        let label = native_string(source, native_word(source, 0x3f2d10 + 4 * bit)?, 64)?;
        if lines[current].len() > 0x34 || label.len() > 0x34 - lines[current].len() {
            current = 1;
        }
        if lines[current].len() + label.len() >= 64 {
            return Err(invalid(
                "Analyze labels exceed the native two stack buffers",
            ));
        }
        lines[current].extend_from_slice(label);
    }
    if lines[0].is_empty() {
        lines[0].extend_from_slice(native_string(source, 0x3f3d20, 64)?);
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_literal_bounds_and_effect_line_separator_match_native_order() {
        let mut source = vec![0; 0x10a8];
        let put = |source: &mut [u8], address: u32, bytes: &[u8]| {
            let at = (address - NATIVE_BASE) as usize;
            source[at..at + bytes.len()].copy_from_slice(bytes);
        };
        put(&mut source, 0x3f3d18, b"/\0");
        put(&mut source, 0x3f3d20, b"Nothing\0");
        put(&mut source, 0x3f3bc0, &[b'A'; 40]);
        put(&mut source, 0x3f3be9, b"BBBBBBBBBBBBBBBBBBBB\0");
        put(&mut source, 0x3f2d10, &0x3f3bc0u32.to_le_bytes());
        put(&mut source, 0x3f2d14, &0x3f3be9u32.to_le_bytes());
        let lines = analysis_effect_lines(&source, 3).unwrap();
        assert_eq!(lines[0], [vec![b'A'; 40], b"/".to_vec()].concat());
        assert_eq!(lines[1], vec![b'B'; 20]);
        assert_eq!(analysis_effect_lines(&source, 0).unwrap()[0], b"Nothing");
        assert!(native_word(&source, NATIVE_BASE - 1).is_err());
        assert!(native_string(&source, 0x3f3bc0, 40).is_err());
        put(&mut source, 0x3f2d10, &0xffffffffu32.to_le_bytes());
        assert!(analysis_effect_lines(&source, 1).is_err());
    }

    #[test]
    #[ignore = "requires original USA LYCORIS_GAME_PATH; character list text consumer"]
    fn real_item_target_name_uses_captured_template_colour_through_glyph_draw() -> io::Result<()> {
        use lycoris_engine::combat::tactics_presentation::TacticsCharacterRow;
        use std::{collections::BTreeMap, sync::Arc};
        let path = std::env::var_os("LYCORIS_GAME_PATH")
            .ok_or_else(|| invalid("LYCORIS_GAME_PATH required"))?;
        let source = lycoris_formats::source::open_source(
            std::path::Path::new(&path),
            lycoris_formats::source::DEFAULT_READ_LIMIT,
        )?;
        let archive = paf::read_archive(source.as_ref(), 4, 32 * 1024 * 1024)?
            .ok_or_else(|| invalid("battle PAF4 missing"))?;
        let layout = archive
            .member(0x3e, &Default::default())?
            .ok_or_else(|| invalid("list layout3E missing"))?;
        let mut pool = layout.evaluate(0.0, [0; 2]);
        let target_colour = pool.primitives[12].colours.unwrap()[0];
        assert_eq!(target_colour, 0x8028_416e);
        assert_eq!(pool.primitives[8].colours.unwrap()[0], 0x8064_7373);
        assert_eq!(pool.primitives[9].colours.unwrap()[0], 0x8064_7373);
        // Isolate the two published names: helper templates show after native
        // Update; the unrelated prompt remains hidden in this consumer fixture.
        pool.primitives[1].masked_word |= 0x8000_0000;
        pool.primitives[1].attribute_mask |= 0x8000_0000;
        for index in [8, 9] {
            pool.primitives[index].masked_word &= !0x8000_0000;
            pool.primitives[index].attribute_mask |= 0x8000_0000;
        }
        let font = Font::load(source.as_ref(), GameBuild::Usa, &Default::default())?;
        let assets = TacticsDrawPage::load(source.as_ref(), GameBuild::Usa)?;
        // Production rows copy these native glyph words from parameter
        // names at +2C. USA's font maps English letters to fullwidth SJIS;
        // ASCII bytes are not valid inputs to its native SJIS lookup.
        let names = lycoris_session_assets::item_window::CharaNameWords::load(
            source.as_ref(),
            GameBuild::Usa,
        )?;
        let jack = names.words(1);
        let queen = names.words(241);
        assert_eq!(jack, [108, 125, 127, 135]);
        assert_eq!(
            queen,
            [
                103, 144, 132, 129, 142, 129, 125, 136, 1, 115, 145, 129, 129, 138
            ]
        );
        assert_eq!(font.shift_jis_code(jack[0]), Some(0x6982));
        let row = |character, words: &[u16], enabled| -> io::Result<TacticsRow> {
            if words.is_empty() || words.len() > 16 {
                return Err(invalid("source character name exceeds native fixture row"));
            }
            let mut name = [0; 16];
            name[..words.len()].copy_from_slice(&words);
            Ok(TacticsRow::Character(TacticsCharacterRow {
                character,
                enabled,
                name,
                ..Default::default()
            }))
        };
        let menu = TacticsMenuFrame {
            panel: TacticsPanel::Characters,
            pose: Arc::new(pool.snapshot()),
            rows: vec![row(1, &jack, true)?, row(241, &queen, false)?],
            first_row: 0,
            incoming_row: None,
            selected_row: 0,
            cursor_position: None,
            cursor_cost: 0,
            hit_count: 0,
            party_gauge_widths: [None; 6],
            character_mode: 1,
            character_target: Some((1, target_colour)),
            shortcuts: [-1; 4],
            descriptors: Arc::from([]),
            native: Arc::from([]),
            announce_id: 0,
            announce_kind: 0,
            selected_item: None,
            selected_tactic: None,
            text: BTreeMap::new(),
            can_item: true,
            can_tactics: true,
            restricted_item: 0,
            affordable_tactics: std::array::from_fn(|_| false),
            learned_formations: [false; 15],
            active_formation: 0,
            can_formations: [false; 15],
            prompt_packet: 0,
            analysis: None,
        };
        let mut frame = BattleWindowFrame {
            huds: vec![],
            fence: None,
            primitives: vec![],
            menus: vec![menu],
            results: vec![],
            textures: vec![],
        };
        for selected in [0, 1] {
            frame.menus[0].selected_row = selected;
            let mut items = Vec::new();
            let mut diagnostics = Vec::new();
            draw(
                &mut items,
                &mut Vec::new(),
                &frame,
                &assets,
                DisplayMode::FourThree,
                &font,
                None,
                &mut diagnostics,
            )?;
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
            // Jack emits four glyphs; Ethereal Queen emits thirteen. Its
            // native word1 is spacing, not a rendered glyph.
            assert_eq!(items.len(), 17, "both original names must draw completely");
            assert!(items.iter().all(|item| item.texture.is_some()));
            assert!(
                items[..4]
                    .iter()
                    .all(|item| item.corners == [0x8064_7373; 4]),
                "party name keeps source template colour"
            );
            assert!(
                items[4..]
                    .iter()
                    .all(|item| item.corners == [target_colour; 4]),
                "target colour must reach every glyph even when disabled/selected elsewhere"
            );
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires original USA LYCORIS_GAME_PATH; actual combat HUD art, origins, and 1280x720 placement"]
    fn real_combat_numeric_hud_keeps_native_helper_lifetime_atlas_and_origins() -> io::Result<()> {
        use lycoris_engine::combat::{
            presentation::{BattlePafWindow, BattleVoltyDamage, BattleVoltyParameter},
            window_frame::BattleWindowTexture,
        };
        use lycoris_render::overlay::Placement;
        use std::{collections::BTreeMap, sync::Arc};
        let path = std::env::var_os("LYCORIS_GAME_PATH")
            .ok_or_else(|| invalid("LYCORIS_GAME_PATH required"))?;
        let source = lycoris_formats::source::open_source(
            std::path::Path::new(&path),
            lycoris_formats::source::DEFAULT_READ_LIMIT,
        )?;
        let archive = paf::read_archive(source.as_ref(), 4, 32 * 1024 * 1024)?
            .ok_or_else(|| invalid("battle PAF4 missing"))?;
        let member = |id| -> io::Result<Arc<paf::Paf>> {
            archive
                .member(id, &Default::default())?
                .map(Arc::new)
                .ok_or_else(|| invalid("combat numeric PAF missing"))
        };
        // BattleMain LoadEtc loads texture bank6/member1 into native slot18.
        let texture = Arc::new(lycoris_session_assets::item_window::read_texture_page(
            source.as_ref(),
            6,
            1,
        )?);
        let font = Font::load(source.as_ref(), GameBuild::Usa, &Default::default())?;
        let assets = TacticsDrawPage::load(source.as_ref(), GameBuild::Usa)?;
        let placement = Placement::draw_target([1280, 720])?;
        for (wide, display) in [
            (false, DisplayMode::FourThree),
            (true, DisplayMode::SixteenNine),
        ] {
            let alias = if wide {
                archive.kods()?.raw(0x10e, true)? as i16
            } else {
                0
            };
            assert_eq!(alias, if wide { -107 } else { 0 });
            let mut volty = BattleVoltyDamage::new_at_wide(
                BattleVoltyParameter::default(),
                member(0x10e)?,
                member(0x110)?,
                1.0,
                [alias, 0],
                wide,
            )?;
            let mut frame = BattleWindowFrame {
                huds: vec![],
                fence: None,
                primitives: vec![],
                menus: vec![],
                results: vec![],
                textures: vec![BattleWindowTexture {
                    slot: 0x18,
                    identity: 20,
                    image: texture.clone(),
                }],
            };
            let mut images = Vec::new();
            for tick in 0..20 {
                frame.primitives = vec![volty.frame()];
                let mut items = Vec::new();
                battle_window_draw::draw(&mut items, &mut images, &frame, display)?;
                assert!(
                    items.is_empty(),
                    "Volty Init/Refresh cannot invent glyphs before CountUp: wide={wide} tick={tick}"
                );
                volty.window.run(1.0);
            }
            volty.count_up(
                BattleVoltyParameter {
                    amount: 4321,
                    style: 2,
                },
                member(0x114)?,
                1.0,
            );
            for _ in 0..5 {
                volty.window.run(1.0);
            }
            frame.primitives = vec![volty.frame()];
            let mut items = Vec::new();
            battle_window_draw::draw(&mut items, &mut images, &frame, display)?;
            assert_eq!(
                items.len(),
                9,
                "four source digits, four shadows, one authored streak"
            );
            for (index, item) in items[..8].iter().enumerate() {
                let tex = item.texture.unwrap();
                let page = images.iter().find(|image| image.key == tex.key).unwrap();
                let digit = index % 4 + 1;
                assert_eq!(
                    tex.uv,
                    lycoris_render::sprites::page_uv(
                        [(digit * 40) as u16, 0],
                        [40, 64],
                        page.dimensions
                    )?,
                    "GetNumTexInfo +4 names digit V0; +6=200 names separator U"
                );
                assert!(
                    item.pixels(&placement).x0 > 0.0,
                    "native Volty digits stay inside the host frame"
                );
                if index >= 4 {
                    assert_eq!(item.corners, [0x808c_8c8c; 4]);
                }
            }
            // Test the independent dynamic combo consumer against the original
            // E8/EA/EB records. The engine's manager/alias regression separately
            // verifies this same source pose is what ordinary publication emits.
            let layout_alias = if wide {
                archive.kods()?.raw(0xe8, true)? as i16
            } else {
                0
            };
            let mut window = BattlePafWindow::from_sequence_at_wide(
                0xe8,
                member(0xe8)?,
                1.0,
                [layout_alias, 0],
                wide,
            );
            window.set_source_offset([0, 0]);
            assert!(window.play(0xea, member(if wide { 0xeb } else { 0xea })?, 1.0));
            frame.primitives.clear();
            for tick in 0..9 {
                let mut pool = window.pose().evaluate(0.0, [0; 2]);
                for primitive in &mut pool.primitives[..4] {
                    primitive.masked_word &= !0x8000_0000;
                    primitive.attribute_mask |= 0x8000_0000;
                }
                let authored = pool.primitives.clone();
                frame.menus = vec![TacticsMenuFrame {
                    panel: TacticsPanel::HitCounter,
                    pose: Arc::new(pool.snapshot()),
                    rows: vec![],
                    first_row: 0,
                    incoming_row: None,
                    selected_row: 0,
                    cursor_position: None,
                    cursor_cost: 0,
                    hit_count: 10,
                    party_gauge_widths: [None; 6],
                    character_mode: 0,
                    character_target: None,
                    shortcuts: [-1; 4],
                    descriptors: Arc::from([]),
                    native: Arc::from([]),
                    announce_id: 0,
                    announce_kind: 0,
                    selected_item: None,
                    selected_tactic: None,
                    text: BTreeMap::new(),
                    can_item: true,
                    can_tactics: true,
                    restricted_item: 0,
                    affordable_tactics: std::array::from_fn(|_| false),
                    learned_formations: [false; 15],
                    active_formation: 0,
                    can_formations: [false; 15],
                    prompt_packet: 0,
                    analysis: None,
                }];
                items.clear();
                let mut diagnostics = Vec::new();
                draw(
                    &mut items,
                    &mut images,
                    &frame,
                    &assets,
                    display,
                    &font,
                    None,
                    &mut diagnostics,
                )?;
                assert!(diagnostics.is_empty(), "{diagnostics:?}");
                assert_eq!(items.len(), 4);
                let horizontal = f64::from(display.overlay_horizontal_scale());
                for index in 0..4 {
                    let primitive = &authored[index];
                    let [x, y] = primitive.position.unwrap();
                    let [ox, oy] = primitive.origin.unwrap();
                    let [sx, sy] = primitive.scale.unwrap();
                    let expected = [
                        f64::from(i32::from(x) - (f32::from(ox) * sx) as i32) * horizontal,
                        f64::from(i32::from(y) - (f32::from(oy) * sy) as i32),
                        f64::from((40.0 * sx) as i32) * horizontal,
                        f64::from((64.0 * sy) as i32),
                    ];
                    assert_eq!(
                        items[index].rect,
                        expected,
                        "USA ReflectSpriteState origin: wide={wide} tick={tick} object={}",
                        index + 1
                    );
                }
                if tick == 8 {
                    let x = if wide { -352.0 } else { -245.0 };
                    assert_eq!(
                        items[2].rect,
                        [x * horizontal, -142.0, 40.0 * horizontal, 64.0]
                    );
                    assert_eq!(
                        items[3].rect,
                        [(x - 38.0) * horizontal, -142.0, 40.0 * horizontal, 64.0]
                    );
                    assert!(
                        items[3].pixels(&placement).x0 < items[2].pixels(&placement).x0,
                        "tens are left of ones, not overlapping at the same origin"
                    );
                    if wide {
                        let bounds = items[2].pixels(&placement);
                        // Native GS rounding gives x=-3799/16 and y=-1969/16
                        // in the 576x416 AA buffer, then host1280x720 scanout.
                        assert_eq!(bounds.x0, (288.0 - 3799.0 / 16.0) * 1280.0 / 576.0);
                        assert_eq!(bounds.y0, (208.0 - 1969.0 / 16.0) * 720.0 / 416.0);
                    }
                }
                window.run(1.0);
            }
        }
        Ok(())
    }
}
