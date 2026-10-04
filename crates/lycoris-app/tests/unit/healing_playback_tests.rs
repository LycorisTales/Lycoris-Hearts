//! Actual-source Debug R2 healing-circle regression.
use super::playback::{PlayRequest, start_session};
use lycoris_engine::{
    game_state::{ReturnLocation, SeedSource, SessionSeed},
    profile::{field, read_personal_field, write_personal_field},
};
use std::{io, path::PathBuf};

fn request() -> io::Result<PlayRequest> {
    let game_path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH USA source is required"))?;
    Ok(PlayRequest {
        dialogue_mode: Default::default(),
        sound_output: 0,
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
        primary_voice_source: None,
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
#[ignore = "requires LYCORIS_GAME_PATH USA source; real Debug R2 map and person action"]
fn real_native_debug_healing_circle_restores_hp() -> io::Result<()> {
    // Get the executed Debug R2 seed, then change only the explicit test entry
    // and HP. Production builds do not expose this cfg(test) seed override.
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

    // USA map994 actor2219/100 is at (-12,-2,1135). Exact 1907#7.1/2/1
    // condition 0x86 enters the healing arm inside 100 horizontal units.
    // Begin outside, then walk in: starting inside only tests the initial HP
    // assignment, which deliberately skips the entry animation and flashes.
    const POSITION: [f32; 4] = [-162.0, -2.0, 1135.0, 1.0];
    let location = ReturnLocation {
        map: 994,
        position: [-162, -2, 1135],
    };
    ready.entry.active_map = Some(994);
    ready.entry.return_location = Some(location);
    ready.entry.hero_position = POSITION.map(f32::to_bits);
    ready.state.config.set_return_location(location);
    ready.state.config.set_hero_position(POSITION);

    let character = u32::from(ready.state.config.current_character());
    let hp = field("hp").ok_or_else(|| io::Error::other("missing hp field"))?;
    let hp_max = field("hp_max").ok_or_else(|| io::Error::other("missing hp_max field"))?;
    let personal = ready
        .state
        .people
        .get_mut(character)
        .ok_or_else(|| io::Error::other("Debug R2 current-character record missing"))?;
    let expected = read_personal_field(personal, hp_max);
    if expected <= 1 {
        return Err(io::Error::other(format!("unusable maximum HP: {expected}")));
    }
    let injured = expected / 2;
    write_personal_field(personal, hp, injured);
    request.session_seed = Some(seed);

    let (mut session, _) = start_session(&request, || false)?;
    let mut pad = lycoris_engine::pad::Ps2PadState::default();
    let mut healed_at = None;
    for tick in 0usize..900 {
        let mut sticks = [128; 4];
        if tick >= 240 {
            let hero = session
                .world()
                .actors
                .find_any_variant(character)
                .and_then(|id| session.world().actors.get(id))
                .ok_or_else(|| io::Error::other("healing approach has no hero"))?;
            let dx = -12.0 - hero.placement.position.x;
            let dz = 1135.0 - hero.placement.position.z;
            if dx.hypot(dz) > 15.0 {
                let camera = session.world().camera;
                let base = lycoris_engine::field_control::camera_base_yaw(
                    camera.target.x - camera.position.x,
                    camera.target.z - camera.position.z,
                );
                let angle = dx.atan2(dz) - base + std::f32::consts::FRAC_PI_2;
                let encode = |value: f32| {
                    if value.abs() < 0.5 {
                        128
                    } else {
                        (128.0 + value.signum() * (32.0 + value.abs()))
                            .round()
                            .clamp(0.0, 255.0) as u8
                    }
                };
                sticks[0] = encode(36.0 * angle.cos());
                sticks[1] = encode(36.0 * angle.sin());
            }
        }
        pad.sample(true, 0, sticks, [0; 12]);
        session.set_pad_state(pad);
        run_with_capture_feedback(&mut session)?;
        if (tick == 320 || tick == 335 || tick == 390)
            && let Some(id) = session.world().actors.find(2219, 100)
            && let Some(actor) = session.world().actors.get(id)
        {
            let slots = session
                .interpreter()
                .slots()
                .iter()
                .filter(|slot| slot.live() && slot.mode() == 2 && slot.defaults.character == 2219)
                .map(|slot| {
                    (
                        slot.cursor.0,
                        slot.defaults.variant,
                        slot.values.local,
                        slot.triggers,
                    )
                })
                .collect::<Vec<_>>();
            eprintln!(
                "HEALING_STATE tick={tick} latch={:?} sets={:?} sub={:?} counter={} slots={slots:?} diagnostics={:?}",
                actor.script_parameters,
                actor.animation_sets,
                actor.animation.sub.running(),
                actor.animation.sub.counter(),
                session.world().animation.diagnostics()
            );
        }
        let current = session
            .persistent_state()
            .and_then(|state| state.people.get(character))
            .map(|record| read_personal_field(record, hp))
            .ok_or_else(|| io::Error::other("running character record missing"))?;
        if current == expected && healed_at.is_none() {
            healed_at = Some(tick);
        }
    }

    let actor = session
        .world()
        .actors
        .find(2219, 100)
        .and_then(|id| session.world().actors.get(id))
        .ok_or_else(|| io::Error::other("map994 healing actor2219/100 missing"))?;
    assert_eq!(actor.action, Some(1));
    assert!(
        session.interpreter().trace().iter().any(|entry| {
            entry.mode == 2
                && entry.script == 1
                && entry.offset == 0x1c0
                && entry.opcode == 0x14
                && entry.operands == [0x220, 0x26ac, 0x0100_26ac]
        }),
        "real 2219 action did not execute HP := HP-max Command14"
    );
    assert!(
        healed_at.is_some(),
        "map994 healing did not restore HP {injured} -> {expected} within 900 Runs"
    );
    let trace = session.interpreter().trace();
    let phases = [0x180, 0x220, 0x24c, 0x2a8].map(|offset| {
        trace
            .iter()
            .filter(|entry| entry.mode == 2 && entry.script == 1 && entry.offset == offset)
            .map(|entry| entry.tick)
            .collect::<Vec<_>>()
    });
    for (offset, ticks) in [0x180, 0x220, 0x24c, 0x2a8].into_iter().zip(&phases) {
        assert_eq!(
            ticks.len(),
            1,
            "healing phase {offset:#x} should run once while remaining inside: {ticks:?}"
        );
    }
    assert!(
        phases[2][0] - phases[0][0] >= 16,
        "entry flash wait was skipped: {phases:?}"
    );
    assert!(
        phases[3][0] - phases[2][0] >= 40,
        "exit flash wait was skipped: {phases:?}"
    );
    assert!(
        phases[3][0] - phases[1][0] >= 88,
        "healing entry clip must finish before idle is restored: {phases:?}"
    );
    eprintln!(
        "DEBUG_HEALING tick={healed_at:?} character={character} hp={injured}->{expected} phases={phases:?}"
    );
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; real map994 landscape and external event"]
fn real_native_debug_statue_floor_launches_external_event() -> io::Result<()> {
    native_debug_floor_launches_external_event(101, 1, |_| Ok(()))
}

fn native_debug_floor_launches_external_event(
    floor_script: u32,
    event_script: u32,
    continue_session: impl FnOnce(&mut lycoris_engine::session::PlaybackSession) -> io::Result<()>,
) -> io::Result<()> {
    native_debug_floor_with_input(floor_script, event_script, |_, _| None, continue_session)
}

pub(crate) fn native_debug_floor_with_input(
    floor_script: u32,
    event_script: u32,
    mut choose_input: impl FnMut(&lycoris_engine::session::PlaybackSession, usize) -> Option<u16>,
    continue_session: impl FnOnce(&mut lycoris_engine::session::PlaybackSession) -> io::Result<()>,
) -> io::Result<()> {
    use lycoris_engine::world::EventAssets;

    let mut request = request()?;
    let (mut source, build, _) =
        lycoris_session_assets::SourceAssets::open(request.game_path.as_path())?;
    assert_eq!(build, lycoris_core::GameBuild::Usa);
    source.prepare_map_for_script(994, || false)?;

    // Traverse attachment 5 directly and use an actual event triangle centroid.
    // This avoids grid resolution and room-bound guesses: the RLF payload itself
    // selects the requested floor script, and the production ground query verifies the point.
    let raw_source = lycoris_formats::source::open_source(
        request.game_path.as_path(),
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let archive = lycoris_assets::map_archive::PreparedMapArchive::load_in_session(
        raw_source.as_ref(),
        994,
        lycoris_formats::source::DEFAULT_READ_LIMIT as usize,
    )?
    .ok_or_else(|| io::Error::other("map994 archive missing"))?;
    let rlf_bytes = archive
        .decode_attachment(5, 32 * 1024 * 1024)?
        .ok_or_else(|| io::Error::other("map994 RLF attachment missing"))?;
    let landscape = lycoris_formats::rlf::parse(&rlf_bytes, 256, 1_000_000)?;
    let vertex = |index: u16| -> io::Result<[f32; 4]> {
        let bytes = lycoris_formats::reader::Reader::new(landscape.vertices)
            .bytes(usize::from(index) * 16, 16)
            .map_err(io::Error::other)?;
        let reader = lycoris_formats::reader::Reader::new(bytes);
        let mut result = [0.0; 4];
        for (lane, value) in result.iter_mut().enumerate() {
            *value = f32::from_bits(reader.u32(lane * 4).map_err(io::Error::other)?);
        }
        Ok(result)
    };
    let mut authored_contact = None;
    'groups: for group in &landscape.groups {
        if !matches!(group.flags & 7, 1 | 3) {
            continue;
        }
        let state = lycoris_assets::landscape::GroupState::from_authored(group)?;
        for triangle in group.triangles.as_chunks::<12>().0 {
            let reader = lycoris_formats::reader::Reader::new(triangle);
            let payload = reader.u32(8).map_err(io::Error::other)?;
            if !(0..3).any(|lane| (payload >> (8 * lane)) & 0xff == floor_script) {
                continue;
            }
            let points = [
                vertex(reader.u16(0).map_err(io::Error::other)?)?,
                vertex(reader.u16(2).map_err(io::Error::other)?)?,
                vertex(reader.u16(4).map_err(io::Error::other)?)?,
            ];
            let local = |lane| points.iter().map(|point| point[lane]).sum::<f32>() / 3.0;
            let event_y = (points
                .iter()
                .map(|point| point[1])
                .fold(f32::INFINITY, f32::min)
                + points
                    .iter()
                    .map(|point| point[1])
                    .fold(f32::NEG_INFINITY, f32::max))
                * 0.5;
            authored_contact = Some((
                [
                    local(0) + state.origin[0],
                    event_y + state.origin[1],
                    local(2) + state.origin[2],
                    1.0,
                ],
                payload,
                group.flags,
                group.id,
            ));
            break 'groups;
        }
    }
    let (candidate, source_payload, source_group_flags, source_group_id) = authored_contact
        .ok_or_else(|| {
            io::Error::other(format!(
                "map994 RLF has no script{floor_script} event triangle"
            ))
        })?;
    let hit = source
        .ground_height(Some(994), [candidate[0], candidate[1], candidate[2]])?
        .ok_or_else(|| {
            io::Error::other(format!(
                "script{floor_script} triangle centroid missed production query"
            ))
        })?;
    if !hit.accepted {
        return Err(io::Error::other(format!(
            "script{floor_script} RLF triangle {candidate:?}/{source_payload:#010x} has no accepted normal floor"
        )));
    }
    let source_hidden = source_group_flags & 0x8000 != 0;
    let initial_event = (0..3).any(|lane| (hit.land_event >> (8 * lane)) & 0xff == floor_script);
    if !initial_event && !source_hidden {
        return Err(io::Error::other(format!(
            "visible script{floor_script} RLF group {source_group_id}/{source_group_flags:#06x} at {candidate:?}/{source_payload:#010x} produced ground payload {:#010x}",
            hit.land_event
        )));
    }
    let position = [candidate[0], hit.height, candidate[2], 1.0];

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
    let location = ReturnLocation {
        map: 994,
        position: [
            position[0].round() as i32,
            position[1].round() as i32,
            position[2].round() as i32,
        ],
    };
    ready.entry.active_map = Some(994);
    ready.entry.return_location = Some(location);
    ready.entry.hero_position = position.map(f32::to_bits);
    ready.state.config.set_return_location(location);
    ready.state.config.set_hero_position(position);
    request.session_seed = Some(seed);

    let (mut session, _) = start_session(&request, || false)?;
    let mut pad = lycoris_engine::pad::Ps2PadState::default();
    let mut map_start = None;
    let mut external_start = None;
    let mut action_presses = 0usize;
    let mut action_held = false;
    for tick in 0usize..900 {
        // The shipped script reaches its Cross new-press gate from entry in one
        // Run. A freshly queued land script is parked at cursor 12 before that
        // Run, so present the authored physical 0x4000 edge exactly then.
        let waiting_for_action = session.interpreter().slots().iter().any(|slot| {
            slot.live()
                && slot.mode() == 3
                && slot.script_number == floor_script
                && slot.cursor.0 == Some(12)
        });
        // During native startup the first instance can end at its map/fade
        // guards. Alternate press/release edges while subsequent land-event
        // instances are parked at entry; stop naturally when one advances.
        let held = if waiting_for_action && !action_held {
            action_held = true;
            action_presses += 1;
            lycoris_engine::pad::CROSS
        } else {
            action_held = false;
            choose_input(&session, tick).unwrap_or(0)
        };
        pad.sample(true, held, [128; 4], [0; 12]);
        session.set_pad_state(pad);
        run_with_capture_feedback(&mut session)?;
        if map_start.is_none()
            && session
                .interpreter()
                .trace()
                .iter()
                .any(|entry| entry.mode == 3 && entry.script == floor_script)
        {
            map_start = Some(tick);
        }
        if session
            .interpreter()
            .trace()
            .iter()
            .any(|entry| entry.mode == 1 && entry.script == event_script)
        {
            external_start = Some(tick);
            break;
        }
    }

    assert!(
        map_start.is_some(),
        "actual map994 source group {source_group_id}/{source_group_flags:#06x} contact {position:?}/{source_payload:#010x} did not start mode3/script{floor_script}"
    );
    assert!(
        action_presses != 0,
        "mode3/script{floor_script} did not reach its authored Cross new-press path from cursor 12"
    );
    if external_start.is_none() {
        let script_trace = session
            .interpreter()
            .trace()
            .iter()
            .filter(|entry| entry.mode == 3 && entry.script == floor_script)
            .map(|entry| {
                (
                    entry.tick,
                    entry.offset,
                    entry.opcode,
                    entry.argument,
                    entry.result,
                    entry.status,
                )
            })
            .collect::<Vec<_>>();
        let live_slots = session
            .interpreter()
            .slots()
            .iter()
            .filter(|slot| slot.live())
            .map(|slot| (slot.mode(), slot.script_number, slot.cursor.0))
            .collect::<Vec<_>>();
        return Err(io::Error::other(format!(
            "map994 script{floor_script} did not start external802/{event_script} after {action_presses} Cross edges; trace={script_trace:?} live_slots={live_slots:?}"
        )));
    }
    eprintln!(
        "DEBUG_FLOOR script={floor_script} external=802/{event_script} position={position:?} group={source_group_id}/{source_group_flags:#06x} payload={source_payload:#010x} initial_event={initial_event} action_presses={action_presses} map_tick={map_start:?} external_tick={external_start:?}"
    );
    continue_session(&mut session)
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; live Debug R2 floor112 through802/12 to516/1"]
fn real_native_debug_event802_12_enters516_1() -> io::Result<()> {
    // Map994's real floor112 starts802/12. Reuse the authored RLF contact and
    // actual Cross edge; the session, provider and field state survive the
    // complete chain. No explicit target-event admission or synthetic EVD.
    native_debug_floor_launches_external_event(112, 12, continue_debug_event802_12)
}

fn continue_debug_event802_12(
    session: &mut lycoris_engine::session::PlaybackSession,
) -> io::Result<()> {
    assert!(session.is_field());
    assert_eq!(session.world().event_file, Some(802));
    let mut pad = lycoris_engine::pad::Ps2PadState::default();
    let mut saw_target = false;
    let mut target_load_tick = None;
    let mut debug_circle_sent = false;
    let mut last_state = None;
    for tick in 0usize..2400 {
        // Both authored802/12 choice windows take cursor0+Cross as answer1.
        // Finite page timers run normally. Only live choices and indefinite
        // page waits receive a new physical press, with a released edge after.
        let confirm = tick % 8 == 0
            && (session.world().talk.runtime.balloon_accepting_input()
                || session.world().talk.runtime.waits_forever());

        let circle = !debug_circle_sent
            && tick % 8 == 0
            && session.world().event_file == Some(516)
            && session.world().pad.decisions & lycoris_engine::pad::CIRCLE != 0;
        debug_circle_sent |= circle;
        pad.sample(
            true,
            if circle {
                lycoris_engine::pad::CIRCLE
            } else if confirm {
                lycoris_engine::pad::CROSS
            } else {
                0
            },
            [128; 4],
            [0; 12],
        );
        session.set_pad_state(pad);
        run_with_capture_feedback(session)?;
        saw_target |= session.world().event_file == Some(516)
            && session.interpreter().trace().iter().any(|entry| {
                entry.mode == 1
                    && entry.script == 1
                    && entry.offset == 36
                    && entry.opcode == 0x40
                    && entry.operands == [754]
            });
        if saw_target && target_load_tick.is_none() {
            target_load_tick = Some(session.tick().0);
        }
        let state = (
            session.world().event_file,
            session.world().map.displayed,
            session.world().talk.packet_index,
            session.world().talk.runtime.pending_selection(),
        );
        if last_state.as_ref() != Some(&state) {
            eprintln!(
                "DEBUG802_CHAIN tick={} state={state:?} selection={}",
                session.tick().0,
                session.world().talk.runtime.selection_result()
            );
            last_state = Some(state);
        }
        let passed_loads = saw_target
            && session.interpreter().trace().iter().any(|entry| {
                entry.mode == 1 && entry.script == 1 && entry.offset == 6556 && entry.opcode == 0x67
            });
        if passed_loads {
            assert_eq!(session.world().map.displayed, Some(754));
            assert!(
                session.world().map.animation.settled,
                "516/1 passed loading waits without setting up map754"
            );
            assert!(
                session.world().camera_system.frame.is_some(),
                "516/1 prepared no camera frame for map754"
            );
            eprintln!(
                "DEBUG802_CHAIN_COMPLETE tick={} target_load={target_load_tick:?} displayed=754 passed_offset=6556",
                session.tick().0
            );
            return Ok(());
        }
    }
    let slots = session
        .interpreter()
        .slots()
        .iter()
        .filter(|slot| slot.live())
        .map(|slot| (slot.mode(), slot.script_number, slot.cursor.0))
        .collect::<Vec<_>>();
    Err(io::Error::other(format!(
        "802/12 did not enter516/1 and pass its entry/load waits: saw_target={saw_target} target_load={target_load_tick:?} displayed={:?} slots={slots:?} choice={}",
        session.world().map.displayed,
        session.world().talk.runtime.selection_result(),
    )))
}
