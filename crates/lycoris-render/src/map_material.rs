use crate::pose::{PaletteWrite, TextureWrite};
use lycoris_assets::{material_animation::ScrollAnimation, texture_animation};
use lycoris_formats::{
    chain::Segment, fis::RgbaImage, palette_morph, reader::Reader, texture, texture_order,
};
use std::io;

/// Immutable material result retained with a prepared draw, before GPU upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnimatedBinding {
    pub texture: Option<usize>,
    pub scrolls: Vec<ScrollAnimation>,
}

/// A retained native texture-animation value addressed by its FPS attachment record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveTextureValue {
    Scroll([i32; 2]),
    Order(i32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveTextureRecord {
    /// FPS payload-relative attachment offset.
    pub offset: usize,
    pub value: LiveTextureValue,
}

/// Resolve retained per-record values, preserving duplicate IDs and attachment order.
/// An exact record address is necessary: native controllers retain their bound pointer.
pub fn binding_live(
    package: &[u8],
    segment: &Segment<'_>,
    entries: &[texture::Entry<'_>],
    slot: u32,
    live: &[LiveTextureRecord],
) -> io::Result<Option<AnimatedBinding>> {
    if live.is_empty() {
        return Ok(None);
    }
    let mut scrolls = Vec::new();
    let mut selected = None;
    let scroll_records = texture_order::scroll_records(segment, 65536)?;
    let order_records = texture_order::order_records(segment, 65536)?;
    for row in live {
        match row.value {
            LiveTextureValue::Scroll(counters) => {
                let (index, record) = scroll_records
                    .iter()
                    .enumerate()
                    .find(|(_, record)| record.offset == row.offset)
                    .ok_or_else(|| io::Error::other("retained scroll has no FPS attachment"))?;
                if record.slot as u32 != slot {
                    continue;
                }
                let mut animation = ScrollAnimation::new(
                    *record,
                    u8::try_from(index + 1).map_err(io::Error::other)?,
                );
                animation.write_counter(0, counters[0]);
                animation.write_counter(1, counters[1]);
                scrolls.push(animation);
            }
            LiveTextureValue::Order(frame) => {
                let record = order_records
                    .iter()
                    .find(|record| record.offset == row.offset)
                    .ok_or_else(|| io::Error::other("retained order has no FPS attachment"))?;
                if record.slot as u32 != slot {
                    continue;
                }
                let entry = texture::by_id(entries, slot)?;
                let linked = match entry.image {
                    texture::ImageReference::ClutHeader { package_offset } if entry.kind != 0 => {
                        Some(package_offset)
                    }
                    _ => None,
                };
                if let Some(order) = texture_order::find_attachment(
                    package,
                    entry.package_offset,
                    linked,
                    false,
                    65536,
                    65536,
                )? {
                    let index = texture_animation::texture_order_index(
                        frame,
                        order.span,
                        order.mode,
                        &order.durations,
                    )?;
                    selected = Some(*order.textures.get(index).ok_or_else(|| {
                        io::Error::other(
                            "SetTexture 0x0027F8D0: selected texture outside FISA pointer table",
                        )
                    })?);
                }
            }
        }
    }
    Ok(
        (selected.is_some() || !scrolls.is_empty()).then_some(AnimatedBinding {
            texture: selected,
            scrolls,
        }),
    )
}

pub fn texture_name(package: &[u8], entry: &texture::Entry<'_>) -> io::Result<[u32; 2]> {
    match entry.image {
        texture::ImageReference::Named(name) => Ok(name),
        texture::ImageReference::ClutHeader { package_offset } => {
            let r = Reader::new(package);
            Ok([
                r.u32(package_offset + 4).map_err(io::Error::other)?,
                r.u32(package_offset + 8).map_err(io::Error::other)?,
            ])
        }
        texture::ImageReference::Unsupported { .. } => Err(io::Error::other(
            "GetTextureName 0x00244650: unsupported texture reference",
        )),
    }
}

pub fn palette_records(
    package: &[u8],
    segment: &Segment<'_>,
    entries: &[texture::Entry<'_>],
    node: usize,
    writes: &[PaletteWrite],
) -> io::Result<Vec<palette_morph::RecordLiveValue>> {
    let relevant: Vec<_> = writes.iter().filter(|write| write.node == node).collect();
    if relevant.is_empty() {
        return Ok(Vec::new());
    }
    let records = palette_morph::records(segment, 65536)?;
    let mut values = vec![None; records.len()];
    for write in relevant {
        for (index, record) in records.iter().enumerate() {
            if i32::from(record.variant) != write.variant {
                continue;
            }
            let Ok(entry) = texture::by_id(entries, record.slot as u32) else {
                continue;
            };
            if texture_name(package, entry)? == write.name {
                values[index] = Some(write.value);
                break;
            }
        }
    }
    Ok(records
        .iter()
        .zip(values)
        .filter_map(|(record, value)| {
            value.map(|value| palette_morph::RecordLiveValue::new(record.offset, value))
        })
        .collect())
}

pub fn binding(
    package: &[u8],
    segment: &Segment<'_>,
    entries: &[texture::Entry<'_>],
    node: usize,
    slot: u32,
    writes: &[TextureWrite],
) -> io::Result<Option<AnimatedBinding>> {
    if !writes.iter().any(|write| write.node == node) {
        return Ok(None);
    }
    let mut scrolls: Vec<_> = texture_order::scroll_records(segment, 65536)?
        .into_iter()
        .enumerate()
        .map(|(index, record)| ScrollAnimation::new(record, (index + 1) as u8))
        .collect();
    let orders = texture_order::order_records(segment, 65536)?;
    let mut frames = vec![None; orders.len()];
    let mut touched_scroll = vec![false; scrolls.len()];
    for write in writes.iter().filter(|write| write.node == node) {
        match write.type_id {
            30..=32 => {
                for (index, scroll) in scrolls.iter_mut().enumerate() {
                    let entry = texture::by_id(entries, scroll.record.slot as u32)?;
                    if texture_name(package, entry)? == write.name {
                        scroll.write_counter(
                            write.axis,
                            texture_animation::controller_frame(write.value, true)?,
                        );
                        touched_scroll[index] = true;
                        break;
                    }
                }
            }
            33..=36 => {
                for (index, order) in orders.iter().enumerate() {
                    let entry = texture::by_id(entries, order.slot as u32)?;
                    if texture_name(package, entry)? == write.name {
                        frames[index] = texture_animation::frame_dispatch(
                            write.type_id as u16,
                            0,
                            0,
                            0,
                            write.value,
                            write.value,
                        )?
                        .frame;
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    let mut selected = None;
    for (order, frame) in orders.iter().zip(frames) {
        if order.slot as u32 != slot {
            continue;
        }
        let Some(frame) = frame else {
            continue;
        };
        let entry = texture::by_id(entries, slot)?;
        let linked = match entry.image {
            texture::ImageReference::ClutHeader { package_offset } if entry.kind != 0 => {
                Some(package_offset)
            }
            _ => None,
        };
        if let Some(order) = texture_order::find_attachment(
            package,
            entry.package_offset,
            linked,
            false,
            65536,
            65536,
        )? {
            let index = texture_animation::texture_order_index(
                frame,
                order.span,
                order.mode,
                &order.durations,
            )?;

            selected = Some(*order.textures.get(index).ok_or_else(|| {
                io::Error::other(
                    "SetTexture 0x0027F8D0: selected texture outside FISA pointer table",
                )
            })?);
        }
    }
    let scrolls: Vec<_> = scrolls
        .into_iter()
        .zip(touched_scroll)
        .filter_map(|(scroll, touched)| {
            (touched && scroll.record.slot as u32 == slot).then_some(scroll)
        })
        .collect();
    Ok(
        (selected.is_some() || !scrolls.is_empty()).then_some(AnimatedBinding {
            texture: selected,
            scrolls,
        }),
    )
}

pub fn scroll_image(image: &mut RgbaImage, scroll: &ScrollAnimation) -> io::Result<()> {
    let window = scroll.window()?;
    let [width, height] = image.dimensions.map(i64::from);
    let [ox, oy, ex, ey] = scroll.record.window.map(i64::from);
    let [dx, dy] = scroll.record.far.map(i64::from);
    let [wx, wy] = window.reduced.map(i64::from);
    let valid = ox >= 0
        && oy >= 0
        && dx >= 0
        && dy >= 0
        && ex > 0
        && ey > 0
        && dx + ex <= width
        && dy + ey <= height
        && ox + ex <= width
        && oy + ey <= height;
    if !valid || (window.mode == 1 && (ox + wx + ex > width || oy + wy + ey > height)) {
        return Err(io::Error::other("set tag: transfer outside decoded image"));
    }
    let original = image.pixels.clone();
    for y in 0..ey {
        for x in 0..ex {
            let sx = ox
                + if window.mode == 1 {
                    x + wx
                } else {
                    (x + wx) % ex
                };
            let sy = oy
                + if window.mode == 1 {
                    y + wy
                } else {
                    (y + wy) % ey
                };
            let source = usize::try_from(sy * width + sx).map_err(io::Error::other)?;
            let destination =
                usize::try_from((dy + y) * width + dx + x).map_err(io::Error::other)?;
            let pixel = *original
                .get(source)
                .ok_or_else(|| io::Error::other("scroll source exceeds storage"))?;
            *image
                .pixels
                .get_mut(destination)
                .ok_or_else(|| io::Error::other("scroll destination exceeds storage"))? = pixel;
        }
    }
    Ok(())
}
