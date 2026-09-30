use super::*;
use crate::{
    actors::CreateOutcome, character_display::CharacterWalk, complement::field_locomotion_plan,
    world::PlaybackPolicy,
};
use lycoris_core::{DiskIndex, GameBuild};
use std::sync::Arc;
#[derive(Default)]
struct Assets {
    hits: usize,
    events: u32,
}
impl EventAssets for Assets {
    fn field_action_present(
        &mut self,
        _disk: DiskIndex,
        _set: u32,
        motion: u8,
    ) -> io::Result<Option<bool>> {
        Ok(Some(motion == 8))
    }
    fn person_act_script_for_action(
        &mut self,
        _character: u16,
        _variant: u16,
        _action: u16,
        member: u8,
        _script: Option<u32>,
    ) -> io::Result<Option<Arc<[u8]>>> {
        assert_eq!(member, 5);
        self.hits += 1;
        Ok(Some(Arc::from(&b"EVD\x01"[..])))
    }
    fn ground_height(
        &mut self,
        _map: Option<u32>,
        _point: [f32; 3],
    ) -> io::Result<Option<crate::movement::GroundHit>> {
        Ok(Some(crate::movement::GroundHit {
            height: 0.,
            accepted: true,
            payload: 0,
            group: 0,
            land_event: self.events,
            camera_payload: 0,
        }))
    }
    fn map_script(&mut self, _map: u32, _script: u32) -> io::Result<Option<Arc<[u8]>>> {
        Ok(Some(Arc::from(&b"EVD\x01"[..])))
    }
}
fn setup() -> io::Result<(World, ActorId)> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(hero) =
        world
            .actors
            .create(1, 0, crate::placement::character_file(1, GameBuild::Usa), 0)?
    else {
        panic!()
    };
    let actor = world.actors.get_mut(hero).unwrap();
    actor.data_attached = true;
    actor.animation_sets[0] = Some(0x400);
    Ok((world, hero))
}
#[test]
fn kick_request_does_not_dispatch_until_authored_contact() -> io::Result<()> {
    let (mut world, hero) = setup()?;
    let mut assets = Assets::default();
    assert!(world.run_field_kick(
        &mut assets,
        hero,
        Ps2PadState {
            connected: true,
            pressed: CROSS,
            ..Default::default()
        },
        false,
        None
    )?);
    assert!(world.pending_script_starts.is_empty());
    assert_eq!(assets.hits, 0);
    assert!(!world.actors.get(hero).unwrap().kick_contact);
    assert_eq!(
        world
            .actors
            .get(hero)
            .unwrap()
            .animation
            .field_immediate
            .unwrap()
            .1
            .resolution
            .motion,
        4
    );
    Ok(())
}
#[test]
fn same_run_kick_priority_rejects_lower_and_replaces_equal_or_higher() -> io::Result<()> {
    for (existing_priority, accepts) in [(6, false), (5, true), (4, true)] {
        let (mut world, hero) = setup()?;
        let mut assets = Assets::default();
        let press = Ps2PadState {
            connected: true,
            pressed: CROSS,
            ..Default::default()
        };
        assert!(world.run_field_kick(&mut assets, hero, press, false, None)?);
        let actor = world.actors.get_mut(hero).unwrap();
        let mut older = actor.animation.field_immediate.unwrap().1;
        older.resolution.motion = 2;
        older.resolution.index = 2;
        older.request.flags = 0x10;
        older.request.play_speed = 3.0;
        actor.animation.field_immediate = Some((existing_priority, older));
        // Both calls occur before a World Run clears the one-Run row.
        assert!(world.run_field_kick(&mut assets, hero, press, false, None)?);
        let (priority, row) = world
            .actors
            .get(hero)
            .unwrap()
            .animation
            .field_immediate
            .unwrap();
        assert_eq!(priority, if accepts { 5 } else { existing_priority });
        assert_eq!(
            (
                row.resolution.motion,
                row.resolution.index,
                row.request.flags,
                row.request.play_speed
            ),
            if accepts {
                (4, 8, 6, 1.0)
            } else {
                (2, 2, 0x10, 3.0)
            }
        );
    }
    Ok(())
}
#[test]
fn kick_contact_uses_native_target_flag_and_action_member() -> io::Result<()> {
    let (mut world, hero) = setup()?;
    let mut assets = Assets::default();
    let CreateOutcome::Created(target) = world.actors.create(264, 100, None, 0)? else {
        panic!()
    };
    let actor = world.actors.get_mut(target).unwrap();
    actor.data_attached = true;
    actor.placement.position.z = 60.;
    actor.action = Some(1);
    actor.floor.attribute = 0;
    actor.camera_walk = Some(CharacterWalk {
        height: 120.,
        radius: 20.,
        half_x: 0.,
        half_z: 0.,
        kind: 1,
        centre_x: 0.,
        centre_z: 0.,
    });
    assert!(!world.process_kick_contact(&mut assets, hero, None)?); // collision bit 6 absent
    world.actors.get_mut(target).unwrap().floor.attribute |= 0x40;
    assert!(world.process_kick_contact(&mut assets, hero, None)?);
    assert_eq!(assets.hits, 1);
    assert_eq!(world.pending_script_starts[0].mode, 12);
    Ok(())
}
#[test]
fn environment_contact_compares_each_current_land_event_byte() -> io::Result<()> {
    let (mut world, hero) = setup()?;
    world.map.displayed = Some(42);
    world.actors.get_mut(hero).unwrap().floor.land_event = 0x00030201;
    let mut assets = Assets {
        events: 0x00050201,
        ..Default::default()
    };
    assert!(world.process_kick_contact(&mut assets, hero, None)?);
    assert_eq!(world.pending_script_starts.len(), 1);
    assert_eq!(
        (
            world.pending_script_starts[0].mode,
            world.pending_script_starts[0].script
        ),
        (3, 5)
    );
    Ok(())
}
#[test]
fn successful_contact_is_consumed_once_and_empty_space_keeps_authored_window() -> io::Result<()> {
    use crate::complement::{AnimationRequest, ClipFacts, SwitchArm};
    let (mut world, hero) = setup()?;
    world.map.displayed = Some(42);
    let actor = world.actors.get_mut(hero).unwrap();
    actor
        .anim
        .set_animation(AnimationRequest {
            index: 8,
            behaviour: 1,
            repeats: 0,
            ..Default::default()
        })
        .map_err(|err| io::Error::other(format!("{err:?}")))?;
    actor.anim.switch(
        SwitchArm::NothingRunning,
        &ClipFacts {
            length: 14.,
            ..Default::default()
        },
        1.,
    )?;
    actor.kick_contact = true;
    let mut assets = Assets::default();
    world.run_field_kick(&mut assets, hero, Ps2PadState::default(), false, None)?;
    assert!(
        world.actors.get(hero).unwrap().kick_contact,
        "empty space doesn't invent contact"
    );
    assets.events = 5;
    world.run_field_kick(&mut assets, hero, Ps2PadState::default(), false, None)?;
    assert!(!world.actors.get(hero).unwrap().kick_contact);
    assert_eq!(world.pending_script_starts.len(), 1);
    world.pending_script_starts.clear();
    world.run_field_kick(&mut assets, hero, Ps2PadState::default(), false, None)?;
    assert!(
        world.pending_script_starts.is_empty(),
        "same contact cannot dispatch twice"
    );
    Ok(())
}

#[test]
fn modal_owner_prevents_cross_from_starting_kick() -> io::Result<()> {
    let (mut world, hero) = setup()?;
    let mut assets = Assets::default();
    assert!(!world.run_field_kick(
        &mut assets,
        hero,
        Ps2PadState {
            connected: true,
            pressed: CROSS,
            ..Default::default()
        },
        true,
        None
    )?);
    assert!(
        world
            .actors
            .get(hero)
            .unwrap()
            .animation
            .field_immediate
            .is_none()
    );
    Ok(())
}
#[test]
fn native_kick_finishes_into_idle_without_restarting_on_held_input() {
    assert_eq!(
        field_locomotion_plan(1, 0, 4, 0, 6, 0, 0, false)
            .unwrap()
            .row
            .start_motion,
        8
    );
    assert!(field_locomotion_plan(8, 0, 1, 0, 6, 0, 0, false).is_none());
    assert_eq!(
        field_locomotion_plan(8, 0, 1, 0, 6, 0, 0, true)
            .unwrap()
            .row
            .start_motion,
        1
    );
}
#[test]
fn reaction_and_talk_use_native_field_successors() {
    assert_eq!(
        field_locomotion_plan(1, 0, 5, 0, 5, 0, 0, false)
            .unwrap()
            .row
            .start_motion,
        9
    );
    assert!(field_locomotion_plan(9, 0, 1, 0, 6, 0, 0, false).is_none());
    assert_eq!(
        field_locomotion_plan(9, 0, 1, 0, 6, 0, 0, true)
            .unwrap()
            .row
            .start_motion,
        1
    );
    assert_eq!(
        field_locomotion_plan(1, 0, 6, 0, 6, 0, 0, false)
            .unwrap()
            .row
            .start_motion,
        10
    );
    assert_eq!(
        field_locomotion_plan(10, 0, 1, 0, 6, 0, 0, false)
            .unwrap()
            .row
            .start_motion,
        1
    );
}

#[test]
fn kick_volume_rejects_behind_high_and_inside_segments() {
    let volume = WalkVolume {
        centre_x: 0.,
        centre_z: 0.,
        height: 100.,
        radius: 20.,
        half_x: 0.,
        half_z: 0.,
        box_shape: false,
    };
    assert!(kick_hits([0.; 3], 0., [0., 0., 60.], 0., volume));
    assert!(!kick_hits([0.; 3], 0., [0., 0., -60.], 0., volume));
    assert!(!kick_hits([0.; 3], 0., [0., 150., 60.], 0., volume));
    assert!(!line_circle([0., 0.], [1., 0.], [0., 0.], 20.));
}
