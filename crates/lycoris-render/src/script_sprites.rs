use crate::{
    blend::{BlendMode, GsAlpha},
    overlay::{ColourScale, OverlayItem, OverlayKind, Space},
};
use lycoris_engine::script_sprites::PublishedSprite;
use std::io;

pub fn overlay_item(published: &PublishedSprite) -> io::Result<Option<OverlayItem>> {
    overlay_item_for_display(published, false)
}
fn overlay_item_for_display(
    published: &PublishedSprite,
    widescreen: bool,
) -> io::Result<Option<OverlayItem>> {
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
    let points = std::array::from_fn(|i| {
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

    let points = points.map(|mut point| {
        if widescreen && sprite.attribute & 0x0800_0000 != 0 {
            point[0] =
                f64::from(f64::from_bits(point[0]) as f32 * f32::from_bits(0x3f3f_d9a1)).to_bits();
        }
        point
    });
    if width == 0.0 || height == 0.0 {
        return Ok(None);
    }
    let alpha = GsAlpha::from_raw(u32::from(sprite.alpha[0]));
    let blend = if sprite.attribute & 0x4000_0000 != 0 {
        BlendMode::classify_checked(if alpha.c == 2 {
            GsAlpha::from_raw(alpha.raw & !0x30)
        } else {
            alpha
        })?
    } else {
        BlendMode::Opaque
    };
    Ok(Some(OverlayItem {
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
        },
        priority,
        sequence: published.sequence,
        space: Space::Plane,
        rect: [x, y, width, height],
        corners,
        texture: None,
        alpha,
        blend,
        scale: ColourScale::Direct255,
        note: None,
    }))
}

pub type TextureCache = std::collections::BTreeMap<(u64, u64), crate::overlay::OverlayImage>;
pub fn compose(
    published: &PublishedSprite,
    cache: &mut TextureCache,
    widescreen: bool,
) -> io::Result<Option<(OverlayItem, Option<crate::overlay::OverlayImage>)>> {
    let Some(mut item) = overlay_item_for_display(published, widescreen)? else {
        return Ok(None);
    };
    if !published.sprite.textured() {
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
    item.texture = Some(crate::overlay::TextureRef { key, uv });
    item.scale = ColourScale::Modulate128;
    Ok(Some((item, Some(image))))
}

#[cfg(test)]
#[path = "../tests/unit/script_sprites/tests.rs"]
mod tests;
