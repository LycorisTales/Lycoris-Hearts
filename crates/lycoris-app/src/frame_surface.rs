//! Single-window surface ownership: acquire before sampling the picture clock.
//!
//! egui's stock Painter combines acquisition and painting, so selecting a
//! picture before calling it includes its surface wait in picture age. Keep
//! egui's renderer and the same surface/MSAA configuration, but expose the
//! acquisition boundary to the application's frame loop. No predicted tick,
//! engine clock change, or extra presentation is involved.
use crate::pass_timing::TimedPasses;
use egui_wgpu::{RenderState, RendererOptions, WgpuConfiguration, wgpu};
use egui_winit::winit::window::Window;

/// The size the game draws at, in pixels. On iOS winit's `inner_size` is the
/// safe area (the screen minus the notch and home-bar insets) while the view
/// and its Metal layer cover the whole screen, so a surface or UI sized from
/// it is stretched over the display; the whole screen is used there, and the
/// game's own layout keeps clear of the insets.
pub(crate) fn window_size(window: &Window) -> egui_winit::winit::dpi::PhysicalSize<u32> {
    if cfg!(target_os = "ios") {
        window.outer_size()
    } else {
        window.inner_size()
    }
}
#[path = "gpu_diagnostics.rs"]
mod gpu_diagnostics;
use std::{
    collections::VecDeque,
    io::BufRead,
    process::{Child, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

pub struct FrameSurface {
    render: RenderState,
    surface: wgpu::Surface<'static>,
    window: Arc<Window>,
    configuration: wgpu::SurfaceConfiguration,
    supported_present_modes: Vec<wgpu::PresentMode>,
    samples: u32,
    multisample: Option<wgpu::TextureView>,
    reconfigure: bool,
    resize: SurfaceResize,
    diagnostics: gpu_diagnostics::GpuDiagnostics,
    composition_probe: Option<DwmCompositionProbe>,
    captures: VecDeque<WindowCapture>,
    saved_capture_ticks: Vec<u64>,
    suspended_captures: Option<(VecDeque<WindowCapture>, Vec<u64>)>,
    manual_readback: Option<u64>,
    manual_readback_result: Option<(u64, Result<PresentedSurfaceImage, String>)>,
    last_presentation: Option<Instant>,
    /// Consecutive acquisitions that returned no image, for the cadence probe.
    skipped_acquires: u32,
    /// The last acquisition answered `Occluded`: the system says no part of
    /// the window can be seen. Timeouts and lost or outdated surfaces leave it.
    occluded: bool,
    /// The drawable size and scale last written to the log.
    logged_drawable: Option<([u32; 2], u64)>,
    gpu_timing: crate::geometry_view::gpu_timing::GpuTiming,
    /// Paints so far; the cadence probe's rows name each frame by it.
    paint_serial: u64,
    /// The last acquisition's outcome, as the cadence probe names it.
    last_acquire: &'static str,
    /// Refreshes each picture is held for on this surface, once set.
    picture_hold: Option<u32>,
    /// The hold the log last named.
    logged_picture_hold: u32,
    /// The full-screen mode the hold was last checked under.
    hold_window_mode: Option<egui_winit::winit::window::Fullscreen>,
    /// Runs finished-work callbacks while the cadence probe is on.
    _work_poller: Option<WorkPoller>,
}

/// Pixels copied from the submitted post-egui surface, then read back only
/// after that same surface was presented. PNG/disk work belongs to the recorder.
pub(crate) struct PresentedSurfaceImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub presented_at: Instant,
}

const MAX_MANUAL_READBACK_BYTES: u64 = 64 * 1024 * 1024;

// Interactive resizing can deliver a new extent on every host paint. Wait for
// a quiet interval before rebuilding the swap chain and its MSAA attachment.
const RESIZE_SETTLE: Duration = Duration::from_millis(150);
const RESIZE_MAX_DELAY: Duration = Duration::from_millis(500);

struct SurfaceResize {
    requested: [u32; 2],
    ready_after: Option<Instant>,
    started: Option<Instant>,
}

impl SurfaceResize {
    fn new(width: u32, height: u32) -> Self {
        Self {
            requested: [width, height],
            ready_after: None,
            started: None,
        }
    }

    fn request(&mut self, width: u32, height: u32, now: Instant) -> bool {
        if self.requested == [width, height] {
            return false;
        }
        if self.requested.contains(&0) || width == 0 || height == 0 {
            self.started = Some(now);
        } else {
            self.started.get_or_insert(now);
        }
        self.requested = [width, height];
        self.ready_after = Some(now + RESIZE_SETTLE);
        true
    }

    fn ready(&self, now: Instant) -> bool {
        self.requested[0] != 0
            && self.requested[1] != 0
            && (self.ready_after.is_none_or(|deadline| now >= deadline)
                || self
                    .started
                    .is_some_and(|start| now >= start + RESIZE_MAX_DELAY))
    }

    fn applied(&mut self) {
        self.ready_after = None;
        self.started = None;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowCaptureRequest {
    pub path: std::path::PathBuf,
    pub tick: u64,
}

impl FrameSurface {
    pub async fn new(
        window: Arc<Window>,
        mut config: WgpuConfiguration,
        options: RendererOptions,
        requested_captures: Vec<WindowCaptureRequest>,
        composition_probe: bool,
    ) -> Result<Self, String> {
        if options.depth_stencil_format.is_some() {
            return Err("window.surface: UI depth attachment is not configured".to_owned());
        }
        if let egui_wgpu::WgpuSetup::CreateNew(setup) = &mut config.wgpu_setup {
            crate::scene_pass::ordered_alpha_admission::configure(setup);
        }
        // Record the applied policy, not an inference from environment absence.
        // Auto may select DXC; qualification runs on this actual device.
        let compiler_policy = match &config.wgpu_setup {
            egui_wgpu::WgpuSetup::CreateNew(setup) => {
                format!(
                    "{:?}",
                    setup
                        .instance_descriptor
                        .backend_options
                        .dx12
                        .shader_compiler
                )
            }
            egui_wgpu::WgpuSetup::Existing(_) => {
                "existing instance (policy not exposed)".to_owned()
            }
        };
        let instance = config.wgpu_setup.new_instance().await;
        let surface = instance
            .create_surface(window.clone())
            .map_err(|error| format!("window.surface.create: {error}"))?;
        let render = RenderState::create(&config, &instance, Some(&surface), options)
            .await
            .map_err(|error| format!("window.surface.device: {error}"))?;
        // The DX12 compiler setting means nothing to another backend.
        let compiler_policy = if render.adapter.get_info().backend == wgpu::Backend::Dx12 {
            compiler_policy
        } else {
            "n/a".to_owned()
        };
        let diagnostics = gpu_diagnostics::GpuDiagnostics::new(&render.adapter.get_info());
        diagnostics.install(&render.device);
        crate::scene_pass::ordered_alpha_admission::install(&render, compiler_policy);
        let size = window_size(&window);
        let capabilities = surface.get_capabilities(&render.adapter);
        let mut configuration = surface
            .get_default_config(&render.adapter, size.width.max(1), size.height.max(1))
            .ok_or("window.surface: adapter has no compatible configuration")?;
        configuration.format = render.target_format;
        if !matches!(
            config.surface.present_mode,
            wgpu::PresentMode::AutoVsync | wgpu::PresentMode::AutoNoVsync
        ) && !capabilities
            .present_modes
            .contains(&config.surface.present_mode)
        {
            return Err(format!(
                "window.surface: explicitly requested present mode {:?} is unsupported; supported modes are {:?}",
                config.surface.present_mode, capabilities.present_modes
            ));
        }
        configuration.present_mode = config.surface.present_mode;
        configuration.view_formats = vec![render.target_format];
        let legacy_capture = WindowCapture::from_env()?;
        if legacy_capture.is_some() && !requested_captures.is_empty() {
            return Err(
                "window.capture: legacy LYCORIS_WINDOW_CAPTURE cannot be combined with \
                 --play-window-capture-ticks"
                    .to_owned(),
            );
        }
        let captures: VecDeque<_> = legacy_capture
            .into_iter()
            .chain(requested_captures.into_iter().map(|request| WindowCapture {
                path: request.path,
                tick: request.tick,
                required: true,
                accuracy_pause: false,
            }))
            .collect();
        if !captures.is_empty() {
            if !capabilities.usages.contains(wgpu::TextureUsages::COPY_SRC) {
                return Err("window.capture: acquired surface does not support COPY_SRC; no substitute image will be captured".into());
            }
            capture_bgra(configuration.format)?;
            configuration.usage |= wgpu::TextureUsages::COPY_SRC;
        }
        if let Some(latency) = config.surface.desired_maximum_frame_latency {
            configuration.desired_maximum_frame_latency = latency;
        }
        let composition_probe = composition_probe
            .then(DwmCompositionProbe::start)
            .transpose()?;
        let work_poller = WorkPoller::start(&render.device);
        let mut result = Self {
            render,
            surface,
            window,
            configuration,
            supported_present_modes: capabilities.present_modes,
            samples: options.msaa_samples,
            multisample: None,
            reconfigure: true,
            resize: SurfaceResize::new(size.width, size.height),
            diagnostics,
            composition_probe,
            captures,
            saved_capture_ticks: Vec::new(),
            suspended_captures: None,
            manual_readback: None,
            manual_readback_result: None,
            last_presentation: None,
            skipped_acquires: 0,
            occluded: false,
            logged_drawable: None,
            gpu_timing: Default::default(),
            paint_serial: 0,
            last_acquire: "none",
            picture_hold: None,
            logged_picture_hold: 1,
            hold_window_mode: None,
            _work_poller: work_poller,
        };
        result.prepare()?;
        Ok(result)
    }

    pub fn render_state(&self) -> &RenderState {
        &self.render
    }

    pub fn check_device(&self) -> Result<(), String> {
        self.diagnostics.check()
    }

    pub fn present_mode(&self) -> wgpu::PresentMode {
        self.configuration.present_mode
    }

    pub fn desired_maximum_frame_latency(&self) -> u32 {
        self.configuration.desired_maximum_frame_latency
    }

    pub fn supported_present_modes(&self) -> &[wgpu::PresentMode] {
        &self.supported_present_modes
    }

    /// The configured drawable size in pixels.
    pub fn drawable_size(&self) -> [u32; 2] {
        [self.configuration.width, self.configuration.height]
    }

    /// Whether the last acquisition was refused because the system reports
    /// the window as not visible (macOS: another Space, minimised, hidden or
    /// fully covered). Cleared by the next acquisition that returns an image.
    pub fn reports_occluded(&self) -> bool {
        self.occluded
    }

    /// The last acquisition's outcome (`success`, `timeout`, `occluded`,
    /// `unready` and so on), kept while the cadence probe is on.
    pub fn last_acquire(&self) -> &'static str {
        self.last_acquire
    }

    /// DWM's desktop-composition refresh counter. This is evidence about the
    /// compositor's cadence, not a direct observation that this surface was
    /// scanned out on that refresh.
    pub fn composition_timing(&self) -> Result<Option<(u64, u64)>, String> {
        self.composition_probe
            .as_ref()
            .map(DwmCompositionProbe::sample)
            .transpose()
    }

    pub fn max_texture_side(&self) -> usize {
        self.render.device.limits().max_texture_dimension_2d as usize
    }

    /// Switch verification phase while no paint is in flight (paint/save is synchronous).
    /// The caller owns the previous phase's completion checks and future requests.
    pub fn replace_verification_captures(
        &mut self,
        requests: &[WindowCaptureRequest],
    ) -> Result<(), String> {
        if !requests.is_empty()
            && !self
                .configuration
                .usage
                .contains(wgpu::TextureUsages::COPY_SRC)
        {
            return Err(
                "window.capture: phase capture needs COPY_SRC configured at startup".into(),
            );
        }
        for request in requests {
            if request.path.exists() || request.path.with_extension("json").exists() {
                return Err(format!(
                    "window.capture: phase refuses to overwrite {}",
                    request.path.display()
                ));
            }
        }
        self.captures = requests
            .iter()
            .map(|request| WindowCapture {
                path: request.path.clone(),
                tick: request.tick,
                required: true,
                accuracy_pause: false,
            })
            .collect();
        self.saved_capture_ticks.clear();
        Ok(())
    }

    /// Give a modal its own clock's capture requests without losing the caller's
    /// pending frames or completed acknowledgements. No frame is acquired here.
    pub fn begin_modal_verification_captures(
        &mut self,
        requests: &[WindowCaptureRequest],
    ) -> Result<(), String> {
        if self.suspended_captures.is_some() {
            return Err("window.capture: a modal capture phase is already active".into());
        }
        let previous = std::mem::take(&mut self.captures);
        let saved = std::mem::take(&mut self.saved_capture_ticks);
        match self.replace_verification_captures(requests) {
            Ok(()) => {
                self.suspended_captures = Some((previous, saved));
                Ok(())
            }
            Err(error) => {
                self.captures = previous;
                self.saved_capture_ticks = saved;
                Err(error)
            }
        }
    }

    pub fn end_modal_verification_captures(&mut self) -> Result<(), String> {
        if self.suspended_captures.is_none() {
            return Ok(());
        }
        if !self.captures.is_empty() {
            return Err(format!(
                "window.capture: settings closed before requested captures {:?}",
                self.pending_capture_ticks()
            ));
        }
        let (previous, saved) = self.suspended_captures.take().unwrap();
        self.captures = previous;
        self.saved_capture_ticks = saved;
        Ok(())
    }

    /// Reserve readback for a later UI phase before acquiring its first frame.
    /// No capture request or synthetic picture is created by this operation.
    pub fn reserve_verification_captures(&mut self) -> Result<(), String> {
        if self
            .configuration
            .usage
            .contains(wgpu::TextureUsages::COPY_SRC)
        {
            return Ok(());
        }
        let capabilities = self.surface.get_capabilities(&self.render.adapter);
        if !capabilities.usages.contains(wgpu::TextureUsages::COPY_SRC) {
            return Err("window.capture: acquired surface does not support COPY_SRC".into());
        }
        capture_bgra(self.configuration.format)?;
        self.configuration.usage |= wgpu::TextureUsages::COPY_SRC;
        self.reconfigure = true;
        Ok(())
    }

    pub fn pending_capture_ticks(&self) -> Vec<u64> {
        self.captures.iter().map(|request| request.tick).collect()
    }

    pub fn saved_capture_ticks(&self) -> &[u64] {
        &self.saved_capture_ticks
    }

    /// One bounded readback lane, separate from exact-tick verification holds.
    /// Admission never acknowledges either a presented image or a saved PNG.
    pub(crate) fn queue_manual_readback(&mut self, mark_id: u64) -> Result<(), String> {
        if self.manual_readback.is_some() || self.manual_readback_result.is_some() {
            return Err("The manual screenshot readback lane is occupied.".into());
        }
        self.reserve_verification_captures()?;
        manual_readback_size(self.configuration.width, self.configuration.height)?;
        self.manual_readback = Some(mark_id);
        Ok(())
    }

    pub(crate) fn cancel_manual_readback(&mut self, mark_id: u64, error: String) {
        if self.manual_readback == Some(mark_id) {
            self.manual_readback = None;
            self.manual_readback_result = Some((mark_id, Err(error)));
        }
    }

    pub(crate) fn take_manual_readback(
        &mut self,
    ) -> Option<(u64, Result<PresentedSurfaceImage, String>)> {
        self.manual_readback_result.take()
    }

    /// A readback failure is not evidence that a surface was presented.
    /// This receipt is produced only after submit/present pass the fault checks.
    pub(crate) fn take_presentation(&mut self) -> Option<Instant> {
        self.last_presentation.take()
    }

    pub fn queue_accuracy_pause_capture(
        &mut self,
        path: std::path::PathBuf,
        tick: u64,
    ) -> Result<Vec<u64>, String> {
        if !self
            .configuration
            .usage
            .contains(wgpu::TextureUsages::COPY_SRC)
        {
            return Err(
                "window.capture: accuracy pause capture needs a configured window capture".into(),
            );
        }
        if path.exists() || path.with_extension("json").exists() {
            return Err(format!(
                "window.capture: accuracy pause refuses to overwrite {}",
                path.display()
            ));
        }
        // No more engine picture can be accepted in this epoch. The requested
        // exact-tick captures are unreachable even when their tick equals the
        // fault tick (the faulting picture was discarded). Keep the reason in
        // the run report and reserve the next post-egui surface for inspection.
        Ok(replace_for_accuracy_pause(
            &mut self.captures,
            WindowCapture {
                path,
                tick,
                required: true,
                accuracy_pause: true,
            },
        ))
    }

    pub fn includes_picture(
        &self,
        primitives: &[egui::ClippedPrimitive],
        pixels_per_point: f32,
        texture: egui::TextureId,
    ) -> bool {
        primitives.iter().any(|primitive| {
            scissor_has_pixels(
                primitive.clip_rect,
                pixels_per_point,
                [self.configuration.width, self.configuration.height],
            ) && matches!(&primitive.primitive, egui::epaint::Primitive::Mesh(mesh)
                if mesh.texture_id == texture && !mesh.indices.is_empty())
        })
    }

    fn configure(&mut self) -> Result<(), String> {
        self.diagnostics.check()?;
        self.diagnostics.record(format!(
            "configure {}x{} present={:?} samples={} usage={:?}",
            self.configuration.width,
            self.configuration.height,
            self.configuration.present_mode,
            self.samples,
            self.configuration.usage
        ));
        self.surface
            .configure(&self.render.device, &self.configuration);
        self.diagnostics.check()?;
        self.update_picture_hold();
        // Only its resolve into the frame is kept: on tile GPUs (Apple) the
        // samples never leave tile memory.
        self.multisample = (self.samples > 1).then(|| {
            self.render
                .device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("window UI multisample attachment"),
                    size: wgpu::Extent3d {
                        width: self.configuration.width,
                        height: self.configuration.height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: self.samples,
                    dimension: wgpu::TextureDimension::D2,
                    format: self.configuration.format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TRANSIENT_ATTACHMENT,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        });
        self.reconfigure = false;
        self.diagnostics.check()?;
        self.log_drawable();
        Ok(())
    }

    /// One line each time the drawable's size or scale changes, so a log
    /// shows what the window really draws at (full screen included).
    fn log_drawable(&mut self) {
        let size = [self.configuration.width, self.configuration.height];
        let scale = self.window.scale_factor();
        if self.logged_drawable == Some((size, scale.to_bits())) {
            return;
        }
        self.logged_drawable = Some((size, scale.to_bits()));
        eprintln!(
            "window.surface: drawable {}x{} at scale {scale:.2} ({}x{} points), UI samples {}",
            size[0],
            size[1],
            (f64::from(size[0]) / scale).round(),
            (f64::from(size[1]) / scale).round(),
            self.samples
        );
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if self.resize.request(width, height, Instant::now()) {
            self.diagnostics
                .record(format!("resize requested {width}x{height}"));
        }
    }

    /// On a display at a whole multiple of 60 Hz above 60, holds every
    /// picture for the same number of refreshes, so a few milliseconds of
    /// present timing cannot show one picture for one refresh and the next
    /// for three. Reads the window's monitor; changes the surface only when
    /// the hold changes. Call it when the window may have changed monitor.
    pub fn update_picture_hold(&mut self) {
        let refresh = self
            .window
            .current_monitor()
            .and_then(|monitor| monitor.refresh_rate_millihertz())
            .unwrap_or(0);
        // `LYCORIS_PICTURE_HOLD=<refreshes>` forces a DX12 or Vulkan hold, for
        // testing it on any display.
        let interval = std::env::var("LYCORIS_PICTURE_HOLD")
            .ok()
            .and_then(|value| value.trim().parse::<u32>().ok())
            .filter(|&value| (1..=8).contains(&value))
            .unwrap_or_else(|| crate::frame_pacing::even_present_interval(refresh));
        if self.picture_hold == Some(interval) {
            return;
        }
        self.picture_hold = Some(interval);
        let applied = apply_picture_hold(&self.surface, interval, refresh);
        if interval == self.logged_picture_hold {
            return;
        }
        self.logged_picture_hold = interval;
        let refreshes = if interval == 1 {
            "refresh"
        } else {
            "refreshes"
        };
        let rate = if refresh == 0 {
            "an unknown refresh rate".to_owned()
        } else {
            format!("{} Hz", f64::from(refresh) / 1000.0)
        };
        if applied || interval == 1 {
            eprintln!("picture hold: {interval} {refreshes} at {rate}");
        } else {
            eprintln!(
                "picture hold: {interval} {refreshes} wanted at {rate}; {:?} shows each picture from the next refresh",
                self.render.adapter.get_info().backend
            );
        }
    }

    /// Checks the hold again when the window's full-screen mode changed,
    /// which can change the monitor's refresh without a resize.
    pub fn follow_window_mode(&mut self) {
        if !crate::game_settings::WINDOW_MODE_SETTING {
            return;
        }
        let mode = self.window.fullscreen();
        if mode != self.hold_window_mode {
            self.hold_window_mode = mode;
            self.update_picture_hold();
        }
    }

    /// Run before any scene upload/render work, including on skipped frames.
    /// Minimized windows and unready resize requests do not submit pictures.
    pub fn prepare(&mut self) -> Result<bool, String> {
        self.diagnostics.check()?;
        self.render
            .device
            .poll(wgpu::PollType::Poll)
            .map_err(|error| format!("window.device.poll: {error}"))?;
        self.diagnostics.check()?;
        if !self.resize.ready(Instant::now()) {
            return Ok(false);
        }
        let [width, height] = self.resize.requested;
        let limit = self.render.device.limits().max_texture_dimension_2d;
        if width > limit || height > limit {
            let message = format!("Window size {width}x{height} exceeds GPU texture limit {limit}");
            self.diagnostics.fail(message);
            self.diagnostics.check()?;
        }
        if [self.configuration.width, self.configuration.height] != [width, height] {
            self.configuration.width = width;
            self.configuration.height = height;
            self.reconfigure = true;
        }
        if self.reconfigure {
            self.configure()?;
        }
        self.resize.applied();
        Ok(true)
    }

    /// A skipped surface attempt cannot acknowledge a picture as shown.
    pub fn acquire(&mut self) -> Result<Option<wgpu::SurfaceTexture>, String> {
        if !self.prepare()? {
            self.last_acquire = "unready";
            return Ok(None);
        }
        let started = Instant::now();
        let frame = self.surface.get_current_texture();
        self.probe_acquire(&frame, started);
        self.diagnostics.check()?;
        match frame {
            wgpu::CurrentSurfaceTexture::Success(frame) => {
                self.occluded = false;
                Ok(Some(frame))
            }
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                self.occluded = false;
                self.reconfigure = true;
                Ok(Some(frame))
            }
            wgpu::CurrentSurfaceTexture::Occluded => {
                self.occluded = true;
                Ok(None)
            }
            wgpu::CurrentSurfaceTexture::Timeout => Ok(None),
            wgpu::CurrentSurfaceTexture::Outdated => {
                self.reconfigure = true;
                Ok(None)
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                self.diagnostics
                    .record("surface lost; recreating surface on healthy device".into());
                self.surface = self
                    .render
                    .instance
                    .create_surface(self.window.clone())
                    .map_err(|error| format!("window.surface.recreate: {error}"))?;
                self.reconfigure = true;
                // The new surface starts without the hold; configure sets it.
                self.picture_hold = None;
                Ok(None)
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                Err("window.surface.acquire: validation failure".to_owned())
            }
        }
    }

    /// `LYCORIS_CADENCE_PROBE` rows for acquisitions that skipped the frame or
    /// waited: `surface_acquire,ms,outcome,acquire_ms,skipped_before`.
    ///
    /// On macOS wgpu answers `Occluded` at once while the window reports
    /// itself not visible, and otherwise waits in `nextDrawable` with no
    /// timeout, which the swap rows alone cannot tell apart. A run of skipped
    /// attempts is one row where it starts and one, with its length, where it
    /// ends; a wait is reported past 20 ms, more than one 60 Hz refresh, so
    /// ordinary vsync back-pressure stays out of the file.
    fn probe_acquire(&mut self, frame: &wgpu::CurrentSurfaceTexture, started: Instant) {
        if !crate::metrics::cadence_probe::enabled() {
            return;
        }
        let waited = started.elapsed().as_secs_f64() * 1000.0;
        let (outcome, acquired) = match frame {
            wgpu::CurrentSurfaceTexture::Success(_) => ("success", true),
            wgpu::CurrentSurfaceTexture::Suboptimal(_) => ("suboptimal", true),
            wgpu::CurrentSurfaceTexture::Timeout => ("timeout", false),
            wgpu::CurrentSurfaceTexture::Occluded => ("occluded", false),
            wgpu::CurrentSurfaceTexture::Outdated => ("outdated", false),
            wgpu::CurrentSurfaceTexture::Lost => ("lost", false),
            wgpu::CurrentSurfaceTexture::Validation => ("validation", false),
        };
        self.last_acquire = outcome;
        let skipped = self.skipped_acquires;
        self.skipped_acquires = if acquired {
            0
        } else {
            skipped.saturating_add(1)
        };
        // The first skip of a run, or the acquisition that ends one.
        let edge = acquired == (skipped > 0);
        if waited > 20.0 || edge {
            crate::metrics::cadence_probe::record(
                "surface_acquire",
                &format!("{outcome},{waited:.3},{skipped}"),
            );
        }
    }

    /// Paint and present exactly the frame acquired before picture selection.
    /// Returns submit/present wall time, separate from acquisition and encoding.
    pub fn paint(
        &mut self,
        frame: wgpu::SurfaceTexture,
        pixels_per_point: f32,
        primitives: &[egui::ClippedPrimitive],
        textures: &mut egui::TexturesDelta,
        picture: Option<(u64, egui::TextureId)>,
    ) -> Result<f64, String> {
        self.last_presentation = None;
        self.diagnostics.check()?;
        let mut encoder =
            self.render
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("window egui commands"),
                });
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [self.configuration.width, self.configuration.height],
            pixels_per_point,
        };
        let commands = {
            let mut renderer = self.render.renderer.write();
            for (id, deltas) in textures.set.drain() {
                for delta in deltas {
                    renderer.update_texture(&self.render.device, &self.render.queue, id, &delta);
                }
            }
            renderer.update_buffers(
                &self.render.device,
                &self.render.queue,
                &mut encoder,
                primitives,
                &screen,
            )
        };
        self.diagnostics.check()?;
        let gpu_sample = self.gpu_timing.begin(
            &self.render.device,
            &self.render.queue,
            &mut encoder,
            "surface_egui",
            picture.map(|(tick, _)| tick),
            [
                self.configuration.width,
                self.configuration.height,
                self.samples,
            ],
        );
        let target = frame.texture.create_view(&Default::default());
        // The multisampled attachment lives only inside this pass: it is
        // resolved into the frame and its samples are discarded.
        let (view, resolve_target, store) = self
            .multisample
            .as_ref()
            .map_or((&target, None, wgpu::StoreOp::Store), |multisample| {
                (multisample, Some(&target), wgpu::StoreOp::Discard)
            });
        {
            let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("window egui paint"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    resolve_target,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.035,
                            g: 0.04,
                            b: 0.05,
                            a: 1.0,
                        }),
                        store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            self.render
                .renderer
                .read()
                .render(&mut pass, primitives, &screen);
        }
        let capture_due = self
            .captures
            .front()
            .is_some_and(|request| capture_due(request, picture.map(|(tick, _)| tick)));
        let capture = if capture_due {
            let request = self
                .captures
                .front()
                .cloned()
                .ok_or_else(|| "window.capture: due request disappeared".to_owned())?;
            let picture_rect = picture.and_then(|(_, texture)| {
                painted_picture_rect(
                    primitives,
                    pixels_per_point,
                    texture,
                    [frame.texture.width(), frame.texture.height()],
                )
            });
            let result = if !request.accuracy_pause && picture_rect.is_none() {
                Err(
                    "window.capture: painted picture mesh has no clipped pixel rectangle"
                        .to_owned(),
                )
            } else {
                PendingCapture::encode(
                    request.clone(),
                    &self.render.device,
                    &mut encoder,
                    &frame.texture,
                    CaptureMetadata {
                        format: self.configuration.format,
                        picture_rect,
                        picture_tick: picture_rect.and(picture.map(|(tick, _)| tick)),
                        pixels_per_point,
                    },
                )
            };
            match result {
                Ok(pending) => Some(pending),
                Err(error) if request.required => {
                    return Err(format!(
                        "window.capture.required tick {} failed before its hold was released: \
                         {error}",
                        request.tick
                    ));
                }
                Err(error) => {
                    self.captures.pop_front();
                    eprintln!("window.capture.failed: {error}");
                    None
                }
            }
        } else {
            None
        };
        let manual_readback = self.manual_readback.take().and_then(|mark_id| {
            // Never share the verification queue or release its holds here.
            let result = manual_readback_size(frame.texture.width(), frame.texture.height())
                .and_then(|_| {
                    PendingCapture::encode(
                        WindowCapture {
                            path: Default::default(),
                            tick: 0,
                            required: false,
                            accuracy_pause: false,
                        },
                        &self.render.device,
                        &mut encoder,
                        &frame.texture,
                        CaptureMetadata {
                            format: self.configuration.format,
                            picture_rect: None,
                            picture_tick: None,
                            pixels_per_point,
                        },
                    )
                });
            match result {
                Ok(capture) => Some((mark_id, capture)),
                Err(error) => {
                    self.manual_readback_result = Some((mark_id, Err(error)));
                    None
                }
            }
        });
        self.gpu_timing.end(&mut encoder, gpu_sample);
        let encoded = encoder.finish();
        self.diagnostics.check()?;
        let start = Instant::now();
        self.render
            .queue
            .submit(commands.into_iter().chain([encoded]));
        self.diagnostics.check()?;
        let submit_seconds = start.elapsed().as_secs_f64();
        let mut submission_seconds = submit_seconds;
        self.paint_serial = self.paint_serial.wrapping_add(1);
        let serial = self.paint_serial;
        let probing = crate::metrics::cadence_probe::enabled();
        if probing {
            // `gpu_done`: this frame's GPU work was seen finished.
            let submitted = Instant::now();
            self.render.queue.on_submitted_work_done(move || {
                crate::metrics::cadence_probe::record_bounded(&GPU_DONE_ROWS, "gpu_done", || {
                    format!("{serial},{:.3}", submitted.elapsed().as_secs_f64() * 1000.0)
                });
            });
        }
        // Preserve egui's free-after-submit lifetime rule.
        {
            let mut renderer = self.render.renderer.write();
            for id in textures.free.drain() {
                renderer.free_texture(&id);
            }
        }
        self.window.pre_present_notify();
        if probing {
            // Before the present: the drawable is only reachable until then.
            probe_drawable_shown(&frame.texture, serial);
        }
        let start = Instant::now();
        self.render.queue.present(frame);
        self.diagnostics.check()?;
        let present_seconds = start.elapsed().as_secs_f64();
        submission_seconds += present_seconds;
        let presented_at = Instant::now();
        crate::pass_timing::frame_presented();
        if probing {
            crate::metrics::cadence_probe::record(
                "surface_submit_present",
                &format!(
                    "{},{:.6},{:.6},{serial}",
                    picture.map_or(-1i128, |(tick, _)| i128::from(tick)),
                    submit_seconds * 1000.0,
                    present_seconds * 1000.0
                ),
            );
        }
        self.last_presentation = Some(presented_at);
        if let Some((mark_id, capture)) = manual_readback {
            let result = capture
                .read_pixels(&self.render.device)
                .map(|rgba| PresentedSurfaceImage {
                    width: capture.width,
                    height: capture.height,
                    rgba,
                    presented_at,
                })
                .map_err(|error| format!("The presented surface could not be read back: {error}"));
            self.manual_readback_result = Some((mark_id, result));
        }
        if let Some(capture) = capture {
            let required = capture.request.required;
            let tick = capture.request.tick;
            match capture.save(&self.render.device) {
                Ok(()) => {
                    self.captures.pop_front();
                    if required {
                        self.saved_capture_ticks.push(tick);
                    }
                }
                Err(error) if required => {
                    return Err(format!(
                        "window.capture.required tick {tick} failed before its hold was released: {error}"
                    ));
                }
                Err(error) => {
                    self.captures.pop_front();
                    eprintln!("window.capture.failed: {error}");
                }
            }
        }
        self.diagnostics.check()?;
        Ok(submission_seconds)
    }
}

/// Rows written by GPU and display callbacks, each kind under its own bound.
static GPU_DONE_ROWS: AtomicU32 = AtomicU32::new(0);
#[cfg(target_vendor = "apple")]
static DRAWABLE_SHOWN_ROWS: AtomicU32 = AtomicU32::new(0);

/// `drawable_shown,ms,serial,drawable,shown_ms,after_present_ms` once the
/// system has shown this frame's drawable; -1,-1 when it dropped it unshown.
/// `shown_ms` is on the probe clock.
#[cfg(target_vendor = "apple")]
fn probe_drawable_shown(texture: &wgpu::Texture, serial: u64) {
    let presented_ms = crate::metrics::cadence_probe::now_ms();
    lycoris_platform::metal::when_drawable_shown(texture, move |drawable, after| {
        crate::metrics::cadence_probe::record_bounded(
            &DRAWABLE_SHOWN_ROWS,
            "drawable_shown",
            || match after {
                Some(seconds) => format!(
                    "{serial},{drawable},{:.3},{:.3}",
                    presented_ms + seconds * 1000.0,
                    seconds * 1000.0
                ),
                None => format!("{serial},{drawable},-1,-1"),
            },
        );
    });
}

#[cfg(not(target_vendor = "apple"))]
fn probe_drawable_shown(_texture: &wgpu::Texture, _serial: u64) {}

/// Gives the surface's backend a hold of `interval` refreshes at
/// `refresh_millihertz`; Metal keeps it as a minimum on-screen time. Returns
/// false when the backend shows each frame from the next refresh regardless.
#[cfg(target_vendor = "apple")]
fn apply_picture_hold(
    surface: &wgpu::Surface<'_>,
    _interval: u32,
    refresh_millihertz: u32,
) -> bool {
    lycoris_platform::metal::set_minimum_present_duration(
        surface,
        crate::frame_pacing::minimum_present_duration(refresh_millihertz),
    )
}

#[cfg(any(windows, target_os = "android"))]
fn apply_picture_hold(surface: &wgpu::Surface<'_>, interval: u32, refresh_millihertz: u32) -> bool {
    let period = if refresh_millihertz == 0 {
        std::time::Duration::ZERO
    } else {
        std::time::Duration::from_nanos(1_000_000_000_000 / u64::from(refresh_millihertz))
    };
    lycoris_platform::present_hold::set_present_hold(surface, interval, period)
}

#[cfg(not(any(target_vendor = "apple", windows, target_os = "android")))]
fn apply_picture_hold(_surface: &wgpu::Surface<'_>, _interval: u32, _refresh: u32) -> bool {
    false
}

/// With the cadence probe on, runs finished-work callbacks about every
/// millisecond on its own thread, so `gpu_done` lands when the GPU finishes
/// even while the window thread waits for a drawable. Each pass is a
/// non-blocking poll, which holds wgpu's locks only briefly; a waiting poll
/// would hold them through the wait and stall presents.
struct WorkPoller {
    alive: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl WorkPoller {
    fn start(device: &wgpu::Device) -> Option<Self> {
        if !crate::metrics::cadence_probe::enabled() {
            return None;
        }
        let device = device.clone();
        let alive = Arc::new(AtomicBool::new(true));
        let running = Arc::clone(&alive);
        let spawned = std::thread::Builder::new()
            .name("lycoris-gpu-done-probe".to_owned())
            .spawn(move || {
                while running.load(Ordering::Acquire) {
                    let _ = device.poll(wgpu::PollType::Poll);
                    std::thread::sleep(Duration::from_millis(1));
                }
            });
        let thread = match spawned {
            Ok(thread) => thread,
            Err(error) => {
                // `gpu_done` rows then land at the window thread's own polls.
                eprintln!("cadence probe: no GPU completion poller: {error}");
                return None;
            }
        };
        Some(Self {
            alive,
            thread: Some(thread),
        })
    }
}

impl Drop for WorkPoller {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct DwmCompositionProbe {
    child: Child,
    reader: Option<JoinHandle<()>>,
    sample: Arc<Mutex<Option<(u64, u64)>>>,
    alive: Arc<AtomicBool>,
}

impl DwmCompositionProbe {
    fn start() -> Result<Self, String> {
        let python =
            std::env::var_os("LYCORIS_DWM_PROBE_PYTHON").unwrap_or_else(|| "python".into());
        let mut child = std::process::Command::new(&python)
            .args(["-u", "-c", include_str!("dwm_composition_probe.py")])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            // Never hold a diagnostic helper's errors in a bounded unread pipe.
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|error| {
                format!(
                    "DWM composition helper could not start with {:?}: {error}",
                    python
                )
            })?;
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("DWM composition helper has no stdout".to_owned());
        };
        let sample = Arc::new(Mutex::new(None));
        let alive = Arc::new(AtomicBool::new(true));
        let reader_sample = Arc::clone(&sample);
        let reader_alive = Arc::clone(&alive);
        let reader = match std::thread::Builder::new()
            .name("lycoris-dwm-probe".to_owned())
            .spawn(move || {
                for line in std::io::BufReader::new(stdout).lines() {
                    let Ok(line) = line else {
                        break;
                    };
                    let Some((refresh, qpc)) = line.split_once(',') else {
                        continue;
                    };
                    let (Ok(refresh), Ok(qpc)) = (refresh.parse(), qpc.parse()) else {
                        continue;
                    };
                    let Ok(mut sample) = reader_sample.lock() else {
                        break;
                    };
                    *sample = Some((refresh, qpc));
                }
                reader_alive.store(false, Ordering::Release);
            }) {
            Ok(reader) => reader,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("DWM composition reader could not start: {error}"));
            }
        };
        let mut probe = Self {
            child,
            reader: Some(reader),
            sample,
            alive,
        };
        let deadline = Instant::now() + Duration::from_secs(1);
        while probe.sample.lock().is_ok_and(|sample| sample.is_none())
            && probe.alive.load(Ordering::Acquire)
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(2));
        }
        if probe.sample.lock().map_or(true, |sample| sample.is_none()) {
            probe.stop();
            return Err(
                "DWM composition helper produced no valid sample within one second".to_owned(),
            );
        }
        Ok(probe)
    }

    fn sample(&self) -> Result<(u64, u64), String> {
        if !self.alive.load(Ordering::Acquire) {
            return Err("DWM composition helper stopped during the diagnostic".to_owned());
        }
        let sample = *self
            .sample
            .lock()
            .map_err(|_| "DWM composition sample lock was poisoned".to_owned())?;
        sample.ok_or_else(|| "DWM composition helper has no current sample".to_owned())
    }

    fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

impl Drop for DwmCompositionProbe {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Clone)]
struct WindowCapture {
    path: std::path::PathBuf,
    tick: u64,
    required: bool,
    accuracy_pause: bool,
}

fn capture_due(request: &WindowCapture, painted_tick: Option<u64>) -> bool {
    request.accuracy_pause || painted_tick == Some(request.tick)
}

fn replace_for_accuracy_pause(
    captures: &mut VecDeque<WindowCapture>,
    pause: WindowCapture,
) -> Vec<u64> {
    let abandoned = captures.drain(..).map(|request| request.tick).collect();
    captures.push_back(pause);
    abandoned
}

impl WindowCapture {
    fn from_env() -> Result<Option<Self>, String> {
        let Some(path) = std::env::var_os("LYCORIS_WINDOW_CAPTURE") else {
            return Ok(None);
        };
        if path.is_empty() {
            return Err("window.capture: empty output path".into());
        }
        let tick = std::env::var("LYCORIS_WINDOW_CAPTURE_TICK")
            .map_err(|_| "window.capture: LYCORIS_WINDOW_CAPTURE_TICK is required".to_owned())?
            .parse()
            .map_err(|error| format!("window.capture: invalid tick: {error}"))?;
        Ok(Some(Self {
            path: path.into(),
            tick,
            required: false,
            accuracy_pause: false,
        }))
    }
}

fn capture_bgra(format: wgpu::TextureFormat) -> Result<bool, String> {
    match format {
        wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba8UnormSrgb => Ok(false),
        wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb => Ok(true),
        _ => Err(format!(
            "window.capture: unsupported surface format {format:?}; no substitute image will be captured"
        )),
    }
}

fn capture_stride(width: u32) -> Result<u32, String> {
    let row = width
        .checked_mul(4)
        .ok_or("window.capture: row size overflow")?;
    row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
        .checked_mul(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
        .ok_or_else(|| "window.capture: padded row overflow".to_owned())
}

fn manual_readback_size(width: u32, height: u32) -> Result<u64, String> {
    let bytes = u64::from(capture_stride(width)?)
        .checked_mul(u64::from(height))
        .ok_or("Manual screenshot readback size overflowed.")?;
    if bytes == 0 || bytes > MAX_MANUAL_READBACK_BYTES {
        return Err(format!(
            "The presented window needs {bytes} readback bytes; the manual screenshot limit is {MAX_MANUAL_READBACK_BYTES}."
        ));
    }
    Ok(bytes)
}

fn unpack_capture(
    bytes: &[u8],
    width: u32,
    height: u32,
    stride: u32,
    bgra: bool,
) -> Result<Vec<u8>, String> {
    let row = usize::try_from(width)
        .map_err(|error| error.to_string())?
        .checked_mul(4)
        .ok_or("window.capture: row overflow")?;
    let height = usize::try_from(height).map_err(|error| error.to_string())?;
    let stride = usize::try_from(stride).map_err(|error| error.to_string())?;
    if row == 0
        || height == 0
        || stride < row
        || bytes.len()
            != stride
                .checked_mul(height)
                .ok_or("window.capture: image overflow")?
    {
        return Err("window.capture: invalid readback row layout".into());
    }
    let mut output = Vec::new();
    output
        .try_reserve_exact(
            row.checked_mul(height)
                .ok_or("window.capture: image overflow")?,
        )
        .map_err(|error| error.to_string())?;
    for line in bytes.chunks_exact(stride) {
        for pixel in line[..row].as_chunks::<4>().0 {
            let rgba = if bgra {
                [pixel[2], pixel[1], pixel[0], pixel[3]]
            } else {
                *pixel
            };
            output.extend_from_slice(&rgba);
        }
    }
    Ok(output)
}

struct PendingCapture {
    request: WindowCapture,
    buffer: wgpu::Buffer,
    width: u32,
    height: u32,
    stride: u32,
    bgra: bool,
    metadata: CaptureMetadata,
}

struct CaptureMetadata {
    format: wgpu::TextureFormat,
    picture_rect: Option<[u32; 4]>,
    picture_tick: Option<u64>,
    pixels_per_point: f32,
}

/// Bounds of indexed image vertices actually offered to egui, intersected
/// with its rounded physical scissor. No offscreen-target crop is inferred.
fn painted_picture_rect(
    primitives: &[egui::ClippedPrimitive],
    scale: f32,
    texture: egui::TextureId,
    size: [u32; 2],
) -> Option<[u32; 4]> {
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let mut result: Option<[u32; 4]> = None;
    for primitive in primitives {
        let egui::epaint::Primitive::Mesh(mesh) = &primitive.primitive else {
            continue;
        };
        if mesh.texture_id != texture {
            continue;
        }
        let mut min = [f32::INFINITY; 2];
        let mut max = [f32::NEG_INFINITY; 2];
        for index in &mesh.indices {
            let vertex = mesh.vertices.get(*index as usize)?;
            min[0] = min[0].min(vertex.pos.x * scale);
            min[1] = min[1].min(vertex.pos.y * scale);
            max[0] = max[0].max(vertex.pos.x * scale);
            max[1] = max[1].max(vertex.pos.y * scale);
        }
        if max[0] <= min[0] || max[1] <= min[1] {
            continue;
        }
        let clip = primitive.clip_rect;
        let left = min[0]
            .max((clip.min.x * scale).round())
            .max(0.0)
            .floor()
            .min(size[0] as f32) as u32;
        let top = min[1]
            .max((clip.min.y * scale).round())
            .max(0.0)
            .floor()
            .min(size[1] as f32) as u32;
        let right = max[0]
            .min((clip.max.x * scale).round())
            .min(size[0] as f32)
            .max(0.0)
            .ceil() as u32;
        let bottom = max[1]
            .min((clip.max.y * scale).round())
            .min(size[1] as f32)
            .max(0.0)
            .ceil() as u32;
        if right <= left || bottom <= top {
            continue;
        }
        result = Some(result.map_or([left, top, right, bottom], |old| {
            [
                old[0].min(left),
                old[1].min(top),
                old[2].max(right),
                old[3].max(bottom),
            ]
        }));
    }
    result
}

impl PendingCapture {
    fn encode(
        request: WindowCapture,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
        metadata: CaptureMetadata,
    ) -> Result<Self, String> {
        let (width, height) = (texture.width(), texture.height());
        let stride = capture_stride(width)?;
        let size = u64::from(stride) * u64::from(height);
        if size == 0 || size > device.limits().max_buffer_size {
            return Err("window.capture: readback exceeds device buffer limit".into());
        }
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("actual window capture"),
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        Ok(Self {
            request,
            buffer,
            width,
            height,
            stride,
            bgra: capture_bgra(metadata.format)?,
            metadata,
        })
    }

    fn read_pixels(&self, device: &wgpu::Device) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let (sender, receiver) = std::sync::mpsc::channel();
        self.buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        device.poll(wgpu::PollType::wait_indefinitely())?;
        receiver.recv()??;
        let mapped = self.buffer.slice(..).get_mapped_range()?;
        let pixels = unpack_capture(&mapped, self.width, self.height, self.stride, self.bgra)
            .map_err(std::io::Error::other)?;
        drop(mapped);
        self.buffer.unmap();
        Ok(pixels)
    }

    fn save(self, device: &wgpu::Device) -> Result<(), Box<dyn std::error::Error>> {
        let pixels = self.read_pixels(device)?;
        let file = std::fs::File::create_new(&self.request.path)?;
        let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&pixels)?;
        writer.finish()?;
        let metadata_path = self.request.path.with_extension("json");
        let metadata_file = std::fs::File::create_new(metadata_path)?;
        serde_json::to_writer_pretty(
            metadata_file,
            &serde_json::json!({
                "schema":"lycoris.window-capture.v1",
                "stage":"post-egui-surface",
                "tick":self.request.tick,
                "simulation_tick":self.request.tick,
                "kind":if self.request.accuracy_pause { "accuracy-pause" } else { "exact-picture" },
                "width":self.width,"height":self.height,
                "format":format!("{:?}",self.metadata.format),
                "pixels_per_point":self.metadata.pixels_per_point,
                "picture_rect":self.metadata.picture_rect.map(|rect| [rect[0], rect[1],
                    rect[2]-rect[0], rect[3]-rect[1]]),
                "painted_picture_tick":self.metadata.picture_tick,
            }),
        )?;
        eprintln!(
            "window.capture.saved tick={} size={}x{} path={}",
            self.request.tick,
            self.width,
            self.height,
            self.request.path.display()
        );
        Ok(())
    }
}

/// Match egui-wgpu 0.36.1's physical-pixel scissor rounding and clamping.
/// A positive logical rectangle may still be wholly outside the surface or
/// round to zero pixels; neither can establish visible picture submission.
fn scissor_has_pixels(rect: egui::Rect, scale: f32, size: [u32; 2]) -> bool {
    let min_x = ((rect.min.x * scale).round() as u32).min(size[0]);
    let min_y = ((rect.min.y * scale).round() as u32).min(size[1]);
    let max_x = ((rect.max.x * scale).round() as u32).clamp(min_x, size[0]);
    let max_y = ((rect.max.y * scale).round() as u32).clamp(min_y, size[1]);
    max_x > min_x && max_y > min_y
}

#[cfg(test)]
#[path = "../tests/unit/frame_surface/tests.rs"]
mod tests;
