use super::camera::{CameraCut, SessionCamera};

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CampCameraSnapshot {
    saved: SessionCamera,
}

impl CampCameraSnapshot {
    pub fn push(camera: &mut SessionCamera) -> std::io::Result<Self> {
        let mut fresh = SessionCamera::default();
        fresh.scene_map = camera.scene_map;
        fresh.display_option = camera.display_option;
        // PushCameraSystem2C1E34..64 creates, initializes and activates the
        // new camera. TransPers30B120..134 may build its matrix immediately,
        // independently of the halted background camera-controller Run.
        // This is the fresh constructor's actual pose, not the parked frame.
        fresh.frame = Some(
            fresh
                .system
                .frame(&crate::camera_runtime::TickInput::default())?,
        );
        Ok(Self {
            saved: std::mem::replace(camera, fresh),
        })
    }

    /// Reinstalls the displaced field camera. Display options are global
    /// config, so a change while camp was active remains live after Pop.
    pub fn pop(self, camera: &mut SessionCamera) {
        let current_display_option = camera.display_option;
        *camera = self.saved;
        camera.display_option = current_display_option;
    }

    /// The displaced value, for checkpoint/debug inspection.
    #[must_use]
    pub fn saved(&self) -> &SessionCamera {
        &self.saved
    }

    /// Folds the displaced camera into a checkpoint digest. `SessionCamera`
    /// has no word-level fold, and while camp runs this value is frozen, so the
    /// digest hashes its `Debug` form: float text round-trips exactly and keeps
    /// signed zero, but every NaN payload prints the same.
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        let mut hasher = lycoris_core::digest::Digest::new();
        hasher.update(format!("{:?}", self.saved).as_bytes());
        for chunk in hasher.finish().chunks_exact(4) {
            fold(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        }
    }

    /// Heap retained by the displaced camera, including camera controller,
    /// vibration, diagnostic, and bounded report Vec buffers.
    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        self.saved.system.retained_bytes()
            + self.saved.cuts.capacity() * std::mem::size_of::<CameraCut>()
            + self.saved.scene_nodes.capacity()
                * std::mem::size_of::<super::camera::SceneNodeState>()
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/camp_camera/tests.rs"]
mod tests;
