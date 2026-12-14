//! Shared local hierarchy scale read and write for SAF and Command32 AutoRate.
use super::{ActorAnimation, PoseSnapshot};

impl PoseSnapshot {
    /// Character placement sets the root position and posture; the model
    /// object's stored scale sets its scale. Apply it once before posing children,
    /// without importing category 3's authored PRS.
    pub(crate) fn scale_runtime_root(
        &self,
        mut root: crate::dynamics::Matrix,
    ) -> crate::dynamics::Matrix {
        let Some(root_scale) = self.runtime_root_scale() else {
            return root;
        };
        for row in root.iter_mut().take(3) {
            for (value, scale) in row.iter_mut().take(3).zip(root_scale) {
                *value *= scale;
            }
        }
        root
    }

    /// The stored scale [`Self::scale_runtime_root`] applies, if any.
    pub(crate) fn runtime_root_scale(&self) -> Option<[f32; 3]> {
        self.runtime_root
            .and_then(|node| self.entries.get(node))
            .map(|local| local.scale)
    }

    pub(crate) fn set_portrait_scale(&mut self, scale: Option<[f32; 3]>) {
        if let Some(node) = self.runtime_root {
            self.set_node_transform(node as u32, None, None, Some(scale.unwrap_or([1.0; 3])));
        }
    }

    /// Object setters update the same stored local fields a subsequent SAF
    /// sample reads. Later authored per-axis writes can overwrite these values.
    pub(crate) fn set_node_transform(
        &mut self,
        node: u32,
        position: Option<[f32; 3]>,
        rotation: Option<[f32; 4]>,
        scale: Option<[f32; 3]>,
    ) -> bool {
        if self.names.is_empty() {
            return false;
        }
        let Some(entry) = self.entries.get_mut(node as usize) else {
            return false;
        };
        if let Some(value) = position {
            entry.position = value;
        }
        if let Some(value) = rotation {
            entry.rotation = value;
        }
        if let Some(value) = scale {
            entry.scale = value;
        }
        entry.stamped = true;
        true
    }
    pub(crate) fn node_scale(&self, node: u32) -> Option<[f32; 3]> {
        (!self.names.is_empty())
            .then(|| self.entries.get(node as usize).map(|entry| entry.scale))
            .flatten()
    }

    pub(crate) fn set_node_scale(&mut self, node: u32, value: [f32; 3]) -> bool {
        if self.names.is_empty() {
            return false;
        }
        let Some(entry) = self.entries.get_mut(node as usize) else {
            return false;
        };
        entry.scale = value;
        entry.stamped = true;
        true
    }
}

impl ActorAnimation {
    pub(crate) fn node_scale(&self, node: u32) -> Option<[f32; 3]> {
        self.applied.node_scale(node)
    }

    pub(crate) fn set_node_scale(&mut self, node: u32, value: [f32; 3]) -> bool {
        self.applied.set_node_scale(node, value)
    }
}
