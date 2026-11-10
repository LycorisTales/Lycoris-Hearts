//! Where the touch controls sit (plan `docs/touch_controls`, §1.1 and §3).
//!
//! Everything is in window pixels. The context controls are placed from the
//! screen's edges in shares of its short side `u`, as measured from the
//! reference recording, then pulled inside the safe area, so nothing sits
//! under the notch, the island or the home bar and nothing is ever cut. The
//! full pad (•••) is laid out from the safe area's own edges.
//!
//! On a tall shape the controls can take the band below the picture instead
//! ([`Screen::band_below`], fit-to-window plan §2.5).
use egui::{Pos2, Rect, pos2, vec2};

/// The share of the width the band below a tall shape's picture needs
/// before the controls move into it (fit-to-window plan §2.5).
const BAND_MIN: f32 = 0.3;

/// The layout unit of `rect`: its short side, but never more than 3/4 of its
/// width, so on shapes narrower than 4:3 (a square window, a portrait band)
/// the stick and the cluster still never meet. Every landscape shape from
/// 4:3 up keeps its height.
fn unit(rect: Rect) -> f32 {
    rect.height().min(rect.width() * 0.75)
}

/// The window and its safe area, in window pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Screen {
    pub full: Rect,
    pub safe: Rect,
    /// Window pixels per point, for the 44 pt minimum hit size.
    pub scale: f32,
    /// Left-handed: the layout mirrored left to right.
    pub mirrored: bool,
    /// The Size setting, multiplying every control's radius.
    pub size: f32,
}

impl Default for Screen {
    fn default() -> Self {
        Self {
            full: Rect::ZERO,
            safe: Rect::ZERO,
            scale: 1.0,
            mirrored: false,
            size: 1.0,
        }
    }
}

/// A round control: its centre and drawn radius.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Circle {
    pub center: Pos2,
    pub radius: f32,
}

impl Circle {
    /// The touch target: 1.25× the drawn radius and at least 44 pt across.
    pub(crate) fn hit(&self, point: Pos2, scale: f32) -> bool {
        self.center.distance(point) <= (self.radius * 1.25).max(22.0 * scale)
    }
}

/// The cluster's slots, anchored to the bottom-right corner (§3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slot {
    /// The big button (Genshin's attack).
    P,
    /// Upper right (jump).
    A,
    /// Lower right (sprint).
    B,
    /// Lower left (skill).
    C,
    /// Far lower left (burst).
    D,
    /// The extra slot above the cluster.
    E,
}

impl Screen {
    /// The whole screen's layout unit ([`unit`]).
    pub(crate) fn u(&self) -> f32 {
        unit(self.full)
    }

    /// Tall shapes (fit-to-window plan §2.5): the picture, `aspect` wide
    /// (width ÷ height), across the whole width from the safe area's top,
    /// and the band below it as the controls' screen, as portrait emulators
    /// lay out. None while the band inside the safe area is under
    /// [`BAND_MIN`] of the width: the controls then lie over a centred
    /// picture as in landscape.
    pub(crate) fn band_below(&self, aspect: f32) -> Option<(Rect, Screen)> {
        if !(aspect.is_finite() && aspect > 0.0) {
            return None;
        }
        let width = self.full.width();
        let picture = Rect::from_min_size(
            pos2(self.full.left(), self.safe.top()),
            vec2(width, width / aspect),
        );
        let band = Rect::from_min_max(pos2(self.full.left(), picture.bottom()), self.full.max);
        let safe = band.intersect(self.safe);
        (safe.height() >= BAND_MIN * width).then_some((
            picture,
            Screen {
                full: band,
                safe,
                ..*self
            },
        ))
    }

    /// The point `from_side` across from the left edge (the right one when
    /// `from_right`) and `from_bottom` up, mirrored when left-handed, kept
    /// `radius` inside the safe area.
    fn place(&self, from_right: bool, across: f32, from_bottom: f32, radius: f32) -> Circle {
        let right = from_right != self.mirrored;
        let x = if right {
            self.full.right() - across
        } else {
            self.full.left() + across
        };
        let y = self.full.bottom() - from_bottom;
        let inside = |value: f32, low: f32, high: f32| {
            if low > high {
                (low + high) / 2.0
            } else {
                value.clamp(low, high)
            }
        };
        Circle {
            center: pos2(
                inside(x, self.safe.left() + radius, self.safe.right() - radius),
                inside(y, self.safe.top() + radius, self.safe.bottom() - radius),
            ),
            radius,
        }
    }

    /// A cluster slot (§3 table).
    pub(crate) fn slot(&self, slot: Slot) -> Circle {
        let u = self.u();
        let (across, up, radius) = match slot {
            Slot::P => (0.45, 0.236, 0.089),
            Slot::A => (0.28, 0.345, 0.066),
            Slot::B => (0.28, 0.14, 0.066),
            Slot::C => (0.62, 0.143, 0.068),
            Slot::D => (0.776, 0.108, 0.052),
            Slot::E => (0.585, 0.40, 0.055),
        };
        self.place(true, across * u, up * u, radius * u * self.size)
    }

    /// The four Link shortcut arrows around slot E: Left, Up, Right, Down.
    pub(crate) fn link_arrows(&self) -> [Circle; 4] {
        let e = self.slot(Slot::E);
        let step = e.radius * 1.9;
        let radius = e.radius * 0.62;
        [
            vec2(-step, 0.0),
            vec2(0.0, -step),
            vec2(step, 0.0),
            vec2(0.0, step),
        ]
        .map(|offset| Circle {
            center: e.center + offset,
            radius,
        })
    }

    /// A top-row glyph, `index` 0 being the rightmost (•••).
    pub(crate) fn top(&self, index: usize) -> Circle {
        let u = self.u();
        let from_top = 0.062 * u;
        self.place(
            true,
            (0.19 + 0.095 * index as f32) * u,
            self.full.height() - from_top,
            0.035 * u * self.size,
        )
    }

    /// The camp's Back glyph, the top row's mirror at the top left.
    pub(crate) fn top_left(&self) -> Circle {
        let u = self.u();
        self.place(
            false,
            0.19 * u,
            self.full.height() - 0.062 * u,
            0.035 * u * self.size,
        )
    }

    /// The stick's rest ring (§3, §8): fixed, it never follows the finger.
    pub(crate) fn stick_origin(&self) -> Pos2 {
        let u = self.u();
        self.place(false, 0.41 * u, 0.24 * u, 0.12 * u * self.size)
            .center
    }

    /// Full deflection is this far from the rest ring.
    pub(crate) fn stick_radius(&self) -> f32 {
        0.12 * self.u() * self.size
    }

    /// A touch starting here belongs to the stick: the near 45% of the
    /// screen below its top 18%, inside the safe area.
    pub(crate) fn stick_zone(&self) -> Rect {
        let width = 0.45 * self.full.width();
        let (left, right) = if self.mirrored {
            (self.full.right() - width, self.full.right())
        } else {
            (self.full.left(), self.full.left() + width)
        };
        Rect::from_min_max(
            pos2(left, self.full.top() + 0.18 * self.full.height()),
            pos2(right, self.full.bottom()),
        )
        .intersect(self.safe)
    }

    /// Battle's camera drag area: the far half's empty upper part, between
    /// the top row and the cluster.
    pub(crate) fn camera_zone(&self) -> Rect {
        let u = self.u();
        let width = 0.5 * self.full.width();
        let (left, right) = if self.mirrored {
            (self.full.left(), self.full.left() + width)
        } else {
            (self.full.right() - width, self.full.right())
        };
        Rect::from_min_max(
            pos2(left, self.full.top() + 0.13 * u),
            pos2(right, self.full.bottom() - 0.43 * u),
        )
        .intersect(self.safe)
    }
}

/// One control of the full pad (•••): today's whole DualShock layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PadControl {
    Dpad,
    LeftStick,
    RightStick,
    /// A PS2 button bit (`lycoris_engine::pad`).
    Button(u16),
}

/// The full pad, laid out from the safe area's edges with `u` its layout
/// unit (§1.1), so every control lies inside it.
pub(crate) fn full_pad(screen: &Screen) -> Vec<(PadControl, Circle)> {
    use lycoris_engine::pad::*;
    let area = screen.safe;
    let u = unit(area);
    let margin = 0.03 * u;
    let (x0, x1) = (area.left() + margin, area.right() - margin);
    let (y0, y1) = (area.top(), area.bottom());
    let left = x0 + 0.16 * u;
    let right = x1 - 0.16 * u;
    let pad_y = y1 - 0.42 * u;
    let stick_y = y1 - 0.17 * u;
    let face = 0.12 * u;
    let middle = area.center().x;
    let at = |x: f32, y: f32, radius: f32| Circle {
        center: pos2(x, y),
        radius: radius * u,
    };
    vec![
        (PadControl::Dpad, at(left, pad_y, 0.15)),
        (PadControl::LeftStick, at(x0 + 0.42 * u, stick_y, 0.13)),
        (PadControl::RightStick, at(x1 - 0.42 * u, stick_y, 0.13)),
        (PadControl::Button(TRIANGLE), at(right, pad_y - face, 0.065)),
        (PadControl::Button(CROSS), at(right, pad_y + face, 0.065)),
        (PadControl::Button(SQUARE), at(right - face, pad_y, 0.065)),
        (PadControl::Button(CIRCLE), at(right + face, pad_y, 0.065)),
        (
            PadControl::Button(L2),
            at(x0 + 0.10 * u, y0 + 0.13 * u, 0.07),
        ),
        (
            PadControl::Button(L1),
            at(x0 + 0.10 * u, y0 + 0.30 * u, 0.07),
        ),
        (
            PadControl::Button(R2),
            at(x1 - 0.10 * u, y0 + 0.13 * u, 0.07),
        ),
        (
            PadControl::Button(R1),
            at(x1 - 0.10 * u, y0 + 0.30 * u, 0.07),
        ),
        (
            PadControl::Button(L3),
            at(x0 + 0.42 * u, y1 - 0.40 * u, 0.05),
        ),
        (
            PadControl::Button(R3),
            at(x1 - 0.42 * u, y1 - 0.40 * u, 0.05),
        ),
        (
            PadControl::Button(SELECT),
            at(middle - 0.12 * u, y1 - 0.08 * u, 0.05),
        ),
        (
            PadControl::Button(START),
            at(middle + 0.12 * u, y1 - 0.08 * u, 0.05),
        ),
    ]
}

#[cfg(test)]
#[path = "../tests/unit/touch_layout.rs"]
mod tests;
