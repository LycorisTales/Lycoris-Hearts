//! The window icon follows the controlled character's camp face tile.
//!
//! Host presentation only. It goes through winit's portable
//! `Window::set_window_icon`; a platform without per-window icons (macOS,
//! Wayland) ignores the call, so nothing here is platform-specific. The art
//! comes from the attached source's disc file 205, never from the executable.
use super::*;
use egui_winit::winit::window::Icon;
use lycoris_formats::fis::AlphaScale;
use lycoris_session_assets::item_window::FaceIcons;
use std::{io, path::Path};

#[derive(Default)]
pub(super) struct WindowIcon {
    faces: Option<FaceIcons>,
    /// The pair last applied or refused, so a missing face is not decoded
    /// again every loop. `None` is the platform's default icon.
    shown: Option<(u16, u8)>,
}

impl WindowIcon {
    /// Load the face archive for a newly attached source. Failure keeps the
    /// default icon and is reported once; it never stops the game.
    pub(super) fn attach(&mut self, path: &Path) {
        self.faces =
            lycoris_formats::source::open_source(path, lycoris_formats::source::DEFAULT_READ_LIMIT)
                .and_then(|source| FaceIcons::load(source.as_ref()))
                .map_err(|error| eprintln!("window icon: face archive unavailable: {error}"))
                .ok();
        self.shown = None;
    }

    pub(super) fn detach(&mut self, window: Option<&Window>) {
        self.faces = None;
        if self.shown.take().is_some()
            && let Some(window) = window
        {
            window.set_window_icon(None);
        }
    }

    pub(super) fn sync(&mut self, window: &Window, face: Option<(u16, u8)>) {
        let face = face.filter(|_| self.faces.is_some());
        if face == self.shown {
            return;
        }
        self.shown = face;
        let icon = face
            .zip(self.faces.as_ref())
            .and_then(|((character, selector), faces)| {
                face_icon(faces, character, selector)
                    .map_err(|error| eprintln!("window icon: face {character}/{selector}: {error}"))
                    .ok()
                    .flatten()
            });
        window.set_window_icon(icon);
    }
}

fn face_icon(faces: &FaceIcons, character: u16, selector: u8) -> io::Result<Option<Icon>> {
    let Some(rgba) = crate::camp_dynamic_draw::face_icon_rgba(faces, character, selector)? else {
        return Ok(None);
    };
    // Host 0..255 alpha: the tile's GS 0x80 is opaque.
    let rgba = rgba.into_scale(AlphaScale::Host8Bit)?;
    let [width, height] = rgba.dimensions;
    Icon::from_rgba(rgba.pixels.concat(), width, height)
        .map(Some)
        .map_err(io::Error::other)
}
