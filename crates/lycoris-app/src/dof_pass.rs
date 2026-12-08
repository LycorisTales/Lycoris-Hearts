use egui_wgpu::wgpu;
use lycoris_render::depth_of_field::{DofPlan, FocusOptics};
use std::{io, time::Instant};

/// The environment override the offscreen paths use for the option the GUI
/// exposes as a toggle: `LYCORIS_DEPTH_OF_FIELD=off` (also `0`/`false`)
/// leaves every frame exactly as the colour pass resolved it.
///
/// It exists so `--console-compare` can measure the same build with and without the filter;
/// anything else leaves enhanced depth of field enabled.
#[must_use]
pub fn enabled_by_environment() -> bool {
    match std::env::var("LYCORIS_DEPTH_OF_FIELD") {
        Ok(value) => !matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "off" | "0" | "false" | "no"
        ),
        Err(_) => true,
    }
}

/// Whether the scene command buffer should share DoF's queue submission.
///
/// This remains opt-in while the same binary measures the driver's submission
/// cost. The command buffers stay separate and ordered; only the queue call is
/// shared.
#[must_use]
pub(crate) fn coalesce_submit_by_environment() -> bool {
    coalesce_submit_value(std::env::var_os("LYCORIS_DOF_COALESCE_SUBMIT").as_deref())
}

fn coalesce_submit_value(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_some_and(|value| value == "1")
}

/// The depth-of-field parameters one frame needs, already resolved against
/// that frame's projection.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FrameFocus {
    /// The focal length in the filter's units.
    pub focal: f32,
    /// `L * (1 + reciprocal)`, the focus plane's image distance.
    pub focused: f32,

    pub gain: f32,

    pub screen_offset: f32,

    pub screen_scale: f32,
    /// True only when FrameRequest supplies the game camera's GS projection.
    /// Generic inspection perspective keeps its own inverse-depth law.
    pub native_gs_depth: bool,

    pub focus_distance: f32,

    pub console_offset: f32,
    /// The `b` of the same.
    pub console_scale: f32,

    pub near_z: f32,

    pub far_z: f32,

    pub console_frame: (u32, u32),
    /// Native rows (of `console_frame.1`) the black bars cover at the top
    /// and at the bottom of the picture; zero when they are hidden or down.
    /// Under Fit to window they are rows of the composed frame.
    pub covered_rows: f32,
    /// Under Fit to window, whether the bars sit at the composed frame's top
    /// and bottom (events kept framed) rather than at the canvas's.
    pub bars_framed: bool,
    /// Fit to window's composed 16:9 frame inside the filtered canvas, in
    /// target pixels: the optics' radii are 128ths of its width, so a blur
    /// is as many pixels as 16:9 mode draws at that frame size. `None` when
    /// the filtered rectangle is the composed frame (4:3, 16:9, exact 16:9).
    pub composed: Option<[u32; 4]>,

    pub plan: DofPlan,
}

impl FrameFocus {
    pub(crate) fn resolve(
        state: &lycoris_engine::depth_of_field::FocusDepthState,
        width: f32,
        clip: &lycoris_assets::skin::MatrixRows,
    ) -> Option<Self> {
        if !state.active() {
            return None;
        }

        let (console_offset, console_scale) = state.console_screen_transform()?;

        let focus_distance = state.clamped_focus();
        let optics = FocusOptics::new(
            state.scale_x,
            state.window_width,
            state.window_width,
            state.f_value,
            focus_distance,
        );
        let pixel_scale = width / state.window_width;
        if !pixel_scale.is_finite() || pixel_scale <= 0.0 {
            return None;
        }
        let (offset, scale) = screen_transfer_terms(clip)?;
        let focused = optics.focal * (1.0 + optics.reciprocal);
        let gain = optics.aperture_gain();
        if ![optics.focal, focused, gain].iter().all(|v| v.is_finite()) {
            return None;
        }
        // The focus value and the shift ladder, from the native z: the camera's screen-matrix scale
        // and offset and its z ceiling.
        let focus_scaled = (console_offset + console_scale / focus_distance) / 65536.0;
        if !focus_scaled.is_finite() || focus_scaled <= 0.0 {
            return None;
        }
        let shift = lycoris_render::depth_of_field::clut_shift(focus_scaled, state.shift_ceiling());
        let plan = DofPlan::new(
            &optics,
            |z| console_scale / (z - console_offset),
            state.layers_behind(),
            state.layers_front(),
            shift,
            focus_scaled,
        );
        if plan.peak_radius() <= 0.0 || !plan.peak_radius().is_finite() {
            return None;
        }
        Some(Self {
            focal: optics.focal,
            focused,
            gain,
            screen_offset: offset,
            screen_scale: scale,
            native_gs_depth: false,
            focus_distance,
            console_offset,
            console_scale,
            near_z: state.near_z,
            far_z: state.far_z,
            console_frame: (
                console_axis(state.window_width),
                console_axis(state.window_height),
            ),
            covered_rows: 0.0,
            bars_framed: false,
            composed: None,
            plan,
        })
    }

    /// The frame the optics measure against: the composed frame under Fit to
    /// window, otherwise the filtered `rect` itself.
    #[must_use]
    pub(crate) fn optics_frame(&self, rect: [u32; 4]) -> [u32; 4] {
        self.composed.unwrap_or(rect)
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a GS draw-target axis is a small positive whole number"
)]
fn console_axis(value: f32) -> u32 {
    if !value.is_finite() || value < 1.0 {
        return 1;
    }
    (value.round() as u32).max(1)
}

fn screen_transfer_terms(clip: &lycoris_assets::skin::MatrixRows) -> Option<(f32, f32)> {
    let (numerator, denominator) =
        clip[2]
            .iter()
            .zip(clip[3])
            .take(3)
            .fold((0.0f32, 0.0f32), |best, (top, bottom)| {
                if bottom.abs() > best.1.abs() {
                    (*top, bottom)
                } else {
                    best
                }
            });
    if denominator == 0.0 {
        return None;
    }
    let offset = numerator / denominator;
    let scale = clip[2][3] - offset * clip[3][3];
    // The identity must hold on every lane, not just the one it was solved
    // on; otherwise the projection is not the form the native depth path inverts.
    for (top, bottom) in clip[2].iter().zip(clip[3]).take(3) {
        let predicted = offset * bottom;
        if (predicted - top).abs() > 1e-3 * top.abs().max(1.0) {
            return None;
        }
    }
    (offset.is_finite() && scale.is_finite() && scale != 0.0).then_some((offset, scale))
}

/// The enhanced filter and composite target for one scene size.
pub(crate) struct DofPass {
    gpu_timing: std::cell::RefCell<crate::geometry_view::gpu_timing::GpuTiming>,
    width: u32,
    height: u32,
    samples: u32,
    format: wgpu::TextureFormat,
    enhanced: crate::dof_enhanced::EnhancedPass,
    composite_texture: wgpu::Texture,
    composite_view: wgpu::TextureView,
}

impl DofPass {
    /// Build the only enabled DoF renderer. `source` is resolved colour;
    /// `depth` is the scene's depth-only attachment view.
    pub(crate) fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        samples: u32,
        source: &wgpu::TextureView,
        depth: &wgpu::TextureView,
    ) -> io::Result<Self> {
        let probe = std::env::var_os("LYCORIS_UPLOAD_PROBE")
            .is_some_and(|value| value == "1")
            .then(Instant::now);
        if width == 0 || height == 0 {
            return Err(io::Error::other("depth of field needs a non-empty target"));
        }
        // Invalid shader/pipeline creation must fail preparation, rather than
        // silently dropping a later scene submission.
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let (composite_texture, composite_view) = composite_target(device, format, width, height);
        let enhanced = crate::dof_enhanced::EnhancedPass::new(
            device, format, width, height, samples, source, depth,
        );
        if let Some(error) = pollster::block_on(validation.pop()) {
            return Err(io::Error::other(format!(
                "enhanced depth of field could not be built: {error}"
            )));
        }
        if let Some(start) = probe {
            eprintln!(
                "DOFTIMING new width={width} height={height} samples={samples} total_ms={:.6}",
                start.elapsed().as_secs_f64() * 1000.0,
            );
        }
        Ok(Self {
            gpu_timing: Default::default(),
            width,
            height,
            samples,
            format,
            enhanced,
            composite_texture,
            composite_view,
        })
    }

    /// This filter for a target of a new size, bound to that target's
    /// `source` and `depth`. The old composite target is released before the
    /// new one is made; the enhanced filter keeps its compiled programs when
    /// they suit the new height. An error leaves no pass.
    pub(crate) fn into_resized(
        self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        source: &wgpu::TextureView,
        depth: &wgpu::TextureView,
    ) -> io::Result<Self> {
        let probe = std::env::var_os("LYCORIS_UPLOAD_PROBE")
            .is_some_and(|value| value == "1")
            .then(Instant::now);
        if width == 0 || height == 0 {
            return Err(io::Error::other("depth of field needs a non-empty target"));
        }
        let Self {
            samples,
            format,
            enhanced,
            composite_texture,
            composite_view,
            ..
        } = self;
        drop(composite_view);
        drop(composite_texture);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let (composite_texture, composite_view) = composite_target(device, format, width, height);
        let resized = enhanced.resized(device, width, height, source, depth);
        drop(enhanced);
        if let Some(error) = pollster::block_on(validation.pop()) {
            return Err(io::Error::other(format!(
                "enhanced depth of field could not be resized: {error}"
            )));
        }
        if let Some(start) = probe {
            eprintln!(
                "DOFTIMING resize width={width} height={height} samples={samples} total_ms={:.6}",
                start.elapsed().as_secs_f64() * 1000.0,
            );
        }
        Ok(Self {
            gpu_timing: Default::default(),
            width,
            height,
            samples,
            format,
            enhanced: resized,
            composite_texture,
            composite_view,
        })
    }

    /// Whether this pass still matches the target it was built for.
    pub(crate) fn matches(
        &self,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        samples: u32,
    ) -> bool {
        self.format == format
            && self.width == width
            && self.height == height
            && self.samples == samples
    }

    /// Filter only the scene rectangle and copy it back over `target`.
    /// A multisampled continuation retains the filtered colour for portraits.
    /// Resolve into a private texture so sampling never aliases the output.
    /// `preceding`, when supplied, is submitted before DoF in the same call.
    #[expect(
        clippy::too_many_arguments,
        reason = "explicit device, target, focus and ordered submission inputs"
    )]
    pub(crate) fn run(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::Texture,
        rect: [u32; 4],
        focus: &FrameFocus,
        continuation: Option<&wgpu::TextureView>,
        preceding: Option<wgpu::CommandBuffer>,
    ) -> io::Result<()> {
        let probe = std::env::var_os("LYCORIS_UPLOAD_PROBE")
            .is_some_and(|value| value == "1")
            .then(Instant::now);
        let [x, y, width, height] = rect;
        if width == 0 || height == 0 {
            if let Some(command) = preceding {
                queue.submit([command]);
            }
            return Ok(());
        }
        let continuation = continuation.filter(|_| self.samples > 1);
        let trace = std::env::var("LYCORIS_DOF_TRACE").is_ok();
        if trace {
            let (far, near) = crate::dof_enhanced::side_caps(focus);
            #[expect(clippy::cast_precision_loss, reason = "small whole pixel axis")]
            let scale = crate::dof_enhanced::pixels_per_unit(focus.optics_frame(rect)[2] as f32);
            eprintln!(
                "dof enhanced: rect {rect:?} D {} native {} far cap {far} ({} px) near cap {near} ({} px)",
                focus.focus_distance,
                focus.native_gs_depth,
                far * scale,
                near * scale,
            );
        }
        let validation = trace.then(|| device.push_error_scope(wgpu::ErrorFilter::Validation));
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("enhanced depth of field"),
        });
        let gpu_sample = self.gpu_timing.borrow_mut().begin(
            device,
            queue,
            &mut encoder,
            "depth_of_field_enhanced",
            None,
            [self.width, self.height, self.samples],
        );
        self.enhanced.encode(
            queue,
            &mut encoder,
            rect,
            focus,
            continuation.unwrap_or(&self.composite_view),
            continuation.map(|_| &self.composite_view),
        );
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.composite_texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: target,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        self.gpu_timing.borrow_mut().end(&mut encoder, gpu_sample);
        let command = encoder.finish();
        if let Some(preceding) = preceding {
            queue.submit([preceding, command]);
        } else {
            queue.submit([command]);
        }
        if let Some(error) = validation.and_then(|scope| pollster::block_on(scope.pop())) {
            return Err(io::Error::other(format!(
                "enhanced depth of field submission refused: {error}"
            )));
        }
        if let Some(start) = probe {
            eprintln!(
                "DOFTIMING run total_ms={:.6}",
                start.elapsed().as_secs_f64() * 1000.0
            );
        }
        Ok(())
    }
}

/// The private target the filter composites into before its copy back.
fn composite_target(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("depth of field composite"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    (texture, view)
}

#[cfg(test)]
#[path = "../tests/unit/dof_pass/tests.rs"]
mod tests;
