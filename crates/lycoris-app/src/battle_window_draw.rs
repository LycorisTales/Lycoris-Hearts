//! Battle HUD and talk fence drawn from their live native PAF primitive pools.
use lycoris_engine::combat::{presentation::BattleHudFrame, window_frame::BattleWindowFrame};
use lycoris_formats::paf;
use lycoris_render::{
    overlay::{self, OverlayImage, OverlayItem, TextureKey, TextureRef},
    paf_draw, sprites,
    view::DisplayMode,
};
use std::io;

pub(crate) fn draw(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    frame: &BattleWindowFrame,
    display: DisplayMode,
) -> io::Result<()> {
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
    }
    if let Some(fence) = &frame.fence {
        // FenceIn2ED0E8 seeds its helper's page with zero (system art).
        let start = items.len();
        draw_pose(items, images, frame, fence, None, 0, display, &mut sequence)?;
        // FenceIn2ED0DC..F8 submits this helper at gnDefaultZ-0xF01001.
        // Its PAF sprites use local depth32, but sorting that against text50
        // reverses the native helper order and paints the border over text.
        for item in &mut items[start..] {
            item.helper_priority = Some(overlay::PRIM_DEPTH_BASE - 0x00f0_1001);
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
            // Damage numbers and status icons sit where the retail lens puts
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
        let rgba = texture.image.rgba(
            &binding,
            crate::live_message::MAX_PAGE_BYTES,
            crate::live_message::MAX_PAGE_TEXELS,
            crate::live_message::MAX_PAGE_BYTES,
        )?;
        let dimensions = rgba.dimensions;
        images.push(OverlayImage::new(key, &rgba)?);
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

/// USA321B70: zero hides; the single-precision width conversion truncates.
pub(crate) fn gauge_width(width: u16, value: u32, maximum: u32) -> io::Result<Option<u16>> {
    if value == 0 {
        return Ok(None);
    }
    let pixels = f32::from(width) * (unsigned_float(value) / unsigned_float(maximum));
    if !pixels.is_finite() || !(0.0..2_147_483_648.0).contains(&pixels) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "battle gauge has an unqualified native width conversion",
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
    // USA s_HeroNumberTexInfo: U0=0,V0=224,separatorU=200,V=224,
    // digit20x32,PSMT4HH(44),CLUT4, native texture slot0x18.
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
        // ReflectSpriteState322470/78 copies the source origin to every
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
    fn gauge_truncates_and_hides_native_zero() {
        assert_eq!(gauge_width(280, 1, 3).unwrap(), Some(93));
        assert_eq!(gauge_width(280, 0, 0).unwrap(), None);
        assert_eq!(gauge_width(280, u32::MAX, u32::MAX).unwrap(), Some(280));
        assert!(gauge_width(280, 1, 0).is_err());
    }
}
