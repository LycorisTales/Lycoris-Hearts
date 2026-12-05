//! Pictures for the macOS Touch Bar, cut from the camp menu's own windows:
//! the party faces, the Volty gauge, money, the clock, and each member's
//! level, HP, stats and skill. Each piece is the overlay quads its window
//! submits, without the window plates, composited on the CPU over black (the
//! Touch Bar's own background) with the overlay pass's GS rules
//! ([`overlay::source_bytes`], [`overlay::composite`]) and nearest texels.
//! The game's font and digits are dark ink drawn for parchment, so on black
//! that ink alone is drawn light ([`Ink`]); the rest is the camp's art. Money
//! keeps its parchment: it is the field's money update window, shortened to
//! its number ([`trim_money`]).
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]
use crate::camp_menu_draw::CampMenuPage;
use crate::item_window_draw::{CampCardPage, replay_paf_animation};
use crate::live_message::{MAX_PAGE_BYTES, MAX_PAGE_TEXELS};
use lycoris_core::GameBuild;
use lycoris_engine::combat::tactics_presentation::ailment_icon;
use lycoris_engine::message::camp_windows::{self as law, PartyCharacterInfo, PersonalNames};
use lycoris_engine::world::camp_presentation::{CampPartyCard, CampPresentation};
use lycoris_formats::{font::Font, paf, source::AssetSource};
use lycoris_render::overlay::{self, OverlayImage, OverlayItem, OverlayKind, Space, TextureKey};
use lycoris_render::paf_draw;
use std::{collections::HashMap, io};

/// The Touch Bar's height in pixels: 30 points at 2x.
pub(crate) const BAR_PIXELS: u32 = 60;

/// An opaque RGBA picture, top row first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// What the bar shows, published by the simulation each tick. Equal facts
/// draw equal pictures, so a change is the only reason to redraw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartyFacts {
    pub camp: CampPresentation,
    /// The party info window's facts for each of `camp.party`.
    pub info: [Option<PartyCharacterInfo>; 5],
}

/// The plane corners of one item in the order its UV window and corner
/// colours run: top left, top right, bottom left, bottom right.
fn corners(item: &OverlayItem) -> [[f64; 2]; 4] {
    if let OverlayKind::ScriptSprite { points, .. } = item.kind {
        return points.map(|point| [f64::from_bits(point[0]), f64::from_bits(point[1])]);
    }
    let [x, y, width, height] = item.rect;
    [
        [x, y],
        [x + width, y],
        [x, y + height],
        [x + width, y + height],
    ]
}

/// `x0, y0, x1, y1` around every plane item, or `None` for none.
pub(crate) fn bounds(items: &[OverlayItem]) -> Option<[f64; 4]> {
    items
        .iter()
        .filter(|item| item.space == Space::Plane)
        .flat_map(corners)
        .fold(None, |held: Option<[f64; 4]>, [x, y]| {
            Some(match held {
                None => [x, y, x, y],
                Some([x0, y0, x1, y1]) => [x0.min(x), y0.min(y), x1.max(x), y1.max(y)],
            })
        })
}

/// One texel at `(s, t)` across an item's UV window, nearest.
fn texel(image: &OverlayImage, uv: [f32; 4], s: f64, t: f64) -> Option<[u8; 4]> {
    let axis = |from: f32, to: f32, at: f64, extent: u32| -> Option<usize> {
        let (from, to) = (
            f64::from(from) * f64::from(extent),
            f64::from(to) * f64::from(extent),
        );
        let low = from.min(to).floor().max(0.0);
        let high = (from.max(to).ceil() - 1.0)
            .min(f64::from(extent) - 1.0)
            .max(low);
        Some((from + (to - from) * at).floor().clamp(low, high) as usize)
    };
    let [width, height] = image.dimensions;
    let x = axis(uv[0], uv[2], s, width)?;
    let y = axis(uv[1], uv[3], t, height)?;
    image.pixels.get(y * width as usize + x).copied()
}

/// The corner word at `(s, t)`: the flat colour, or the bilinear mix.
fn corner_at(corners: [u32; 4], s: f64, t: f64) -> u32 {
    if corners.iter().all(|word| *word == corners[0]) {
        return corners[0];
    }
    let lanes = corners.map(overlay::corner_channels);
    let weights = [(1.0 - s) * (1.0 - t), s * (1.0 - t), (1.0 - s) * t, s * t];
    overlay::corner_word(std::array::from_fn(|channel| {
        let value: f64 = (0..4)
            .map(|corner| f64::from(lanes[corner][channel]) * weights[corner])
            .sum();
        value.trunc().clamp(0.0, 255.0) as u8
    }))
}

/// A script sprite's TFX/TCC (GS TEX0): MODULATE, DECAL or the two
/// HIGHLIGHTs; TCC 0 takes alpha from the vertex.
fn script_source(corner: u32, texel: [u8; 4], tfx: u8, tcc: u8) -> [u8; 4] {
    let cf = overlay::corner_channels(corner);
    let lit = |lane: usize| u16::from(overlay::modulate(texel[lane], cf[lane]));
    let rgb: [u8; 3] = std::array::from_fn(|lane| match tfx {
        1 => texel[lane],
        2 | 3 => (lit(lane) + u16::from(cf[3])).min(255) as u8,
        _ => lit(lane) as u8,
    });
    let alpha = match (tcc, tfx) {
        (0, _) => cf[3],
        (_, 0) => overlay::modulate(texel[3], cf[3]),
        (_, 2) => texel[3].saturating_add(cf[3]),
        _ => texel[3],
    };
    [rgb[0], rgb[1], rgb[2], alpha]
}

/// How a quad carries the dark ink the Touch Bar draws light.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ink {
    /// The camp's art, drawn as it is.
    None,
    /// Dark colourless texels under a neutral colour: the party info
    /// window's stats.
    Texels,
    /// Light colourless texels under an opaque, dark, colourless vertex
    /// colour: the camp's font, digits and labels (`0x80070C14`).
    Colour,
}

/// Which [`Ink`] a quad is. Texels under 16/128 alpha are ignored, and a
/// glyph's faint edge (under 64/128) does not decide whether it is light.
fn ink(image: &OverlayImage, uv: [f32; 4], corners: [u32; 4]) -> Ink {
    let [width, height] = image.dimensions;
    let span = |from: f32, to: f32, extent: u32| {
        let extent = extent as f32;
        (
            (from.min(to) * extent).floor().max(0.0) as u32,
            (from.max(to) * extent).ceil().min(extent) as u32,
        )
    };
    let (x0, x1) = span(uv[0], uv[2], width);
    let (y0, y1) = span(uv[1], uv[3], height);
    let (mut seen, mut coloured, mut dark, mut light) = (false, false, true, true);
    for y in y0..y1 {
        for x in x0..x1 {
            let Some(&[r, g, b, a]) = image.pixels.get((y * width + x) as usize) else {
                return Ink::None;
            };
            if a < 16 {
                continue;
            }
            seen = true;
            let (high, low) = (r.max(g).max(b), r.min(g).min(b));
            coloured |= high - low > 48;
            dark &= high <= 160;
            light &= a < 64 || low >= 160;
        }
    }
    let cf = overlay::corner_channels(corners[0]);
    let (high, low) = (cf[0].max(cf[1]).max(cf[2]), cf[0].min(cf[1]).min(cf[2]));
    match (seen, dark, light) {
        (false, _, _) => Ink::None,
        (true, true, _) if !coloured => Ink::Texels,
        (true, false, true)
            if !coloured
                && corners.iter().all(|word| *word == corners[0])
                && cf[3] >= 0x80
                && high <= 0x60
                && high - low <= 0x20 =>
        {
            Ink::Colour
        }
        _ => Ink::None,
    }
}

/// Brightness on the 0..255 scale.
fn luma(rgb: [u32; 3]) -> u32 {
    ((77 * rgb[0] + 150 * rgb[1] + 29 * rgb[2]) >> 8).min(255)
}

/// An ink texel drawn light: its brightness inverted, its alpha kept.
fn light_texel(texel: [u8; 4]) -> [u8; 4] {
    let value = (255 - luma(texel.map(u32::from)[..3].try_into().unwrap_or([0; 3]))) as u8;
    [value, value, value, texel[3]]
}

/// An ink vertex colour drawn light: its brightness inverted on the 128 =
/// 1.0 modulate scale, its alpha kept.
fn light_corner(corner: u32) -> u32 {
    let cf = overlay::corner_channels(corner);
    let full = luma([0, 1, 2].map(|lane| (u32::from(cf[lane]) * 2).min(255)));
    let value = (128 * (255 - full) / 255) as u8;
    overlay::corner_word([value, value, value, cf[3]])
}

/// Composite `items` over black across the plane `region` (`x0, y0, x1, y1`)
/// at `scale` pixels per plane unit, in the overlay pass's painter order;
/// with `ink`, ink quads are drawn light.
pub(crate) fn rasterize(
    items: &[OverlayItem],
    images: &[OverlayImage],
    region: [f64; 4],
    scale: f64,
    ink: bool,
) -> io::Result<Picture> {
    rasterize_over(items, images, region, scale, ink, [0; 3])
}

/// [`rasterize`] over a flat `background` colour instead of black.
pub(crate) fn rasterize_over(
    items: &[OverlayItem],
    images: &[OverlayImage],
    region: [f64; 4],
    scale: f64,
    ink: bool,
    background: [u8; 3],
) -> io::Result<Picture> {
    let width = ((region[2] - region[0]) * scale).round();
    let height = ((region[3] - region[1]) * scale).round();
    if !(width >= 1.0 && height >= 1.0 && width <= 4096.0 && height <= 4096.0) {
        return Err(io::Error::other(format!(
            "Touch Bar picture {width}x{height} is outside 1..4096"
        )));
    }
    let (width, height) = (width as usize, height as usize);
    let mut colour = vec![background; width * height];
    let textures: HashMap<TextureKey, &OverlayImage> =
        images.iter().map(|image| (image.key, image)).collect();
    let mut order: Vec<&OverlayItem> = items
        .iter()
        .filter(|item| item.space == Space::Plane)
        .collect();
    order.sort_by_key(|item| item.submission_key());
    for item in order {
        let [p0, p1, p2, _] = corners(item);
        let across = [p1[0] - p0[0], p1[1] - p0[1]];
        let down = [p2[0] - p0[0], p2[1] - p0[1]];
        let determinant = across[0] * down[1] - across[1] * down[0];
        if determinant == 0.0 {
            continue;
        }
        let image = match &item.texture {
            Some(reference) => Some((
                *textures.get(&reference.key).ok_or_else(|| {
                    io::Error::other(format!(
                        "Touch Bar {} item {} has no published texture",
                        item.kind.name(),
                        item.sequence
                    ))
                })?,
                reference.uv,
            )),
            None => None,
        };
        let kind = match image {
            Some((image, uv)) if ink => self::ink(image, uv, item.corners),
            _ => Ink::None,
        };
        let Some([x0, y0, x1, y1]) = bounds(std::slice::from_ref(item)) else {
            continue;
        };
        let pixel = |value: f64, origin: f64, limit: usize| {
            (((value - origin) * scale).floor().max(0.0) as usize).min(limit)
        };
        for y in pixel(y0, region[1], height)..(pixel(y1, region[1], height) + 1).min(height) {
            for x in pixel(x0, region[0], width)..(pixel(x1, region[0], width) + 1).min(width) {
                let point = [
                    region[0] + (x as f64 + 0.5) / scale - p0[0],
                    region[1] + (y as f64 + 0.5) / scale - p0[1],
                ];
                let s = (point[0] * down[1] - point[1] * down[0]) / determinant;
                let t = (across[0] * point[1] - across[1] * point[0]) / determinant;
                if !((0.0..1.0).contains(&s) && (0.0..1.0).contains(&t)) {
                    continue;
                }
                let corner = corner_at(item.corners, s, t);
                let corner = if kind == Ink::Colour {
                    light_corner(corner)
                } else {
                    corner
                };
                let sampled =
                    match image {
                        Some((image, uv)) => Some(texel(image, uv, s, t).ok_or_else(|| {
                            io::Error::other("Touch Bar texel outside its texture")
                        })?),
                        None => None,
                    }
                    .map(|texel| {
                        if kind == Ink::Texels {
                            light_texel(texel)
                        } else {
                            texel
                        }
                    });
                let mut source = match (item.kind, sampled) {
                    (OverlayKind::ScriptSprite { tfx, tcc, .. }, Some(texel)) => {
                        script_source(corner, texel, tfx, tcc)
                    }
                    _ => overlay::source_bytes(corner, sampled, item.scale),
                };
                if let OverlayKind::ScriptSprite {
                    alpha_fix: Some(fix),
                    ..
                } = item.kind
                {
                    source[3] = fix;
                }
                let at = y * width + x;
                colour[at] = overlay::composite(source, colour[at], item.blend);
            }
        }
    }
    Ok(Picture {
        width: width as u32,
        height: height as u32,
        rgba: colour
            .into_iter()
            .flat_map(|[r, g, b]| [r, g, b, 255])
            .collect(),
    })
}

/// `picture` centred on a bar-high black picture.
fn pad(picture: Picture) -> Picture {
    let height = picture.height.max(BAR_PIXELS);
    let top = ((height - picture.height) / 2) as usize;
    let row = picture.width as usize * 4;
    let mut rgba = [0, 0, 0, 255].repeat(row / 4 * height as usize);
    for (y, source) in picture.rgba.chunks_exact(row).enumerate() {
        rgba[(top + y) * row..(top + y + 1) * row].copy_from_slice(source);
    }
    Picture {
        width: picture.width,
        height,
        rgba,
    }
}

/// One piece of a drawn window: its quads centred in `area`, less the window
/// plates that span all of it, on a bar-high black picture at `scale` pixels
/// per plane unit (smaller when the piece is taller than the bar). `None`
/// when nothing is drawn there.
fn element(drawn: &Drawn, area: [f64; 4], scale: f64, ink: bool) -> io::Result<Option<Picture>> {
    let kept = pieces_in(&drawn.items, area);
    let Some(region) = bounds(&kept) else {
        return Ok(None);
    };
    let scale = scale.min(f64::from(BAR_PIXELS) / (region[3] - region[1]));
    rasterize(&kept, &drawn.images, region, scale, ink)
        .map(pad)
        .map(Some)
}

/// The quads centred in `area`, less the window plates that span all of it.
pub(crate) fn pieces_in(items: &[OverlayItem], area: [f64; 4]) -> Vec<OverlayItem> {
    items
        .iter()
        .filter(|item| {
            let Some([x0, y0, x1, y1]) = bounds(std::slice::from_ref(*item)) else {
                return false;
            };
            let spans = x0 <= area[0] && y0 <= area[1] && x1 >= area[2] && y1 >= area[3];
            let centre = [(x0 + x1) / 2.0, (y0 + y1) / 2.0];
            !spans
                && (area[0]..area[2]).contains(&centre[0])
                && (area[1]..area[3]).contains(&centre[1])
        })
        .cloned()
        .collect()
}

/// A whole drawn window, plates and all, on a bar-high black picture at
/// `scale` pixels per plane unit (smaller when it is taller than the bar).
fn whole(drawn: &Drawn, scale: f64) -> io::Result<Option<Picture>> {
    let Some(region) = bounds(&drawn.items) else {
        return Ok(None);
    };
    let scale = scale.min(f64::from(BAR_PIXELS) / (region[3] - region[1]));
    rasterize(&drawn.items, &drawn.images, region, scale, false)
        .map(pad)
        .map(Some)
}

/// Plane units of the money window kept past its plates' left edge (the torn
/// end), and of parchment kept before the first digit.
const MONEY_END: f64 = 16.0;
const MONEY_MARGIN: f64 = 12.0;

/// The money update window shortened to fit its number: the strip from
/// [`MONEY_END`] past its left edge to [`MONEY_MARGIN`] before the first
/// digit is cut out, and what lies right of it moves left. The plates (the
/// quads wider than half the window) are single pictures, so each is drawn
/// as its two kept spans, with its tint spread over the shorter strip.
fn trim_money(drawn: Drawn) -> Drawn {
    let Some([left, _, right, _]) = bounds(&drawn.items) else {
        return drawn;
    };
    let span = |item: &OverlayItem| {
        bounds(std::slice::from_ref(item)).map_or([0.0; 2], |[x0, _, x1, _]| [x0, x1])
    };
    let plate = |item: &OverlayItem| {
        let [x0, x1] = span(item);
        x1 - x0 > (right - left) / 2.0
    };
    let first = drawn
        .items
        .iter()
        .filter(|item| !plate(item))
        .map(|item| span(item)[0])
        .fold(f64::INFINITY, f64::min);
    let at = left + MONEY_END;
    let cut = first - MONEY_MARGIN - at;
    if !(cut > 0.0) {
        return drawn;
    }
    let mut items = Vec::with_capacity(drawn.items.len() + 2);
    for item in drawn.items {
        let [x0, x1] = span(&item);
        if plate(&item) && x0 < at && x1 > at + cut {
            let seam = (at - x0) / (x1 - x0 - cut);
            let tint = |t: f64| corner_at(item.corners, seam, t);
            let [top, bottom] = [tint(0.0), tint(1.0)];
            let [tl, tr, bl, br] = item.corners;
            items.push(span_of(
                &item,
                [x0, at],
                [0.0, (at - x0) / (x1 - x0)],
                [tl, top, bl, bottom],
            ));
            items.push(span_of(
                &item,
                [at, x1 - cut],
                [(at + cut - x0) / (x1 - x0), 1.0],
                [top, tr, bottom, br],
            ));
        } else if x0 >= at {
            items.push(span_of(
                &item,
                [x0 - cut, x1 - cut],
                [0.0, 1.0],
                item.corners,
            ));
        } else {
            items.push(item);
        }
    }
    Drawn { items, ..drawn }
}

/// An upright quad placed across plane `x` with the share `s` of its texture
/// window and these corner colours.
fn span_of(item: &OverlayItem, x: [f64; 2], s: [f64; 2], colours: [u32; 4]) -> OverlayItem {
    let mut piece = item.clone();
    let [p0, _, p2, _] = corners(item);
    let (y0, y1) = (p0[1], p2[1]);
    if let OverlayKind::ScriptSprite { points, .. } = &mut piece.kind {
        *points =
            [[x[0], y0], [x[1], y0], [x[0], y1], [x[1], y1]].map(|point| point.map(f64::to_bits));
    }
    piece.rect = [x[0], y0, x[1] - x[0], y1 - y0];
    if let Some(texture) = &mut piece.texture {
        let [u0, v0, u1, v1] = texture.uv;
        let u = |share: f64| {
            if share <= 0.0 {
                u0
            } else if share >= 1.0 {
                u1
            } else {
                u0 + (u1 - u0) * share as f32
            }
        };
        texture.uv = [u(s[0]), v0, u(s[1]), v1];
    }
    piece.corners = colours;
    piece
}

/// One popover picture; AppKit leaves `optional` ones out first when the bar
/// has no room for all of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Detail {
    pub picture: Picture,
    pub optional: bool,
}

/// One character's bar pictures: the portrait button and the popover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MemberPictures {
    pub portrait: Picture,
    pub details: Vec<Detail>,
}

/// Everything the bar shows; `None` members are empty party slots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BarPictures {
    pub members: [Option<MemberPictures>; 4],
    pub status: Vec<Picture>,
}

/// Text pieces' pixels per plane unit: the camp's 24-unit digits as 24
/// pixels, 12 points.
const TEXT_SCALE: f64 = 1.0;
/// Pieces drawn as tall as the bar.
const FIT: f64 = f64::INFINITY;

// Plane areas, `x0, y0, x1, y1`, of the camp windows drawn at the origin; each
// lies inside its window's plate, so the plate spans it.
/// Status card: the face, its frame, Leader label and KO face (objects 3-5, 23).
pub(crate) const FACE: [f64; 4] = [-410.0, 5.0, -331.0, 87.0];
/// Status card: the name (object 10), above its rule, to its end; drawn
/// alone, as a long name runs on past Lvl.
const NAME: [f64; 4] = [-330.0, 4.0, f64::INFINITY, 34.0];
/// Status card: Lvl and the level (objects 8 and 9).
const LEVEL: [f64; 4] = [-130.0, 4.0, -55.0, 42.0];
/// Status card: the HP gauge and HP/max (objects 11-13 and 22).
pub(crate) const HP: [f64; 4] = [-330.0, 44.0, -188.0, 80.0];
/// Status card: Left and the EXP still needed (objects 20 and 21).
pub(crate) const LEFT: [f64; 4] = [-186.0, 44.0, -55.0, 78.0];
/// Status card: the skill and its rank stars (objects 14-19).
const SKILL: [f64; 4] = [-330.0, 76.0, -60.0, 112.0];
/// Party info window: Str./Eva. over Def./Lck. (objects 20-27).
const STATS: [f64; 4] = [-292.0, 162.0, -12.0, 232.0];
/// The top-left windows: the clock and VP.
const CLOCK: [f64; 4] = [-312.0, -233.0, -231.0, -152.0];
const VP: [f64; 4] = [-240.0, -205.0, -54.0, -168.0];

/// Frames past every camp card's entry animation.
const SETTLED: f32 = 1000.0;

/// The camp pages the pictures draw from, read once per game disc.
pub(crate) struct TouchBarArt {
    camp: CampMenuPage,
    cards: CampCardPage,
    font: Font,
    badge: AilmentBadge,
}

/// The battle results' ailment badge: PAF4 0xFA after 0xFC on the page the
/// battle loads into slot 24 (texture file 6/1), its icon from the battle's own
/// table ([`ailment_icon`]).
///
/// [`ailment_icon`]: lycoris_engine::combat::tactics_presentation::ailment_icon
struct AilmentBadge {
    layout: paf::Paf,
    page: paf::TexturePageImage,
    native: &'static [u8],
    /// Where the results party card (PAF4 0x72 after 0x74) opens the badge,
    /// at its object 14, from its face, object 2.
    offset: [i16; 2],
}

impl AilmentBadge {
    fn load(source: &dyn AssetSource, build: GameBuild) -> io::Result<Self> {
        let archive = paf::read_archive(source, 4, MAX_PAGE_BYTES)?
            .ok_or_else(|| io::Error::other("battle window PAF archive 4 is absent"))?;
        let limits = paf::Limits::default();
        let settled = |layout: usize, entry: usize| -> io::Result<paf::Paf> {
            let member = |id: usize| {
                archive.member(id, &limits)?.ok_or_else(|| {
                    io::Error::other(format!("battle window PAF4 member {id:#x} is absent"))
                })
            };
            let mut pose = member(layout)?;
            let entry = member(entry)?;
            replay_paf_animation(&mut pose, &entry, f32::from(entry.duration));
            Ok(pose)
        };
        let card = settled(0x72, 0x74)?.evaluate(0.0, [0, 0]);
        let at = |index: usize| {
            card.primitives
                .get(index)
                .and_then(|primitive| primitive.position)
                .ok_or_else(|| {
                    io::Error::other("results party card lacks its face or badge anchor")
                })
        };
        let ([face_x, face_y], [anchor_x, anchor_y]) = (at(1)?, at(13)?);
        Ok(Self {
            layout: settled(0xFA, 0xFC)?,
            page: lycoris_session_assets::item_window::read_texture_page(source, 6, 1)?,
            native: lycoris_session_assets::battle_window_native(build),
            offset: [anchor_x - face_x, anchor_y - face_y],
        })
    }

    /// The badge for `ailment` over a face whose top left is `face`, in front
    /// of every quad `drawn` already holds in `area`; none for no ailment or
    /// 10, as on the results card.
    fn draw(
        &self,
        drawn: &mut Drawn,
        ailment: u8,
        face: [i16; 2],
        area: [f64; 4],
    ) -> io::Result<()> {
        if matches!(ailment, 0 | 10) {
            return Ok(());
        }
        let evaluated = self.layout.evaluate(0.0, [0, 0]);
        let word = evaluated
            .primitives
            .first()
            .and_then(paf::Primitive::page)
            .ok_or_else(|| io::Error::other("ailment badge has no texture page"))?;
        let binding = word.binding(paf::PSMT8H);
        let key = TextureKey {
            id: 0xb500_0000_0000_0000
                | (u64::from(binding.clut_block) << 20)
                | (u64::from(binding.psm) << 12)
                | (u64::from(binding.csa) << 4)
                | (u64::from(binding.tcc) << 2)
                | u64::from(binding.tfx),
            revision: 1,
        };
        let dimensions = match drawn.images.iter().find(|image| image.key == key) {
            Some(image) => image.dimensions,
            None => {
                let rgba =
                    self.page
                        .rgba(&binding, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_PAGE_BYTES)?;
                drawn.images.push(OverlayImage::new(key, &rgba)?);
                rgba.dimensions
            }
        };
        // The status icon: object 2 takes the table's icon and colour under its
        // own alpha, or stays hidden.
        let mut overrides =
            vec![paf_draw::PrimitiveOverride::default(); evaluated.primitives.len()];
        if let (Some(icon), Some(primitive)) = (overrides.get_mut(1), evaluated.primitives.get(1)) {
            *icon = match ailment_icon(self.native, ailment)? {
                Some((uv, rgb)) => paf_draw::PrimitiveOverride {
                    show: true,
                    source_uv: Some(uv),
                    corner_colours: Some(
                        [primitive
                            .colours
                            .map_or(0, |colours| colours[0] & 0xff00_0000)
                            | rgb; 4],
                    ),
                    ..Default::default()
                },
                None => paf_draw::PrimitiveOverride {
                    hide: true,
                    ..Default::default()
                },
            };
        }
        let draw = paf_draw::SequenceDraw {
            paf: &self.layout,
            clock: 0.0,
            offset: [face[0] + self.offset[0], face[1] + self.offset[1]],
            seed: 0,
            priority: 0,
            colour: None,
            scale: None,
            translate: [0, 0],
        };
        let composed = paf_draw::sequence_items_with(
            &draw,
            Some(paf_draw::PageRef { key, dimensions }),
            drawn.sequence,
            &overrides,
        )?;
        drawn.sequence = paf_draw::next_sequence(drawn.sequence, &composed);
        // In front: the priority of the area's front quad, drawn after it.
        let front = drawn
            .items
            .iter()
            .filter(|item| {
                bounds(std::slice::from_ref(*item)).is_some_and(|[x0, y0, x1, y1]| {
                    let centre = [(x0 + x1) / 2.0, (y0 + y1) / 2.0];
                    (area[0]..area[2]).contains(&centre[0])
                        && (area[1]..area[3]).contains(&centre[1])
                })
            })
            .max_by_key(|item| item.submission_key())
            .map(|item| (item.helper_priority, item.priority));
        for mut item in composed.items {
            if let Some((helper, priority)) = front {
                item.helper_priority = helper;
                item.priority = priority;
            }
            drawn.items.push(item);
        }
        Ok(())
    }
}

/// A drawn window: its quads and textures.
#[derive(Default)]
struct Drawn {
    items: Vec<OverlayItem>,
    images: Vec<OverlayImage>,
    notes: Vec<String>,
    sequence: u32,
}

impl Drawn {
    fn new() -> Self {
        Self {
            sequence: 0x18000,
            ..Self::default()
        }
    }

    /// The textured quads whose texture `other` does not have.
    fn without(self, other: &Drawn) -> Drawn {
        let kept = |key: TextureKey| !other.images.iter().any(|image| image.key == key);
        Drawn {
            items: self
                .items
                .into_iter()
                .filter(|item| {
                    item.texture
                        .as_ref()
                        .is_some_and(|texture| kept(texture.key))
                })
                .collect(),
            images: self
                .images
                .into_iter()
                .filter(|image| kept(image.key))
                .collect(),
            ..Drawn::default()
        }
    }
}

impl TouchBarArt {
    pub(crate) fn load(source: &dyn AssetSource, build: GameBuild) -> io::Result<Self> {
        Ok(Self {
            camp: CampMenuPage::load(source, build)?,
            cards: CampCardPage::load(source, build)?,
            font: Font::load(source, build, &lycoris_formats::font::Limits::default())?,
            badge: AilmentBadge::load(source, build)?,
        })
    }

    /// The bar's pictures for `facts`: up to four party portraits with their
    /// popovers, then the clock, VP and money.
    pub(crate) fn pictures(&self, facts: &PartyFacts) -> io::Result<BarPictures> {
        let camp = &facts.camp;
        let mut members: [Option<MemberPictures>; 4] = Default::default();
        for (slot, card) in camp.party.iter().take(4).enumerate() {
            let Some(card) = card else {
                continue;
            };
            // The card without its name gives every other piece; the name is
            // what naming it adds.
            let (named, _) = self.card(card)?;
            let (mut drawn, primitives) = self.card(&CampPartyCard {
                name_words: [0; 16],
                ..*card
            })?;
            let name = named.without(&drawn);
            // The ailment is the results card's badge over the face, not the
            // camp's icon under it.
            let face = primitives
                .get(3)
                .map(|face| face.position)
                .ok_or_else(|| io::Error::other("Touch Bar party card has no face object"))?;
            self.badge.draw(&mut drawn, card.ailment, face, FACE)?;
            let portrait = element(&drawn, FACE, FIT, false)?
                .ok_or_else(|| io::Error::other("Touch Bar party card drew no face"))?;
            let mut details = vec![Detail {
                picture: portrait.clone(),
                optional: false,
            }];
            let mut push = |picture: Option<Picture>, optional| {
                if let Some(picture) = picture {
                    details.push(Detail { picture, optional });
                }
            };
            push(element(&name, NAME, TEXT_SCALE, true)?, true);
            push(element(&drawn, LEVEL, TEXT_SCALE, true)?, false);
            push(element(&drawn, HP, TEXT_SCALE, true)?, false);
            if let Some(info) = facts.info[slot] {
                push(
                    element(&self.info(card, info, camp)?, STATS, FIT, true)?,
                    false,
                );
            }
            push(element(&drawn, SKILL, TEXT_SCALE, true)?, true);
            push(element(&drawn, LEFT, TEXT_SCALE, true)?, true);
            members[slot] = Some(MemberPictures { portrait, details });
        }
        let status = [
            element(&self.clock(camp.clock)?, CLOCK, FIT, false)?,
            element(&self.vp(camp.vp_gauge)?, VP, TEXT_SCALE, true)?,
            whole(&trim_money(self.money(camp.money)?), TEXT_SCALE)?,
        ]
        .into_iter()
        .flatten()
        .collect();
        Ok(BarPictures { members, status })
    }

    fn vp(&self, value: u8) -> io::Result<Drawn> {
        let mut drawn = Drawn::new();
        self.camp.draw_settled_vp(
            &mut drawn.items,
            &mut drawn.images,
            value,
            &mut drawn.sequence,
            &mut drawn.notes,
        )?;
        Ok(drawn)
    }

    /// The money update window (window 2's card, PAF170 after 172), as the
    /// field shows it when money changes.
    fn money(&self, money: i64) -> io::Result<Drawn> {
        let state = law::CampCardState::new(
            2,
            0,
            "money card",
            true,
            SETTLED,
            0,
            0,
            0,
            money,
            [0; law::PARTY_SLOTS],
            0,
            0,
        );
        let layout = crate::item_window_draw::lay_camp_card_for_display(
            &self.cards,
            &self.font,
            &state,
            false,
            &PersonalNames::new(Vec::new()),
        )?;
        let mut drawn = Drawn::new();
        crate::item_window_draw::draw_camp_card(
            &mut drawn.items,
            &mut drawn.images,
            &self.cards,
            &self.font,
            None,
            &state,
            &layout,
            &mut drawn.notes,
            None,
        )?;
        Ok(drawn)
    }

    fn clock(&self, clock: i32) -> io::Result<Drawn> {
        let mut drawn = Drawn::new();
        self.camp.draw_settled_clock(
            &mut drawn.items,
            &mut drawn.images,
            clock,
            &mut drawn.sequence,
            &mut drawn.notes,
        )?;
        Ok(drawn)
    }

    /// The Status page's party card, and its plate primitives.
    fn card(
        &self,
        card: &CampPartyCard,
    ) -> io::Result<(Drawn, Vec<crate::item_window_draw::CardPrimitive>)> {
        let mut drawn = Drawn::new();
        let primitives = self.camp.draw_settled_card(
            &mut drawn.items,
            &mut drawn.images,
            card,
            &self.font,
            &mut drawn.sequence,
            &mut drawn.notes,
        )?;
        Ok((drawn, primitives))
    }

    /// The camp Party page's party chr param window (window 13 variant 10)
    /// for one member, after its entry animation.
    fn info(
        &self,
        card: &CampPartyCard,
        mut info: PartyCharacterInfo,
        camp: &CampPresentation,
    ) -> io::Result<Drawn> {
        // EXP left from the camp's own threshold table, as the Status card.
        if let Some(dynamic) = self.camp.dynamic() {
            info.experience_left = dynamic.next_experience(card) as i32;
        }
        let mut party = [0; law::PARTY_SLOTS];
        for (slot, member) in party.iter_mut().zip(camp.party.iter().flatten()) {
            *slot = member.character;
        }
        let len = party.iter().take_while(|member| **member != 0).count() as u8;
        let mut names = vec![[0u16; 16]; 0x131];
        for member in camp.party.iter().flatten() {
            if let Some(name) = names.get_mut(usize::from(member.character)) {
                *name = member.name_words;
            }
        }
        let mut state = law::CampCardState::new(
            13,
            law::PARTY_SELECT_INFO_VARIANT,
            "party chr param window",
            true,
            SETTLED,
            0,
            0,
            card.character,
            0,
            party,
            len,
            0,
        );
        state.info = Some(info);
        let layout = crate::item_window_draw::lay_camp_card_for_display(
            &self.cards,
            &self.font,
            &state,
            false,
            &PersonalNames::new(names),
        )?;
        let mut drawn = Drawn::new();
        crate::item_window_draw::draw_camp_card(
            &mut drawn.items,
            &mut drawn.images,
            &self.cards,
            &self.font,
            None,
            &state,
            &layout,
            &mut drawn.notes,
            None,
        )?;
        Ok(drawn)
    }
}

#[cfg(test)]
#[path = "../tests/unit/touch_bar_art/tests.rs"]
mod tests;
