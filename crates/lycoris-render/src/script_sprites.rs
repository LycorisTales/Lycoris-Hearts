use crate::{
    blend::{BlendMode, GsAlpha},
    overlay::{ColourScale, OverlayItem, OverlayKind, Space},
};
use lycoris_engine::script_sprites::{PacketDraw, PublishedSprite};
use std::io;

/// One sprite's item and what its GS packet draws.
struct Packet {
    item: OverlayItem,
    draw: PacketDraw,
    /// A packet SPRITE whose v2 lies right of v3: U runs right to left.
    mirrored: bool,
}

pub fn overlay_item(published: &PublishedSprite) -> io::Result<Option<OverlayItem>> {
    overlay_item_for_display(published, false)
}
fn overlay_item_for_display(
    published: &PublishedSprite,
    widescreen: bool,
) -> io::Result<Option<OverlayItem>> {
    Ok(packet_item(published, widescreen)?.map(|packet| packet.item))
}
fn packet_item(published: &PublishedSprite, widescreen: bool) -> io::Result<Option<Packet>> {
    if !published.visible() {
        return Ok(None);
    }
    let sprite = published.sprite;
    let priority = u16::try_from(published.group_priority).map_err(|_| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "script sprite helper priority exceeds overlay range",
        )
    })?;
    if !sprite
        .scale
        .into_iter()
        .chain([sprite.rotation])
        .all(f32::is_finite)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "non-finite script sprite geometry",
        ));
    }

    let extent = std::array::from_fn::<_, 2, _>(|i| {
        (f32::from(sprite.size[i]) * sprite.scale[i].abs()).trunc()
    });
    let origin = std::array::from_fn::<_, 2, _>(|i| {
        (f32::from(sprite.origin[i]) * sprite.scale[i].abs()).trunc()
    });
    let [width, height] = extent.map(f64::from);
    let x = f64::from(f32::from(sprite.position[0]) - origin[0]);
    let y = f64::from(f32::from(sprite.position[1]) - origin[1]);
    let corners = sprite.corners;

    let [cos, sin] = if sprite.rotation == 0.0 {
        [1.0, 0.0]
    } else {
        lycoris_engine::head_look::precious_sincos(sprite.rotation)?
    };
    let points: [[u64; 2]; 4] = std::array::from_fn(|i| {
        let edge = std::array::from_fn::<_, 2, _>(|axis| {
            let high = ((i >> axis) & 1 != 0) ^ (sprite.scale[axis] < 0.0);
            (if high { extent[axis] } else { 0.0 }) - origin[axis]
        });
        let [lx, ly] = edge;
        // Native precious_sincosf Z/W lanes: x*cos+y*sin, y*cos-x*sin.
        [
            f64::from(f32::from(sprite.position[0]) + (lx * cos + ly * sin).trunc()).to_bits(),
            f64::from(f32::from(sprite.position[1]) + (ly * cos - lx * sin).trunc()).to_bits(),
        ]
    });

    // Vertex 1 is the second strip corner (+0x50, SetSprite 3107C8).
    let vertex1_x = f64::from_bits(points[1][0]) as i32;
    let points = points.map(|mut point| {
        if widescreen && sprite.attribute & 0x0800_0000 != 0 {
            point[0] =
                f64::from(f64::from_bits(point[0]) as f32 * f32::from_bits(0x3f3f_d9a1)).to_bits();
        }
        point
    });
    let draw = published.packet_draw(vertex1_x, widescreen)?;
    // A packet SPRITE spans v2 and v3, which rotation separates even when
    // the quad itself has no area.
    if (width == 0.0 || height == 0.0) && !matches!(draw, PacketDraw::Sprite { .. }) {
        return Ok(None);
    }
    let mut mirrored = false;
    let (points, corners, rect, blended) = match draw {
        PacketDraw::Strip => (
            points,
            corners,
            [x, y, width, height],
            sprite.attribute & 0x4000_0000 != 0,
        ),
        PacketDraw::Nothing => return Ok(None),
        // The overlay draws corners (0,1,2) and (1,3,2): a collapsed first
        // triangle leaves v0, v2, v3 in the second, and the UV window's U
        // swap in `compose` gives corner 1 v0's UV and corners 3/2 v2's/v3's.
        PacketDraw::WithoutVertex1 => (
            [points[0], points[0], points[3], points[2]],
            [corners[0], corners[0], corners[3], corners[2]],
            [x, y, width, height],
            sprite.attribute & 0x4000_0000 != 0,
        ),
        // A GS SPRITE fills the box its two corners span, flat in the
        // kicking vertex's colour.
        PacketDraw::Sprite { prim } => {
            let [x2, y2] = points[2].map(f64::from_bits);
            let [x3, y3] = points[3].map(f64::from_bits);
            if x2 == x3 || y2 == y3 {
                return Ok(None);
            }
            mirrored = x2 > x3;
            let [left, right] = [x2.min(x3), x2.max(x3)];
            let [top, bottom] = [y2.min(y3), y2.max(y3)];
            (
                [[left, top], [right, top], [left, bottom], [right, bottom]]
                    .map(|point| point.map(f64::to_bits)),
                [corners[3]; 4],
                [left, top, right - left, bottom - top],
                prim & 0x40 != 0,
            )
        }
    };
    let alpha = GsAlpha::from_raw(u32::from(sprite.alpha[0]));
    let blend = if blended {
        BlendMode::classify_checked(if alpha.c == 2 {
            GsAlpha::from_raw(alpha.raw & !0x30)
        } else {
            alpha
        })?
    } else {
        BlendMode::Opaque
    };
    let item = OverlayItem {
        reach: crate::overlay::Reach::Layout,
        helper_priority: None,
        kind: OverlayKind::ScriptSprite {
            points,
            filter: sprite.texture_param & 3,
            alpha_fix: if alpha.c == 2 {
                Some(sprite.alpha[1])
            } else {
                None
            },
            tfx: sprite.texture_page.map_or(0, |p| p.binding.tfx),
            tcc: sprite.texture_page.map_or(1, |p| p.binding.tcc),
            window: None,
        },
        priority,
        sequence: published.sequence,
        space: Space::Plane,
        rect,
        corners,
        texture: None,
        alpha,
        blend,
        scale: ColourScale::Direct255,
        note: None,
    };
    Ok(Some(Packet {
        item,
        draw,
        mirrored,
    }))
}

pub type TextureCache = std::collections::BTreeMap<(u64, u64), crate::overlay::OverlayImage>;
pub fn compose(
    published: &PublishedSprite,
    cache: &mut TextureCache,
    widescreen: bool,
) -> io::Result<Option<(OverlayItem, Option<crate::overlay::OverlayImage>)>> {
    let Some(Packet {
        mut item,
        draw,
        mirrored,
    }) = packet_item(published, widescreen)?
    else {
        return Ok(None);
    };
    // A packet SPRITE textures by its own PRIM's TME (FST checked by the
    // engine); the strip's PRIM follows the attribute (SetAttribute 30DEC0).
    let textured = match draw {
        PacketDraw::Sprite { prim } => prim & 0x10 != 0,
        _ => published.sprite.textured(),
    };
    if !textured {
        // An upright flat sheet may be a flash or tint over the whole
        // picture; `Reach::Cover` carries it out only when it hides it all.
        // The three-vertex packet is a triangle and never does.
        if published.sprite.rotation == 0.0 && !matches!(draw, PacketDraw::WithoutVertex1) {
            item.reach = crate::overlay::Reach::Cover;
        }
        return Ok(Some((item, None)));
    }
    let page = published
        .texture
        .as_ref()
        .ok_or_else(|| io::Error::other("script sprite texture slot is not resident"))?;
    let selected = published
        .sprite
        .texture_page
        .ok_or_else(|| io::Error::other("textured script sprite has no MakeTexturePage binding"))?;
    let budget = 32 * 1024 * 1024;
    let binding = selected.binding.binding(page.image(budget)?.psm as u8);
    let key = crate::overlay::TextureKey {
        id: 0x5350_0000_0000_0000
            | (u64::from(published.texture_identity) << 24)
            | (u64::from(binding.psm) << 16)
            | u64::from(selected.binding.selector & 0xffff),
        revision: u64::from(binding.tcc) | (u64::from(binding.tfx) << 8),
    };
    if !cache.contains_key(&(key.id, key.revision)) {
        let rgba = page.rgba(&binding, budget, 4 * 1024 * 1024, budget)?;
        if cache.len() >= 64 {
            cache.clear();
        }
        cache.insert(
            (key.id, key.revision),
            crate::overlay::OverlayImage::new(key, &rgba)?,
        );
    }
    let image = cache
        .get(&(key.id, key.revision))
        .ok_or_else(|| io::Error::other("sprite texture cache insertion failed"))?
        .clone();
    let uv = crate::sprites::page_uv(
        published.sprite.source_uv,
        published.sprite.size,
        image.dimensions,
    )?;
    let uv = match draw {
        PacketDraw::WithoutVertex1 => [uv[2], uv[1], uv[0], uv[3]],
        // SetSprite gives v2 (u, v+h) and v3 (u+w, v+h) (310200..310230), so
        // the SPRITE reads the one row V = v+h: point sampling takes that
        // row, the TEX1_2 MMAG bilinear (LOD 0 under LCM 1) halves it with
        // the row above.
        PacketDraw::Sprite { .. } => {
            let [_, [_, row]] =
                crate::sprites::sprite_uv_texels(published.sprite.source_uv, published.sprite.size);
            let centre = if published.sprite.texture_param & 1 != 0 {
                0.0
            } else {
                0.5
            };
            let v = (row as f32 + centre) / image.dimensions[1] as f32;
            if mirrored {
                [uv[2], v, uv[0], v]
            } else {
                [uv[0], v, uv[2], v]
            }
        }
        _ => uv,
    };
    item.texture = Some(crate::overlay::TextureRef { key, uv });
    item.scale = ColourScale::Modulate128;
    Ok(Some((item, Some(image))))
}

#[cfg(test)]
#[path = "../tests/unit/script_sprites/tests.rs"]
mod tests;
