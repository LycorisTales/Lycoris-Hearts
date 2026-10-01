//! Single-window surface ownership: acquire before sampling the picture clock.
//!
//! egui's stock Painter combines acquisition and painting, so selecting a
//! picture before calling it includes its surface wait in picture age. Keep
//! egui's renderer and the same surface/MSAA configuration, but expose the
//! acquisition boundary to the application's frame loop. No predicted tick,
//! engine clock change, or extra presentation is involved.
use egui_wgpu::{RenderState, RendererOptions, WgpuConfiguration, wgpu};
use egui_winit::winit::window::Window;
use std::{
    collections::VecDeque,
    io::BufRead,
    process::{Child, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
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
    composition_probe: Option<DwmCompositionProbe>,
    captures: VecDeque<WindowCapture>,
    saved_capture_ticks: Vec<u64>,
    suspended_captures: Option<(VecDeque<WindowCapture>, Vec<u64>)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowCaptureRequest {
    pub path: std::path::PathBuf,
    pub tick: u64,
}

impl FrameSurface {
    pub async fn new(
        window: Arc<Window>,
        config: WgpuConfiguration,
        options: RendererOptions,
        requested_captures: Vec<WindowCaptureRequest>,
        composition_probe: bool,
    ) -> Result<Self, String> {
        if options.depth_stencil_format.is_some() {
            return Err("window.surface: UI depth attachment is not configured".to_owned());
        }
        let instance = config.wgpu_setup.new_instance().await;
        let surface = instance
            .create_surface(window.clone())
            .map_err(|error| format!("window.surface.create: {error}"))?;
        let render = RenderState::create(&config, &instance, Some(&surface), options)
            .await
            .map_err(|error| format!("window.surface.device: {error}"))?;
        let size = window.inner_size();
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
        let mut result = Self {
            render,
            surface,
            window,
            configuration,
            supported_present_modes: capabilities.present_modes,
            samples: options.msaa_samples,
            multisample: None,
            reconfigure: false,
            composition_probe,
            captures,
            saved_capture_ticks: Vec::new(),
            suspended_captures: None,
        };
        result.configure();
        Ok(result)
    }

    pub fn render_state(&self) -> &RenderState {
        &self.render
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

    fn configure(&mut self) {
        self.surface
            .configure(&self.render.device, &self.configuration);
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
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        });
        self.reconfigure = false;
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width != 0 && height != 0 {
            self.configuration.width = width;
            self.configuration.height = height;
            self.reconfigure = true;
        }
    }

    /// No scene packet is collected until this returns an acquired frame.
    /// A skipped surface attempt therefore cannot count a picture as shown.
    pub fn acquire(&mut self) -> Result<Option<wgpu::SurfaceTexture>, String> {
        if self.reconfigure {
            self.configure();
        }
        match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => Ok(Some(frame)),
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                self.reconfigure = true;
                Ok(Some(frame))
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                Ok(None)
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                self.reconfigure = true;
                Ok(None)
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                self.surface = self
                    .render
                    .instance
                    .create_surface(self.window.clone())
                    .map_err(|error| format!("window.surface.recreate: {error}"))?;
                self.reconfigure = true;
                Ok(None)
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                Err("window.surface.acquire: validation failure".to_owned())
            }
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
        let target = frame.texture.create_view(&Default::default());
        let (view, resolve_target) = self
            .multisample
            .as_ref()
            .map_or((&target, None), |multisample| (multisample, Some(&target)));
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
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
                        store: wgpu::StoreOp::Store,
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
                .render(&mut pass.forget_lifetime(), primitives, &screen);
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
        let encoded = encoder.finish();
        let start = Instant::now();
        self.render
            .queue
            .submit(commands.into_iter().chain([encoded]));
        let mut submission_seconds = start.elapsed().as_secs_f64();
        // Preserve egui's free-after-submit lifetime rule.
        {
            let mut renderer = self.render.renderer.write();
            for id in textures.free.drain() {
                renderer.free_texture(&id);
            }
        }
        self.window.pre_present_notify();
        let start = Instant::now();
        self.render.queue.present(frame);
        submission_seconds += start.elapsed().as_secs_f64();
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
        Ok(submission_seconds)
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

    fn save(self, device: &wgpu::Device) -> Result<(), Box<dyn std::error::Error>> {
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
