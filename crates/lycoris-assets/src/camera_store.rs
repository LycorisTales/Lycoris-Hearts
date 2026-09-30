//! Owned camera selection state. Controller stop/blend scheduling remains external.
use crate::{
    camera::{CameraProjectionState, FrustumPlanes, PreparedFrustumCamera},
    shadow::PreparedShadowCamera,
    skin::MatrixRows,
};
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CameraId {
    generation: u64,
    index: usize,
}

#[derive(Clone)]
pub struct CameraInstance {
    pub projection: CameraProjectionState,
    pub parent: Option<crate::terrain_scene::ObjectId>,
    pub local: lycoris_formats::ssf::TransformChannels,
    pub target: CameraTarget,
    pub pivot: lycoris_formats::ssf::TransformChannels,
    pub target_roll: f32,
    pub focus_distance: f32,
    pub aperture: f32,
    pub flag_3de: u8,
    pub flag_3df: u8,
    pub flag_3e0: u8,
    pub flag_3e1: u8,
    pub field_3d4: u32,
    pub field_3d8: u8,
    pub field_3d9: u8,
    /// None requires posture/hierarchy evaluation before render preparation.
    pub world: Option<MatrixRows>,
}

#[derive(Debug, Clone, Copy)]
pub enum CameraTarget {
    None,
    Unresolved(u32),
    Scene(crate::terrain_scene::ObjectId),
}

pub struct SelectionControls {
    pub aperture: f32,
    pub focus_distance: f32,
    pub flag_3de: u8,
    pub flag_3e0: u8,
    pub flag_3e1: u8,
}

/// IDs never reuse slots within a generation. A new scene must have a new
/// generation. Tombstones count toward the bounded session camera capacity.
pub struct CameraStore {
    generation: u64,
    cameras: Vec<Option<CameraInstance>>,
    capacity: usize,
    fallback: CameraId,
    active: Option<CameraId>,
}

impl CameraStore {
    pub fn load_scene_camera(
        &mut self,
        tree: &lycoris_formats::ssf::Tree<'_>,
        node_index: usize,
        record: &lycoris_formats::camera::CameraRecord,
        scene: &crate::terrain_scene::StaticTerrainScene,
    ) -> io::Result<CameraId> {
        self.load_imported_scene_camera(tree, node_index, record, scene, 0)
    }

    /// As load_scene_camera, after append_static imported the tree at offset.
    pub fn load_imported_scene_camera(
        &mut self,
        tree: &lycoris_formats::ssf::Tree<'_>,
        node_index: usize,
        record: &lycoris_formats::camera::CameraRecord,
        scene: &crate::terrain_scene::StaticTerrainScene,
        offset: usize,
    ) -> io::Result<CameraId> {
        let resolve = |index: usize| {
            if index >= tree.nodes.len() {
                return Err(io::Error::other("camera dependency outside source tree"));
            }
            scene.object_id(
                offset
                    .checked_add(index)
                    .ok_or_else(|| io::Error::other("camera import offset overflow"))?,
            )
        };
        let node = tree.nodes.get(node_index).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "camera node outside scene")
        })?;
        let parent_index = node.parent()?;
        let parent = if parent_index >= 0 && (parent_index as usize) < node_index {
            Some(resolve(parent_index as usize)?)
        } else {
            None
        };
        let target = if record.target_node == 0 {
            CameraTarget::None
        } else {
            CameraTarget::Scene(resolve(record.target_node as usize)?)
        };
        let id = self.load_camera(node, record, parent)?;
        if let Some(camera) = self.cameras[id.index].as_mut() {
            camera.target = target;
        }
        Ok(id)
    }

    /// Evaluate a detached selected camera with its owned, generation-checked
    /// target. Failed target resolution leaves the camera dirty.
    pub fn rebuild_from_scene(
        &mut self,
        id: CameraId,
        authored_flags: u16,
        mode: crate::transform::ScaleFlagMode,
        scene: &mut crate::terrain_scene::StaticTerrainScene,
    ) -> io::Result<crate::transform::NodeMatrices> {
        use crate::landscape::TerrainScene;
        let binding = self.get(id)?.target;
        if let Some(camera) = self.cameras[id.index].as_mut() {
            camera.world = None;
        }
        let target = match binding {
            CameraTarget::None => None,
            CameraTarget::Scene(target) => Some(scene.world_position(target)?),
            CameraTarget::Unresolved(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "camera target needs scene resolution",
                ));
            }
        };
        self.rebuild_detached(id, authored_flags, mode, target)
    }

    /// FSS camera loading (0x25064C onward), for the projection/control subset
    /// represented here. Caller validates/resolves parent and target identities.
    /// A missing current basis is diagnosed; constructor defaults are not guessed.
    pub fn load_camera(
        &mut self,
        node: &lycoris_formats::ssf::Node<'_>,
        record: &lycoris_formats::camera::CameraRecord,
        parent: Option<crate::terrain_scene::ObjectId>,
    ) -> io::Result<CameraId> {
        if node.data.len() < 16 || !matches!(node.category(), 0 | 2) || node.node_type() != 3 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "not an FSS camera node",
            ));
        }
        let basis = self.active.ok_or_else(|| {
            io::Error::new(io::ErrorKind::WouldBlock, "camera load needs current basis")
        })?;
        let mut camera = self.get(basis)?.clone();
        camera.projection.apply_payload(record);
        camera.parent = parent;
        camera.target = if record.target_node == 0 {
            CameraTarget::None
        } else {
            CameraTarget::Unresolved(record.target_node)
        };
        camera.local = node.local_transform()?;
        camera.target_roll = if record.target_node != 0 {
            camera.local.rotation[0]
        } else {
            0.
        };
        camera.local.rotation = crate::camera::loaded_rotation(camera.local.rotation)?;
        camera.pivot = node.pivot_transform()?;
        camera.world = None;
        self.insert(camera)
    }

    /// Runtime channel writes invalidate the previously evaluated pose.
    pub fn set_local(
        &mut self,
        id: CameraId,
        local: lycoris_formats::ssf::TransformChannels,
    ) -> io::Result<()> {
        self.get(id)?;
        if let Some(camera) = self.cameras[id.index].as_mut() {
            camera.local = local;
            camera.world = None;
        }
        Ok(())
    }

    /// Background lookup followed by the camera-state selection phase. A scene
    /// miss/zero request uses fallback; a matched stale ID is an ownership error.
    pub fn select_from_scene(
        &mut self,
        scene: Option<(&lycoris_formats::ssf::Tree<'_>, &[Option<CameraId>])>,
        kind: u32,
        number: u32,
        controls: SelectionControls,
    ) -> io::Result<CameraId> {
        let requested = match (scene, crate::camera::requested_camera_name(kind, number)) {
            (Some((tree, handlers)), Some(name)) => {
                crate::camera::search_camera(tree, handlers, Some(&name))?
            }
            _ => None,
        };
        self.select(requested, controls)
    }

    /// Rebuild a camera after selection detached its parent. Owned local channels
    /// are current runtime values (converted at FSS load); target position
    /// must be resolved/validated by its owner. Uses retained pivot/current roll.
    pub fn rebuild_detached(
        &mut self,
        id: CameraId,
        authored_flags: u16,
        mode: crate::transform::ScaleFlagMode,
        target: Option<[f32; 3]>,
    ) -> io::Result<crate::transform::NodeMatrices> {
        self.get(id)?;
        if let Some(camera) = self.cameras[id.index].as_mut() {
            camera.world = None;
        }
        let camera = self.get(id)?;
        if camera.parent.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "camera still has a parent",
            ));
        }
        let mut matrices =
            crate::transform::compose_node(camera.local, camera.pivot, None, authored_flags, mode)?;
        if let Some(target) = target {
            crate::camera::apply_target_world(&mut matrices, target, camera.target_roll)?;
        }
        self.set_evaluated_world(id, matrices.world)?;
        Ok(matrices)
    }

    pub fn new(generation: u64, capacity: usize, fallback: CameraInstance) -> io::Result<Self> {
        if capacity == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "zero camera capacity",
            ));
        }
        let mut cameras = Vec::new();
        cameras.try_reserve(1).map_err(io::Error::other)?;
        cameras.push(Some(fallback));
        let fallback = CameraId {
            generation,
            index: 0,
        };
        Ok(Self {
            generation,
            cameras,
            capacity,
            fallback,
            active: Some(fallback),
        })
    }
    pub fn fallback(&self) -> CameraId {
        self.fallback
    }
    pub fn active(&self) -> Option<CameraId> {
        self.active
    }
    pub fn get(&self, id: CameraId) -> io::Result<&CameraInstance> {
        if id.generation != self.generation {
            return Err(stale());
        }
        self.cameras
            .get(id.index)
            .and_then(Option::as_ref)
            .ok_or_else(stale)
    }
    pub fn insert(&mut self, camera: CameraInstance) -> io::Result<CameraId> {
        if self.cameras.len() >= self.capacity {
            return Err(io::Error::new(
                io::ErrorKind::OutOfMemory,
                "camera capacity exceeded",
            ));
        }
        self.cameras.try_reserve(1).map_err(io::Error::other)?;
        let id = CameraId {
            generation: self.generation,
            index: self.cameras.len(),
        };
        self.cameras.push(Some(camera));
        Ok(id)
    }
    pub fn set_evaluated_world(&mut self, id: CameraId, world: MatrixRows) -> io::Result<()> {
        self.get(id)?;
        if !world.iter().flatten().all(|v| v.is_finite()) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "nonfinite evaluated camera",
            ));
        }
        if let Some(camera) = self.cameras[id.index].as_mut() {
            camera.world = Some(world);
        }
        Ok(())
    }

    pub fn select(
        &mut self,
        requested: Option<CameraId>,
        controls: SelectionControls,
    ) -> io::Result<CameraId> {
        let selected = requested.unwrap_or(self.fallback);
        self.get(selected)?;
        if let Some(active) = self.active {
            self.get(active)?;
        }
        if !controls.aperture.is_finite() || !controls.focus_distance.is_finite() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "nonfinite camera selection controls",
            ));
        }
        if let Some(active) = self.active
            && let Some(old) = self.cameras[active.index].as_mut()
        {
            old.pivot.position = [0.; 3];
            old.parent = None;
            old.world = None;
        }
        if let Some(camera) = self.cameras[selected.index].as_mut() {
            camera.parent = None;
            camera.projection.scale_254 = 1.;
            camera.target_roll = 0.;
            camera.aperture = controls.aperture.clamp(0.5, 44.);
            camera.focus_distance = controls.focus_distance;
            camera.flag_3de = controls.flag_3de;
            camera.flag_3df = 0;
            camera.flag_3e0 = controls.flag_3e0;
            camera.flag_3e1 = controls.flag_3e1;
            camera.field_3d4 = 1;
            camera.field_3d8 = 3;
            camera.field_3d9 = 1;
            camera.world = None;
        }
        self.active = Some(selected);
        Ok(selected)
    }
    pub fn retire(&mut self, id: CameraId) -> io::Result<()> {
        self.get(id)?;
        if id == self.fallback {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "fallback camera requires store teardown",
            ));
        }
        if self.active == Some(id) {
            self.active = None;
        }
        self.cameras[id.index] = None;
        Ok(())
    }
    pub fn prepare_active(&self) -> io::Result<Option<PreparedShadowCamera>> {
        self.evaluated_active()?
            .map(|(camera, world)| camera.projection.shadow_camera(world))
            .transpose()
    }
    pub fn prepare_active_fog(&self) -> io::Result<Option<crate::camera::PreparedFogCulling>> {
        self.active
            .map(|id| self.get(id)?.projection.fog.prepare())
            .transpose()
    }
    pub fn prepare_active_frustum(&self) -> io::Result<Option<FrustumPlanes>> {
        Ok(self.prepare_active_culling()?.map(|camera| camera.planes))
    }
    pub fn prepare_active_culling(&self) -> io::Result<Option<PreparedFrustumCamera>> {
        self.evaluated_active()?
            .map(|(camera, world)| camera.projection.prepare_frustum(world))
            .transpose()
    }
    fn evaluated_active(&self) -> io::Result<Option<(&CameraInstance, &MatrixRows)>> {
        let Some(id) = self.active else {
            return Ok(None);
        };
        let camera = self.get(id)?;
        let world = camera.world.as_ref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::WouldBlock,
                "active camera needs world evaluation",
            )
        })?;
        Ok(Some((camera, world)))
    }
}
fn stale() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "stale camera identity")
}
