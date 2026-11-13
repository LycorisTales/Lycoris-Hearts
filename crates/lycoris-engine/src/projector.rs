//! Projectors and the projector manager, plus the receiver side of polygon
//! objects that reads them (the special texture pass and VU1 projection shader).
//!
//! A projector is an SSF tree object (node type 0x14). It throws a texture
//! onto every mesh whose FPS header `+0x54` has bit 1 and whose receiver mask
//! meets the projector's mask, inside the box of the projector's target
//! object. The receiving mesh is drawn a second time with the projector's
//! texture, texture coordinates from the projector's projection matrix, and a
//! per-vertex alpha (see [`projected_vertex`]).
//!
//! No supported disc authors a projector or a receiving mesh; the system is
//! implemented because the engine has it.

use crate::camera_runtime::{
    CameraLens, MatrixRows, look_at_world, projector_sync_camera,
    r5900::{add_register, cvt_w_s, div_register, div_register_truncated, mul_register},
};
use crate::dynamics::{inverse_rotate, quaternion_from_matrix, transform_point};
use lycoris_formats::ssf::{ProjectorRecord, ProjectorTextureSource};

/// A projection matrix not written yet. The constructor never initialises
/// the projection; it is read only after a write.
pub const UNWRITTEN: MatrixRows = [[0.0; 4]; 4];

/// One projector.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Projector {
    /// The SSF node that created it (its identity in the tree).
    pub node: usize,
    /// The authored position, replaced by a new position when the projector
    /// syncs to a light or camera. `w` is 1.0.
    pub position: [f32; 4],
    /// The posture quaternion, replaced the same way.
    pub posture: [f32; 4],
    /// The world matrix after the matrix build, or the look-at the projection
    /// step writes.
    pub world_90: MatrixRows,
    /// The texture projection matrix.
    pub projection_270: MatrixRows,
    pub distance_218: f32,
    pub intensity_21c: f32,
    pub centre_220: f32,
    pub centre_224: f32,
    /// The animation frame, advanced once per Run.
    pub frame_228: f32,
    pub mask_22c: u32,
    /// The target node, `None` for a zero index.
    pub target_230: Option<usize>,
    /// The light node a light-synced projector follows.
    pub light_2b4: Option<usize>,
    /// The camera node a camera-synced projector follows.
    pub camera_2b8: Option<usize>,
    pub look_at_2bc: bool,
    pub blend_2be: u8,
    pub auto_texture_animation_2bf: bool,
    /// A texture was attached.
    pub textured_2c0: bool,
    pub clut_offset_2c1: u8,
    /// One-based multipass texture.
    pub multipass_2c2: u8,
    pub sync_light_2c3: bool,
    pub sync_camera_2c4: bool,
    pub parallel_2c5: bool,
    pub repeat_2c6: bool,
    pub two_sided_2c7: bool,
    /// Tree creation sets it; Run makes the projection only for an active,
    /// non-look-at projector.
    pub active_50: bool,
    pub texture: ProjectorTextureSource,
    /// Log2 width and height of the attached texture (its header's
    /// `+0x0E`/`+0x0F`).
    pub texture_size_log2: [u8; 2],
    /// A texture order animation was made for the attached texture.
    pub texture_animation_2b0: bool,
    /// That animation's frame: the `cvt.w.s` of `frame_228`.
    pub texture_animation_frame: i32,
    /// The animation's FISA table.
    pub texture_order: Option<lycoris_formats::ssf::FisaOrder>,
    /// Each FISA frame's log2 size, read where the package is at hand.
    pub frame_sizes_log2: Vec<Option<[u8; 2]>>,
    /// The attached picture as a package offset: the TPFC `+0x10`, or the
    /// frame the animation selected. `None` for a named or multipass picture.
    pub texture_pointer_260: Option<usize>,
    /// A synced position/posture replaced the authored local channels.
    pub synced: bool,
    /// The node's tree parent, whose matrix the matrix build composes under.
    pub parent: Option<usize>,
}

impl Default for Projector {
    /// The constructor's values: centres 0.5, frame 0, the flag bytes 0, no
    /// texture animation.
    fn default() -> Self {
        Self {
            node: 0,
            position: [0.0, 0.0, 0.0, 1.0],
            posture: [0.0, 0.0, 0.0, 1.0],
            world_90: crate::dynamics::IDENTITY,
            projection_270: UNWRITTEN,
            distance_218: 0.0,
            intensity_21c: 0.0,
            centre_220: 0.5,
            centre_224: 0.5,
            frame_228: 0.0,
            mask_22c: 0,
            target_230: None,
            light_2b4: None,
            camera_2b8: None,
            look_at_2bc: false,
            blend_2be: 0,
            auto_texture_animation_2bf: false,
            textured_2c0: false,
            clut_offset_2c1: 0,
            multipass_2c2: 0,
            sync_light_2c3: false,
            sync_camera_2c4: false,
            parallel_2c5: false,
            repeat_2c6: false,
            two_sided_2c7: false,
            active_50: false,
            texture: ProjectorTextureSource::None,
            texture_size_log2: [0; 2],
            texture_animation_2b0: false,
            texture_animation_frame: 0,
            texture_order: None,
            frame_sizes_log2: Vec::new(),
            texture_pointer_260: None,
            synced: false,
            parent: None,
        }
    }
}

impl Projector {
    /// A projector as tree creation makes it, including the second pass that
    /// resolves its nodes. `position`/`posture` are the node's authored local
    /// channels. The texture is attached later by [`Self::attach_texture`]
    /// once its picture is found.
    #[must_use]
    pub fn from_record(
        node: usize,
        record: &ProjectorRecord,
        position: [f32; 3],
        posture: [f32; 4],
    ) -> Self {
        let resolve = |index: u32| (index != 0).then_some(index as usize);
        Self {
            node,
            position: [position[0], position[1], position[2], 1.0],
            posture,
            distance_218: record.distance_218,
            intensity_21c: record.intensity_21c,
            // `add.s` of 0.5 and the authored value.
            centre_220: add_register(0.5, record.centre_raw[0]),
            centre_224: add_register(0.5, record.centre_raw[1]),
            mask_22c: record.mask_22c,
            target_230: resolve(record.target_node),
            // Resolved only with the sync flag set.
            light_2b4: if record.sync_light_2c3 {
                resolve(record.light_node)
            } else {
                None
            },
            camera_2b8: if record.sync_camera_2c4 {
                resolve(record.camera_node)
            } else {
                None
            },
            look_at_2bc: record.look_at_2bc,
            blend_2be: record.blend_2be,
            auto_texture_animation_2bf: record.auto_texture_animation,
            clut_offset_2c1: record.clut_offset_2c1,
            multipass_2c2: match record.texture {
                ProjectorTextureSource::Multipass { one_based_index } => one_based_index,
                _ => 0,
            },
            sync_light_2c3: record.sync_light_2c3,
            sync_camera_2c4: record.sync_camera_2c4,
            parallel_2c5: record.parallel_2c5,
            repeat_2c6: record.repeat_2c6,
            two_sided_2c7: record.two_sided_2c7,
            active_50: true,
            texture: record.texture,
            ..Self::default()
        }
    }

    /// Marks the texture attached, then keeps a texture order animation when
    /// automatic texture animation is on and the texture's chain has a `FISA`
    /// segment (`order`). Without automatic animation the order is not kept.
    pub fn attach_texture(&mut self, size_log2: [u8; 2]) {
        self.textured_2c0 = true;
        self.texture_size_log2 = size_log2;
        self.texture_animation_2b0 =
            self.auto_texture_animation_2bf && self.texture_order.is_some();
        if !self.texture_animation_2b0 {
            self.texture_order = None;
        }
    }

    /// The texture animation's pick, made before the projector pass: the
    /// animation frame picks the FISA entry whose texture becomes the attached
    /// picture. A frame past the table leaves the picture as it was.
    pub fn set_texture(&mut self) {
        if !self.texture_animation_2b0 {
            return;
        }
        let Some(order) = &self.texture_order else {
            return;
        };
        if let Some(index) = order.frame_index(self.texture_animation_frame) {
            self.texture_pointer_260 = Some(order.frames[index].0);
            if let Some(Some(size)) = self.frame_sizes_log2.get(index) {
                self.texture_size_log2 = *size;
            }
        }
    }

    /// Light sync: the light's matrix translation (w 1.0) becomes the
    /// position and the quaternion of [`toward_y_axis`] the posture.
    pub fn sync_light(&mut self, light_world: &MatrixRows) {
        self.position = [light_world[0][3], light_world[1][3], light_world[2][3], 1.0];
        self.posture = quaternion_from_matrix(&toward_y_axis(light_world));
        self.synced = true;
    }

    /// Camera sync, through the shared camera helper. Without the camera's
    /// lens the pose still follows (only the matrix is read) and the distance
    /// stays.
    pub fn sync_camera(&mut self, camera_world: &MatrixRows, lens: Option<&CameraLens>) {
        match lens {
            Some(lens) => {
                let synced = projector_sync_camera(camera_world, lens, self.parallel_2c5);
                self.position = synced.position;
                self.posture = synced.posture;
                if let Some(distance) = synced.distance_218 {
                    self.distance_218 = distance;
                }
            }
            None => {
                self.position = [
                    camera_world[0][3],
                    camera_world[1][3],
                    camera_world[2][3],
                    1.0,
                ];
                self.posture = quaternion_from_matrix(camera_world);
            }
        }
        self.synced = true;
    }

    /// Advance the frame by the sync count, and the texture animation with it.
    pub fn increment_frame(&mut self, sync_count: f32) {
        self.frame_228 = add_register(self.frame_228, sync_count);
        if self.texture_animation_2b0 {
            self.texture_animation_frame = cvt_w_s(self.frame_228);
        }
    }

    /// Build the projection matrix. `receiver` is the receiving mesh's sphere
    /// centre, `world` the projector's built matrix. Returns `false`, changing
    /// nothing, when no texture size can be read (there is no picture).
    pub fn make_projection_matrix(
        &mut self,
        receiver: Option<[f32; 3]>,
        world: MatrixRows,
        multipass_size_log2: Option<[u8; 2]>,
    ) -> bool {
        // The multipass texture's size, else the TPFC's.
        let size = if self.multipass_2c2 != 0 {
            match multipass_size_log2 {
                Some(size) => size,
                None => return false,
            }
        } else if self.textured_2c0 {
            self.texture_size_log2
        } else {
            return false;
        };
        let mut world = world;
        // Aim at the receiver from the matrix translation.
        if let (true, Some(target)) = (self.look_at_2bc, receiver) {
            let eye = [world[0][3], world[1][3], world[2][3]];
            world = match look_at_world(eye, target, 0.0) {
                Ok(aimed) => aimed,
                // A receiver on the eye: normalizing the zero direction is
                // 0 * rsqrt.s(1, 0) = 0 * Fmax = 0, so forward, right (the
                // normalized zero cross product) and down are all zero; the
                // eye is still written.
                Err(_) => [
                    [0.0, 0.0, 0.0, eye[0]],
                    [0.0, 0.0, 0.0, eye[1]],
                    [0.0, 0.0, 0.0, eye[2]],
                    [0.0, 0.0, 0.0, 1.0],
                ],
            };
        }
        self.world_90 = world;
        let width = (1i32.wrapping_shl(u32::from(size[0]))) as f32;
        let height = (1i32.wrapping_shl(u32::from(size[1]))) as f32;
        self.projection_270 = texture_projection(
            &self.world_90,
            self.distance_218,
            width,
            height,
            self.centre_220,
            self.centre_224,
            self.parallel_2c5,
        );
        true
    }
}

/// The toward-Y-axis matrix: a zeroed matrix whose rows are `(m0, -m2, m1)`
/// of the source rows, `w` 1.0.
#[must_use]
pub fn toward_y_axis(m: &MatrixRows) -> MatrixRows {
    [
        [m[0][0], -m[0][2], m[0][1], 0.0],
        [m[1][0], -m[1][2], m[1][1], 0.0],
        [m[2][0], -m[2][2], m[2][1], 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

/// The VU0 macro product the engine writes as `vmulax/vmadday/vmaddaz/
/// vmaddw` with the left matrix's lanes as scalars: row `i` of the result is
/// `((b0*a.x + b1*a.y) + b2*a.z) + b3*a.w`.
#[must_use]
pub fn vu_product(a: &MatrixRows, b: &MatrixRows) -> MatrixRows {
    let mut out = [[0.0; 4]; 4];
    for (row, output) in out.iter_mut().enumerate() {
        for (lane, value) in output.iter_mut().enumerate() {
            let mut acc = b[0][lane] * a[row][0];
            acc += b[1][lane] * a[row][1];
            acc += b[2][lane] * a[row][2];
            *value = acc + b[3][lane] * a[row][3];
        }
    }
    out
}

/// The perspective and parallel texture projections: a unit matrix carrying
/// `0.5*d/w`, `0.5*d/h` and the centre, times the inverse rotation of the
/// projector's world.
///
/// Perspective: `s = sx*x + u0*z`, `t = sy*y + v0*z`, `q = z` in the
/// projector's frame. Parallel: `s = sx*x + u0`, `t = sy*y + v0`, `q = 1`,
/// with `z` moved to the fourth row.
#[must_use]
pub fn texture_projection(
    world: &MatrixRows,
    distance: f32,
    width: f32,
    height: f32,
    centre_u: f32,
    centre_v: f32,
    parallel: bool,
) -> MatrixRows {
    let inverse = inverse_rotate(world);
    let half = mul_register(0.5, distance);
    let scale_u = div_register(half, width);
    let scale_v = div_register(half, height);
    let unit = if parallel {
        // Parallel.
        [
            [scale_u, 0.0, 0.0, centre_u],
            [0.0, scale_v, 0.0, centre_v],
            [0.0, 0.0, 0.0, 1.0],
            [0.0, 0.0, 1.0, 0.0],
        ]
    } else {
        // Perspective.
        [
            [scale_u, 0.0, centre_u, 0.0],
            [0.0, scale_v, centre_v, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ]
    };
    vu_product(&unit, &inverse)
}

/// One projector node of a scene tree, as a map or model package carries it.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ProjectorNode {
    pub node: usize,
    pub record: ProjectorRecord,
    /// The node's authored local position and posture (`+0x34`, `+0x24`).
    pub position: [f32; 3],
    pub posture: [f32; 4],
    /// The node's tree parent.
    pub parent: Option<usize>,
    /// An embedded TPFC file: its `+0x10` (the first attached picture) and
    /// log2 size.
    pub texture_pointer: Option<usize>,
    pub texture_size_log2: Option<[u8; 2]>,
    /// The TPFC chain's FISA table and each frame's log2 size.
    pub texture_order: Option<lycoris_formats::ssf::FisaOrder>,
    pub frame_sizes_log2: Vec<Option<[u8; 2]>>,
}

/// One project box (tree node type 0x15): its node and box half extents.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ProjectBoxNode {
    pub node: usize,
    pub extents_210: [f32; 3],
}

/// Every projector node of `tree`. A node whose block
/// does not read is left out: the tree still loads, without that projector.
#[must_use]
pub fn projector_nodes(
    package: &[u8],
    segments: &[lycoris_formats::chain::Segment<'_>],
    tree: &lycoris_formats::ssf::Tree<'_>,
) -> Vec<ProjectorNode> {
    let mut out = Vec::new();
    for (node, entry) in tree.nodes.iter().enumerate() {
        let Ok(Some(record)) = entry.projector_record(segments) else {
            continue;
        };
        let Ok(local) = entry.local_transform() else {
            continue;
        };
        let parent = entry
            .parent()
            .ok()
            .and_then(|parent| usize::try_from(parent).ok())
            .filter(|&parent| parent != node && parent < tree.nodes.len());
        let mut projector = ProjectorNode {
            node,
            record,
            position: local.position,
            posture: local.rotation,
            parent,
            texture_pointer: None,
            texture_size_log2: None,
            texture_order: None,
            frame_sizes_log2: Vec::new(),
        };
        if let ProjectorTextureSource::Embedded { package_offset } = record.texture {
            // The attached picture is the file + 0x10.
            projector.texture_pointer = package_offset.checked_add(0x10);
            projector.texture_size_log2 =
                lycoris_formats::ssf::tpfc_size_log2(package, package_offset).ok();
            // Only with automatic texture animation is the chain searched.
            if record.auto_texture_animation {
                if let Ok(Some(order)) =
                    lycoris_formats::ssf::tpfc_fisa_order(package, package_offset)
                {
                    projector.frame_sizes_log2 = order
                        .frames
                        .iter()
                        .map(|&(pointer, _)| {
                            lycoris_formats::ssf::texture_pointer_size_log2(package, pointer).ok()
                        })
                        .collect();
                    projector.texture_order = Some(order);
                }
            }
        }
        out.push(projector);
    }
    out
}

/// Every project box of `tree` whose parameter block reads.
#[must_use]
pub fn project_box_nodes(
    segments: &[lycoris_formats::chain::Segment<'_>],
    tree: &lycoris_formats::ssf::Tree<'_>,
) -> Vec<ProjectBoxNode> {
    tree.nodes
        .iter()
        .enumerate()
        .filter_map(|(node, entry)| {
            let extents_210 = entry.project_box_extents(segments).ok().flatten()?;
            Some(ProjectBoxNode { node, extents_210 })
        })
        .collect()
}

impl ProjectorManager {
    /// Tree creation's projector branch for each node of a newly created tree,
    /// attaching the embedded pictures that read.
    pub fn create_tree(&mut self, nodes: &[ProjectorNode]) {
        for entry in nodes {
            let mut projector =
                Projector::from_record(entry.node, &entry.record, entry.position, entry.posture);
            projector.parent = entry.parent;
            projector.texture_order = entry.texture_order.clone();
            projector.frame_sizes_log2 = entry.frame_sizes_log2.clone();
            if let (Some(pointer), Some(size)) = (entry.texture_pointer, entry.texture_size_log2) {
                projector.texture_pointer_260 = Some(pointer);
                projector.attach_texture(size);
            } else {
                projector.texture_order = None;
                projector.frame_sizes_log2.clear();
            }
            self.add(projector);
        }
    }
}

/// What the projector lookup reads from a projector's target object: its
/// inverse world (in row form, as [`object_inverse`] leaves it) and the half
/// extents of its box.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ProjectorTarget {
    pub inverse_190: MatrixRows,
    pub extents_210: [f32; 3],
}

/// An object's inverse world, in row form: an orthonormal frame (each axis'
/// squared length within 1e-6 of 1, the rule `dynamics` uses for the same
/// function) takes the rigid inverse, any other [`inverse_low_error`] of the
/// transposed world, transposed back.
#[must_use]
pub fn object_inverse(world: &MatrixRows) -> MatrixRows {
    let orthonormal = (0..3).all(|column| {
        let length = world[0][column] * world[0][column]
            + world[1][column] * world[1][column]
            + world[2][column] * world[2][column];
        (length - 1.0).abs() < f32::from_bits(0x3586_37bd)
    });
    if orthonormal {
        return inverse_rotate(world);
    }
    let transposed: MatrixRows = std::array::from_fn(|r| std::array::from_fn(|c| world[c][r]));
    let inverse = inverse_low_error(&transposed);
    std::array::from_fn(|r| std::array::from_fn(|c| inverse[c][r]))
}

/// The low-error matrix inverse: each row scaled by the reciprocal of one
/// lane of the column maxima chooses the pivot column, the pivot row is
/// divided through and eliminated, then each output row solves forward and
/// back. Rows in, rows out, as the EE stores them.
#[must_use]
pub fn inverse_low_error(input: &MatrixRows) -> MatrixRows {
    let sub = |a: f32, b: f32| add_register(a, -b);
    let mut a = *input;
    // Lane maxima of |row|, from zero.
    let mut maxima = [0.0f32; 4];
    for row in &a {
        for (lane, value) in row.iter().enumerate() {
            maxima[lane] = maxima[lane].max(value.abs());
        }
    }
    // Row r scaled by 1 / maxima[r], a VU0 VDIV (kept truncating); the
    // pivot and solve divides are div.s.
    let scaled: MatrixRows = std::array::from_fn(|r| {
        let q = div_register_truncated(1.0, maxima[r]);
        std::array::from_fn(|c| a[r][c].abs() * q)
    });
    let mut order = [0usize, 1, 2, 3];
    for k in 0..4 {
        let mut best = -1.0f32;
        let mut pick = k;
        for (t, &column) in order.iter().enumerate().skip(k) {
            let value = scaled[k][column];
            if !(value <= best) {
                best = value;
                pick = t;
            }
        }
        let pivot = order[pick];
        order[pick] = order[k];
        order[k] = pivot;
        let reciprocal = div_register(1.0, a[k][pivot]);
        for t in k + 1..4 {
            let column = order[t];
            a[k][column] = mul_register(a[k][column], reciprocal);
            let factor = a[k][column];
            for row in a.iter_mut().skip(k + 1) {
                row[column] = sub(row[column], mul_register(factor, row[pivot]));
            }
        }
    }
    let mut out = [[0.0f32; 4]; 4];
    for (i, row) in out.iter_mut().enumerate() {
        for j in 0..4 {
            let column = order[j];
            let mut value = if column == i { 1.0 } else { 0.0 };
            for m in 0..j {
                value = sub(value, mul_register(a[m][column], row[m]));
            }
            row[j] = value;
        }
        for j in (0..4).rev() {
            let column = order[j];
            let mut value = row[j];
            for m in j + 1..4 {
                value = sub(value, mul_register(a[m][column], row[m]));
            }
            row[j] = div_register(value, a[j][column]);
        }
    }
    out
}

/// Every project box target from this frame's node worlds.
#[must_use]
pub fn project_box_targets(
    boxes: &[ProjectBoxNode],
    node_worlds: &[Option<MatrixRows>],
) -> Vec<(usize, ProjectorTarget)> {
    boxes
        .iter()
        .filter_map(|entry| {
            let world = node_worlds.get(entry.node).copied().flatten()?;
            Some((
                entry.node,
                ProjectorTarget {
                    inverse_190: object_inverse(&world),
                    extents_210: entry.extents_210,
                },
            ))
        })
        .collect()
}

/// A projector's matrix from this frame's node worlds: the evaluated tree
/// world while the authored channels stand, else (after a sync) the new pose
/// under the parent's world. Scale and pivot of a synced projector are not
/// reapplied.
#[must_use]
pub fn projector_world(
    projector: &Projector,
    node_worlds: &[Option<MatrixRows>],
) -> Option<MatrixRows> {
    if !projector.synced {
        return node_worlds.get(projector.node).copied().flatten();
    }
    let local = crate::dynamics::quaternion_rows(
        projector.posture,
        [
            projector.position[0],
            projector.position[1],
            projector.position[2],
        ],
    );
    match projector
        .parent
        .and_then(|parent| node_worlds.get(parent).copied().flatten())
    {
        Some(parent) => Some(vu_product(&parent, &local)),
        None => Some(local),
    }
}

/// Run's per-frame inputs from the world.
pub struct ProjectorRunInputs<'a> {
    /// The frame step (the game's sync count).
    pub sync_count: f32,
    /// A tree node's world after its own matrix build (the light a
    /// light-synced projector follows).
    pub node_world: &'a dyn Fn(usize) -> Option<MatrixRows>,
    /// A camera node's world and, when known, its lens (camera sync).
    pub camera: &'a dyn Fn(usize) -> Option<(MatrixRows, Option<CameraLens>)>,
    /// The projector's matrix from its position and posture under its tree
    /// parent.
    pub make_matrix: &'a dyn Fn(&Projector) -> Option<MatrixRows>,
    /// The size of a one-based multipass texture.
    pub multipass_size_log2: &'a dyn Fn(u8) -> Option<[u8; 2]>,
}

/// What the renderer needs each picture: the manager after Run (the
/// projector lookup runs on the renderer's own copy, per receiving mesh), the
/// project box targets, and the multipass sizes a projector may name.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ProjectorPresentation {
    pub manager: ProjectorManager,
    pub targets: Vec<(usize, ProjectorTarget)>,
    pub multipass_sizes_log2: Vec<(u8, [u8; 2])>,
}

impl ProjectorPresentation {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.manager.projectors.is_empty()
    }

    /// The projector lookup against the published targets; a look-at
    /// projector is aimed from its published world.
    pub fn select(
        &mut self,
        mask: u32,
        sphere: [f32; 4],
        previous: Option<usize>,
    ) -> Option<usize> {
        let targets = self.targets.clone();
        let sizes = self.multipass_sizes_log2.clone();
        let target = move |node: usize| targets.iter().find(|(n, _)| *n == node).map(|(_, t)| *t);
        let make = |projector: &Projector| Some(projector.world_90);
        let size = move |index: u8| sizes.iter().find(|(i, _)| *i == index).map(|(_, s)| *s);
        self.manager
            .get_projector(mask, sphere, previous, &target, &make, &size)
    }
}

/// The projector manager: the task list of projectors.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ProjectorManager {
    /// In list order: tree creation appends each at the tail, and Run walks
    /// from the head.
    pub projectors: Vec<Projector>,
    /// A delete sets 2 and Run counts it down; while non-zero the projector
    /// lookup ignores the receiver's previous projector.
    pub delete_countdown_8c: u32,
}

impl ProjectorManager {
    pub fn add(&mut self, projector: Projector) {
        self.projectors.push(projector);
    }

    /// Delete every projector a removed tree made.
    pub fn delete_where(&mut self, mut remove: impl FnMut(&Projector) -> bool) {
        let before = self.projectors.len();
        self.projectors.retain(|projector| !remove(projector));
        if self.projectors.len() != before {
            self.delete_countdown_8c = 2;
        }
    }

    /// Run every projector, in list order.
    pub fn run(&mut self, inputs: &ProjectorRunInputs<'_>) {
        // The delete countdown first.
        if self.delete_countdown_8c != 0 {
            self.delete_countdown_8c -= 1;
        }
        for projector in &mut self.projectors {
            // Light sync. A missing light is a null pointer; the sync is
            // skipped.
            if projector.sync_light_2c3 {
                if let Some(light) = projector
                    .light_2b4
                    .and_then(|node| (inputs.node_world)(node))
                {
                    projector.sync_light(&light);
                }
            }
            // Camera sync.
            if projector.sync_camera_2c4 {
                if let Some((world, lens)) =
                    projector.camera_2b8.and_then(|node| (inputs.camera)(node))
                {
                    projector.sync_camera(&world, lens.as_ref());
                }
            }
            // Advance the frame by the sync count.
            projector.increment_frame(inputs.sync_count);
            // A look-at projector is aimed per receiver
            // instead; an active one makes its projection now. The world is
            // kept for the per-receiver aim either way.
            if let Some(world) = (inputs.make_matrix)(projector) {
                if !projector.look_at_2bc && projector.active_50 {
                    let size = (projector.multipass_2c2 != 0)
                        .then(|| (inputs.multipass_size_log2)(projector.multipass_2c2))
                        .flatten();
                    projector.make_projection_matrix(None, world, size);
                } else {
                    projector.world_90 = world;
                }
            }
            // The texture animation's pick comes in the paint, after this
            // frame's projection: the size the projection read is the
            // previous frame's picture's.
            projector.set_texture();
            // The target's matrix and inverse are rebuilt next; see
            // `project_box_targets`.
        }
    }

    /// The projector lookup for one receiving mesh: its receiver mask, its
    /// world sphere (centre, radius) and the projector it used last (by
    /// node). Returns the index of the chosen projector. A look-at projector is aimed at the sphere
    /// centre as it is chosen.
    pub fn get_projector(
        &mut self,
        mask: u32,
        sphere: [f32; 4],
        previous: Option<usize>,
        target: &dyn Fn(usize) -> Option<ProjectorTarget>,
        make_matrix: &dyn Fn(&Projector) -> Option<MatrixRows>,
        multipass_size_log2: &dyn Fn(u8) -> Option<[u8; 2]>,
    ) -> Option<usize> {
        let count = self.projectors.len();
        if count == 0 {
            return None;
        }
        // Start at the previous projector unless a delete
        // is still settling, else at the head; the list is circular.
        let start = previous
            .filter(|_| self.delete_countdown_8c == 0)
            .and_then(|node| self.projectors.iter().position(|p| p.node == node))
            .unwrap_or(0);
        for step in 0..count {
            let index = (start + step) % count;
            let candidate = &self.projectors[index];
            // The masks must meet, and the projector must have a picture.
            if mask & candidate.mask_22c == 0 {
                continue;
            }
            if !candidate.textured_2c0 && candidate.multipass_2c2 == 0 {
                continue;
            }
            // A null target has no inverse to read; it is skipped.
            let Some(box_) = candidate.target_230.and_then(target) else {
                continue;
            };
            if !inside_target_box(&box_, sphere) {
                continue;
            }
            // A look-at projector is aimed at the chosen receiver.
            if candidate.look_at_2bc {
                let projector = &mut self.projectors[index];
                if let Some(world) = make_matrix(projector) {
                    let size = (projector.multipass_2c2 != 0)
                        .then(|| multipass_size_log2(projector.multipass_2c2))
                        .flatten();
                    projector.make_projection_matrix(
                        Some([sphere[0], sphere[1], sphere[2]]),
                        world,
                        size,
                    );
                }
            }
            return Some(index);
        }
        None
    }
}

/// The projector lookup's box test: the sphere centre in the target's frame,
/// each axis within the extent widened by the radius, in the order x, z, y.
/// A NaN fails (`c.le.s` false).
#[must_use]
pub fn inside_target_box(target: &ProjectorTarget, sphere: [f32; 4]) -> bool {
    let local = transform_point(&target.inverse_190, [sphere[0], sphere[1], sphere[2]]);
    let radius = sphere[3];
    for axis in [0usize, 2, 1] {
        let limit = add_register(target.extents_210[axis], radius);
        if local[axis] < -limit || !(local[axis] <= limit) {
            return false;
        }
    }
    true
}

/// What the special texture pass leaves in a receiving mesh's VU block and
/// object for the projection pass.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ProjectorReceiver {
    /// The projector's projection times the mesh world (stored transposed
    /// for VU, kept in row form here).
    pub projection_object_2c0: MatrixRows,
    /// The projector position in the mesh's frame, `w` 1.0.
    pub projector_local_2b0: [f32; 4],
    /// The projector's intensity, the pass's vertex alpha.
    pub vertex_alpha_25c: f32,
    /// 0 for a two-sided projector, else 0x20: the MAC sign-z mask the shader
    /// tests against the facing product.
    pub backface_mask_298: u32,
    /// 1 (CLAMP_1 clamp) or 2 (repeat); the object's CLAMP_1 is written from
    /// it.
    pub address_796: u8,
    /// The ALPHA table index.
    pub blend_2be: u8,
    pub clut_offset_2c1: u8,
    pub multipass_2c2: u8,
}

/// The receiver block for one mesh with world `mesh_world`.
#[must_use]
pub fn receiver(projector: &Projector, mesh_world: &MatrixRows) -> ProjectorReceiver {
    let projection_object_2c0 = vu_product(&projector.projection_270, mesh_world);
    let inverse = inverse_rotate(mesh_world);
    let eye = [
        projector.world_90[0][3],
        projector.world_90[1][3],
        projector.world_90[2][3],
    ];
    let local = transform_point(&inverse, eye);
    ProjectorReceiver {
        projection_object_2c0,
        projector_local_2b0: [local[0], local[1], local[2], 1.0],
        vertex_alpha_25c: projector.intensity_21c,
        backface_mask_298: if projector.two_sided_2c7 { 0 } else { 0x20 },
        address_796: if projector.repeat_2c6 { 2 } else { 1 },
        blend_2be: projector.blend_2be,
        clut_offset_2c1: projector.clut_offset_2c1,
        multipass_2c2: projector.multipass_2c2,
    }
}

/// One vertex of the projection pass, as the VU1 projection shader leaves it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProjectedVertex {
    /// `vf14.xyz`: the homogeneous texture coordinate (s, t, q).
    pub stq: [f32; 3],
    /// The same, `ftoi12` as the shader stores it in vertex quad 1.
    pub stq_fixed12: [i32; 3],
    /// Vertex quad 2 `.w`: `ftoi0` of the vertex alpha, or 0 behind the
    /// projector (`q` negative) or facing away with the mask set.
    pub alpha: i32,
}

/// The projection shader's per-vertex work: `vf14 = M * (p, 1)` with the
/// rows of [`ProjectorReceiver::projection_object_2c0`], the MAC sign-z test
/// of `vf14.z` (`fmand` with 0x20), and the facing product
/// `((d.z*n.z + d.y*n.y) + d.x*n.x)` of `d = projector_local_2b0 - p` with
/// the vertex normal, tested with the back-face mask.
#[must_use]
pub fn projected_vertex(
    receiver: &ProjectorReceiver,
    position: [f32; 3],
    normal: [f32; 3],
) -> ProjectedVertex {
    let m = &receiver.projection_object_2c0;
    // ACC = vf12 (translation), then x, y, and z added last.
    let lane = |row: usize| {
        let mut acc = m[row][3];
        acc += m[row][0] * position[0];
        acc += m[row][1] * position[1];
        acc + m[row][2] * position[2]
    };
    let stq = [lane(0), lane(1), lane(2)];
    let to_projector = [
        receiver.projector_local_2b0[0] - position[0],
        receiver.projector_local_2b0[1] - position[1],
        receiver.projector_local_2b0[2] - position[2],
    ];
    let product = [
        to_projector[0] * normal[0],
        to_projector[1] * normal[1],
        to_projector[2] * normal[2],
    ];
    let facing = (product[2] + product[1]) + product[0];
    // MAC S flags are the result's sign bits.
    let behind = stq[2].is_sign_negative();
    let away = receiver.backface_mask_298 & 0x20 != 0 && facing.is_sign_negative();
    let alpha = if behind || away {
        0
    } else {
        ftoi(receiver.vertex_alpha_25c, 0)
    };
    ProjectedVertex {
        stq,
        stq_fixed12: stq.map(|value| ftoi(value, 12)),
        alpha,
    }
}

/// VU `FTOIn`: truncation toward zero of `value * 2^n`, saturating.
fn ftoi(value: f32, fraction_bits: i32) -> i32 {
    let scaled = f64::from(value) * f64::from(2.0f32.powi(fraction_bits));
    if scaled.is_nan() {
        0
    } else if scaled >= f64::from(i32::MAX) {
        i32::MAX
    } else if scaled <= f64::from(i32::MIN) {
        i32::MIN
    } else {
        scaled.trunc() as i32
    }
}

#[cfg(test)]
#[path = "../tests/unit/projector/tests.rs"]
mod tests;
