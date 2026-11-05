//! The macOS Touch Bar's game side: the camp art read for the attached disc,
//! and the bar redrawn whenever the party facts the simulation publishes
//! would draw differently (`touch_bar_art`, `lycoris_platform::touch_bar`).
//! Elsewhere every method does nothing.
use crate::touch_bar_art::{PartyFacts, TouchBarArt};
use egui_winit::winit::window::Window;
use std::{io, path::Path, thread::JoinHandle};

/// The facts as the bar draws them: the clock only by its dial, so a tick
/// that leaves the dial alone draws nothing new.
type Shown = Option<(PartyFacts, (usize, u32))>;

#[derive(Default)]
pub(super) struct TouchBar {
    /// The disc's camp art, read off the main thread.
    loading: Option<JoinHandle<io::Result<TouchBarArt>>>,
    art: Option<TouchBarArt>,
    /// What the bar shows now; None until the first sync with art.
    shown: Option<Shown>,
}

fn shown(facts: Option<&PartyFacts>) -> Shown {
    facts.map(|facts| {
        let mut plain = facts.clone();
        plain.camp.clock = 0;
        let (face, angle) = crate::camp_menu_draw::clock_dial(facts.camp.clock);
        (plain, (face, angle.to_bits()))
    })
}

impl TouchBar {
    /// Give the game window the bar (empty until a game's facts arrive).
    pub(super) fn install(window: &Window) {
        #[cfg(target_os = "macos")]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(handle) = window.window_handle()
                && let RawWindowHandle::AppKit(handle) = handle.as_raw()
            {
                lycoris_platform::touch_bar::install(handle.ns_view);
            }
        }
        let _ = window;
    }

    /// Read the camp art of the disc at `path`.
    pub(super) fn attach(&mut self, path: &Path, build: Option<lycoris_core::GameBuild>) {
        self.detach();
        let Some(build) = build.filter(|_| cfg!(target_os = "macos")) else {
            return;
        };
        let path = path.to_owned();
        self.loading = Some(std::thread::spawn(move || {
            let source = lycoris_formats::source::open_source(
                &path,
                lycoris_formats::source::DEFAULT_READ_LIMIT,
            )?;
            TouchBarArt::load(source.as_ref(), build)
        }));
    }

    pub(super) fn detach(&mut self) {
        self.loading = None;
        self.art = None;
        if self.shown.take().is_some() {
            #[cfg(target_os = "macos")]
            lycoris_platform::touch_bar::clear();
        }
    }

    /// Show `facts` (None: no game running), redrawing only on a change.
    pub(super) fn sync(&mut self, facts: Option<&PartyFacts>) {
        if let Some(loading) = self.loading.take_if(|loading| loading.is_finished()) {
            match loading.join() {
                Ok(Ok(art)) => {
                    self.art = Some(art);
                    self.shown = None;
                }
                Ok(Err(error)) => eprintln!("touch bar: camp art unavailable: {error}"),
                Err(_) => eprintln!("touch bar: reading the camp art panicked"),
            }
        }
        let Some(art) = &self.art else {
            return;
        };
        let next = shown(facts);
        if self.shown.as_ref() == Some(&next) {
            return;
        }
        self.shown = Some(next);
        #[cfg(target_os = "macos")]
        {
            use lycoris_platform::touch_bar::{self as bar, Detail, Member, Picture};
            fn picture(picture: &crate::touch_bar_art::Picture) -> Picture<'_> {
                Picture {
                    width: picture.width,
                    height: picture.height,
                    rgba: &picture.rgba,
                }
            }
            match facts.map(|facts| art.pictures(facts)) {
                None => bar::clear(),
                Some(Ok(pictures)) => {
                    let members: [Option<Member<'_>>; bar::MEMBERS] = std::array::from_fn(|slot| {
                        pictures.members[slot].as_ref().map(|member| Member {
                            portrait: picture(&member.portrait),
                            details: member
                                .details
                                .iter()
                                .map(|detail| Detail {
                                    picture: picture(&detail.picture),
                                    optional: detail.optional,
                                })
                                .collect(),
                        })
                    });
                    let status: Vec<_> = pictures.status.iter().map(picture).collect();
                    bar::show(&members, &status);
                }
                Some(Err(error)) => {
                    eprintln!("touch bar: {error}");
                    bar::clear();
                }
            }
        }
        let _ = art;
    }
}
