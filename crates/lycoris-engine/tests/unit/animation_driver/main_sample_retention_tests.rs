use super::*;
use crate::{
    actors::CreateOutcome,
    checkpoint::WorldState,
    world::{PlaybackPolicy, World},
};

fn sample() -> io::Result<ActorPose> {
    let mut pose = ActorPose::default();
    pose.prepare(1)?;
    pose.set_name(0, b"mesh");
    let row = pose.row_mut(0).unwrap();
    row.position_axis[1] = Some(0.0);
    row.colour_rate = [0.2, 0.3, 0.4, 1.0];
    row.colour_rate_written = true;
    row.colour_rate_lanes = 7;
    pose.push_particle_write(TrackParticleWrite {
        track: 0,
        channel: 2,
        write: crate::world::map_particles::ParticleWrite::Scalar { id: 91, value: 0.5 },
    })?;
    pose.push_morph_write(TrackMorphWrite {
        track: 0,
        channel: 3,
        target_id: 9,
        weight: 0.75,
    })?;
    pose.push_modifier_write(ModifierWrite {
        track: 0,
        channel: 5,
        type_id: 68,
        value: ModifierWriteValue::Vector([0.1, 0.2, 0.3]),
    })?;
    pose.push_colour_write(crate::animation_colour::ColourWrite {
        track: 0,
        channel: 4,
        value: [0.2, 0.3, 0.4, 0.5],
        lanes: 7,
    })?;
    pose.record(
        ClipAddress {
            disk: DiskIndex(1652),
            set: 6145,
            index: 1,
            slot: 7,
        },
        -2.0,
        5.0,
        PoseOutcome {
            tracks: 1,
            blended: 1,
            ..Default::default()
        },
    );
    Ok(pose)
}

#[test]
fn retained_main_sample_survives_overlay_restore_and_invalidates_with_model() -> io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        panic!("actor");
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.animation.pose = sample()?;
    let original = actor.animation.pose.clone();
    let bytes_before = actor.animation.retained_bytes();
    actor
        .animation
        .main_pose
        .copy_sample_from(&actor.animation.pose)?;
    assert_eq!(
        actor.animation.retained_bytes() - bytes_before,
        actor.animation.main_pose.retained_bytes()
    );
    let pointers = (
        actor.animation.main_pose.tracks.as_ptr(),
        actor.animation.main_pose.names.as_ptr(),
        actor.animation.main_pose.particle_writes.as_ptr(),
        actor.animation.main_pose.morph_writes.as_ptr(),
        actor.animation.main_pose.modifier_writes.as_ptr(),
    );
    actor
        .animation
        .main_pose
        .copy_sample_from(&actor.animation.pose)?;
    assert_eq!(
        pointers,
        (
            actor.animation.main_pose.tracks.as_ptr(),
            actor.animation.main_pose.names.as_ptr(),
            actor.animation.main_pose.particle_writes.as_ptr(),
            actor.animation.main_pose.morph_writes.as_ptr(),
            actor.animation.main_pose.modifier_writes.as_ptr()
        )
    );
    let mut sub = ActorPose::default();
    sub.prepare(1)?;
    sub.set_name(0, b"mesh");
    let row = sub.row_mut(0).unwrap();
    row.colour_rate_written = true;
    row.colour_rate_lanes = 8;
    row.colour_rate[3] = 0.6;
    actor.animation.pose.overlay(&sub, (None, None))?;
    assert_eq!(actor.animation.main_pose, original);
    assert_eq!(
        actor.animation.pose.row(0).unwrap().colour_rate,
        [0.2, 0.3, 0.4, 0.6]
    );
    let saved = WorldState::capture(&world);
    let digest = world.seeded_digest("main sample".into());
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .main_pose
        .row_mut(0)
        .unwrap()
        .colour_rate_lanes = 15;
    assert_ne!(world.seeded_digest("main sample".into()), digest);
    saved.restore(&mut world)?;
    assert_eq!(world.actors.get(id).unwrap().animation.main_pose, original);
    assert_eq!(world.seeded_digest("main sample".into()), digest);
    world.actors.get_mut(id).unwrap().invalidate_model_facts();
    assert_eq!(
        world.actors.get(id).unwrap().animation.main_pose,
        ActorPose::default()
    );
    Ok(())
}
