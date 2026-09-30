//! Actual schedule-owned NPC body animation before, during and after talk.
use lycoris_engine::{
    complement::behaviour,
    pad::{CIRCLE, Ps2PadState},
    session::PlaybackSession,
    world::EventAssets,
};
use lycoris_session_assets::SourceAssets;
use std::{collections::BTreeSet, io, path::Path};

fn actor(session: &PlaybackSession, number: u16) -> &lycoris_engine::actors::Actor {
    session
        .world()
        .actors
        .iter()
        .find(|actor| actor.number == u32::from(number) && actor.packed & 255 == 0)
        .unwrap()
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn source_moving_talk_uses_authored_pose10_and_resumes_finite_walk_animation() -> io::Result<()> {
    let time = (9 * 3600 + 15 * 60) * 60;
    let mut probe = super::person_interaction::start_near_at(None, Some(740), time)?;
    probe.advance(120)?;
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut inspect, _, _) = SourceAssets::open(Path::new(&path))?;
    let mut selected = None;
    for actor in probe.world().actors.iter() {
        let Some(person) = probe.world().persons.get(actor.number as u16) else {
            continue;
        };
        if actor.number == 1
            || !actor.data_attached
            || !actor.movement.running()
            || person.phase != 16
            || person.flags[0] & 15 != 0
            || actor
                .interaction_bounds
                .is_none_or(|bounds| bounds.radius < 80.0)
        {
            continue;
        }
        let Some(field) = actor.animation.field_lasting else {
            continue;
        };
        let Some(file) = actor.file else { continue };
        if field.resolution.motion != 2
            || field.resolution.group != 0
            || inspect.field_action_present(file.disk, field.resolution.set, 10)? != Some(true)
            || inspect
                .person_act_script_for_action(person.number, 0, person.list, 4, None)?
                .is_none()
        {
            continue;
        }
        let presence = inspect
            .field_motion_presence(file.disk, field.resolution.set, 0)?
            .unwrap();
        let position = actor.placement.position.as_array();
        selected = Some((
            person.number,
            [position[0], position[1], position[2] - 70.0],
            presence,
        ));
        break;
    }
    let (number, position, presence) =
        selected.ok_or_else(|| io::Error::other("no authored moving talk-pose NPC"))?;
    drop(probe);
    drop(inspect);
    let mut session = super::person_interaction::start_near_at(Some(position), Some(740), time)?;
    session.advance(120)?;
    let before = actor(&session, number);
    let frozen_position = before.placement.position;
    let frozen_points = before.movement.points().to_vec();
    let frozen_index = before.movement.index();
    assert_eq!(before.animation.field_lasting.unwrap().resolution.motion, 2);
    session.set_pad_state(Ps2PadState {
        connected: true,
        held: CIRCLE,
        pressed: CIRCLE,
        ..Default::default()
    });
    session.run()?;
    session.set_pad_state(Ps2PadState {
        connected: true,
        ..Default::default()
    });
    assert_eq!(session.world().persons.get(number).unwrap().phase, 32);
    let action_script = session.world().persons.get(number).unwrap().action_script;
    let schedule_paused = |session: &PlaybackSession| {
        session.interpreter().slots().iter().any(|slot| {
            slot.live()
                && matches!(slot.mode(), 2 | 4)
                && slot.defaults.character == number
                && slot.script_number == action_script as u32
                && slot.pause_mask & 8 != 0
        })
    };
    assert!(
        schedule_paused(&session),
        "reaction did not suspend its authored action script"
    );
    assert_eq!(
        actor(&session, number)
            .animation
            .field_lasting
            .unwrap()
            .resolution
            .motion,
        6
    );
    let mut talk_frames = BTreeSet::new();
    let mut owned_runs = 0;
    let mut middle = None;
    let mut restored_blend = false;
    for _ in 0..1200 {
        session.run()?;
        let person = session.world().persons.get(number).unwrap();
        let target = actor(&session, number);
        if person.phase == 32 && person.flags[2] & 4 != 0 {
            owned_runs += 1;
            assert!(schedule_paused(&session));
            assert_eq!(target.placement.position, frozen_position);
            assert_eq!(target.movement.points(), frozen_points.as_slice());
            assert_eq!(target.movement.index(), frozen_index);
            if owned_runs > 30 {
                let running = target.anim.running().unwrap();
                assert_eq!(
                    running.index, 10,
                    "talk selected a stop/walk clip instead of authored pose10"
                );
                assert_eq!(running.repeats, -1);
                assert_eq!(running.behaviour & behaviour::POSITION_DIFFER, 0);
                assert_eq!(target.animation.root_delta, [0.0; 3]);
                talk_frames.insert(target.anim.counter().to_bits());
                if middle.is_none() && session.tick().0 % 30 == 0 {
                    super::person_interaction::export_visual_checkpoint(
                        &session,
                        "moving-talk",
                        Some(number),
                    )?;
                    middle = Some((
                        session.tick(),
                        session.last_digest().to_owned(),
                        target.animation.clone(),
                        target.anim.running(),
                        target.anim.counter(),
                    ));
                }
            }
        }
        if person.phase == 38 && !restored_blend {
            assert!(
                !schedule_paused(&session),
                "recovery retained reaction's script pause bit"
            );
            assert_eq!(target.animation.field_lasting.unwrap().resolution.motion, 2);
            assert_eq!(target.anim.running().unwrap().repeats, 0);
            assert_eq!(target.anim.blend(), 10.0);
            restored_blend = true;
        }
        if restored_blend && person.phase == 16 {
            break;
        }
    }
    assert!(
        owned_runs > 30 && talk_frames.len() > 10,
        "the selected talk pose did not animate"
    );
    assert!(
        restored_blend,
        "reaction never restored its authored motion"
    );
    let mut walk_halves = BTreeSet::new();
    let resumed_position = actor(&session, number).placement.position;
    for _ in 0..100 {
        session.run()?;
        let target = actor(&session, number);
        let running = target.anim.running().unwrap();
        if matches!(running.index, 3 | 4) {
            walk_halves.insert(running.index);
            assert_eq!(
                running.repeats, 0,
                "resumed locomotion must follow finite authored halves"
            );
        }
    }
    assert!(walk_halves.contains(&3));
    if presence & 3 == 1 {
        assert!(walk_halves.contains(&4));
    }
    assert_ne!(actor(&session, number).placement.position, resumed_position);
    super::person_interaction::export_visual_checkpoint(&session, "moving-return", Some(number))?;
    let end = session.tick();
    let end_digest = session.last_digest().to_owned();
    let (middle_tick, middle_digest, animation, running, frame) = middle.unwrap();
    session.seek(middle_tick, |_| false)?;
    assert_eq!(session.last_digest().to_owned(), middle_digest);
    let target = actor(&session, number);
    assert_eq!(target.animation, animation);
    assert_eq!(target.anim.running(), running);
    assert_eq!(target.anim.counter(), frame);
    session.seek(end, |_| false)?;
    assert_eq!(session.last_digest().to_owned(), end_digest);
    eprintln!(
        "MOVING_ANIMATION target={number} talk_motion=10 talk_frames={} owned_runs={owned_runs} recovery_blend=10 finite_walk_halves={walk_halves:?} checkpoint={middle_tick:?} end={end:?}",
        talk_frames.len()
    );
    Ok(())
}
