use super::*;
use crate::{
    game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
    world::{NoAssets, PlaybackPolicy, application::ProcessTask},
};
fn fixture() -> io::Result<(PersistentGameState, SpecialEffectCollection)> {
    let seed = SessionSeed::blank(
        lycoris_core::GameBuild::Usa,
        "status".into(),
        vec![0; ITEM_PARAMETER_BYTES].into(),
    )?;
    Ok((
        seed.ready().unwrap().state.clone(),
        SpecialEffectCollection {
            equipment_owned: true,
            ..Default::default()
        },
    ))
}
#[test]
fn status_replacement_latches_and_native_vetoes() -> io::Result<()> {
    let (mut state, mut effects) = fixture()?;
    let byte = |s: &PersistentGameState| s.people.get(1).unwrap().prefix()[0x54];
    let bonus = |s: &PersistentGameState| {
        i16::from_le_bytes(
            s.people.get(1).unwrap().prefix()[0x1e..0x20]
                .try_into()
                .unwrap(),
        )
    };
    effects.execute_equipment_effect(&mut state, 1, 0x9008, (-1f32).to_bits())?;
    assert_eq!(byte(&state), 8);
    assert_eq!(bonus(&state), -9990);
    effects.execute_equipment_effect(&mut state, 1, 0xe008, 0)?;
    assert_eq!(effects.owners[0].elements.len(), 1);
    assert_eq!(bonus(&state), -9990);
    effects.execute_equipment_effect(&mut state, 1, 0xe003, 0)?;
    assert_eq!(bonus(&state), 0);
    assert_eq!(byte(&state), 3);
    assert_eq!(effects.owners[0].elements[0].id, 0);
    effects.execute_equipment_effect(&mut state, 1, 0x9005, 0)?;
    let before = effects.clone();
    effects.execute_equipment_effect(&mut state, 1, 0x9008, 0)?;
    assert_eq!(effects, before);
    assert_eq!(byte(&state), 5);
    state.people.get_mut(1).unwrap().prefix_mut()[0x54] = 10;
    effects.execute_equipment_effect(&mut state, 1, 0x9008, 0)?;
    assert_eq!(byte(&state), 10);
    Ok(())
}
#[test]
fn status_field_run_preserves_penalty_and_battle_task_refuses() -> io::Result<()> {
    let (state, mut effects) = fixture()?;
    let mut seed = SessionSeed::blank(
        lycoris_core::GameBuild::Usa,
        "status".into(),
        vec![0; ITEM_PARAMETER_BYTES].into(),
    )?;
    seed.ready_mut().unwrap().state = state;
    effects.execute_equipment_effect(
        &mut seed.ready_mut().unwrap().state,
        1,
        0x9008,
        (-1f32).to_bits(),
    )?;
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(seed.ready().unwrap().clone());
    world.special_effects = Some(effects);
    let flags = world.session_seed.as_ref().unwrap().state.flags.clone();
    let before = world.session_seed.as_ref().unwrap().state.clone();
    let owner = world.special_effects.clone();
    for _ in 0..10 {
        world.run_field_equipment_effects(&flags, &mut NoAssets)?;
    }
    assert_eq!(
        world.session_seed.as_ref().unwrap().state.people,
        before.people
    );
    assert_eq!(world.special_effects, owner);
    world.application.records[0] = ProcessTask {
        number: 4,
        status: 7,
        task_present: true,
        task_ready_byte: 1,
        flags: 0,
    };
    assert!(!flags.get(220));
    assert!(world.require_field_effect_context().is_err());
    assert!(
        world
            .run_field_equipment_effects(&flags, &mut NoAssets)
            .is_err()
    );
    assert_eq!(
        world.session_seed.as_ref().unwrap().state.people,
        before.people
    );
    Ok(())
}
