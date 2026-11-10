//! CAutoFocus (autofocus.cpp): the depth of field focus that follows the
//! nearest surface near the centre of the picture.
//!
//! Retail (USA): the constructor 1B3B00, SetFocusPointNumber 1B3860 and Run
//! 1B3270, created and switched by CCameraManager::Run 1B5B00. Run reads 8 x 8
//! blocks of the GS Z buffer back (CStoreImageObject::SetDefStoreImage
//! 269620), takes the largest Z and turns it into a distance through the
//! inverse ScreenMatrix. The port keeps that state machine and replaces only
//! the source of the Z: the same pixels of the game camera's own projection
//! cast against the meshes retail has drawn by then ([`depth`]): the attached
//! maps' mesh nodes and the drawn characters' posed meshes.
//!
//! When the Z is read (USA): CRadiApp::MainLoop 2B5320 swaps (and queues the
//! clear) at 2B5358, paints the list the previous frame built at 2B5454
//! (CObjectManager::OnPaint 1F4DD0, where CheckVu1Painting 1F48E0 calls the
//! store's PrepareForRendering 2696C0 and OnPaint 2695B0), then runs the task
//! levels at 2B5474: the camera manager (8), the kicker's culling (0x0A),
//! CWaitDrawing (0x0D: MakePaintingList 26CC00, then the wait for the painting
//! 26CC30) and CAutoFocus (0x0E). So Run N's request is stored while frame N+1
//! paints and Run N+1 reads it: the Z of the scene as it stood at Run N, one
//! Run late. A pixel no Z-writing mesh covers holds the clear's 0, the far
//! plane, which Run turns into +0x2A8 at most 50000.
#![allow(clippy::neg_cmp_op_on_partial_ord)]

pub mod depth;
pub mod particles;

use crate::camera_runtime::{CameraFrame, r5900};
use depth::{BlockBounds, CarryState, DepthMesh, DepthSource, Surface};

/// The object's five point slots (`+0x20 + 16 * i`, `+0x590 + 4 * i`).
pub const MAX_POINTS: usize = 5;

/// The readback block's side in pixels (1B33AC..1B33B4).
pub const BLOCK_SIZE: i32 = 8;

/// The constructor's point offsets (1B3B54..1B3BC0): x 0, +160, -160, +80,
/// -80; y 0 for all five.
const POINT_X: [f32; MAX_POINTS] = [0.0, 160.0, -160.0, 80.0, -80.0];
const POINT_Y: [f32; MAX_POINTS] = [0.0; MAX_POINTS];

/// The constructor's `+0x7C` (1B3BDC) and `+0x84` (1B3BD4).
pub const INITIAL_DISTANCE: f32 = 1000.0;
pub const INITIAL_STEP: f32 = 10.0;

/// The CCamera constructor's `+0x3DB` (1B53E4) and `+0x3C8` (1B53EC), what
/// a lens no SetValue store reached stands for; SelectCamera keeps both.
pub const DEFAULT_POINTS_3DB: u8 = 3;
pub const DEFAULT_STEP_3C8: f32 = 10.0;

/// Run's clamp on the measured distance (1B3660..1B3698).
pub const DISTANCE_CEILING: f32 = 50_000.0;

/// Run's ceiling on the speed it accelerates (1B3748..1B375C).
pub const VELOCITY_CEILING: f32 = 5_000.0;

/// CDB+0x3C74 is 0x31 (PSMZ24): Run reads three bytes a pixel (1B3500).
pub const PSMZ24_MAX: u32 = 0x00ff_ffff;

/// The XYOFFSET centre the draw buffer sits on: buffer pixel 0 is screen
/// 2048 - CDB+0x3C6C / 2 (persistence's sprite origin, 2074BC..207510).
const SCREEN_ORIGIN: i32 = 2048;

/// The ScreenMatrix centre a lens without a +0x284/+0x288 store has.
const SCREEN_CENTRE: f32 = 2048.0;

/// What the readback query found: the largest PSMZ24 Z over the blocks (0,
/// the cleared value, where nothing is drawn), `None` when the port has no
/// camera frame to cast from.
pub type Readback = Option<u32>;

/// gpCameraManager+0x90's CAutoFocus.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AutoFocus {
    /// gpCameraManager+0x90 is nonzero: the object was created (1B5B30..
    /// 1B5B94). Nothing deletes it while the manager lives.
    pub exists: bool,
    /// `+0x14`.
    pub enabled: bool,
    /// `+0x70`, the point count; SetFocusPointNumber stores any int.
    pub points: i32,
    /// `+0x7C`, the focus distance Run writes to the camera's +0x244.
    pub current: f32,
    /// `+0x80`.
    pub velocity: f32,
    /// `+0x84`, the acceleration a Run adds or takes.
    pub step: f32,
    /// `+0x88`: the next measured Run snaps to its target.
    pub snap: bool,
    /// `+0x89`: the next Run requests and returns.
    pub skip: bool,
    /// The blocks the last request brought back (`+0x90 + 0x100 * i`). The
    /// constructor zeroes the buffers (1B3BE8..1B3C34).
    pub readback: Readback,
}

impl Default for AutoFocus {
    /// The manager without an object; [`AutoFocus::created`] is the
    /// constructor's state.
    fn default() -> Self {
        Self {
            exists: false,
            enabled: false,
            points: 1,
            current: INITIAL_DISTANCE,
            velocity: 0.0,
            step: INITIAL_STEP,
            snap: true,
            skip: true,
            readback: Some(0),
        }
    }
}

/// What CCameraManager::Run reads off the active camera for the object.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ManagerInputs {
    /// Camera +0x3E0, the depth of field switch.
    pub dof_3e0: bool,
    /// Camera +0x3DF.
    pub byte_3df: u8,
    /// Camera +0x3DB, read with `lbu` (1B5DF4, 1B6058).
    pub points_3db: u8,
    /// Camera +0x3C8 (1B5E08, 1B6070).
    pub step_3c8: f32,
}

impl AutoFocus {
    /// CCameraManager::Run 1B5B54..1B5B90: `new` of 0x5B0 bytes, the
    /// constructor with a null CDB (1B5B64) and this manager, then `+0x14 = 0`
    /// (1B5B7C) before it joins gpSystemTaskManager.
    #[must_use]
    pub fn created() -> Self {
        Self {
            exists: true,
            ..Self::default()
        }
    }

    /// SetFocusPointNumber 1B3860: only a different count frees the store
    /// objects, builds `count` new ones and sets `+0x89` (1B3958). True when
    /// the count passes the object's five slots: retail's loop (1B38E8..
    /// 1B3950) then writes store pointers past the 0x5B0-byte object.
    pub fn set_focus_point_number(&mut self, count: i32) -> bool {
        if self.points == count {
            return false;
        }
        self.points = count;
        self.skip = true;
        count > MAX_POINTS as i32
    }

    /// CCameraManager::Run's part for the object on gpCameraManager. True
    /// when a point count past the five slots was stored.
    pub fn manage(&mut self, inputs: ManagerInputs) -> bool {
        // 1B5B30..1B5B94: the active camera's +0x3DF creates the object once,
        // whatever +0x3E0 says.
        if !self.exists && inputs.byte_3df != 0 {
            *self = Self::created();
        }
        // 1B5E34..1B5E38: nothing below runs without +0x3E0, so a running
        // object keeps running. The +0x99 arm (1B5BBC, 1B5DC4..1B5E24) is
        // unreachable: EnableDOF is only called with enable 0.
        if !inputs.dof_3e0 || !self.exists {
            return false;
        }
        if inputs.byte_3df == 0 {
            // 1B6088..1B6090.
            self.enabled = false;
            return false;
        }
        // 1B604C..1B6080: +0x74 = the manager's CDB, SetFocusPointNumber(
        // +0x3DB), +0x84 = +0x3C8, +0x14 = 1. The bound CDB is not kept: the
        // only path that enables the object binds it too.
        let overflow = self.set_focus_point_number(i32::from(inputs.points_3db));
        self.step = inputs.step_3c8;
        self.enabled = true;
        overflow
    }

    /// CAutoFocus::Run 1B3270. `request` answers this Run's blocks for the
    /// point count; they come back for a later Run. `terms` are the active
    /// camera's ScreenMatrix depth terms, `sync` the frames this Run spans
    /// (`60 * gfDt`). The distance to store at camera +0x244 (with +0x3DE
    /// cleared) when the Run writes.
    pub fn run(
        &mut self,
        request: impl FnOnce(i32) -> Readback,
        terms: Option<(f32, f32)>,
        sync: f32,
    ) -> Option<f32> {
        use r5900::{add, div, mul, sub};
        // 1B3288..1B3298.
        if !self.enabled {
            return None;
        }
        // 1B32A0..1B33C8: SetDefStoreImage queues each point's block. The
        // transfer runs with a later frame's GS work, so the buffers read
        // below hold what an earlier request brought back.
        let readback = self.readback;
        self.readback = request(self.points);
        // 1B33D0..1B33E0.
        if self.skip {
            self.skip = false;
            return None;
        }
        // 1B33E8..1B33F0: the active camera; its ScreenMatrix (1B33F8..
        // 1B341C). A frame the port could not make has none.
        let terms = terms?;
        // Port: with no camera frame the query cast no ray, so the Z retail
        // read is not known. Writing nothing keeps the stored focus distance.
        let zmax = readback?;
        // 1B35F8..1B3698: the inverse ScreenMatrix's z, at most 50000 and at
        // least 0 (`c.le.s` then `c.lt.s`).
        let mut target = distance_from_depth(terms, zmax);
        if !(target <= DISTANCE_CEILING) {
            target = DISTANCE_CEILING;
        }
        if target < 0.0 {
            target = 0.0;
        }
        if self.snap {
            // 1B36A0..1B36D4.
            self.snap = false;
            self.current = target;
            self.velocity = 0.0;
            return Some(self.current);
        }
        // 1B36D8..1B3794.
        let (current, velocity) = (self.current, self.velocity);
        let speed = velocity.abs();
        if sub(current, target).abs() < mul(2.0, speed) {
            // Closing faster than the gap allows: `c.le.s |v|, v` (1B3708)
            // leaves for v >= 0, so only a negative velocity is braked
            // (1B3738); the `v -= a` arm (1B3728) is unreachable.
            if !(speed <= velocity) {
                self.velocity = add(velocity, self.step);
            }
        } else if speed < VELOCITY_CEILING {
            if !(current <= target) {
                self.velocity = sub(velocity, self.step);
            } else if current < target {
                self.velocity = add(velocity, self.step);
            }
        }
        // 1B3798..1B382C: c += 60 * (v * gfDt), stopping on the target.
        let dt = div(sync, 60.0);
        let moved = add(current, mul(60.0, mul(self.velocity, dt)));
        self.current = moved;
        let arrived = if current <= target {
            !(moved < target)
        } else {
            moved <= target
        };
        if arrived {
            self.current = target;
            self.velocity = 0.0;
        }
        // 1B3830..1B3838: camera +0x3DE = 0, +0x244 = +0x7C.
        Some(self.current)
    }
}

/// CMatrix::ScreenMatrix 1EBE00's depth row, in MakeCameraMatrix's operands
/// (1B5050..1B5088): `(a, b)` with screen `Z = a + b / z`. `near` is +0x298,
/// `far` +0x2A8, the depths +0x3CC (far) and +0x3D0 (near) through
/// `cvt.s.w`. `None` when `far == near`, a `div.s` by zero.
#[must_use]
pub fn screen_depth_terms(
    near: f32,
    far: f32,
    depth_far: f32,
    depth_near: f32,
) -> Option<(f32, f32)> {
    use r5900::{div, mul, sub};
    // 1EBE68..1EBE90: (zf*far - zn*near) / (far - near) at +0x28 and
    // far*near*(zn - zf) / (far - near) at +0x2C. The `mula`/`msub` pair is
    // taken as a product and a subtract.
    let span = sub(far, near);
    if span == 0.0 {
        return None;
    }
    let a = div(sub(mul(depth_far, far), mul(depth_near, near)), span);
    let b = div(mul(mul(far, near), sub(depth_near, depth_far)), span);
    Some((a, b))
}

/// The PSMZ24 Z a surface at view depth `distance` leaves: the ScreenMatrix
/// depth `a + b / z`, as an integer of the format.
#[must_use]
pub fn gs_depth(terms: (f32, f32), distance: f32) -> u32 {
    let (a, b) = terms;
    // The VU1/GS side of the depth, not an EE `div.s`: kept truncating.
    let z = r5900::add(a, r5900::div_truncated(b, distance));
    r5900::cvt_w_s(z).clamp(0, PSMZ24_MAX as i32) as u32
}

/// Run 1B35F8..1B365C: the largest Z through the inverse ScreenMatrix, the z
/// lane of `(0, 0, Z, 1)` after the divide, which is `b / (Z - a)`.
#[must_use]
pub fn distance_from_depth(terms: (f32, f32), zmax: u32) -> f32 {
    let (a, b) = terms;
    // 1B35FC..1B362C: an unsigned word to float.
    let z = if (zmax as i32) >= 0 {
        r5900::cvt_s_w(zmax as i32)
    } else {
        let half = r5900::cvt_s_w(((zmax >> 1) | (zmax & 1)) as i32);
        r5900::add(half, half)
    };
    let denominator = r5900::sub(z, a);
    if denominator == 0.0 {
        // A divide by zero gives +/-MAX by the sign product.
        return if b.is_sign_negative() == denominator.is_sign_negative() {
            f32::MAX
        } else {
            -f32::MAX
        };
    }
    // The divide is the VU0 micro's (vcallms 0 at 1B364C), which keeps the
    // truncating model; it is not an EE `div.s`.
    r5900::div_truncated(b, denominator)
}

/// The game camera's projection, as the frame publishes it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenProjection {
    pub eye: [f32; 3],
    /// The camera world's x (right), y (down) and z (forward) columns.
    pub axes: [[f32; 3]; 3],
    /// The ScreenMatrix centre: +0x284/+0x288 less +0x3F0/+0x3F4 (1B5084).
    pub centre: [f32; 2],
    /// +0x278 and +0x278 * +0x27C.
    pub scale: [f32; 2],
    /// +0x298 and +0x2A8.
    pub near: f32,
    pub far: f32,
    /// [`screen_depth_terms`] of this camera.
    pub terms: (f32, f32),
}

impl ScreenProjection {
    #[must_use]
    pub fn from_frame(frame: &CameraFrame) -> Option<Self> {
        let depth = |word: Option<u32>, default: f32| {
            word.map_or(default, |word| r5900::cvt_s_w(word as i32))
        };
        let far = frame.viewport_2a0[2];
        let terms = screen_depth_terms(
            frame.near_z,
            far,
            depth(frame.depth_3cc, crate::depth_of_field::Z_AT_FAR_3CC),
            depth(frame.depth_3d0, crate::depth_of_field::Z_AT_NEAR_3D0),
        )?;
        let column =
            |lane: usize| -> [f32; 3] { std::array::from_fn(|row| frame.world[row][lane]) };
        let usable = frame.scale_x.is_finite()
            && frame.scale_x != 0.0
            && frame.scale_y.is_finite()
            && frame.scale_y != 0.0
            && frame.near_z > 0.0
            && far > frame.near_z;
        if !usable {
            return None;
        }
        Some(Self {
            eye: frame.eye,
            axes: [column(0), column(1), column(2)],
            centre: [
                r5900::sub(frame.centre_284.unwrap_or(SCREEN_CENTRE), frame.shake_3f0),
                r5900::sub(frame.centre_288.unwrap_or(SCREEN_CENTRE), frame.shake_3f4),
            ],
            scale: [frame.scale_x, frame.scale_y],
            near: frame.near_z,
            far,
            terms,
        })
    }

    /// The world direction through draw-buffer pixel `pixel` of a `draw`
    /// buffer, scaled so its parameter is the view depth.
    #[must_use]
    pub fn pixel_direction(&self, draw: [i32; 2], pixel: [i32; 2]) -> [f32; 3] {
        let lane = |axis: usize| {
            let screen = r5900::cvt_s_w(SCREEN_ORIGIN - draw[axis] / 2 + pixel[axis]);
            r5900::div(r5900::sub(screen, self.centre[axis]), self.scale[axis])
        };
        let (u, v) = (lane(0), lane(1));
        let [right, down, forward] = self.axes;
        std::array::from_fn(|row| u * right[row] + v * down[row] + forward[row])
    }

    /// Whether `_$ncnlnf_loop` (DEBUG 39AB40..39ABA0, the cross of the two
    /// latest screen edges and `fmand` of the z sign flag) keeps the
    /// triangle: after the strip-parity normalisation the drawn face turns
    /// counter-clockwise on the y-down screen. The screen area's sign is the
    /// projection scales' times the camera basis' times `(a - eye) . n` for
    /// a triangle in front of the eye.
    #[must_use]
    pub fn front_facing(&self, triangle: &[[f32; 3]; 3]) -> bool {
        use depth::{cross, dot, sub};
        let [right, down, forward] = self.axes;
        let basis = dot(cross(right, down), forward);
        let [a, b, c] = *triangle;
        let volume = dot(sub(a, self.eye), cross(sub(b, a), sub(c, a)));
        self.scale[0] * self.scale[1] * basis * volume < 0.0
    }

    /// The bounds of the block whose first pixel is `origin`: its corner
    /// sample rays and the near plane.
    #[must_use]
    pub fn block_bounds(&self, draw: [i32; 2], origin: [i32; 2]) -> BlockBounds {
        let last = BLOCK_SIZE - 1;
        let corner =
            |dx: i32, dy: i32| self.pixel_direction(draw, [origin[0] + dx, origin[1] + dy]);
        BlockBounds::new(
            self.eye,
            [
                corner(0, 0),
                corner(last, 0),
                corner(last, last),
                corner(0, last),
            ],
            self.axes[2],
            self.near,
        )
    }
}

/// The blocks a Run of `points` requests: at most the object's five slots,
/// none for a count of 0 or less.
fn block_count(points: i32) -> usize {
    if points <= 0 {
        return 0;
    }
    usize::try_from(points).map_or(MAX_POINTS, |points| points.min(MAX_POINTS))
}

/// Run 1B32C4..1B3378: block `block`'s first pixel,
/// `cvt.w.s((float)(W / 2) + offset - 4.0)` with the C divide.
fn block_origin(draw: [i32; 2], block: usize) -> [i32; 2] {
    let origin = |axis: usize, offset: f32| {
        let half = r5900::cvt_s_w(draw[axis] / 2);
        r5900::cvt_w_s(r5900::sub(r5900::add(half, offset), 4.0))
    };
    [origin(0, POINT_X[block]), origin(1, POINT_Y[block])]
}

/// The bounds of every block a Run of `points` requests, for culling the
/// meshes before their triangles are tested.
#[must_use]
pub fn focus_blocks(
    projection: &ScreenProjection,
    draw: [i32; 2],
    points: i32,
) -> Vec<BlockBounds> {
    (0..block_count(points))
        .map(|block| projection.block_bounds(draw, block_origin(draw, block)))
        .collect()
}

/// The readback of `points` blocks: for each of the 64 pixels of the 8 x 8
/// squares Run requests (1B32C4..1B3378), the nearest Z-writing triangle
/// between the near and far planes as a PSMZ24 Z, and the unsigned largest
/// over all blocks (1B3500..1B3574). A pixel nothing covers holds the clear's
/// 0 (GsSetDefClear 1252A0); a count of 0 or less reads no block, also 0.
/// A single-sided triangle counts only from its front
/// ([`ScreenProjection::front_facing`]); a pixel that fails the alpha test
/// (ATST GREATER 0, AFAIL KEEP) writes no Z, so the ray goes on past it.
#[must_use]
pub fn request_depth(
    projection: &ScreenProjection,
    draw: [i32; 2],
    points: i32,
    surfaces: &[Surface],
) -> Readback {
    let mut largest = 0u32;
    for block in 0..block_count(points) {
        let [x0, y0] = block_origin(draw, block);
        let bounds = projection.block_bounds(draw, [x0, y0]);
        let triangles: Vec<(&Surface, depth::Face, &[[f32; 3]; 3])> = surfaces
            .iter()
            .flat_map(|surface| {
                surface
                    .triangles
                    .iter()
                    .enumerate()
                    .map(move |(index, triangle)| (surface, surface.face(index), triangle))
            })
            .filter(|(_, face, triangle)| {
                !bounds.triangle_outside(triangle)
                    && (!face.single_sided || projection.front_facing(triangle))
            })
            .collect();
        if triangles.is_empty() {
            continue;
        }
        for y in y0..y0 + BLOCK_SIZE {
            for x in x0..x0 + BLOCK_SIZE {
                let direction = projection.pixel_direction(draw, [x, y]);
                let nearest = triangles
                    .iter()
                    .filter_map(|(surface, face, triangle)| {
                        let (distance, u, v) = depth::ray_hit(projection.eye, direction, triangle)?;
                        if !(projection.near <= distance && distance <= projection.far) {
                            return None;
                        }
                        if let Some(alpha) = &face.alpha
                            && !alpha.passes(&surface.textures, u, v)
                        {
                            return None;
                        }
                        Some(distance)
                    })
                    .min_by(f32::total_cmp);
                if let Some(distance) = nearest {
                    largest = largest.max(gs_depth(projection.terms, distance));
                }
            }
        }
    }
    Some(largest)
}

/// The kicker's culling inputs for map objects this Run.
struct MapCulling {
    planes: lycoris_core::frustum::FrustumPlanes,
    camera: super::occlusion::OcclusionCamera,
    listed: Vec<super::occlusion::ListedOccluder>,
    nearest: f32,
}

impl MapCulling {
    /// ViewFrustumCulling 1F3DA0 (the authored FPS sphere through the
    /// object's world, as `cull_character_meshes` tests a character mesh),
    /// then OcclusionCulling 1F38B0 for a sphere the frustum kept. A sphere
    /// whose arithmetic fails is kept, as the clip-out walk keeps it.
    fn culled(&self, world: &crate::dynamics::Matrix, mesh: &DepthMesh) -> bool {
        use lycoris_core::frustum::SphereFrustumClass;
        let Ok((centre, radius)) =
            lycoris_core::frustum::world_sphere(world, mesh.authored_centre, mesh.authored_radius)
        else {
            return false;
        };
        match self.planes.classify_sphere(centre, radius) {
            Ok(SphereFrustumClass::Outside) => true,
            Ok(_) => {
                super::occlusion::hidden(&self.listed, self.nearest, &self.camera, centre, radius)
            }
            Err(_) => false,
        }
    }
}

/// +0x6C bit 0x40 from the slot's SetBgVisibility requests in order
/// (CSsfHandler2::SetVisibility 3128E0: a name prefix, `with_child`
/// reaching the subtree through SetVisibilityWithChild 312760), hidden when
/// the last value that reached the object is below 0.5.
fn map_node_hidden(
    visibility: &crate::background::BackgroundVisibility,
    slot: usize,
    mesh: &DepthMesh,
) -> bool {
    let mut value = None;
    for request in visibility.ops() {
        if usize::from(request.slot) != slot {
            continue;
        }
        if request.matches(&mesh.name)
            || (request.with_children && mesh.lineage.iter().any(|name| request.matches(name)))
        {
            value = Some(request.value);
        }
    }
    value.is_some_and(|value| value < 0.5)
}

/// The published CWaveModifier grids of the mesh's SPF source.
fn wave_heights<'a>(
    rows: &'a [crate::wave_modifier::WavePresentation],
    mesh: &DepthMesh,
) -> Vec<depth::WaveHeights<'a>> {
    rows.iter()
        .filter(|row| {
            row.kind == crate::wave_modifier::WaveKind::Height
                && row.mesh.tree_offset == mesh.tree_offset
                && row.mesh.node == mesh.source_local as usize
        })
        .filter_map(|row| Some((u32::try_from(row.modifier_node).ok()?, &row.field[..])))
        .collect()
}

/// CPolygonObject2::CalcColorRate 307DD0's +0x58C for a character mesh:
/// slot 0's +0x570 times slots 1 and 2 (+0x820, +0x830, the camera fade's
/// slot among them, SetProgrammableColorRate 307070) as the session
/// publishes them; a model without colour state keeps the auto-rate
/// transparency product. +0x560 is taken as the constructor's 1.
fn character_mesh_alpha(actor: &crate::actors::Actor, mesh: &DepthMesh) -> f32 {
    let rates = actor
        .auto_rate
        .named_rate(mesh.node)
        .unwrap_or(&actor.auto_rate);
    match actor.animation.colours.as_ref() {
        Some(colours) => {
            let slot_0 = colours
                .colour_value_for_node(mesh.node as usize)
                .map_or(1.0, |value| value[3]);
            slot_0 * rates.programmable_extra_rate()[3]
        }
        None => rates.transparency_product(),
    }
}

/// A node's posed world from a character's graph, or the character's root
/// when the provider answered no graph.
fn posed_world(
    skeleton: &mut Option<&mut crate::dynamics::Skeleton>,
    root: &crate::dynamics::Matrix,
    node: u32,
) -> Option<crate::dynamics::Matrix> {
    match skeleton {
        Some(skeleton) => {
            let node = usize::try_from(node).ok()?;
            (node < skeleton.nodes()).then(|| skeleton.render_world(node))
        }
        None => Some(*root),
    }
}

impl super::World {
    /// The Z-writing surfaces near the focus blocks, in the order the
    /// painting list draws them before the store: the attached maps' meshes,
    /// the drawn characters' meshes, then the particle engines. Only objects
    /// MakePaintingListSub puts in a list (`+0x6C & 0x59` clear, 1F18F4) and
    /// in a bucket before list 8 are painted. The VU state a record without
    /// its own block draws with is carried in that order.
    fn auto_focus_surfaces(
        &mut self,
        assets: &mut dyn super::EventAssets,
        projection: &ScreenProjection,
        blocks: &[BlockBounds],
    ) -> Vec<Surface> {
        let mut surfaces = Vec::new();
        if blocks.is_empty() {
            return surfaces;
        }
        let mut carry = CarryState::default();
        let culling = self.auto_focus_map_culling(assets);
        self.auto_focus_map_surfaces(assets, blocks, culling.as_ref(), &mut carry, &mut surfaces);
        self.auto_focus_actor_surfaces(assets, blocks, &mut carry, &mut surfaces);
        self.auto_focus_particle_surfaces(
            projection.axes[0],
            projection.axes[1],
            blocks,
            &mut surfaces,
        );
        surfaces
    }

    fn auto_focus_model(
        &mut self,
        assets: &mut dyn super::EventAssets,
        source: DepthSource,
    ) -> Option<std::sync::Arc<depth::DepthModel>> {
        match assets.depth_model(source) {
            Ok(model) => model,
            Err(error) => {
                self.note_once(
                    "session.camera.autofocus_depth_model_refused",
                    format!(
                        "the auto-focus depth query could not read {source:?}'s meshes ({error}); they are left out of the Z it reads"
                    ),
                    None,
                );
                None
            }
        }
    }

    /// The kicker's culling for map objects, which the port does not run
    /// for them otherwise: ViewFrustumCulling's planes (1F3DA0, the frame's
    /// MakeCameraMatrix planes as `clip_out_planes`) and OcclusionCulling's
    /// occluder list (1F38B0, MakeOccluderList 1F5930 over every attached
    /// tree's COccluder in slot order).
    fn auto_focus_map_culling(
        &mut self,
        assets: &mut dyn super::EventAssets,
    ) -> Option<MapCulling> {
        let planes = self.clip_out_planes()?;
        let frame = self.camera_system.frame?;
        let shift = self.map.root_position_before_animation();
        let maps: Vec<(usize, u32)> = self
            .map
            .slots
            .slots()
            .iter()
            .enumerate()
            .filter_map(|(slot, entry)| entry.resource.map(|resource| (slot, resource.map)))
            .collect();
        let mut occluders = Vec::new();
        for (slot, map) in maps {
            if let Ok(Some(package)) = assets.map_scene_package(map) {
                super::occlusion::tree_occluders(
                    &package,
                    shift.filter(|_| slot == 0),
                    &mut occluders,
                );
            }
        }
        let camera = super::occlusion::OcclusionCamera::new(
            &frame.world,
            frame.viewport_290,
            frame.viewport_2a0,
            frame.scale_x,
        );
        let (listed, nearest) = super::occlusion::make_occluder_list(&occluders, &camera);
        Some(MapCulling {
            planes,
            camera,
            listed,
            nearest,
        })
    }

    /// Every attached map tree's mesh nodes (AttachData_Main hands every slot
    /// to gpObjectManager, 2758F0). The displayed map's first tree takes the
    /// provider's animated node worlds, its background manager's alphas,
    /// visibilities and wave grids; any other tree its authored channels,
    /// with slot 0's background Root position on its Root.
    fn auto_focus_map_surfaces(
        &mut self,
        assets: &mut dyn super::EventAssets,
        blocks: &[BlockBounds],
        culling: Option<&MapCulling>,
        carry: &mut CarryState,
        out: &mut Vec<Surface>,
    ) {
        let shift = self.map.root_position_before_animation();
        let maps: Vec<(usize, u32)> = self
            .map
            .slots
            .slots()
            .iter()
            .enumerate()
            .filter_map(|(slot, entry)| entry.resource.map(|resource| (slot, resource.map)))
            .collect();
        for (slot, map) in maps {
            let Some(model) = self.auto_focus_model(assets, DepthSource::Map(map)) else {
                continue;
            };
            let displayed = self.map.displayed == Some(map);
            let animated = if displayed {
                // A copy of the pose state: the query must not move the map's
                // own retained channels.
                let mut scratch = self.map.background_pose.clone();
                let frame = self.map.animation.evaluated_frame();
                match self.map.background_phase() {
                    Ok(day) => assets
                        .background_node_worlds(
                            map,
                            frame,
                            day,
                            &self.map.object_animation.frames,
                            &mut scratch,
                        )
                        .ok()
                        .flatten(),
                    Err(_) => None,
                }
            } else {
                None
            };
            // The background manager's per-object records (CMapObjectDisp's
            // transparency and the visibility and wave modifiers) belong to
            // the displayed map's first tree.
            let display = &self.map.object_display;
            let managed = displayed && display.pack.as_ref().is_some_and(|pack| pack.map == map);
            let (alphas, rates, waves) = if managed {
                (
                    display.alphas(),
                    display.object_rates(),
                    display.wave_rows(),
                )
            } else {
                (Vec::new(), Vec::new(), Vec::new())
            };
            let shift = shift.filter(|_| slot == 0);
            let animated_world = |node: u32, tree: u32| {
                animated
                    .as_ref()
                    .filter(|_| tree == 0)
                    .and_then(|worlds| worlds.get(usize::try_from(node).ok()?).copied().flatten())
            };
            for mesh in &model.meshes {
                // SetNoRenderFlag 239020 and ChangeBgZone 273BE0 (bit 0).
                if self.map.visibility.object_no_render(
                    slot,
                    &mesh.name,
                    mesh.category,
                    mesh.node_type,
                ) {
                    continue;
                }
                // CSsfHandler2::SetVisibility (CBackGround::SetBgVisibility
                // 2741C0..274200) and the background manager's visibility
                // rows (PlayVisibilityAnimOne arms the +0x6C 0x20 gate,
                // CRendererObject::Run 219160 keeps 0x40 below 0.5).
                let managed_tree = managed && mesh.tree == 0;
                let rate_hidden = managed_tree
                    && rates.iter().any(|rate| {
                        rate.node == mesh.local as usize
                            && rate.visibility.is_some_and(|value| value < 0.5)
                    });
                if rate_hidden || map_node_hidden(&self.map.visibility, slot, mesh) {
                    continue;
                }
                // IsTransparent's bucket 8 or 11: painted after the store.
                if mesh.after_store {
                    continue;
                }
                let world = match animated_world(mesh.local, mesh.tree) {
                    Some(world) => world,
                    None => {
                        let Some(mut world) = mesh.static_world else {
                            continue;
                        };
                        if let Some(shift) = shift
                            .filter(|shift| Some(shift.node) == mesh.root.map(|root| root as usize))
                        {
                            for (row, value) in world.iter_mut().zip(shift.position) {
                                row[3] += value;
                            }
                        }
                        world
                    }
                };
                // ViewFrustumCulling and OcclusionCulling set +0x6C 0x10.
                if culling.is_some_and(|culling| culling.culled(&world, mesh)) {
                    continue;
                }
                // CPolygonObject2::CalcColorRate 307DD0: +0x58C below 1 calls
                // SetExtendTransparent(2), and PrepareForRendering masks
                // depth for every record (VU 0x0F.y).
                let alpha = if managed_tree {
                    alphas
                        .iter()
                        .find(|(node, _)| *node == mesh.local as usize)
                        .map_or(1.0, |(_, alpha)| *alpha)
                } else {
                    1.0
                };
                let object_zmsk = alpha < 1.0 && !mesh.spf_keeps_depth;
                let grids: Vec<depth::WaveHeights<'_>> = if managed_tree {
                    wave_heights(&waves, mesh)
                } else {
                    Vec::new()
                };
                let local = mesh.waved_positions(&grids);
                let local = local.as_deref().unwrap_or(&mesh.positions);
                // A map skin is posed only from the animated worlds (the tree
                // order is the concatenated order for tree 0).
                let palette = match &mesh.skin {
                    Some(skin) if mesh.tree == 0 && animated.is_some() => {
                        let Some(source) = animated_world(mesh.source, 0) else {
                            continue;
                        };
                        skin.palette(&source, |node| animated_world(node, 0))
                    }
                    _ => None,
                };
                let near_blocks = palette.is_some() || !grids.is_empty() || {
                    let (centre, radius) = mesh.world_sphere(&world);
                    !blocks
                        .iter()
                        .all(|block| block.sphere_outside(centre, radius))
                };
                let positions = if near_blocks {
                    mesh.world_positions_from(local, &world, palette.as_deref())
                } else {
                    None
                };
                let mut surface = Surface::default();
                mesh.paint(
                    &model.textures,
                    positions.as_deref(),
                    object_zmsk,
                    carry,
                    blocks,
                    &mut surface,
                );
                if !surface.is_empty() {
                    out.push(surface);
                }
            }
        }
    }

    /// The drawn characters' meshes in this Run's pose, through the same
    /// node graph and root the clip-out walk poses (cull_character_meshes).
    /// A character in clip-out, a hidden mesh (+0x6C bit 0x40) and a mesh
    /// the last culling pass culled (+0x6C bit 0x10) are not painted.
    fn auto_focus_actor_surfaces(
        &mut self,
        assets: &mut dyn super::EventAssets,
        blocks: &[BlockBounds],
        carry: &mut CarryState,
        out: &mut Vec<Surface>,
    ) {
        let drawn: Vec<crate::actors::ActorId> = self
            .actors
            .iter()
            .filter(|actor| {
                actor.render.drawn(actor.data_attached)
                    && !actor.render.clip_out
                    && actor.file.is_some()
            })
            .map(|actor| actor.id)
            .collect();
        if drawn.is_empty() {
            return;
        }
        // Graphs follow this Run's model changes; the walk poses afresh.
        self.refresh_node_graphs();
        for id in drawn {
            let Some((disk, selector, root)) = self.actors.get(id).and_then(|actor| {
                let file = actor.file?;
                Some((
                    file.disk,
                    actor.modelling_selector,
                    actor.handler_made.unwrap_or_else(|| {
                        actor
                            .animation
                            .applied
                            .scale_runtime_root(actor.world_matrix())
                    }),
                ))
            }) else {
                continue;
            };
            let Some(model) = self.auto_focus_model(
                assets,
                DepthSource::Actor {
                    disk: disk.0,
                    selector,
                },
            ) else {
                continue;
            };
            let graph = self.attach_graph(assets, id).ok().flatten();
            if let Some(index) = graph
                && self.pose_attach_graph(index, root).is_err()
            {
                continue;
            }
            let hidden: Vec<bool> = model
                .meshes
                .iter()
                .map(|mesh| self.clip_out_mesh_hidden(assets, id, mesh.node as usize))
                .collect();
            let Some(actor) = self.actors.get(id) else {
                continue;
            };
            let specified_camera = actor.specified_camera.is_some();
            let waves = actor
                .waves
                .as_ref()
                .map_or_else(Vec::new, |waves| waves.rows());
            // Per mesh: culled by the last ViewFrustumCulling/OcclusionCulling
            // (the clip-out list's bits), and VU 0x0F.y from the object's
            // combined colour-rate alpha.
            let states: Vec<(bool, bool)> = model
                .meshes
                .iter()
                .map(|mesh| {
                    let culled = actor.clip_out_list.as_ref().is_some_and(|list| {
                        list.meshes
                            .iter()
                            .any(|listed| listed.node == mesh.node && listed.culled)
                    });
                    let alpha = character_mesh_alpha(actor, mesh);
                    (culled, alpha < 1.0 && !mesh.spf_keeps_depth)
                })
                .collect();
            let mut skeleton = graph
                .and_then(|index| self.attach_graphs.get_mut(index))
                .and_then(|graph| graph.skeleton.as_deref_mut());
            for ((mesh, hidden), (culled, object_zmsk)) in
                model.meshes.iter().zip(hidden).zip(states)
            {
                // CPolygonObject2::IsTransparent 307F7C: +0x20E bit 0 is
                // bucket 12 (the specified camera's), and buckets 8 and 11
                // come after the store.
                if hidden || culled || mesh.after_store || (specified_camera && mesh.screen_locked)
                {
                    continue;
                }
                let Some(world) = posed_world(&mut skeleton, &root, mesh.node) else {
                    continue;
                };
                let grids = wave_heights(&waves, mesh);
                let local = mesh.waved_positions(&grids);
                let local = local.as_deref().unwrap_or(&mesh.positions);
                let (palette, near_blocks) = match &mesh.skin {
                    Some(skin) => {
                        let Some(source) = posed_world(&mut skeleton, &root, mesh.source) else {
                            continue;
                        };
                        let Some(palette) =
                            skin.palette(&source, |node| posed_world(&mut skeleton, &root, node))
                        else {
                            continue;
                        };
                        (Some(palette), true)
                    }
                    None => {
                        let (centre, radius) = mesh.world_sphere(&world);
                        let near = !grids.is_empty()
                            || !blocks
                                .iter()
                                .all(|block| block.sphere_outside(centre, radius));
                        (None, near)
                    }
                };
                let positions = if near_blocks {
                    mesh.world_positions_from(local, &world, palette.as_deref())
                } else {
                    None
                };
                let mut surface = Surface::default();
                mesh.paint(
                    &model.textures,
                    positions.as_deref(),
                    object_zmsk,
                    carry,
                    blocks,
                    &mut surface,
                );
                if !surface.is_empty() {
                    out.push(surface);
                }
            }
        }
    }

    /// CCameraManager::Run's CAutoFocus part (1B5B30..1B5B94, 1B6028..
    /// 1B6090) after its depth of field read of +0x244 (1B5E4C), then the
    /// object's own Run (task level 0x0E, after the manager's 8).
    pub(super) fn run_auto_focus(&mut self, assets: &mut dyn super::EventAssets, sync: f32) {
        let lens = self.camera_system.system.lens();
        let inputs = ManagerInputs {
            dof_3e0: lens.manager_3e0,
            byte_3df: lens.stored_3d8[7].unwrap_or(0),
            points_3db: lens.stored_3d8[3].unwrap_or(DEFAULT_POINTS_3DB),
            step_3c8: lens.dof_3c8.unwrap_or(DEFAULT_STEP_3C8),
        };
        let mut auto_focus = self.camera_system.system.auto_focus;
        let overflow = auto_focus.manage(inputs);
        let written = if auto_focus.enabled {
            let projection = self
                .camera_system
                .frame
                .as_ref()
                .and_then(ScreenProjection::from_frame);
            let draw = self.global_visual.native_dimensions().map_or(
                [
                    i32::from(super::global_visual::DRAW_WIDTH),
                    i32::from(super::global_visual::DRAW_HEIGHT),
                ],
                |dimensions| dimensions.draw.map(i32::from),
            );
            auto_focus.run(
                |points| {
                    let projection = projection.as_ref()?;
                    let blocks = focus_blocks(projection, draw, points);
                    let surfaces = self.auto_focus_surfaces(assets, projection, &blocks);
                    request_depth(projection, draw, points, &surfaces)
                },
                projection.map(|projection| projection.terms),
                sync,
            )
        } else {
            None
        };
        self.camera_system.system.auto_focus = auto_focus;
        let lens = self.camera_system.system.lens_mut();
        lens.dof_focus_244 = None;
        if let Some(distance) = written {
            // The manager's depth of field block read +0x244 before this
            // Run's write (1B5E4C, 1B3838), so the published focus keeps it.
            lens.dof_focus_244 = Some(lens.distance_244);
            lens.distance_244 = distance;
            // 1B3830: +0x3DE = 0 stops CCamera::Run's +0x244 write (1B4594).
            lens.stored_3d8[6] = Some(0);
            lens.track_3de = false;
        }
        if auto_focus.enabled {
            self.note_once(
                "session.camera.autofocus_depth_partial",
                "CAutoFocus::Run (1B3270) refocuses +0x244 from a Z readback; the port casts the focus pixels against the attached maps' and the drawn characters' meshes and the sprite and strip particle engines painted before the store (depth mask, face culling, alpha test, waves, fades, culling and visibility as retail draws them); morph targets, palette and texture animation, map SAF visibility tracks, LOD selection, tail effects and one-pixel point and line particles are not in the query, and the store's place in the list-7 depth sort is not known".to_owned(),
                None,
            );
        }
        if overflow {
            self.note_once(
                "session.camera.autofocus_point_overflow",
                format!(
                    "the active camera's +0x3DB asks CAutoFocus::SetFocusPointNumber (1B3860) for {} points; retail writes store objects past the 0x5B0-byte object's five slots, the port reads five blocks",
                    auto_focus.points
                ),
                None,
            );
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/auto_focus_tests.rs"]
mod tests;
