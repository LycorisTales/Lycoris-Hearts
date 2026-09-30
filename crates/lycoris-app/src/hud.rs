//! The side HUD a release build shows beside the cutscene picture.
//!
//! A release build compiles the research tooling out (`Cargo.toml`'s
//! `debug-ui`), so the placement/triangle/actor line that used to sit above the
//! picture, the presentation-state line below it and the whole inspector are
//! gone. The remaining facts are the tick,
//! the loaded map, the event number and the talk packet while one is open —
//! and they are drawn **to the side** of the picture, never over it.
//!
//! The strings are the ones the debug read-outs already print, so the two
//! builds never disagree about a number:
//!
//! * the tick is `SimulationStatus::tick`, the same word the debug transport's
//!   `"… · tick N · … Runs"` line prints;
//! * the map line is [`crate::presentation::Presenter::last_map`], which
//!   `observe` builds from the presented packet's own `map` record;
//! * the talk packet is [`crate::presentation::Presenter::last_message`], built
//!   from the presented packet's `overlay.message`.
//!
//! * the movie line is [`crate::movie_view::MovieWorkspace::status_line`],
//!   which the script-owned movie used to paint inside the picture itself.
//!
//! [`lines`] is a pure function of those inputs so both builds' text can be
//! asserted in a unit test without a device or a window.

/// The facts the side HUD is built from. Every one of them is `None` until the
/// pipeline has actually produced it; the HUD says so rather than inventing a
/// value.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct HudFacts<'a> {
    /// `SimulationStatus::tick`, when a session exists.
    pub tick: Option<u64>,
    /// The running event as `(file, script)`, or the selection before its first Run.
    pub event: Option<(u32, u32)>,
    /// `Presenter::last_map()` — the presented picture's own map record.
    pub map: Option<&'a str>,
    /// `Presenter::last_message()` — the presented picture's own message
    /// packet. Only shown while the window is open.
    pub message: Option<&'a str>,
    /// `MovieWorkspace::status_line()` while a script-owned movie is the
    /// event's picture: the presented movie frame and the colour conversion
    /// that produced it.
    ///
    /// This line used to be painted **inside** the picture by
    /// `MovieWorkspace::central`, in every build and in fullscreen viewing.
    /// It is a status line, so it belongs here with the rest of them: beside
    /// the picture, never on it, and absent altogether while fullscreen
    /// viewing shows the picture alone (the HUD panel is not drawn then).
    pub movie: Option<&'a str>,
}

const OPEN_WINDOW_PREFIX: &str = "window open";

/// True when `line` describes an open talk window.
#[must_use]
pub fn window_is_open(line: &str) -> bool {
    line.starts_with(OPEN_WINDOW_PREFIX)
}

/// The HUD's lines, in the order they are drawn. Never empty: a build with no
/// session still says what it is waiting for, so an empty strip can never be
/// mistaken for a missing HUD.
#[must_use]
pub fn lines(facts: &HudFacts<'_>) -> Vec<String> {
    let mut out = Vec::with_capacity(5);
    out.push(match facts.tick {
        Some(tick) => format!("tick {tick}"),
        None => "tick —".to_owned(),
    });
    out.push(match facts.event {
        Some((file, script)) => format!("event {file}/{script}"),
        None => "event —".to_owned(),
    });
    out.push(match facts.map {
        Some(map) => map.to_owned(),
        None => "no map presented".to_owned(),
    });
    if let Some(movie) = facts.movie {
        out.push(movie.to_owned());
    }
    if let Some(message) = facts.message.filter(|line| window_is_open(line)) {
        out.push(message.to_owned());
    }
    out
}

/// One line for a log or a report: the HUD's own text, joined. This is what a
/// `--play` run prints so the evidence for a release capture states the HUD
/// beside the picture rather than describing it.
#[must_use]
pub fn log_line(facts: &HudFacts<'_>) -> String {
    format!("hud: {}", lines(facts).join(" | "))
}

#[cfg(test)]
#[path = "../tests/unit/hud/tests.rs"]
mod tests;
