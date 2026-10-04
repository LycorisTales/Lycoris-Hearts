//! Actual-source continuation probe for the human halfway branch.
use super::playback::{DEFAULT_WORLD_CLOCK_TICKS, PlayRequest, start_session};
use lycoris_engine::{
    game_state::{ReturnLocation, SeedSource, SessionSeed},
    pad::{self, Ps2PadState},
    placement::Vector3,
    session::PlaybackSession,
};
use std::{io, path::PathBuf};

fn input_for_messages(session: &PlaybackSession, tick: usize) -> u16 {
    if tick % 8 != 0 {
        return 0;
    }
    let windows = session.world().messages.windows.publish();
    if windows.message_box.is_some_and(|window| window.stage == 3)
        || windows.accepting_input
        || session.world().talk.runtime.balloon_accepting_input()
        || session.world().talk.runtime.waits_forever()
    {
        pad::CROSS
    } else {
        0
    }
}

fn steer(session: &PlaybackSession, position: Vector3, goal: [f32; 2]) -> [u8; 4] {
    let camera = session.world().camera;
    let base = lycoris_engine::field_control::camera_base_yaw(
        camera.target.x - camera.position.x,
        camera.target.z - camera.position.z,
    );
    let angle =
        (goal[0] - position.x).atan2(goal[1] - position.z) - base + std::f32::consts::FRAC_PI_2;
    let encode = |component: f32| -> u8 {
        if component.abs() < 0.5 {
            128
        } else {
            (128. + component.signum() * (32. + component.abs())).round() as u8
        }
    };
    [
        encode(24. * angle.cos()),
        encode(24. * angle.sin()),
        128,
        128,
    ]
}

fn run(
    session: &mut PlaybackSession,
    pad_state: &mut Ps2PadState,
    held: u16,
    sticks: [u8; 4],
) -> io::Result<()> {
    pad_state.sample(true, held, sticks, [0; 12]);
    session.set_pad_state(*pad_state);
    let outcome = session.run()?;
    if let Some(frame) = session
        .world()
        .dissolve_frame
        .filter(|frame| frame.capture_pending)
    {
        session.set_dissolve_capture_ready(frame.id);
    }
    for event in outcome.events {
        if matches!(
            event,
            lycoris_engine::world::SessionEvent::MapTransitionStarted { .. }
        ) {
            eprintln!("HUMAN_RETURN {event:?}");
        }
    }
    Ok(())
}

fn restart_at_map140_restriction(retained: &PlaybackSession) -> io::Result<PlaybackSession> {
    let mut seed =
        SessionSeed::Ready(Box::new(retained.world().session_seed.clone().ok_or_else(
            || io::Error::other("post-650 field has no persistent seed"),
        )?));
    let ready = seed
        .ready_mut()
        .ok_or_else(|| io::Error::other("post-650 persistent seed is not ready"))?;

    const POSITION: [f32; 4] = [-1123.1005, 0.0, 3733.4673, 1.0];
    let location = ReturnLocation {
        map: 140,
        position: [-1123, 0, 3733],
    };
    ready.entry.active_map = Some(140);
    ready.entry.return_location = Some(location);
    ready.entry.hero_position = POSITION.map(f32::to_bits);
    ready.state.config.set_return_location(location);
    ready.state.config.set_hero_position(POSITION);

    let game_path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH USA source is required"))?;
    let request = PlayRequest {
        dialogue_mode: Default::default(),
        sound_output: 0,
        accuracy_preview: false,
        game_path,
        file: 140,
        script: 0,
        mode: 3,
        seed: 0,
        fast_seed: Some(0),
        current_character: 1,
        widescreen: false,
        world_clock_start_ticks: DEFAULT_WORLD_CLOCK_TICKS,
        ticks: None,
        witness: None,
        fast_forward: None,
        capture_hold: None,
        window_capture_holds: Vec::new(),
        window_capture_fast_forward_lead: None,
        preload_trigger_map: false,
        starting_map: Some(140),
        session_seed: Some(seed),
        field_entry: Some(SeedSource::FreshR1),
        normal_playtime: None,
        title_save_available: None,
        title_resume_flags: None,
        debug_block: false,
        player_attached: true,
        window_auto_confirm: None,
        message_auto_advance: false,
        voice_source_2: None,
        primary_voice_source: None,
        dual_voice_wait: false,
    };
    let (session, _) = start_session(&request, || false)?;
    Ok(session)
}

/// Preserve the complete post-650 persistent state, restart field mode at the
/// authored map140/script104 contact, then make no state injection after 809/94.
pub(crate) fn verify_post_650_80994(session: &mut PlaybackSession) -> io::Result<()> {
    *session = restart_at_map140_restriction(session)?;
    const MAP140_RIGHTMOST_EXIT8: [f32; 2] = [-675., 4106.];
    let mut pad_state = Ps2PadState::default();
    let mut saw_809_94 = false;
    let mut finished_809_94 = false;
    let mut circle_edges = 0usize;
    let mut previous_held = 0u16;
    let mut last_position = None;
    let mut stuck_runs = 0usize;

    for tick in 0..3_000usize {
        let world = session.world();
        let hero = world
            .actors
            .find_any_variant(1)
            .and_then(|id| world.actors.get(id))
            .ok_or_else(|| io::Error::other("map140 field has no Jack"))?;
        let position = hero.placement.position;
        let exit = (hero.floor.land_normal >> 16) & 0xff;
        let event = hero.floor.land_event;
        let live_809_94 = world.event_file == Some(809)
            && session
                .interpreter()
                .slots()
                .iter()
                .any(|slot| slot.live() && slot.mode() == 1 && slot.script_number == 94);
        saw_809_94 |= live_809_94;
        if saw_809_94 && !live_809_94 && !session.interpreter().flags.get(0) {
            finished_809_94 = true;
        }

        let mut held = input_for_messages(session, tick);
        if !saw_809_94 && exit == 2 && previous_held == 0 {
            held = pad::CIRCLE;
        }
        let sticks = if !finished_809_94 {
            [128; 4]
        } else {
            if (1..=99).contains(&exit) && previous_held == 0 {
                held = pad::CIRCLE;
                circle_edges += 1;
            }
            let door_responded = world.field_transition.is_some()
                || world.map.transition.is_some()
                || world.map.displayed != Some(140);
            if door_responded {
                eprintln!(
                    "HUMAN_RETURN complete tick={} pos={position:?} exit={exit} event={event} circle_edges={circle_edges}",
                    session.tick().0
                );
                return Ok(());
            }
            steer(session, position, MAP140_RIGHTMOST_EXIT8)
        };

        if finished_809_94 {
            if last_position
                .is_some_and(|old: Vector3| (old.x - position.x).hypot(old.z - position.z) < 0.01)
            {
                stuck_runs += 1;
            } else {
                stuck_runs = 0;
            }
            last_position = Some(position);
            if stuck_runs >= 180 {
                let slots = session
                    .interpreter()
                    .slots()
                    .iter()
                    .filter(|slot| slot.live())
                    .map(|slot| (slot.mode(), slot.script_number, slot.cursor.0))
                    .collect::<Vec<_>>();
                let fade = std::array::from_fn::<_, 3, _>(|index| {
                    world
                        .fade
                        .get(index)
                        .map(lycoris_engine::fade::FadeEffect::working)
                });
                let dissolve = world.dissolve.as_ref().map(|effect| effect.working());
                let trace = session
                    .interpreter()
                    .trace()
                    .iter()
                    .rev()
                    .filter(|entry| entry.mode == 3 && entry.script == 1)
                    .take(12)
                    .map(|entry| (entry.tick, entry.offset, entry.result))
                    .collect::<Vec<_>>();
                eprintln!(
                    "DOOR_TRACE last={trace:?} defaults={:?} packed={:#x}",
                    world.slot_defaults, hero.packed
                );
                return Err(io::Error::other(format!(
                    "post-809 route stuck before rightmost door at {position:?}; yaw={} floor=({:#x},{event}) attr={:#x} follow={} move_state={} flags0/1/99/891/892=({},{},{},{},{}) pad=({:#x},{:#x}) fade={fade:?} dissolve={dissolve:?} circle_edges={circle_edges} slots={slots:?}",
                    hero.placement.posture.yaw,
                    hero.floor.land_normal,
                    hero.floor.attribute,
                    hero.floor.landscape_follow,
                    hero.movement.state(),
                    session.interpreter().flags.get(0),
                    session.interpreter().flags.get(1),
                    session.interpreter().flags.get(99),
                    session.interpreter().flags.get(891),
                    session.interpreter().flags.get(892),
                    world.pad.held,
                    world.pad.edge
                )));
            }
        }
        if tick % 120 == 0 {
            eprintln!(
                "HUMAN_RETURN tick={} pos={position:?} floor=({:#x},{event}) flags=({},{}) saw94={saw_809_94} finished94={finished_809_94} held={held:#x}",
                session.tick().0,
                hero.floor.land_normal,
                session.interpreter().flags.get(0),
                session.interpreter().flags.get(99)
            );
        }
        run(session, &mut pad_state, held, sticks)?;
        previous_held = held;
    }
    Err(io::Error::other(format!(
        "post-650 persistent map140 boundary did not open rightmost door; saw80994={saw_809_94} finished80994={finished_809_94} circle_edges={circle_edges} map={:?}",
        session.world().map.displayed
    )))
}
