//! CParticleEngine's half of retail clip-out: the bounding sphere
//! ViewFrustumCulling (USA 1F3DA0) tests through vtable +0x58, the +0x6C
//! bit 0x10 it leaves, and the gates CParticleEngine::Run and
//! CParticleEmitter::Run apply to an engine CreateParticles armed.
//!
//! - CreateTree (23C250..23C2C4) stores the engine's +0x6C without bit 0x10,
//!   so a new engine starts in view.
//! - Run (201028..2010F4) runs an armed engine (+0xAEB, SSFPARTICLE+0x6D)
//!   while its +0xABC clock lasts and freezes it once the clock is spent and
//!   the bit is set. +0xAE5 divides a culled engine's Runs during the clock;
//!   the constructor zeroes it (202D20) and only Clone copies it (2002F8), so
//!   no USA writer arms that skip.
//! - The emitters of a frozen engine keep their clock but neither accumulate
//!   nor emit (1FF178..1FF1E0).
//! - The sphere is the engine-local extent of the last processed step
//!   (2018A8..20194C) through the engine's world matrix (GetBoundingSphere
//!   2021D0), its radius unscaled.
//! - An engine whose `+0x6C` has 0x2 (FSS node `+0x1C` bit 0) passes the
//!   facing gate (1F4350..1F4504) before its sphere: facing away keeps bit
//!   0x10, and with 0x800 a facing engine takes SetAutoTransparent.
use super::{Matrix, Vector, parameters::EmitterParameters};
use lycoris_core::frustum::{FrustumPlanes, SphereFrustumClass};
use lycoris_formats::ssf::{OBJECT_FACING_FADE, OBJECT_FACING_USES_PARENT};
use std::io;

/// Constructor 202C60..202C84: +0xA5C, which Run restores while +0xAAC is
/// zero (201034..20104C).
pub const EMPTY_RADIUS: f32 = 10000.0;
/// Constructor 202CBC: +0xAA4, added to every half extent with the width.
pub const SPLAT_PADDING: f32 = 10.0;
/// Constructor 202CB8: +0xAA0 until AttachTexture (2026A0) replaces it.
pub const UNTEXTURED_RADIUS: f32 = 1.0;
/// CObjectManager+0x40B8, the facing fade's range: the constructor's 0.25
/// (1F5410/1F5438), which nothing else writes.
pub const FACING_FADE_RANGE: f32 = 0.25;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct EngineClipOut {
    /// +0x6C bit 0x10, as the last ViewFrustumCulling left it.
    pub culled: bool,
    /// +0xAEB, from SSFPARTICLE+0x6D (CreateParticles 2348DC..2348F0).
    pub freeze: bool,
    /// +0xABC, from SSFPARTICLE+0xA0 when armed (2348E8..2348F4).
    pub grace: f32,
    /// +0xAE5, the culled Run divisor.
    pub skip_divisor: u8,
    /// +0xAE4, the divisor's phase.
    pub skip_phase: u8,
    /// +0xA50, engine-local.
    pub centre: [f32; 3],
    /// +0xA5C.
    pub radius: f32,
    /// +0xAAC: elements the last processed step walked.
    pub processed: u32,
    /// The pool's GetWidth (+0x28), SSFPARTICLE+0x20 (SetWidth 234494).
    pub width: f32,
    /// +0xAA0. `None` until the owning tree's FISP element is read back.
    pub texture_radius: Option<f32>,
    /// +0xAA8: the largest SSFPARTICLE+0xAC..+0xB4 lane (234938..234950).
    pub minimum_radius: f32,
    /// +0x208's GetMatrix (+0x90, in `matrix`'s column layout), held only
    /// for an engine whose facing gate reads it; see
    /// [`super::parameters::ClipOut::parent_world`].
    pub parent_world: Option<Matrix>,
    /// The rate the facing fade last handed SetAutoTransparent (vtable
    /// +0x54, 218F60): CRendererObject+0x570 w, with SetExtendTransparent(2)
    /// below 1.0 and (0) at 1.0. `None` until the first call.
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
            width: 0.0,
            texture_radius: None,
            // Constructor 202D24; CreateParticles always replaces it.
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
            // max.s(+0xB4, max.s(+0xAC, +0xB0)).
            minimum_radius: extent[2].max(extent[0].max(extent[1])),
            parent_world: parameters.clip_out.parent_world,
            ..Self::default()
        }
    }

    /// CParticleEmitter::Run 1FF178..1FF1E0: whether an emitter on this
    /// engine skips its rate draw, accumulation and emission this Run.
    #[must_use]
    pub fn holds_emission(&self) -> bool {
        self.freeze
            && (self.grace == 0.0 || (self.skip_divisor != 0 && self.skip_phase != 0))
            && self.culled
    }

    /// CParticleEngine::Run 201028..2010F4, after the zero-time return: the
    /// empty sphere, then whether the engine runs. `elapsed` is gfDt before
    /// the +0xAC0 speed rate.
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

    /// Run 201578 and 2018A8..20194C: the step's extent becomes the sphere.
    /// Every SSF particle object has its +4 bounds byte set
    /// (CreateParticleObject 232AE8...), so only an empty step keeps it.
    pub fn finish_run(&mut self, bounds: &Bounds) {
        self.processed = bounds.count;
        if bounds.count == 0 {
            return;
        }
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

    /// GetBoundingSphere 2021D0: +0xA50 through the engine's +0x90 rows,
    /// whose columns `matrix` (the +0x150 layout) holds. Z sums z, y, x.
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

    /// VU0 slot 16C on the world sphere; `Outside` keeps bit 0x10.
    pub fn classify(
        &self,
        matrix: &Matrix,
        planes: &FrustumPlanes,
    ) -> io::Result<SphereFrustumClass> {
        planes.classify_sphere(self.world_centre(matrix), self.radius)
    }

    /// ViewFrustumCulling 1F4350..1F4504 for an engine whose `flags`
    /// (+0x6C) carry the facing gate (0x2). The tested matrix is the +0x208
    /// parent's with 0x4000 when the engine has one (1F4368..1F4384), else
    /// its own +0x90 (`matrix`). `Some(false)`: it faces away and keeps bit
    /// 0x10 without a sphere test (1F4440..1F4460). `Some(true)`: the sphere
    /// test follows, after SetAutoTransparent(rate, 2.0) with 0x800
    /// (1F4468..1F44F4). `None`: the arithmetic is not finite.
    pub fn facing(&mut self, flags: u16, matrix: &Matrix, view: &Matrix) -> Option<bool> {
        let tested = match self.parent_world.as_ref() {
            Some(parent) if flags & OBJECT_FACING_USES_PARENT != 0 => parent,
            _ => matrix,
        };
        let coefficient = facing_coefficient(view, &rows(tested))?;
        // c.le.s at 1F4440: only a coefficient above zero faces away.
        if coefficient > 0.0 {
            return Some(false);
        }
        if flags & OBJECT_FACING_FADE != 0 {
            let distance = -coefficient;
            // 1F4478..1F4488: f12 is never NaN here, so c.le.s is a min.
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

/// The +0x90 rows `matrix` (the +0x150 layout) holds as columns.
fn rows(matrix: &Matrix) -> Matrix {
    std::array::from_fn(|row| std::array::from_fn(|column| matrix[column][row]))
}

/// VU0 slot 1A (1F4410) as `lycoris_assets::camera::facing_coefficient`
/// transcribes it: the cosine between the object's origin and its local +Z,
/// both in view space. Copied for the same reason as [`facing_view`].
fn facing_coefficient(view: &Matrix, world: &Matrix) -> Option<f32> {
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

/// The vf26/vf27 extent the Procedures accumulate (e.g. 262674..26267C):
/// each moved head before its death test, and its stream vertices.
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
