//! Battle HUD and talk fence drawn from their live PAF primitive pools.
use lycoris_engine::combat::{presentation::BattleHudFrame, window_frame::BattleWindowFrame};
use lycoris_formats::paf;
use lycoris_render::{
    overlay::{self, OverlayImage, OverlayItem, TextureKey, TextureRef},
    paf_draw, sprites,
    view::DisplayMode,
};
use std::{cell::RefCell, io, sync::Arc};

/// One page decoded under one binding. Holding the page's `Arc` keeps its
/// address from being reused, so pointer equality means the same bytes.
struct DecodedPage {
    page: Arc<paf::TexturePageImage>,
    binding: paf::PageBinding,
    dimensions: [u32; 2],
    pixels: Arc<[[u8; 4]]>,
}

/// Upper bound on the texels kept decoded between pictures.
const DECODED_PAGE_TEXELS: usize = 8 * crate::live_message::MAX_PAGE_TEXELS;

thread_local! {
    /// Pages already decoded for the battle windows, kept while the frames
    /// still publish them, so a page is decoded once rather than per picture.
    static DECODED_PAGES: RefCell<Vec<DecodedPage>> = const { RefCell::new(Vec::new()) };
}

/// Drops decoded pages that `frame` no longer publishes.
fn retain_decoded_pages(frame: &BattleWindowFrame) {
    DECODED_PAGES.with_borrow_mut(|pages| {
        pages.retain(|decoded| {
            frame
                .textures
                .iter()
                .any(|texture| Arc::ptr_eq(&texture.image, &decoded.page))
        });
    });
}

/// Drops every decoded page; called for pictures without battle windows.
pub(crate) fn release_decoded_pages() {
    DECODED_PAGES.with_borrow_mut(Vec::clear);
}

/// `page` read through `binding` as the overlay image `key`, decoded only when
/// this page and binding are not already resident.
fn decoded_page(
    key: TextureKey,
    page: &Arc<paf::TexturePageImage>,
    binding: paf::PageBinding,
) -> io::Result<OverlayImage> {
    let resident = DECODED_PAGES.with_borrow(|pages| {
        pages
            .iter()
            .find(|decoded| decoded.binding == binding && Arc::ptr_eq(&decoded.page, page))
            .map(|decoded| (decoded.dimensions, decoded.pixels.clone()))
    });
    if let Some((dimensions, pixels)) = resident {
        return Ok(OverlayImage {
            key,
            dimensions,
            pixels,
            sdf: None,
        });
    }
    let rgba = page.rgba(
        &binding,
        crate::live_message::MAX_PAGE_BYTES,
        crate::live_message::MAX_PAGE_TEXELS,
        crate::live_message::MAX_PAGE_BYTES,
    )?;
    let image = OverlayImage::new(key, &rgba)?;
    DECODED_PAGES.with_borrow_mut(|pages| {
        let texels: usize = pages.iter().map(|decoded| decoded.pixels.len()).sum();
        if texels.saturating_add(image.pixels.len()) > DECODED_PAGE_TEXELS {
            pages.clear();
        }
        pages.push(DecodedPage {
            page: page.clone(),
            binding,
            dimensions: image.dimensions,
            pixels: image.pixels.clone(),
        });
    });
    Ok(image)
}

pub(crate) fn draw(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    frame: &BattleWindowFrame,
    display: DisplayMode,
) -> io::Result<()> {
    retain_decoded_pages(frame);
    let mut sequence = items
        .iter()
        .map(|item| item.sequence)
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    for hud in &frame.huds {
        draw_pose(
            items,
            images,
            frame,
            &hud.pose,
            Some(hud),
            0x18,
            display,
            &mut sequence,
        )?;
        if let Some(gauge) = &hud.kh2_mp {
            // A gauge that cannot draw is left out; the HUD still draws.
            if let Err(error) = crate::kh2_mp_gauge_draw::draw(
                items,
                images,
                frame,
                hud,
                gauge,
                display,
                &mut sequence,
            ) {
                static REPORTED: std::sync::Once = std::sync::Once::new();
                REPORTED.call_once(|| eprintln!("MP gauge left out: {error}"));
            }
        }
        if let Some(quads) = &hud.kh2_scan
            && let Err(error) =
                crate::kh2_scan_draw::draw(items, images, frame, quads, display, &mut sequence)
        {
            static REPORTED: std::sync::Once = std::sync::Once::new();
            REPORTED.call_once(|| eprintln!("Scan gauge left out: {error}"));
        }
    }
    if let Some(fence) = &frame.fence {
        // The fence helper's page is seeded with zero (system art).
        let start = items.len();
        draw_pose(items, images, frame, fence, None, 0, display, &mut sequence)?;
        // The fence helper is submitted at the default depth minus 0xF01001.
        // Its PAF sprites use local depth32, but sorting that against text50
        // reverses the helpers' submission order and paints the border over text.
        for item in &mut items[start..] {
            item.helper_priority = Some(overlay::PRIM_DEPTH_BASE - 0x00f0_1001);
        }
        // A bust-up on the right (placed there while the command menu
        // showed) has its fence mirrored across the screen to frame it.
        if frame.fence_right {
            for item in &mut items[start..] {
                if item.space != overlay::Space::Plane {
                    continue;
                }
                item.rect[0] = -(item.rect[0] + item.rect[2]);
                if let overlay::OverlayKind::ScriptSprite { points, .. } = &mut item.kind {
                    for point in points {
                        point[0] = (-f64::from_bits(point[0])).to_bits();
                    }
                } else if let Some(texture) = item.texture.as_mut() {
                    texture.uv.swap(0, 2);
                }
            }
        }
    }
    for primitive in &frame.primitives {
        if primitive.visible {
            let start = items.len();
            draw_pose(
                items,
                images,
                frame,
                &primitive.pose,
                None,
                0x18,
                display,
                &mut sequence,
            )?;
            // Damage numbers and status icons sit where the game's lens puts
            // them and keep only their own hide tests, so in Fit to window
            // they also show over side-area characters. Volty and tactics
            // windows are laid out in the composed frame.
            if primitive.world_anchored {
                for item in &mut items[start..] {
                    item.reach = overlay::Reach::World;
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn page(
    images: &mut Vec<OverlayImage>,
    frame: &BattleWindowFrame,
    slot: u16,
    binding: paf::PageBinding,
) -> io::Result<paf_draw::PageRef> {
    let texture = frame.texture(slot).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("battle window names unavailable texture slot {slot}"),
        )
    })?;
    let key = TextureKey {
        id: 0xb400_0000_0000_0000
            | (u64::from(slot) << 40)
            | (u64::from(binding.clut_block) << 20)
            | (u64::from(binding.psm) << 12)
            | (u64::from(binding.csa) << 4)
            | (u64::from(binding.tcc) << 2)
            | u64::from(binding.tfx),
        revision: u64::from(texture.identity),
    };
    let dimensions = if let Some(image) = images.iter().find(|image| image.key == key) {
        image.dimensions
    } else {
        let image = decoded_page(key, &texture.image, binding)?;
        let dimensions = image.dimensions;
        images.push(image);
        dimensions
    };
    Ok(paf_draw::PageRef { key, dimensions })
}

fn draw_pose(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    frame: &BattleWindowFrame,
    pose: &paf::Paf,
    hud: Option<&BattleHudFrame>,
    current_texture: u16,
    display: DisplayMode,
    sequence: &mut u32,
) -> io::Result<()> {
    let pool = pose.evaluate(0.0, [0, 0]);
    for (index, primitive) in pool.primitives.iter().enumerate() {
        let start = items.len();
        if let Some(hud) = hud {
            match index + 1 {
                10 | 11 => {
                    draw_number(
                        items,
                        images,
                        frame,
                        primitive,
                        hud.hp,
                        Some(hud.hp_max),
                        4,
                        sequence,
                    )?;
                    crate::camp_dynamic_draw::widen_native_primitive(
                        &mut items[start..],
                        display,
                        pose,
                        index,
                    );
                    continue;
                }
                12 | 13 => {
                    if hud.volty != 100 {
                        draw_number(
                            items, images, frame, primitive, hud.volty, None, 3, sequence,
                        )?;
                    }
                    crate::camp_dynamic_draw::widen_native_primitive(
                        &mut items[start..],
                        display,
                        pose,
                        index,
                    );
                    continue;
                }
                _ => {}
            }
        }
        if primitive.hidden(0) {
            continue;
        }
        let texture = if primitive.textured(0) {
            let word = primitive
                .page()
                .ok_or_else(|| io::Error::other("textured battle PAF object has no page word"))?;
            Some(page(
                images,
                frame,
                word.texture_slot(0, current_texture),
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
        overrides[index] = paf_draw::PrimitiveOverride {
            page: texture,
            ..Default::default()
        };
        if let Some(hud) = hud {
            let gauge = match index + 1 {
                6 => Some((hud.hp, hud.hp_max)),
                7 => Some((hud.volty, hud.volty_max)),
                8 => Some((hud.hp_before, hud.hp_max)),
                9 => Some((hud.volty_before, hud.volty_max)),
                _ => None,
            };
            if let Some((value, maximum)) = gauge {
                let [live_width, height] = primitive.size.unwrap_or([0; 2]);
                let width = hud.gauge_widths[index - 5].unwrap_or(live_width);
                match gauge_width(width, value, maximum)? {
                    None => overrides[index].hide = true,
                    Some(width) => overrides[index].size = Some([width, height]),
                }
            }
        }
        let draw = paf_draw::SequenceDraw {
            paf: pose,
            clock: 0.0,
            offset: [0, 0],
            seed: 0,
            priority: primitive.depth.unwrap_or(995) as u16,
            colour: None,
            scale: None,
            translate: [0, 0],
        };
        let composed = paf_draw::sequence_items_with(&draw, None, *sequence, &overrides)?;
        *sequence = paf_draw::next_sequence(*sequence, &composed);
        items.extend(composed.items);
        crate::camp_dynamic_draw::widen_native_primitive(&mut items[start..], display, pose, index);
    }
    Ok(())
}

fn unsigned_float(value: u32) -> f32 {
    if value & 0x8000_0000 == 0 {
        value as f32
    } else {
        (((value >> 1) | (value & 1)) as f32) * 2.0
    }
}

/// Gauge fill width: zero hides; the single-precision width conversion truncates.
pub(crate) fn gauge_width(width: u16, value: u32, maximum: u32) -> io::Result<Option<u16>> {
    if value == 0 {
        return Ok(None);
    }
    let pixels = f32::from(width) * (unsigned_float(value) / unsigned_float(maximum));
    if !pixels.is_finite() || !(0.0..2_147_483_648.0).contains(&pixels) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "battle gauge width out of range",
        ));
    }
    Ok(Some((pixels as i32) as u16))
}

pub(crate) fn draw_number(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    frame: &BattleWindowFrame,
    primitive: &paf::Primitive,
    value: u32,
    maximum: Option<u32>,
    digits: u8,
    sequence: &mut u32,
) -> io::Result<()> {
    let scale = primitive.scale.unwrap_or([1.0, 1.0]);
    let position = primitive.position.unwrap_or([0, 0]);
    // Hero number glyphs: U0=0, V0=224, separator U=200, V=224, digits 20x32,
    // PSMT4HH (44), CLUT4, texture slot 0x18.
    let binding = paf::TexturePage::from_word(0x0041_2c18).binding(paf::PSMT8H);
    let page = page(images, frame, 0x18, binding)?;
    let strip = match maximum {
        Some(maximum) => lycoris_engine::message::camp_windows::number_fraction(
            i64::from(value),
            i64::from(maximum),
            digits,
            scale[1],
        ),
        None => {
            lycoris_engine::message::camp_windows::number_digits(i64::from(value), digits, scale[0])
        }
    };
    for digit in strip.into_iter().filter(|digit| !digit.hidden) {
        let uv = sprites::page_uv([digit.u, 224], [20, 32], page.dimensions)?;
        let x = position[0].wrapping_add(digit.x as i16);
        // The source origin is copied to every
        // digit; Volty's authored (20,24) centers it in the circular socket.
        let rect = sprites::plane_sprite(
            [x, position[1]],
            primitive.origin.unwrap_or([0, 0]),
            [20, 32],
            scale,
        )
        .rect;
        let mut item = overlay::plane_quad(
            rect,
            primitive.colours.unwrap_or([0x8080_8080; 4]),
            Some(TextureRef { key: page.key, uv }),
            primitive.depth.unwrap_or(995) as u16,
            *sequence,
        );
        item.alpha = overlay::fade_alpha();
        item.blend = lycoris_render::blend::BlendMode::Alpha;
        items.push(item);
        *sequence = sequence.saturating_add(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gauge_truncates_and_hides_zero() {
        assert_eq!(gauge_width(280, 1, 3).unwrap(), Some(93));
        assert_eq!(gauge_width(280, 0, 0).unwrap(), None);
        assert_eq!(gauge_width(280, u32::MAX, u32::MAX).unwrap(), Some(280));
        assert!(gauge_width(280, 1, 0).is_err());
    }
}

#[cfg(test)]
#[path = "../tests/unit/battle_window_draw/page_cache_tests.rs"]
mod page_cache_tests;
