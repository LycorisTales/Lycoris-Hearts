use super::*;
use crate::{
    actors::CreateOutcome,
    dynamics::{IDENTITY, NodeChannels},
    placement,
};
use lycoris_core::{DiskIndex, GameBuild};
use std::sync::Arc;

struct OneShot {
    calls: usize,
}
impl EventAssets for OneShot {
    fn actor_node_tree(
        &mut self,
        _: DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<crate::particles::tree::Hierarchy>>> {
        self.calls += 1;
        Ok(None)
    }
}

#[test]
fn retained_hierarchy_survives_one_shot_provider_but_model_change_requires_source() -> io::Result<()>
{
    let mut actors = ActorStore::new();
    let file = placement::character_file(1061, GameBuild::Usa)
        .ok_or_else(|| io::Error::other("fixture character file absent"))?;
    let CreateOutcome::Created(id) = actors.create(1061, 0, Some(file), 0)? else {
        return Err(io::Error::other("fixture actor not created"));
    };
    actors
        .get_mut(id)
        .unwrap()
        .animation
        .applied
        .prepare_nodes(
            &[[0; 16]],
            &[NodeChannels {
                position: [0.; 3],
                rotation: [0., 0., 0., 1.],
                scale: [1.; 3],
                pivot: IDENTITY,
                runtime_root: false,
            }],
        )?;
    let mut provider = OneShot { calls: 0 };
    prepare(&mut actors, &mut provider, id, 0, &[0])?;
    assert_eq!(provider.calls, 0, "retained live model must not refetch");
    actors.get_mut(id).unwrap().invalidate_model_facts();
    let error = prepare(&mut actors, &mut provider, id, 1, &[0]).unwrap_err();
    assert_eq!(provider.calls, 1, "model change must demand new source");
    let fault = error
        .get_ref()
        .and_then(|value| value.downcast_ref::<crate::accuracy::UnsupportedBehavior>())
        .ok_or_else(|| io::Error::other("missing typed Scale source fault"))?;
    assert_eq!(fault.finding, "AM20");
    Ok(())
}
