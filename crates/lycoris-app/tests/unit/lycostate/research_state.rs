//! Explicit diagnostics for source states produced by an earlier executable.
//! This test-only reader preserves the original input and reports digest drift.
use super::*;
use crate::playback::start_session;
use lycoris_engine::session::PlaybackSession;

pub(crate) fn open_source_state(
    path: &Path,
    source: &Path,
) -> io::Result<(PlaybackSession, PlayRequest, u64)> {
    let bytes = fs::read(path)?;
    let compressed = bytes
        .get(HEADER_BYTES..)
        .ok_or_else(|| invalid("source state header truncated"))?;
    let mut json = Vec::new();
    GzDecoder::new(compressed)
        .take(MAX_JSON_BYTES + 1)
        .read_to_end(&mut json)?;
    if json.len() as u64 > MAX_JSON_BYTES {
        return Err(invalid("source state payload exceeds bound"));
    }
    let mut state: LycoState = serde_json::from_slice(&json).map_err(io::Error::other)?;
    eprintln!(
        "SOURCE_STATE original_build={} original_transcript={} original_digest={}",
        state.application_build, state.transcript.version, state.saved_digest
    );
    state.application_build = executable_identity()?;
    state.transcript.version = REPLAY_TRANSCRIPT_VERSION;
    let (mut request, _) = state.restore_request(Some(source))?;
    if let Some(path) = std::env::var_os("LYCORIS_RESEARCH_VOICE_SOURCE") {
        request.primary_voice_source = Some(PathBuf::from(path));
    }
    if let Some(path) = std::env::var_os("LYCORIS_RESEARCH_VOICE_SOURCE_2") {
        request.voice_source_2 = Some(PathBuf::from(path));
    }
    request.accuracy_preview = true;
    let (mut session, _) = start_session(&request, || false)?;
    session.install_replay_transcript(state.transcript()?)?;
    session.skip_unread_replay_digests(true);
    Ok((session, request, state.saved_tick))
}

pub(crate) fn replay_source_step(session: &mut PlaybackSession, target: u64) -> io::Result<()> {
    replay_source_outcome(session, target).map(|_| ())
}

pub(crate) fn replay_source_outcome(
    session: &mut PlaybackSession,
    target: u64,
) -> io::Result<Option<lycoris_engine::session::RunOutcome>> {
    match session.replay_transcript_step() {
        Ok(outcome) => Ok(Some(outcome)),
        Err(error)
            if session.tick().0 == target
                && error
                    .to_string()
                    .starts_with("replay transcript digest mismatch") =>
        {
            eprintln!("SOURCE_STATE expected historical digest drift: {error}");
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn camp_owner(menu: &lycoris_engine::world::game_mode::CampMenu) -> Value {
    serde_json::json!({
        "active": menu.active,
        "kind": menu.kind,
        "page": format!("{:?}", menu.page),
        "selection": menu.selection,
        "entry_clock": menu.entry_clock(),
        "child_rows_clock": menu.child_rows_clock(),
        "cursor_point": format!("{:?}", menu.cursor_point()),
        "cursor_frame": menu.cursor_frame(),
        "status_party": menu.status_party.map(|party| serde_json::json!({
            "selected": party.selected, "count": party.count,
            "returning": party.returning, "entry_clock": party.entry_clock(),
            "selection_clock": party.selection_clock(),
        })),
        "status_personal": menu.status_personal.map(|child| serde_json::json!({
            "character": child.character, "focus": child.focus,
            "returning": child.returning, "entry_clock": child.entry_clock(),
            "focus_move": child.focus_move(),
            "section_exit_clock": child.sections_exit_clock(),
            "section_rebuild_clock": child.sections_rebuild_clock(),
            "switch_target": format!("{:?}", child.switch_target),
            "rebuilt_target": format!("{:?}", child.rebuilt_target),
            "rebuild_countdown": child.rebuild_countdown,
            "info": ([child.info.active, child.info.departing].map(|window| window.map(|window| {
                serde_json::json!({"message": format!("{:?}", window.message),
                    "entry_clock": window.entry_clock(), "exit_clock": window.exit_clock(),
                    "alpha": window.alpha})
            }))),
            "tec": child.tec.map(|tec| serde_json::json!({
                "row": tec.row, "working": tec.list_working,
                "clock": tec.list_clock(), "exit_clock": tec.list_exit_clock(),
            })),
            "equipment": child.equipment.map(|equipment| serde_json::json!({
                "slot": equipment.slot, "kind": equipment.kind,
                "selected": equipment.selected, "count": equipment.count,
                "working": equipment.working, "clock": equipment.clock(),
                "exit_clock": equipment.exit_clock(),
                "detail_clock": equipment.detail_bits.map(f32::from_bits),
                "detail_exit_clock": equipment.detail_exit_bits.map(f32::from_bits),
            })),
            "list": child.list.map(|list| serde_json::json!({
                "skills": list.skills, "selected": list.selected, "count": list.count,
                "clock": list.clock(), "exit_clock": list.exit_clock(),
            })),
        })),
    })
}

pub(crate) fn observation(session: &PlaybackSession) -> Value {
    let world = session.world();
    // Diagnostics remain bounded even for an unusual selected-model tree.
    // Source identity accompanies colour values so an all-one retained owner
    // can be distinguished from an absent colour owner or a sampled track.
    const MAX_COLOUR_ROWS: usize = 1024;
    let actors = world.actors.iter().map(|actor| serde_json::json!({
        "number": actor.number, "variant": actor.packed,
        "id": format!("{:?}", actor.id), "file": format!("{:?}", actor.file),
        "modelling_selector": actor.modelling_selector,
        "action": actor.action, "data_attached": actor.data_attached,
        "interaction_bounds": format!("{:?}", actor.interaction_bounds),
        "position": actor.placement.position.as_array(),
        "motion": actor.anim.running().map(|run| run.index),
        "posture": format!("{:?}", actor.placement.posture),
        "floor": format!("{:?}", actor.floor), "airborne": actor.ground_airborne_mask,
        "clone_of": format!("{:?}", actor.clone_of),
        "render": format!("{:?}", actor.render),
        "specified_camera": actor.specified_camera,
        "animation_sets": format!("{:?}", actor.animation_sets),
        "animation_running": format!("{:?}", actor.anim.running()),
        "animation_pending": format!("{:?}", actor.anim.next_parked()),
        "script_parameters": actor.script_parameters,
        "animation_script": actor.animation.script.current_slot().map(|slot| serde_json::json!({
            "cursor": slot.cursor.0, "status": slot.defaults.status,
            "character": slot.defaults.character, "locals": slot.values.local,
            "next_frame": actor.animation.script.next_frame(),
        })),
        "attributes": format!("{:?}", actor.attributes),
        "node_visibility": (0..actor.animation.applied.len()).filter_map(|node| {
            let visibility = actor.animation.applied.object_fields(node)?.visibility_200?;
            (visibility < 0.5).then(|| (node, actor.animation.applied.raw_name(node), visibility))
        }).collect::<Vec<_>>(),
        "movement": format!("{:?}", actor.movement),
        "attachment": format!("{:?}", actor.attachment),
        "fall": format!("{:?}", actor.fall),
    })).collect::<Vec<_>>();
    let mut value = serde_json::json!({
        "tick": session.tick().0,
        "map": world.map.displayed,
        "map_slots": world.map.slots.slots().iter().map(|slot| serde_json::json!({
            "map": slot.map, "status": slot.status, "flags": slot.flags,
            "resource": format!("{:?}", slot.resource),
        })).collect::<Vec<_>>(),
        "camera": {
            "frame": format!("{:?}", world.camera_system.frame),
            "display_option": format!("{:?}", world.camera_system.display_option),
            "mode": world.camera_system.system.mode().as_byte(),
            "rail_current": world.camera_system.rail_current,
            "rail_forced": world.camera_system.rail_forced,
            "rail_solve": format!("{:?}", world.camera_system.rail_solve),
            "rail_transition": format!("{:?}", world.camera_system.rail_transition),
        },
        "object_animation": world.map.object_animation.frames.iter().map(|frame| {
            serde_json::json!({"node": frame.node, "name": String::from_utf8_lossy(&frame.name),
                "frame": frame.frame, "written": frame.written_this_run})
        }).collect::<Vec<_>>(),
        "map_animation": format!("{:?}", world.map.animation),
        "field_control": {
            "input_context": format!("{:?}", world.input_context()),
            "talk_window_open": world.talk.runtime.window_open(),
            "talk": format!("{:?}", world.talk.runtime),
            "pending_mode": world.game_mode.pending,
            "application_flags_176": world.application.flags_176,
            "person_rebuild_stage": world.persons.rebuild_stage,
        },
        "map_transition": format!("{:?}", world.map.transition),
        "time_transition": format!("{:?}", world.map.time_transition),
        "field_transition": format!("{:?}", world.field_transition),
        "flags": ([0, 99, 220, 562].map(|flag| (flag, session.interpreter().flags.get(flag)))),
        "scripts": session.interpreter().slots().iter().filter(|slot| slot.live()).map(|slot| {
            serde_json::json!({
                "slot": slot.index, "mode": slot.mode(), "script": slot.script_number,
                "cursor": slot.cursor.0, "status": slot.defaults.status,
                "character": slot.defaults.character, "locals": slot.values.local,
                "triggers": format!("{:?}", slot.triggers),
            })
        }).collect::<Vec<_>>(),
        "actors": actors,
        "obi": format!("{:?}", world.messages.obi),
        "movie": format!("{:?}", world.movie.state()),
        "camp": format!("{:?}", world.game_mode.menu.status_personal),
        "camp_owner": camp_owner(&world.game_mode.menu),
        "camp_mode": {
            "pending": world.game_mode.pending, "stage": world.game_mode.stage,
            "save_environment_live": world.game_mode.save_environment_live,
            "environment": world.game_mode.environment.as_ref().map(|environment| {
                serde_json::json!({"map_halt": environment.map_halt,
                    "display": format!("{:?}", environment.display),
                    "camera_halted": environment.camera_halted,
                    "scripts_halted": environment.scripts_halted})
            }),
        },
        "pad": {"held": world.pad.held, "edge": world.pad.edge,
            "run_input": format!("{:?}", world.run_input)},
        "published_snapshot": session.history().newest_tick().and_then(|tick| {
            session.history().peek(tick).map(|snapshot| serde_json::json!({
                "tick": snapshot.tick.0,
                "generation": snapshot.generation.0,
                "camp": snapshot.camp_menu.as_ref().map(camp_owner),
                "camp_presentation": snapshot.camp_presentation.is_some(),
                "map": snapshot.map.displayed,
                "map_display_visible": snapshot.map.visibility.display(0),
                "map_environment_colour": snapshot.map.environment_colour,
                "background_owner": format!("{:?}", snapshot.map.background_owner),
                "message_window_open": snapshot.message.window_open(),
                "windows": format!("{:?}", snapshot.messages.open_windows),
                "fade": snapshot.fade,
            }))
        }),
        "windows": world.messages.windows.open_ids(),
        "window_input": world.messages.windows.accepting_input(),
        "fade": (0..3).map(|slot| world.fade.get(slot).map(|fade| {
            serde_json::json!({"working": fade.working(), "target": fade.target_color()})
        })).collect::<Vec<_>>(),
        "events": format!("{:?}", world.events()),
    });
    if let Some(rows) = value.get_mut("actors").and_then(Value::as_array_mut) {
        for (actor, row) in world.actors.iter().zip(rows) {
            let named = actor
                .auto_rate
                .named_rates()
                .iter()
                .take(MAX_COLOUR_ROWS)
                .map(|row| {
                    serde_json::json!({"node": row.node,
                    "model_product": row.rates.colour_rate_product(),
                    "transparency_product": row.rates.transparency_product(),
                    "programmable_extra": row.rates.programmable_extra_rate()})
                })
                .collect::<Vec<_>>();
            let rates = serde_json::json!({
                "model_product": actor.auto_rate.colour_rate_product(),
                "transparency_product": actor.auto_rate.transparency_product(),
                "programmable_extra": actor.auto_rate.programmable_extra_rate(),
                "named_count": actor.auto_rate.named_rates().len(), "named": named,
            });
            let colours = actor.animation.colours.as_ref().map(|state| {
                let rows = state
                    .layout
                    .nodes
                    .iter()
                    .enumerate()
                    .filter_map(|(node, source)| {
                        let target = state.renderer_node_binding(node).ok().flatten()?;
                        let colour = state.values.renderers().get(target)?;
                        Some(serde_json::json!({"node": node,
                        "tree_offset": source.object.tree_offset, "tree_node": source.object.node,
                        "name": String::from_utf8_lossy(&source.name).trim_end_matches('\0'),
                        "destination": format!("{:?}", source.destination),
                        "renderer": target, "value": colour.value, "written": colour.written}))
                    })
                    .take(MAX_COLOUR_ROWS)
                    .collect::<Vec<_>>();
                serde_json::json!({"model_node_count": state.layout.nodes.len(), "rows": rows})
            });
            if let Some(object) = row.as_object_mut() {
                object.insert("source_colour_rates".into(), rates);
                object.insert("source_object_colours".into(), serde_json::json!(colours));
            }
        }
    }
    let snapshot = session
        .history()
        .newest_tick()
        .and_then(|tick| session.history().peek(tick));
    if let (Some(snapshot), Some(published)) = (
        snapshot,
        value
            .get_mut("published_snapshot")
            .and_then(Value::as_object_mut),
    ) {
        let materials = snapshot.actors.iter().map(|actor| {
            let node_rates = actor.node_colour_rates.iter().take(MAX_COLOUR_ROWS)
                .map(|row| (row.node, row.value)).collect::<Vec<_>>();
            let visibility = actor.node_visibility.iter().take(MAX_COLOUR_ROWS)
                .map(|row| (row.node, row.value)).collect::<Vec<_>>();
            let textures = actor.texture_modifiers.iter().take(MAX_COLOUR_ROWS)
                .map(|row| format!("{row:?}")).collect::<Vec<_>>();
            let palettes = actor.node_palette_morphs.iter().take(MAX_COLOUR_ROWS)
                .map(|row| format!("{row:?}")).collect::<Vec<_>>();
            serde_json::json!({
                "id": format!("{:?}", actor.id), "number": actor.character,
                "variant": actor.variant, "file": format!("{:?}", actor.file),
                "modelling_selector": actor.modelling_selector,
                "visible": actor.visible, "camera_alpha": actor.camera_alpha,
                "placement": format!("{:?}", actor.placement),
                "data_attached": actor.data_attached,
                "bustup_camera": actor.bustup_camera,
                "model_camera_binding": format!("{:?}", actor.model_camera_binding()),
                "node_scales": format!("{:?}", actor.node_scales),
                "colour_rate": actor.colour_rate, "eye_uv": format!("{:?}", actor.eye_uv),
                "node_colour_rate_count": actor.node_colour_rates.len(), "node_colour_rates": node_rates,
                "node_visibility": visibility,
                "texture_modifier_count": actor.texture_modifiers.len(), "texture_modifiers": textures,
                "node_palette_morph_count": actor.node_palette_morphs.len(), "node_palette_morphs": palettes,
            })
        }).collect::<Vec<_>>();
        let pose_colours = snapshot.poses.iter().map(|pose| {
            let colours = pose.object_colours.as_ref().map(|rows| rows.iter()
                .take(MAX_COLOUR_ROWS).map(|row| serde_json::json!({
                    "tree_offset": row.object.tree_offset, "tree_node": row.object.node,
                    "name": String::from_utf8_lossy(&row.name).trim_end_matches('\0'),
                    "value": row.value,
                })).collect::<Vec<_>>());
            let tracks = pose.tracks.iter().enumerate().filter_map(|(index, track)| {
                let row = &track.pose;
                (row.colour_rate_written || row.rgba.iter().any(Option::is_some)
                    || row.visibility.is_some()).then(|| serde_json::json!({
                        "track": index, "name": String::from_utf8_lossy(track.name()),
                        "colour_rate": row.colour_rate, "colour_rate_written": row.colour_rate_written,
                        "colour_rate_lanes": row.colour_rate_lanes,
                        "rgba": row.rgba, "visibility": row.visibility,
                        "pose": format!("{row:?}"),
                    }))
            }).take(MAX_COLOUR_ROWS).collect::<Vec<_>>();
            serde_json::json!({
                "id": format!("{:?}", pose.actor), "clip": format!("{:?}", pose.clip),
                "frame": pose.frame, "blend": pose.blend, "track_count": pose.tracks.len(),
                "object_colour_count": pose.object_colours.as_ref().map(Vec::len),
                "object_colours": colours, "tracks": tracks,
                "local_transforms": format!("{:?}", pose.tracks.local_transforms()),
            })
        }).collect::<Vec<_>>();
        published.insert("actor_materials".into(), serde_json::json!(materials));
        published.insert("actor_pose_colours".into(), serde_json::json!(pose_colours));
    }
    value
}

#[test]
#[ignore = "requires LYCORIS_RESEARCH_STATE, LYCORIS_RESEARCH_OUT and game source"]
fn real_source_state_diagnostics() -> io::Result<()> {
    let required_path = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .ok_or_else(|| invalid(format!("{name} required")))
    };
    let source = required_path("LYCORIS_GAME_PATH")?;
    let input = required_path("LYCORIS_RESEARCH_STATE")?;
    let output = required_path("LYCORIS_RESEARCH_OUT")?;
    let extra = std::env::var("LYCORIS_RESEARCH_EXTRA")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    let trace_from = std::env::var("LYCORIS_RESEARCH_FROM")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    let transitions_only = std::env::var_os("LYCORIS_RESEARCH_TRANSITIONS_ONLY").is_some();
    let observe = |session: &PlaybackSession| {
        if transitions_only {
            transition_observation(session)
        } else {
            observation(session)
        }
    };
    fs::create_dir_all(&output)?;
    let mut observations =
        std::io::BufWriter::new(File::create(output.join("observations.jsonl"))?);
    let mut commands = std::io::BufWriter::new(File::create(output.join("commands.txt"))?);
    let (mut session, request, target) = open_source_state(&input, &source)?;
    if let Some(seed) = &session.world().session_seed {
        let build = session.world().build;
        let directory = output
            .join("saves")
            .join(if build == lycoris_core::GameBuild::Usa {
                "eng"
            } else {
                "jpn"
            });
        lycoris_engine::normal_save::SaveStore::new(directory).save(
            1,
            build,
            &seed.state,
            22,
            lycoris_engine::normal_save::SaveDecision::ConfirmOverwrite,
        )?;
    }
    let until = std::env::var("LYCORIS_RESEARCH_UNTIL")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(target + extra);
    let checkpoints = std::env::var("LYCORIS_RESEARCH_CHECKPOINTS")
        .unwrap_or_default()
        .split(',')
        .filter_map(|value| value.parse::<u64>().ok())
        .collect::<Vec<_>>();
    let mut trace_len = 0;
    for _ in 0..until {
        if session.tick().0 < target {
            replay_source_step(&mut session, target)?;
        } else {
            let mut pad = Ps2PadState::default();
            pad.sample(true, 0, [128; 4], [0; 12]);
            session.set_pad_state(pad);
            if let Some(frame) = session
                .world()
                .dissolve_frame
                .filter(|frame| frame.capture_pending)
            {
                session.set_dissolve_capture_ready(frame.id);
            }
            // The game's presenter answers a battle-in capture the same way.
            if let Some(frame) = session
                .world()
                .battle
                .presentation
                .battle_in_frame()
                .filter(|frame| frame.capture_pending)
            {
                session.set_battle_capture_ready(frame.id);
            }
            session.run()?;
        }
        let trace = session.interpreter().trace();
        if session.tick().0 >= trace_from {
            serde_json::to_writer(&mut observations, &observe(&session))
                .map_err(io::Error::other)?;
            writeln!(observations)?;
            for row in trace.iter().skip(trace_len) {
                writeln!(commands, "{row:?}")?;
            }
        }
        trace_len = trace.len();
        if checkpoints.contains(&session.tick().0) && !session.world().movie.state().state_4c {
            let media = serde_json::json!({
                "field_mode": true, "boot": "TitleScript", "logo_frames": 121,
                "logo_visible": false, "fade": null, "black": 0.0, "endpoint": null,
                "widescreen": request.widescreen,
                "media": { "movie": null, "dissolve": null, "audio_holds": [] },
            });
            let state = LycoState::capture(&request, session.export_replay_transcript(), media)?;
            LycoState::write(
                &output.join(format!("tick-{}.lycostate", session.tick().0)),
                &state,
            )?;
        }
    }
    eprintln!("SOURCE_STATE final={}", observe(&session));
    Ok(())
}

#[test]
#[ignore = "requires a supplied source state and game data; records a fresh native event"]
fn real_source_event_diagnostics() -> io::Result<()> {
    let path = |key| {
        std::env::var_os(key)
            .map(PathBuf::from)
            .ok_or_else(|| invalid(format!("{key} required")))
    };
    let source = path("LYCORIS_GAME_PATH")?;
    let output = path("LYCORIS_RESEARCH_OUT")?;
    fs::create_dir_all(&output)?;
    let (_, mut request, _) = open_source_state(&path("LYCORIS_RESEARCH_STATE")?, &source)?;
    request.file = std::env::var("LYCORIS_RESEARCH_FILE")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(515);
    request.script = std::env::var("LYCORIS_RESEARCH_SCRIPT")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(6);
    request.mode = 1;
    let seed = request
        .session_seed
        .as_mut()
        .ok_or_else(|| invalid("source seed absent"))?;
    let ready = seed
        .ready_mut()
        .ok_or_else(|| invalid("source seed not ready"))?;
    ready
        .state
        .config
        .set_startup_script(request.file as u16, request.script as u16);
    if let Ok(map) = std::env::var("LYCORIS_RESEARCH_MAP") {
        let map = map.parse::<u16>().map_err(io::Error::other)?;
        ready.entry.active_map = Some(u32::from(map));
        ready.state.config.set_field_map_and_stand(map, 0);
    }
    request.field_entry = Some(ready.provenance.source);
    request.starting_map = None;
    request.preload_trigger_map = true;
    request.ticks = None;
    let (mut session, _) = start_session(&request, || false)?;
    let mut observations = io::BufWriter::new(File::create(output.join("observations.jsonl"))?);
    let mut commands = io::BufWriter::new(File::create(output.join("commands.txt"))?);
    let mut audio = io::BufWriter::new(File::create(output.join("audio.txt"))?);
    let mut trace_len = 0;
    let mut pad = Ps2PadState::default();
    let until = std::env::var("LYCORIS_RESEARCH_UNTIL")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(20_000);
    let sample_every = std::env::var("LYCORIS_RESEARCH_SAMPLE_EVERY")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(1)
        .max(1);
    let stop_at_battle = std::env::var_os("LYCORIS_RESEARCH_STOP_AT_BATTLE").is_some();
    let transitions_only = std::env::var_os("LYCORIS_RESEARCH_TRANSITIONS_ONLY").is_some();
    let observe = |session: &PlaybackSession| {
        if transitions_only {
            transition_observation(session)
        } else {
            observation(session)
        }
    };
    let mut accuracy_seen = std::collections::BTreeSet::new();
    for _ in 0..until {
        let held =
            if session.world().messages.windows.accepting_input() && session.tick().0 % 60 == 30 {
                lycoris_engine::pad::CROSS
            } else {
                0
            };
        pad.sample(true, held, [128; 4], [0; 12]);
        session.set_pad_state(pad);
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
        let outcome = session.run()?;
        for diagnostic in session
            .diagnostics()
            .iter()
            .filter(|row| row.code.starts_with("accuracy"))
        {
            if accuracy_seen.insert(diagnostic.message.clone()) {
                eprintln!(
                    "NATIVE_EVENT accuracy tick={} {diagnostic:?}",
                    session.tick().0
                );
            }
        }
        for request in &outcome.audio.requests {
            writeln!(audio, "tick={} {request:?}", outcome.tick.0)?;
        }
        if session.tick().0 % sample_every == 0 {
            serde_json::to_writer(&mut observations, &observe(&session))
                .map_err(io::Error::other)?;
            writeln!(observations)?;
        }
        let trace = session.interpreter().trace();
        for row in trace.iter().skip(trace_len) {
            writeln!(commands, "{row:?}")?;
        }
        trace_len = trace.len();
        if stop_at_battle
            && session
                .world()
                .battle
                .runtime
                .as_ref()
                .is_some_and(|runtime| {
                    runtime.phase() == lycoris_engine::combat::runtime::BattlePhase::BattleLoop
                })
        {
            serde_json::to_writer(&mut observations, &observe(&session))
                .map_err(io::Error::other)?;
            writeln!(observations)?;
            eprintln!(
                "NATIVE_EVENT battle running at {} map={:?}",
                session.tick().0,
                session.world().map.displayed
            );
            return Ok(());
        }
        if session.world().movie.state().state_4c {
            eprintln!("NATIVE_EVENT movie starts at {}", session.tick().0);
            return Ok(());
        }
        if session.tick().0 % 30 == 0 && std::env::var_os("LYCORIS_RESEARCH_NO_SAVE").is_none() {
            let media = serde_json::json!({
                "field_mode": true, "boot": "TitleScript", "logo_frames": 121,
                "logo_visible": false, "fade": null, "black": 0.0, "endpoint": null,
                "widescreen": request.widescreen,
                "media": { "movie": null, "dissolve": null, "audio_holds": [] },
            });
            let state = LycoState::capture(&request, session.export_replay_transcript(), media)?;
            LycoState::write(&output.join("before-movie.lycostate"), &state)?;
        }
    }
    if std::env::var_os("LYCORIS_RESEARCH_UNTIL").is_some() {
        Ok(())
    } else {
        Err(invalid("native event did not reach a movie"))
    }
}

/// A small per-Run trace for repeated field/battle transitions. The full pose
/// and colour diagnostic is useful for effects, but can write gigabytes here.
fn transition_observation(session: &PlaybackSession) -> Value {
    let world = session.world();
    serde_json::json!({
        "tick": session.tick().0,
        "map": world.map.displayed,
        "map_slots": world.map.slots.slots().iter().map(|slot| serde_json::json!({
            "map": slot.map, "status": slot.status,
            "resource": format!("{:?}", slot.resource),
        })).collect::<Vec<_>>(),
        "camera": {
            "frame": format!("{:?}", world.camera_system.frame),
            "mode": world.camera_system.system.mode().as_byte(),
            "capture_character": world.camera_system.capture_character,
            "capture": format!("{:?}", world.camera_system.system.capture()),
            "moving": world.camera_system.system.moving(),
            "target_rate": format!("{:?}", world.camera_system.system.slot(lycoris_engine::camera_runtime::MoveKind::TargetPosition)),
        },
        "battle_phase": world.battle.runtime.as_ref().map(|runtime| format!("{:?}", runtime.phase())),
        "scripts": session.interpreter().slots().iter().filter(|slot| slot.live() && slot.mode() == 1).map(|slot| {
            serde_json::json!({"slot": slot.index, "script": slot.script_number,
                "cursor": slot.cursor.0, "character": slot.defaults.character,
                "subject": slot.values.local[0]})
        }).collect::<Vec<_>>(),
        "actors": world.actors.iter().filter(|actor| actor.number < 0x1000).map(|actor| {
            serde_json::json!({"number": actor.number, "variant": actor.packed,
                "id": format!("{:?}", actor.id), "data_attached": actor.data_attached,
                "position": actor.placement.position.as_array(),
                "posture": format!("{:?}", actor.placement.posture),
                "attachment": format!("{:?}", actor.attachment),
                "specified_camera": actor.specified_camera})
        }).collect::<Vec<_>>(),
        "snapshot": session.history().newest_tick().and_then(|tick| session.history().peek(tick)).map(|snapshot| {
            serde_json::json!({"tick": snapshot.tick.0, "fade": snapshot.fade,
                "background_owner": format!("{:?}", snapshot.map.background_owner),
                "actors": snapshot.actors.iter().filter(|actor| actor.character < 0x1000).map(|actor| {
                    serde_json::json!({"number": actor.character, "variant": actor.variant,
                        "visible": actor.visible, "data_attached": actor.data_attached,
                        "placement": format!("{:?}", actor.placement),
                        "model_camera_binding": format!("{:?}", actor.model_camera_binding())})
                }).collect::<Vec<_>>()})
        }),
    })
}
