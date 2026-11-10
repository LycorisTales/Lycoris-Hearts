use super::*;
use crate::{actors::CreateOutcome, complement::field_locomotion_plan, world::PlaybackPolicy};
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
    // 388184: the kick branch needs a collision class (GetCharaLandAtari).
    actor.collision_present = true;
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
    assert_eq!(
        world.vibration.player.state,
        crate::vibration::VibState::Stopped,
        "empty space and land events play no kick rumble"
    );
    // CheckKickWall/CheckKickChara: PlayVibration(0, 10, 200, 0) follows
    // PlayEffectKick even when the effect itself creates nothing.
    world.play_field_kick_contact(&mut assets, hero, 1, None)?;
    assert_eq!(
        world.vibration.player.state,
        crate::vibration::VibState::Playing
    );
    assert_eq!(
        world.vibration.player.direct_words,
        [200, (10 << 16) | 0x8000_0000, 0]
    );
    world.vibration = Default::default();
    world.vibration.player.initialized = false;
    world.play_field_kick_contact(&mut assets, hero, 1, None)?;
    assert_eq!(
        world.vibration.player.state,
        crate::vibration::VibState::Stopped,
        "an uninitialized player (+0x34) ignores PlayVibration"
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
    // IsCrossLineAndCircle 2A54D0: a line with both ends inside never counts.
    assert!(chr_collision::is_cross_line_and_circle([0., 0.], [1., 0.], [0., 0.], 20.).is_none());
}

/// CheckKickChara 386BD8..386DDC: the tip and the three offsets, stepped in
/// retail order with fast_sincosf and the COP1 helpers.
#[test]
fn check_kick_chara_builds_three_lines_from_the_tip_and_side_offset() {
    let origin = [10.0, 4.0, -3.0];
    let yaw = 0.5;
    let (lines, tip_y) = kick_lines(origin, yaw);
    let [c, s] = crate::particles::math::fast_sincos(yaw);
    let tip_x = ee::add(ee::add(ee::mul(0.0, c), ee::mul(75.0, s)), origin[0]);
    let tip_z = ee::add(
        ee::add(ee::mul(0.0, ee::neg(s)), ee::mul(75.0, c)),
        origin[2],
    );
    assert_eq!(tip_y.to_bits(), ee::sub(ee::add(0.0, 4.0), 5.0).to_bits());
    let [c, s] = crate::particles::math::fast_sincos(ee::add(f32::from_bits(0x3fc9_0fdb), yaw));
    let ox = ee::add(ee::mul(0.0, c), ee::mul(14.0, s));
    let oz = ee::add(ee::mul(0.0, ee::neg(s)), ee::mul(14.0, c));
    assert_eq!(lines[0][0][0].to_bits(), ee::sub(origin[0], ox).to_bits());
    assert_eq!(lines[0][1][1].to_bits(), ee::sub(tip_z, oz).to_bits());
    assert_eq!(lines[1][1][0].to_bits(), ee::add(tip_x, ox).to_bits());
    assert_eq!(
        lines[2][0][1].to_bits(),
        ee::add(origin[2], ee::add(oz, oz)).to_bits()
    );
}

/// CheckKickWall 38626C..3863B0: both headings through atan2f and the
/// fmodf wrap; 3863D0..3864A8 turns (0, 0, reach) by fast_sincosf.
#[test]
fn kick_wall_headings_and_probe_use_ee_routines() {
    // Edge along +Z, ray along +X: a quarter turn, inside the band.
    assert!(wall_faces_kick(
        [0., 0., -5.],
        [0., 0., 5.],
        [0.; 3],
        [10., 0., 0.]
    ));
    // Ray along the edge: no turn, outside the band.
    assert!(!wall_faces_kick(
        [0., 0., -5.],
        [0., 0., 5.],
        [0.; 3],
        [0., 0., 10.]
    ));
    assert_eq!(
        wall_edge_angle([0., 0., -5.], [0., 0., 5.]).to_bits(),
        0x3fc9_0fda
    );
    let [cosine, sine] = crate::particles::math::fast_sincos(0.0);
    let probe = kick_probe([1., 2., 3.], 0.0, 55.0);
    assert_eq!(
        probe[0].to_bits(),
        ee::add(ee::mul(55.0, sine), 1.0).to_bits()
    );
    assert_eq!(probe[1].to_bits(), 2f32.to_bits());
    assert_eq!(
        probe[2].to_bits(),
        ee::add(ee::mul(55.0, cosine), 3.0).to_bits()
    );
}
