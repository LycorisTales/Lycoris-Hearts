use super::*;

struct Assets;
impl EventAssets for Assets {
    fn person_act_script_for_action(
        &mut self,
        _: u16,
        _: u16,
        action: u16,
        member: u8,
        _: Option<u32>,
    ) -> io::Result<Option<std::sync::Arc<[u8]>>> {
        assert_eq!(action, 7);
        assert!(matches!(member, 4 | 5));
        Ok(Some(std::sync::Arc::from(&b"EVD\x01"[..])))
    }
}
fn fixture() -> io::Result<World> {
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    world.actors.create(20, 0, None, 0)?;
    let p = world.persons.get_mut(20).unwrap();
    p.list = 7;
    p.phase = 16;
    Ok(world)
}
#[test]
fn authored_talk_is_exclusive_and_disabled_flags_are_respected() -> io::Result<()> {
    let mut world = fixture()?;
    world.persons.get_mut(20).unwrap().flags[0] = 3;
    assert!(!world.request_person_reaction(&mut Assets, 20, 13, None)?);
    world.persons.get_mut(20).unwrap().flags[0] = 0;
    assert!(world.request_person_reaction(&mut Assets, 20, 13, None)?);
    assert!(!world.request_person_reaction(&mut Assets, 20, 12, None)?);
    assert_eq!(world.pending_script_starts[0].mode, 13);
    assert_eq!(world.persons.get(20).unwrap().flags[2] & 12, 4);
    Ok(())
}
#[test]
fn reaction_completion_restores_schedule_and_checkpoint_clone() -> io::Result<()> {
    let mut world = fixture()?;
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );
    assert!(world.request_person_reaction(&mut Assets, 20, 13, None)?);
    world.run_person_reactions(&mut Assets, &mut interpreter)?;
    assert_eq!(world.persons.get(20).unwrap().phase, 32);
    let saved = world.persons.clone();
    world.pending_script_starts.clear();
    world.run_person_reactions(&mut Assets, &mut interpreter)?;
    assert_eq!(world.persons.get(20).unwrap().phase, 37);
    world.persons = saved;
    world.run_person_reactions(&mut Assets, &mut interpreter)?;
    assert_eq!(world.persons.get(20).unwrap().phase, 37);
    for _ in 0..12 {
        world.run_person_reactions(&mut Assets, &mut interpreter)?;
    }
    assert_eq!(world.persons.get(20).unwrap().phase, 16);
    assert_eq!(world.persons.get(20).unwrap().flags[1] & 32, 0);
    Ok(())
}
#[test]
fn ownership_rebuild_clears_missing_actor_and_retains_pending_starts() -> io::Result<()> {
    let mut world = fixture()?;
    let id = world.actors.find(20, 0).unwrap();
    // A different off-map person has no actor, but its stale flags must
    // still disappear during the native all-person reconstruction.
    world.persons.get_mut(21).unwrap().flags[2] = 14;
    let interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(1),
    );
    world.pending_script_starts.push(PendingScriptStart {
        mode: 4,
        script: 100,
        character: 20,
        variant: 0,
    });
    world.pending_script_starts.push(PendingScriptStart {
        mode: 12,
        script: 0,
        character: 20,
        variant: 0,
    });
    world.refresh_person_script_ownership(&interpreter);
    assert_eq!(world.persons.get(21).unwrap().flags[2] & 14, 0);
    assert_eq!(world.persons.get(20).unwrap().flags[2] & 14, 10);
    assert!(world.talk_action_running);
    assert!(world.actors.get(id).is_some());
    Ok(())
}
