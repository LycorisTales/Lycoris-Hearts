use super::*;

fn actor(world: &mut World) -> io::Result<ActorId> {
    match world.actors.create(7, 0, None, 0)? {
        crate::actors::CreateOutcome::Created(id) => Ok(id),
        other => Err(io::Error::other(format!("create: {other:?}"))),
    }
}

#[test]
fn actual_handler_callback_constructs_classes_and_repeated_attach_preserves_fall() -> io::Result<()>
{
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let id = actor(&mut world)?;
    let mut assets = NoAssets;
    assert!(world.attach_actor_model_handler(&mut assets, id, false)?);
    let actor = world.actors.get_mut(id).unwrap();
    assert!(actor.data_attached && actor.collision_present && actor.fall.is_some());
    assert!(
        !actor.option_present && !actor.option_qualified,
        "source-free RCAD was unanswered"
    );
    actor.fall.as_mut().unwrap().clock_bits = 12.5f32.to_bits();
    actor.fall.as_mut().unwrap().set_selector(2);
    let before = actor.fall.clone();
    assert!(!world.attach_actor_model_handler(&mut assets, id, true)?);
    assert_eq!(world.actors.get(id).unwrap().fall, before);
    assert!(!world.actors.get(id).unwrap().render.no_render);
    Ok(())
}

#[test]
fn real_mask2_cleanup_keeps_fall_then_mask1_destroys_without_speed_restore() -> io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let id = actor(&mut world)?;
    let mut assets = NoAssets;
    world.attach_actor_model_handler(&mut assets, id, false)?;
    let actor = world.actors.get_mut(id).unwrap();
    // Explicit synthetic source fact: Option is known absent, not assumed.
    actor.attributes = Some(crate::actors::AttributeFacts {
        option_class: false,
        ..Default::default()
    });
    actor.setting_option_class();
    actor.fall_character_bits = 0x421;
    actor.fall.as_mut().unwrap().clock_bits = 8.0f32.to_bits();
    actor.fall.as_mut().unwrap().section = 5;
    actor.floor.climb_limit = 0.0;
    actor.animation.motion_speed.fall = 0.75;
    let fall = actor.fall.clone();
    let mut interpreter = crate::interpreter::Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(17),
    );
    world.stop_character_for_detach_with_scripts(&mut assets, Some(&mut interpreter), id)?;
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.fall, fall, "MovePause(2) is not FallClear");
    assert!(actor.collision_present && actor.option_qualified && !actor.option_present);
    assert_eq!(actor.floor.climb_limit, 0.0);
    assert!(world.detach_actor_model(id)?);
    let actor = world.actors.get(id).unwrap();
    assert!(!actor.data_attached && actor.fall.is_none() && !actor.collision_present);
    assert!(!actor.option_present && actor.option_qualified);
    assert_eq!(actor.fall_character_bits, 0x400);
    assert_eq!(actor.floor.climb_limit, 0.0);
    assert_eq!(actor.animation.motion_speed.fall, 0.75);
    world.attach_actor_model_handler(&mut assets, id, false)?;
    assert_eq!(
        world.actors.get(id).unwrap().fall,
        Some(crate::fall_control::FallController::fresh())
    );
    assert_eq!(world.actors.get(id).unwrap().floor.climb_limit, 100.0);
    Ok(())
}
