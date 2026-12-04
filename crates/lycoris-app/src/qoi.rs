//! The QOI ("Quite OK Image") lossless format, for the upscaled texture cache.
//!
//! One RGBA picture per stream: a 14-byte header, then one chunk per pixel or
//! run of pixels, then an 8-byte end marker. The format's specification is in
//! the public domain. Decoding takes its limits from the caller, since a cache
//! file is read back from disk.
use std::io;

const MAGIC: [u8; 4] = *b"qoif";
const HEADER: usize = 14;
const END: [u8; 8] = [0, 0, 0, 0, 0, 0, 0, 1];
const OP_INDEX: u8 = 0x00;
const OP_DIFF: u8 = 0x40;
const OP_LUMA: u8 = 0x80;
const OP_RUN: u8 = 0xc0;
const OP_RGB: u8 = 0xfe;
const OP_RGBA: u8 = 0xff;
/// The longest run one chunk holds; 63 and 64 are the RGB and RGBA tags.
const MAX_RUN: u8 = 62;

fn invalid(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("QOI: {reason}"))
}

fn slot(pixel: [u8; 4]) -> usize {
    let [r, g, b, a] = pixel.map(usize::from);
    (r * 3 + g * 5 + b * 7 + a * 11) % 64
}

/// Encode `pixels`, `dimensions[0]` wide and `dimensions[1]` high, as one
/// four-channel sRGB stream.
pub fn encode(dimensions: [u32; 2], pixels: &[[u8; 4]]) -> io::Result<Vec<u8>> {
    let [width, height] = dimensions;
    if width == 0
        || height == 0
        || (width as usize).checked_mul(height as usize) != Some(pixels.len())
    {
        return Err(invalid("the size disagrees with the pixels"));
    }
    let mut out = Vec::with_capacity(HEADER + pixels.len() + END.len());
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&[4, 0]);
    let mut seen = [[0u8; 4]; 64];
    let mut previous = [0, 0, 0, 255];
    let mut run = 0u8;
    for &pixel in pixels {
        if pixel == previous {
            run += 1;
            if run == MAX_RUN {
                out.push(OP_RUN | (run - 1));
                run = 0;
            }
            continue;
        }
        if run > 0 {
            out.push(OP_RUN | (run - 1));
            run = 0;
        }
        let index = slot(pixel);
        if seen[index] == pixel {
            out.push(OP_INDEX | index as u8);
        } else {
            seen[index] = pixel;
            let [r, g, b, a] = pixel;
            if a == previous[3] {
                let dr = r.wrapping_sub(previous[0]) as i8;
                let dg = g.wrapping_sub(previous[1]) as i8;
                let db = b.wrapping_sub(previous[2]) as i8;
                let (dr_dg, db_dg) = (dr.wrapping_sub(dg), db.wrapping_sub(dg));
                if (-2..=1).contains(&dr) && (-2..=1).contains(&dg) && (-2..=1).contains(&db) {
                    out.push(
                        OP_DIFF | ((dr + 2) as u8) << 4 | ((dg + 2) as u8) << 2 | (db + 2) as u8,
                    );
                } else if (-32..=31).contains(&dg)
                    && (-8..=7).contains(&dr_dg)
                    && (-8..=7).contains(&db_dg)
                {
                    out.push(OP_LUMA | (dg + 32) as u8);
                    out.push(((dr_dg + 8) as u8) << 4 | (db_dg + 8) as u8);
                } else {
                    out.extend_from_slice(&[OP_RGB, r, g, b]);
                }
            } else {
                out.extend_from_slice(&[OP_RGBA, r, g, b, a]);
            }
        }
        previous = pixel;
    }
    if run > 0 {
        out.push(OP_RUN | (run - 1));
    }
    out.extend_from_slice(&END);
    Ok(out)
}

/// Decode one stream of at most `max_pixels` pixels to its size and pixels.
/// A three-channel stream decodes with every alpha 255.
pub fn decode(bytes: &[u8], max_pixels: usize) -> io::Result<([u32; 2], Vec<[u8; 4]>)> {
    if bytes.len() < HEADER + END.len() || bytes[..4] != MAGIC {
        return Err(invalid("not a QOI stream"));
    }
    let word =
        |at: usize| u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    let (width, height) = (word(4), word(8));
    if !matches!(bytes[12], 3 | 4) {
        return Err(invalid("neither three nor four channels"));
    }
    let count = (width as usize)
        .checked_mul(height as usize)
        .filter(|count| *count != 0 && *count <= max_pixels)
        .ok_or_else(|| invalid("the size is empty or over the limit"))?;
    let data = &bytes[HEADER..bytes.len() - END.len()];
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(count).map_err(io::Error::other)?;
    let mut seen = [[0u8; 4]; 64];
    let mut pixel = [0, 0, 0, 255];
    let mut at = 0;
    let truncated = || invalid("the stream ends inside a chunk");
    while pixels.len() < count {
        let tag = *data.get(at).ok_or_else(truncated)?;
        at += 1;
        match tag {
            OP_RGB => {
                let rgb = data.get(at..at + 3).ok_or_else(truncated)?;
                pixel = [rgb[0], rgb[1], rgb[2], pixel[3]];
                at += 3;
            }
            OP_RGBA => {
                let rgba = data.get(at..at + 4).ok_or_else(truncated)?;
                pixel = [rgba[0], rgba[1], rgba[2], rgba[3]];
                at += 4;
            }
            _ => match tag & 0xc0 {
                OP_INDEX => pixel = seen[usize::from(tag)],
                OP_DIFF => {
                    pixel[0] = pixel[0].wrapping_add((tag >> 4 & 3).wrapping_sub(2));
                    pixel[1] = pixel[1].wrapping_add((tag >> 2 & 3).wrapping_sub(2));
                    pixel[2] = pixel[2].wrapping_add((tag & 3).wrapping_sub(2));
                }
                OP_LUMA => {
                    let second = *data.get(at).ok_or_else(truncated)?;
                    at += 1;
                    let dg = (tag & 0x3f).wrapping_sub(32);
                    pixel[0] =
                        pixel[0].wrapping_add(dg.wrapping_add((second >> 4).wrapping_sub(8)));
                    pixel[1] = pixel[1].wrapping_add(dg);
                    pixel[2] =
                        pixel[2].wrapping_add(dg.wrapping_add((second & 0xf).wrapping_sub(8)));
                }
                _ => {
                    let run = usize::from(tag & 0x3f) + 1;
                    if run > count - pixels.len() {
                        return Err(invalid("a run passes the end of the picture"));
                    }
                    // Every chunk stores its pixel, a run of the opening
                    // pixel included.
                    seen[slot(pixel)] = pixel;
                    pixels.resize(pixels.len() + run, pixel);
                    continue;
                }
            },
        }
        seen[slot(pixel)] = pixel;
        pixels.push(pixel);
    }
    if at != data.len() || bytes[bytes.len() - END.len()..] != END {
        return Err(invalid("bytes follow the last pixel"));
    }
    Ok(([width, height], pixels))
}

#[cfg(test)]
#[path = "../tests/unit/qoi/tests.rs"]
mod tests;
