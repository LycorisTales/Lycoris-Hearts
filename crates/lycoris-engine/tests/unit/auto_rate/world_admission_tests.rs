use crate::{
    actors::CreateOutcome,
    world::{EventAssets, PlaybackPolicy, World},
};
use lycoris_core::GameBuild;
use std::io;

struct NoSamples;
impl EventAssets for NoSamples {}

#[test]
fn native_character_run_admission_gates_only_auto_rate_progress() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let file = crate::placement::character_file(1141, GameBuild::Usa);
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, file, 0)? else {
        unreachable!()
    };
    {
        let actor = world.actors.get_mut(id).unwrap();
        actor.data_attached = true;
        actor.anim.set_data_attached();
        actor
            .auto_rate
            .play_transparency_nodes(&[0], 0, 1, 10.0, None, 0.0);
        actor.halt_mask = 1;
    }
    world.run_actors(&mut NoSamples, 1.0)?;
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .auto_rate
            .named_rate(0)
            .unwrap()
            .transparency(1),
        1.0
    );
    {
        let actor = world.actors.get_mut(id).unwrap();
        actor.halt_mask = 0;
        actor.render.no_render = true;
    }
    world.run_actors(&mut NoSamples, 1.0)?;
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .auto_rate
            .named_rate(0)
            .unwrap()
            .transparency(1),
        1.0
    );
    {
        let actor = world.actors.get_mut(id).unwrap();
        actor.render.no_render = false;
        actor.data_attached = false;
    }
    world.run_actors(&mut NoSamples, 1.0)?;
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .auto_rate
            .named_rate(0)
            .unwrap()
            .transparency(1),
        1.0
    );
    world.actors.get_mut(id).unwrap().data_attached = true;
    world.run_actors(&mut NoSamples, 1.0)?;
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .auto_rate
            .named_rate(0)
            .unwrap()
            .transparency(1),
        1.0
    );
    world.run_actors(&mut NoSamples, 1.0)?;
    let advanced = world
        .actors
        .get(id)
        .unwrap()
        .auto_rate
        .named_rate(0)
        .unwrap()
        .transparency(1);
    assert!(advanced < 1.0 && advanced > 0.0);
    Ok(())
}
