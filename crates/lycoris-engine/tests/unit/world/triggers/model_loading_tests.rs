use super::*;
use crate::{
    actors::{CreateOutcome, ModelLoadState},
    checkpoint::WorldState,
};
use lycoris_core::{DiskIndex, GameBuild};
use std::io;

struct ModelSource {
    ready: Option<bool>,
    idle: Option<bool>,
}
impl crate::world::EventAssets for ModelSource {
    fn model_reads_idle(&self) -> Option<bool> {
        self.idle
    }
    fn model_read_complete(&mut self, _disk: DiskIndex, _selector: u8) -> io::Result<Option<bool>> {
        Ok(self.ready)
    }
}

fn actor_world() -> (World, crate::actors::ActorId) {
    let mut world = World::new_session(GameBuild::Usa, Default::default());
    let file = crate::placement::character_file(1, GameBuild::Usa).unwrap();
    let CreateOutcome::Created(id) = world.actors.create(1, 0, Some(file), 0).unwrap() else {
        panic!("character slot required");
    };
    world.actors.get_mut(id).unwrap().modelling_selector = Some(1);
    world.actors.get_mut(id).unwrap().model_load = ModelLoadState::Requested;
    (world, id)
}

fn poll(world: &mut World) -> u16 {
    loading_mask(
        world,
        &mut TriggerRecord {
            kind: 2,
            flags: 0x0008,
            ..Default::default()
        },
    )
}

#[test]
fn model_read_waits_for_source_and_character_run_then_restores() -> io::Result<()> {
    let (mut world, id) = actor_world();
    let mut source = ModelSource {
        ready: Some(false),
        idle: Some(false),
    };
    world.prepare_pending_model_reads(&mut source)?;
    assert_eq!(poll(&mut world), 0x0008);
    source.ready = Some(true);
    source.idle = Some(true);
    world.prepare_pending_model_reads(&mut source)?;
    assert_eq!(
        world.actors.get(id).unwrap().model_load,
        ModelLoadState::SourceReady
    );
    assert_eq!(poll(&mut world), 0x0008);
    let saved = WorldState::capture(&world);
    let digest = world.seeded_digest("model".into());
    world.complete_ready_model_reads();
    assert_eq!(
        world.actors.get(id).unwrap().model_load,
        ModelLoadState::Idle
    );
    assert_eq!(poll(&mut world), 0);
    assert_ne!(world.seeded_digest("model".into()), digest);
    saved.restore(&mut world)?;
    assert_eq!(
        world.actors.get(id).unwrap().model_load,
        ModelLoadState::SourceReady
    );
    assert_eq!(world.model_reads_idle, Some(true));
    assert_eq!(world.seeded_digest("model".into()), digest);
    Ok(())
}

#[test]
fn missing_model_receipt_remains_strictly_unknown() -> io::Result<()> {
    let (mut world, id) = actor_world();
    let mut source = ModelSource {
        ready: None,
        idle: Some(true),
    };
    world.prepare_pending_model_reads(&mut source)?;
    assert_eq!(
        world.actors.get(id).unwrap().model_load,
        ModelLoadState::Unowned
    );
    assert_eq!(poll(&mut world), 0x0008);
    assert_eq!(world.accuracy_fault.as_ref().unwrap().finding, "SC17");
    Ok(())
}
