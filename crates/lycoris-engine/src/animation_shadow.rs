//! Renderer classes the SSF handler selects when an object is created.
//!
//! Only SSF mesh type 1 goes through the shadow branch when a tree is built.
//! CHR_ATTR byte 9 bit 5 sets both the force-volume and the group-volume
//! switches for that tree build.

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub enum ShadowClass {
    #[default]
    Ordinary,
    /// A projected shadow: handler request 8, object type 110 (secondary 111).
    Projected,
    /// A shadow volume: handler request 0x2C, object type 120 (secondary 121).
    Volume,
}

/// Shadow class of a node, shared by colour and shadow consumers.
/// `flags` is the actual SSF+1C word, not a draw/material flag.
#[must_use]
pub const fn shadow_class(source_node_type: u8, flags: u32, force_volume: bool) -> ShadowClass {
    if source_node_type != 1 || flags & 0x4080 == 0 {
        ShadowClass::Ordinary
    } else if force_volume || flags & 0x4000 != 0 {
        ShadowClass::Volume
    } else {
        ShadowClass::Projected
    }
}

/// One created shadow object. `primary` is its own node for an independent
/// object, or the first grouped volume in the same tree build. Children are
/// not inserted in the global object manager.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ShadowObject {
    pub tree_offset: usize,
    pub node: usize,
    pub class: ShadowClass,
    pub primary: usize,
}

/// Actor-side tree-build facts kept after the build. Empty objects are a factual empty
/// handler; inspection has no publication and resolves its source tree.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ShadowPublication {
    pub registration: u64,
    pub sorted_at_map_attach: bool,
    pub objects: Vec<ShadowObject>,
    /// Handler ordinals of linked sources excluded from this picture.
    pub rejected_sources: Vec<u32>,
}

/// The local first-primary pointer remains set when command 11 is switched
/// off and on again. It resets only on another tree build.
#[derive(Debug, Default, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ShadowAdmission {
    primary: Option<usize>,
}

impl ShadowAdmission {
    #[must_use]
    pub fn admit(
        &mut self,
        tree_offset: usize,
        node: usize,
        class: ShadowClass,
        group_volume: bool,
    ) -> ShadowObject {
        let primary = if class == ShadowClass::Volume && group_volume {
            *self.primary.get_or_insert(node)
        } else {
            node
        };
        ShadowObject {
            tree_offset,
            node,
            class,
            primary,
        }
    }
}

#[must_use]
pub fn admitted_objects(model: &crate::animation_colour::ModelColourState) -> Vec<ShadowObject> {
    use crate::animation_colour::ColourDestination;
    let mut trees = std::collections::BTreeMap::<usize, ShadowAdmission>::new();
    model
        .layout
        .nodes
        .iter()
        .filter_map(|node| {
            if !matches!(node.destination, ColourDestination::Mesh(_)) {
                return None;
            }
            let class = shadow_class(
                node.source_node_type,
                node.render_flags,
                model.force_shadow_volume,
            );
            if class == ShadowClass::Ordinary {
                return None;
            }
            Some(trees.entry(node.object.tree_offset).or_default().admit(
                node.object.tree_offset,
                node.object.node,
                class,
                model.force_shadow_volume || node.source_group_shadow_volume,
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_toggle_retains_first_volume_and_excludes_projected_children() {
        let mut admission = ShadowAdmission::default();
        assert_eq!(
            admission
                .admit(128, 1, ShadowClass::Projected, true)
                .primary,
            1
        );
        assert_eq!(
            admission.admit(128, 2, ShadowClass::Volume, true).primary,
            2
        );
        assert_eq!(
            admission.admit(128, 3, ShadowClass::Volume, false).primary,
            3
        );
        assert_eq!(
            admission.admit(128, 4, ShadowClass::Volume, true).primary,
            2
        );
        assert_eq!(
            ShadowAdmission::default()
                .admit(256, 4, ShadowClass::Volume, true)
                .primary,
            4
        );
    }
}
