//! One placement rule for every picture the application shows: the picture is
//! the largest box of its own aspect that fits the area it is given, centred
//! in that area; what is left over is the letterbox.
//!
//! [`fit`] is asserted against [`lycoris_render::view::letterbox_viewport`],
//! the capture path's viewport rule, so the window and a `--play-capture` place
//! the picture by the same arithmetic. [`show`] draws a single texture into
//! that placement; movies use [`fit`] for the outer canvas and draw their
//! clipped forty-strip mesh inside it (`movie_view::movie_strips`).

use egui::{Rect, Sense, Ui, Vec2, pos2, vec2};

/// The rectangle inside a texture that actually carries the picture, in
/// texture pixels: `[x, y, width, height]`.
///
/// The 3-D presenter renders into a 16:9 offscreen target and letterboxes the
/// game picture inside it, so its content rectangle is
/// [`content_rect`]'s. `None` means an unframed texture uses its whole raster.
pub type ContentRect = Option<[u32; 4]>;

/// The picture's rectangle inside a `width x height` render target for
/// `aspect`, in target pixels.
///
/// This is [`lycoris_render::view::letterbox_viewport`] under the name the
/// picture kinds share. It is the *capture* placement — the viewport the
/// offscreen render is restricted to — and it is also the source rectangle the
/// widget samples, which is why both read it from here.
pub fn content_rect(width: u32, height: u32, aspect: f32) -> std::io::Result<[u32; 4]> {
    lycoris_render::view::letterbox_viewport(width, height, aspect)
}

/// The largest `aspect` box that fits in `available`.
///
/// The points twin of [`content_rect`]'s pixel arithmetic: fit by width, and
/// fall back to fitting by height when that would overflow. Never zero, so a
/// collapsed panel still allocates a real widget.
#[must_use]
pub fn fit(available: Vec2, aspect: f32) -> Vec2 {
    if !aspect.is_finite() || aspect <= 0.0 {
        return vec2(available.x.max(1.0), available.y.max(1.0));
    }
    let width = available.x.max(1.0);
    let height = available.y.max(1.0);
    let mut fit = vec2(width, width / aspect);
    if fit.y > height {
        fit = vec2(height * aspect, height);
    }
    vec2(fit.x.max(1.0), fit.y.max(1.0))
}

/// The uv rectangle for `content` inside a `texture` of the given pixel size.
///
/// `None` — a texture that is nothing but the picture — is the whole texture.
#[must_use]
pub fn content_uv(texture: [u32; 2], content: ContentRect) -> Rect {
    let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    let (Some([x, y, w, h]), true) = (content, texture[0] != 0 && texture[1] != 0) else {
        return whole;
    };
    let (tw, th) = (texture[0] as f32, texture[1] as f32);
    Rect::from_min_max(
        pos2(x as f32 / tw, y as f32 / th),
        pos2((x + w) as f32 / tw, (y + h) as f32 / th),
    )
}

/// One picture, placed.
///
/// * `area` — what the layout gives the picture: the whole panel when
///   fullscreen, or the full width and the picture's own height when windowed.
/// * `aspect` — the outer canvas width:height: the 4:3 or 16:9 the user
///   selected.
/// * `content` — see [`ContentRect`].
///
/// Returns the response for the picture's rectangle only, so a drag that
/// started on a letterbox bar is not a camera drag.
pub fn show(
    ui: &mut Ui,
    texture: egui::TextureId,
    texture_size: [u32; 2],
    area: Vec2,
    aspect: f32,
    content: ContentRect,
    sense: Sense,
) -> egui::Response {
    let area = vec2(area.x.max(1.0), area.y.max(1.0));
    let (outer, _) = ui.allocate_exact_size(area, Sense::hover());
    let size = fit(area, aspect);
    let rect = Rect::from_center_size(outer.center(), size);
    egui::Image::new((texture, size))
        .uv(content_uv(texture_size, content))
        .paint_at(ui, rect);
    // A fixed salt, not the texture's id: the free camera's drag must survive
    // the presenter handing out a new texture between frames. Exactly one
    // picture is ever placed in a given `Ui`, so it cannot collide.
    ui.interact(rect, ui.id().with("lycoris-picture"), sense)
}

#[cfg(test)]
#[path = "../tests/unit/picture_placement/tests.rs"]
mod tests;
