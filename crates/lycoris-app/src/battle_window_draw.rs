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
    use lycoris_engine::combat::window_frame::BattleWindowTexture;
    use std::sync::Arc;

    fn page_fixture(
        slot: u16,
        binding: paf::PageBinding,
    ) -> io::Result<(BattleWindowFrame, Vec<OverlayImage>)> {
        // Geometry-only regression: a retained page owner plus its already
        // uploaded atlas exercises the real battle drawing/cache resolver.
        let mut bytes = vec![0; 0xf0];
        bytes[..4].copy_from_slice(b"FIS\0");
        bytes[0x10..0x12].copy_from_slice(&0x1004u16.to_le_bytes());
        bytes[0x1c..0x20].copy_from_slice(&0x30u32.to_le_bytes());
        bytes[0x40..0x44].copy_from_slice(&[2, 0, 2, 0]);
        bytes[0x44..0x48].copy_from_slice(&16u32.to_le_bytes());
        bytes[0x48..0x4c].copy_from_slice(&0x50u32.to_le_bytes());
        let image = Arc::new(paf::TexturePageImage::new(bytes, 0, 16)?);
        let key = TextureKey {
            id: 0xb400_0000_0000_0000
                | (u64::from(slot) << 40)
                | (u64::from(binding.clut_block) << 20)
                | (u64::from(binding.psm) << 12)
                | (u64::from(binding.csa) << 4)
                | (u64::from(binding.tcc) << 2)
                | u64::from(binding.tfx),
            revision: 7,
        };
        Ok((
            BattleWindowFrame {
                huds: vec![],
                fence: None,
                primitives: vec![],
                menus: vec![],
                results: vec![],
                textures: vec![BattleWindowTexture {
                    slot,
                    identity: 7,
                    image,
                }],
            },
            vec![OverlayImage {
                key,
                dimensions: [256, 256],
                pixels: vec![[0; 4]; 256 * 256].into(),
                sdf: None,
            }],
        ))
    }

    #[test]
    fn volty_digits_keep_authored_origin_while_hp_origin_stays_zero() -> io::Result<()> {
        let binding = paf::TexturePage::from_word(0x0041_2c18).binding(paf::PSMT8H);
        let (frame, mut images) = page_fixture(0x18, binding)?;
        let mut primitive = paf::Primitive {
            position: Some([100, 50]),
            origin: Some([20, 24]),
            scale: Some([0.75; 2]),
            ..Default::default()
        };
        let mut items = Vec::new();
        draw_number(
            &mut items,
            &mut images,
            &frame,
            &primitive,
            50,
            None,
            3,
            &mut 0,
        )?;
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].rect, [100.0, 32.0, 15.0, 24.0]);
        assert_eq!(items[1].rect, [115.0, 32.0, 15.0, 24.0]);
        primitive.origin = Some([0, 0]);
        primitive.scale = Some([0.625; 2]);
        items.clear();
        draw_number(
            &mut items,
            &mut images,
            &frame,
            &primitive,
            50,
            Some(100),
            4,
            &mut 0,
        )?;
        assert_eq!(items[0].rect, [124.0, 50.0, 12.0, 20.0]);
        Ok(())
    }

    #[test]
    fn fence_page_keep_uses_system_art_and_absolute_menu_page_one_stays_absolute() -> io::Result<()>
    {
        for (raw, slot, current) in [(0x0021_2cff, 0, 0), (0x0051_2401, 1, 0x18)] {
            let binding = paf::TexturePage::from_word(raw).binding(paf::PSMT8H);
            let (frame, mut images) = page_fixture(slot, binding)?;
            let pose = paf::Sequence {
                clock: 0.0,
                offset: [0; 2],
                scratch_records: 0,
                primitives: vec![paf::Primitive {
                    masked_word: 0x1000_0000,
                    masked_word_written: true,
                    attribute_mask: u32::MAX,
                    position: Some([0; 2]),
                    origin: Some([0; 2]),
                    size: Some([16; 2]),
                    source_uv: Some([0; 2]),
                    scale: Some([1.0; 2]),
                    texture_page: Some(raw),
                    colours: Some([0x8080_8080; 4]),
                    ..Default::default()
                }],
            }
            .snapshot();
            let mut items = Vec::new();
            draw_pose(
                &mut items,
                &mut images,
                &frame,
                &pose,
                None,
                current,
                DisplayMode::FourThree,
                &mut 0,
            )?;
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].texture.unwrap().key, images[0].key);
            let mut missing = frame.clone();
            missing.textures.clear();
            assert!(
                draw_pose(
                    &mut vec![],
                    &mut images,
                    &missing,
                    &pose,
                    None,
                    current,
                    DisplayMode::FourThree,
                    &mut 0
                )
                .is_err()
            );
        }
        Ok(())
    }

    #[test]
    fn gauge_truncates_and_hides_native_zero() {
        assert_eq!(gauge_width(280, 1, 3).unwrap(), Some(93));
        assert_eq!(gauge_width(280, 0, 0).unwrap(), None);
        assert_eq!(gauge_width(280, u32::MAX, u32::MAX).unwrap(), Some(280));
        assert!(gauge_width(280, 1, 0).is_err());
    }

    #[test]
    #[ignore = "requires original USA LYCORIS_GAME_PATH; source talk fence ordering"]
    fn real_talk_fence_draws_below_dialogue_in_both_display_modes() -> io::Result<()> {
        let path = std::env::var_os("LYCORIS_GAME_PATH")
            .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
        let source = lycoris_formats::source::open_source(
            std::path::Path::new(&path),
            lycoris_formats::source::DEFAULT_READ_LIMIT,
        )?;
        let archive = paf::read_archive(source.as_ref(), 2, 32 * 1024 * 1024)?
            .ok_or_else(|| io::Error::other("system PAF2 missing"))?;
        // FenceIn (USA2ED000) selects these members of resident PAF slot3.
        for (member, display) in [(5, DisplayMode::FourThree), (6, DisplayMode::SixteenNine)] {
            let fence = archive
                .member(member, &Default::default())?
                .ok_or_else(|| io::Error::other("talk fence member missing"))?;
            let pool = fence.evaluate(f32::from(fence.duration) / 2.0, [0; 2]);
            let binding = pool
                .primitives
                .iter()
                .find_map(|primitive| primitive.page())
                .ok_or_else(|| io::Error::other("talk fence page missing"))?
                .binding(paf::PSMT8H);
            let (mut frame, mut images) = page_fixture(0, binding)?;
            frame.fence = Some(Arc::new(pool.snapshot()));
            let mut items = Vec::new();
            draw(&mut items, &mut images, &frame, display)?;
            let fence_count = items.len();
            assert_eq!(fence_count, 4, "member {member}");
            assert!(items.iter().all(|item| item.priority == 32));
            let rect = overlay::PlaneRect {
                x: -200,
                y: 120,
                width: 400,
                height: 80,
            };
            items.push(overlay::glyph_quad(
                rect,
                0x8080_8080,
                TextureRef {
                    key: images[0].key,
                    uv: [0.0, 0.0, 1.0, 1.0],
                },
                100,
            ));
            items.push(overlay::fade_quad([0x8000_0000; 4], 101));
            overlay::submission_order(&mut items);
            assert!(
                items[..fence_count]
                    .iter()
                    .all(|item| item.helper_priority == Some(0x000f_effe))
            );
            assert_eq!(items[fence_count].kind, overlay::OverlayKind::Glyph);
            assert_eq!(items[fence_count + 1].kind, overlay::OverlayKind::FadeQuad);
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires original USA LYCORIS_GAME_PATH; numeric PAF through battle overlay"]
    fn real_damage_styles_emit_flat_palette_and_preserve_authored_shadows() -> io::Result<()> {
        use lycoris_engine::{
            actors::ActorId,
            combat::presentation::{BattleDamageNumber, BattleDamageRequest},
        };
        let path = std::env::var_os("LYCORIS_GAME_PATH")
            .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
        let source = lycoris_formats::source::open_source(
            std::path::Path::new(&path),
            lycoris_formats::source::DEFAULT_READ_LIMIT,
        )?;
        let archive = paf::read_archive(source.as_ref(), 4, 32 * 1024 * 1024)?
            .ok_or_else(|| io::Error::other("battle PAF4 missing"))?;
        let numeric = Arc::new(
            archive
                .member(0xa, &Default::default())?
                .ok_or_else(|| io::Error::other("numeric PAF A missing"))?,
        );
        assert_eq!((numeric.duration, numeric.primitive_count), (31, 8));
        let initial = numeric.evaluate(0.0, [0; 2]);
        assert_eq!(initial.primitives[0].colours, Some([0x8080_8080; 4]));
        assert_eq!(initial.primitives[1].colours, Some([0x281e_4605; 4]));
        let binding = initial.primitives[0].page().unwrap().binding(paf::PSMT8H);
        for (style, colour) in [
            0x8080_8080,
            0x8023_46af,
            0x808c_8c8c,
            0x8030_a28a,
            0x80a2_8264,
        ]
        .into_iter()
        .enumerate()
        {
            let request = BattleDamageRequest {
                actor: ActorId {
                    index: 1,
                    generation: 1,
                },
                value: 1234,
                style: style as u8,
                delay: 0.0,
                capture_time: -1.0,
            };
            // Play samples timestamp zero, then native BaseRun advances by
            // the live sync. Zero sync would finish this one-shot handle at
            // the lower boundary (USA309A24..30) before our first advance.
            let mut number = BattleDamageNumber::new(request, numeric.clone(), 1.0)?;
            let (mut frame, mut images) = page_fixture(0x18, binding)?;
            for tick in 0..numeric.duration {
                assert!(!number.window.idle(), "style={style} tick={tick}");
                frame.primitives = vec![number.frame()];
                let mut items = Vec::new();
                draw(&mut items, &mut images, &frame, DisplayMode::FourThree)?;
                assert_eq!(items.len(), 8, "style={style} tick={tick}");
                let authored = numeric.evaluate(f32::from(tick), [0; 2]);
                for (index, item) in items.iter().enumerate() {
                    let source_colour = authored.primitives[index].colours.unwrap()[0];
                    let expected = if index % 2 == 0 {
                        (source_colour & 0xff00_0000) | (colour & 0x00ff_ffff)
                    } else {
                        source_colour
                    };
                    assert_eq!(
                        item.corners,
                        [expected; 4],
                        "flat CSpriteG style={style} tick={tick} object={}",
                        index + 1
                    );
                }
                number.window.run(1.0);
            }
            assert!(
                number.window.idle(),
                "numeric PAF completes its one-shot cycle"
            );
        }
        let miss = Arc::new(
            archive
                .member(0xc, &Default::default())?
                .ok_or_else(|| io::Error::other("MISS PAF C missing"))?,
        );
        let request = BattleDamageRequest {
            actor: ActorId {
                index: 1,
                generation: 1,
            },
            value: -1,
            style: 4,
            delay: 0.0,
            capture_time: -1.0,
        };
        let number = BattleDamageNumber::new(request, miss.clone(), 1.0)?;
        assert_eq!(
            number.window.primitives()[0].colours,
            miss.evaluate(0.0, [0; 2]).primitives[0].colours,
            "MISS keeps source colours instead of numeric style"
        );
        Ok(())
    }
}
