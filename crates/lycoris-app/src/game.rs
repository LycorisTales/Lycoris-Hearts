//! Separate game window; the viewer's workspaces and controls do not own this loop.
use crate::game_actions::{self, ApplicationAction};
use crate::game_settings::{ControllerDeviceView, ControllerProfile};
use crate::{
    audio_lane, config, cutscene_view, frame_surface,
    game_settings::{AspectRatio, GameSettings, GameSettingsEditor},
    media_output, movie_view,
    playback::{PlayRequest, PlaybackPhase, TransportCommand},
    presentation, source_picker,
};
use lycoris_engine::pad::InputContext;
#[path = "game_lycostate.rs"]
mod states;
use clap::Parser;
use egui_wgpu::{RendererOptions, WgpuConfiguration, WgpuSetupCreateNew};
use egui_winit::winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::PhysicalKey,
    window::{Fullscreen, Window, WindowId},
};
use lycoris_engine::{
    boot::{BootController, BootFeedback, BootRequest, BootState, TitleEndpoint},
    pad::Ps2PadState,
};
use lycoris_input_windows::{DeviceKind, InputManager};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    path::PathBuf,
    process::ExitCode,
    sync::{
        Arc,
        mpsc::{Receiver, TryRecvError},
    },
    time::{Duration, Instant},
};

#[derive(Parser)]
#[command(version, about = "Lycoris Tales — game")]
struct Args {
    /// Background map preparation. Defaults to on; use off to disable it.
    #[arg(long, value_parser = ["on", "off"])]
    map_preload: Option<String>,

    #[arg(long)]
    map_preload_budget_mib: Option<usize>,
    /// Restore a portable debug state; the Pause action resumes it (default F6).
    #[arg(long)]
    load_state: Option<PathBuf>,
    /// Verification: resume after the restored frame is presented.
    #[arg(long, hide = true, requires = "load_state")]
    resume_state: bool,
    /// Unattended debug capture at a completed field tick.
    #[arg(long, requires = "save_state_tick")]
    save_state: Option<PathBuf>,
    #[arg(long, requires = "save_state")]
    save_state_tick: Option<u64>,
    /// Verification: hold the native debug R1 input when title becomes active.
    #[arg(long, requires = "game_path")]
    smoke_field: bool,
    /// Verification: use the existing R2 debug-room title entry.
    #[arg(long, requires = "smoke_field")]
    smoke_field_r2: bool,
    /// Verification-only entry map; retains the executed R1/R2 profile.
    #[arg(long, requires = "smoke_field")]
    smoke_field_map: Option<u32>,
    /// Authored RLF2 stand for the verification entry map (default 1).
    #[arg(long, requires = "smoke_field_map")]
    smoke_field_stand: Option<u32>,
    /// Verification-only initial field clock, HH:MM (natural transition still runs).
    #[arg(long, value_parser = parse_field_clock, requires = "smoke_field")]
    smoke_field_clock: Option<u16>,
    /// Verification-only pad samples: tick:mask[:left-x:left-y], raw PS2 bytes.
    #[arg(long, value_delimiter = ',', value_parser = parse_field_pad, requires = "game_path")]
    field_pad: Vec<(u64, u16, [u8; 4])>,
    /// Verification transitions in executed native title ticks, with explicit releases.
    #[arg(long, value_delimiter=',', value_parser=parse_field_pad, requires="game_path", conflicts_with="smoke_field")]
    title_pad: Vec<(u64, u16, [u8; 4])>,
    /// Verification transitions in executed standalone Load-menu ticks.
    #[arg(long, value_delimiter=',', value_parser=parse_field_pad, requires="game_path", conflicts_with="continue_slot")]
    load_menu_pad: Vec<(u64, u16, [u8; 4])>,
    #[arg(long, value_delimiter=',', requires_all=["load_menu_capture_dir","capture_ticks"])]
    load_menu_capture_ticks: Vec<u64>,
    #[arg(long, requires = "load_menu_capture_ticks")]
    load_menu_capture_dir: Option<PathBuf>,
    /// Arm the main capture list only after ordinary field entry.
    #[arg(long, requires = "capture_ticks")]
    capture_field: bool,
    /// Verification: capture only the Nth field session (e.g. after Camp Load).
    #[arg(long, hide = true, requires = "capture_field", value_parser = clap::value_parser!(u32).range(1..))]
    capture_field_generation: Option<u32>,
    /// Arm main captures only after an actual Load Cancel returns to title.
    #[arg(long, requires="capture_ticks", conflicts_with_all=["capture_field", "smoke_field"])]
    capture_title_return: bool,

    #[arg(long)]
    game_path: Option<PathBuf>,
    /// Explicit display aspect; otherwise startup uses the modern16:9 default.
    #[arg(long, value_parser = ["4:3", "16:9"])]
    aspect_ratio: Option<String>,
    /// Explicit ordinary save slot to use when Continue is selected (0..99).
    #[arg(long)]
    continue_slot: Option<u8>,
    /// Base save directory; English and Japanese slots use eng and jpn subfolders.
    #[arg(long)]
    save_dir: Option<PathBuf>,
    /// Inspection capture of an ordinary save at a completed field tick.
    #[arg(long, requires_all = ["save_game_tick", "save_dir"])]
    save_game_slot: Option<u8>,
    #[arg(long, requires = "save_game_slot")]
    save_game_tick: Option<u64>,
    /// Explicitly replace an occupied ordinary save slot.
    #[arg(long, requires = "save_game_slot")]
    overwrite_save_game: bool,
    /// Explicit inspection mode: continue through known unsupported behavior.
    #[arg(long)]
    accuracy_preview: bool,
    #[arg(long)]
    smoke_frames: Option<u64>,
    #[arg(long, value_delimiter = ',', requires = "capture_dir")]
    capture_ticks: Vec<u64>,
    #[arg(long, requires = "capture_ticks")]
    capture_dir: Option<PathBuf>,
    /// Verification: render the settings UI on the first requested capture picture.
    #[arg(long, hide = true, requires = "capture_ticks")]
    capture_settings: bool,
    #[arg(long, hide = true, requires = "capture_settings", value_parser = ["overworld", "menus", "dialogue", "application", "debug"])]
    capture_settings_group: Option<String>,
    #[arg(long, requires = "game_path")]
    smoke_cycles: Option<u64>,
    /// Verification-only Cross hold, measured in executed title simulation ticks.
    #[arg(long, requires_all = ["cross_release_tick", "game_path"])]
    cross_tick: Option<u64>,
    #[arg(long, requires = "cross_tick")]
    cross_release_tick: Option<u64>,
}
fn parse_field_clock(value: &str) -> Result<u16, String> {
    let (hour, minute) = value
        .split_once(':')
        .ok_or_else(|| "field clock must be HH:MM".to_owned())?;
    let hour: u16 = hour
        .parse()
        .map_err(|_| "invalid field clock hour".to_owned())?;
    let minute: u16 = minute
        .parse()
        .map_err(|_| "invalid field clock minute".to_owned())?;
    if hour >= 24 || minute >= 60 {
        return Err("field clock must be 00:00 through 23:59".to_owned());
    }
    Ok(hour * 60 + minute)
}

fn parse_field_pad(value: &str) -> Result<(u64, u16, [u8; 4]), String> {
    let parts: Vec<_> = value.split(':').collect();
    if !matches!(parts.len(), 2 | 4) {
        return Err("expected tick:mask[:left-x:left-y]".into());
    }
    let tick = parts[0].parse().map_err(|_| "invalid pad tick")?;
    let mask = if let Some(hex) = parts[1].strip_prefix("0x") {
        u16::from_str_radix(hex, 16)
    } else {
        parts[1].parse()
    }
    .map_err(|_| "invalid PS2 button mask")?;
    let mut sticks = [128; 4];
    if parts.len() == 4 {
        sticks[0] = parts[2].parse().map_err(|_| "invalid left stick X byte")?;
        sticks[1] = parts[3].parse().map_err(|_| "invalid left stick Y byte")?;
    }
    Ok((tick, mask, sticks))
}
/// Verification entry chooses an authored pose, then the ordinary field
/// startup prepares and attaches that map and runs its actual initializer.
pub(crate) fn verification_field_seed(
    assets: &mut lycoris_session_assets::SourceAssets,
    source: lycoris_engine::game_state::SeedSource,
    map: u32,
    stand: u32,
) -> std::io::Result<lycoris_engine::game_state::SessionSeed> {
    use lycoris_engine::{
        game_state::{ReturnLocation, SeedSource},
        world::EventAssets,
    };
    if map >= lycoris_formats::catalog::MAP_ID_LIMIT {
        return Err(std::io::Error::other(
            "verification map is outside the native map range",
        ));
    }
    let initializer = assets.session_initializer_assets()?;
    let (mut seed, report) = match source {
        SeedSource::FreshR1 => initializer.fresh_r1_executed()?,
        SeedSource::DebugR2 => initializer.debug_r2_executed()?,
        _ => {
            return Err(std::io::Error::other(
                "verification entry requires R1 or R2",
            ));
        }
    };
    if !report.finished {
        return Err(std::io::Error::other(
            "verification field initializer did not finish",
        ));
    }
    assets.prepare_map_for_script(map, || false)?;
    let pose = assets
        .map_stand_position(map, stand)?
        .filter(|pose| !pose.empty)
        .ok_or_else(|| std::io::Error::other(format!("map {map} has no authored stand {stand}")))?;
    let ready = seed
        .ready_mut()
        .ok_or_else(|| std::io::Error::other("verification field seed is not ready"))?;
    let position = [pose.authored[0], pose.authored[1], pose.authored[2], 1.0];
    let posture = [pose.rotation[0], pose.rotation[1], pose.rotation[2], 1.0];
    let returned = ReturnLocation {
        map,
        position: pose.authored.map(|coordinate| coordinate.round() as i32),
    };
    ready.entry.active_map = Some(map);
    ready.entry.return_location = Some(returned);
    ready.entry.hero_position = position.map(f32::to_bits);
    ready.entry.hero_posture = posture.map(f32::to_bits);
    ready.state.config.set_return_location(returned);
    ready.state.config.set_hero_position(position);
    ready.state.config.set_hero_posture(posture);
    eprintln!(
        "FIELD_VERIFY_ENTRY map={map} stand={stand} position={position:?} posture={posture:?}"
    );
    Ok(seed)
}

fn game_presenter(aspect: AspectRatio) -> presentation::Presenter {
    let mut presenter = presentation::Presenter::with_script_camera();
    presenter.display = if aspect == AspectRatio::Wide16x9 {
        lycoris_render::view::DisplayMode::SixteenNine
    } else {
        lycoris_render::view::DisplayMode::FourThree
    };
    presenter
}

fn title_picture_ready(
    waiting_epoch: Option<u64>,
    picture_epoch: u64,
    tick: Option<u64>,
    native_camera: bool,
) -> bool {
    waiting_epoch == Some(picture_epoch) && tick.is_some_and(|tick| tick > 0) && native_camera
}
fn title_initial_picture_ready(
    runtime_epoch: u64,
    picture_epoch: u64,
    tick: Option<u64>,
    preparation_pending: bool,
    first_picture_pending: bool,
) -> bool {
    runtime_epoch != 0
        && picture_epoch == runtime_epoch
        && tick == Some(0)
        && !preparation_pending
        && !first_picture_pending
}
/// Bundled startup artwork is available before a game source is opened.
fn load_startup_splash() -> Result<egui::ColorImage, String> {
    let decoder = png::Decoder::new(std::io::Cursor::new(include_bytes!(
        "../assets/startup-splash.png"
    )));
    let mut reader = decoder.read_info().map_err(|error| error.to_string())?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| "Startup splash is too large to decode".to_owned())?;
    let mut pixels = vec![0; size];
    let info = reader
        .next_frame(&mut pixels)
        .map_err(|error| error.to_string())?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return Err("Startup splash must be an 8-bit RGBA PNG".to_owned());
    }
    Ok(egui::ColorImage::from_rgba_unmultiplied(
        [info.width as usize, info.height as usize],
        &pixels[..info.buffer_size()],
    ))
}

struct WindowState {
    window: Arc<Window>,
    input: egui_winit::State,
    surface: frame_surface::FrameSurface,
}
fn movie_cycle_failure(smoke: bool, completion: &Result<bool, String>) -> Option<String> {
    match completion {
        Err(error) => Some(error.clone()),
        Ok(false) if smoke => {
            Some("Attract smoke ended without a naturally completed movie".into())
        }
        Ok(_) => None,
    }
}
// Input wakes can arrive far faster than 60 Hz. They mark the UI dirty but do
// not admit additional GPU submissions, including OS-generated RedrawRequested.
fn redraw_due(admission: crate::RedrawAdmission, now: Instant, deadline: Instant) -> bool {
    admission != crate::RedrawAdmission::Wait && now >= deadline
}
fn next_redraw_deadline(previous: Instant, now: Instant) -> Instant {
    let period = Duration::from_nanos(16_666_667);
    let next = previous + period;
    if next > now { next } else { now + period }
}

/// Coalesce repeated polls while preserving unaccepted edges if the bounded
/// transport queue is full. Epoch changes always deliver a fresh state.
#[derive(Default)]
struct PadDelivery {
    pending: Ps2PadState,
    delivered: Option<(u64, Ps2PadState)>,
}
impl PadDelivery {
    fn next(&self, epoch: u64) -> Option<Ps2PadState> {
        (self.delivered != Some((epoch, self.pending))).then_some(self.pending)
    }
    fn acknowledge(&mut self, epoch: u64, pad: Ps2PadState) {
        // Edges have been accumulated by the worker. They need no clear message;
        // simulation consumes them at its own Run boundary.
        self.pending.pressed = 0;
        self.pending.released = 0;
        let mut physical = pad;
        physical.pressed = 0;
        physical.released = 0;
        self.delivered = Some((epoch, physical));
    }
}

struct Game {
    captures: Vec<frame_surface::WindowCaptureRequest>,
    capture_settings: bool,
    capture_settings_group: game_actions::ActionGroup,
    ctx: egui::Context,
    window: Option<WindowState>,
    source: Option<PathBuf>,
    pending_source_setup: Option<(PathBuf, u64)>,
    picker: Option<source_picker::SourcePicker>,
    settings: GameSettings,
    editor: GameSettingsEditor,
    playback_settings: config::AppSettings,
    media: media_output::MediaOutput,
    movies: movie_view::MovieWorkspace,
    runtime: Option<cutscene_view::PlaybackRuntime>,
    state_io: states::StateIo,
    save_root: PathBuf,
    normal_save_build: Option<lycoris_core::GameBuild>,
    normal_saves: Option<lycoris_engine::normal_save::SaveStore>,
    continue_slot: Option<u8>,
    automatic_game_save: Option<(u8, u64, lycoris_engine::normal_save::SaveDecision)>,
    normal_save_capture: Option<Receiver<Result<lycoris_engine::normal_save::SaveGame, String>>>,
    presenter: presentation::Presenter,
    boot: BootController,
    pad: Ps2PadState,
    pad_delivery: PadDelivery,
    startup_splash: Option<egui::TextureHandle>,
    logo: Option<egui::TextureHandle>,
    logo_visible: bool,
    fade: Option<(bool, u16, u16)>,
    black: f32,
    title_picture_epoch: Option<u64>,
    next_tick: Instant,
    focused: bool,
    paused: bool,
    endpoint: Option<TitleEndpoint>,
    title_load_menu: Option<crate::title_load_menu::TitleLoadMenu>,
    retained_title_audio: Option<(audio_lane::AudioLane, Option<i32>)>,
    field_save_menu: Option<crate::field_save_menu::FieldSaveMenu>,
    field_save_identity: Option<(u64, u64)>,
    title_flags_before_cleanup: Option<lycoris_engine::boot::TitleScriptFlags>,
    title_resume_flags: Option<lycoris_engine::boot::TitleScriptFlags>,
    error: Option<String>,
    controllers: Option<InputManager>,
    devices: Vec<ControllerDeviceView>,
    next_devices: Instant,
    keyboard: u16,
    held_keys: Vec<String>,
    input_context: InputContext,
    input_release_gate: game_actions::InputReleaseGate,
    controller_applications: Vec<ApplicationAction>,
    controller_connected: bool,
    battle_notice_sequence: u64,
    battle_notice_visible: bool,
    preview_recovery_needs_control: bool,
    controller_error: Option<String>,
    frames: u64,
    smoke_frames: Option<u64>,
    editor_events: Vec<egui::Event>,
    editor_held: u16,
    smoke_cycles: Option<u64>,
    completed_cycles: u64,
    smoke_deadline: Instant,
    suppress_resume: bool,
    blocked_held: u16,
    persist_boot_source: bool,
    present_pacer: crate::AudioPresentPacer,
    ui_redraw_pending: bool,
    next_ui_paint: Instant,
    cadence_rows: u32,
    scripted_cross: Option<(u64, u64)>,
    last_movie_picture: Option<(u64, egui::TextureId)>,
    deferred_boot_picture: Vec<BootRequest>,
    field_mode: bool,
    smoke_field: bool,
    accuracy_preview: bool,
    smoke_field_r2: bool,
    smoke_field_map: Option<u32>,
    smoke_field_stand: Option<u32>,
    smoke_field_clock: Option<u16>,
    scripted_field_sticks: [u8; 4],
    field_pad: Vec<(u64, u16, [u8; 4])>,
    title_pad: Vec<(u64, u16, [u8; 4])>,
    verification_title_diagnostic: Option<Instant>,
    verification_title_pad: Option<u16>,
    load_menu_pad: Vec<(u64, u16, [u8; 4])>,
    load_menu_captures: Vec<frame_surface::WindowCaptureRequest>,
    load_menu_tick: u64,
    load_menu_scripted_pad: Ps2PadState,
    capture_field: bool,
    capture_field_generation: Option<u32>,
    field_generation: u32,
    capture_title_return: bool,
    title_return_capture_armed: bool,
}
// Native title script EOF precedes memory-card window ownership; preserve the
// global sound producer until that transition rather than publishing permanent EOF.
fn worker_audio_completion_request(field: bool) -> Option<TransportCommand> {
    field.then_some(TransportCommand::FinishAudioOnCompletion)
}
fn retains_title_menu_audio(
    field: bool,
    flags: lycoris_engine::boot::TitleScriptFlags,
    direct_slot: Option<u8>,
) -> bool {
    !field && direct_slot.is_none() && flags.progress == 3 && flags.selection == 1
}
#[cfg(test)]
#[path = "../tests/unit/game/title_audio_transition_tests.rs"]
mod title_audio_transition_tests;

impl Game {
    fn new(args: Args) -> Self {
        let captures = args
            .capture_dir
            .as_ref()
            .map_or_else(Vec::new, |directory| {
                let mut ticks = args.capture_ticks.clone();
                ticks.sort_unstable();
                ticks.dedup();
                ticks
                    .into_iter()
                    .map(|tick| frame_surface::WindowCaptureRequest {
                        path: directory.join(format!("tick-{tick:06}.png")),
                        tick,
                    })
                    .collect()
            });
        let load_menu_captures =
            args.load_menu_capture_dir
                .as_ref()
                .map_or_else(Vec::new, |directory| {
                    let mut ticks = args.load_menu_capture_ticks.clone();
                    ticks.sort_unstable();
                    ticks.dedup();
                    ticks
                        .into_iter()
                        .map(|tick| frame_surface::WindowCaptureRequest {
                            tick,
                            path: directory.join(format!("tick-{tick:06}.png")),
                        })
                        .collect()
                });
        let mut settings = GameSettings::load();
        // Modern host boot always starts wide; saved PS2 display flags do not
        // select the first frame projection or revive progressive prompts.
        settings.aspect_ratio = if args.aspect_ratio.as_deref() == Some("4:3") {
            AspectRatio::Standard4x3
        } else {
            AspectRatio::Wide16x9
        };
        let source = args.game_path.clone().or_else(|| {
            settings
                .remembered_boot_source()
                .filter(|path| path.exists())
                .map(std::path::Path::to_path_buf)
        });
        let mut playback_settings = config::AppSettings::load();
        playback_settings.audio = config::AudioSettings {
            device: settings.audio_device.clone(),
            ..Default::default()
        };
        let presenter = game_presenter(settings.aspect_ratio);
        let media = media_output::MediaOutput::default();
        let mut movies = movie_view::MovieWorkspace::default();
        movies.set_media_output(media.client());
        movies.require_picture_paint_ack();
        Self {
            captures,
            capture_settings: args.capture_settings,
            capture_settings_group: match args.capture_settings_group.as_deref() {
                Some("menus") => game_actions::ActionGroup::Menus,
                Some("dialogue") => game_actions::ActionGroup::DialogueEvents,
                Some("application") => game_actions::ActionGroup::Application,
                Some("debug") => game_actions::ActionGroup::DebugEntry,
                _ => game_actions::ActionGroup::Overworld,
            },
            ctx: egui::Context::default(),
            window: None,
            source,
            pending_source_setup: None,
            picker: None,
            editor: GameSettingsEditor::new(settings.clone()),
            settings,
            playback_settings,
            media,
            movies,
            runtime: None,
            save_root: args
                .save_dir
                .clone()
                .or_else(|| config::config_dir().map(|dir| dir.join("saves")))
                .unwrap_or_else(|| PathBuf::from("saves")),
            normal_save_build: None,
            normal_saves: None,
            continue_slot: args.continue_slot,
            automatic_game_save: args.save_game_slot.zip(args.save_game_tick).map(
                |(slot, tick)| {
                    (
                        slot,
                        tick,
                        if args.overwrite_save_game {
                            lycoris_engine::normal_save::SaveDecision::ConfirmOverwrite
                        } else {
                            lycoris_engine::normal_save::SaveDecision::SaveIfEmpty
                        },
                    )
                },
            ),
            normal_save_capture: None,
            state_io: states::StateIo::new(
                args.load_state,
                args.resume_state,
                args.save_state.zip(args.save_state_tick),
            ),
            presenter,
            boot: BootController::default(),
            pad: Ps2PadState::default(),
            pad_delivery: PadDelivery::default(),
            startup_splash: None,
            logo: None,
            logo_visible: false,
            fade: None,
            black: 1.0,
            title_picture_epoch: None,
            next_tick: Instant::now(),
            focused: true,
            paused: false,
            endpoint: None,
            title_load_menu: None,
            retained_title_audio: None,
            field_save_menu: None,
            field_save_identity: None,
            title_flags_before_cleanup: None,
            title_resume_flags: None,
            error: None,
            controllers: None,
            devices: Vec::new(),
            next_devices: Instant::now(),
            keyboard: 0,
            held_keys: Vec::new(),
            input_context: InputContext::default(),
            input_release_gate: game_actions::InputReleaseGate::default(),
            controller_applications: Vec::new(),
            controller_connected: false,
            battle_notice_sequence: 0,
            battle_notice_visible: false,
            preview_recovery_needs_control: false,
            controller_error: None,
            frames: 0,
            smoke_frames: args.smoke_frames,
            smoke_cycles: args.smoke_cycles,
            completed_cycles: 0,
            smoke_deadline: Instant::now() + Duration::from_secs(900),
            suppress_resume: false,
            blocked_held: 0,
            editor_events: Vec::new(),
            editor_held: 0,
            persist_boot_source: args.smoke_frames.is_none() && args.smoke_cycles.is_none(),
            present_pacer: crate::AudioPresentPacer::default(),
            ui_redraw_pending: true,
            next_ui_paint: Instant::now(),
            cadence_rows: 0,
            scripted_cross: args.cross_tick.zip(args.cross_release_tick),
            last_movie_picture: None,
            deferred_boot_picture: Vec::new(),
            field_mode: false,
            smoke_field: args.smoke_field,
            accuracy_preview: args.accuracy_preview,
            smoke_field_r2: args.smoke_field_r2,
            smoke_field_map: args.smoke_field_map,
            smoke_field_stand: args.smoke_field_stand,
            smoke_field_clock: args.smoke_field_clock,
            scripted_field_sticks: [128; 4],
            field_pad: args.field_pad,
            title_pad: args.title_pad,
            verification_title_diagnostic: None,
            verification_title_pad: None,
            load_menu_pad: args.load_menu_pad,
            load_menu_captures,
            load_menu_tick: 0,
            load_menu_scripted_pad: Ps2PadState::default(),
            capture_field: args.capture_field,
            capture_field_generation: args.capture_field_generation,
            field_generation: 0,
            capture_title_return: args.capture_title_return,
            title_return_capture_armed: false,
        }
    }
    fn attach(&mut self, path: PathBuf) {
        self.reset_source_session();
        self.error = None;
        self.source = Some(path.clone());
        // Source setup waits for a later successful splash paint, including
        // when the surface must be retried after a timeout or reconfiguration.
        self.pending_source_setup = Some((path, self.frames));
    }
    fn reset_source_session(&mut self) {
        self.retire_field_save_menu();
        self.field_save_identity = None;
        if let Some(mut menu) = self.title_load_menu.take()
            && let Some(window) = &self.window
        {
            menu.retire(window.surface.render_state());
        }
        if self.normal_saves.take().is_some() {
            self.automatic_game_save = None;
        }
        self.normal_save_build = None;
        self.normal_save_capture = None;
        self.source = None;
        self.pending_source_setup = None;
        if let Some(runtime) = self.runtime.take() {
            let _ = runtime.send(TransportCommand::Stop);
        }
        self.retained_title_audio = None;
        self.movies = movie_view::MovieWorkspace::default();
        self.movies.set_media_output(self.media.client());
        self.movies.require_picture_paint_ack();
        self.presenter.retire(
            self.window
                .as_ref()
                .map(|window| window.surface.render_state()),
        );
        self.presenter = game_presenter(self.settings.aspect_ratio);
        self.boot = BootController::default();
        self.logo = None;
        self.logo_visible = false;
        self.fade = None;
        self.black = 1.0;
        self.title_picture_epoch = None;
        self.deferred_boot_picture.clear();
        self.last_movie_picture = None;
        self.endpoint = None;
        self.title_flags_before_cleanup = None;
        self.title_resume_flags = None;
        self.field_mode = false;
        self.paused = false;
        self.pad = Ps2PadState::default();
        self.pad_delivery = PadDelivery::default();
        self.keyboard = 0;
        self.held_keys.clear();
        self.input_release_gate.block();
        self.editor.set_boot_source(None);
        self.next_tick = Instant::now();
        self.ui_redraw_pending = true;
        self.next_ui_paint = Instant::now();
    }
    fn recover_failed_startup(&mut self) {
        if self.error.is_some() && self.source.is_some() && !self.field_mode {
            self.reset_source_session();
        }
    }
    fn finish_source_setup(&mut self, path: PathBuf) {
        self.normal_saves = None;
        self.normal_save_build = None;
        let storage = lycoris_formats::source::open_source(
            &path,
            lycoris_formats::source::DEFAULT_READ_LIMIT,
        )
        .and_then(|source| lycoris_formats::build::identify(source.as_ref()))
        .and_then(|identity| self.select_save_store(identity.build));
        if storage.is_err() {
            self.error = Some("Invalid game source".into());
            self.recover_failed_startup();
            return;
        }
        match crate::game_assets::load_logo(&path) {
            Ok(image) => {
                self.logo = Some(self.ctx.load_texture(
                    "native boot logo",
                    image,
                    egui::TextureOptions::LINEAR,
                ))
            }
            Err(error) => {
                self.error = Some(error);
                self.recover_failed_startup();
                return;
            }
        }
        self.editor.set_boot_source(Some(path.clone()));
        self.movies.attach_source(path.clone());
        self.next_tick = Instant::now();
        if self.error.is_none() && self.persist_boot_source && self.settings.remember_boot_source {
            self.settings.boot_source = Some(path);
            if let Err(error) = self.settings.save() {
                self.controller_error =
                    Some(format!("Could not remember the game source: {error}"));
            }
        }
    }
    fn prepare_title(&mut self, event: u16, entry: u16, kind: u8) {
        self.prepare_session(event, entry, kind, None, None);
    }
    fn select_save_store(&mut self, build: lycoris_core::GameBuild) -> std::io::Result<()> {
        self.normal_saves = None;
        self.normal_save_build = None;
        let store = crate::save_load_io::store_for_build(&self.save_root, build)?;
        self.normal_saves = Some(store);
        self.normal_save_build = Some(build);
        Ok(())
    }
    fn normal_save_store(&self) -> std::io::Result<&lycoris_engine::normal_save::SaveStore> {
        self.normal_saves.as_ref().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "save storage has no selected game source",
            )
        })
    }
    fn prepare_session(
        &mut self,
        event: u16,
        entry: u16,
        kind: u8,
        field: Option<lycoris_engine::game_state::SeedSource>,
        supplied: Option<(lycoris_engine::game_state::SessionSeed, u32)>,
    ) {
        let Some(path) = self.source.clone() else {
            return;
        };
        let preparation_started = Instant::now();
        let (mut assets, build, _) = match lycoris_session_assets::SourceAssets::open(&path) {
            Ok(opened) => opened,
            Err(_) => {
                self.normal_saves = None;
                self.normal_save_build = None;
                self.error = Some("Invalid game source".into());
                return;
            }
        };
        if let Err(error) = self.select_save_store(build) {
            self.error = Some(format!("Could not open saved games: {error}"));
            return;
        }
        let normal_playtime = supplied.as_ref().map(|(_, seconds)| *seconds).or_else(|| {
            use lycoris_engine::game_state::SeedSource;
            matches!(
                field,
                Some(SeedSource::NewGame | SeedSource::FreshR1 | SeedSource::DebugR2)
            )
            .then_some(0)
        });
        let mut session_seed = if let Some((seed, _)) = supplied {
            Some(seed)
        } else {
            match (field, self.smoke_field_map) {
                (Some(source), Some(map)) => {
                    match verification_field_seed(
                        &mut assets,
                        source,
                        map,
                        self.smoke_field_stand.unwrap_or(1),
                    ) {
                        Ok(seed) => Some(seed),
                        Err(error) => {
                            self.error = Some(error.to_string());
                            return;
                        }
                    }
                }
                _ => None,
            }
        };
        if let (Some(source), Some(minutes)) = (field, self.smoke_field_clock) {
            let result = (|| -> std::io::Result<()> {
                if session_seed.is_none() {
                    let initializer = assets.session_initializer_assets()?;
                    let (seed, report) = match source {
                        lycoris_engine::game_state::SeedSource::FreshR1 => {
                            initializer.fresh_r1_executed()?
                        }
                        lycoris_engine::game_state::SeedSource::DebugR2 => {
                            initializer.debug_r2_executed()?
                        }
                        _ => {
                            return Err(std::io::Error::other(
                                "verification clock requires R1 or R2",
                            ));
                        }
                    };
                    if !report.finished {
                        return Err(std::io::Error::other(
                            "verification initializer did not finish",
                        ));
                    }
                    session_seed = Some(seed);
                }
                let ready = session_seed
                    .as_mut()
                    .and_then(|seed| seed.ready_mut())
                    .ok_or_else(|| std::io::Error::other("verification field seed is not ready"))?;
                let mut clock = ready.state.config.world_clock();
                clock.set_time(
                    0,
                    lycoris_engine::world::clock::TimeFields {
                        day: -1,
                        hour: i32::from(minutes / 60),
                        minute: i32::from(minutes % 60),
                        second: 0,
                        frame: 0,
                    },
                );
                clock.enabled = true;
                clock.running[0] = true;
                clock.selected = 0;
                ready.state.update_world_clock(clock);
                eprintln!(
                    "FIELD_VERIFY_CLOCK clock0={} time={:02}:{:02}",
                    clock.counters[0],
                    minutes / 60,
                    minutes % 60
                );
                Ok(())
            })();
            if let Err(error) = result {
                self.error = Some(error.to_string());
                return;
            }
        }
        let _ = entry; // Native title uses map 990's script 256, rather than an event-file entry.
        let title_resume_flags = if field.is_none() {
            self.title_resume_flags.take()
        } else {
            None
        };
        let title_save_available = if field.is_none() && title_resume_flags.is_none() {
            match self
                .normal_save_store()
                .and_then(|store| store.list_slots())
            {
                Ok(slots) => Some(slots.iter().any(|entry| match entry {
                    lycoris_engine::normal_save::SlotStatus::Ready(s) => (1..=99).contains(&s.slot),
                    lycoris_engine::normal_save::SlotStatus::Damaged { slot, .. } => {
                        (1..=99).contains(slot)
                    }
                })),
                Err(error) => {
                    self.error = Some(format!("Could not inspect saved games: {error}"));
                    return;
                }
            }
        } else {
            None
        };
        let request = PlayRequest {
            accuracy_preview: self.accuracy_preview,
            game_path: path,
            file: 990,
            script: u32::from(event),
            mode: kind,
            seed: if self.smoke_field {
                0
            } else {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.subsec_nanos())
            },
            fast_seed: self.smoke_field.then_some(0),
            current_character: 1,
            widescreen: self.settings.aspect_ratio == AspectRatio::Wide16x9,
            world_clock_start_ticks: 0,
            ticks: None,
            witness: None,
            fast_forward: None,
            capture_hold: (capture_phase_armed(
                self.smoke_field || self.capture_field,
                field.is_some(),
            ) && self
                .capture_field_generation
                .is_none_or(|generation| field.is_none() || self.field_generation == generation)
                && (!self.capture_title_return || self.title_return_capture_armed))
                .then(|| {
                    std::env::var("LYCORIS_WINDOW_CAPTURE_TICK")
                        .ok()
                        .and_then(|value| value.parse().ok())
                })
                .flatten(),
            window_capture_holds: if self.completed_cycles == 0
                && capture_phase_armed(self.smoke_field || self.capture_field, field.is_some())
                && self
                    .capture_field_generation
                    .is_none_or(|generation| field.is_none() || self.field_generation == generation)
                && (!self.capture_title_return || self.title_return_capture_armed)
            {
                self.captures.iter().map(|capture| capture.tick).collect()
            } else {
                Vec::new()
            },
            window_capture_fast_forward_lead: None,
            preload_trigger_map: false,
            starting_map: Some(990),
            session_seed,
            field_entry: field,
            normal_playtime,
            title_save_available,
            title_resume_flags,
            debug_block: false,
            player_attached: true,
            window_auto_confirm: None,
            message_auto_advance: false,
            voice_source_2: None,
            dual_voice_wait: false,
        };
        let runtime = if let Some((mut audio, _)) = self.retained_title_audio.take() {
            if let Err(error) = audio.continue_from_local_tick(1) {
                self.error = Some(error.to_string());
                return;
            }
            cutscene_view::PlaybackRuntime::start_with_retained_audio(
                request,
                build,
                &audio_lane::AudioOptions::from_settings(&self.playback_settings.audio),
                self.movies.bridge(),
                self.media.client(),
                audio,
            )
        } else {
            cutscene_view::PlaybackRuntime::start_with_audio_output(
                request,
                build,
                &audio_lane::AudioOptions::from_settings(&self.playback_settings.audio),
                self.movies.bridge(),
                self.media.client(),
            )
        };
        let overlay = match crate::live_message::OverlayAssets::load_with_font(
            &runtime.request.game_path,
            &crate::live_message::MessageFontRequest::default(),
        ) {
            Ok(assets) => Some(Arc::new(assets)),
            Err(error) => {
                self.error = Some(format!("Native title font preparation failed: {error}"));
                return;
            }
        };
        self.presenter
            .set_overlay(overlay, Some(runtime.overlay_channel()));
        // Title EOF precedes the global-audio transition; poll_playback decides its
        // lifetime from native selection flags. Field EOF drains in the worker.
        if let Some(command) = worker_audio_completion_request(field.is_some())
            && let Err(error) = runtime.send(command)
        {
            self.error = Some(error);
        }
        if let Err(error) = runtime.send(if field.is_some() {
            TransportCommand::Play
        } else {
            TransportCommand::PrepareInitialPicture
        }) {
            self.error = Some(error);
        }
        if field.is_none()
            && runtime.request.title_resume_flags.is_none()
            && self.completed_cycles > 0
            && let Err(error) = runtime.send(TransportCommand::TitleReturn)
        {
            self.error = Some(error);
        }
        self.runtime = Some(runtime);
        crate::metrics::cadence_probe::record(
            "game_prepare",
            &format!(
                "{:.3}",
                preparation_started.elapsed().as_secs_f64() * 1000.0
            ),
        );
    }
    fn pause_if_needed(&mut self) {
        let paused = self.editor.is_open() || self.state_io.paused();
        if paused != self.paused {
            if let Some(menu) = &self.title_load_menu {
                menu.set_paused(paused);
            }
            if let Some((audio, _)) = &self.retained_title_audio
                && let Some(control) = audio.seeker()
            {
                if paused {
                    control.pause();
                } else {
                    control.resume();
                }
            }
            if let Some(runtime) = &self.runtime
                && (self.field_mode || self.boot.state() == BootState::TitleScript)
            {
                let _ = runtime.send(if paused {
                    TransportCommand::Pause
                } else {
                    TransportCommand::Play
                });
            }
            self.movies.sync_script_phase(Some(if paused {
                &PlaybackPhase::Paused
            } else {
                &PlaybackPhase::Playing
            }));
            self.paused = paused;
            self.next_tick = Instant::now();
            self.keyboard = 0;
            self.held_keys.clear();
            self.input_release_gate.block();
            self.suppress_resume = true;
            self.pad = Ps2PadState::default();
            self.pad_delivery = PadDelivery::default();
            if let Some(runtime) = &self.runtime {
                let _ = runtime.send(TransportCommand::Pad(Ps2PadState::default()));
            }
        }
    }
    fn enter_field(&mut self, source: lycoris_engine::game_state::SeedSource) {
        self.enter_field_with_seed(source, None);
    }
    fn enter_field_with_seed(
        &mut self,
        source: lycoris_engine::game_state::SeedSource,
        supplied: Option<(lycoris_engine::game_state::SessionSeed, u32)>,
    ) {
        eprintln!("game: {source:?} field entry");
        crate::metrics::cadence_probe::record("field_entry", &format!("{source:?}"));
        self.field_generation = self.field_generation.saturating_add(1);
        self.battle_notice_sequence = 0;
        eprintln!("verification.field.generation={}", self.field_generation);
        self.retire_field_save_menu();
        self.field_save_identity = None;
        if let Some(runtime) = self.runtime.take() {
            let _ = runtime.send(TransportCommand::Stop);
        }
        if let Some(window) = &self.window {
            self.presenter.retire(Some(window.surface.render_state()));
        }
        self.presenter = game_presenter(self.settings.aspect_ratio);
        self.deferred_boot_picture.clear();
        self.logo_visible = false;
        self.fade = None;
        self.black = 0.0;
        self.title_picture_epoch = None;
        self.endpoint = None;
        self.field_mode = true;
        self.prepare_session(
            lycoris_engine::boot::TITLE_SCRIPT,
            0,
            3,
            Some(source),
            supplied,
        );
    }
    /// Continue selection is supplied explicitly by the host. Until a save
    /// screen is implemented, only --continue-slot chooses a slot.
    fn enter_continue(&mut self, slot: u8) {
        match self.normal_save_store().and_then(|store| store.load(slot)) {
            Ok(save) => self.enter_loaded_save(save),
            Err(error) => self.error = Some(format!("Could not continue slot {slot}: {error}")),
        }
    }
    fn enter_loaded_save(&mut self, save: lycoris_engine::normal_save::SaveGame) {
        self.enter_loaded_save_with_choice(
            save,
            lycoris_engine::message::save_load_window::LoadChoice::Continue,
        );
    }
    fn enter_loaded_save_with_choice(
        &mut self,
        save: lycoris_engine::normal_save::SaveGame,
        choice: lycoris_engine::message::save_load_window::LoadChoice,
    ) {
        use lycoris_engine::message::save_load_window::LoadChoice;
        let result = (|| -> std::io::Result<_> {
            let path = self.source.as_ref().ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::NotFound, "game source is not selected")
            })?;
            let (assets, build, _) = lycoris_session_assets::SourceAssets::open(path)
                .map_err(|error| std::io::Error::new(error.kind(), "Invalid game source"))?;
            self.select_save_store(build)?;
            let initializer = assets.session_initializer_assets()?;
            let seed = match choice {
                LoadChoice::Continue => initializer.from_normal_save(&save)?,
                LoadChoice::StrongFromStart => initializer.from_strong_save(&save)?,
                LoadChoice::Cancel => {
                    return Err(std::io::Error::other(
                        "cancelled load cannot enter the field",
                    ));
                }
            };
            let source = seed
                .ready()
                .ok_or_else(|| std::io::Error::other("loaded seed is not initialized"))?
                .provenance
                .source;
            Ok((source, (seed, save.playtime)))
        })();
        match result {
            Ok((source, supplied)) => self.enter_field_with_seed(source, Some(supplied)),
            Err(error) => {
                self.endpoint = Some(TitleEndpoint::ContinueSelectionRequired);
                self.error = Some(error.to_string());
            }
        }
    }
    fn boot_tick(&mut self) {
        if self.paused || self.error.is_some() {
            return;
        }
        if self
            .runtime
            .as_ref()
            .is_some_and(|runtime| runtime.game_status().unsupported_pause.is_some())
        {
            return;
        }
        if let Some(runtime) = &self.runtime
            && let PlaybackPhase::Failed { message } = runtime.game_status().phase
        {
            self.error = Some(format!("Game playback failed: {message}"));
            return;
        }
        if self.field_mode {
            return;
        }
        let warming = !self.deferred_boot_picture.is_empty();

        if (warming || self.boot.state() == BootState::LoadTitle)
            && !self.runtime.as_ref().is_some_and(|runtime| {
                let status = runtime.game_status();
                title_initial_picture_ready(
                    runtime.epoch(),
                    self.presenter.epoch(),
                    self.presenter.uploaded_tick(),
                    status.preparation_pending,
                    status.first_picture_pending.is_some(),
                )
            })
        {
            return;
        }
        let mut feedback = BootFeedback {
            logo_released: !self.logo_visible,
            fade_working: self.fade.is_some(),
            ..Default::default()
        };
        if let Some(runtime) = &self.runtime {
            feedback.map_loading = runtime.game_status().preparation_pending
                || matches!(runtime.game_status().phase, PlaybackPhase::Preparing);
            if let PlaybackPhase::Failed { message } = runtime.game_status().phase {
                self.error = Some(format!("Native title failed: {message}"));
                return;
            }
            feedback.title_script_running = !matches!(
                runtime.game_status().phase,
                PlaybackPhase::Completed | PlaybackPhase::Failed { .. }
            );
            feedback.field_task_readiness = runtime.game_status().title_field_task_readiness;
            let flags = runtime.game_status().title_flags;
            feedback.flags_930_931 = flags.progress;
            feedback.flags_928_929 = flags.selection;
        }
        if let Some((audio, _)) = &mut self.retained_title_audio
            && let Err(error) = audio.publish_host_tick()
        {
            self.error = Some(error.to_string());
            return;
        }
        let previous = self.boot.state();
        let requests = if warming {
            self.next_tick = Instant::now();
            std::mem::take(&mut self.deferred_boot_picture)
        } else {
            self.boot.tick(&self.pad, feedback)
        };
        if previous != self.boot.state() {
            eprintln!("game boot: {previous:?} -> {:?}", self.boot.state());
            crate::metrics::cadence_probe::record(
                "game_boot",
                &format!("{previous:?},{:?}", self.boot.state()),
            );
        }
        for request in requests {
            if !warming
                && previous == BootState::Init
                && matches!(request, BootRequest::ShowLogo | BootRequest::Fade { .. })
            {
                self.deferred_boot_picture.push(request);
                continue;
            }
            match request {
                BootRequest::ShowLogo => self.logo_visible = true,
                BootRequest::ReleaseLogo => self.logo_visible = false,
                BootRequest::Fade { to_black, frames } => self.fade = Some((to_black, frames, 0)),
                BootRequest::StartTitleScript { .. } => {
                    if let Some(runtime) = &self.runtime
                        && let Err(error) = runtime.send(TransportCommand::Play)
                    {
                        self.error = Some(error);
                    }
                    // USA383800/38381C select the native camera before the
                    // script starts. The host's warm-up image at tick0 has not
                    // run that camera yet. Keep the opaque boot image until a
                    // post-start picture with that projection is committed.
                    self.title_picture_epoch = self.runtime.as_ref().map(|runtime| runtime.epoch());
                    self.black = 1.0;
                    self.fade = None; // The authored script owns title fades.
                }
                BootRequest::CleanupTitle => {
                    self.title_flags_before_cleanup = self
                        .runtime
                        .as_ref()
                        .map(|runtime| runtime.game_status().title_flags.after_opening_title_end());
                    let movie_completion = self.movies.script_movie_completion();
                    eprintln!("game movie natural completion: {movie_completion:?}");
                    eprintln!("game movie: {}", self.movies.diagnostic_line());
                    if self.boot.state() == BootState::Init {
                        if let Some(error) =
                            movie_cycle_failure(self.smoke_cycles.is_some(), &movie_completion)
                        {
                            self.error = Some(error);
                            return;
                        }
                        self.completed_cycles += 1;
                        eprintln!("game attract cycle complete: {}", self.completed_cycles);
                    }
                    if let Some(mut runtime) = self.runtime.take() {
                        if self.retained_title_audio.is_none()
                            && retains_title_menu_audio(
                                self.field_mode,
                                runtime.game_status().title_flags,
                                self.continue_slot,
                            )
                        {
                            match runtime.take_audio_for_menu() {
                                Ok(audio) => self.retained_title_audio = Some(audio),
                                Err(error) => {
                                    self.error = Some(error.to_string());
                                    return;
                                }
                            }
                        }
                        let audio = runtime.audio_counters();
                        eprintln!(
                            "game audio: device={} attached={} muted={} {}",
                            audio.device,
                            audio.attached,
                            audio.muted,
                            audio.summary()
                        );
                        let _ = runtime.send(TransportCommand::Stop);
                    }
                }
                BootRequest::Endpoint(TitleEndpoint::NewGame) => {
                    self.retained_title_audio = None;
                    self.enter_field(lycoris_engine::game_state::SeedSource::NewGame);
                }
                BootRequest::Endpoint(TitleEndpoint::ContinueSelectionRequired) => {
                    if let Some(slot) = self.continue_slot {
                        self.retained_title_audio = None;
                        self.enter_continue(slot);
                    } else {
                        self.endpoint = Some(TitleEndpoint::ContinueSelectionRequired);
                        let result = self
                            .source
                            .as_ref()
                            .ok_or_else(|| std::io::Error::other("game source is not selected"))
                            .and_then(|path| {
                                crate::title_load_menu::TitleLoadMenu::open(
                                    path,
                                    self.normal_save_store()?.clone(),
                                )
                            });
                        match result {
                            Ok(menu) => {
                                self.load_menu_tick = 0;
                                self.load_menu_scripted_pad = Ps2PadState::default();
                                if !self.load_menu_captures.is_empty()
                                    && let Some(window) = &mut self.window
                                {
                                    if let Err(error) = window
                                        .surface
                                        .replace_verification_captures(&self.load_menu_captures)
                                    {
                                        self.error = Some(error);
                                        return;
                                    }
                                }
                                let mut menu = menu;
                                if let Some((mut audio, _)) = self.retained_title_audio.take() {
                                    match audio
                                        .continue_from_next_tick()
                                        .and_then(|()| audio.published_bgm_bank())
                                    {
                                        Ok(bank) => menu.attach_retained_audio(audio, bank),
                                        Err(error) => {
                                            self.error = Some(error.to_string());
                                            return;
                                        }
                                    }
                                } else if let Some(path) = self.source.as_ref() {
                                    menu.attach_audio(
                                        path,
                                        self.accuracy_preview,
                                        &audio_lane::AudioOptions::from_settings(
                                            &self.playback_settings.audio,
                                        ),
                                        self.media.client(),
                                    );
                                }
                                menu.set_display_mode(
                                    if self.settings.aspect_ratio == AspectRatio::Wide16x9 {
                                        lycoris_render::view::DisplayMode::SixteenNine
                                    } else {
                                        lycoris_render::view::DisplayMode::FourThree
                                    },
                                );
                                self.title_load_menu = Some(menu);
                                eprintln!("verification.phase load-menu tick=0");
                            }
                            Err(error) => self.error = Some(error.to_string()),
                        }
                    }
                }
                BootRequest::InitializeTitle => {
                    self.title_picture_epoch = None;
                    if let Some(window) = &self.window {
                        self.presenter.retire(Some(window.surface.render_state()));
                    }
                    self.presenter = game_presenter(self.settings.aspect_ratio);
                }
                BootRequest::LoadMap { .. } => {
                    if self.runtime.is_none() {
                        self.prepare_title(lycoris_engine::boot::TITLE_SCRIPT, 0, 3);
                    }
                }
                BootRequest::ChangeMap { .. } | BootRequest::ConfigureTitleCamera => {}
            }
        }
        if !self.deferred_boot_picture.is_empty() {
            return;
        }
        if let Some((to_black, frames, elapsed)) = &mut self.fade {
            *elapsed += 1;
            let progress = f32::from(*elapsed) / f32::from((*frames).max(1));
            self.black = if *to_black { progress } else { 1.0 - progress };
            if *elapsed >= *frames {
                self.fade = None;
            }
        }
    }
    fn poll_normal_save(&mut self) {
        let completed =
            self.normal_save_capture
                .as_ref()
                .and_then(|receiver| match receiver.try_recv() {
                    Ok(result) => Some(result),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => {
                        Some(Err("normal save worker disconnected".to_owned()))
                    }
                });
        if let Some(result) = completed {
            self.normal_save_capture = None;
            let Some((slot, _, decision)) = self.automatic_game_save.take() else {
                self.error = Some("normal save capture lost its requested slot".into());
                return;
            };
            match result.and_then(|save| {
                if self.normal_save_build != Some(save.build) {
                    return Err("save capture does not match the selected game source".to_owned());
                }
                self.normal_save_store()
                    .map_err(|error| error.to_string())?
                    .save(slot, save.build, &save.state, save.playtime, decision)
                    .map_err(|error| error.to_string())
            }) {
                Ok(lycoris_engine::normal_save::SaveOutcome::Saved) => {
                    eprintln!("NORMAL_SAVE slot={slot} result=saved path={}", self.normal_save_store().and_then(|store| store.slot_path(slot)).map_or_else(
                        |_| "<invalid>".into(),
                        |path| path.display().to_string(),
                    ));
                }
                Ok(lycoris_engine::normal_save::SaveOutcome::NeedsOverwrite) => {
                    self.error = Some(format!(
                        "Save slot {slot} is occupied; use --overwrite-save-game to replace it."
                    ));
                }
                Ok(lycoris_engine::normal_save::SaveOutcome::Cancelled) => {
                    eprintln!("NORMAL_SAVE slot={slot} result=cancelled");
                }
                Err(error) => self.error = Some(format!("Could not save slot {slot}: {error}")),
            }
            return;
        }
        if self.normal_save_capture.is_none()
            && !self.state_io.paused()
            && self.field_mode
            && let Some((slot, tick, decision)) = self.automatic_game_save
            && let Some(runtime) = &self.runtime
            && runtime.game_status().tick.0 >= tick
        {
            if self.normal_save_store().is_err() {
                self.automatic_game_save = None;
                self.error = Some("Save storage has no selected game source".into());
                return;
            }
            // A declined overwrite must not run the native save-preparation
            // writer, because that writer updates live cfg and the replay log.
            // SaveStore::save still performs its atomic no-replace check for
            // an external process that occupies the slot after this read.
            if decision == lycoris_engine::normal_save::SaveDecision::SaveIfEmpty {
                match self
                    .normal_save_store()
                    .and_then(|store| store.slot_path(slot))
                    .and_then(|path| match std::fs::metadata(path) {
                        Ok(_) => Ok(true),
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
                        Err(error) => Err(error),
                    }) {
                    Ok(true) => {
                        self.automatic_game_save = None;
                        self.error = Some(format!(
                            "Save slot {slot} is occupied; use --overwrite-save-game to replace it."
                        ));
                        return;
                    }
                    Err(error) => {
                        self.automatic_game_save = None;
                        self.error = Some(format!("Could not inspect save slot {slot}: {error}"));
                        return;
                    }
                    Ok(false) => {}
                }
            }
            match runtime.prepare_normal_save() {
                Ok(receiver) => self.normal_save_capture = Some(receiver),
                Err(error) => {
                    self.automatic_game_save = None;
                    self.error = Some(format!("Could not prepare normal save: {error}"));
                }
            }
        }
    }
    fn retire_field_save_menu(&mut self) {
        if let Some(mut menu) = self.field_save_menu.take()
            && let Some(window) = &self.window
        {
            menu.retire(window.surface.render_state());
        }
    }
    /// Service actual script-owned Window19. The host never creates the menu
    /// model or consumes its pad: simulation snapshots and replies own it.
    fn poll_field_save_menu(&mut self) {
        if !self.field_mode || self.runtime.is_none() {
            self.retire_field_save_menu();
            self.field_save_identity = None;
            return;
        }
        let epoch = self.runtime.as_ref().expect("checked runtime").epoch();
        if self
            .field_save_identity
            .is_some_and(|(previous, _)| previous != epoch)
        {
            self.retire_field_save_menu();
            self.field_save_identity = None;
        }
        let runtime = self.runtime.as_ref().expect("checked runtime");
        let (_, snapshot, bgm) = runtime.save_load_status();
        let identity = snapshot
            .as_ref()
            .map(|window| (runtime.epoch(), window.animation_sequence >> 32));
        if identity.is_some() && identity != self.field_save_identity {
            self.retire_field_save_menu();
            self.field_save_identity = identity;
            if snapshot.as_ref().is_some_and(|window| window.result == 0) {
                let result = self
                    .source
                    .as_ref()
                    .ok_or_else(|| {
                        std::io::Error::new(
                            std::io::ErrorKind::NotFound,
                            "game source is not selected",
                        )
                    })
                    .and_then(|path| {
                        crate::field_save_menu::FieldSaveMenu::new(
                            path,
                            self.normal_save_store()?.clone(),
                            bgm,
                        )
                    });
                match result {
                    Ok(mut menu) => {
                        menu.set_display_mode(
                            if self.settings.aspect_ratio == AspectRatio::Wide16x9 {
                                lycoris_render::view::DisplayMode::SixteenNine
                            } else {
                                lycoris_render::view::DisplayMode::FourThree
                            },
                        );
                        self.field_save_menu = Some(menu);
                        self.ui_redraw_pending = true;
                    }
                    Err(error) => {
                        eprintln!("save-load.service initialization failed: {error}");
                        self.error = Some(format!("Could not open Save/Load: {error}"));
                        return;
                    }
                }
            }
        }
        let result = match (&mut self.field_save_menu, &self.runtime) {
            (Some(menu), Some(runtime)) => Some(menu.poll(runtime)),
            _ => None,
        };
        match result {
            Some(Ok(Some((save, choice)))) => {
                self.retire_field_save_menu();
                self.enter_loaded_save_with_choice(save, choice);
                self.ui_redraw_pending = true;
            }
            Some(Ok(None)) => {
                if self
                    .field_save_menu
                    .as_ref()
                    .is_some_and(|menu| menu.is_closed())
                {
                    self.retire_field_save_menu();
                    self.ui_redraw_pending = true;
                }
            }
            Some(Err(error)) => {
                eprintln!("save-load.service failed: {error}");
                self.error = Some(format!("Save/Load service failed: {error}"));
                self.retire_field_save_menu();
                self.ui_redraw_pending = true;
            }
            None => {}
        }
        // Keep the consumed generation while its completed process remains
        // visible; it must never reopen and issue a second IO operation.
        if snapshot.is_none() && self.field_save_menu.is_none() {
            self.field_save_identity = None;
        }
    }
    fn poll_playback(&mut self) {
        let mut preview_recovery = None;
        if let Some(runtime) = &mut self.runtime {
            runtime.poll(None);
            let status = runtime.game_status();
            if status.input_context == InputContext::Overworld
                && matches!(status.phase, PlaybackPhase::Playing)
            {
                self.preview_recovery_needs_control = false;
            }
            if status.battle_transition_sequence != self.battle_notice_sequence {
                self.battle_notice_sequence = status.battle_transition_sequence;
                self.battle_notice_visible = status.battle_unavailable;
                if self.accuracy_preview {
                    preview_recovery = status.preview_field_recovery;
                }
            }
            if matches!(status.phase, PlaybackPhase::Completed)
                && retains_title_menu_audio(self.field_mode, status.title_flags, self.continue_slot)
                && self.retained_title_audio.is_none()
            {
                match runtime.take_audio_for_menu() {
                    Ok(audio) => self.retained_title_audio = Some(audio),
                    Err(error) => {
                        self.error = Some(error.to_string());
                        return;
                    }
                }
            }
            if matches!(status.phase, PlaybackPhase::Completed)
                && !retains_title_menu_audio(
                    self.field_mode,
                    status.title_flags,
                    self.continue_slot,
                )
            {
                // Close publications at simulation EOF so the restored event
                // endpoint drains through its fence during the native fade.
                runtime.complete_audio();
            }
        }
        if let Some(recovery) = preview_recovery {
            let context = recovery.context();
            let result = if self.preview_recovery_needs_control {
                Err("the unsupported transition recurred before field control returned; automatic reconstruction would loop".to_owned())
            } else {
                recovery.state.clone()
            };
            match result {
                Ok(save) => {
                    crate::accuracy_log::record(&format!(
                        "{context} action=reconstruct the current field from live persistent state; abandon the unsupported interaction without a battle result; no save file is written; this is a Preview fallback"
                    ));
                    self.preview_recovery_needs_control = true;
                    self.keyboard = 0;
                    self.held_keys.clear();
                    self.input_release_gate.block();
                    self.pad = Ps2PadState::default();
                    self.pad_delivery = PadDelivery::default();
                    self.enter_loaded_save(save);
                    if let Some(error) = &self.error {
                        crate::accuracy_log::record(&format!(
                            "{context} fatal field reconstruction failed: {error}"
                        ));
                        if let Some(runtime) = &self.runtime {
                            let _ = runtime.send(TransportCommand::Pause);
                        }
                    }
                }
                Err(error) => {
                    let message =
                        format!("{context} fatal field reconstruction unavailable: {error}");
                    crate::accuracy_log::record(&message);
                    self.error = Some(message);
                    if let Some(runtime) = &self.runtime {
                        let _ = runtime.send(TransportCommand::Pause);
                    }
                }
            }
            self.ui_redraw_pending = true;
        }
        self.movies.poll();
        self.movies.poll_script_requests(&self.playback_settings);
        let media_phase = if self.paused {
            PlaybackPhase::Paused
        } else {
            self.runtime
                .as_ref()
                .map_or(PlaybackPhase::Paused, |runtime| runtime.game_status().phase)
        };
        self.movies.sync_script_phase(Some(&media_phase));
        self.movies.poll_playback(&self.ctx);
        // Movie ownership hides the event picture, but the picture worker
        // still needs its bounded packet buffers returned to consume snapshots.
        // Explicit window holds remain owned by the normal presentation path.
        if self.movies.script_picture_pending_or_owned()
            && let Some(runtime) = &self.runtime
            && runtime.presentation_status().is_some_and(|status| {
                status.first_picture_pending.is_none() && status.capture_hold_pending.is_none()
            })
            && let Some(packet) = runtime.slot().take()
        {
            runtime.slot().discard(packet);
        }
        if let Err(error) = self.movies.script_movie_completion() {
            self.error = Some(format!("Native title movie failed: {error}"));
        }
    }
    fn redraw_admission(&self) -> crate::RedrawAdmission {
        if self.title_load_menu.is_some() {
            return crate::RedrawAdmission::Ui;
        }
        if self.movies.script_picture_pending_or_owned() && self.present_pacer.enabled {
            if self.ui_redraw_pending || self.editor.is_open() || self.fade.is_some() {
                return crate::RedrawAdmission::Ui;
            }
            return if self
                .movies
                .picture_stamp()
                .is_some_and(|stamp| Some(stamp) != self.last_movie_picture)
            {
                crate::RedrawAdmission::Picture
            } else {
                crate::RedrawAdmission::Wait
            };
        }
        let title_visible = self.runtime.is_some()
            && !self.logo_visible
            && self.endpoint.is_none()
            && !self.movies.script_picture_pending_or_owned()
            && self.error.is_none();
        let status = self
            .runtime
            .as_ref()
            .and_then(|runtime| runtime.presentation_status())
            .map(|status| (status.epoch, crate::PacingPhase::from(status.phase)));
        let ready = self.runtime.as_ref().and_then(|runtime| {
            if self.presenter.has_staged_picture() {
                self.presenter.staged_due_tick(runtime.slot())
            } else {
                runtime.slot().newest_due_tick()
            }
        });
        crate::paced_redraw_admission(
            self.present_pacer.enabled,
            self.ui_redraw_pending || self.editor.is_open() || self.fade.is_some(),
            title_visible,
            self.runtime.as_ref().is_some_and(|runtime| {
                runtime.epoch() == self.presenter.epoch() && self.presenter.picture_pending_paint()
            }),
            status,
            self.present_pacer.last_picture,
            ready,
        )
    }
    fn redraw(&mut self) -> Result<(), String> {
        self.presenter.display = if self.settings.aspect_ratio == AspectRatio::Wide16x9 {
            lycoris_render::view::DisplayMode::SixteenNine
        } else {
            lycoris_render::view::DisplayMode::FourThree
        };
        self.poll_playback();
        let admission = self.redraw_admission();
        let frame_started = Instant::now();
        if !redraw_due(admission, frame_started, self.next_ui_paint) {
            return Ok(());
        }
        self.next_ui_paint = next_redraw_deadline(self.next_ui_paint, frame_started);
        let Some(state) = &mut self.window else {
            return Ok(());
        };
        let render_started = Instant::now();
        if !self.movies.script_picture_pending_or_owned()
            && let Some(runtime) = &self.runtime
        {
            let ready = (self.presenter.epoch() == runtime.epoch()
                && self.presenter.picture_pending_paint())
                || self
                    .presenter
                    .promote_ahead(state.surface.render_state(), runtime.slot())
                || (!self.presenter.has_staged_picture()
                    && self.presenter.present(
                        state.surface.render_state(),
                        runtime.slot(),
                        runtime.epoch(),
                    ));
            if let Some(id) = self.presenter.take_dissolve_capture_ready() {
                let _ = runtime.send(TransportCommand::DissolveCaptureReady {
                    epoch: runtime.epoch(),
                    id,
                });
            }
            if admission == crate::RedrawAdmission::Picture && !ready {
                return Ok(());
            }
        }
        if !self.deferred_boot_picture.is_empty() && self.presenter.uploaded_tick() == Some(0) {
            self.presenter
                .prepare_title_resources(state.surface.render_state())?;
        }
        if title_picture_ready(
            self.title_picture_epoch,
            self.presenter.epoch(),
            self.presenter.uploaded_tick(),
            self.presenter.uploaded_native_camera(),
        ) {
            self.title_picture_epoch = None;
            self.black = 0.0;
            crate::metrics::cadence_probe::record(
                "title_picture_ready",
                &format!(
                    "{},{}",
                    self.presenter.epoch(),
                    self.presenter.uploaded_tick().unwrap()
                ),
            );
        }
        let capture_armed =
            capture_phase_armed(self.smoke_field || self.capture_field, self.field_mode)
                && self.capture_field_generation.is_none_or(|generation| {
                    !self.field_mode || self.field_generation == generation
                })
                && (!self.capture_title_return || self.title_return_capture_armed);
        let mut settings_first_paint = false;
        if self.capture_settings
            && capture_armed
            && self
                .presenter
                .uploaded_tick()
                .is_some_and(|tick| state.surface.pending_capture_ticks().contains(&tick))
        {
            self.capture_settings = false;
            settings_first_paint = true;
            self.editor = GameSettingsEditor::new(self.settings.clone());
            self.editor.set_boot_source(self.source.clone());
            self.editor
                .set_verification_group(self.capture_settings_group);
            self.editor.open();
            self.ctx.all_styles_mut(|style| style.animation_time = 0.0);
            self.held_keys.clear();
            self.keyboard = 0;
            self.input_release_gate.block();
        }
        let render_ms = render_started.elapsed().as_secs_f64() * 1000.0;
        let acquire_started = Instant::now();
        let Some(frame) = state.surface.acquire()? else {
            return Ok(());
        };
        let acquire_ms = acquire_started.elapsed().as_secs_f64() * 1000.0;
        self.ui_redraw_pending = false;
        let movie_texture = if self.movies.script_picture_pending_or_owned() {
            self.movies.texture()
        } else {
            None
        };
        let movie_picture = movie_texture.and(self.movies.picture_stamp());
        let menu_display = if self.settings.aspect_ratio == AspectRatio::Wide16x9 {
            lycoris_render::view::DisplayMode::SixteenNine
        } else {
            lycoris_render::view::DisplayMode::FourThree
        };
        let window_pixels = state.window.inner_size();
        let ratio = f64::from(menu_display.display_aspect());
        let menu_canvas = [
            (f64::from(window_pixels.height) * ratio)
                .min(f64::from(window_pixels.width))
                .round()
                .max(1.0) as u32,
            (f64::from(window_pixels.width) / ratio)
                .min(f64::from(window_pixels.height))
                .round()
                .max(1.0) as u32,
        ];
        let title_load_texture = self
            .title_load_menu
            .as_mut()
            .map(|menu| menu.render(state.surface.render_state(), menu_display, menu_canvas))
            .transpose()
            .map_err(|error| error.to_string())?;
        let field_save_texture = self
            .field_save_menu
            .as_mut()
            .map(|menu| menu.render(state.surface.render_state(), menu_display, menu_canvas))
            .transpose()
            .map_err(|error| error.to_string())?;
        let mut choose = None;
        let mut back_to_title = false;
        let mut startup_settings = false;
        let mut remember_changed = false;
        let mut input = state.input.take_egui_input(&state.window);
        input.events.append(&mut self.editor_events);
        let mut output = self.ctx.run_ui(input, |root| {
            let ctx = root.ctx().clone();
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(egui::Color32::BLACK))
                .show(root, |ui| {
                let available = ui.max_rect();
                let ratio = if self.settings.aspect_ratio == AspectRatio::Wide16x9 {
                    16.0 / 9.0
                } else {
                    4.0 / 3.0
                };
                let size = egui::vec2(
                    (available.height() * ratio).min(available.width()),
                    (available.width() / ratio).min(available.height()),
                );
                let picture = egui::Rect::from_center_size(available.center(), size);
                if self.source.is_none() {
                    let actions = crate::startup_screen::show(
                        ui,
                        self.startup_splash.as_ref(),
                        Some(&mut self.settings.remember_boot_source),
                        self.picker.is_none() && !self.editor.is_open(),
                    );
                    if actions.load_game { choose = Some(source_picker::SourceKind::Iso); }
                    startup_settings = actions.settings;
                    remember_changed = actions.remember_changed;
                } else {
                    if movie_texture.is_some() {
                        let display = if self.settings.aspect_ratio == AspectRatio::Wide16x9 {
                            lycoris_render::view::DisplayMode::SixteenNine
                        } else {
                            lycoris_render::view::DisplayMode::FourThree
                        };
                        ui.scope_builder(egui::UiBuilder::new().max_rect(picture), |ui| {
                            self.movies.central(ui, movie_view::MovieViewMode {
                                display,
                                picture_only: true,
                            });
                        });
                    } else if !self.logo_visible && let Some(texture) = self.presenter.texture() {
                        let target = crate::geometry_view::CaptureTarget::default();
                        let content=crate::picture_placement::content_rect(target.width,target.height,ratio).ok();
                        ui.scope_builder(egui::UiBuilder::new().max_rect(picture),|ui| {
                            crate::picture_placement::show(ui,texture,[target.width,target.height],picture.size(),ratio,content,egui::Sense::hover());
                        });
                    }
                    if self.logo_visible && let Some(logo) = &self.logo {
                        let scale = picture.height() / 448.0;
                        let rect = egui::Rect::from_center_size(picture.center(), egui::vec2(398.0, 62.0) * scale);
                        let texture_size = logo.size();
                        let uv = egui::Rect::from_min_max(
                            egui::pos2(1.0 / texture_size[0] as f32, 1.0 / texture_size[1] as f32),
                            egui::pos2(399.0 / texture_size[0] as f32, 63.0 / texture_size[1] as f32),
                        );
                        ui.painter().image(logo.id(), rect, uv, egui::Color32::WHITE);
                    }
                    ui.painter().rect_filled(picture, 0.0,
                        egui::Color32::from_black_alpha((self.black.clamp(0.0, 1.0) * 255.0) as u8));
                    if self.boot.state() == BootState::Init || !self.deferred_boot_picture.is_empty() {
                        crate::startup_screen::show(ui, self.startup_splash.as_ref(), None, false);
                    }
                    if let Some(texture) = field_save_texture.or(title_load_texture) {
                        ui.painter().image(texture,picture,egui::Rect::from_min_max(egui::pos2(0.0,0.0),egui::pos2(1.0,1.0)),egui::Color32::WHITE);
                    } else if let Some(endpoint) = self.endpoint {
                        let message = match endpoint {
                            TitleEndpoint::NewGame => "Starting New Game…",
                            TitleEndpoint::ContinueSelectionRequired => "Opening Load…",
                        };
                        ui.painter().text(picture.center(), egui::Align2::CENTER_CENTER, message,
                            egui::FontId::proportional(22.0), egui::Color32::WHITE);
                        let button_area = egui::Rect::from_center_size(
                            picture.center() + egui::vec2(0.0, 50.0), egui::vec2(160.0, 40.0));
                        ui.scope_builder(egui::UiBuilder::new().max_rect(button_area), |ui| {
                            back_to_title = ui.button("Back to Title").clicked();
                        });
                    }
                }
                if let Some(message) = self.runtime.as_ref().and_then(|runtime| runtime.game_status().unsupported_pause) {
                    ui.label(egui::RichText::new(format!("Accuracy pause: {message}")).color(egui::Color32::LIGHT_RED));
                }
            });
            // The picture fills CentralPanel. A label appended underneath can
            // be clipped completely, leaving an unexplained black native fade.
            if let Some(error) = &self.error {
                egui::Area::new(egui::Id::new("game-runtime-error"))
                    .anchor(egui::Align2::LEFT_TOP, egui::vec2(12.0, 48.0))
                    .show(&ctx, |ui| { egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.set_max_width(640.0);
                        ui.label(egui::RichText::new(error).color(egui::Color32::LIGHT_RED));
                    }); });
            }
            if let Some(message) = &self.state_io.message {
                egui::Area::new(egui::Id::new("lycostate-status"))
                    .anchor(egui::Align2::LEFT_TOP, egui::vec2(12.0, 12.0))
                    .show(&ctx, |ui| { egui::Frame::popup(ui.style()).show(ui, |ui| { ui.label(message); }); });
            }
            let settings_corner=egui::Rect::from_min_max(egui::pos2(root.max_rect().right()-120.0,root.max_rect().top()),egui::pos2(root.max_rect().right(),root.max_rect().top()+48.0));
            if self.source.is_some() && !self.editor.is_open() && ctx.input(|i|i.pointer.hover_pos().is_some_and(|p|settings_corner.contains(p))) {
                egui::Area::new(egui::Id::new("game-settings-access")).anchor(egui::Align2::RIGHT_TOP,egui::vec2(-12.0,12.0)).show(&ctx,|ui|{
                    if ui.button("Settings").clicked(){self.editor=GameSettingsEditor::new(self.settings.clone());self.editor.set_boot_source(self.source.clone());self.editor.open();self.held_keys.clear();self.keyboard=0;self.input_release_gate.block();}
                });
            }
            if self.battle_notice_visible {
                egui::Area::new(egui::Id::new("battle-unavailable")).anchor(egui::Align2::LEFT_BOTTOM,egui::vec2(12.0,-12.0)).show(&ctx,|ui|{egui::Frame::popup(ui.style()).show(ui,|ui|{ui.horizontal(|ui|{ui.label("Preview fallback: combat is unavailable. The field is reloaded without a battle result.");if ui.small_button("Dismiss").clicked(){self.battle_notice_visible=false;}});});});
            }
            self.editor.set_source_selection_enabled(self.source.is_none() && self.picker.is_none());
            if let Some(saved) = self.editor.show(&ctx, &self.devices) {
                self.settings = saved;
                self.held_keys.clear();
                self.input_release_gate.block();
                self.playback_settings.audio.device = self.settings.audio_device.clone();
                if let Some(manager) = &mut self.controllers
                    && let Err(error) = manager.select_device(self.settings.selected_device.clone()) {
                        self.controller_error = Some(error.to_string());
                }
                if let Some(runtime) = &self.runtime {
                    let _ = runtime.set_wide_display(self.settings.aspect_ratio == AspectRatio::Wide16x9);
                }
            }
            if let Some(kind) = self.editor.take_source_request() { choose = Some(kind); }
            if self.editor.is_open() {
                egui::Window::new("Keyboard and controller status").show(&ctx, |ui| {
                    ui.label("Configure keyboard and controller actions by section in Game settings. Bindings apply only to the current menu, dialogue, or overworld context.");
                    if let Some(error) = &self.controller_error {
                        ui.colored_label(egui::Color32::LIGHT_RED, error);
                    }
                });
            }
        });
        if remember_changed {
            if !self.settings.remember_boot_source {
                self.settings.boot_source = None;
            }
            self.editor = GameSettingsEditor::new(self.settings.clone());
            if self.persist_boot_source
                && let Err(error) = self.settings.save()
            {
                self.error = Some(format!("Could not save the Auto-Load setting: {error}"));
            }
        }
        if startup_settings {
            self.editor = GameSettingsEditor::new(self.settings.clone());
            self.editor.open();
            self.held_keys.clear();
            self.keyboard = 0;
            self.input_release_gate.block();
        }
        state
            .input
            .handle_platform_output(&state.window, output.platform_output);
        let primitives = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        let menu_picture = if self.title_load_menu.is_some() {
            title_load_texture.map(|texture| (self.load_menu_tick, texture))
        } else {
            None
        };
        let picture = menu_picture
            .or_else(|| self.presenter.uploaded_tick().zip(self.presenter.texture()))
            .or_else(|| {
                self.source
                    .is_none()
                    .then(|| {
                        self.startup_splash
                            .as_ref()
                            .map(|texture| (self.frames, texture.id()))
                    })
                    .flatten()
            });
        let included = picture.is_some_and(|(_, texture)| {
            state
                .surface
                .includes_picture(&primitives, output.pixels_per_point, texture)
        });
        let movie_included = movie_picture.is_some_and(|(_, texture)| {
            state
                .surface
                .includes_picture(&primitives, output.pixels_per_point, texture)
        });
        let saved_before = state.surface.saved_capture_ticks().len();
        let paint_seconds = state.surface.paint(
            frame,
            output.pixels_per_point,
            &primitives,
            &mut output.textures_delta,
            picture.filter(|_| {
                included && (capture_armed || menu_picture.is_some()) && !settings_first_paint
            }),
        )?;
        if self.capture_title_return
            && self.title_return_capture_armed
            && !self.field_mode
            && self.title_load_menu.is_none()
            && state.surface.saved_capture_ticks().len() > saved_before
            && let Some(runtime) = &self.runtime
        {
            let audio = runtime.audio_counters();
            eprintln!(
                "verification.title-return.capture picture_tick={:?} boot={:?} flags={:?} device={} attached={} muted={} {}",
                picture.map(|(tick, _)| tick),
                self.boot.state(),
                runtime.game_status().title_flags,
                audio.device,
                audio.attached,
                audio.muted,
                audio.summary()
            );
        }
        if self.field_mode && state.surface.saved_capture_ticks().len() > saved_before {
            if let Some((sample_tick, seed)) = self
                .runtime
                .as_ref()
                .and_then(|runtime| runtime.live_state())
            {
                // The live-state publication is periodic. Report its own tick;
                // never label it as the exact captured picture's actor pose.
                eprintln!(
                    "verification.field.position picture_tick={:?} sample_tick={} hero_position={:?}",
                    picture.map(|(tick, _)| tick),
                    sample_tick,
                    seed.state.config.hero_position().map(f32::from_bits)
                );
            } else {
                eprintln!(
                    "verification.field.position unavailable picture_tick={:?}",
                    picture.map(|(tick, _)| tick)
                );
            }
        }
        if self.cadence_rows < 24_000 && crate::metrics::cadence_probe::enabled() {
            crate::metrics::cadence_probe::record(
                "game_swap",
                &format!(
                    "{},{:?},{},{},{},{:.3},{:.3},{:.3},{:.3},{}",
                    self.frames,
                    self.boot.state(),
                    self.presenter.epoch(),
                    picture
                        .filter(|_| included)
                        .map_or(-1, |(tick, _)| tick as i64),
                    movie_picture
                        .filter(|_| movie_included)
                        .map_or(-1, |(frame, _)| frame as i64),
                    acquire_ms,
                    render_ms,
                    paint_seconds * 1000.0,
                    self.black,
                    u8::from(self.presenter.uploaded_native_camera())
                ),
            );
            crate::metrics::cadence_probe::record(
                "game_frame",
                &format!(
                    "{},{:.3},{}",
                    self.frames,
                    frame_started.elapsed().as_secs_f64() * 1000.0,
                    u8::from(self.editor.is_open())
                ),
            );
            self.cadence_rows += 1;
        }
        if let Some(runtime) = &mut self.runtime {
            runtime.preparation_feedback(frame_started.elapsed());
        }
        self.frames += 1;
        if included
            && menu_picture.is_some()
            && let Some(menu) = &mut self.title_load_menu
        {
            menu.acknowledge_painted();
        }
        if field_save_texture.is_some_and(|texture| {
            state
                .surface
                .includes_picture(&primitives, output.pixels_per_point, texture)
        }) && let Some(menu) = &mut self.field_save_menu
        {
            menu.acknowledge_painted();
        }
        if movie_included {
            self.last_movie_picture = movie_picture;
            if let Some(stamp) = movie_picture {
                self.movies.acknowledge_picture_painted(stamp);
            }
        } else if !self.movies.script_picture_pending_or_owned() {
            self.last_movie_picture = None;
        }
        // The verification editor gets one layout paint at the held picture
        // before capture; do not acknowledge/release that hold on its sizing frame.
        if let Some(tick) = self
            .presenter
            .mark_painted(included && !settings_first_paint && menu_picture.is_none())
            && let Some(runtime) = &mut self.runtime
        {
            self.present_pacer
                .record(self.frames as u32, runtime.epoch(), tick, None);
            runtime.poll_presented(runtime.epoch(), tick);
            runtime.sample_presented_audio(tick);
        }
        if state.window.fullscreen().is_some() != self.settings.fullscreen {
            state.window.set_fullscreen(
                self.settings
                    .fullscreen
                    .then_some(Fullscreen::Borderless(None)),
            );
        }
        if back_to_title {
            self.endpoint = None;
            self.boot = BootController::default();
            self.next_tick = Instant::now();
        }
        if let Some(kind) = choose
            && self.picker.is_none()
        {
            match source_picker::SourcePicker::open(std::path::Path::new(""), kind) {
                Ok(picker) => self.picker = Some(picker),
                Err(error) => self.error = Some(format!("Could not open the game picker: {error}")),
            }
        }
        Ok(())
    }
}
impl ApplicationHandler for Game {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let result = (|| -> Result<WindowState, String> {
            self.startup_splash = Some(self.ctx.load_texture(
                "Lycoris Tales startup splash",
                load_startup_splash()?,
                egui::TextureOptions::LINEAR,
            ));
            let requested_present_mode = crate::requested_present_mode()?;
            let window = Arc::new(
                events
                    .create_window(
                        Window::default_attributes()
                            .with_title("Lycoris Tales")
                            .with_visible(false)
                            .with_inner_size(LogicalSize::new(1280.0, 720.0)),
                    )
                    .map_err(|e| e.to_string())?,
            );
            let (surface, selection) = crate::backend_selection::select(
                crate::backend_selection::BackendRequest::Auto,
                |backend| {
                    let mut setup =
                        WgpuSetupCreateNew::from_display_handle(events.owned_display_handle());
                    setup.instance_descriptor.backends = backend.wgpu_backends();
                    setup.power_preference = egui_wgpu::wgpu::PowerPreference::HighPerformance;

                    if std::env::var_os("WGPU_DX12_USE_FRAME_LATENCY_WAITABLE_OBJECT").is_none() {
                        setup
                            .instance_descriptor
                            .backend_options
                            .dx12
                            .latency_waitable_object =
                            egui_wgpu::wgpu::Dx12UseFrameLatencyWaitableObject::DontWait;
                    }
                    eprintln!(
                        "game DX12 frame-latency policy: {:?}",
                        setup
                            .instance_descriptor
                            .backend_options
                            .dx12
                            .latency_waitable_object
                    );
                    let mut surface_config = WgpuConfiguration {
                        wgpu_setup: setup.into(),
                        ..Default::default()
                    };
                    surface_config.surface.desired_maximum_frame_latency =
                        std::env::var("LYCORIS_FRAME_LATENCY")
                            .ok()
                            .and_then(|value| value.parse::<u32>().ok())
                            .filter(|value| (1..=3).contains(value))
                            .or(Some(2));
                    if let Some(mode) = requested_present_mode {
                        surface_config.surface.present_mode = mode;
                    }
                    pollster::block_on(frame_surface::FrameSurface::new(
                        window.clone(),
                        surface_config,
                        RendererOptions {
                            msaa_samples: 4,
                            dithering: false,
                            ..Default::default()
                        },
                        self.captures.clone(),
                        false,
                    ))
                },
            )
            .map_err(|error| error.to_string())?;
            eprintln!("{}", selection.summary());
            self.present_pacer.configure(Some(surface.present_mode()))?;
            let adapter = surface.render_state().adapter.get_info();
            eprintln!(
                "game adapter: name={} backend={:?} device_type={:?}",
                adapter.name, adapter.backend, adapter.device_type
            );
            eprintln!(
                "game presentation: monitor_refresh_millihertz={:?} mode={:?} requested={} supported={:?} maximum_frame_latency={} audio_present_pacer={}",
                window
                    .current_monitor()
                    .and_then(|monitor| monitor.refresh_rate_millihertz()),
                surface.present_mode(),
                requested_present_mode.map_or_else(
                    || "AutoVsync (default)".to_owned(),
                    |mode| format!("{mode:?} (LYCORIS_PRESENT_MODE)"),
                ),
                surface.supported_present_modes(),
                surface.desired_maximum_frame_latency(),
                self.present_pacer.enabled,
            );
            let input = egui_winit::State::new(
                self.ctx.clone(),
                egui::ViewportId::ROOT,
                window.as_ref(),
                Some(window.scale_factor() as f32),
                window.theme(),
                Some(surface.max_texture_side()),
            );
            Ok(WindowState {
                window,
                input,
                surface,
            })
        })();
        match result {
            Ok(state) => {
                if let Ok(handle) = state.window.window_handle()
                    && let RawWindowHandle::Win32(handle) = handle.as_raw()
                {
                    match InputManager::new(handle.hwnd.get() as usize) {
                        Ok(manager) => self.controllers = Some(manager),
                        Err(error) => self.controller_error = Some(error.to_string()),
                    }
                }
                if let Some(manager) = &mut self.controllers
                    && let Err(error) = manager.select_device(self.settings.selected_device.clone())
                {
                    self.controller_error = Some(error.to_string());
                }
                self.window = Some(state);
                if let Some(path) = self.source.clone() {
                    self.attach(path);
                }
                // Keep device initialization off-screen. Try to paint before
                // showing; drivers that skip a hidden surface retry through
                // the normal event loop before source preparation can start.
                if let Err(error) = self.redraw() {
                    self.error = Some(error);
                    events.exit();
                    return;
                }
                if let Some(state) = &self.window {
                    state.window.set_visible(true);
                }
            }
            Err(error) => {
                self.error = Some(error);
                events.exit();
            }
        }
    }
    fn window_event(&mut self, events: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(state) = &mut self.window else {
            return;
        };
        if state.window.id() != id {
            return;
        }
        let response = state.input.on_window_event(&state.window, &event);
        if crate::request_redraw_from_event(response.repaint, &event) {
            self.ui_redraw_pending = true;
        }
        match event {
            WindowEvent::CloseRequested => events.exit(),
            WindowEvent::Resized(size) => state.surface.resize(size.width, size.height),
            WindowEvent::Focused(focused) => {
                self.focused = focused;
                self.input_release_gate.block();
                if !focused {
                    self.keyboard = 0;
                    self.held_keys.clear();
                    self.input_release_gate.block();
                    self.controller_applications.clear();
                }
            }
            WindowEvent::KeyboardInput { ref event, .. } => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    let key = format!("{code:?}");
                    if self.editor.is_open() && !self.editor.capturing() {
                        let resolved = game_actions::resolve(
                            InputContext::Menus,
                            &self.editor.draft_settings().keyboard_actions,
                            &[key.clone()],
                            &[],
                            &[],
                            &[],
                            0.15,
                            0.10,
                        );
                        for (bit, egui_key, native_key) in [
                            (16, egui::Key::ArrowUp, "ArrowUp"),
                            (64, egui::Key::ArrowDown, "ArrowDown"),
                            (128, egui::Key::ArrowLeft, "ArrowLeft"),
                            (32, egui::Key::ArrowRight, "ArrowRight"),
                            (16384, egui::Key::Enter, "Enter"),
                            (8192, egui::Key::Escape, "Escape"),
                        ] {
                            if resolved.held & bit != 0 && key != native_key {
                                self.editor_events.push(egui::Event::Key {
                                    key: egui_key,
                                    physical_key: None,
                                    pressed: event.state.is_pressed(),
                                    repeat: event.repeat,
                                    modifiers: Default::default(),
                                });
                            }
                        }
                    }
                    if event.state.is_pressed() {
                        if self.focused && !self.held_keys.contains(&key) {
                            self.held_keys.push(key.clone());
                        }
                        if !event.repeat && self.editor.capturing() {
                            self.editor.capture_keyboard(key);
                            self.held_keys.clear();
                            self.input_release_gate.block();
                        } else if !event.repeat && self.focused && !self.editor.is_open() {
                            let resolved = game_actions::resolve(
                                self.input_context,
                                &self.settings.keyboard_actions,
                                &[key],
                                &[],
                                &[],
                                &[],
                                0.15,
                                0.10,
                            );
                            for action in resolved.applications {
                                self.perform_application_action(action);
                            }
                        }
                    } else {
                        self.held_keys.retain(|k| k != &key);
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                if let Err(error) = self.redraw() {
                    eprintln!("game redraw: {error}");
                    self.error = Some(error);
                    events.exit();
                }
            }
            _ => {}
        }
        self.pause_if_needed();
        if self.smoke_frames.is_some_and(|limit| self.frames >= limit) {
            events.exit();
        }
    }
    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        if let Some(result) = self
            .picker
            .as_mut()
            .and_then(source_picker::SourcePicker::poll)
        {
            self.picker = None;
            match result {
                Ok(Some(path)) => self.attach(path),
                Ok(None) => {}
                Err(error) => self.error = Some(error.to_string()),
            }
        }
        let waiting_for_first_paint = self.frames == 0
            || self
                .pending_source_setup
                .as_ref()
                .is_some_and(|(_, queued_at)| self.frames <= *queued_at);
        if waiting_for_first_paint {
            if let Some(state) = &self.window {
                state.window.request_redraw();
            }
            events.set_control_flow(ControlFlow::WaitUntil(
                Instant::now() + crate::AudioPresentPacer::POLL_INTERVAL,
            ));
            return;
        }
        if let Some((path, _)) = self.pending_source_setup.take() {
            self.finish_source_setup(path);
        }
        self.poll_state_io();
        self.poll_normal_save();
        self.pause_if_needed();
        self.poll_playback();
        self.poll_field_save_menu();
        let context = if self.editor.is_open()
            || self.title_load_menu.is_some()
            || self.field_save_menu.is_some()
        {
            InputContext::Menus
        } else if !self.field_mode && self.boot.state() == BootState::TitleScript {
            InputContext::DebugEntry
        } else {
            self.runtime
                .as_ref()
                .map_or(InputContext::DialogueEvents, |r| {
                    r.game_status().input_context
                })
        };
        let previous_context = self.input_context;
        if context != previous_context {
            self.input_context = context;
        }
        let keyboard_input = game_actions::resolve(
            context,
            &self.settings.keyboard_actions,
            &self.held_keys,
            &[],
            &[],
            &[],
            0.15,
            0.10,
        );
        if context != previous_context {
            let previous = game_actions::resolve(
                previous_context,
                &self.settings.keyboard_actions,
                &self.held_keys,
                &[],
                &[],
                &[],
                0.15,
                0.10,
            );
            self.input_release_gate
                .context_changed(previous.held, keyboard_input.held);
        }
        self.keyboard = if self.focused && !self.editor.is_open() {
            self.input_release_gate.filter_held(keyboard_input.held)
        } else {
            0
        };
        if self.smoke_field {
            // A verification hold is a new input after the modal transition, not
            // a physical button held through it. Deliver neutral once first.
            if self.suppress_resume || !self.input_release_gate.allows() {
                self.keyboard = 0;
                self.scripted_field_sticks = [128; 4];
            } else if !self.field_mode && self.boot.state() == BootState::TitleScript {
                self.keyboard = if self.smoke_field_r2 {
                    lycoris_engine::pad::R2
                } else {
                    lycoris_engine::pad::R1
                };
            } else if self.field_mode {
                let tick = self
                    .runtime
                    .as_ref()
                    .map_or(0, |runtime| runtime.game_status().tick.0);
                let sample = self
                    .field_pad
                    .iter()
                    .filter(|(at, _, _)| *at <= tick)
                    .max_by_key(|(at, _, _)| *at);
                self.keyboard = sample.map_or(0, |(_, mask, _)| *mask);
                self.scripted_field_sticks = sample.map_or([128; 4], |(_, _, sticks)| *sticks);
            }
        }
        let verification_pad = if self.field_mode && !self.field_pad.is_empty() {
            Some(&self.field_pad)
        } else if !self.field_mode && self.title_load_menu.is_none() && !self.title_pad.is_empty() {
            Some(&self.title_pad)
        } else {
            None
        };
        if let Some(events) = verification_pad {
            let tick = self
                .runtime
                .as_ref()
                .map_or(0, |runtime| runtime.game_status().tick.0);
            let sample = events
                .iter()
                .filter(|(at, _, _)| *at <= tick)
                .max_by_key(|(at, _, _)| *at);
            self.keyboard = sample.map_or(0, |(_, mask, _)| *mask);
            self.scripted_field_sticks = sample.map_or([128; 4], |(_, _, sticks)| *sticks);
        }
        if let Some((start, end)) = self.scripted_cross {
            let tick = self
                .runtime
                .as_ref()
                .map_or(0, |runtime| runtime.game_status().tick.0);
            if tick >= start && tick < end {
                self.keyboard |= 0x4000;
            } else {
                self.keyboard &= !0x4000;
            }
        }
        let now = Instant::now();
        if self.smoke_cycles.is_some() && self.error.is_some() {
            events.exit();
            return;
        }
        if self
            .smoke_cycles
            .is_some_and(|cycles| self.completed_cycles >= cycles)
        {
            eprintln!(
                "game attract smoke passed: {} cycles",
                self.completed_cycles
            );
            events.exit();
            return;
        }
        if self.smoke_cycles.is_some() && now >= self.smoke_deadline {
            self.error = Some(format!(
                "Attract-loop smoke timed out after 900 seconds with {} completed cycles",
                self.completed_cycles
            ));
            events.exit();
            return;
        }
        if let Some(manager) = &mut self.controllers {
            if now >= self.next_devices {
                let refresh_started = Instant::now();
                match manager.refresh_devices() {
                    Ok(devices) => {
                        self.devices = devices
                            .into_iter()
                            .map(|device| ControllerDeviceView {
                                id: device.id,
                                name: device.name,
                                buttons: vec![
                                    false;
                                    device
                                        .available_buttons
                                        .iter()
                                        .max()
                                        .map_or(0, |i| i + 1)
                                ],
                                axes: vec![
                                    0.0;
                                    device.available_axes.iter().max().map_or(0, |i| i + 1)
                                ],
                                hats: vec![
                                    None;
                                    device.available_hats.iter().max().map_or(0, |i| i + 1)
                                ],
                                available_buttons: device.available_buttons,
                                available_axes: device.available_axes,
                                available_hats: device.available_hats,
                                connected: false,
                                xbox: device.kind == DeviceKind::Xbox,
                                sony: matches!(
                                    device.kind,
                                    DeviceKind::DualShock4 | DeviceKind::DualSense
                                ),
                            })
                            .collect();
                        if let Some(id) = &self.settings.selected_device
                            && !self.settings.profiles.iter().any(|p| &p.device_id == id)
                            && let Some(device) = self.devices.iter().find(|d| &d.id == id)
                        {
                            self.settings.profiles.push(ControllerProfile::built_in(
                                id.clone(),
                                device.xbox,
                                device.sony,
                            ));
                        }
                    }
                    Err(error) => self.controller_error = Some(error.to_string()),
                }
                crate::metrics::cadence_probe::record(
                    "game_controller_refresh",
                    &format!("{:.3}", refresh_started.elapsed().as_secs_f64() * 1000.0),
                );
                self.next_devices = now + Duration::from_secs(1);
            }
            let selected = if self.editor.is_open() {
                self.editor.draft_settings().selected_device.clone()
            } else {
                self.settings.selected_device.clone()
            };
            if manager.selected_device() != selected.as_deref() {
                self.keyboard = 0;
                self.input_release_gate.block();
                self.controller_applications.clear();
                let started = Instant::now();
                if let Err(error) = manager.select_device(selected) {
                    self.controller_error = Some(error.to_string());
                }
                if crate::metrics::cadence_probe::enabled() {
                    crate::metrics::cadence_probe::record(
                        "game_controller_select",
                        &format!("{:.3}", started.elapsed().as_secs_f64() * 1000.0),
                    );
                }
            }
            let was_connected = self.controller_connected;
            let poll_started = Instant::now();
            let mut raw = manager.poll();
            self.controller_connected = raw.connected;
            if raw.connected != was_connected {
                self.keyboard = 0;
                self.input_release_gate.block();
                self.controller_applications.clear();
            }
            if crate::metrics::cadence_probe::enabled() {
                crate::metrics::cadence_probe::record(
                    "game_controller_poll",
                    &format!(
                        "{:.3},{}",
                        poll_started.elapsed().as_secs_f64() * 1000.0,
                        u8::from(raw.connected)
                    ),
                );
            }
            if let Some(device) = self
                .devices
                .iter()
                .find(|d| Some(d.id.as_str()) == manager.selected_device())
            {
                for (index, value) in raw.buttons.iter_mut().enumerate() {
                    if !device.available_buttons.contains(&index) {
                        *value = false;
                    }
                }
                for (index, value) in raw.axes.iter_mut().enumerate() {
                    if !device.available_axes.contains(&index) {
                        *value = f32::NAN;
                    }
                } // Mapping rejects unavailable axes, including old trigger bindings.
                for (index, value) in raw.hats.iter_mut().enumerate() {
                    if !device.available_hats.contains(&index) {
                        *value = None;
                    }
                }
            } else {
                raw.connected = false;
            }
            if self.editor.is_open() && self.focused {
                let mut held = 0;
                if raw.connected
                    && let Some(profile) = self.editor.draft_settings().selected_profile()
                {
                    let bindings = profile.action_bindings();
                    held = game_actions::resolve(
                        InputContext::Menus,
                        &bindings,
                        &[],
                        &raw.buttons,
                        &raw.axes,
                        &raw.hats,
                        profile.stick_deadzone,
                        profile.trigger_deadzone,
                    )
                    .held;
                    if self.editor.capturing() || !self.input_release_gate.allows() {
                        held = 0;
                    }
                }
                let popup_open = egui::Popup::is_any_open(&self.ctx);
                for (bit, key, shift) in [
                    (
                        16,
                        if popup_open {
                            egui::Key::ArrowUp
                        } else {
                            egui::Key::Tab
                        },
                        !popup_open,
                    ),
                    (
                        64,
                        if popup_open {
                            egui::Key::ArrowDown
                        } else {
                            egui::Key::Tab
                        },
                        false,
                    ),
                    (128, egui::Key::ArrowLeft, false),
                    (32, egui::Key::ArrowRight, false),
                    (16384, egui::Key::Enter, false),
                    (8192, egui::Key::Escape, false),
                ] {
                    if (held ^ self.editor_held) & bit != 0 {
                        self.editor_events.push(egui::Event::Key {
                            key,
                            physical_key: None,
                            pressed: held & bit != 0,
                            repeat: false,
                            modifiers: egui::Modifiers {
                                shift,
                                ..Default::default()
                            },
                        });
                    }
                }
                self.editor_held = held;
            } else {
                self.editor_held = 0;
            }
            for device in &mut self.devices {
                device.connected = false;
                device.buttons.fill(false);
                device.axes.fill(0.0);
                device.hats.fill(None);
            }
            if let Some(device) = self
                .devices
                .iter_mut()
                .find(|d| Some(d.id.as_str()) == manager.selected_device())
            {
                device.connected = raw.connected;
                if raw.connected {
                    for &index in &device.available_buttons {
                        if let (Some(target), Some(value)) =
                            (device.buttons.get_mut(index), raw.buttons.get(index))
                        {
                            *target = *value;
                        }
                    }
                    for &index in &device.available_axes {
                        if let (Some(target), Some(value)) =
                            (device.axes.get_mut(index), raw.axes.get(index))
                        {
                            *target = *value;
                        }
                    }
                    for &index in &device.available_hats {
                        if let (Some(target), Some(value)) =
                            (device.hats.get_mut(index), raw.hats.get(index))
                        {
                            *target = *value;
                        }
                    }
                }
            }
            let mut held = if self.paused { 0 } else { self.keyboard };
            let mut sticks = if self.paused {
                [128; 4]
            } else {
                self.scripted_field_sticks
            };
            if raw.connected
                && !self.paused
                && let Some(profile) = self.settings.selected_profile()
            {
                let bindings = profile.action_bindings();
                let resolved = game_actions::resolve(
                    context,
                    &bindings,
                    &[],
                    &raw.buttons,
                    &raw.axes,
                    &raw.hats,
                    profile.stick_deadzone,
                    profile.trigger_deadzone,
                );
                if context != previous_context {
                    let previous = game_actions::resolve(
                        previous_context,
                        &bindings,
                        &[],
                        &raw.buttons,
                        &raw.axes,
                        &raw.hats,
                        profile.stick_deadzone,
                        profile.trigger_deadzone,
                    );
                    self.input_release_gate
                        .controller_context_changed(previous.held, resolved.held);
                }
                if self.focused {
                    held |= self
                        .input_release_gate
                        .filter_controller_held(resolved.held);
                    if self.input_release_gate.allows_movement() {
                        for (i, value) in resolved.sticks.iter().enumerate() {
                            sticks[i] = ((value + 1.0) * 127.5).round() as u8;
                        }
                    }
                }
            }
            let controller_input = self
                .settings
                .selected_profile()
                .filter(|_| raw.connected)
                .map(|profile| {
                    let bindings = profile.action_bindings();
                    game_actions::resolve(
                        context,
                        &bindings,
                        &[],
                        &raw.buttons,
                        &raw.axes,
                        &raw.hats,
                        profile.stick_deadzone,
                        profile.trigger_deadzone,
                    )
                })
                .unwrap_or_default();
            if self.focused && !self.editor.is_open() && self.input_release_gate.allows() {
                let pressed = controller_input
                    .applications
                    .iter()
                    .copied()
                    .filter(|a| !self.controller_applications.contains(a))
                    .collect::<Vec<_>>();
                self.controller_applications = controller_input.applications.clone();
                for action in pressed {
                    self.perform_application_action(action);
                }
                self.pause_if_needed();
            } else {
                self.controller_applications = controller_input.applications.clone();
            }
            let sample_allowed = self.input_release_gate.observe(
                keyboard_input.held,
                controller_input.held,
                controller_input.sticks,
            );
            if !self.paused {
                held = release_held_after_transition(
                    held,
                    &mut self.suppress_resume,
                    &mut self.blocked_held,
                );
            }
            let mut pressure = [
                32, 128, 16, 64, 4096, 8192, 16384, 32768, 1024, 2048, 256, 512,
            ]
            .map(|bit| if held & bit != 0 { 255 } else { 0 });
            if !self.paused && self.focused && sample_allowed {
                for (i, value) in controller_input.pressure.iter().enumerate() {
                    let bit = [
                        32, 128, 16, 64, 4096, 8192, 16384, 32768, 1024, 2048, 256, 512,
                    ][i];
                    if self.blocked_held & bit == 0
                        && self.input_release_gate.filter_controller_held(bit) != 0
                    {
                        pressure[i] = if keyboard_input.held & bit != 0 {
                            255
                        } else {
                            *value
                        };
                    }
                }
            }
            sticks =
                game_actions::keyboard_cursor_sticks(context, keyboard_input.held & held, sticks);
            self.pad.sample(
                raw.connected
                    || self.focused
                    || self.scripted_cross.is_some()
                    || self.smoke_field
                    || !self.title_pad.is_empty()
                    || !self.field_pad.is_empty(),
                held,
                sticks,
                pressure,
            );
            if self.paused {
                self.pad = Ps2PadState::default();
            }
        } else {
            self.input_release_gate
                .observe(keyboard_input.held, 0, [0.0; 4]);
            let held = if self.paused {
                0
            } else {
                release_held_after_transition(
                    self.keyboard,
                    &mut self.suppress_resume,
                    &mut self.blocked_held,
                )
            };
            let pressure = [
                32, 128, 16, 64, 4096, 8192, 16384, 32768, 1024, 2048, 256, 512,
            ]
            .map(|bit| if held & bit != 0 { 255 } else { 0 });
            self.pad.sample(
                self.focused
                    || self.scripted_cross.is_some()
                    || self.smoke_field
                    || !self.title_pad.is_empty()
                    || !self.field_pad.is_empty(),
                held,
                if self.paused {
                    [128; 4]
                } else {
                    game_actions::keyboard_cursor_sticks(
                        context,
                        keyboard_input.held & held,
                        self.scripted_field_sticks,
                    )
                },
                pressure,
            );
            if self.paused {
                self.pad = Ps2PadState::default();
            }
        }
        if !self.title_pad.is_empty() && !self.field_mode && self.title_load_menu.is_none() {
            let changed = self.verification_title_pad != Some(self.pad.held);
            if changed
                || self
                    .verification_title_diagnostic
                    .is_none_or(|last| now.duration_since(last) >= Duration::from_secs(2))
            {
                self.verification_title_diagnostic = Some(now);
                self.verification_title_pad = Some(self.pad.held);
                if let Some(runtime) = &self.runtime {
                    let status = runtime.game_status();
                    eprintln!(
                        "verification.title tick={} phase={:?} flags={:?} held=0x{:04x} pressed=0x{:04x} boot={:?} movie_owner={} movie_picture={} paused={} preparation={} first_picture={:?} error={:?} accuracy_pause={:?}",
                        status.tick.0,
                        status.phase,
                        status.title_flags,
                        self.pad.held,
                        self.pad.pressed,
                        self.boot.state(),
                        self.movies.has_script_owner(),
                        self.movies.script_picture_pending_or_owned(),
                        self.paused,
                        status.preparation_pending,
                        status.first_picture_pending,
                        self.error,
                        status.unsupported_pause
                    );
                } else {
                    eprintln!(
                        "verification.title no-runtime boot={:?} held=0x{:04x} paused={} error={:?}",
                        self.boot.state(),
                        self.pad.held,
                        self.paused,
                        self.error
                    );
                }
            }
        }
        self.pad_delivery.pending.accumulate_sample(self.pad);
        if !self.state_io.paused()
            && let Some(runtime) = &self.runtime
            && let Some(pad) = self.pad_delivery.next(runtime.epoch())
            && runtime.send(TransportCommand::Pad(pad)).is_ok()
        {
            self.pad_delivery.acknowledge(runtime.epoch(), pad);
        }
        if self.source.is_some() && self.error.is_none() && !self.paused {
            if !self.field_mode
                && self.boot.state() == BootState::TitleScript
                && !self.movies.has_script_owner()
                && let Some(source) = self.runtime.as_ref().and_then(|runtime| {
                    runtime
                        .game_status()
                        .title_flags
                        .development_entry(self.pad.held)
                })
            {
                self.enter_field(source);
            }
            if self.title_load_menu.is_none()
                && self.endpoint.is_some()
                && self.pad.pressed & (0x4000 | 0x2000 | 0x0008) != 0
            {
                self.endpoint = None;
                self.boot = BootController::default();
                self.next_tick = now;
            }
            if self.load_menu_pad.is_empty()
                && let Some(menu) = self.title_load_menu.as_mut()
            {
                menu.queue_pad(self.pad);
            }
            for _ in 0..8 {
                if now < self.next_tick {
                    break;
                }
                if self.title_load_menu.is_some() {
                    if self
                        .title_load_menu
                        .as_ref()
                        .is_some_and(|menu| menu.awaiting_close_paint())
                    {
                        self.next_tick = now;
                        break;
                    }
                    // Hold the completed source picture until the actual window PNG save returns.
                    if self
                        .load_menu_captures
                        .iter()
                        .any(|capture| capture.tick == self.load_menu_tick)
                        && self.window.as_ref().is_some_and(|window| {
                            !window
                                .surface
                                .saved_capture_ticks()
                                .contains(&self.load_menu_tick)
                        })
                    {
                        self.next_tick = now;
                        break;
                    }
                    if !self.load_menu_pad.is_empty() {
                        let sample = self
                            .load_menu_pad
                            .iter()
                            .filter(|(at, _, _)| *at <= self.load_menu_tick)
                            .max_by_key(|(at, _, _)| *at);
                        let held = sample.map_or(0, |(_, held, _)| *held);
                        let sticks = sample.map_or([128; 4], |(_, _, sticks)| *sticks);
                        self.load_menu_scripted_pad
                            .sample(true, held, sticks, [0; 12]);
                        self.title_load_menu
                            .as_mut()
                            .unwrap()
                            .queue_pad(self.load_menu_scripted_pad);
                    }
                    let action = self.title_load_menu.as_mut().unwrap().tick();
                    self.load_menu_tick += 1;
                    match action {
                        Ok(Some(action)) => {
                            if !self.load_menu_captures.is_empty()
                                && let Some(window) = &mut self.window
                            {
                                if !window.surface.pending_capture_ticks().is_empty() {
                                    self.error = Some(format!(
                                        "Load menu exited at tick{} before requested captures {:?}",
                                        self.load_menu_tick,
                                        window.surface.pending_capture_ticks()
                                    ));
                                    break;
                                }
                                if let Err(error) =
                                    window.surface.replace_verification_captures(&self.captures)
                                {
                                    self.error = Some(error);
                                    break;
                                }
                            }
                            eprintln!(
                                "verification.phase load-menu exit tick={}",
                                self.load_menu_tick
                            );
                            if let Some(mut menu) = self.title_load_menu.take() {
                                if matches!(&action, crate::title_load_menu::Action::Cancel) {
                                    match menu.take_return_audio() {
                                        Ok(Some(audio)) => {
                                            self.retained_title_audio = Some((audio, None))
                                        }
                                        Ok(None) => {}
                                        Err(error) => {
                                            self.error = Some(error.to_string());
                                            break;
                                        }
                                    }
                                }
                                if let Some(window) = &self.window {
                                    menu.retire(window.surface.render_state());
                                }
                            }
                            self.endpoint = None;
                            match action {
                                crate::title_load_menu::Action::Cancel => {
                                    // Desktop99-slot view omits the native port selector. Its
                                    // final Cancel resumes the captured title flags, not startup.
                                    if let Some(flags) = self.title_flags_before_cleanup.take() {
                                        self.title_resume_flags = Some(flags);
                                        self.title_return_capture_armed = self.capture_title_return;
                                        self.boot = BootController::return_from_load_menu();
                                        self.logo_visible = false;
                                        self.fade = None;
                                        self.black = 1.0;
                                        self.deferred_boot_picture.clear();
                                    } else {
                                        self.error = Some("Cannot resume title: original title flags were not captured".into());
                                    }
                                }
                                crate::title_load_menu::Action::Loaded(save, choice) => {
                                    self.enter_loaded_save_with_choice(save, choice)
                                }
                            }
                        }
                        Ok(None) => {}
                        Err(error) => {
                            self.error = Some(error.to_string());
                            break;
                        }
                    }
                } else {
                    self.boot_tick();
                }
                if !self.deferred_boot_picture.is_empty() {
                    self.next_tick = now;
                    break;
                }
                self.next_tick += Duration::from_nanos(16_666_667);
            }
        }
        self.recover_failed_startup();
        let admission = self.redraw_admission();
        if redraw_due(admission, now, self.next_ui_paint)
            && let Some(state) = &self.window
        {
            state.window.request_redraw();
        }
        events.set_control_flow(ControlFlow::WaitUntil(
            now + crate::AudioPresentPacer::POLL_INTERVAL,
        ));
    }
}
pub(crate) fn run() -> ExitCode {
    let args = Args::parse();
    if let Err(error) = lycoris_session_assets::preparation_service::Config::configure(
        args.map_preload.as_deref(),
        args.map_preload_budget_mib,
    ) {
        eprintln!("game: {error}");
        return ExitCode::FAILURE;
    }
    let mut game = Game::new(args);
    if game.scripted_cross.is_some_and(|(start, end)| end <= start) {
        eprintln!("game: --cross-release-tick must exceed --cross-tick");
        return ExitCode::FAILURE;
    }
    for capture in &game.captures {
        if capture.tick == 0
            || capture.path.exists()
            || capture.path.with_extension("json").exists()
        {
            eprintln!(
                "game capture: ticks must be positive and output files must be new: {}",
                capture.path.display()
            );
            return ExitCode::FAILURE;
        }
        if let Some(parent) = capture.path.parent()
            && let Err(error) = std::fs::create_dir_all(parent)
        {
            eprintln!("game capture directory: {error}");
            return ExitCode::FAILURE;
        }
    }
    let result = EventLoop::new().and_then(|events| events.run_app(&mut game));
    crate::metrics::cadence_probe::flush();
    if let Err(error) = result {
        eprintln!("game: {error}");
        return ExitCode::FAILURE;
    }
    if let Some(error) = &game.error {
        eprintln!("game: {error}");
        return ExitCode::FAILURE;
    }
    if let Some(window) = &game.window
        && !window.surface.pending_capture_ticks().is_empty()
    {
        eprintln!(
            "game: requested captures were not completed: {:?}",
            window.surface.pending_capture_ticks()
        );
        return ExitCode::FAILURE;
    }
    if let Some(error) = game.error {
        eprintln!("game: {error}");
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// Block only buttons that were down in the transition sample, until released.
fn release_held_after_transition(held: u16, pending: &mut bool, blocked: &mut u16) -> u16 {
    if *pending {
        // Movement is continuous across modal owners; only action buttons
        // are edge-isolated. Hard device/focus gates already suppress movement.
        *blocked = held & !0x00f0;
        *pending = false;
    }
    *blocked &= held;
    held & !*blocked
}

/// Field verification ticks belong to the field session, never the title warmup.
fn capture_phase_armed(field_verification: bool, field_session: bool) -> bool {
    !field_verification || field_session
}

#[cfg(test)]
#[path = "../tests/unit/game/tests.rs"]
mod tests;

impl Game {
    fn perform_application_action(&mut self, action: ApplicationAction) {
        match action {
            ApplicationAction::Settings => {
                if !self.editor.is_open() {
                    self.editor = GameSettingsEditor::new(self.settings.clone());
                    self.editor.set_boot_source(self.source.clone());
                    self.editor.open();
                    self.held_keys.clear();
                    self.keyboard = 0;
                    self.input_release_gate.block();
                }
            }
            ApplicationAction::SaveState => self.begin_state_save(),
            ApplicationAction::LoadState => self.begin_state_load(),
            ApplicationAction::Pause => self.toggle_state_pause(),
            ApplicationAction::Fullscreen => self.settings.fullscreen = !self.settings.fullscreen,
        }
    }
}
