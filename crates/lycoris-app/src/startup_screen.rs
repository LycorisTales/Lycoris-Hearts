//! Startup artwork and source selection before a game is opened.

#[derive(Default)]
pub(crate) struct StartupActions {
    pub load_game: bool,
    pub settings: bool,
    pub remember_changed: bool,
    /// A library game to boot (iOS).
    pub play: Option<std::path::PathBuf>,
    /// A library game's Remove button (iOS); the caller confirms.
    pub remove: Option<std::path::PathBuf>,
    /// A recent game's ✕ (desktop): forget it here; the file stays.
    pub forget: Option<std::path::PathBuf>,
}

/// The game list under the startup controls. On iOS it is the library: Load
/// Game becomes Add Game…, and each imported game gets a row and a Remove
/// button. On the desktop it is the recent games that loaded (`recent`):
/// a row plays the game and ✕ only forgets it.
pub(crate) struct LibraryView<'a> {
    pub entries: &'a [crate::game_library::LibraryEntry],
    /// The game whose Remove was tapped once; a second tap removes it.
    pub confirming: Option<&'a std::path::Path>,
    pub recent: bool,
}

pub(crate) fn show(
    ui: &mut egui::Ui,
    splash: Option<&egui::TextureHandle>,
    remember: Option<&mut bool>,
    enabled: bool,
    library: Option<LibraryView<'_>>,
) -> StartupActions {
    let available = ui.max_rect();
    ui.painter()
        .rect_filled(available, 0.0, egui::Color32::BLACK);
    let Some(splash) = splash else {
        return StartupActions::default();
    };
    let image_size = splash.size_vec2();
    let scale = (available.width() / image_size.x).min(available.height() / image_size.y);
    let artwork = egui::Rect::from_center_size(available.center(), image_size * scale);
    ui.painter().image(
        splash.id(),
        artwork,
        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
        egui::Color32::WHITE,
    );
    let Some(remember) = remember else {
        return StartupActions::default();
    };

    // Keep the controls in the artwork's open upper-right area as it scales.
    let control_scale = (artwork.width() / 1280.0).clamp(0.65, 1.5);
    // One column for every control, as wide as the longest game row needs
    // (up to a limit; a longer name is cut short with "…"), so the buttons,
    // the rows' ✕ and the options under them share one centre line.
    let remove_width = 44.0 * control_scale;
    let row_font = egui::FontId::proportional(15.0 * control_scale);
    let longest = library.as_ref().map_or(0.0, |library| {
        library
            .entries
            .iter()
            .map(|entry| {
                ui.painter()
                    .layout_no_wrap(row_label(entry), row_font.clone(), egui::Color32::BLACK)
                    .size()
                    .x
            })
            .fold(0.0, f32::max)
    });
    let row_needs = longest
        + 2.0 * ui.spacing().button_padding.x
        + 16.0 * control_scale
        + ui.spacing().item_spacing.x
        + remove_width;
    let width = (200.0 * control_scale)
        .max(row_needs)
        .min(artwork.width() * 0.3);
    // The library's rows extend the column down the artwork.
    let rows = library
        .as_ref()
        .map_or(0, |library| library.entries.len().min(6));
    let top = artwork.top() + artwork.height() * 0.14;
    let controls = egui::Rect::from_min_size(
        egui::pos2(artwork.right() - artwork.width() * 0.075 - width, top),
        egui::vec2(
            width,
            ((140.0 + 52.0 * rows as f32) * control_scale).min(artwork.bottom() - top),
        ),
    );
    let mut actions = StartupActions::default();
    ui.scope_builder(egui::UiBuilder::new().max_rect(controls), |ui| {
        if !enabled {
            ui.disable();
        }
        let accent = egui::Color32::from_rgb(132, 35, 53);
        let ink = egui::Color32::from_rgb(73, 55, 59);
        let mut visuals = egui::Visuals::light();
        visuals.override_text_color = Some(ink);
        visuals.widgets.inactive.weak_bg_fill = egui::Color32::from_white_alpha(210);
        visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, accent.gamma_multiply(0.65));
        visuals.widgets.hovered.weak_bg_fill = egui::Color32::from_rgb(250, 234, 237);
        visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, accent);
        visuals.widgets.active.weak_bg_fill = egui::Color32::from_rgb(241, 214, 221);
        visuals.selection.bg_fill = accent;
        ui.style_mut().visuals = visuals;
        ui.spacing_mut().item_spacing.y = 12.0 * control_scale;
        ui.spacing_mut().icon_width = 16.0 * control_scale;
        ui.spacing_mut().icon_width_inner = 10.0 * control_scale;
        ui.vertical_centered(|ui| {
            actions.load_game = ui
                .add_sized(
                    [width, 46.0 * control_scale],
                    egui::Button::new(
                        egui::RichText::new(if library.as_ref().is_some_and(|view| !view.recent) {
                            "Add Game…"
                        } else {
                            "Load Game"
                        })
                        .size(22.0 * control_scale)
                        .color(accent),
                    )
                    .corner_radius(4),
                )
                .clicked();
            if let Some(library) = &library {
                library_rows(
                    ui,
                    library,
                    width,
                    remove_width,
                    control_scale,
                    accent,
                    &mut actions,
                );
            }
            actions.remember_changed = ui
                .checkbox(
                    remember,
                    egui::RichText::new("Auto-Load").size(15.0 * control_scale),
                )
                .on_hover_text("Open this game automatically next time.")
                .changed();
            // A small button in the column's style.
            actions.settings = ui
                .add_sized(
                    [96.0 * control_scale, 28.0 * control_scale],
                    egui::Button::new(
                        egui::RichText::new("Settings")
                            .size(13.0 * control_scale)
                            .color(accent),
                    )
                    .corner_radius(4),
                )
                .clicked();
        });
    });
    actions
}

/// What the startup screen shows while a game waits on its upscaled
/// textures.
pub(crate) enum UpscaleView {
    /// Ask whether to prepare them, saying the room that takes and the
    /// room there is.
    Prompt(crate::upscaled::Room),
    /// They are being prepared: how far, in thousandths, how many pictures
    /// so far, and for how long.
    Baking {
        permille: u16,
        baked: usize,
        elapsed: std::time::Duration,
        stopping: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UpscaleAction {
    /// Prepare them.
    Yes,
    /// Play with the game's own textures.
    No,
    /// Stop preparing and play with the game's own textures.
    Cancel,
}

/// The startup artwork with the upscaled-textures question, or the progress
/// of preparing them, where the game list otherwise is.
pub(crate) fn show_upscale(
    ui: &mut egui::Ui,
    splash: Option<&egui::TextureHandle>,
    view: &UpscaleView,
) -> Option<UpscaleAction> {
    let available = ui.max_rect();
    ui.painter()
        .rect_filled(available, 0.0, egui::Color32::BLACK);
    // Without the artwork the panel still has to be answerable: a game is
    // waiting on it. It is then drawn on a plain light ground.
    let artwork = match splash {
        Some(splash) => {
            let image_size = splash.size_vec2();
            let scale = (available.width() / image_size.x).min(available.height() / image_size.y);
            let artwork = egui::Rect::from_center_size(available.center(), image_size * scale);
            ui.painter().image(
                splash.id(),
                artwork,
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
            artwork
        }
        None => {
            ui.painter()
                .rect_filled(available, 0.0, egui::Color32::from_rgb(244, 238, 228));
            available
        }
    };
    // The same column the game list uses, a little wider for sentences.
    let control_scale = (artwork.width() / 1280.0).clamp(0.65, 1.5);
    let width = (300.0 * control_scale).min(artwork.width() * 0.3);
    let top = artwork.top() + artwork.height() * 0.14;
    let controls = egui::Rect::from_min_size(
        egui::pos2(artwork.right() - artwork.width() * 0.075 - width, top),
        egui::vec2(width, (320.0 * control_scale).min(artwork.bottom() - top)),
    );
    let mut action = None;
    ui.scope_builder(egui::UiBuilder::new().max_rect(controls), |ui| {
        let accent = egui::Color32::from_rgb(132, 35, 53);
        let ink = egui::Color32::from_rgb(73, 55, 59);
        let mut visuals = egui::Visuals::light();
        visuals.override_text_color = Some(ink);
        visuals.widgets.inactive.weak_bg_fill = egui::Color32::from_white_alpha(210);
        visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, accent.gamma_multiply(0.65));
        visuals.widgets.hovered.weak_bg_fill = egui::Color32::from_rgb(250, 234, 237);
        visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, accent);
        visuals.widgets.active.weak_bg_fill = egui::Color32::from_rgb(241, 214, 221);
        visuals.selection.bg_fill = accent;
        ui.style_mut().visuals = visuals;
        ui.spacing_mut().item_spacing.y = 10.0 * control_scale;
        let title = |ui: &mut egui::Ui, text: &str| {
            ui.label(
                egui::RichText::new(text)
                    .size(20.0 * control_scale)
                    .color(accent),
            );
        };
        let body = |ui: &mut egui::Ui, text: &str| {
            ui.label(egui::RichText::new(text).size(14.0 * control_scale));
        };
        let button = |ui: &mut egui::Ui, text: &str, wide: f32| {
            ui.add_sized(
                [wide, 36.0 * control_scale],
                egui::Button::new(
                    egui::RichText::new(text)
                        .size(17.0 * control_scale)
                        .color(accent),
                )
                .corner_radius(4),
            )
            .clicked()
        };
        ui.vertical_centered(|ui| match view {
            UpscaleView::Prompt(room) => {
                title(ui, "Upscaled Textures");
                body(
                    ui,
                    "Prepare sharper textures and text for this game? It takes several \
                     minutes and is done one time: they are kept on disk and reused at \
                     every launch. You can turn them on, off or remove them later in \
                     Settings.",
                );
                let gigabytes = |bytes: u64| bytes as f64 / (1024.0 * 1024.0 * 1024.0);
                body(
                    ui,
                    &match room.free {
                        Some(free) => format!(
                            "Needs about {:.1} GB of disk space; {:.1} GB is free.",
                            gigabytes(room.needed),
                            gigabytes(free)
                        ),
                        None => format!(
                            "Needs about {:.1} GB of disk space.",
                            gigabytes(room.needed)
                        ),
                    },
                );
                if !room.enough() {
                    body(ui, "There is not enough free space to prepare them.");
                } else if button(ui, "Prepare", width) {
                    action = Some(UpscaleAction::Yes);
                }
                if button(ui, "Not now", width) {
                    action = Some(UpscaleAction::No);
                }
            }
            UpscaleView::Baking {
                permille,
                baked,
                elapsed,
                stopping,
            } => {
                title(ui, "Preparing Textures");
                ui.add(
                    egui::ProgressBar::new(f32::from(*permille) / 1000.0)
                        .desired_width(width)
                        .fill(accent)
                        .text(format!("{}%", permille / 10)),
                );
                let seconds = elapsed.as_secs();
                body(
                    ui,
                    &format!("{baked} pictures · {}:{:02}", seconds / 60, seconds % 60),
                );
                if *stopping {
                    body(ui, "Stopping…");
                } else if button(ui, "Cancel", width * 0.5) {
                    action = Some(UpscaleAction::Cancel);
                }
            }
        });
    });
    action
}

/// A game row's label: its name and size.
fn row_label(entry: &crate::game_library::LibraryEntry) -> String {
    format!("{}  ·  {}", entry.name, entry.size_label())
}

/// One row per library game: its name and size boots it, and the button
/// beside it removes the app's copy (a second tap confirms).
fn library_rows(
    ui: &mut egui::Ui,
    library: &LibraryView<'_>,
    width: f32,
    remove_width: f32,
    control_scale: f32,
    accent: egui::Color32,
    actions: &mut StartupActions,
) {
    egui::ScrollArea::vertical()
        .max_height(52.0 * 6.0 * control_scale)
        .show(ui, |ui| {
            for entry in library.entries {
                ui.horizontal(|ui| {
                    let play = egui::Button::new(
                        egui::RichText::new(row_label(entry)).size(15.0 * control_scale),
                    )
                    .corner_radius(4)
                    .truncate();
                    let play_width = width - remove_width - ui.spacing().item_spacing.x;
                    if ui
                        .add_sized([play_width, 40.0 * control_scale], play)
                        .clicked()
                    {
                        actions.play = Some(entry.path.clone());
                    }
                    let confirming = library.confirming == Some(entry.path.as_path());
                    let remove = egui::Button::new(
                        egui::RichText::new(if confirming { "Sure?" } else { "×" })
                            .size(13.0 * control_scale)
                            .color(accent),
                    )
                    .corner_radius(4);
                    if ui
                        .add_sized([remove_width, 40.0 * control_scale], remove)
                        .clicked()
                    {
                        if library.recent {
                            actions.forget = Some(entry.path.clone());
                        } else {
                            actions.remove = Some(entry.path.clone());
                        }
                    }
                });
            }
        });
}
