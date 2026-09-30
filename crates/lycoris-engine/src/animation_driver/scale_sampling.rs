//! Shared local hierarchy scale read and write for SAF and Command32 AutoRate.
use super::{ActorAnimation, PoseSnapshot};

impl PoseSnapshot {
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
