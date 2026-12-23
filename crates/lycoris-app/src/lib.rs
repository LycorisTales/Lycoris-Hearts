//! Application-owned event loop. GUI redraws never advance simulation.
//!
//! # Debug and release
//!
//! The research tooling (inspector, diagnostics drawer, cutscene read-outs and
//! research-only flags) is behind `any(debug_assertions, feature = "debug-ui")`:
//! on for `debug`, off for `release` unless built with `--features debug-ui`.
//! Its helpers are left unused in release builds rather than gated twice, which
//! is why dead code is allowed there.
#![cfg_attr(not(any(debug_assertions, feature = "debug-ui")), allow(dead_code))]
// The picture thread's Send check walks wgpu's deeply nested resource types.
#![recursion_limit = "256"]
pub mod accuracy_log;
pub mod audio_lane;
pub mod audio_language;
pub mod backend_selection;
pub mod battle_in_pass;
pub mod battle_results_draw;
pub mod battle_tactics_draw;
pub mod battle_window_draw;
pub mod bgm_bridge;
pub mod camp_cursor_draw;
pub mod camp_dynamic_draw;
pub mod camp_items_draw;
pub mod camp_menu_draw;
pub mod camp_personal_draw;
pub mod catalog;
pub mod clock_window_draw;
pub mod config;
#[allow(dead_code)]
pub mod console_particles;
pub mod cursor_orbit_draw;
pub mod cutscene_view;
pub mod data_feed;
pub mod data_feed_art;
pub mod data_feed_paf;
#[cfg(feature = "step2-debug")]
pub mod debug_free_camera;
#[cfg(feature = "step2-debug")]
pub mod debug_menu;
pub mod debug_text_draw;
pub mod display_alpha;
pub mod dissolve_pass;
pub mod dof;
pub mod dof_pass;
pub mod dxc_override;
pub mod effects_report;
pub mod embedded;
mod event_skip_prompt;
mod fault_log;
pub mod field_item_get_draw;
pub mod field_save_menu;
pub mod frame_pacing;
pub mod frame_surface;
pub mod friend_dictionary_draw;
pub mod geometry_view;
pub mod host_aa_pass;
pub mod hud;
pub mod inspection_camera;
pub mod item_window_draw;
pub mod kh2_menu_draw;
pub mod kh2_mp_gauge_draw;
pub mod kh2_scan_draw;
pub mod kh2_text;
pub mod lens_flare_pass;
pub mod light_flare_pass;
pub mod link_camp_draw;
pub mod live_message;
pub mod lottery_window_draw;
pub mod lycostate;
pub mod map_view;
pub mod materials;
pub mod media_output;
pub mod metrics;
pub mod mission_window_draw;
pub mod mods_load;
pub mod mods_page;
pub mod mods_state;
#[allow(dead_code)]
pub mod movie_service;
pub mod movie_view;
pub(crate) mod msaa_seed;
pub mod msaa_support;
pub mod myopia_pass;
pub mod native_settings;
pub mod overlay_pass;
pub mod party_window_decor;
pub(crate) mod pass_timing;
pub mod pause_draw;
pub mod persistence_pass;
pub mod picture_media;
pub mod picture_placement;
pub mod picture_worker;
pub mod playback;
pub mod playtest_log;
pub mod presentation;
pub mod profile_model;
pub mod projector_pass;
pub mod qoi;
pub(crate) mod redraw_probe;
pub mod save_load_draw;
pub mod save_load_fade;
pub mod save_load_io;
pub mod save_load_surface;
pub mod save_load_text;
pub mod scene_feedback;
pub mod scene_pass;
pub mod session_profile;
pub mod settings_audio;
pub mod settings_draw;
mod settings_japanese;
pub mod settings_screens;
pub mod settings_service;
pub mod settings_text;
#[cfg(any(target_vendor = "apple", test))]
mod shadow_fetch;
pub mod shadow_native;
pub mod shadow_pass;
pub mod shadow_resolve;
pub mod shadow_stencil;
pub mod shadow_volume;
pub mod simulation_worker;
pub mod source_picker;
pub mod speaker_room;
pub mod startup_screen;
pub mod static_shadow_preview;
pub mod texture_bake;
pub mod title_load_menu;
pub mod touch_bar_art;
pub mod touch_camp;
pub mod touch_context;
pub mod touch_icons;
pub mod touch_layout;
pub mod touch_overlay;
pub mod training_window_draw;
pub mod upscale;
pub mod upscaled;
pub mod warp_window_draw;
pub mod wave_filter_pass;

use std::process::ExitCode;

pub(crate) const TITLE: &str = "Lycoris Hearts";
pub(crate) const JAPANESE_TITLE: &str = "リコリス・ハーツ";
pub(crate) const VERSION_LABEL: &str = env!("LYCORIS_VERSION_LABEL");
pub(crate) static JAPANESE_VERSION_LABEL: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| VERSION_LABEL.replacen(TITLE, JAPANESE_TITLE, 1));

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

pub mod game;
pub mod game_actions;
pub mod game_assets;
pub mod game_library;
pub mod game_settings;

/// Run the standalone gameplay host.
///
/// Output goes to the terminal the game was started from, or to a log file
/// when there is none (an Explorer double-click). A panic that escapes the
/// game ends it with a dialog naming that log; worker threads catch their own.
pub fn run_game() -> ExitCode {
    lycoris_platform::console::init(VERSION_LABEL);
    let code = std::panic::catch_unwind(game::run).unwrap_or_else(|_| {
        lycoris_platform::console::report_fatal(
            "Lycoris Hearts stopped because of an internal error.",
        );
        ExitCode::from(101)
    });
    lycoris_platform::shutdown::finished();
    code
}
