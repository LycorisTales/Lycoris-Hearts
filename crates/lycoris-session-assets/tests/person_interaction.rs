//! Real file184/185 selection and authored person actions in native field entry.
use lycoris_engine::{
    flags::EventFlags,
    interpreter::Interpreter,
    rng::EngineRandom,
    session::{
        DiscoveryLimits, EventEntry, LAYOUT_VERSION, PlaybackSession, PreparedEvent,
        PreparedIdentity, SessionOptions,
    },
    world::{EventAssets, PlaybackPolicy, World, WorldHost},
};
use lycoris_session_assets::SourceAssets;
use std::{io, path::Path};

pub(super) fn start_near(position: Option<[f32; 3]>) -> io::Result<PlaybackSession> {
    start_near_at(position, None, 8 * 3600 * 60)
}

pub(super) fn start_near_at(
    position: Option<[f32; 3]>,
    map_override: Option<u16>,
    time: i32,
) -> io::Result<PlaybackSession> {
    start_near_at_with_window_confirm(position, map_override, time, Some(1))
}

pub(super) fn start_near_at_with_window_confirm(
    position: Option<[f32; 3]>,
    map_override: Option<u16>,
    time: i32,
    window_auto_confirm: Option<u32>,
) -> io::Result<PlaybackSession> {
    start_near_at_with_window_confirm_and_yaw(
        position,
        map_override,
        time,
        window_auto_confirm,
        0.0,
    )
}

pub(super) fn start_near_at_with_window_confirm_and_yaw(
    position: Option<[f32; 3]>,
    map_override: Option<u16>,
    time: i32,
    window_auto_confirm: Option<u32>,
    hero_yaw: f32,
) -> io::Result<PlaybackSession> {
    start_near_at_with_accuracy(
        position,
        map_override,
        time,
        window_auto_confirm,
        hero_yaw,
        PlaybackPolicy::default().accuracy,
    )
}

pub(super) fn start_near_at_with_accuracy(
    position: Option<[f32; 3]>,
    map_override: Option<u16>,
    time: i32,
    window_auto_confirm: Option<u32>,
    hero_yaw: f32,
    accuracy: lycoris_engine::accuracy::AccuracyPolicy,
) -> io::Result<PlaybackSession> {
    start_person_field(
        position,
        map_override,
        time,
        window_auto_confirm,
        hero_yaw,
        accuracy,
        None,
    )
}

fn start_person_field(
    position: Option<[f32; 3]>,
    map_override: Option<u16>,
    time: i32,
    window_auto_confirm: Option<u32>,
    hero_yaw: f32,
    accuracy: lycoris_engine::accuracy::AccuracyPolicy,
    encounter: Option<(u16, u16)>,
) -> io::Result<PlaybackSession> {
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, build, revision) = SourceAssets::open(Path::new(&path))?;
    let (mut seed, report) = assets.session_initializer_assets()?.debug_r2_executed()?;
    assert!(report.finished);
    let ready = seed
        .ready_mut()
        .ok_or_else(|| io::Error::other("initializer missing"))?;
    let mut clock = ready.state.config.world_clock();
    clock.counters[0] = time;
    clock.enabled = true;
    clock.running[0] = true;
    clock.selected = 0;
    ready.state.update_world_clock(clock);
    let mut probe = World::new(build, PlaybackPolicy::default());
    probe.install_session_seed(ready.clone());
    probe.field_active = true;

    probe.persons.requested_refresh = true;
    let mut scripts = Interpreter::new(ready.state.flags.clone(), EngineRandom::from_seed(17));
    scripts.values.global = ready.state.global_values;
    for tick in 0..200 {
        probe.set_tick(tick);
        scripts.run(&mut WorldHost {
            world: &mut probe,
            assets: &mut assets,
        })?;
        lycoris_engine::person::run(&mut probe, &mut assets, &mut scripts)?;
        if probe.persons.initialized
            && probe.persons.rebuild_stage == 0
            && probe.persons.people.iter().any(|p| p.schedule.is_some())
        {
            break;
        }
    }
    let mut maps = std::collections::BTreeMap::<u16, usize>::new();
    for p in &probe.persons.people {
        if p.list != 0 && p.map != 0 && p.map < 990 {
            *maps.entry(p.map).or_default() += 1;
        }
    }
    let (&map, &count) = maps
        .iter()
        .max_by_key(|(map, count)| (**count, std::cmp::Reverse(**map)))
        .ok_or_else(|| io::Error::other("no native schedule maps"))?;
    assert!(count >= 2);
    let map = map_override.unwrap_or(map);
    eprintln!(
        "PERSON_FIELD selected map={map} people={count} schedules={}",
        probe.persons.people.iter().filter(|p| p.list != 0).count()
    );
    probe.sync_session_seed(&scripts.flags, scripts.values.global);
    ready.state = probe.session_seed.as_ref().unwrap().state.clone();
    ready.entry.active_map = Some(map as u32);
    ready.state.config.set_field_map_and_stand(map, 0);

    assets.prepare_map_for_script(map as u32, &mut || false)?;
    let payload = assets
        .map_script(map as u32, 0)?
        .ok_or_else(|| io::Error::other("map initializer missing"))?;
    let mut prepared = PreparedEvent::discover_with_files(
        PreparedIdentity {
            source_revision: revision,
            build,
            semantic_version: env!("CARGO_PKG_VERSION"),
            layout_version: LAYOUT_VERSION,
        },
        EventEntry {
            file: map as i32,
            script: 0,
            mode: 3,
            schedule_percent: 0.0,
        },
        payload,
        DiscoveryLimits::default(),
        |entry| match (entry.map, entry.mode) {
            (Some(map), 3) => assets.map_script(map, entry.script),
            (_, 1) => assets.event_script(entry.file.unwrap_or(map as i32), entry.script),
            _ => Ok(None),
        },
    )?;
    prepared.add_map_dependency(map as u32);
    if let Some((character, list)) = encounter {
        // Pre-admit this unchanged ACT source before Run. The entry remains
        // the original map initializer: actual kick reactions invoke ACT300.
        for member in [4, 5] {
            assets
                .person_act_script_for_action(character, 0, list, member, None)?
                .ok_or_else(|| io::Error::other("selected NPC action source disappeared"))?;
        }
        let commands = npc_battle_commands(&mut assets, character, list)?
            .ok_or_else(|| io::Error::other("selected NPC ACT300 source disappeared"))?;
        for command in commands.iter().filter(|command| command.opcode == 0x16) {
            let settings = lycoris_engine::combat::setup::BattleSettings::decode(command, -1)?;
            if !matches!(settings.map, 0 | 1000 | u16::MAX) {
                prepared.add_map_dependency(u32::from(settings.map));
            }
            if settings.event.file != 0 {
                assets
                    .event_script(
                        i32::from(settings.event.file),
                        u32::from(settings.event.script),
                    )?
                    .ok_or_else(|| io::Error::other("NPC's authored return event is absent"))?;
                prepared
                    .dependencies
                    .event_files
                    .push(i32::from(settings.event.file));
            }
        }
    }
    assets.prepare_script_resource_metadata()?;
    assets.prewarm(&prepared.dependencies, || false)?;
    let mut options = SessionOptions::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    );
    options.checkpoints.interval = 30;
    options.policy.accuracy = accuracy;
    options.policy.message_auto_advance = true;
    options.policy.window_auto_confirm = window_auto_confirm;
    if let Some(position) = position {
        let ready = seed.ready_mut().unwrap();
        let position = [position[0], position[1], position[2], 1.0];
        ready.state.config.set_hero_position(position);
        ready
            .state
            .config
            .set_hero_posture([0.0, hero_yaw, 0.0, 1.0]);
        ready.entry.hero_position = position.map(f32::to_bits);
        ready.entry.hero_posture = [0.0f32, hero_yaw, 0.0, 1.0].map(f32::to_bits);
    }
    export_visual_seed(seed.ready().unwrap(), window_auto_confirm)?;
    let session = PlaybackSession::start_field(prepared, Box::new(assets), options, &seed)?;
    Ok(session)
}

/// Optional research artifact, after the fixture's final native seed/pose edits.
/// The app fixture consumes these records through the ordinary profile codec.
pub(super) fn export_visual_seed(
    ready: &lycoris_engine::game_state::ReadySessionSeed,
    window_auto_confirm: Option<u32>,
) -> io::Result<()> {
    let Ok(directory) = std::env::var("LYCORIS_PERSON_FIELD_DIR") else {
        return Ok(());
    };
    std::fs::create_dir_all(&directory)?;
    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }
    let people = ready
        .state
        .people
        .iter()
        .map(|p| format!("\"{}\"", hex(&p.to_bytes())))
        .collect::<Vec<_>>()
        .join(",");
    let returned = ready.entry.return_location.map_or_else(
        || "null".to_owned(),
        |r| format!("{{\"map\":{},\"position\":{:?}}}", r.map, r.position),
    );
    let map = ready
        .entry
        .active_map
        .ok_or_else(|| io::Error::other("visual seed has no map"))?;
    let json = format!(
        "{{\"initializer\":\"native_post_make_all_research_seed\",\"source_revision_utf8_hex\":\"{}\",\"map\":{map},\"hero_position_bits\":{:?},\"hero_posture_bits\":{:?},\"entry_global_status\":{},\"entry_return_location\":{returned},\"config_hex\":\"{}\",\"flags\":{:?},\"globals\":{:?},\"personal_records_hex\":[{people}],\"window_auto_confirm\":{},\"message_auto_advance\":true,\"rng_seed\":17}}",
        hex(ready.provenance.source_revision.as_bytes()),
        ready.entry.hero_position,
        ready.entry.hero_posture,
        ready.entry.global_status,
        hex(ready.state.config.bytes()),
        ready.state.flags.words(),
        ready.state.global_values,
        window_auto_confirm.map_or_else(|| "null".to_owned(), |v| v.to_string())
    );
    std::fs::write(Path::new(&directory).join("native-field-seed.json"), json)
}

fn visual_json_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub(super) fn export_visual_checkpoint(
    session: &PlaybackSession,
    label: &str,
    person_number: Option<u16>,
) -> io::Result<()> {
    use lycoris_engine::{message::WindowInput, movie::MovieFeedbackKind};
    let Ok(directory) = std::env::var("LYCORIS_PERSON_FIELD_DIR") else {
        return Ok(());
    };
    if label.is_empty()
        || !label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(io::Error::other(
            "visual checkpoint label must be a filename component",
        ));
    }
    let seed = std::fs::read(Path::new(&directory).join("native-field-seed.json"))?;
    let transcript = session.export_replay_transcript();
    let flags = transcript
        .initial_config_flags
        .iter()
        .map(|(id, value)| format!("[{id},{value}]"))
        .collect::<Vec<_>>()
        .join(",");
    let boundaries = transcript.boundaries.iter().map(|b| {
        let pad = b.pad.map_or_else(|| "null".to_owned(), |p| format!(
            "{{\"connected\":{},\"held\":{},\"pressed\":{},\"released\":{},\"sticks\":{:?},\"pressure\":{:?}}}",
            p.connected, p.held, p.pressed, p.released, p.sticks, p.pressure));
        let feedback = b.movie_feedback.map_or_else(|| "null".to_owned(), |f| {
            let kind = match f.kind {
                MovieFeedbackKind::Started => "{\"kind\":\"started\"}".to_owned(),
                MovieFeedbackKind::Presented { frames } => format!("{{\"kind\":\"presented\",\"frames\":{frames}}}"),
                MovieFeedbackKind::NaturalEnd => "{\"kind\":\"natural_end\"}".to_owned(),
                MovieFeedbackKind::StartFailed => "{\"kind\":\"start_failed\"}".to_owned(),
                MovieFeedbackKind::Omitted => "{\"kind\":\"omitted\"}".to_owned(),
            };
            format!("{{\"generation\":{},\"serial\":{},\"kind\":{kind}}}", f.generation, f.serial)
        });
        let inputs = b.window_inputs.iter().map(|input| visual_json_string(match input {
            WindowInput::Up => "up", WindowInput::Down => "down",
            WindowInput::PreviousTab => "previous_tab", WindowInput::NextTab => "next_tab",
            WindowInput::Confirm => "confirm", WindowInput::Cancel => "cancel",
        })).collect::<Vec<_>>().join(",");
        format!("{{\"tick\":{},\"movie_buttons\":{},\"movie_feedback\":{feedback},\"pad\":{pad},\"dissolve_capture\":{},\"wide_display\":{},\"window_inputs\":[{inputs}]}}",
            b.tick, b.movie_input.buttons,
            b.dissolve_capture.map_or_else(|| "null".to_owned(), |v| v.to_string()),
            b.wide_display.map_or_else(|| "null".to_owned(), |v| v.to_string()))
    }).collect::<Vec<_>>().join(",");
    let world = session.world();
    let actor = person_number.and_then(|number| {
        world
            .actors
            .iter()
            .find(|a| a.number == u32::from(number) && a.packed & 255 == 0)
    });
    let expected_actor = actor.map_or_else(|| "null".to_owned(), |a| format!(
        "{{\"number\":{},\"motion\":{},\"repeats\":{},\"position\":{:?},\"person_phase\":{}}}",
        a.number, a.anim.running().map_or_else(|| "null".to_owned(), |r| r.index.to_string()),
        a.anim.running().map_or_else(|| "null".to_owned(), |r| r.repeats.to_string()),
        a.placement.position.as_array(),
        world.persons.get(a.number as u16).map_or_else(|| "null".to_owned(), |p| p.phase.to_string())));
    let mission = world.talk.snapshot.windows.mission.as_ref().map_or_else(
        || "null".to_owned(),
        |m| {
            format!(
                "{{\"phase\":{},\"focus\":{}}}",
                visual_json_string(&format!("{:?}", m.phase)),
                visual_json_string(&format!("{:?}", m.focus))
            )
        },
    );
    let json = format!(
        "{{\"label\":{},\"seed_sha256\":{},\"expected\":{{\"actor\":{expected_actor},\"mission\":{mission},\"current_mission\":{},\"control_flag0\":{},\"input_context\":{}}},\"transcript\":{{\"version\":{},\"generation\":{},\"target_tick\":{},\"target_digest\":{},\"seed_source_revision\":{},\"initial_config_flags\":[{flags}],\"boundaries\":[{boundaries}]}}}}",
        visual_json_string(label),
        visual_json_string(&lycoris_core::sha256::Sha256::digest_hex(&seed)),
        session.interpreter().values.global[19],
        session.interpreter().flags.get(0),
        visual_json_string(&format!("{:?}", world.input_context())),
        transcript.version,
        transcript.generation,
        transcript.target_tick,
        visual_json_string(&transcript.target_digest),
        transcript
            .seed_source_revision
            .as_deref()
            .map_or_else(|| "null".to_owned(), visual_json_string)
    );
    std::fs::write(
        Path::new(&directory).join(format!("{label}.visual.json")),
        json,
    )
}

fn npc_battle_commands(
    assets: &mut SourceAssets,
    character: u16,
    list: u16,
) -> io::Result<Option<Vec<lycoris_engine::commands::DecodedCommand>>> {
    let Some(bytes) = assets.person_act_script_for_action(character, 0, list, 2, Some(300))? else {
        return Ok(None);
    };
    let script = lycoris_formats::evd::Script::parse_slice(&bytes, 16 * 1024 * 1024, 65535)?;
    let mut offset = 12;
    let mut commands = Vec::new();
    while let Ok(instruction) = script.script.instruction(offset) {
        commands.push(lycoris_engine::commands::DecodedCommand::from_instruction(
            &instruction,
        )?);
        offset = instruction.next_offset();
        if offset >= bytes.len() {
            break;
        }
    }
    Ok(Some(commands))
}

fn npc_encounter_snapshot(session: &PlaybackSession, number: u16) -> String {
    let world = session.world();
    let actors = world
        .battle
        .characters
        .iter()
        .filter(|actor| !actor.effect)
        .map(|actor| {
            (
                actor.order.character,
                actor.order.instance,
                actor.team,
                actor.hp,
                actor.hp_max,
                actor.action.kind,
                actor.action.attack_phase,
                actor.attack_serial,
                world.battle.plugins.get(&actor.actor).map(|p| p.ids[0]),
            )
        })
        .collect::<Vec<_>>();
    format!(
        "tick={} map={:?} phase={:?} task2/4/5={}/{}/{} result=0x{:04x} NPC={} phase={:?} boot={:?} return={:?} actors={actors:?}",
        session.tick().0,
        world.map.displayed,
        world.battle.runtime.as_ref().map(|runtime| runtime.phase()),
        world.application.task_readiness(2),
        world.application.task_readiness(4),
        world.application.task_readiness(5),
        world.battle.result_word,
        number,
        world.persons.get(number).map(|person| person.phase),
        world.battle.field_boot,
        world.battle.field_return
    )
}

fn npc_encounter_step(
    session: &mut PlaybackSession,
    pad: &mut lycoris_engine::pad::Ps2PadState,
    buttons: u16,
    number: u16,
    runs: &mut u32,
) -> io::Result<lycoris_engine::session::RunOutcome> {
    if *runs >= 3600 {
        return Err(io::Error::other(format!(
            "NPC encounter Run budget exhausted: {}",
            npc_encounter_snapshot(session, number)
        )));
    }
    if let Some(frame) = session
        .world()
        .battle
        .presentation
        .battle_in_frame()
        .filter(|frame| frame.capture_pending)
    {
        session.set_battle_capture_ready(frame.id);
    }
    if let Some(frame) = session
        .world()
        .dissolve_frame
        .filter(|frame| frame.capture_pending)
    {
        session.set_dissolve_capture_ready(frame.id);
    }
    pad.sample(true, buttons, [128; 4], [0; 12]);
    session.set_pad_state(*pad);
    let run = session.run().map_err(|error| {
        io::Error::other(format!(
            "{}: {error}",
            npc_encounter_snapshot(session, number)
        ))
    })?;
    *runs += 1;
    if let Some(fault) = session.accuracy_stop() {
        return Err(io::Error::other(format!(
            "{}: {fault:?}",
            npc_encounter_snapshot(session, number)
        )));
    }
    super::playtest_combat::verify_combat_diagnostics(session)?;
    Ok(run)
}

fn npc_encounter_returned(session: &PlaybackSession, map: u32) -> bool {
    let world = session.world();
    world
        .battle
        .runtime
        .as_ref()
        .is_some_and(|runtime| runtime.finished() && runtime.teardown_complete())
        && world
            .battle
            .field_boot
            .is_none_or(|boot| boot.stage >= 6 && world.application.flags_174 & 1 == 0)
        && world.battle.field_return.is_none()
        && world.field_active
        && world.field_transition.is_none()
        && world.map.transition.is_none()
        && world.map.displayed == Some(map)
        && world.application.task_readiness(2) == 4
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn source_npc_talk_repeated_kicks_enter_native_battle_and_return() -> io::Result<()> {
    use lycoris_engine::{
        combat::runtime::BattlePhase,
        pad::{CIRCLE, CROSS, Ps2PadState},
    };
    const MAP: u32 = 121;
    const TIME: i32 = 8 * 3600 * 60;
    let mut probe = start_near_at_with_accuracy(
        None,
        Some(MAP as u16),
        TIME,
        Some(1),
        0.0,
        lycoris_engine::accuracy::AccuracyPolicy::Strict,
    )?;
    let mut probe_pad = Ps2PadState::default();
    let mut probe_runs = 0;
    for _ in 0..360 {
        npc_encounter_step(&mut probe, &mut probe_pad, 0, 0, &mut probe_runs)?;
    }
    assert_eq!(probe.world().map.displayed, Some(MAP));
    assert!(probe.world().global_visual.source_qualified_host_aa());
    assert!(!probe.world().global_visual.source_qualified_video());
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut inspect, _, _) = SourceAssets::open(Path::new(&path))?;
    let mut selected = None;
    for actor in probe.world().actors.iter() {
        let Some(person) = probe.world().persons.get(actor.number as u16) else {
            continue;
        };
        if actor.number == u32::from(probe.world().policy.current_character)
            || actor.packed & 255 != 0
            || !actor.data_attached
            || actor.movement.running()
            || person.phase != 16
            || person.flags[0] & 3 == 3
            || (person.flags[0] >> 2) & 3 == 3
            || actor
                .interaction_bounds
                .is_none_or(|bounds| bounds.radius < 80.0)
        {
            continue;
        }
        let Some(kick) =
            inspect.person_act_script_for_action(person.number, 0, person.list, 5, None)?
        else {
            continue;
        };
        if inspect
            .person_act_script_for_action(person.number, 0, person.list, 4, None)?
            .is_none()
        {
            continue;
        }
        let script = lycoris_formats::evd::Script::parse_slice(&kick, 16 * 1024 * 1024, 65535)?;
        let mut offset = 12;
        let mut calls_battle = false;
        while let Ok(command) = script.script.instruction(offset) {
            calls_battle |= command.opcode() == 4
                && command
                    .operands
                    .chunks_exact(4)
                    .any(|word| u32::from_le_bytes(word.try_into().unwrap()) == 300);
            offset = command.next_offset();
            if offset >= kick.len() {
                break;
            }
        }
        if !calls_battle {
            continue;
        }
        let Some(commands) = npc_battle_commands(&mut inspect, person.number, person.list)? else {
            continue;
        };
        if !commands.iter().any(|command| command.opcode == 0x16)
            || !commands.iter().any(|command| command.opcode == 0x17)
        {
            continue;
        }
        let target = actor.placement.position.as_array();
        selected = Some((
            person.number,
            person.list,
            [target[0], target[1], target[2] - 80.0],
            commands,
        ));
        break;
    }
    let (number, list, position, source_commands) = selected.ok_or_else(|| {
        io::Error::other(
            "no stationary NPC with original talk/kick/ACT300 battle declaration on map121",
        )
    })?;
    eprintln!(
        "NPC_ENCOUNTER source target={number} ACT={list}/2/300 hero_position={position:?} declarations={:?}",
        source_commands
            .iter()
            .filter(|command| matches!(command.opcode, 0x16 | 0x17))
            .map(|command| (command.offset, command.opcode, &command.operands))
            .collect::<Vec<_>>()
    );
    drop(probe);
    drop(inspect);
    // The original executed DebugR2 save supplies the field clock, party and
    // loadout. Pose/map are declared before startup; no battle script is injected.
    let mut session = start_person_field(
        Some(position),
        Some(MAP as u16),
        TIME,
        Some(1),
        0.0,
        lycoris_engine::accuracy::AccuracyPolicy::Strict,
        Some((number, list)),
    )?;
    let mut pad = Ps2PadState::default();
    let mut runs = 0;
    for _ in 0..360 {
        npc_encounter_step(&mut session, &mut pad, 0, number, &mut runs)?;
    }
    let seed = session.world().session_seed.as_ref().unwrap();
    eprintln!(
        "NPC_ENCOUNTER saved party={:?} current_character={} hero_hp={}",
        seed.state.config.party(),
        seed.state.config.current_character(),
        i32::from_le_bytes(
            seed.state.people.get(1).unwrap().prefix()[..4]
                .try_into()
                .unwrap()
        )
    );
    npc_encounter_step(&mut session, &mut pad, CIRCLE, number, &mut runs)?;
    let mut seen_talk = false;
    for _ in 0..900 {
        npc_encounter_step(&mut session, &mut pad, 0, number, &mut runs)?;
        seen_talk |= session
            .interpreter()
            .slots()
            .iter()
            .any(|slot| slot.live() && slot.mode() == 13 && slot.defaults.character == number);
        let person = session.world().persons.get(number).unwrap();
        if seen_talk && person.phase == 16 && person.flags[2] & 12 == 0 {
            break;
        }
    }
    assert!(
        seen_talk,
        "Circle did not execute the selected NPC's original talk action"
    );
    assert_eq!(
        session.world().persons.get(number).unwrap().phase,
        16,
        "talk did not resume native schedule"
    );
    let initial_flag = session.interpreter().flags.get(0);
    let before_contacts = session.tick();
    let before_contacts_digest = session.last_digest().to_owned();
    let count_contact = |run: &lycoris_engine::session::RunOutcome| {
        run.audio
            .requests
            .iter()
            .filter(|request| {
                matches!(
                    request.kind,
                    lycoris_engine::world::AudioRequestKind::SePlay {
                        bank: 0,
                        id: 22 | 50,
                        positional: true,
                        ..
                    }
                )
            })
            .count()
    };
    let mut contacts = 0;
    let mut contact_cues = 0;
    let mut seen_effect = false;
    for attempt in 0..12 {
        contact_cues += count_contact(&npc_encounter_step(
            &mut session,
            &mut pad,
            CROSS,
            number,
            &mut runs,
        )?);
        let mut seen = false;
        for elapsed in 0..900 {
            contact_cues += count_contact(&npc_encounter_step(
                &mut session,
                &mut pad,
                0,
                number,
                &mut runs,
            )?);
            seen_effect |= session
                .world()
                .actors
                .iter()
                .any(|actor| actor.number == 4013 && actor.data_attached);
            seen |=
                session.interpreter().slots().iter().any(|slot| {
                    slot.live() && slot.mode() == 12 && slot.defaults.character == number
                });
            if session.world().battle_transition.sequence > 0 {
                break;
            }
            let person = session.world().persons.get(number).unwrap();
            if seen && elapsed > 60 && person.phase == 16 && person.flags[2] & 12 == 0 {
                break;
            }
        }
        contacts += u32::from(seen);
        eprintln!(
            "NPC_ENCOUNTER kick={attempt} reaction={seen} cues={contact_cues} {}",
            npc_encounter_snapshot(&session, number)
        );
        if session.world().battle_transition.sequence > 0 {
            break;
        }
        assert!(
            seen,
            "Cross failed to contact the selected native scheduled NPC"
        );
    }
    assert!(
        contacts >= 2,
        "repeated authored kick reactions were not observed"
    );
    assert!(
        contact_cues >= contacts as usize,
        "native contact SE cues were lost"
    );
    assert!(seen_effect, "contact4013 never attached its original model");
    let receipt = session
        .world()
        .battle_transition
        .last_request
        .as_ref()
        .ok_or_else(|| io::Error::other("original kick action never requested native combat"))?;
    assert_eq!(receipt.sequence, 1);
    let configured = receipt.preparation.configuration.as_ref().unwrap();
    assert!(
        source_commands.contains(&configured.command),
        "live Command16 was not the selected NPC's ACT300 source"
    );
    assert!(
        receipt
            .preparation
            .participants
            .iter()
            .all(|participant| source_commands.contains(&participant.command)),
        "battle orders must come from original ACT300, not a declared substitute"
    );
    assert!(
        receipt
            .preparation
            .decoded
            .orders()
            .iter()
            .any(|order| order.character == u32::from(number)),
        "authored roster omitted the kicked NPC"
    );
    let expected_result = 0x0100 | u16::from(receipt.preparation.decoded.settings.finish[0].code);
    eprintln!(
        "NPC_ENCOUNTER accepted origin={:?} actor={}/{} setup={:?} orders={:?}",
        receipt.origin,
        receipt.character,
        receipt.variant,
        receipt.preparation.decoded.settings,
        receipt.preparation.decoded.orders()
    );
    let mut control_tick = None;
    let mut initial_npc_hp = None;
    let mut damaged = false;
    let mut attacked = false;
    let mut previous_phase = None;
    for elapsed in 0..1800 {
        let phase = session
            .world()
            .battle
            .runtime
            .as_ref()
            .map(|runtime| runtime.phase());
        if phase != previous_phase {
            eprintln!("NPC_ENCOUNTER {}", npc_encounter_snapshot(&session, number));
            previous_phase = phase;
        }
        if phase == Some(BattlePhase::BattleLoop) {
            control_tick.get_or_insert(session.tick());
            let npc = session
                .world()
                .battle
                .characters
                .iter()
                .find(|character| {
                    character.order.character == u32::from(number) && !character.effect
                })
                .ok_or_else(|| {
                    io::Error::other("original NPC missing from live native battle roster")
                })?;
            let initial = *initial_npc_hp.get_or_insert(npc.hp);
            damaged |= npc.hp < initial;
            attacked |= session
                .world()
                .battle
                .characters
                .iter()
                .any(|character| character.controlled_hero && character.attack_serial > 0);
            assert!(
                session
                    .world()
                    .actors
                    .get(npc.actor)
                    .is_some_and(|actor| actor.data_attached),
                "NPC model detached during active battle"
            );
            assert!(
                session
                    .world()
                    .battle
                    .plugins
                    .get(&npc.actor)
                    .is_some_and(|plugin| plugin.ids[0] == 0x102 && plugin.ai.is_some()),
                "original NPC did not receive native AI control"
            );
        }
        if elapsed % 120 == 0 {
            eprintln!(
                "NPC_ENCOUNTER progress {}",
                npc_encounter_snapshot(&session, number)
            );
        }
        let buttons = if matches!(session.world().application.task_readiness(5), 3 | 4)
            && elapsed % 30 == 0
        {
            CROSS
        } else if phase == Some(BattlePhase::BattleLoop) && elapsed % 12 == 0 {
            CIRCLE
        } else {
            0
        };
        npc_encounter_step(&mut session, &mut pad, buttons, number, &mut runs)?;
        if npc_encounter_returned(&session, MAP) {
            break;
        }
    }
    assert!(
        control_tick.is_some(),
        "native field encounter never reached BattleLoop: {}",
        npc_encounter_snapshot(&session, number)
    );
    assert!(
        attacked && damaged,
        "real input did not produce attacks and NPC HP damage: {}",
        npc_encounter_snapshot(&session, number)
    );
    assert!(
        npc_encounter_returned(&session, MAP),
        "native fight did not settle and resume field121: {}",
        npc_encounter_snapshot(&session, number)
    );
    assert_eq!(session.world().battle.result_word, expected_result);
    assert_eq!(
        session.interpreter().flags.get(0),
        initial_flag,
        "encounter leaked native event lock"
    );
    assert!(!session.interpreter().flags.get(99));
    assert!(
        !session
            .world()
            .actors
            .iter()
            .any(|actor| actor.number == 4013),
        "contact effect outlived its authored animation"
    );
    assert!(!session.world().clock_environment.scripts_halted);
    assert!(!session.world().clock_environment.camera_halted);
    assert_eq!(
        session.world().persons.get(number).unwrap().phase,
        16,
        "field did not recover the NPC's native schedule"
    );
    assert!(session.world().preview_limitations.counts().is_empty());
    let hero = session.world().policy.current_character;
    assert!(
        session
            .world()
            .actors
            .find(u32::from(hero), 0)
            .and_then(|id| session.world().actors.get(id))
            .is_some_and(|actor| actor.data_attached),
        "field hero model did not resume"
    );
    let end = session.tick();
    let digest = session.last_digest().to_owned();
    session.seek(before_contacts, |_| false)?;
    assert_eq!(session.last_digest(), before_contacts_digest);
    assert_eq!(session.world().battle_transition.sequence, 0);
    assert_eq!(session.world().persons.get(number).unwrap().phase, 16);
    let replay = session.seek(end, |_| false)?;
    assert_eq!(
        replay.digest, digest,
        "talk→kick→ACT300→fight→field return must replay identically"
    );
    assert!(npc_encounter_returned(&session, MAP));
    assert_eq!(session.world().battle.result_word, expected_result);
    assert_eq!(session.interpreter().flags.get(0), initial_flag);
    eprintln!(
        "NPC_ENCOUNTER PASS contacts={contacts} cues={contact_cues} Runs={runs} controlled={control_tick:?} result=0x{expected_result:04x} checkpoint={before_contacts:?} settled={end:?}"
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn source_moving_npc_talk_preserves_path_and_checkpoint_recovery() -> io::Result<()> {
    use lycoris_engine::pad::{CIRCLE, Ps2PadState};
    let time = (9 * 3600 + 15 * 60) * 60;
    let mut probe = start_near_at(None, Some(740), time)?;
    for _ in 0..120 {
        probe.run()?;
    }
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut inspect, _, _) = SourceAssets::open(Path::new(&path))?;
    let mut selected = None;
    for a in probe.world().actors.iter() {
        let Some(p) = probe.world().persons.get(a.number as u16) else {
            continue;
        };
        if a.number == 1
            || !a.data_attached
            || !a.movement.running()
            || p.phase != 16
            || p.flags[0] & 15 != 0
            || a.interaction_bounds.is_none_or(|b| b.radius < 80.0)
        {
            continue;
        }
        if inspect
            .person_act_script_for_action(p.number, 0, p.list, 4, None)?
            .is_none()
        {
            continue;
        }
        let pos = a.placement.position.as_array();
        selected = Some((p.number, [pos[0], pos[1], pos[2] - 70.0]));
        break;
    }
    let (number, position) = selected
        .ok_or_else(|| io::Error::other("no authored moving talk NPC on map740 at09:15"))?;
    drop(probe);
    drop(inspect);
    let mut session = start_near_at(Some(position), Some(740), time)?;
    for _ in 0..120 {
        session.run()?;
    }
    let actor = session
        .world()
        .actors
        .iter()
        .find(|a| a.number == u32::from(number))
        .unwrap();
    assert!(actor.movement.running());
    let path_points = actor.movement.points().to_vec();
    let before = actor.placement.position;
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
    assert_eq!(
        session.world().persons.get(number).unwrap().phase,
        32,
        "moving NPC did not enter native paused reaction"
    );
    let actor = session
        .world()
        .actors
        .iter()
        .find(|a| a.number == u32::from(number))
        .unwrap();
    let frozen_position = actor.placement.position;
    let frozen_index = actor.movement.index();
    assert_eq!(
        frozen_position, before,
        "reaction pause occurred after movement advanced"
    );
    let mut owned_runs = 0;
    let mut frozen_schedule_time = None;
    let mut checkpoint_tick = None;
    let mut checkpoint_state = None;
    for _ in 0..900 {
        session.run()?;
        let person = session.world().persons.get(number).unwrap();
        let actor = session
            .world()
            .actors
            .iter()
            .find(|a| a.number == u32::from(number))
            .unwrap();
        assert_eq!(
            actor.movement.points(),
            path_points.as_slice(),
            "reaction replaced authored path"
        );
        if person.flags[2] & 4 != 0 {
            owned_runs += 1;
            if let Some(time) = frozen_schedule_time {
                assert_eq!(
                    person.current_time, time,
                    "talk advanced personal schedule clock"
                );
            } else {
                frozen_schedule_time = Some(person.current_time);
            }
            assert_eq!(
                actor.placement.position, frozen_position,
                "talk-owned NPC drifted"
            );
            assert_eq!(
                actor.movement.index(),
                frozen_index,
                "talk advanced authored path point"
            );
            if checkpoint_tick.is_none() && session.tick().0 % 30 == 0 {
                checkpoint_tick = Some(session.tick());
                checkpoint_state = Some((
                    person.phase,
                    person.current_time,
                    actor.placement.position,
                    actor.movement.index(),
                ));
            }
        }
        if owned_runs > 0 && person.phase == 16 && person.flags[2] & 12 == 0 {
            break;
        }
    }
    assert!(
        owned_runs > 10,
        "authored moving dialogue did not remain active"
    );
    assert_eq!(
        session.world().persons.get(number).unwrap().phase,
        16,
        "reaction did not recover"
    );
    let end = session.tick();
    let end_digest = session.last_digest().to_owned();
    let middle = checkpoint_tick.ok_or_else(|| io::Error::other("talk crossed no checkpoint"))?;
    session.seek(middle, |_| false)?;
    let person = session.world().persons.get(number).unwrap();
    let actor = session
        .world()
        .actors
        .iter()
        .find(|a| a.number == u32::from(number))
        .unwrap();
    assert_eq!(
        (
            person.phase,
            person.current_time,
            actor.placement.position,
            actor.movement.index()
        ),
        checkpoint_state.unwrap()
    );
    session.seek(end, |_| false)?;
    assert_eq!(session.last_digest().to_owned(), end_digest);
    let npc_before = session
        .world()
        .actors
        .iter()
        .find(|a| a.number == u32::from(number))
        .unwrap()
        .placement
        .position;
    let hero_before = session
        .world()
        .actors
        .iter()
        .find(|a| a.number == 1)
        .unwrap()
        .placement
        .position;
    session.set_pad_state(Ps2PadState {
        connected: true,
        sticks: [255, 128, 128, 128],
        ..Default::default()
    });
    for _ in 0..30 {
        session.run()?;
    }
    let hero_after = session
        .world()
        .actors
        .iter()
        .find(|a| a.number == 1)
        .unwrap()
        .placement
        .position;
    let npc_after = session
        .world()
        .actors
        .iter()
        .find(|a| a.number == u32::from(number))
        .unwrap()
        .placement
        .position;
    assert_ne!(npc_before, npc_after, "NPC schedule movement never resumed");
    assert_ne!(hero_before, hero_after, "player movement remained locked");
    eprintln!(
        "MOVING_NPC target={number} owned_runs={owned_runs} checkpoint={middle:?} recovered={end:?} path_points={} controls_recovered=true",
        path_points.len()
    );
    Ok(())
}
