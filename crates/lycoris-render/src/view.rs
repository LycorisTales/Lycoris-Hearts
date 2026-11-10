use lycoris_assets::{
    camera::{CameraProjectionState, FrustumPlanes},
    shadow::CameraProjectionFields,
    skin::MatrixRows,
};
use std::io;

pub const CLIP_WINDOW_SPAN: f32 = f32::from_bits(0x457f_a000);

pub const CLIP_WINDOW_CENTRE: f32 = f32::from_bits(0x4500_0000);

pub const DEFAULT_FOV: f32 = f32::from_bits(0x3f32_b8c2);

pub const SCAN_CORRECTION: f32 = f32::from_bits(0x3f89_2492);

pub const ASPECT_FOUR_THIRDS: f32 = f32::from_bits(0x3faa_aaab);

pub const WIDESCREEN_ASPECT_GAIN: f32 = f32::from_bits(0x3faa_aaaa);

pub const WIDESCREEN_ANGLE_GAIN: f32 = f32::from_bits(0x3fe3_8e39);

pub const OVERLAY_WIDE_HORIZONTAL_SCALE: f32 = f32::from_bits(0x3f3f_d9a1);

pub const OVERLAY_WIDE_ATTRIBUTE: u32 = 0x0800_0000;

pub const SCREEN_CENTRE: f32 = f32::from_bits(0x4500_0000);

pub const GS_DEPTH_AT_FAR: f32 = 0.0;

pub const GS_DEPTH_AT_NEAR: f32 = 15_728_639.0;

/// Common 24-bit GS Z domain for cameras sharing one scene depth buffer.
pub const GS_DEPTH_MAX: f32 = 16_777_215.0;

/// gp2DCamera +0x3CC as InitBgCamera stores it (USA27ABE4/27ABF0, 0xFC0000).
pub const SUB_CAMERA_DEPTH_AT_FAR: f32 = 16_515_072.0;

/// gp2DCamera +0x3D0 as InitBgCamera stores it (USA27ABDC..27ABF8, 0xFF7FFF).
pub const SUB_CAMERA_DEPTH_AT_NEAR: f32 = 16_744_447.0;

fn unsupported(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message)
}

fn finite(values: impl IntoIterator<Item = f32>, message: &'static str) -> io::Result<()> {
    if values.into_iter().all(f32::is_finite) {
        Ok(())
    } else {
        Err(unsupported(message))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenPlacement {
    pub centre_284: f32,

    pub centre_288: f32,

    pub shake_3f0: f32,

    pub shake_3f4: f32,

    pub depth_3cc: f32,

    pub depth_3d0: f32,
}

impl Default for ScreenPlacement {
    fn default() -> Self {
        Self {
            centre_284: SCREEN_CENTRE,
            centre_288: SCREEN_CENTRE,
            shake_3f0: 0.,
            shake_3f4: 0.,
            depth_3cc: GS_DEPTH_AT_FAR,
            depth_3d0: GS_DEPTH_AT_NEAR,
        }
    }
}

impl ScreenPlacement {
    #[must_use]
    pub fn offsets(&self) -> [f32; 2] {
        [
            self.centre_284 - self.shake_3f0,
            self.centre_288 - self.shake_3f4,
        ]
    }
}

/// Fit to window's cap on the canvas extension: E ≤ 2 fills every shape from
/// 8:9 to 32:9; beyond it the rest is letterboxed or pillarboxed (plan §5.1).
pub const FIT_EXTENSION_MAX: f32 = 2.0;

/// Fit to window: how far the render-only canvas extends the composed frame
/// (the retail 576x416 window under the 16:9 lens) at the same focal length.
/// `x > 1` is Hor+ (wider than 16:9), `y > 1` Vert+ (narrower). Only the
/// visible window grows: scale_x, scale_y, the near plane (scale_x / 16),
/// the guard band and LOD stay at the retail values, and the engine never
/// sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CanvasExtent {
    pub x: f32,
    pub y: f32,
}

impl Default for CanvasExtent {
    fn default() -> Self {
        Self::NONE
    }
}

impl CanvasExtent {
    /// The composed frame itself: 4:3, 16:9, and Fit in a window of the
    /// composed frame's own shape.
    pub const NONE: Self = Self { x: 1.0, y: 1.0 };

    /// The extension for a drawable area `aspect` (width / height) around a
    /// composed frame shown at `composed` (4:3 or 16:9), capped at `cap` per
    /// side.
    #[must_use]
    pub fn for_aspect(aspect: f32, composed: f32, cap: f32) -> Self {
        if !aspect.is_finite() || aspect <= 0.0 || !composed.is_finite() || composed <= 0.0 {
            return Self::NONE;
        }
        let cap = if cap.is_finite() { cap.max(1.0) } else { 1.0 };
        if aspect > composed {
            Self {
                x: (aspect / composed).min(cap),
                y: 1.0,
            }
        } else if aspect < composed {
            Self {
                x: 1.0,
                y: (composed / aspect).min(cap),
            }
        } else {
            Self::NONE
        }
    }

    #[must_use]
    pub fn is_none(self) -> bool {
        self == Self::NONE
    }

    /// The canvas's shown width : height for a composed frame shown at
    /// `composed`.
    #[must_use]
    pub fn display_aspect(self, composed: f32) -> f32 {
        if self.is_none() {
            composed
        } else {
            composed * self.x / self.y
        }
    }

    /// A GS window `[x0, y0, x1, y1]` extended about its centre. An axis
    /// with no extension keeps its exact bits.
    #[must_use]
    pub fn extend_window(self, window: [f32; 4]) -> [f32; 4] {
        let extend = |low: f32, high: f32, factor: f32| {
            if factor == 1.0 {
                return (low, high);
            }
            let centre = low + (high - low) / 2.0;
            let half = (high - low) / 2.0 * factor;
            (centre - half, centre + half)
        };
        let (x0, x1) = extend(window[0], window[2], self.x);
        let (y0, y1) = extend(window[1], window[3], self.y);
        [x0, y0, x1, y1]
    }

    /// The composed frame inside the canvas, as fractions `[x0, y0, x1, y1]`
    /// of the canvas (0..1, y down).
    #[must_use]
    pub fn composed_fraction(self) -> [f32; 4] {
        let half_x = 0.5 / self.x;
        let half_y = 0.5 / self.y;
        [0.5 - half_x, 0.5 - half_y, 0.5 + half_x, 0.5 + half_y]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayMode {
    /// Bit clear: preserve the authored cut aspect.
    FourThree,
    /// Bit set: the half-angle widens to `(2/3)*fov` and the picture is
    /// squeezed anamorphically.
    SixteenNine,
}

impl DisplayMode {
    #[must_use]
    pub fn display_aspect(self) -> f32 {
        match self {
            Self::FourThree => 4.0 / 3.0,
            Self::SixteenNine => 16.0 / 9.0,
        }
    }

    #[must_use]
    pub fn from_config_byte(byte: u8) -> Self {
        match lycoris_engine::camera_runtime::DisplayMode::from_config_byte(byte) {
            lycoris_engine::camera_runtime::DisplayMode::SixteenNine => Self::SixteenNine,
            lycoris_engine::camera_runtime::DisplayMode::FourThree => Self::FourThree,
        }
    }

    #[must_use]
    pub fn overlay_horizontal_scale(self) -> f32 {
        match self {
            Self::FourThree => 1.0,
            Self::SixteenNine => OVERLAY_WIDE_HORIZONTAL_SCALE,
        }
    }
}

#[must_use]
pub fn overlay_wide_plane_rect(mode: DisplayMode, rect: [f64; 4]) -> [f64; 4] {
    let scale = f64::from(mode.overlay_horizontal_scale());
    [rect[0] * scale, rect[1], rect[2] * scale, rect[3]]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewerPolicy {
    /// The console's own presentation: the whole 448-line display buffer is
    /// scanned out and a 16:9 picture is anamorphic.
    #[default]
    Anamorphic,
    /// A viewer-only 16:9 letterbox: `336 = 448 * 3 / 4` centred rows, which
    /// scans to canvas rows 60..419. Measured from console screenshots before
    /// the copy packet was located, and **contradicted** by it; selecting this
    /// is a departure a report must declare.
    Letterbox,
}

impl ViewerPolicy {
    /// `(first_row, rows)` of the 448-line display buffer the framebuffer
    /// occupies under this policy.
    ///
    /// [`Self::Anamorphic`] is `[0, 448]` in both display modes — what the
    /// copy primitive does. Only `Letterbox` + [`DisplayMode::SixteenNine`]
    /// produces the historical `[56, 336]`.
    #[must_use]
    pub fn display_buffer_rows(self, mode: DisplayMode) -> [u32; 2] {
        match (self, mode) {
            (Self::Anamorphic, _) | (Self::Letterbox, DisplayMode::FourThree) => [0, 448],
            (Self::Letterbox, DisplayMode::SixteenNine) => [56, 336],
        }
    }
}

pub fn apply_system_zoom(
    state: &mut CameraProjectionState,
    mode: DisplayMode,
    zoom_base: f32,
) -> io::Result<()> {
    finite(
        [zoom_base, state.ratio_27c, state.angle_260],
        "nonfinite system zoom input",
    )?;
    if mode == DisplayMode::FourThree {
        state.scale_258 = zoom_base;
        return Ok(());
    }

    let half = state.angle_260 / 2.0;
    let wide_half = lycoris_engine::camera_runtime::widescreen_half_angle(half);

    let wide_tangent = lycoris_engine::camera_runtime::libm::tanf(wide_half);
    let tangent = lycoris_engine::camera_runtime::libm::tanf(half);
    if wide_tangent == 0. {
        return Err(unsupported("singular widescreen zoom half-angle"));
    }

    let zoom = zoom_base * (tangent / wide_tangent);

    let ratio = lycoris_engine::camera_runtime::widescreen_aspect(state.ratio_27c);
    finite([half, wide_half, zoom, ratio], "widescreen zoom overflow")?;
    state.scale_258 = zoom;
    state.ratio_27c = ratio;
    Ok(())
}

pub fn system_zoom_base(state: &CameraProjectionState, mode: DisplayMode) -> io::Result<f32> {
    finite(
        [state.scale_258, state.angle_260],
        "nonfinite system zoom state",
    )?;
    if mode == DisplayMode::FourThree {
        return Ok(state.scale_258);
    }
    Ok(lycoris_engine::camera_runtime::WIDESCREEN_ZOOM_BASE)
}

#[must_use]
pub fn system_aspect(width: f32, height: f32) -> f32 {
    use lycoris_engine::camera_runtime::r5900;
    r5900::div(
        r5900::mul(ASPECT_FOUR_THIRDS, r5900::mul(SCAN_CORRECTION, height)),
        width,
    )
}

#[must_use]
pub fn resolve_near(state: &CameraProjectionState, scale_x: f32) -> f32 {
    if state.flag_3dd != 0 {
        crate::near_clip::auto_near_plane(scale_x)
    } else {
        state.viewport_290[2]
    }
}

/// One camera resolved for a frame: the view matrix, the screen scales, the
/// near plane the `+0x3DD` rule selected, and every matrix built from them.
#[derive(Debug, Clone, Copy)]
pub struct GameCamera {
    projection: CameraProjectionState,
    placement: ScreenPlacement,
    world: MatrixRows,
    view: MatrixRows,
    scale_x: f32,
    scale_y: f32,
    /// The render-only canvas window `[x0, y0, x1, y1]` (Fit to window),
    /// the retail [`Self::window`] unless [`Self::with_canvas`] widened it.
    canvas: [f32; 4],
    /// The extent [`Self::with_canvas`] widened it by.
    extent: CanvasExtent,
}

impl GameCamera {
    pub fn new(
        state: &CameraProjectionState,
        placement: ScreenPlacement,
        world: &MatrixRows,
    ) -> io::Result<Self> {
        finite(
            world.iter().flatten().copied(),
            "nonfinite camera world matrix",
        )?;
        finite(
            [
                placement.centre_284,
                placement.centre_288,
                placement.shake_3f0,
                placement.shake_3f4,
                placement.depth_3cc,
                placement.depth_3d0,
            ],
            "nonfinite screen placement",
        )?;
        let scale_x = CameraProjectionFields {
            field_254: state.scale_254,
            field_258: state.scale_258,
            angle_260: state.angle_260,
            viewport_290: state.viewport_290[0],
            viewport_2a0: state.viewport_2a0[0],
        }
        .scale_278()?;

        let scale_y = state.ratio_27c * scale_x;
        finite([scale_x, scale_y], "camera screen scale overflow")?;
        let mut projection = *state;
        projection.viewport_290[2] = resolve_near(state, scale_x);
        let near = projection.viewport_290[2];
        let far = projection.viewport_2a0[2];
        finite([near, far], "nonfinite camera depth window")?;
        // Both are already known finite, so the negated comparisons are total.
        if near <= 0. || far <= near {
            return Err(unsupported("camera depth window is not near < far"));
        }
        Ok(Self {
            projection,
            placement,
            world: *world,
            view: lycoris_assets::skin::inverse_rotate_matrix(world),
            scale_x,
            scale_y,
            canvas: [
                projection.viewport_290[0],
                projection.viewport_290[1],
                projection.viewport_2a0[0],
                projection.viewport_2a0[1],
            ],
            extent: CanvasExtent::NONE,
        })
    }

    /// This camera drawn into a Fit to window canvas: the visible window
    /// grows by `extent` about its centre at the same focal length. Nothing
    /// the engine computes changes; [`Self::window_projection`] and the
    /// culling planes ([`Self::frustum_planes`], [`Self::prepare_frustum`])
    /// read the canvas.
    #[must_use]
    pub fn with_canvas(mut self, extent: CanvasExtent) -> Self {
        self.canvas = extent.extend_window(self.window());
        self.extent = extent;
        self
    }

    /// The extent this camera's canvas was widened by: `NONE` in 4:3, 16:9
    /// and Fit in a window of the composed frame's own shape.
    #[must_use]
    pub fn canvas_extent(&self) -> CanvasExtent {
        self.extent
    }

    /// The visible canvas window `[x0, y0, x1, y1]` in GS pixels.
    #[must_use]
    pub fn canvas(&self) -> [f32; 4] {
        self.canvas
    }

    /// The culling camera over the canvas: the planes span the canvas window
    /// while `+0x278`, the near and far planes and the guard band stay
    /// retail. Equal to the state's own when no canvas is set.
    pub fn prepare_frustum(&self) -> io::Result<lycoris_assets::camera::PreparedFrustumCamera> {
        let state = self.projection;
        if self.canvas != self.window() {
            let scale_278 = self.scale_x;
            let mut prepared = state.prepare_frustum(&self.world)?;
            let [x0, y0, x1, y1] = self.canvas;
            prepared.planes = FrustumPlanes::from_camera_fields(
                &self.world,
                [x0, y0, state.viewport_290[2], state.viewport_290[3]],
                [x1, y1, state.viewport_2a0[2], state.viewport_2a0[3]],
                scale_278,
                state.ratio_27c,
            )?;
            return Ok(prepared);
        }
        state.prepare_frustum(&self.world)
    }

    /// The camera's evaluated world matrix, as supplied.
    #[must_use]
    pub fn world(&self) -> &MatrixRows {
        &self.world
    }

    #[must_use]
    pub fn view(&self) -> &MatrixRows {
        &self.view
    }

    /// The projection state with `+0x298` already resolved. Feed *this* to
    /// [`CameraProjectionState::prepare_frustum`] or
    /// [`CameraProjectionState::frustum_planes`]; the stored state still holds
    /// the authored placeholder when `+0x3DD` is set.
    #[must_use]
    pub fn projection_state(&self) -> &CameraProjectionState {
        &self.projection
    }

    /// The screen placement this camera was built with.
    #[must_use]
    pub fn placement(&self) -> &ScreenPlacement {
        &self.placement
    }

    #[must_use]
    pub fn screen_scales(&self) -> [f32; 2] {
        [self.scale_x, self.scale_y]
    }

    #[must_use]
    pub fn near(&self) -> f32 {
        self.projection.viewport_290[2]
    }

    #[must_use]
    pub fn far(&self) -> f32 {
        self.projection.viewport_2a0[2]
    }

    /// The visible GS window `[x0, y0, x1, y1]` — `+0x290`/`+0x2A0` xy.
    #[must_use]
    pub fn window(&self) -> [f32; 4] {
        [
            self.projection.viewport_290[0],
            self.projection.viewport_290[1],
            self.projection.viewport_2a0[0],
            self.projection.viewport_2a0[1],
        ]
    }

    /// The render target size the window implies, in GS pixels.
    #[must_use]
    pub fn framebuffer_size(&self) -> [f32; 2] {
        let [x0, y0, x1, y1] = self.window();
        [x1 - x0, y1 - y0]
    }

    /// XYOFFSET window minimum. The 576x416 target uses (1760.0, 1840.0), matching the viewport origin.
    #[must_use]
    pub fn gs_offset(&self) -> [f32; 2] {
        [
            self.projection.viewport_290[0],
            self.projection.viewport_290[1],
        ]
    }

    /// `SCISSOR` as `[x0, x1, y0, y1]` inclusive framebuffer pixels — the same
    /// savestate reads `0..575 x 0..415`, i.e. the window span less one.
    /// Errors rather than truncating a non-integral or empty window.
    pub fn gs_scissor(&self) -> io::Result<[u16; 4]> {
        let [width, height] = self.framebuffer_size();
        let edge = |span: f32| -> io::Result<u16> {
            if !span.is_finite() || !(1. ..=4096.).contains(&span) || span.fract() != 0. {
                return Err(unsupported(
                    "GS scissor span is not a whole 1..=4096 window",
                ));
            }
            Ok(span as u16 - 1)
        };
        Ok([0, edge(width)?, 0, edge(height)?])
    }

    /// The `EngineFrustum` policy for this camera: the resolved near plane and
    /// both side bands, with no legacy guard band.
    #[must_use]
    pub fn clip_policy(&self) -> crate::near_clip::ClipPolicy {
        crate::near_clip::ClipPolicy::EngineFrustum {
            near_z: self.near(),
            screen_scales: Some(self.screen_scales()),
        }
    }

    /// `view * model`, with row 2 negated, as [`crate::near_clip::ClipRecord`]
    /// wants it: that module's `view_depth` negates row 2 because its rows come
    /// from a GL-style view. Row 1's sign is immaterial — the band test takes
    /// an absolute value.
    #[must_use]
    pub fn clip_rows(&self, model: &MatrixRows) -> [[f32; 4]; 3] {
        let product = lycoris_assets::transform::multiply_rows(&self.view, model);
        [product[0], product[1], product[2].map(|v| -v)]
    }

    /// The ten VU0 object-culling planes, from the *resolved* state, over
    /// the canvas (see [`Self::prepare_frustum`]).
    pub fn frustum_planes(&self) -> io::Result<FrustumPlanes> {
        Ok(self.prepare_frustum()?.planes)
    }

    pub fn screen_matrix(&self) -> io::Result<MatrixRows> {
        let [dx, dy] = self.placement.offsets();
        let (near, far) = (self.near(), self.far());
        use lycoris_engine::camera_runtime::r5900;
        let span = r5900::sub(far, near);
        if span == 0. {
            return Err(unsupported("degenerate camera depth window"));
        }
        let (ox, oy) = (self.placement.depth_3cc, self.placement.depth_3d0);

        // Common CMatrix::ScreenMatrix USA1EBE00. MULA1EBE70 retains
        // the rounded product before MSUB1EBE7C; this is not fused host math.
        let product = r5900::mul(far, near);
        let delta = r5900::sub(oy, ox);
        let acc = r5900::mul(ox, far);
        let offset_numerator = r5900::mul(product, delta);
        let depth_numerator = r5900::sub(acc, r5900::mul(oy, near));
        let matrix = [
            [self.scale_x, 0., dx, 0.],
            [0., self.scale_y, dy, 0.],
            [
                0.,
                0.,
                r5900::div(depth_numerator, span),
                r5900::div(offset_numerator, span),
            ],
            [0., 0., 1., 0.],
        ];
        finite(matrix.iter().flatten().copied(), "screen matrix overflow")?;
        Ok(matrix)
    }

    pub fn clip_matrix(&self) -> io::Result<MatrixRows> {
        let [band_x, band_y] = self.clip_bands()?;
        let (near, far) = (self.near(), self.far());
        let span = far - near;
        if span == 0. || band_x == 0. || band_y == 0. {
            return Err(unsupported("degenerate clip window"));
        }

        let two_x = 2.0 * self.scale_x;
        let two_y = two_x * self.projection.ratio_27c;

        let product = far * near;
        let matrix = [
            [two_x / band_x, 0., 0., 0.],
            [0., two_y / band_y, 0., 0.],
            [0., 0., (far + near) / span, (-2.0 * product) / span],
            [0., 0., 1., 0.],
        ];
        finite(matrix.iter().flatten().copied(), "clip matrix overflow")?;
        Ok(matrix)
    }

    pub fn clip_to_screen_matrix(&self) -> io::Result<MatrixRows> {
        let [band_x, band_y] = self.clip_bands()?;
        let [dx, dy] = self.placement.offsets();
        let (ox, oy) = (self.placement.depth_3cc, self.placement.depth_3d0);

        let matrix = [
            [band_x / 2.0, 0., 0., dx],
            [0., band_y / 2.0, 0., dy],
            [0., 0., (ox - oy) / 2.0, (ox + oy) / 2.0],
            [0., 0., 0., 1.],
        ];
        finite(
            matrix.iter().flatten().copied(),
            "clip-to-screen matrix overflow",
        )?;
        Ok(matrix)
    }

    pub fn clip_bands(&self) -> io::Result<[f32; 2]> {
        let [x0, y0, x1, y1] = self.window();
        let band = |low: f32, high: f32| {
            let centre = low + (high - low) / 2.0;
            CLIP_WINDOW_SPAN - (centre.abs() - CLIP_WINDOW_CENTRE)
        };
        let bands = [band(x0, x1), band(y0, y1)];
        finite(bands, "nonfinite clip band")?;
        Ok(bands)
    }

    /// The **visible window** as an OpenGL-convention projection: the box
    /// `+0x290..+0x2A0` maps to NDC `[-1, 1]`, depth to `[-1, 1]`, `w = z_view`,
    /// GS y still down.
    ///
    /// This is the matrix a renderer draws with. It is not an engine matrix —
    /// the engine rasterises in GS pixels and never forms it — but every term
    /// is: `x_ndc = 2*(x_view/z * sx + dx - x0)/(x1 - x0) - 1`, from
    /// [`Self::screen_matrix`].
    ///
    /// Under Fit to window the box is the canvas ([`Self::with_canvas`]):
    /// the same screen matrix, a wider part of it visible.
    pub fn window_projection(&self) -> io::Result<MatrixRows> {
        let [x0, y0, x1, y1] = self.canvas;
        let [dx, dy] = self.placement.offsets();
        let (width, height) = (x1 - x0, y1 - y0);
        if width <= 0. || height <= 0. {
            return Err(unsupported("empty camera window"));
        }
        let clip = self.clip_matrix()?;
        let matrix = [
            [
                (2.0 * self.scale_x) / width,
                0.,
                (2.0 * dx - (x0 + x1)) / width,
                0.,
            ],
            [
                0.,
                (2.0 * self.scale_y) / height,
                (2.0 * dy - (y0 + y1)) / height,
                0.,
            ],
            clip[2],
            [0., 0., 1., 0.],
        ];
        finite(
            matrix.iter().flatten().copied(),
            "window projection overflow",
        )?;
        Ok(matrix)
    }

    pub fn wgpu_projection(&self) -> io::Result<MatrixRows> {
        let window = self.window_projection()?;
        let screen = self.screen_matrix()?;
        // GS uses larger-is-nearer Z. Preserve each camera's actual 3CC/3D0
        // range in the shared depth attachment; a per-camera near0/far1
        // remap loses the ordinary SubCamera's FC0000..FF7FFF overlay range
        // (above the main camera's 0..EFFFFF and the bust-up cameras'
        // F01000..FBFFFF, as on the GS).
        let matrix = [
            window[0],
            window[1].map(|v| -v),
            [
                0.,
                0.,
                (GS_DEPTH_MAX - screen[2][2]) / GS_DEPTH_MAX,
                -screen[2][3] / GS_DEPTH_MAX,
            ],
            [0., 0., 1., 0.],
        ];
        finite(matrix.iter().flatten().copied(), "wgpu projection overflow")?;
        Ok(matrix)
    }

    /// wgpu_projection * view, in the clip_rows multiplied by position order used by
    /// geometry_view.wgsl.
    pub fn wgpu_clip(&self) -> io::Result<MatrixRows> {
        let clip = lycoris_assets::transform::multiply_rows(&self.wgpu_projection()?, &self.view);
        finite(clip.iter().flatten().copied(), "wgpu clip overflow")?;
        Ok(clip)
    }

    /// A world point through [`Self::screen_matrix`]: `[x_gs, y_gs, z_view]`.
    ///
    /// `None` when `z_view` is not positive — the engine divides by it and VU1
    /// would have rejected the primitive long before.
    pub fn project_to_window(&self, point: [f32; 3]) -> io::Result<Option<[f32; 3]>> {
        finite(point, "nonfinite projected point")?;
        let dot =
            |row: &[f32; 4]| ((row[0] * point[0] + row[1] * point[1]) + row[2] * point[2]) + row[3];
        let view = [dot(&self.view[0]), dot(&self.view[1]), dot(&self.view[2])];
        finite(view, "projected point overflow")?;
        // `view` is already known finite, so this comparison is total.
        if view[2] <= 0. {
            return Ok(None);
        }
        let [dx, dy] = self.placement.offsets();
        let inverse = 1. / view[2];
        let window = [
            view[0] * inverse * self.scale_x + dx,
            view[1] * inverse * self.scale_y + dy,
            view[2],
        ];
        finite(window, "projected window coordinate overflow")?;
        Ok(Some(window))
    }
}

/// gp2DCamera startup, owned by gpSubCameraManager (USA1CFE54..1CFFBC).
/// Its window uses InitializeDB's AA draw rectangle, independently of the
/// gameplay lens, progressive display rectangle and SC2D portrait cameras.
///
/// Its GS depth range is the one CRadiCameraSystem::InitBgCamera stores
/// (USA27ABE0..27ABF8: +0x3CC = 0xFC0000, +0x3D0 = 0xFF7FFF), which every
/// dump that resolves gp2DCamera holds (ee-division-rounding.md "Screen
/// matrix check"). InitTpgcLib's own 0xFFFF9B/0xFFFFFF (1CFF00..1CFF50, the
/// depth base 0xFFFFFF CRadiApp::Startup passes at 2B603C) is overwritten
/// before the first frame: Startup constructs CBackGround (2B64C4), whose
/// Initialize (2765E4) runs InitBgCamera; CRadiApp::ResetParameter and
/// CRadiSceneSaveEnv::PushCameraSystem rerun it with the same words.
/// It is screen-locked: under Fit to window the renderer draws it through
/// [`GameCamera::with_canvas`] at the picture's canvas, so this window stays
/// the composed 16:9 frame rather than stretching over the canvas.
pub fn ordinary_sub_camera(dimensions: [u16; 2]) -> io::Result<GameCamera> {
    let width =
        i16::try_from(dimensions[0]).map_err(|_| unsupported("SubCamera width overflows"))?;
    let height =
        i16::try_from(dimensions[1]).map_err(|_| unsupported("SubCamera height overflows"))?;
    if width <= 0 || height <= 0 {
        return Err(unsupported("SubCamera draw rectangle is empty"));
    }
    let mut state = CameraProjectionState::background_defaults(width, height);
    state.angle_260 = f32::from_bits(0x3fc9_0fdb);
    state.ratio_27c = system_aspect(f32::from(width), f32::from(height));
    state.viewport_290[2] = 100.0;
    state.viewport_2a0[2] = 1800.0;
    state.field_274 = 1.0;
    state.flag_3dd = 0;
    let placement = ScreenPlacement {
        depth_3cc: SUB_CAMERA_DEPTH_AT_FAR,
        depth_3d0: SUB_CAMERA_DEPTH_AT_NEAR,
        ..Default::default()
    };
    let world = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, -320.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    GameCamera::new(&state, placement, &world)
}

/// How a viewer presents the anamorphic framebuffer.
///
/// Only [`Self::Display`] has engine standing, and even that is screenshot
/// evidence rather than instructions (see [`DisplayMode::display_aspect`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presentation {
    /// The picture as it reaches the output canvas: 4:3 or 16:9.
    Display,
    /// The raw framebuffer at its own `width:height`, pre-stretch.
    ///
    /// **Viewer departure** (`lycoris_camera.frame_aspect("framebuffer")`).
    /// Correct only for comparing against savestate VRAM or a framebuffer dump;
    /// it is not what the console shows.
    Framebuffer,
}

/// Width-to-height ratio of the presented frame.
#[must_use]
pub fn frame_aspect(mode: DisplayMode, presentation: Presentation, framebuffer: [f32; 2]) -> f32 {
    match presentation {
        Presentation::Display => mode.display_aspect(),
        Presentation::Framebuffer => framebuffer[0] / framebuffer[1],
    }
}

/// Return [x, y, width, height] for the largest centered box with the requested aspect. Letterbox
/// by restricting the viewport; changing the projection to fill a wider window would change the
/// field of view.
pub fn letterbox_viewport(width: u32, height: u32, aspect: f32) -> io::Result<[u32; 4]> {
    if !aspect.is_finite() || aspect <= 0. || width == 0 || height == 0 {
        return Err(unsupported("invalid letterbox request"));
    }
    let (w, h) = (f64::from(width), f64::from(height));
    let aspect = f64::from(aspect);
    // f64 here is arithmetic on integer pixel counts, not engine arithmetic:
    // it decides a viewport rectangle and touches no rendered coordinate.
    let (mut fit_w, mut fit_h) = (w, (w / aspect).round());
    if fit_h > h {
        fit_h = h;
        fit_w = (h * aspect).round();
    }
    let fit_w = (fit_w.max(1.).min(w)) as u32;
    let fit_h = (fit_h.max(1.).min(h)) as u32;
    Ok([(width - fit_w) / 2, (height - fit_h) / 2, fit_w, fit_h])
}

// Runtime camera output for each tick.

// The engine's camera runtime transcribes the same constants from the same
// instructions; a divergence would mean one of the two was edited without the
// other, so it is a compile error rather than a runtime surprise.
const _: () = assert!(
    ASPECT_FOUR_THIRDS.to_bits() == lycoris_engine::camera_runtime::ASPECT_FOUR_THIRDS.to_bits()
);
const _: () = assert!(
    WIDESCREEN_ASPECT_GAIN.to_bits()
        == lycoris_engine::camera_runtime::WIDESCREEN_ASPECT_GAIN.to_bits()
);
const _: () = assert!(
    WIDESCREEN_ANGLE_GAIN.to_bits()
        == lycoris_engine::camera_runtime::WIDESCREEN_ANGLE_GAIN.to_bits()
);
const _: () = assert!(
    OVERLAY_WIDE_HORIZONTAL_SCALE.to_bits()
        == lycoris_engine::camera_runtime::OVERLAY_WIDE_SCALE.to_bits()
);
const _: () =
    assert!(OVERLAY_WIDE_ATTRIBUTE == lycoris_engine::camera_runtime::OVERLAY_WIDE_ATTRIBUTE);
const _: () =
    assert!(SCAN_CORRECTION.to_bits() == lycoris_engine::camera_runtime::SCAN_CORRECTION.to_bits());

pub fn apply_camera_frame(
    basis: &CameraProjectionState,
    frame: &lycoris_engine::camera_runtime::CameraFrame,
) -> (CameraProjectionState, ScreenPlacement, MatrixRows) {
    let mut state = *basis;
    state.ratio_27c = frame.ratio_27c;
    state.viewport_290 = frame.viewport_290;
    state.viewport_2a0 = frame.viewport_2a0;
    state.scale_254 = frame.scale_254;
    state.scale_258 = frame.scale_258;
    state.angle_260 = frame.angle_260;
    state.field_274 = frame.field_274;
    state.flag_3dd = frame.flag_3dd;
    // MakeCameraMatrix 1B5050..1B5088 / 1B5170..1B51A8: ScreenMatrix and
    // ClipToScreenMatrix take +0x284/+0x288 less the shake as the screen
    // centre, and the +0x3CC/+0x3D0 words through `cvt.s.w` as the GS depth
    // at the far and the near plane. A camera no store reached keeps the
    // placement the renderer always drew with.
    use lycoris_engine::camera_runtime::r5900;
    let defaults = ScreenPlacement::default();
    let depth =
        |word: Option<u32>, default: f32| word.map_or(default, |word| r5900::cvt_s_w(word as i32));
    let placement = ScreenPlacement {
        centre_284: frame.centre_284.unwrap_or(defaults.centre_284),
        centre_288: frame.centre_288.unwrap_or(defaults.centre_288),
        shake_3f0: frame.shake_3f0,
        shake_3f4: frame.shake_3f4,
        depth_3cc: depth(frame.depth_3cc, defaults.depth_3cc),
        depth_3d0: depth(frame.depth_3d0, defaults.depth_3d0),
    };
    (state, placement, frame.world)
}

/// [`apply_camera_frame`] followed by [`GameCamera::new`].
pub fn camera_from_frame(
    basis: &CameraProjectionState,
    frame: &lycoris_engine::camera_runtime::CameraFrame,
) -> io::Result<GameCamera> {
    let (state, placement, world) = apply_camera_frame(basis, frame);
    GameCamera::new(&state, placement, &world)
}
