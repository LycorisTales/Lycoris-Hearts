//! Native Clock26 artwork: archive6 setup10, slide12/14 and face16/18.
use crate::item_window_draw::{read_plate_page, replay_paf_animation};
use crate::live_message::{MAX_PAGE_BYTES, MAX_PAGE_TEXELS};
use lycoris_engine::message::clock_window::{ClockFace, ClockTransitionKind, ClockWindowSnapshot};
use lycoris_formats::{paf, source::AssetSource};
use lycoris_render::{
    overlay::{OverlayImage, OverlayItem, TextureKey, TextureRef},
    sprites,
    view::DisplayMode,
};
use std::io;

const FIRST_KEY: u64 = 0x434c_4f43_4b00_0000;
const FIRST_SEQUENCE: u32 = 0x000c_0000;

#[derive(Debug, Clone)]
pub struct ClockWindowPage {
    setup: paf::Paf,
    entry: paf::Paf,
    exit: paf::Paf,
    to_day: paf::Paf,
    to_night: paf::Paf,
    images: Vec<(u32, OverlayImage)>,
    wide_alias: i16,
}

impl ClockWindowPage {
    pub fn load(source: &dyn AssetSource) -> io::Result<Self> {
        let archive = paf::read_archive(source, 6, MAX_PAGE_BYTES)?
            .ok_or_else(|| io::Error::other("clock PAF archive6 absent"))?;
        let member = |id| {
            archive
                .member(id, &paf::Limits::default())?
                .ok_or_else(|| io::Error::other(format!("clock PAF{id} absent")))
        };
        let setup = member(10)?;
        let table = archive.kods()?;
        let wide_alias = if table.has_second_table {
            table.raw(10, true)? as i16
        } else {
            0
        };
        let page = read_plate_page(source)?;
        let mut images = Vec::new();
        for primitive in setup.evaluate(0.0, [0, 0]).primitives {
            let Some(word) = primitive.texture_page else {
                continue;
            };
            if images.iter().any(|(held, _)| *held == word) {
                continue;
            }
            let binding = paf::TexturePage::from_word(word).binding(paf::PSMT8H);
            let rgba = page.rgba(&binding, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_PAGE_BYTES)?;
            let key = TextureKey {
                id: FIRST_KEY + u64::from(word),
                revision: 1,
            };
            images.push((word, OverlayImage::new(key, &rgba)?));
        }
        Ok(Self {
            setup,
            entry: member(12)?,
            exit: member(14)?,
            to_day: member(16)?,
            to_night: member(18)?,
            images,
            wide_alias,
        })
    }

    fn posed(&self, state: &ClockWindowSnapshot) -> Vec<paf::Primitive> {
        let mut setup = self.setup.clone();
        replay_paf_animation(
            &mut setup,
            &self.entry,
            if state.exit_elapsed_frames.is_some() {
                f32::MAX
            } else {
                state.entry_elapsed_frames
            },
        );
        if let Some(clock) = state.exit_elapsed_frames {
            replay_paf_animation(&mut setup, &self.exit, clock);
        }
        let mut primitives = setup.evaluate(0.0, [0, 0]).primitives;
        // Init clears the opposite face's alpha (object6 by day, object5 by night).
        // During a crossfade retain the previous face until authored commands run.
        let day = state
            .transition
            .map_or(state.face == ClockFace::Day, |transition| {
                transition.kind == ClockTransitionKind::ToNight
            });
        let hidden = if day { 5 } else { 4 };
        if let Some(colours) = primitives.get_mut(hidden).and_then(|p| p.colours.as_mut()) {
            for colour in colours {
                *colour &= 0x00ff_ffff;
            }
        }
        if let Some(transition) = state.transition {
            let animation = match transition.kind {
                ClockTransitionKind::ToDay => &self.to_day,
                ClockTransitionKind::ToNight => &self.to_night,
            };
            for (primitive, changed) in primitives.iter_mut().zip(
                animation
                    .evaluate(transition.elapsed_frames, [0, 0])
                    .primitives,
            ) {
                if changed.colours.is_some() {
                    primitive.colours = changed.colours;
                }
            }
        }
        primitives
    }
}

pub fn draw_clock_window(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    page: &ClockWindowPage,
    state: &ClockWindowSnapshot,
    mode: DisplayMode,
) -> io::Result<usize> {
    if !state.visible {
        return Ok(0);
    }
    let before = items.len();
    let seed = paf::ATTRIBUTE_HIDDEN
        | if mode == DisplayMode::SixteenNine {
            paf::ATTRIBUTE_WIDE_SCALE
        } else {
            0
        };
    for (index, primitive) in page.posed(state).iter().enumerate() {
        let Some((_, source)) = page
            .images
            .iter()
            .find(|(word, _)| Some(*word) == primitive.texture_page)
        else {
            continue;
        };
        let (Some(uv), Some(size)) = (primitive.source_uv, primitive.size) else {
            continue;
        };
        let texture = TextureRef {
            key: source.key,
            uv: sprites::page_uv(uv, size, source.dimensions)?,
        };
        // Preserve source Z: hand996 in front of face999 and outer plate1000.
        let priority = primitive.depth.unwrap_or(1000).saturating_sub(950) as u16;
        let Some(mut item) = sprites::paf_item(
            primitive,
            seed,
            Some(texture),
            priority,
            FIRST_SEQUENCE + index as u32,
        )?
        else {
            continue;
        };
        if index == 3 {
            rotate_hand(&mut item, images, source, primitive, state.hand_radians)?;
        } else if !images.iter().any(|held| held.key == source.key) {
            images.push(source.clone());
        }

        if mode == DisplayMode::SixteenNine {
            item.rect[0] += f64::from(page.wide_alias);
            if let lycoris_render::overlay::OverlayKind::ScriptSprite { points, .. } =
                &mut item.kind
            {
                for point in points {
                    point[0] = (f64::from_bits(point[0]) + f64::from(page.wide_alias)).to_bits();
                }
            }
        }
        if primitive.attribute(seed) & paf::ATTRIBUTE_WIDE_SCALE != 0 {
            crate::camp_dynamic_draw::widen_plane_items(std::slice::from_mut(&mut item), mode);
        }
        items.push(item);
    }
    Ok(items.len() - before)
}

/// The shared overlay carries rectangles. Rasterise only the tiny native hand
/// into its rotated bounds, retaining the source palette, alpha, pivot and scale.
/// Two samples per plane unit preserve the thin hand at output scaling.
fn rotate_hand(
    item: &mut OverlayItem,
    images: &mut Vec<OverlayImage>,
    source: &OverlayImage,
    primitive: &paf::Primitive,
    angle: f32,
) -> io::Result<()> {
    let position = primitive
        .position
        .ok_or_else(|| io::Error::other("clock hand has no pivot"))?;
    let origin = primitive.origin.unwrap_or([0, 0]);
    let scale = primitive.scale.unwrap_or([1.0, 1.0]);
    let size = primitive.size.unwrap_or([0, 0]);
    let uv = primitive.source_uv.unwrap_or([0, 0]);
    // Native positive angle rotates toward negative screen Y.
    let (sin, cos) = (-angle).sin_cos();
    let x = [
        -f32::from(origin[0]) * scale[0],
        (f32::from(size[0]) - f32::from(origin[0])) * scale[0],
    ];
    let y = [
        -f32::from(origin[1]) * scale[1],
        (f32::from(size[1]) - f32::from(origin[1])) * scale[1],
    ];
    let mut low = [f32::INFINITY; 2];
    let mut high = [f32::NEG_INFINITY; 2];
    for x in x {
        for y in y {
            let rotated = [cos * x - sin * y, sin * x + cos * y];
            for axis in 0..2 {
                low[axis] = low[axis].min(rotated[axis]);
                high[axis] = high[axis].max(rotated[axis]);
            }
        }
    }
    for axis in 0..2 {
        low[axis] = low[axis].floor();
        high[axis] = high[axis].ceil();
    }
    let dimensions = [
        ((high[0] - low[0]) * 2.0) as u32,
        ((high[1] - low[1]) * 2.0) as u32,
    ];
    let mut pixels = vec![[0; 4]; (dimensions[0] * dimensions[1]) as usize];
    for py in 0..dimensions[1] {
        for px in 0..dimensions[0] {
            let x = low[0] + (px as f32 + 0.5) / 2.0;
            let y = low[1] + (py as f32 + 0.5) / 2.0;
            let u = (cos * x + sin * y) / scale[0] + f32::from(origin[0]);
            let v = (-sin * x + cos * y) / scale[1] + f32::from(origin[1]);
            if u >= 0.0 && v >= 0.0 && u < f32::from(size[0]) && v < f32::from(size[1]) {
                let sx = u.floor() as u32 + u32::from(uv[0]);
                let sy = v.floor() as u32 + u32::from(uv[1]);
                if sx < source.dimensions[0] && sy < source.dimensions[1] {
                    pixels[(py * dimensions[0] + px) as usize] =
                        source.pixels[(sy * source.dimensions[0] + sx) as usize];
                }
            }
        }
    }
    let key = TextureKey {
        id: FIRST_KEY + 0xffff_ffff,
        revision: u64::from(angle.to_bits()) + 1,
    };
    if !images.iter().any(|held| held.key == key) {
        images.push(OverlayImage {
            key,
            dimensions,
            pixels: pixels.into(),
            sdf: None,
        });
    }
    // The hand is pre-rotated into its own image, so it is always a plain quad.
    item.kind = lycoris_render::overlay::OverlayKind::Quad;
    item.rect = [
        f64::from(position[0]) + f64::from(low[0]),
        f64::from(position[1]) + f64::from(low[1]),
        f64::from(high[0] - low[0]),
        f64::from(high[1] - low[1]),
    ];
    item.texture = Some(TextureRef {
        key,
        uv: [0.0, 0.0, 1.0, 1.0],
    });
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/clock_window_draw/tests.rs"]
mod tests;
