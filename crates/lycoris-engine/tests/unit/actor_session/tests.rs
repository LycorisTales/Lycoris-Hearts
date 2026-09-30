use super::*;

#[test]
fn the_direct_switch_word_names_the_slot_the_engine_recovers() {
    let word = (u32::from(3u8).saturating_add(1) << 24) | 7;
    assert_ne!((word >> 24) & 0xFF, 0, "byte 3 zero would take the Ez arm");
    assert_eq!((((word >> 24) & 0xFF) as u8).saturating_sub(1), 3);
    assert_eq!(word & 0x00FF_FFFF, 7);
}

#[test]
fn the_packed_set_id_is_the_engines_own_kind_shift() {
    assert_eq!(ActorSession::animation_set(1, 43), (1 << 10) | 43);
    assert_eq!(ActorSession::animation_set(5, 2), (5 << 10) | 2);
}

#[test]
fn a_synthesized_command_carries_the_header_stepprocess_would_have_read() {
    let decoded = command(0x23, 0x3F, vec![1, 2, 3]);
    assert_eq!(decoded.opcode, 0x23);
    assert_eq!(decoded.argument, 0x3F);
    assert_eq!(decoded.operand_count, 3);
    assert_eq!(decoded.header & 0xFF, 0x23);
    assert_eq!((decoded.header >> 8) & 0xFF, 3);
    assert_eq!((decoded.header >> 16) & 0xFF, 0x3F);
    assert!(!decoded.keep_going);
}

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
