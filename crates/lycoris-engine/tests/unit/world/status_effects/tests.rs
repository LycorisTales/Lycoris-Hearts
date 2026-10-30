use super::*;
use crate::game_state::{ITEM_PARAMETER_BYTES, SessionSeed};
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
    let host = &mut crate::world::equipment_effects::FieldEffectHost::default();
    effects.execute_equipment_effect(&mut state, 1, 0x9008, (-1f32).to_bits(), host)?;
    assert_eq!(byte(&state), 8);
    assert_eq!(bonus(&state), -9990);
    effects.execute_equipment_effect(&mut state, 1, 0xe008, 0, host)?;
    assert_eq!(effects.owners[0].elements.len(), 1);
    assert_eq!(bonus(&state), -9990);
    effects.execute_equipment_effect(&mut state, 1, 0xe003, 0, host)?;
    assert_eq!(bonus(&state), 0);
    assert_eq!(byte(&state), 3);
    assert_eq!(effects.owners[0].elements[0].id, 0);
    effects.execute_equipment_effect(&mut state, 1, 0x9005, 0, host)?;
    let before = effects.clone();
    effects.execute_equipment_effect(&mut state, 1, 0x9008, 0, host)?;
    assert_eq!(effects, before);
    assert_eq!(byte(&state), 5);
    state.people.get_mut(1).unwrap().prefix_mut()[0x54] = 10;
    effects.execute_equipment_effect(&mut state, 1, 0x9008, 0, host)?;
    assert_eq!(byte(&state), 10);
    Ok(())
}
