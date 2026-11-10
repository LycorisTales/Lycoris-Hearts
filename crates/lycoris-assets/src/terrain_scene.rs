//! Static FSS terrain adapter. Animation and derived-object creation are not
//! inferred; callers supply the root state and a unique scene generation.
use crate::{
    landscape::TerrainScene,
    transform::{NodeMatrices, ScaleFlagMode},
    visibility::{self, VisibilityNode},
};
use lycoris_formats::{chain::Segment, ssf::Tree};
use std::io;

#[derive(Debug, Clone, Copy)]
pub struct ObjectId {
    generation: u64,
    index: usize,
    slot_generation: u64,
}

/// Root local channels are independent of its evaluated/pivoted world matrix.
pub struct RuntimeRoot {
    pub visibility: VisibilityNode,
    pub matrices: NodeMatrices,
    pub local_position: [f32; 3],
}

pub struct LoadedVolume {
    pub caster: ObjectId,
    pub projection: crate::shadow::VolumeShadowState,
}

/// Current renderer bounds/type supplied by rendering preparation. The scene
/// owns identity, visibility flags and masks; world-sphere preparation is external.
pub struct SceneConeObject {
    pub object: ObjectId,
    pub type_6e: u16,
    pub center: [f32; 3],
    pub radius: f32,
}

/// Retained outputs written after an object reaches the frustum sphere stage.
/// None depth means this owner has not published an accepted sphere yet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrustumObjectState {
    pub fog_67: Option<bool>,
    pub projected_center: [f32; 4],
    pub near_depth: Option<f32>,
    pub needs_clipping: bool,
}

#[derive(Debug, Clone, Copy)]
struct RendererState {
    colour: crate::renderer_colour::RendererColour,
    cached_792: u8,
    class_60: u8,
}

pub struct StaticTerrainScene {
    generation: u64,
    visibility: Vec<VisibilityNode>,
    matrices: Vec<Option<NodeMatrices>>,
    present: Vec<bool>,
    local_y: Vec<f32>,
    light_masks: Vec<Option<u32>>,
    slot_generations: Vec<u64>,
    authored_count: usize,
    max_nodes: usize,
    volumes: Vec<Option<LoadedVolume>>,
    frustum: std::collections::HashMap<usize, FrustumObjectState>,
    colours: std::collections::HashMap<usize, RendererState>,
}

impl StaticTerrainScene {
    /// Capacity-based storage retained by this checked scene owner. Hash-map
    /// entries include their control bytes and conservative alignment overhead.
    pub fn retained_bytes(&self) -> usize {
        fn vector<T>(values: &Vec<T>) -> usize {
            values.capacity().saturating_mul(std::mem::size_of::<T>())
        }
        fn table<K, V>(values: &std::collections::HashMap<K, V>) -> usize {
            if values.capacity() == 0 {
                return 0;
            }
            // Hash-map capacity is the usable entry count, not bucket count.
            // Reserve two buckets per usable entry, including controls/padding.
            values
                .capacity()
                .saturating_add(1)
                .saturating_mul(2)
                .saturating_mul(
                    std::mem::size_of::<(K, V)>().saturating_add(std::mem::align_of::<(K, V)>()),
                )
        }
        vector(&self.visibility)
            .saturating_add(vector(&self.matrices))
            .saturating_add(vector(&self.present))
            .saturating_add(vector(&self.local_y))
            .saturating_add(vector(&self.light_masks))
            .saturating_add(vector(&self.slot_generations))
            .saturating_add(vector(&self.volumes))
            .saturating_add(table(&self.frustum))
            .saturating_add(table(&self.colours))
    }

    /// Combine prepared static packages into one owner before dynamic creation.
    /// Existing destination IDs remain valid. Source IDs are never transferable;
    /// resolve imported indices using the returned offset and object_id.
    pub fn append_static(&mut self, mut source: Self) -> io::Result<usize> {
        let offset = self.present.len();
        let count = source.present.len();
        let total = offset
            .checked_add(count)
            .filter(|&n| n <= self.max_nodes)
            .ok_or_else(|| io::Error::other("combined scene node budget"))?;
        if self.generation == source.generation
            || offset != self.authored_count
            || count != source.authored_count
        {
            return Err(io::Error::other(
                "static scene append requires distinct generations and no dynamic slots",
            ));
        }
        for volume in source.volumes.iter().flatten() {
            source.checked(volume.caster)?;
        }
        self.frustum
            .try_reserve(source.frustum.len())
            .map_err(io::Error::other)?;
        self.colours
            .try_reserve(source.colours.len())
            .map_err(io::Error::other)?;
        self.visibility
            .try_reserve_exact(count)
            .map_err(io::Error::other)?;
        self.matrices
            .try_reserve_exact(count)
            .map_err(io::Error::other)?;
        self.present
            .try_reserve_exact(count)
            .map_err(io::Error::other)?;
        self.local_y
            .try_reserve_exact(count)
            .map_err(io::Error::other)?;
        self.slot_generations
            .try_reserve_exact(count)
            .map_err(io::Error::other)?;
        self.volumes
            .try_reserve_exact(count)
            .map_err(io::Error::other)?;
        for node in &mut source.visibility {
            // Offsets were bounded by the combined node budget above.
            node.parent = node.parent.map(|i| i + offset);
        }
        for volume in source.volumes.iter_mut().flatten() {
            volume.caster.index += offset;
            volume.caster.generation = self.generation;
        }
        self.light_masks
            .try_reserve_exact(count)
            .map_err(io::Error::other)?;
        self.light_masks.append(&mut source.light_masks);
        self.visibility.append(&mut source.visibility);
        self.matrices.append(&mut source.matrices);
        self.present.append(&mut source.present);
        self.local_y.append(&mut source.local_y);
        self.slot_generations.append(&mut source.slot_generations);
        self.volumes.append(&mut source.volumes);
        self.frustum.extend(
            source
                .frustum
                .into_iter()
                .map(|(index, state)| (index + offset, state)),
        );
        self.authored_count = total;
        self.colours.extend(
            source
                .colours
                .into_iter()
                .map(|(index, colour)| (index + offset, colour)),
        );
        Ok(offset)
    }

    /// Scene owner must allocate a new generation whenever replacing a scene.
    /// Only the classes [`crate::transform::composes_hierarchy_matrix`] names
    /// plus the supplied category-3 root are instantiated; each loads its
    /// visibility through [`visibility::load_object_visibility`]'s CreateTree
    /// branch (shadow-flagged type-1 objects included). `segments` is the
    /// tree's package chain, which particle-emitter records point into.
    pub fn from_tree(
        tree: &Tree<'_>,
        segments: &[Segment<'_>],
        root: RuntimeRoot,
        mode: ScaleFlagMode,
        generation: u64,
        max_nodes: usize,
        required_nodes: &[usize],
    ) -> io::Result<Self> {
        Self::from_tree_with_volumes(
            tree,
            segments,
            root,
            mode,
            generation,
            max_nodes,
            required_nodes,
            &[],
        )
    }

    /// `volume_nodes` explicitly selects the loader's volume class. Projected
    /// shadows must not enter this path merely because they share a shadow mask.
    #[allow(clippy::too_many_arguments)]
    pub fn from_tree_with_volumes(
        tree: &Tree<'_>,
        segments: &[Segment<'_>],
        root: RuntimeRoot,
        mode: ScaleFlagMode,
        generation: u64,
        max_nodes: usize,
        required_nodes: &[usize],
        volume_nodes: &[usize],
    ) -> io::Result<Self> {
        if tree.nodes.len() > max_nodes
            || volume_nodes.len() > max_nodes
            || root.visibility.parent.is_some()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "terrain scene budget or external root parent",
            ));
        }
        let count = tree.nodes.len();
        let mut needed = Vec::new();
        needed.try_reserve_exact(count).map_err(io::Error::other)?;
        needed.resize(count, false);
        for &required in required_nodes.iter().chain(volume_nodes) {
            let mut index = required;
            loop {
                let node = tree.nodes.get(index).ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "terrain required node out of range",
                    )
                })?;
                if needed[index] {
                    break;
                }
                needed[index] = true;
                if node.category() == 3 {
                    break;
                }
                let parent = node.parent()?;
                // Only earlier slots can already contain parent objects.
                if parent < 0 || parent as usize >= index {
                    break;
                }
                index = parent as usize;
            }
        }
        let mut visibility = Vec::new();
        visibility
            .try_reserve_exact(count)
            .map_err(io::Error::other)?;
        visibility.resize(count, VisibilityNode::plain_hierarchy());
        let mut handler = Vec::new();
        handler.try_reserve_exact(count).map_err(io::Error::other)?;
        handler.resize(count, None);
        for (index, node) in tree.nodes.iter().enumerate() {
            if !needed[index] {
                continue;
            }
            if node.category() == 3 {
                visibility[index] = root.visibility;
                handler[index] = Some(index);
            } else if crate::transform::composes_hierarchy_matrix(node.category(), node.node_type())
            {
                let parent = node.parent()?;
                if parent >= 0 {
                    let parent = parent as usize;
                    let parent_node = tree.nodes.get(parent).ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            "terrain scene parent out of range",
                        )
                    })?;
                    if parent < index
                        && parent_node.category() != 3
                        && !crate::transform::composes_hierarchy_matrix(
                            parent_node.category(),
                            parent_node.node_type(),
                        )
                    {
                        return Err(io::Error::new(
                            io::ErrorKind::Unsupported,
                            format!(
                                "terrain node {index} has unimplemented parent class at {parent}"
                            ),
                        ));
                    }
                }
                handler[index] = Some(index);
                if volume_nodes.contains(&index) {
                    visibility::load_volume_visibility(
                        &mut visibility,
                        index,
                        node,
                        &handler,
                        mode,
                        max_nodes,
                    )?;
                } else {
                    visibility::load_object_visibility(
                        &mut visibility,
                        index,
                        node,
                        &handler,
                        mode,
                        max_nodes,
                        visibility::emitter_payload_byte(node, segments),
                    )?;
                }
            } else {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!(
                        "terrain requires unimplemented object class at {index}: category {}, type {}, parent {}",
                        node.category(),
                        node.node_type(),
                        node.parent()?
                    ),
                ));
            }
        }
        // Build matrices from the same resolved runtime parents as visibility.
        // This preserves null forward references established during loading.
        let mut matrices = Vec::new();
        matrices
            .try_reserve_exact(count)
            .map_err(io::Error::other)?;
        matrices.resize(count, None::<NodeMatrices>);
        let mut local_y = Vec::new();
        local_y.try_reserve_exact(count).map_err(io::Error::other)?;
        local_y.resize(count, 0.0);
        let mut light_masks = Vec::new();
        light_masks
            .try_reserve_exact(count)
            .map_err(io::Error::other)?;
        light_masks.resize(count, None);
        for (index, node) in tree.nodes.iter().enumerate() {
            if handler[index].is_none() {
                continue;
            }
            if node.category() == 3 {
                matrices[index] = Some(root.matrices);
                local_y[index] = root.local_position[1];
                continue;
            }
            let parent = match visibility[index].parent {
                Some(parent) => Some(
                    matrices
                        .get(parent)
                        .and_then(Option::as_ref)
                        .ok_or_else(|| {
                            io::Error::new(
                                io::ErrorKind::InvalidData,
                                "terrain matrix parent unavailable",
                            )
                        })?
                        .base,
                ),
                None => None,
            };
            let local = node.local_transform()?;
            // CreateTree stores record +0x10 at CPolygonObject +0x590 for type 1
            // (USA 23B370) and the type-8 CLodGroup member (23B888).
            if matches!(node.node_type(), 1 | 8) && node.shadow_flags()? == 0 {
                light_masks[index] = Some(node.light_mask()?);
            }
            local_y[index] = local.position[1];
            matrices[index] = Some(crate::transform::compose_node(
                local,
                node.pivot_transform()?,
                parent.as_ref(),
                node.authored_render_flags()?,
                mode,
            )?);
        }
        let mut present = Vec::new();
        present.try_reserve_exact(count).map_err(io::Error::other)?;
        present.extend(handler.iter().map(Option::is_some));
        let mut slot_generations = Vec::new();
        slot_generations
            .try_reserve_exact(count)
            .map_err(io::Error::other)?;
        slot_generations.resize(count, 0);
        let mut volumes = Vec::new();
        volumes.try_reserve_exact(count).map_err(io::Error::other)?;
        volumes.resize_with(count, || None);
        let mut scene = Self {
            generation,
            visibility,
            matrices,
            present,
            local_y,
            light_masks,
            slot_generations,
            authored_count: count,
            max_nodes,
            volumes,
            frustum: std::collections::HashMap::new(),
            colours: std::collections::HashMap::new(),
        };
        for &index in volume_nodes {
            let node = tree.nodes.get(index).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "volume index out of range")
            })?;
            let parameters = node.volume_shadow_parameters()?.ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "missing volume parameters")
            })?;
            let caster_index = usize::try_from(parameters.caster_node).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "volume caster is absent")
            })?;
            let caster = scene.object_id(caster_index)?;
            if caster_index >= index {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "volume caster was not created before shadow",
                ));
            }
            scene.volumes[index] = Some(LoadedVolume {
                caster,
                projection: crate::shadow::VolumeShadowState::from_loaded(parameters),
            });
        }
        Ok(scene)
    }

    pub fn light_mask(&self, object: ObjectId) -> io::Result<u32> {
        self.light_masks[self.checked(object)?].ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "light mask not loaded for this object class",
            )
        })
    }

    pub fn frustum_state(&self, object: ObjectId) -> io::Result<Option<FrustumObjectState>> {
        Ok(self.frustum.get(&self.checked(object)?).copied())
    }

    /// Accepted ordinary objects alone reach67 writes. Invoke after frustum
    /// publication with the main camera's snapshot, not a per-object camera.
    pub fn publish_frustum_fog(
        &mut self,
        objects: &[(ObjectId, crate::camera::ObjectFrustumPreparation)],
        fog: &crate::camera::PreparedFogCulling,
        max_entries: usize,
    ) -> io::Result<()> {
        if objects.len() > max_entries {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "fog entry budget exceeded",
            ));
        }
        let mut updates = Vec::new();
        updates
            .try_reserve_exact(objects.len())
            .map_err(io::Error::other)?;
        let mut seen = std::collections::HashSet::new();
        seen.try_reserve(objects.len()).map_err(io::Error::other)?;
        for (id, result) in objects {
            let index = self.checked(*id)?;
            if !seen.insert(index) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "duplicate fog object",
                ));
            }
            if let crate::camera::ObjectFrustumPreparation::Sphere { sphere, .. } = result
                && let Some(value) = fog.sphere_update(sphere)?
            {
                let mut state = self.frustum.get(&index).copied().ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "fog requires published frustum state",
                    )
                })?;
                state.fog_67 = Some(value);
                updates.push((index, state));
            }
        }
        for (index, state) in updates {
            self.frustum.insert(index, state);
        }
        Ok(())
    }

    /// Resolve hierarchical parent208 fallback for the facing gate.
    pub fn facing_world(
        &self,
        object: ObjectId,
        use_parent: bool,
    ) -> io::Result<crate::skin::MatrixRows> {
        let mut index = self.checked(object)?;
        if use_parent && let Some(parent) = self.visibility[index].parent {
            index = self.checked(self.object_id(parent)?)?;
        }
        self.matrices[index]
            .as_ref()
            .map(|matrix| matrix.world)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "missing facing world matrix")
            })
    }

    pub fn initialize_renderer_colour(
        &mut self,
        object: ObjectId,
        previous_flags: u8,
        manager_byte: u8,
    ) -> io::Result<()> {
        let index = self.checked(object)?;
        self.light_mask(object)?;
        if self.volumes[index].is_some() || self.colours.contains_key(&index) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "renderer colour already initialized or unsupported class",
            ));
        }
        self.colours.try_reserve(1).map_err(io::Error::other)?;
        self.colours.insert(
            index,
            RendererState {
                colour: crate::renderer_colour::RendererColour::from_constructor(
                    previous_flags,
                    manager_byte,
                ),
                cached_792: 0,
                class_60: 0,
            },
        );
        Ok(())
    }

    pub fn renderer_colour(
        &self,
        object: ObjectId,
    ) -> io::Result<Option<crate::renderer_colour::RendererColour>> {
        Ok(self
            .colours
            .get(&self.checked(object)?)
            .map(|state| state.colour))
    }

    pub fn renderer_transparency(&self, object: ObjectId) -> io::Result<Option<(u8, u8)>> {
        Ok(self
            .colours
            .get(&self.checked(object)?)
            .map(|state| (state.cached_792, state.class_60)))
    }

    /// Publish polygon virtual4C's cache792 and class60 together with its dirty
    /// bit changes. Caller invokes this only at the actual callback stage.
    pub fn refresh_renderer_transparency(
        &mut self,
        object: ObjectId,
        payload: impl FnOnce() -> io::Result<Option<lycoris_formats::fps::TransparencyHeader>>,
    ) -> io::Result<u8> {
        let index = self.checked(object)?;
        let mut state = self.colours.get(&index).copied().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "renderer colour not initialized",
            )
        })?;
        let class = state.colour.polygon_transparency(
            self.visibility[index].object_flags,
            state.cached_792,
            payload,
        )?;
        state.cached_792 = class;
        state.class_60 = class;
        self.colours.insert(index, state);
        Ok(class)
    }

    /// Publish ordinary gate results as one checked batch. Early rejection sets
    /// bit10 without touching center/depth/clipping; skip changes nothing.
    /// Special objects require their owner handler; fade requires initialized
    /// ordinary renderer colours. Texture/fog work is external.
    pub fn publish_frustum_preparations(
        &mut self,
        objects: &[(ObjectId, crate::camera::ObjectFrustumPreparation)],
        max_entries: usize,
    ) -> io::Result<Vec<ObjectId>> {
        use crate::camera::ObjectFrustumPreparation;
        if objects.len() > max_entries {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "frustum entry budget exceeded",
            ));
        }
        let mut seen = std::collections::HashSet::new();
        seen.try_reserve(objects.len()).map_err(io::Error::other)?;
        let mut spheres = Vec::new();
        let mut colours = Vec::new();
        let mut candidates = Vec::new();
        candidates
            .try_reserve_exact(objects.len())
            .map_err(io::Error::other)?;
        colours
            .try_reserve_exact(objects.len())
            .map_err(io::Error::other)?;
        spheres
            .try_reserve_exact(objects.len())
            .map_err(io::Error::other)?;
        for (id, result) in objects {
            let index = self.checked(*id)?;
            if !seen.insert(index) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "duplicate frustum object",
                ));
            }
            match result {
                ObjectFrustumPreparation::Skipped | ObjectFrustumPreparation::Rejected => {}
                ObjectFrustumPreparation::Sphere { sphere, fade } => {
                    if sphere.class != crate::camera::SphereFrustumClass::Outside {
                        candidates.push(*id);
                    }
                    if let Some(amount) = fade {
                        let mut colour = self.colours.get(&index).copied().ok_or_else(|| {
                            io::Error::new(
                                io::ErrorKind::Unsupported,
                                "renderer colour not initialized",
                            )
                        })?;
                        colour.colour.set_auto_transparent(*amount)?;
                        colours.push((index, colour));
                    }
                    spheres.push((*id, *sphere))
                }
                ObjectFrustumPreparation::SpecialReady { local_position, .. } => {
                    if !local_position.iter().all(|v| v.is_finite()) {
                        return Err(io::Error::new(
                            io::ErrorKind::Unsupported,
                            "nonfinite special frustum position",
                        ));
                    }
                    candidates.push(*id);
                }
                ObjectFrustumPreparation::Special => {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "frustum result requires special/fade owner handler",
                    ));
                }
            }
        }
        self.frustum
            .try_reserve(objects.len())
            .map_err(io::Error::other)?;
        self.publish_frustum_spheres(&spheres, max_entries)?;
        for (index, colour) in colours {
            self.colours.insert(index, colour);
        }
        // All fallible work is complete before either category changes state.
        for (id, result) in objects {
            if matches!(result, ObjectFrustumPreparation::Rejected) {
                self.visibility[id.index].object_flags |= 0x10;
            }
            if let ObjectFrustumPreparation::SpecialReady {
                local_position,
                preserve_depth,
            } = result
            {
                let depth = if *preserve_depth {
                    self.frustum
                        .get(&id.index)
                        .and_then(|state| state.near_depth)
                } else {
                    Some(local_position[2])
                };
                self.frustum.insert(
                    id.index,
                    FrustumObjectState {
                        fog_67: self.frustum.get(&id.index).and_then(|state| state.fog_67),
                        projected_center: *local_position,
                        near_depth: depth,
                        needs_clipping: true,
                    },
                );
                self.visibility[id.index].object_flags &= !0x10;
            }
        }
        Ok(candidates)
    }

    pub fn publish_frustum_spheres(
        &mut self,
        spheres: &[(ObjectId, crate::camera::PreparedFrustumSphere)],
        max_entries: usize,
    ) -> io::Result<Vec<ObjectId>> {
        use crate::camera::SphereFrustumClass;
        if spheres.len() > max_entries {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "frustum entry budget exceeded",
            ));
        }
        let mut seen = std::collections::HashSet::new();
        seen.try_reserve(spheres.len()).map_err(io::Error::other)?;
        let mut candidates = Vec::new();
        candidates
            .try_reserve_exact(spheres.len())
            .map_err(io::Error::other)?;
        for &(id, sphere) in spheres {
            let index = self.checked(id)?;
            if !seen.insert(index)
                || !sphere
                    .projected_center
                    .into_iter()
                    .chain([sphere.near_depth, sphere.far_depth])
                    .all(f32::is_finite)
                || sphere.projected_center[3] < 0.
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid frustum publication",
                ));
            }
            if sphere.class != SphereFrustumClass::Outside {
                candidates.push(id);
            }
        }
        self.frustum
            .try_reserve(spheres.len())
            .map_err(io::Error::other)?;
        for &(id, sphere) in spheres {
            let index = id.index;
            let accepted = sphere.class != SphereFrustumClass::Outside;
            let previous_depth = self.frustum.get(&index).and_then(|state| state.near_depth);
            self.frustum.insert(
                index,
                FrustumObjectState {
                    fog_67: self.frustum.get(&index).and_then(|state| state.fog_67),
                    projected_center: sphere.projected_center,
                    near_depth: if accepted {
                        Some(sphere.near_depth)
                    } else {
                        previous_depth
                    },
                    needs_clipping: sphere.class == SphereFrustumClass::NeedsClipping,
                },
            );
            // Sphere entry initially sets rejection; accepted paths clear it.
            if accepted {
                self.visibility[index].object_flags &= !0x10;
            } else {
                self.visibility[index].object_flags |= 0x10;
            }
        }
        Ok(candidates)
    }

    pub fn update_cone_masks(
        &mut self,
        enabled: bool,
        lights: &mut [crate::lights::PreparedLight],
        objects: &[SceneConeObject],
        max_entries: usize,
        make_cone: impl FnMut(usize) -> io::Result<crate::lights::CullingCone>,
    ) -> io::Result<()> {
        self.update_cone_masks_with(lights, objects, max_entries, |lights, inputs| {
            crate::lights::prepare_cone_masks(enabled, lights, inputs, max_entries, make_cone)
        })
    }

    /// Publish using each light's retained angle and current world cache.
    pub fn update_owned_cone_masks(
        &mut self,
        enabled: bool,
        lights: &mut [crate::lights::PreparedLight],
        objects: &[SceneConeObject],
        max_entries: usize,
    ) -> io::Result<()> {
        self.update_cone_masks_with(lights, objects, max_entries, |lights, inputs| {
            crate::lights::prepare_owned_cone_masks(enabled, lights, inputs, max_entries)
        })
    }

    fn update_cone_masks_with(
        &mut self,
        lights: &mut [crate::lights::PreparedLight],
        objects: &[SceneConeObject],
        max_entries: usize,
        prepare: impl FnOnce(
            &[crate::lights::PreparedLight],
            &[crate::lights::ConeCullingObject],
        ) -> io::Result<crate::lights::ConeMasks>,
    ) -> io::Result<()> {
        if objects.len() > max_entries || lights.len() > max_entries {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "cone culling entry budget exceeded",
            ));
        }
        let mut indices = Vec::new();
        let mut inputs = Vec::new();
        indices
            .try_reserve_exact(objects.len())
            .map_err(io::Error::other)?;
        inputs
            .try_reserve_exact(objects.len())
            .map_err(io::Error::other)?;
        let mut seen = std::collections::HashSet::new();
        seen.try_reserve(objects.len()).map_err(io::Error::other)?;
        for object in objects {
            let index = self.checked(object.object)?;
            if !seen.insert(index) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "duplicate cone culling object",
                ));
            }
            indices.push(index);
            inputs.push(crate::lights::ConeCullingObject {
                flags_6c: self.visibility[index].object_flags,
                type_6e: object.type_6e,
                light_mask: self.light_mask(object.object)?,
                center: object.center,
                radius: object.radius,
            });
        }
        let masks = prepare(lights, &inputs)?;
        for (index, mask) in indices.into_iter().zip(masks.objects) {
            self.light_masks[index] = Some(mask);
        }
        for (light, mask) in lights.iter_mut().zip(masks.lights) {
            light.eligibility.group_mask = mask;
        }
        Ok(())
    }

    pub fn set_light_mask(&mut self, object: ObjectId, mask: u32) -> io::Result<()> {
        let index = self.checked(object)?;
        let retained = self.light_masks[index].as_mut().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "light mask not loaded for this object class",
            )
        })?;
        *retained = mask;
        Ok(())
    }

    pub fn volume(&self, object: ObjectId) -> io::Result<&LoadedVolume> {
        self.volumes[self.checked(object)?].as_ref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "object is not a loaded volume shadow",
            )
        })
    }

    pub fn bounding_center(
        &self,
        object: ObjectId,
        attached_center: Option<[f32; 3]>,
    ) -> io::Result<[f32; 3]> {
        let index = self.checked(object)?;
        let Some(center) = attached_center else {
            return Ok([0.; 3]);
        };
        let matrix = self.matrices[index].as_ref().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "missing object world matrix")
        })?;
        let mut result = [0.; 3];
        for (row, output) in matrix.world.iter().zip(&mut result) {
            if !row.iter().chain(center.iter()).all(|v| v.is_finite()) {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "nonfinite bounding center transform",
                ));
            }
            let mut value = row[0] * center[0];
            value += row[1] * center[1];
            value += row[2] * center[2];
            *output = value + row[3];
        }
        if !result.into_iter().all(f32::is_finite) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "nonfinite world bounding center",
            ));
        }
        Ok(result)
    }

    /// Ordinary attached polygon sphere. Missing-handler/global-sphere and
    /// volume radius overrides use separate paths. Runtime type is explicit.
    pub fn cone_object_from_fps(
        &self,
        object: ObjectId,
        type_6e: u16,
        mesh: &lycoris_formats::chain::Segment<'_>,
    ) -> io::Result<SceneConeObject> {
        let index = self.checked(object)?;
        self.light_mask(object)?;
        let world = &self.matrices[index]
            .as_ref()
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "missing object world matrix")
            })?
            .world;
        let center =
            self.bounding_center(object, Some(lycoris_formats::fps::bounding_center(mesh)?))?;

        let authored_radius = lycoris_formats::fps::shadow_probe_y_offset(mesh)?;
        let radius = authored_radius * crate::transform::bounding_radius_scale(world)?;
        if !radius.is_finite() || authored_radius < 0. {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "invalid attached sphere radius",
            ));
        }
        Ok(SceneConeObject {
            object,
            type_6e,
            center,
            radius,
        })
    }

    /// Ordinary frustum-culling branch only. Caller handles skipped objects and
    /// flag 0x400's local-position branch, and retains the returned +0x78 value.
    pub fn bounding_center_depth(
        &self,
        object: ObjectId,
        attached_center: Option<[f32; 3]>,
        culling_transform: &crate::skin::MatrixRows,
    ) -> io::Result<f32> {
        let center = self.bounding_center(object, attached_center)?;
        crate::shadow::update_shadow_depth(
            0.,
            crate::shadow::ShadowDepthUpdate::BoundingSphere {
                center,
                culling_transform,
            },
        )
    }

    pub fn apply_volume_projection(
        &mut self,
        object: ObjectId,
        prepared: &crate::shadow::PreparedProjection,
    ) -> io::Result<()> {
        let index = self.checked(object)?;
        let volume = self.volumes[index].as_mut().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "object is not a loaded volume shadow",
            )
        })?;
        volume.projection.apply_prepared(prepared);
        Ok(())
    }

    pub fn object_id(&self, index: usize) -> io::Result<ObjectId> {
        let id = ObjectId {
            generation: self.generation,
            index,
            slot_generation: *self.slot_generations.get(index).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "terrain object out of range")
            })?,
        };
        self.checked(id)?;
        Ok(id)
    }

    fn checked(&self, id: ObjectId) -> io::Result<usize> {
        if id.generation != self.generation
            || !self.present.get(id.index).copied().unwrap_or(false)
            || self.slot_generations.get(id.index).copied() != Some(id.slot_generation)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "stale or unsupported terrain object",
            ));
        }
        Ok(id.index)
    }

    /// Constructor state represented by this scene adapter (1E1440). This
    /// allocates no polygon, renderer, motion subclass or scene-manager task.
    pub fn create_plain_hierarchy(&mut self) -> io::Result<ObjectId> {
        let index = self.reserve_dynamic_hierarchy()?;
        let identity = [
            [1., 0., 0., 0.],
            [0., 1., 0., 0.],
            [0., 0., 1., 0.],
            [0., 0., 0., 1.],
        ];
        self.visibility[index] = VisibilityNode::plain_hierarchy();
        self.matrices[index] = Some(NodeMatrices {
            base: identity,
            world: identity,
        });
        self.local_y[index] = 0.;
        self.light_masks[index] = None;
        self.present[index] = true;
        self.object_id(index)
    }

    fn reserve_dynamic_hierarchy(&mut self) -> io::Result<usize> {
        let index = (self.authored_count..self.present.len()).find(|&index| !self.present[index]);
        let index = if let Some(index) = index {
            index
        } else {
            if self.present.len() >= self.max_nodes {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "terrain scene object budget exceeded",
                ));
            }
            self.visibility.try_reserve(1).map_err(io::Error::other)?;
            self.matrices.try_reserve(1).map_err(io::Error::other)?;
            self.local_y.try_reserve(1).map_err(io::Error::other)?;
            self.light_masks.try_reserve(1).map_err(io::Error::other)?;
            self.present.try_reserve(1).map_err(io::Error::other)?;
            self.slot_generations
                .try_reserve(1)
                .map_err(io::Error::other)?;
            self.volumes.try_reserve(1).map_err(io::Error::other)?;
            let index = self.present.len();
            self.visibility.push(VisibilityNode::plain_hierarchy());
            self.matrices.push(None);
            self.local_y.push(0.);
            self.light_masks.push(None);
            self.present.push(false);
            self.slot_generations.push(0);
            self.volumes.push(None);
            index
        };
        Ok(index)
    }

    /// Clone already prepared hierarchy state into a reusable dynamic slot.
    /// The polygon/mesh owner must first satisfy clone-handler/modifier gates;
    /// this operation neither creates a polygon nor increments caster references.
    pub fn clone_prepared_hierarchy(&mut self, source: ObjectId) -> io::Result<ObjectId> {
        let source = self.checked(source)?;
        let index = self.reserve_dynamic_hierarchy()?;
        self.visibility[index] = VisibilityNode::plain_hierarchy();
        let depth = self.visibility.len();
        visibility::clone_visibility(&mut self.visibility, index, source, depth)?;
        self.matrices[index] = self.matrices[source];
        self.local_y[index] = self.local_y[source];
        // Hierarchy cloning does not copy renderer parameters.
        self.light_masks[index] = None;
        self.present[index] = true;
        self.object_id(index)
    }

    pub fn retire_dynamic_hierarchy(&mut self, object: ObjectId) -> io::Result<()> {
        let index = self.checked(object)?;
        if index < self.authored_count
            || self
                .visibility
                .iter()
                .zip(&self.present)
                .any(|(node, &present)| present && node.parent == Some(index))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot retire authored terrain object or live parent",
            ));
        }
        let generation = self.slot_generations[index]
            .checked_add(1)
            .ok_or_else(|| io::Error::other("terrain slot generation exhausted"))?;
        self.present[index] = false;
        self.frustum.remove(&index);
        self.colours.remove(&index);
        self.volumes[index] = None;
        self.matrices[index] = None;
        self.visibility[index] = VisibilityNode::plain_hierarchy();
        self.slot_generations[index] = generation;
        Ok(())
    }
}

impl TerrainScene for StaticTerrainScene {
    type ObjectId = ObjectId;
    fn top_parent_y(&self, object: ObjectId) -> io::Result<f32> {
        let mut index = self.checked(object)?;
        for _ in 0..self.visibility.len() {
            match self.visibility[index].parent {
                Some(parent) => index = self.checked(self.object_id(parent)?)?,
                None => return Ok(self.local_y[index]),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "terrain parent cycle",
        ))
    }
    fn attach(&mut self, handler_index: usize, disabled: bool, local: f32) -> io::Result<ObjectId> {
        let id = self.object_id(handler_index)?;
        let index = self.checked(id)?;
        let original = self.visibility[index];
        if disabled {
            self.visibility[index].object_flags |= 0x40;
        } else {
            self.visibility[index].object_flags &= !0x40;
        }
        let depth = self.visibility.len();
        if let Err(error) = visibility::set_local(&mut self.visibility, index, local, depth) {
            self.visibility[index] = original;
            return Err(error);
        }
        Ok(id)
    }
    fn flags(&self, object: ObjectId) -> io::Result<u16> {
        Ok(self.visibility[self.checked(object)?].object_flags)
    }
    fn world_position(&mut self, object: ObjectId) -> io::Result<[f32; 3]> {
        let index = self.checked(object)?;
        let matrix = self.matrices[index]
            .as_ref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "terrain matrix missing"))?;
        Ok([matrix.world[0][3], matrix.world[1][3], matrix.world[2][3]])
    }
}
