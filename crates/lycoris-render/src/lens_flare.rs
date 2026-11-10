//! `CLensFlare::PrepareForRendering` USA 1DBBE0 and its elements' `Render`
//! (CCircleGhost 1DB150, CRingGhost 1DAA20, CIrisGhost 1DA350, CFlare
//! 1D97F0), reduced from GIF packets to the triangles the GS rasterises.
//!
//! The packet sets `ALPHA_1 = 0x48` (`Cs*As/128 + Cd`), `ZBUF` ZMSK and
//! `TEST = 0x30000`: additive, Gouraud, untextured, with no depth test or
//! write. Vertices stay in GS primitive coordinates (12.4 fixed point) with
//! the RGBAQ word each XYZ kick saw.
use crate::view::GameCamera;
use lycoris_assets::skin::MatrixRows;
use lycoris_engine::{
    camera_runtime::r5900::{add, div, div_truncated, mul, rsqrt_register, sub},
    lens_flare::{FlareLayout, LensFlarePresentation},
};
use lycoris_formats::lens_flare::{FlareShape, Shape};
use std::io;

const TWO_PI: u32 = 0x40c9_0fdb;
const HALF_PI: u32 = 0x3fc9_0fdb;
/// 4095.9375, the largest 12.4 coordinate every element culls against.
const GS_EDGE: u32 = 0x457f_f000;
/// 0.004 per GS pixel outside the window (1DC0D0); the canvas under Fit to
/// window ([`FlareCamera::canvas`]).
const EDGE_FADE: u32 = 0x3b83_126f;

/// The `CCamera` fields PrepareForRendering reads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlareCamera {
    /// The VU0 slot-0 matrix: `+0x300 * +0x2C0`, screen times view.
    pub projection: MatrixRows,
    /// World translation of `+0x90`.
    pub position: [f32; 3],
    /// `InverseRotateMatrix(+0x90)` applied to `(0, 0, +0x244)`: the view
    /// axis out to the camera's target distance.
    pub axis: [f32; 3],
    /// `+0x290`, `+0x294`, `+0x2A0`, `+0x2A4`: the retail lens. The
    /// elements' per-axis scale reads it, so a flare keeps its retail size.
    pub window: [f32; 4],
    /// The picture the frame shows, `[x0, y0, x1, y1]` in GS pixels:
    /// `window`, or the wider Fit to window canvas ([`GameCamera::canvas`]).
    /// The edge fade, the coverage query and the GS-to-target mapping read
    /// it, so a flare dims only as its light leaves what is visible.
    pub canvas: [f32; 4],
    /// `+0x278`.
    pub scale_278: f32,
    /// `-(+0x280)`: PrepareCameraForRendering 1B4BC0 stores the negated
    /// Euler z of the camera posture there.
    pub roll: f32,
    /// `CDB+0x3C6C/+0x3C6E`, the screen the wash covers ([`wash_screen`]).
    pub screen: [i32; 2],
}

/// The screen the wash covers: the retail `CDB` W×H (the window's size), or
/// under Fit to window the smallest screen about GS 2048 that covers the
/// whole canvas, its width a whole number of the wash's 64-pixel strips.
#[must_use]
pub fn wash_screen(window: [f32; 4], canvas: [f32; 4]) -> [i32; 2] {
    if canvas == window {
        // GameCamera::framebuffer_size.
        let [x0, y0, x1, y1] = window;
        return [(x1 - x0) as i32, (y1 - y0) as i32];
    }
    let half =
        |low: f32, high: f32| (2048.0 - low).max(high - 2048.0).clamp(0.0, 2048.0).ceil() as i32;
    let width = (half(canvas[0], canvas[2]) * 2 + 63) & !63;
    [width, half(canvas[1], canvas[3]) * 2]
}

impl FlareCamera {
    pub fn from_game_camera(camera: &GameCamera, axis_distance: f32) -> io::Result<Self> {
        let world = camera.world();
        let projection =
            lycoris_assets::transform::multiply_rows(&camera.screen_matrix()?, camera.view());
        Ok(Self {
            projection,
            position: [world[0][3], world[1][3], world[2][3]],
            axis: [
                mul(axis_distance, world[0][2]),
                mul(axis_distance, world[1][2]),
                mul(axis_distance, world[2][2]),
            ],
            window: camera.window(),
            canvas: camera.canvas(),
            scale_278: camera.screen_scales()[0],
            roll: lycoris_engine::particles::frame::matrix_to_euler(world)[2],
            screen: wash_screen(camera.window(), camera.canvas()),
        })
    }

    /// `vcallms 0` (VU0 micro 0x000): `M * v`, then x, y, z divided by w.
    fn project(&self, point: [f32; 3]) -> [f32; 3] {
        let row = |row: &[f32; 4]| {
            add(
                add(
                    add(mul(row[0], point[0]), mul(row[1], point[1])),
                    mul(row[2], point[2]),
                ),
                row[3],
            )
        };
        let w = row(&self.projection[3]);
        // The micro's DIV is VU0, which keeps the truncating model.
        let q = div_truncated(1.0, w);
        [
            mul(row(&self.projection[0]), q),
            mul(row(&self.projection[1]), q),
            mul(row(&self.projection[2]), q),
        ]
    }
}

/// What PrepareForRendering hands `CFlareCoverageInvestigator`
/// (`+0x420/+0x424/+0x428`): window-relative pixel and the light's GS Z.
/// Under Fit to window the pixel is relative to [`FlareCamera::canvas`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CoverageQuery {
    pub x: i32,
    pub y: i32,
    pub z: u32,
}

/// One vertex as the GS receives it: XYZ2 12.4 coordinates and RGBAQ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlareVertex {
    pub x: u16,
    pub y: u16,
    /// R in the low byte; alpha 0x80 is 1.0.
    pub rgba: u32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FlareFrame {
    /// `None` when the light is behind the camera: PFR returns before it
    /// writes the investigator's query.
    pub query: Option<CoverageQuery>,
    /// Packet order. Empty when the intensity falls to zero or below.
    pub triangles: Vec<[FlareVertex; 3]>,
}

/// The light the flare follows this frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlareLight {
    /// The flare's world translation.
    pub position: [f32; 3],
    /// `+0x230`.
    pub colour: u32,
    /// `+0x22C`.
    pub intensity: f32,
}

/// 1DBC98..1DBD94: `+0x230 = RGB(255 * light+0x220..+0x228)`, each lane an
/// unsigned conversion and the three ORed in without masking.
#[must_use]
pub fn light_colour(colour: [f32; 3]) -> u32 {
    let lane = |value: f32| unsigned_trunc(mul(255.0, value));
    lane(colour[0]) | lane(colour[1]).wrapping_shl(8) | lane(colour[2]).wrapping_shl(16)
}

/// The compiler's float-to-unsigned sequence: values from 2^31 subtract it,
/// convert, and set the top bit; `cvt.w.s` truncates toward zero.
fn unsigned_trunc(value: f32) -> u32 {
    let limit = 2_147_483_648.0f32;
    if limit <= value {
        (sub(value, limit) as i32 as u32) | 0x8000_0000
    } else {
        value as i32 as u32
    }
}

fn coordinate(value: f32) -> u16 {
    (mul(16.0, value) as i32) as u16
}

/// `min(255, element * light / 255)` per lane via `* 0x80808081 >> 39`.
fn modulate(element: u32, light: u32) -> u32 {
    let mut result = 0;
    for shift in [0, 8, 16] {
        let product = ((element >> shift) & 0xff) * ((light >> shift) & 0xff);
        let lane = ((u64::from(product) * 0x8080_8081) >> 39) as u32;
        result |= lane.min(0xff) << shift;
    }
    result
}

struct Pen<'a> {
    triangles: &'a mut Vec<[FlareVertex; 3]>,
}

impl Pen<'_> {
    /// PRIM 0x4D: each vertex after the second closes a triangle on the first.
    fn fan(&mut self, vertices: &[FlareVertex]) {
        for pair in vertices.get(1..).unwrap_or_default().windows(2) {
            self.triangles.push([vertices[0], pair[0], pair[1]]);
        }
    }
    /// PRIM 0x4C: each vertex after the second closes the last three.
    fn strip(&mut self, vertices: &[FlareVertex]) {
        for window in vertices.windows(3) {
            self.triangles.push([window[0], window[1], window[2]]);
        }
    }
}

/// The arguments every element's `Render` receives (vtable +0xC).
#[derive(Debug, Clone, Copy)]
struct Placement {
    x: f32,
    y: f32,
    colour: u32,
    scale: f32,
    roll: f32,
    intensity: f32,
    xs: f32,
    ys: f32,
}

impl Placement {
    /// The four-sided cull every Render opens with, against radius `r`.
    fn culled(&self, r: f32) -> bool {
        let edge = f32::from_bits(GS_EDGE);
        sub(self.x, r) < 0.0
            || !(add(self.x, r) <= edge)
            || sub(self.y, r) < 0.0
            || !(add(self.y, r) <= edge)
    }
    /// `min(0x80, (unsigned)(128 * I * alpha))`; the compare is unsigned, so
    /// a negative product saturates too.
    fn alpha(&self, element_alpha: f32) -> u32 {
        let value = unsigned_trunc(mul(128.0, mul(self.intensity, element_alpha)));
        (if value < 0x81 { value } else { 0x80 }) << 24
    }
    /// The `n` rim directions at `start + 2pi*i/(n-1)`, scaled per axis.
    fn directions(&self, start: f32, n: i32) -> io::Result<Vec<[f32; 2]>> {
        (0..n)
            .map(|i| {
                let angle = add(
                    start,
                    div(mul(f32::from_bits(TWO_PI), i as f32), (n - 1) as f32),
                );
                let [cosine, sine] = sincos(angle)?;
                Ok([mul(cosine, self.xs), mul(sine, self.ys)])
            })
            .collect()
    }
    fn centre(&self, rgba: u32) -> FlareVertex {
        FlareVertex {
            x: coordinate(self.x),
            y: coordinate(self.y),
            rgba,
        }
    }
    /// `px + r * d` (ghost rims): radius applied to the scaled direction.
    fn at(&self, direction: [f32; 2], radius: f32, rgba: u32) -> FlareVertex {
        FlareVertex {
            x: coordinate(add(self.x, mul(radius, direction[0]))),
            y: coordinate(add(self.y, mul(radius, direction[1]))),
            rgba,
        }
    }
}

/// precious_sincosf 1E8D30, lanes z and w; an angle the port refuses (only
/// one large enough to overflow the reduction) draws nothing rather than
/// inventing a direction.
fn sincos(angle: f32) -> io::Result<[f32; 2]> {
    lycoris_engine::head_look::precious_sincos(angle)
}

/// CCircleGhost::Render 1DB150.
fn circle(
    pen: &mut Pen<'_>,
    at: Placement,
    alpha: f32,
    colours: [u32; 4],
    radius: f32,
    inner: f32,
    outer: f32,
) -> io::Result<()> {
    let outer_radius = mul(at.scale, add(radius, add(outer, inner)));
    if at.culled(outer_radius) {
        return Ok(());
    }
    let middle = mul(at.scale, add(inner, radius));
    let rim = mul(radius, at.scale);
    let a = at.alpha(alpha);
    let n = (mul(f32::from_bits(0x3e4c_cccd), middle) as i32 + 9).min(48);
    if n <= 0 {
        return Ok(());
    }
    let directions = at.directions(at.roll, n)?;
    let centre = modulate(colours[0], at.colour) | a;
    let rim_colour = modulate(colours[1], at.colour) | a;
    let mut fan = vec![at.centre(centre)];
    fan.extend(directions.iter().map(|&d| at.at(d, rim, rim_colour)));
    pen.fan(&fan);
    // 1DB750: the first band sends the authored words, not the modulated ones.
    let mut band = Vec::with_capacity(directions.len() * 2);
    for &d in &directions {
        band.push(at.at(d, rim, colours[1] | a));
        band.push(at.at(d, middle, colours[2] | a));
    }
    pen.strip(&band);
    band.clear();
    let mid_colour = modulate(colours[2], at.colour) | a;
    let edge_colour = modulate(colours[3], at.colour);
    for &d in &directions {
        band.push(at.at(d, middle, mid_colour));
        band.push(at.at(d, outer_radius, edge_colour));
    }
    pen.strip(&band);
    Ok(())
}

/// CRingGhost::Render 1DAA20: four bands outward from the hole, the
/// innermost and outermost edges at alpha zero.
fn ring(
    pen: &mut Pen<'_>,
    at: Placement,
    alpha: f32,
    colours: [u32; 5],
    hole: f32,
    widths: [f32; 4],
) -> io::Result<()> {
    let total = add(
        hole,
        add(widths[0], add(widths[1], add(widths[3], widths[2]))),
    );
    let outer = mul(at.scale, total);
    if at.culled(outer) {
        return Ok(());
    }
    let a = at.alpha(alpha);
    let n = (mul(f32::from_bits(0x3e4c_cccd), outer) as i32 + 9).min(48);
    if n <= 0 {
        return Ok(());
    }
    let directions = at.directions(at.roll, n)?;
    let mut inner = hole;
    let mut band = Vec::with_capacity(directions.len() * 2);
    for (index, width) in widths.into_iter().enumerate() {
        let inside = modulate(colours[index], at.colour) | if index == 0 { 0 } else { a };
        let outside = modulate(colours[index + 1], at.colour) | if index == 3 { 0 } else { a };
        let rim = add(inner, width);
        band.clear();
        for &d in &directions {
            let point = |radius: f32, rgba| FlareVertex {
                x: coordinate(add(at.x, mul(at.scale, mul(radius, d[0])))),
                y: coordinate(add(at.y, mul(at.scale, mul(radius, d[1])))),
                rgba,
            };
            band.push(point(inner, inside));
            // 1DB088: the outer edge scales the direction by the radius first.
            band.push(FlareVertex {
                x: coordinate(add(at.x, mul(at.scale, mul(d[0], rim)))),
                y: coordinate(add(at.y, mul(at.scale, mul(d[1], rim)))),
                rgba: outside,
            });
        }
        pen.strip(&band);
        inner = add(inner, width);
    }
    Ok(())
}

/// CIrisGhost::Render 1DA350: a `sides`-gon from pi/2 plus the roll, then a
/// soft edge out to alpha zero.
fn iris(
    pen: &mut Pen<'_>,
    at: Placement,
    alpha: f32,
    colour: u32,
    sides: i32,
    radius: f32,
    soft: f32,
) -> io::Result<()> {
    let outer = mul(at.scale, add(soft, radius));
    if at.culled(outer) {
        return Ok(());
    }
    let inner = mul(radius, at.scale);
    let a = at.alpha(alpha);
    let n = sides.wrapping_add(1);
    if n <= 0 {
        return Ok(());
    }
    // One vertex leaves no triangle, and its angle divides by zero.
    if n == 1 {
        return Ok(());
    }
    let directions = at.directions(add(f32::from_bits(HALF_PI), at.roll), n)?;
    let face = modulate(colour, at.colour);
    let mut fan = vec![at.centre(face | a)];
    fan.extend(directions.iter().map(|&d| at.at(d, inner, face | a)));
    pen.fan(&fan);
    let mut band = Vec::with_capacity(directions.len() * 2);
    for &d in &directions {
        band.push(at.at(d, inner, face | a));
        band.push(at.at(d, outer, face));
    }
    pen.strip(&band);
    Ok(())
}

/// CFlare::Render 1D97F0.
///
/// Each ray is the REGLIST loop `RGBAQ, XYZ3, RGBAQ, XYZ3, XYZ2, RGBAQ,
/// XYZ2`: centre and the ray's first side point queue without a kick, the
/// second side point draws the centre triangle and the tip the spike. The
/// tag's NLOOP is the streak count although every streak sends one loop per
/// ray (GetPrimSize 1DCA80 sizes for all of them), so with more than one ray
/// the GS takes only the first `streaks` loops and parses the rest as tags.
/// Those loops are dropped here rather than guessed at.
fn streaks(
    pen: &mut Pen<'_>,
    at: Placement,
    alpha: f32,
    shape: &FlareShape,
    layout: &FlareLayout,
) -> io::Result<()> {
    let size = mul(at.scale, add(0.5, mul(0.5, at.intensity)));
    if at.culled(mul(layout.extent, size)) {
        return Ok(());
    }
    let a = at.alpha(alpha);
    let centre = at.centre(modulate(shape.centre, at.colour) | a);
    let edge = modulate(shape.edge, at.colour) | a;
    let tip = modulate(shape.edge, at.colour);
    let half_step = mul(0.5, shape.step);
    let rays = usize::try_from(shape.rays.max(0)).unwrap_or(0);
    let loops = usize::try_from(shape.streaks.max(0)).unwrap_or(0);
    let mut sent = 0usize;
    'streaks: for streak in &layout.streaks {
        let mut angle = add(at.roll, streak.angle);
        let mut width = mul(size, streak.widths[0]);
        let [cosine, sine] = sincos(angle)?;
        let mut side = [mul(cosine, at.xs), mul(sine, at.ys)];
        angle = add(angle, half_step);
        for ray in 0..rays {
            if sent == loops {
                break 'streaks;
            }
            sent += 1;
            let first = FlareVertex {
                x: coordinate(add(at.x, mul(side[0], width))),
                y: coordinate(add(at.y, mul(side[1], width))),
                rgba: edge,
            };
            let [cosine, sine] = sincos(angle)?;
            let point = [mul(cosine, at.xs), mul(sine, at.ys)];
            angle = add(angle, half_step);
            let [cosine, sine] = sincos(angle)?;
            let next = [mul(cosine, at.xs), mul(sine, at.ys)];
            angle = add(angle, half_step);
            width = mul(size, streak.widths[ray]);
            let second = FlareVertex {
                x: coordinate(add(at.x, mul(next[0], width))),
                y: coordinate(add(at.y, mul(next[1], width))),
                rgba: edge,
            };
            let length = mul(size, streak.lengths[ray]);
            let end = FlareVertex {
                x: coordinate(add(at.x, mul(point[0], length))),
                y: coordinate(add(at.y, mul(point[1], length))),
                rgba: tip,
            };
            pen.triangles.push([centre, first, second]);
            pen.triangles.push([first, second, end]);
            side = next;
        }
    }
    Ok(())
}

/// One frame of PrepareForRendering for one lens flare.
///
/// `coverage` is the investigator's `+0x42C`, or `None` when the flare has
/// none (CreateTree always makes one; only a failed allocation leaves it out).
pub fn prepare(
    camera: &FlareCamera,
    light: FlareLight,
    flare: &LensFlarePresentation,
    coverage: Option<f32>,
) -> io::Result<FlareFrame> {
    // The elements scale with the retail window; the fade and the query
    // measure against the visible canvas (the same window outside Fit).
    let xs = div(sub(camera.window[2], camera.window[0]), 640.0);
    let ys = div(sub(camera.window[3], camera.window[1]), 448.0);
    let [x0, y0, x1, y1] = camera.canvas;
    let scale = mul(f32::from_bits(0x3b00_0000), camera.scale_278);
    let target =
        std::array::from_fn::<f32, 3, _>(|lane| add(camera.position[lane], camera.axis[lane]));
    let towards = normalize(std::array::from_fn(|lane| {
        sub(light.position[lane], camera.position[lane])
    }));
    let forward = normalize(camera.axis);
    let cosine = add(
        mul(forward[2], towards[2]),
        add(mul(towards[0], forward[0]), mul(towards[1], forward[1])),
    );
    let mut frame = FlareFrame::default();
    if cosine < 0.0 {
        return Ok(frame);
    }
    let mut intensity = mul(cosine, mul(light.intensity, cosine));
    intensity = mul(intensity, intensity);
    let [sx, sy, sz] = camera.project(light.position);
    let fade = f32::from_bits(EDGE_FADE);
    if sx < x0 {
        intensity = sub(intensity, mul(fade, sub(x0, sx)));
    }
    if sy < y0 {
        intensity = sub(intensity, mul(fade, sub(y0, sy)));
    }
    if !(sx <= x1) {
        intensity = sub(intensity, mul(fade, sub(sx, x1)));
    }
    if !(sy <= y1) {
        intensity = sub(intensity, mul(fade, sub(sy, y1)));
    }
    if let Some(coverage) = coverage {
        intensity = mul(intensity, coverage);
        frame.query = Some(CoverageQuery {
            x: sub(sx, x0) as i32,
            y: sub(sy, y0) as i32,
            z: unsigned_trunc(sz),
        });
    }
    if intensity <= 0.0 {
        return Ok(frame);
    }
    let mut pen = Pen {
        triangles: &mut frame.triangles,
    };
    if flare.definition.screen_wash {
        let mut wash = cosine;
        for _ in 0..4 {
            wash = mul(wash, wash);
        }
        wash = sub(wash, 0.5);
        if let Some(coverage) = coverage {
            wash = mul(wash, coverage);
        }
        if !(wash <= 0.0) {
            let alpha = (mul(128.0, wash.min(1.0)) as i32 as u32) << 24;
            screen_wash(&mut pen, camera.screen, light.colour | alpha);
        }
    }
    let at = Placement {
        x: 0.0,
        y: 0.0,
        colour: light.colour,
        scale,
        roll: camera.roll,
        intensity,
        xs,
        ys,
    };
    for (element, layout) in flare.definition.elements.iter().zip(flare.streaks.iter()) {
        let t = element.position;
        let point = std::array::from_fn(|lane| {
            add(
                light.position[lane],
                mul(sub(target[lane], light.position[lane]), t),
            )
        });
        let [px, py, _] = camera.project(point);
        let at = Placement { x: px, y: py, ..at };
        match (&element.shape, layout) {
            (
                Shape::Circle {
                    colours,
                    radius,
                    inner_width,
                    outer_width,
                },
                _,
            ) => circle(
                &mut pen,
                at,
                element.alpha,
                *colours,
                *radius,
                *inner_width,
                *outer_width,
            )?,
            (
                Shape::Ring {
                    colours,
                    hole,
                    widths,
                },
                _,
            ) => ring(&mut pen, at, element.alpha, *colours, *hole, *widths)?,
            (
                Shape::Iris {
                    colour,
                    sides,
                    radius,
                    soft,
                },
                _,
            ) => iris(&mut pen, at, element.alpha, *colour, *sides, *radius, *soft)?,
            (Shape::Flare(shape), Some(layout)) => {
                streaks(&mut pen, at, element.alpha, shape, layout)?
            }
            (Shape::Flare(_), None) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "lens flare streak element has no MakeFlare layout",
                ));
            }
        }
    }
    Ok(frame)
}

/// CVector::Normalize3 1EB6A0: `adda.s`/`madd.s` (x*x + y*y) + z*z, then
/// `rsqrt.s` 1EB6C8 (truncating root and divide) and `mul.s` each lane.
fn normalize(vector: [f32; 3]) -> [f32; 3] {
    let square = add(
        add(mul(vector[0], vector[0]), mul(vector[1], vector[1])),
        mul(vector[2], vector[2]),
    );
    let inverse = rsqrt_register(1.0, square);
    vector.map(|value| mul(value, inverse))
}

/// 1DC2C0..1DC4DC: `W/64` untextured sprites (PRIM 0x46), each 64 pixels
/// wide and the screen's height, centred on GS 2048. `screen` is
/// [`FlareCamera::screen`], the canvas under Fit to window.
fn screen_wash(pen: &mut Pen<'_>, screen: [i32; 2], rgba: u32) {
    let half = |value: i32| {
        if value >= 0 {
            value >> 1
        } else {
            (value + 1) >> 1
        }
    };
    let strips = if screen[0] >= 0 {
        screen[0] >> 6
    } else {
        (screen[0] + 63) >> 6
    };
    let left = (0x800 - half(screen[0])) << 4;
    let top = (0x800 - half(screen[1])) << 4;
    let bottom = top + (screen[1] << 4);
    for strip in 0..strips {
        let x0 = (left + (strip << 10)) as u16;
        let x1 = (left + ((strip + 1) << 10)) as u16;
        let corner = |x: u16, y: i32| FlareVertex {
            x,
            y: y as u16,
            rgba,
        };
        pen.triangles
            .push([corner(x0, top), corner(x1, top), corner(x0, bottom)]);
        pen.triangles
            .push([corner(x1, top), corner(x1, bottom), corner(x0, bottom)]);
    }
}

/// CFlareCoverageInvestigator (0x440 bytes): a CTask whose Run 1D93F0
/// requests a 16x16 Z readback around the last query and counts what the
/// previous request returned.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoverageInvestigator {
    /// `+0x1C`, set by the constructor 1D97D0.
    first: bool,
    /// `+0x420..+0x428`, written by the owner's PrepareForRendering.
    pub query: CoverageQuery,
    /// `+0x42C`.
    pub coverage: f32,
}

impl Default for CoverageInvestigator {
    fn default() -> Self {
        Self {
            first: true,
            query: CoverageQuery::default(),
            coverage: 0.0,
        }
    }
}

impl CoverageInvestigator {
    /// The window SetDefStoreImage reads: `max(0, query - 8)`, 16 pixels
    /// square. There is no clamp at the right or bottom edge.
    #[must_use]
    pub fn window(&self) -> [i32; 2] {
        [(self.query.x - 8).max(0), (self.query.y - 8).max(0)]
    }

    /// Run: the first call only requests; later calls count `previous`, the
    /// Z values the last request returned, against the current query's Z.
    pub fn run(&mut self, previous: Option<&[u32]>) {
        if self.first {
            self.first = false;
            return;
        }
        if let Some(previous) = previous {
            let count = previous
                .iter()
                .take(256)
                .filter(|&&z| z < self.query.z)
                .count();
            self.coverage = mul(f32::from_bits(0x3b80_0000), count as i32 as f32);
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/lens_flare/tests.rs"]
mod tests;
