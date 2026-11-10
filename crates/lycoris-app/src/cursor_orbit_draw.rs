//! Rendering only: cursor owners retain and advance the USA orbit per Run.
use lycoris_engine::cursor_orbit::CursorOrbit;
use lycoris_render::{
    blend::{BlendMode, GsAlpha},
    overlay::{ColourScale, OverlayItem, OverlayKind, Space},
    view::DisplayMode,
};

pub(crate) fn draw(
    items: &mut Vec<OverlayItem>,
    orbit: &CursorOrbit,
    priority: u16,
    mode: DisplayMode,
    sequence: &mut u32,
) {
    let squeeze = if mode == DisplayMode::SixteenNine {
        f32::from_bits(0x3f3f_d9a1)
    } else {
        1.0
    };
    for segment in orbit.segments() {
        if segment.from == segment.to || (segment.from_alpha == 0 && segment.to_alpha == 0) {
            continue;
        }
        let [px, py] = segment.from.map(i32::from);
        let [nx, ny] = segment.to.map(i32::from);
        // USA 2FD430..498: two plane units across the dominant direction.
        let corners = if (nx - px).abs() < (ny - py).abs() {
            [[px - 1, py], [px + 1, py], [nx + 1, ny], [nx - 1, ny]]
        } else {
            [[px, py - 1], [px, py + 1], [nx, ny + 1], [nx, ny - 1]]
        };
        let points = corners.map(|[x, y]| {
            [
                f64::from(x as f32 * squeeze).to_bits(),
                f64::from(y).to_bits(),
            ]
        });
        let xs = points.map(|p| f64::from_bits(p[0]));
        let ys = points.map(|p| f64::from_bits(p[1]));
        let x0 = xs.into_iter().fold(f64::INFINITY, f64::min);
        let y0 = ys.into_iter().fold(f64::INFINITY, f64::min);
        let x1 = xs.into_iter().fold(f64::NEG_INFINITY, f64::max);
        let y1 = ys.into_iter().fold(f64::NEG_INFINITY, f64::max);
        let a = u32::from(segment.from_alpha) << 24;
        let b = u32::from(segment.to_alpha) << 24;
        items.push(OverlayItem {
            reach: lycoris_render::overlay::Reach::Layout,
            helper_priority: None,
            kind: OverlayKind::ScriptSprite {
                points,
                tfx: 0,
                tcc: 1,
                filter: 0,
                alpha_fix: None,
                window: None,
            },
            priority,
            sequence: *sequence,
            space: Space::Plane,
            rect: [x0, y0, x1 - x0, y1 - y0],
            corners: [a, a, b, b],
            texture: None,
            alpha: GsAlpha::from_raw(0x44),
            blend: BlendMode::Alpha,
            scale: ColourScale::Direct255,
            note: None,
        });
        *sequence = sequence.wrapping_add(1);
    }
}
