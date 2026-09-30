use super::{PlaybackPolicy, World};
use crate::{
    actors::{ActorId, CreateOutcome},
    animation_colour::ColourObjectId,
    checkpoint::SessionCheckpoint,
    flags::EventFlags,
    interpreter::Interpreter,
    rng::EngineRandom,
};
use lycoris_core::{GameBuild, SessionGeneration};
use std::io;

fn actor(world: &mut World, number: u32, mode: u8) -> io::Result<ActorId> {
    let CreateOutcome::Created(id) = world.actors.create(number, 0, None, 0)? else {
        return Err(io::Error::other("actor creation refused"));
    };
    world.actors.get_mut(id).unwrap().data_attached = true;
    let eye = &mut world.actors.get_mut(id).unwrap().head_look.eye;
    eye.binding_initialized = true;
    eye.enabled = true;
    eye.bound = true;
    eye.bound_node = Some(0);
    eye.model_morph_object = Some(ColourObjectId {
        tree_offset: 0,
        node: 0,
    });
    eye.set_eye_move_type(mode);
    Ok(id)
}

fn random_range(random: &mut EngineRandom, low: i32, high: i32) -> i32 {
    low + (random.draw() % (high - low) as u32) as i32
}

fn triggering_seed() -> u32 {
    (0..10_000)
        .find(|seed| {
            let mut random = EngineRandom::from_seed(*seed);
            random.next_event_value(); // the preceding script-value draw
            random.draw() % 50 == 0
        })
        .expect("a deterministic normal-eye trigger seed")
}

#[test]
fn normal_and_around_share_script_rng_in_actor_order_and_skip_clone() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let normal = actor(&mut world, 7, 1)?;
    let around = actor(&mut world, 8, 2)?;
    let clone = actor(&mut world, 9, 2)?;
    world.actors.get_mut(clone).unwrap().clone_of = Some(normal);
    let clone_before = world.actors.get(clone).unwrap().head_look.eye;

    let seed = triggering_seed();
    let mut interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(seed),
    );
    let mut expected = EngineRandom::from_seed(seed);
    assert_eq!(
        interpreter.random.next_event_value(),
        expected.next_event_value()
    );
    assert_eq!(random_range(&mut expected, 0, 50), 0, "normal trigger");
    let normal_vertical = random_range(&mut expected, -30, 30) as f32;
    let normal_horizontal = random_range(&mut expected, -30, 30) as f32;
    let around_vertical = random_range(&mut expected, 50, 100) as f32;
    let around_horizontal = random_range(&mut expected, 50, 100) as f32;
    let around_horizontal_sign = random_range(&mut expected, 0, 2);
    let around_vertical_sign = random_range(&mut expected, 0, 2);

    world.eye_control_stage(Some(&mut interpreter.random))?;
    assert_eq!(
        interpreter.random.state(),
        expected.state(),
        "normal consumes three draws, around four, clone none"
    );
    let normal_eye = world.actors.get(normal).unwrap().head_look.eye;
    let around_eye = world.actors.get(around).unwrap().head_look.eye;
    let normal_goal = [
        6.0 * normal_horizontal / 100.0,
        3.0 * normal_vertical / 100.0,
    ];
    assert_eq!(
        normal_eye.goal, normal_goal,
        "vertical draw precedes horizontal"
    );
    let around_goal = [
        6.0 * around_horizontal
            * if around_horizontal_sign == 0 {
                1.0
            } else {
                -1.0
            }
            / 100.0,
        3.0 * around_vertical * if around_vertical_sign == 0 { 1.0 } else { -1.0 } / 100.0,
    ];
    assert_eq!(
        around_eye.goal, around_goal,
        "magnitudes precede both signs"
    );
    assert_eq!(world.actors.get(clone).unwrap().head_look.eye, clone_before);

    // A script draw between two option stages must consume the same stream.
    assert_eq!(
        interpreter.random.next_event_value(),
        expected.next_event_value()
    );
    world.eye_control_stage(Some(&mut interpreter.random))?;
    assert_eq!(
        interpreter.random.state(),
        expected.state(),
        "travelling pupils make no new random request"
    );
    Ok(())
}

#[test]
fn checkpoint_restores_future_eye_paths_and_shared_rng_position() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let normal = actor(&mut world, 7, 1)?;
    let around = actor(&mut world, 8, 2)?;
    let clone = actor(&mut world, 9, 2)?;
    world.actors.get_mut(clone).unwrap().clone_of = Some(normal);
    let mut interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(triggering_seed()),
    );
    interpreter.random.next_event_value();
    world.eye_control_stage(Some(&mut interpreter.random))?;
    let checkpoint =
        SessionCheckpoint::capture(SessionGeneration(1), &interpreter, &world, "p10-eye-rng");

    let advance = |world: &mut World, interpreter: &mut Interpreter| -> io::Result<_> {
        for _ in 0..16 {
            interpreter.random.next_event_value();
            world.eye_control_stage(Some(&mut interpreter.random))?;
        }
        Ok((
            world.actors.get(normal).unwrap().head_look.eye,
            world.actors.get(around).unwrap().head_look.eye,
            world.actors.get(clone).unwrap().head_look.eye,
            interpreter.random.state(),
        ))
    };
    let future = advance(&mut world, &mut interpreter)?;
    checkpoint.restore(&mut interpreter, &mut world)?;
    assert_eq!(
        advance(&mut world, &mut interpreter)?,
        future,
        "checkpoint must restore both eye travel and Knuth stream position"
    );
    Ok(())
}
