//! Character clip-out: characters whose every listed mesh is outside the main
//! camera's frustum. The object kicker (task level 10) culls after the camera
//! manager (level 8), setting each object's culled bit 0x10 unless its world
//! sphere is inside the frustum planes. The character display manager (level
//! 12) then sets or clears each character's clip-out bit 5 and, for a
//! character command 0x22 armed, halts it and pauses its scripts while it is
//! off screen. The next Run's character manager reads bit 5 (a one-Run lag).
//!
//! Fit to window shows more picture than the camera's own window, so the
//! planes span what the window shows ([`World::set_view_extent`]); with no
//! extent they are the camera's own planes.
use super::*;
use lycoris_core::frustum::{FrustumPlanes, SphereFrustumClass};

pub(super) struct ObjectCamera {
    pub planes: FrustumPlanes,
    pub view: crate::dynamics::Matrix,
}

impl World {
    /// Ordinary model nodes and portrait clones use different camera holders.
    pub(super) fn object_camera(
        &mut self,
        assets: &mut dyn EventAssets,
        slot: Option<u8>,
    ) -> io::Result<Option<ObjectCamera>> {
        use crate::dynamics::{inverse_rotate, multiply, quaternion_rows};
        use crate::message::bustup::CAMERA_NODE;
        let (world, low, high, scale, ratio) = if let Some(slot) = slot {
            let Some(camera) = self.messages.bustup.camera else {
                return Ok(None);
            };
            let Some(draw) = self
                .messages
                .bustup
                .slots()
                .get(usize::from(slot))
                .and_then(Option::as_ref)
            else {
                return Ok(None);
            };
            let Some(id) = draw.clone else {
                return Ok(None);
            };
            let offset = draw.offset();
            let mut rotation = draw.offset_rotation();
            if slot == 1 {
                rotation[1] = -rotation[1];
            }
            let mut name = [0; crate::animation_driver::TRACK_NAME_BYTES];
            name[..CAMERA_NODE.len()].copy_from_slice(CAMERA_NODE);
            let Some(root) = self.actors.get(id).map(|a| a.world_matrix()) else {
                return Ok(None);
            };
            let anchor = self.actor_node_matrix(assets, id, &name)?.unwrap_or(root);
            let pivot = quaternion_rows(
                crate::particles::frame::euler_quaternion(rotation)?,
                [0., -offset[1], 0.],
            );
            let eye = quaternion_rows([0., 1., 0., 0.], [0., 0., offset[2]]);
            let [x, y, r, b] = camera.window;
            (
                multiply(&multiply(&anchor, &pivot), &eye),
                [x, y, camera.near_plane(), 1.],
                [r, b, camera.far_plane, 1.],
                camera.scale_x(),
                camera.aspect,
            )
        } else {
            use super::global_visual::{DRAW_HEIGHT, DRAW_WIDTH};
            use crate::camera_runtime::r5900::{div, mul};
            let [width, height] = self
                .global_visual
                .native_dimensions()
                .map(|d| d.draw)
                .unwrap_or([DRAW_WIDTH, DRAW_HEIGHT]);
            let x = (width / 2) as f32;
            let y = (height / 2) as f32;
            let ratio = div(
                mul(
                    f32::from_bits(0x3faaaaab),
                    mul(f32::from_bits(0x3f892492), height as f32),
                ),
                width as f32,
            );
            (
                quaternion_rows([0., 0., 0., 1.], [0., 0., -320.]),
                [-x, -y, 100., 1.],
                [x, y, 1800., 1.],
                x,
                ratio,
            )
        };
        Ok(
            FrustumPlanes::from_camera_fields(&world, low, high, scale, ratio)
                .ok()
                .map(|planes| ObjectCamera {
                    planes,
                    view: inverse_rotate(&world),
                }),
        )
    }

    /// The main camera's frustum from the frame this Run's camera stage
    /// produced: the planes built from the camera's `scale_x`, its second
    /// projection factor and its window.
    #[must_use]
    pub(crate) fn clip_out_planes(&self) -> Option<FrustumPlanes> {
        let frame = self.camera_system.frame?;
        let (low, high) = self.shown_window(frame.viewport_290, frame.viewport_2a0);
        FrustumPlanes::from_camera_fields(&frame.world, low, high, frame.scale_x, frame.ratio_27c)
            .ok()
    }

    /// Fit to window: the host's picture extends the camera's window about
    /// its centre by these factors, across and down (1 = the camera's own
    /// window). The lens, the near and far planes and the guard band are
    /// untouched; only what counts as on screen grows.
    pub fn set_view_extent(&mut self, extent: [f32; 2]) {
        self.view_extent = extent.map(|factor| {
            if factor.is_finite() {
                factor.max(1.0)
            } else {
                1.0
            }
        });
    }

    #[must_use]
    pub fn view_extent(&self) -> [f32; 2] {
        self.view_extent
    }

    /// The camera window widened to what the host shows. An
    /// axis with no extent keeps its exact bits.
    pub(crate) fn shown_window(&self, low: [f32; 4], high: [f32; 4]) -> ([f32; 4], [f32; 4]) {
        let extend = |low: f32, high: f32, factor: f32| {
            if factor == 1.0 {
                return (low, high);
            }
            let centre = low + (high - low) / 2.0;
            let half = (high - low) / 2.0 * factor;
            (centre - half, centre + half)
        };
        let (x0, x1) = extend(low[0], high[0], self.view_extent[0]);
        let (y0, y1) = extend(low[1], high[1], self.view_extent[1]);
        ([x0, y0, low[2], low[3]], [x1, y1, high[2], high[3]])
    }

    /// Builds a character's clip-out list, run on every mask-1 data attach. A
    /// clone and a model with no qualifying mesh get no record. Listed meshes
    /// start not culled: a hierarchical object is constructed with flags 0x10,
    /// but tree building then overwrites a mesh's flags with
    /// `(SSF+0x1C & 1) ? 2 : 0` (types 1 and 8), before the list is made in the
    /// same attach.
    pub(super) fn make_clip_out_list(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
    ) -> io::Result<()> {
        let Some(actor) = self.actors.get(id) else {
            return Ok(());
        };
        if actor.clone_of.is_some() {
            return Ok(());
        }
        let Some(file) = actor.file else {
            return Ok(());
        };
        let selector = actor.modelling_selector;
        let Some(model) = assets.actor_clip_out_model(file.disk, selector)? else {
            return Ok(());
        };
        if model.meshes.is_empty() {
            return Ok(());
        }
        let meshes = model
            .meshes
            .iter()
            .map(|mesh| crate::actors::ClipOutMesh {
                node: mesh.node,
                flags: mesh.flags,
                camera_bound: mesh.camera_bound,
                hidden: false,
                facing_parent: mesh.facing_parent,
                centre: mesh.centre,
                radius: mesh.radius,
                culled: false,
            })
            .collect();
        if let Some(actor) = self.actors.get_mut(id) {
            actor.clip_out_list = Some(crate::actors::ClipOutList {
                meshes,
                armed: false,
            });
        }
        Ok(())
    }

    /// The kicker's view culling, then the character display manager.
    #[cfg(test)]
    pub(crate) fn run_clip_out(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut crate::interpreter::Interpreter,
    ) -> io::Result<()> {
        self.run_view_culling(assets)?;
        self.run_chara_disp(interpreter);
        Ok(())
    }

    /// The kicker's culling of character meshes, particle engines and map
    /// wave meshes. The character engines first take this Run's handler
    /// writes.
    pub(crate) fn run_view_culling(&mut self, assets: &mut dyn EventAssets) -> io::Result<()> {
        let planes = self.clip_out_planes();
        let kept = self.cull_character_meshes(assets, planes.as_ref())?;
        self.sync_character_engine_flags(assets);
        self.cull_particle_engines(assets, planes.as_ref())?;
        // View culling runs occlusion culling after the frustum pass, over the
        // objects it kept.
        self.occlusion_culling(assets, planes.as_ref(), &kept)?;
        self.cull_map_wave_owners(assets, planes.as_ref());
        self.make_ground_feet(assets)
    }

    /// The character display manager's Run.
    pub(crate) fn run_chara_disp(&mut self, interpreter: &mut crate::interpreter::Interpreter) {
        self.chara_disp_manager_run(interpreter);
    }

    /// View frustum culling for the meshes on clip-out lists.
    ///
    /// - A no-render handler's objects carry flag bit 0, which the walk skips
    ///   (`& 0x49`): their bits stay. So does a hidden mesh (flag 0x40,
    ///   [`World::clip_out_mesh_hidden`]), which also stays off the occlusion
    ///   list.
    /// - Without a main camera the walk never starts: every bit keeps its
    ///   value.
    /// - A world sphere is the authored sphere through the node's posed world
    ///   matrix, its radius scaled by the largest column.
    /// - The kept meshes' spheres are the occlusion list.
    fn cull_character_meshes(
        &mut self,
        assets: &mut dyn EventAssets,
        planes: Option<&FrustumPlanes>,
    ) -> io::Result<Vec<super::occlusion::KeptSphere>> {
        let mut kept = Vec::new();
        let Some(planes) = planes else {
            return Ok(kept);
        };
        let tested: Vec<ActorId> = self
            .actors
            .iter()
            .filter(|actor| {
                actor.clip_out_list.is_some() && actor.data_attached && !actor.render.no_render
            })
            .map(|actor| actor.id)
            .collect();
        if tested.is_empty() {
            return Ok(kept);
        }
        // Graphs follow this Run's model changes; the walk poses afresh.
        self.refresh_node_graphs();
        for id in tested {
            let nodes: Vec<u32> = self
                .actors
                .get(id)
                .and_then(|actor| actor.clip_out_list.as_ref())
                .map(|list| list.meshes.iter().map(|mesh| mesh.node).collect())
                .unwrap_or_default();
            let mut skipped = Vec::with_capacity(nodes.len());
            for node in nodes {
                skipped.push(self.clip_out_mesh_hidden(assets, id, node as usize));
            }
            // A character drawn through its own specified camera
            // is tested against that camera, which the engine does not
            // publish; it counts as in view.
            let actor = self.actors.get(id).unwrap();
            let slot = actor.specified_camera;
            let bound = slot.is_some()
                || actor
                    .clip_out_list
                    .as_ref()
                    .is_some_and(|l| l.meshes.iter().any(|m| m.camera_bound));
            let holder = if bound {
                self.object_camera(assets, slot)?
            } else {
                None
            };
            let main_view = self
                .camera_system
                .frame
                .as_ref()
                .map(|f| crate::dynamics::inverse_rotate(&f.world));
            let Some(root) = self.actors.get(id).map(|actor| {
                actor.handler_made.unwrap_or_else(|| {
                    actor
                        .animation
                        .applied
                        .scale_runtime_root(actor.world_matrix())
                })
            }) else {
                continue;
            };
            let graph = self.attach_graph(assets, id)?;
            if let Some(index) = graph {
                self.pose_attach_graph(index, root)?;
            }
            let Some(actor) = self.actors.get_mut(id) else {
                continue;
            };
            let Some(list) = actor.clip_out_list.as_mut() else {
                continue;
            };
            let skeleton = graph
                .and_then(|index| self.attach_graphs.get_mut(index))
                .and_then(|graph| graph.skeleton.as_mut());
            let mut skeleton = skeleton;
            for (index, mesh) in list.meshes.iter_mut().enumerate() {
                mesh.hidden = skipped.get(index).copied().unwrap_or(false);
                if mesh.hidden {
                    continue;
                }
                let world = match skeleton.as_mut() {
                    Some(skeleton) => skeleton.render_world(mesh.node as usize),
                    None => root,
                };
                if mesh.flags & 0x400 != 0 {
                    mesh.culled = false;
                    continue;
                }
                let alternate = slot.is_some() || mesh.camera_bound;
                let (planes, view) = if alternate {
                    let Some(camera) = holder.as_ref() else {
                        mesh.culled = true;
                        continue;
                    };
                    (&camera.planes, Some(&camera.view))
                } else {
                    (planes, main_view.as_ref())
                };
                if mesh.flags & 2 != 0
                    && let Some(view) = view
                {
                    let parent = mesh
                        .facing_parent
                        .filter(|_| mesh.flags & 0x4000 != 0)
                        .and_then(|n| skeleton.as_mut().map(|s| s.render_world(n as usize)));
                    if crate::particles::clip_out::facing_coefficient(
                        view,
                        parent.as_ref().unwrap_or(&world),
                    )
                    .is_some_and(|v| v > 0.)
                    {
                        mesh.culled = true;
                        continue;
                    }
                }
                let tested = lycoris_core::frustum::world_sphere(&world, mesh.centre, mesh.radius)
                    .and_then(|(centre, radius)| {
                        Ok((centre, radius, planes.classify_sphere(centre, radius)?))
                    });
                // A transient nonfinite matrix keeps the last answer.
                if let Ok((centre, radius, class)) = tested {
                    mesh.culled = class == SphereFrustumClass::Outside;
                    if !mesh.culled && !alternate {
                        kept.push(super::occlusion::KeptSphere {
                            actor: id,
                            mesh: index,
                            centre,
                            radius,
                        });
                    }
                }
            }
        }
        Ok(kept)
    }

    /// Whether frustum culling skips this listed mesh (`flags & 0x49`) and
    /// keeps its culled bit. For a drawn character only 0x40 can be set on a
    /// listed mesh: 0x01 is the whole handler's no-render (filtered out
    /// before), and 0x08 belongs to LOD group members, which no character model
    /// has. 0x40 is the gated "inherited visibility < 0.5" store (re-derived
    /// every renderer Run) or the ungated forced store of the handler's
    /// visibility. A mesh with neither the gate nor the forced bit cannot be
    /// hidden, so most meshes skip the parent walk; one whose bits cannot be
    /// read is tested as drawn.
    pub(super) fn clip_out_mesh_hidden(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        node: usize,
    ) -> bool {
        let candidate = self
            .actors
            .get(id)
            .and_then(|actor| actor.animation.applied.object_fields(node))
            .is_some_and(|fields| {
                fields.visibility_gate_6c == Some(true) || fields.hidden_6c_40 == Some(true)
            });
        candidate
            && self
                .object_draw_flags(assets, id, Some(node))
                .is_ok_and(|flags| flags & 0x40 != 0)
    }

    /// The character display manager's Run, in character slot order.
    ///
    /// - A character not clipped out, or one with a clone after it
    ///   ([`Actor::clone_next`]), enters clip-out when every listed mesh is
    ///   culled. It re-enters every Run while the clone link holds, since that
    ///   path never leaves.
    /// - A clipped-out character leaves it when any mesh is back.
    /// - An armed record (command 0x22 bit 1) halts the character (halt flag
    ///   1, 1) and pauses its scripts (.., 1, 1) on entry, and undoes both on
    ///   leaving.
    fn chara_disp_manager_run(&mut self, interpreter: &mut crate::interpreter::Interpreter) {
        for index in 0..crate::actors::ACTOR_SLOTS {
            let Some(id) = self.actors.id_at_index(index) else {
                continue;
            };
            let Some(actor) = self.actors.get(id) else {
                continue;
            };
            let Some(list) = actor.clip_out_list.as_ref() else {
                continue;
            };
            let clipped = actor.clone_next.is_none() && actor.render.clip_out;
            let armed = list.armed;
            let (number, packed) = (actor.number, actor.packed);
            let change = if clipped {
                list.meshes.iter().any(|mesh| !mesh.culled).then_some(false)
            } else {
                list.meshes.iter().all(|mesh| mesh.culled).then_some(true)
            };
            let Some(enter) = change else {
                continue;
            };
            if let Some(actor) = self.actors.get_mut(id) {
                actor.render.clip_out = enter;
            }
            if armed {
                let value = u8::from(enter);
                self.set_character_halt(id, value, 1);
                pause_character_script(interpreter, number, packed, value, 1);
            }
        }
    }
}

/// Pauses a character's scripts: every live script slot whose character
/// number and packed word match and whose mode is 2 or 4 gets its pause
/// mask's `mask` bits set to `value`.
pub(crate) fn pause_character_script(
    interpreter: &mut crate::interpreter::Interpreter,
    number: u32,
    packed: u32,
    value: u8,
    mask: u8,
) {
    for index in 0..interpreter.slots().len() {
        let Some(slot) = interpreter.slot_mut(index) else {
            continue;
        };
        if slot.live()
            && u32::from(slot.defaults.character) == number
            && u32::from(slot.defaults.variant) == packed
            && matches!(slot.mode(), 2 | 4)
        {
            slot.pause_mask = (slot.pause_mask & !mask) | (value & mask);
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/clip_out_tests.rs"]
mod tests;
