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

#[test]
fn animation_loading_owns_field_battle_and_return_waits_and_restores_the_read_cut() -> io::Result<()>
{
    use crate::{
        character_files::SourceSpan,
        combat::{runtime::BattleRuntime, setup::BattleSetup},
        model_resources::{Key, Locator, Source},
    };
    use std::sync::Arc;
    struct PendingAnimation;
    impl Locator for PendingAnimation {
        fn locate(&mut self, _: u16, _: u8, _: u16) -> io::Result<Option<Source>> {
            Ok(Some(Source {
                span: SourceSpan {
                    disk: 1,
                    offset: 0,
                    length: 1,
                },
                packed: None,
            }))
        }
    }
    let key = Key {
        character: 4046,
        selector: 0x1401,
    };
    let poll = |world: &mut World| {
        loading_mask(
            world,
            &mut TriggerRecord {
                kind: 2,
                flags: 0x10,
                ..Default::default()
            },
        )
    };
    for phase in ["field", "battle", "return"] {
        let (mut world, actor) = actor_world();
        if phase != "field" {
            world.battle.runtime = Some(BattleRuntime::new(BattleSetup::default(), false));
        }
        if phase == "return" {
            world.battle.runtime = None;
        }
        world.model_resources.load_animation(
            key,
            0x8000_0000,
            false,
            None,
            &mut PendingAnimation,
        )?;
        assert_eq!(poll(&mut world), 0x10, "{phase}: actual read holds");
        assert!(world.accuracy_fault.is_none());
        assert_eq!(world.loading.waits()[0].owned_bits, 0x10);
        assert_eq!(world.loading.waits()[0].policy_settled_bits, 0);
        let saved = WorldState::capture(&world);
        let digest = world.seeded_digest("animation".into());
        let incarnation = world
            .model_resources
            .animation(key)
            .unwrap()
            .file
            .incarnation;
        world
            .model_resources
            .complete_animation(key, incarnation, Arc::from([42u8]))?;
        assert_eq!(world.model_resources.animation(key).unwrap().file.status, 4);
        assert_eq!(poll(&mut world), 0, "{phase}: raw-ready releases");
        world.actors.get_mut(actor).unwrap().shared_model_load = Some(4);
        assert_eq!(poll(&mut world), 0x10, "{phase}: attachment still holds");
        world.actors.get_mut(actor).unwrap().shared_model_load = Some(0);
        assert_eq!(poll(&mut world), 0);
        saved.restore(&mut world)?;
        assert_eq!(world.seeded_digest("animation".into()), digest);
        assert_eq!(world.model_resources.animation(key).unwrap().file.status, 2);
        assert_eq!(poll(&mut world), 0x10, "{phase}: restored read holds");
    }
    Ok(())
}

#[test]
fn animation_readiness_ignores_preview_drive_duration_and_check_now_opens_no_wait() {
    let mut world = World::new_session(
        GameBuild::Usa,
        crate::world::PlaybackPolicy {
            accuracy: crate::accuracy::AccuracyPolicy::Preview,
            loading_wait_runs: 100,
            unowned_loading_bits_hold: true,
            ..Default::default()
        },
    );
    assert_eq!(
        loading_mask(
            &mut world,
            &mut TriggerRecord {
                kind: 2,
                argument: 0x80,
                flags: 0x10,
                ..Default::default()
            },
        ),
        0
    );
    assert!(world.loading.waits().is_empty());
    assert_eq!(world.loading.checks, 1);
    assert!(world.diagnostics().is_empty());
}
