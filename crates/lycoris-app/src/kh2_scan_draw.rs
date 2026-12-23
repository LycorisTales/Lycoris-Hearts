//! Scan's gauge over Jack's target: the quads the engine composes in the
//! KH2 HUD screen's pixels, drawn with the HUD gauge texture the mod's
//! effect file carries, at the screen's top right, or under the party's
//! faces and HP when Jack fights with friends.
use lycoris_engine::combat::{
    kh2_mp_gauge::Quad, tactics_presentation::TacticsPanel, window_frame::BattleWindowFrame,
};
use lycoris_render::{
    overlay::{self, OverlayImage, OverlayItem, PlaneRect, TextureRef},
    paf_draw,
    view::DisplayMode,
};
use std::io;

/// The KH2 HUD screen the quads are placed in.
const SCREEN: [f64; 2] = [512.0, 416.0];
/// Drawn with the battle HUD's meters.
const PRIORITY: u16 = 995;
/// The space left between the party window and a gauge moved under it, on
/// the plane.
const PARTY_GAP: f64 = 6.0;

/// A point of the KH2 screen on the plane (640 by 480, centred).
fn plane(x: f64, y: f64) -> [f64; 2] {
    [x * 640.0 / SCREEN[0] - 320.0, y * 480.0 / SCREEN[1] - 240.0]
}

/// The lowest edge of the party window's faces and HP gauges on the plane,
/// or `None` while it shows none (Jack fights alone).
fn party_bottom(frame: &BattleWindowFrame) -> io::Result<Option<f64>> {
    let mut bottom = None::<f64>;
    for menu in frame
        .menus
        .iter()
        .filter(|menu| menu.panel == TacticsPanel::Party)
    {
        let draw = paf_draw::SequenceDraw {
            paf: &menu.pose,
            clock: 0.0,
            offset: [0, 0],
            seed: 0,
            priority: 0,
            colour: None,
            scale: None,
            translate: [0, 0],
        };
        for item in paf_draw::sequence_items(&draw, None, 0)?.items {
            let edge = item.rect[1] + item.rect[3];
            bottom = Some(bottom.map_or(edge, |lowest| lowest.max(edge)));
        }
    }
    Ok(bottom)
}

/// How far down the gauge whose top is at `top` moves to clear a party
/// window ending at `party`, on the plane.
fn drop_below(top: f64, party: Option<f64>) -> f64 {
    party.map_or(0.0, |bottom| (bottom + PARTY_GAP - top).max(0.0))
}

/// Draws `quads`; in a wider frame the gauge keeps its shape and its place
/// from the frame's right edge. While the party window shows friends, the
/// gauge sits under it.
pub(crate) fn draw(
    items: &mut Vec<OverlayItem>,
    images: &mut Vec<OverlayImage>,
    frame: &BattleWindowFrame,
    quads: &[Quad],
    display: DisplayMode,
    sequence: &mut u32,
) -> io::Result<()> {
    let Some((image, texels)) = crate::kh2_mp_gauge_draw::texture()? else {
        return Ok(());
    };
    let key = image.key;
    if !images.iter().any(|known| known.key == key) {
        images.push(image);
    }
    let wide = f64::from(display.overlay_horizontal_scale());
    let right = 320.0;
    let top = quads
        .iter()
        .map(|quad| plane(0.0, f64::from(quad.rect[1].min(quad.rect[3])))[1])
        .fold(f64::INFINITY, f64::min);
    let drop = if top.is_finite() {
        drop_below(top, party_bottom(frame)?)
    } else {
        0.0
    };
    for quad in quads {
        let [mut x0, mut y0, mut x1, mut y1] = quad.rect.map(f64::from);
        let mut uv = [
            (quad.uv[0] as f32 + 0.5) / texels[0] as f32,
            (quad.uv[1] as f32 + 0.5) / texels[1] as f32,
            (quad.uv[2] as f32 + 0.5) / texels[0] as f32,
            (quad.uv[3] as f32 + 0.5) / texels[1] as f32,
        ];
        let mut colours = quad.colours;
        // A part drawn right to left (or bottom to top) is the texture
        // mirrored.
        if x1 < x0 {
            std::mem::swap(&mut x0, &mut x1);
            uv.swap(0, 2);
            colours.swap(0, 1);
            colours.swap(2, 3);
        }
        if y1 < y0 {
            std::mem::swap(&mut y0, &mut y1);
            uv.swap(1, 3);
            colours.swap(0, 2);
            colours.swap(1, 3);
        }
        let [left, top] = plane(x0, y0);
        let [end, bottom] = plane(x1, y1);
        let (top, bottom) = (top + drop, bottom + drop);
        let left = right + (left - right) * wide;
        let end = right + (end - right) * wide;
        if end - left <= 0.0 || bottom - top <= 0.0 {
            continue;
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
            PRIORITY,
            *sequence,
        );
        item.rect = [left, top, end - left, bottom - top];
        items.push(item);
        *sequence = sequence.saturating_add(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gauge_moves_under_the_party_window_only_while_it_shows_friends() {
        // The gauge's top, KH2's row 26, sits on the party window, which ends
        // at the plane's row -151.
        let top = plane(0.0, 26.0)[1];
        assert_eq!(drop_below(top, None), 0.0);
        let drop = drop_below(top, Some(-151.0));
        assert_eq!(top + drop, -151.0 + PARTY_GAP);
        // A window already above the gauge leaves it where it is.
        assert_eq!(drop_below(top, Some(-230.0)), 0.0);
    }
}
