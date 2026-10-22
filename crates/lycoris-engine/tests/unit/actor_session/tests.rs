use super::*;

#[test]
fn checkpoint_restores_session_controls_as_well_as_world() -> io::Result<()> {
    let mut session = ActorSession::new(GameBuild::Usa, Box::new(crate::world::NoAssets));
    session.run()?;
    session.set_dynamics_enabled(false);
    let checkpoint = session.checkpoint();
    session.run()?;
    session.set_dynamics_enabled(true);
    session.entity = 2044;
    session.variant = 7;
    session.actor = Some(ActorId {
        index: 0,
        generation: 0,
    });
    session.restore(checkpoint)?;
    assert_eq!(session.tick(), 1);
    assert!(!session.dynamics_enabled);
    assert_eq!(session.entity, 0);
    assert_eq!(session.variant, 0);
    assert_eq!(session.actor, None);
    assert_eq!(session.world().tick(), 1);
    Ok(())
}

#[test]
fn a_world_with_no_actor_runs_and_publishes_nothing() -> io::Result<()> {
    let mut session = ActorSession::new(GameBuild::Usa, Box::new(crate::world::NoAssets));
    session.run()?;
    assert_eq!(session.tick(), 1);
    assert!(session.frame().is_none());
    Ok(())
}
