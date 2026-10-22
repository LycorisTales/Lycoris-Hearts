use super::*;
use crate::{checkpoint::WorldState, movement};

fn setup() -> io::Result<(World, ActorId)> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.slot_defaults = (7, 0);
    world.actors.create(7, 0, None, 0)?;
    let id = world.actors.find(7, 0).unwrap();
    // This constructed handler fixture represents the native mask1 Move and
    // Collision callbacks; actor allocation alone does not create those classes.
    world
        .actors
        .get_mut(id)
        .unwrap()
        .attach_move_collision_classes()
        .unwrap();
    world.actors.get_mut(id).unwrap().data_attached = true;
    world.actors.get_mut(id).unwrap().render.differential_motion = true;
    Ok((world, id))
}

#[test]
fn reflect_consumes_translation_once_without_erasing_animation_blend_history() -> io::Result<()> {
    let (mut world, id) = setup()?;
    let actor = world.actors.get_mut(id).unwrap();
    actor.animation.root_delta = [3.0, 4.0, 0.0];
    actor.animation.root_delta_world_space = true;
    actor.animation.root_delta_native_frame = true;
    actor.anim.set_root_delta([3.0, 4.0, 0.0]);
    let saved = WorldState::capture(&world);
    let mut traces = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        world.animation.reflect_actor_differ(&mut world.actors, id);
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.local_position().as_array(), [3.0, 4.0, 0.0]);
        assert_eq!(actor.animation.root_delta, [0.0; 3]);
        assert!(!actor.animation.root_delta_world_space);
        assert!(!actor.animation.root_delta_native_frame);
        assert_eq!(actor.anim.root_delta(), [3.0, 4.0, 0.0]);
        assert_eq!(actor.walking_distance, 5.0);
        // No producer intervenes. A repeated reflection cannot reinterpret
        // the consumed world-space difference as another local-space step.
        world.animation.reflect_actor_differ(&mut world.actors, id);
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.local_position().as_array(), [3.0, 4.0, 0.0]);
        assert_eq!(actor.walking_distance, 5.0);
        traces.push(world.seeded_digest("consumed character differ".into()));
    }
    assert_eq!(traces[0], traces[1]);
    Ok(())
}

#[test]
fn walking_distance_uses_three_dimensional_delta_resets_and_restores() -> io::Result<()> {
    let (mut world, id) = setup()?;
    let before = world.seeded_digest("walking".into());
    world.actors.get_mut(id).unwrap().animation.root_delta = [3.0, 4.0, 12.0];
    world.animation.reflect_differ(&mut world.actors);
    assert_eq!(world.actors.get(id).unwrap().walking_distance, 13.0);
    let digest = world.seeded_digest("walking".into());
    let saved = WorldState::capture(&world);
    assert_ne!(before, digest);
    world.actors.get_mut(id).unwrap().walking_distance = 14.0;
    assert_ne!(
        world.seeded_digest("walking".into()),
        digest,
        "counter alone belongs to digest"
    );
    world.actors.get_mut(id).unwrap().walking_distance = 99990.0;
    // Reflect consumed the earlier differ; the next producer publishes anew.
    world.actors.get_mut(id).unwrap().animation.root_delta = [3.0, 4.0, 12.0];
    world.animation.reflect_differ(&mut world.actors);
    assert_eq!(world.actors.get(id).unwrap().walking_distance, 0.0);
    saved.restore(&mut world)?;
    assert_eq!(world.actors.get(id).unwrap().walking_distance, 13.0);
    assert_eq!(world.seeded_digest("walking".into()), digest);
    // A teleport is not differential motion and contributes nothing.
    world
        .actors
        .get_mut(id)
        .unwrap()
        .set_local_position(crate::placement::Vector3 {
            x: 1000.0,
            y: 0.0,
            z: 0.0,
        });
    world.actors.get_mut(id).unwrap().halt_mask = 8;
    world.animation.reflect_differ(&mut world.actors);
    assert_eq!(world.actors.get(id).unwrap().walking_distance, 13.0);
    world.actors.get_mut(id).unwrap().halt_mask = 0;
    world.actors.get_mut(id).unwrap().render.differential_motion = false;
    world.animation.reflect_differ(&mut world.actors);
    assert_eq!(world.actors.get(id).unwrap().walking_distance, 13.0);
    world.actors.get_mut(id).unwrap().data_attached = true;
    let crate::actors::CloneOutcome::Created(clone) =
        world.actors.create_clone(id, 0, 0x4000_00f0, 1)?
    else {
        panic!("clone refused");
    };
    assert_eq!(world.actors.get(clone).unwrap().walking_distance, 0.0);
    assert_eq!(world.actors.get(id).unwrap().walking_distance, 13.0);
    Ok(())
}

#[test]
fn vibration_uses_one_shared_seed_in_actor_slot_order_and_restores() -> io::Result<()> {
    let (mut world, a) = setup()?;
    world.actors.create(8, 0, None, 0)?;
    let b = world.actors.find(8, 0).unwrap();
    world.actors.get_mut(b).unwrap().data_attached = true;
    let params = movement::VibrationParams {
        attribute: 1,
        count: movement::VibrationCount::Frames(2.0),
        field_0c: 0.0,
        field_10: std::f32::consts::FRAC_PI_2,
        field_14: 0.0,
        field_18: 10.0,
        field_1c: 0.0,
        field_20: 5.0,
        field_24: 1.0,
    };
    for id in [a, b] {
        world
            .actors
            .get_mut(id)
            .unwrap()
            .movement
            .vibration_position(params);
    }
    world.camera_system.system.set_noise_seed(0);
    let saved = WorldState::capture(&world);
    world.move_stage(&mut NoAssets, 1.0)?;
    let first = world.actors.get(a).unwrap().animation.root_delta;
    let second = world.actors.get(b).unwrap().animation.root_delta;
    let mut expected = 0u32;
    for _ in 0..4 {
        expected = expected
            .wrapping_mul(crate::camera_runtime::VIBRATION_NOISE_MULTIPLIER)
            .wrapping_add(crate::camera_runtime::VIBRATION_NOISE_INCREMENT);
    }
    assert_eq!(world.camera_system.system.noise_seed(), expected);
    assert_ne!(first, second);
    let digest = world.seeded_digest("fixture".into());
    saved.restore(&mut world)?;
    world.move_stage(&mut NoAssets, 1.0)?;
    assert_eq!(world.actors.get(a).unwrap().animation.root_delta, first);
    assert_eq!(world.actors.get(b).unwrap().animation.root_delta, second);
    assert_eq!(world.seeded_digest("fixture".into()), digest);
    Ok(())
}
