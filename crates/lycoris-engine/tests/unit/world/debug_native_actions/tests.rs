use super::*;
use crate::{
    flags::EventFlags,
    game_state::SessionSeed,
    interpreter::Interpreter,
    rng::EngineRandom,
    world::{EventAssets, PlaybackPolicy},
};
use lycoris_core::GameBuild;

fn fixture() -> io::Result<(World, Interpreter)> {
    let seed = SessionSeed::blank(
        GameBuild::Debug,
        "debug-native-actions-test".into(),
        vec![0; crate::game_state::ITEM_PARAMETER_BYTES].into(),
    )?;
    let mut world = World::new(GameBuild::Debug, PlaybackPolicy::default());
    world.install_session_seed(seed.ready().unwrap().clone());
    let interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    Ok((world, interpreter))
}

#[test]
fn processing_field_step_obeys_native_visibility_and_precedes_pause() -> io::Result<()> {
    use crate::world::{
        field_transition_runtime::FieldTransition, system_parameters::SystemParameterState,
    };
    let (mut world, _) = fixture()?;
    world.field_active = true;
    world.debug_runtime.native_flags = PROCESSING_STATUS_FLAG;
    world.map.displayed = Some(754);
    world.field_transition = Some(FieldTransition {
        state: 4,
        staged_map: None,
        fade_seen_held: false,
        attach_data_held: false,
    });
    assert_eq!(world.debug_processing_field_step(), Some((3, 400)));
    world.system_parameters = SystemParameterState::from_app_flags_177(0x40);
    world.in_game_pause.last_mask = 1;
    assert_eq!(world.debug_processing_field_step(), Some((3, 400)));
    world.system_parameters = SystemParameterState::from_app_flags_177(0xc0);
    assert_eq!(world.debug_processing_field_step(), None);
    world.system_parameters = SystemParameterState::default();
    world.debug_runtime.native_flags &= !PROCESSING_STATUS_FLAG;
    assert_eq!(world.debug_processing_field_step(), None);
    world.debug_runtime.native_flags |= PROCESSING_STATUS_FLAG;
    world.field_active = false;
    assert_eq!(world.debug_processing_field_step(), None);
    Ok(())
}
