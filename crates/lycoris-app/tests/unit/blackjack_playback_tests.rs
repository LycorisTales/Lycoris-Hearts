//! Original-USA map-994 Blackjack interaction regression.
use super::playback::{PlayRequest, start_session};
use lycoris_engine::{
    game_state::{ReturnLocation, SeedSource, SessionSeed},
    pad::{CIRCLE, Ps2PadState},
};
use std::{io, path::PathBuf};

fn request() -> io::Result<PlayRequest> {
    let game_path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH USA source is required"))?;
    Ok(PlayRequest {
        accuracy_preview: false,
        game_path,
        file: 990,
        script: 256,
        mode: 3,
        seed: 0,
        fast_seed: Some(0),
        current_character: 1,
        widescreen: false,
        world_clock_start_ticks: super::playback::DEFAULT_WORLD_CLOCK_TICKS,
        ticks: None,
        witness: None,
        fast_forward: None,
        capture_hold: None,
        window_capture_holds: Vec::new(),
        window_capture_fast_forward_lead: None,
        preload_trigger_map: false,
        starting_map: Some(990),
        session_seed: None,
        field_entry: Some(SeedSource::DebugR2),
        normal_playtime: None,
        title_save_available: None,
        title_resume_flags: None,
        debug_block: false,
        player_attached: true,
        window_auto_confirm: None,
        message_auto_advance: false,
        voice_source_2: None,
        dual_voice_wait: false,
    })
}

fn run_with_capture_feedback(
    session: &mut lycoris_engine::session::PlaybackSession,
) -> io::Result<()> {
    session.run()?;
    if let Some(frame) = session
        .world()
        .dissolve_frame
        .filter(|frame| frame.capture_pending)
    {
        session.set_dissolve_capture_ready(frame.id);
    }
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; real map994 and Blackjack action"]
fn real_map994_circle_starts_blackjack_talk_and_reaches_service_ui() -> io::Result<()> {
    let mut request = request()?;
    let (seed_session, _) = start_session(&request, || false)?;
    let mut seed = SessionSeed::Ready(Box::new(
        seed_session
            .world()
            .session_seed
            .clone()
            .ok_or_else(|| io::Error::other("Debug R2 field seed missing"))?,
    ));
    let ready = seed
        .ready_mut()
        .ok_or_else(|| io::Error::other("Debug R2 field seed is not ready"))?;

    // Map 994 script 99 places Blackjack at (-542,-2,1435). This entry is
    // 135 units south, facing +Z: within his source RCAD radius 300 and the
    // native near-facing cone. Production code contains none of these values.
    const POSITION: [f32; 4] = [-542.0, -2.0, 1300.0, 1.0];
    const POSTURE: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
    let location = ReturnLocation {
        map: 994,
        position: [-542, -2, 1300],
    };
    ready.entry.active_map = Some(994);
    ready.entry.return_location = Some(location);
    ready.entry.hero_position = POSITION.map(f32::to_bits);
    ready.entry.hero_posture = POSTURE.map(f32::to_bits);
    ready.state.config.set_return_location(location);
    ready.state.config.set_hero_position(POSITION);
    ready.state.config.set_hero_posture(POSTURE);
    request.session_seed = Some(seed);

    let (mut session, _) = start_session(&request, || false)?;
    let initial_parameters = session
        .world()
        .session_seed
        .as_ref()
        .and_then(|seed| seed.state.people.get(264))
        .map(|person| {
            let bytes = person.prefix();
            [bytes[0x08], bytes[0x7c], bytes[0x7d], bytes[0x7e]]
        })
        .ok_or_else(|| io::Error::other("Blackjack PersonalData record missing"))?;
    assert_eq!(
        initial_parameters,
        [0, 0, 0, 0],
        "Debug R2 must not pre-seed Blackjack parameter 17 or its companion bytes"
    );
    let mut pad = Ps2PadState::default();
    let mut pressed_at = None;
    let mut last_press = None;
    let mut started_at = None;
    let mut service_at = None;
    let initial_windows = session.world().talk.stats.windows_opened;

    for tick in 0usize..1_200 {
        let blackjack_ready = session
            .world()
            .actors
            .find(264, 100)
            .and_then(|id| session.world().actors.get(id))
            .is_some_and(|actor| {
                actor.data_attached && actor.action == Some(1) && actor.interaction_bounds.is_some()
            });
        // Character creation can finish before the entry fade/control gate.
        // Retry an edge only while no mode-D start has appeared; this is the
        // same action a player takes after arriving at the NPC.
        let should_press = blackjack_ready
            && started_at.is_none()
            && last_press.is_none_or(|last| tick >= last + 30);
        let held = if should_press {
            pressed_at.get_or_insert(tick);
            last_press = Some(tick);
            CIRCLE
        } else {
            0
        };
        pad.sample(true, held, [128; 4], [0; 12]);
        session.set_pad_state(pad);
        run_with_capture_feedback(&mut session)?;

        if started_at.is_none()
            && (session.interpreter().slots().iter().any(|slot| {
                slot.mode() == 0x0d
                    && slot.script_number == 0
                    && slot.defaults.character == 264
                    && slot.defaults.variant == 100
            }) || session
                .interpreter()
                .trace()
                .iter()
                .any(|entry| entry.mode == 0x0d && entry.script == 0))
        {
            started_at = Some(tick);
        }
        if started_at.is_some() && session.world().talk.stats.windows_opened > initial_windows {
            service_at = Some(tick);
            break;
        }
    }

    let blackjack = session
        .world()
        .actors
        .find(264, 100)
        .and_then(|id| session.world().actors.get(id))
        .ok_or_else(|| io::Error::other("map994 Blackjack 264/100 missing"))?;
    assert_eq!(blackjack.action, Some(1));
    assert_eq!(
        blackjack.interaction_bounds.map(|bounds| [
            bounds.radius,
            bounds.min_y,
            bounds.max_y,
            bounds.offset_x,
            bounds.offset_z,
        ]),
        Some([300.0, -120.0, 120.0, 0.0, 0.0])
    );
    let mode_d_trace = session
        .interpreter()
        .trace()
        .iter()
        .filter(|entry| entry.mode == 0x0d && entry.script == 0)
        .map(|entry| {
            (
                entry.tick,
                entry.slot,
                entry.offset,
                entry.opcode,
                entry.argument,
                entry.result,
                entry.status,
                entry.operands.clone(),
            )
        })
        .collect::<Vec<_>>();
    eprintln!("BLACKJACK_MODE_D_TRACE {mode_d_trace:#?}");
    eprintln!(
        "BLACKJACK_DIAGNOSTICS {:#?}",
        session
            .world()
            .diagnostics()
            .iter()
            .filter(|row| row.message.contains("264") || row.message.contains("mode 13"))
            .collect::<Vec<_>>()
    );
    let final_parameters = session
        .world()
        .session_seed
        .as_ref()
        .and_then(|seed| seed.state.people.get(264))
        .map(|person| {
            let bytes = person.prefix();
            [bytes[0x08], bytes[0x7c], bytes[0x7d], bytes[0x7e]]
        })
        .ok_or_else(|| io::Error::other("Blackjack PersonalData record missing after playback"))?;
    assert_eq!(
        final_parameters,
        [0, 0, 0, 1],
        "Blackjack action 1 must set parameter 17 without reset-side-effect writes"
    );
    assert!(
        session.world().stats().character_parameter_writes >= 1,
        "the source action must perform its parameter-17 store through the runtime host"
    );
    assert!(
        started_at.is_some(),
        "Circle at {pressed_at:?} did not start Blackjack's mode-D action-1 member 4"
    );
    assert!(
        service_at.is_some(),
        "Blackjack mode-D start {started_at:?} did not open an authored dialogue runtime dialog"
    );
    eprintln!(
        "BLACKJACK_INTERACTION pressed={pressed_at:?} started={started_at:?} dialog={service_at:?} talk_windows={} manager_open={:?}",
        session.world().talk.stats.windows_opened,
        session.world().messages.open_windows,
    );
    Ok(())
}
