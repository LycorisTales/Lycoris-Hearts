use crate::live_message::{GlyphRaster, MAX_TOKENS};
use crate::{
    camp_menu_draw::{self, CampMenuPage},
    item_window_draw::{CampCardPage, primitives, replay_paf_animation},
};
use lycoris_core::GameBuild;
use lycoris_engine::message::packet::MessagePacket;
use lycoris_engine::{message::window_link::LinkStage, world::game_mode::CampMenu};
use lycoris_formats::{font::Font, paf, source::AssetSource};
use lycoris_render::{
    overlay::{OverlayImage, OverlayItem},
    view,
};
use std::io;

pub struct LinkCampPage {
    members: std::collections::BTreeMap<u16, paf::Paf>,
    names: [Vec<u8>; 10],
    descriptions: [Vec<u8>; 10],
    labels: [Vec<u8>; 5],
}
impl LinkCampPage {
    pub fn load(source: &dyn AssetSource, build: GameBuild) -> io::Result<Self> {
        let archive = paf::read_archive(source, 5, crate::live_message::MAX_PAGE_BYTES)?
            .ok_or_else(|| io::Error::other("camp Link archive 5 absent"))?;
        let limits = paf::Limits::default();
        let mut members = std::collections::BTreeMap::new();
        for id in [
            6, 8, 524, 550, 552, 556, 558, 562, 564, 568, 570, 574, 578, 580, 582, 584, 586, 588,
            590, 592, 594, 596,
        ] {
            if let Some(member) = archive.member(id, &limits)? {
                members.insert(id as u16, member);
            }
        }
        let rmf = crate::camp_dynamic_draw::read_other_data_member(source, 1, 7)?;
        let mut names = Vec::with_capacity(10);
        for packet in 0..10u16 {
            let asset = lycoris_session_assets::message_asset_from_rmf(&rmf, packet, build)?
                .ok_or_else(|| {
                    io::Error::other(format!("camp Link name packet {packet} absent"))
                })?;
            names.push(asset.packet.to_vec());
        }
        let names = names
            .try_into()
            .map_err(|_| io::Error::other("camp Link requires ten names"))?;
        let detail_rmf = crate::camp_dynamic_draw::read_other_data_member(source, 1, 8)?;
        let mut descriptions = Vec::with_capacity(10);
        for packet in 0..10u16 {
            let asset = lycoris_session_assets::message_asset_from_rmf(&detail_rmf, packet, build)?
                .ok_or_else(|| {
                    io::Error::other(format!("camp Link description packet {packet} absent"))
                })?;
            // Keep the complete source RMF packet: descriptions may include
            // authored line, spacing, and style controls.
            descriptions.push(asset.packet.to_vec());
        }
        let descriptions = descriptions
            .try_into()
            .map_err(|_| io::Error::other("camp Link requires ten descriptions"))?;
        let camp_rmf = lycoris_session_assets::item_window::read_message_data(source, 5)?;
        let mut labels = Vec::with_capacity(5);
        for packet in 36..=40u16 {
            let asset = lycoris_session_assets::message_asset_from_rmf(&camp_rmf, packet, build)?
                .ok_or_else(|| {
                io::Error::other(format!("camp Link label packet {packet} absent"))
            })?;
            labels.push(asset.packet.to_vec());
        }
        let labels = labels
            .try_into()
            .map_err(|_| io::Error::other("camp Link requires five labels"))?;
        for id in [
            6, 8, 524, 550, 552, 556, 558, 562, 564, 568, 570, 574, 578, 580, 582, 584, 586, 588,
            590, 592, 594, 596,
        ] {
            if !members.contains_key(&id) {
                return Err(io::Error::other(format!("camp Link member {id} absent")));
            }
        }
        Ok(Self {
            members,
            names,
            descriptions,
            labels,
        })
    }
}

/// Draws the native Link plates and detail diagram from archive-5 PAF members.
/// Text comes from source RMF packets; transition clocks approximate native
/// animation and queue gates without claiming window-object timing parity.
pub fn draw(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &LinkCampPage,
    textures: &CampMenuPage,
    _cursor_page: Option<&CampCardPage>,
    menu: &CampMenu,
    presentation: Option<&lycoris_engine::world::camp_presentation::CampPresentation>,
    mode: view::DisplayMode,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    use lycoris_engine::world::game_mode::CampPage;

    let working = menu.page == CampPage::Link;
    if !menu.active
        || menu.settings_child_active()
        || !(working || (menu.page == CampPage::Top && menu.selection == 3))
    {
        return Ok(0);
    }
    let Some(link) = menu.link.as_ref() else {
        return Ok(0);
    };
    let before = items.len();
    let mut sequence = 0x19000;
    let mut plate = page.member(550)?.clone();
    replay_paf_animation(&mut plate, page.member(552)?, link.base_clock());
    camp_menu_draw::emit_source_member(
        items,
        images,
        textures,
        &plate,
        550,
        &mut sequence,
        50,
        [0, 0],
        mode,
        &[],
        &[],
        diagnostics,
    )?;
    let mut navi = page.member(556)?.clone();
    replay_paf_animation(&mut navi, page.member(558)?, link.base_clock());
    let navi_alias = [textures.alias(556, mode), 0];
    camp_menu_draw::emit_source_member(
        items,
        images,
        textures,
        &navi,
        556,
        &mut sequence,
        51,
        [0, 0],
        mode,
        &[],
        &[2, 11, 12, 13, 14],
        diagnostics,
    )?;

    // Navi Update sets the generic Link heading on object 3. Empty equipped
    // slots use generic packet 39; nonzero slots use OtherData1/member7.
    draw_packet(
        items,
        images,
        font,
        raster,
        &navi,
        2,
        navi_alias,
        &page.labels[0],
        0x4C49_4E4B_3000_0000,
        mode,
        false,
        &mut sequence,
        diagnostics,
    )?;
    for (slot, id) in link.equipped_ids.into_iter().enumerate() {
        let words = page.name(id).unwrap_or(&page.labels[3]);
        draw_packet(
            items,
            images,
            font,
            raster,
            &navi,
            11 + slot,
            navi_alias,
            words,
            0x4C49_4E4B_0000_0000 + (slot as u64 * 256) + u64::from(id),
            mode,
            true,
            &mut sequence,
            diagnostics,
        )?;
    }

    let ranking = matches!(link.stage, LinkStage::Rank | LinkStage::RankResult);
    let (view_id, view_ranks) = if ranking {
        (link.candidate_id, link.ranks)
    } else {
        (link.rank_view_id, link.rank_view_ranks)
    };
    let mut rank = page.member(562)?.clone();
    replay_paf_animation(&mut rank, page.member(564)?, link.base_clock());
    let rank_alias = [textures.alias(562, mode), 0];
    let mut rank_suppressed = vec![2, 24]; // Link name and packet 40
    rank_suppressed.extend(4..8); // four party name anchors
    camp_menu_draw::emit_source_member(
        items,
        images,
        textures,
        &rank,
        562,
        &mut sequence,
        52,
        [0, 0],
        mode,
        &[],
        &rank_suppressed,
        diagnostics,
    )?;

    if let Some(words) = page.name(view_id) {
        draw_packet(
            items,
            images,
            font,
            raster,
            &rank,
            2,
            rank_alias,
            words,
            0x4C49_4E4B_2000_0000 + u64::from(view_id),
            mode,
            true,
            &mut sequence,
            diagnostics,
        )?;
    }
    draw_packet(
        items,
        images,
        font,
        raster,
        &rank,
        24,
        rank_alias,
        &page.labels[4],
        0x4C49_4E4B_3400_0000,
        mode,
        false,
        &mut sequence,
        diagnostics,
    )?;
    if (1..=10).contains(&view_id)
        && let Some(presentation) = presentation
    {
        for (party_slot, rank_index) in view_ranks.into_iter().enumerate() {
            if !(0..4).contains(&rank_index) {
                continue;
            }
            let Some(card) = presentation.party.get(party_slot).and_then(Option::as_ref) else {
                continue;
            };
            let start = items.len();
            crate::camp_dynamic_draw::draw_words(
                items,
                images,
                font,
                raster,
                &rank,
                rank_index as usize + 4,
                rank_alias,
                &card.name_words,
                0x4C49_4E4B_4000_0000 + party_slot as u64,
                &mut sequence,
                diagnostics,
            )?;
            crate::camp_dynamic_draw::widen_native_primitive(
                &mut items[start..],
                mode,
                &rank,
                rank_index as usize + 4,
            );
        }
    }

    if let Some(id) = link.diagram_id
        && let Some(anchor) = primitives(&rank).get(3)
    {
        let member_id = 578 + (u16::from(id) - 1) * 2;
        let mut diagram = page.member(member_id)?.clone();
        replay_paf_animation(&mut diagram, page.member(574)?, link.diagram_clock());
        let first = items.len();
        camp_menu_draw::emit_source_member(
            items,
            images,
            textures,
            &diagram,
            member_id,
            &mut sequence,
            53,
            [
                anchor.position[0].saturating_add(rank_alias[0]),
                anchor.position[1],
            ],
            mode,
            &[],
            &[],
            diagnostics,
        )?;
        for item in &mut items[first..] {
            item.priority = u16::try_from(anchor.depth)
                .unwrap_or(997)
                .saturating_sub(item.priority);
        }
    }
    if matches!(link.stage, LinkStage::List | LinkStage::ListResult) {
        let base = 568;
        let mut member = page.member(base)?.clone();
        replay_paf_animation(&mut member, page.member(570)?, link.child_clock());
        let member_alias = [textures.alias(base, mode), 0];
        // These PAF primitives are native message-object anchors. Update
        // replaces their source placeholder quads with RMF text.
        let mut suppressed = vec![3, 25]; // heading and Remove
        suppressed.extend(15..25); // ten visible/hidden name anchors
        camp_menu_draw::emit_source_member(
            items,
            images,
            textures,
            &member,
            base,
            &mut sequence,
            54,
            [0, 0],
            mode,
            &[],
            &suppressed,
            diagnostics,
        )?;

        draw_packet(
            items,
            images,
            font,
            raster,
            &member,
            3,
            member_alias,
            &page.labels[1],
            0x4C49_4E4B_3100_0000,
            mode,
            false,
            &mut sequence,
            diagnostics,
        )?;
        let dim_start = items.len();
        draw_packet(
            items,
            images,
            font,
            raster,
            &member,
            25,
            member_alias,
            &page.labels[2],
            0x4C49_4E4B_3200_0000,
            mode,
            false,
            &mut sequence,
            diagnostics,
        )?;
        if link.list_equipped_id == 0 {
            for item in &mut items[dim_start..] {
                item.corners = [0x8028_2828; 4];
            }
        }
        for (row, id) in link.list_rows.iter().copied().enumerate() {
            if let Some(words) = page.name(id) {
                draw_packet(
                    items,
                    images,
                    font,
                    raster,
                    &member,
                    15 + row,
                    member_alias,
                    words,
                    0x4C49_4E4B_1000_0000 + u64::from(id),
                    mode,
                    false,
                    &mut sequence,
                    diagnostics,
                )?;
            }
        }
    }
    if let Some(id) = link.detail_id {
        let mut detail = page.member(524)?.clone();
        replay_paf_animation(&mut detail, page.member(6)?, link.detail_clock());
        let detail_alias = [textures.alias(524, mode), 0];
        camp_menu_draw::emit_source_member(
            items,
            images,
            textures,
            &detail,
            524,
            &mut sequence,
            54,
            [0, 0],
            mode,
            &[],
            &[2, 4],
            diagnostics,
        )?;
        if let Some(words) = page.name(id) {
            draw_packet(
                items,
                images,
                font,
                raster,
                &detail,
                2,
                detail_alias,
                words,
                0x4C49_4E4B_5000_0000 + u64::from(id),
                mode,
                false,
                &mut sequence,
                diagnostics,
            )?;
        }
        if let Some(bytes) = page.descriptions.get(usize::from(id - 1)) {
            draw_packet(
                items,
                images,
                font,
                raster,
                &detail,
                4,
                detail_alias,
                bytes,
                0x4C49_4E4B_5100_0000 + u64::from(id),
                mode,
                false,
                &mut sequence,
                diagnostics,
            )?;
        }
        // LinkDInfo::Run creates a separate diagram only after its nine-frame
        // entry animation and window queue settle. Diagram::Init uses the
        // one-based object 7 anchor and literal PAF574 entry animation.
        if link.detail_clock() >= 9.0 {
            if let Some(anchor) = primitives(&detail).get(6) {
                let member_id = 578 + (u16::from(id) - 1) * 2;
                let mut diagram = page.member(member_id)?.clone();
                replay_paf_animation(&mut diagram, page.member(574)?, link.detail_clock() - 9.0);
                let first = items.len();
                camp_menu_draw::emit_source_member(
                    items,
                    images,
                    textures,
                    &diagram,
                    member_id,
                    &mut sequence,
                    55,
                    [
                        anchor.position[0].saturating_add(detail_alias[0]),
                        anchor.position[1],
                    ],
                    mode,
                    &[],
                    &[],
                    diagnostics,
                )?;
                for item in &mut items[first..] {
                    item.priority = u16::try_from(anchor.depth)
                        .unwrap_or(995)
                        .saturating_sub(item.priority);
                }
            }
        }
    }
    diagnostics.push(format!("[overlay.camp-link-source] PAF archive5 550+552, 556+558, child {:?}, detail {:?}; {} source quads", link.stage, link.detail_id, items.len()-before));
    Ok(items.len() - before)
}

fn draw_packet(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    plate: &paf::Paf,
    index: usize,
    anchor: [i16; 2],
    bytes: &[u8],
    key: u64,
    mode: view::DisplayMode,
    center: bool,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<usize> {
    let Some(primitive) = primitives(plate).get(index).copied() else {
        return Ok(0);
    };
    let start = items.len();
    let style = crate::item_window_draw::camp_text_style(primitive.scale);
    let packet = MessagePacket::parse(index, bytes, style, MAX_TOKENS)?;
    let laid = packet.simple_page_with_style(
        [0, 0],
        style,
        &lycoris_engine::message::layout::SpacingTable::new(font),
    );

    let center_shift = if center {
        lycoris_engine::message::camp_windows::change_center_shift(
            &laid,
            lycoris_engine::message::camp_windows::MSG_ALIGN_OFFSET_X,
            f32::from(primitive.size[0]) * primitive.scale[0],
        )
    } else {
        0
    };
    let drawn = crate::camp_dynamic_draw::draw_laid(
        items,
        images,
        font,
        raster,
        plate,
        index,
        anchor,
        laid,
        key,
        sequence,
        diagnostics,
    )?;
    // Each Link message anchor carries bit27, so its glyphs take the same
    // wide squeeze as the plate primitives around them.
    if center_shift != 0 {
        for glyph in &mut items[start..] {
            glyph.rect[0] += f64::from(center_shift);
        }
    }
    crate::camp_dynamic_draw::widen_native_primitive(&mut items[start..], mode, plate, index);
    Ok(drawn)
}

impl LinkCampPage {
    fn name(&self, id: u8) -> Option<&[u8]> {
        self.names
            .get(usize::from(id.checked_sub(1)?))
            .map(Vec::as_slice)
    }

    fn member(&self, id: u16) -> io::Result<&paf::Paf> {
        self.members
            .get(&id)
            .ok_or_else(|| io::Error::other(format!("camp Link PAF member {id} absent")))
    }
}

#[cfg(test)]
#[path = "../tests/unit/link_camp_draw/tests.rs"]
mod tests;
