use super::*;
use crate::{actors::AttributeFacts, checkpoint::WorldState, world::PlaybackPolicy};

struct Empty;
impl EventAssets for Empty {}

fn setup() -> io::Result<(World, ActorId)> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.actors.create(1, 0, None, 0)?;
    let id = world.actors.find(1, 0).unwrap();
    let actor = world.actors.get_mut(id).unwrap();
    actor.attach_move_collision_classes().unwrap();
    actor.data_attached = true;
    actor.attributes = Some(AttributeFacts {
        option_class: true,
        ..Default::default()
    });
    actor.setting_option_class();
    actor.floor.attribute = 2;
    actor.placement.position.y = -150.0;
    Ok((world, id))
}
fn actor_words(actor: &Actor) -> Vec<u32> {
    let mut words = Vec::new();
    actor.fold_fall_digest(&mut |word| words.push(word));
    words
}

#[test]
fn land_and_jump_conditional_battle_tail_are_one_actor_transaction() -> io::Result<()> {
    let (mut world, id) = setup()?;
    let actor = world.actors.get_mut(id).unwrap();
    actor.fall.as_mut().unwrap().section = 3;
    actor.fall.as_mut().unwrap().velocity = NativeQuad::from_f32([2.0, 3.0, 4.0, 1.0]);
    let before = actor.clone();
    let query = world.background_query.clone();
    let error = world
        .apply_fall_control_with_battle_flag(&mut Empty, id, FallControl::Land, Some(true))
        .unwrap_err();
    assert!(error.to_string().contains("AM02"));
    assert!(error.to_string().contains("502"));
    assert_eq!(
        actor_words(world.actors.get(id).unwrap()),
        actor_words(&before)
    );
    assert_eq!(
        world.actors.get(id).unwrap().animation.motion_speed,
        before.animation.motion_speed
    );
    assert_eq!(
        world.actors.get(id).unwrap().floor.attribute,
        before.floor.attribute
    );
    assert_eq!(world.background_query, query);
    world.apply_fall_control_with_battle_flag(&mut Empty, id, FallControl::Land, Some(false))?;
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.floor.attribute & 2, 0);
    assert_eq!(actor.fall.as_ref().unwrap().section, 10);
    assert_eq!(actor.fall_flags_0c() & 33, 32);
    assert_eq!(actor.animation.motion_speed.restore, 1.0);
    // Disabled primary Height returns the handler Y, so distance0 takes cap1.5.
    world.apply_fall_control_with_battle_flag(
        &mut Empty,
        id,
        FallControl::JumpDown { speed: 2.0 },
        Some(false),
    )?;
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.fall.as_ref().unwrap().section, 12);
    assert_eq!(actor.animation.motion_speed.fall, 1.5);
    assert_eq!(actor.fall.as_ref().unwrap().jump_term(), 0.0);
    Ok(())
}

#[test]
fn normal_actor_route_runs_fall_with_idle_ordinary_move_and_restores_future() -> io::Result<()> {
    let (mut world, id) = setup()?;
    assert_eq!(world.actors.get(id).unwrap().movement.state(), 0);
    world.run_actors(&mut Empty, 1.0)?;
    assert_eq!(
        world.actors.get(id).unwrap().fall.as_ref().unwrap().section,
        2,
        "Option automatic no-motion arm executes after the first Move tail"
    );
    let saved = WorldState::capture(&world);
    let mut future = Vec::new();
    for _ in 0..3 {
        world.run_actors(&mut Empty, 1.0)?;
        let actor = world.actors.get(id).unwrap();
        future.push((
            world.seeded_digest("fall-future".into()),
            actor.local_position(),
            actor_words(actor),
        ));
    }
    assert!(world.actors.get(id).unwrap().local_position().y < -150.0);
    saved.restore(&mut world)?;
    for (digest, position, words) in future {
        world.run_actors(&mut Empty, 1.0)?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(world.seeded_digest("fall-future".into()), digest);
        assert_eq!(actor.local_position(), position);
        assert_eq!(actor_words(actor), words);
        assert_eq!(actor.movement.state(), 0);
    }
    Ok(())
}

#[test]
fn collision_publishes_reciprocal_velocity_and_full_quaternion_for_next_option() -> io::Result<()> {
    let (mut world, id) = setup()?;
    for (sync, expected) in [
        (3.0, [0.33333334, 0.6666667, 1.0, 0.0]),
        (-2.0, [-0.5, -1.0, -1.5, 0.0]),
    ] {
        let actor = world.actors.get_mut(id).unwrap();
        actor.animation.root_delta = [1.0, 2.0, 3.0];
        actor.placement.posture = crate::placement::Posture {
            pitch: 0.4,
            yaw: 0.2,
            roll: 0.1,
        };
        let quaternion = crate::dynamics::root_quaternion([0.4, 0.2, 0.1]);
        world.floor_stage(&mut Empty, sync)?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.floor.previous_velocity, expected);
        assert_eq!(actor.floor.previous_posture, quaternion);
        assert_ne!(quaternion[3], 1.0);
    }
    let before = world.actors.get(id).unwrap().floor.clone();
    let query = world.background_query.clone();
    assert!(
        world
            .floor_stage(&mut Empty, 0.0)
            .unwrap_err()
            .to_string()
            .contains("AM02")
    );
    assert_eq!(world.actors.get(id).unwrap().floor, before);
    assert_eq!(world.background_query, query);
    Ok(())
}

#[test]
fn ordinary_move_pause_and_controller_pause_have_distinct_native_effects() -> io::Result<()> {
    let (mut world, id) = setup()?;
    world.fall_option_stage(&mut Empty)?;
    world
        .actors
        .get_mut(id)
        .unwrap()
        .movement
        .straight_move(crate::movement::straight_set_param(
            [1.0, 0.0, 0.0, 1.0],
            None,
            None,
            None,
            3.0,
        ));
    let input = world.move_tick_input(id);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .movement
        .move_pause(1, &input);
    let before = world.actors.get(id).unwrap().fall.clone();
    world.move_stage(&mut Empty, 1.0)?;
    assert_eq!(world.actors.get(id).unwrap().fall, before);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .movement
        .move_pause(0, &input);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .fall
        .as_mut()
        .unwrap()
        .flags |= 32;
    world.move_stage(&mut Empty, 1.0)?;
    assert_eq!(
        world.actors.get(id).unwrap().fall.as_ref().unwrap().clock(),
        0.0
    );
    assert!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .root_delta_native_frame
    );
    Ok(())
}
