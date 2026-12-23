//! Mod feature `kh2-combo`: the camp's Abilities screen, drawn with the
//! technique list window (PAF5 member 180 with entry 182 and exit 184) and
//! the simple info window (200 with entry 202 and exit 204), and the mod's
//! text in the game font. The Customize screen uses the same list window.
use super::*;
use crate::item_window_draw::CardPrimitive;
use lycoris_engine::message::layout::PageStyle;
use lycoris_engine::{
    combat::kh2_shortcuts::Shortcuts,
    world::{
        camp_abilities::{ABILITY_ENTRY_FRAMES, ABILITY_VISIBLE_ROWS, CampAbilities},
        camp_customize::CampCustomize,
    },
};

/// The technique list's grey for rows that are off.
const DIM: u32 = 0x8028_2828;
/// The Square and the Circle and Cross button glyphs.
const SQUARE_GLYPH: u16 = 0xC012;
const CIRCLE_GLYPH: u16 = 0xC010;
const CROSS_GLYPH: u16 = 0xC011;
const TRIANGLE_GLYPH: u16 = 0xC013;

/// One line of the mod's text as a camp message packet in the game font's
/// glyphs. `{square}`, `{circle}`, `{triangle}` and `{cross}` are those
/// buttons and `{jump}` the cancel button; dashes and apostrophes draw as
/// the font's own ([`font_byte`]), and a marker or character the font has
/// no glyph for is left out.
pub(crate) fn kh2_packet(font: &Font, text: &str) -> Vec<u8> {
    let cancel = if lycoris_engine::pad::cancel_button() == lycoris_engine::pad::CROSS {
        CROSS_GLYPH
    } else {
        CIRCLE_GLYPH
    };
    let mut words = Vec::new();
    let mut glyphs = 0u32;
    let mut rest = text;
    while let Some(character) = rest.chars().next() {
        if character == '{'
            && let Some(end) = rest.find('}')
        {
            let glyph = match &rest[1..end] {
                "square" => Some(SQUARE_GLYPH),
                "circle" => Some(CIRCLE_GLYPH),
                "triangle" => Some(TRIANGLE_GLYPH),
                "cross" => Some(CROSS_GLYPH),
                "jump" => Some(cancel),
                _ => None,
            };
            if let Some(glyph) = glyph {
                words.push(glyph);
                glyphs += 1;
            }
            rest = &rest[end + 1..];
            continue;
        }
        if let Some(after) = rest.strip_prefix("\\n") {
            words.push(0x000A);
            rest = after;
            continue;
        }
        match character {
            '\n' => words.push(0x000A),
            ' ' => words.push(0x0001),
            _ => {
                if let Some(word) = font_byte(character)
                    .and_then(|byte| crate::settings_draw::source_word(font, byte))
                {
                    words.push(word);
                    glyphs += 1;
                }
            }
        }
        rest = &rest[character.len_utf8()..];
    }
    let mut packet = Vec::with_capacity(10 + 2 * words.len());
    packet.extend_from_slice(&glyphs.to_le_bytes());
    packet.extend_from_slice(&0u32.to_le_bytes());
    for word in words {
        packet.extend_from_slice(&word.to_le_bytes());
    }
    packet.extend_from_slice(&[0, 0]);
    packet.resize(packet.len().next_multiple_of(4), 0);
    packet
}

/// The font's character for `character`: printable ASCII as it is, dashes
/// as the hyphen and the acute or curly apostrophes as the apostrophe.
fn font_byte(character: char) -> Option<u8> {
    match character {
        '\u{2013}' | '\u{2014}' => Some(b'-'),
        '\u{00B4}' | '\u{2018}' | '\u{2019}' | '\u{201B}' => Some(b'\''),
        _ if character.is_ascii_graphic() => Some(character as u8),
        _ => None,
    }
}

/// A texture key part for one packet's glyph atlas, distinct per text.
fn kh2_packet_key(packet: &[u8]) -> u64 {
    let hash = packet.iter().fold(0x811C_9DC5u32, |hash, byte| {
        (hash ^ u32::from(*byte)).wrapping_mul(0x0100_0193)
    });
    u64::from(hash & 0xF_FFFF) << 4
}

/// How a line of text keeps inside its space.
#[derive(Clone, Copy)]
enum Fit {
    /// As laid out.
    Free,
    /// Squeezed across to at most this width.
    Squeeze(i32),
    /// Broken into lines at spaces, each at most this width.
    Wrap(i32),
}

/// The widest line of `text` laid out in `style`.
fn laid_width(font: &Font, text: &str, style: PageStyle) -> io::Result<i32> {
    let packet = kh2_packet(font, text);
    let parsed = MessagePacket::parse(0, &packet, style, MAX_TOKENS)?;
    let laid = parsed.simple_page_with_style([0, 0], style, &SpacingTable::new(font));
    Ok(laid.lines.iter().map(|line| line.width).max().unwrap_or(0))
}

/// `text` broken at spaces so no line is wider than `width`; the text's own
/// breaks are spaces too.
fn wrapped(font: &Font, text: &str, style: PageStyle, width: i32) -> io::Result<String> {
    let flat = text.replace("\\n", " ").replace('\n', " ");
    let mut lines: Vec<String> = Vec::new();
    for word in flat.split_whitespace() {
        let joined = lines.last().map(|line| format!("{line} {word}"));
        match joined {
            Some(joined) if laid_width(font, &joined, style)? <= width => {
                *lines.last_mut().expect("a line") = joined;
            }
            _ => lines.push(word.to_owned()),
        }
    }
    Ok(lines.join("\n"))
}

#[allow(clippy::too_many_arguments)]
fn draw_text(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    plate: &paf::Paf,
    index: usize,
    text: Option<String>,
    pitch: Option<i32>,
    fit: Fit,
    anchor: [i16; 2],
    mode: DisplayMode,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    let Some(text) = text else {
        return Ok(());
    };
    let Some(primitive) = primitives(plate).get(index).copied() else {
        return Ok(());
    };
    let mut style = camp_text_style(primitive.scale);
    let text = match fit {
        Fit::Wrap(width) => wrapped(font, &text, style, width)?,
        Fit::Squeeze(width) => {
            let natural = laid_width(font, &text, style)?;
            if natural > width && natural > 0 {
                let squeeze = width as f32 / natural as f32;
                style = camp_text_style([primitive.scale[0] * squeeze, primitive.scale[1]]);
            }
            text
        }
        Fit::Free => text,
    };
    let packet = kh2_packet(font, &text);
    let parsed = MessagePacket::parse(0, &packet, style, MAX_TOKENS)?;
    let mut laid = parsed.simple_page_with_style([0, 0], style, &SpacingTable::new(font));
    if let Some(pitch) = pitch {
        lycoris_engine::message::camp_windows::change_lines_pitch(&mut laid, pitch);
    }
    let start = items.len();
    camp_dynamic_draw::draw_laid_with_buttons(
        items,
        images,
        font,
        raster,
        plate,
        index,
        anchor,
        laid,
        FIRST_KEY + 0x0A00_0000 + kh2_packet_key(&packet),
        crate::item_window_draw::camp_text_bank(),
        sequence,
        diagnostics,
    )?;
    camp_dynamic_draw::widen_native_primitive(&mut items[start..], mode, plate, index);
    Ok(())
}

/// A row's name keeps clear of its cost: it may run up to the cost anchor,
/// less a small gap.
fn name_fit(prims: &[CardPrimitive], name: usize, cost: usize) -> Fit {
    match (prims.get(name), prims.get(cost)) {
        (Some(name), Some(cost)) if cost.position[0] > name.position[0] => {
            Fit::Squeeze(i32::from(cost.position[0]) - i32::from(name.position[0]) - NAME_GAP)
        }
        _ => Fit::Free,
    }
}

/// The description runs from its text object to the window art's right
/// edge, less the same margin it has on the left.
fn info_fit(plate: &paf::Paf, text: usize) -> Fit {
    let prims = primitives(plate);
    let Some(start) = prims.get(text).map(|p| i32::from(p.position[0])) else {
        return Fit::Free;
    };
    // Object 0 is the window's plate.
    let Some(plate) = prims.first() else {
        return Fit::Free;
    };
    let left = i32::from(plate.position[0]);
    let right = left + (f32::from(plate.size[0]) * plate.scale[0]) as i32;
    if right <= start {
        return Fit::Free;
    }
    let margin = (start - left).max(0);
    Fit::Wrap(right - start - margin)
}

/// The title row's spacing: after the heading, and around the change icons
/// (each as wide as the Commands window's icon anchors).
const TITLE_GAP: i32 = 8;
const ICON_GAP: i32 = 8;
const CHANGE_ICON_WIDTH: i32 = 32;

/// Space kept between a row's name and its cost.
const NAME_GAP: i32 = 8;

/// The text key of a row's name or description: a growth ability's at its
/// shown level.
fn text_key(screen: &CampAbilities, row: u8, part: &str) -> Option<String> {
    let (ability, _) = screen.row_ability(row)?;
    Some(if ability.growth() {
        format!("{}_{part}_{}", ability.key(), screen.shown_level(ability))
    } else {
        format!("{}_{part}", ability.key())
    })
}

/// The Abilities title on text object `index` of `plate`: the heading of
/// Jack's Abilities entry on the Status page.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_title(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    plate: &paf::Paf,
    index: usize,
    mode: DisplayMode,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    draw_text(
        items,
        images,
        font,
        raster,
        plate,
        index,
        crate::kh2_text::get("title"),
        None,
        Fit::Free,
        [0, 0],
        mode,
        sequence,
        diagnostics,
    )
}

/// The Abilities screen: the shown rows with their names and AP costs (rows
/// that are off greyed as the technique list greys them), the AP used
/// against the total, and the highlighted row's description.
#[allow(clippy::too_many_arguments)]
pub fn draw_abilities(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampPersonalPage,
    screen: &CampAbilities,
    mode: DisplayMode,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    let Some(page11) = page.page(11) else {
        diagnostics.push("[overlay.camp-abilities-digits] camp texture slot 11 absent".to_owned());
        return Ok(());
    };
    let start = items.len();
    let mut list = page.tec_list.clone();
    replay_paf_animation(&mut list, &page.tec_list_entry, screen.clock());
    let prims = primitives(&list);
    // Message objects 3, 5..15 and anchors 16..36 are not plate art.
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
    draw_text(
        items,
        images,
        font,
        raster,
        &list,
        2,
        crate::kh2_text::get("title"),
        None,
        Fit::Free,
        [0, 0],
        mode,
        sequence,
        diagnostics,
    )?;
    // The costs and total take the attacks window's number style.
    let numbers = primitives(&page.attacks);
    for shown in 0..ABILITY_VISIBLE_ROWS {
        let row = screen.top + shown;
        let Some((ability, _)) = screen.row_ability(row) else {
            break;
        };
        let index = 4 + usize::from(shown);
        let row_start = items.len();
        draw_text(
            items,
            images,
            font,
            raster,
            &list,
            index,
            text_key(screen, row, "name").and_then(|key| crate::kh2_text::get(&key)),
            None,
            name_fit(&prims, index, 26 + usize::from(shown)),
            [0, 0],
            mode,
            sequence,
            diagnostics,
        )?;
        let anchor = 26 + usize::from(shown);
        if let (Some(cost), Some(place), Some(text)) =
            (numbers.get(17), prims.get(anchor), prims.get(index))
        {
            let mut digit = *cost;
            digit.position = place.position;
            digit.depth = text.depth;
            let number_start = items.len();
            camp_dynamic_draw::draw_number(
                items,
                images,
                page11,
                &digit,
                [0, 0],
                i64::from(ability.cost()),
                1,
                None,
                sequence,
            )?;
            camp_dynamic_draw::widen_native_primitive(
                &mut items[number_start..],
                mode,
                &list,
                anchor,
            );
        }
        if !screen.row_on(row) {
            recolour(&mut items[row_start..], DIM);
        }
    }
    draw_text(
        items,
        images,
        font,
        raster,
        &list,
        14,
        crate::kh2_text::get("ap"),
        None,
        Fit::Free,
        [0, 0],
        mode,
        sequence,
        diagnostics,
    )?;
    if let (Some(total), Some(place), Some(label)) = (numbers.get(5), prims.get(26), prims.get(14))
    {
        let mut digit = *total;
        // Two digits a side, or three once either reaches 100 (the capacity
        // passes 99 late in a run), the right edge kept where two put it.
        let (used, capacity) = (screen.values.ap_used(), screen.capacity());
        let digits: u8 = if used.max(capacity) >= 100 { 3 } else { 2 };
        let pitch = (f32::from(lycoris_engine::message::camp_windows::NUMBER_TEX_INFO.width)
            * digit.scale[1]) as i16;
        // Right-aligned under the cost column, level with the AP label.
        digit.position = [
            place.position[0] - 60 - 2 * pitch * i16::from(digits - 2),
            label.position[1],
        ];
        digit.depth = label.depth;
        let number_start = items.len();
        camp_dynamic_draw::draw_number(
            items,
            images,
            page11,
            &digit,
            [0, 0],
            i64::from(used),
            digits,
            Some(i64::from(capacity)),
            sequence,
        )?;
        camp_dynamic_draw::widen_native_primitive(&mut items[number_start..], mode, &list, 14);
    }
    // The title row as on the Commands window: its heading, then L1, the
    // page's name and R1, each just past the one before so a long name fits.
    let commands = primitives(&page.commands);
    if let (Some(title), Some(heading), Some(name)) =
        (prims.get(2), commands.get(3), commands.get(4))
    {
        let page_name = crate::kh2_text::get(screen.page().key());
        let title_width = crate::kh2_text::get("title")
            .map(|text| laid_width(font, &text, camp_text_style(title.scale)))
            .transpose()?
            .unwrap_or(0);
        let name_width = page_name
            .as_ref()
            .map(|text| laid_width(font, text, camp_text_style(name.scale)))
            .transpose()?
            .unwrap_or(0);
        let icon_y = commands
            .get(COMMAND_CHANGE_ICONS)
            .map_or(title.position[1], |icon| {
                icon.position[1] - heading.position[1] + title.position[1]
            });
        let l1_x = i32::from(title.position[0]) + title_width + TITLE_GAP;
        let name_x = l1_x + CHANGE_ICON_WIDTH + ICON_GAP;
        let r1_x = name_x + name_width + ICON_GAP;
        let name_anchor = [
            (name_x - i32::from(name.position[0])) as i16,
            title.position[1] - heading.position[1],
        ];
        draw_text(
            items,
            images,
            font,
            raster,
            &page.commands,
            4,
            page_name,
            None,
            Fit::Free,
            name_anchor,
            mode,
            sequence,
            diagnostics,
        )?;
        if screen.clock() >= ABILITY_ENTRY_FRAMES {
            let shown = screen.clock() - ABILITY_ENTRY_FRAMES + screen.page_clock();
            for (side, (setup, loop_anim)) in page.change_icons.iter().enumerate() {
                let x = if side == 0 { l1_x } else { r1_x };
                let position = [x as i16, icon_y];
                let mut icon = setup.clone();
                let period = f32::from(loop_anim.duration.max(1));
                replay_paf_animation(&mut icon, loop_anim, shown.rem_euclid(period));
                crate::touch_camp::tag_prompt(
                    [lycoris_engine::pad::L1, lycoris_engine::pad::R1][side & 1],
                    &icon,
                    position,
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
                    position,
                    sequence,
                    diagnostics,
                )?;
            }
        }
    }
    let exit = screen
        .exit_clock()
        .map_or([0, 0], |clock| paf_offset(&page.tec_list_exit, clock));
    translate_items(&mut items[start..], exit, mode);
    shift_member(&mut items[start..], page.tec_list_alias, mode);

    draw_info(
        items,
        images,
        page,
        text_key(screen, screen.row, "desc").and_then(|key| crate::kh2_text::get(&key)),
        screen.clock(),
        screen.exit_clock(),
        mode,
        font,
        raster,
        sequence,
        diagnostics,
    )
}

/// The info window under a list screen: its plate and `text`, wrapped to
/// the window, sliding in and out on the screen's clocks.
#[allow(clippy::too_many_arguments)]
fn draw_info(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampPersonalPage,
    text: Option<String>,
    clock: f32,
    exit_clock: Option<f32>,
    mode: DisplayMode,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    let start = items.len();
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
    draw_text(
        items,
        images,
        font,
        raster,
        &page.sinfo,
        2,
        text,
        Some(28),
        info_fit(&page.sinfo, 2),
        [0, 0],
        mode,
        sequence,
        diagnostics,
    )?;
    let entry = paf_offset(&page.sinfo_entry, clock);
    let leave = exit_clock.map_or([0, 0], |clock| paf_offset(&page.sinfo_exit, clock));
    translate_items(
        &mut items[start..],
        [entry[0] + leave[0], entry[1] + leave[1]],
        mode,
    );
    shift_member(&mut items[start..], page.sinfo_alias, mode);
    Ok(())
}

/// The shortcut slots' button markers, in slot order.
const SLOT_BUTTONS: [&str; 4] = ["{circle}", "{triangle}", "{square}", "{cross}"];

/// A shortcut slot's line: its button, then its spell's name at the tier
/// Jack owns (`tiers`), or the empty slot's text when it has no spell or a
/// spell he has not learned.
fn shortcut_line(shortcuts: &Shortcuts, tiers: &[u8; 6], slot: usize) -> Option<String> {
    let button = SLOT_BUTTONS.get(slot)?;
    let learned = shortcuts.spell(slot).and_then(|spell| {
        let tier = tiers.get(usize::from(spell)).copied().unwrap_or(0);
        (tier > 0).then_some((spell, tier))
    });
    let text = match learned {
        Some((spell, tier)) => crate::kh2_menu_draw::spell_name(spell, tier),
        None => crate::kh2_text::get("customize_empty"),
    };
    Some(match text {
        Some(text) => format!("{button} {text}"),
        None => (*button).to_owned(),
    })
}

/// Jack's Customize entry on the Status page, in the Commands window: its
/// heading on object 3 and the shortcut slots on the row objects from 5.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_customize_entry(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    plate: &paf::Paf,
    shortcuts: &Shortcuts,
    tiers: &[u8; 6],
    mode: DisplayMode,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    draw_text(
        items,
        images,
        font,
        raster,
        plate,
        3,
        crate::kh2_text::get("customize"),
        None,
        Fit::Free,
        [0, 0],
        mode,
        sequence,
        diagnostics,
    )?;
    for slot in 0..shortcuts.slots.len() {
        draw_text(
            items,
            images,
            font,
            raster,
            plate,
            5 + slot,
            shortcut_line(shortcuts, tiers, slot),
            None,
            Fit::Free,
            [0, 0],
            mode,
            sequence,
            diagnostics,
        )?;
    }
    Ok(())
}

/// The Customize screen: the shortcut slots, each with its button and spell.
#[allow(clippy::too_many_arguments)]
pub fn draw_customize(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &CampPersonalPage,
    screen: &CampCustomize,
    tiers: &[u8; 6],
    mode: DisplayMode,
    font: &Font,
    raster: Option<&GlyphRaster<'_>>,
    sequence: &mut u32,
    diagnostics: &mut Vec<String>,
) -> io::Result<()> {
    let start = items.len();
    let mut list = page.tec_list.clone();
    replay_paf_animation(&mut list, &page.tec_list_entry, screen.clock());
    let prims = primitives(&list);
    // Message objects 3, 5..15 and anchors 16..36 are not plate art.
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
    draw_text(
        items,
        images,
        font,
        raster,
        &list,
        2,
        crate::kh2_text::get("customize"),
        None,
        Fit::Free,
        [0, 0],
        mode,
        sequence,
        diagnostics,
    )?;
    for slot in 0..screen.values.slots.len() {
        draw_text(
            items,
            images,
            font,
            raster,
            &list,
            4 + slot,
            shortcut_line(&screen.values, tiers, slot),
            None,
            Fit::Free,
            [0, 0],
            mode,
            sequence,
            diagnostics,
        )?;
    }
    let exit = screen
        .exit_clock()
        .map_or([0, 0], |clock| paf_offset(&page.tec_list_exit, clock));
    translate_items(&mut items[start..], exit, mode);
    shift_member(&mut items[start..], page.tec_list_alias, mode);
    draw_info(
        items,
        images,
        page,
        crate::kh2_text::get("customize_help"),
        screen.clock(),
        screen.exit_clock(),
        mode,
        font,
        raster,
        sequence,
        diagnostics,
    )
}

#[cfg(test)]
#[path = "../tests/unit/camp_abilities_draw/tests.rs"]
mod tests;
