//! Separate game window; the viewer's workspaces and controls do not own this loop.
use crate::game_actions::{self, ApplicationAction};
use crate::game_settings::ControllerDeviceView;
use crate::settings_service::{SettingsOverrides, SettingsService, SettingsSession};
use crate::{
    audio_lane, config, cutscene_view, frame_surface,
    game_settings::{AspectRatio, ControlsEditor, GameSettings},
    media_output, movie_view,
    playback::{PlayRequest, PlaybackPhase, TransportCommand},
    presentation, source_picker,
};
use lycoris_engine::pad::InputContext;
#[path = "game_menu_input.rs"]
mod menu_input;
#[path = "game_native_reset.rs"]
mod native_reset;
#[path = "game_playtest.rs"]
mod playtest;
#[path = "game_settings_host.rs"]
mod settings_host;
#[path = "game_lycostate.rs"]
mod states;
#[path = "game_touch_bar.rs"]
mod touch_bar;
#[path = "game_vibration.rs"]
mod vibration;
#[path = "game_window_icon.rs"]
mod window_icon;
use clap::Parser;
use egui_wgpu::{RendererOptions, WgpuConfiguration, WgpuSetupCreateNew};
use egui_winit::winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{KeyCode, ModifiersState, PhysicalKey},
    window::{Fullscreen, Window, WindowId},
};
use lycoris_engine::{
    boot::{BootController, BootFeedback, BootRequest, BootState, TitleEndpoint},
    pad::Ps2PadState,
};
use lycoris_input_windows::InputManager;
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
    /// Graphics backend for this launch. Auto tries Vulkan, then Direct3D 12,
    /// on Windows, and Metal on macOS and iOS.
    #[arg(long, value_enum, default_value = "auto")]
    backend: crate::backend_selection::BackendRequest,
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
    /// Verification: hold the game's debug R1 input when title becomes active.
    #[arg(long, requires = "game_path")]
    smoke_field: bool,
    /// Verification: use the existing R2 debug-room title entry.
    #[arg(long, requires = "smoke_field")]
    smoke_field_r2: bool,
    /// Verification: source-authored FILE/SCRIPT after the executed R2 initializer.
    #[arg(long, hide = true, value_parser = parse_field_event, requires = "smoke_field_r2", conflicts_with = "smoke_field_map")]
    smoke_field_event: Option<(u16, u16)>,
    /// Verification-only entry map; retains the executed R1/R2 profile.
    #[arg(long, requires = "smoke_field")]
    smoke_field_map: Option<u32>,
    /// Authored RLF2 stand for the verification entry map (default 1).
    #[arg(long, requires = "smoke_field_map")]
    smoke_field_stand: Option<u32>,
    /// Verification-only initial field clock, HH:MM (natural transition still runs).
    #[arg(long, value_parser = parse_field_clock, requires = "smoke_field")]
    smoke_field_clock: Option<u16>,
    /// Verification-only pad samples: tick:mask[:left-x:left-y[:right-x:right-y]],
    /// raw pad bytes.
    #[arg(long, value_delimiter = ',', value_parser = parse_field_pad, requires = "game_path")]
    field_pad: Vec<(u64, u16, [u8; 4])>,
    /// Verification transitions in executed title ticks, with explicit releases.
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
    /// Explicit display aspect; otherwise honor the saved choice (default 16:9).
    #[arg(long, value_parser = ["4:3", "16:9"])]
    aspect_ratio: Option<String>,
    /// Fit to window: the game runs as 16:9 and the picture fills the window.
    #[arg(long, hide = true, conflicts_with = "aspect_ratio")]
    fit_window: bool,
    /// Verification: the window's initial client size in points, WxH.
    #[arg(long, hide = true, value_parser = parse_window_size)]
    window_size: Option<(f64, f64)>,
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
    /// Record accuracy issues and replay states, and show an on-screen notice
    /// when unimplemented behavior is skipped.
    #[arg(long)]
    playtest: bool,
    /// Parent folder for playtest reports and their shared known-issue catalog.
    #[arg(long, requires = "playtest")]
    playtest_dir: Option<PathBuf>,
    /// Verification-only marks at completed field/title ticks (uses the real F8 path).
    #[arg(long, hide = true, value_delimiter = ',', requires = "playtest")]
    playtest_mark_ticks: Vec<u64>,
    /// Verification-only marks after an actual presented authored movie frame.
    #[arg(long, hide = true, value_delimiter = ',', requires = "playtest")]
    playtest_mark_movie_frames: Vec<u64>,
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
    /// Verification: open the ordinary application settings entry once ready.
    #[arg(long, hide = true)]
    settings_open: bool,
    /// Wait for an authored movie picture before the verification settings entry.
    #[arg(long, hide = true, requires = "settings_open")]
    settings_open_in_movie: bool,
    /// Exit after the post-return verification sample, including a paused caller.
    #[arg(long, hide = true)]
    settings_exit_after_return: bool,
    /// Verification inputs on the settings UI clock, independent of paused world ticks.
    #[arg(long, hide = true, value_delimiter = ',', value_parser = parse_field_pad)]
    settings_pad: Vec<(u64, u16, [u8; 4])>,
    #[arg(
        long,
        hide = true,
        value_delimiter = ',',
        requires = "settings_capture_dir"
    )]
    settings_capture_ticks: Vec<u64>,
    #[arg(long, hide = true, requires = "settings_capture_ticks")]
    settings_capture_dir: Option<PathBuf>,
    #[arg(long, requires = "game_path")]
    smoke_cycles: Option<u64>,
    /// Verification-only Cross hold, measured in executed title simulation ticks.
    #[arg(long, requires_all = ["cross_release_tick", "game_path"])]
    cross_tick: Option<u64>,
    #[arg(long, requires = "cross_tick")]
    cross_release_tick: Option<u64>,
    /// Enable the development Select debug menu and its processing-status overlay.
    #[arg(long)]
    debug_menu: bool,
    /// Debug launches: Jack casts a KH2 spell, tick:spell:level (spell 0-5,
    /// level 1-3), once a cast can start from that game tick.
    #[arg(long, hide = true, value_delimiter = ',', value_parser = parse_kh2_cast, requires = "debug_menu")]
    kh2_cast: Vec<(u64, u8, u8)>,
    /// Debug launches: Jack's limit, tick:start or tick:command (a command
    /// its prompt offers), each once it is taken from that game tick.
    #[arg(long, hide = true, value_delimiter = ',', value_parser = parse_kh2_limit, requires = "debug_menu")]
    kh2_limit: Vec<(u64, u16)>,
    /// Keep the Data Feed on for this launch whatever the setting says.
    #[arg(long, hide = true)]
    data_feed: bool,
    /// Ignore optional mods for this launch. Lycoris Hearts is always required.
    #[arg(long)]
    no_mods: bool,
    /// Verification: keep the mods folder on in a launch that would switch it
    /// off (a state saved with mods loads only with those mods active).
    #[arg(long, hide = true, conflicts_with = "no_mods")]
    with_mods: bool,
}

impl Args {
    /// Whether this launch loads optional mods. Off for `--no-mods` and for every
    /// verification, capture or scripted run (smoke runs, captures, scripted
    /// pad and settings input, state saves and loads, game-slot saves and
    /// playtest marks), so optional changes stay out of captures.
    /// Optional mods stay on for ordinary launches and for `--playtest`,
    /// `--continue-slot`, `--debug-menu`, `--game-path`, `--window-size` and
    /// the display, save-folder and preload options, and for any launch with
    /// `--with-mods` (checking a state the user saved with mods).
    fn mods_allowed(&self) -> bool {
        let verification = self.smoke_field
            || self.smoke_frames.is_some()
            || self.smoke_cycles.is_some()
            || !self.capture_ticks.is_empty()
            || self.capture_dir.is_some()
            || !self.load_menu_capture_ticks.is_empty()
            || self.load_menu_capture_dir.is_some()
            || !self.settings_capture_ticks.is_empty()
            || self.settings_capture_dir.is_some()
            || !self.field_pad.is_empty()
            || !self.title_pad.is_empty()
            || !self.load_menu_pad.is_empty()
            || !self.settings_pad.is_empty()
            || self.settings_open
            || self.settings_exit_after_return
            || self.cross_tick.is_some()
            || self.save_state.is_some()
            || self.load_state.is_some()
            || self.save_game_slot.is_some()
            || !self.playtest_mark_ticks.is_empty()
            || !self.playtest_mark_movie_frames.is_empty();
        !self.no_mods && (self.with_mods || !verification)
    }
}
fn parse_field_event(value: &str) -> Result<(u16, u16), String> {
    let (file, script) = value
        .split_once('/')
        .ok_or_else(|| "field event must be FILE/SCRIPT".to_owned())?;
    let file = file
        .parse::<u16>()
        .map_err(|_| "invalid field event file".to_owned())?;
    let script = script
        .parse::<u16>()
        .map_err(|_| "invalid field event script".to_owned())?;
    if file == 0 {
        return Err("field event file must be nonzero".to_owned());
    }
    Ok((file, script))
}

fn parse_window_size(value: &str) -> Result<(f64, f64), String> {
    let (width, height) = value
        .split_once(['x', 'X'])
        .ok_or_else(|| "window size must be WIDTHxHEIGHT".to_owned())?;
    let parse = |text: &str| {
        text.trim()
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite() && (64.0..=16384.0).contains(value))
            .ok_or_else(|| format!("window size {value} is out of range"))
    };
    Ok((parse(width)?, parse(height)?))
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

fn parse_kh2_cast(value: &str) -> Result<(u64, u8, u8), String> {
    let parts: Vec<_> = value.split(':').collect();
    let [tick, spell, level] = parts.as_slice() else {
        return Err("expected tick:spell:level".into());
    };
    let tick = tick.parse().map_err(|_| "invalid cast tick")?;
    let spell: u8 = spell.parse().map_err(|_| "invalid spell")?;
    let level: u8 = level.parse().map_err(|_| "invalid spell level")?;
    if spell > 5 || !(1..=3).contains(&level) {
        return Err("spell 0-5 and level 1-3".into());
    }
    Ok((tick, spell, level))
}

fn parse_kh2_limit(value: &str) -> Result<(u64, u16), String> {
    let Some((tick, command)) = value.split_once(':') else {
        return Err("expected tick:start or tick:command".into());
    };
    let tick = tick.parse().map_err(|_| "invalid limit tick")?;
    let command = match command {
        "start" => 0,
        command => match command.parse::<u16>() {
            Ok(command) if command > 0 => command,
            _ => return Err("invalid limit command".into()),
        },
    };
    Ok((tick, command))
}

fn parse_field_pad(value: &str) -> Result<(u64, u16, [u8; 4]), String> {
    let parts: Vec<_> = value.split(':').collect();
    if !matches!(parts.len(), 2 | 4 | 6) {
        return Err("expected tick:mask[:left-x:left-y[:right-x:right-y]]".into());
    }
    let tick = parts[0].parse().map_err(|_| "invalid pad tick")?;
    let mask = if let Some(hex) = parts[1].strip_prefix("0x") {
        u16::from_str_radix(hex, 16)
    } else {
        parts[1].parse()
    }
    .map_err(|_| "invalid PS2 button mask")?;
    let mut sticks = [128; 4];
    if parts.len() >= 4 {
        sticks[0] = parts[2].parse().map_err(|_| "invalid left stick X byte")?;
        sticks[1] = parts[3].parse().map_err(|_| "invalid left stick Y byte")?;
    }
    if parts.len() == 6 {
        sticks[2] = parts[4].parse().map_err(|_| "invalid right stick X byte")?;
        sticks[3] = parts[5].parse().map_err(|_| "invalid right stick Y byte")?;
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

/// Development event entry keeps the seed, records and flags of the executed
/// R2 initializer. It is an explicit source fixture, not a story continuation.
pub(crate) fn verification_event_seed(
    assets: &lycoris_session_assets::SourceAssets,
    file: u16,
    script: u16,
) -> std::io::Result<lycoris_engine::game_state::SessionSeed> {
    let (mut seed, report) = assets.session_initializer_assets()?.debug_r2_executed()?;
    if !report.finished || file == 0 {
        return Err(std::io::Error::other(
            "verification event requires a finished R2 initializer and nonzero file",
        ));
    }
    let ready = seed
        .ready_mut()
        .ok_or_else(|| std::io::Error::other("verification event seed is not ready"))?;
    ready.entry.active_map = None;
    ready.state.config.set_startup_script(file, script);
    eprintln!(
        "FIELD_VERIFY_EVENT file={file} script={script} initializer=debug-r2 development=true"
    );
    Ok(seed)
}

fn game_presenter(aspect: AspectRatio) -> presentation::Presenter {
    let mut presenter = presentation::Presenter::with_script_camera();
    presenter.display = aspect.display_mode();
    crate::geometry_view::set_fit_window(aspect.fit_window());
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
/// Windowed, borderless on the current monitor, or exclusive at the
/// monitor's own size and the highest refresh rate that shows every picture
/// for the same number of refreshes (120 Hz on a 144 Hz monitor), else its
/// highest. Changes the window only when its mode differs.
pub(crate) fn apply_window_mode(window: &Window, settings: &crate::game_settings::GameSettings) {
    if !crate::game_settings::WINDOW_MODE_SETTING {
        return;
    }
    let current = window.fullscreen();
    let matches = match (&current, settings.fullscreen, settings.exclusive_fullscreen) {
        (None, false, _) => true,
        (Some(Fullscreen::Borderless(_)), true, false) => true,
        (Some(Fullscreen::Exclusive(_)), true, true) => true,
        _ => false,
    };
    if matches {
        return;
    }
    let mode = if !settings.fullscreen {
        None
    } else if settings.exclusive_fullscreen
        && let Some(monitor) = window.current_monitor()
    {
        let size = monitor.size();
        monitor
            .video_modes()
            .filter(|mode| mode.size() == size)
            .max_by_key(|mode| {
                crate::frame_pacing::exclusive_mode_rank(
                    mode.refresh_rate_millihertz(),
                    mode.bit_depth(),
                )
            })
            .map_or(Some(Fullscreen::Borderless(Some(monitor))), |mode| {
                Some(Fullscreen::Exclusive(mode))
            })
    } else {
        Some(Fullscreen::Borderless(None))
    };
    window.set_fullscreen(mode);
}
/// This window as the file chooser portal names an X11 window: `x11:` and its
/// id in hex. None on Wayland, where the portal wants an xdg-foreign handle
/// that winit does not provide.
#[cfg(target_os = "linux")]
fn portal_parent(window: &Window) -> Option<String> {
    let handle = window.window_handle().ok()?;
    let xid = match handle.as_raw() {
        RawWindowHandle::Xlib(handle) => u32::try_from(handle.window).ok()?,
        RawWindowHandle::Xcb(handle) => handle.window.get(),
        _ => return None,
    };
    Some(source_picker::SourcePicker::x11_parent(xid))
}
/// The controller a refresh switches to: the newest one plugged in, else the
/// first one left when the selected controller was unplugged. The first
/// refresh keeps the saved choice when it is attached.
fn hot_plug_target<'a>(
    known: Option<&[String]>,
    devices: &'a [ControllerDeviceView],
    selected: Option<&str>,
) -> Option<&'a ControllerDeviceView> {
    let added = known.and_then(|known| {
        devices
            .iter()
            .rev()
            .find(|device| !known.contains(&device.id))
    });
    let target = added.or_else(|| {
        selected
            .filter(|id| !devices.iter().any(|device| device.id == *id))
            .and_then(|_| devices.first())
    })?;
    (selected != Some(target.id.as_str())).then_some(target)
}
/// With the touch controls (iOS), which are always attached, a controller
/// becomes the selection by being pressed, not by appearing: the Simulator
/// lists a "Gamepad" that comes and goes on its own. A tap on the game, or
/// the selected controller going away, hands it back to the touch controls.
fn touch_hot_plug_target<'a>(
    devices: &'a [ControllerDeviceView],
    selected: Option<&str>,
    pressed: Option<&str>,
    tapped: bool,
) -> Option<&'a ControllerDeviceView> {
    let touch = devices
        .iter()
        .find(|device| device.id == crate::touch_overlay::DEVICE_ID)?;
    let gone = selected.is_some_and(|id| !devices.iter().any(|device| device.id == id));
    let target = match pressed.and_then(|id| devices.iter().find(|device| device.id == id)) {
        Some(pad) => pad,
        None if tapped || gone => touch,
        None => return None,
    };
    (selected != Some(target.id.as_str())).then_some(target)
}
fn load_startup_splash() -> Result<egui::ColorImage, String> {
    let mut decoder = zune_jpeg::JpegDecoder::new(std::io::Cursor::new(include_bytes!(
        "../assets/startup-splash.jpg"
    )));
    let pixels = decoder.decode().map_err(|error| error.to_string())?;
    let (width, height) = decoder
        .dimensions()
        .ok_or_else(|| "Startup splash has no dimensions".to_owned())?;
    let size = [width, height];
    match pixels.len().checked_div(width * height) {
        Some(3) => Ok(egui::ColorImage::from_rgb(size, &pixels)),
        Some(4) => Ok(egui::ColorImage::from_rgba_unmultiplied(size, &pixels)),
        _ => Err("Startup splash must be an RGB JPEG".to_owned()),
    }
}

/// A game the startup screen holds back while its upscaled textures are
/// prepared, since `started`.
struct UpscaleFlow {
    path: PathBuf,
    cache: PathBuf,
    bake: crate::upscaled::Bake,
    started: Instant,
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
/// Picture pacing lines are written only on a `--playtest` launch.
fn log_picture_skip(change: Option<crate::frame_pacing::PictureSkipChange>) {
    use crate::frame_pacing::PictureSkipChange;
    if !crate::accuracy_log::session_notes_enabled() {
        return;
    }
    match change {
        Some(PictureSkipChange::On { ticks_per_second }) => eprintln!(
            "picture skip: on; the screen held the game to {ticks_per_second:.1} ticks a second, so every second picture is drawn unseen"
        ),
        Some(PictureSkipChange::NoGain { ticks_per_second }) => eprintln!(
            "picture skip: off; {ticks_per_second:.1} ticks a second with skipping is no faster, so the screen is not what holds the game"
        ),
        Some(PictureSkipChange::Probe) => {
            eprintln!("picture skip: the screen has room again; showing every picture")
        }
        None => {}
    }
}
// Input wakes can arrive far faster than 60 Hz. They mark the UI dirty but do
// not admit additional GPU submissions, including OS-generated RedrawRequested.
fn redraw_due(
    admission: crate::frame_pacing::RedrawAdmission,
    now: Instant,
    deadline: Instant,
) -> bool {
    admission != crate::frame_pacing::RedrawAdmission::Wait && now >= deadline
}
fn next_redraw_deadline(previous: Instant, now: Instant) -> Instant {
    let period = Duration::from_nanos(16_666_667);
    let next = previous + period;
    if next > now { next } else { now + period }
}

#[derive(Debug, PartialEq, Eq)]
enum RedrawDispatch {
    Wait,
    Request,
    DrawNow,
}

fn redraw_dispatch(
    admission: crate::frame_pacing::RedrawAdmission,
    now: Instant,
    deadline: Instant,
    ios: bool,
    hidden: bool,
) -> RedrawDispatch {
    if !redraw_due(admission, now, deadline) {
        RedrawDispatch::Wait
    } else if ios || hidden {
        // On iOS winit drains queued redraws *before* AboutToWait. Waiting
        // for another UIKit draw can cost a full refresh after an interruption,
        // filling the ordered picture queue and holding the audio timeline.
        // Hidden windows may never receive a redraw event at all.
        RedrawDispatch::DrawNow
    } else {
        RedrawDispatch::Request
    }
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

/// What says the window cannot be seen: the system's occlusion event, the
/// surface's last acquisition, and minimisation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct HiddenSignals {
    event: bool,
    surface: bool,
    minimised: bool,
}

impl HiddenSignals {
    fn any(self) -> bool {
        self.event || self.surface || self.minimised
    }
}

/// A span in which the window could not be seen: the pictures retired
/// unseen, for its log lines.
#[derive(Debug)]
struct HiddenSpan {
    since: Instant,
    world_tick: u64,
    game_pictures: u64,
    movie_pictures: u64,
    /// The first and last game picture ticks retired unseen.
    ticks: Option<(u64, u64)>,
}

impl HiddenSpan {
    fn new(world_tick: u64) -> Self {
        Self {
            since: Instant::now(),
            world_tick,
            game_pictures: 0,
            movie_pictures: 0,
            ticks: None,
        }
    }

    fn retired_game_picture(&mut self, tick: u64) {
        self.game_pictures = self.game_pictures.saturating_add(1);
        self.ticks = Some(self.ticks.map_or((tick, tick), |(first, _)| (first, tick)));
    }
}

/// A hidden span that has ended; its line waits for the first paint back.
#[derive(Debug)]
struct EndedHiddenSpan {
    span: HiddenSpan,
    duration: Duration,
    world_tick: u64,
}

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

fn hidden_start_line(world_tick: u64, signals: HiddenSignals) -> String {
    format!(
        "window.hidden: on at world tick {world_tick} (occluded event {}, surface occluded {}, minimised {})",
        yes_no(signals.event),
        yes_no(signals.surface),
        yes_no(signals.minimised)
    )
}

fn hidden_end_line(ended: &EndedHiddenSpan, first_painted: Option<u64>) -> String {
    let span = &ended.span;
    format!(
        "window.hidden: off after {:.2} s; {} game picture(s) and {} movie picture(s) retired unseen (ticks {}); world tick {} -> {}; first painted tick {}",
        ended.duration.as_secs_f64(),
        span.game_pictures,
        span.movie_pictures,
        span.ticks.map_or_else(
            || "none".to_owned(),
            |(first, last)| format!("{first}..{last}")
        ),
        span.world_tick,
        ended.world_tick,
        first_painted.map_or_else(|| "none".to_owned(), |tick| tick.to_string())
    )
}

struct Game {
    backend: crate::backend_selection::BackendRequest,
    captures: Vec<frame_surface::WindowCaptureRequest>,
    capture_settings: bool,
    capture_settings_group: game_actions::ActionGroup,
    ctx: egui::Context,
    window: Option<WindowState>,
    source: Option<PathBuf>,
    pending_source_setup: Option<(PathBuf, u64)>,
    picker: Option<source_picker::SourcePicker>,
    /// The iOS game library as last read; `None` until read, or after an
    /// import or removal.
    library: Option<Vec<crate::game_library::LibraryEntry>>,
    /// A library game whose Remove was tapped once.
    library_remove: Option<PathBuf>,
    /// Settings' Change Game… was confirmed: unload once Settings has
    /// finished closing ([`Game::follow_change_game`]).
    change_game_requested: bool,
    /// Settings → Mods' restart was confirmed: load the current game again
    /// once Settings has finished closing ([`Game::follow_change_game`]).
    restart_game_requested: bool,
    /// The upscaled textures' bake, while a game waits on it
    /// ([`Game::hold_for_upscaled_textures`]).
    upscale_flow: Option<UpscaleFlow>,
    /// Games whose bake was stopped or could not run: they load with their
    /// own textures for the rest of this run.
    upscale_declined: std::collections::BTreeSet<PathBuf>,
    /// Settings' restart was confirmed: load the game again once Settings
    /// has finished closing.
    upscale_reload: bool,
    /// The next load may prepare the textures: only a choice confirmed in
    /// Settings starts a bake, never a load by itself.
    upscale_prepare: bool,
    /// The next load makes the cache again from nothing.
    upscale_rebuild: bool,
    /// A cache being deleted.
    upscale_removal: Option<crate::upscaled::Removal>,
    /// A cache to delete once the game drawing from it has unloaded.
    upscale_remove_pending: Option<PathBuf>,
    /// The setting as last seen with Settings closed.
    upscale_seen: crate::config::UpscaledTextures,
    /// What the loaded game's cache holds, read while Settings is open;
    /// `None` once a change may have altered it.
    upscale_disk: Option<(PathBuf, Option<crate::upscaled::DiskUse>)>,
    settings: GameSettings,
    controls_editor: ControlsEditor,
    settings_service: Option<SettingsService>,
    settings_session: Option<SettingsSession>,
    native_settings: crate::native_settings::NativeSettings,
    settings_tick: u64,
    settings_open_verification: bool,
    settings_open_in_movie: bool,
    settings_exit_after_return: bool,
    settings_return_verified: bool,
    verification_frame_diagnostic: Option<Instant>,
    settings_pad: Vec<(u64, u16, [u8; 4])>,
    settings_captures: Vec<frame_surface::WindowCaptureRequest>,
    settings_scripted_held: settings_host::ControllerNavigation,
    /// The left stick while the speaker room is up (x right, y down).
    settings_stick: [f32; 2],
    /// Speaker Settings fades the BGM out and back: the Music bus scale.
    settings_music_duck: f32,
    settings_audio_devices: Vec<String>,
    settings_audio_status: Option<String>,
    settings_output_status: Option<String>,
    settings_alternate_audio: Option<crate::audio_language::ValidatedAudioSource>,
    settings_audio_validation: Option<settings_host::AudioSourceValidation>,
    settings_audio: Option<crate::settings_audio::SettingsAudio>,
    settings_audio_paused: bool,
    settings_audio_next_tick: Instant,
    settings_finishing: Option<crate::settings_service::SettingsOutcome>,
    settings_return_probe: Option<Instant>,
    settings_picture_refresh: Option<Receiver<Result<(), String>>>,
    settings_refresh_picture: Option<(u64, u64)>,
    settings_font_cuts: Vec<lycoris_render::font_glyphs::TektonCut>,
    settings_picker: Option<(
        crate::native_settings::NativeSettingsPicker,
        source_picker::SourcePicker,
    )>,
    settings_close_intent: crate::settings_service::CloseIntent,
    camp_settings_request: Option<(u64, lycoris_engine::world::game_mode::CampSettingsRequest)>,
    completed_camp_settings: Option<(u64, lycoris_engine::world::game_mode::CampSettingsRequest)>,
    settings_completion: Option<(
        crate::settings_service::SettingsOutcome,
        Receiver<Result<(), String>>,
    )>,
    playback_settings: config::AppSettings,
    /// Fit to window's picture-size follower.
    fit_target: FitTarget,
    /// The language of the loaded game's own voices, once identified
    /// (`audio_language::voice_language`): its build's, except an UNDUB disc.
    active_voice_language: Option<crate::audio_language::AudioLanguage>,
    /// `--window-size`, the first window's client size in points.
    initial_window: Option<(f64, f64)>,
    /// Fit to window's eased event bars.
    event_bars: EventBars,
    /// The Event Skip prompt's timers and the black cover of a running skip.
    event_skip_prompt: crate::event_skip_prompt::EventSkipPrompt,
    event_skip_cover: crate::event_skip_prompt::EventSkipCover,
    /// The running figure on the cover.
    event_skip_runner: crate::event_skip_prompt::EventSkipRunner,
    /// The worker reports a skip running, as last read for a redraw.
    event_skip_running: bool,
    /// A skip asked for and waiting for the cover to turn fully black;
    /// `true` for a partial one.
    event_skip_wanted: Option<bool>,
    /// When the skip was sent to the game, until it reports it running.
    event_skip_sent: Option<Instant>,
    /// The sound fade last given to the output, with the cover.
    event_skip_sound: f32,
    media: media_output::MediaOutput,
    movies: movie_view::MovieWorkspace,
    runtime: Option<cutscene_view::PlaybackRuntime>,
    window_icon: window_icon::WindowIcon,
    touch_bar: touch_bar::TouchBar,
    /// The touch controls (`touch_overlay`) and their icons, read from the
    /// attached disc.
    touch_overlay: crate::touch_overlay::TouchOverlay,
    /// What the log last said about the controllers and the touch controls,
    /// so each change is written once.
    controls_logged: Option<String>,
    /// iOS: a finger touched the game while the touch controls were not the
    /// selected controller; the next frame selects them.
    touch_tapped: bool,
    touch_icons: crate::touch_icons::TouchIcons,
    /// Installation identity survives transport tick resets and runtime replacement.
    runtime_generation: u64,
    state_io: states::StateIo,
    playtest: playtest::PlaytestIo,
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
    /// `logo` holds a mod's PNG (drawn whole, as wide as the disc's logo)
    /// rather than the disc's logo texture.
    logo_from_mod: bool,
    logo_visible: bool,
    fade: Option<(bool, u16, u16)>,
    /// R1/R2 at the title: the field it enters once the black fade ends.
    development_entry: Option<lycoris_engine::game_state::SeedSource>,
    black: f32,
    title_picture_epoch: Option<u64>,
    /// The first title warm-up for this source has run; the Lycoris splash
    /// covers that one only.
    title_warmed_up: bool,
    native_title_reset_boot: bool,
    native_title_reset_consumed: Option<(u64, u64)>,
    native_title_reset_resume_start: bool,
    next_tick: Instant,
    focused: bool,
    /// The system says no part of the window can be seen (macOS: another
    /// Space, or covered whole).
    occluded: bool,
    /// The window cannot be seen now ([`Game::update_window_hidden`]): due
    /// pictures are drawn offscreen and retired unseen.
    hidden: Option<HiddenSpan>,
    /// The last hidden span, until the first paint after it is logged.
    hidden_ended: Option<EndedHiddenSpan>,
    paused: bool,
    /// iOS put the app in the background: no simulation, sound or GPU work
    /// until it returns (an app drawing there is stopped by the system).
    suspended: bool,
    shutdown: bool,
    shutdown_reason: Option<lycoris_platform::shutdown::Reason>,
    endpoint: Option<TitleEndpoint>,
    /// The confirm layout last handed to this thread (the setting, the disc
    /// confirms with Circle) and the runtime of that epoch
    /// ([`Self::sync_confirm_buttons`]).
    confirm_pushed: Option<(bool, bool, Option<u64>)>,
    /// Battle Camera chosen in New Game's initial settings. The game writes the
    /// live config byte 0 bits 6..7 there; the config reset keeps it.
    new_game_battle_camera_homing: Option<bool>,
    new_game_vibration: Option<bool>,
    title_load_menu: Option<crate::title_load_menu::TitleLoadMenu>,
    retained_title_audio: Option<(audio_lane::AudioLane, Option<i32>)>,
    field_save_menu: Option<crate::field_save_menu::FieldSaveMenu>,
    field_save_identity: Option<(u64, u64)>,
    title_flags_before_cleanup: Option<lycoris_engine::boot::TitleScriptFlags>,
    title_resume_flags: Option<lycoris_engine::boot::TitleScriptFlags>,
    error: Option<String>,
    /// The error text last written to the log, so each one is logged once.
    logged_error: Option<String>,
    controllers: Option<InputManager>,
    motor_gate: vibration::MotorGate,
    haptics: vibration::HapticRoute,
    vibration_preview: vibration::VibrationPreview,
    devices: Vec<ControllerDeviceView>,
    next_devices: Instant,
    /// Controller ids at the last refresh; `None` before the first.
    known_devices: Option<Vec<String>>,
    keyboard: u16,
    held_keys: Vec<String>,
    keyboard_resolution: crate::game_settings::KeyboardResolution,
    /// Held modifier keys, for the macOS shortcuts ([`apple_shortcut`]).
    modifiers: ModifiersState,
    input_context: InputContext,
    input_release_gate: game_actions::InputReleaseGate,
    controller_applications: Vec<ApplicationAction>,
    controller_connected: bool,
    controller_error: Option<String>,
    frames: u64,
    smoke_frames: Option<u64>,
    editor_events: Vec<egui::Event>,
    editor_keyboard: menu_input::KeyboardNavigation,
    editor_held: settings_host::ControllerNavigation,
    editor_repeat: settings_host::NavigationRepeat,
    smoke_cycles: Option<u64>,
    completed_cycles: u64,
    smoke_deadline: Instant,
    suppress_resume: bool,
    blocked_held: u16,
    persist_boot_source: bool,
    /// Load the mods folder at game load (see `Args::mods_allowed`).
    mods_enabled: bool,
    required_mod_wait: Option<crate::mods_page::InstallWait>,
    /// A mods warning (a save slot's mods not active now) and when it hides.
    mods_notice: Option<(String, Instant)>,
    present_pacer: crate::frame_pacing::AudioPresentPacer,
    /// Retires every second game picture unseen while the screen takes them
    /// slower than the game makes them.
    picture_skip: crate::frame_pacing::PictureSkip,
    /// Retires one game picture unseen when the shown picture stays behind
    /// the clock that admits pictures.
    picture_catch_up: crate::frame_pacing::PictureCatchUp,
    ui_redraw_pending: bool,
    /// Windows runs its own message loop while the window is dragged or
    /// resized, so `about_to_wait` stops. Set by Moved/Resized and cleared by
    /// the next real `about_to_wait`; meanwhile each paint drives the frame.
    window_interacting: bool,
    next_ui_paint: Instant,
    last_ios_poll: Option<Instant>,
    /// The refresh a picture redraw gave back when its picture was not
    /// ready, for one more try; a second miss in it keeps the refresh used.
    redraw_retried: Option<Instant>,
    cadence_rows: u32,
    redraw_probe: crate::redraw_probe::RedrawProbe,
    scripted_cross: Option<(u64, u64)>,
    last_movie_picture: Option<(u64, egui::TextureId)>,
    deferred_boot_picture: Vec<BootRequest>,
    field_mode: bool,
    smoke_field: bool,
    smoke_field_r2: bool,
    smoke_field_event: Option<(u16, u16)>,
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
// The title script's EOF precedes memory-card window ownership; keep the
// global sound producer until that transition rather than publishing permanent EOF.
fn worker_audio_completion_request(field: bool) -> Option<TransportCommand> {
    field.then_some(TransportCommand::FinishAudioOnCompletion)
}
fn retains_title_menu_audio(
    field: bool,
    flags: lycoris_engine::boot::TitleScriptFlags,
    direct_slot: Option<u8>,
) -> bool {
    !field
        && flags.progress == 3
        && match flags.selection {
            0 | 3 => true, // Initial settings inherits the title selection cue.
            1 => direct_slot.is_none(),
            _ => false,
        }
}
#[cfg(test)]
#[path = "../tests/unit/game/title_audio_transition_tests.rs"]
mod title_audio_transition_tests;

impl Game {
    fn new(args: Args) -> Self {
        let service = SettingsService::load(SettingsOverrides {
            aspect_ratio: if args.fit_window {
                Some(AspectRatio::FitWindow)
            } else {
                args.aspect_ratio.as_deref().map(|aspect| {
                    if aspect == "4:3" {
                        AspectRatio::Standard4x3
                    } else {
                        AspectRatio::Wide16x9
                    }
                })
            },
            ..Default::default()
        });
        Self::with_settings(args, service)
    }

    fn with_settings(args: Args, mut settings_service: SettingsService) -> Self {
        let mods_enabled = args.mods_allowed();
        for id in [
            crate::settings_service::SettingId::MessageFont,
            crate::settings_service::SettingId::MessageFontCut,
            crate::settings_service::SettingId::MessageFontScale,
            crate::settings_service::SettingId::MessageFontPath,
            crate::settings_service::SettingId::RememberGameSource,
            crate::settings_service::SettingId::BootSource,
        ] {
            settings_service.set_capability(id, crate::settings_service::SettingCapability::live());
        }
        let captures: Vec<frame_surface::WindowCaptureRequest> = args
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
        let settings = settings_service.effective().game.clone();
        let source = args.game_path.clone().or_else(|| {
            settings.remembered_boot_source().and_then(|path| {
                // A reinstalled iOS app has a new container: the same game
                // is found by name in today's library.
                crate::game_library::relocate(path)
                    .or_else(|| path.exists().then(|| path.to_path_buf()))
            })
        });
        let playback_settings = settings_service.effective().app.clone();
        let mut presenter = game_presenter(settings.aspect_ratio);
        presenter.set_texture_filter(playback_settings.texture_filter);
        presenter.set_texture_filtering(playback_settings.texture_filtering);
        presenter.depth_of_field_enabled = playback_settings.depth_of_field.enabled();
        presenter.black_bars = playback_settings.black_bars;
        crate::save_load_draw::set_location_names(playback_settings.save_place_names.location());
        lycoris_engine::pad::set_confirm_layout(settings.confirm_swapped, false);
        if args.data_feed {
            crate::data_feed::force_on();
        } else {
            crate::data_feed::configure(playback_settings.data_feed);
        }
        let settings_captures =
            args.settings_capture_dir
                .as_ref()
                .map_or_else(Vec::new, |directory| {
                    let mut ticks = args.settings_capture_ticks.clone();
                    ticks.sort_unstable();
                    ticks.dedup();
                    ticks
                        .into_iter()
                        .map(|tick| frame_surface::WindowCaptureRequest {
                            path: directory.join(format!("settings-{tick:06}.png")),
                            tick,
                        })
                        .collect()
                });
        let media = media_output::MediaOutput::default();
        let mut movies = movie_view::MovieWorkspace::default();
        movies.set_media_output(media.client());
        movies.require_picture_paint_ack();
        Self {
            backend: args.backend,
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
            window_icon: Default::default(),
            touch_bar: Default::default(),
            touch_overlay: Default::default(),
            controls_logged: None,
            touch_tapped: false,
            touch_icons: Default::default(),
            source,
            pending_source_setup: None,
            picker: None,
            library: None,
            library_remove: None,
            change_game_requested: false,
            restart_game_requested: false,
            upscale_flow: None,
            upscale_declined: std::collections::BTreeSet::new(),
            upscale_reload: false,
            upscale_remove_pending: None,
            upscale_prepare: false,
            upscale_rebuild: false,
            // What an older version prepared is deleted as this one starts.
            upscale_removal: crate::upscaled::cache_root()
                .filter(|_| !cfg!(test))
                .and_then(|root| crate::upscaled::Removal::stale(root).ok()),
            upscale_seen: playback_settings.upscaled_textures,
            upscale_disk: None,
            controls_editor: ControlsEditor::default(),
            settings_service: Some(settings_service),
            settings_session: None,
            native_settings: crate::native_settings::NativeSettings::new(),
            settings_tick: 0,
            settings_open_verification: args.settings_open,
            settings_open_in_movie: args.settings_open_in_movie,
            settings_exit_after_return: args.settings_exit_after_return,
            settings_return_verified: false,
            verification_frame_diagnostic: None,
            settings_pad: args.settings_pad,
            settings_stick: [0.0; 2],
            settings_music_duck: 1.0,
            settings_captures,
            settings_scripted_held: settings_host::ControllerNavigation::default(),
            settings_audio_devices: Vec::new(),
            settings_audio_status: None,
            settings_output_status: None,
            settings_alternate_audio: None,
            settings_audio_validation: None,
            settings_audio: None,
            settings_audio_paused: false,
            settings_audio_next_tick: Instant::now(),
            settings_finishing: None,
            settings_return_probe: None,
            settings_picture_refresh: None,
            settings_refresh_picture: None,
            settings_font_cuts: Vec::new(),
            settings_picker: None,
            settings_close_intent: crate::settings_service::CloseIntent::End,
            camp_settings_request: None,
            completed_camp_settings: None,
            settings_completion: None,
            settings,
            playback_settings,
            fit_target: FitTarget::default(),
            active_voice_language: None,
            initial_window: args.window_size,
            event_bars: EventBars::default(),
            event_skip_prompt: Default::default(),
            event_skip_cover: Default::default(),
            event_skip_runner: Default::default(),
            event_skip_running: false,
            event_skip_wanted: None,
            event_skip_sent: None,
            event_skip_sound: 1.0,
            media,
            movies,
            runtime: None,
            runtime_generation: 0,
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
            playtest: playtest::PlaytestIo::new(
                args.playtest_dir,
                args.playtest,
                args.playtest_mark_ticks,
                args.playtest_mark_movie_frames,
            ),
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
            logo_from_mod: false,
            logo_visible: false,
            fade: None,
            development_entry: None,
            black: 1.0,
            title_picture_epoch: None,
            title_warmed_up: false,
            native_title_reset_boot: false,
            native_title_reset_consumed: None,
            native_title_reset_resume_start: false,
            next_tick: Instant::now(),
            focused: true,
            occluded: false,
            hidden: None,
            hidden_ended: None,
            paused: false,
            suspended: false,
            shutdown: false,
            shutdown_reason: None,
            endpoint: None,
            confirm_pushed: None,
            new_game_battle_camera_homing: None,
            new_game_vibration: None,
            title_load_menu: None,
            retained_title_audio: None,
            field_save_menu: None,
            field_save_identity: None,
            title_flags_before_cleanup: None,
            title_resume_flags: None,
            error: None,
            logged_error: None,
            controllers: None,
            motor_gate: vibration::MotorGate::default(),
            haptics: vibration::HapticRoute::default(),
            vibration_preview: vibration::VibrationPreview::default(),
            devices: Vec::new(),
            next_devices: Instant::now(),
            known_devices: None,
            keyboard: 0,
            held_keys: Vec::new(),
            keyboard_resolution: Default::default(),
            modifiers: ModifiersState::empty(),
            input_context: InputContext::default(),
            input_release_gate: game_actions::InputReleaseGate::default(),
            controller_applications: Vec::new(),
            controller_connected: false,
            controller_error: None,
            frames: 0,
            smoke_frames: args.smoke_frames,
            smoke_cycles: args.smoke_cycles,
            completed_cycles: 0,
            smoke_deadline: Instant::now() + Duration::from_secs(900),
            suppress_resume: false,
            blocked_held: 0,
            editor_events: Vec::new(),
            editor_keyboard: menu_input::KeyboardNavigation::default(),
            editor_held: settings_host::ControllerNavigation::default(),
            editor_repeat: Default::default(),
            persist_boot_source: args.smoke_frames.is_none() && args.smoke_cycles.is_none(),
            mods_enabled,
            required_mod_wait: None,
            mods_notice: None,
            present_pacer: crate::frame_pacing::AudioPresentPacer::default(),
            picture_skip: crate::frame_pacing::PictureSkip::default(),
            picture_catch_up: crate::frame_pacing::PictureCatchUp::default(),
            ui_redraw_pending: true,
            window_interacting: false,
            next_ui_paint: Instant::now(),
            last_ios_poll: None,
            redraw_retried: None,
            cadence_rows: 0,
            redraw_probe: Default::default(),
            scripted_cross: args.cross_tick.zip(args.cross_release_tick),
            last_movie_picture: None,
            deferred_boot_picture: Vec::new(),
            field_mode: false,
            smoke_field: args.smoke_field,
            smoke_field_r2: args.smoke_field_r2,
            smoke_field_event: args.smoke_field_event,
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
    /// Load the game at `path`, once its upscaled textures have been
    /// prepared if they need to be.
    fn attach(&mut self, path: PathBuf) {
        if !self.hold_for_upscaled_textures(&path) {
            self.attach_now(path);
        }
    }

    /// Draw the next loaded game from `cache`, within what this machine's
    /// memory allows (sized as the window was made).
    fn use_upscaled(&mut self, cache: &std::path::Path) {
        crate::upscaled::set_active(Some(cache));
    }

    /// Decide what the game at `path` draws its textures from. `true` holds
    /// the load: the game is unloaded and its bake is on the screen. Nothing
    /// is asked, and nothing is prepared unless Settings asked for it: a
    /// game whose textures are not prepared plays with its own until then.
    fn hold_for_upscaled_textures(&mut self, path: &std::path::Path) -> bool {
        let rebuild = std::mem::take(&mut self.upscale_rebuild);
        let prepare = std::mem::take(&mut self.upscale_prepare) || rebuild;
        self.upscale_flow = None;
        crate::upscaled::set_active(None);
        if !self.playback_settings.upscaled_textures.enabled()
            || self.upscale_declined.contains(path)
        {
            return false;
        }
        let Ok(cache) = crate::upscaled::cache_dir(path) else {
            self.upscale_declined.insert(path.to_path_buf());
            return false;
        };
        if !rebuild && crate::upscaled::is_complete(&cache) {
            self.use_upscaled(&cache);
            return false;
        }
        if !prepare {
            return false;
        }
        // A run nobody is watching (a smoke run, a capture) is not held.
        let unattended = !self.persist_boot_source
            || !self.captures.is_empty()
            || !self.settings_captures.is_empty()
            || !self.load_menu_captures.is_empty();
        let room = crate::upscaled::room(&cache, rebuild);
        if unattended || !room.enough() {
            if !unattended {
                eprintln!(
                    "upscaled textures: not prepared, {} bytes needed and {:?} free",
                    room.needed, room.free
                );
            }
            self.upscale_declined.insert(path.to_path_buf());
            return false;
        }
        self.stop_motor_output(true);
        self.reset_source_session();
        self.error = None;
        // A deletion still under way ends first.
        let after = self.upscale_removal.take();
        let bake = self
            .window
            .as_ref()
            .ok_or_else(|| std::io::Error::other("no window to take a graphics adapter from"))
            .and_then(|state| {
                crate::upscaled::Bake::start(
                    &state.surface.render_state().adapter,
                    path.to_path_buf(),
                    cache.clone(),
                    rebuild,
                    after,
                )
            });
        match bake {
            Ok(bake) => {
                self.upscale_flow = Some(UpscaleFlow {
                    path: path.to_path_buf(),
                    cache,
                    bake,
                    started: Instant::now(),
                });
                self.ui_redraw_pending = true;
                true
            }
            Err(error) => {
                eprintln!("upscaled textures: the bake could not start: {error}");
                self.upscale_declined.insert(path.to_path_buf());
                false
            }
        }
    }

    /// Follow the bake a game waits on, stopping it when `cancel`, and load
    /// the game once it has ended.
    fn follow_upscale_flow(&mut self, cancel: bool) {
        use crate::upscaled::BakeState;
        if self
            .upscale_removal
            .as_ref()
            .is_some_and(crate::upscaled::Removal::finished)
            && let Some(removal) = self.upscale_removal.take()
        {
            self.upscale_disk = None;
            self.ui_redraw_pending = true;
            if let Err(error) = removal.wait() {
                eprintln!("upscaled textures: the cache could not be removed: {error}");
                if let Some(session) = self.settings_session.as_mut() {
                    session.error = format!("The upscaled textures could not be removed: {error}");
                }
            }
        }
        let Some(flow) = self.upscale_flow.take() else {
            return;
        };
        if cancel {
            flow.bake.cancel();
        }
        match flow.bake.progress().1 {
            BakeState::Running => {
                self.upscale_flow = Some(flow);
                self.ui_redraw_pending = true;
            }
            BakeState::Finished => {
                let UpscaleFlow {
                    path, cache, bake, ..
                } = flow;
                drop(bake);
                self.use_upscaled(&cache);
                self.attach_now(path);
            }
            state => {
                if let BakeState::Failed(error) = state {
                    eprintln!("upscaled textures: the bake failed: {error}");
                }
                let UpscaleFlow {
                    path, cache, bake, ..
                } = flow;
                let stopped_by_player = bake.cancelling();
                drop(bake);
                // A preparation the player stopped leaves the setting off
                // and nothing of what it wrote.
                if stopped_by_player {
                    self.persist_upscaled_off();
                    if let Err(error) = self.start_upscale_removal(cache) {
                        eprintln!("upscaled textures: the cache could not be removed: {error}");
                    }
                }
                self.upscale_declined.insert(path.clone());
                self.attach_now(path);
            }
        }
    }

    /// Load the loaded game again once Settings, where its restart was
    /// confirmed, has finished closing.
    fn follow_upscaled_textures(&mut self) {
        let closed = self.settings_session.is_none()
            && self.settings_finishing.is_none()
            && self.settings_completion.is_none();
        // A changed setting is a new answer: a game whose bake was stopped
        // earlier in this run is prepared again.
        let setting = self.playback_settings.upscaled_textures;
        if closed && setting != self.upscale_seen {
            self.upscale_seen = setting;
            self.upscale_declined.clear();
        }
        if !closed || !self.upscale_reload || self.pending_source_setup.is_some() {
            return;
        }
        self.upscale_reload = false;
        if let Some(path) = self.source.clone() {
            self.attach(path);
        }
    }

    /// What the loaded game's cache holds, read once while Settings is open
    /// and again after a change to it. Nothing is read with Settings closed.
    fn upscaled_disk_use(&mut self) -> Option<crate::upscaled::DiskUse> {
        if self.settings_session.is_none() {
            self.upscale_disk = None;
            return None;
        }
        let source = self.source.as_ref()?;
        if let Some((path, disk)) = &self.upscale_disk
            && path == source
        {
            return *disk;
        }
        let disk = crate::upscaled::cache_dir(source)
            .map(|cache| crate::upscaled::DiskUse::of(&cache))
            .ok();
        self.upscale_disk = Some((source.clone(), disk));
        disk
    }

    /// Start deleting `cache`, after any deletion still under way.
    pub(crate) fn start_upscale_removal(&mut self, cache: PathBuf) -> std::io::Result<()> {
        let after = self.upscale_removal.take();
        self.upscale_removal = Some(crate::upscaled::Removal::start(cache, after)?);
        Ok(())
    }

    fn attach_now(&mut self, path: PathBuf) {
        self.stop_motor_output(true);
        self.reset_source_session();
        self.error = None;
        // The game that drew from a removed cache has unloaded.
        if let Some(cache) = self.upscale_remove_pending.take()
            && let Err(error) = self.start_upscale_removal(cache)
        {
            eprintln!("upscaled textures: the cache could not be removed: {error}");
        }
        self.source = Some(path.clone());
        // Source setup waits for a later successful splash paint, including
        // when the surface must be retried after a timeout or reconfiguration.
        self.pending_source_setup = Some((path, self.frames));
    }

    /// The disc has passed identification, but boot must wait for the pack.
    /// Use the disc's settings artwork until the mod layer can be installed.
    fn wait_for_required_mod(&mut self, path: PathBuf) {
        let failed = crate::mods_page::refresh().has_required_zip;
        if let Err(error) = self.native_settings.set_source(Some(&path)) {
            eprintln!("mods: settings artwork unavailable: {error}");
        }
        self.pending_source_setup = Some((path, self.frames));
        self.required_mod_wait = Some(crate::mods_page::InstallWait::new(failed));
        if let Some(service) = &self.settings_service {
            self.settings_session =
                Some(service.begin_session(crate::settings_service::SettingsCaller::Application));
        }
        self.native_settings.open_required_mod(failed);
        self.pause_if_needed();
        self.ui_redraw_pending = true;
    }

    fn poll_required_mod(&mut self) {
        let Some(wait) = &mut self.required_mod_wait else {
            return;
        };
        let Some(dir) = crate::mods_state::mods_dir() else {
            return;
        };
        if !wait.ready(&dir) {
            return;
        }
        self.required_mod_wait = None;
        self.settings_session = None;
        self.native_settings.open();
        let _ = self.native_settings.set_source(None);
        self.input_release_gate.block();
        self.editor_events.clear();
        self.pause_if_needed();
        self.ui_redraw_pending = true;
        self.next_tick = Instant::now();
    }
    fn reset_source_session(&mut self) {
        if !self.shutdown {
            self.stop_motor_output(true);
        }
        // The next game load resolves the mods again (changed files and
        // Settings → Mods switches apply then); the report stays for Settings.
        crate::mods_load::unload();
        self.window_icon
            .detach(self.window.as_ref().map(|state| state.window.as_ref()));
        if !self.shutdown
            && let Some(state) = &self.window
        {
            state.window.set_title(crate::TITLE);
        }
        self.touch_bar.detach();
        crate::data_feed_art::detach();
        self.touch_icons.detach();
        self.touch_overlay.release();
        if let Some(service) = &mut self.settings_service {
            service.detach_source();
            self.playback_settings.message_font.mode = service.effective().app.message_font.mode;
        }
        self.settings_alternate_audio = None;
        self.settings_audio_validation = None;
        self.settings_audio_status = None;
        self.settings_output_status = None;
        self.settings_picker = None;
        self.settings_session = None;
        self.settings_return_probe = None;
        self.settings_return_verified = false;
        self.settings_scripted_held.reset();
        self.controls_editor = ControlsEditor::new();
        if let Some(mut audio) = self.settings_audio.take() {
            audio.finish();
        }
        self.settings_finishing = None;
        self.settings_picture_refresh = None;
        self.settings_refresh_picture = None;
        if let Some(window) = &self.window {
            self.native_settings.retire(window.surface.render_state());
        }
        let _ = self.native_settings.set_source(None);
        self.camp_settings_request = None;
        self.completed_camp_settings = None;
        self.settings_completion = None;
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
        self.required_mod_wait = None;
        if let Some(runtime) = self.runtime.take() {
            self.publish_playtest_boundary();
            let _ = runtime.send(TransportCommand::Stop);
        }
        self.retained_title_audio = None;
        self.movies = movie_view::MovieWorkspace::default();
        if self.shutdown {
            // Release the endpoint even on platforms where run_app never returns.
            self.media = media_output::MediaOutput::default();
        } else {
            self.movies.set_media_output(self.media.client());
            self.movies.require_picture_paint_ack();
        }
        self.presenter.retire(
            self.window
                .as_ref()
                .map(|window| window.surface.render_state()),
        );
        self.presenter = game_presenter(self.settings.aspect_ratio);
        self.boot = BootController::default();
        self.logo = None;
        self.logo_from_mod = false;
        self.logo_visible = false;
        self.fade = None;
        self.development_entry = None;
        self.black = 1.0;
        self.title_picture_epoch = None;
        self.title_warmed_up = false;
        self.native_title_reset_boot = false;
        self.native_title_reset_consumed = None;
        self.native_title_reset_resume_start = false;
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

        self.next_tick = Instant::now();
        self.ui_redraw_pending = true;
        self.next_ui_paint = Instant::now();
    }
    /// Unload the game for the startup screen, where another is chosen
    /// (Settings' Change Game…).
    fn change_game(&mut self) {
        eprintln!("game.change: unloading for the startup screen");
        self.reset_source_session();
        self.library = None;
        self.library_remove = None;
    }

    /// Load the current game again from the beginning (Settings → Mods'
    /// restart), as an unload and a load of the same disc would: the load
    /// resolves the mods again with the switches just written.
    fn restart_game(&mut self) {
        let Some(path) = self.source.clone() else {
            return;
        };
        eprintln!(
            "game.restart: loading {} again for the mods",
            path.display()
        );
        self.attach(path);
    }

    /// Settings' Change Game… or Mods' restart, once Settings has finished
    /// closing.
    fn follow_change_game(&mut self) {
        let closed = self.settings_session.is_none()
            && self.settings_finishing.is_none()
            && self.settings_completion.is_none();
        if self.change_game_requested && closed {
            self.change_game_requested = false;
            self.restart_game_requested = false;
            self.change_game();
        }
        if self.restart_game_requested && closed {
            self.restart_game_requested = false;
            self.restart_game();
        }
    }

    /// Write a new error to the log once.
    fn log_error_once(&mut self) {
        if self.error != self.logged_error {
            if let Some(error) = &self.error {
                eprintln!("game.error: {error}");
            }
            self.logged_error.clone_from(&self.error);
        }
    }

    fn recover_failed_startup(&mut self) {
        if self.error.is_some()
            && self.source.is_some()
            && !self.field_mode
            && self.settings_session.is_none()
        {
            self.reset_source_session();
        }
    }
    fn finish_source_setup(&mut self, path: PathBuf) {
        self.normal_saves = None;
        self.normal_save_build = None;
        // Identify the disc as released, before the mods layer exists.
        let storage = lycoris_formats::source::open_base_source(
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
        // Mods install under `open_source` here, before any reader of this
        // game's session (settings, logo, movies, icons, session assets,
        // picture and audio workers) opens the disc.
        if !crate::mods_load::load_for_game(&path, self.mods_enabled) {
            self.wait_for_required_mod(path);
            return;
        }
        if let Some(build) = self.normal_save_build
            && let Err(error) = self.normalize_source_settings(&path, build)
        {
            self.error = Some(error);
            self.recover_failed_startup();
            return;
        }
        // A build without the logo at its known address shows none; the boot
        // controller's fade and hold timing runs exactly as with it. A mod's
        // PNG larger than the GPU's textures allow falls back to the disc's.
        let max_logo_side = self
            .window
            .as_ref()
            .map_or(crate::game_assets::MOD_LOGO_MAX_SIDE, |window| {
                window.surface.max_texture_side()
            });
        match crate::game_assets::load_logo(&path, max_logo_side) {
            Ok((image, source)) => {
                self.logo = Some(self.ctx.load_texture(
                    "native boot logo",
                    image,
                    egui::TextureOptions::LINEAR,
                ));
                self.logo_from_mod = source == crate::game_assets::LogoSource::Mod;
            }
            Err(error) => eprintln!("boot logo not shown: {error}"),
        }

        self.movies.attach_source(path.clone());
        if self.normal_save_build == Some(lycoris_core::GameBuild::Japan)
            && let Some(state) = &self.window
        {
            state.window.set_title(crate::JAPANESE_TITLE);
        }
        self.window_icon.attach(&path);
        self.touch_bar.attach(&path, self.normal_save_build);
        crate::data_feed_art::attach(&path, self.normal_save_build);
        self.touch_icons.attach(&path);
        // Read the Settings artwork behind the splash. Loading it at the
        // first Settings entry blocked the main thread for ~65 ms, a visible
        // freeze on the first Camp -> Config (open_settings retries a failure).
        if let Err(error) = self.native_settings.set_source(Some(&path)) {
            eprintln!("settings artwork not preloaded: {error}");
        }
        self.next_tick = Instant::now();
        // Only a game that loaded joins the startup screen's recent list.
        if self.error.is_none() && self.persist_boot_source {
            self.settings.note_recent_source(&path);
            if self.settings.remember_boot_source {
                self.settings.boot_source = Some(path);
            }
            self.persist_startup_preferences();
        }
    }
    fn prepare_title(&mut self, event: u16, entry: u16, kind: u8) {
        self.prepare_session(event, entry, kind, None, None);
    }

    fn normalize_source_settings(
        &mut self,
        path: &std::path::Path,
        build: lycoris_core::GameBuild,
    ) -> Result<(), String> {
        let Some(service) = self.settings_service.as_ref() else {
            return Err("The settings authority is unavailable.".into());
        };
        if service.source_matches(path, build) {
            return Ok(());
        }
        let configured = service.configured();
        let resolution = crate::audio_language::resolve_primary_source(path, &configured.app.audio)
            .map_err(|error| format!("Could not identify the new game's audio: {error}"))?;
        self.active_voice_language = Some(resolution.active);
        let service = self.settings_service.as_mut().unwrap();
        service.set_source_voice_language(Some(resolution.active));
        let normalized = service
            .normalize_for_source(path, build, resolution.alternate.as_ref())
            .map_err(|error| format!("Could not normalize settings for the new game: {error}"))?;
        self.settings = service.effective().game.clone();
        self.playback_settings = service.effective().app.clone();
        crate::save_load_draw::set_location_names(
            self.playback_settings.save_place_names.location(),
        );
        self.settings_alternate_audio =
            if normalized.contains(&crate::settings_service::SettingId::AlternateAudioSource) {
                None
            } else {
                resolution.alternate
            };
        let requested = service
            .configured()
            .app
            .audio
            .primary_language
            .unwrap_or(resolution.active);
        eprintln!(
            "settings.source-normalized build={build:?} font={:?} configured={} effective={} alternate={} owned={:?}",
            self.playback_settings.message_font.mode,
            requested.label(),
            resolution.active.label(),
            self.playback_settings
                .audio
                .alternate_voice_source
                .as_deref()
                .map_or_else(|| "none".into(), |path| path.display().to_string()),
            normalized,
        );
        Ok(())
    }
    /// The language of the loaded game's own voices: what its source was
    /// identified to carry, else its build's.
    pub(crate) fn loaded_voice_language(&self) -> Option<crate::audio_language::AudioLanguage> {
        self.normal_save_build.and_then(|build| {
            self.active_voice_language
                .or(crate::audio_language::AudioLanguage::from_build(build))
        })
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
        if let Err(error) = self.normalize_source_settings(&path, build) {
            self.error = Some(error);
            return;
        }
        if let Err(error) = self.activate_pending_settings() {
            self.error = Some(format!(
                "Could not apply settings for the next session: {error}"
            ));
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
        } else if let (
            Some(lycoris_engine::game_state::SeedSource::DebugR2),
            Some((file, script)),
        ) = (field, self.smoke_field_event)
        {
            match verification_event_seed(&assets, file, script) {
                Ok(seed) => Some(seed),
                Err(error) => {
                    self.error = Some(error.to_string());
                    return;
                }
            }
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
        // The title's initial settings edit the live config, then the New Game
        // reset keeps byte 0. The fresh seed's cleared config already holds
        // Manual and vibration off, so only an enabled choice needs writing.
        let new_game_homing = self.new_game_battle_camera_homing.take();
        let new_game_vibration = self.new_game_vibration.take();
        if field == Some(lycoris_engine::game_state::SeedSource::NewGame)
            && session_seed.is_none()
            && (new_game_homing == Some(true) || new_game_vibration == Some(true))
        {
            let seeded = assets
                .session_initializer_assets()
                .and_then(|initializer| initializer.new_game_executed())
                .and_then(|(mut seed, report)| {
                    let ready = seed
                        .ready_mut()
                        .filter(|_| report.finished)
                        .ok_or_else(|| {
                            std::io::Error::other("New Game initializer did not finish")
                        })?;
                    if new_game_homing == Some(true) {
                        ready.state.config.set_battle_camera_homing(true);
                    }
                    if new_game_vibration == Some(true) {
                        ready.state.config.set_vibration_enabled(true);
                    }
                    Ok(seed)
                });
            match seeded {
                Ok(seed) => session_seed = Some(seed),
                Err(error) => {
                    self.error = Some(error.to_string());
                    return;
                }
            }
        }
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
        let _ = entry; // The title uses map 990's script 256, rather than an event-file entry.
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
        let mut request = PlayRequest {
            game_path: path,
            file: 990,
            script: u32::from(event),
            mode: kind,
            seed: if self.smoke_field {
                0
            } else {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| lycoris_engine::rng::boot_seed(d.subsec_nanos()))
            },
            fast_seed: self.smoke_field.then_some(0),
            current_character: 1,
            widescreen: self.settings.aspect_ratio.wide_display(),
            dialogue_mode: self.playback_settings.dialogue_mode,
            sound_output: self.playback_settings.audio.output_mode.native_mode(),
            speaker_angles: Some(self.playback_settings.audio.speaker_radians()),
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
            primary_voice_source: None,
            primary_voice_plan: Default::default(),
            recording: None,
            dual_voice_wait: false,
        };
        let mut audio_options =
            audio_lane::AudioOptions::from_settings(&self.playback_settings.audio);
        match crate::audio_language::resolve_primary_source(
            &request.game_path,
            &self.playback_settings.audio,
        ) {
            Ok(language) => {
                audio_options.primary_movie_policy = language.movie_policy;
                request.primary_voice_source = language.primary_voice_source.clone();
                request.primary_voice_plan = language.plan.clone();
                // The recording tracks open only with both languages' voices.
                request.recording = crate::audio_language::recording_voices(
                    &self.playback_settings.audio,
                    language.active,
                    language.alternate.as_ref(),
                );
                request.dual_voice_wait =
                    self.playback_settings.audio.wait_all_voices && request.recording.is_some();
                self.active_voice_language = Some(language.active);
                self.playback_settings.audio.primary_language = Some(language.effective);
                if let Some(service) = &mut self.settings_service {
                    service.set_effective_primary_language(Some(language.effective));
                }
                self.settings_alternate_audio = language.alternate;
                eprintln!(
                    "settings.audio-language active={} configured={} effective={} source={}",
                    language.active.label(),
                    language.configured.label(),
                    language.effective.label(),
                    request
                        .primary_voice_source
                        .as_deref()
                        .map_or_else(|| "active game".into(), |path| path.display().to_string())
                );
            }
            Err(error) => {
                self.error = Some(format!("Could not prepare audio language: {error}"));
                return;
            }
        }
        self.movies
            .set_primary_movie_policy(audio_options.primary_movie_policy);
        let runtime = if let Some((mut audio, _)) = self.retained_title_audio.take() {
            if let Err(error) = audio.continue_from_local_tick(1) {
                self.error = Some(error.to_string());
                return;
            }
            cutscene_view::PlaybackRuntime::start_with_retained_audio(
                request,
                build,
                &audio_options,
                self.movies.bridge(),
                self.media.client(),
                audio,
            )
        } else {
            cutscene_view::PlaybackRuntime::start_with_audio_output(
                request,
                build,
                &audio_options,
                self.movies.bridge(),
                self.media.client(),
            )
        };
        let overlay = match crate::live_message::OverlayAssets::load_with_font(
            &runtime.request.game_path,
            &self.playback_settings.message_font,
        ) {
            Ok(assets) => Some(Arc::new(assets)),
            Err(error) => {
                self.error = Some(format!("Native title font preparation failed: {error}"));
                return;
            }
        };
        self.presenter
            .set_overlay(overlay, Some(runtime.overlay_channel()));
        runtime.set_texture_filtering(self.presenter.texture_filtering);
        // Title EOF precedes the global-audio transition; poll_playback decides its
        // lifetime from the title's selection flags. Field EOF drains in the worker.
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
        self.settings_refresh_picture = None;
        self.settings_picture_refresh = None;
        self.runtime_generation = self.runtime_generation.saturating_add(1);
        self.stop_motor_output(true);
        self.runtime = Some(runtime);
        self.publish_playtest_boundary();
        crate::metrics::cadence_probe::record(
            "game_prepare",
            &format!(
                "{:.3}",
                preparation_started.elapsed().as_secs_f64() * 1000.0
            ),
        );
    }
    fn pause_if_needed(&mut self) {
        let paused = self.suspended || self.settings_session.is_some() || self.state_io.paused();
        // Only on the way into the pause: the config's 10-frame vibration keeps
        // running inside the Config menu.
        if paused && !self.paused {
            self.stop_motor_output(false);
        }
        if paused != self.paused {
            let sound_pause = if let Some(menu) = &self.title_load_menu {
                menu.set_paused(paused)
            } else if let Some((audio, _)) = &self.retained_title_audio {
                audio.set_title_sound_paused(paused)
            } else {
                Ok(())
            };
            if let Err(error) = sound_pause {
                self.error = Some(error.to_string());
                return;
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
        self.stop_motor_output(true);
        eprintln!("game: {source:?} field entry");
        crate::metrics::cadence_probe::record("field_entry", &format!("{source:?}"));
        self.field_generation = self.field_generation.saturating_add(1);
        eprintln!("verification.field.generation={}", self.field_generation);
        self.retire_field_save_menu();
        self.field_save_identity = None;
        if let Some(runtime) = self.runtime.take() {
            self.publish_playtest_boundary();
            let _ = runtime.send(TransportCommand::Stop);
        }
        if let Some(window) = &self.window {
            self.presenter.retire(Some(window.surface.render_state()));
        }
        self.presenter = game_presenter(self.settings.aspect_ratio);
        self.deferred_boot_picture.clear();
        self.logo_visible = false;
        self.fade = None;
        self.development_entry = None;
        self.black = 0.0;
        self.title_picture_epoch = None;
        self.endpoint = None;
        // A reset title left by a route other than the title cleanup (the R1/R2
        // development entry) ends here; the next reset boots its own logo.
        self.native_title_reset_boot = false;
        self.native_title_reset_consumed = None;
        self.native_title_reset_resume_start = false;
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
        let equipment = crate::mods_state::save_equipment();
        match self
            .normal_save_store()
            .and_then(|store| crate::mods_load::load_slot(store, slot, equipment))
        {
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
        if self.paused || self.state_io.automatic_snapshot_pending() || self.error.is_some() {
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
        if self.fade.is_none()
            && let Some(source) = self.development_entry.take()
        {
            self.enter_field(source);
            return;
        }
        let warming = !self.deferred_boot_picture.is_empty();

        if (warming || self.boot.state() == BootState::LoadTitle)
            && !self.runtime.as_ref().is_some_and(|runtime| {
                let status = runtime.game_status();
                if self.native_title_reset_boot {
                    status.native_title_after_reset_prepared && !status.preparation_pending
                } else {
                    title_initial_picture_ready(
                        runtime.epoch(),
                        self.presenter.epoch(),
                        self.presenter.uploaded_tick(),
                        status.preparation_pending,
                        status.first_picture_pending.is_some(),
                    )
                }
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
            let status = runtime.game_status();
            feedback.title_script_running = native_reset::title_script_running(
                &status.phase,
                self.native_title_reset_boot,
                status.native_title_reset.is_some(),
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
            self.title_warmed_up = true;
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
                    if self.native_title_reset_boot {
                        if let Err(error) = self.start_reset_title_script() {
                            self.error = Some(error);
                        }
                    } else if let Some(runtime) = &self.runtime
                        && let Err(error) = runtime.send(TransportCommand::Play)
                    {
                        self.error = Some(error);
                    }
                    // The title selects its camera before the script starts.
                    // The host's warm-up image at tick 0 has not run that camera
                    // yet. Keep the opaque boot image until a post-start picture
                    // with that projection is committed.
                    self.title_picture_epoch = self.runtime.as_ref().map(|runtime| runtime.epoch());
                    self.black = 1.0;
                    self.fade = None; // The authored script owns title fades.
                }
                BootRequest::CleanupTitle => {
                    self.native_title_reset_boot = false;
                    self.native_title_reset_consumed = None;
                    self.native_title_reset_resume_start = false;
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
                    self.stop_motor_output(true);
                    if let Some(mut runtime) = self.runtime.take() {
                        self.publish_playtest_boundary();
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
                    self.endpoint = Some(TitleEndpoint::NewGame);
                    self.open_settings(crate::settings_service::SettingsCaller::NewGame);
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
                                        &audio_lane::AudioOptions::from_settings(
                                            &self.playback_settings.audio,
                                        ),
                                        self.media.client(),
                                    );
                                }
                                menu.set_display_mode(
                                    if self.settings.aspect_ratio.wide_display() {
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
                    if !self.native_title_reset_boot {
                        if let Some(window) = &self.window {
                            self.presenter.retire(Some(window.surface.render_state()));
                        }
                        self.presenter = game_presenter(self.settings.aspect_ratio);
                    }
                }
                BootRequest::LoadMap { .. } => {
                    if self.native_title_reset_boot {
                        if let Some(runtime) = &self.runtime
                            && !runtime.game_status().native_title_after_reset_prepared
                            && let Err(error) =
                                runtime.send(TransportCommand::PrepareTitleAfterReset)
                        {
                            self.error = Some(error);
                        }
                    } else if self.runtime.is_none() {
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
        if let Some(receiver) = &self.normal_save_capture {
            // The simulation still owns the reply until the source session stops.
            let result = if self.shutdown {
                receiver
                    .recv_timeout(states::SAVE_EXIT_TIMEOUT)
                    .unwrap_or_else(|error| Err(format!("normal save capture: {error}")))
            } else {
                match receiver.try_recv() {
                    Ok(result) => result,
                    Err(TryRecvError::Empty) => return,
                    Err(TryRecvError::Disconnected) => {
                        Err("normal save worker disconnected".into())
                    }
                }
            };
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
                    .save_with_mods(
                        slot,
                        save.build,
                        &save.state,
                        save.playtime,
                        decision,
                        crate::mods_load::slot_mod_list(),
                    )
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
        if !self.shutdown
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
            // A declined overwrite must not run the save-preparation writer,
            // because that writer updates live cfg and the replay log.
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
                        menu.set_display_mode(if self.settings.aspect_ratio.wide_display() {
                            lycoris_render::view::DisplayMode::SixteenNine
                        } else {
                            lycoris_render::view::DisplayMode::FourThree
                        });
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
        if let Some(runtime) = &mut self.runtime {
            runtime.poll(None);
            let status = runtime.game_status();
            if matches!(status.phase, PlaybackPhase::Completed)
                && status.native_title_reset.is_none()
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
                && status.native_title_reset.is_none()
                && !retains_title_menu_audio(
                    self.field_mode,
                    status.title_flags,
                    self.continue_slot,
                )
            {
                // Close publications at simulation EOF so the restored event
                // endpoint drains to its final sample during the game's fade.
                runtime.complete_audio();
            }
        }
        self.poll_native_title_reset();
        self.movies.poll();
        let presentation_status = self
            .runtime
            .as_ref()
            .and_then(|runtime| runtime.presentation_status());
        let event_paint_pending =
            presentation_status.is_some_and(|status| status.picture_paint_pending());
        // The request can share a Run with an event fade endpoint. It remains
        // queued until that endpoint is genuinely painted, before movie audio
        // or decoded pictures claim their output owners.
        let runtime = self.runtime.as_ref();
        self.movies
            .poll_script_requests_when(&self.playback_settings, || {
                runtime.is_none_or(|runtime| {
                    runtime
                        .presentation_status()
                        .is_some_and(|status| !status.picture_paint_pending())
                })
            });
        let media_phase =
            if self.paused || self.state_io.automatic_snapshot_pending() || event_paint_pending {
                PlaybackPhase::Paused
            } else {
                self.runtime
                    .as_ref()
                    .map_or(PlaybackPhase::Paused, |runtime| runtime.game_status().phase)
            };
        self.movies.sync_script_phase(Some(&media_phase));
        if let Some(runtime) = &self.runtime
            && let Err(error) = self
                .media
                .client()
                .set_music_current(runtime.game_status().music_current)
            && self.media.client().attached()
        {
            self.error = Some(format!("movie audio output: {error}"));
            return;
        }
        self.movies.poll_playback(&self.ctx);
        // Movie ownership hides the event picture, but the picture worker
        // still needs its bounded packet buffers returned to consume snapshots.
        // Every event paint hold remains owned by the normal presentation path;
        // collection rechecks it under the worker's status lock.
        if self.movies.script_picture_pending_or_owned()
            && let Some(runtime) = &self.runtime
        {
            runtime.slot().discard_due_unheld_picture();
        }
        if let Err(error) = self.movies.script_movie_completion() {
            self.error = Some(format!("Native title movie failed: {error}"));
        }
    }
    /// What says the window cannot be seen. Before its first paint it has not
    /// been shown yet, and an iOS app in the background keeps its own pause.
    fn hidden_signals(&self) -> HiddenSignals {
        let Some(state) = &self.window else {
            return HiddenSignals::default();
        };
        if self.suspended || self.frames == 0 {
            return HiddenSignals::default();
        }
        HiddenSignals {
            event: self.occluded,
            surface: state.surface.reports_occluded(),
            minimised: state.window.is_minimized() == Some(true),
        }
    }

    /// Follow whether the window can be seen, log each change and tell the
    /// simulation. Returns whether it is hidden now.
    fn update_window_hidden(&mut self) -> bool {
        let signals = self.hidden_signals();
        let hidden = signals.any();
        if hidden != self.hidden.is_some() {
            self.picture_skip.reset();
            self.picture_catch_up.reset();
            let world_tick = self
                .runtime
                .as_ref()
                .map_or(0, |runtime| runtime.game_status().tick.0);
            let mut unseen = 0;
            if hidden {
                // An earlier span that never reached a paint.
                if let Some(ended) = self.hidden_ended.take() {
                    eprintln!("{}", hidden_end_line(&ended, None));
                }
                eprintln!("{}", hidden_start_line(world_tick, signals));
                self.hidden = Some(HiddenSpan::new(world_tick));
            } else if let Some(span) = self.hidden.take() {
                unseen = span.game_pictures;
                self.hidden_ended = Some(EndedHiddenSpan {
                    duration: span.since.elapsed(),
                    span,
                    world_tick,
                });
                // The window shows the current picture as soon as it can.
                self.ui_redraw_pending = true;
            }
            if crate::metrics::cadence_probe::enabled() {
                // No redraw_late row spans the change.
                self.redraw_probe.forget_present();
                crate::metrics::cadence_probe::record(
                    "window_hidden",
                    &format!(
                        "{},{},{},{},{unseen},{world_tick}",
                        if hidden { "on" } else { "off" },
                        u8::from(signals.event),
                        u8::from(signals.surface),
                        u8::from(signals.minimised)
                    ),
                );
            }
        }
        if let Some(runtime) = &self.runtime {
            runtime.set_window_hidden(hidden);
        }
        hidden
    }

    /// The window cannot be painted: retire what this redraw drew offscreen
    /// as a paint would, under the same ownership. The game picture lets the
    /// next due picture be taken; a playing movie's frame lets it end.
    fn retire_unseen_picture(&mut self, movie_owns_picture: bool) {
        self.ui_redraw_pending = false;
        if movie_owns_picture && self.movies.texture().is_some() {
            if let Some(stamp) = self.movies.picture_stamp() {
                if self.last_movie_picture != Some(stamp)
                    && let Some(span) = &mut self.hidden
                {
                    span.movie_pictures = span.movie_pictures.saturating_add(1);
                }
                self.last_movie_picture = Some(stamp);
                self.movies.acknowledge_picture_painted(stamp);
            }
            return;
        }
        if !movie_owns_picture {
            self.last_movie_picture = None;
        }
        // Retired only where a paint would show the game picture.
        if self.source.is_none()
            || self.logo_visible
            || self.settings_session.is_some()
            || self.title_load_menu.is_some()
        {
            return;
        }
        // No swapchain holds the CPU back while hidden, so wait for the GPU
        // here; a picture still drawing stays pending for the next redraw.
        let gpu_caught_up = self.window.as_ref().is_none_or(|state| {
            state
                .surface
                .render_state()
                .device
                .poll(wgpu::PollType::Wait {
                    submission_index: None,
                    timeout: Some(Duration::from_millis(100)),
                })
                .is_ok()
        });
        if !gpu_caught_up {
            return;
        }
        if let Some(tick) = self.presenter.mark_unseen()
            && let Some(runtime) = &mut self.runtime
        {
            self.present_pacer
                .record(self.frames as u32, runtime.epoch(), tick, None);
            runtime.poll_presented(runtime.epoch(), tick);
            // The GPU pass summary counts pictures drawn while hidden too.
            crate::pass_timing::frame_presented();
            if let Some(span) = &mut self.hidden {
                span.retired_game_picture(tick);
            } else {
                // Skipped in its turn, not hidden.
                log_picture_skip(
                    self.picture_skip
                        .consumed(Instant::now(), runtime.epoch(), tick),
                );
            }
        }
    }

    fn movie_owns_picture(&self) -> bool {
        self.movies.script_picture_pending_or_owned()
            && self.runtime.as_ref().is_none_or(|runtime| {
                runtime
                    .presentation_status()
                    .is_some_and(|status| !status.picture_paint_pending())
            })
    }
    /// Whether a redraw may paint now, and, for Wait, why not (for the
    /// cadence probe).
    fn redraw_admission(
        &self,
    ) -> (
        crate::frame_pacing::RedrawAdmission,
        crate::redraw_probe::WaitReason,
    ) {
        use crate::redraw_probe::WaitReason;
        if self.title_load_menu.is_some() {
            return (
                crate::frame_pacing::RedrawAdmission::Ui,
                WaitReason::Admitted,
            );
        }
        if self.movie_owns_picture() && self.present_pacer.enabled {
            if self.ui_redraw_pending
                || self.settings_session.is_some()
                || self.fade.is_some()
                || self.event_skip_running
                || self.event_skip_cover.visible()
            {
                return (
                    crate::frame_pacing::RedrawAdmission::Ui,
                    WaitReason::Admitted,
                );
            }
            return if self
                .movies
                .picture_stamp()
                .is_some_and(|stamp| Some(stamp) != self.last_movie_picture)
            {
                (
                    crate::frame_pacing::RedrawAdmission::Picture,
                    WaitReason::Admitted,
                )
            } else {
                (
                    crate::frame_pacing::RedrawAdmission::Wait,
                    WaitReason::Movie,
                )
            };
        }
        let title_visible = self.runtime.is_some()
            && !self.logo_visible
            && self.endpoint.is_none()
            && !self.movie_owns_picture()
            && self.error.is_none();
        let status = self
            .runtime
            .as_ref()
            .and_then(|runtime| runtime.presentation_status())
            .map(|status| {
                (
                    status.epoch,
                    crate::frame_pacing::PacingPhase::from(status.phase),
                )
            });
        let probing = crate::metrics::cadence_probe::enabled();
        if probing {
            crate::playback::gate_miss::clear();
        }
        let ready = self.runtime.as_ref().and_then(|runtime| {
            if self.presenter.has_staged_picture() {
                self.presenter.staged_due_tick(runtime.slot())
            } else {
                self.presenter.ready_tick(runtime.slot())
            }
        });
        let gate = if probing {
            crate::playback::gate_miss::take()
        } else {
            Default::default()
        };
        // Live settings may publish a replacement for the already painted
        // tick. Its queued packet, rather than a newer world tick, admits the
        // redraw. Keep this identity until the next edit/session: an offer
        // acknowledgement can arrive before picture preparation completes.
        if ready.is_some_and(|(epoch, tick)| self.settings_refresh_picture == Some((epoch, tick.0)))
        {
            return (
                crate::frame_pacing::RedrawAdmission::Ui,
                WaitReason::Admitted,
            );
        }
        // A state dialog or write holds the picture; repainting it every
        // refresh keeps presentation steady instead of stopping for seconds.
        let admission = crate::frame_pacing::paced_redraw_admission(
            self.present_pacer.enabled,
            self.ui_redraw_pending
                || self.settings_session.is_some()
                || self.fade.is_some()
                || self.state_io.busy()
                // A skip publishes no pictures: its cover repaints by itself.
                || self.event_skip_running
                || self.event_skip_cover.visible(),
            title_visible,
            self.runtime.as_ref().is_some_and(|runtime| {
                runtime.epoch() == self.presenter.epoch() && self.presenter.picture_pending_paint()
            }),
            status,
            self.present_pacer.last_picture,
            ready,
        );
        let reason = if admission == crate::frame_pacing::RedrawAdmission::Wait {
            WaitReason::of(status, ready, self.present_pacer.last_picture, gate)
        } else {
            WaitReason::Admitted
        };
        (admission, reason)
    }
    fn redraw(&mut self) -> Result<(), String> {
        // A window minimised to nothing still takes its due pictures; a
        // visible window settling after a resize waits as before.
        let unprepared = match &mut self.window {
            Some(state) => !state.surface.prepare()?,
            None => false,
        };
        if unprepared && !self.update_window_hidden() {
            return Ok(());
        }
        let vibration_available = self.native_vibration_available();
        let rumble_device_selected = self.rumble_device_selected();
        let haptics_unavailable = self.haptics_unavailable().map(str::to_owned);
        let battle_camera_available = self.native_battle_camera_available();
        self.presenter
            .set_texture_filter(self.playback_settings.texture_filter);
        self.presenter
            .set_texture_filtering(self.playback_settings.texture_filtering);
        if let Some(runtime) = &self.runtime {
            runtime.set_texture_filtering(self.playback_settings.texture_filtering);
        }
        self.presenter.depth_of_field_enabled = self.playback_settings.depth_of_field.enabled();
        self.presenter.black_bars = self.playback_settings.black_bars;
        self.presenter.keep_events_framed = self.settings.keep_events_framed;
        self.presenter.display = if self.settings.aspect_ratio.wide_display() {
            lycoris_render::view::DisplayMode::SixteenNine
        } else {
            lycoris_render::view::DisplayMode::FourThree
        };
        self.poll_playback();
        let (skip_running, skip_available) = self
            .runtime
            .as_ref()
            .map(|runtime| {
                let status = runtime.game_status();
                (status.event_skip, status.event_skip_available)
            })
            .unwrap_or_default();
        // A sent skip counts as covered until the game reports it running;
        // one the game refused lets the cover go after a moment.
        if skip_running
            || self
                .event_skip_sent
                .is_some_and(|sent| sent.elapsed() > Duration::from_secs(1))
        {
            self.event_skip_sent = None;
        }
        if self.runtime.is_none() {
            self.event_skip_cover.clear();
            self.event_skip_wanted = None;
            self.event_skip_sent = None;
        }
        let skip_covered =
            skip_running || self.event_skip_wanted.is_some() || self.event_skip_sent.is_some();
        self.event_skip_running = skip_covered;
        let skip_prompt_shown = self.settings.event_skip
            && skip_available
            && !skip_running
            && self.event_skip_prompt.offered()
            && !self.event_skip_menu_open();
        // The touch controls show their own Skip button; the full pad has a
        // Square to hold, so the prompt shows with it.
        let skip_on_touch = self.touch_controls_visible() && !self.touch_overlay.full_pad_shown();
        let mut skip_clicked = false;
        let mut skip_cover = 0.0;
        let (admission, wait_reason) = self.redraw_admission();
        let frame_started = Instant::now();
        let probing = crate::metrics::cadence_probe::enabled();
        if probing {
            self.redraw_probe
                .poll(frame_started, admission, wait_reason);
        }
        if !redraw_due(admission, frame_started, self.next_ui_paint) {
            return Ok(());
        }
        if probing {
            self.redraw_probe.started(frame_started, self.next_ui_paint);
        }
        let slot = self.next_ui_paint;
        self.next_ui_paint = next_redraw_deadline(self.next_ui_paint, frame_started);
        let settings_first_paint = self.capture_settings
            && capture_phase_armed(self.smoke_field || self.capture_field, self.field_mode)
            && self.presenter.uploaded_tick().is_some_and(|tick| {
                self.window
                    .as_ref()
                    .is_some_and(|window| window.surface.pending_capture_ticks().contains(&tick))
            });
        if settings_first_paint {
            self.capture_settings = false;
            self.open_settings(crate::settings_service::SettingsCaller::Application);
            self.native_settings
                .open_control_group(self.capture_settings_group);
            self.ctx.all_styles_mut(|style| style.animation_time = 0.0);
        }
        let movie_owns_picture = self.movie_owns_picture();
        let mut playtest_context = self.playtest_boundary_context();
        playtest_context.presented_frame = Some(self.frames.saturating_add(1));
        let upscaled_disk = self.upscaled_disk_use();
        let active_audio_language = self.loaded_voice_language();
        let Some(state) = &mut self.window else {
            return Ok(());
        };
        let render_started = Instant::now();
        if !movie_owns_picture && let Some(runtime) = &self.runtime {
            let render = state.surface.render_state();
            runtime.set_upload_device(&render.device);
            if probing {
                crate::playback::gate_miss::clear();
            }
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
            if probing && !ready {
                let gate = crate::playback::gate_miss::take();
                if admission == crate::frame_pacing::RedrawAdmission::Picture {
                    self.redraw_probe
                        .skipped("not_ready", gate.code(), &gate.detail());
                } else if self.presenter.has_staged_picture() {
                    // A UI redraw paints the old game picture while the one
                    // drawn ahead waits.
                    self.redraw_probe.repeated(gate.code(), &gate.detail());
                }
            }
            if let Some(id) = self.presenter.take_dissolve_capture_ready() {
                let _ = runtime.send(TransportCommand::DissolveCaptureReady {
                    epoch: runtime.epoch(),
                    id,
                });
            }
            if let Some(id) = self.presenter.take_battle_capture_ready() {
                let _ = runtime.send(TransportCommand::BattleCaptureReady {
                    epoch: runtime.epoch(),
                    id,
                });
            }
            if admission == crate::frame_pacing::RedrawAdmission::Picture && !ready {
                // Usually a lock the picture worker held for a moment: the
                // next poll, a millisecond on, can still show the picture in
                // this refresh rather than the next.
                if self.redraw_retried != Some(slot) {
                    self.next_ui_paint = slot;
                    self.redraw_retried = Some(slot);
                }
                return Ok(());
            }
        }
        if !self.deferred_boot_picture.is_empty()
            && (self.presenter.uploaded_tick() == Some(0)
                || (self.native_title_reset_boot
                    && self.runtime.as_ref().is_some_and(|runtime| {
                        runtime.game_status().native_title_after_reset_prepared
                    })))
        {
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
        let render_ms = render_started.elapsed().as_secs_f64() * 1000.0;
        // The screen takes pictures slower than the game makes them: a plain
        // game picture nothing waits to see is retired unseen in its turn.
        // Only the game itself shows every picture; the title passes over
        // them, so no screen can hold it.
        let plain_picture = !unprepared
            && self.field_mode
            && !movie_owns_picture
            && !self.smoke_field
            && !self.capture_field
            && admission == crate::frame_pacing::RedrawAdmission::Picture
            && self.presenter.picture_pending_paint()
            && self
                .runtime
                .as_ref()
                .and_then(|runtime| runtime.presentation_status())
                .is_some_and(|status| {
                    status.phase == crate::simulation_worker::PresentationPhase::Playing
                        && status.step_runs_pending == 0
                        && !status.picture_paint_pending()
                });
        let mut skip_picture = plain_picture && self.picture_skip.skip_next();
        // The shown picture stayed behind the clock that admits pictures: one
        // is retired unseen and the line of waiting pictures is one shorter.
        if plain_picture
            && !skip_picture
            && let Some(runtime) = &self.runtime
            && let Some(tick) = self.presenter.pending_paint_tick()
            && let Some(behind) = self
                .picture_catch_up
                .retire(runtime.slot().ticks_past(runtime.epoch(), tick))
        {
            if crate::accuracy_log::session_notes_enabled() {
                eprintln!(
                    "picture catch-up: tick {tick} was {behind} ticks behind its sound; retired unseen"
                );
            }
            skip_picture = true;
        }
        let acquire_started = Instant::now();
        let acquired = if unprepared || skip_picture {
            None
        } else {
            state.surface.acquire()?
        };
        let Some(frame) = acquired else {
            // Nothing can be painted while the window is hidden: what was
            // drawn offscreen counts as shown, so the game carries on.
            if unprepared || skip_picture || self.update_window_hidden() {
                self.retire_unseen_picture(movie_owns_picture);
                if probing {
                    self.redraw_probe.forget_present();
                }
            } else if probing {
                let outcome = self
                    .window
                    .as_ref()
                    .map_or("none", |state| state.surface.last_acquire());
                self.redraw_probe.skipped("acquire", outcome, "-");
            }
            return Ok(());
        };
        let acquire_ms = acquire_started.elapsed().as_secs_f64() * 1000.0;
        self.ui_redraw_pending = false;
        let movie_texture = if movie_owns_picture {
            self.movies.texture()
        } else {
            None
        };
        let movie_picture = movie_texture.and(self.movies.picture_stamp());
        let menu_display = if self.settings.aspect_ratio.wide_display() {
            lycoris_render::view::DisplayMode::SixteenNine
        } else {
            lycoris_render::view::DisplayMode::FourThree
        };
        // The game picture's own aspect: the one its packet was drawn for,
        // which follows the engine's live wide-display bit. A picture drawn
        // before a switch keeps its shape while it stays on screen; host
        // menus and Settings keep the setting.
        let picture_ratio = self.presenter.picture_aspect();
        let window_pixels = crate::frame_surface::window_size(&state.window);
        if crate::geometry_view::fit_window()
            && let Some(base) = self.fit_target.follow(
                window_pixels.width,
                window_pixels.height,
                self.playback_settings.resolution.size()[1],
                Instant::now(),
            )
        {
            // The window settled on the other base: the engine switches
            // its wide-display bit as a Config change would, mid-event and
            // mid-battle too. A script that already read the bit keeps that
            // shot's zoom until it reads it again.
            eprintln!(
                "fit.base: {base:?} for a {}x{} window",
                window_pixels.width, window_pixels.height
            );
            if let Some(runtime) = &self.runtime
                && let Err(error) =
                    runtime.set_wide_display(base == lycoris_render::view::DisplayMode::SixteenNine)
            {
                eprintln!("fit.base: the engine refused the switch: {error}");
            }
        }
        // What the window shows past the engine's own frame is on screen for
        // the engine too: nothing extra unless Fit to window widens it.
        if let Some(runtime) = &self.runtime {
            let target = crate::geometry_view::CaptureTarget::picture();
            let extent = crate::geometry_view::picture_canvas(
                crate::geometry_view::fit_base(),
                [target.width, target.height],
            );
            runtime.set_view_extent([extent.x, extent.y]);
        }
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
        // Fit to window: a Save/Load page fills what the picture fills (the
        // window, up to the canvas cap) and keeps its layout in the centred
        // `menu_canvas`.
        let menu_frame = if crate::geometry_view::fit_window() {
            let composed = menu_display.display_aspect();
            let shown = f64::from(
                lycoris_render::view::CanvasExtent::for_aspect(
                    window_pixels.width.max(1) as f32 / window_pixels.height.max(1) as f32,
                    composed,
                    lycoris_render::view::FIT_EXTENSION_MAX,
                )
                .display_aspect(composed),
            );
            [
                (f64::from(window_pixels.height) * shown)
                    .min(f64::from(window_pixels.width))
                    .round()
                    .max(f64::from(menu_canvas[0])) as u32,
                (f64::from(window_pixels.width) / shown)
                    .min(f64::from(window_pixels.height))
                    .round()
                    .max(f64::from(menu_canvas[1])) as u32,
            ]
        } else {
            menu_canvas
        };
        // Settings and Save/Load draw their text with the session's text
        // font, Smooth included.
        let glyphs = self.presenter.overlay_assets();
        self.native_settings.set_glyphs(glyphs.clone());
        if let Some(menu) = self.title_load_menu.as_mut() {
            menu.set_glyphs(glyphs.clone());
        }
        if let Some(menu) = self.field_save_menu.as_mut() {
            menu.set_glyphs(glyphs);
        }
        let title_load_texture = self
            .title_load_menu
            .as_mut()
            .map(|menu| {
                menu.render(
                    state.surface.render_state(),
                    menu_display,
                    menu_canvas,
                    menu_frame,
                )
            })
            .transpose()
            .map_err(|error| error.to_string())?;
        let field_save_texture = self
            .field_save_menu
            .as_mut()
            .map(|menu| {
                menu.render(
                    state.surface.render_state(),
                    menu_display,
                    menu_canvas,
                    menu_frame,
                )
            })
            .transpose()
            .map_err(|error| error.to_string())?;
        let settings_texture = if self.settings_session.is_some() {
            self.native_settings
                .render_art(
                    state.surface.render_state(),
                    menu_display,
                    menu_canvas,
                    menu_frame,
                )
                .map_err(|error| error.to_string())?
        } else {
            None
        };
        let mut settings_actions = Vec::new();
        let mut choose = None;
        let mut library_play = None;
        let mut library_remove = None;
        let mut recent_forget = None;
        let mut back_to_title = false;
        let mut startup_settings = false;
        let mut remember_changed = false;
        let mut upscale_cancel = false;
        let mut input = state.input.take_egui_input(&state.window);
        if cfg!(target_os = "ios") {
            // egui-winit takes the safe area for the screen; the UI covers
            // the whole drawable (`frame_surface::window_size`).
            let size = crate::frame_surface::window_size(&state.window);
            let points = egui::vec2(size.width as f32, size.height as f32)
                / state.window.scale_factor() as f32;
            input.screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, points));
        }
        if self.settings_session.is_some()
            && !self.state_io.paused()
            && !self.settings_pad.is_empty()
        {
            let sample = self
                .settings_pad
                .iter()
                .filter(|(at, _, _)| *at <= self.settings_tick)
                .max_by_key(|(at, _, _)| *at);
            let mut held = sample.map_or(0, |(_, held, _)| *held);
            if let Some((_, _, sticks)) = sample {
                if sticks[0] < 64 {
                    held |= 128;
                }
                if sticks[0] > 192 {
                    held |= 32;
                }
                if sticks[1] < 64 {
                    held |= 16;
                }
                if sticks[1] > 192 {
                    held |= 64;
                }
            }
            self.settings_scripted_held
                .update(&mut self.editor_events, held);
        }
        input.events.append(&mut self.editor_events);
        // `touch_controls_visible`, by field: the window is borrowed here.
        let touch_visible = touch_controls_shown(
            self.source.is_some(),
            self.settings_session.is_some(),
            self.settings.selected_device.as_deref(),
        );
        if touch_visible {
            self.touch_icons.sync(&self.ctx);
        }
        let mut output = self.ctx.run_ui(input, |root| {
            let ctx = root.ctx().clone();
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(egui::Color32::BLACK))
                .show(root, |ui| {
                let available = ui.max_rect();
                let ratio = if self.settings.aspect_ratio.wide_display() {
                    16.0 / 9.0
                } else {
                    4.0 / 3.0
                };
                let fit = |ratio: f32| {
                    egui::vec2(
                        (available.height() * ratio).min(available.width()),
                        (available.width() / ratio).min(available.height()),
                    )
                };
                let picture = egui::Rect::from_center_size(available.center(), fit(ratio));
                // The presenter's picture is placed at its packet's aspect,
                // not the setting's (`Presenter::picture_display`).
                let mut native_picture =
                    egui::Rect::from_center_size(available.center(), fit(picture_ratio));
                // Fit to window with the touch controls in the band below:
                // the picture sits at the top, where the overlay maps taps.
                if touch_visible
                    && let Some(band) = self.touch_overlay.band_picture()
                {
                    let scale = ctx.pixels_per_point().max(f32::EPSILON);
                    native_picture = egui::Rect::from_min_max(
                        (band.min.to_vec2() / scale).to_pos2(),
                        (band.max.to_vec2() / scale).to_pos2(),
                    );
                }
                if self.required_mod_wait.is_some() {
                    // Only the native Mods window below, with the selected disc’s artwork.
                } else if self.source.is_none()
                    && let Some(flow) = &self.upscale_flow
                {
                    // A game waits on its upscaled textures: the bake's
                    // progress takes the game list's place.
                    let (progress, _) = flow.bake.progress();
                    upscale_cancel = crate::startup_screen::show_bake(
                        ui,
                        self.startup_splash.as_ref(),
                        &crate::startup_screen::BakeView {
                            permille: progress.permille,
                            baked: progress.baked,
                            elapsed: flow.started.elapsed(),
                            stopping: flow.bake.cancelling(),
                        },
                    );
                } else if self.source.is_none() {
                    if self.library.is_none()
                        && let Some(games) = crate::game_library::games_dir()
                    {
                        if let Some(documents) = games.parent() {
                            crate::game_library::adopt_loose(documents, &games);
                            // Where the smooth text font's files go, shown
                            // in the Files app (`font_glyphs::app_font_directories`).
                            let _ = std::fs::create_dir_all(documents.join("Fonts"));
                        }
                        self.library = Some(crate::game_library::scan(&games));
                    }
                    // Desktop: the games that loaded before, newest first
                    // (iOS lists its own library instead).
                    let recent: Vec<crate::game_library::LibraryEntry> = if self.library.is_none() {
                        self.settings
                            .recent_games()
                            .iter()
                            .filter_map(|path| crate::game_library::entry_for(path))
                            .collect()
                    } else {
                        Vec::new()
                    };
                    let library = match self.library.as_deref() {
                        Some(entries) => Some(crate::startup_screen::LibraryView {
                            entries,
                            confirming: self.library_remove.as_deref(),
                            recent: false,
                        }),
                        None if !recent.is_empty() => Some(crate::startup_screen::LibraryView {
                            entries: &recent,
                            confirming: None,
                            recent: true,
                        }),
                        None => None,
                    };
                    let actions = crate::startup_screen::show(
                        ui,
                        self.startup_splash.as_ref(),
                        Some(&mut self.settings.remember_boot_source),
                        self.picker.is_none() && !self.settings_session.is_some(),
                        library,
                    );
                    if actions.load_game { choose = Some(source_picker::SourceKind::Iso); }
                    library_play = actions.play;
                    library_remove = actions.remove;
                    recent_forget = actions.forget;
                    startup_settings = actions.settings;
                    remember_changed = actions.remember_changed;
                } else {
                    if movie_texture.is_some() {
                        // The FMV aspect setting, in a centred frame of its own
                        // aspect.
                        let display = self.settings.movie_display();
                        let movie = egui::Rect::from_center_size(
                            available.center(),
                            fit(display.display_aspect()),
                        );
                        ui.scope_builder(egui::UiBuilder::new().max_rect(movie), |ui| {
                            self.movies.central(ui, movie_view::MovieViewMode {
                                display,
                                picture_only: true,
                            });
                        });
                    } else if !self.logo_visible && let Some(texture) = self.presenter.texture() {
                        let target = self.presenter.display_dimensions();
                        let content = self.presenter.display_content_rect(picture_ratio);                        ui.scope_builder(egui::UiBuilder::new().max_rect(native_picture), |ui| {
                            crate::picture_placement::show(
                                ui,
                                texture,
                                target,
                                native_picture.size(),
                                picture_ratio,
                                content,
                                egui::Sense::hover(),
                            );
                        });
                    }
                    // Fit to window frames the title phase (logo, prologue,
                    // title menu): its backdrop is staged for the composed
                    // frame and ends just past it, so the sides are black
                    // from its first picture, as they are for the logo.
                    // "Keep events framed" eases bars in over the
                    // sides while an event holds the camera.
                    let canvas = self.presenter.picture_canvas();
                    let fit = self.settings.aspect_ratio.fit_window() && !canvas.is_none();
                    let level = if fit && !self.field_mode {
                        self.event_bars.hold(Instant::now())
                    } else {
                        let event = fit
                            && self.settings.keep_events_framed
                            && self.presenter.picture_event_framing();
                        self.event_bars.follow(event, Instant::now())
                    };
                    if level > 0.0 && !self.logo_visible && movie_texture.is_none() {
                        for bar in event_bar_rects(native_picture, canvas, level) {
                            ui.painter().rect_filled(bar, 0.0, egui::Color32::BLACK);
                        }
                    }
                    // The Event Skip prompt, under the host fade and menus.
                    if skip_prompt_shown
                        && !skip_on_touch
                        && !self.logo_visible
                        && let Some(art) = self.native_settings.artwork_mut()
                    {
                        let now = Instant::now();
                        let [fx0, fy0, fx1, fy1] = canvas.composed_fraction();
                        let size = native_picture.size();
                        let composed = egui::Rect::from_min_max(
                            native_picture.min + egui::vec2(size.x * fx0, size.y * fy0),
                            native_picture.min + egui::vec2(size.x * fx1, size.y * fy1),
                        );
                        if ui.input(|input| input.pointer.delta() != egui::Vec2::ZERO) {
                            self.event_skip_prompt.reveal(now);
                        }
                        if let Some(rect) = crate::event_skip_prompt::rect(composed) {
                            let alpha = self.event_skip_prompt.alpha(now);
                            let response = ui.interact(
                                rect,
                                egui::Id::new("event-skip-prompt"),
                                egui::Sense::click(),
                            );
                            let hovered = response.hovered() && alpha > 0.0;
                            if hovered {
                                self.event_skip_prompt.hovered(now);
                            }
                            let grow = ui.ctx().animate_bool_with_time(
                                egui::Id::new("event-skip-prompt-grow"),
                                hovered,
                                0.12,
                            );
                            skip_clicked = response.clicked();
                            crate::event_skip_prompt::paint(
                                ui.painter(),
                                composed,
                                art,
                                alpha,
                                self.event_skip_prompt.progress(now),
                                grow,
                            );
                        }
                    }
                    if self.logo_visible && let Some(logo) = &self.logo {
                        let texture_size = logo.size();
                        let (rect, uv) = if self.logo_from_mod {
                            let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                            (mod_logo_rect(picture, texture_size), uv)
                        } else {
                            let scale = picture.height() / 448.0;
                            let rect = egui::Rect::from_center_size(picture.center(), egui::vec2(398.0, 62.0) * scale);
                            let uv = egui::Rect::from_min_max(
                                egui::pos2(1.0 / texture_size[0] as f32, 1.0 / texture_size[1] as f32),
                                egui::pos2(399.0 / texture_size[0] as f32, 63.0 / texture_size[1] as f32),
                            );
                            (rect, uv)
                        };
                        ui.painter().image(logo.id(), rect, uv, egui::Color32::WHITE);
                    }
                    // The host fade covers the game picture too when its
                    // aspect differs from the setting's.
                    ui.painter().rect_filled(picture.union(native_picture), 0.0,
                        egui::Color32::from_black_alpha((self.black.clamp(0.0, 1.0) * 255.0) as u8));
                    // A running Event Skip is covered in black, under the menus.
                    let cover = self.event_skip_cover.follow(skip_covered, Instant::now());
                    skip_cover = cover;
                    if cover > 0.0 {
                        ui.painter().rect_filled(picture.union(native_picture), 0.0,
                            egui::Color32::from_black_alpha((cover * 255.0).round() as u8));
                    }
                    let runner = self.event_skip_runner.follow(skip_covered, cover, Instant::now());
                    if let Some((frames, standing)) = runner
                        && let Some(art) = self.native_settings.artwork_mut()
                    {
                        let [fx0, fy0, fx1, fy1] = canvas.composed_fraction();
                        let size = native_picture.size();
                        let composed = egui::Rect::from_min_max(
                            native_picture.min + egui::vec2(size.x * fx0, size.y * fy0),
                            native_picture.min + egui::vec2(size.x * fx1, size.y * fy1),
                        );
                        crate::event_skip_prompt::paint_runner(
                            ui.painter(), composed, art, frames, standing, cover,
                        );
                    }
                    if native_reset::startup_splash_visible(
                        self.title_warmed_up,
                        self.native_title_reset_boot,
                        self.boot.state(),
                        !self.deferred_boot_picture.is_empty(),
                    ) {
                        crate::startup_screen::show(ui, self.startup_splash.as_ref(), None, false, None);
                    }
                    if let Some(texture) = field_save_texture.or(title_load_texture) {
                        // The page's own frame: the picture's box, wider or
                        // taller under Fit to window.
                        let page = egui::Rect::from_center_size(
                            available.center(),
                            crate::picture_placement::fit(
                                available.size(),
                                menu_frame[0] as f32 / menu_frame[1] as f32,
                            ),
                        );
                        ui.painter().image(texture,page,egui::Rect::from_min_max(egui::pos2(0.0,0.0),egui::pos2(1.0,1.0)),egui::Color32::WHITE);
                    } else if let Some(endpoint) = self.endpoint
                        && self.settings_session.is_none()
                    {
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
                if let Some(session) = &mut self.settings_session {
                    ui.scope_builder(egui::UiBuilder::new().max_rect(picture), |ui| {
                        settings_actions = self.native_settings.show(ui, session, &mut self.controls_editor,
                            &self.devices, crate::native_settings::NativeSettingsContext {
                                art: settings_texture,
                                paused: self.state_io.paused(),
                                touch_back: crate::touch_overlay::TOUCH_CONTROLS,
                                art_extent: [
                                    menu_frame[0] as f32 / menu_canvas[0] as f32,
                                    menu_frame[1] as f32 / menu_canvas[1] as f32,
                                ],
                                source: self.source.as_deref(),
                                upscaled_disk,
                                audio_devices: &self.settings_audio_devices,
                                audio_output_status: self.settings_output_status.as_deref(),
                                pending_restart: &self.settings_service.as_ref().map_or_else(Vec::new, SettingsService::pending_restart),
                                available_font_cuts: &self.settings_font_cuts,
                                active_audio_language,
                                english_voice_available: active_audio_language == Some(crate::audio_language::AudioLanguage::English)
                                    || self.settings_alternate_audio.as_ref().is_some_and(|source| source.coverage.complete()
                                        && source.language == crate::audio_language::AudioLanguage::English),
                                japanese_voice_available: active_audio_language == Some(crate::audio_language::AudioLanguage::Japanese)
                                    || self.settings_alternate_audio.as_ref().is_some_and(|source| source.coverage.complete()
                                        && source.language == crate::audio_language::AudioLanguage::Japanese),
                                audio_language_status: self.settings_audio_status.as_deref(),
                                message_font_supported: self.normal_save_build.is_none_or(|build|
                                    lycoris_render::font_glyphs::switchable(build).is_ok()),
                                vibration_available,
                                rumble_device_selected,
                                haptics_unavailable: haptics_unavailable.as_deref(),
                                battle_camera_available,
                                developer: crate::playback::debug_menu_enabled(),
                                error: self.controller_error.as_deref(),
                                stick: self.settings_stick,
                            });
                    });
                }
            });
            // The picture fills CentralPanel. A label appended underneath can
            // be clipped completely, leaving an unexplained black fade. The
            // same text is shown in the window. A capture run, a playtest log
            // or a hidden window has only the log to go by.
            if self.error != self.logged_error {
                if let Some(error) = &self.error {
                    eprintln!("game.error: {error}");
                }
                self.logged_error.clone_from(&self.error);
            }
            if let Some(error) = &self.error {
                status_box(&ctx, "game-runtime-error", egui::Align2::LEFT_TOP, egui::vec2(12.0, 48.0),
                    egui::RichText::new(error).color(egui::Color32::LIGHT_RED), 640.0);
            }
            if let Some(message) = &self.state_io.message {
                status_box(&ctx, "lycostate-status", egui::Align2::LEFT_TOP, egui::vec2(12.0, 12.0),
                    egui::RichText::new(message), 640.0);
            }
            // A mods warning (a loaded slot's mods are not active) shows for
            // a few seconds and never stops play.
            if let Some(message) = crate::mods_load::take_notice() {
                self.mods_notice = Some((message, Instant::now() + Duration::from_secs(10)));
            }
            if self.mods_notice.as_ref().is_some_and(|(_, until)| Instant::now() >= *until) {
                self.mods_notice = None;
            }
            if let Some((message, _)) = &self.mods_notice {
                status_box(&ctx, "mods-notice", egui::Align2::CENTER_TOP, egui::vec2(0.0, 12.0),
                    egui::RichText::new(message).color(egui::Color32::YELLOW), 560.0);
            }
            // Ordinary play shows nothing when it skips unimplemented behavior;
            // the accuracy log keeps the record. A `--playtest` launch also
            // shows it on screen.
            if self.error.is_none() && self.playtest.shows_runtime_notices() {
                crate::accuracy_log::show_notices(&ctx, if self.state_io.message.is_some() { 72.0 } else { 12.0 });
            }
            if let Some(message) = self.playtest.status_text() {
                egui::Area::new(egui::Id::new("playtest-status"))
                    .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-12.0, -12.0))
                    .show(&ctx, |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            ui.set_max_width(420.0);
                            ui.small(message);
                        });
                    });
            }
            if touch_visible {
                let painter = ctx.layer_painter(egui::LayerId::new(
                    egui::Order::Foreground,
                    egui::Id::new("touch controls"),
                ));
                self.touch_overlay
                    .paint(&painter, 1.0 / ctx.pixels_per_point(), &self.touch_icons);
            }
        });
        state
            .input
            .handle_platform_output(&state.window, output.platform_output);
        // A click or tap on the showing prompt asks for the skip at once.
        if skip_clicked && self.event_skip_prompt.activate(Instant::now()) {
            self.event_skip_wanted = Some(self.pad.held & lycoris_engine::pad::TRIANGLE == 0);
        }
        // The sound fades with the cover, and the skip starts only once the
        // picture is fully covered.
        let sound = 1.0 - skip_cover;
        if sound != self.event_skip_sound {
            self.event_skip_sound = sound;
            if let Err(error) = self.media.client().set_output_fade(sound) {
                eprintln!("event skip sound fade failed: {error}");
            }
        }
        if skip_cover >= 1.0
            && let Some(partial) = self.event_skip_wanted.take()
            && let Some(runtime) = &self.runtime
        {
            let _ = runtime.send(TransportCommand::EventSkip { partial });
            self.event_skip_sent = Some(Instant::now());
        }
        let primitives = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        if self.settings_session.is_some()
            && self
                .settings_captures
                .iter()
                .any(|capture| capture.tick == self.settings_tick)
        {
            let meshes = primitives
                .iter()
                .filter_map(|primitive| match &primitive.primitive {
                    egui::epaint::Primitive::Mesh(mesh) => {
                        Some((mesh.texture_id, mesh.vertices.len()))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            eprintln!(
                "verification.settings-paint tick={} world_tick={} artwork={settings_texture:?} meshes={meshes:?}",
                self.settings_tick,
                self.runtime
                    .as_ref()
                    .map_or(0, |runtime| runtime.game_status().tick.0)
            );
        }
        let menu_picture = if self.title_load_menu.is_some() {
            title_load_texture.map(|texture| (self.load_menu_tick, texture))
        } else {
            None
        };
        let settings_picture =
            if self.settings_session.is_some() && !self.settings_captures.is_empty() {
                settings_texture
                    .or_else(|| self.startup_splash.as_ref().map(egui::TextureHandle::id))
                    .map(|texture| (self.settings_tick, texture))
            } else {
                None
            };
        let picture = settings_picture
            .or(menu_picture)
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
        let paint_result = state.surface.paint(
            frame,
            output.pixels_per_point,
            &primitives,
            &mut output.textures_delta,
            picture.filter(|_| {
                included
                    && (capture_armed || menu_picture.is_some() || settings_picture.is_some())
                    && !settings_first_paint
            }),
        );
        let manual_readback = state.surface.take_manual_readback();
        // A verification file can fail after this surface was already presented.
        // Consume its manual readback now, while its picture metadata is current.
        let presented_at = state.surface.take_presentation();
        let presented = presented_at.is_some();
        if probing && let Some(at) = presented_at {
            self.redraw_probe.presented(at, acquire_ms);
        }
        let native_picture_tick = (included
            && menu_picture.is_none()
            && self.settings_session.is_none()
            && field_save_texture.is_none()
            && self.runtime.is_some())
        .then(|| self.presenter.uploaded_tick())
        .flatten();
        let picture_kind = if self.settings_session.is_some() {
            "application_settings"
        } else if self.title_load_menu.is_some() {
            "title_load_menu"
        } else if field_save_texture.is_some() {
            "field_save_menu"
        } else if movie_included {
            "movie"
        } else if native_picture_tick.is_some() {
            "native"
        } else {
            "application"
        };
        let next_frame = self.frames.saturating_add(1);
        let paint_seconds = playtest::finish_surface_paint(
            &mut self.playtest,
            &mut self.frames,
            presented,
            manual_readback,
            playtest::PresentedMoment {
                context: playtest_context,
                frame: next_frame,
                picture_tick: native_picture_tick,
                movie_frame: movie_picture
                    .filter(|_| movie_included)
                    .map(|(frame, _)| frame),
                picture_kind: picture_kind.into(),
                native_picture_epoch: native_picture_tick.map(|_| self.presenter.epoch()),
            },
            paint_result,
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
            if let Some(runtime) = &self.runtime {
                let audio = runtime.audio_counters();
                eprintln!(
                    "verification.field.audio picture_tick={:?} sample_tick={} attached={} muted={} {}",
                    picture.map(|(tick, _)| tick),
                    runtime.game_status().tick.0,
                    audio.attached,
                    audio.muted,
                    audio.summary()
                );
            }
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
        // About two hours at 60 fps: a long playtest trace keeps its acquire
        // and render rows.
        if self.cadence_rows < 432_000 && crate::metrics::cadence_probe::enabled() {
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
                    u8::from(self.settings_session.is_some())
                ),
            );
            self.cadence_rows += 1;
        }
        if let Some(runtime) = &mut self.runtime {
            runtime.preparation_feedback(frame_started.elapsed());
        }
        self.frames += 1;
        if self.settings_session.is_some() && !settings_first_paint {
            self.native_settings.acknowledge_painted();
        }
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
        } else if !movie_owns_picture {
            self.last_movie_picture = None;
        }
        // Picture holds time out only while the game picture is on screen,
        // not under Settings, the title menu or a movie.
        if !settings_first_paint
            && menu_picture.is_none()
            && self.settings_session.is_none()
            && !movie_owns_picture
            && let Some(runtime) = &self.runtime
        {
            runtime.host_showed_game_picture();
        }
        // The verification editor gets one layout paint at the held picture
        // before capture; do not acknowledge/release that hold on its sizing frame.
        let painted_tick = self.presenter.mark_painted(
            included
                && !settings_first_paint
                && menu_picture.is_none()
                && self.settings_session.is_none(),
        );
        if let Some(tick) = painted_tick
            && let Some(runtime) = &mut self.runtime
        {
            self.present_pacer
                .record(self.frames as u32, runtime.epoch(), tick, None);
            runtime.poll_presented(runtime.epoch(), tick);
            runtime.sample_presented_audio(tick);
            if self.field_mode {
                log_picture_skip(
                    self.picture_skip
                        .shown_after(Duration::from_secs_f64(acquire_ms / 1000.0)),
                );
                log_picture_skip(
                    self.picture_skip
                        .consumed(Instant::now(), runtime.epoch(), tick),
                );
            }
        }
        apply_window_mode(&state.window, &self.settings);
        state.surface.follow_window_mode();
        // The surface gave a frame again: a hidden span may end here, and
        // its line names the first tick painted after it.
        if self.hidden.is_some() {
            self.update_window_hidden();
        }
        if self.hidden.is_none()
            && let Some(ended) = self.hidden_ended.take()
        {
            eprintln!("{}", hidden_end_line(&ended, painted_tick));
        }
        if back_to_title {
            self.endpoint = None;
            self.boot = BootController::default();
            self.next_tick = Instant::now();
        }
        if self.settings_session.is_some() && !self.state_io.paused() {
            self.settings_tick = self.settings_tick.saturating_add(1);
        }
        if remember_changed {
            self.persist_startup_preferences();
        }
        if startup_settings {
            self.open_settings(crate::settings_service::SettingsCaller::Startup);
        }
        for action in settings_actions {
            self.handle_settings_action(action);
        }
        if let Some(path) = library_remove {
            if self.library_remove.as_ref() == Some(&path) {
                if let Err(error) = crate::game_library::remove(&path) {
                    self.error = Some(format!("Could not remove the game: {error}"));
                }
                self.library = None;
                self.library_remove = None;
            } else {
                self.library_remove = Some(path);
            }
        }
        if let Some(path) = recent_forget {
            self.settings.forget_recent_source(&path);
            self.persist_startup_preferences();
        }
        self.follow_change_game();
        self.follow_upscale_flow(upscale_cancel);
        self.follow_upscaled_textures();
        if let Some(path) = library_play {
            self.attach(path);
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
            // Back from the background (iOS): continue where it paused, and
            // read the library again (a game may have arrived through Files
            // or "Open in" meanwhile).
            if self.suspended {
                self.suspended = false;
                self.library = None;
                // A call or Siri may have left the audio session inactive.
                if let Err(error) = lycoris_platform::audio_session::activate() {
                    eprintln!("game: the iOS audio session could not restart: {error}");
                }
                self.pause_if_needed();
                self.sync_settings_audio_pause(Instant::now());
                if cfg!(target_os = "ios") {
                    self.reset_ios_presentation(Instant::now());
                }
                self.ui_redraw_pending = true;
                if let Some(state) = &self.window {
                    state.window.request_redraw();
                }
            }
            return;
        }
        let result = (|| -> Result<WindowState, String> {
            self.startup_splash = Some(self.ctx.load_texture(
                "Lycoris Tales startup splash",
                load_startup_splash()?,
                egui::TextureOptions::LINEAR,
            ));
            let requested_present_mode = crate::frame_pacing::requested_present_mode()?;
            let picture_samples =
                crate::frame_pacing::picture_msaa_samples(self.playback_settings.anti_aliasing);
            let msaa_samples = crate::frame_pacing::window_msaa_samples(picture_samples);
            crate::host_aa_pass::set_fxaa(self.playback_settings.anti_aliasing.fxaa());
            let window = Arc::new(
                events
                    .create_window(
                        Window::default_attributes()
                            .with_title(crate::TITLE)
                            .with_visible(false)
                            .with_inner_size({
                                let (width, height) =
                                    self.initial_window.unwrap_or((1280.0, 720.0));
                                LogicalSize::new(width, height)
                            }),
                    )
                    .map_err(|e| e.to_string())?,
            );
            window_icon::show(&window, None);
            touch_bar::TouchBar::install(&window);
            // iOS: no home indicator over the picture, and a first swipe at
            // any screen edge goes to the game (the on-screen pad's thumbs),
            // a second to the system.
            #[cfg(target_os = "ios")]
            {
                use egui_winit::winit::platform::ios::{ScreenEdge, WindowExtIOS};
                // winit creates its window without a scene; place it in the
                // app's scene so iOS shows it.
                if let Ok(handle) = window.window_handle()
                    && let RawWindowHandle::UiKit(handle) = handle.as_raw()
                {
                    lycoris_platform::ios_scene::adopt_window(handle.ui_view);
                }
                window.set_prefers_home_indicator_hidden(true);
                window.set_preferred_screen_edges_deferring_system_gestures(ScreenEdge::ALL);
                window.set_prefers_status_bar_hidden(true);
            }
            // The viewer's LYCORIS_DX12_DXC_PATH diagnostic, honoured here too.
            let dynamic_dxc_path =
                crate::dxc_override::configured_dynamic_dxc_path().map_err(|e| e.to_string())?;
            if let Some(path) = &dynamic_dxc_path {
                eprintln!("game DX12 shader compiler: dynamic DXC from {path}");
            }
            let (mut surface, selection) =
                crate::backend_selection::select(self.backend, |backend| {
                    let mut setup =
                        WgpuSetupCreateNew::from_display_handle(events.owned_display_handle());
                    setup.instance_descriptor.backends = backend.wgpu_backends();
                    crate::dxc_override::apply_dynamic_dxc_override(
                        &mut setup.instance_descriptor,
                        dynamic_dxc_path.as_deref(),
                    );
                    setup.power_preference = egui_wgpu::wgpu::PowerPreference::HighPerformance;
                    crate::geometry_view::gpu_timing::configure(&mut setup);
                    crate::pass_timing::configure(&mut setup);
                    crate::scene_pass::request_framebuffer_fetch(&mut setup);
                    crate::msaa_support::configure(&mut setup);
                    crate::backend_selection::fit_limits_to_adapter(&mut setup);

                    if std::env::var_os("WGPU_DX12_USE_FRAME_LATENCY_WAITABLE_OBJECT").is_none() {
                        setup
                            .instance_descriptor
                            .backend_options
                            .dx12
                            .latency_waitable_object =
                            egui_wgpu::wgpu::Dx12UseFrameLatencyWaitableObject::DontWait;
                    }
                    if backend == crate::backend_selection::Backend::Dx12 {
                        eprintln!(
                            "game DX12 frame-latency policy: {:?}",
                            setup
                                .instance_descriptor
                                .backend_options
                                .dx12
                                .latency_waitable_object
                        );
                    }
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
                            msaa_samples,
                            dithering: false,
                            ..Default::default()
                        },
                        self.captures.clone(),
                        false,
                    ))
                })
                .map_err(|error| error.to_string())?;
            if !self.settings_captures.is_empty() || !self.load_menu_captures.is_empty() {
                surface.reserve_verification_captures()?;
            }
            eprintln!("{}", selection.summary());
            self.present_pacer.configure(Some(surface.present_mode()))?;
            let picture_samples = crate::msaa_support::supported_picture_samples(
                &surface.render_state().adapter,
                picture_samples,
            );
            crate::msaa_support::record_sample_ceiling(&surface.render_state().adapter);
            // Fit to window: the window's shape from the first frame, so
            // the first picture needs no re-layout.
            let picture_size = if crate::geometry_view::fit_window() {
                let pixels = window.inner_size();
                let aspect = pixels.width.max(1) as f32 / pixels.height.max(1) as f32;
                // The base the window suits, before the first picture.
                let base = crate::geometry_view::fit_base_for(aspect, None);
                crate::geometry_view::set_fit_base(base);
                if let Some(runtime) = &self.runtime
                    && let Err(error) =
                        runtime.set_wide_display(self.settings.aspect_ratio.wide_display())
                {
                    eprintln!("fit.base: {base:?} could not reach the engine: {error}");
                }
                crate::geometry_view::fit_picture_size(
                    self.playback_settings.resolution.size()[1],
                    aspect,
                    base,
                )
            } else {
                self.playback_settings.resolution.size()
            };
            crate::geometry_view::set_picture_target(picture_size, picture_samples);
            eprintln!(
                "game picture: resolution={} ({} lines) anti_aliasing={} picture_samples={picture_samples}",
                self.playback_settings.resolution.label(),
                self.playback_settings.resolution.size()[1],
                self.playback_settings.anti_aliasing.label(),
            );
            crate::pass_timing::install(
                &surface.render_state().device,
                &surface.render_state().queue,
            );
            let adapter = surface.render_state().adapter.get_info();
            eprintln!(
                "game adapter: name={} backend={:?} device_type={:?}",
                adapter.name, adapter.backend, adapter.device_type
            );
            eprintln!(
                "game presentation: monitor_refresh_millihertz={:?} mode={:?} requested={} supported={:?} maximum_frame_latency={} audio_present_pacer={} msaa_samples={msaa_samples} drawable={}x{} scale={:.2}",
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
                surface.drawable_size()[0],
                surface.drawable_size()[1],
                window.scale_factor(),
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
                // Portal dialogs belong to this window, so the desktop keeps
                // them above it (X11 only, see `portal_parent`). Every picker
                // opened later takes it from here.
                #[cfg(target_os = "linux")]
                if let Some(parent) = portal_parent(&state.window) {
                    source_picker::SourcePicker::set_parent_window(parent);
                }
                // DirectInput needs the window; Apple's GameController and
                // Linux's evdev need none.
                let window =
                    state
                        .window
                        .window_handle()
                        .ok()
                        .and_then(|handle| match handle.as_raw() {
                            RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as usize),
                            _ => None,
                        });
                let windowless = cfg!(any(target_vendor = "apple", target_os = "linux"));
                if let Some(window) = window.or(windowless.then_some(0)) {
                    match InputManager::new(window) {
                        Ok(manager) => self.controllers = Some(manager),
                        Err(error) => self.controller_error = Some(error.to_string()),
                    }
                }
                if let Some(manager) = &mut self.controllers
                    && let Err(error) = manager.select_device(self.settings.selected_device.clone())
                {
                    self.controller_error = Some(error.to_string());
                }
                // The window's device sizes the upscaled pictures' budgets
                // before the game it shows is loaded.
                let render = state.surface.render_state();
                crate::upscaled::size_budgets(&render.adapter, &render.device);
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
                    self.window_icon.shown(&state.window);
                }
            }
            Err(error) => {
                self.error = Some(error);
                events.exit();
            }
        }
    }
    fn window_event(&mut self, events: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if self.poll_shutdown(events) {
            return;
        }
        if crate::touch_overlay::TOUCH_CONTROLS
            && let WindowEvent::Touch(touch) = &event
            && touch.phase == egui_winit::winit::event::TouchPhase::Started
            && !self.touch_controls_visible()
            && touch_controls_shown(
                self.source.is_some(),
                self.settings_session.is_some(),
                Some(crate::touch_overlay::DEVICE_ID),
            )
        {
            self.touch_tapped = true;
        }
        // A touch that lands on the on-screen pad is the pad's alone.
        if let WindowEvent::Touch(touch) = &event
            && self.touch_controls_visible()
        {
            let phase = match touch.phase {
                egui_winit::winit::event::TouchPhase::Started => {
                    crate::touch_overlay::Phase::Started
                }
                egui_winit::winit::event::TouchPhase::Moved => crate::touch_overlay::Phase::Moved,
                egui_winit::winit::event::TouchPhase::Ended
                | egui_winit::winit::event::TouchPhase::Cancelled => {
                    crate::touch_overlay::Phase::Ended
                }
            };
            let position = [touch.location.x as f32, touch.location.y as f32];
            if self.touch_overlay.touch(touch.id, phase, position) {
                self.ui_redraw_pending = true;
                return;
            }
        }
        // The desktop preview: the mouse is one finger.
        if crate::touch_overlay::preview() && self.touch_controls_visible() {
            let taken = match &event {
                WindowEvent::CursorMoved { position, .. } => self
                    .touch_overlay
                    .pointer_moved([position.x as f32, position.y as f32]),
                WindowEvent::MouseInput {
                    state,
                    button: egui_winit::winit::event::MouseButton::Left,
                    ..
                } => self
                    .touch_overlay
                    .pointer_button(*state == egui_winit::winit::event::ElementState::Pressed),
                _ => false,
            };
            if taken {
                self.ui_redraw_pending = true;
                return;
            }
        }
        let Some(state) = &mut self.window else {
            return;
        };
        if state.window.id() != id {
            return;
        }
        let response = state.input.on_window_event(&state.window, &event);
        if crate::frame_pacing::request_redraw_from_event(response.repaint, &event) {
            self.ui_redraw_pending = true;
        }
        match event {
            WindowEvent::CloseRequested => {
                self.stop_motor_output(true);
                events.exit();
            }
            WindowEvent::Resized(size) => {
                if cfg!(target_os = "ios") {
                    eprintln!(
                        "ios window: resized {}x{}, inner {:?}, outer {:?}, scale {}",
                        size.width,
                        size.height,
                        state.window.inner_size(),
                        state.window.outer_size(),
                        state.window.scale_factor()
                    );
                }
                state.surface.resize(size.width, size.height);
                self.picture_skip.reset();
                self.window_interacting = true;
                state.window.request_redraw();
            }
            WindowEvent::Moved(_) => {
                self.window_interacting = true;
                state.surface.update_picture_hold();
                state.window.request_redraw();
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                state.surface.update_picture_hold();
                self.picture_skip.reset();
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
            }
            WindowEvent::Occluded(occluded) => {
                let returning = self.occluded && !occluded;
                self.occluded = occluded;
                // Paint once on return even if no picture is due, so the
                // surface is asked again and the window shows the game.
                if !occluded {
                    self.ui_redraw_pending = true;
                }
                if cfg!(target_os = "ios") && returning {
                    self.reset_ios_presentation(Instant::now());
                }
            }
            WindowEvent::Focused(focused) => {
                let returning = !self.focused && focused;
                self.focused = focused;
                // A refresh rate changed in the system settings shows here.
                if cfg!(target_os = "ios") && returning {
                    self.reset_ios_presentation(Instant::now());
                } else if focused {
                    state.surface.update_picture_hold();
                }
                // Background Input: the controller carries on across a focus
                // change, so its motors and held buttons are left alone.
                let background = self.settings.background_input;
                if !focused && !background {
                    self.stop_motor_output(false);
                }
                if !background {
                    self.input_release_gate.block();
                }
                if !focused {
                    self.keyboard = 0;
                    self.held_keys.clear();
                    self.editor_keyboard.clear(&mut self.editor_events);
                    if !background {
                        self.input_release_gate.block();
                        self.controller_applications.clear();
                    }
                }
            }
            WindowEvent::KeyboardInput { ref event, .. } => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    let key = format!("{code:?}");
                    let mapped_navigation = if self.settings_session.is_some()
                        && self.focused
                        && !self.state_io.paused()
                        && !self.controls_editor.capturing()
                        && !self.controls_editor.waiting_for_release()
                        && self.input_release_gate.allows()
                    {
                        let resolved = self
                            .settings_session
                            .as_ref()
                            .unwrap()
                            .draft
                            .game
                            .resolve_keyboard(InputContext::Menus, &[key.clone()]);
                        let mut menu_held = resolved.held;
                        if resolved.sticks[0] < -0.5 {
                            menu_held |= 128;
                        }
                        if resolved.sticks[0] > 0.5 {
                            menu_held |= 32;
                        }
                        if resolved.sticks[1] < -0.5 {
                            menu_held |= 16;
                        }
                        if resolved.sticks[1] > 0.5 {
                            menu_held |= 64;
                        }
                        Some(menu_held)
                    } else {
                        None
                    };
                    self.editor_keyboard.update(
                        &mut self.editor_events,
                        &key,
                        event.state.is_pressed(),
                        event.repeat,
                        mapped_navigation,
                    );
                    if event.state.is_pressed() {
                        if self.focused {
                            track_key_press(&mut self.held_keys, &key, event.repeat);
                        }
                        if !event.repeat && self.controls_editor.capturing() {
                            let mut changed = false;
                            if let Some(session) = &mut self.settings_session {
                                changed = self
                                    .controls_editor
                                    .capture_keyboard(&mut session.draft.game, key);
                            }
                            self.input_release_gate.block();
                            if changed {
                                self.handle_settings_action(
                                    crate::native_settings::NativeSettingsAction::Edited(
                                        crate::settings_service::SettingId::ControlBindings,
                                    ),
                                );
                            }
                        } else if !event.repeat && self.focused {
                            self.keyboard_shortcuts(code, key);
                        }
                    } else {
                        self.held_keys.retain(|k| k != &key);
                    }
                }
            }
            WindowEvent::RedrawRequested if self.suspended => {}
            WindowEvent::RedrawRequested => {
                if crate::metrics::cadence_probe::enabled() {
                    self.redraw_probe.redraw_event(Instant::now());
                }
                let frames = self.frames;
                if let Err(error) = self.redraw() {
                    eprintln!("game redraw: {error}");
                    self.error = Some(error);
                    events.exit();
                } else if self.window_interacting {
                    // Inside the drag/resize loop: run this frame's work and
                    // ask for the next paint. A paint that drew nothing waits
                    // briefly instead of spinning until a picture is due.
                    self.frame_work(events);
                    if self.frames == frames {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    if let Some(state) = &self.window {
                        state.window.request_redraw();
                        if crate::metrics::cadence_probe::enabled() {
                            self.redraw_probe.requested(Instant::now());
                        }
                    }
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
        if self.poll_shutdown(events) {
            return;
        }
        self.window_interacting = false;
        // An error from before there is a window to paint it in (the renderer
        // failing to start) is written to the log here. On iOS run_app never
        // returns, so nothing after the loop reports it: it left only a black
        // screen and an empty log.
        self.log_error_once();
        self.frame_work(events);
    }
    fn suspended(&mut self, _events: &ActiveEventLoop) {
        // iOS only: the app is leaving the foreground. Pause the game and its
        // sound, stop the motors and leave what has been written on disk.
        self.suspended = true;
        self.stop_motor_output(false);
        self.pause_if_needed();
        self.sync_settings_audio_pause(Instant::now());
        crate::metrics::cadence_probe::flush();
    }
    fn memory_warning(&mut self, _events: &ActiveEventLoop) {
        eprintln!("game: the system reported low memory");
    }
    fn user_event(&mut self, events: &ActiveEventLoop, _: ()) {
        self.poll_shutdown(events);
    }
    fn exiting(&mut self, _events: &ActiveEventLoop) {
        self.shutdown();
    }
}
impl Game {
    /// One pass of the event loop's per-frame work: device check, picker,
    /// boot ticks, polls and redraw scheduling.
    /// Hand the Confirm Button setting to the app's own menus and touch
    /// controls (this thread, over the loaded disc's own confirm button) and
    /// the session whenever it, the disc or the runtime changes. A refused
    /// send is retried next frame.
    fn sync_confirm_buttons(&mut self) {
        let swapped = self.settings.confirm_swapped;
        let circle_default = self.normal_save_build == Some(lycoris_core::GameBuild::Japan);
        let epoch = self.runtime.as_ref().map(|runtime| runtime.epoch());
        if self.confirm_pushed == Some((swapped, circle_default, epoch)) {
            return;
        }
        lycoris_engine::pad::set_confirm_layout(swapped, circle_default);
        if let Some(runtime) = &self.runtime
            && runtime.set_confirm_swapped(swapped).is_err()
        {
            return;
        }
        self.confirm_pushed = Some((swapped, circle_default, epoch));
    }

    fn reset_ios_presentation(&mut self, now: Instant) {
        // Keep the last painted tick and the audio clock. Only the timing
        // observations from before the interruption have gone stale.
        self.last_ios_poll = Some(now);
        self.next_ui_paint = self.next_ui_paint.max(now);
        self.redraw_retried = None;
        self.picture_skip.reset();
        self.picture_catch_up.reset();
        self.redraw_probe.forget_present();
        self.ui_redraw_pending = true;
        if let Some(state) = &mut self.window {
            state.surface.update_picture_hold();
        }
    }

    fn observe_ios_poll(&mut self, now: Instant) {
        // System overlays can stop the run loop without a suspend/resume pair.
        if let Some(previous) = self.last_ios_poll.replace(now)
            && now.duration_since(previous) >= crate::frame_pacing::PictureSkip::GAP
        {
            self.reset_ios_presentation(now);
        }
    }

    fn frame_work(&mut self, events: &ActiveEventLoop) {
        if self.suspended {
            return;
        }
        if cfg!(target_os = "ios") {
            self.observe_ios_poll(Instant::now());
        }
        if let Some(state) = &self.window
            && let Err(error) = state.surface.check_device()
        {
            self.error = Some(error);
            self.stop_motor_output(true);
            events.exit();
            return;
        }
        self.sync_motor_output();
        self.sync_confirm_buttons();
        if let Some(result) = self
            .picker
            .as_mut()
            .and_then(source_picker::SourcePicker::poll)
        {
            self.picker = None;
            // An import adds a game to the library.
            self.library = None;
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
                Instant::now() + crate::frame_pacing::AudioPresentPacer::POLL_INTERVAL,
            ));
            return;
        }
        self.poll_required_mod();
        if self.required_mod_wait.is_none()
            && let Some((path, _)) = self.pending_source_setup.take()
        {
            self.finish_source_setup(path);
        }
        if let Some(state) = &self.window {
            let face = self
                .runtime
                .as_ref()
                .and_then(cutscene_view::PlaybackRuntime::controlled_face);
            self.window_icon.sync(&state.window, face);
        }
        let party = self
            .runtime
            .as_ref()
            .and_then(cutscene_view::PlaybackRuntime::party_facts);
        self.touch_bar.sync(party.as_ref());
        self.poll_state_io();
        self.poll_normal_save();
        self.pause_if_needed();
        self.update_window_hidden();
        self.poll_playback();
        self.poll_playtest();
        self.poll_field_save_menu();
        self.poll_settings();
        if self.settings_exit_after_return && self.settings_return_verified {
            events.exit();
            return;
        }
        if self.smoke_frames.is_some()
            && self
                .verification_frame_diagnostic
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(5))
        {
            self.verification_frame_diagnostic = Some(Instant::now());
            eprintln!(
                "verification.frame-progress frames={} world_tick={} uploaded={:?} ready={:?} paused={} settings={} phase={:?} {}",
                self.frames,
                self.runtime
                    .as_ref()
                    .map_or(0, |runtime| runtime.game_status().tick.0),
                self.presenter.uploaded_tick(),
                self.runtime
                    .as_ref()
                    .and_then(|runtime| self.presenter.ready_tick(runtime.slot())),
                self.paused,
                self.settings_session.is_some(),
                self.runtime
                    .as_ref()
                    .map(|runtime| runtime.game_status().phase),
                self.media.client().diagnostic_line()
            );
        }
        let context = if self.settings_session.is_some()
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
        // The touch controls' pad bits join the keyboard's, so every gate
        // and transition rule applies to them alike.
        let touch = self.touch_input(context);
        let mut keyboard_input = self
            .keyboard_resolution
            .resolve(&self.settings, context, &self.held_keys)
            .clone();
        touch.merge_into(&mut keyboard_input);
        if context != previous_context {
            let mut previous = self
                .settings
                .resolve_keyboard(previous_context, &self.held_keys);
            touch.merge_into(&mut previous);
            self.input_release_gate
                .context_changed(previous.held, keyboard_input.held);
        }
        self.keyboard = if self.focused && !self.settings_session.is_some() {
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
        let mut follow = None;
        if let Some(manager) = &mut self.controllers {
            #[cfg(target_os = "ios")]
            manager.set_touch_controls(Some((
                crate::touch_overlay::DEVICE_ID,
                crate::touch_overlay::DEVICE_NAME,
                self.touch_overlay.state(),
            )));
            let mut devices_refreshed = false;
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
                                kind: device.kind,
                            })
                            .collect();
                        devices_refreshed = true;
                    }
                    Err(error) => eprintln!("controller.refresh_failed: {error}"),
                }
                crate::metrics::cadence_probe::record(
                    "game_controller_refresh",
                    &format!("{:.3}", refresh_started.elapsed().as_secs_f64() * 1000.0),
                );
                self.next_devices = now + Duration::from_secs(1);
            }
            if devices_refreshed
                && !self.devices.is_empty()
                && !self.controls_editor.capturing()
                && self.controls_editor.pending_conflict().is_none()
                && self.settings_finishing.is_none()
                && self.settings_completion.is_none()
            {
                // iOS starts on the touch controls; a controller takes over
                // once pressed.
                let attached: &[ControllerDeviceView] = if crate::touch_overlay::TOUCH_CONTROLS {
                    let touch = self
                        .devices
                        .iter()
                        .position(|device| device.id == crate::touch_overlay::DEVICE_ID);
                    touch.map_or(&[], |index| &self.devices[index..=index])
                } else {
                    &self.devices
                };
                let initialized = if !self.settings.needs_controller_setup(attached) {
                    false
                } else if let Some(service) = &mut self.settings_service {
                    let result = if let Some(session) = &mut self.settings_session {
                        service.initialize_connected_controller_in_session(session, attached)
                    } else {
                        service.initialize_connected_controller(attached)
                    };
                    match result {
                        Ok(initialized) => {
                            if initialized {
                                self.settings = service.effective().game.clone();
                            }
                            initialized
                        }
                        Err(error) => {
                            eprintln!("controller.initialize_failed: {error}");
                            false
                        }
                    }
                } else if self.settings_session.is_none() {
                    self.settings.initialize_connected_controller(attached)
                } else {
                    false
                };
                if initialized {
                    self.keyboard = 0;
                    self.input_release_gate.block();
                    self.controller_applications.clear();
                    self.controls_editor.require_release();
                }
            }
            #[cfg(target_os = "ios")]
            let pressed = manager.pressed_pad();
            #[cfg(not(target_os = "ios"))]
            let pressed: Option<String> = None;
            let tapped = std::mem::take(&mut self.touch_tapped);
            let may_follow = !self.controls_editor.capturing()
                && self.controls_editor.pending_conflict().is_none()
                && self.settings_finishing.is_none()
                && self.settings_completion.is_none();
            if crate::touch_overlay::TOUCH_CONTROLS && may_follow {
                let selected = match &self.settings_session {
                    Some(session) => session.draft.game.selected_device.clone(),
                    None => self.settings.selected_device.clone(),
                };
                follow = touch_hot_plug_target(
                    &self.devices,
                    selected.as_deref(),
                    pressed.as_deref(),
                    tapped,
                )
                .cloned();
            } else if devices_refreshed && may_follow {
                let selected = match &self.settings_session {
                    Some(session) => session.draft.game.selected_device.clone(),
                    None => self.settings.selected_device.clone(),
                };
                follow = hot_plug_target(
                    self.known_devices.as_deref(),
                    &self.devices,
                    selected.as_deref(),
                )
                .cloned();
                self.known_devices = Some(
                    self.devices
                        .iter()
                        .map(|device| device.id.clone())
                        .collect(),
                );
            }
            let selected = if self.settings_session.is_some() {
                self.settings_session
                    .as_ref()
                    .unwrap()
                    .draft
                    .game
                    .selected_device
                    .clone()
            } else {
                self.settings.selected_device.clone()
            };
            if manager.selected_device() != selected.as_deref() {
                self.keyboard = 0;
                self.input_release_gate.block();
                self.controller_applications.clear();
                let started = Instant::now();
                if let Err(error) = manager.select_device(selected.clone()) {
                    eprintln!("controller.select_failed: {error}");
                }
                if crate::metrics::cadence_probe::enabled() {
                    crate::metrics::cadence_probe::record(
                        "game_controller_select",
                        &format!("{:.3}", started.elapsed().as_secs_f64() * 1000.0),
                    );
                }
            }
            // The controllers seen, the one selected and whether the touch
            // controls show, written when any of it changes: without them a
            // touch device with no pad on screen has nothing to go by.
            let controls = format!(
                "controls: devices [{}]; selected {:?}; touch controls {}",
                self.devices
                    .iter()
                    .map(|device| format!("{} ({})", device.name, device.id))
                    .collect::<Vec<_>>()
                    .join(", "),
                selected,
                if touch_controls_shown(
                    self.source.is_some(),
                    self.settings_session.is_some(),
                    selected.as_deref(),
                ) {
                    "shown".to_owned()
                } else {
                    format!(
                        "hidden (game {}, settings {})",
                        if self.source.is_some() {
                            "running"
                        } else {
                            "none"
                        },
                        if self.settings_session.is_some() {
                            "open"
                        } else {
                            "closed"
                        },
                    )
                }
            );
            if self.controls_logged.as_ref() != Some(&controls) {
                eprintln!("{controls}");
                self.controls_logged = Some(controls);
            }
            let was_connected = self.controller_connected;
            let poll_started = Instant::now();
            manager.set_background_input(self.settings.background_input);
            // Whether the controller is listened to: the keyboard always
            // needs the window's focus.
            let pad_focus = self.focused || self.settings.background_input;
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
            if self.settings_session.is_some() && pad_focus {
                let mut held = 0;
                let mut stick = [0.0; 2];
                if raw.connected
                    && let Some(session) = &self.settings_session
                    && !self.controls_editor.capturing()
                    && !self.controls_editor.waiting_for_release()
                    && self.input_release_gate.allows_movement()
                    && !self.state_io.paused()
                {
                    let input = session.draft.game.resolve_controller(
                        InputContext::Menus,
                        &raw.buttons,
                        &raw.axes,
                        &raw.hats,
                    );
                    (held, stick) = self.native_settings.controller_navigation(
                        self.input_release_gate.filter_controller_held(input.held),
                        [input.sticks[0], input.sticks[1]],
                    );
                }
                self.editor_held.update(&mut self.editor_events, held);
                self.editor_repeat
                    .run(&mut self.editor_events, held, Instant::now());
                self.settings_stick = stick;
            } else {
                self.editor_held.clear(&mut self.editor_events);
                self.editor_repeat = Default::default();
                self.settings_stick = [0.0; 2];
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
            if !self.paused && self.focused && self.input_release_gate.allows_movement() {
                for (index, value) in keyboard_input.sticks.iter().enumerate() {
                    if value.abs() > 0.0 {
                        sticks[index] = ((value + 1.0) * 127.5).round() as u8;
                    }
                }
            }
            let controller_input = if raw.connected {
                self.settings
                    .resolve_controller(context, &raw.buttons, &raw.axes, &raw.hats)
            } else {
                Default::default()
            };
            if raw.connected && !self.paused {
                let resolved = &controller_input;
                if context != previous_context {
                    let previous = self.settings.resolve_controller(
                        previous_context,
                        &raw.buttons,
                        &raw.axes,
                        &raw.hats,
                    );
                    self.input_release_gate
                        .controller_context_changed(previous.held, resolved.held);
                }
                if pad_focus {
                    held |= self
                        .input_release_gate
                        .filter_controller_held(resolved.held);
                    if self.input_release_gate.allows_movement() {
                        for (i, value) in resolved.sticks.iter().enumerate() {
                            let combined = if value.abs() > keyboard_input.sticks[i].abs() {
                                *value
                            } else {
                                keyboard_input.sticks[i]
                            };
                            if combined.abs() > 0.0 {
                                sticks[i] = ((combined + 1.0) * 127.5).round() as u8;
                            }
                        }
                    }
                }
            }
            if pad_focus && self.input_release_gate.allows() {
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
                std::array::from_fn(|index| {
                    if controller_input.sticks[index].abs() > keyboard_input.sticks[index].abs() {
                        controller_input.sticks[index]
                    } else {
                        keyboard_input.sticks[index]
                    }
                }),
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
            if !self.paused && pad_focus && sample_allowed {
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
                .observe(keyboard_input.held, 0, keyboard_input.sticks);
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
                    let mut sticks = self.scripted_field_sticks;
                    if self.focused && self.input_release_gate.allows_movement() {
                        for (index, value) in keyboard_input.sticks.iter().enumerate() {
                            if value.abs() > 0.0 {
                                sticks[index] = ((value + 1.0) * 127.5).round() as u8;
                            }
                        }
                    }
                    sticks
                },
                pressure,
            );
            if self.paused {
                self.pad = Ps2PadState::default();
            }
        }
        if let Some(device) = follow {
            self.follow_controller(&device);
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
                        "verification.title tick={} phase={:?} flags={:?} held=0x{:04x} pressed=0x{:04x} boot={:?} movie_owner={} movie_picture={} paused={} preparation={} first_picture={:?} error={:?} runtime_stop={:?}",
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
        // The Event Skip prompt reads the mapped pad the game is sent.
        let (skip_running, skip_available) = self
            .runtime
            .as_ref()
            .map(|runtime| {
                let status = runtime.game_status();
                (status.event_skip, status.event_skip_available)
            })
            .unwrap_or_default();
        let skip_input = crate::event_skip_prompt::PromptInput {
            enabled: self.settings.event_skip
                && !skip_running
                && self.event_skip_wanted.is_none()
                && self.event_skip_sent.is_none()
                && !self.event_skip_menu_open(),
            available: skip_available,
            square: self.pad.held & lycoris_engine::pad::SQUARE != 0,
            now,
        };
        if self.event_skip_prompt.update(skip_input) && self.runtime.is_some() {
            self.event_skip_wanted = Some(self.event_skip_partial());
        }
        self.pad_delivery.pending.accumulate_sample(self.pad);
        if !self.state_io.paused()
            && !self.state_io.automatic_snapshot_pending()
            && self.development_entry.is_none()
            && let Some(runtime) = &self.runtime
            && let Some(pad) = self.pad_delivery.next(runtime.epoch())
            && runtime.send(TransportCommand::Pad(pad)).is_ok()
        {
            self.pad_delivery.acknowledge(runtime.epoch(), pad);
        }
        if self.source.is_some()
            && self.required_mod_wait.is_none()
            && self.error.is_none()
            && !self.paused
            && !self.state_io.automatic_snapshot_pending()
        {
            // R1/R2 at the title enter a development field only with
            // `--debug-menu`, after a 20-frame fade to black. The title takes
            // no more input meanwhile.
            if !self.field_mode
                && self.development_entry.is_none()
                && crate::playback::debug_menu_enabled()
                && self.boot.state() == BootState::TitleScript
                && !self.movies.has_script_owner()
                && let Some(source) = self.runtime.as_ref().and_then(|runtime| {
                    runtime
                        .game_status()
                        .title_flags
                        .development_entry(self.pad.held)
                })
            {
                self.development_entry = Some(source);
                self.fade = Some((true, 20, 0));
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
                                    // The desktop 99-slot view omits the game's port selector. Its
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
        self.sync_motor_output();
        // Render ahead: submit the next picture offscreen while this one is
        // on screen; the redraw then only promotes it through the same audio
        // gate. A render that runs long no longer lands on the due refresh.
        // `LYCORIS_GPU_AHEAD=0` draws each picture when due.
        if self.present_pacer.enabled
            && std::env::var_os("LYCORIS_GPU_AHEAD").is_none_or(|value| value != "0")
            && !self.movie_owns_picture()
            && let (Some(state), Some(runtime)) = (&self.window, &self.runtime)
            && self.presenter.epoch() == runtime.epoch()
        {
            self.presenter
                .stage_ahead(state.surface.render_state(), runtime.slot());
        }
        let (admission, wait_reason) = self.redraw_admission();
        let probing = crate::metrics::cadence_probe::enabled();
        // A hidden window's direct redraw below makes its own check.
        if probing && self.hidden.is_none() {
            self.redraw_probe
                .poll(Instant::now(), admission, wait_reason);
        }
        let ios = cfg!(target_os = "ios");
        let dispatch = redraw_dispatch(
            admission,
            if ios { Instant::now() } else { now },
            self.next_ui_paint,
            ios,
            self.hidden.is_some(),
        );
        match dispatch {
            RedrawDispatch::DrawNow if self.window.is_some() => {
                // redraw rechecks both admission and the deadline, including
                // when UIKit has already drawn the picture in this pass.
                if let Err(error) = self.redraw() {
                    eprintln!("game redraw: {error}");
                    self.error = Some(error);
                    events.exit();
                    return;
                }
                if self.smoke_frames.is_some_and(|limit| self.frames >= limit) {
                    events.exit();
                    return;
                }
            }
            RedrawDispatch::Request => {
                if let Some(state) = &self.window {
                    state.window.request_redraw();
                    if probing {
                        self.redraw_probe.requested(Instant::now());
                    }
                }
            }
            _ => {}
        }
        events.set_control_flow(ControlFlow::WaitUntil(
            now + crate::frame_pacing::AudioPresentPacer::POLL_INTERVAL,
        ));
    }
}
/// A status box sized to its message. An egui area keeps the size it had
/// the frame before, so one box reused for a longer message laid it out in
/// the old width, a word or two per line; each message gets its own area,
/// which measures it once. Long text still wraps at `max_width`.
fn status_box(
    ctx: &egui::Context,
    name: &'static str,
    anchor: egui::Align2,
    offset: egui::Vec2,
    text: egui::RichText,
    max_width: f32,
) {
    egui::Area::new(egui::Id::new((name, text.text())))
        .anchor(anchor, offset)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_max_width(max_width);
                ui.label(text);
            });
        });
}

impl Drop for Game {
    fn drop(&mut self) {
        self.shutdown();
    }
}
/// Print a fatal error, and show it in a dialog when no terminal would.
fn fail(context: &str, error: impl std::fmt::Display) -> ExitCode {
    eprintln!("{context}: {error}");
    lycoris_platform::console::report_fatal(&format!(
        "Lycoris Tales stopped because of an error:\n\n{error}"
    ));
    ExitCode::FAILURE
}
/// macOS shortcuts beside the remappable keys, as in other Mac apps: Cmd+,
/// opens Settings on the library screen (in a game it is Camp → Config) and
/// Ctrl+Cmd+F toggles full screen. A Mac keyboard's F-keys need fn, and macOS
/// keeps fn+F11 for Show Desktop.
fn apple_shortcut(
    mac: bool,
    modifiers: ModifiersState,
    code: KeyCode,
) -> Option<ApplicationAction> {
    if !mac {
        return None;
    }
    match code {
        KeyCode::Comma if modifiers == ModifiersState::SUPER => Some(ApplicationAction::Settings),
        KeyCode::KeyF if modifiers == ModifiersState::SUPER | ModifiersState::CONTROL => {
            Some(ApplicationAction::Fullscreen)
        }
        _ => None,
    }
}

fn launch_args() -> Vec<std::ffi::OsString> {
    // An installed iOS app has no command line; Documents/lycoris-args.txt
    // stands in for one (`lycoris_platform::launch`).
    launch_args_from(
        std::env::args_os().chain(lycoris_platform::launch::ios_arguments()),
        cfg!(target_vendor = "apple"),
    )
}

/// The command line, minus what macOS can add to an app it launches itself:
/// a `-psn_…` process number and `-NS…`/`-Apple…` defaults with their values.
/// None of the game's own options start with a single dash.
fn launch_args_from(
    args: impl IntoIterator<Item = std::ffi::OsString>,
    apple: bool,
) -> Vec<std::ffi::OsString> {
    if !apple {
        return args.into_iter().collect();
    }
    let mut kept = Vec::new();
    let mut skip_value = false;
    for arg in args {
        if std::mem::take(&mut skip_value) {
            continue;
        }
        let text = arg.to_string_lossy();
        if text.starts_with("-psn_") {
            continue;
        }
        if text.starts_with("-NS") || text.starts_with("-Apple") {
            skip_value = true;
            continue;
        }
        kept.push(arg);
    }
    kept
}

// Release Game's construction temporaries before UIKit enters its event loop.
#[inline(never)]
fn game_for_event_loop(args: Args) -> Box<Game> {
    Box::new(Game::new(args))
}

pub(crate) fn run() -> ExitCode {
    let args = match Args::try_parse_from(launch_args()) {
        Ok(args) => args,
        Err(error) => {
            let _ = error.print();
            if error.use_stderr() {
                lycoris_platform::console::report_fatal(&format!(
                    "Lycoris Tales could not start:\n\n{}",
                    error.render()
                ));
            }
            return ExitCode::from(u8::try_from(error.exit_code()).unwrap_or(2));
        }
    };
    // After the arguments: their file may set variables, which needs this
    // process to be single-threaded still.
    if let Err(error) = lycoris_platform::audio_session::activate() {
        eprintln!("game: the iOS audio session could not start: {error}");
    }
    if let Err(error) = lycoris_session_assets::preparation_service::Config::configure(
        args.map_preload.as_deref(),
        args.map_preload_budget_mib,
    ) {
        return fail("game", error);
    }
    crate::playback::set_debug_menu_enabled(args.debug_menu);
    crate::playback::set_kh2_debug_casts(args.kh2_cast.clone());
    crate::playback::set_kh2_debug_limits(args.kh2_limit.clone());
    crate::playback::set_defer_live_digests(true);
    // Only a `--playtest` launch logs the engine's `session.*` stand-in notes.
    if args.playtest {
        crate::accuracy_log::enable_session_notes();
    }
    let mut game = game_for_event_loop(args);
    if game.scripted_cross.is_some_and(|(start, end)| end <= start) {
        return fail("game", "--cross-release-tick must exceed --cross-tick");
    }
    for capture in game.captures.iter().chain(game.settings_captures.iter()) {
        if (capture.tick == 0 && game.captures.iter().any(|item| item.path == capture.path))
            || capture.path.exists()
            || capture.path.with_extension("json").exists()
        {
            return fail(
                "game capture",
                format_args!(
                    "ticks must be positive and output files must be new: {}",
                    capture.path.display()
                ),
            );
        }
        if let Some(parent) = capture.path.parent()
            && let Err(error) = std::fs::create_dir_all(parent)
        {
            return fail("game capture directory", error);
        }
    }
    // iOS 27 refuses apps without the scene life cycle; the delegate
    // Info.plist names must exist before UIKit starts.
    #[cfg(target_os = "ios")]
    lycoris_platform::ios_scene::register();
    let result = EventLoop::new().and_then(|events| {
        // Signals only wake the loop; the loop does the closing. iOS and
        // Android install nothing (see `lycoris_platform::shutdown`).
        let proxy = std::sync::Mutex::new(events.create_proxy());
        if let Err(error) = lycoris_platform::shutdown::install(move || {
            if let Ok(proxy) = proxy.lock() {
                let _ = proxy.send_event(());
            }
        }) {
            eprintln!("game: shutdown handlers not installed: {error}");
        }
        events.run_app(game.as_mut())
    });
    // Normally already done by `exiting`; covers run_app failing early.
    game.shutdown();
    let signal = game.shutdown_reason;
    let failure = result
        .err()
        .map(|error| error.to_string())
        .or_else(|| game.error.take());
    drop(game);
    match (failure, signal) {
        // The dialog is shown only after everything is released.
        (Some(error), _) => fail("game", error),
        (None, Some(reason)) => ExitCode::from(reason.exit_code()),
        (None, None) => ExitCode::SUCCESS,
    }
}

/// A key press joins the held set; an OS auto-repeat only re-asserts a key
/// that is still tracked. When a transition (a game reset, focus loss) has
/// cleared the set while the key stayed down, its repeats must not bring it
/// back: the release gate already saw it released, so a game-over confirm
/// still held into the reset would reach the title as a fresh Cross and skip
/// the Enix logo.
fn track_key_press(held: &mut Vec<String>, key: &str, repeat: bool) {
    if !repeat && !held.iter().any(|held| held == key) {
        held.push(key.to_owned());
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

/// The window and its safe area for the touch layout. On iOS the window is
/// the whole screen (`frame_surface::window_size`) and winit's inner
/// rectangle is the safe area within it.
fn touch_screen(window: &egui_winit::winit::window::Window) -> crate::touch_layout::Screen {
    let size = crate::frame_surface::window_size(window);
    let full = egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(size.width as f32, size.height as f32),
    );
    let safe = if cfg!(target_os = "ios") {
        match (window.inner_position(), window.outer_position()) {
            (Ok(inner), Ok(outer)) => {
                let inner_size = window.inner_size();
                egui::Rect::from_min_size(
                    egui::pos2((inner.x - outer.x) as f32, (inner.y - outer.y) as f32),
                    egui::vec2(inner_size.width as f32, inner_size.height as f32),
                )
                .intersect(full)
            }
            _ => full,
        }
    } else {
        full
    };
    crate::touch_layout::Screen {
        full,
        safe,
        scale: window.scale_factor() as f32,
        ..Default::default()
    }
}

fn touch_controls_shown(source: bool, settings: bool, selected: Option<&str>) -> bool {
    crate::touch_overlay::active()
        && source
        && !settings
        && (crate::touch_overlay::preview() || selected == Some(crate::touch_overlay::DEVICE_ID))
}

/// Field verification ticks belong to the field session, never the title warmup.
fn capture_phase_armed(field_verification: bool, field_session: bool) -> bool {
    !field_verification || field_session
}

#[cfg(test)]
#[path = "../tests/unit/game/tests.rs"]
mod tests;

impl Game {
    /// The touch controls show while a game runs and no Settings page is
    /// open: on iOS while they are the selected controller, in the desktop
    /// preview always.
    fn touch_controls_visible(&self) -> bool {
        touch_controls_shown(
            self.source.is_some(),
            self.settings_session.is_some(),
            self.settings.selected_device.as_deref(),
        )
    }
    /// Whether a skip asked for now stops where the running script hands
    /// over; with Triangle held it goes through the whole sequence.
    fn event_skip_partial(&self) -> bool {
        self.pad.held & lycoris_engine::pad::TRIANGLE == 0
    }
    /// A host menu, pause or error stands over the game: no Event Skip prompt.
    fn event_skip_menu_open(&self) -> bool {
        self.settings_session.is_some()
            || self.title_load_menu.is_some()
            || self.field_save_menu.is_some()
            || self.paused
            || self.error.is_some()
    }
    /// Advance the touch controls and read their input; nothing while hidden.
    fn touch_input(&mut self, context: InputContext) -> crate::touch_overlay::TouchOutput {
        if !crate::touch_overlay::active() {
            return Default::default();
        }
        if let Some(state) = &self.window {
            // Camp taps hit targets the presenter laid out for the shown
            // picture's own aspect, not the setting's.
            // Fit to window: the picture is the canvas and the plane the
            // composed 16:9 frame inside it.
            let display = self.presenter.picture_display();
            let canvas = self.presenter.picture_canvas();
            self.touch_overlay.resize(
                touch_screen(&state.window),
                display.display_aspect(),
                canvas,
            );
        }
        // Fit to window on a tall touch shape: the controls take the band
        // below the picture, as portrait emulators do.
        let band = self.settings.aspect_ratio.fit_window() && self.touch_controls_visible();
        self.touch_overlay.set_band(band);
        if !self.touch_controls_visible() {
            self.touch_overlay.release();
            return Default::default();
        }
        let status = self.runtime.as_ref().map(|runtime| runtime.game_status());
        let host = crate::touch_context::HostFacts {
            host_menu: self.title_load_menu.is_some() || self.field_save_menu.is_some(),
            movie: self.movie_owns_picture(),
            input_context: context,
        };
        self.touch_overlay.set_style(self.settings.touch.style());
        let skip_offered = self.settings.event_skip
            && self.event_skip_prompt.offered()
            && self.event_skip_wanted.is_none()
            && self.event_skip_sent.is_none()
            && !self.event_skip_menu_open();
        self.touch_overlay.set_event_skip(skip_offered);
        if self.touch_overlay.take_event_skip() && skip_offered {
            self.event_skip_wanted = Some(self.event_skip_partial());
        }
        self.touch_overlay.update(
            Instant::now(),
            status.as_ref().map_or(0, |status| status.tick.0),
            status.and_then(|status| status.touch),
            host,
            self.presenter.touch_camp(),
        );
        if self.touch_overlay.take_haptic() && self.settings.touch.haptics {
            #[cfg(target_os = "ios")]
            lycoris_platform::haptics::tap();
        }
        self.touch_overlay.output()
    }
    fn keyboard_shortcuts(&mut self, code: KeyCode, key: String) {
        if let Some(action) = apple_shortcut(cfg!(target_os = "macos"), self.modifiers, code) {
            self.perform_application_action(action);
            return;
        }
        let resolved = self.settings.resolve_keyboard(self.input_context, &[key]);
        for action in resolved.applications {
            self.perform_application_action(action);
        }
    }

    fn shortcut_allowed(&self, action: ApplicationAction) -> bool {
        let Some(session) = &self.settings_session else {
            return true;
        };
        // Binding capture owns its key, including function keys. Don't
        // start a second dialog or interrupt a settings handoff.
        if self.controls_editor.blocks_close()
            || self.settings_picker.is_some()
            || self.settings_finishing.is_some()
            || self.settings_completion.is_some()
        {
            return false;
        }
        use crate::settings_service::SettingsCaller;
        let in_game = session.caller() != SettingsCaller::Startup;
        let can_load = in_game
            && self.settings_audio_validation.is_none()
            && self.settings_picture_refresh.is_none();
        match action {
            ApplicationAction::Fullscreen => true,
            ApplicationAction::Pause => in_game || self.state_io.paused(),
            ApplicationAction::LoadState => can_load,
            // New Game has already stopped the title and has no field to capture yet.
            ApplicationAction::SaveState => can_load && session.caller() != SettingsCaller::NewGame,
            _ => false,
        }
    }

    fn perform_application_action(&mut self, action: ApplicationAction) {
        if !self.shortcut_allowed(action) {
            return;
        }
        match action {
            // In a game Settings is Camp → Config only: events choose their
            // framing from the aspect when they set a shot up, so a switch
            // mid-event would leave the old framing. The library screen has no
            // game running.
            ApplicationAction::Settings => {
                if self.source.is_none() {
                    self.open_settings(crate::settings_service::SettingsCaller::Startup);
                }
            }
            ApplicationAction::SaveState => self.begin_state_save(),
            ApplicationAction::LoadState => self.begin_state_load(),
            ApplicationAction::Pause => self.toggle_state_pause(),
            ApplicationAction::TogglePlaytest if self.playtest_available() => {
                self.toggle_playtest()
            }
            ApplicationAction::MarkPlaytestMoment if self.playtest_available() => {
                self.mark_playtest_issue()
            }
            ApplicationAction::TogglePlaytest | ApplicationAction::MarkPlaytestMoment => {}
            ApplicationAction::Fullscreen if !crate::game_settings::WINDOW_MODE_SETTING => {
                // The OS's own full screen, as the window's green button.
                if let Some(state) = &self.window {
                    let full = state.window.fullscreen().is_some();
                    state
                        .window
                        .set_fullscreen((!full).then_some(Fullscreen::Borderless(None)));
                }
            }
            ApplicationAction::Fullscreen => {
                self.settings.fullscreen = !self.settings.fullscreen;
                if let Some(service) = &mut self.settings_service {
                    service.set_session_fullscreen(self.settings.fullscreen);
                }
                if let Some(session) = &mut self.settings_session {
                    session.follow_fullscreen_shortcut(self.settings.fullscreen);
                }
                self.ui_redraw_pending = true;
            }
        }
    }

    /// Catch pending process-level requests into event-loop exit.
    fn poll_shutdown(&mut self, events: &ActiveEventLoop) -> bool {
        let Some(reason) = lycoris_platform::shutdown::requested() else {
            return false;
        };
        self.shutdown_reason = Some(reason);
        events.exit();
        true
    }

    /// Finalize captures while their owners are live. The event loop can
    /// terminate without returning to the caller, so release the surface here.
    fn shutdown(&mut self) {
        if std::mem::replace(&mut self.shutdown, true) {
            return;
        }
        self.shutdown_reason = self
            .shutdown_reason
            .or_else(lycoris_platform::shutdown::requested);
        let world_tick = self
            .runtime
            .as_ref()
            .map_or(0, |runtime| runtime.game_status().tick.0);
        use std::io::Write as _;
        let reason = self.shutdown_reason.map_or("window close", |r| r.label());
        let _ = writeln!(
            std::io::stderr(),
            "game: closing at world tick {world_tick} ({reason})"
        );
        self.stop_motor_output(true);
        self.finish_playtest_on_exit();
        self.finish_state_write_on_exit();
        self.poll_normal_save();
        if let Some(window) = &self.window {
            let pending = window.surface.pending_capture_ticks();
            self.check_exit_captures(&pending);
        }
        self.reset_source_session();
        self.controllers = None;
        crate::metrics::cadence_probe::flush();
        self.release_gpu();
    }

    fn check_exit_captures(&mut self, pending: &[u64]) {
        if self.shutdown_reason.is_none() && self.error.is_none() && !pending.is_empty() {
            self.error = Some(format!(
                "requested captures were not completed: {pending:?}"
            ));
        }
    }

    /// Give pending GPU work up to two seconds before dropping the surface.
    fn release_gpu(&mut self) {
        if let Some(state) = self.window.take() {
            let _ = state
                .surface
                .render_state()
                .device
                .poll(wgpu::PollType::Wait {
                    submission_index: None,
                    timeout: Some(Duration::from_secs(2)),
                });
            drop(state);
        }
    }
}

/// Fit to window: the picture target and the base (4:3 or 16:9) follow the
/// window's shape. A new size rebuilds the 3-D view and a new base switches
/// the engine, so both are committed only once the window has held that
/// shape for [`FitTarget::SETTLE`]; until then the old picture is shown
/// letterboxed at its own shape.
#[derive(Debug, Default)]
struct FitTarget {
    pending: Option<([u32; 2], lycoris_render::view::DisplayMode, Instant)>,
    committed: bool,
}

impl FitTarget {
    const SETTLE: std::time::Duration = std::time::Duration::from_millis(150);

    /// The new base when this call committed a switch, for the engine.
    fn follow(
        &mut self,
        width: u32,
        height: u32,
        resolution_height: u32,
        now: Instant,
    ) -> Option<lycoris_render::view::DisplayMode> {
        if width == 0 || height == 0 {
            return None;
        }
        let aspect = width as f32 / height as f32;
        let current_base = crate::geometry_view::fit_base();
        let base = crate::geometry_view::fit_base_for(aspect, Some(current_base));
        let wanted = crate::geometry_view::fit_picture_size(resolution_height, aspect, base);
        let current = crate::geometry_view::CaptureTarget::picture();
        if [current.width, current.height] == wanted && base == current_base {
            self.pending = None;
            self.committed = true;
            return None;
        }
        let settled = match self.pending {
            Some((size, pending_base, since)) if size == wanted && pending_base == base => {
                now.duration_since(since) >= Self::SETTLE
            }
            _ => {
                self.pending = Some((wanted, base, now));
                false
            }
        };
        if !settled && self.committed {
            return None;
        }
        crate::geometry_view::set_picture_target(wanted, current.sample_count);
        self.pending = None;
        self.committed = true;
        (base != current_base).then(|| {
            crate::geometry_view::set_fit_base(base);
            base
        })
    }
}

/// "Keep events framed": how far the bars have eased in, 0 (the full canvas)
/// to 1 (the composed 4:3 or 16:9 frame).
#[derive(Debug, Default)]
struct EventBars {
    level: f32,
    last: Option<Instant>,
}

impl EventBars {
    const SECONDS: f32 = 0.5;

    /// Bars fully in at once (the title phase), easing out from there once
    /// [`Self::follow`] takes over.
    fn hold(&mut self, now: Instant) -> f32 {
        self.level = 1.0;
        self.last = Some(now);
        1.0
    }

    fn follow(&mut self, on: bool, now: Instant) -> f32 {
        let step = self.last.map_or(0.0, |last| {
            now.duration_since(last).as_secs_f32() / Self::SECONDS
        });
        self.last = Some(now);
        let target = if on { 1.0 } else { 0.0 };
        self.level = if self.level < target {
            (self.level + step).min(target)
        } else {
            (self.level - step).max(target)
        };
        // Smoothstep: the bars start and settle gently.
        self.level * self.level * (3.0 - 2.0 * self.level)
    }
}

/// The bars over `picture` (a Fit to window canvas) at `level`: from each
/// extended edge in toward the composed frame.
fn event_bar_rects(
    picture: egui::Rect,
    canvas: lycoris_render::view::CanvasExtent,
    level: f32,
) -> Vec<egui::Rect> {
    let [fx0, fy0, fx1, fy1] = canvas.composed_fraction();
    let size = picture.size();
    let inner = egui::Rect::from_min_max(
        picture.min + egui::vec2(size.x * fx0, size.y * fy0),
        picture.min + egui::vec2(size.x * fx1, size.y * fy1),
    );
    let left = (inner.left() - picture.left()) * level;
    let top = (inner.top() - picture.top()) * level;
    let mut bars = Vec::new();
    if left > 0.0 {
        bars.push(egui::Rect::from_min_max(
            picture.min,
            egui::pos2(picture.left() + left, picture.bottom()),
        ));
        bars.push(egui::Rect::from_min_max(
            egui::pos2(picture.right() - left, picture.top()),
            picture.max,
        ));
    }
    if top > 0.0 {
        bars.push(egui::Rect::from_min_max(
            picture.min,
            egui::pos2(picture.right(), picture.top() + top),
        ));
        bars.push(egui::Rect::from_min_max(
            egui::pos2(picture.left(), picture.bottom() - top),
            picture.max,
        ));
    }
    bars
}

/// Where a mod's boot logo of `texture_size` texels is drawn in `picture`:
/// as wide as the disc's logo (398 of 640 pixels, scaled by the picture's
/// height over 448 lines like the disc's logo), as tall as the image's shape
/// gives, centred, and shrunk uniformly when it would be wider or taller
/// than `picture`.
fn mod_logo_rect(picture: egui::Rect, texture_size: [usize; 2]) -> egui::Rect {
    let [texture_width, texture_height] = texture_size;
    if texture_width == 0 || texture_height == 0 {
        return egui::Rect::from_center_size(picture.center(), egui::Vec2::ZERO);
    }
    let scale = picture.height() / 448.0;
    let width = 398.0 * scale;
    let mut size = egui::vec2(width, width * texture_height as f32 / texture_width as f32);
    let fit = (picture.width() / size.x).min(picture.height() / size.y);
    if fit.is_finite() && fit < 1.0 {
        size *= fit.max(0.0);
    }
    egui::Rect::from_center_size(picture.center(), size)
}
