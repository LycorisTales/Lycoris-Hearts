use lycoris_engine::{
    pad::{CROSS, DOWN, InputContext, Ps2PadState},
    session::PlaybackSession,
};
use std::io;

fn count(session: &PlaybackSession, item: u32) -> u8 {
    let seed = session.world().session_seed.as_ref().unwrap();
    seed.state
        .people
        .get(u32::from(seed.state.config.current_character()))
        .unwrap()
        .inventory
        .search(item, 0)
        .map_or(0, |(_, row)| row.quantity())
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn source_environment_kick_awards_authored_item_once_and_replays() -> io::Result<()> {
    let mut session = super::person_interaction::start_near(Some([-3010.0, 782.0, -1833.0]))?;
    for _ in 0..240 {
        session.run()?;
    }
    assert_eq!(session.world().map.displayed, Some(121));
    let before = count(&session, 856);
    let start = session.tick();
    let mut awarded_at = None;
    let mut pad = Ps2PadState::default();
    for tick in 0..900 {
        pad.sample(
            true,
            if tick == 0 || tick == 450 { CROSS } else { 0 },
            [128; 4],
            [0; 12],
        );
        session.set_pad_state(pad);
        session.run()?;
        if count(&session, 856) > before {
            awarded_at.get_or_insert(session.tick());
        }
        if tick < 30 || tick % 150 == 0 {
            let hero = session
                .world()
                .actors
                .iter()
                .find(|a| a.number == u32::from(session.world().policy.current_character))
                .unwrap();
            eprintln!(
                "ITEM_KICK tick={} pos={:?} land={:08x} motion={:?} count={}",
                session.tick().0,
                hero.placement.position,
                hero.floor.land_event,
                hero.anim.running(),
                count(&session, 856)
            );
        }
    }
    assert!(
        awarded_at.is_some(),
        "authored event202 must reach item window24"
    );
    assert_eq!(
        count(&session, 856),
        before + 1,
        "one-time authored flag prevents repeated rewards"
    );
    assert!(
        !session
            .world()
            .messages
            .windows
            .processes()
            .iter()
            .any(|w| w.id == 24),
        "reward script must finish window24 Close12/result-1/delete handshake"
    );
    assert!(
        !session.interpreter().flags.get(0),
        "reward script restores field control flag0"
    );
    assert_eq!(session.world().input_context(), InputContext::Overworld);
    let position = |session: &PlaybackSession| {
        session
            .world()
            .actors
            .iter()
            .find(|a| a.number == u32::from(session.world().policy.current_character))
            .unwrap()
            .placement
            .position
            .as_array()
    };
    let before_move = position(&session);
    for _ in 0..40 {
        pad.sample(true, DOWN, [128; 4], [0; 12]);
        session.set_pad_state(pad);
        session.run()?;
    }
    pad.sample(true, 0, [128; 4], [0; 12]);
    session.set_pad_state(pad);
    session.run()?;
    let after_move = position(&session);
    let distance = ((after_move[0] - before_move[0]).powi(2)
        + (after_move[2] - before_move[2]).powi(2))
    .sqrt();
    assert!(
        distance > 1.0,
        "actual pad movement must recover after reward, distance={distance}"
    );
    assert_eq!(session.world().input_context(), InputContext::Overworld);
    let end = session.tick();
    session.seek(start, |_| false)?;
    assert_eq!(count(&session, 856), before);
    session.seek(end, |_| false)?;
    assert_eq!(
        count(&session, 856),
        before + 1,
        "replayed checkpoint grants exactly once"
    );
    assert_eq!(
        position(&session),
        after_move,
        "movement transcript survives reward checkpoint replay"
    );
    assert!(!session.interpreter().flags.get(0));
    assert_eq!(session.world().input_context(), InputContext::Overworld);
    assert!(
        !session
            .world()
            .messages
            .windows
            .processes()
            .iter()
            .any(|w| w.id == 24)
    );
    eprintln!(
        "KICK_ITEM_ACCEPT item=856 before={before} awarded_at={} end={}",
        awarded_at.unwrap().0,
        end.0
    );
    Ok(())
}

/// Original map121/event202 calls 4013 slot3/motion4, waits on the returned
/// local actor handle, then grants item856. The original FAS 2139#5.1/8 has
/// ten tracks and ends at frame71; these assertions observe that live clip.
#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn source_environment_kick_plays_item_pop_before_grant() -> io::Result<()> {
    let mut session = super::person_interaction::start_near(Some([-3010.0, 782.0, -1833.0]))?;
    for _ in 0..240 {
        session.run()?;
    }
    let before = count(&session, 856);
    let mut pad = Ps2PadState::default();
    let mut pop_start = None;
    let mut pop_finish = None;
    let mut grant = None;
    let mut pop_frames = Vec::new();
    let mut midpoint = None;
    let mut original_midpoint_shape = false;
    let mut kick_end = None;
    let mut kick_last_counter = None;
    let mut kick_finished = false;
    for tick in 0..400 {
        pad.sample(true, if tick == 0 { CROSS } else { 0 }, [128; 4], [0; 12]);
        session.set_pad_state(pad);
        session.run()?;
        let now = session.tick();
        let hero = session
            .world()
            .actors
            .iter()
            .find(|actor| actor.number == u32::from(session.world().policy.current_character))
            .unwrap();
        if let Some(running) = hero.anim.running() {
            if running.slot == 0 && running.index == 8 {
                assert_eq!(running.repeats, 0, "kick must be finite");
                kick_end = hero.anim.end_frame();
                kick_last_counter = Some(hero.anim.counter());
            } else if !kick_finished && kick_last_counter.is_some() {
                let counter = kick_last_counter.unwrap();
                let end = kick_end.expect("kick has a resolved original clip");
                assert!(
                    counter >= end - 1.0,
                    "Ez1 cut the kick at {counter} before authored end {end}"
                );
                kick_finished = true;
            }
        }
        let pop = session.world().actors.iter().find(|actor| {
            actor.number == 4013
                && actor.anim.flags() & lycoris_engine::complement::running_flags::FINISHED == 0
                && actor
                    .anim
                    .running()
                    .is_some_and(|running| running.slot == 3 && running.index == 4)
        });
        if let Some(pop) = pop {
            assert!(
                pop.data_attached && !pop.render.no_render,
                "item effect must be drawable"
            );
            let clip = pop.animation.clip.expect("resolved item-pop clip");
            assert_eq!(
                (clip.disk.0, clip.set, clip.index, clip.slot),
                (2139, 0x1401, 4, 3)
            );
            assert_eq!(pop.anim.running().unwrap().repeats, 0);
            assert_eq!(pop.anim.end_frame(), Some(71.0));
            assert_eq!(
                pop.animation.pose.len(),
                10,
                "actual original FAS tracks must be sampled"
            );
            assert_eq!(
                count(&session, 856),
                before,
                "item grant must await the finite visual"
            );
            if pop_start.is_none() {
                pop_start = Some(now);
                let base = hero.placement.position.as_array();
                let at = pop.placement.position.as_array();
                let distance = ((at[0] - base[0]).powi(2) + (at[2] - base[2]).powi(2)).sqrt();
                assert!(
                    (distance - 50.0).abs() < 0.1 && (at[1] - base[1] + 80.0).abs() < 0.1,
                    "authored root offset (0,-80,50) must place pop beside hero: base={base:?}, pop={at:?}"
                );
            }
            if (pop.animation.pose.frame() - 35.0).abs() < f32::EPSILON {
                // Independent original 2139#5.1/8 frame35 sample, retained
                // in continuation/kick-effect4013-motion4-frame35.json.
                let scale = pop
                    .animation
                    .pose
                    .row(7)
                    .and_then(|row| row.scale)
                    .expect("cross02 scale channel must reach the sampled pose");
                for (actual, expected) in scale.into_iter().zip([0.80000007, 0.38877547, 0.64]) {
                    assert!(
                        (actual - expected).abs() < 0.0001,
                        "original pop scale {scale:?}"
                    );
                }
                original_midpoint_shape = true;
            }
            pop_frames.push(pop.animation.pose.frame());
            if pop.anim.counter() >= 30.0 && midpoint.is_none() {
                midpoint = Some((
                    now,
                    clip,
                    pop.anim.counter(),
                    pop.animation.pose.frame(),
                    pop.placement,
                ));
            }
        } else if pop_start.is_some() && pop_finish.is_none() {
            // The retained request/pose is native terminal state, not another
            // frame of active playback. Require the authored endpoint itself.
            let terminal = session
                .world()
                .actors
                .iter()
                .find(|actor| {
                    actor.number == 4013
                        && actor
                            .animation
                            .clip
                            .is_some_and(|clip| clip.set == 0x1401 && clip.index == 4)
                })
                .expect("finite pop retains its terminal pose");
            assert_ne!(
                terminal.anim.flags() & lycoris_engine::complement::running_flags::FINISHED,
                0
            );
            assert!(terminal.anim.counter() >= 71.0);
            assert_eq!(
                terminal.animation.pose.frame(),
                71.0,
                "original terminal pose is sampled"
            );
            pop_finish = Some(now);
            eprintln!(
                "KICK_POP_FINISHED start={} finish={} counter={} sampled={}",
                pop_start.unwrap().0,
                now.0,
                terminal.anim.counter(),
                terminal.animation.pose.frame()
            );
        }
        if count(&session, 856) > before && grant.is_none() {
            grant = Some(now);
            eprintln!("KICK_POP_GRANTED tick={} finished={pop_finish:?}", now.0);
        }
    }
    let start = pop_start.expect("authored local-handle item animation must start");
    let finish = pop_finish.expect("finite item animation must finish");
    let grant = grant.expect("reward must follow the authored animation wait");
    assert!(
        finish.0 - start.0 >= 70,
        "full 71-frame pop: {}..{}",
        start.0,
        finish.0
    );
    assert!(
        grant.0 > finish.0,
        "grant {} must follow pop completion {}",
        grant.0,
        finish.0
    );
    assert!(pop_frames.windows(2).any(|pair| pair[1] > pair[0]));
    assert!(
        pop_frames.iter().any(|frame| *frame >= 60.0),
        "late authored pose must be sampled"
    );
    assert!(
        original_midpoint_shape,
        "live pose must reproduce the original frame35 shape"
    );
    assert!(
        kick_finished,
        "kick must play through its original finite end and recover"
    );
    assert_eq!(count(&session, 856), before + 1);
    let end = session.tick();
    let (tick, clip, counter, frame, placement) =
        midpoint.expect("pop must remain active at frame30");
    session.seek(tick, |_| false)?;
    let pop = session
        .world()
        .actors
        .iter()
        .find(|actor| actor.number == 4013 && actor.animation.clip == Some(clip))
        .unwrap();
    assert_eq!(
        (
            pop.anim.counter(),
            pop.animation.pose.frame(),
            pop.placement
        ),
        (counter, frame, placement)
    );
    assert_eq!(
        count(&session, 856),
        before,
        "mid-animation checkpoint has not granted the item"
    );
    session.seek(end, |_| false)?;
    assert_eq!(count(&session, 856), before + 1);
    eprintln!(
        "KICK_POP_ACCEPT clip=2139#5.1/8 start={} finish={} grant={} sampled_frames={} kick_end={kick_end:?} kick_last={kick_last_counter:?}",
        start.0,
        finish.0,
        grant.0,
        pop_frames.len()
    );
    Ok(())
}
