use super::*;
use crate::{
    actors::CreateOutcome,
    checkpoint::WorldState,
    world::{NoAssets, PlaybackPolicy, World},
};

#[test]
fn inner_clone_rejection_resets_proxy_but_outer_skips_preserve_it() -> io::Result<()> {
    for sync in [0.0, 1.0] {
        for outer in 0..4 {
            let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
            let CreateOutcome::Created(source) = world.actors.create(7, 0, None, 0)? else {
                unreachable!()
            };
            let CreateOutcome::Created(id) = world.actors.create(8, 0, None, 0)? else {
                unreachable!()
            };
            let actor = world.actors.get_mut(id).unwrap();
            actor.data_attached = outer != 1;
            actor.anim.set_data_attached(); // isolate clone rejection from handler-null
            actor.render.no_render = outer == 2;
            actor.halt_mask = if outer == 3 { 1 } else { 0 };
            actor.animation.clone_source = Some(source);
            actor.animation.root_previous = Some([1.0, 2.0, 3.0]);
            actor.animation.root_rotation_previous = Some([0.0, 1.0, 0.0, 0.0]);
            actor.animation.root_rotation_delta = Some([0.0, 0.5, 0.0, 0.5]);
            actor.animation.root_delta = [4.0, 5.0, 6.0];
            actor.anim.set_root_delta([4.0, 5.0, 6.0]);
            actor.animation.applied.prepare(1)?;
            let before = actor.clone();
            let saved = WorldState::capture(&world);
            for replay in 0..2 {
                if replay != 0 {
                    saved.restore(&mut world)?;
                }
                world
                    .animation
                    .actor_tick(&mut world.actors, &mut NoAssets, id, sync)?;
                let actor = world.actors.get(id).unwrap();
                assert_eq!(actor.animation.applied, before.animation.applied);
                assert_eq!(actor.animation.clone_source, Some(source));
                assert_eq!(actor.anim.counter(), before.anim.counter());
                assert_eq!(actor.animation.colours, before.animation.colours);
                if outer == 0 {
                    assert_eq!(actor.animation.root_previous, None);
                    assert_eq!(actor.animation.root_rotation_previous, None);
                    assert_eq!(actor.animation.root_rotation_delta, None);
                    assert_eq!(actor.animation.root_delta, [0.0; 3]);
                    assert_eq!(actor.anim.root_delta(), [0.0; 3]);
                    let actor = world.actors.get_mut(id).unwrap();
                    assert_eq!(
                        actor
                            .animation
                            .advance_motion_proxy_position([100.0, 0.0, 0.0]),
                        [0.0; 3]
                    );
                } else {
                    assert_eq!(actor.animation, before.animation);
                    assert_eq!(actor.anim.root_delta(), before.anim.root_delta());
                    assert_eq!(actor.anim.flags(), before.anim.flags());
                }
            }
        }
    }
    Ok(())
}
