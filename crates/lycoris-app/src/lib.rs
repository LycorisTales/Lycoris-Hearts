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
//! counters the Audio inspector prints, the SAC table verification the settings
//! panel shows, the movie inspector, `Presenter::label` — referenced by nothing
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
#[cfg(test)]
#[path = "../tests/unit/blackjack_playback_tests.rs"]
mod blackjack_playback_tests;
#[cfg(test)]
#[path = "../tests/unit/branch_completion_tests.rs"]
mod branch_completion_tests;
#[cfg(test)]
#[path = "../tests/unit/branch_route_tests.rs"]
mod branch_route_tests;
mod browser;
mod camp_cursor_draw;
mod camp_dynamic_draw;
#[cfg(test)]
#[path = "../tests/unit/camp_equipment_audio_tests.rs"]
mod camp_equipment_audio_tests;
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
#[cfg(all(test, feature = "step2-debug"))]
#[path = "../tests/unit/debug_free_camera_packet_tests.rs"]
mod debug_free_camera_packet_tests;
#[cfg(feature = "step2-debug")]
mod debug_menu;
mod debug_text_draw;
mod display_alpha;
mod dissolve_pass;
mod dof_enhanced;
mod dof_pass;
mod effects_report;
#[cfg(test)]
#[path = "../tests/unit/field_camera_route_tests.rs"]
mod field_camera_route_tests;
mod field_item_get_draw;
mod field_save_menu;
#[cfg(test)]
#[path = "../tests/unit/field_visual_route_tests.rs"]
mod field_visual_route_tests;
mod frame_surface;
mod friend_dictionary_draw;
mod geometry_view;
#[cfg(test)]
#[path = "../tests/unit/healing_playback_tests.rs"]
mod healing_playback_tests;
mod host_aa_pass;
mod hud;
mod inspection_camera;
mod item_window_draw;
mod link_camp_draw;
mod live_actors;
mod live_message;
mod lottery_window_draw;
pub mod lycostate;
mod map_view;
mod map_workspace;
mod materials;
mod media_output;
mod metrics;
mod mission_window_draw;
#[allow(dead_code)]
mod model_view;
#[cfg(test)]
#[path = "../tests/unit/movement_audio_tests.rs"]
mod movement_audio_tests;
#[cfg(test)]
#[path = "../tests/unit/movement_boundary_tests.rs"]
mod movement_boundary_tests;
mod movie_service;
mod movie_view;
mod myopia_pass;
mod native_settings;
mod native_visual;
mod overlay_pass;
#[cfg(test)]
#[path = "../tests/unit/party_window_art_tests.rs"]
mod party_window_art_tests;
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
mod settings_service;
mod shadow_gpu;
mod shadow_native;
mod shadow_pass;
mod shadow_resolve;
mod shadow_stencil;
mod shadow_volume;
mod shell;
mod simulation_worker;
mod source_picker;
mod startup_screen;
mod static_shadow_preview;
mod title_load_menu;
mod training_window_draw;
mod viewport;
mod warp_window_draw;
mod wave_filter_pass;
use backend_selection::{BackendRequest, BackendSelection};
use clap::{Parser, ValueEnum};
use egui::{Context, ViewportId};
use egui_wgpu::{RendererOptions, WgpuConfiguration, WgpuSetupCreateNew, wgpu};
use egui_winit::winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{Key, NamedKey},
    window::{Fullscreen, Window, WindowId},
};
use std::{
    num::NonZeroU32,
    process::ExitCode,
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum TextureFilterArg {
    Bilinear,
    Nearest,
}
impl From<TextureFilterArg> for materials::TextureFilter {
    fn from(value: TextureFilterArg) -> Self {
        match value {
            TextureFilterArg::Bilinear => Self::Bilinear,
            TextureFilterArg::Nearest => Self::Nearest,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum TextureFilteringArg {
    Console,
    Mipmapped,
    Anisotropic2,
    Anisotropic4,
    Anisotropic8,
    Anisotropic16,
}
impl From<TextureFilteringArg> for materials::TextureFiltering {
    fn from(value: TextureFilteringArg) -> Self {
        use materials::Anisotropy;
        match value {
            TextureFilteringArg::Console => Self::Console,
            TextureFilteringArg::Mipmapped => Self::Mipmapped,
            TextureFilteringArg::Anisotropic2 => Self::Anisotropic(Anisotropy::X2),
            TextureFilteringArg::Anisotropic4 => Self::Anisotropic(Anisotropy::X4),
            TextureFilteringArg::Anisotropic8 => Self::Anisotropic(Anisotropy::X8),
            TextureFilteringArg::Anisotropic16 => Self::Anisotropic(Anisotropy::X16),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum MessageFontArg {
    GameGlyphs,
    TektonPro,
}
impl From<MessageFontArg> for lycoris_render::font_glyphs::MessageFont {
    fn from(value: MessageFontArg) -> Self {
        match value {
            MessageFontArg::GameGlyphs => Self::GameGlyphs,
            MessageFontArg::TektonPro => Self::TektonPro,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum PoseUpload {
    PerLayout,
    PerTick,
}
impl From<PoseUpload> for presentation::PoseUploadPolicy {
    fn from(value: PoseUpload) -> Self {
        match value {
            PoseUpload::PerLayout => Self::PerLayout,
            PoseUpload::PerTick => Self::PerTick,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum MapShadows {
    On,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum PlayAudio {
    On,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum FastForward {
    /// On when a capture was asked for and the audio lane is off, which is the
    /// targeted-capture configuration; paced otherwise.
    Auto,
    On,
    Off,
}
#[derive(Parser)]
#[command(version, about = "Lycoris Tales — viewer foundation")]
struct Args {
    /// Background map preparation. Defaults to on; use off to disable it.
    #[arg(long, value_parser = ["on", "off"])]
    map_preload: Option<String>,

    #[arg(long)]
    map_preload_budget_mib: Option<usize>,
    /// Use requested map camera for culling/volume preparation; display remains inspection orbit.
    #[arg(long, num_args = 2, requires = "volume_preview")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    shadow_camera: Option<Vec<u32>>,
    /// Explicit model root translation for static volume preview; no event placement inference.
    #[arg(
        long,
        num_args = 3,
        requires = "volume_preview",
        allow_hyphen_values = true
    )]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    model_position: Option<Vec<f32>>,
    /// Static volume integration: map VFS, terrain VFS, model FSS segment, node.
    /// Uses explicit inspection defaults, not event placement/runtime controls.
    #[arg(long, num_args = 4, requires = "geometry_gpu_check", value_names = ["MAP", "TERRAIN", "TREE", "NODE"])]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    volume_preview: Option<Vec<String>>,
    /// Validate the offscreen model GPU pass and exit without creating a window.
    #[arg(long, requires = "model")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    geometry_gpu_check: bool,
    /// Export the resolved inspection frame as a new PNG file during a GPU check.
    /// A capture report JSON is written beside it, at the same stem.
    #[arg(long, requires = "geometry_gpu_check")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    render_output: Option<std::path::PathBuf>,
    /// Explicit offscreen capture size, defaulting to 1280 720;
    /// a size this path cannot honour exactly fails rather than being adjusted.
    #[arg(long, num_args = 2, requires = "geometry_gpu_check", value_names = ["W", "H"], default_values_t = [1280, 720])]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    capture_size: Vec<u32>,
    /// Explicit offscreen sample count. A count the adapter or this path cannot
    /// honour is a named failure, never a silent reduction.
    #[arg(long, requires = "geometry_gpu_check", default_value_t = geometry_view::SAMPLE_COUNT)]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    capture_msaa: u32,
    /// Prefill the header's source selection. Valid on its own: the shell
    /// browses the source without a model address. `--geometry-gpu-check`
    /// still requires `--model`.
    #[arg(long)]
    game_path: Option<std::path::PathBuf>,
    /// Open the **Maps** workspace on this map id and prepare it, the way
    /// `--movie` opens Movies. A window is created; this is not the offscreen
    /// `--map` capture path.
    #[arg(long, conflicts_with_all = ["map", "console_compare"])]
    show_map: Option<u32>,
    /// Open the Movies workspace and play this engine movie ID.
    #[arg(long, requires = "game_path", conflicts_with = "play")]
    movie: Option<u16>,
    /// Override the default `ffmpeg` executable resolved through PATH.
    #[arg(long)]
    movie_decoder: Option<std::path::PathBuf>,
    /// VFS address for stored-geometry inspection; materials and pose are pending.
    #[arg(long, requires = "game_path")]
    model: Option<String>,
    /// Pose `--model` at one of its own animation members before capturing:
    /// the clip's VFS address, e.g. `1207#1.43/6`. The pose is sampled through
    /// the Models workspace's own path (`model_view::pose_package`), so the
    /// capture is the picture that workspace draws.
    #[arg(long, requires = "model")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    model_clip: Option<String>,

    #[arg(
        long,
        requires = "model_clip",
        default_value_t = 0.0,
        allow_hyphen_values = true
    )]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    model_frame: f32,

    #[arg(long, requires = "model_clip")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    model_root_travel: bool,
    /// Hide these `--model` nodes by index, the Models workspace's node
    /// toggles as `ScenePackage::hidden_nodes`.
    #[arg(long, requires = "model", value_delimiter = ',')]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    model_hide: Vec<u32>,

    #[arg(long, requires = "model")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    model_list_clips: bool,

    #[arg(long, requires = "model_clip")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    model_clip_next: Option<String>,

    #[arg(long, requires = "model")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    model_session: bool,

    #[arg(long, requires = "model_session", default_value_t = 60)]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    model_session_runs: u32,

    #[arg(
        long,
        requires = "model_session",
        value_delimiter = ',',
        num_args = 3,
        allow_hyphen_values = true
    )]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    model_look: Option<Vec<f32>>,

    #[arg(long, requires = "model_session")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    model_no_dynamics: bool,

    #[arg(long, requires = "model_session")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    model_face: Option<u8>,

    #[arg(long, requires = "model_session")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    model_blink: Option<u8>,

    #[arg(long, requires = "model_session", value_delimiter = ',', num_args = 2)]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    model_mouth: Option<Vec<u8>>,

    #[arg(long, requires = "model_session")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    model_sub_clip: Option<String>,

    #[arg(long, requires = "model_session")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    model_palette_node: Option<usize>,

    #[arg(long, requires = "model_session")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    model_palette_index: Option<u32>,

    #[arg(long, requires = "model_session", allow_hyphen_values = true)]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    model_palette_to: Option<f32>,
    /// Optional explicit start value; omission reads the selected live record.
    #[arg(long, requires = "model_session", allow_hyphen_values = true)]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    model_palette_from: Option<f32>,

    #[arg(long, requires = "model_session", default_value_t = 0)]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    model_palette_duration: u32,
    /// Diagnostic pair: draw the same published pose with authored static
    /// materials, excluding retained and legacy SAF texture writes.
    #[arg(long, requires = "model_session")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    model_static_texture: bool,
    /// Inspection-only same-pose palette comparison: omit live SAF/EVD palette writes.
    #[arg(long, requires = "model_session")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    model_static_palette: bool,
    /// Inspection-only selected FSS mesh ordinal whose renderer+0x570 is
    /// reset to its constructor quad [1;4] after the same World snapshot.
    #[arg(long, requires = "model_session")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    model_authored_colour_node: Option<usize>,
    /// Graphics API selection. `auto` prefers DX12 and falls back to Vulkan
    /// only during startup. A named backend is exact and never falls back.
    #[arg(long, value_enum, default_value_t = BackendRequest::Auto)]
    backend: BackendRequest,
    /// Filter ordinary 3-D map, actor and particle textures. Engine-owned 2-D
    /// overlays and framebuffer effects retain their fixed sampling rules.
    #[arg(long, value_enum, default_value = "bilinear")]
    texture_filter: TextureFilterArg,
    /// Minification anti-aliasing for ordinary 3-D map and actor textures.
    /// `console` is the GS's own sampling (`TEX1 MXL = 0`, no mip chain) and
    /// the default; the others build a box-filtered chain at upload. Particle,
    /// overlay and framebuffer passes keep their own sampling in every mode.
    #[arg(long, value_enum, default_value = "console")]
    texture_filtering: TextureFilteringArg,

    #[arg(long, value_enum)]
    message_font: Option<MessageFontArg>,
    /// Which cut of Tekton Pro `--message-font tekton-pro` draws from, by its
    /// setting name (`bold`, `bold-cond`, `regular`, `light-ext-obl`, ...).
    /// Omitted, the persisted setting applies, and failing that the cut the
    /// fit against disc file 26 picked (`bold`).
    #[arg(long)]
    message_font_cut: Option<String>,
    /// Texels per cell unit across the outline raster's atlas cell; down is
    /// twice as many, so the grid is square on screen. Rounded to a power of
    /// two, at most 8.
    ///
    /// The cell holds the **signed distance** to the glyph's own edge, not
    /// colour, and the overlay shader reconstructs the fill, the ring and their
    /// antialiasing per picture pixel from it — so this is the resolution of a
    /// smooth field and not of a picture, and the glyphs do not change size or
    /// sharpness with the window at any value. The default, 2, gives a 64x128
    /// cell and holds both thresholded edges to a mean of 0.03 cell units and
    /// a 99.9th percentile of 0.17 (a fifth of a picture pixel at the 1280x720
    /// capture). 4 halves the tail again at four times the texture bytes.
    #[arg(long)]
    message_font_scale: Option<u32>,
    /// A font file to use for `--message-font tekton-pro` instead of searching
    /// the system font directories.
    #[arg(long)]
    message_font_file: Option<std::path::PathBuf>,
    /// Exit after this many GUI frames. A shell smoke check, not a playback benchmark.
    #[arg(long)]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    smoke_frames: Option<NonZeroU32>,
    /// Play one event through the real-time pipeline: `EVENT/SCRIPT`.
    ///
    /// The simulation worker executes every engine Run at the established rate,
    /// the picture worker prepares the newest eligible snapshot and the main
    /// thread submits it. Windowed by default; `--play-headless` runs the same
    /// two workers and the same counters with no window and no device.
    #[arg(long, requires = "game_path")]
    play: Option<String>,
    /// Stop after this many Runs. Required by `--play`: an unbounded run cannot
    /// produce a report.
    #[arg(long, requires = "play")]
    ticks: Option<u64>,
    /// Run `--play` without a window or a GPU.
    #[arg(long, requires = "play")]
    play_headless: bool,
    /// Explicit inspection mode: continue through known unsupported script behavior.
    #[arg(long, requires = "play")]
    play_accuracy_preview: bool,

    #[arg(long, requires = "play", default_value_t = 1)]
    play_mode: u8,
    /// The Knuth RNG seed. The console takes it from an EE timer at boot, so
    /// there is no defensible default and the report states the value used.
    #[arg(long, requires = "play", default_value_t = 1)]
    play_seed: u32,
    /// `gdwFastRandomSeed` at session entry. This is one shared word for
    /// face, dynamics/wind, particle and camera-vibration draws.
    #[arg(long, requires = "play")]
    play_fast_seed: Option<u32>,
    /// Current/controlling character saved at `[cfg+0x830]`. Character 1 is
    /// Jack, the engine reset default; scripts address it as `0x26AC`.
    #[arg(long, requires = "play", default_value_t = playback::DEFAULT_CURRENT_CHARACTER)]
    play_current_character: u16,
    /// Saved display configuration used by the engine camera and message
    /// systems during playback.
    #[arg(long, requires = "play", value_enum, default_value = "four-three")]
    play_aspect: OverlayAspect,
    /// Raw world-clock counter at session entry. The word belongs to save
    /// state, so an exact console comparison supplies its captured value.
    /// The default is day 0 13:00, matching the viewer's editable default.
    #[arg(long, requires = "play", default_value_t = playback::DEFAULT_WORLD_CLOCK_TICKS, allow_hyphen_values = true)]
    play_clock_ticks: i32,
    /// Seek to this tick partway through a `--play` run and check that the
    /// snapshot digest matches uninterrupted playback's at the same tick.
    #[arg(long, requires = "play")]
    play_seek: Option<u64>,
    /// Repeat Play/Stop this many times before the measured run, to exercise
    /// session resource release.
    #[arg(long, requires = "play", default_value_t = 0)]
    play_cycles: u32,
    /// Where the run's `.json` and `.log` are written.
    #[arg(long, requires = "play", default_value = "artifacts/playback")]
    play_report: std::path::PathBuf,
    /// Report file stem. Defaults to the event, backend and tick count.
    #[arg(long, requires = "play")]
    play_stem: Option<String>,
    /// When the uploaded content is brought to the tick. `per-tick` (the
    /// default) rewrites the vertex data of the placements whose composed root
    /// or published pose moved, so the picture is a function of its tick alone;
    /// `per-layout` uploads only on a topology change and draws each actor at
    /// the placement and pose of the tick its generation was built at, which is
    /// the comparison policy and states its own reduction.
    #[arg(long, requires = "play", value_enum, default_value_t = PoseUpload::PerTick)]
    play_pose_upload: PoseUpload,
    /// Submit the map's scene shadow pass for the actors that cast onto it.
    /// On by default: a map is a shadow receiver and the event's characters are
    /// the casters the Maps workspace never had. `--play-map-shadows off`
    /// measures the same run without it, so the pass's cost is attributed
    /// rather than assumed.
    #[arg(long, requires = "play", value_enum, default_value_t = MapShadows::On)]
    play_map_shadows: MapShadows,
    /// Feed the session's published audio records to the playback service, so
    /// the cutscene is heard. On by default. With no audio endpoint the service
    /// still runs against its modelled sink — the requests are scheduled and the
    /// counters stay apart — but nothing is audible and picture selection stays
    /// on the wall clock, which every report states.
    #[arg(long, requires = "play", value_enum, default_value_t = PlayAudio::On)]
    play_audio: PlayAudio,
    /// Use three locally extracted SAC table files (Pass1, IDCT, Pass3).
    /// Each file is verified; otherwise tables are read from the selected game
    /// ISO or extracted boot executable during audio preparation.
    #[arg(long, requires = "play", num_args = 3, value_names = ["PASS1", "IDCT", "PASS3"])]
    play_audio_tables: Option<Vec<std::path::PathBuf>>,
    /// Start the run through the **Cutscenes workspace's own Play command**
    /// rather than through `--play`'s direct `play_specific` call.
    ///
    /// This is the verification path for ordinary playback: the source is
    /// attached to the workspace, its event index lists the file, the row and
    /// script are selected and `CutsceneState::play` is pressed — the same
    /// three lines the Play button runs — so the audio lane and the message
    /// overlay are exactly the ones an interactive session gets. The audio
    /// options come from the persisted settings, with `--play-audio*`
    /// overriding them, so a headless verification can name its own tables.
    #[arg(long, requires = "play")]
    play_gui: bool,
    /// Verification-only Start-button movie skip at this executed event tick.
    #[arg(long, requires = "play_gui")]
    play_movie_skip_at: Option<u64>,
    /// Verification-only: start the run in **cutscene fullscreen viewing**,
    /// the state F11 and the transport's "Fullscreen viewing" toggle reach.
    ///
    /// The picture is the same presenter or movie texture in both modes,
    /// so `--play-capture` cannot
    /// express the toggle: what changes is the *layout* around the picture,
    /// which only a window screenshot can show. This flag makes that
    /// screenshot reproducible instead of depending on a synthetic key press
    /// arriving while the window happens to have focus. Research-only, so it
    /// is hidden from a release `--help` like the rest of them.
    #[arg(long, requires = "play_gui")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    play_fullscreen: bool,

    #[arg(long, requires = "play", allow_negative_numbers = true)]
    play_window_auto_confirm: Option<i64>,
    /// Verification-only: press the pad on a page whose `0F 20` dwell is
    /// `0xFFFF` — a line authored to wait for the player, which an unattended
    /// run otherwise never leaves. Off by default, which is the console.
    #[arg(long, requires = "play")]
    play_message_auto_advance: bool,
    /// Zero every converted block between the converter and the queue. The
    /// timeline, the converter and the device path still run at their real pace;
    /// only the samples the endpoint receives are silent. What every committed
    /// audio measurement in this repository was taken under.
    #[arg(long, requires = "play")]
    play_audio_mute: bool,
    /// Ask the endpoint for this rate. Without it the device's own default is
    /// taken and the converter is built for whatever it gives.
    #[arg(long, requires = "play")]
    play_audio_rate: Option<u32>,

    #[arg(long)]
    audio_device: Option<String>,

    #[arg(long)]
    audio_device_list: bool,
    /// The dual-language recording mode's **second** voice asset source: the
    /// other release, as an extracted folder or an ISO. Only kind-3 dialogue
    /// voices are read from it — BGM and SE stay with `--game-path`, which is
    /// what makes the two lanes' music and effects sample-identical. Overrides
    /// the persisted `audio_voice_source_2`.
    #[arg(long)]
    voice_source_2: Option<std::path::PathBuf>,

    #[arg(long)]
    audio_device_2: Option<String>,
    /// Hold every voiced page until **both** lanes' clips have ended
    /// (`PlaybackPolicy::dual_voice_wait`). Off by default and a stated
    /// departure from console timing; needs `--voice-source-2`.
    #[arg(long, requires = "voice_source_2")]
    dual_voice_wait: bool,
    /// Write a 16-bit stereo 48 kHz WAV of exactly the frames the shared
    /// endpoint handed the device, and print its peak and RMS. The tap is the
    /// last application-owned point: after the settings' mute and volume, and
    /// before the sink converts to the endpoint's rate. Audibility cannot be
    /// heard from a headless run, so this is how a report shows what was
    /// played rather than only that something was submitted.
    #[arg(long)]
    movie_audio_dump: Option<std::path::PathBuf>,
    /// How many seconds `--movie-audio-dump` retains. The capture is written
    /// as soon as it fills, and again at the end of the run if it did not.
    #[arg(long, requires = "movie_audio_dump", default_value_t = 5.0)]
    movie_audio_dump_seconds: f64,
    /// Submitted seconds to discard before the capture window opens, so a
    /// movie that fades in from silence is not measured over its own fade.
    #[arg(long, requires = "movie_audio_dump", default_value_t = 0.0)]
    movie_audio_dump_skip_seconds: f64,
    /// Record the event audio lane as well as the movie route, so a run can
    /// compare what a movie submitted with what the BGM lane submitted through
    /// the same endpoint.
    #[arg(long, requires = "movie_audio_dump")]
    movie_audio_dump_all: bool,
    /// Write the picture presented at this tick to `--play-capture-path`. The
    /// export reads the offscreen target after that tick's colour pass, so the
    /// file is the picture rather than a second render of it.
    #[arg(long, requires = "play_capture_path")]
    play_capture: Option<u64>,
    /// Where `--play-capture` writes its PNG.
    #[arg(long, requires = "play_capture")]
    play_capture_path: Option<std::path::PathBuf>,
    /// Ordered event ticks to capture from the acquired window after egui
    /// composition, comma-separated. The run holds each tick until its PNG and
    /// provenance JSON are written. Verification-only and bounded to 64.
    #[arg(
        long,
        value_delimiter = ',',
        requires = "play_window_capture_dir",
        conflicts_with_all = ["play_capture", "play_seek"]
    )]
    play_window_capture_ticks: Vec<u64>,
    /// Fresh output directory for `--play-window-capture-ticks`.
    #[arg(long, requires = "play_window_capture_ticks")]
    play_window_capture_dir: Option<std::path::PathBuf>,

    #[arg(long, requires = "play")]
    play_debug_block: bool,

    #[arg(long, requires = "play")]
    play_input: Vec<String>,

    #[arg(long, requires = "play", default_value = "on", value_parser = ["on", "off"])]
    play_preload_map: String,
    /// Choose one of the event's starting maps. Omitted, the viewer chooses
    /// automatically from its source-derived candidates.
    #[arg(long, requires = "play")]
    play_starting_map: Option<u32>,
    /// Arm `--play-capture` only after the verification seek has completed, so
    /// the picture written is one drawn from a checkpoint restore and the Runs
    /// replayed after it rather than from uninterrupted playback.
    #[arg(long, requires = "play_capture")]
    play_capture_after_seek: bool,
    /// Run the Runs before a targeted capture **unpaced**, then hand the
    /// session back to the fixed-step clock `FAST_FORWARD_LEAD_TICKS` ticks
    /// before the capture tick.
    ///
    /// `auto` (the default) turns it on exactly when a capture was asked for
    /// and the audio lane is off; `on` asks for it whatever was captured, and
    /// is refused beside `--play-audio on` because the device cannot be
    /// outrun; `off` is the paced run every timing measurement takes.
    #[arg(long, requires = "play", value_enum, default_value_t = FastForward::Auto)]
    play_fast_forward: FastForward,

    /// Explicit baseline JSON for a CPU comparison.
    #[arg(long, requires = "play")]
    play_cpu_baseline: Option<std::path::PathBuf>,

    #[arg(long, requires_all = ["play", "play_cpu_baseline"])]
    play_cpu_comparison: Option<std::path::PathBuf>,
    /// The machine the Rust figures were taken on, recorded in every verdict.
    /// Hardware identity must be supplied rather than inferred from a baseline.
    #[arg(long, requires = "play", default_value = "unstated")]
    play_machine: String,
    /// Draw both faces of every record instead of applying VU1's backface test.
    /// A measurement switch: the engine reading is to cull, and the capture
    /// report states which policy produced the picture.
    #[arg(long, requires = "geometry_gpu_check")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    draw_both_faces: bool,
    /// Submit with no alpha test, the `ATE = 0` form of the global `TEST_1`.
    /// The default applies the dominant savestate form; both are stated.
    #[arg(long, requires = "geometry_gpu_check")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    no_alpha_test: bool,
    /// Composite the 2-D overlay pass over the resolved frame and verify every
    /// pixel against the integer GS rule. The exported PNG then carries the
    /// overlay, and the capture report names it as a non-scene addition.
    #[arg(long, requires = "geometry_gpu_check")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    overlay_check: bool,
    /// The colour fade's GS alpha byte, on the 128 = 1.0 scale. 0 composites
    /// nothing, 128 replaces the frame, above 128 is real GS over-bright.
    #[arg(long, requires = "overlay_check", default_value_t = 64)]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    overlay_fade_alpha: u8,
    /// The colour fade's RGB bytes.
    #[arg(long, requires = "overlay_check", num_args = 3, value_names = ["R", "G", "B"], default_values_t = [255u8, 255, 255])]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    overlay_fade_rgb: Vec<u8>,
    /// Presentation aspect for the frame box. 4:3 in a 1280x720 canvas leaves
    /// two exact 160-pixel bars; 16:9 fills it and leaves none.
    #[arg(
        long,
        requires = "overlay_check",
        value_enum,
        default_value = "four-three"
    )]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    overlay_aspect: OverlayAspect,
    /// Composite this tile of USA font page 1 half 0 as a glyph quad, at the
    /// dialogue glyph box. This draws one tile without text layout,
    /// character mapping or spacing.
    #[arg(long, requires = "overlay_check")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    overlay_glyph: Option<u32>,
    /// VFS address of the package whose authored TGIL lights shade this scene.
    ///
    /// A character package carries none of its own, so the light manager it is
    /// shaded against is an explicit inspection parameter rather than something
    /// inferred. The default is the US map 6 binding set covered by the
    /// `lycoris-render` lighting tests.
    #[arg(long, requires = "geometry_gpu_check", default_value = "212/3~0")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    lighting_package: String,
    /// Build the scene with no light state at all, so every record keeps its
    /// stored vertex colour. The report then says `lighting.none`.
    #[arg(long, requires = "geometry_gpu_check")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    no_lighting: bool,

    #[arg(long, requires = "geometry_gpu_check", num_args = 3, value_names = ["R", "G", "B"], allow_hyphen_values = true)]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    ambient: Option<Vec<f32>>,
    /// The `0..120` world-clock day frame the ambient's band is selected at.
    ///
    /// No power-on value for the clock was recovered, so this is an explicit
    /// inspection parameter: zero is midnight. `DaySchedule::band_at_day_frame`
    /// recovers the integer tick with `round(frame * 43563)`.
    #[arg(long, requires = "geometry_gpu_check", default_value_t = lycoris_render::ambient::DEFAULT_DAY_FRAME, allow_hyphen_values = true)]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    day_frame: f64,

    #[arg(
        long,
        requires = "geometry_gpu_check",
        value_enum,
        default_value = "archive"
    )]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    scale_flags: ScaleFlagsArg,
    /// Inspection orbit for the exported frame: yaw, pitch, zoom. The default
    /// is the orbit every earlier capture used. The camera-reset and zoom
    /// checks run against this orbit, and the capture report records it.
    #[arg(long, requires = "geometry_gpu_check", num_args = 3, value_names = ["YAW", "PITCH", "ZOOM"], default_values_t = [30.0f32, 0.0, 1.0], allow_hyphen_values = true)]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    capture_camera: Vec<f32>,
    /// Draw the map package as a shadow receiver, at the model index below the
    /// model, and insert the counter/stencil/resolve pass at
    /// `PaintList::shadow_resolve_index`. Without it the model is shown alone
    /// and the report says `shadows.no-receiver`.
    ///
    /// The map and terrain addresses come from `--map-scene`, or from
    /// `--volume-preview`'s first two arguments when that is used instead.
    #[arg(long, requires = "geometry_gpu_check")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    map_receiver: bool,

    #[arg(long, num_args = 2, requires = "geometry_gpu_check", value_names = ["MAP", "TERRAIN"], conflicts_with = "volume_preview")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    map_scene: Option<Vec<String>>,

    #[arg(long, requires = "game_path", conflicts_with = "geometry_gpu_check")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    map: Option<u32>,
    /// Which camera the map capture is taken from: `entry` (the map's own
    /// entry camera — stand position 1 and its `RailCam` node, see
    /// `map_workspace::entry_camera`), `orbit`, `free-fly`, `authored:N` (the
    /// map's own FSS camera at that index) or `console:<stem>` (a savestate
    /// camera report recorded on this map). The default stays `orbit`, so
    /// every capture the evidence already names is unchanged.
    /// A bare number is an authored index and a bare word a console stem.
    #[arg(long, requires = "map", default_value = "orbit")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    map_camera: String,
    /// Where the map capture's PNG is written. The capture report goes beside
    /// it at the same stem.
    #[arg(long, requires = "map")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    map_output: Option<std::path::PathBuf>,

    #[arg(long, requires = "map")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    map_ticks: Option<u32>,
    /// The `0..120` world-clock day frame the map capture is prepared at.
    #[arg(long, requires = "map", default_value_t = lycoris_render::ambient::DEFAULT_DAY_FRAME, allow_hyphen_values = true)]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    map_day_frame: f64,
    /// Presentation aspect for the map capture's letterbox viewport.
    #[arg(long, requires = "map", value_enum, default_value = "four-three")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    map_aspect: OverlayAspect,
    /// The map capture's clear colour, using the standard capture default.
    #[arg(long, requires = "map", num_args = 3, value_names = ["R", "G", "B"], default_values_t = lycoris_render::map_scene::D004_BACKGROUND.to_vec())]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    map_background: Vec<u8>,
    /// Where `savestate-camera`'s per-savestate reports live, for
    /// `--map-camera console:<stem>`.
    #[arg(long, requires = "map")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    console_frames: Option<std::path::PathBuf>,
    /// The inspection orbit a map capture uses when `--map-camera orbit` is in
    /// force: yaw, pitch, zoom.
    #[arg(long, requires = "map", num_args = 3, value_names = ["YAW", "PITCH", "ZOOM"], default_values_t = [30.0f32, 0.0, 1.0], allow_hyphen_values = true)]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    map_orbit: Vec<f32>,
    /// Substitute the manager ambient for a map capture, on the 1.0 scale.
    /// Without it the ambient is the archive's own engine state and the report
    /// says which band of the day clock produced it.
    #[arg(long, requires = "map", num_args = 3, value_names = ["R", "G", "B"], allow_hyphen_values = true)]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    map_ambient: Option<Vec<f32>>,

    #[arg(
        long,
        value_enum,
        requires = "geometry_gpu_check",
        default_value = "terrain"
    )]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    shadow_plane: ShadowPlaneArg,

    #[arg(long, requires = "game_path", conflicts_with_all = ["geometry_gpu_check", "map"])]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    console_compare: bool,
    /// The extracted savestate directory, which supplies `eeMemory.bin` and so
    /// the world clock the ambient's day frame comes from.
    #[arg(long, requires = "console_compare")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    state: Option<std::path::PathBuf>,
    /// The decoded console frame PNG. `<stem>.camera.json` and `<stem>.gs.json`
    /// are read from the same directory.
    #[arg(long, requires = "console_compare")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    frame: Option<std::path::PathBuf>,
    /// The debug-HUD exclusion mask, measured on the console frame's own size.
    #[arg(long, requires = "console_compare")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    mask: Option<std::path::PathBuf>,
    /// A caller-supplied mask of console-only content the Rust scene cannot yet
    /// draw. Without it the rectangles are estimated from the difference
    /// heatmap; either way they are reported as excluded content, not as
    /// agreement.
    #[arg(long, requires = "console_compare")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    extra_mask: Option<std::path::PathBuf>,
    /// Output directory for the comparison's PNGs, masks and reports.
    #[arg(long, requires = "console_compare")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    out: Option<std::path::PathBuf>,

    #[arg(long, requires = "console_compare", default_value_t = 0, value_parser = clap::value_parser!(u32).range(0..=1))]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    copy_field: u32,
    /// Draw the live characters `<stem>.world.json` names, posed at their own
    /// recorded animation frame and placed by their own recorded object matrix.
    ///
    /// On by default when that report exists beside the console frame; pass
    /// `--no-live-actors` to draw the map archive alone, which is the
    /// configuration every earlier console comparison was measured under.
    #[arg(long, requires = "console_compare")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    live_actors: bool,
    /// Draw the map archive alone, as every earlier console comparison did.
    #[arg(long, requires = "console_compare", conflicts_with = "live_actors")]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    no_live_actors: bool,

    #[arg(long, value_name = "EXTRACTED_DIR", conflicts_with_all = ["console_compare", "geometry_gpu_check"])]
    #[cfg_attr(not(any(debug_assertions, feature = "debug-ui")), arg(hide = true))]
    palette_morph_state: Option<std::path::PathBuf>,
}

/// Which provider answers the shadow volumes' runtime plane.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum ShadowPlaneArg {
    Terrain,
    /// The static volume preview's already prepared plane, keyed by manager
    /// light index. Requires `--volume-preview`.
    VolumePreview,
}

/// Frames a `--play` run waits for a requested capture's tick after it has
/// otherwise finished. Sixty seconds at the 60 Hz repaint a `--play` run runs
/// at: long enough for a stopped session's last picture to be selected,
/// prepared and presented, and bounded so a tick that never arrives ends the
/// run with a note instead of hanging it.
const CAPTURE_WAIT_FRAMES: u32 = 3600;

/// Paced ticks left between the end of a `--play-fast-forward` span and the
/// capture tick.
///
/// The lead the pipeline needs is a *picture* lead, not a Run lead: the picture
/// worker prepares the tick after the eligible one and the presenter uploads it
/// on the next acquired frame, so the capture tick has to be reached by a clock
/// that is already running at the established rate, with the layout generation
/// of the surrounding ticks already uploaded. Thirty ticks at 60 Hz leave
/// half a second for the picture pipeline to settle before capture.
const FAST_FORWARD_LEAD_TICKS: u64 = 30;
const MAX_WINDOW_CAPTURE_TICKS: usize = 64;

/// Which display aspect the presentation policy centres the frame at.
#[derive(Clone, Copy, Debug, ValueEnum)]
enum OverlayAspect {
    FourThree,
    SixteenNine,
}

/// The same archive, a different internal slot.
///
/// A map's ambient state is spread over three slots of one `Kods`: slot 3 is
/// the scene chain whose FSS opcode-4 record seeds `gpLightManager+0x310`,
/// slot 2 the nested `EVD\1` Kods that bands the world clock, and slot 4 the
/// animation whose ambient channels rewrite the seed every tick. Only the
/// first is named on the command line, so the other two are addressed by
/// replacing the leading internal step rather than by editing the text.
/// `None` means the address does not start with an internal slot at all.
fn sibling_slot(
    address: &lycoris_formats::vfs::Address,
    slot: usize,
) -> Option<lycoris_formats::vfs::Address> {
    let mut steps = address.steps.clone();
    match steps.first_mut() {
        Some(lycoris_formats::vfs::Step::Internal(current)) => *current = slot,
        _ => return None,
    }
    Some(lycoris_formats::vfs::Address {
        disk: address.disk,
        region: address.region,
        steps,
    })
}

/// `--scale-flags`; see the field's documentation for the addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum ScaleFlagsArg {
    Archive,
    ForceInherit,
}

impl ScaleFlagsArg {
    fn policy(self) -> lycoris_render::map_scene::ScaleFlagPolicy {
        match self {
            Self::Archive => lycoris_render::map_scene::ScaleFlagPolicy::Archive,
            Self::ForceInherit => lycoris_render::map_scene::ScaleFlagPolicy::ForceInherit,
        }
    }
}

impl OverlayAspect {
    fn aspect(self) -> lycoris_render::overlay::Aspect {
        match self {
            Self::FourThree => lycoris_render::overlay::Aspect::NARROW,
            Self::SixteenNine => lycoris_render::overlay::Aspect::WIDE,
        }
    }
}

impl Args {
    /// The scene-pass switches this run selected. Nothing here is inferred from
    /// the data; every value is stated in the capture report.
    fn scene_options(&self) -> scene_pass::SceneOptions {
        scene_pass::SceneOptions {
            backface: if self.draw_both_faces {
                scene_pass::BackfacePolicy::DrawBothFaces
            } else {
                scene_pass::BackfacePolicy::CullBackFaces
            },
            alpha_test: if self.no_alpha_test {
                scene_pass::AlphaTestPolicy::Off
            } else {
                scene_pass::AlphaTestPolicy::DominantGreaterZero
            },
            scale_flags: self.scale_flags.policy(),
            texture_filter: self.texture_filter.into(),
            texture_filtering: self.texture_filtering.into(),
            ..scene_pass::SceneOptions::default()
        }
    }
}
fn validate_window_capture_ticks(args: &Args, limit: u64) -> Result<Vec<u64>, String> {
    let ticks = args.play_window_capture_ticks.clone();
    if ticks.is_empty() {
        return Ok(ticks);
    }
    if !args.play_gui {
        return Err("--play-window-capture-ticks requires --play-gui".to_owned());
    }
    if ticks.len() > MAX_WINDOW_CAPTURE_TICKS {
        return Err(format!(
            "--play-window-capture-ticks accepts at most {MAX_WINDOW_CAPTURE_TICKS} ticks"
        ));
    }
    if ticks.first().copied() == Some(0) {
        return Err(
            "--play-window-capture-ticks starts after Run 0; tick 0 requires the existing \
             explicit seek capture path"
                .to_owned(),
        );
    }
    if ticks.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(
            "--play-window-capture-ticks must be strictly increasing with no duplicates".to_owned(),
        );
    }
    if let Some(tick) = ticks.iter().copied().find(|tick| *tick > limit) {
        return Err(format!(
            "--play-window-capture-ticks contains {tick}, beyond --ticks {limit}"
        ));
    }
    Ok(ticks)
}

fn window_capture_requests(
    args: &Args,
) -> Result<Vec<frame_surface::WindowCaptureRequest>, String> {
    if args.play_window_capture_ticks.is_empty() {
        return Ok(Vec::new());
    }
    let directory = args
        .play_window_capture_dir
        .as_ref()
        .ok_or("--play-window-capture-ticks needs --play-window-capture-dir")?;
    std::fs::create_dir_all(directory)
        .map_err(|error| format!("--play-window-capture-dir {}: {error}", directory.display()))?;
    args.play_window_capture_ticks
        .iter()
        .copied()
        .map(|tick| {
            let path = directory.join(format!("tick-{tick:06}.png"));
            let metadata = path.with_extension("json");
            if path.exists() || metadata.exists() {
                return Err(format!(
                    "window capture tick {tick} refuses to overwrite {} or {}",
                    path.display(),
                    metadata.display()
                ));
            }
            Ok(frame_surface::WindowCaptureRequest { path, tick })
        })
        .collect()
}

fn fast_forward_requested(args: &Args) -> Result<bool, String> {
    let audio_on = args.play_audio == PlayAudio::On;
    let wanted = match args.play_fast_forward {
        FastForward::Off => false,
        FastForward::On => true,
        FastForward::Auto => {
            (args.play_capture.is_some() || !args.play_window_capture_ticks.is_empty()) && !audio_on
        }
    };
    if wanted && audio_on {
        return Err(
            "--play-fast-forward on cannot run beside --play-audio on: the unpaced span would \
             publish thousands of Runs into a device that consumes them in real time, and the \
             report would be about the starvation rather than the picture. Use --play-audio off \
             for a targeted capture, or --play-fast-forward off for an audible run."
                .to_owned(),
        );
    }
    Ok(wanted)
}

/// The unpaced span `--play-fast-forward` asks for, or `None` for a paced run.
///
/// The destination is the capture tick when one was named and the tick limit
/// otherwise, and the span ends [`FAST_FORWARD_LEAD_TICKS`] ticks before it, so
/// the presenter reaches the capture tick under the ordinary fixed-step clock.
fn fast_forward_target(args: &Args, ticks: u64) -> Result<Option<u64>, String> {
    let wanted = fast_forward_requested(args)?;
    if !wanted {
        return Ok(None);
    }
    let destination = args
        .play_capture
        .or_else(|| args.play_window_capture_ticks.first().copied())
        .unwrap_or(ticks)
        .min(ticks);
    let target = destination.saturating_sub(FAST_FORWARD_LEAD_TICKS);
    Ok((target > 0).then_some(target))
}

/// Build the play request `--play` names, and the report stem it writes under.
fn play_request(args: &Args, spec: &str) -> Result<(playback::PlayRequest, String), String> {
    let (file, script) = playback::PlayRequest::parse_event(spec)?;
    let ticks = args
        .ticks
        .ok_or("--play needs --ticks N: an unbounded run produces no report")?;
    let window_capture_holds = validate_window_capture_ticks(args, ticks)?;
    let fast_forward = fast_forward_target(args, ticks)?;
    let window_capture_fast_forward_lead = (!window_capture_holds.is_empty()
        && fast_forward_requested(args)?)
    .then_some(FAST_FORWARD_LEAD_TICKS);
    let request = playback::PlayRequest {
        accuracy_preview: args.play_accuracy_preview,
        game_path: args.game_path.clone().ok_or("--play needs --game-path")?,
        file,
        script,
        mode: args.play_mode,
        seed: args.play_seed,
        fast_seed: args.play_fast_seed,
        current_character: args.play_current_character,
        widescreen: matches!(args.play_aspect, OverlayAspect::SixteenNine),
        dialogue_mode: Default::default(),
        sound_output: 0,
        world_clock_start_ticks: args.play_clock_ticks,
        ticks: Some(ticks),
        witness: args.play_seek,
        fast_forward: window_capture_holds
            .is_empty()
            .then_some(fast_forward)
            .flatten(),
        // A requested capture holds the session at its tick until that picture
        // is painted, so the tick that was asked for cannot be superseded by a
        // newer one. See `playback::PlayRequest::capture_hold`.
        capture_hold: args.play_capture,
        window_capture_holds,
        window_capture_fast_forward_lead,
        session_seed: None,
        field_entry: None,
        normal_playtime: None,
        title_save_available: None,
        title_resume_flags: None,
        debug_block: args.play_debug_block,
        // `--play-preload-map`, the command line's face of the Settings row
        // `AppSettings::preload_trigger_map`. `--play` names its own session
        // inputs rather than reading the viewer's persisted settings, the same
        // way it names the clock and the seed.
        preload_trigger_map: args.play_preload_map == "on",
        starting_map: args.play_starting_map,
        // The dual-language recording mode. `--play` names its own session
        // inputs, so these come from the command line, not the settings.
        primary_voice_source: None,
        voice_source_2: args.voice_source_2.clone(),
        dual_voice_wait: args.dual_voice_wait,
        // `--play-headless` renders nothing and binds no key, so its windows
        // take the stand-in; every windowed Play — `--play-gui` included, and
        // that is what every capture uses — has the viewer's four window keys
        // bound and waits for a real button, exactly as the console does.
        player_attached: !args.play_headless,
        window_auto_confirm: args.play_window_auto_confirm,
        message_auto_advance: args.play_message_auto_advance,
    };
    let stem = args.play_stem.clone().unwrap_or_else(|| {
        format!(
            "{file}-{script}-{}-{}-{ticks}",
            if args.play_headless {
                "headless".to_owned()
            } else {
                "windowed".to_owned()
            },
            format!("{:?}", args.backend).to_lowercase(),
        )
    });
    Ok((request, stem))
}

/// The audio lane `--play-audio` and its companions ask for.
fn audio_options(args: &Args) -> Result<audio_lane::AudioOptions, String> {
    let tables = match args.play_audio_tables.as_ref() {
        None => None,
        Some(paths) => match <[std::path::PathBuf; 3]>::try_from(paths.clone()) {
            Ok(three) => Some(three),
            Err(_) => {
                return Err(
                    "--play-audio-tables takes exactly three files: pass1, idct, pass3".to_owned(),
                );
            }
        },
    };
    Ok(audio_lane::AudioOptions {
        enabled: args.play_audio == PlayAudio::On,
        tables,
        mute: args.play_audio_mute,
        rate: args.play_audio_rate,
        volume: lycoris_audio::recovery::UNITY_VOLUME,
        device: args.audio_device.clone(),
        voice_source_2: args.voice_source_2.clone(),
        device_2: args.audio_device_2.clone(),
        ..audio_lane::AudioOptions::default()
    })
}

/// The audio lane an **ordinary** GUI Play takes: the persisted settings, with
/// the command line's own table paths and mute/rate overriding them when they
/// were given.
///
/// Interactive and command-line playback share these settings so audio enablement
/// and device selection do not depend on how playback starts.
fn gui_audio_options(
    args: &Args,
    settings: &config::AudioSettings,
) -> Result<audio_lane::AudioOptions, String> {
    if args.play_audio == PlayAudio::Off {
        // `--play-audio off` is the whole lane off, not a muted one: nothing is
        // attached, picture selection stays on the wall clock and every audio
        // counter is absent rather than zero.
        return Ok(audio_lane::AudioOptions::off());
    }
    let mut options = audio_lane::AudioOptions::from_settings(settings);
    if args.play_audio_tables.is_some() {
        options.tables = audio_options(args)?.tables;
    }
    if args.play_audio_mute {
        options.mute = true;
    }
    if let Some(rate) = args.play_audio_rate {
        options.rate = Some(rate);
    }
    if let Some(device) = args.audio_device.as_ref() {
        options.device = Some(device.clone());
    }
    if let Some(path) = args.voice_source_2.as_ref() {
        options.voice_source_2 = Some(path.clone());
    }
    if let Some(device) = args.audio_device_2.as_ref() {
        options.device_2 = Some(device.clone());
    }
    Ok(options)
}

/// Wait for a runtime to reach its tick limit, or to stop for a stated reason.
///
/// The main thread here does the presenter's job — collecting the newest
/// prepared picture and counting it — and nothing else. It never advances a
/// Run: the simulation worker has already executed every one of them at the
/// established rate, and this loop only ever *observes*.
fn drive(
    runtime: &mut cutscene_view::PlaybackRuntime,
    presenter: &mut presentation::Presenter,
    ticks: u64,
    seek: Option<u64>,
) -> simulation_worker::SimulationStatus {
    let mut requested_seek = false;
    // The status at the moment the tick limit was reached. A verification seek
    // rewinds `runs_executed` to its destination, so the report must quote what
    // uninterrupted playback did, not what the seek left behind.
    let mut at_limit: Option<simulation_worker::SimulationStatus> = None;
    let mut drain_started: Option<Instant> = None;
    loop {
        let presented = presenter.present_headless(runtime.slot(), runtime.epoch());
        let status = runtime.status();
        runtime.poll(presented);
        if status.unsupported_pause.is_some() {
            return finish(at_limit, status);
        }
        match &status.phase {
            playback::PlaybackPhase::Failed { .. } | playback::PlaybackPhase::Stopped => {
                return finish(at_limit, status);
            }
            playback::PlaybackPhase::Completed if seek.is_some() => {
                return finish(at_limit, status);
            }
            _ => {}
        }
        if (status.runs_executed >= ticks
            || matches!(status.phase, playback::PlaybackPhase::Completed))
            && at_limit.is_none()
        {
            at_limit = Some(status.clone());
        }
        if at_limit.is_some() {
            match seek {
                Some(target) if !requested_seek => {
                    requested_seek = true;
                    if let Err(error) =
                        runtime.send(playback::TransportCommand::Seek(lycoris_core::Tick(target)))
                    {
                        eprintln!("seek refused: {error}");
                        return finish(at_limit, status);
                    }
                }
                Some(_) => {
                    if !status.seek_reports.is_empty() {
                        return finish(at_limit, status);
                    }
                }
                None => {
                    runtime.complete_audio();
                    let started = drain_started.get_or_insert_with(Instant::now);
                    let pictures_done = presenter
                        .counters
                        .last_tick()
                        .is_some_and(|tick| tick >= status.tick.0 as i64);
                    if runtime.audio_drained() && pictures_done {
                        return finish(at_limit, status);
                    }
                    if started.elapsed() >= Duration::from_secs(10) {
                        eprintln!(
                            "playback.drain-timeout: audio drained {}, final tick {}, last picture {:?}",
                            runtime.audio_drained(),
                            status.tick.0,
                            presenter.counters.last_tick()
                        );
                        return finish(at_limit, status);
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Merge the latched end-of-playback status with the live one, so the report
/// carries uninterrupted playback's Runs and the seek's own outcome together.
fn finish(
    at_limit: Option<simulation_worker::SimulationStatus>,
    live: simulation_worker::SimulationStatus,
) -> simulation_worker::SimulationStatus {
    match at_limit {
        None => live,
        Some(mut latched) => {
            latched.phase = live.phase;
            latched.seek_reports = live.seek_reports;
            latched.diagnostics = live.diagnostics;
            // A seek runs after the tick limit was latched and is exactly the
            // kind of other work on the simulation thread that decides
            // `calibrated`, so the report takes the live accounting.
            latched.calibration = live.calibration;
            latched.parsed_clip_cache = live.parsed_clip_cache;
            latched.particle_cache = live.particle_cache;
            latched
        }
    }
}

/// Ten Play/Stop cycles, each releasing its session before the next starts.
fn play_stop_cycles(
    request: &playback::PlayRequest,
    build: lycoris_core::GameBuild,
    cycles: u32,
    audio: &audio_lane::AudioOptions,
) -> Vec<String> {
    let mut notes = Vec::new();
    // A lifecycle cycle captures nothing and measures no pacing, so neither the
    // unpaced span nor the capture hold belongs to it.
    let request = &playback::PlayRequest {
        fast_forward: None,
        capture_hold: None,
        window_capture_holds: Vec::new(),
        window_capture_fast_forward_lead: None,
        ..request.clone()
    };
    for cycle in 0..cycles {
        let mut runtime = cutscene_view::PlaybackRuntime::start_with_audio(
            request.clone(),
            build,
            audio,
            crate::movie_view::MovieBridge::default(),
        );
        let mut presenter = presentation::Presenter::default();
        if let Err(error) = runtime.send(playback::TransportCommand::Play) {
            notes.push(format!("cycle {cycle}: play refused: {error}"));
            continue;
        }
        // Admission includes loading. Require actual Runs before exercising
        // Stop, with a failure bound for a source that cannot become ready.
        let target_runs = request.ticks.unwrap_or(180).min(180);
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline && runtime.status().runs_executed < target_runs {
            let tick = presenter.present_headless(runtime.slot(), runtime.epoch());
            runtime.poll(tick);
            if matches!(
                runtime.status().phase,
                playback::PlaybackPhase::Failed { .. }
            ) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let status = runtime.status();
        if status.runs_executed < target_runs {
            notes.push(format!(
                "STOP OWNERSHIP cycle {cycle}: failed to execute requested {target_runs} lifecycle Runs"
            ));
        }
        let picture = runtime.picture_status();
        let _ = runtime.send(playback::TransportCommand::Stop);
        runtime.finish_audio();
        let audio_status = runtime.audio_status();
        drop(runtime);
        if let Some(cache) = status.particle_cache {
            notes.push(format!(
                "STOP PARTICLE CACHE cycle {cycle}: {} map lookups / {} active bytes / {} \
                 evictable bytes before stop; source cache owner released with joined \
                 simulation thread; shared world/history/checkpoint charges may overlap",
                cache.maps, cache.active_bytes, cache.evictable_bytes,
            ));
        }
        if let Some(cache) = status.parsed_clip_cache {
            notes.push(format!(
                "STOP PARSED CACHE cycle {cycle}: {} clips / {} additional bytes of {} allowance \
                 before stop, {} raw-parse fallbacks, {} allocation refusals; provider owner \
                 released with joined simulation thread (not total provider memory)",
                cache.clips,
                cache.retained_bytes,
                cache.budget_bytes,
                cache.fallbacks,
                cache.allocation_refusals,
            ));
        }
        notes.push(format!(
            "STOP OWNERSHIP cycle {cycle}: runs {} tick {} history {} entries / {} bytes \
             checkpoints {} / {} bytes packages {} active bytes; simulation, picture and loading \
             threads joined and the session released; audio attached {} state {} rendered {} blocks, \
             audio service and loader joined",
            status.runs_executed,
            status.tick.0,
            status.history_entries,
            status.history_bytes,
            status.checkpoints,
            status.checkpoint_bytes,
            picture.loading.active_bytes,
            audio_status.attached,
            audio_status.state,
            audio_status.diagnostics.blocks_rendered,
        ));
    }
    notes
}

/// Compare a finished run against an explicitly supplied baseline and write
/// the verdicts to the requested comparison directory.
fn compare_against_baseline(
    args: &Args,
    report: &cutscene_view::RunReport,
    stem: &str,
) -> Vec<String> {
    let (Some(directory), Some(baseline)) = (
        args.play_cpu_comparison.as_ref(),
        args.play_cpu_baseline.as_ref(),
    ) else {
        return Vec::new();
    };
    metrics::write_cpu_comparisons(&report.json, baseline, directory, stem, &args.play_machine)
}

fn requested_present_mode() -> Result<Option<wgpu::PresentMode>, String> {
    let Some(value) = std::env::var_os("LYCORIS_PRESENT_MODE") else {
        return Ok(None);
    };
    let value = value
        .to_str()
        .ok_or("LYCORIS_PRESENT_MODE is not valid Unicode")?
        .to_ascii_lowercase();
    match value.as_str() {
        "fifo" => Ok(Some(wgpu::PresentMode::Fifo)),
        "mailbox" => Ok(Some(wgpu::PresentMode::Mailbox)),
        "fifo-relaxed" => Ok(Some(wgpu::PresentMode::FifoRelaxed)),
        _ => Err(format!(
            "LYCORIS_PRESENT_MODE={value:?} is invalid; use fifo, mailbox, or fifo-relaxed"
        )),
    }
}

fn request_redraw_from_event(response_repaint: bool, event: &WindowEvent) -> bool {
    // egui-winit describes RedrawRequested itself as repaint-worthy. Feeding
    // that response back into request_redraw creates a self-sustaining redraw
    // loop in every present mode. The completed redraw and about_to_wait own
    // scheduling; input and system events still request their UI paint here.
    response_repaint && !matches!(event, WindowEvent::RedrawRequested)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PacingPhase {
    Idle,
    Preparing,
    Playing,
    Paused,
    Seeking,
    Buffering,
    Completed,
    Stopped,
    Failed,
}

impl From<simulation_worker::PresentationPhase> for PacingPhase {
    fn from(phase: simulation_worker::PresentationPhase) -> Self {
        match phase {
            simulation_worker::PresentationPhase::Idle => Self::Idle,
            simulation_worker::PresentationPhase::Preparing => Self::Preparing,
            simulation_worker::PresentationPhase::Playing => Self::Playing,
            simulation_worker::PresentationPhase::Paused => Self::Paused,
            simulation_worker::PresentationPhase::Seeking => Self::Seeking,
            simulation_worker::PresentationPhase::Buffering => Self::Buffering,
            simulation_worker::PresentationPhase::Completed => Self::Completed,
            simulation_worker::PresentationPhase::Stopped => Self::Stopped,
            simulation_worker::PresentationPhase::Failed => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RedrawAdmission {
    /// Ordinary UI/system work bypasses picture pacing.
    Ui,
    /// A canonical PacketSlot reading says a new picture is due.
    Picture,
    /// No work currently justifies acquiring and painting a surface image.
    Wait,
}

fn configured_picture_policy(name: &str, value: Option<&str>) -> Result<bool, String> {
    match value {
        None | Some("1") => Ok(true),
        Some("0") => Ok(false),
        Some(value) => Err(format!("{name}={value:?} is invalid; use 0 or 1")),
    }
}

fn retry_picture_before_acquire(
    admission: RedrawAdmission,
    preacquire_attempted: bool,
    picture_ready: bool,
) -> bool {
    admission == RedrawAdmission::Picture && preacquire_attempted && !picture_ready
}

fn paced_redraw_admission(
    enabled: bool,
    ui_pending: bool,
    cutscene_visible: bool,
    preacquired_picture: bool,
    status: Option<(u64, PacingPhase)>,
    last_picture: Option<(u64, u64)>,
    ready: Option<(u64, lycoris_core::Tick)>,
) -> RedrawAdmission {
    if ui_pending || !enabled || !cutscene_visible {
        return RedrawAdmission::Ui;
    }
    if preacquired_picture {
        return RedrawAdmission::Picture;
    }
    let Some((epoch, phase)) = status else {
        return RedrawAdmission::Wait;
    };
    // Preparation and seek progress are UI states. They must remain visible
    // even before the new epoch has a first picture to arm the pacer.
    if matches!(
        phase,
        PacingPhase::Preparing | PacingPhase::Seeking | PacingPhase::Buffering
    ) {
        return RedrawAdmission::Ui;
    }
    let due = ready.is_some_and(|(ready_epoch, tick)| {
        ready_epoch == epoch
            && last_picture.is_none_or(|(last_epoch, last_tick)| {
                last_epoch != ready_epoch || tick.0 > last_tick
            })
    });
    if due
        && matches!(
            phase,
            PacingPhase::Playing | PacingPhase::Completed | PacingPhase::Paused
        )
    {
        // Paused accepts one due packet for Step and the destination of a
        // completed seek. It then returns to Wait because the tick is no
        // longer newer than last_picture.
        return RedrawAdmission::Picture;
    }
    RedrawAdmission::Wait
}

fn presentation_work_state(
    status: simulation_worker::PresentationStatus,
    last_picture: Option<(u64, u64)>,
    painted_step_target: Option<(u64, u64)>,
) -> (bool, Option<(u64, u64)>) {
    let painted_current =
        last_picture.is_some_and(|(epoch, tick)| epoch == status.epoch && tick >= status.tick.0);
    if status.preparation_pending
        || status.first_picture_pending.is_some()
        || status.capture_hold_pending.is_some()
        || status.step_runs_pending > 0
    {
        return (true, painted_step_target);
    }
    if status.phase == simulation_worker::PresentationPhase::Completed && !painted_current {
        return (true, painted_step_target);
    }
    let Some(target) = status.step_target_runs else {
        return (false, painted_step_target);
    };
    let key = (status.epoch, target);
    if painted_step_target == Some(key) {
        return (false, painted_step_target);
    }
    if matches!(
        status.phase,
        simulation_worker::PresentationPhase::Stopped
            | simulation_worker::PresentationPhase::Failed
    ) {
        return (false, Some(key));
    }
    if status.runs_executed < target
        && status.phase != simulation_worker::PresentationPhase::Completed
    {
        return (true, painted_step_target);
    }
    if painted_current {
        (false, Some(key))
    } else {
        (true, painted_step_target)
    }
}

#[derive(Default)]
struct AudioPresentPacer {
    enabled: bool,
    dwm_probe_enabled: bool,
    last_picture: Option<(u64, u64)>,
    last_refresh: Option<u64>,
    first_sample: Option<(Instant, u64, Option<u64>)>,
    samples: u32,
    same_refresh: u32,
    skipped_refreshes: u64,
    skipped_ticks: u64,
    unavailable_refresh: u32,
    trace_rows: u32,
}

impl AudioPresentPacer {
    const POLL_INTERVAL: Duration = Duration::from_millis(1);
    const MAX_TRACE_ROWS: u32 = 1_024;

    fn configure(&mut self, present_mode: Option<wgpu::PresentMode>) -> Result<(), String> {
        self.enabled = match std::env::var("LYCORIS_AUDIO_PRESENT_PACER") {
            Err(std::env::VarError::NotPresent) => true,
            Ok(value) => configured_picture_policy("LYCORIS_AUDIO_PRESENT_PACER", Some(&value))?,
            Err(std::env::VarError::NotUnicode(_)) => {
                return Err("LYCORIS_AUDIO_PRESENT_PACER is not valid Unicode".to_owned());
            }
        };
        if self.enabled
            && !matches!(
                present_mode,
                None | Some(
                    wgpu::PresentMode::AutoVsync
                        | wgpu::PresentMode::Fifo
                        | wgpu::PresentMode::Mailbox
                )
            )
        {
            return Err(
                "Audio picture pacing requires AutoVsync, FIFO or Mailbox; use LYCORIS_AUDIO_PRESENT_PACER=0 for other diagnostic modes"
                    .to_owned(),
            );
        }
        self.dwm_probe_enabled = match std::env::var("LYCORIS_DWM_COMPOSITION_PROBE") {
            Err(std::env::VarError::NotPresent) => false,
            Ok(value) if value == "1" => true,
            Ok(value) => {
                return Err(format!(
                    "LYCORIS_DWM_COMPOSITION_PROBE={value:?} is invalid; use 1 or leave it unset"
                ));
            }
            Err(std::env::VarError::NotUnicode(_)) => {
                return Err("LYCORIS_DWM_COMPOSITION_PROBE is not valid Unicode".to_owned());
            }
        };
        Ok(())
    }

    fn record(&mut self, frame: u32, epoch: u64, tick: u64, timing: Option<(u64, u64)>) {
        if !self.enabled && !self.dwm_probe_enabled {
            return;
        }
        let refresh = timing.map(|(refresh, _)| refresh);
        if self
            .last_picture
            .is_some_and(|(last_epoch, last_tick)| epoch == last_epoch && tick <= last_tick)
        {
            return;
        }
        if let Some((last_epoch, last_tick)) = self.last_picture
            && epoch == last_epoch
        {
            self.skipped_ticks = self
                .skipped_ticks
                .saturating_add(tick.saturating_sub(last_tick).saturating_sub(1));
        }
        if self.dwm_probe_enabled {
            match (self.last_refresh, refresh) {
                (Some(previous), Some(current)) if current <= previous => {
                    self.same_refresh = self.same_refresh.saturating_add(1);
                }
                (Some(previous), Some(current)) => {
                    self.skipped_refreshes = self
                        .skipped_refreshes
                        .saturating_add(current.saturating_sub(previous).saturating_sub(1));
                }
                (_, None) => {
                    self.unavailable_refresh = self.unavailable_refresh.saturating_add(1);
                }
                _ => {}
            }
        }
        if self.first_sample.is_none() {
            self.first_sample = Some((Instant::now(), tick, refresh));
        }
        self.samples = self.samples.saturating_add(1);
        self.last_picture = Some((epoch, tick));
        self.last_refresh = refresh.or(self.last_refresh);
        if self.dwm_probe_enabled
            && self.trace_rows < Self::MAX_TRACE_ROWS
            && metrics::cadence_probe::enabled()
        {
            metrics::cadence_probe::record(
                "dwm",
                &format!(
                    "{frame},{epoch},{tick},{},{}",
                    refresh.map_or_else(|| "unavailable".to_owned(), |value| value.to_string()),
                    timing.map_or_else(|| "unavailable".to_owned(), |(_, qpc)| qpc.to_string())
                ),
            );
            self.trace_rows += 1;
        }
    }

    fn summary(&self) -> Option<String> {
        (self.enabled || self.dwm_probe_enabled).then(|| {
            let (elapsed, tick_span, refresh_span) = match (
                self.first_sample,
                self.last_picture,
                self.last_refresh,
            ) {
                (Some((started, first_tick, first_refresh)), Some((_, last_tick)), last_refresh) => (
                    started.elapsed().as_secs_f64(),
                    last_tick.saturating_sub(first_tick),
                    first_refresh.zip(last_refresh).map(|(first, last)| last.saturating_sub(first)),
                ),
                _ => (0.0, 0, None),
            };
            let mut result = format!(
                "Audio-eligible picture pacer diagnostic: {} tick-tagged presentations over {:.3} s, tick span {} and {} event ticks skipped. The pacer displayed only canonically prepared, audio-eligible pictures; PacketSlot rechecked eligibility at collection or staged promotion.",
                self.samples, elapsed, tick_span, self.skipped_ticks,
            );
            if self.dwm_probe_enabled {
                use std::fmt::Write as _;
                let _ = write!(
                    result,
                    " Optional DWM observation: cRefresh counter-unit span {:?}, {} consecutive presentations with the same sampled cRefresh value, {} intervening cRefresh counter units and {} unavailable samples. cRefresh is not assumed to count physical monitor refreshes. The latest polled DwmGetCompositionTimingInfo sample can trail composition by several milliseconds and reports desktop composition timing, not proof of this surface's physical scanout.",
                    refresh_span,
                    self.same_refresh,
                    self.skipped_refreshes,
                    self.unavailable_refresh,
                );
            }
            result
        })
    }
}

/// `--play` with no window and no device.
fn play_headless(args: &Args, spec: &str) -> Result<(), Box<dyn std::error::Error>> {
    let (request, stem) = play_request(args, spec)?;
    let ticks = request.ticks.unwrap_or_default();
    if let Some(target) = request.fast_forward {
        eprintln!(
            "playback.fast_forward: ticks 0..{target} unpaced, then the fixed-step clock resumes \
             and paces every remaining Run"
        );
    }
    let (_, build, _) = playback::SessionSource::open(&request.game_path)?;
    let audio = audio_options(args)?;
    let mut notes = play_stop_cycles(&request, build, args.play_cycles, &audio);
    let mut runtime = cutscene_view::PlaybackRuntime::start_with_audio(
        request.clone(),
        build,
        &audio,
        crate::movie_view::MovieBridge::default(),
    );
    // The same presenter the windowed path uses, so the two report the same
    // camera decision even though this one submits nothing.
    let mut presenter = presentation::Presenter::with_script_camera();
    // The headless path opens no device, so it uploads nothing and captures
    // nothing; the policy is still carried so the report states what was asked
    // for rather than what a missing device silently did.
    presenter.pose_upload = args.play_pose_upload.into();
    presenter.map_shadows_enabled = args.play_map_shadows == MapShadows::On;
    presenter.texture_filter = args.texture_filter.into();
    runtime.send(playback::TransportCommand::Play)?;
    let status = drive(&mut runtime, &mut presenter, ticks, args.play_seek);
    if let (Some(target), Some((witness_tick, witness))) = (args.play_seek, &status.witness_digest)
    {
        let matched = status
            .seek_reports
            .iter()
            .find(|report| report.target == target)
            .map(|report| report.digest == *witness);
        notes.push(match matched {
            Some(true) => format!(
                "SEEK EQUAL tick {witness_tick}: the checkpoint restore and silent replay \
                 published digest {witness}, which is what uninterrupted playback published at \
                 the same tick"
            ),
            Some(false) => format!(
                "SEEK MISMATCH tick {witness_tick}: uninterrupted digest {witness}, seek digest {}",
                status
                    .seek_reports
                    .iter()
                    .find(|report| report.target == target)
                    .map(|report| report.digest.clone())
                    .unwrap_or_default()
            ),
            None => format!("SEEK NOT PERFORMED for tick {target}"),
        });
    }
    let picture = runtime.picture_status();
    let startup = runtime.startup_report().cloned();
    // The audio worker is stopped and joined *before* the report is built, so
    // the report carries its own totals and its per-tick records rather than a
    // snapshot of a worker still running.
    runtime.finish_audio();
    let audio_status = runtime.audio_status();
    let report = cutscene_view::build_report(
        &request,
        &status,
        &picture,
        &presenter,
        "headless",
        "none",
        startup.as_ref(),
        runtime.frame_stats(),
        runtime.mailbox_stats(),
        notes,
        &audio_status,
    );
    let path = cutscene_view::save_report(&report, &args.play_report, &stem)?;
    let comparison = compare_against_baseline(args, &report, &stem);
    for line in report.lines.iter().chain(comparison.iter()) {
        println!("{line}");
    }
    println!("{}", report.summary());
    println!("Playback report: {}", path.display());
    Ok(())
}

struct WindowState {
    geometry: Option<geometry_view::GeometryView>,
    /// The Maps workspace's own offscreen scene. Kept here rather than in the
    /// shell for the same reason `geometry` is: the shell never holds a device.
    map: Option<map_view::MapGpu>,
    window: Arc<Window>,
    input: egui_winit::State,
    painter: frame_surface::FrameSurface,
    surface_retry_after: Option<Instant>,
}
struct Application {
    args: Args,
    ctx: Context,
    state: Option<WindowState>,
    /// Chosen once while creating the window device. Runtime failures never
    /// replace it with another backend.
    backend_selection: Option<BackendSelection>,
    shell: shell::Shell,
    next_repaint: Option<Instant>,
    frames: u32,
    failure: Option<String>,
    /// `--play`: the request to start on the first frame, and the report stem.
    play: Option<(playback::PlayRequest, String)>,
    /// The report written when a windowed `--play` reaches its tick limit.
    play_written: bool,
    play_seek_requested: bool,
    /// `--play-capture-after-seek` has handed the presenter its request.
    play_capture_armed: bool,
    accuracy_pause_capture_queued: bool,
    /// Frames the run has waited for a requested capture's tick.
    play_capture_frames: u32,
    /// The status at the moment the tick limit was reached, latched before a
    /// verification seek rewinds `runs_executed` to its destination.
    play_at_limit: Option<simulation_worker::SimulationStatus>,
    /// The frame the last progress line was printed at, so the two completion
    /// checks per frame do not print it twice.
    play_progress: u32,
    /// Natural completion drains queued audio and the final tick's picture.
    play_drain_started: Option<Instant>,
    /// Notes produced before the window opened — the Play/Stop lifecycle
    /// records — so the windowed report carries them too.
    play_notes: Vec<String>,
    /// `--play-gui` has attached the source and is waiting for the event index
    /// to list the requested file so the workspace's own Play can be pressed.
    play_gui_pending: bool,
    play_movie_skip_sent: bool,
    present_pacer: AudioPresentPacer,
    /// A repaint requested by input, resize, workspace navigation or another
    /// UI/system event. It bypasses picture pacing exactly once, and is cleared
    /// only after a surface image was successfully painted.
    ui_redraw_pending: bool,
    /// The runtime phase/epoch visible in the most recently painted UI. Worker
    /// transitions are detected in about_to_wait so Pause, seek completion and
    /// failures cannot remain visually stale while no picture is due.
    rendered_cutscene_phase: Option<(u64, PacingPhase)>,
    /// The Step request whose final current-epoch picture has reached a painted
    /// frame. Paired with the worker's synchronously published Run target so a
    /// later Step can be distinguished without a wall-time assumption.
    painted_step_target: Option<(u64, u64)>,
    /// Default-off timing control: submit a due cutscene's offscreen scene
    /// before waiting for the next swapchain image, retaining it until paint.
    preacquire_cutscene_sync: bool,
    /// Default-off control that submits one immediate successor to a private
    /// display snapshot before its audio eligibility, then promotes it only
    /// through the canonical packet gate.
    gpu_ahead_cutscene_sync: bool,
}
impl Application {
    fn initialize(&mut self, events: &ActiveEventLoop) -> Result<(), Box<dyn std::error::Error>> {
        let initial_borderless = std::env::var_os("LYCORIS_BORDERLESS_PROBE").is_some();
        let dynamic_dxc_path = configured_dynamic_dxc_path()?;
        let requested_present_mode = requested_present_mode()?;
        self.present_pacer.configure(requested_present_mode)?;
        self.preacquire_cutscene_sync = match std::env::var("LYCORIS_PREACQUIRE_CUTSCENE_SYNC") {
            Ok(value) => {
                configured_picture_policy("LYCORIS_PREACQUIRE_CUTSCENE_SYNC", Some(&value))?
            }
            Err(std::env::VarError::NotPresent) => true,
            Err(std::env::VarError::NotUnicode(_)) => {
                return Err("LYCORIS_PREACQUIRE_CUTSCENE_SYNC is not valid Unicode".into());
            }
        };
        self.gpu_ahead_cutscene_sync = match std::env::var("LYCORIS_GPU_AHEAD") {
            Ok(value) if value == "1" => true,
            Ok(value) => {
                return Err(format!(
                    "LYCORIS_GPU_AHEAD={value:?} is invalid; use 1 or leave it unset"
                )
                .into());
            }
            Err(std::env::VarError::NotPresent) => false,
            Err(std::env::VarError::NotUnicode(_)) => {
                return Err("LYCORIS_GPU_AHEAD is not valid Unicode".into());
            }
        };
        if self.gpu_ahead_cutscene_sync && (!self.present_pacer.enabled || self.play.is_none()) {
            return Err(
                "LYCORIS_GPU_AHEAD=1 is a --play diagnostic and requires audio-ready picture pacing"
                    .into(),
            );
        }
        if self.gpu_ahead_cutscene_sync && self.preacquire_cutscene_sync {
            if std::env::var_os("LYCORIS_PREACQUIRE_CUTSCENE_SYNC").is_none() {
                self.preacquire_cutscene_sync = false;
            } else {
                return Err(
                    "LYCORIS_GPU_AHEAD=1 and LYCORIS_PREACQUIRE_CUTSCENE_SYNC=1 are separate ordering controls"
                        .into(),
                );
            }
        }
        eprintln!(
            "Cutscene picture policy: audio-ready pacing {}, render before surface acquire {}",
            self.present_pacer.enabled, self.preacquire_cutscene_sync
        );
        if self.gpu_ahead_cutscene_sync {
            eprintln!(
                "GPU-ahead cutscene sync: one successor, canonical audio promotion (LYCORIS_GPU_AHEAD=1)"
            );
        }
        self.shell
            .set_external_picture_pacing(self.present_pacer.enabled);
        let window = Arc::new(
            events.create_window(
                Window::default_attributes()
                    .with_title("Lycoris Tales")
                    .with_inner_size(LogicalSize::new(1366.0, 768.0))
                    .with_min_inner_size(LogicalSize::new(640.0, 480.0))
                    .with_fullscreen(initial_borderless.then_some(Fullscreen::Borderless(None))),
            )?,
        );
        let window_captures = window_capture_requests(&self.args)?;
        let (painter, backend_selection) =
            backend_selection::select(self.args.backend, |backend| {
                let mut setup =
                    WgpuSetupCreateNew::from_display_handle(events.owned_display_handle());
                setup.instance_descriptor.backends = backend.wgpu_backends();
                apply_dynamic_dxc_override(
                    &mut setup.instance_descriptor,
                    dynamic_dxc_path.as_deref(),
                );
                if std::env::var_os("LYCORIS_DISCARD_HAL_LABELS").is_some() {
                    setup.instance_descriptor.flags |= wgpu::InstanceFlags::DISCARD_HAL_LABELS;
                }
                setup.power_preference = wgpu::PowerPreference::HighPerformance;
                let mut config = WgpuConfiguration {
                    wgpu_setup: setup.into(),
                    ..Default::default()
                };
                // Diagnostics only. Invalid or absent values retain egui's
                // high-throughput default of two queued frames.
                config.surface.desired_maximum_frame_latency =
                    std::env::var("LYCORIS_FRAME_LATENCY")
                        .ok()
                        .and_then(|value| value.parse::<u32>().ok())
                        .filter(|value| (1..=3).contains(value))
                        .or(Some(2));
                // AutoVsync remains the production default. Every explicit
                // diagnostic mode is checked against the selected surface's
                // capabilities by FrameSurface; it never silently falls back.
                if let Some(present_mode) = requested_present_mode {
                    config.surface.present_mode = present_mode;
                }
                let options = RendererOptions {
                    msaa_samples: 4,
                    dithering: false,
                    ..Default::default()
                };
                let painter = pollster::block_on(frame_surface::FrameSurface::new(
                    window.clone(),
                    config,
                    options,
                    window_captures.clone(),
                    self.present_pacer.dwm_probe_enabled,
                ))?;
                let actual_backend = painter.render_state().adapter.get_info().backend;
                if actual_backend != backend.wgpu_backend() {
                    return Err(format!(
                        "requested concrete {}, created {actual_backend:?}",
                        backend.label()
                    ));
                }
                Ok(painter)
            })?;
        let render = painter.render_state();
        let actual_backend = render.adapter.get_info().backend;
        if actual_backend != backend_selection.selected.wgpu_backend() {
            return Err(format!(
                "backend selection mismatch: requested concrete {}, created {actual_backend:?}",
                backend_selection.selected.label()
            )
            .into());
        }
        let requested_backend = backend_selection.requested_report();
        let backend_selection_facts = backend_selection.summary();
        eprintln!("{backend_selection_facts}");
        self.play_notes.push(backend_selection_facts);
        if actual_backend == wgpu::Backend::Dx12
            && let Some(path) = &dynamic_dxc_path
        {
            let compiler_facts = format!(
                "DX12 shader compiler: dynamic DXC from {path} (LYCORIS_DX12_DXC_PATH); WGSL inputs and pipeline state are unchanged."
            );
            eprintln!("{compiler_facts}");
            self.play_notes.push(compiler_facts);
        }
        let presentation_facts = format!(
            "Window presentation: monitor refresh {:?} mHz; configured surface mode {:?}, requested present mode {}, supported modes {:?}, requested maximum frame latency {}; audio-eligible picture pacer {}; initial borderless probe {}, fullscreen after creation {}. The refresh is the monitor API's nominal value, not measured scanout.",
            window
                .current_monitor()
                .and_then(|monitor| monitor.refresh_rate_millihertz()),
            painter.present_mode(),
            requested_present_mode.map_or_else(
                || "AutoVsync (default)".to_owned(),
                |mode| format!("{mode:?} (LYCORIS_PRESENT_MODE)"),
            ),
            painter.supported_present_modes(),
            painter.desired_maximum_frame_latency(),
            self.present_pacer.enabled,
            initial_borderless,
            window.fullscreen().is_some(),
        );
        eprintln!("{presentation_facts}");
        self.play_notes.push(presentation_facts);
        // Adapter/surface facts are read from the device that was actually
        // created, so a backend or sample-count reduction is reported instead
        // of being assumed away.
        self.shell
            .set_graphics(viewport::graphics_facts(render, &requested_backend));
        self.backend_selection = Some(backend_selection);

        if self.play.is_none() {
            self.shell
                .attach_source(self.args.game_path.clone(), self.args.model.clone());
            if let Some(decoder) = self.args.movie_decoder.clone() {
                self.shell.set_movie_decoder(decoder);
            }
            // The same reason the `--play` branch below sets it: the Movies
            // workspace's own claim reads `AudioSettings` directly, so a
            // `--movie` run without an event would otherwise open the host
            // default while `--audio-device` named another endpoint.
            if let Some(device) = self.args.audio_device.clone() {
                self.shell.cutscenes.settings.audio.device = Some(device);
            }
            self.shell.cutscenes.settings.mark_session_overrides_for(
                [
                    (
                        self.args.audio_device.is_some(),
                        settings_service::SettingId::AudioOutput,
                    ),
                    (
                        self.args.movie_decoder.is_some(),
                        settings_service::SettingId::MovieDecoder,
                    ),
                ]
                .into_iter()
                .filter_map(|(explicit, id)| explicit.then_some(id)),
            );
            if let Some(movie) = self.args.movie {
                self.shell.show_movie(movie);
            }
            if let Some(map) = self.args.show_map {
                self.shell.show_map(map);
            }
        }
        // `--play` starts the one permitted real-time session immediately, so a
        // measured run does not depend on an index scan finishing first. The
        // build is read from the source's own evidence here rather than
        // inferred from the path.
        if let Some((request, _)) = self.play.clone() {
            self.shell.attach_movie_source(request.game_path.clone());
            if let Some(decoder) = self.args.movie_decoder.clone() {
                self.shell.set_movie_decoder(decoder);
            }
            self.shell.show_cutscenes();
            // The presentation policy for this run, before the first packet is
            // collected: an upload rule the report states, and at most one
            // capture tick.
            self.shell.cutscenes.presenter.pose_upload = self.args.play_pose_upload.into();
            self.shell.cutscenes.presenter.map_shadows_enabled =
                self.args.play_map_shadows == MapShadows::On;
            self.shell
                .cutscenes
                .presenter
                .set_texture_filter(self.args.texture_filter.into());
            // Same rule as the line above for the minification mode: a `--play`
            // run states its own sampling rather than inheriting the persisted
            // menu choice the shell read at construction.
            materials::TextureFiltering::from(self.args.texture_filtering).set_active();
            // The message raster, before the overlay assets are started: the
            // flag overrides the persisted choice for this run only, and the
            // file overrides where the face is looked for. Neither can change a
            // metric — the SpacingTable is the advance in both modes.
            if let Some(mode) = self.args.message_font {
                self.shell.cutscenes.settings.message_font.mode = mode.into();
            }
            if let Some(cut) = self
                .args
                .message_font_cut
                .as_deref()
                .and_then(lycoris_render::font_glyphs::TektonCut::parse)
            {
                self.shell.cutscenes.settings.message_font.cut = Some(cut);
            }
            if let Some(scale) = self.args.message_font_scale {
                self.shell.cutscenes.settings.message_font.cell_scale =
                    lycoris_render::font_glyphs::round_cell_scale(scale);
            }
            if let Some(file) = self.args.message_font_file.clone() {
                self.shell.cutscenes.settings.message_font.path = Some(file);
            }
            // `MovieWorkspace::claim_movie` builds its `MediaOutputConfig` from
            // `AudioSettings` directly, so the flag has to land there too or a
            // movie would still open the host default while the event lane
            // opened the chosen endpoint.
            if let Some(device) = self.args.audio_device.clone() {
                self.shell.cutscenes.settings.audio.device = Some(device);
            }
            self.shell.cutscenes.settings.mark_session_overrides_for(
                [
                    (
                        self.args.audio_device.is_some(),
                        settings_service::SettingId::AudioOutput,
                    ),
                    (
                        self.args.movie_decoder.is_some(),
                        settings_service::SettingId::MovieDecoder,
                    ),
                    (
                        self.args.message_font.is_some(),
                        settings_service::SettingId::MessageFont,
                    ),
                    (
                        self.args.message_font_cut.as_deref().is_some_and(|cut| {
                            lycoris_render::font_glyphs::TektonCut::parse(cut).is_some()
                        }),
                        settings_service::SettingId::MessageFontCut,
                    ),
                    (
                        self.args.message_font_scale.is_some(),
                        settings_service::SettingId::MessageFontScale,
                    ),
                    (
                        self.args.message_font_file.is_some(),
                        settings_service::SettingId::MessageFontPath,
                    ),
                ]
                .into_iter()
                .filter_map(|(explicit, id)| explicit.then_some(id)),
            );
            // The audio lane for the one session this run starts. A malformed
            // `--play-audio-tables` is a named failure here rather than a run
            // that quietly played no music. `--play-gui` takes the persisted
            // settings the Play button takes, with the flags overriding them.
            let options = if self.args.play_gui {
                gui_audio_options(&self.args, &self.shell.cutscenes.settings.audio)
            } else {
                audio_options(&self.args)
            };
            match options {
                Ok(audio) => self.shell.cutscenes.audio = audio,
                Err(message) => {
                    self.failure = Some(message);
                    events.exit();
                    return Ok(());
                }
            }
            if !self.args.play_capture_after_seek
                && let (Some(tick), Some(path)) =
                    (self.args.play_capture, self.args.play_capture_path.clone())
            {
                self.shell.cutscenes.presenter.capture = Some((tick, path));
                self.shell.cutscenes.presenter.capture_after_epoch = None;
            }
            if let Some(target) = request.fast_forward {
                eprintln!(
                    "playback.fast_forward: ticks 0..{target} unpaced, then the fixed-step clock \
                     resumes and paces every remaining Run"
                );
            }
            if let Some(lead) = request.window_capture_fast_forward_lead {
                eprintln!(
                    "playback.window-captures: ticks {:?}; gaps unpaced until {lead} Runs before \
                     each requested tick, then held until its post-egui PNG and JSON complete",
                    request.window_capture_holds
                );
            }
            // The build is read from the source's own evidence, never inferred.
            match playback::SessionSource::open(&request.game_path) {
                Ok((_, build, _)) if self.args.play_gui => {
                    // The workspace's own start: attach the source, let its
                    // event index list the file, then press Play. Nothing here
                    // reaches past `CutsceneState`'s public surface.
                    self.shell
                        .cutscenes
                        .attach_source(request.game_path.clone(), build);
                    self.play_gui_pending = true;
                }
                Ok((_, build, _)) => self.shell.cutscenes.play_specific(request, build),
                Err(error) => {
                    self.failure = Some(format!("--play could not open the source: {error}"));
                    events.exit();
                    return Ok(());
                }
            }
        }
        let geometry = None;
        eprintln!("GUI initialized: {}", self.shell.graphics_summary());
        eprintln!("reduced effects at startup: {}", self.shell.effects_json());
        let input = egui_winit::State::new(
            self.ctx.clone(),
            ViewportId::ROOT,
            window.as_ref(),
            Some(window.scale_factor() as f32),
            window.theme(),
            Some(painter.max_texture_side()),
        );
        self.ui_redraw_pending = true;
        window.request_redraw();
        self.state = Some(WindowState {
            geometry,
            map: None,
            window,
            input,
            painter,
            surface_retry_after: None,
        });
        Ok(())
    }

    fn newest_due_picture(&self) -> Option<(u64, lycoris_core::Tick)> {
        if self.shell.cutscenes.presenter.has_staged_picture() {
            return cutscene_view::staged_due_picture(&self.shell.cutscenes);
        }
        self.shell
            .cutscenes
            .runtime
            .as_ref()
            .and_then(|runtime| self.shell.cutscenes.presenter.ready_tick(runtime.slot()))
    }

    fn cutscene_pacing_status(&self) -> Option<simulation_worker::PresentationStatus> {
        let runtime = self.shell.cutscenes.runtime.as_ref()?;
        runtime.presentation_status()
    }

    fn cutscene_phase(&self) -> Option<(u64, PacingPhase)> {
        let status = self.cutscene_pacing_status()?;
        Some((status.epoch, PacingPhase::from(status.phase)))
    }

    fn redraw_admission(&self) -> RedrawAdmission {
        if self.shell.cutscenes.runtime.is_none() {
            return RedrawAdmission::Ui;
        }
        let phase = self.cutscene_phase();
        let preacquired_picture = self.preacquire_cutscene_sync
            && self
                .shell
                .cutscenes
                .runtime
                .as_ref()
                .is_some_and(|runtime| {
                    self.shell.cutscenes.presenter.epoch() == runtime.epoch()
                        && self.shell.cutscenes.presenter.picture_pending_paint()
                });
        paced_redraw_admission(
            self.present_pacer.enabled,
            self.ui_redraw_pending,
            self.shell.cutscene_picture_owns_display(),
            preacquired_picture,
            phase,
            self.present_pacer.last_picture,
            self.newest_due_picture(),
        )
    }

    fn cutscene_work_pending(&mut self) -> bool {
        let Some(runtime) = self.shell.cutscenes.runtime.as_ref() else {
            self.painted_step_target = None;
            return false;
        };
        let Some(status) = runtime.presentation_status() else {
            return true;
        };
        let (pending, painted) = presentation_work_state(
            status,
            self.present_pacer.last_picture,
            self.painted_step_target,
        );
        self.painted_step_target = painted;
        pending
    }

    fn redraw(&mut self, events: &ActiveEventLoop) {
        frame_probe("begin", self.frames);
        // UI/system work always gets one paint. Picture-only wakes acquire a
        // surface image only when PacketSlot reports a newer audio-eligible
        // packet for the current epoch. `present` rechecks the same clocks, so
        // this remains a readiness hint rather than a second selector.
        let admission = self.redraw_admission();
        if admission == RedrawAdmission::Wait {
            // about_to_wait owns the next packet check while playback is
            // advancing. A paused/terminal window has no deadline and returns
            // to ControlFlow::Wait instead of spinning denied redraws.
            self.next_repaint = None;
            return;
        }
        let Some(state) = &mut self.state else {
            return;
        };
        let size = state.window.inner_size();
        if size.width == 0 || size.height == 0 {
            state.surface_retry_after = Some(Instant::now() + Duration::from_millis(16));
            return;
        }
        if state
            .surface_retry_after
            .is_some_and(|deadline| Instant::now() < deadline)
        {
            return;
        }
        // Scene/overlay submission targets only
        // offscreen textures, so it can run before swapchain acquisition. If
        // acquisition is unavailable, Presenter retains the exact packet until
        // a later successful paint; capture/first-picture acknowledgement still
        // occurs exclusively through mark_painted below.
        let preacquire_attempted =
            self.preacquire_cutscene_sync && self.shell.cutscene_picture_owns_display();
        let picture_ready_before_acquire = preacquire_attempted
            && cutscene_view::sync(
                &mut self.shell.cutscenes,
                Some(state.painter.render_state()),
                true,
            );
        if retry_picture_before_acquire(
            admission,
            preacquire_attempted,
            picture_ready_before_acquire,
        ) {
            // The readiness hint can race with a contended canonical clock
            // read. Keep the packet queued and retry without purchasing a
            // surface slot; explicit UI/system work still paints immediately.
            self.next_repaint = None;
            return;
        }
        let acquire_started = Instant::now();
        let surface_frame = match state.painter.acquire() {
            Ok(Some(frame)) => frame,
            Ok(None) => {
                state.surface_retry_after = Some(Instant::now() + Duration::from_millis(16));
                return;
            }
            Err(error) => {
                self.failure = Some(error);
                events.exit();
                return;
            }
        };
        state.surface_retry_after = None;
        self.ui_redraw_pending = false;
        let acquire_seconds = acquire_started.elapsed().as_secs_f64();
        frame_probe("acquire", self.frames);
        // Make the selected texture available before the UI builds its image
        // mesh, including the first picture and a new session epoch.
        if !picture_ready_before_acquire {
            cutscene_view::sync(
                &mut self.shell.cutscenes,
                Some(state.painter.render_state()),
                false,
            );
        }
        frame_probe("picture", self.frames);
        let input = state.input.take_egui_input(&state.window);
        let mut output = self.ctx.run_ui(input, |ui| {
            self.shell.show(ui);
            crate::accuracy_log::show_notices(ui.ctx(), 48.0);
        });
        frame_probe("ui", self.frames);
        // Scene replacement, camera re-rendering and static-volume submission
        // all happen here, outside the UI closure, because the shell never
        // holds a device.
        viewport::sync(
            &mut state.geometry,
            &mut self.shell,
            Some(state.painter.render_state()),
        );
        // The Maps workspace has its own scene and its own camera presets; the
        // same rule applies to it, so its uploading happens here too.
        map_view::sync(
            &mut state.map,
            &mut self.shell,
            Some(state.painter.render_state()),
        );
        frame_probe("scene", self.frames);
        state
            .input
            .handle_platform_output(&state.window, output.platform_output);
        let jobs = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        let cutscene_picture_in_mesh =
            self.shell
                .cutscenes
                .presenter
                .texture()
                .is_some_and(|texture| {
                    state
                        .painter
                        .includes_picture(&jobs, output.pixels_per_point, texture)
                });
        let window_picture = self.shell.window_picture();
        let window_picture_in_mesh = window_picture.is_some_and(|(_, texture)| {
            state
                .painter
                .includes_picture(&jobs, output.pixels_per_point, texture)
        });
        let paint_seconds = match state.painter.paint(
            surface_frame,
            output.pixels_per_point,
            &jobs,
            &mut output.textures_delta,
            window_picture.filter(|_| window_picture_in_mesh),
        ) {
            Ok(seconds) => seconds,
            Err(error) => {
                self.failure = Some(error);
                events.exit();
                return;
            }
        };
        let surface_wait = acquire_seconds + paint_seconds;
        frame_probe("paint", self.frames);
        let composition_timing = if self.present_pacer.dwm_probe_enabled {
            match state.painter.composition_timing() {
                Ok(Some(timing)) => Some(timing),
                Ok(None) => {
                    self.failure =
                        Some("DWM composition diagnostic was not initialized".to_owned());
                    events.exit();
                    return;
                }
                Err(error) => {
                    self.failure = Some(error);
                    events.exit();
                    return;
                }
            }
        } else {
            None
        };
        let painted_epoch = self.shell.cutscenes.presenter.epoch();
        let painted_tick = self
            .shell
            .cutscenes
            .presenter
            .mark_painted(cutscene_picture_in_mesh);
        if let Some(tick) = painted_tick {
            self.present_pacer
                .record(self.frames, painted_epoch, tick, composition_timing);
        }
        if let Some(tick) = painted_tick
            && let Some(runtime) = self.shell.cutscenes.runtime.as_mut()
            && runtime.epoch() == self.shell.cutscenes.presenter.epoch()
        {
            runtime.poll_presented(self.shell.cutscenes.presenter.epoch(), tick);
            runtime.sample_presented_audio(tick);
        }
        self.rendered_cutscene_phase = self
            .shell
            .cutscenes
            .runtime
            .as_ref()
            .and_then(cutscene_view::PlaybackRuntime::presentation_status)
            .map(|status| (status.epoch, PacingPhase::from(status.phase)));
        if metrics::cadence_probe::enabled() {
            metrics::cadence_probe::record(
                "surface",
                &format!("{},{:.3}", self.frames, surface_wait * 1000.0),
            );
        }
        self.frames = self.frames.saturating_add(1);
        if self
            .args
            .smoke_frames
            .is_some_and(|limit| self.frames >= limit.get())
        {
            if self.args.movie.is_some() {
                eprintln!("{}", self.shell.movie_diagnostic_line());
                eprintln!("{}", self.shell.movie_pacing_line());
            }
            eprintln!(
                "GUI smoke completed: {} redraws; no scene/performance acceptance claimed",
                self.frames
            );
            events.exit();
            return;
        }
        let delay = output
            .viewport_output
            .get(&ViewportId::ROOT)
            .map(|v| v.repaint_delay)
            .unwrap_or(Duration::MAX);
        let delay = if self.play.is_some() {
            Duration::ZERO
        } else {
            delay
        };
        self.next_repaint = Instant::now().checked_add(delay);
        if self.args.smoke_frames.is_some() || (self.play.is_some() && !self.present_pacer.enabled)
        {
            state.window.request_redraw();
        }
        // `--play-gui` presses the workspace's own Play once its event index
        // has listed the file, which is the whole point of that mode: the
        // session that follows is the one an interactive click starts.
        if self.play_gui_pending {
            self.press_gui_play();
        }
        if !self.play_movie_skip_sent
            && let Some(at) = self.args.play_movie_skip_at
            && self
                .shell
                .cutscenes
                .runtime
                .as_ref()
                .and_then(cutscene_view::PlaybackRuntime::presentation_status)
                .is_some_and(|status| status.runs_executed >= at)
        {
            self.shell.skip_script_movie();
            self.play_movie_skip_sent = true;
            eprintln!("--play-movie-skip-at: pressed Start at event tick {at}");
        }
        // A `--play` run finishes here, after the frame has been submitted and
        // every borrow of the window state has ended.
        if self.play.is_some() {
            self.poll_play(events);
        }
        frame_probe("end", self.frames.saturating_sub(1));
    }

    /// Select the requested event in the workspace's own browser and press its
    /// Play. Does nothing until the event index has listed the file.
    fn press_gui_play(&mut self) {
        let Some((request, _)) = self.play.clone() else {
            self.play_gui_pending = false;
            return;
        };
        if self.shell.cutscenes.index_error().is_some() {
            self.play_gui_pending = false;
            self.failure = Some(format!(
                "--play-gui: the event index refused the source: {}",
                self.shell.cutscenes.index_error().unwrap_or_default()
            ));
            return;
        }
        if !self
            .shell
            .cutscenes
            .select_event(request.file, request.script as usize)
        {
            return;
        }
        match self.shell.cutscenes.initialize_fresh_for_automation() {
            Ok(false) => return,
            Ok(true) => {}
            Err(message) => {
                self.play_gui_pending = false;
                self.failure = Some(format!(
                    "--play-gui could not initialize the Fresh defaults session profile: {message}"
                ));
                return;
            }
        }
        self.shell.cutscenes.seed = request.seed;
        self.shell.cutscenes.current_character = request.current_character;
        self.shell.cutscenes.mode = request.mode;
        // The pacing policy travels with the request on the direct path; the
        // workspace builds its own request, so it is handed the same value
        // here. Everything else about this Play is the Play button's.
        self.shell.cutscenes.fast_forward = request.fast_forward;
        self.shell.cutscenes.capture_hold = request.capture_hold;
        self.shell.cutscenes.window_capture_holds = request.window_capture_holds.clone();
        self.shell.cutscenes.window_capture_fast_forward_lead =
            request.window_capture_fast_forward_lead;
        self.shell.cutscenes.debug_block = request.debug_block;
        // `--play-input`, the verification input path. The workspace builds its
        // own request, so the schedule is written onto the workspace here the
        // same way the capture hold and the debug-block flag are. An
        // interactive Play leaves it empty and nothing is pressed.
        match cutscene_view::parse_scripted_input(&self.args.play_input) {
            Ok(presses) => self.shell.cutscenes.scripted_input = presses,
            Err(message) => {
                self.play_gui_pending = false;
                self.failure = Some(message);
                return;
            }
        }
        // `--play-preload-map`, for the same reason: the workspace's Play
        // builds its own request from the Settings row, so the command line's
        // value is written into that row for this run. It is not saved.
        self.shell.cutscenes.settings.preload_trigger_map = request.preload_trigger_map;
        match request.starting_map {
            Some(map) => {
                self.shell
                    .cutscenes
                    .starting_maps
                    .insert((request.file, request.script), map);
            }
            None => {
                self.shell
                    .cutscenes
                    .starting_maps
                    .remove(&(request.file, request.script));
            }
        }
        self.shell.cutscenes.presenter.display = if request.widescreen {
            lycoris_render::view::DisplayMode::SixteenNine
        } else {
            lycoris_render::view::DisplayMode::FourThree
        };
        let clock = lycoris_engine::world::clock::TimeParts::split(request.world_clock_start_ticks);
        self.shell.cutscenes.clock_day = clock.day;
        self.shell.cutscenes.clock_hour = u8::try_from(clock.hour).unwrap_or(0);
        self.shell.cutscenes.clock_minute = u8::try_from(clock.minute).unwrap_or(0);
        self.shell.cutscenes.tick_limit = request
            .ticks
            .map(|ticks| ticks.to_string())
            .unwrap_or_default();
        self.play_gui_pending = false;
        eprintln!(
            "--play-gui: pressing the Cutscenes workspace's own Play for event {}/{} with audio {}",
            request.file,
            request.script,
            if self.shell.cutscenes.audio.enabled {
                "on"
            } else {
                "off"
            }
        );
        self.shell.cutscenes.play();
        // `--play-fullscreen`: the same flag F11 sets, applied once Play has
        // been pressed so the browser has already listed the event. Nothing
        // else about the run changes — fullscreen viewing is layout.
        if self.args.play_fullscreen {
            self.shell.cutscenes.fullscreen = true;
            eprintln!("--play-fullscreen: cutscene fullscreen viewing is on for this run");
        }
        for failure in self.shell.cutscenes.failures.drain(..) {
            eprintln!("--play-gui: {failure}");
        }
    }

    /// Windowed `--play`: request the verification seek once the tick limit is
    /// reached, then write the report and exit. This runs on the main thread
    /// and only ever *reads* the workers' published status.
    fn poll_play(&mut self, events: &ActiveEventLoop) {
        let Some(ticks) = self
            .play
            .as_ref()
            .map(|(request, _)| request.ticks.unwrap_or_default())
        else {
            return;
        };
        let Some(summary) = self
            .shell
            .cutscenes
            .runtime
            .as_ref()
            .and_then(cutscene_view::PlaybackRuntime::presentation_status)
        else {
            return;
        };
        // Report progress periodically during long runs.
        if self.frames.is_multiple_of(600) && self.play_progress != self.frames {
            self.play_progress = self.frames;
            let phase = match summary.phase {
                simulation_worker::PresentationPhase::Idle => "Idle",
                simulation_worker::PresentationPhase::Preparing => "Preparing",
                simulation_worker::PresentationPhase::Playing => "Playing",
                simulation_worker::PresentationPhase::Paused => "Paused",
                simulation_worker::PresentationPhase::Seeking => "Seeking",
                simulation_worker::PresentationPhase::Buffering => "Buffering",
                simulation_worker::PresentationPhase::Completed => "Completed",
                simulation_worker::PresentationPhase::Stopped => "Stopped",
                simulation_worker::PresentationPhase::Failed => "Failed",
            };
            eprintln!(
                "play progress: frame {} · {} · {} Runs of {ticks} · {} swaps",
                self.frames,
                phase,
                summary.runs_executed,
                self.shell.cutscenes.presenter.counters.swaps,
            );
        }
        let accuracy_paused = summary.accuracy_paused;
        let terminal = accuracy_paused
            || matches!(
                summary.phase,
                simulation_worker::PresentationPhase::Failed
                    | simulation_worker::PresentationPhase::Completed
            );
        if accuracy_paused
            && !self.accuracy_pause_capture_queued
            && let Some(directory) = &self.args.play_window_capture_dir
            && let Some(state) = &mut self.state
        {
            let path = directory.join(format!("accuracy-pause-tick-{:06}.png", summary.tick.0,));
            let abandoned = match state
                .painter
                .queue_accuracy_pause_capture(path, summary.tick.0)
            {
                Ok(abandoned) => abandoned,
                Err(error) => {
                    self.failure = Some(error);
                    events.exit();
                    return;
                }
            };
            if !abandoned.is_empty() {
                self.play_notes.push(format!(
                    "playback.window-captures: exact picture ticks {abandoned:?} were unreachable after the strict accuracy stop at tick {}; a post-egui inspection capture replaces them",
                    summary.tick.0,
                ));
            }
            self.accuracy_pause_capture_queued = true;
            self.ui_redraw_pending = true;
            state.window.request_redraw();
        }
        let reached_now = summary.runs_executed >= ticks;
        // During an ordinary run, the 1 ms presentation-opportunity poll only
        // reads this copy-only summary. `SimulationStatus` owns growing Run,
        // stage and diagnostic vectors; clone it only at the requested result
        // boundary and once more when the final report is actually writable.
        if !terminal && !reached_now && self.play_at_limit.is_none() {
            return;
        }
        if reached_now && self.play_at_limit.is_none() {
            self.play_at_limit = self.shell.cutscenes.status();
        }
        let reached = self.play_at_limit.is_some();
        if reached
            && let Some(target) = self.args.play_seek
            && !self.play_seek_requested
        {
            self.play_seek_requested = true;
            // Arm an after-seek capture before the seek command is handed to
            // the worker. Redraw/presentation runs before `poll_play`, so
            // waiting for the seek report would let the exact target paint and
            // release its capture hold one frame before this request existed.
            // This frame has already rendered, and the seek retires the old
            // epoch before offering its target, so the armed request can only
            // consume a subsequently presented target packet.
            let resume_after_seek = if self.args.play_capture_after_seek {
                if let (Some(tick), Some(path)) =
                    (self.args.play_capture, self.args.play_capture_path.clone())
                {
                    self.play_capture_armed = true;
                    self.shell.cutscenes.presenter.capture = Some((tick, path));
                    self.shell.cutscenes.presenter.capture_after_epoch = Some(summary.epoch);
                    true
                } else {
                    false
                }
            } else {
                false
            };
            self.shell
                .cutscenes
                .command(playback::TransportCommand::Seek(lycoris_core::Tick(target)));
            if resume_after_seek {
                // FIFO command order: Seek publishes/holds its exact target,
                // then Play permits progress only after that hold is painted.
                // A later capture target therefore advances from the restored
                // state; an equal target remains stopped until it is written.
                self.shell
                    .cutscenes
                    .command(playback::TransportCommand::Play);
            }
            return;
        }
        let seek_done = self.args.play_seek.is_none() || summary.seek_reports > 0;
        // Fallback for a caller that reached seek completion without the early
        // arm above. The command-line path normally arms before Seek and tags
        // the request with its origin epoch, so the restored target cannot
        // paint one frame before the request exists.
        if seek_done
            && self.args.play_capture_after_seek
            && !self.play_capture_armed
            && let (Some(tick), Some(path)) =
                (self.args.play_capture, self.args.play_capture_path.clone())
        {
            self.play_capture_armed = true;
            self.shell.cutscenes.presenter.capture = Some((tick, path));
            self.shell.cutscenes.presenter.capture_after_epoch = None;
            // A seek publishes its exact destination and leaves the session
            // paused when the tick-limit arm had paused it. Resuming executes
            // only the Runs between that destination and a later capture tick.
            self.shell
                .cutscenes
                .command(playback::TransportCommand::Play);
        }
        let pending_window_captures = if self.args.play_window_capture_ticks.is_empty() {
            Vec::new()
        } else {
            self.state
                .as_ref()
                .map(|state| state.painter.pending_capture_ticks())
                .unwrap_or_default()
        };
        if let Some(missing) = pending_window_captures.first().copied() {
            let held = summary.capture_hold_pending == Some(lycoris_core::Tick(missing));
            if (terminal && summary.runs_executed < missing)
                || (summary.runs_executed > missing && !held)
            {
                self.failure = Some(format!(
                    "required post-egui window capture tick {missing} was not saved; pending ticks \
                     {pending_window_captures:?}"
                ));
                events.exit();
                return;
            }
            if reached || terminal {
                self.play_capture_frames = self.play_capture_frames.saturating_add(1);
                if self.play_capture_frames >= CAPTURE_WAIT_FRAMES {
                    self.failure = Some(format!(
                        "required post-egui window captures {pending_window_captures:?} were not \
                         saved within {CAPTURE_WAIT_FRAMES} frames of the run reaching its limit"
                    ));
                    events.exit();
                    return;
                }
            }
            return;
        }
        // A requested capture is part of the run: exiting before its tick is
        // presented would write a report about a picture nobody looked at. The
        // wait is bounded, and a run that gives up says so.
        if self.shell.cutscenes.presenter.capture.is_some() && !terminal {
            if reached {
                self.play_capture_frames = self.play_capture_frames.saturating_add(1);
                if self.play_capture_frames >= CAPTURE_WAIT_FRAMES {
                    let wanted = self.shell.cutscenes.presenter.capture.take();
                    self.shell.cutscenes.presenter.capture_after_epoch = None;
                    self.play_notes.push(format!(
                        "playback.capture: tick {} was never presented within \
                         {CAPTURE_WAIT_FRAMES} frames of the run finishing, so no picture was \
                         written",
                        wanted.map_or(0, |(tick, _)| tick),
                    ));
                }
            }
            if self.shell.cutscenes.presenter.capture.is_some() {
                return;
            }
        }
        if self.play_written || !(terminal || (reached && seek_done)) {
            return;
        }
        // A completed simulation still has audio and selected pictures in
        // flight. Stopping here cut off the final ~47 ticks and depressed FPS
        // even on frames whose swap interval was already exactly one refresh.
        // Explicit failure/verification seeks retain their immediate behavior.
        if !accuracy_paused
            && summary.phase != simulation_worker::PresentationPhase::Failed
            && self.args.play_seek.is_none()
            && let Some(runtime) = self.shell.cutscenes.runtime.as_mut()
        {
            runtime.complete_audio();
            let started = self.play_drain_started.get_or_insert_with(Instant::now);
            let last_picture = self.shell.cutscenes.presenter.counters.last_tick();
            let pictures_done = last_picture.is_some_and(|tick| tick >= summary.tick.0 as i64);
            if !runtime.audio_drained() || !pictures_done {
                if started.elapsed() < Duration::from_secs(10) {
                    return;
                }
                self.play_notes.push(format!(
                    "playback.drain-timeout: audio drained {}, final tick {}, last picture {:?}",
                    runtime.audio_drained(),
                    summary.tick.0,
                    last_picture,
                ));
            }
        }
        let Some((request, stem)) = self.play.clone() else {
            return;
        };
        let Some(status) = self.shell.cutscenes.status() else {
            return;
        };
        self.play_written = true;
        let status = finish(self.play_at_limit.clone(), status);
        // The audio worker is stopped and joined before anything is read off
        // it, so the report carries its own totals and per-tick records rather
        // than a snapshot of a worker still running.
        let Some((frames, mailbox, picture, startup, audio_status)) =
            self.shell.cutscenes.runtime.as_mut().map(|runtime| {
                runtime.finish_audio();
                (
                    runtime.frame_stats(),
                    runtime.mailbox_stats(),
                    runtime.picture_status(),
                    runtime.startup_report().cloned(),
                    runtime.audio_status(),
                )
            })
        else {
            return;
        };
        let mut notes = self.play_notes.clone();
        if let Some(summary) = self.present_pacer.summary() {
            notes.push(summary);
        }
        if !self.args.play_window_capture_ticks.is_empty() {
            let saved = self
                .state
                .as_ref()
                .map(|state| state.painter.saved_capture_ticks().to_vec())
                .unwrap_or_default();
            if self.accuracy_pause_capture_queued {
                notes.push(format!(
                    "playback.window-captures: requested {:?}; saved diagnostic accuracy-pause \
                     capture at {:?} after unreachable exact-tick requests were abandoned",
                    self.args.play_window_capture_ticks, saved,
                ));
            } else {
                notes.push(format!(
                    "playback.window-captures: requested {:?}; saved {:?}; each PNG and provenance \
                     JSON completed before its exact-tick hold was released",
                    self.args.play_window_capture_ticks, saved,
                ));
            }
        }
        if let (Some(target), Some((witness_tick, witness))) =
            (self.args.play_seek, &status.witness_digest)
        {
            let seek = status
                .seek_reports
                .iter()
                .find(|report| report.target == target);
            notes.push(match seek {
                Some(seek) if seek.digest == *witness => format!(
                    "SEEK EQUAL tick {witness_tick}: the checkpoint restore and silent replay \
                     published digest {witness}, which is what uninterrupted playback published \
                     at the same tick"
                ),
                Some(seek) => format!(
                    "SEEK MISMATCH tick {witness_tick}: uninterrupted digest {witness}, seek \
                     digest {}",
                    seek.digest
                ),
                None => format!("SEEK NOT PERFORMED for tick {target}"),
            });
        }
        let graphics = self.shell.graphics_summary();
        notes.push(format!("Graphics: {graphics}"));
        // A script-launched movie is part of the event, so the decoder command
        // line, its counters and any failure belong in this run's own notes.
        if self.shell.movie_was_requested() {
            notes.push(format!("Movie: {}", self.shell.movie_diagnostic_line()));
            notes.push(format!("Movie pacing: {}", self.shell.movie_pacing_line()));
        }
        let report = cutscene_view::build_report(
            &request,
            &status,
            &picture,
            &self.shell.cutscenes.presenter,
            self.backend_selection
                .as_ref()
                .map_or(self.args.backend.label(), |selection| {
                    selection.selected.label()
                }),
            &graphics,
            startup.as_ref(),
            frames,
            mailbox,
            notes,
            &audio_status,
        );
        match cutscene_view::save_report(&report, &self.args.play_report, &stem) {
            Ok(path) => {
                let comparison = compare_against_baseline(&self.args, &report, &stem);
                for line in report.lines.iter().chain(comparison.iter()) {
                    println!("{line}");
                }
                println!("{}", report.summary());
                println!("Playback report: {}", path.display());
            }
            Err(error) => eprintln!("playback report could not be written: {error}"),
        }
        events.exit();
    }
}
/// App-frame phases share the selection probe's clock. Probe runs are diagnostic,
/// never acceptance measurements; the disabled path does no formatting or I/O.
fn frame_probe(phase: &str, frame: u32) {
    if metrics::cadence_probe::enabled() {
        metrics::cadence_probe::record("frame", &format!("{phase},{frame}"));
    }
}
impl ApplicationHandler for Application {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }
        if let Err(error) = self.initialize(events) {
            self.failure = Some(format!(
                "{} graphics initialization failed: {error}",
                self.args.backend.label()
            ));
            events.exit();
        }
    }
    fn window_event(&mut self, events: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(state) = &mut self.state else {
            return;
        };
        if state.window.id() != id {
            return;
        }
        let response = state.input.on_window_event(&state.window, &event);
        if request_redraw_from_event(response.repaint, &event) {
            self.ui_redraw_pending = true;
            state.window.request_redraw();
        }
        match event {
            WindowEvent::CloseRequested => events.exit(),
            WindowEvent::Resized(size) => {
                if let (Some(width), Some(height)) =
                    (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
                {
                    self.ui_redraw_pending = true;
                    state.painter.resize(width.get(), height.get());
                    state.window.request_redraw();
                }
            }
            WindowEvent::KeyboardInput { event, .. }
                if event.state.is_pressed() && !event.repeat =>
            {
                if event.logical_key == Key::Named(NamedKey::F11) {
                    let fullscreen = if state.window.fullscreen().is_some() {
                        None
                    } else {
                        Some(Fullscreen::Borderless(None))
                    };
                    state.window.set_fullscreen(fullscreen);
                    self.ui_redraw_pending = true;
                    state.window.request_redraw();
                } else if event.logical_key == Key::Named(NamedKey::Escape)
                    && state.window.fullscreen().is_some()
                {
                    state.window.set_fullscreen(None);
                    self.ui_redraw_pending = true;
                    state.window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => self.redraw(events),
            _ => {}
        }
    }
    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        if let Some(state) = &mut self.state
            && let Some(deadline) = state.surface_retry_after
        {
            if Instant::now() < deadline {
                if self.play.is_some() {
                    self.poll_play(events);
                }
                events.set_control_flow(ControlFlow::WaitUntil(deadline));
                return;
            }
            state.surface_retry_after = None;
            state.window.request_redraw();
        }
        // A command-line run must finish even if its window is occluded. The
        // same completion poll is harmless for the interactive state machine;
        // picture admission below remains exclusively PacketSlot-driven.
        if self.play.is_some() {
            self.poll_play(events);
        }
        if self.gpu_ahead_cutscene_sync && self.shell.cutscene_picture_owns_display() {
            let render = self
                .state
                .as_ref()
                .map(|state| state.painter.render_state());
            cutscene_view::stage_ahead(&mut self.shell.cutscenes, render);
        }
        let phase = self.cutscene_phase();
        let pacing_runtime = self.shell.cutscenes.runtime.is_some();
        if self.present_pacer.enabled
            && self.shell.cutscene_picture_owns_display()
            && pacing_runtime
        {
            // A contended copy-only status read is a retry signal. It must not
            // masquerade as a phase transition and purchase an unpaced paint.
            if phase.is_some() && phase != self.rendered_cutscene_phase {
                self.ui_redraw_pending = true;
            }
            if self.redraw_admission() != RedrawAdmission::Wait
                && let Some(state) = &self.state
            {
                state.window.request_redraw();
            }
            let now = Instant::now();
            let work_pending = self.cutscene_work_pending();
            let phase_polls = phase.is_none_or(|(_, phase)| {
                matches!(
                    phase,
                    PacingPhase::Preparing
                        | PacingPhase::Playing
                        | PacingPhase::Seeking
                        | PacingPhase::Buffering
                )
            });
            if self.play.is_some() || phase_polls || work_pending {
                events.set_control_flow(ControlFlow::WaitUntil(
                    now + AudioPresentPacer::POLL_INTERVAL,
                ));
                return;
            }
        }
        if self.play.is_some() {
            if let Some(state) = &self.state {
                state.window.request_redraw();
            }
            events.set_control_flow(ControlFlow::Poll);
            return;
        }
        if let Some(deadline) = self.next_repaint {
            if deadline <= Instant::now() {
                self.next_repaint = None;
                if let Some(state) = &self.state {
                    state.window.request_redraw();
                }
                events.set_control_flow(ControlFlow::Wait);
            } else {
                events.set_control_flow(ControlFlow::WaitUntil(deadline));
            }
        } else {
            events.set_control_flow(ControlFlow::Wait);
        }
    }
    fn exiting(&mut self, _: &ActiveEventLoop) {
        metrics::cadence_probe::flush();
        self.state.take();
    }
}

fn overlay_glyph_probe(
    source: &dyn lycoris_formats::source::AssetSource,
    tile: u32,
) -> Result<overlay_pass::GlyphProbe, Box<dyn std::error::Error>> {
    use lycoris_formats::font;
    const COLUMNS: u32 = 16;
    let build = lycoris_formats::build::identify(source)?.build;
    let loaded = font::Font::load(source, build, &font::Limits::default())?;
    let clut = loaded.clut().ok_or("font CLUT unavailable")?;
    let page = loaded
        .page(font::DIALOGUE_FONT_PAGE, 0)
        .ok_or("font page 1 half 0 is not attached in this build")?;
    let count = page.tile_count();
    if tile as usize >= count {
        return Err(format!("overlay_glyph_absent: tile {tile} of {count}").into());
    }
    let rows = u32::try_from(count.div_ceil(COLUMNS as usize))?;
    let atlas = lycoris_render::overlay::font_page_atlas(
        page,
        clut,
        font::DIALOGUE_BANK,
        0,
        count,
        COLUMNS,
        lycoris_render::overlay::TextureKey {
            id: 1,
            revision: u64::from(tile),
        },
    )?;
    let dimensions =
        font::dialogue_dimensions(build).ok_or("no authored dialogue dimensions for this build")?;
    let [width, height] = font::glyph_box(dimensions);
    let (width, height) = (i32::try_from(width)?, i32::try_from(height)?);
    println!(
        "Overlay glyph: page 1 half 0 tile {tile} of {count}, bank {}, box {width}x{height}, atlas {}x{} in {COLUMNS} columns, {} inked texels",
        font::DIALOGUE_BANK,
        atlas.dimensions[0],
        atlas.dimensions[1],
        page.inked_texels(tile as usize).unwrap_or(0),
    );
    Ok(overlay_pass::GlyphProbe {
        atlas,
        columns: COLUMNS,
        rows,
        tile,
        rect: lycoris_render::overlay::PlaneRect {
            x: -width / 2,
            y: -height / 2,
            width,
            height,
        },
        colour: lycoris_render::overlay::corner_word([128, 128, 128, 128]),
    })
}

/// Return the exact dynamic-DXC library requested for the DX12 compiler
/// discriminator. The production default remains wgpu's `Auto`; setting this
/// variable changes the compiler only and leaves every WGSL input untouched.
fn configured_dynamic_dxc_path() -> Result<Option<String>, Box<dyn std::error::Error>> {
    let Some(raw_path) = std::env::var_os("LYCORIS_DX12_DXC_PATH") else {
        return Ok(None);
    };
    let path = std::path::PathBuf::from(raw_path);
    if !path.is_file() {
        return Err(format!(
            "LYCORIS_DX12_DXC_PATH must name an existing dxcompiler.dll file: {}",
            path.display()
        )
        .into());
    }
    if !path
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("dxcompiler.dll"))
    {
        return Err(format!(
            "LYCORIS_DX12_DXC_PATH must name dxcompiler.dll, got {}",
            path.display()
        )
        .into());
    }
    let dxil = path
        .parent()
        .ok_or("LYCORIS_DX12_DXC_PATH has no parent directory")?
        .join("dxil.dll");
    if !dxil.is_file() {
        return Err(format!(
            "LYCORIS_DX12_DXC_PATH package is incomplete: missing sibling {}",
            dxil.display()
        )
        .into());
    }
    let path = path.canonicalize()?;
    Ok(Some(
        path.to_str()
            .ok_or("LYCORIS_DX12_DXC_PATH is not valid Unicode")?
            .to_owned(),
    ))
}

fn apply_dynamic_dxc_override(
    descriptor: &mut wgpu::InstanceDescriptor,
    dynamic_dxc_path: Option<&str>,
) {
    if let Some(path) = dynamic_dxc_path {
        descriptor.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::DynamicDxc {
            dxc_path: path.to_owned(),
        };
    }
}

/// Resolve an offscreen command's automatic policy before that command opens
/// assets or writes output. The command itself receives one concrete backend
/// and does not retry after side effects begin.
fn resolve_offscreen_backend(
    request: BackendRequest,
) -> Result<BackendSelection, Box<dyn std::error::Error>> {
    let (_, selection) = backend_selection::select(request, |backend| {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: backend.wgpu_backends(),
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
            .map_err(|error| error.to_string())?;
        let actual_backend = adapter.get_info().backend;
        if actual_backend != backend.wgpu_backend() {
            return Err(format!(
                "requested concrete {}, created {actual_backend:?}",
                backend.label()
            ));
        }
        let _ = pollster::block_on(adapter.request_device(&Default::default()))
            .map_err(|error| error.to_string())?;
        Ok::<(), String>(())
    })?;
    eprintln!("{}", selection.summary());
    Ok(selection)
}

/// Describe an exported capture: what produced it, from which source and model,
/// and every reduction from the standard capture configuration.
/// The reductions are derived from the view that was actually rendered, not
/// asserted, so a capture cannot claim more than the path delivered.
#[allow(clippy::too_many_arguments)]
fn capture_report(
    path: &std::path::Path,
    args: &Args,
    requested_backend: &str,
    adapter: &wgpu::Adapter,
    source: &dyn lycoris_formats::source::AssetSource,
    revision: &lycoris_formats::revision::SourceRevision,
    package: &[u8],
    geometry: &geometry_view::GeometryView,
    shadow_volumes: usize,
    shadow_casters_unselected: usize,
    camera: geometry_view::Camera,
) -> Result<lycoris_validation::capture::CaptureReport, Box<dyn std::error::Error>> {
    use lycoris_validation::capture;
    let png = std::fs::read(path)?;
    let info = adapter.get_info();
    let seconds = capture::now_unix_seconds()?;
    // The capture's reductions are exactly the shell's reduced-effects report
    // for the scene that was built, so the two can never disagree: one list,
    // derived from the pass, not two hand-maintained ones.
    let facts = geometry.scene_facts_with_shadows(
        effects_report::SceneKind::Model,
        args.model.clone().unwrap_or_default(),
        shadow_volumes,
        shadow_casters_unselected,
    );
    let graphics = effects_report::GraphicsFacts {
        requested_backend: requested_backend.to_owned(),
        actual_backend: format!("{:?}", info.backend),
        adapter: info.name.clone(),
        requested_samples: geometry.target.sample_count,
        obtained_samples: geometry.target.sample_count,
        surface_format: format!("{:?}", scene_pass::COLOUR_FORMAT),
        offscreen_size: [geometry.target.width, geometry.target.height],
    };
    let mut reduced_effects: Vec<String> = effects_report::report(&graphics, Some(&facts))
        .into_iter()
        .map(|entry| format!("{}: {}", entry.code, entry.summary))
        .collect();
    for reference in geometry.scene().unresolved_materials() {
        reduced_effects.push(format!("materials.unresolved: {}", reference.summary()));
    }
    Ok(capture::CaptureReport {
        schema: capture::CAPTURE_SCHEMA.to_owned(),
        backend: format!("{:?}", info.backend),
        adapter: info.name.clone(),
        driver: (!info.driver.is_empty())
            .then(|| format!("{} {}", info.driver, info.driver_info).trim().to_owned()),
        width: geometry.target.width,
        height: geometry.target.height,
        sample_count: geometry.target.sample_count,
        source: args
            .game_path
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_default(),
        source_revision_sha256: capture::provenance_sha256(revision)?,
        build: lycoris_formats::build::identify(source)?.build,
        model: args.model.clone().unwrap_or_default(),
        model_package_sha256: lycoris_core::sha256::Sha256::digest_hex(package),
        camera: capture::CaptureCamera {
            yaw: camera.yaw,
            pitch: camera.pitch,
            zoom: camera.zoom,
        },
        timestamp_unix_seconds: seconds,
        timestamp_utc: capture::rfc3339_utc(seconds),
        png_path: path.display().to_string(),
        png_bytes: png.len() as u64,
        png_sha256: lycoris_core::sha256::Sha256::digest_hex(&png),
        reduced_effects,
        notes: vec![
            format!(
                "Backend selection: requested {requested_backend}; created {:?} on {}.",
                info.backend, info.name
            ),
            "Scene pass: lycoris_render::scene::build_package's paint list submitted in engine bucket/depth order, with per-record blend equation, ZMSK depth masking, PRIM.TME and the VU1 two-sided flag selecting the pipeline.".to_owned(),
            format!(
                "Build switches: include_shadow={}, include_effects={}, backface={:?}, alpha_test={:?}, depth={:?}. include_effects stays on because dropping an all-blended mesh has no engine counterpart.",
                geometry.scene().options.include_shadow,
                geometry.scene().options.include_effects,
                geometry.scene().options.backface,
                geometry.scene().options.alpha_test,
                geometry.scene().options.depth,
            ),
            format!(
                "Scene: {} paint items, {} second passes, {} shadow-branch submissions retained and excluded, {} distinct pipelines, {} triangles rejected by the CPU near-plane stage, {} nodes hidden at spawn.",
                geometry.scene().stats.items,
                geometry.scene().stats.second_passes,
                geometry.scene().stats.shadow_items,
                geometry.scene().stats.distinct_pipelines,
                geometry.scene().rejected_triangles(),
                geometry.scene().stats.hidden_at_spawn,
            ),
            format!("Colour arithmetic is integer PS2 space throughout: Rgba8Unorm attachments, no sRGB transfer, vertex colour on the byte/128 scale with the RGBA-modifier quantisation and the per-vertex clamp applied on the CPU. Ordinary 3-D textures use the selected {} filter; engine-owned overlay and framebuffer passes retain their fixed samplers.", materials::TextureFilter::from(args.texture_filter).label()),
        ],
    })
}
fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    lycoris_session_assets::preparation_service::Config::configure(
        args.map_preload.as_deref(),
        args.map_preload_budget_mib,
    )?;
    // The minification mode is a process-wide presentation preference, so every
    // scene-building path reads one value. The GUI shell overrides it with the
    // persisted setting when it loads one; a command-line run keeps this.
    materials::TextureFiltering::from(args.texture_filtering).set_active();
    if let Some(path) = args.movie_audio_dump.clone() {
        // Armed before any workspace exists, so the very first block a movie
        // or the event lane submits is already inside the capture window.
        media_output::arm_audio_dump(
            path,
            args.movie_audio_dump_seconds,
            args.movie_audio_dump_skip_seconds,
            if args.movie_audio_dump_all {
                media_output::DumpRoute::Both
            } else {
                media_output::DumpRoute::Movie
            },
        )?;
    }
    if args.audio_device_list {
        // No window, no source, no device opened: just the endpoint names
        // `--audio-device` and the settings chooser take.
        let default = lycoris_audio::device::default_output_device_name();
        for name in lycoris_audio::device::output_device_names()? {
            if Some(&name) == default.as_ref() {
                println!("{name}  (system default)");
            } else {
                println!("{name}");
            }
        }
        return Ok(());
    }
    if let Some(extracted) = args.palette_morph_state.as_ref() {
        // A read of one EE memory image, with no window, no device and no
        // asset source: every address it walks is cited on
        // `console_compare::palette_morph_state`.
        let memory = extracted.join("eeMemory.bin");
        println!("{}", memory.display());
        for record in console_compare::palette_morph_state(&memory)? {
            println!("  {}", record.summary());
        }
        return Ok(());
    }
    if args.console_compare {
        let backend = resolve_offscreen_backend(args.backend)?;
        let requested_backend = backend.requested_report();
        // The console comparison path: one savestate, its own camera, the
        // game's own draw target and final blit, and the masked comparison
        // against the decoded console frame. No window is created.
        let request = console_compare::ConsoleCompareRequest {
            game_path: args.game_path.clone().ok_or("missing source")?,
            state: args
                .state
                .clone()
                .ok_or("--console-compare needs --state DIR")?,
            frame: args
                .frame
                .clone()
                .ok_or("--console-compare needs --frame PATH.png")?,
            mask: args
                .mask
                .clone()
                .ok_or("--console-compare needs --mask PATH.json")?,
            extra_mask: args.extra_mask.clone(),
            out: args
                .out
                .clone()
                .ok_or("--console-compare needs --out DIR")?,
            backends: backend.selected.wgpu_backends(),
            requested_backend,
            field: if args.copy_field == 0 {
                console_compare::CopyField::Zero
            } else {
                console_compare::CopyField::One
            },
            scene_options: args.scene_options(),
            background: lycoris_render::map_scene::BackgroundColour {
                rgb: [
                    *args.map_background.first().ok_or("missing background R")?,
                    *args.map_background.get(1).ok_or("missing background G")?,
                    *args.map_background.get(2).ok_or("missing background B")?,
                ],
            },
            excluded: lycoris_validation::console::ExcludedContentOptions::default(),
            // On unless the caller asked for the map alone. `--live-actors` is
            // accepted so a command can say so explicitly.
            live_actors: !args.no_live_actors,
        };
        return console_compare::run(&request);
    }
    if let Some(map) = args.map {
        let backend = resolve_offscreen_backend(args.backend)?;
        let requested_backend = backend.requested_report();
        // The map capture path: one archive, one named camera preset, the
        // offscreen colour pass and a capture report. No window is created.
        let request = map_view::CaptureRequest {
            game_path: args.game_path.clone().ok_or("missing source")?,
            map,
            preset: map_view::CameraPreset::parse(&args.map_camera)?,
            output: args
                .map_output
                .clone()
                .ok_or("--map needs --map-output PATH.png")?,
            backends: backend.selected.wgpu_backends(),
            requested_backend,
            // Keep the standard capture size and sample count so comparison
            // images share the same rendering configuration.
            target: geometry_view::CaptureTarget::default(),
            controls: map_view::EnvironmentControls {
                day_frame: args.map_day_frame,
                background: lycoris_render::map_scene::BackgroundColour {
                    rgb: [
                        *args.map_background.first().ok_or("missing background R")?,
                        *args.map_background.get(1).ok_or("missing background G")?,
                        *args.map_background.get(2).ok_or("missing background B")?,
                    ],
                },
                display: match args.map_aspect {
                    OverlayAspect::FourThree => lycoris_render::view::DisplayMode::FourThree,
                    OverlayAspect::SixteenNine => lycoris_render::view::DisplayMode::SixteenNine,
                },
                ..map_view::EnvironmentControls::default()
            },
            console_frames: args.console_frames.clone().unwrap_or_default(),
            orbit: geometry_view::Camera {
                yaw: *args.map_orbit.first().ok_or("missing camera yaw")?,
                pitch: *args.map_orbit.get(1).ok_or("missing camera pitch")?,
                zoom: *args.map_orbit.get(2).ok_or("missing camera zoom")?,
            },
            scene_options: args.scene_options(),
            ticks: args.map_ticks,
            ambient: match &args.map_ambient {
                None => None,
                Some(values) => Some([
                    *values.first().ok_or("missing ambient R")?,
                    *values.get(1).ok_or("missing ambient G")?,
                    *values.get(2).ok_or("missing ambient B")?,
                    1.0,
                ]),
            },
        };
        return map_view::capture(&request);
    }
    if args.model_list_clips {
        use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
        let source = open_source(
            args.game_path.as_ref().ok_or("missing source")?,
            DEFAULT_READ_LIMIT,
        )?;
        let address = args.model.as_ref().ok_or("missing model")?;
        let disk: u32 = address
            .split('#')
            .next()
            .and_then(|text| text.parse().ok())
            .ok_or("--model address carries no disk file number")?;
        let entity = lycoris_formats::datacenter::entity_for_disk(lycoris_core::DiskIndex(disk))
            .ok_or("--model disk file is outside every entity file lookup band")?;
        if let Some(clip_address) = &args.model_clip {
            let mut vfs =
                lycoris_formats::vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
            let package = vfs.read(&address.parse()?)?;
            let clip = vfs.read(&clip_address.parse()?)?;
            let boundary = model_view::loop_boundary(&package, &clip, 0.0)?;
            println!("{clip_address}: {}", boundary.summary());
            if let Some(next_address) = &args.model_clip_next {
                let next = vfs.read(&next_address.parse()?)?;
                let pair = model_view::pair_boundary(&package, &clip, &next)?;
                println!("{clip_address} -> {next_address}: {}", pair.summary());
            }
            return Ok(());
        }
        let clips = model_view::enumerate_clips(source.as_ref(), disk, entity)?;
        println!("{} clips for entity {entity} (disk {disk})", clips.len());
        for clip in &clips {
            println!(
                "{:<52} {:<18} {:7.1} frames  {:3} tracks {:4} channels{}{}{}",
                clip.name,
                clip.address,
                clip.duration,
                clip.tracks,
                clip.channels,
                clip.request
                    .map(|(request, name)| format!("  reached by request {request} \"{name}\""))
                    .unwrap_or_default(),
                if clip.channels_wrap { "  wraps" } else { "" },
                if clip.travels { "  travels" } else { "" },
            );
        }
        return Ok(());
    }
    if args.geometry_gpu_check {
        let backend = resolve_offscreen_backend(args.backend)?;
        let requested_backend = backend.requested_report();
        let dynamic_dxc_path = configured_dynamic_dxc_path()?;
        use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
        let source = open_source(
            args.game_path.as_ref().ok_or("missing source")?,
            DEFAULT_READ_LIMIT,
        )?;
        let revision = source.revision()?;
        let data = lycoris_formats::vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize)
            .read(&args.model.as_ref().ok_or("missing model")?.parse()?)?;
        source.validate_revision(&revision)?;
        let mut instance_descriptor = wgpu::InstanceDescriptor {
            backends: backend.selected.wgpu_backends(),
            flags: if std::env::var_os("LYCORIS_DISCARD_HAL_LABELS").is_some() {
                wgpu::InstanceFlags::default() | wgpu::InstanceFlags::DISCARD_HAL_LABELS
            } else {
                wgpu::InstanceFlags::default()
            },
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        };
        apply_dynamic_dxc_override(&mut instance_descriptor, dynamic_dxc_path.as_deref());
        let compiler_policy = format!(
            "{:?}",
            instance_descriptor.backend_options.dx12.shader_compiler
        );
        let instance = wgpu::Instance::new(instance_descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
        if adapter.get_info().backend != backend.selected.wgpu_backend() {
            return Err(format!(
                "geometry GPU check requested concrete {}, created {:?}",
                backend.selected.label(),
                adapter.get_info().backend
            )
            .into());
        }
        if adapter.get_info().backend == wgpu::Backend::Dx12
            && let Some(path) = &dynamic_dxc_path
        {
            eprintln!(
                "DX12 shader compiler: dynamic DXC from {path} (LYCORIS_DX12_DXC_PATH); WGSL inputs and pipeline state are unchanged."
            );
        }
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let _ordered_alpha_admission = scene_pass::ordered_alpha_admission::qualify(
            &adapter,
            &device,
            &queue,
            compiler_policy,
        );
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        shadow_gpu::check_counter(&device, &queue)?;
        shadow_stencil::check(&device, &queue)?;
        // Measure the scene shader against the integer GS rule before any model
        // is loaded, so a documented deviation is a number and not a claim.
        for case in scene_pass::check_colour_arithmetic(&device, &queue)? {
            println!(
                "Colour arithmetic {}: GS {:?}, pass {:?}, deviation {}{}",
                case.name,
                case.expected,
                case.observed,
                case.deviation(),
                if case.exact {
                    " (must be exact)"
                } else {
                    " (documented float deviation)"
                }
            );
            if case.exact && case.deviation() != 0 {
                return Err(format!(
                    "colour_arithmetic_mismatch: {} must reproduce the integer GS result exactly",
                    case.name
                )
                .into());
            }
        }
        // The overlay shader measured the same way, on its own pipelines: the
        // 2-D pass has its own blend state and its own sample count, so the
        // scene's numbers do not stand in for it.
        if args.overlay_check {
            for case in overlay_pass::check_overlay_arithmetic(&device, &queue)? {
                println!(
                    "Overlay arithmetic {}: GS {:?}, pass {:?}, deviation {}{}",
                    case.name,
                    case.expected,
                    case.observed,
                    case.deviation(),
                    if case.exact {
                        " (must be exact)"
                    } else {
                        " (documented float deviation)"
                    }
                );
                if case.exact && case.deviation() != 0 {
                    return Err(format!(
                        "overlay_arithmetic_mismatch: {} must reproduce the integer GS result exactly",
                        case.name
                    )
                    .into());
                }
            }
            // Verify texture lifetime behavior on the wgpu overlay path.
            let lifetime = overlay_pass::check_overlay_textures(&device, &queue)?;
            for case in &lifetime {
                println!(
                    "Overlay textures {}: {:?} — {}",
                    case.name, case.stats, case.statement
                );
            }
            let expect = |name: &str| -> Result<overlay_pass::TextureStats, String> {
                lifetime
                    .iter()
                    .find(|case| case.name == name)
                    .map(|case| case.stats)
                    .ok_or_else(|| format!("overlay lifetime case {name} did not run"))
            };
            let first = expect("first-publication")?;
            let retain = expect("retain")?;
            let recycle = expect("recycle-without-overwriting-a-retained-layer")?;
            let drop = expect("drop")?;
            let resize = expect("resize")?;
            let failed = expect("failed-upload")?;
            if (first.allocations, first.uploads, first.live) != (2, 2, 2) {
                return Err(format!("overlay_lifetime_first: {first:?}").into());
            }
            if retain.uploads != first.uploads || retain.live != 2 {
                return Err(format!("overlay_lifetime_retain: {retain:?}").into());
            }
            if recycle.allocations != first.allocations
                || recycle.recycles != 1
                || recycle.uploads != retain.uploads + 1
                || recycle.drops != retain.drops
            {
                return Err(format!("overlay_lifetime_recycle: {recycle:?}").into());
            }
            if drop.live != 1 || drop.drops != recycle.drops + 1 {
                return Err(format!("overlay_lifetime_drop: {drop:?}").into());
            }
            if resize.live != 1
                || resize.allocations != recycle.allocations + 1
                || resize.drops != drop.drops + 1
            {
                return Err(format!("overlay_lifetime_resize: {resize:?}").into());
            }
            if failed.live != 0 || failed.live_bytes != 0 {
                return Err(format!("overlay_lifetime_failed_upload: {failed:?}").into());
            }
        }
        let model_position = args
            .model_position
            .as_ref()
            .map_or([0.; 3], |v| [v[0], v[1], v[2]]);
        let target = geometry_view::CaptureTarget {
            width: *args.capture_size.first().ok_or("missing capture width")?,
            height: *args.capture_size.get(1).ok_or("missing capture height")?,
            sample_count: args.capture_msaa,
        };
        target.validate()?;
        // The adapter must actually support the requested count on both attachment
        // formats. Falling back to a lower count would produce a picture that
        // looks like the gate configuration and is not one.
        for format in [
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureFormat::Depth24PlusStencil8,
        ] {
            let supported = adapter
                .get_texture_format_features(format)
                .flags
                .sample_count_supported(target.sample_count);
            if !supported {
                return Err(format!(
                    "capture_sample_count_unsupported: {} does not support {}x MSAA on {format:?}; the requested sample count cannot be used",
                    adapter.get_info().name,
                    target.sample_count
                )
                .into());
            }
        }
        // The exported frame's orbit. Every check below runs against it, so a
        // requested camera is measured rather than only exported.
        let capture_camera = geometry_view::Camera {
            yaw: *args.capture_camera.first().ok_or("missing camera yaw")?,
            pitch: *args.capture_camera.get(1).ok_or("missing camera pitch")?,
            zoom: *args.capture_camera.get(2).ok_or("missing camera zoom")?,
        };
        // The light manager this scene is shaded against, named explicitly.
        // Nothing is inferred: a character package carries no lights, so the
        // address is a parameter with a documented default and the capture
        // report states which one produced the picture.
        let lighting_data = if args.no_lighting {
            None
        } else {
            let mut vfs =
                lycoris_formats::vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
            Some(vfs.read(&args.lighting_package.parse()?)?)
        };
        // `gpLightManager+0x310`, from engine state. The seed is the lighting
        // package's own FSS opcode-4 record; slots 2 and 4 of the same archive
        // supply the world-clock schedule and the animation that would rewrite
        // the seed every tick. `--ambient` overrides all of it and says so.
        let map_ambient = match &lighting_data {
            None => None,
            Some(bytes) => {
                let address: lycoris_formats::vfs::Address = args.lighting_package.parse()?;
                let mut vfs =
                    lycoris_formats::vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
                let mut sibling = |slot: usize| -> Option<Vec<u8>> {
                    sibling_slot(&address, slot).and_then(|address| vfs.read(&address).ok())
                };
                let scripts = sibling(lycoris_render::map_scene::SCRIPT_SLOT);
                let animation = sibling(4);
                let segments = lycoris_formats::chain::segments(bytes, 65536)?;
                let seed = lycoris_render::ambient::seed_from_package(&segments, 65536, 65536)?;
                let writer = lycoris_render::ambient::day_writer(
                    animation.as_deref(),
                    65536,
                    lycoris_formats::fas::Limits::default(),
                )?;
                let options = lycoris_render::map_scene::MapSceneOptions {
                    day_frame: args.day_frame,
                    ..Default::default()
                };
                let (schedules, unsupported) =
                    lycoris_render::map_scene::day_schedules(scripts.as_deref(), &options)?;
                for row in &unsupported {
                    println!("Ambient day clock: {} — {}", row.stage, row.reason);
                }

                let channel = lycoris_render::ambient::sample_day_channels(
                    animation.as_deref(),
                    65536,
                    lycoris_formats::fas::Limits::default(),
                    args.day_frame,
                )?;
                Some(lycoris_render::ambient::MapAmbient::resolve_with_channel(
                    seed,
                    writer,
                    &schedules,
                    args.day_frame,
                    channel,
                )?)
            }
        };
        let ambient_override = match &args.ambient {
            None => None,
            Some(values) => Some([
                *values.first().ok_or("missing ambient R")?,
                *values.get(1).ok_or("missing ambient G")?,
                *values.get(2).ok_or("missing ambient B")?,
                1.0,
            ]),
        };
        let lights = match &lighting_data {
            Some(bytes) => {
                let mut bindings = materials::LightBindings::from_packages_with_policy(
                    &args.lighting_package,
                    &[bytes],
                    args.scale_flags.policy(),
                )?;
                if let Some(bindings) = &mut bindings {
                    match (&map_ambient, ambient_override) {
                        (_, Some(value)) => {
                            bindings.ambient = value;
                            bindings.ambient_source =
                                lycoris_render::ambient::AmbientSource::Substituted;
                        }
                        (Some(map), None) => {
                            bindings.ambient =
                                map.selected(bindings.hemisphere.map(|_| map.manager_310));
                            bindings.ambient_source = map.source;
                        }
                        (None, None) => {}
                    }

                    let address: lycoris_formats::vfs::Address = args.lighting_package.parse()?;
                    let animation = {
                        let mut vfs = lycoris_formats::vfs::Vfs::new(
                            source.as_ref(),
                            DEFAULT_READ_LIMIT as usize,
                        );
                        sibling_slot(&address, 4).and_then(|address| vfs.read(&address).ok())
                    };
                    let names: Vec<&str> = bindings
                        .lights
                        .iter()
                        .filter_map(|light| light.name.as_deref())
                        .collect();
                    // `LYCORIS_LIGHT_RATE=off` measures the authored-seed column
                    // from the same build. A measurement switch, never a policy.
                    if std::env::var_os("LYCORIS_LIGHT_RATE")
                        .is_some_and(|value| value.to_string_lossy().eq_ignore_ascii_case("off"))
                    {
                        println!(
                            "Live light rate: disabled by LYCORIS_LIGHT_RATE=off; every light keeps create tree's authored light+0x22C"
                        );
                    } else {
                        let rates = lycoris_render::lighting::sample_live_light_rates(
                            animation.as_deref(),
                            65536,
                            lycoris_formats::fas::Limits::default(),
                            args.day_frame,
                            None,
                            &names,
                        )?;
                        for note in bindings.apply_live_light_rates(rates)? {
                            println!("{note}");
                        }
                    }
                }
                bindings
            }
            None => None,
        };
        if let Some(map) = &map_ambient {
            println!("Map ambient: {}", map.summary());
        }
        match &lights {
            Some(bindings) => println!("Lighting: {}", bindings.summary()),
            None => println!(
                "Lighting: no authored light state; every record keeps its stored vertex colour"
            ),
        }

        let map_addresses: Option<[String; 2]> = match (&args.map_scene, &args.volume_preview) {
            (Some(pair), _) => Some([
                pair.first().ok_or("missing map address")?.clone(),
                pair.get(1).ok_or("missing terrain address")?.clone(),
            ]),
            (None, Some(preview)) => Some([
                preview.first().ok_or("missing map address")?.clone(),
                preview.get(1).ok_or("missing terrain address")?.clone(),
            ]),
            (None, None) => None,
        };
        if args.map_receiver && map_addresses.is_none() {
            return Err(
                "--map-receiver needs the map and terrain addresses: pass --map-scene MAP TERRAIN \
                 or --volume-preview"
                    .into(),
            );
        }
        if args.shadow_plane == ShadowPlaneArg::VolumePreview && args.volume_preview.is_none() {
            return Err("--shadow-plane volume-preview requires --volume-preview".into());
        }
        let receiver_data = match (&map_addresses, args.map_receiver) {
            (Some(addresses), true) => {
                let mut vfs =
                    lycoris_formats::vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
                Some(vfs.read(&addresses[0].parse()?)?)
            }
            _ => None,
        };
        let mut packages = Vec::new();
        if let Some(bytes) = &receiver_data {
            packages.push(scene_pass::ScenePackage {
                model_camera_binding: None,
                renderer_constructor_flags_59d: None,
                filter_capture_mode: Some(lycoris_render::wave_filter::package_capture_mode(
                    bytes,
                )?),
                prepared_materials: None,
                label: map_addresses
                    .as_ref()
                    .map(|addresses| addresses[0].clone())
                    .unwrap_or_default(),
                bytes,
                position: [0.; 3],
                model_index: 0,
                receiver: true,
                // The inspection box is fitted to the receivers as well as the
                // model. Fitting it to the model alone frames the character
                // nicely and then clips almost every receiver out of the view
                // volume, which leaves the resolve nothing to fall on.
                focus: true,
                // `--model`'s receiver is read straight from the VFS, with no
                // map preparation and therefore no resolved script hides.
                hidden_nodes: &[],
                palette_morph: lycoris_formats::palette_morph::LiveParameters::default(),
                node_palette_morphs: &[],
                texture_modifiers: &[],
                static_texture_comparison: false,
                colour_rate: [1.0; 4],
                bustup: None,
            });
        }
        // `--model-clip` poses the package through the Models workspace's own
        // sampler before the capture, so a screenshot shows the animated model
        // the workspace draws rather than the file's stored pose.
        let clip_data = match &args.model_clip {
            Some(address) => {
                let mut vfs =
                    lycoris_formats::vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
                Some(vfs.read(&address.parse()?)?)
            }
            None => None,
        };
        // `--model-session` replaces that sampler with the engine's own
        // per-Run pipeline: the picture is then built from a published pose,
        // exactly as a cutscene picture is.
        let mut node_palette_morphs = Vec::new();
        let mut texture_modifiers = Vec::new();
        let posed = if args.model_session {
            let address = args.model.as_ref().ok_or("missing model")?;
            let disk: u32 = address
                .split('#')
                .next()
                .and_then(|text| text.parse().ok())
                .ok_or("--model address carries no disk file number")?;
            let entity =
                lycoris_formats::datacenter::entity_for_disk(lycoris_core::DiskIndex(disk))
                    .ok_or("--model disk file is outside every entity file lookup band")?;
            let clip = args
                .model_clip
                .as_ref()
                .map(|address| model_view::ClipReference::parse(address))
                .transpose()?;
            let mut request = model_view::SessionCaptureRequest::new(
                entity,
                address.clone(),
                clip,
                args.model_session_runs,
            );
            request.dynamics = !args.model_no_dynamics;
            let palette_asked = args.model_palette_node.is_some()
                || args.model_palette_index.is_some()
                || args.model_palette_to.is_some()
                || args.model_palette_from.is_some();
            if palette_asked {
                request.palette = Some(model_view::PaletteCaptureRequest {
                    node: args
                        .model_palette_node
                        .ok_or("missing --model-palette-node")?,
                    index: args
                        .model_palette_index
                        .ok_or("missing --model-palette-index")?,
                    duration: args.model_palette_duration,
                    from: args.model_palette_from,
                    to: args.model_palette_to.ok_or("missing --model-palette-to")?,
                });
            }
            request.sub_clip = match &args.model_sub_clip {
                Some(address) => Some(model_view::ClipReference::parse(address)?),
                None => None,
            };
            request.face = args.model_face;
            request.blink = args.model_blink;
            request.mouth = match &args.model_mouth {
                Some(values) => Some((
                    *values.first().ok_or("missing mouth kind")?,
                    *values.get(1).ok_or("missing mouth parameter")?,
                )),
                None => None,
            };
            request.look_target = match &args.model_look {
                Some(values) => Some([
                    *values.first().ok_or("missing look x")?,
                    *values.get(1).ok_or("missing look y")?,
                    *values.get(2).ok_or("missing look z")?,
                ]),
                None => None,
            };
            let mut capture = model_view::session_pose_package(
                args.game_path.as_ref().ok_or("missing source")?,
                &data,
                &request,
            )?;
            if let Some(node_index) = args.model_authored_colour_node {
                let segments = lycoris_formats::chain::segments(&data, 65536)?;
                let tree_segment = segments
                    .iter()
                    .find(|segment| {
                        segment.offset == capture.tree_offset && segment.magic == *b"FSS\0"
                    })
                    .ok_or("selected model capture FSS tree vanished")?;
                let tree = lycoris_formats::ssf::parse(tree_segment, 65536, 65536)?;
                let node = tree
                    .nodes
                    .get(node_index)
                    .ok_or("authored-colour node outside selected FSS tree")?;
                if !matches!(node.category(), 0 | 2) || !matches!(node.node_type(), 1 | 8) {
                    return Err("authored-colour node is not a selected mesh renderer".into());
                }
                let live = capture.pose.node(node_index).colour_rate;
                capture.pose.set_node_colour_rate(
                    capture.tree_offset,
                    tree.nodes.len(),
                    node_index,
                    [1.0; 4],
                )?;
                println!(
                    "Model session authored-colour diagnostic: FSS offset {} mesh node {} renderer+0x570 {:?} -> constructor [1; 4]; World/pose/transforms unchanged",
                    capture.tree_offset, node_index, live,
                );
            }
            println!("{}", capture.summary);
            println!(
                "Model session palette: {} exact live SPF/FPS record(s)",
                capture.node_palette_morphs.len()
            );
            for row in &capture.node_palette_morphs {
                println!(
                    "  mesh FSS offset {} node {}, FPS offset {} record {} slot {} id {} value {:.6}",
                    row.mesh.tree_offset,
                    row.mesh.node,
                    row.segment_offset,
                    row.record_offset,
                    row.slot,
                    row.id,
                    row.value
                );
            }
            if args.model_static_palette {
                let retained = capture.node_palette_morphs.len();
                let sampled = capture.pose.palette_writes().len();
                capture.pose.clear_palette_writes_for_inspection();
                capture.node_palette_morphs.clear();
                capture.texture_modifiers.retain(|row| {
                    !matches!(
                        row.value,
                        lycoris_engine::animation_texture_modifier::TextureModifierValue::Palette { .. }
                    )
                });
                println!(
                    "Model session static-palette diagnostic: {retained} retained SPF/FPS records and {sampled} direct SAF palette writes excluded after World sampling; pose/camera unchanged"
                );
            }
            node_palette_morphs = capture.node_palette_morphs;
            texture_modifiers = capture.texture_modifiers;
            for row in texture_modifiers
                .iter()
                .filter(|row| row.value != row.initial)
            {
                println!(
                    "Model session texture: mesh FSS offset {} node {}, FPS offset {} record {} slot {} id {} {:?} -> {:?}",
                    row.mesh.tree_offset,
                    row.mesh.node,
                    row.segment_offset,
                    row.record_offset,
                    row.slot,
                    row.id,
                    row.initial,
                    row.value,
                );
            }
            if args.model_static_texture {
                println!(
                    "Model session authored-texture diagnostic: retained SPF/FPS rows and legacy sampled texture writes excluded from material resolution; World/pose unchanged"
                );
            }
            Some((capture.pose, capture.tree_offset))
        } else {
            match &clip_data {
                Some(clip) => Some(model_view::pose_package(
                    &data,
                    clip,
                    args.model_frame,
                    !args.model_root_travel,
                )?),
                None => None,
            }
        };
        if let Some(clip) = &clip_data {
            let boundary = model_view::loop_boundary(&data, clip, 0.0)?;
            println!(
                "Model clip {}: {}",
                args.model_clip.clone().unwrap_or_default(),
                boundary.summary()
            );
            if let Some((pose, tree)) = posed.as_ref().filter(|_| !args.model_session) {
                println!(
                    "Model pose: FSS tree offset {tree}, frame {}, {} tracks bound ({} unbound),                      {} channels refused, {} morph writes, {} texture writes, root motion {}",
                    args.model_frame,
                    pose.bindings().len(),
                    pose.unbound_tracks(),
                    pose.refusals(),
                    pose.morph_writes().len(),
                    pose.texture_writes().len(),
                    if args.model_root_travel {
                        "shown (the checker's own behaviour)"
                    } else {
                        "cancelled (ChangeAnimation_sub's MoveBox retarget, 0x002A3374)"
                    },
                );
            }
        }
        let model_hidden: Vec<(usize, u32)> =
            args.model_hide.iter().map(|node| (0usize, *node)).collect();
        packages.push(scene_pass::ScenePackage {
            model_camera_binding: None,
            renderer_constructor_flags_59d: None,
            filter_capture_mode: None,
            prepared_materials: None,
            label: args.model.clone().unwrap_or_default(),
            bytes: &data,
            position: model_position,
            model_index: u32::from(receiver_data.is_some()),
            receiver: false,
            focus: true,
            // A character package has no slot-2 entry script; `--model-hide`
            // is the Models workspace's own node toggle.
            hidden_nodes: &model_hidden,

            palette_morph: lycoris_formats::palette_morph::LiveParameters::default(),
            node_palette_morphs: &node_palette_morphs,
            texture_modifiers: if args.model_static_texture {
                &[]
            } else {
                &texture_modifiers
            },
            static_texture_comparison: args.model_static_texture,
            colour_rate: [1.0; 4],
            bustup: None,
        });
        let live: Vec<Option<scene_pass::LivePlacement<'_>>> = match &posed {
            Some((pose, _)) => {
                let mut rows: Vec<Option<scene_pass::LivePlacement<'_>>> =
                    (0..packages.len().saturating_sub(1))
                        .map(|_| None)
                        .collect();
                rows.push(Some(scene_pass::LivePlacement {
                    root: model_view::ModelTransform {
                        position: model_position,
                        rotation: [0.0; 3],
                    }
                    .root()?,
                    pose,
                    page: 1,
                    colour_page: 0,
                    node_colour_rates: &[],
                    shadow_colour_rate: [1.0; 4],
                }));
                rows
            }
            None => Vec::new(),
        };
        let geometry = geometry_view::GeometryView::new_with_live_scene_owned(
            &_ordered_alpha_admission,
            &packages,
            &live,
            target,
            args.scene_options(),
            lights.as_ref(),
        )?;
        println!(
            "Scale flags: --scale-flags {:?}; {} of {} package(s) set scene asset handler+0x9E and composed with authored scale flags, the rest with set standard parameter's ori 0x1C0",
            args.scale_flags,
            geometry.scene().stats.authored_scale_flag_packages,
            packages.len(),
        );
        println!(
            "Lighting stage: {} objects assembled a LIGHTSTATE with {} accepted rows in total; {} submissions shaded, {} of all submissions met both the FPS +0x4E gate and active q8.y for the Lambert path, {} kept their stored colour",
            geometry.scene().stats.shaded_objects,
            geometry.scene().stats.light_rows,
            geometry.scene().stats.shaded_records,
            geometry.scene().stats.lit_records,
            geometry.scene().stats.unshaded_records,
        );
        println!(
            "Scene pass: {} paint items in engine paint order, {} depth-writing, {} second passes, {} shadow-branch submissions excluded from the colour pass ({} triangles), {} distinct pipelines, {} inheriting records ({} with unknown ZMSK), {} single-sided records, {} hidden at spawn",
            geometry.scene().stats.items,
            geometry.scene().stats.depth_writing,
            geometry.scene().stats.second_passes,
            geometry.excluded_shadow_draws(),
            geometry.retained_shadow_triangles(),
            geometry.scene().stats.distinct_pipelines,
            geometry.scene().stats.inherited_state,
            geometry.scene().stats.unknown_zmsk,
            geometry.scene().stats.single_sided,
            geometry.scene().stats.hidden_at_spawn,
        );
        println!(
            "Near-plane stage: EngineFrustum with no screen scales (orthographic inspection camera), {} whole triangles rejected",
            geometry.scene().rejected_triangles()
        );
        println!(
            "Scene bounds: whole scene {:?}, receivers {:?}, camera fitted to {:?} extent {}",
            geometry.scene().scene_box,
            geometry.scene().receiver_box,
            geometry.scene().center(),
            geometry.scene().extent(),
        );
        {
            let (resolve_at, submissions) = geometry.scene().resolve_point();
            println!(
                "Shadow resolve point: {resolve_at:?} of {submissions} submissions, receiver model indices {:?}, buckets {:?}",
                geometry.scene().receivers,
                geometry.scene().bucket_counts(),
            );
        }
        if let Err(error) = geometry.check_shadow(&device, &queue) {
            if let Some(path) = &args.render_output {
                // Keep a viewable diagnostic without converting a failed
                // shadow contract into a successful capture/gate result.
                let diagnostic = path.with_extension("shadow-check-failed.png");
                geometry.render(&device, &queue, capture_camera)?;
                geometry.export_png(&device, &queue, &diagnostic)?;
                eprintln!("Failed-check diagnostic image: {}", diagnostic.display());
            }
            return Err(error);
        }
        println!(
            "Material inspection: {} decoded assets, {} unresolved; first-slot RGB only",
            geometry.decoded_assets, geometry.unresolved_assets
        );
        geometry.render(&device, &queue, capture_camera)?;
        let covered = geometry.check_pixels(&device, &queue)?;
        let initial_pixels = geometry.read_pixels(&device, &queue)?;
        // Distinguish a base-render/readback instability from state left by
        // changing the camera. Both comparisons retain exact byte equality.
        geometry.render(&device, &queue, capture_camera)?;
        let repeated_pixels = geometry.read_pixels(&device, &queue)?;
        if repeated_pixels != initial_pixels {
            if let Some(path) = &args.render_output {
                let diagnostic = path.with_extension("repeat-check-failed.png");
                geometry.export_png(&device, &queue, &diagnostic)?;
                eprintln!("Failed-check diagnostic image: {}", diagnostic.display());
            }
            return Err(format!(
                "same-camera repeat changed rendered pixels: {}",
                geometry_view::pixel_diff_summary(
                    &initial_pixels,
                    &repeated_pixels,
                    geometry.target.width
                )
            )
            .into());
        }
        println!("Same-camera repeat GPU check: exact");
        geometry.render(
            &device,
            &queue,
            geometry_view::Camera {
                zoom: capture_camera.zoom * 0.5,
                ..capture_camera
            },
        )?;
        let zoomed = geometry.check_pixels(&device, &queue)?;
        if zoomed >= covered {
            return Err("camera zoom did not reduce visible area".into());
        }
        geometry.render(
            &device,
            &queue,
            geometry_view::Camera {
                yaw: -45.0,
                pitch: 25.0,
                zoom: 1.0,
            },
        )?;
        let rotated = geometry.check_pixels(&device, &queue)?;
        geometry.render(&device, &queue, capture_camera)?;
        if geometry.check_pixels(&device, &queue)? != covered {
            return Err("camera reset changed coverage".into());
        }
        let reset_pixels = geometry.read_pixels(&device, &queue)?;
        if reset_pixels != initial_pixels {
            if let Some(path) = &args.render_output {
                let diagnostic = path.with_extension("camera-check-failed.png");
                geometry.export_png(&device, &queue, &diagnostic)?;
                eprintln!("Failed-check diagnostic image: {}", diagnostic.display());
            }
            return Err(format!(
                "camera reset changed rendered pixels: {}",
                geometry_view::pixel_diff_summary(
                    &initial_pixels,
                    &reset_pixels,
                    geometry.target.width
                )
            )
            .into());
        }
        println!(
            "Camera GPU check: zoom={zoomed}, orbit={rotated}, reset={covered}; uploaded geometry reused"
        );
        // Volume/resolve batches this run actually submitted for the shown
        // scene, and the retained casters that selected no light. Both reach
        // the reduced-effects report, so a capture can never claim a shadow
        // pass it did not run.
        let mut scene_shadow_volumes = 0usize;
        let mut scene_shadow_unselected = geometry.scene().shadows.len();
        // The map's own slot-3 and slot-5 bytes: the shadow receiver, the
        // static preview's inputs and the scene height interface all read them.
        let map_terrain_data = match &map_addresses {
            None => None,
            Some(addresses) => {
                let mut vfs =
                    lycoris_formats::vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
                let map = match &receiver_data {
                    Some(bytes) => bytes.clone(),
                    None => vfs.read(&addresses[0].parse()?)?,
                };
                Some((map, vfs.read(&addresses[1].parse()?)?))
            }
        };
        // The optional static volume preview supplies a runtime plane and
        // draws its own packets before the scene pass runs.
        let mut preview_planes: Vec<(usize, [f32; 4])> = Vec::new();
        if let (Some(preview), Some((map_data, terrain_data))) =
            (&args.volume_preview, &map_terrain_data)
        {
            let draws = static_shadow_preview::prepare(
                &data,
                map_data,
                terrain_data,
                lycoris_assets::assembly::AttachmentSource {
                    tree_segment: preview[2].parse()?,
                    node: preview[3].parse()?,
                },
                model_position,
                args.shadow_camera.as_ref().map(|v| [v[0], v[1]]),
            )?;
            println!("Explicit model root position: {model_position:?}; map root unchanged");
            source.validate_revision(&revision)?;
            geometry.render_volume_draws(
                &device,
                &queue,
                capture_camera,
                &draws,
                lycoris_assets::shadow::CounterSetup {
                    destination_alpha_test: false,
                    prime_seven: true,
                },
            )?;
            let pixels = geometry.read_pixels(&device, &queue)?;
            let changed = initial_pixels
                .as_chunks::<4>()
                .0
                .iter()
                .zip(pixels.as_chunks::<4>().0)
                .filter(|(a, b)| a != b)
                .count();
            println!(
                "Real-data preparation to GPU: {} packets, {changed} changed pixels; static integration only",
                draws.len()
            );
            preview_planes
                .try_reserve_exact(draws.len())
                .map_err(std::io::Error::other)?;
            preview_planes.extend(draws.iter().map(|draw| {
                (
                    draw.geometry.projection.manager_light_index,
                    draw.geometry.projection.prepared.plane,
                )
            }));
        }
        // The scene's own casters, selected and rated through
        // `shadow::prepare_shadow_submissions` - truncate, then evaluate each
        // survivor once, keeping suppressed slots - and resolved at
        // `PaintList::shadow_resolve_index` with the receivers painted before it
        // and the casters after. The runtime plane comes from the map's own
        // height data unless the regression provider was asked for; no floor is
        // invented either way.
        if let (Some(bindings), Some((map_data, terrain_data))) =
            (lights.as_ref(), &map_terrain_data)
        {
            let map_segments = lycoris_formats::chain::segments(map_data, 65536)?;
            let landscape = lycoris_formats::rlf::parse(terrain_data, 255, 1_000_000)?;
            let mut terrain = match args.shadow_plane {
                ShadowPlaneArg::Terrain => Some(shadow_pass::MapTerrain::bind_with_policy(
                    &map_segments,
                    &landscape,
                    65536,
                    1_000_000,
                    args.scale_flags.policy(),
                )?),
                ShadowPlaneArg::VolumePreview => None,
            };
            // The plane source borrows the provider, so it lives only as long
            // as the preparation does; the height cache is read afterwards.
            let (plane_source, plan) = {
                let mut planes = match &mut terrain {
                    Some(terrain) => {
                        println!(
                            "Shadow plane source: map terrain, {} of {} RLF2 groups attached to a scene object",
                            terrain.attached, terrain.groups
                        );
                        shadow_pass::ScenePlaneSource::MapTerrain {
                            provider: terrain,
                            // No engine camera exists in this pass, so the
                            // sideways branch has no `+0x278` and is refused
                            // rather than given one. No inspected caster
                            // selects it.
                            sideways: None,
                        }
                    }
                    None => {
                        println!(
                            "Shadow plane source: volume preview, {} prepared planes keyed by manager light index",
                            preview_planes.len()
                        );
                        shadow_pass::ScenePlaneSource::VolumePreview(&preview_planes)
                    }
                };
                let plane_source = planes.name();
                let plan = shadow_pass::prepare_scene_shadows(
                    &geometry.scene().shadows,
                    bindings,
                    4,
                    1.0,
                    1_000_000,
                    lycoris_assets::shadow::ProgrammableColourRate::IDENTITY,
                    &mut planes,
                )?;
                (plane_source, plan)
            };
            if let Some(cache) = terrain.as_ref().and_then(shadow_pass::MapTerrain::cache) {
                println!(
                    "Background height cache after the last query: height {}, hit flags {:#06x}, normal payload {:#010x}, auxiliary vertex {:?}",
                    cache.height, cache.hit_flags, cache.normal_payload, cache.auxiliary_vertex
                );
            }
            for diagnostic in &plan.diagnostics {
                println!("Scene shadow: {diagnostic}");
            }
            for draw in &plan.draws {
                println!(
                    "Scene shadow volume: caster node {}, manager light {}, plane {:?}, rgb {:?}, alpha {}, {} volume vertices",
                    draw.caster_node,
                    draw.light_index,
                    draw.plane,
                    draw.rgb,
                    draw.alpha,
                    draw.vertices.len(),
                );
            }
            scene_shadow_volumes = geometry.render_scene_shadows(
                &device,
                &queue,
                capture_camera,
                &plan,
                lycoris_assets::shadow::CounterSetup {
                    destination_alpha_test: false,
                    prime_seven: true,
                },
            )?;
            scene_shadow_unselected = geometry.scene().shadows.len().saturating_sub(plan.selected);
            let pixels = geometry.read_pixels(&device, &queue)?;
            let changed = initial_pixels
                .as_chunks::<4>()
                .0
                .iter()
                .zip(pixels.as_chunks::<4>().0)
                .filter(|(a, b)| a != b)
                .count();
            println!(
                "Scene shadow pass ({plane_source} planes): {} retained casters, {} selected, {} prepared volumes, {} suppressed rows, {} preserved rows, {scene_shadow_volumes} batches at the resolve point, {changed} changed pixels; receivers {:?}",
                geometry.scene().shadows.len(),
                plan.selected,
                plan.draws.len(),
                plan.suppressed,
                plan.preserved,
                geometry.scene().receivers,
            );
        }

        let mut overlay_composited = None;
        if args.overlay_check {
            geometry.render(&device, &queue, capture_camera)?;
            let before = geometry.read_pixels(&device, &queue)?;
            let mut overlay = overlay_pass::OverlayPass::new(&device, &queue)?;
            let placement =
                overlay_pass::capture_placement(geometry.target, args.overlay_aspect.aspect())?;
            let glyph = match args.overlay_glyph {
                None => None,
                Some(tile) => Some(overlay_glyph_probe(source.as_ref(), tile)?),
            };
            let fade_rgb = &args.overlay_fade_rgb;
            let fade = lycoris_render::overlay::corner_word([
                *fade_rgb.first().ok_or("missing fade R")?,
                *fade_rgb.get(1).ok_or("missing fade G")?,
                *fade_rgb.get(2).ok_or("missing fade B")?,
                args.overlay_fade_alpha,
            ]);
            let composition = overlay_pass::OverlayComposition::probe(
                placement,
                Some(lycoris_render::overlay::corner_word([0, 0, 0, 128])),
                glyph,
                Some([fade; 4]),
            )?;
            for item in &composition.items {
                println!(
                    "Overlay item: {} priority {} sequence {} {:?} {} {}",
                    item.kind.name(),
                    item.priority,
                    item.sequence,
                    item.blend,
                    if item.textured() {
                        "textured"
                    } else {
                        "untextured"
                    },
                    item.note.unwrap_or("-")
                );
            }
            let frame = geometry.composite_overlay(
                &device,
                &queue,
                &mut overlay,
                &composition.placement,
                &composition.items,
                &composition.images,
            )?;
            let after = geometry.read_pixels(&device, &queue)?;
            let verification = overlay_pass::verify_composition(
                &before,
                &after,
                [geometry.target.width, geometry.target.height],
                &composition,
            )?;
            println!(
                "Overlay pass: {} items, {} drawn, {} clipped, {} noted; textures {:?}",
                frame.items, frame.drawn, frame.clipped, frame.noted, frame.textures
            );
            println!(
                "Overlay placement: canvas {:?}, frame {:?}, plane {:?}; bar pixels {}, glyph pixels {}, fade pixels {}",
                composition.placement.canvas,
                composition.placement.frame,
                composition.placement.plane,
                verification.covered_by_bars,
                verification.covered_by_glyph,
                verification.covered_by_fade,
            );
            println!(
                "Overlay integer check: {} of {} pixels exact against the GS rule, {} off by one LSB, {} off by more, max deviation {}, {} untouched by the overlay; worst {:?}",
                verification.exact,
                verification.compared,
                verification.deviating_by_one,
                verification.deviating_above_one,
                verification.max_deviation,
                verification.untouched,
                verification.worst,
            );
            println!(
                "Overlay integer check, untextured pixels only: {} pixels, max deviation {}; worst {:?}",
                verification.untextured_pixels,
                verification.max_deviation_untextured,
                verification.worst_untextured,
            );
            // A pixel no textured item covers has no MODULATE in front of it,
            // so the whole chain is integer and must be exact. A textured pixel
            // may land one LSB high: the GS truncates `(A - B) * C >> 7` before
            // adding D where fixed-function blending rounds once at framebuffer
            // write. Anything above one LSB is unexplained.
            if verification.max_deviation_untextured != 0 {
                return Err(format!(
                    "overlay_integer_mismatch_untextured: an untextured pixel differs from the integer GS rule, worst {:?}",
                    verification.worst_untextured
                )
                .into());
            }
            if verification.deviating_above_one != 0 {
                return Err(format!(
                    "overlay_integer_mismatch: {} pixels differ from the integer GS rule by more than one LSB, worst {:?}",
                    verification.deviating_above_one, verification.worst
                )
                .into());
            }
            if verification.covered_by_fade == 0 {
                return Err("overlay_fade_not_placed: the fade quad covered no pixel".into());
            }
            // The presentation bars, checked straight off the image rather than
            // through the oracle: a bar is opaque (As = 128), so
            // `(Cs - Cd) * 128 >> 7 + Cd` is `Cs` on every channel, and every
            // pixel of the bar box must be exactly the bar colour. This answers
            // "the bars are exact" without an inference step.
            let mut bar_pixels = 0usize;
            for item in &composition.items {
                if item.kind != lycoris_render::overlay::OverlayKind::LetterboxBar {
                    continue;
                }
                let expected = lycoris_render::overlay::corner_channels(item.corners[0]);
                let Some([r0, r1, c0, c1]) = item
                    .pixels(&composition.placement)
                    .span(geometry.target.width, geometry.target.height)
                else {
                    continue;
                };
                for y in r0..r1 {
                    for x in c0..c1 {
                        let at = (y as usize * geometry.target.width as usize + x as usize) * 4;
                        let observed = after.get(at..at + 3).ok_or("overlay readback is short")?;
                        if observed != &expected[..3] {
                            return Err(format!(
                                "overlay_letterbox_inexact: pixel [{x}, {y}] is {observed:?}, not {:?}",
                                &expected[..3]
                            )
                            .into());
                        }
                        bar_pixels += 1;
                    }
                }
            }
            println!(
                "Overlay letterbox: {bar_pixels} bar pixels are exactly the bar colour; frame box x {}..{}",
                composition.placement.frame.x,
                composition.placement.frame.x + composition.placement.frame.width,
            );
            overlay_composited = Some((frame, verification));
        }
        device.poll(wgpu::PollType::wait_indefinitely())?;
        if let Some(error) = pollster::block_on(validation.pop()) {
            return Err(error.into());
        }
        if let Some(path) = &args.render_output {
            geometry.export_png(&device, &queue, path)?;
            let mut report = capture_report(
                path,
                &args,
                &requested_backend,
                &adapter,
                source.as_ref(),
                &revision,
                &data,
                &geometry,
                scene_shadow_volumes,
                scene_shadow_unselected,
                capture_camera,
            )?;
            // An overlay in the picture is a departure from the scene, not an
            // improvement to it: these items are the probe's, not an engine 2-D
            // group's, so the capture says so before anyone compares this PNG
            // to anything.
            if let Some((frame, verification)) = &overlay_composited {
                report.reduced_effects.extend([
                    format!(
                        "overlay.probe-items: {} probe overlay items composited over the resolved frame ({} drawn, {} clipped, {} carrying an unresolved note); no engine 2-D group, no message scheduling and no text layout produced them",
                        frame.items, frame.drawn, frame.clipped, frame.noted
                    ),
                    "overlay.gouraud-corner-interpolation: a non-flat quad's corner colours are interpolated in float; the GS fixed-point gouraud DDA is not transcribed".to_owned(),
                    "overlay.presentation-bars: the letterbox is viewer presentation policy; the console's is letterbox's geometry, not a 2-D quad".to_owned(),
                ]);
                report.notes.extend([
                    format!(
                        "Overlay pass: composited over the RESOLVED colour target, not the MSAA attachment — the console's 2-D group is not multisampled (the fade's PRIM 0x24C clears AA1). Textures: {:?}.",
                        frame.textures
                    ),
                    format!(
                        "Overlay coverage, from the CPU placement rather than the image: {} presentation-bar pixels, {} glyph pixels, {} fade pixels; the overlay leaves {} of {} pixels exactly as the scene resolve wrote them.",
                        verification.covered_by_bars,
                        verification.covered_by_glyph,
                        verification.covered_by_fade,
                        verification.untouched,
                        verification.compared,
                    ),
                    format!(
                        "Overlay integer check: {} of {} pixels reproduce lycoris_render::overlay::composite exactly; {} are one LSB out and {} more than one; maximum deviation {}. Every one of the {} pixels no textured item covers is exact (max deviation {}). The blend model is straight alpha (ALPHA_2 = 0x44, Cv = (Cs - Cd) * As >> 7 + Cd); the submission is premultiplied so the equation pairs with a fixed-function ONE.",
                        verification.exact,
                        verification.compared,
                        verification.deviating_by_one,
                        verification.deviating_above_one,
                        verification.max_deviation,
                        verification.untextured_pixels,
                        verification.max_deviation_untextured
                    ),
                ]);
            }
            let report_path = path.with_extension("capture.json");
            report.save(&report_path)?;
            println!(
                "Capture report: {} ({} sha256 {})",
                report_path.display(),
                if report.gate_eligible() {
                    "gate-eligible"
                } else {
                    "not gate-eligible"
                },
                report.png_sha256
            );
        }
        println!(
            "Geometry GPU check: {} triangles, {covered} visible pixels, {}x{}, {}x MSAA, {:?}; no material/pose parity claim",
            geometry.triangles,
            target.width,
            target.height,
            target.sample_count,
            adapter.get_info().backend
        );
        return Ok(());
    }
    if let Some(spec) = args.play.clone() {
        if args.play_headless {
            return play_headless(&args, &spec);
        }
        // Windowed: the same two workers and the same presenter, with the GPU
        // submission stage actually running. The request is resolved here so a
        // malformed `--play` fails before a window is created.
        let (request, stem) = play_request(&args, &spec)?;
        let mut cycle_notes = Vec::new();
        if args.play_cycles != 0 {
            let (_, build, _) = playback::SessionSource::open(&request.game_path)?;
            cycle_notes =
                play_stop_cycles(&request, build, args.play_cycles, &audio_options(&args)?);
            for line in &cycle_notes {
                println!("{line}");
            }
        }
        let events = EventLoop::new()?;
        let ctx = Context::default();
        let mut app = Application {
            args,
            ctx,
            state: None,
            backend_selection: None,
            shell: shell::Shell::default(),
            next_repaint: None,
            frames: 0,
            failure: None,
            play: Some((request, stem)),
            play_written: false,
            play_seek_requested: false,
            play_capture_armed: false,
            accuracy_pause_capture_queued: false,
            play_capture_frames: 0,
            play_at_limit: None,
            play_progress: u32::MAX,
            play_drain_started: None,
            play_notes: cycle_notes,
            play_gui_pending: false,
            play_movie_skip_sent: false,
            present_pacer: AudioPresentPacer::default(),
            ui_redraw_pending: true,
            rendered_cutscene_phase: None,
            painted_step_target: None,
            preacquire_cutscene_sync: false,
            gpu_ahead_cutscene_sync: false,
        };
        events.run_app(&mut app)?;
        if let Some(error) = app.failure {
            return Err(error.into());
        }
        return Ok(());
    }
    let events = EventLoop::new()?;
    let ctx = Context::default();
    let mut app = Application {
        args,
        ctx,
        state: None,
        backend_selection: None,
        shell: shell::Shell::default(),
        next_repaint: None,
        frames: 0,
        failure: None,
        play: None,
        play_written: false,
        play_seek_requested: false,
        play_capture_armed: false,
        accuracy_pause_capture_queued: false,
        play_capture_frames: 0,
        play_at_limit: None,
        play_progress: u32::MAX,
        play_drain_started: None,
        play_notes: Vec::new(),
        play_gui_pending: false,
        play_movie_skip_sent: false,
        present_pacer: AudioPresentPacer::default(),
        ui_redraw_pending: true,
        rendered_cutscene_phase: None,
        painted_step_target: None,
        preacquire_cutscene_sync: false,
        gpu_ahead_cutscene_sync: false,
    };
    events.run_app(&mut app)?;
    if let Some(error) = app.failure {
        return Err(error.into());
    }
    Ok(())
}
pub fn run_viewer() -> ExitCode {
    let result = run();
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

#[cfg(test)]
#[path = "../tests/unit/lib/report_tests.rs"]
mod report_tests;

mod game;
mod game_actions;
mod game_assets;
mod game_settings;

/// Run the standalone gameplay host.
pub fn run_game() -> ExitCode {
    game::run()
}

#[cfg(test)]
#[path = "../tests/unit/window_visual_verification.rs"]
mod window_visual_verification;

#[cfg(test)]
#[path = "../tests/unit/nonhuman_return_tests.rs"]
mod nonhuman_return_tests;

#[cfg(test)]
#[path = "../tests/unit/human_return_tests.rs"]
mod human_return_tests;

#[cfg(test)]
#[path = "../tests/unit/stair_movement_audio_tests.rs"]
mod stair_movement_audio_tests;

#[cfg(test)]
#[path = "../tests/unit/sewer_lighting_tests.rs"]
mod sewer_lighting_tests;

#[cfg(test)]
include!("../tests/unit/lib/helpers.rs");
