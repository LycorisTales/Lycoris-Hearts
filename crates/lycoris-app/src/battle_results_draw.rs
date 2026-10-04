//! Native step2_01 Results objects over their published PAF primitive pools.
//! Every message and icon page is admitted before Run; composition performs
//! only bounded, in-memory reads of those source snapshots.
use crate::{
    battle_window_draw, camp_dynamic_draw, item_window_draw,
    live_message::{GlyphRaster, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_TOKENS},
};
use lycoris_core::{GameBuild, sha256::Sha256};
use lycoris_engine::{
    combat::{
        results_presentation::{
            RESULTS_NATIVE_BASE, ResultDraw, ResultDrawValue, ResultsMenuFrame, ResultsPanel,
        },
        window_frame::BattleWindowFrame,
    },
    message::{
        MessagePacket,
        layout::{LaidPage, SpacingTable},
    },
};
use lycoris_formats::{
    font::{Font, TilePage},
    paf,
    source::AssetSource,
};
use lycoris_render::{
    overlay::{self, OverlayImage, OverlayItem, TextureKey, TextureRef},
    paf_draw, sprites,
    view::DisplayMode,
};
use lycoris_session_assets::item_window::{
    FaceIcons, ItemDescriptions, ItemIcons, ItemNameWords, read_icon_page,
};
use std::{collections::BTreeMap, io, sync::Arc};

const FIRST_KEY: u64 = 0xb403_0000_0000_0000;

pub(crate) struct ResultsDrawPage {
    build: GameBuild,
    item_names: ItemNameWords,
    descriptions: ItemDescriptions,
    faces: FaceIcons,
    icons: ItemIcons,
    icon_page: paf::TexturePageImage,
    icon_revision: u64,
}
impl ResultsDrawPage {
    pub(crate) fn load(source: &dyn AssetSource, build: GameBuild) -> io::Result<Self> {
        let icon_page = read_icon_page(source)?;
        let mut digest = Sha256::new();
        digest.update(icon_page.bytes());
        let icon_revision = u64::from_le_bytes(digest.finish()[..8].try_into().unwrap());
        Ok(Self {
            build,
            item_names: ItemNameWords::load(source, build)?,
            descriptions: ItemDescriptions::load(source, build)?,
            faces: FaceIcons::load(source)?,
            icons: ItemIcons::load(source)?,
            icon_page,
            icon_revision,
        })
    }
}
fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

struct TextRun {
    page: LaidPage,
    local: Option<Arc<TilePage>>,
}
impl TextRun {
    fn width(&self) -> i32 {
        self.page.extent[0]
    }
}
struct Draw<'a, 'r> {
    items: &'a mut Vec<OverlayItem>,
    images: &'a mut Vec<OverlayImage>,
    frame: &'a BattleWindowFrame,
    source: &'a ResultsDrawPage,
    display: DisplayMode,
    font: &'a Font,
    raster: Option<&'a GlyphRaster<'r>>,
    diagnostics: &'a mut Vec<String>,
    sequence: u32,
    menu_index: usize,
}
impl Draw<'_, '_> {
    fn text(
        &self,
        menu: &ResultsMenuFrame,
        draw: &ResultDraw,
        p: &paf::Primitive,
    ) -> io::Result<Option<TextRun>> {
        let style = item_window_draw::camp_text_style(p.scale.unwrap_or([1.0; 2]));
        let metrics = SpacingTable::new(self.font);
        let (mut laid, local, description) =
            match &draw.value {
                ResultDrawValue::Packet { source, packet, .. } => {
                    let bytes = menu.text.get(source).ok_or_else(|| {
                        invalid(format!("Results text source {source:#x} absent"))
                    })?;
                    let message = lycoris_session_assets::message_asset_from_rmf(
                        bytes,
                        *packet,
                        self.source.build,
                    )?
                    .ok_or_else(|| {
                        invalid(format!("Results text {source:#x} packet {packet} absent"))
                    })?;
                    let parsed = MessagePacket::parse(0, &message.packet, style, MAX_TOKENS)?;
                    (
                        parsed.simple_page_with_style([0; 2], style, &metrics),
                        message.local_tiles,
                        false,
                    )
                }
                ResultDrawValue::Words(words) => {
                    let words: Vec<_> = words.iter().copied().take_while(|w| *w != 0).collect();
                    (
                        item_window_draw::lay_words(&words, style, &metrics)?,
                        None,
                        false,
                    )
                }
                ResultDrawValue::Item { number } => {
                    let words = self.source.item_names.words(*number);
                    if words.is_empty() {
                        return Err(invalid(format!("Results item {number} name absent")));
                    }
                    (
                        item_window_draw::lay_words(&words, style, &metrics)?,
                        None,
                        false,
                    )
                }
                ResultDrawValue::Description { number } => {
                    let bytes = self.source.descriptions.packet(*number).ok_or_else(|| {
                        invalid(format!("Results item {number} description absent"))
                    })?;
                    let parsed = MessagePacket::parse(0, bytes, style, MAX_TOKENS)?;
                    (
                        parsed.simple_page_with_style([0; 2], style, &metrics),
                        self.source.descriptions.local_tiles_arc(),
                        true,
                    )
                }
                _ => return Ok(None),
            };
        if description {
            lycoris_engine::message::camp_windows::change_lines_pitch(&mut laid, 28);
        }
        Ok(Some(TextRun { page: laid, local }))
    }
    fn icon_page(&mut self, palette: u8) -> io::Result<paf_draw::PageRef> {
        let binding = paf::PageBinding {
            psm: self.source.icon_page.image(MAX_PAGE_BYTES)?.psm as u8,
            tcc: 1,
            tfx: 0,
            four_bit: true,
            clut_block: 0,
            csa: palette,
            nibble: None,
        };
        let key = TextureKey {
            id: FIRST_KEY | 0x0080_0000 | u64::from(palette),
            revision: self.source.icon_revision,
        };
        let dimensions = if let Some(image) = self.images.iter().find(|image| image.key == key) {
            image.dimensions
        } else {
            let rgba = self.source.icon_page.rgba(
                &binding,
                MAX_PAGE_BYTES,
                MAX_PAGE_TEXELS,
                MAX_PAGE_BYTES,
            )?;
            let dimensions = rgba.dimensions;
            self.images.push(OverlayImage::new(key, &rgba)?);
            dimensions
        };
        Ok(paf_draw::PageRef { key, dimensions })
    }
    fn sprite(
        &mut self,
        pose: &paf::Paf,
        index: usize,
        over: paf_draw::PrimitiveOverride,
    ) -> io::Result<()> {
        let pool = pose.evaluate(0.0, [0; 2]);
        let primitive = pool
            .primitives
            .get(index)
            .ok_or_else(|| invalid("Results sprite object absent"))?;
        if primitive.hidden(0) {
            return Ok(());
        }
        let mut overrides = vec![
            paf_draw::PrimitiveOverride {
                hide: true,
                ..Default::default()
            };
            pool.primitives.len()
        ];
        overrides[index] = over;
        let draw = paf_draw::SequenceDraw {
            paf: pose,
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
            pose,
            index,
        );
        Ok(())
    }
    fn number(
        &mut self,
        pose: &paf::Paf,
        index: usize,
        value: i32,
        digits: u8,
        colour: Option<u32>,
    ) -> io::Result<()> {
        let pool = pose.evaluate(0.0, [0; 2]);
        let primitive = pool
            .primitives
            .get(index)
            .ok_or_else(|| invalid("Results number object absent"))?;
        if primitive.hidden(0) {
            return Ok(());
        }
        let scale = primitive.scale.unwrap_or([1.0; 2]);
        let position = primitive.position.unwrap_or([0; 2]);
        // CCampStyleBtlWindowManagerBase::GetNumTexInfo3F0860: the
        // signed CCampNumberObject SetNumber uses the native small strip.
        let binding = paf::TexturePage::from_word(0x0041_2c18).binding(paf::PSMT8H);
        let page =
            battle_window_draw::page(self.images, self.frame, 0x18, binding).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("number object {}: {error}", index + 1),
                )
            })?;
        let strip = lycoris_engine::message::camp_windows::number_digits(
            i64::from(value),
            digits,
            scale[0],
        );
        let start = self.items.len();
        for digit in strip.into_iter().filter(|digit| !digit.hidden) {
            let uv = sprites::page_uv([digit.u, 224], [20, 32], page.dimensions)?;
            let at = [position[0].wrapping_add(digit.x as i16), position[1]];
            let rect = sprites::plane_sprite(at, [0; 2], [20, 32], scale).rect;
            let mut item = overlay::plane_quad(
                rect,
                colour.map_or_else(
                    || primitive.colours.unwrap_or([0x8080_8080; 4]),
                    |colour| [colour; 4],
                ),
                Some(TextureRef { key: page.key, uv }),
                primitive.depth.unwrap_or(995) as u16,
                self.sequence,
            );
            item.alpha = overlay::fade_alpha();
            item.blend = lycoris_render::blend::BlendMode::Alpha;
            self.items.push(item);
            self.sequence = self.sequence.saturating_add(1);
        }
        camp_dynamic_draw::widen_native_primitive(
            &mut self.items[start..],
            self.display,
            pose,
            index,
        );
        Ok(())
    }
    fn menu(&mut self, menu: &ResultsMenuFrame) -> io::Result<()> {
        let mut pool = menu.pose.evaluate(0.0, [0; 2]);
        if menu.panel == ResultsPanel::Cursor {
            let Some(at) = menu.cursor_position else {
                return Ok(());
            };
            for primitive in &mut pool.primitives {
                if let Some(position) = primitive.position.as_mut() {
                    position[0] = position[0].wrapping_add(at[0]);
                    position[1] = position[1].wrapping_add(at[1]);
                }
            }
        }
        let descriptors = descriptor_objects(menu)?;
        let mut text = BTreeMap::new();
        for draw in &menu.draws {
            let index = usize::from(draw.object)
                .checked_sub(1)
                .ok_or_else(|| invalid("Results draw object zero"))?;
            let primitive = pool.primitives.get(index).ok_or_else(|| {
                invalid(format!(
                    "Results {:?} lacks object {}",
                    menu.panel, draw.object
                ))
            })?;
            if let Some(run) = self.text(menu, draw, primitive)? {
                text.insert(index, run);
            }
        }
        // InitTextPos3FC190/3FC4D0 and3FBD70/3FB8F0 place one combined
        // row. Caption precedes the name; techniques additionally put their
        // weapon icon first. Widths are actual native font/message widths.
        let row: &[usize] = match menu.panel {
            ResultsPanel::Link | ResultsPanel::Skill => &[2, 1],
            ResultsPanel::Technique => &[3, 2, 1],
            ResultsPanel::Volty => &[4, 3, 2],
            _ => &[],
        };
        if !row.is_empty() {
            let widths = row
                .iter()
                .map(|index| {
                    text.get(index).map_or_else(
                        || {
                            primitive_width(
                                pool.primitives
                                    .get(*index)
                                    .ok_or_else(|| invalid("Results learned icon absent"))?,
                            )
                        },
                        |text| Ok(text.width()),
                    )
                })
                .collect::<io::Result<Vec<_>>>()?;
            centre_row(&mut pool.primitives, row, &widths)?;
        }
        let pose = pool.snapshot();
        let primitives = pose.evaluate(0.0, [0; 2]).primitives;
        for (index, primitive) in primitives.iter().enumerate() {
            if primitive.hidden(0)
                || item_icon_object(menu.panel, index)
                || menu
                    .draws
                    .iter()
                    .any(|draw| usize::from(draw.object) == index + 1)
            {
                continue;
            }
            // Setup creates font, number, cursor-line and gauge owners from
            // these descriptors. Empty owner objects do not draw their PAF
            // template as a generic sprite.
            if descriptors
                .get(&index)
                .is_some_and(|kind| *kind & 0x7f >= 4)
            {
                continue;
            }
            let page = if primitive.textured(0) {
                let word = primitive
                    .page()
                    .ok_or_else(|| invalid("Results source sprite page absent"))?;
                Some(
                    battle_window_draw::page(
                        self.images,
                        self.frame,
                        word.texture_slot(0, 0x18),
                        word.binding(paf::PSMT8H),
                    )
                    .map_err(|error| {
                        io::Error::new(
                            error.kind(),
                            format!(
                                "sprite object {} page {:#010x}: {error}",
                                index + 1,
                                primitive.texture_page.unwrap()
                            ),
                        )
                    })?,
                )
            } else {
                None
            };
            self.sprite(
                &pose,
                index,
                paf_draw::PrimitiveOverride {
                    page,
                    ..Default::default()
                },
            )?;
        }
        for draw in &menu.draws {
            let index = usize::from(draw.object) - 1;
            let primitive = &primitives[index];
            if primitive.hidden(0) {
                continue;
            }
            if let Some(run) = text.remove(&index) {
                let start = self.items.len();
                camp_dynamic_draw::draw_laid_with_local(
                    self.items,
                    self.images,
                    self.font,
                    run.local.as_deref(),
                    self.raster,
                    &pose,
                    index,
                    [0; 2],
                    run.page,
                    text_atlas_key(self.menu_index, draw.object)?,
                    draw.colour,
                    item_window_draw::camp_text_bank(),
                    &mut self.sequence,
                    self.diagnostics,
                )?;
                camp_dynamic_draw::widen_native_primitive(
                    &mut self.items[start..],
                    self.display,
                    &pose,
                    index,
                );
                continue;
            }
            match &draw.value {
                ResultDrawValue::Number { value, digits } => {
                    self.number(&pose, index, *value, *digits, draw.colour)?
                }
                ResultDrawValue::Health { value, maximum } => {
                    let [width, height] = primitive
                        .size
                        .ok_or_else(|| invalid("Results gauge source size absent"))?;
                    let Some(width) =
                        battle_window_draw::gauge_width(width, *value as u32, *maximum as u32)?
                    else {
                        continue;
                    };
                    let page = if primitive.textured(0) {
                        let word = primitive
                            .page()
                            .ok_or_else(|| invalid("Results gauge page absent"))?;
                        Some(battle_window_draw::page(
                            self.images,
                            self.frame,
                            word.texture_slot(0, 0x18),
                            word.binding(paf::PSMT8H),
                        )?)
                    } else {
                        None
                    };
                    self.sprite(
                        &pose,
                        index,
                        paf_draw::PrimitiveOverride {
                            page,
                            size: Some([width, height]),
                            ..Default::default()
                        },
                    )?;
                }
                ResultDrawValue::ItemIcon { number } => {
                    let icon = self.source.icons.icon(*number).ok_or_else(|| {
                        invalid(format!("Results item {number} icon record absent"))
                    })?;
                    let page = self.icon_page(icon.palette)?;
                    let mut icon_pool = pose.evaluate(0.0, [0; 2]);
                    icon_pool.primitives[index].source_uv = Some(icon.source_uv);
                    icon_pool.primitives[index].size = Some(icon.size);
                    self.sprite(
                        &icon_pool.snapshot(),
                        index,
                        paf_draw::PrimitiveOverride {
                            page: Some(page),
                            corner_colours: draw.colour.map(|colour| [colour; 4]),
                            ..Default::default()
                        },
                    )?;
                }
                ResultDrawValue::Weapon(tile) => {
                    let page = self.icon_page(0)?;
                    let mut icon_pool = pose.evaluate(0.0, [0; 2]);
                    icon_pool.primitives[index].source_uv =
                        Some([u16::from(*tile & 15) * 32, u16::from(*tile >> 4) * 32]);
                    self.sprite(
                        &icon_pool.snapshot(),
                        index,
                        paf_draw::PrimitiveOverride {
                            page: Some(page),
                            ..Default::default()
                        },
                    )?;
                }
                ResultDrawValue::Face { character, variant } => {
                    if self.source.faces.icon(*character, *variant)?.is_none() {
                        return Err(invalid(format!(
                            "Results face {character}/{variant} absent"
                        )));
                    }
                    let start = self.items.len();
                    camp_dynamic_draw::draw_face_icon(
                        self.items,
                        self.images,
                        &self.source.faces,
                        &pose,
                        index,
                        [0; 2],
                        *character,
                        *variant,
                        &mut self.sequence,
                        self.diagnostics,
                    )?;
                    camp_dynamic_draw::widen_native_primitive(
                        &mut self.items[start..],
                        self.display,
                        &pose,
                        index,
                    );
                }
                _ => return Err(invalid("Results text owner was not laid")),
            }
        }
        Ok(())
    }
}

fn descriptor_objects(menu: &ResultsMenuFrame) -> io::Result<BTreeMap<usize, u8>> {
    let Some(address) = menu.panel.descriptor_address() else {
        return Ok(BTreeMap::new());
    };
    let offset = address
        .checked_sub(RESULTS_NATIVE_BASE)
        .ok_or_else(|| invalid("Results descriptor precedes source"))? as usize;
    let bytes = menu
        .native
        .get(offset..)
        .ok_or_else(|| invalid("Results descriptor exceeds source"))?;
    let mut result = BTreeMap::new();
    for row in bytes.chunks_exact(2) {
        if row[0] == 0 {
            return Ok(result);
        }
        let index = usize::from(row[0]) - 1;
        if index >= usize::from(menu.pose.primitive_count) {
            return Err(invalid("Results descriptor object exceeds source PAF"));
        }
        result.insert(index, row[1]);
    }
    Err(invalid("Results descriptor has no bounded terminator"))
}
fn primitive_width(p: &paf::Primitive) -> io::Result<i32> {
    let width = f32::from(
        p.size
            .ok_or_else(|| invalid("Results row source width absent"))?[0],
    ) * p.scale.unwrap_or([1.0; 2])[0];
    if !width.is_finite() || !(0.0..2_147_483_648.0).contains(&width) {
        return Err(invalid("Results row width exceeds native conversion"));
    }
    Ok(width as i32)
}
fn centre_row(primitives: &mut [paf::Primitive], row: &[usize], widths: &[i32]) -> io::Result<()> {
    let base = primitives
        .first()
        .ok_or_else(|| invalid("Results learned row marker absent"))?;
    let position = base
        .position
        .ok_or_else(|| invalid("Results learned row position absent"))?;
    let total = widths
        .iter()
        .try_fold(0i32, |sum, width| sum.checked_add(*width))
        .ok_or_else(|| invalid("Results learned row width overflows"))?;
    let mut x = f32::from(position[0]) + (primitive_width(base)? as f32 - total as f32) / 2.0;
    for (index, width) in row.iter().zip(widths) {
        if !x.is_finite() || !(-2_147_483_648.0..2_147_483_648.0).contains(&x) {
            return Err(invalid(
                "Results learned row coordinate exceeds native conversion",
            ));
        }
        let p = primitives
            .get_mut(*index)
            .ok_or_else(|| invalid("Results learned row object absent"))?;
        let at = p
            .position
            .as_mut()
            .ok_or_else(|| invalid("Results learned row object position absent"))?;
        at[0] = (x as i32) as i16;
        x += *width as f32;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    frame: &BattleWindowFrame,
    menus: &[ResultsMenuFrame],
    source: &ResultsDrawPage,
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
    for (index, menu) in menus.iter().enumerate() {
        draw.menu_index = index;
        draw.menu(menu).map_err(|error| {
            io::Error::new(error.kind(), format!("Results {:?}: {error}", menu.panel))
        })?;
    }
    Ok(())
}

fn text_atlas_key(menu_index: usize, object: u16) -> io::Result<u64> {
    if menu_index >= 0x1_0000 || object >= 0x100 {
        return Err(invalid(
            "Results text atlas allocation exceeds its namespace",
        ));
    }
    // A text object may span several page/bank atlases. Reserve 256 IDs for
    // each object, and keep simultaneous retained exits separate from the
    // new child even when both have the same ResultsPanel identity.
    Ok(FIRST_KEY | 0x0100_0000_0000 | ((menu_index as u64) << 24) | (u64::from(object) << 8))
}

fn item_icon_object(panel: ResultsPanel, index: usize) -> bool {
    // CGetItemList::Update3F8AE0 and the two selection lists populate these
    // borrowed sprite objects through SetItemWithIcon. Unpopulated rows have
    // no item artwork; their PAF page word is a template, not an icon binding.
    match panel {
        ResultsPanel::Items | ResultsPanel::Discard => (1..=6).contains(&index),
        ResultsPanel::Inventory => (1..=9).contains(&index),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn text_objects_and_retained_children_have_separate_atlas_ranges() {
        let first = text_atlas_key(0, 3).unwrap();
        assert_eq!(text_atlas_key(0, 4).unwrap() - first, 256);
        assert_ne!(text_atlas_key(1, 3).unwrap(), first);
        assert!((0..256).all(|page| first + page < text_atlas_key(0, 4).unwrap()));
        assert!(text_atlas_key(0x1_0000, 3).is_err());
    }
    #[test]
    fn learned_caption_and_name_use_native_combined_row_float_truncation() {
        let mut primitives = vec![
            paf::Primitive {
                position: Some([-11, 8]),
                size: Some([101, 20]),
                scale: Some([1.0; 2]),
                ..Default::default()
            };
            5
        ];
        centre_row(&mut primitives, &[3, 2, 1], &[32, 21, 19]).unwrap();
        assert_eq!(primitives[3].position, Some([3, 8]));
        assert_eq!(primitives[2].position, Some([35, 8]));
        assert_eq!(primitives[1].position, Some([56, 8]));
        assert_eq!(primitives[0].position, Some([-11, 8]));
        assert!(centre_row(&mut primitives, &[8], &[32]).is_err());
        primitives[0].scale = Some([f32::NAN, 1.0]);
        assert!(centre_row(&mut primitives, &[1], &[32]).is_err());
    }
    #[test]
    fn descriptor_reads_are_bounded_by_native_blob_and_actual_primitive_count() {
        let mut native = vec![0; 0x200];
        let at = (0x401580 - RESULTS_NATIVE_BASE) as usize;
        native[at..at + 6].copy_from_slice(&[3, 4, 4, 5, 0, 0]);
        let mut menu = ResultsMenuFrame {
            panel: ResultsPanel::Experience,
            pose: Arc::new(paf::Paf {
                offset: 0,
                attribute: 0,
                unknown: 0,
                duration: 0,
                primitive_count: 4,
                last_block_words: 0,
                blocks: Vec::new(),
                end: 0,
            }),
            draws: Vec::new(),
            native: Arc::from(native),
            text: BTreeMap::new(),
            cursor_position: None,
        };
        assert_eq!(
            descriptor_objects(&menu).unwrap(),
            BTreeMap::from([(2, 4), (3, 5)])
        );
        menu.pose = Arc::new(paf::Paf {
            primitive_count: 3,
            ..(*menu.pose).clone()
        });
        assert!(descriptor_objects(&menu).is_err());
        menu.native = Arc::from(vec![1; 0x200]);
        assert!(descriptor_objects(&menu).is_err());
    }
}

#[cfg(test)]
#[path = "../tests/unit/battle_results_draw/source_tests.rs"]
mod source_tests;
