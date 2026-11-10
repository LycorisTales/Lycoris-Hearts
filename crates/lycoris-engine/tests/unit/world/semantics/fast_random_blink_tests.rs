use super::*;

/// Command_34's blink (USA2D053C) reaches CExpressionControl::BlinkControll,
/// which stores gdwFastRandomSeed (0x37EDE0) in place (USA2AF31C). The
/// particle mirror of that one word must carry the face's word afterwards.
#[test]
fn script_blink_publishes_the_fast_random_word() {
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    world.slot_defaults = (7, 0);
    let crate::actors::CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0).unwrap()
    else {
        panic!("expected created actor");
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.attributes = Some(crate::actors::AttributeFacts {
        option_class: true,
        ..Default::default()
    });
    actor.setting_option_class();
    let word = crate::particles::random::FastRandom::from_seed(0x1234_5678);
    world.faces.set_fast_random_state(word);
    assert_ne!(world.particles.random().parts().0, word);
    let origin = RequestOrigin {
        tick: 1,
        slot: 0,
        mode: 0,
        script: 3,
    };
    // Face 0xFF (keep), blink mode 1, mouth 0xFF (keep).
    let blink = DecodedCommand {
        offset: 0x80,
        header: 0,
        opcode: 0x34,
        argument: 4,
        operand_count: 2,
        keep_going: false,
        operands: vec![0x00FF_01FF, 0],
    };
    let mut assets = super::super::NoAssets;
    world
        .actor_semantics_command_with_values(&mut assets, origin, &blink, None)
        .unwrap();
    assert_eq!(
        world.particles.random().parts().0,
        world.faces.fast_random_state()
    );
}
