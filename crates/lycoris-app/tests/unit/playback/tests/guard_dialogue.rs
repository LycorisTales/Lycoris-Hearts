//! Source-driven regression: finish an authored event, then repeat nearby talks.
use super::*;
use lycoris_engine::{
    game_state::{ReadySessionSeed, ReturnLocation, SeedSource, SessionSeed},
    pad::{CIRCLE, CROSS, InputContext, Ps2PadState},
};

fn run(session: &mut PlaybackSession, pad: &mut Ps2PadState, buttons: u16) -> io::Result<()> {
    pad.sample(true, buttons, [128; 4], [0; 12]);
    session.set_pad_state(*pad);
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

fn field_request(
    request: &PlayRequest,
    completed: &ReadySessionSeed,
    map: u32,
    position: [f32; 3],
    yaw: f32,
) -> PlayRequest {
    let mut request = request.clone();
    let mut ready = completed.clone();
    let position4 = [position[0], position[1], position[2], 1.0];
    let posture = [0.0, yaw, 0.0, 1.0];
    let location = ReturnLocation {
        map,
        position: position.map(|v| v.round() as i32),
    };
    ready.entry.active_map = Some(map);
    ready.entry.return_location = Some(location);
    ready.entry.hero_position = position4.map(f32::to_bits);
    ready.entry.hero_posture = posture.map(f32::to_bits);
    ready.state.config.set_return_location(location);
    ready.state.config.set_hero_position(position4);
    ready.state.config.set_hero_posture(posture);
    ready.state.config.set_startup_script(0, 0);
    request.session_seed = Some(SessionSeed::Ready(Box::new(ready)));
    request
}

#[test]
#[ignore = "requires game source, event/map/guard selectors and research output directory"]
fn source_event_guard_talks_finish_one_branch_and_repeat() -> io::Result<()> {
    let parameter = |key: &str| -> io::Result<u32> {
        std::env::var(key)
            .map_err(io::Error::other)?
            .parse()
            .map_err(io::Error::other)
    };
    let event = u16::try_from(parameter("LYCORIS_RESEARCH_EVENT")?).map_err(io::Error::other)?;
    let map = parameter("LYCORIS_RESEARCH_MAP")?;
    let guards: Vec<[u16; 2]> =
        serde_json::from_str(&std::env::var("LYCORIS_RESEARCH_GUARDS").map_err(io::Error::other)?)
            .map_err(io::Error::other)?;
    let output = PathBuf::from(
        std::env::var_os("LYCORIS_RESEARCH_OUT")
            .ok_or_else(|| io::Error::other("LYCORIS_RESEARCH_OUT required"))?,
    );
    std::fs::create_dir_all(&output)?;
    let mut request = real_native_title_request()?;
    request.accuracy_preview = true;
    request.field_entry = Some(SeedSource::DebugR2);
    request.message_auto_advance = true;
    request.window_auto_confirm = Some(1);
    let (assets, _, _) = lycoris_session_assets::SourceAssets::open(&request.game_path)?;
    let (mut seed, report) = assets.session_initializer_assets()?.debug_r2_executed()?;
    assert!(report.finished);
    let ready = seed.ready_mut().unwrap();
    ready.entry.active_map = None;
    ready.state.config.set_startup_script(event, 1);
    ready.state.set_config_event_flag(8000, false);
    request.session_seed = Some(seed);
    let (mut session, _) = start_session(&request, || false)?;
    let mut pad = Ps2PadState::default();
    let mut completed = false;
    for tick in 0..30_000 {
        // Party notices require the same confirmation as a player. The
        // window-auto policy alone does not acknowledge their settled cards.
        let buttons = if tick % 32 == 16 && session.world().window_accepting_input() {
            CROSS
        } else {
            0
        };
        run(&mut session, &mut pad, buttons)?;
        if session.tick().0 > 300
            && session.world().event_file != Some(i32::from(event))
            && session.world().input_context() == InputContext::Overworld
            && session.world().map.transition.is_none()
            && session.world().map.time_transition.is_none()
        {
            completed = true;
            break;
        }
    }
    let end = crate::lycostate::research_state::observation(&session);
    std::fs::write(
        output.join("event-end.json"),
        serde_json::to_vec_pretty(&end)?,
    )?;
    assert!(completed, "authored event did not return control: {end}");
    eprintln!(
        "GUARD_EVENT_COMPLETE event={event} tick={} map={:?}",
        session.tick().0,
        session.world().map.displayed
    );
    let completed = session.session_seed().unwrap().clone();
    let initial_position = session
        .world()
        .actors
        .iter()
        .find(|actor| actor.number == u32::from(session.world().policy.current_character))
        .unwrap()
        .placement
        .position
        .as_array();
    drop(session);

    let (mut probe, _) = start_session(
        &field_request(&request, &completed, map, initial_position, 0.0),
        || false,
    )?;
    for _ in 0..180 {
        run(&mut probe, &mut pad, 0)?;
    }
    let mut targets = Vec::new();
    for [number, variant] in guards {
        let actor = probe
            .world()
            .actors
            .find(u32::from(number), u32::from(variant))
            .and_then(|id| probe.world().actors.get(id))
            .ok_or_else(|| io::Error::other(format!("guard {number}/{variant} was not placed")))?;
        targets.push((
            number,
            variant,
            actor.placement.position.as_array(),
            actor.placement.posture.yaw,
        ));
    }
    drop(probe);
    for (number, variant, target, yaw) in targets {
        let position = [
            target[0] + yaw.sin() * 85.0,
            target[1],
            target[2] + yaw.cos() * 85.0,
        ];
        let facing = lycoris_engine::movement::look_at(position, target).1;
        let (mut session, _) = start_session(
            &field_request(&request, &completed, map, position, facing),
            || false,
        )?;
        for _ in 0..180 {
            run(&mut session, &mut pad, 0)?;
        }
        assert_eq!(session.world().input_context(), InputContext::Overworld);
        let mut receipts = Vec::new();
        for attempt in 0..2 {
            let before = session.world().talk.stats.windows_opened;
            run(&mut session, &mut pad, CIRCLE)?;
            let mut packets = Vec::new();
            let mut window_count = before;
            let mut selected = false;
            let mut finished = false;
            for _ in 0..2400 {
                for slot in session
                    .interpreter()
                    .slots()
                    .iter()
                    .filter(|slot| slot.live() && slot.mode() == 13)
                {
                    assert_eq!(
                        (slot.defaults.character, slot.defaults.variant),
                        (number, variant),
                        "talk selected another actor"
                    );
                    selected = true;
                }
                if session.world().talk.stats.windows_opened != window_count {
                    window_count = session.world().talk.stats.windows_opened;
                    packets.push(session.world().talk.packet_index);
                }
                if selected && session.world().input_context() == InputContext::Overworld {
                    finished = true;
                    break;
                }
                run(&mut session, &mut pad, 0)?;
            }
            eprintln!(
                "GUARD_TALK actor={number}/{variant} attempt={attempt} selected={selected} finished={finished} packets={packets:?}"
            );
            receipts.push(serde_json::json!({"attempt":attempt,"selected":selected,"finished":finished,"packets":packets}));
            std::fs::write(
                output.join(format!("guard-{number}-{variant}.json")),
                serde_json::to_vec_pretty(&receipts)?,
            )?;
            assert!(
                selected,
                "Circle did not start the guard's authored dialogue"
            );
            assert!(finished, "guard dialogue never returned control");
            assert_eq!(
                window_count - before,
                1,
                "guard dialogue fell through to another authored branch"
            );
            for _ in 0..10 {
                run(&mut session, &mut pad, 0)?;
            }
        }
        assert_eq!(receipts[0]["packets"], receipts[1]["packets"]);
    }
    Ok(())
}
