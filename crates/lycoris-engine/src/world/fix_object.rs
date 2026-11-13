//! The character fix-object manager. Script command 0x3A fills one of a
//! character's four fix-object captures; the character update writes the
//! captured hierarchy object's local position and rotation every update, at
//! sub-manager priority 0x9400 (after the character differ is reflected, before
//! the display manager). Its priority word is 0x70009400, so the character
//! manager runs it only for a character whose handler is attached and drawn
//! (0x40000000), that is not clipped out without a clone chain (0x20000000) and
//! that is not halted (0x10000000).
use super::{EventAssets, World};
use crate::{
    actors::ActorId,
    camera_runtime::CharacterCapture,
    commands::{
        actor_requests::{CaptureOperation, CaptureSetup},
        actor_semantics::NodeName,
    },
    dynamics::{IDENTITY, Matrix},
    placement::{Attachment, Placement, Vector3},
};
use std::io;

const IDENTITY_QUATERNION: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

fn unsupported(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, reason)
}

/// The captured object of the owning character.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FixNode {
    /// The character's root object: a NULL name, or the category-3 object the
    /// handler binds to it. Its locals are the character's own.
    Root,
    /// One handler object, by its ordinal and raw name in the selected tree.
    Node { index: u32, name: [u8; 16] },
}

/// One 0xF0-byte fix object.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FixObject {
    /// The object's local position and rotation when bound.
    pub saved_position: [f32; 3],
    pub saved_rotation: [f32; 4],
    /// The captured node.
    pub node: Option<FixNode>,
    /// The character capture: its target, source matrix and name follow.
    pub capture: CharacterCapture,
    pub target: (u16, u16),
    pub matrix: Matrix,
    pub name: [u8; 16],
}

/// The four objects the first script command 0x3A allocates per character; they
/// are destroyed with the character.
pub type FixObjects = Box<[FixObject; 4]>;

impl Default for FixObject {
    /// A fresh fix object.
    fn default() -> Self {
        Self {
            saved_position: [0.0; 3],
            saved_rotation: IDENTITY_QUATERNION,
            node: None,
            capture: CharacterCapture::default(),
            target: (0, 0),
            matrix: IDENTITY,
            name: [0; 16],
        }
    }
}

impl FixObject {
    /// Initializes the capture. It does not write the position.
    fn initialize_capture(&mut self) {
        let position = self.capture.position_10;
        self.capture.reset();
        self.capture.position_10 = position;
        self.target = (0, 0);
        self.matrix = IDENTITY;
        self.name = [0; 16];
    }

    /// Script command 0x3A on this object. `node` is the name search's result
    /// with that object's current locals. Returns the release's
    /// position/posture restore when one is due.
    pub fn command(
        &mut self,
        node: Option<(FixNode, [f32; 3], [f32; 4])>,
        setup: &CaptureSetup,
    ) -> io::Result<Option<(FixNode, [f32; 3], [f32; 4])>> {
        // The previous object is dropped without a restore.
        if self.node.is_some() {
            self.initialize_capture();
            self.node = None;
        }
        // Bind the new object and keep its position and rotation.
        if let Some((node, position, rotation)) = node {
            self.node = Some(node);
            self.saved_position = position;
            self.saved_rotation = rotation;
        }
        // The position offset (offset or zero, rate 0.0) is stored with w 0;
        // flag byte 4 bit 6 rotates it by the source matrix.
        self.capture.offset_20 = [setup.offset.x, setup.offset.y, setup.offset.z, 0.0];
        self.capture.flags_04 =
            (self.capture.flags_04 & !0x40) | (u8::from(setup.offset_flag) << 6);
        // The Euler posture offset; flag byte 5 bit 3 selects the calculation's
        // FPU product.
        self.capture.posture_offset_40 = match setup.posture {
            Some(posture) => {
                crate::particles::frame::euler_quaternion([posture.x, posture.y, posture.z])?
            }
            None => IDENTITY_QUATERNION,
        };
        self.capture.flags_05 =
            (self.capture.flags_05 & !0x08) | (u8::from(setup.posture_flag) << 3);
        // Flag byte 6 bit 0 takes y from the background height.
        self.capture.flags_06 = (self.capture.flags_06 & !0x01) | u8::from(setup.extra_flag);
        match &setup.operation {
            CaptureOperation::Connect { target, name } => {
                // Setting the target character: halfword ids, the name (up to
                // 15 bytes, or zeroed), kind 0, flag byte 5 bit 6 clear, unit
                // matrix.
                self.target = (target.0 as u16, target.1 as u16);
                self.name = match name {
                    NodeName::Inline(bytes) | NodeName::Default(bytes) => {
                        crate::movement::connect::native_name(*bytes)
                    }
                    NodeName::None => [0; 16],
                };
                self.capture.flags_04 &= !0x03;
                self.capture.flags_05 &= !0x40;
                self.matrix = IDENTITY;
                // A life of 1.0 that flag byte 5 bit 7 never counts down, and
                // every position and posture axis.
                self.capture.life_0c = 1.0;
                self.capture.flags_05 |= 0x80;
                self.capture.enable_position(true, true, true);
                self.capture.enable_posture(true, true, true);
                Ok(None)
            }
            CaptureOperation::Release { restore_node } => {
                // Nothing is bound, so nothing is released.
                let Some(node) = self.node else {
                    return Ok(None);
                };
                let restore =
                    (*restore_node).then_some((node, self.saved_position, self.saved_rotation));
                self.initialize_capture();
                self.node = None;
                Ok(restore)
            }
            CaptureOperation::None => Ok(None),
        }
    }

    /// The capture step. `source` is the source matrix, `None` when its lookup
    /// fails; `ground` is the background height, `None` when no landscape
    /// answers. Returns flag byte 5 bit 4. The auto-rates only exist for a
    /// nonzero position-offset rate, and script command 0x3A always passes 0.0.
    pub fn capture(
        &mut self,
        source: Option<Matrix>,
        sync: f32,
        ground: &mut dyn FnMut([f32; 3]) -> io::Result<Option<f32>>,
    ) -> io::Result<bool> {
        self.capture.flags_05 &= !0x10;
        if self.capture.life_0c <= 0.0 {
            return Ok(false);
        }
        match source {
            // The source's world matrix and flag byte 5 bit 4.
            Some(matrix) => {
                self.matrix = matrix;
                self.capture.flags_05 |= 0x10;
            }
            // Unit matrix, zero position, unit posture.
            None => {
                self.matrix = IDENTITY;
                self.capture.position_10 = [0.0; 4];
                self.capture.posture_30 = IDENTITY_QUATERNION;
            }
        }
        self.calculate(ground)?;
        // Flag byte 5 bit 7 holds the life.
        if self.capture.flags_05 & 0x80 == 0 {
            self.capture.life_0c -= sync;
        }
        Ok(self.capture.flags_05 & 0x10 != 0)
    }

    /// The capture's calculation.
    fn calculate(
        &mut self,
        ground: &mut dyn FnMut([f32; 3]) -> io::Result<Option<f32>>,
    ) -> io::Result<()> {
        let matrix = self.matrix;
        let capture = &mut self.capture;
        if capture.flags_04 & 0x04 != 0 {
            let offset = if capture.flags_04 & 0x40 != 0 {
                vu_transform(&matrix, capture.offset_20)
            } else {
                [
                    capture.offset_20[0],
                    capture.offset_20[1],
                    capture.offset_20[2],
                ]
            };
            capture.position_10[0] = if capture.flags_04 & 0x08 != 0 {
                offset[0] + matrix[0][3]
            } else {
                0.0
            };
            capture.position_10[2] = if capture.flags_04 & 0x20 != 0 {
                offset[2] + matrix[2][3]
            } else {
                0.0
            };
            capture.position_10[1] = if capture.flags_04 & 0x10 != 0 {
                let mut y = matrix[1][3];
                // The background height replaces y.
                if capture.flags_06 & 1 != 0
                    && let Some(height) =
                        ground([capture.position_10[0], y, capture.position_10[2]])?
                {
                    y = height;
                }
                y + offset[1]
            } else {
                0.0
            };
        }
        if capture.flags_04 & 0x80 != 0 {
            // Quaternion from the matrix, the offset product, normalized.
            let posture = crate::dynamics::quaternion_from_matrix(&matrix);
            let product = if capture.flags_05 & 0x08 == 0 {
                vu_product(posture, capture.posture_offset_40)
            } else {
                fpu_product(capture.posture_offset_40, posture)
            };
            capture.posture_30 = crate::dynamics::normalize(product);
        }
        Ok(())
    }

    /// Hash every retained field.
    pub fn fold_digest(&self, fold: &mut dyn FnMut(u32)) {
        for value in self.saved_position.into_iter().chain(self.saved_rotation) {
            fold(value.to_bits());
        }
        match self.node {
            None => fold(0),
            Some(FixNode::Root) => fold(1),
            Some(FixNode::Node { index, name }) => {
                fold(2);
                fold(index);
                for bytes in name.as_chunks::<4>().0 {
                    fold(u32::from_le_bytes(*bytes));
                }
            }
        }
        let capture = &self.capture;
        fold(u32::from_le_bytes([
            capture.flags_04,
            capture.flags_05,
            capture.flags_06,
            0,
        ]));
        for value in std::iter::once(capture.life_0c)
            .chain(capture.position_10)
            .chain(capture.offset_20)
            .chain(capture.posture_30)
            .chain(capture.posture_offset_40)
            .chain(self.matrix.into_iter().flatten())
        {
            fold(value.to_bits());
        }
        fold(u32::from(self.target.0) | (u32::from(self.target.1) << 16));
        for bytes in self.name.as_chunks::<4>().0 {
            fold(u32::from_le_bytes(*bytes));
        }
    }
}

/// The VU0 row products of the character update and the calculation: each lane
/// sums its row in the order the ADDA/MADDA chain does.
fn vu_transform(matrix: &Matrix, vector: [f32; 4]) -> [f32; 3] {
    let row = |index: usize| -> [f32; 4] {
        std::array::from_fn(|lane| matrix[index][lane] * vector[lane])
    };
    let [x0, x1, x2, x3] = row(0);
    let [y0, y1, y2, y3] = row(1);
    let [z0, z1, z2, z3] = row(2);
    [
        ((x0 + x1) + x2) + x3,
        ((y1 + y0) + y2) + y3,
        ((z2 + z1) + z0) + z3,
    ]
}

/// The VU0 quaternion product: `this = other * this`.
fn vu_product(this: [f32; 4], other: [f32; 4]) -> [f32; 4] {
    let (a, b) = (this, other);
    let cross = [
        b[1] * a[2] - b[2] * a[1],
        b[2] * a[0] - b[0] * a[2],
        b[0] * a[1] - b[1] * a[0],
    ];
    let lane = |index: usize| (a[index] * b[3] + b[index] * a[3]) + cross[index];
    [
        lane(0),
        lane(1),
        lane(2),
        ((a[3] * b[3] - a[2] * b[2]) - a[1] * b[1]) - a[0] * b[0],
    ]
}

/// `offset * posture` on the FPU accumulator.
fn fpu_product(offset: [f32; 4], posture: [f32; 4]) -> [f32; 4] {
    let (o, q) = (offset, posture);
    [
        (o[1] * q[2] + (o[3] * q[0] + q[3] * o[0])) - o[2] * q[1],
        (o[2] * q[0] + (o[3] * q[1] + q[3] * o[1])) - o[0] * q[2],
        (o[0] * q[1] + (o[3] * q[2] + q[3] * o[2])) - o[1] * q[0],
        ((o[3] * q[3] - o[0] * q[0]) - o[1] * q[1]) - o[2] * q[2],
    ]
}

/// The captured position (w 1.0) and posture, taken into the parent object's
/// frame when the object has one.
pub fn local_from_capture(
    position: [f32; 4],
    posture: [f32; 4],
    parent: Option<Matrix>,
) -> ([f32; 3], [f32; 4]) {
    let Some(parent) = parent else {
        return ([position[0], position[1], position[2]], posture);
    };
    // vcallms 0x5A is the general matrix inverse, keeping parent scale.
    let inverse = crate::particles::math::transpose(&crate::particles::math::inverse(
        &crate::particles::math::transpose(&parent),
    ));
    let local = vu_transform(&inverse, [position[0], position[1], position[2], 1.0]);
    // Quaternion from the inverse, multiplied, normalized.
    let parent_rotation = crate::dynamics::quaternion_from_matrix(&inverse);
    (
        local,
        crate::dynamics::normalize(vu_product(posture, parent_rotation)),
    )
}

fn same_name(candidate: &[u8; 16], name: &[u8; 16]) -> bool {
    let end = |bytes: &[u8; 16]| bytes.iter().position(|byte| *byte == 0).unwrap_or(16);
    candidate[0] != 0 && candidate[..end(candidate)] == name[..end(name)]
}

impl World {
    /// Script command 0x3A after its decode (actor_semantics::command_3a) on
    /// the resolved character `id`.
    pub(super) fn fix_object_command(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        setup: &CaptureSetup,
    ) -> io::Result<bool> {
        let node = self.fix_object_node(assets, id, &setup.node)?;
        let Some(actor) = self.actors.get_mut(id) else {
            return Ok(false);
        };
        let objects = actor
            .fix_objects
            .get_or_insert_with(|| Box::new(std::array::from_fn(|_| FixObject::default())));
        let Some(object) = objects.get_mut(usize::from(setup.index)) else {
            return Ok(false);
        };
        if let Some((node, position, rotation)) = object.command(node, setup)? {
            self.fix_object_write(id, node, position, rotation);
        }
        Ok(true)
    }

    /// A name search on the handler, or the character's root object for a NULL
    /// name, with that object's current position and rotation.
    fn fix_object_node(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        name: &NodeName,
    ) -> io::Result<Option<(FixNode, [f32; 3], [f32; 4])>> {
        let name = match name {
            NodeName::Inline(bytes) | NodeName::Default(bytes) => *bytes,
            NodeName::None => return Ok(self.fix_root_locals(id)),
        };
        // Without an attached model there is no handler to search.
        let Some((file, selector)) = self
            .actors
            .get(id)
            .filter(|actor| actor.data_attached)
            .and_then(|actor| Some((actor.file?, actor.modelling_selector)))
        else {
            return Ok(None);
        };
        let Some(tree) = assets.actor_node_tree(file.disk, selector)? else {
            return Err(unsupported(
                "Command3A SearchName has no selected hierarchy to search",
            ));
        };
        let Some(index) = tree
            .0
            .iter()
            .position(|candidate| same_name(candidate, &name))
        else {
            return Ok(None);
        };
        // The category-3 object found by name is the character's root object
        // itself.
        if tree
            .1
            .get(index)
            .is_some_and(|channels| channels.runtime_root)
        {
            return Ok(self.fix_root_locals(id));
        }
        let actor = self
            .actors
            .get_mut(id)
            .ok_or_else(|| io::Error::other("Command3A character vanished during SearchName"))?;
        actor.animation.applied.prepare_nodes(&tree.0, &tree.1)?;
        let local = actor
            .animation
            .applied
            .point(index)
            .ok_or_else(|| unsupported("Command3A object has no retained local"))?;
        Ok(Some((
            FixNode::Node {
                index: u32::try_from(index).map_err(io::Error::other)?,
                name: tree.0[index],
            },
            local.position,
            local.rotation,
        )))
    }

    fn fix_root_locals(&self, id: ActorId) -> Option<(FixNode, [f32; 3], [f32; 4])> {
        let actor = self.actors.get(id)?;
        let posture = actor.local_posture();
        Some((
            FixNode::Root,
            actor.local_position().as_array(),
            crate::dynamics::root_quaternion([posture.pitch, posture.yaw, posture.roll]),
        ))
    }

    /// The object's position and posture setters. False when a Node no longer
    /// belongs to the attached model: the fix object then still points at the
    /// freed object.
    fn fix_object_write(
        &mut self,
        id: ActorId,
        node: FixNode,
        position: [f32; 3],
        rotation: [f32; 4],
    ) -> bool {
        let Some(actor) = self.actors.get_mut(id) else {
            return false;
        };
        match node {
            FixNode::Root => {
                actor.set_local_position(Vector3::new(position[0], position[1], position[2]));
                let matrix = crate::dynamics::quaternion_rows(rotation, [0.0; 3]);
                actor.set_local_posture(Placement::from_matrix(&matrix).posture);
                true
            }
            FixNode::Node { index, name } => {
                if !actor.data_attached
                    || actor.animation.applied.raw_name(index as usize) != Some(name)
                    || !actor.animation.applied.set_node_transform(
                        index,
                        Some(position),
                        Some(rotation),
                        None,
                    )
                {
                    return false;
                }
                for graph in self
                    .attach_graphs
                    .iter_mut()
                    .filter(|graph| graph.actor == id)
                {
                    graph.posed_this_run = false;
                }
                true
            }
        }
    }

    /// The capture source, kind 0 (the only kind setting the target leaves):
    /// the character class lookup, then the named object or the character's
    /// root object, through the current parent chain. Flag byte 5 bits 5/6 have
    /// no writer here.
    fn fix_object_source(
        &mut self,
        assets: &mut dyn EventAssets,
        object: &FixObject,
    ) -> io::Result<Option<Matrix>> {
        let (number, variant) = object.target;
        if number == 0 {
            return Ok(None);
        }
        // The character class lookup with its 99xx pass, every update.
        let Some(target) = self.find_character(u32::from(number), u32::from(variant)) else {
            return Ok(None);
        };
        let name = if object.name[0] != 0 {
            NodeName::Inline(object.name)
        } else {
            NodeName::None
        };
        self.position_character_matrix(assets, target, name, &mut Vec::new())
    }

    /// The object's parent after its matrix is made, read as its world matrix.
    /// The root object's parent is the attach-parent target.
    fn fix_object_parent(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        node: FixNode,
    ) -> io::Result<Option<Matrix>> {
        match node {
            FixNode::Root => match self.actors.get(id).and_then(|actor| actor.attachment) {
                Some(Attachment::CharacterBone {
                    parent,
                    bone,
                    transform,
                }) if !transform.keep_world || transform.resolved => {
                    let name = if bone.iter().all(|byte| *byte == 0) {
                        NodeName::None
                    } else {
                        NodeName::Inline(bone)
                    };
                    self.position_character_matrix(assets, parent, name, &mut vec![id])
                }
                Some(Attachment::BackgroundRoot { name, transform })
                    if !transform.keep_world || transform.resolved =>
                {
                    let Some(map) = self.map.data_map() else {
                        return Ok(None);
                    };
                    assets.background_node_matrix(
                        map,
                        &name,
                        self.map.animation.evaluated_frame(),
                        self.map.background_phase()?,
                        &self.map.object_animation.frames,
                        &mut self.map.background_pose,
                    )
                }
                _ => Ok(None),
            },
            FixNode::Node { index, .. } => {
                let Some(root) =
                    self.position_character_matrix(assets, id, NodeName::None, &mut Vec::new())?
                else {
                    return Ok(None);
                };
                let Some(graph) = self.attach_graph(assets, id)? else {
                    return Ok(None);
                };
                self.attach_graphs[graph].posed_this_run = false;
                self.pose_attach_graph(graph, root)?;
                let Some(skeleton) = self.attach_graphs[graph].skeleton.as_mut() else {
                    return Ok(None);
                };
                Ok(Some(match skeleton.parent(index as usize) {
                    Some(parent) => skeleton.render_world(parent as usize),
                    // A top-level object hangs under the character's root
                    // object.
                    None => root,
                }))
            }
        }
    }

    /// The fix-object update for one character.
    pub(super) fn fix_object_run(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        sync: f32,
    ) -> io::Result<()> {
        for slot in 0..4 {
            let Some(mut object) = self
                .actors
                .get(id)
                .and_then(|actor| actor.fix_objects.as_ref())
                .map(|objects| objects[slot].clone())
            else {
                return Ok(());
            };
            // An empty node skips the object.
            let Some(node) = object.node else {
                continue;
            };
            // The life is tested before the source lookup runs.
            let source = if object.capture.life_0c <= 0.0 {
                None
            } else {
                self.fix_object_source(assets, &object)?
            };
            let map = self.map.data_map();
            let mut unanswered = false;
            let captured = object.capture(source, sync, &mut |point| {
                Ok(match assets.ground_height(map, point)? {
                    Some(hit) if hit.accepted => Some(hit.height),
                    _ => {
                        unanswered = true;
                        None
                    }
                })
            })?;
            if unanswered {
                self.note_once(
                    "session.fix_object.ground_unresolved",
                    "opcode 0x3A's capture flag (+06 bit 0) replaces y with the ground height and no landscape answered under this point, so the captured y stands".to_owned(),
                    Some(0x3a),
                );
            }
            if captured {
                let parent = self.fix_object_parent(assets, id, node)?;
                let (position, rotation) = local_from_capture(
                    object.capture.position_10,
                    object.capture.posture_30,
                    parent,
                );
                if !self.fix_object_write(id, node, position, rotation) {
                    let fault = crate::accuracy::UnsupportedBehavior::new(
                        "IN01",
                        "opcode 0x3A capture writes an object its character's model has freed (the fixed object's link dangles)",
                        self.tick,
                    );
                    self.accuracy_limitation(fault, "skip the dangling object's write")?;
                }
            }
            // The object's matrix; graphs pose lazily.
            if let Some(objects) = self
                .actors
                .get_mut(id)
                .and_then(|actor| actor.fix_objects.as_mut())
            {
                objects[slot] = object;
            }
        }
        Ok(())
    }

    /// The per-character walk for stage lists without the game's own walk, with
    /// the 0x70000000 admission that walk captures per character.
    pub(super) fn fix_object_stage(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
    ) -> io::Result<()> {
        for index in 0..crate::actors::ACTOR_SLOTS {
            if let Some(id) = self.actors.id_at_index(index)
                && self.actors.get(id).is_some_and(|actor| {
                    actor.render.drawn(actor.data_attached)
                        && actor.halt_mask == 0
                        && !actor.clip_out_skips_managers()
                })
            {
                self.fix_object_run(assets, id, sync)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/fix_object_tests.rs"]
mod tests;
