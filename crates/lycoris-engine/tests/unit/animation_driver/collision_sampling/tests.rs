use super::*;
use crate::{
    actors::{ActorStore, CloneOutcome, CreateOutcome},
    animation_colour::ColourModelLayout,
    animation_precreate::collision::CollisionControllerLayout,
    placement::character_file,
};
use lycoris_core::{DiskIndex, GameBuild};
use std::sync::Arc;

struct DeferredCloneAssets {
    rta_reads: usize,
}
impl EventAssets for DeferredCloneAssets {
    fn actor_colour_layout(
        &mut self,
        _: DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<ColourModelLayout>>> {
        Ok(Some(Arc::new(ColourModelLayout { nodes: Vec::new() })))
    }
    fn actor_precreated_collision_layout(
        &mut self,
        _: DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<CollisionControllerLayout>>> {
        self.rta_reads += 1;
        Ok(Some(Arc::new(CollisionControllerLayout {
            handler_present: true,
            nodes: Vec::new(),
            volume_count: 1,
            volume_words: vec![[0; 8]],
        })))
    }
}

#[test]
fn deferred_clone_model_prepare_preserves_native_null_rta_handler() -> io::Result<()> {
    let mut actors = ActorStore::new();
    let file = character_file(1141, GameBuild::Usa);
    let CreateOutcome::Created(source) = actors.create(1141, 0, file, 0)? else {
        unreachable!()
    };
    let actor = actors.get_mut(source).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    let CloneOutcome::Created(clone) = actors.create_clone(source, 0, 0x4000_00f0, 1)? else {
        return Err(io::Error::other("deferred clone refused"));
    };
    assert!(actors.get(clone).unwrap().animation.colours.is_none());
    let mut assets = DeferredCloneAssets { rta_reads: 0 };
    AnimationDriver::prepare_colour_model(&mut actors, &mut assets, clone)?;
    assert!(actors.get(clone).unwrap().animation.colours.is_some());
    assert_eq!(
        assets.rta_reads, 0,
        "deferred clone SSF prepare must not attach selected-model RTA"
    );
    let collision = &actors.get(clone).unwrap().animation.collision_fields;
    assert!(collision.installed());
    assert!(!collision.layout().handler_present);
    assert!(collision.volumes().is_empty());
    Ok(())
}
