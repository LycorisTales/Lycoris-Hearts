//! CTalkBustup::SetPosition, USA 002EF650..002EF7B0.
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
    /// The portrait owns its camera anchor after the clone animation writes
    /// local channels. Store the native local changes in the existing applied
    /// hierarchy so publication, complement captures and checkpoints agree.
    /// Every live bust-up's SetPosition at once; the Run applies only the
    /// calls the console makes ([`Self::apply_bustup_set_positions`]).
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

    /// The `SetPosition` calls (USA2EF650) the bust-ups made since the last
    /// drain, in call order: SetDefaultCloneParam's (2F0378, from Init and
    /// from a slot move's ReInit) inside the callback that made them, and
    /// Process's (2EFDE8), which an erase delay skips (2EFD28..2EFD80).
    /// Answers whether any ran.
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

    /// `SetPosition` for each of `clones` whose bust-up is still live.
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
            // A clone samples at its source's counter. Its CharacterAnim ring
            // is not advanced independently (USA 28CAD8..28CB24).
            let frame = actor
                .animation
                .clone_source
                .and_then(|source| self.actors.get(source))
                .map_or_else(|| actor.anim.counter(), |source| source.anim.counter());
            if let Some(address) = actor.animation.clip
                && let Some(model) = actor.animation.colours.as_ref()
                && model.main_entries.is_some()
            {
                // GetPlayingAnimationSignal returns zero when slot10/axis0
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
                // SetDefaultCloneParam uses the clone hierarchy root when
                // the selected model has no named BustupBase.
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

    /// CHierarchicalObject::MakeMatrix 1CEB4C builds an attached child's
    /// world from its parent's node when the child is drawn, so a weapon that
    /// CreateCloneCharacter copies along with a bust-up is in the portrait's
    /// hand on its first frame. This port folds attachments once per Run, at
    /// the Differ stage, before the message phase creates the clone and moves
    /// its anchor; without this the copy keeps its source's field placement
    /// for one frame. Fold the portraits' descendants again, parents first.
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
