//! Pixel reference for USA CPersistence207420. The accepted Draw owner
//! supplies the actual preceding colour target and inherited TEX1_1.
use lycoris_engine::world::global_visual::persistence::{
    HISTORY_HEIGHT, HISTORY_WIDTH, PersistencePlan, PersistenceState,
};
use std::io;

pub const SCENE_BYTES: usize = 576 * 416 * 4;
pub const HISTORY_BYTES: usize = HISTORY_WIDTH as usize * HISTORY_HEIGHT as usize * 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistencePixels {
    pub scene: Vec<u8>,
    /// None retains native97=false; an all-zero image is an initialized image.
    pub history: Option<Vec<u8>>,
}

pub fn draw_pixels(
    scene: &[u8],
    history: Option<&[u8]>,
    state: PersistenceState,
    tex1: u64,
) -> io::Result<PersistencePixels> {
    if scene.len() != SCENE_BYTES || history.is_some_and(|pixels| pixels.len() != HISTORY_BYTES) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "CPersistence requires exact576x416 and128x256 RGBA images",
        ));
    }
    let plan = state.compile(history.is_some(), tex1)?;
    if !plan.enabled {
        return Ok(PersistencePixels {
            scene: scene.to_vec(),
            history: history.map(<[u8]>::to_vec),
        });
    }
    let mut next = vec![0; HISTORY_BYTES];
    for y in 0..256i32 {
        for x in 0..128i32 {
            let pixel = history_pixel(scene, history, plan, x, y);
            let at = (y as usize * 128 + x as usize) * 4;
            next[at..at + 4].copy_from_slice(&pixel);
        }
    }
    let mut output = scene.to_vec();
    for y in 0..416i32 {
        for x in 0..576i32 {
            let at = (y as usize * 576 + x as usize) * 4;
            let mut destination: [u8; 4] = scene[at..at + 4].try_into().unwrap();
            for layer in &plan.layers[..usize::from(plan.layer_count)] {
                let [local_x, local_y] = [x * 16 - layer.offset_xy[0], y * 16 - layer.offset_xy[1]];
                if destination[3] < 128
                    || !(0..9216).contains(&local_x)
                    || !(0..6656).contains(&local_y)
                {
                    continue;
                }
                let strip = local_x / 512;
                let u0 = 2048 * strip / 18;
                let u1 = 2048 * (strip + 1) / 18;
                let u = u0 + (local_x - strip * 512) * (u1 - u0) / 512 - 8;
                let v = local_y * 256 / 416 - 8;
                let source = modulate(
                    filtered(&next, [128, 256], u, v, plan.sampling.magnify_linear),
                    layer.rgba,
                );
                destination = alpha_blend(source, destination);
            }
            output[at..at + 4].copy_from_slice(&destination);
        }
    }
    Ok(PersistencePixels {
        scene: output,
        history: Some(next),
    })
}

fn history_pixel(
    scene: &[u8],
    history: Option<&[u8]>,
    plan: PersistencePlan,
    x: i32,
    y: i32,
) -> [u8; 4] {
    let mut destination = [0; 4];
    if let Some(history) = history {
        destination = texel(history, [128, 256], x, y);
        if plan.capture {
            if plan.warp {
                let start = [plan.warp_xy[0], plan.warp_xy[1]];
                let end = [2048 + plan.warp_xy[2], 4096 + plan.warp_xy[3]];
                let extent = [end[0] - start[0], end[1] - start[1]];
                let xy = [x * 16, y * 16];
                if extent[0] > 0
                    && extent[1] > 0
                    && xy[0] >= start[0]
                    && xy[0] < end[0]
                    && xy[1] >= start[1]
                    && xy[1] < end[1]
                {
                    let u = (xy[0] - start[0]) * 2048 / extent[0];
                    let v = (xy[1] - start[1]) * 4096 / extent[1];
                    let linear = if extent[0] < 2048 || extent[1] < 4096 {
                        plan.sampling.minify_linear
                    } else {
                        plan.sampling.magnify_linear
                    };
                    let source =
                        modulate(filtered(history, [128, 256], u, v, linear), plan.warp_rgba);
                    destination = alpha_blend(source, destination);
                }
            } else {
                destination = alpha_blend(modulate(destination, plan.warp_rgba), destination);
            }
        }
    }
    if plan.image {
        let xy = x * 16;
        let mut strip = 0;
        while strip < 17 && xy >= 2048 * (strip + 1) / 18 {
            strip += 1;
        }
        let start = 2048 * strip / 18;
        let end = 2048 * (strip + 1) / 18;
        let u = strip * 512 + (xy - start) * 512 / (end - start) - 8;
        let v = y * 16 * 416 / 256 - 8;
        let source = modulate(
            filtered(scene, [576, 416], u, v, plan.sampling.minify_linear),
            plan.image_rgba,
        );
        if source[3] < 128 {
            for index in 0..3 {
                destination[index] = (u32::from(source[index])
                    + (u32::from(destination[index]) * u32::from(plan.capture_alpha) >> 7))
                    .min(255) as u8;
            }
            destination[3] = source[3];
        }
    }
    destination
}

fn texel(pixels: &[u8], size: [i32; 2], x: i32, y: i32) -> [u8; 4] {
    let x = x.clamp(0, size[0] - 1) as usize;
    let y = y.clamp(0, size[1] - 1) as usize;
    let at = (y * size[0] as usize + x) * 4;
    pixels[at..at + 4].try_into().unwrap()
}

fn filtered(pixels: &[u8], size: [i32; 2], u: i32, v: i32, linear: bool) -> [u8; 4] {
    if !linear {
        return texel(pixels, size, (u + 8) >> 4, (v + 8) >> 4);
    }
    let x = u >> 4;
    let y = v >> 4;
    let fx = (u & 15) as u32;
    let fy = (v & 15) as u32;
    let [a, b, c, d] = [
        texel(pixels, size, x, y),
        texel(pixels, size, x + 1, y),
        texel(pixels, size, x, y + 1),
        texel(pixels, size, x + 1, y + 1),
    ];
    std::array::from_fn(|index| {
        let top = (u32::from(a[index]) * (16 - fx) + u32::from(b[index]) * fx) / 16;
        let bottom = (u32::from(c[index]) * (16 - fx) + u32::from(d[index]) * fx) / 16;
        ((top * (16 - fy) + bottom * fy) / 16) as u8
    })
}

fn modulate(sampled: [u8; 4], rgba: u32) -> [u8; 4] {
    let colour = rgba.to_le_bytes();
    std::array::from_fn(|index| {
        (u32::from(sampled[index]) * u32::from(colour[index]) >> 7).min(255) as u8
    })
}

fn alpha_blend(source: [u8; 4], destination: [u8; 4]) -> [u8; 4] {
    let mut result = [0; 4];
    for index in 0..3 {
        result[index] = ((((i32::from(source[index]) - i32::from(destination[index]))
            * i32::from(source[3]))
            >> 7)
            + i32::from(destination[index]))
        .clamp(0, 255) as u8;
    }
    result[3] = source[3];
    result
}

#[cfg(test)]
#[path = "../tests/unit/persistence/tests.rs"]
mod tests;
