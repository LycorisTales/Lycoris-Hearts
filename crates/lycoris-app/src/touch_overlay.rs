//! The iOS on-screen controller (decision D16): the full PS2 pad drawn by the
//! game over its picture — D-pad, four face buttons, L1/L2/R1/R2,
//! Select/Start, both sticks and L3/R3 — as plain shapes, no Sony artwork.
//!
//! It is one more pad to the input layer, "Touch controls", filling the
//! DualShock 4 slot layout, so the Sony default bindings, remapping and the
//! PS2 mask path apply unchanged. It shows while it is the selected device:
//! a controller connecting takes over by the ordinary hot-plug rule, and
//! the overlay returns when it disconnects. Each finger owns the control it
//! first touched until it lifts; the D-pad follows a finger sliding between
//! directions. Touches that start on a control never reach the menus; the
//! rest do. Positions are window pixels.
use lycoris_input_windows::RawInputState;

/// The overlay exists on iOS only.
pub(crate) const TOUCH_CONTROLS: bool = cfg!(target_os = "ios");
/// The virtual pad's device ID and name.
pub(crate) const DEVICE_ID: &str = "touch:overlay";
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) const DEVICE_NAME: &str = "Touch controls";

// DualShock 4 (DirectInput) button slots, as `DeviceKind::DualShock4` names
// them.
const SQUARE: usize = 0;
const CROSS: usize = 1;
const CIRCLE: usize = 2;
const TRIANGLE: usize = 3;
const L1: usize = 4;
const R1: usize = 5;
const L2: usize = 6;
const R2: usize = 7;
const SELECT: usize = 8;
const START: usize = 9;
const L3: usize = 10;
const R3: usize = 11;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Started,
    Moved,
    Ended,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Control {
    Dpad,
    LeftStick,
    RightStick,
    Button(usize),
    /// The app's Settings, which a phone has no key or corner hover for.
    Settings,
}

#[derive(Clone, Copy, Debug)]
struct Widget {
    control: Control,
    center: [f32; 2],
    radius: f32,
}

#[derive(Clone, Copy, Debug)]
struct Finger {
    id: u64,
    control: Control,
    position: [f32; 2],
}

#[derive(Debug, Default)]
pub(crate) struct TouchOverlay {
    size: [f32; 2],
    fingers: Vec<Finger>,
    settings_requested: bool,
}

/// Where each control sits, from the window size. `u` is the short side, so
/// the pad keeps its proportions on any phone or iPad; the side margin keeps
/// clear of rounded corners and the camera housing.
fn layout(size: [f32; 2]) -> Vec<Widget> {
    let [width, height] = size;
    let u = width.min(height);
    let margin = 0.06 * width;
    let left = margin + 0.16 * u;
    let right = width - margin - 0.16 * u;
    let pad_y = height - 0.42 * u;
    let stick_y = height - 0.17 * u;
    let face = 0.12 * u;
    let button = |control, center: [f32; 2], radius: f32| Widget {
        control,
        center,
        radius,
    };
    vec![
        button(Control::Dpad, [left, pad_y], 0.15 * u),
        button(Control::LeftStick, [margin + 0.42 * u, stick_y], 0.13 * u),
        button(
            Control::RightStick,
            [width - margin - 0.42 * u, stick_y],
            0.13 * u,
        ),
        button(Control::Button(TRIANGLE), [right, pad_y - face], 0.065 * u),
        button(Control::Button(CROSS), [right, pad_y + face], 0.065 * u),
        button(Control::Button(SQUARE), [right - face, pad_y], 0.065 * u),
        button(Control::Button(CIRCLE), [right + face, pad_y], 0.065 * u),
        button(Control::Button(L2), [margin + 0.10 * u, 0.13 * u], 0.07 * u),
        button(Control::Button(L1), [margin + 0.10 * u, 0.30 * u], 0.07 * u),
        button(
            Control::Button(R2),
            [width - margin - 0.10 * u, 0.13 * u],
            0.07 * u,
        ),
        button(
            Control::Button(R1),
            [width - margin - 0.10 * u, 0.30 * u],
            0.07 * u,
        ),
        button(
            Control::Button(L3),
            [margin + 0.42 * u, height - 0.40 * u],
            0.05 * u,
        ),
        button(
            Control::Button(R3),
            [width - margin - 0.42 * u, height - 0.40 * u],
            0.05 * u,
        ),
        button(
            Control::Button(SELECT),
            [width / 2.0 - 0.12 * u, height - 0.08 * u],
            0.05 * u,
        ),
        button(
            Control::Button(START),
            [width / 2.0 + 0.12 * u, height - 0.08 * u],
            0.05 * u,
        ),
        button(Control::Settings, [width / 2.0, 0.07 * u], 0.045 * u),
    ]
}

fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// A stick's deflection, each axis -1..1 (Y down-positive, as
/// `RawInputState`), clamped to the unit circle.
fn stick(position: [f32; 2], widget: &Widget) -> [f32; 2] {
    let x = (position[0] - widget.center[0]) / widget.radius;
    let y = (position[1] - widget.center[1]) / widget.radius;
    let length = x.hypot(y);
    if length > 1.0 {
        [x / length, y / length]
    } else {
        [x, y]
    }
}

/// The D-pad hat: clockwise hundredths of a degree from up, in eighths;
/// `None` inside the centre's dead zone.
fn hat(position: [f32; 2], widget: &Widget) -> Option<u16> {
    let x = position[0] - widget.center[0];
    let y = position[1] - widget.center[1];
    if x.hypot(y) < 0.25 * widget.radius {
        return None;
    }
    let degrees = x.atan2(-y).to_degrees().rem_euclid(360.0);
    let eighth = ((degrees / 45.0).round() as u16) % 8;
    Some(eighth * 4500)
}

impl TouchOverlay {
    /// The window's size in pixels.
    pub(crate) fn resize(&mut self, size: [f32; 2]) {
        self.size = size;
    }

    /// Lift every finger (the overlay hid, or the app went to the background).
    pub(crate) fn release(&mut self) {
        self.fingers.clear();
    }

    /// One touch event; true when it belongs to the overlay, which then keeps
    /// it from the menus.
    pub(crate) fn touch(&mut self, id: u64, phase: Phase, position: [f32; 2]) -> bool {
        match phase {
            Phase::Started => {
                let hit = layout(self.size)
                    .into_iter()
                    .filter(|widget| distance(position, widget.center) <= widget.radius * 1.25)
                    .min_by(|a, b| {
                        distance(position, a.center).total_cmp(&distance(position, b.center))
                    });
                let Some(widget) = hit else {
                    return false;
                };
                if widget.control == Control::Settings {
                    self.settings_requested = true;
                    return true;
                }
                self.fingers.retain(|finger| finger.id != id);
                self.fingers.push(Finger {
                    id,
                    control: widget.control,
                    position,
                });
                true
            }
            Phase::Moved => match self.fingers.iter_mut().find(|finger| finger.id == id) {
                Some(finger) => {
                    finger.position = position;
                    true
                }
                None => false,
            },
            Phase::Ended => {
                let before = self.fingers.len();
                self.fingers.retain(|finger| finger.id != id);
                self.fingers.len() != before
            }
        }
    }

    /// Whether the Settings button was tapped since the last call.
    pub(crate) fn take_settings_request(&mut self) -> bool {
        std::mem::take(&mut self.settings_requested)
    }

    /// The pad as the input layer reads it: DualShock 4 slots, axes
    /// `[lx, ly, rx, lt, rt, ry]` with the triggers resting at -1.
    pub(crate) fn state(&self) -> RawInputState {
        let mut state = RawInputState {
            connected: true,
            ..RawInputState::default()
        };
        state.axes[3] = -1.0;
        state.axes[4] = -1.0;
        let widgets = layout(self.size);
        let widget = |control| widgets.iter().find(|widget| widget.control == control);
        for finger in &self.fingers {
            let Some(widget) = widget(finger.control) else {
                continue;
            };
            match finger.control {
                Control::Button(slot) => {
                    state.buttons[slot] = true;
                    if slot == L2 {
                        state.axes[3] = 1.0;
                    }
                    if slot == R2 {
                        state.axes[4] = 1.0;
                    }
                }
                Control::LeftStick => {
                    [state.axes[0], state.axes[1]] = stick(finger.position, widget);
                }
                Control::RightStick => {
                    [state.axes[2], state.axes[5]] = stick(finger.position, widget);
                }
                Control::Dpad => state.hats[0] = hat(finger.position, widget),
                Control::Settings => {}
            }
        }
        state
    }

    /// Draw the pad over everything, `points_per_pixel` converting from
    /// window pixels.
    pub(crate) fn paint(&self, painter: &egui::Painter, points_per_pixel: f32) {
        let state = self.state();
        let to = |point: [f32; 2]| egui::pos2(point[0], point[1]) * points_per_pixel;
        let ink = |pressed: bool| egui::Color32::from_white_alpha(if pressed { 200 } else { 90 });
        let fill = |pressed: bool| egui::Color32::from_white_alpha(if pressed { 70 } else { 22 });
        for widget in layout(self.size) {
            let center = to(widget.center);
            let radius = widget.radius * points_per_pixel;
            match widget.control {
                Control::Dpad => {
                    let arm = radius * 0.42;
                    for (direction, offset) in [
                        (0, [0.0, -1.0]),
                        (9000, [1.0, 0.0]),
                        (18000, [0.0, 1.0]),
                        (27000, [-1.0, 0.0]),
                    ] {
                        let pressed = state.hats[0].is_some_and(|hat| {
                            let difference = (i32::from(hat) - direction).rem_euclid(36000);
                            difference.min(36000 - difference) <= 4500
                        });
                        let arm_center = center + egui::vec2(offset[0], offset[1]) * radius * 0.62;
                        let rect = egui::Rect::from_center_size(arm_center, egui::vec2(arm, arm));
                        painter.rect_filled(rect, 4.0, fill(pressed));
                        painter.rect_stroke(
                            rect,
                            4.0,
                            egui::Stroke::new(2.0, ink(pressed)),
                            egui::StrokeKind::Inside,
                        );
                    }
                }
                Control::LeftStick | Control::RightStick => {
                    let axes = if widget.control == Control::LeftStick {
                        [state.axes[0], state.axes[1]]
                    } else {
                        [state.axes[2], state.axes[5]]
                    };
                    let moved = axes != [0.0, 0.0];
                    painter.circle(
                        center,
                        radius,
                        fill(false),
                        egui::Stroke::new(2.0, ink(false)),
                    );
                    painter.circle_filled(
                        center + egui::vec2(axes[0], axes[1]) * radius * 0.6,
                        radius * 0.42,
                        ink(moved).gamma_multiply(0.6),
                    );
                }
                Control::Button(slot) => {
                    let pressed = state.buttons[slot];
                    painter.circle(
                        center,
                        radius,
                        fill(pressed),
                        egui::Stroke::new(2.0, ink(pressed)),
                    );
                    glyph(painter, slot, center, radius * 0.5, ink(pressed));
                }
                Control::Settings => {
                    painter.circle(
                        center,
                        radius,
                        fill(false),
                        egui::Stroke::new(2.0, ink(false)),
                    );
                    // Three bars: the menu sign.
                    for row in [-1.0, 0.0, 1.0] {
                        let y = center.y + row * radius * 0.32;
                        painter.line_segment(
                            [
                                egui::pos2(center.x - radius * 0.45, y),
                                egui::pos2(center.x + radius * 0.45, y),
                            ],
                            egui::Stroke::new(2.0, ink(false)),
                        );
                    }
                }
            }
        }
    }
}

/// The face buttons' shapes, and the other buttons' names.
fn glyph(
    painter: &egui::Painter,
    slot: usize,
    center: egui::Pos2,
    size: f32,
    colour: egui::Color32,
) {
    let stroke = egui::Stroke::new(2.5, colour);
    match slot {
        TRIANGLE => {
            let points = [
                center + egui::vec2(0.0, -size),
                center + egui::vec2(size * 0.87, size * 0.5),
                center + egui::vec2(-size * 0.87, size * 0.5),
            ];
            painter.add(egui::Shape::closed_line(points.to_vec(), stroke));
        }
        CIRCLE => {
            painter.circle_stroke(center, size * 0.8, stroke);
        }
        CROSS => {
            let d = size * 0.75;
            painter.line_segment(
                [center + egui::vec2(-d, -d), center + egui::vec2(d, d)],
                stroke,
            );
            painter.line_segment(
                [center + egui::vec2(-d, d), center + egui::vec2(d, -d)],
                stroke,
            );
        }
        SQUARE => {
            let rect = egui::Rect::from_center_size(center, egui::vec2(size * 1.4, size * 1.4));
            painter.rect_stroke(rect, 0.0, stroke, egui::StrokeKind::Middle);
        }
        _ => {
            let label = match slot {
                L1 => "L1",
                L2 => "L2",
                R1 => "R1",
                R2 => "R2",
                L3 => "L3",
                R3 => "R3",
                SELECT => "SELECT",
                START => "START",
                _ => "",
            };
            let font = if label.len() > 2 { size * 0.55 } else { size };
            painter.text(
                center,
                egui::Align2::CENTER_CENTER,
                label,
                egui::FontId::proportional(font),
                colour,
            );
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/touch_overlay.rs"]
mod tests;
