//! Bust-up anchor placement: where each talk portrait's clone stands.
use super::{EventAssets, World};
use crate::animation_colour::{
    ColourDestination, ControllerInterface, ControllerTarget, ModelColourState,
};
use std::io;

fn has_interface(model: &ModelColourState, node: usize, selector: u8) -> bool {
    model.main_entries.iter().flatten().any(|entry| {
        entry.interface == ControllerInterface::Present
            && entry.target == ControllerTarget::Node(node)
            && model
                .main_tracks
                .as_ref()
                .and_then(|tracks| tracks.get(entry.track))
                .and_then(|track| track.channels.get(entry.channel))
                .is_some_and(|channel| channel.selector == selector && channel.axis & 0x0f == 0)
    })
}

impl World {
    pub(super) fn sync_bustup_children(
        &mut self,
        random: &mut crate::rng::EngineRandom,
    ) -> io::Result<()> {
        use crate::actors::CloneOutcome;
        use crate::message::bustup::{CLONE_ID, FLAG_ERASE_MASK};
        use crate::placement::Attachment;

        for portrait in (*self.messages.bustup.slots()).into_iter().flatten() {
            if portrait.erase_delay > 0.0 {
                continue;
            }
            let Some(root) = portrait.clone else { continue };
            let Some(source) = self.actors.get(root).and_then(|a| a.clone_of) else {
                continue;
            };
            let sources = self.actors.descendants_native(source);
            let mut copies = [None; crate::actors::ACTOR_SLOTS];
            copies[source.index as usize] = Some(root);
            let mut stale = Vec::new();
            for child in self
                .actors
                .descendants_native(root)
                .into_iter()
                .skip(1)
                .rev()
            {
                let Some(owner) = self.actors.get(child).and_then(|a| a.clone_of) else {
                    continue;
                };
                if sources.contains(&owner) {
                    copies[owner.index as usize] = Some(child);
                } else {
                    stale.push(child);
                }
            }
            for &id in sources.iter().skip(1) {
                let Some(actor) = self.actors.get(id) else {
                    continue;
                };
                let Some(Attachment::CharacterBone {
                    parent,
                    bone,
                    transform,
                }) = actor.attachment
                else {
                    continue;
                };
                let Some(parent) = copies[parent.index as usize] else {
                    continue;
                };
                let hidden = !portrait.visible()
                    || portrait.flags & FLAG_ERASE_MASK != 0
                    || actor.render.no_render;
                let scale = actor.animation.applied.runtime_root_scale();
                let child = if let Some(copy) = copies[id.index as usize] {
                    copy
                } else {
                    if !actor.data_attached || actor.clone_of.is_some() {
                        continue;
                    }
                    let CloneOutcome::Created(copy) =
                        self.actors.create_clone(id, 0, CLONE_ID, self.tick)?
                    else {
                        continue;
                    };
                    self.object_registration.register_actor(copy)?;
                    self.clone_tree_created(copy, Some(&mut *random));
                    self.equipment_character_created(copy)?;
                    self.initialize_bustup_clone(copy, portrait.slot(), portrait.variant);
                    copies[id.index as usize] = Some(copy);
                    copy
                };
                if !matches!(self.actors.get(child).and_then(|a| a.attachment),
                    Some(Attachment::CharacterBone { parent: p, bone: b, .. }) if p == parent && b == bone)
                {
                    self.actors.set_attachment_native(
                        child,
                        Some(Attachment::CharacterBone {
                            parent,
                            bone,
                            transform,
                        }),
                    )?;
                }
                let actor = self.actors.get_mut(child).unwrap();
                actor.set_chara_position(transform.local.position);
                actor.set_local_posture(transform.local.posture);
                actor.render.no_render = hidden;
                actor.animation.applied.set_portrait_scale(scale);
            }
            for child in stale {
                self.remove_actor(child)?;
            }
        }
        Ok(())
    }

    /// The portrait owns its camera anchor after the clone animation writes
    /// local channels. Store the local changes in the existing applied
    /// hierarchy so publication, complement captures and checkpoints agree.
    /// Every live bust-up's placement at once; the Run applies only the calls
    /// the game makes ([`Self::apply_bustup_set_positions`]).
    #[cfg(test)]
    pub(super) fn run_bustup_anchors(&mut self, assets: &mut dyn EventAssets) -> io::Result<()> {
        let clones: Vec<_> = self
            .messages
            .bustup
            .slots()
            .iter()
            .flatten()
            .filter_map(|bustup| bustup.clone)
            .collect();
        self.run_bustup_anchors_for(assets, &clones)
    }

    /// The placement calls the bust-ups made since the last drain, in call
    /// order: the default clone parameters' (from init and from a slot move's
    /// re-init) inside the callback that made them, and the update's, which an
    /// erase delay skips. Answers whether any ran.
    pub(super) fn apply_bustup_set_positions(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<bool> {
        let clones = self.messages.bustup.take_set_positions();
        if clones.is_empty() {
            return Ok(false);
        }
        self.run_bustup_anchors_for(assets, &clones)?;
        Ok(true)
    }

    /// Places each of `clones` whose bust-up is still live.
    fn run_bustup_anchors_for(
        &mut self,
        assets: &mut dyn EventAssets,
        clones: &[crate::actors::ActorId],
    ) -> io::Result<()> {
        for &id in clones {
            let Some(bustup) = self
                .messages
                .bustup
                .slots()
                .iter()
                .flatten()
                .find(|bustup| bustup.clone == Some(id))
                .copied()
            else {
                continue;
            };
            let Some(actor) = self.actors.get(id) else {
                continue;
            };
            let applied = &actor.animation.applied;
            let anchor = applied.node_named(b"BustupBase");
            let anchor_object = anchor.or_else(|| {
                actor
                    .animation
                    .colours
                    .as_ref()?
                    .layout
                    .nodes
                    .iter()
                    .position(|node| {
                        matches!(
                            node.destination,
                            ColourDestination::Unqualified {
                                category: 3,
                                node_type: 0
                            }
                        )
                    })
            });
            let mut follow = bustup.position_scale >= 1.0;
            let mut reset_rotation = bustup.position_flag;
            // A clone samples at its source's counter. Its animation ring is
            // not advanced independently.
            let frame = actor
                .animation
                .clone_source
                .and_then(|source| self.actors.get(source))
                .map_or_else(|| actor.anim.counter(), |source| source.anim.counter());
            if let Some(address) = actor.animation.clip
                && let Some(model) = actor.animation.colours.as_ref()
                && model.main_entries.is_some()
            {
                // The playing animation signal is zero when slot 10/axis 0
                // has no interface, otherwise the sampled scalar plus 0.01.
                let signal = if let Some(node) = anchor_object
                    && has_interface(model, node, 10)
                {
                    let name = applied.raw_name(node).unwrap_or_default();
                    actor
                        .animation
                        .controller_source(address)
                        .signal(assets, address, &name, frame)?
                        .map_or(0.0, |value| value + 0.01)
                } else {
                    0.0
                };
                follow = signal >= 1.0;
                reset_rotation |= anchor_object.is_none_or(|node| !has_interface(model, node, 1));
            }
            if !follow && !reset_rotation {
                continue;
            }
            let y = applied
                .node_named(b"Bip01")
                .and_then(|node| applied.point(node))
                .map_or(actor.placement.position.y, |local| local.position[1]);
            let local = anchor.and_then(|node| applied.point(node));
            let Some(actor) = self.actors.get_mut(id) else {
                continue;
            };
            if let Some(node) = anchor
                && let Some(mut local) = local
            {
                if follow {
                    local.position[1] = y;
                }
                if reset_rotation {
                    local.rotation = [0.0, 0.0, 0.0, 1.0];
                }
                actor.animation.applied.apply_dynamics_node(
                    u32::try_from(node)
                        .map_err(|_| io::Error::other("bustup anchor node ordinal overflow"))?,
                    local.position,
                    local.rotation,
                );
            } else {
                // The default clone placement uses the clone hierarchy root when
                // the selected model has no named bust-up base node.
                if follow {
                    actor.placement.position.y = y;
                }
                if reset_rotation {
                    actor.placement.posture = crate::placement::Posture::default();
                }
            }
        }
        Ok(())
    }

    /// An attached child's world is built from its parent's node when the
    /// child is drawn, so a weapon copied along with a bust-up clone is in the
    /// portrait's hand on its first frame. Attachments are folded once per
    /// Run, at the Differ stage, before the message phase creates the clone and
    /// moves its anchor; without this the copy keeps its source's field
    /// placement for one frame. Fold the portraits' descendants again, parents
    /// first.
    pub(super) fn fold_bustup_children(&mut self, assets: &mut dyn EventAssets) -> io::Result<()> {
        let mut parents: Vec<_> = self
            .messages
            .bustup
            .slots()
            .iter()
            .flatten()
            .filter_map(|bustup| bustup.clone)
            .collect();
        let mut folded = Vec::new();
        while !parents.is_empty() && folded.len() < crate::actors::ACTOR_SLOTS {
            let children: Vec<_> = self
                .actors
                .iter()
                .filter(|actor| {
                    !folded.contains(&actor.id)
                        && matches!(
                            actor.attachment,
                            Some(crate::placement::Attachment::CharacterBone { parent, .. })
                                if parents.contains(&parent)
                        )
                })
                .map(|actor| actor.id)
                .collect();
            for &child in &children {
                self.fold_attached_placement(assets, child)?;
            }
            folded.extend_from_slice(&children);
            parents = children;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/bustup_anchor_tests.rs"]
mod tests;
