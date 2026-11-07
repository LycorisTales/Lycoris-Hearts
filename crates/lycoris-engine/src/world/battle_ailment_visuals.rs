//! The ailment subclasses' authored node setters and detached Confusion tasks.
use super::battle_visual_effects::VisualNode;
use super::*;
use crate::combat::ailments::{AilmentControl, AilmentOp};
use crate::dynamics::{Matrix, transform_point};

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
                if let Some(look) = self.actor_node_matrix(assets, owner, &node_name(b"LOOK"))? {
                    let eye = self
                        .camera_system
                        .frame
                        .as_ref()
                        .ok_or_else(|| io::Error::other("Myopia has no live camera"))?
                        .eye;
                    let origin = [look[0][3], look[1][3], look[2][3]];
                    let direction =
                        normalized(std::array::from_fn(|axis| eye[axis] - origin[axis]));
                    let position: [f32; 3] =
                        std::array::from_fn(|axis| origin[axis] + 100.0 * direction[axis]);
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
                        let mut velocity = parent.map_or([0.0; 3], |parent| {
                            normalized(std::array::from_fn(|axis| position[axis] - parent[axis][3]))
                                .map(|value| value * 4.0)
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
        let rotation = super::battle_visual_effects::quaternion_from_matrix(&root);
        let mut scale = [1.0; 3];
        if let Some(walk) = actor
            .collision_present
            .then_some(actor.camera_walk)
            .flatten()
        {
            let yaw = crate::node_billboard::matrix_to_euler(&crate::dynamics::quaternion_rows(
                rotation, [0.0; 3],
            ))[1];
            position = crate::movement::move_collision_position(position, walk.volume(), yaw);
            scale = [
                (walk.half_x + 30.0) / 50.0,
                1.0 + 0.5 * (walk.height / 170.0 - 1.0),
                (walk.half_z + 30.0) / 50.0,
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
        let origin = [matrix[0][3], matrix[1][3], matrix[2][3]];
        let facing = crate::camera_runtime::look_at_world(origin, eye, 0.0)?;
        let mut angles = crate::node_billboard::matrix_to_euler(&facing);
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
            let inverse = super::battle_geometry::native_inverse(&parent);
            position = position.map(|point| transform_point(&inverse, point));
            rotation = rotation.map(|q| {
                normalize_quaternion(crate::dynamics::quaternion_multiply(
                    super::battle_visual_effects::quaternion_from_matrix(&inverse),
                    q,
                ))
            });
            scale = scale.map(|scale| {
                std::array::from_fn(|column| {
                    let length = ((parent[0][column] * parent[0][column]
                        + parent[1][column] * parent[1][column])
                        + parent[2][column] * parent[2][column])
                        .sqrt();
                    scale[column] / length
                })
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
            let alive = self.battle_set_visual_world_transform(
                assets,
                task.effect,
                &task.node,
                Some(task.position),
                None,
                None,
            )?;
            if alive && !complete {
                self.battle.ailment_visuals.confusion_falls.push(task);
            }
        }
        Ok(())
    }
}

impl MidgetFall {
    fn advance(&mut self, sync: f32) -> i32 {
        self.remainder += sync;
        let count = self.remainder as i32;
        for _ in 0..count {
            for axis in 0..3 {
                self.position[axis] += self.velocity[axis];
            }
            self.velocity[0] *= f32::from_bits(0x3f6b_851f);
            self.velocity[1] += 1.0;
            self.velocity[2] *= f32::from_bits(0x3f6b_851f);
        }
        if count > 0 {
            self.remainder -= count as f32;
        }
        count
    }
}
fn node_name(name: &[u8]) -> [u8; 16] {
    let mut out = [0; 16];
    out[..name.len()].copy_from_slice(name);
    out
}
fn normalized(vector: [f32; 3]) -> [f32; 3] {
    let length = ((vector[0] * vector[0] + vector[1] * vector[1]) + vector[2] * vector[2]).sqrt();
    if length == 0.0 {
        [0.0; 3]
    } else {
        vector.map(|value| value / length)
    }
}
fn normalize_quaternion(q: [f32; 4]) -> [f32; 4] {
    let length = ((q[0] * q[0] + q[1] * q[1]) + (q[2] * q[2] + q[3] * q[3])).sqrt();
    q.map(|value| value / length)
}
fn limited_angle(base: f32, target: f32) -> f32 {
    let turn = std::f32::consts::TAU;
    let base = base.rem_euclid(turn);
    let target = target.rem_euclid(turn);
    let mut difference = target - base;
    if difference > std::f32::consts::PI {
        difference -= turn;
    } else if difference < -std::f32::consts::PI {
        difference += turn;
    }
    let maximum = f32::from_bits(0x3fb2_b8c2);
    base + difference.clamp(-maximum, maximum)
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
        assert_eq!(fall.velocity[0], 4.0 * f32::from_bits(0x3f6b_851f));
        assert_eq!(fall.remainder, 0.0);
    }
    #[test]
    fn freeze_faces_camera_across_angle_wrap_with_native_limit() {
        assert!((limited_angle(6.2, 0.05) - (std::f32::consts::TAU + 0.05)).abs() < 0.00001);
        assert_eq!(limited_angle(0.0, 2.0), f32::from_bits(0x3fb2_b8c2));
    }
}
