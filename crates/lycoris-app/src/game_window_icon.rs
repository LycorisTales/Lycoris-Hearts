//! The window icon follows the controlled character's camp face tile, and is
//! the app icon whenever there is no face to show.
//!
//! Host presentation only. It goes through winit's `Window::set_window_icon`,
//! which a platform without per-window icons (macOS, Wayland) ignores. On
//! Windows the taskbar button follows the same rule through its separate big
//! icon, and the app icon is the executable's own icon resource (build.rs).
//! The face art comes from the attached source's disc file 205, never from
//! the executable.
use super::*;
use egui_winit::winit::window::Icon;
use lycoris_formats::fis::AlphaScale;
use lycoris_session_assets::item_window::FaceIcons;
use std::{io, path::Path};

#[derive(Default)]
pub(super) struct WindowIcon {
    faces: Option<FaceIcons>,
    /// The pair last applied or refused, so a missing face is not decoded
    /// again every loop. `None` is the app icon.
    shown: Option<(u16, u8)>,
    /// Whether the window was full screen at the last `sync`.
    fullscreen: bool,
}

/// Show `portrait`, or the app icon without one, on the title bar and, on
/// Windows, the taskbar button.
pub(super) fn show(window: &Window, portrait: Option<Icon>) {
    #[cfg(windows)]
    {
        use egui_winit::winit::platform::windows::WindowExtWindows;
        let scale = window.scale_factor();
        window.set_taskbar_icon(portrait.clone().or_else(|| app_icon(32, scale)));
        window.set_window_icon(portrait.or_else(|| app_icon(16, scale)));
    }
    #[cfg(not(windows))]
    window.set_window_icon(portrait);
}

/// The executable's icon group 1 at `size` logical pixels. Windows picks the
/// nearest of the embedded sizes. None in a binary without the resource.
#[cfg(windows)]
fn app_icon(size: u32, scale: f64) -> Option<Icon> {
    use egui_winit::winit::{dpi::PhysicalSize, platform::windows::IconExtWindows};
    let side = (f64::from(size) * scale).round() as u32;
    Icon::from_resource(1, Some(PhysicalSize::new(side, side))).ok()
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

    /// Apply the icon again once the window is first shown. Set while the
    /// window was hidden, the taskbar button still opened with the generic
    /// icon (the executable's, through the shell icon cache) and only took
    /// the window icon at the next change. The next `sync` restores a face.
    pub(super) fn shown(&mut self, window: &Window) {
        self.shown = None;
        show(window, None);
    }

    pub(super) fn detach(&mut self, window: Option<&Window>) {
        self.faces = None;
        if self.shown.take().is_some()
            && let Some(window) = window
        {
            show(window, None);
        }
    }

    pub(super) fn sync(&mut self, window: &Window, face: Option<(u16, u8)>) {
        // Windows keeps an icon set while the window had no title bar but
        // draws none when the title bar comes back, so leaving full screen
        // applies the icon again.
        let fullscreen = window.fullscreen().is_some();
        let title_bar_back = std::mem::replace(&mut self.fullscreen, fullscreen) && !fullscreen;
        let face = face.filter(|_| self.faces.is_some());
        if face == self.shown && !title_bar_back {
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
        show(window, icon);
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
