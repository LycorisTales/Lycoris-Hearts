//! The Event Skip prompt (the Square glyph and a skip icon at the top right
//! of the game picture) and the black cover shown while a skip runs.
use crate::settings_draw::SettingsArtwork;
use std::time::{Duration, Instant};

/// How long the prompt stays up after it appears.
const SHOWN: Duration = Duration::from_secs(5);
const FADE: Duration = Duration::from_millis(300);
/// How long a scene must hold control before the prompt first appears, so a
/// moment between two choices does not flash it.
const SETTLE: Duration = Duration::from_millis(300);
/// How long Square is held to start a skip.
const HOLD: Duration = Duration::from_millis(1500);
/// The cover's fade, ten frames each way.
const COVER_FADE: Duration = Duration::from_nanos(166_666_667);

/// The plain square in the font's Shift-JIS row, low byte first.
const PLAIN_SQUARE: u16 = 0xA081;

/// What the prompt follows each poll.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PromptInput {
    /// The setting is on, no skip is running and no host menu is open.
    pub enabled: bool,
    /// A scene that may be skipped holds control.
    pub available: bool,
    /// Square is held on the mapped pad.
    pub square: bool,
    pub now: Instant,
}

/// When the prompt shows and when a held Square has asked for the skip.
#[derive(Debug, Default)]
pub(crate) struct EventSkipPrompt {
    offered: bool,
    /// Since when a scene that may be skipped has held control.
    available_since: Option<Instant>,
    /// Fading in from then.
    shown_since: Option<Instant>,
    /// Fully shown until then, fading after.
    shown_until: Option<Instant>,
    /// When the hold in progress began.
    held_since: Option<Instant>,
    square: bool,
}
impl EventSkipPrompt {
    /// Follow the scene and the pad. `true` once, when the hold completes:
    /// the skip is to be started.
    pub(crate) fn update(&mut self, input: PromptInput) -> bool {
        let pressed = input.square && !self.square;
        let released = !input.square && self.square;
        self.square = input.square;
        if !input.enabled || !input.available {
            self.offered = false;
            self.available_since = None;
            self.shown_since = None;
            self.shown_until = None;
            self.held_since = None;
            return false;
        }
        let since = *self.available_since.get_or_insert(input.now);
        if !self.offered {
            if input.now.saturating_duration_since(since) < SETTLE {
                return false;
            }
            self.offered = true;
            self.show(input.now);
        }
        if pressed {
            if self.alpha(input.now) <= 0.0 {
                self.shown_since = Some(input.now);
            }
            self.held_since = Some(input.now);
        }
        if released && self.held_since.take().is_some() {
            self.shown_until = Some(input.now + SHOWN);
        }
        if self
            .held_since
            .is_some_and(|since| input.now.saturating_duration_since(since) >= HOLD)
        {
            self.held_since = None;
            self.shown_until = None;
            return true;
        }
        false
    }
    /// A click or tap on the prompt's place. `true` when the prompt was
    /// showing: the skip is to be started. A hidden prompt shows again.
    pub(crate) fn activate(&mut self, now: Instant) -> bool {
        if !self.offered {
            return false;
        }
        if self.alpha(now) > 0.0 {
            self.held_since = None;
            self.shown_until = None;
            return true;
        }
        self.show(now);
        false
    }
    /// Show the prompt for its time, fading in if it was hidden.
    fn show(&mut self, now: Instant) {
        if self.alpha(now) <= 0.0 {
            self.shown_since = Some(now);
        }
        self.shown_until = Some(now + SHOWN);
    }
    /// The pointer moved over the game: the prompt shows for its time again.
    pub(crate) fn reveal(&mut self, now: Instant) {
        if self.offered && self.held_since.is_none() {
            self.show(now);
        }
    }
    /// The pointer rests on the showing prompt: it stays up.
    pub(crate) fn hovered(&mut self, now: Instant) {
        if self.offered && self.held_since.is_none() && self.alpha(now) > 0.0 {
            self.shown_until = Some(now + SHOWN);
        }
    }
    /// Whether a skippable scene holds control and the prompt may be asked for.
    pub(crate) fn offered(&self) -> bool {
        self.offered
    }
    /// The prompt's opacity, 0..=1.
    pub(crate) fn alpha(&self, now: Instant) -> f32 {
        if !self.offered {
            return 0.0;
        }
        let fade_in = self.shown_since.map_or(0.0, |since| {
            (now.saturating_duration_since(since).as_secs_f32() / FADE.as_secs_f32())
                .clamp(0.0, 1.0)
        });
        if self.held_since.is_some() {
            return fade_in;
        }
        let fade_out = self.shown_until.map_or(0.0, |until| {
            let past = now.saturating_duration_since(until);
            (1.0 - past.as_secs_f32() / FADE.as_secs_f32()).clamp(0.0, 1.0)
        });
        fade_in.min(fade_out)
    }
    /// How far the hold has come, 0..=1.
    pub(crate) fn progress(&self, now: Instant) -> f32 {
        self.held_since.map_or(0.0, |since| {
            (now.saturating_duration_since(since).as_secs_f32() / HOLD.as_secs_f32())
                .clamp(0.0, 1.0)
        })
    }
}

/// The black over the game picture while a skip runs: it follows the status
/// it is given and nothing else, so it cannot outlast the skip.
#[derive(Debug, Default)]
pub(crate) struct EventSkipCover {
    level: f32,
    at: Option<Instant>,
}
impl EventSkipCover {
    /// Move toward black while `skipping`, toward clear otherwise, and
    /// answer the cover's opacity, 0..=1.
    pub(crate) fn follow(&mut self, skipping: bool, now: Instant) -> f32 {
        let step = self.at.map_or(0.0, |at| {
            now.saturating_duration_since(at).as_secs_f32() / COVER_FADE.as_secs_f32()
        });
        self.at = Some(now);
        self.level = if skipping {
            (self.level + step).min(1.0)
        } else {
            (self.level - step).max(0.0)
        };
        self.level
    }
    /// Drop the cover at once: no game is running.
    pub(crate) fn clear(&mut self) {
        self.level = 0.0;
        self.at = None;
    }
    pub(crate) fn visible(&self) -> bool {
        self.level > 0.0
    }
}

/// The prompt's measures in `frame`, the composed game picture.
struct Layout {
    pad_width: f32,
    icon: f32,
    stroke: f32,
    radius: f32,
    centre: egui::Pos2,
    rect: egui::Rect,
}
/// How much larger the prompt is under the pointer.
const GROWN: f32 = 1.12;

fn layout(frame: egui::Rect, grow: f32) -> Option<Layout> {
    let unit = frame.height() / 448.0;
    if unit <= 0.0 {
        return None;
    }
    // Grown, the prompt keeps its centre.
    let line = unit * (1.0 + (GROWN - 1.0) * grow.clamp(0.0, 1.0));
    // The pad glyph's ink fills a box this wide, as in a half-width cell 30
    // lines tall.
    let pad_width = 15.0 * line;
    let icon = 7.5 * line;
    let stroke = 1.5 * line;
    let radius = pad_width * 0.5 + 2.0 * line;
    let gap = 4.0 * line;
    let width = radius * 2.0 + stroke + gap + icon * 1.9;
    let anchor = egui::pos2(frame.right() - 30.0 * unit, frame.top() + 13.0 * unit);
    let rect = egui::Rect::from_center_size(
        egui::pos2(anchor.x - width * unit / line * 0.5, anchor.y),
        egui::vec2(width, radius * 2.0 + stroke),
    );
    Some(Layout {
        pad_width,
        icon,
        stroke,
        radius,
        centre: egui::pos2(rect.left() + radius + stroke * 0.5, anchor.y),
        rect,
    })
}

/// The rectangle the prompt takes in `frame`, the composed game picture.
pub(crate) fn rect(frame: egui::Rect) -> Option<egui::Rect> {
    layout(frame, 0.0).map(|layout| layout.rect)
}

/// Draw the prompt in `frame` at `alpha`: the Square glyph with the skip
/// icon close behind it, at the top right. The hold's `progress` is a ring
/// that closes around the Square glyph; `grow`, 0..=1, is how far the prompt
/// has grown under the pointer. Nothing is drawn at zero alpha.
pub(crate) fn paint(
    painter: &egui::Painter,
    frame: egui::Rect,
    art: &mut SettingsArtwork,
    alpha: f32,
    progress: f32,
    grow: f32,
) {
    let Some(Layout {
        pad_width,
        icon,
        stroke,
        radius,
        centre,
        rect,
    }) = layout(frame, grow)
    else {
        return;
    };
    let alpha = alpha.clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return;
    }
    let level = (alpha * 255.0).round() as u8;
    let tint = egui::Color32::from_white_alpha(level);
    // A font whose cells are as wide as tall draws its pad glyphs round; one
    // with half-width cells stores them stretched. Either way the cell is
    // drawn `pad_width` wide, and the glyph's ink is centred in the ring.
    let cell_height = pad_width / art.glyph_cell_width(1.0);
    let word = crate::game_settings::Ps2Button::Square.glyph_word();
    let square = word.is_some_and(|word| {
        art.pad_glyph_ink(painter.ctx(), word).is_some_and(|ink| {
            let at = egui::pos2(
                centre.x - (ink[0] + ink[2]) as f32 / 64.0 * pad_width,
                centre.y - (ink[1] + ink[3]) as f32 / 64.0 * cell_height,
            );
            art.paint_pad_glyph_wide(painter, at, word, cell_height, Some(pad_width), level)
        })
    });
    if !square {
        let at = egui::pos2(centre.x - pad_width * 0.5, centre.y - cell_height * 0.5);
        art.paint_symbol_wide(painter, at, PLAIN_SQUARE, cell_height, pad_width, tint);
    }
    crate::touch_overlay::paint_skip_icon(
        painter,
        egui::pos2(rect.right() - icon * 0.95, centre.y),
        icon,
        tint,
    );
    let progress = progress.clamp(0.0, 1.0);
    if progress > 0.0 {
        let steps = ((progress * 64.0).ceil() as usize).max(1);
        let points = (0..=steps)
            .map(|step| {
                let angle = std::f32::consts::TAU * progress * step as f32 / steps as f32
                    - std::f32::consts::FRAC_PI_2;
                centre + egui::vec2(angle.cos(), angle.sin()) * radius
            })
            .collect::<Vec<_>>();
        painter.add(egui::Shape::line(points, egui::Stroke::new(stroke, tint)));
    }
}

/// The running figure on a skip's cover: it runs while the skip does and
/// stands where it is once the skip ends.
#[derive(Debug, Default)]
pub(crate) struct EventSkipRunner {
    started: Option<Instant>,
    /// The frames it had run when the skip ended.
    stopped: Option<f32>,
}
impl EventSkipRunner {
    /// Follow the cover, at `cover` opacity, while the skip is `running`:
    /// the frames the figure has run and whether it stands, or `None` with
    /// no cover.
    pub(crate) fn follow(
        &mut self,
        running: bool,
        cover: f32,
        now: Instant,
    ) -> Option<(f32, bool)> {
        if cover <= 0.0 {
            *self = Self::default();
            return None;
        }
        if running && let Some(frames) = self.stopped.take() {
            self.started = now.checked_sub(Duration::from_secs_f32(frames / 60.0));
        }
        let started = *self.started.get_or_insert(now);
        let frames = now.saturating_duration_since(started).as_secs_f32() * 60.0;
        if running {
            Some((frames, false))
        } else {
            Some((*self.stopped.get_or_insert(frames), true))
        }
    }
}

/// Draw the running figure with its feet on the bottom edge of `frame`, the composed game
/// picture, at `alpha`: `frames` into its run it has come in from the left
/// edge toward the right, and comes in from the left again once past it;
/// `standing`, it shows its end pose.
pub(crate) fn paint_runner(
    painter: &egui::Painter,
    frame: egui::Rect,
    art: &mut SettingsArtwork,
    frames: f32,
    standing: bool,
    alpha: f32,
) {
    let alpha = alpha.clamp(0.0, 1.0);
    let unit = frame.height() / 448.0;
    if alpha <= 0.0 || unit <= 0.0 {
        return;
    }
    let Some(runner) = art.wait_runner(painter.ctx()) else {
        return;
    };
    let [x0, y0, x1, y1] = runner.area;
    let size = egui::vec2((x1 - x0) * unit, (y1 - y0) * unit);
    let lane = frame.width() + size.x;
    let travel = (frames * runner.step * unit).rem_euclid(lane.max(1.0));
    let at = egui::pos2(frame.left() - size.x + travel, frame.bottom() - size.y);
    let texture = if standing {
        Some(runner.end)
    } else {
        let clock = frames.rem_euclid(runner.period.max(1.0));
        runner
            .poses
            .iter()
            .take_while(|(start, _)| *start <= clock)
            .last()
            .or(runner.poses.first())
            .map(|(_, texture)| *texture)
    };
    let Some(texture) = texture else {
        return;
    };
    painter.with_clip_rect(frame).image(
        texture,
        egui::Rect::from_min_size(at, size),
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        egui::Color32::from_white_alpha((alpha * 255.0).round() as u8),
    );
}

#[cfg(test)]
#[path = "../tests/unit/event_skip_prompt/tests.rs"]
mod tests;
