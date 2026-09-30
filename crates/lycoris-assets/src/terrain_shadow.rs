//! Scoped bridge from shadow samples to persistent background terrain queries.
use crate::landscape::{BackgroundQuery, BackgroundSelection, TerrainInstance, TerrainScene};
use std::io;

/// Static attached FPS center, before the object's world transform. A suppressed
/// attachment yields None: the engine's global fallback is a different source,
/// and must not be silently replaced with a local origin.
pub fn authored_bounding_center(
    node: &lycoris_formats::ssf::Node<'_>,
    segments: &[lycoris_formats::chain::Segment<'_>],
) -> io::Result<Option<[f32; 3]>> {
    if node.volume_shadow_parameters()?.is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "bounding source is not a shadow FSS node",
        ));
    }
    if node.suppresses_spf_attach()? {
        return Ok(None);
    }
    let index = node
        .referenced_segment(segments)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "shadow mesh segment missing"))?;
    lycoris_formats::fps::bounding_center(&segments[index]).map(Some)
}

/// Resolve the static loader's shadow mesh attachment. Runtime handler changes
/// must instead supply the currently attached segment. A suppressed attachment
/// leaves the engine's initialized probe offset at zero.
pub fn authored_probe_y_offset(
    node: &lycoris_formats::ssf::Node<'_>,
    segments: &[lycoris_formats::chain::Segment<'_>],
) -> io::Result<f32> {
    if node.volume_shadow_parameters()?.is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "probe source is not a shadow FSS node",
        ));
    }
    if node.suppresses_spf_attach()? {
        return Ok(0.);
    }
    let index = node
        .referenced_segment(segments)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "shadow mesh segment missing"))?;
    lycoris_formats::fps::shadow_probe_y_offset(&segments[index])
}

#[derive(Debug, Clone, Copy)]
pub struct ShadowSceneObjects<Id> {
    pub caster: Id,
    pub shadow: Id,
}

pub struct SelectedProjection {
    pub manager_light_index: usize,
    pub prepared: crate::shadow::PreparedProjection,
}

/// Current posed world-space source mesh, before volume extrusion. The owner
/// supplies the attached FPS used for bounds alongside its matching geometry.
pub struct VolumeGeometryInput<'a, 'data> {
    pub attached_mesh: Option<&'a lycoris_formats::chain::Segment<'data>>,
    pub world_positions: &'a [[f32; 3]],
    pub triangles: &'a [[u32; 3]],
    pub max_triangles: usize,
}

pub struct SelectedVolumeGeometry {
    pub projection: SelectedProjection,
    /// Closed prism triangle-list vertices in world space. Empty on colour
    /// suppression; clip-space conversion and ordered GPU submission follow.
    pub vertices: Vec<[f32; 3]>,
}

/// Immutable row output, captured before the next light can change volume
/// colour state. Counter setup remains a separate renderer/manager input.
pub struct PreparedVolumeDraw {
    pub geometry: SelectedVolumeGeometry,
    pub rgb: [u8; 3],
    pub alpha: u8,
}

/// Borrowed decoded geometry bound to a live volume identity. The scene must
/// have been instantiated from the same package/tree as the assembly instance.
/// Scene volume lookup establishes the explicit loader class; flags do not.
pub struct BoundVolumeInstance<'a, 'data> {
    shadow: crate::terrain_scene::ObjectId,
    instance: &'a crate::assembly::Instance<'data>,
    mesh: &'a lycoris_formats::chain::Segment<'data>,
}

impl<'a, 'data> BoundVolumeInstance<'a, 'data> {
    pub fn bind(
        instance: &'a crate::assembly::Instance<'data>,
        segments: &'a [lycoris_formats::chain::Segment<'data>],
        scene: &crate::terrain_scene::StaticTerrainScene,
    ) -> io::Result<Self> {
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "volume attachment source mismatch",
            )
        };
        let source = instance.attachment.ok_or_else(invalid)?;
        let tree_segment = segments.get(source.tree_segment).ok_or_else(invalid)?;
        let tree = lycoris_formats::ssf::parse(tree_segment, 65536, 65536)?;
        let node = tree.nodes.get(source.node).ok_or_else(invalid)?;
        if node.referenced_segment(segments)? != Some(instance.segment_index)
            || node.shadow_flags()? != instance.shadow_flags
            || node.volume_shadow_parameters()? != instance.shadow_parameters
            || node.suppresses_spf_attach()?
        {
            return Err(invalid());
        }
        let shadow = scene.object_id(source.node)?;
        let loaded = scene.volume(shadow)?;
        if Some(loaded.projection.parameters) != instance.shadow_parameters {
            return Err(invalid());
        }
        let mesh = segments.get(instance.segment_index).ok_or_else(invalid)?;
        lycoris_formats::fps::bounding_center(mesh)?;
        Ok(Self {
            shadow,
            instance,
            mesh,
        })
    }
}

/// Scene values not supplied by the volume constructor or FSS parameters.
pub struct ProjectionInputs {
    pub probe_y_offset: f32,
    pub object_78: f32,
    pub camera_278: f32,
}

impl ProjectionInputs {
    /// Prepare inputs for an ordinary culling update of a loaded volume using
    /// its currently attached FPS. None is the engine's unattached fallback.
    /// Caller must handle skipped culling and flag 0x400 separately by retaining
    /// or copying +0x78; do not recompute these inputs unconditionally per frame.
    pub fn from_attached_mesh(
        scene: &crate::terrain_scene::StaticTerrainScene,
        shadow: crate::terrain_scene::ObjectId,
        mesh: Option<&lycoris_formats::chain::Segment<'_>>,
        camera: &crate::shadow::PreparedShadowCamera,
    ) -> io::Result<Self> {
        scene.volume(shadow)?;
        let (center, probe_y_offset) = match mesh {
            Some(mesh) => (
                Some(lycoris_formats::fps::bounding_center(mesh)?),
                lycoris_formats::fps::shadow_probe_y_offset(mesh)?,
            ),
            None => (None, 0.),
        };
        Ok(Self {
            probe_y_offset,
            object_78: scene.bounding_center_depth(shadow, center, &camera.culling_transform)?,
            camera_278: camera.scale_278,
        })
    }
}

/// Current caster/manager controls, after the scene's lighting gates have passed.
pub struct VolumeLightingInputs {
    pub caster_mask: u32,
    pub hemisphere: bool,
    pub max_manager_lights: usize,
    pub global_shadow_limit: u8,
    pub base_shadow_rate: f32,
}

pub struct VolumeManagerInputs {
    pub cone_culling: bool,
    pub hemisphere: bool,
    pub max_manager_lights: usize,
    pub global_shadow_limit: u8,
}

impl VolumeManagerInputs {
    pub fn initial(max_manager_lights: usize) -> Self {
        Self {
            cone_culling: true,
            hemisphere: false,
            max_manager_lights,
            global_shadow_limit: 4,
        }
    }
}

impl TerrainHeightProvider<'_, '_, '_, crate::terrain_scene::StaticTerrainScene> {
    pub fn prepare_bound_scene_lighting(
        &mut self,
        bound: &BoundVolumeInstance<'_, '_>,
        lights: &[crate::lights::PreparedLight],
        controls: VolumeManagerInputs,
    ) -> io::Result<crate::lights::PreparedShadowLights> {
        let loaded = self.scene.volume(bound.shadow)?;
        let caster = loaded.caster;
        // PrepareForRendering0x243934 reads the volume's retained +0x840.
        let base_shadow_rate = loaded.projection.colour_rate;
        let caster_mask = self.scene.light_mask(caster)?;
        self.prepare_bound_volume_lighting(
            bound,
            lights,
            VolumeLightingInputs {
                caster_mask,
                hemisphere: controls.hemisphere,
                max_manager_lights: controls.max_manager_lights,
                global_shadow_limit: controls.global_shadow_limit,
                base_shadow_rate,
            },
        )
    }

    pub fn prepare_bound_volume_draw(
        &mut self,
        bound: &BoundVolumeInstance<'_, '_>,
        selection: &crate::lights::PreparedShadowLights,
        row: usize,
        cameras: &crate::camera_store::CameraStore,
        max_triangles: usize,
    ) -> io::Result<Option<PreparedVolumeDraw>> {
        let geometry =
            self.prepare_bound_camera_volume(bound, selection, row, cameras, max_triangles)?;
        if geometry.projection.prepared.projection.is_none() {
            return Ok(None);
        }
        let state = &self.scene.volume(bound.shadow)?.projection;
        Ok(Some(PreparedVolumeDraw {
            rgb: state.parameters.colour_rgb,

            alpha: crate::shadow::resolve_alpha(state.final_colour_rate()?)?,
            geometry,
        }))
    }

    /// Select current light rows for the bound instance's checked loaded caster.
    pub fn prepare_bound_volume_lighting(
        &mut self,
        bound: &BoundVolumeInstance<'_, '_>,
        lights: &[crate::lights::PreparedLight],
        inputs: VolumeLightingInputs,
    ) -> io::Result<crate::lights::PreparedShadowLights> {
        self.prepare_loaded_volume_lighting(bound.shadow, lights, inputs)
    }

    /// Prepare all decoded meshes of one bound volume with a single plane/colour
    /// update. Bound IDs are checked against the current scene before mutation.
    pub fn prepare_bound_camera_volume(
        &mut self,
        bound: &BoundVolumeInstance<'_, '_>,
        selection: &crate::lights::PreparedShadowLights,
        row: usize,
        cameras: &crate::camera_store::CameraStore,
        max_triangles: usize,
    ) -> io::Result<SelectedVolumeGeometry> {
        self.scene.volume(bound.shadow)?;
        let camera = cameras.prepare_active()?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::WouldBlock, "volume needs active camera")
        })?;
        let count = bound
            .instance
            .prepared
            .meshes
            .iter()
            .try_fold(0usize, |count, mesh| {
                count
                    .checked_add(mesh.geometry.triangles.len())
                    .filter(|&n| n <= max_triangles)
                    .ok_or_else(|| io::Error::other("bound volume triangle budget"))
            })?;
        let capacity = count
            .checked_mul(24)
            .ok_or_else(|| io::Error::other("bound volume size overflow"))?;
        let mut vertices = Vec::new();
        vertices
            .try_reserve_exact(capacity)
            .map_err(io::Error::other)?;
        let inputs = ProjectionInputs::from_attached_mesh(
            self.scene,
            bound.shadow,
            Some(bound.mesh),
            &camera,
        )?;
        let projection = self.prepare_loaded_volume(bound.shadow, selection, row, inputs)?;
        if let Some(flatten) = &projection.prepared.projection {
            for mesh in &bound.instance.prepared.meshes {
                vertices.extend(crate::shadow::volume_vertices(
                    &mesh.geometry.positions,
                    &mesh.geometry.triangles,
                    flatten,
                    max_triangles,
                )?);
            }
        }
        Ok(SelectedVolumeGeometry {
            projection,
            vertices,
        })
    }

    /// Ordinary culling -> plane/colour preparation -> closed volume geometry
    /// using the manager's current selected camera. Camera/mesh diagnostics
    /// precede persistent plane changes. A later extrusion failure retains the
    /// plane/colour update, matching the existing preparation phase boundary.
    /// Skipped culling and flag 0x400 require the explicit-input path instead.
    pub fn prepare_camera_volume_geometry(
        &mut self,
        shadow: crate::terrain_scene::ObjectId,
        selection: &crate::lights::PreparedShadowLights,
        row: usize,
        cameras: &crate::camera_store::CameraStore,
        geometry: VolumeGeometryInput<'_, '_>,
    ) -> io::Result<SelectedVolumeGeometry> {
        let camera = cameras.prepare_active()?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::WouldBlock, "volume needs an active camera")
        })?;
        if geometry.triangles.len() > geometry.max_triangles {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "shadow source triangle budget",
            ));
        }
        let inputs = ProjectionInputs::from_attached_mesh(
            self.scene,
            shadow,
            geometry.attached_mesh,
            &camera,
        )?;
        let projection = self.prepare_loaded_volume(shadow, selection, row, inputs)?;
        let vertices = match &projection.prepared.projection {
            Some(flatten) => crate::shadow::volume_vertices(
                geometry.world_positions,
                geometry.triangles,
                flatten,
                geometry.max_triangles,
            )?,
            None => Vec::new(),
        };
        Ok(SelectedVolumeGeometry {
            projection,
            vertices,
        })
    }

    pub fn prepare_loaded_volume_lighting(
        &mut self,
        shadow: crate::terrain_scene::ObjectId,
        lights: &[crate::lights::PreparedLight],
        inputs: VolumeLightingInputs,
    ) -> io::Result<crate::lights::PreparedShadowLights> {
        let caster = self.scene.volume(shadow)?.caster;
        let position = self.scene.world_position(caster)?;
        let rows = crate::lights::prepare_object(
            lights,
            inputs.caster_mask,
            position,
            inputs.hemisphere,
            inputs.max_manager_lights,
        )?;
        self.select_loaded_volume_lights(
            shadow,
            lights,
            &rows,
            inputs.global_shadow_limit,
            inputs.base_shadow_rate,
        )
    }

    /// Select from the caster's already prepared light rows, using this loaded
    /// shadow's world height and authored limit. Rows must belong to the loaded
    /// caster; obtaining its lighting sample and manager cache remains the scene
    /// owner's responsibility. Returned rows also drive secondary allocation.
    pub fn select_loaded_volume_lights(
        &mut self,
        shadow: crate::terrain_scene::ObjectId,
        lights: &[crate::lights::PreparedLight],
        caster_rows: &[crate::lights::SelectedLight],
        global_limit: u8,
        base_rate: f32,
    ) -> io::Result<crate::lights::PreparedShadowLights> {
        let loaded = self.scene.volume(shadow)?;
        let node_limit = loaded.projection.parameters.max_shadows;
        // Validate the retained caster even when the row set is empty.
        self.scene.flags(loaded.caster)?;
        let shadow_y = self.scene.world_position(shadow)?[1];
        crate::lights::prepare_shadow_rows(
            lights,
            caster_rows,
            shadow_y,
            node_limit,
            global_limit,
            base_rate,
        )
    }

    /// Resolve the loaded volume's caster and defaults, prepare against its own
    /// identity, and retain the resulting plane/colour for subsequent calls.
    pub fn prepare_loaded_volume(
        &mut self,
        shadow: crate::terrain_scene::ObjectId,
        selection: &crate::lights::PreparedShadowLights,
        row: usize,
        inputs: ProjectionInputs,
    ) -> io::Result<SelectedProjection> {
        let loaded = self.scene.volume(shadow)?;
        let caster = loaded.caster;
        let parameters = loaded.projection.parameters;
        let current_plane = loaded.projection.plane;
        let runtime = loaded.projection.plane_runtime(
            [0.; 3],
            inputs.probe_y_offset,
            inputs.object_78,
            inputs.camera_278,
        );
        let prepared = self.prepare_selected_shadow(
            &parameters,
            current_plane,
            selection,
            row,
            ShadowSceneObjects { caster, shadow },
            runtime,
        )?;
        self.scene
            .apply_volume_projection(shadow, &prepared.prepared)?;
        Ok(prepared)
    }
}

pub struct TerrainHeightProvider<'scope, 'landscape, 'data, S: TerrainScene> {
    pub terrain: &'scope mut TerrainInstance<'landscape, 'data, S::ObjectId>,
    pub scene: &'scope mut S,
    pub query_object: Option<S::ObjectId>,
    pub enabled: bool,
    pub max_triangles_per_group: usize,
    /// The background cache is shared by successive samples and consumers.
    pub cache: &'scope mut Option<BackgroundSelection>,
}

impl<S: TerrainScene> TerrainHeightProvider<'_, '_, '_, S> {
    /// Prepare one selected row against its actual shadow object. The scene
    /// owner must instantiate/resolve secondary shadow objects before this call.
    /// Caster world position supplies the sample point; both height callbacks
    /// receive the shadow identity (0x24315C and 0x243244), not the caster.
    pub fn prepare_selected_shadow(
        &mut self,
        parameters: &lycoris_formats::ssf::VolumeShadowParameters,
        current_plane: [f32; 4],
        selection: &crate::lights::PreparedShadowLights,
        row: usize,
        objects: ShadowSceneObjects<S::ObjectId>,
        mut plane_runtime: crate::shadow::PlaneRuntime,
    ) -> io::Result<SelectedProjection> {
        if selection.lights.len() > 4 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "shadow selection exceeds four rows",
            ));
        }
        let selected = selection.lights.get(row).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "missing selected shadow light row",
            )
        })?;
        plane_runtime.caster_position = self.scene.world_position(objects.caster)?;
        let shadow_world_position = self.scene.world_position(objects.shadow)?;
        let previous_context = self.query_object;
        self.query_object = Some(objects.shadow);
        let result = crate::shadow::prepare_projection_with_provider(
            parameters,
            current_plane,
            selected.projection,
            crate::shadow::ShadowPreparationRuntime {
                plane: plane_runtime,
                shadow_world_position,
                weight: selected.weight,
                shared_rate: selection.shared_rate,
            },
            Some(self),
        );
        self.query_object = previous_context;
        Ok(SelectedProjection {
            manager_light_index: selected.index,
            prepared: result?,
        })
    }
}

impl<S: TerrainScene> crate::shadow::HeightProvider for TerrainHeightProvider<'_, '_, '_, S> {
    fn height(&mut self, point: [f32; 3]) -> io::Result<f32> {
        let result = self.terrain.query_for_object(
            BackgroundQuery {
                point,
                top_parent_y: None,
                enabled: self.enabled,
                max_triangles_per_group: self.max_triangles_per_group,
            },
            self.query_object,
            self.scene,
        )?;
        if let Some(update) = result.cache_update {
            *self.cache = Some(update);
        }
        Ok(result.height)
    }
}
