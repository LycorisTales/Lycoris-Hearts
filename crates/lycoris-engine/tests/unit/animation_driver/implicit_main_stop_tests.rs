use super::*;
use crate::{
    checkpoint::WorldState,
    world::{EventAssets, PlaybackPolicy, World},
};
use lycoris_core::GameBuild;
struct Empty;
impl EventAssets for Empty {}
fn fixture(running: bool) -> io::Result<(World, ActorId)> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let crate::actors::CreateOutcome::Created(id) = world.actors.create(
        1141,
        0,
        crate::placement::character_file(1141, GameBuild::Usa),
        0,
    )?
    else {
        panic!("actor");
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor
        .anim
        .set_animation(AnimationRequest {
            index: 1,
            slot: 3,
            ..Default::default()
        })
        .unwrap();
    if running {
        actor.anim.switch(
            SwitchArm::NothingRunning,
            &ClipFacts {
                length: 10.0,
                ..Default::default()
            },
            1.0,
        )?;
    }
    Ok((world, id))
}
#[test]
fn unowned_running_or_queued_animation_stops_at_zero_sync_and_restores() -> io::Result<()> {
    for running in [false, true] {
        let (mut world, id) = fixture(running)?;
        let saved = WorldState::capture(&world);
        for replay in 0..2 {
            if replay != 0 {
                saved.restore(&mut world)?;
            }
            world.run_actors(&mut Empty, 0.0)?;
            let actor = world.actors.get(id).unwrap();
            assert!(actor.anim.running().is_none());
            assert!(actor.anim.next_parked().is_none());
            assert_eq!(actor.animation.direct_motion_count, 0);
            assert_eq!(actor.animation.motion_status, 0);
        }
    }
    Ok(())
}
