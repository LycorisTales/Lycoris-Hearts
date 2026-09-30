use super::*;
use crate::{
    actors::CreateOutcome,
    checkpoint::WorldState,
    commands::{
        DecodedCommand,
        request::{ActorCommand, EngineRequest, RequestOrigin},
    },
    world::{NoAssets, PlaybackPolicy, World},
};

#[test]
fn model_attach_admits_idle_clock_without_animation_sets_and_restores() -> io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        unreachable!()
    };
    world.slot_defaults = (7, 0);
    // Visible Character model alone is not animation's independently stored handler.
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.set_animation_slot(3, 1);
    actor.animation.root_delta = [1.0, 2.0, 3.0];
    actor.anim.set_root_delta([1.0, 2.0, 3.0]);
    world
        .animation
        .actor_tick(&mut world.actors, &mut NoAssets, id, 1.0)?;
    let actor = world.actors.get_mut(id).unwrap();
    assert!(
        !actor.anim.data_attached(),
        "selectors must not invent AttachHandler"
    );
    assert_eq!(actor.anim.counter(), 0.0);
    assert_eq!(actor.animation.root_delta, [0.0; 3]);
    assert_eq!(actor.anim.root_delta(), [0.0; 3]);
    actor.animation_sets.fill(None);
    actor.data_attached = false;
    let before = WorldState::capture(&world);
    for replay in 0..2 {
        if replay != 0 {
            before.restore(&mut world)?;
        }
        world.execute(
            &mut NoAssets,
            EngineRequest::Actor(ActorCommand {
                origin: RequestOrigin {
                    tick: 0,
                    slot: 0,
                    mode: 0,
                    script: 1,
                },
                command: DecodedCommand {
                    offset: 12,
                    header: 0x22,
                    opcode: 0x22,
                    argument: 0,
                    operand_count: 0,
                    keep_going: false,
                    operands: vec![],
                },
            }),
        )?;
        let actor = world.actors.get(id).unwrap();
        assert!(actor.anim.data_attached());
        assert!(actor.animation_sets.iter().all(Option::is_none));
        world
            .animation
            .actor_tick(&mut world.actors, &mut NoAssets, id, 1.0)?;
        assert_eq!(world.actors.get(id).unwrap().anim.counter(), 1.0);
        world
            .animation
            .actor_tick(&mut world.actors, &mut NoAssets, id, 0.0)?;
        assert_eq!(world.actors.get(id).unwrap().anim.counter(), 1.0);
    }
    Ok(())
}
