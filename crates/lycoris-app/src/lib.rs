//! Application-owned event loop. GUI redraws never advance simulation.
//!
//! # Debug and release
//!
//! The research tooling — the inspector, the diagnostics drawer, the
//! per-picture placement/triangle/actor read-outs around the cutscene and the
//! research-only command-line flags — is behind one compile-time predicate,
//! `any(debug_assertions, feature = "debug-ui")`. It is therefore **on** for
//! the `debug` profile, **off** for `release`, and back on for a release build
//! asked for with `--features debug-ui`. There is no runtime flag: the panels
//! are absent from a release binary rather than hidden in it.
//!
//! Compiling those panels out leaves their supporting helpers — the audio
//! counters the Audio inspector prints, the movie inspector,
//! `Presenter::label` — referenced by nothing
//! in a release build. They are retained rather than duplicated behind a second
//! `cfg`, so both builds share one source; this is the only place that is
//! declared.
#![cfg_attr(not(any(debug_assertions, feature = "debug-ui")), allow(dead_code))]
mod accuracy_log;
mod antialias_pass;
mod audio_assets;
mod audio_lane;
mod audio_language;
mod backend_selection;
mod battle_in_pass;
mod battle_results_draw;
mod battle_tactics_draw;
mod battle_window_draw;
mod bgm_bridge;
mod browser;
mod camp_cursor_draw;
mod camp_dynamic_draw;
mod camp_items_draw;
mod camp_menu_draw;
mod camp_personal_draw;
mod catalog;
mod clock_window_draw;
mod config;
mod console_compare;
#[allow(dead_code)]
mod console_particles;
mod cursor_orbit_draw;
mod cutscene_view;
#[cfg(feature = "step2-debug")]
mod debug_free_camera;
#[cfg(feature = "step2-debug")]
mod debug_menu;
mod debug_text_draw;
mod display_alpha;
mod dissolve_pass;
mod dof_enhanced;
mod dof_pass;
mod dxc_override;
mod effects_report;
mod embedded;
mod field_item_get_draw;
mod field_save_menu;
mod frame_pacing;
mod frame_surface;
mod friend_dictionary_draw;
mod geometry_view;
mod host_aa_pass;
mod hud;
mod inspection_camera;
mod item_window_draw;
mod lens_flare_pass;
mod light_flare_pass;
mod link_camp_draw;
mod live_actors;
mod live_message;
mod lottery_window_draw;
pub mod lycostate;
mod map_view;
mod map_workspace;
mod maps_tab;
mod materials;
mod media_output;
mod metrics;
mod mission_window_draw;
#[allow(dead_code)]
mod model_view;
mod movie_service;
mod movie_view;
mod msaa_support;
mod myopia_pass;
mod native_settings;
mod native_visual;
mod overlay_pass;
mod party_window_decor;
mod pause_draw;
mod persistence_pass;
mod picture_placement;
mod picture_worker;
mod playback;
mod playtest_log;
mod presentation;
mod preview_recovery;
mod profile_model;
mod profile_tab;
mod save_load_draw;
mod save_load_fade;
mod save_load_io;
mod save_load_surface;
mod save_load_text;
mod scene_feedback;
mod scene_pass;
mod session_profile;
mod settings_audio;
mod settings_draw;
mod settings_screens;
mod settings_service;
mod settings_text;
mod shadow_gpu;
mod shadow_native;
mod shadow_pass;
mod shadow_resolve;
mod shadow_stencil;
mod shadow_volume;
mod shell;
mod simulation_worker;
mod source_picker;
mod speaker_room;
mod startup_screen;
mod static_shadow_preview;
mod title_load_menu;
mod training_window_draw;
mod viewer;
mod viewport;
mod warp_window_draw;
mod wave_filter_pass;

use std::process::ExitCode;

/// Whether the debug research tooling is compiled into this binary.
///
/// One predicate decides it everywhere — `any(debug_assertions, feature =
/// "debug-ui")` — so a `debug` build always carries the tooling, an ordinary
/// `--release` build carries none of it, and a release build that wants it asks
/// for `--features debug-ui`. It is a `cfg`, not a runtime flag: the inspector,
/// the diagnostics drawer and the per-picture placement/triangle/actor
/// read-outs are **absent from the binary** in a release build, not merely
/// hidden. This constant exists so a report and a test can state which build
/// they are looking at; the panels themselves are gated with `#[cfg]`.
pub const DEBUG_UI: bool = cfg!(any(debug_assertions, feature = "debug-ui"));

pub fn run_viewer() -> ExitCode {
    let result = viewer::run();
    // A run that ends before the capture filled still writes what it holds.
    let _ = media_output::flush_audio_dump();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("application_failed: {error}");
            ExitCode::FAILURE
        }
    }
}

mod game;
mod game_actions;
mod game_assets;
mod game_settings;

/// Run the standalone gameplay host.
pub fn run_game() -> ExitCode {
    game::run()
}
