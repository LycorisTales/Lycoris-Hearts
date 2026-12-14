//! Occlusion culling: objects the frustum pass kept that hide behind an
//! occluder (an FSS type-0x1F node) get the culled flag 0x10 too.
//!
//! - Every category-0/2 node of type 0x1F builds an occluder: the referenced
//!   segment's f32 +0 and +4 are its half extents and byte +8 its one-sided
//!   flag; the quad (±w, 0, ±h) lies in local XZ under the node's channels and
//!   tree parent. Every map tree registers its occluders, staged slots included.
//! - The occluder list (in manager order) keeps at most 26 accepted occluders
//!   not nearer than the near plane; 128 occluders keep none.
//! - Each listed object (not `& 0x459`, no own camera) at least as deep as the
//!   nearest occluder is tested against the occluders in list order; the first
//!   hit sets the flag.
use super::*;
use crate::dynamics::{Matrix, inverse_rotate, multiply, quaternion_rows, transform_point};
use lycoris_core::frustum::FrustumPlanes;
use lycoris_formats::{chain, ssf};

/// The 128th occluder makes the list empty.
const OCCLUDER_CAPACITY: usize = 0x80;
/// Nine VU0 qwords each from qword 8.
const LISTED_CAPACITY: usize = 0x1A;
/// The depth both minimums start from (1e30).
const FAR_DEPTH: f32 = f32::from_bits(0x7149_F2CA);
const OCCLUDER_TYPE: u8 = 0x1F;
/// Scale-flag bits that make the matrix keep the parent's scale.
const INHERIT_SCALE_FLAGS: u16 = 0x01C0;
const LIMIT: usize = 65_536;
const IDENTITY: Matrix = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// A sphere the frustum pass kept this frame and appended to its list: a
/// character mesh's world sphere.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct KeptSphere {
    pub(super) actor: ActorId,
    pub(super) mesh: usize,
    pub(super) centre: [f32; 3],
    pub(super) radius: f32,
}

/// The kicker's culling inputs for map objects this Run: the main camera's
/// frustum planes and the occluder list over every attached tree.
pub(super) struct ObjectCulling {
    planes: FrustumPlanes,
    camera: OcclusionCamera,
    listed: Vec<ListedOccluder>,
    nearest: f32,
}

impl ObjectCulling {
    pub(super) fn faces_away(
        &self,
        gate: &crate::clip_out_model::FacingGate,
        world: &Matrix,
        animated: impl FnOnce(u32) -> Option<Matrix>,
    ) -> bool {
        if !gate.enabled {
            return false;
        }
        let parent = gate.parent.and_then(animated).or(gate.parent_world);
        crate::particles::clip_out::facing_coefficient(
            &self.camera.view,
            parent.as_ref().unwrap_or(world),
        )
        .is_some_and(|v| v > 0.)
    }

    /// View-frustum culling of the authored sphere through the object's
    /// world, then occlusion culling for a sphere the frustum kept. None: the
    /// sphere's arithmetic failed.
    pub(super) fn classify(&self, world: &Matrix, centre: [f32; 3], radius: f32) -> Option<bool> {
        use lycoris_core::frustum::SphereFrustumClass;
        let (centre, radius) = lycoris_core::frustum::world_sphere(world, centre, radius).ok()?;
        Some(match self.planes.classify_sphere(centre, radius).ok()? {
            SphereFrustumClass::Outside => true,
            _ => hidden(&self.listed, self.nearest, &self.camera, centre, radius),
        })
    }

    /// Whether the object is culled; a sphere whose arithmetic fails is kept,
    /// as the clip-out walk keeps it.
    pub(super) fn culled(&self, world: &Matrix, centre: [f32; 3], radius: f32) -> bool {
        self.classify(world, centre, radius).unwrap_or(false)
    }
}

/// One attached map scene's occluders at one Root shift.
#[derive(Debug, Clone)]
pub(crate) struct OccluderCacheEntry {
    map: u32,
    shift: Option<background_vibration::RootPosition>,
    occluders: std::sync::Arc<Vec<Occluder>>,
}

/// One occluder after its matrix is made.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Occluder {
    /// Half width: PLCO f32 +0.
    pub(crate) half_width: f32,
    /// Half depth: PLCO f32 +4.
    pub(crate) half_depth: f32,
    /// PLCO byte +8 nonzero.
    pub(crate) one_sided: bool,
    /// World matrix rows.
    pub(crate) world: Matrix,
}

/// What the occluder list reads from the main camera.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct OcclusionCamera {
    /// The eye position.
    eye: [f32; 3],
    /// The view rotation: the inverse rotation of the camera's world matrix.
    view: Matrix,
    /// The view rotation with rows 0 and 1 scaled by the projection scale, as the
    /// frustum pass uses it.
    scaled: Matrix,
    /// Half the viewport window's width.
    half_width: f32,
    half_height: f32,
    /// The near distance.
    near: f32,
    far: f32,
}

impl OcclusionCamera {
    pub(crate) fn new(
        world: &Matrix,
        viewport_290: [f32; 4],
        viewport_2a0: [f32; 4],
        scale_278: f32,
    ) -> Self {
        let view = inverse_rotate(world);
        Self {
            eye: [world[0][3], world[1][3], world[2][3]],
            view,
            scaled: [
                view[0].map(|value| value * scale_278),
                view[1].map(|value| value * scale_278),
                view[2],
                view[3],
            ],
            half_width: 0.5 * (viewport_2a0[0] - viewport_290[0]),
            half_height: 0.5 * (viewport_2a0[1] - viewport_290[1]),
            near: viewport_290[2],
            far: viewport_2a0[2],
        }
    }

    /// An object's depth: its camera-space centre depth less the radius.
    fn depth(&self, centre: [f32; 3], radius: f32) -> f32 {
        transform_point(&self.view, centre)[2] - radius
    }
}

/// An accepted occluder as uploaded to VU0: the four world corners, then the
/// four edge normals and the plane normal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ListedOccluder {
    /// The corners' least camera depth.
    pub(crate) depth: f32,
    pub(crate) points: [[f32; 3]; 4],
    pub(crate) normals: [[f32; 3]; 5],
}

impl World {
    /// Called from the clip-out phase after the frustum pass, with the main
    /// camera's planes (`None` without a camera frame) and the character
    /// meshes the frustum pass kept.
    pub(super) fn occlusion_culling(
        &mut self,
        assets: &mut dyn EventAssets,
        planes: Option<&FrustumPlanes>,
        meshes: &[KeptSphere],
    ) -> io::Result<()> {
        if planes.is_none() {
            return Ok(());
        }
        let Some(frame) = self.camera_system.frame else {
            return Ok(());
        };
        // Their own camera holder makes occlusion culling skip them.
        let held = self.specified_camera_engines();
        let engines: Vec<(usize, [f32; 3], f32)> = self
            .particles
            .engines
            .iter()
            .enumerate()
            .filter(|(index, engine)| {
                engine.draw_flags & 0x449 == 0
                    && !engine.clip_out.culled
                    && !held.iter().any(|(i, _)| i == index)
            })
            .filter_map(|(index, engine)| {
                let centre = engine.clip_out.world_centre(&engine.matrix);
                let radius = engine.clip_out.radius;
                // Only a sphere the frustum pass could test this Run.
                (centre.iter().all(|value| value.is_finite())
                    && radius.is_finite()
                    && radius >= 0.0)
                    .then_some((index, centre, radius))
            })
            .collect();
        if meshes.is_empty() && engines.is_empty() {
            return Ok(());
        }
        let occluders = self.attached_occluders(assets)?;
        if occluders.is_empty() {
            return Ok(());
        }
        let (low, high) = self.shown_window(frame.viewport_290, frame.viewport_2a0);
        let camera = OcclusionCamera::new(&frame.world, low, high, frame.scale_x);
        let (listed, nearest) = make_occluder_list(&occluders, &camera);
        if listed.is_empty() {
            return Ok(());
        }
        for sphere in meshes {
            if !hidden(&listed, nearest, &camera, sphere.centre, sphere.radius) {
                continue;
            }
            if let Some(mesh) = self
                .actors
                .get_mut(sphere.actor)
                .and_then(|actor| actor.clip_out_list.as_mut())
                .and_then(|list| list.meshes.get_mut(sphere.mesh))
            {
                mesh.culled = true;
            }
        }
        for (index, centre, radius) in engines {
            if hidden(&listed, nearest, &camera, centre, radius)
                && let Some(engine) = self.particles.engines.get_mut(index)
            {
                engine.clip_out.culled = true;
            }
        }
        Ok(())
    }

    /// The occluders of every attached map tree, in slot order. Slot 0's
    /// background Root position moves its tree's Root. Each scene's list is built
    /// once per Root shift.
    fn attached_occluders(&mut self, assets: &mut dyn EventAssets) -> io::Result<Vec<Occluder>> {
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
            let shift = shift.filter(|_| slot == 0);
            if let Some(entry) = self
                .occluder_cache
                .iter()
                .find(|entry| entry.map == map && entry.shift == shift)
            {
                occluders.extend(entry.occluders.iter().copied());
                continue;
            }
            let mut list = Vec::new();
            if let Some(package) = assets.map_scene_package(map)? {
                tree_occluders(&package, shift, &mut list);
            }
            occluders.extend(list.iter().copied());
            if self.occluder_cache.len() >= 16 {
                self.occluder_cache.remove(0);
            }
            self.occluder_cache.push(OccluderCacheEntry {
                map,
                shift,
                occluders: std::sync::Arc::new(list),
            });
        }
        Ok(occluders)
    }

    /// The kicker's culling for map objects: the view frustum's planes (the
    /// frame's camera matrix planes as `clip_out_planes`) and the occluder
    /// list (built over every attached tree's occluders in slot order). None
    /// without a main camera.
    pub(super) fn object_culling(&self, assets: &mut dyn EventAssets) -> Option<ObjectCulling> {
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
                tree_occluders(&package, shift.filter(|_| slot == 0), &mut occluders);
            }
        }
        let (low, high) = self.shown_window(frame.viewport_290, frame.viewport_2a0);
        let camera = OcclusionCamera::new(&frame.world, low, high, frame.scale_x);
        let (listed, nearest) = make_occluder_list(&occluders, &camera);
        Some(ObjectCulling {
            planes,
            camera,
            listed,
            nearest,
        })
    }

    /// The displayed map's first-tree node worlds at this Run's frame, from a
    /// copy of the pose state so the map's own stored channels stay put.
    pub(super) fn map_tree0_node_worlds(
        &self,
        assets: &mut dyn EventAssets,
        map: u32,
    ) -> Option<Vec<Option<Matrix>>> {
        let mut scratch = self.map.background_pose.clone();
        let frame = self.map.animation.evaluated_frame();
        let day = self.map.background_phase().ok()?;
        assets
            .background_node_worlds(
                map,
                frame,
                day,
                &self.map.object_animation.frames,
                &mut scratch,
            )
            .ok()
            .flatten()
    }

    /// The culled bit (0x10) of each map wave owner's mesh. Without a main
    /// camera the walk never starts. A mesh with `flags & 0x49`, and one whose
    /// world or sphere cannot be made, keeps its bit; an instanced mesh runs
    /// while hidden, so its bit is never read. The world is the displayed
    /// map's animated first-tree world, else the authored one with slot 0's
    /// background Root position on its Root.
    pub(super) fn cull_map_wave_owners(
        &mut self,
        assets: &mut dyn EventAssets,
        planes: Option<&FrustumPlanes>,
    ) {
        if planes.is_none() {
            return;
        }
        let Some(pack) = self.map.object_display.pack.clone() else {
            return;
        };
        let owners = &pack.waves.owners;
        if owners.iter().all(|owner| owner.instanced) {
            return;
        }
        let Some(culling) = self.object_culling(assets) else {
            return;
        };
        let map = pack.map;
        let flags = self.map_wave_flags(assets, &pack);
        let animated = if self.map.displayed == Some(map) {
            self.map_tree0_node_worlds(assets, map)
        } else {
            None
        };
        let slot0 = self.map.slots.slots()[0]
            .resource
            .map(|resource| resource.map);
        let shift = self
            .map
            .root_position_before_animation()
            .filter(|_| slot0 == Some(map));
        let culled = &mut self.map.object_display.wave_culled;
        culled.resize(owners.len(), false);
        for (index, owner) in owners.iter().enumerate() {
            if owner.instanced || flags.get(index).is_some_and(|bits| bits & 0x49 != 0) {
                continue;
            }
            let animated_world = animated
                .as_ref()
                .filter(|_| owner.tree == 0)
                .and_then(|worlds| worlds.get(owner.mesh.node).copied().flatten());
            let world = match animated_world {
                Some(world) => world,
                None => {
                    let Some(mut world) = owner.static_world else {
                        continue;
                    };
                    if let Some(shift) = shift
                        .filter(|shift| Some(shift.node) == owner.root.map(|root| root as usize))
                    {
                        for (row, value) in world.iter_mut().zip(shift.position) {
                            row[3] += value;
                        }
                    }
                    world
                }
            };
            if culling.faces_away(&owner.facing, &world, |i| {
                animated
                    .as_ref()
                    .filter(|_| owner.tree == 0)
                    .and_then(|w| w.get(i as usize).copied().flatten())
            }) {
                culled[index] = true;
                continue;
            }
            let (centre, radius) = owner.sphere;
            if let Some(bit) = culling.classify(&world, centre, radius) {
                culled[index] = bit;
            }
        }
    }
}

/// The tree build's occluders of one package, in tree order.
pub(crate) fn tree_occluders(
    package: &[u8],
    shift: Option<background_vibration::RootPosition>,
    out: &mut Vec<Occluder>,
) {
    let Ok(segments) = chain::segments(package, LIMIT) else {
        return;
    };
    for segment in segments.iter().filter(|segment| segment.magic == *b"FSS\0") {
        let Ok(tree) = ssf::parse(segment, LIMIT, LIMIT) else {
            continue;
        };
        if !tree.nodes.iter().any(is_occluder) {
            continue;
        }
        let Ok(hierarchy) = tree.hierarchy() else {
            continue;
        };
        // A tree without the authored scale-flag word forces the inherit bits.
        let inherit = !tree
            .commands
            .iter()
            .any(|command| command.opcode == 4 && command.payload.get(0x1d) == Some(&1));
        for (index, node) in tree.nodes.iter().enumerate() {
            if !is_occluder(node) {
                continue;
            }
            let Some((half_width, half_depth, one_sided)) = plane_shape(package, node) else {
                continue;
            };
            let Some(world) = node_world(&tree, &hierarchy.parents, index, shift, inherit) else {
                continue;
            };
            out.push(Occluder {
                half_width,
                half_depth,
                one_sided,
                world,
            });
        }
    }
}

/// Category 0/2 nodes of the occluder type 0x1F.
fn is_occluder(node: &ssf::Node<'_>) -> bool {
    matches!(node.category(), 0 | 2) && node.node_type() == OCCLUDER_TYPE
}

/// The segment payload at the node's +8 offset, read without a magic check
/// (PLCO in every tree on the disc).
fn plane_shape(package: &[u8], node: &ssf::Node<'_>) -> Option<(f32, f32, bool)> {
    let offset = usize::try_from(node.segment_offset().ok()?).ok()?;
    let payload = package.get(offset.checked_add(16)?..)?;
    let float = |at: usize| -> Option<f32> {
        Some(f32::from_le_bytes(
            payload.get(at..at + 4)?.try_into().ok()?,
        ))
    };
    Some((float(0)?, float(4)?, *payload.get(8)? != 0))
}

/// The hierarchy matrix down the node's parent chain from its tree's Root,
/// with every node's authored channels.
pub(crate) fn node_world(
    tree: &ssf::Tree<'_>,
    parents: &[Option<usize>],
    index: usize,
    shift: Option<background_vibration::RootPosition>,
    inherit: bool,
) -> Option<Matrix> {
    let mut chain = vec![index];
    let mut current = parents.get(index).copied().flatten();
    while let Some(parent) = current {
        if chain.len() > parents.len() {
            return None;
        }
        chain.push(parent);
        current = parents.get(parent).copied().flatten();
    }
    let mut base: Option<Matrix> = None;
    let mut world = None;
    for &node_index in chain.iter().rev() {
        let node = tree.nodes.get(node_index)?;
        let (own_base, own_world) = if node.category() == 3 {
            // The runtime Root: identity rotation and scale at the background
            // Root position, if one is installed.
            let mut root = IDENTITY;
            if let Some(shift) = shift.filter(|shift| shift.node == node_index) {
                for (row, value) in root.iter_mut().zip(shift.position) {
                    row[3] = value;
                }
            }
            (root, root)
        } else {
            let flags = node.authored_render_flags().ok()?;
            make_matrix(
                created_channels(node.node_type(), node.local_transform().ok()?),
                created_channels(node.node_type(), node.pivot_transform().ok()?),
                base.as_ref(),
                if inherit {
                    flags | INHERIT_SCALE_FLAGS
                } else {
                    flags
                },
            )?
        };
        base = Some(own_base);
        world = Some(own_world);
    }
    world
}

/// The channels the tree build leaves: a light (2) keeps unit scale, type 5 none.
fn created_channels(node_type: u8, authored: ssf::TransformChannels) -> ssf::TransformChannels {
    match node_type {
        5 => ssf::TransformChannels {
            rotation: [0.0, 0.0, 0.0, 1.0],
            position: [0.0; 3],
            scale: [1.0; 3],
        },
        2 => ssf::TransformChannels {
            scale: [1.0; 3],
            ..authored
        },
        _ => authored,
    }
}

/// The hierarchy matrix as `lycoris_assets::transform::compose_node` builds it:
/// `(base, world)`, children composing with `base`.
fn make_matrix(
    local: ssf::TransformChannels,
    pivot: ssf::TransformChannels,
    parent_base: Option<&Matrix>,
    flags: u16,
) -> Option<(Matrix, Matrix)> {
    let local_rows = quaternion_rows(local.rotation, local.position);
    let mut base = parent_base.map_or(local_rows, |parent| multiply(parent, &local_rows));
    for row in base.iter_mut().take(3) {
        for (value, scale) in row.iter_mut().zip(local.scale) {
            *value *= scale;
        }
    }
    if parent_base.is_some() && flags & INHERIT_SCALE_FLAGS == 0 {
        for column in 0..3 {
            let mut square = base[0][column] * base[0][column];
            square += base[1][column] * base[1][column];
            square += base[2][column] * base[2][column];
            if square == 0.0
                && base[..3]
                    .iter()
                    .all(|row| row[column].to_bits() & 0x7fff_ffff == 0)
                && local.scale[column].is_finite()
            {
                for row in base.iter_mut().take(3) {
                    row[column] *= local.scale[column];
                }
                continue;
            }
            if square <= 0.0 || !square.is_finite() {
                return None;
            }
            let reciprocal = 1.0 / square.sqrt();
            for row in base.iter_mut().take(3) {
                row[column] *= reciprocal;
                row[column] *= local.scale[column];
            }
        }
    }
    base[3] = [0.0, 0.0, 0.0, 1.0];
    let pivot_rows = quaternion_rows(pivot.rotation, pivot.position);
    let pivot_scale = [
        [pivot.scale[0], 0.0, 0.0, 0.0],
        [0.0, pivot.scale[1], 0.0, 0.0],
        [0.0, 0.0, pivot.scale[2], 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let world = multiply(&base, &multiply(&pivot_rows, &pivot_scale));
    Some((base, world))
}

/// The occluder list: the accepted occluders in manager order and their least
/// depth.
#[allow(
    clippy::neg_cmp_op_on_partial_ord,
    reason = "c.lt.s keeps an unordered depth"
)]
pub(crate) fn make_occluder_list(
    occluders: &[Occluder],
    camera: &OcclusionCamera,
) -> (Vec<ListedOccluder>, f32) {
    let mut listed = Vec::new();
    let mut nearest = FAR_DEPTH;
    if occluders.len() >= OCCLUDER_CAPACITY {
        return (listed, nearest);
    }
    for occluder in occluders {
        // One nearer than the near distance is dropped.
        if let Some(entry) = make_occluder(occluder, camera)
            && !(entry.depth < camera.near)
        {
            if entry.depth < nearest {
                nearest = entry.depth;
            }
            listed.push(entry);
        }
        if listed.len() >= LISTED_CAPACITY {
            break;
        }
    }
    (listed, nearest)
}

/// Makes one occluder. `None` is a rejected occluder.
#[allow(
    clippy::neg_cmp_op_on_partial_ord,
    reason = "the c.le.s/bc1t outcode branches send unordered values outside"
)]
fn make_occluder(occluder: &Occluder, camera: &OcclusionCamera) -> Option<ListedOccluder> {
    let (w, h) = (occluder.half_width, occluder.half_depth);
    // The plane quad through the world matrix (micro 0x3E's columns).
    let points = [[-w, 0.0, -h], [w, 0.0, -h], [w, 0.0, h], [-w, 0.0, h]]
        .map(|corner| transform_point(&occluder.world, corner));
    let eye = camera.eye;
    // VOPMULA/VOPMSUB: the four planes through the eye and an edge, then the
    // quad's own plane.
    let mut normals = [
        cross(sub(points[1], points[0]), sub(points[0], eye)),
        cross(sub(points[2], points[1]), sub(points[1], eye)),
        cross(sub(points[3], points[2]), sub(points[2], eye)),
        cross(sub(points[0], points[3]), sub(points[3], eye)),
        cross(sub(points[0], points[1]), sub(points[2], points[0])),
    ]
    .map(normalize);
    let projected = points.map(|point| transform_point(&camera.scaled, point));
    // The camera-space face normal's z.
    let f = sub(projected[1], projected[0]);
    let g = sub(projected[2], projected[0]);
    let facing = f[0] * g[1] - g[0] * f[1];
    let mut depth = FAR_DEPTH;
    for corner in &projected {
        depth = corner[2].min(depth);
    }
    // A quad facing away flips every normal; a one-sided one is rejected.
    if !(facing <= 0.0) {
        for normal in &mut normals {
            *normal = normal.map(|value| value * -1.0);
        }
        if occluder.one_sided {
            return None;
        }
    }
    // A corner inside the window accepts; otherwise every corner outside one
    // common side rejects. The fourth corner is divided by the third's z.
    let mut common = 0x3F_u8;
    for (index, corner) in projected.iter().enumerate() {
        let divisor = if index == 3 {
            projected[2][2]
        } else {
            corner[2]
        };
        let q = vu_reciprocal(divisor);
        let (x, y, z) = (corner[0] * q, corner[1] * q, corner[2]);
        let mut code = 0_u8;
        if !(x <= camera.half_width) {
            code |= 0x01;
        } else if x < -camera.half_width {
            code |= 0x02;
        }
        if !(y <= camera.half_height) {
            code |= 0x04;
        } else if y < -camera.half_height {
            code |= 0x08;
        }
        if z < camera.near {
            code |= 0x10;
        } else if !(z <= camera.far) {
            code |= 0x20;
        }
        if code == 0 {
            common = 0;
            break;
        }
        common &= code;
    }
    (common == 0).then_some(ListedOccluder {
        depth,
        points,
        normals,
    })
}

/// The occlusion test for one listed object. Each occluder's depth gate reads
/// the first listed occluder's depth: the loop's next pointer load lands in the
/// register a `cfc2` overwrites, so the first entry's depth is kept.
pub(crate) fn hidden(
    listed: &[ListedOccluder],
    nearest: f32,
    camera: &OcclusionCamera,
    centre: [f32; 3],
    radius: f32,
) -> bool {
    let Some(first) = listed.first() else {
        return false;
    };
    let depth = camera.depth(centre, radius);
    if depth < nearest || depth < first.depth {
        return false;
    }
    listed
        .iter()
        .any(|occluder| behind(occluder, centre, radius))
}

/// VU0 micro 0x1AB: the sphere is inside the four edge planes and behind
/// the quad's plane by at least its radius; no sign flag from the five
/// `d - r` subtractions (FSSET 0, FSAND vi2 0x80).
fn behind(occluder: &ListedOccluder, centre: [f32; 3], radius: f32) -> bool {
    let terms = |point: [f32; 3], normal: [f32; 3]| -> [f32; 3] {
        std::array::from_fn(|axis| (centre[axis] - point[axis]) * normal[axis])
    };
    let [p0, p1, p2, p3] = occluder.points;
    let [n0, n1, n2, n3, n4] = occluder.normals;
    let t0 = terms(p0, n0);
    let t1 = terms(p1, n1);
    let t2 = terms(p2, n2);
    let t3 = terms(p3, n3);
    let t4 = terms(p0, n4);
    let distances = [
        (t0[0] + t0[1]) + t0[2],
        (t1[1] + t1[0]) + t1[2],
        (t2[2] + t2[0]) + t2[1],
        (t3[0] + t3[1]) + t3[2],
        (t4[1] + t4[0]) + t4[2],
    ];
    distances
        .into_iter()
        .all(|distance| !(distance - radius).is_sign_negative())
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|axis| a[axis] - b[axis])
}

/// `a × b` as VOPMULA ACC, a, b then VOPMSUB d, b, a leave it.
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - b[1] * a[2],
        a[2] * b[0] - b[2] * a[0],
        a[0] * b[1] - b[0] * a[1],
    ]
}

/// VADDAy/VMADDz then VRSQRT and VMULq: RSQRT(1, +0) saturates to MAX.
fn normalize(normal: [f32; 3]) -> [f32; 3] {
    let square = (normal[0] * normal[0] + normal[1] * normal[1]) + normal[2] * normal[2];
    let q = if square == 0.0 {
        f32::MAX
    } else {
        1.0 / square.sqrt()
    };
    normal.map(|value| value * q)
}

/// VDIV Q, vf0w, z: a zero or overflowing quotient saturates to ±MAX.
fn vu_reciprocal(z: f32) -> f32 {
    let q = 1.0 / z;
    if q.is_infinite() {
        f32::MAX.copysign(q)
    } else {
        q
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/occlusion_tests.rs"]
mod tests;
