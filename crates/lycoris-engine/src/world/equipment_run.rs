//! Live USA equipment Element::Run callbacks (297C30..297F6C).
use super::*;
use crate::equipment_element::EquipmentRunOwner;
use crate::placement::{AttachedTransform, Attachment, Placement, Posture, Vector3};

pub(super) struct EquipmentRunContext<'a> {
    pub world: &'a mut World,
    pub assets: &'a mut dyn EventAssets,
    pub interpreter: Option<&'a mut crate::interpreter::Interpreter>,

    pub released: Vec<ActorId>,
}

#[cfg(test)]
#[path = "../../tests/unit/world/equipment_run/tests.rs"]
mod tests;

impl EquipmentRunOwner<ActorId> for EquipmentRunContext<'_> {
    fn is_loading(&mut self, child: &ActorId, mask: u16) -> io::Result<i32> {
        let actor = self.world.actors.get(*child).ok_or_else(|| {
            io::Error::other("equipment child handle was released without its list callback")
        })?;
        // IsLoadingData281130 calls LoadCheck::IsLoading280610, whose mask
        // is always truncated to03FF. Equipment numbers3001..3186 do not
        // enter the subsequent person-child lookup (number<305).
        if !(3001..3187).contains(&actor.number) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "equipment Run loading query outside the traced equipment number band",
            ));
        }
        let pending = actor.shared_model_load.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "equipment child has no shared model load-check owner",
            )
        })?;
        let action = self
            .world
            .action_bindings
            .get(child)
            .is_some_and(|b| b.pending);
        Ok(i32::from(
            (pending | if action { 2 } else { 0 }) & mask & 0x3ff != 0,
        ))
    }

    fn parent_no_render(&mut self, parent: &ActorId) -> io::Result<bool> {
        let actor = self.world.actors.get(*parent).ok_or_else(|| {
            io::Error::other("equipment parent was released without its list callback")
        })?;
        Ok(!actor.data_attached || actor.render.no_render)
    }

    fn attach_data(&mut self, child: &ActorId, no_render: bool) -> io::Result<()> {
        self.world.attach_actor_model_handler_with_scripts(
            self.assets,
            self.interpreter.as_deref_mut(),
            *child,
            no_render,
        )?;
        Ok(())
    }

    fn attach_parent(
        &mut self,
        child: &ActorId,
        parent: &ActorId,
        bone: &[u8; 9],
    ) -> io::Result<bool> {
        // USA28A900 first DetachParents an existing character parent with
        // mode0. Preserve local position/posture, not the published world.
        let actor =
            self.world.actors.get_mut(*child).ok_or_else(|| {
                io::Error::other("equipment child disappeared before AttachParent")
            })?;
        if let Some(Attachment::CharacterBone { transform, .. }) = actor.attachment {
            actor.placement = transform.local;
            actor.attachment = None;
            actor.attachment_serial = 0;
        }
        // A remaining background root is the native root+208 rejection.
        if actor.attachment.is_some() {
            return Ok(false);
        }
        if !self
            .world
            .actors
            .get(*parent)
            .is_some_and(|a| a.data_attached)
        {
            return Ok(false);
        }
        let mut name = [0u8; 16];
        name[..9].copy_from_slice(bone);
        let node = match self
            .world
            .attachment_parent_matrix(self.assets, *parent, &name)?
        {
            AttachNode::Resolved(node) => node,
            AttachNode::NameAbsent => return Ok(false),
            AttachNode::NotSearchable => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "attached equipment parent has no owned searchable model graph",
                ));
            }
        };
        let actor = self.world.actors.get_mut(*child).unwrap();
        let local = actor.placement;

        let world = Placement::from_matrix(&crate::dynamics::multiply(&node, &local.matrix()));
        actor.placement = world;
        let attachment = Some(Attachment::CharacterBone {
            parent: *parent,
            bone: name,
            transform: AttachedTransform {
                local,
                world,
                resolved: true,
                local_written: false,
                keep_world: false,
            },
        });
        // Manager AttachParent2906B8 also synchronizes the rotate controller.
        actor.rotate.set_chara_posture(local.posture);
        self.world
            .actors
            .set_attachment_native(*child, attachment)?;
        self.world.event_leave_parent_changed(*child, true);
        Ok(true)
    }

    fn delete_character(&mut self, child: &ActorId) -> io::Result<()> {
        let released = self.world.actors.clone_deletion_order(*child);
        if self.world.remove_actor_with_scripts(
            self.assets,
            self.interpreter.as_deref_mut(),
            *child,
        )? {
            self.released.extend(released);
            self.world.stats.actors_removed = self.world.stats.actors_removed.saturating_add(1);
        }
        Ok(())
    }

    fn reset_transform(&mut self, child: &ActorId) -> io::Result<()> {
        let actor = self.world.actors.get_mut(*child).ok_or_else(|| {
            io::Error::other("equipment child disappeared before transform reset")
        })?;

        actor.set_local_posture(Posture::default());
        actor.rotate.set_chara_posture(Posture::default());
        actor.set_local_position(Vector3::ZERO);
        Ok(())
    }

    fn clear_collision(&mut self, child: &ActorId) -> io::Result<()> {
        let actor = self.world.actors.get_mut(*child).ok_or_else(|| {
            io::Error::other("equipment child disappeared before collision clear")
        })?;
        actor.floor.attribute = 0;
        if actor.collision_override {
            actor.collision_stash = 0;
        }
        Ok(())
    }

    fn clear_render_flags(&mut self, child: &ActorId) -> io::Result<()> {
        let actor = self.world.actors.get_mut(*child).ok_or_else(|| {
            io::Error::other("equipment child disappeared before render flag clear")
        })?;
        actor.render.differential_motion = false;
        actor.render.hierarchy_transform = false;
        actor.floor.landscape_follow = false;
        Ok(())
    }

    fn play_attach_fade(&mut self, child: &ActorId, duration: f32) -> io::Result<()> {
        self.world.equipment_fade_play(*child, duration, 0.0, 1.0)
    }
}
