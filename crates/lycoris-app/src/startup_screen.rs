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
}

/// The iOS game library under the startup controls: Load Game becomes Add
/// Game…, and each imported game gets a row and a Remove button.
pub(crate) struct LibraryView<'a> {
    pub entries: &'a [crate::game_library::LibraryEntry],
    /// The game whose Remove was tapped once; a second tap removes it.
    pub confirming: Option<&'a std::path::Path>,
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
    let width = (200.0 * control_scale).min(artwork.width() * 0.3);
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
                        egui::RichText::new(if library.is_some() {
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
                library_rows(ui, library, width, control_scale, accent, &mut actions);
            }
            actions.remember_changed = ui
                .checkbox(
                    remember,
                    egui::RichText::new("Auto-Load").size(15.0 * control_scale),
                )
                .on_hover_text("Open this game automatically next time.")
                .changed();
            actions.settings = ui
                .add(
                    egui::Button::new(
                        egui::RichText::new(if cfg!(target_os = "ios") {
                            "Settings"
                        } else {
                            "Settings · F1"
                        })
                        .size(13.0 * control_scale)
                        .color(ink),
                    )
                    .frame(false),
                )
                .clicked();
        });
    });
    actions
}

/// One row per library game: its name and size boots it, and the button
/// beside it removes the app's copy (a second tap confirms).
fn library_rows(
    ui: &mut egui::Ui,
    library: &LibraryView<'_>,
    width: f32,
    control_scale: f32,
    accent: egui::Color32,
    actions: &mut StartupActions,
) {
    egui::ScrollArea::vertical()
        .max_height(52.0 * 6.0 * control_scale)
        .show(ui, |ui| {
            for entry in library.entries {
                ui.horizontal(|ui| {
                    let remove_width = 44.0 * control_scale;
                    let label = format!("{}  ·  {}", entry.name, entry.size_label());
                    let play =
                        egui::Button::new(egui::RichText::new(label).size(15.0 * control_scale))
                            .corner_radius(4);
                    if ui
                        .add_sized([width - remove_width - 8.0, 40.0 * control_scale], play)
                        .clicked()
                    {
                        actions.play = Some(entry.path.clone());
                    }
                    let confirming = library.confirming == Some(entry.path.as_path());
                    let remove = egui::Button::new(
                        egui::RichText::new(if confirming { "Sure?" } else { "✕" })
                            .size(13.0 * control_scale)
                            .color(accent),
                    )
                    .corner_radius(4);
                    if ui
                        .add_sized([remove_width, 40.0 * control_scale], remove)
                        .on_hover_text("Remove this game’s copy from the app")
                        .clicked()
                    {
                        actions.remove = Some(entry.path.clone());
                    }
                });
            }
        });
}
