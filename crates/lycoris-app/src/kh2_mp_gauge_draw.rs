//! Jack's MP gauge, drawn under the battle HUD's Volty meter from the quads
//! the engine composes, with the texture the mod's effect file carries.
use lycoris_engine::combat::{
    kh2_mp_gauge::Frame, kh2_trail::kh2_effects::bundle, presentation::BattleHudFrame,
};
use lycoris_formats::paf;
use lycoris_render::{
    overlay::{self, OverlayImage, OverlayItem, PlaneRect, TextureKey, TextureRef},
    paf_draw,
    view::DisplayMode,
};
use std::{cell::RefCell, io, sync::Arc};

/// Plane units per gauge pixel.
const SCALE: f64 = 1.25;
/// Plane units between the Volty meter's bottom and the gauge's top.
const GAP: f64 = 2.0;
/// The Volty meter's object (zero-based) in the HUD window.
const VOLTY: usize = 6;
/// Plane units the gauge sits lower than right under the meter.
const DROP: f64 = 3.0;
/// Half the gauge body's height, in gauge pixels.
const HALF_HEIGHT: f64 = 6.0;

const KEY: u64 = 0xb4f0_0000_0000_0000;

struct Texture {
    source: Arc<[u8]>,
    image: OverlayImage,
    /// The size the sequence's texels refer to.
    texels: [u32; 2],
}

thread_local! {
    static TEXTURE: RefCell<Option<Texture>> = const { RefCell::new(None) };
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_owned())
}

/// The gauge texture of the active effect file, decoded once per file.
pub(crate) fn texture() -> io::Result<Option<(OverlayImage, [u32; 2])>> {
    let Some(source) = crate::mods_state::kh2_effects() else {
        return Ok(None);
    };
    TEXTURE.with_borrow_mut(|cached| {
        if let Some(texture) = cached.as_ref().filter(|t| Arc::ptr_eq(&t.source, &source)) {
            return Ok(Some((texture.image.clone(), texture.texels)));
        }
        let Some(part) = bundle::part(&source, bundle::MP_GAUGE_IMAGE) else {
            *cached = None;
            return Ok(None);
        };
        let word = |at: usize| -> io::Result<u32> {
            part.get(at..at + 4)
                .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                .ok_or_else(|| invalid("MP gauge texture header is short"))
        };
        let dimensions = [word(0)?, word(4)?];
        let texels = [word(8)?, word(12)?];
        let pixels: Vec<[u8; 4]> = part
            .get(16..)
            .unwrap_or_default()
            .as_chunks::<4>()
            .0
            .to_vec();
        let image = OverlayImage::new(
            TextureKey {
                id: KEY,
                revision: Arc::as_ptr(&source).cast::<u8>() as u64,
            },
            &lycoris_formats::fis::RgbaImage {
                dimensions,
                pixels,
                alpha: lycoris_formats::fis::AlphaScale::GsStored,
            },
        )?;
        if texels.contains(&0) {
            return Err(invalid("MP gauge texture has a zero texel size"));
        }
        *cached = Some(Texture {
            source,
            image: image.clone(),
            texels,
        });
        Ok(Some((image, texels)))
    })
}

/// The Volty meter at its full width, in plane units before the wide
/// squeeze: left, top, right, bottom.
fn volty_meter(
    images: &mut Vec<OverlayImage>,
    frame: &lycoris_engine::combat::window_frame::BattleWindowFrame,
    hud: &BattleHudFrame,
) -> io::Result<Option<[f64; 4]>> {
    let pool = hud.pose.evaluate(0.0, [0, 0]);
    let Some(primitive) = pool.primitives.get(VOLTY) else {
        return Ok(None);
    };
    let [live_width, height] = primitive.size.unwrap_or([0; 2]);
    let width = hud.gauge_widths[VOLTY - 5].unwrap_or(live_width);
    let page = if primitive.textured(0) {
        let word = primitive
            .page()
            .ok_or_else(|| io::Error::other("textured battle PAF object has no page word"))?;
        Some(crate::battle_window_draw::page(
            images,
            frame,
            word.texture_slot(0, 0x18),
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
    // An empty meter hides its object; its place is still wanted.
    overrides[VOLTY] = paf_draw::PrimitiveOverride {
        show: true,
        page,
        size: Some([width, height]),
        ..Default::default()
    };
    let draw = paf_draw::SequenceDraw {
        paf: &hud.pose,
        clock: 0.0,
        offset: [0, 0],
        seed: 0,
        priority: 0,
        colour: None,
        scale: None,
        translate: [0, 0],
    };
    let composed = paf_draw::sequence_items_with(&draw, None, 0, &overrides)?;
    Ok(composed.items.first().map(|item| {
        let [x, y, w, h] = item.rect;
        [x, y, x + w, y + h]
    }))
}

/// Draws `gauge` for `hud`, mirrored so the label sits on the left and the
/// bar runs and fills rightward; the label's own art stays unmirrored. The
/// settled gauge's left end lines up with the Volty meter's, its top just
/// under the meter. Nothing draws left of the settled gauge, so a sliding
/// look stays inside the HUD.
pub(crate) fn draw(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    frame: &lycoris_engine::combat::window_frame::BattleWindowFrame,
    hud: &BattleHudFrame,
    gauge: &Frame,
    display: DisplayMode,
    sequence: &mut u32,
) -> io::Result<()> {
    if gauge.quads.is_empty() {
        return Ok(());
    }
    let Some((image, texels)) = texture()? else {
        return Ok(());
    };
    let Some([left, _, _, bottom]) = volty_meter(images, frame, hud)? else {
        return Ok(());
    };
    let priority = hud
        .pose
        .evaluate(0.0, [0, 0])
        .primitives
        .get(VOLTY)
        .and_then(|primitive| primitive.depth)
        .unwrap_or(995) as u16;
    let key = image.key;
    if !images.iter().any(|known| known.key == key) {
        images.push(image);
    }
    // Each piece mirrored across the label's place; the label's own art
    // keeps its way round so its text reads.
    let piece = |quad: &lycoris_engine::combat::kh2_mp_gauge::Quad, flip: bool| {
        let [x0, y0, x1, y1] = quad.rect.map(|v| f64::from(v) * SCALE);
        let mut uv = [
            (quad.uv[0] as f32 + 0.5) / texels[0] as f32,
            (quad.uv[1] as f32 + 0.5) / texels[1] as f32,
            (quad.uv[2] as f32 + 0.5) / texels[0] as f32,
            (quad.uv[3] as f32 + 0.5) / texels[1] as f32,
        ];
        let mut colours = quad.colours;
        if flip {
            uv.swap(0, 2);
            colours.swap(0, 1);
            colours.swap(2, 3);
        }
        ([-x1, y0, -x0, y1], uv, colours)
    };
    let mut pieces: Vec<_> = gauge
        .quads
        .iter()
        .enumerate()
        .map(|(index, quad)| piece(quad, index < gauge.label))
        .collect();
    // The label's art is made to sit at the bar's far end: its open side
    // joins the bar and the end cap closes the other. Turned to lead the bar,
    // it takes the end cap on its outer side, and the bar runs on under its
    // rounded side.
    let cap = gauge
        .quads
        .get(gauge.cap)
        .filter(|_| gauge.cap < gauge.label);
    let cap_width = cap.map_or(0.0, |quad| f64::from(quad.rect[2] - quad.rect[0]) * SCALE);
    if let (
        Some(cap),
        Some(&([left_x, ..], ..)),
        Some(&([_, by0, _, by1], body_uv, body_colours)),
    ) = (
        cap,
        pieces.get(gauge.label),
        pieces.first().filter(|_| gauge.cap > 0),
    ) {
        let label_right = pieces[gauge.label..]
            .iter()
            .map(|([_, _, x1, _], ..)| *x1)
            .fold(f64::MIN, f64::max);
        let ([_, cy0, _, cy1], cap_uv, cap_colours) = piece(cap, false);
        let under = (
            [label_right - cap_width, by0, label_right, by1],
            body_uv,
            body_colours,
        );
        let outer = ([left_x - cap_width, cy0, left_x, cy1], cap_uv, cap_colours);
        pieces.splice(gauge.label..gauge.label, [under, outer]);
    }
    let edge = -(f64::from(gauge.span[1]) * SCALE + cap_width);
    let origin = [left - edge, bottom + GAP + DROP + HALF_HEIGHT * SCALE];
    let start = items.len();
    for ([x0, y0, x1, y1], mut uv, mut colours) in pieces {
        let mut x0 = x0;
        if x1 <= edge {
            continue;
        }
        if x0 < edge {
            let kept = (x1 - edge) / (x1 - x0);
            uv[0] = uv[2] - (uv[2] - uv[0]) * kept as f32;
            colours[0] = mix(colours[1], colours[0], kept);
            colours[2] = mix(colours[3], colours[2], kept);
            x0 = edge;
        }
        let mut item = overlay::plane_quad(
            PlaneRect {
                x: 0,
                y: 0,
                width: 0,
                height: 0,
            },
            colours,
            Some(TextureRef { key, uv }),
            priority,
            *sequence,
        );
        item.rect = [origin[0] + x0, origin[1] + y0, x1 - x0, y1 - y0];
        items.push(item);
        *sequence = sequence.saturating_add(1);
    }
    crate::camp_dynamic_draw::widen_native_primitive(
        &mut items[start..],
        display,
        &hud.pose,
        VOLTY,
    );
    Ok(())
}

/// The colour `kept` of the way from `a` to `b`, per channel.
fn mix(a: u32, b: u32, kept: f64) -> u32 {
    (0..4).fold(0, |out, channel| {
        let shift = channel * 8;
        let [a, b] = [a, b].map(|c| f64::from((c >> shift) & 0xff));
        out | (((a + (b - a) * kept).round() as u32) << shift)
    })
}
