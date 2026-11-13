//! The ailment subclasses' authored node setters and detached Confusion tasks.
use super::battle_visual_effects::VisualNode;
use super::*;
use crate::combat::ailments::{AilmentControl, AilmentOp};
use crate::dynamics::Matrix;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MidgetFall {
    pub effect: ActorId,
    pub node: [u8; 16],
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    pub remainder: f32,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AilmentVisualTasks {
    pub confusion_falls: Vec<MidgetFall>,
}
impl AilmentVisualTasks {
    pub fn retained_bytes(&self) -> usize {
        self.confusion_falls.capacity() * std::mem::size_of::<MidgetFall>()
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.confusion_falls.len() as u32);
        for fall in &self.confusion_falls {
            fold(u32::from(fall.effect.index));
            fold(fall.effect.generation);
            for chunk in fall.node.as_chunks::<4>().0 {
                fold(u32::from_le_bytes(*chunk));
            }
            for value in fall
                .position
                .into_iter()
                .chain(fall.velocity)
                .chain([fall.remainder])
            {
                fold(value.to_bits());
            }
        }
    }
}

impl World {
    pub(super) fn battle_ailment_class_visual(
        &mut self,
        assets: &mut dyn EventAssets,
        owner: ActorId,
        control: &mut AilmentControl,
        op: AilmentOp,
    ) -> io::Result<()> {
        let effect = control.effect.filter(|id| self.actors.get(*id).is_some());
        // Myopia's mosaic filter is the controller's own +0x28 object, not a
        // part of its effect character +0xC: Process (USA 3B1D80..3B1E34)
        // builds it without testing +0xC, and SetNeglect (3B1CA8) tests only
        // +0x28 before the base no-render write.
        if control.ailment == 8 {
            match op {
                AilmentOp::VisualSetup(8) => {
                    return self.battle_myopia_setup(
                        assets,
                        owner,
                        effect,
                        control.carried_from_field,
                        control.neglect,
                    );
                }
                AilmentOp::VisualNeglect(value) => self.battle_myopia_neglect(owner, value),
                _ => {}
            }
        }
        let Some(effect) = effect else {
            return Ok(());
        };
        match op {
            AilmentOp::VisualNeglect(value) => {
                self.actors
                    .get_mut(effect)
                    .ok_or_else(|| io::Error::other("required battle actor disappeared"))?
                    .render
                    .no_render = value;
            }
            AilmentOp::VisualSetup(2 | 3) => {
                if let Some(sync) = self.battle_visual_synchronizer_mut(effect) {
                    sync.offset[..3].copy_from_slice(&[0.0, 0.0, -10.0]);
                    sync.offset_frame = None;
                    if control.ailment == 2 {
                        sync.offset[3] = -20.0;
                    }
                }
            }
            AilmentOp::VisualSetup(4) => self.battle_fire_position(assets, owner, effect)?,
            AilmentOp::VisualSetup(5) => {} // stonebase01 is consumed by stage2.
            AilmentOp::VisualSetup(9) => {
                if let Some(actor) = self.actors.get(owner) {
                    let mut position = actor.placement.position.as_array();
                    if actor.collision_present {
                        position[1] -= actor.camera_walk.map_or(0.0, |walk| walk.height);
                    }
                    self.battle_set_visual_world_transform(
                        assets,
                        effect,
                        &node_name(b"BillDummy01"),
                        Some(position),
                        None,
                        None,
                    )?;
                }
            }
            AilmentOp::VisualRun(3) => self.battle_freeze_face(assets, owner, effect, control)?,
            AilmentOp::VisualRun(5) => self.battle_stone_base(assets, owner, effect)?,
            AilmentOp::VisualRun(8) => {
                // Process (USA 3B1FA0..3B20E4), every frame the effect (+0xC)
                // and the owner's LOOK object (+0x24, GetOwnerObject at
                // stage0) both live: the LOOK object's world translation
                // (+0x9C/+0xAC/+0xBC, made first when dirty) pulled toward the
                // current camera's (gpCameraManager+0x94): `sub.s` camera -
                // LOOK, CVector::Normalize3, `mul.s` 100, `add.s` LOOK, then
                // SetCharaPosition, so the mosaic sits on the owner's face.
                // The point in front of the camera is CMyopiaEmitterSynchronizer's,
                // which only the controlled hero's cure builds
                // (`battle_myopia_cure`); placing every blinded character's
                // effect there drew another member's head mosaic across the
                // middle of the screen.
                use crate::fall_control::ee;
                let look = self
                    .battle_ailment_node(assets, owner, &crate::world::look_bone_name())?
                    .map(|(_, matrix, _)| [matrix[0][3], matrix[1][3], matrix[2][3]]);
                if let Some(look) = look {
                    let frame = self
                        .camera_system
                        .frame
                        .as_ref()
                        .ok_or_else(|| io::Error::other("Myopia has no live camera"))?;
                    let direction = normalize3(std::array::from_fn(|axis| {
                        ee::sub(frame.world[axis][3], look[axis])
                    }));
                    let position: [f32; 3] = std::array::from_fn(|axis| {
                        ee::add(ee::mul(direction[axis], 100.0), look[axis])
                    });
                    let actor = self
                        .actors
                        .get_mut(effect)
                        .ok_or_else(|| io::Error::other("required battle actor disappeared"))?;
                    actor.set_local_position(Vector3::new(position[0], position[1], position[2]));
                    actor.run_display_matrix();
                }
            }
            AilmentOp::VisualCure(2) => {
                self.battle_visual_motion(effect, 3, 7, 0, 1.0)?;
                for name in [b"Dummy01", b"Dummy02", b"Dummy03"] {
                    let name = node_name(name);
                    if let Some((_, matrix, parent)) =
                        self.battle_ailment_node(assets, effect, &name)?
                    {
                        let position = [matrix[0][3], matrix[1][3], matrix[2][3]];
                        // CMidgetFall ctor 3B45A4..3B4608: `sub.s` node -
                        // parent, CVector::Normalize3 1EB6A0, `mul.s` 4.
                        let mut velocity = parent.map_or([0.0; 3], |parent| {
                            normalize3(std::array::from_fn(|axis| {
                                crate::fall_control::ee::sub(position[axis], parent[axis][3])
                            }))
                            .map(|value| crate::fall_control::ee::mul(value, 4.0))
                        });
                        velocity[1] = -6.0;
                        self.battle
                            .ailment_visuals
                            .confusion_falls
                            .push(MidgetFall {
                                effect,
                                node: name,
                                position,
                                velocity,
                                remainder: 0.0,
                            });
                    }
                }
            }
            AilmentOp::VisualCure(8) => self.battle_myopia_cure(assets, owner, effect)?,
            AilmentOp::Scale(mode) if control.ailment == 3 => {
                // Freeze3B3850 scales snowface01 relative to the base effect.
                let rate = self.battle_visual_scale(assets, effect, mode)?;
                if rate != 1.0 {
                    let name = node_name(b"snowface01");
                    if let Some((_, node, _)) = self.actor_node_index(assets, effect, &name)? {
                        let actor = self
                            .actors
                            .get(effect)
                            .ok_or_else(|| io::Error::other("required battle actor disappeared"))?;
                        let scale = actor.animation.applied.node_scale(node as u32);
                        if let Some(scale) = scale {
                            let factor =
                                (1.0 / rate) * (1.0 + (rate - 1.0) * f32::from_bits(0x3f4c_cccd));
                            self.battle_set_visual_node_transform(
                                assets,
                                effect,
                                &name,
                                None,
                                None,
                                Some(scale.map(|value| value * factor)),
                            )?;
                        }
                    }
                }
            }
            _ => {
                return Err(io::Error::other(
                    "ailment visual operation has no native subclass handler",
                ));
            }
        }
        Ok(())
    }

    fn battle_fire_position(
        &mut self,
        assets: &mut dyn EventAssets,
        owner: ActorId,
        effect: ActorId,
    ) -> io::Result<()> {
        let Some(actor) = self.actors.get(owner) else {
            return Ok(());
        };
        let root = actor.attributes.is_some_and(|attr| attr.effect_root_sync);
        let walk = actor
            .collision_present
            .then_some(actor.camera_walk)
            .flatten();
        let has_bip = root
            || self
                .actor_node_matrix(assets, owner, &node_name(b"Bip01"))?
                .is_some();
        if let Some(sync) = self.battle_visual_synchronizer_mut(effect) {
            if root {
                if let Some(walk) = walk {
                    sync.offset[..3].copy_from_slice(&[
                        0.0,
                        0.0,
                        -0.85 * (walk.half_z - walk.centre_z),
                    ]);
                    sync.offset_frame = Some(VisualNode::root(owner));
                }
            } else if has_bip {
                if let Some(walk) = walk {
                    sync.offset[..3].copy_from_slice(&[-0.65 * walk.half_z, 0.0, 0.0]);
                }
                sync.offset_frame = None;
                sync.turn =
                    crate::dynamics::root_quaternion([0.0, std::f32::consts::FRAC_PI_2, 0.0]);
            }
        }
        Ok(())
    }

    fn battle_stone_base(
        &mut self,
        assets: &mut dyn EventAssets,
        owner: ActorId,
        effect: ActorId,
    ) -> io::Result<()> {
        let Some(actor) = self.actors.get(owner) else {
            return Ok(());
        };
        let root = actor.hierarchy_root();
        let mut position = [root[0][3], root[1][3], root[2][3]];
        // BaseObjectSetting 3B2AB0..3B2AE4: the rotation is the model
        // handler's (+0xA4 -> +0x5C) +0x30 quaternion, (0, 0, 0, 1) without
        // one.
        let rotation = super::fall_control::handler_quaternion(actor);
        let mut scale = [1.0; 3];
        if let Some(walk) = actor
            .collision_present
            .then_some(actor.camera_walk)
            .flatten()
        {
            // 3B2B08..3B2B18: CQuaternion::ToEuler 1EA360 of that quaternion,
            // its y lane into GetMoveCollisionPosition.
            let yaw = crate::particles::frame::quaternion_to_euler(rotation)[1];
            position = crate::movement::move_collision_position(position, walk.volume(), yaw);
            // BaseObjectSetting 3B2B8C..3B2BF4: `add.s` 30 + +0x10, `div.s`
            // 50; `div.s` +4 / 170, `sub.s` 1, `mul.s` 0.5 *, `add.s` 1 +;
            // `add.s` 30 + +0x14, `div.s` 50.
            use crate::fall_control::ee;
            scale = [
                ee::div(ee::add(30.0, walk.half_x), 50.0),
                ee::add(1.0, ee::mul(0.5, ee::sub(ee::div(walk.height, 170.0), 1.0))),
                ee::div(ee::add(30.0, walk.half_z), 50.0),
            ];
        }
        self.battle_set_visual_world_transform(
            assets,
            effect,
            &node_name(b"stonebase01"),
            Some(position),
            Some(rotation),
            Some(scale),
        )?;
        Ok(())
    }

    fn battle_freeze_face(
        &mut self,
        assets: &mut dyn EventAssets,
        owner: ActorId,
        effect: ActorId,
        control: &mut AilmentControl,
    ) -> io::Result<()> {
        if !control.snow_face_pending {
            return Ok(());
        }
        let name = node_name(b"snowface01");
        let Some((node, matrix, _)) = self.battle_ailment_node(assets, effect, &name)? else {
            return Ok(());
        };
        let actor = self
            .actors
            .get(effect)
            .ok_or_else(|| io::Error::other("required battle actor disappeared"))?;
        // SSF visibility/SAF22..24 share the retained local visibility field.
        if actor
            .animation
            .applied
            .object_fields(node)
            .and_then(|fields| fields.visibility_200)
            .is_some_and(|value| value < 0.5)
        {
            return Ok(());
        }
        let Some(look) = self.actor_node_matrix(assets, owner, &node_name(b"LOOK"))? else {
            return Ok(());
        };
        let eye = self
            .camera_system
            .frame
            .as_ref()
            .ok_or_else(|| io::Error::other("Freeze has no live camera"))?
            .eye;
        // Freeze Process 3B3BF8..3B3CB0: CVector::LookAt 1EAEE0 (angle 0)
        // from the snow face's world translation to the camera's, and
        // GetEuler 1EAC50 of the owner's LOOK +0x90.
        let origin = [matrix[0][3], matrix[1][3], matrix[2][3]];
        let (pitch, yaw) = crate::movement::look_at(origin, eye);
        let mut angles = [pitch, yaw, 0.0];
        let base = crate::node_billboard::matrix_to_euler(&look);
        for axis in 0..2 {
            angles[axis] = limited_angle(base[axis], angles[axis]);
        }
        self.battle_set_visual_world_transform(
            assets,
            effect,
            &name,
            None,
            Some(crate::dynamics::root_quaternion(angles)),
            None,
        )?;
        control.snow_face_pending = false;
        Ok(())
    }

    pub(super) fn battle_ailment_node(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        name: &[u8; 16],
    ) -> io::Result<Option<(usize, Matrix, Option<Matrix>)>> {
        let Some((index, node, root)) = self.actor_node_index(assets, actor, name)? else {
            return Ok(None);
        };
        self.pose_attach_graph(index, root)?;
        let Some(skeleton) = self
            .attach_graphs
            .get_mut(index)
            .and_then(|graph| graph.skeleton.as_mut())
        else {
            return Ok(None);
        };
        let parent = skeleton
            .parent(node)
            .map(|parent| skeleton.render_world(parent as usize));
        Ok(Some((node, skeleton.render_world(node), parent)))
    }

    pub(super) fn battle_set_visual_world_transform(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        name: &[u8; 16],
        mut position: Option<[f32; 3]>,
        mut rotation: Option<[f32; 4]>,
        mut scale: Option<[f32; 3]>,
    ) -> io::Result<bool> {
        let Some((_, _, parent)) = self.battle_ailment_node(assets, actor, name)? else {
            return Ok(false);
        };
        if let Some(parent) = parent {
            // The world-transform construction of Stone BaseObjectSetting
            // 3B2C28..3B2D7C (Freeze Process 3B3E68.., MidgetFall Run
            // 3B42F4 for the position): VU0 micro 0x5A inverse of the
            // parent's +0x90; the position (w 1.0, 3B2C74) by the
            // lane-ordered row dot; FromMatrix 1E8720 of the inverse, the
            // VU0 product rotation (x) that (rotation first), CQuaternion::
            // Normalize (micro 0xCE); micro 0xFE parent column lengths and
            // `div.s` scale / length per lane.
            let inverse = crate::vu0::micro_inverse(parent);
            position = position.map(|point| {
                crate::vu0::row_dot_point(&inverse, [point[0], point[1], point[2], 1.0])
            });
            rotation = rotation.map(|q| {
                crate::vu0::micro_normalize4(crate::vu0::quaternion_product(
                    q,
                    super::battle_visual_effects::quaternion_from_matrix(&inverse),
                ))
            });
            scale = scale.map(|scale| {
                let lengths = crate::vu0::micro_column_lengths(&parent);
                std::array::from_fn(|lane| crate::fall_control::ee::div(scale[lane], lengths[lane]))
            });
        }
        self.battle_set_visual_node_transform(assets, actor, name, position, rotation, scale)
    }

    /// CMidgetFall3B4140 uses integer substeps and preserves its fractional
    /// accumulator. It continues writing the node while paused/character-halted.
    pub(crate) fn battle_run_ailment_visual_tasks(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
    ) -> io::Result<()> {
        let tasks = std::mem::take(&mut self.battle.ailment_visuals.confusion_falls);
        for mut task in tasks {
            let Some(actor) = self.actors.get(task.effect) else {
                continue;
            };
            let mut complete = false;
            if self.in_game_pause.last_mask == 0 && actor.halt_mask == 0 {
                let steps = task.advance(sync);
                if steps != 0 && task.velocity[1] > 0.0 {
                    let map = self.map.data_map();
                    let height = assets
                        .native_ground_height(map, task.position)?
                        .map(|hit| hit.height)
                        .or(assets
                            .ground_height(map, task.position)?
                            .map(|hit| hit.height));
                    if let Some(height) = height.filter(|height| *height <= task.position[1]) {
                        task.position[1] = height;
                        complete = true;
                    }
                }
            }
            // CMidgetFall::Run 3B42A0..3B4398: only a node with a parent
            // (+0x208) is written: micro 0x5A inverse of the parent's +0x90,
            // the position with w 1.0 (+0x3C, 3B4324) by the lane-ordered
            // row dot, SetPosition. A parentless node is left as it is.
            let parented = self
                .battle_ailment_node(assets, task.effect, &task.node)?
                .map(|(_, _, parent)| parent.is_some());
            let alive = match parented {
                Some(true) => self.battle_set_visual_world_transform(
                    assets,
                    task.effect,
                    &task.node,
                    Some(task.position),
                    None,
                    None,
                )?,
                Some(false) => true,
                None => false,
            };
            if alive && !complete {
                self.battle.ailment_visuals.confusion_falls.push(task);
            }
        }
        Ok(())
    }
}

impl MidgetFall {
    /// CMidgetFall::Run 3B4184..3B4244: `add.s` gfSyncCount, `cvt.w.s`;
    /// per step `add.s` position + velocity, `mul.s` x/z by 0x3F6B851F,
    /// `add.s` y + 1; then `sub.s` cvt.s.w(count) when count > 0.
    fn advance(&mut self, sync: f32) -> i32 {
        use crate::fall_control::ee;
        self.remainder = ee::add(self.remainder, sync);
        let count = ee::cvt_w_s(self.remainder);
        if count <= 0 {
            return count;
        }
        for _ in 0..count {
            for axis in 0..3 {
                self.position[axis] = ee::add(self.position[axis], self.velocity[axis]);
            }
            self.velocity[0] = ee::mul(self.velocity[0], f32::from_bits(0x3f6b_851f));
            self.velocity[1] = ee::add(self.velocity[1], 1.0);
            self.velocity[2] = ee::mul(self.velocity[2], f32::from_bits(0x3f6b_851f));
        }
        self.remainder = ee::sub(self.remainder, ee::cvt_s_w(count));
        count
    }
}
fn node_name(name: &[u8]) -> [u8; 16] {
    let mut out = [0; 16];
    out[..name.len()].copy_from_slice(name);
    out
}
/// CVector::Normalize3 1EB6A0: `mul.s` squares, `adda.s` x + y, `madd.s` + z,
/// `rsqrt.s` 1 / root, `mul.s` each lane.
fn normalize3(vector: [f32; 3]) -> [f32; 3] {
    use crate::fall_control::ee;
    let square = ee::add(
        ee::add(ee::mul(vector[0], vector[0]), ee::mul(vector[1], vector[1])),
        ee::mul(vector[2], vector[2]),
    );
    let scale = ee::rsqrt(1.0, square);
    vector.map(|lane| ee::mul(lane, scale))
}
/// Freeze Process 3B3CC0..3B3E20 per axis (x, y): base and target wrapped
/// (`fmodf` 2pi, `add.s` 2pi when negative); d = `sub.s` t - b, or b - t
/// (sign flag cleared) when negative; past pi `sub.s` 2pi - d with the flag
/// flipped; `neg.s` without the flag. d above 0x3FB2B8C2 gives `add.s` limit
/// + the raw base, below -limit `sub.s` raw base - limit, else the raw
/// target is kept.
fn limited_angle(base: f32, target: f32) -> f32 {
    use crate::{fall_control::ee, world::fall_ground::fmodf};
    let tau = std::f32::consts::TAU;
    let wrap = |angle: f32| {
        let value = fmodf(angle, tau);
        if ee::lt(value, 0.0) {
            ee::add(value, tau)
        } else {
            value
        }
    };
    let (b, t) = (wrap(base), wrap(target));
    let mut positive = true;
    let mut d = ee::sub(t, b);
    if ee::lt(d, 0.0) {
        d = ee::sub(b, t);
        positive = false;
    }
    if ee::lt(std::f32::consts::PI, d) {
        positive = !positive;
        d = ee::sub(tau, d);
    }
    if !positive {
        d = ee::neg(d);
    }
    let limit = f32::from_bits(0x3fb2_b8c2);
    if ee::lt(limit, d) {
        ee::add(limit, base)
    } else if ee::lt(d, ee::neg(limit)) {
        ee::sub(base, limit)
    } else {
        target
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn confusion_fall_preserves_fraction_and_uses_native_gravity() {
        let mut fall = MidgetFall {
            effect: ActorId {
                index: 0,
                generation: 1,
            },
            node: [0; 16],
            position: [0.0; 3],
            velocity: [4.0, -6.0, 0.0],
            remainder: 0.0,
        };
        assert_eq!(fall.advance(0.5), 0);
        assert_eq!(fall.advance(0.5), 1);
        assert_eq!(fall.position, [4.0, -6.0, 0.0]);
        assert_eq!(fall.velocity[1], -5.0);
        // 3B4208: `mul.s` (truncating) by 0x3F6B851F.
        assert_eq!(
            fall.velocity[0],
            crate::fall_control::ee::mul(4.0, f32::from_bits(0x3f6b_851f))
        );
        assert_eq!(fall.remainder, 0.0);
    }
    #[test]
    fn freeze_faces_camera_across_angle_wrap_with_native_limit() {
        // Inside the limit across the wrap the raw target is kept (3B3E20).
        assert_eq!(limited_angle(6.2, 0.05), 0.05);
        // Below -limit: `sub.s` raw base - limit.
        assert_eq!(
            limited_angle(1.0, -2.0).to_bits(),
            crate::fall_control::ee::sub(1.0, f32::from_bits(0x3fb2_b8c2)).to_bits()
        );
        assert_eq!(limited_angle(0.0, 2.0), f32::from_bits(0x3fb2_b8c2));
    }
}
