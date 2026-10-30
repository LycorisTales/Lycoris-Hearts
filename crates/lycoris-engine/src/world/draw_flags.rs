//! CHierarchicalObject+0x6C draw bits of a character's objects, read from the
//! state the renderer already keeps: bit 0x01 (no-render), 0x20 (the
//! SetVisibility gate) and 0x40 (hidden below 0.5). Command_36 selector 0
//! (2CFA58) tests `& 0x41`.
use super::{EventAssets, World};
use crate::{actors::ActorId, animation_colour::ColourDestination};
use std::io;

fn unsupported(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, reason)
}

impl World {
    /// The bits of CCharacter+5C (`node` None, or the object bound to it) or
    /// of one handler object of the attached model.
    pub(super) fn object_draw_flags(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        node: Option<usize>,
    ) -> io::Result<u8> {
        crate::animation_driver::AnimationDriver::prepare_colour_model(
            &mut self.actors,
            assets,
            id,
        )?;
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| io::Error::other("draw-flag owner vanished"))?;
        let root = actor.bound_root_node();
        let Some(node) = node.filter(|node| root != Some(*node)) else {
            return actor.root_draw_flags().ok_or_else(|| {
                unsupported("CCharacter+5C binding needs the attached model's layout")
            });
        };
        let model = actor
            .animation
            .colours
            .as_ref()
            .ok_or_else(|| unsupported("named object draw bits need the model's layout"))?;
        let source = model
            .layout
            .nodes
            .get(node)
            .ok_or_else(|| io::Error::other("draw-flag node outside the model"))?;
        // SetNoRenderFlag 239020 writes bit 0 for categories 0/2/3 except
        // type 0x17, and sends type 0x0A to its +0x3E4 engine object. Every
        // CCharacter+0x0A bit-0 writer (Command_22 2D3EC8, AttachModeling
        // 28B9B8, SetNoRenderFlagWithChild 28AD4C, CreateClone 28A64C, ...)
        // calls it on the handler, so the bit is the character's no-render.
        let (category, node_type) = match source.destination {
            ColourDestination::Mesh(_) => (0, source.source_node_type),
            ColourDestination::ParticleEngine(_) => (0, 0x0a),
            ColourDestination::Unqualified {
                category,
                node_type,
            } => (category, node_type),
        };
        let no_render = matches!(category, 0 | 2 | 3)
            && !matches!(node_type, 0x17 | 0x0a)
            && actor.data_attached
            && actor.render.no_render;
        let fields = actor.animation.applied.object_fields(node);
        let gate = fields
            .and_then(|fields| fields.visibility_gate_6c)
            .ok_or_else(|| unsupported("object +6C gate has no CreateTree seed"))?;
        let forced = fields.and_then(|fields| fields.hidden_6c_40) == Some(true);
        let mut flags = u8::from(no_render);
        if gate {
            flags |= 0x20;
            // SetVisibility 1CE8B0..1CE8F0 and CRendererObject::Run
            // 219160..2191A8 keep bit 0x40 from the inherited visibility.
            if self.inherited_visibility(assets, id, node)? < 0.5 {
                flags |= 0x40;
            }
        } else if forced {
            // Ungated, only CSsfHandler2::SetVisibility 312B04/312838 moves it.
            flags |= 0x40;
        }
        Ok(flags)
    }

    /// CCharacter::SetVisibilityWithChild 28AC50: CSsfHandler2::SetVisibility
    /// 3128E0 on the handler, then the same on every child character
    /// (GetChildrenClass 28A680). Per object (category 1 and type 0x17 never,
    /// category 4's entry +0 byte never, `name` a strncmp prefix when given):
    /// SetVisibility 1CE870 stores `+0x200`, and bit 0x40 is forced from
    /// GetInheritVisibility 1CE910 < 0.5 without the gate. `with_child` sends
    /// an object with tree children to SetVisibilityWithChild 312760, which
    /// writes the whole subtree under the same class tests.
    pub(crate) fn character_set_visibility(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        value: f32,
        name: Option<&[u8]>,
        with_child: bool,
    ) -> io::Result<()> {
        let mut visited = Vec::new();
        let mut pending = vec![id];
        while let Some(current) = pending.pop() {
            if visited.contains(&current) || visited.len() >= crate::actors::ACTOR_SLOTS {
                continue;
            }
            visited.push(current);
            self.handler_set_visibility(assets, current, value, name, with_child)?;
            pending.extend(
                self.actors
                    .iter()
                    .filter_map(|actor| match actor.attachment {
                        Some(crate::placement::Attachment::CharacterBone { parent, .. })
                            if parent == current =>
                        {
                            Some(actor.id)
                        }
                        _ => None,
                    }),
            );
        }
        Ok(())
    }

    /// CSsfHandler2::SetVisibility 3128E0 on one character's handler. A
    /// character without an attached model has no handler (28AC84).
    pub(crate) fn handler_set_visibility(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        value: f32,
        name: Option<&[u8]>,
        with_child: bool,
    ) -> io::Result<()> {
        if self.actors.get(id).is_none_or(|actor| !actor.data_attached) {
            return Ok(());
        }
        crate::animation_driver::AnimationDriver::prepare_colour_model(
            &mut self.actors,
            assets,
            id,
        )?;
        // A source without a model layout has no objects this port draws.
        let Some(model) = self
            .actors
            .get(id)
            .and_then(|actor| actor.animation.colours.clone())
        else {
            return Ok(());
        };
        let class = |node: &crate::animation_colour::ColourModelNode| match node.destination {
            ColourDestination::Mesh(_) => (0, node.source_node_type),
            ColourDestination::ParticleEngine(_) => (0, 0x0a),
            ColourDestination::Unqualified {
                category,
                node_type,
            } => (category, node_type),
        };
        // 3129A0..312A5C: an entry with an object, entry +0 clear (only the
        // category-4 CreateTree arms 23E0B4.. set it), not type 0x17 and
        // not category 1.
        let eligible = |node: &crate::animation_colour::ColourModelNode| {
            let (category, node_type) = class(node);
            !matches!(category, 1 | 4) && node_type != 0x17
        };
        let prefix = name.map(|name| {
            let end = name
                .iter()
                .position(|byte| *byte == 0)
                .unwrap_or(name.len());
            &name[..end.min(16)]
        });
        let mut targets = Vec::new();
        for (index, node) in model.layout.nodes.iter().enumerate() {
            if !eligible(node) {
                continue;
            }
            // 312A68..312A88: strncmp over the requested name's length.
            if let Some(prefix) = prefix.filter(|prefix| !prefix.is_empty())
                && !node.name.starts_with(prefix)
            {
                continue;
            }
            targets.push(index);
            if with_child {
                // 312A9C..312AB8 / 312858..3128B4: the subtree. Below the
                // matched object only entry +0 (category 4) and type 0x17
                // skip an object (3127A0..3127F4), and the walk goes on.
                let graph = self
                    .attach_graph(assets, id)?
                    .ok_or_else(|| unsupported("SetVisibilityWithChild needs the hierarchy"))?;
                let skeleton = self.attach_graphs[graph]
                    .skeleton
                    .as_ref()
                    .ok_or_else(|| unsupported("SetVisibilityWithChild needs the hierarchy"))?;
                let parents = (0..skeleton.nodes())
                    .map(|node| skeleton.parent(node))
                    .collect::<Vec<_>>();
                let children = |parent: usize| {
                    (0..parents.len())
                        .filter(|child| parents[*child] == Some(parent as u32))
                        .collect::<Vec<_>>()
                };
                let mut stack = children(index);
                while let Some(current) = stack.pop() {
                    if targets.len() > model.layout.nodes.len() {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "SetVisibilityWithChild hierarchy cycle",
                        ));
                    }
                    if model.layout.nodes.get(current).is_some_and(|node| {
                        let (category, node_type) = class(node);
                        category != 4 && node_type != 0x17
                    }) {
                        targets.push(current);
                    }
                    stack.extend(children(current));
                }
            }
        }
        for node in targets {
            // 312A2C..312A50 / 3127B4..3127E4: type 0x0A sends the call to its
            // particle engine (+0x3E4). An emitter with +0x49B bit 0 (set by
            // CreateParticles 234970 from SSFPARTICLE+0x31: a together emitter
            // on its partner's engine) or a NULL engine is skipped.
            let node = if class(&model.layout.nodes[node]).1 == 0x0a {
                match model.renderer_node_binding(node) {
                    Ok(Some(engine)) if engine == node => node,
                    Ok(_) => continue,
                    Err(reason) => return Err(unsupported(reason)),
                }
            } else {
                node
            };
            // SetVisibility 1CE884 first, so the inherited read sees it.
            if let Some(actor) = self.actors.get_mut(id) {
                actor
                    .animation
                    .applied
                    .write_visibility_for_node(&model, node as u32, value)?;
            }
            // GetInheritVisibility is the object's own +0x200 unless +0x20C
            // bit 0x200 sends it up the parent chain.
            let inherits = self
                .actors
                .get(id)
                .and_then(|actor| actor.animation.applied.object_fields(node))
                .and_then(|fields| fields.inherit_visibility_20c)
                .unwrap_or(false);
            let hidden = if inherits {
                self.inherited_visibility(assets, id, node)? < 0.5
            } else {
                value < 0.5
            };
            let Some(actor) = self.actors.get_mut(id) else {
                break;
            };
            actor.animation.applied.force_visibility_for_node(
                &model,
                node as u32,
                value,
                hidden,
            )?;
            // A gated object's Run 219160 recomputes 0x40 from +0x200, which
            // the renderer's gated visibility rows carry (no rate starts, none
            // is cancelled). An ungated one keeps the forced bit, which
            // Session publishes from `hidden_6c_40` instead.
            let gated = actor
                .animation
                .applied
                .object_fields(node)
                .and_then(|fields| fields.visibility_gate_6c)
                == Some(true);
            if gated {
                actor.auto_rate.sync_node_visibility(node as u32, value);
            }
        }
        Ok(())
    }

    /// SetVisibility 1CE88C..1CE8AC: the object's +0x200 times its parent's
    /// GetInheritVisibility 1CE910 while +0x20C bit 0x200 is set.
    fn inherited_visibility(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        node: usize,
    ) -> io::Result<f32> {
        let graph = self
            .attach_graph(assets, id)?
            .ok_or_else(|| unsupported("visibility inheritance needs the model hierarchy"))?;
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| io::Error::other("draw-flag owner vanished"))?;
        let skeleton = self.attach_graphs[graph]
            .skeleton
            .as_ref()
            .ok_or_else(|| unsupported("visibility inheritance needs the model hierarchy"))?;
        let root = actor.bound_root_node();
        let fields = |index: usize| actor.animation.applied.object_fields(index);
        // The root's +0x20C is 0 (23A95C); others keep SSF +0x14.
        let inherits = |index: usize| {
            root != Some(index)
                && fields(index)
                    .and_then(|fields| fields.inherit_visibility_20c)
                    .unwrap_or(false)
        };
        let visibility = |index: usize| {
            fields(index)
                .and_then(|fields| fields.visibility_200)
                .unwrap_or(1.0)
        };
        let mut chain = vec![node];
        let mut current = node;
        while inherits(current) {
            let Some(parent) = skeleton.parent(current) else {
                break;
            };
            if chain.len() > skeleton.nodes() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "visibility inheritance cycle",
                ));
            }
            current = parent as usize;
            chain.push(current);
        }
        let mut value = visibility(current);
        for &index in chain.iter().rev().skip(1) {
            value = visibility(index) * value;
        }
        Ok(value)
    }
}
