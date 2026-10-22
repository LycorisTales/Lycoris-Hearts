use super::*;
use crate::{checkpoint::WorldState, flags::EventFlags, rng::EngineRandom, world::PlaybackPolicy};
use lycoris_core::GameBuild;
use std::sync::Arc;

struct NoSources;
impl EventAssets for NoSources {}

fn interpreter() -> Interpreter {
    Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    )
}

#[test]
fn return_event_step2_waits_for_map_request_and_survives_checkpoint() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.battle.field_boot = Some(BattleFieldReturn {
        stage: 6,
        source_prepared: true,
        event_route: true,
    });
    world.application.flags_176 = 0x78;
    let mut interpreter = interpreter();
    assert!(!world.battle_field_starting());
    world.run_battle_field_return(&mut NoSources, &mut interpreter)?;
    assert_eq!(world.battle.field_boot.unwrap().stage, 6);
    assert!(world.field_transition.is_none());
    let saved = WorldState::capture(&world);
    let digest = world.seeded_digest("return-event".into());

    world.application.flags_174 |= 1;
    assert!(world.battle_field_starting());
    world.run_battle_field_return(&mut NoSources, &mut interpreter)?;
    assert!(world.battle.field_boot.is_none());
    assert_eq!(world.application.flags_176 & 8, 0);
    let transition = world.field_transition.unwrap();
    assert_eq!(transition.state, 1);
    assert!(!transition.fade_seen_held);
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("return-event".into()), digest);
    assert_eq!(world.battle.field_boot.unwrap().stage, 6);
    assert!(world.field_transition.is_none());
    Ok(())
}

#[test]
fn field_return_waits_for_animation_reads_but_accepts_ready_four_after_checkpoint() -> io::Result<()>
{
    use crate::{
        character_files::SourceSpan,
        model_resources::{Key, Locator, Source},
    };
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
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.model_reads_idle = Some(true);
    world.battle.field_boot = Some(BattleFieldReturn {
        stage: 3,
        source_prepared: true,
        event_route: false,
    });
    let key = Key {
        character: 4046,
        selector: 0x1401,
    };
    world
        .model_resources
        .load_animation(key, 0x8000_0000, false, None, &mut PendingAnimation)?;
    let incarnation = world
        .model_resources
        .animation(key)
        .unwrap()
        .file
        .incarnation;
    let mut interpreter = interpreter();
    world.run_battle_field_return(&mut NoSources, &mut interpreter)?;
    assert_eq!(world.model_resources.animation(key).unwrap().file.status, 2);
    assert_eq!(world.battle.field_boot.unwrap().stage, 3);
    let saved = WorldState::capture(&world);
    let digest = world.seeded_digest("field-animation-read".into());

    for replay in [false, true] {
        if replay {
            saved.restore(&mut world)?;
            assert_eq!(world.seeded_digest("field-animation-read".into()), digest);
            world.run_battle_field_return(&mut NoSources, &mut interpreter)?;
            assert_eq!(world.battle.field_boot.unwrap().stage, 3);
        }
        assert!(
            world
                .model_resources
                .complete_animation(key, incarnation, Arc::from([42u8]),)?
        );
        assert_eq!(world.model_resources.animation(key).unwrap().file.status, 4);
        world.run_battle_field_return(&mut NoSources, &mut interpreter)?;
        assert_eq!(world.battle.field_boot.unwrap().stage, 4);
    }
    Ok(())
}

#[test]
fn field_task_end_clears_person_character_slots_for_reentry() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.field_active = true;
    let person = world.persons.get_mut(304).unwrap();
    person.phase = 16;
    person.reaction = 3;
    person.percent_bounds = [100, 9000];
    person.through_state = 130;
    person.through_ticks = 5;
    person.includes = [0x0105_0201, 0];
    world.battle_retire_field_task(&mut NoSources, &mut interpreter())?;
    // USA EnablePersonManager(false) 283270 -> DeleteCharacterSlot 29C1F0.
    let person = world.persons.get(304).unwrap();
    assert_eq!(person.phase, 0);
    assert_eq!(person.reaction, 0);
    assert_eq!(person.percent_bounds, [0; 2]);
    assert_eq!((person.through_state, person.through_ticks), (0, 0));
    assert_eq!(person.includes, [0x0100_0201, 0]);
    Ok(())
}
