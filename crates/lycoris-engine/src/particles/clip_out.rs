//! The particle engine's half of clip-out: the bounding sphere the view
//! frustum test checks, the culled bit it leaves, and the gates the engine
//! and emitter runs apply to an armed engine (emitter payload +0x6D).
//!
//! A new engine starts in view. An armed engine runs while its grace clock
//! lasts and freezes once the clock is spent and it is culled; a frozen
//! engine's emitters keep their clock but neither accumulate nor emit. The
//! sphere is the engine-local extent of the last processed step through the
//! engine's world matrix, its radius unscaled. An engine whose flags have
//! 0x2 (FSS node `+0x1C` bit 0) passes the facing gate before its sphere:
//! facing away keeps it culled, and with 0x800 a facing engine fades by
//! automatic transparency.
use super::{Matrix, Vector, parameters::EmitterParameters};
use lycoris_core::frustum::{FrustumPlanes, SphereFrustumClass};
use lycoris_formats::ssf::{OBJECT_FACING_FADE, OBJECT_FACING_USES_PARENT};
use std::io;

/// A new engine's sphere radius, restored by a run that processed no element.
pub const EMPTY_RADIUS: f32 = 10000.0;
/// Padding added to every half extent with the width.
pub const SPLAT_PADDING: f32 = 10.0;
/// The texture radius until a texture is attached.
pub const UNTEXTURED_RADIUS: f32 = 1.0;
/// The facing fade's range, a constant 0.25.
pub const FACING_FADE_RANGE: f32 = 0.25;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct EngineClipOut {
    /// The culled bit, as the last frustum test left it.
    pub culled: bool,
    /// The freeze arm, from emitter payload +0x6D.
    pub freeze: bool,
    /// The grace clock, from emitter payload +0xA0 when armed.
    pub grace: f32,
    /// The culled run divisor: zero for a new engine and copied only by a
    /// clone, so nothing arms that skip.
    pub skip_divisor: u8,
    /// The divisor's phase.
    pub skip_phase: u8,
    /// The sphere centre, engine-local.
    pub centre: [f32; 3],
    /// The sphere radius.
    pub radius: f32,
    /// Elements the last processed step walked.
    pub processed: u32,
    /// Unpadded local bounds, retained when the pool is held.
    pub local_bounds: Option<[[f32; 3]; 2]>,
    /// The pool's width, from emitter payload +0x20.
    pub width: f32,
    /// The texture radius. `None` until the owning tree's FISP element is
    /// read back.
    pub texture_radius: Option<f32>,
    /// The largest emitter payload +0xAC..+0xB4 lane.
    pub minimum_radius: f32,
    /// The parent object's world matrix (in `matrix`'s column layout), held
    /// only for an engine whose facing gate reads it; see
    /// [`super::parameters::ClipOut::parent_world`].
    pub parent_world: Option<Matrix>,
    /// The rate the facing fade last set as automatic transparency: the
    /// colour's w, with extended transparency 2 below 1.0 and 0 at 1.0.
    /// `None` until the first call.
    pub auto_transparent: Option<f32>,
}

impl Default for EngineClipOut {
    fn default() -> Self {
        Self {
            culled: false,
            freeze: false,
            grace: 0.0,
            skip_divisor: 0,
            skip_phase: 0,
            centre: [0.0; 3],
            radius: EMPTY_RADIUS,
            processed: 0,
            local_bounds: None,
            width: 0.0,
            texture_radius: None,
            // The creation default; particle creation always replaces it.
            minimum_radius: 10.0,
            parent_world: None,
            auto_transparent: None,
        }
    }
}

impl EngineClipOut {
    #[must_use]
    pub fn new(parameters: &EmitterParameters) -> Self {
        let extent = parameters.extent;
        let freeze = parameters.clip_out.freeze;
        Self {
            freeze,
            grace: if freeze {
                parameters.clip_out.grace
            } else {
                0.0
            },
            width: parameters.width,
            // max(lane 2, max(lane 0, lane 1)), single-precision.
            minimum_radius: extent[2].max(extent[0].max(extent[1])),
            parent_world: parameters.clip_out.parent_world,
            ..Self::default()
        }
    }

    /// Whether an emitter on this engine skips its rate draw, accumulation
    /// and emission this run.
    #[must_use]
    pub fn holds_emission(&self) -> bool {
        self.freeze
            && (self.grace == 0.0 || (self.skip_divisor != 0 && self.skip_phase != 0))
            && self.culled
    }

    /// The start of an engine run, after the zero-time return: the empty
    /// sphere, then whether the engine runs. `elapsed` is the frame time
    /// before the engine's speed rate.
    pub fn admits_run(&mut self, elapsed: f32) -> bool {
        if self.processed == 0 {
            self.centre = [0.0; 3];
            self.radius = EMPTY_RADIUS;
        }
        let held = self.freeze && self.culled;
        // c.le.s: a NaN clock takes the counting arm.
        if self.grace <= 0.0 {
            self.grace = 0.0;
            return !held;
        }
        if held && self.skip_divisor != 0 {
            self.skip_phase =
                ((u32::from(self.skip_phase) + 1) % u32::from(self.skip_divisor)) as u8;
            if self.skip_phase != 0 {
                return false;
            }
        }
        self.grace -= elapsed;
        true
    }

    /// The step's extent becomes the sphere. Every SSF particle object has
    /// its bounds byte set, so only an empty step keeps the old one.
    pub fn finish_run(&mut self, bounds: &Bounds) {
        self.processed = bounds.count;
        if bounds.count == 0 {
            return;
        }
        self.local_bounds = Some([bounds.minimum, bounds.maximum]);
        let centre: [f32; 3] =
            std::array::from_fn(|axis| (bounds.minimum[axis] + bounds.maximum[axis]) * 0.5);
        let pad = SPLAT_PADDING + self.width;
        let half: [f32; 3] =
            std::array::from_fn(|axis| (bounds.maximum[axis] - centre[axis]) + pad);
        let squared = (half[0] * half[0] + half[1] * half[1]) + half[2] * half[2];
        let mut radius = squared.sqrt() + self.texture_radius.unwrap_or(UNTEXTURED_RADIUS);
        if radius < self.minimum_radius {
            radius = self.minimum_radius;
        }
        self.centre = centre;
        self.radius = radius;
    }

    /// The bounding sphere: the centre through the engine's world rows, whose
    /// columns `matrix` holds. Z sums z, y, x.
    #[must_use]
    pub fn world_centre(&self, matrix: &Matrix) -> [f32; 3] {
        let c = self.centre;
        let m = |row: usize, column: usize| matrix[column][row];
        [
            ((m(0, 0) * c[0] + m(0, 1) * c[1]) + m(0, 2) * c[2]) + m(0, 3),
            ((m(1, 0) * c[0] + m(1, 1) * c[1]) + m(1, 2) * c[2]) + m(1, 3),
            ((m(2, 2) * c[2] + m(2, 1) * c[1]) + m(2, 0) * c[0]) + m(2, 3),
        ]
    }

    /// Classify the world-space sphere. `Outside` keeps bit 0x10 set.
    pub fn classify(
        &self,
        matrix: &Matrix,
        planes: &FrustumPlanes,
    ) -> io::Result<SphereFrustumClass> {
        let class = planes.classify_sphere(self.world_centre(matrix), self.radius)?;
        if class == SphereFrustumClass::NeedsClipping
            && self.processed != 0
            && let Some([low, high]) = self.local_bounds
            && planes.excludes_box(&rows(matrix), low, high)
        {
            return Ok(SphereFrustumClass::Outside);
        }
        Ok(class)
    }

    /// The frustum test's facing gate, for an engine whose `flags` carry it
    /// (0x2). The tested matrix is the parent's with 0x4000 when the engine
    /// has one, else its own (`matrix`). `Some(false)`: it faces away and
    /// stays culled without a sphere test. `Some(true)`: the sphere test
    /// follows, after automatic transparency (rate, 2.0) with 0x800. `None`:
    /// the arithmetic is not finite.
    pub fn facing(&mut self, flags: u16, matrix: &Matrix, view: &Matrix) -> Option<bool> {
        let tested = match self.parent_world.as_ref() {
            Some(parent) if flags & OBJECT_FACING_USES_PARENT != 0 => parent,
            _ => matrix,
        };
        let coefficient = facing_coefficient(view, &rows(tested))?;
        // Only a coefficient above zero faces away.
        if coefficient > 0.0 {
            return Some(false);
        }
        if flags & OBJECT_FACING_FADE != 0 {
            let distance = -coefficient;
            // The distance is never NaN here, so the compare is a min.
            let rate = if distance < FACING_FADE_RANGE {
                (distance * (1.0 / FACING_FADE_RANGE)).min(1.0)
            } else {
                1.0
            };
            self.auto_transparent = Some(rate);
        }
        Some(true)
    }
}

/// The world-to-view matrix the facing gate reads: the camera world's rigid
/// inverse, as the renderer's `PreparedFrustumCamera::inverse_view`
/// (`lycoris_assets::skin::inverse_rotate_matrix`). Copied, as the engine
/// cannot depend on lycoris-assets; it belongs in `lycoris_core::frustum`.
#[must_use]
pub fn facing_view(camera_world: &Matrix) -> Matrix {
    let mut result = [[0.0; 4]; 4];
    for (row, output) in result.iter_mut().take(3).enumerate() {
        for (column, value) in output.iter_mut().take(3).enumerate() {
            *value = camera_world[column][row];
        }
        let mut translation = camera_world[0][row] * camera_world[0][3];
        translation += camera_world[1][row] * camera_world[1][3];
        translation += camera_world[2][row] * camera_world[2][3];
        output[3] = -translation;
    }
    result[3][3] = 1.0;
    result
}

/// The world rows that `matrix` holds as columns.
fn rows(matrix: &Matrix) -> Matrix {
    std::array::from_fn(|row| std::array::from_fn(|column| matrix[column][row]))
}

/// The facing coefficient as `lycoris_assets::camera::facing_coefficient`
/// computes it: the cosine between the object's origin and its local +Z,
/// both in view space. Copied for the same reason as [`facing_view`].
pub(crate) fn facing_coefficient(view: &Matrix, world: &Matrix) -> Option<f32> {
    if !view
        .iter()
        .flatten()
        .chain(world.iter().flatten())
        .all(|value| value.is_finite())
    {
        return None;
    }
    let position: [f32; 3] = std::array::from_fn(|r| {
        let row = view[r];
        ((row[0] * world[0][3] + row[1] * world[1][3]) + row[2] * world[2][3]) + row[3]
    });
    let normal: [f32; 3] = std::array::from_fn(|r| {
        let row = view[r];
        (row[0] * world[0][2] + row[1] * world[1][2]) + row[2] * world[2][2]
    });
    let squared = |v: [f32; 3]| (v[0] * v[0] + v[1] * v[1]) + v[2] * v[2];
    let p2 = squared(position);
    let n2 = squared(normal);
    if !p2.is_finite() || !n2.is_finite() || p2 <= 0.0 || n2 <= 0.0 {
        return None;
    }
    let ip = 1.0 / p2.sqrt();
    let inn = 1.0 / n2.sqrt();
    // VU normalizes position first, then multiplies direction and its inverse
    // length into the component products before the final ordered sum.
    let terms: [f32; 3] = std::array::from_fn(|i| (normal[i] * (position[i] * ip)) * inn);
    let result = (terms[0] + terms[1]) + terms[2];
    result.is_finite().then_some(result)
}

/// The extent the particle procedures accumulate: each moved head before its
/// death test, and its stream vertices.
#[derive(Debug, Clone, Copy)]
pub struct Bounds {
    pub minimum: [f32; 3],
    pub maximum: [f32; 3],
    pub count: u32,
}

impl Bounds {
    pub const EMPTY: Self = Self {
        minimum: [f32::INFINITY; 3],
        maximum: [f32::NEG_INFINITY; 3],
        count: 0,
    };

    pub fn include_element(&mut self, position: Vector) {
        self.count = self.count.saturating_add(1);
        self.include_vertex(position);
    }

    pub fn include_vertex(&mut self, position: Vector) {
        for axis in 0..3 {
            self.minimum[axis] = self.minimum[axis].min(position[axis]);
            self.maximum[axis] = self.maximum[axis].max(position[axis]);
        }
    }
}
