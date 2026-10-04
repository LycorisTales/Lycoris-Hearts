//! Renderer classes selected by the USA SSF handler at object admission.
//!
//! USA `CreateTree` 23AB20..23AC98 only dispatches SSF mesh type1 through
//! the shadow branch. CHR_ATTR byte9 bit5 sets both force-volume and
//! group-volume globals for that admission (281E24..281EC8).

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum ShadowClass {
    #[default]
    Ordinary,
    /// CSsfHandler2 request8, CProjectedShadowObject type110 (secondary111).
    Projected,
    /// CSsfHandler2 request2C, CShadowVolumeObject type120 (secondary121).
    Volume,
}

/// Immutable class qualification shared by colour and shadow consumers.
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

/// One admitted shadow object. `primary` is its own node for an independent
/// object, or the first grouped volume in the same CreateTree invocation.
/// Children are not inserted in the global object manager (23AE94..23AEB4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShadowObject {
    pub tree_offset: usize,
    pub node: usize,
    pub class: ShadowClass,
    pub primary: usize,
}

/// Retained actor-side CreateTree facts. Empty objects are a factual empty
/// handler; inspection has no publication and resolves its source tree.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ShadowPublication {
    pub registration: u64,
    pub sorted_at_map_attach: bool,
    pub objects: Vec<ShadowObject>,
}

/// The local first-primary pointer remains set when command11 is switched
/// off and on again. It resets only on another CreateTree (23A54C..554).
#[derive(Debug, Default, Clone, Copy)]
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
    fn usa_mesh_class_depends_on_admission_force_and_source_type() {
        assert_eq!(shadow_class(1, 0x80, false), ShadowClass::Projected);
        assert_eq!(shadow_class(1, 0x80, true), ShadowClass::Volume);
        assert_eq!(shadow_class(1, 0x4000, false), ShadowClass::Volume);
        assert_eq!(shadow_class(1, 0, true), ShadowClass::Ordinary);
        assert_eq!(shadow_class(8, 0x4080, true), ShadowClass::Ordinary);
    }

    #[test]
    fn usa_group_toggle_retains_first_volume_and_excludes_projected_children() {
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
