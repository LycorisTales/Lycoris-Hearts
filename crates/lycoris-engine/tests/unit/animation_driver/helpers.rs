use super::*;

impl AnimationDriver {
    pub(crate) fn take_switch(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
        arm: SwitchArm,
        sync: f32,
    ) -> io::Result<()> {
        self.take_switch_prepared(actors, assets, id, arm, sync, None)
    }
}
