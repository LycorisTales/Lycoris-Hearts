//! Complete authored field entries, CPU picture consumers and production cold replay.
//! Map394 entry is independent camera evidence. The positive-duration SC12 arm/
//! capture/wait members and historical ticks425/675 are not injected or relabeled.
//! Each route retains its unowned Command78 room-manager request in Preview;
//! this fixture does not qualify native room/BGM startup ordering or the full mix.
//! Map754's cold proof ends at6 before the unowned character261/0 getter43 at7.
use super::*;
use crate::{
    lycostate::LycoState,
    map_view::{EnvironmentControls, PreparedMap},
};
use lycoris_core::sha256::Sha256;
use lycoris_engine::{
    camera_runtime::CameraMode,
    game_state::SeedSource,
    interpreter::TraceEntry,
    pad::{InputContext, Ps2PadState},
    session::{ActorPresentation, CameraPresentation, MapPresentation},
    world::{
        EventAssets,
        background_global::{BackgroundGlobalOwner, PreparedRbad, RbadSource},
        camera::SessionCamera,
    },
};
use lycoris_formats::{evd::Script, source};
use lycoris_render::fog::ChannelValue;
use lycoris_session_assets::SourceAssets;
use serde_json::{Value, json};

#[derive(Clone, Copy)]
struct Route {
    map: u32,
    script_len: usize,
    script_hash: &'static str,
    rbad_hash: Option<&'static str>,
    rbad_len: u32,
    flags_30: u32,
    background_pair: Option<(usize, usize, u32)>,
    room_forms: &'static [(usize, u8)],
}

const MAP754: Route = Route {
    map: 754,
    script_len: 3432,
    script_hash: "7fecd48c90cc92febe48b76523a8ef1edf0e7aa4c93e833928e90e379f78c4f3",
    rbad_hash: Some("e3c142933b8071354b9066d8bb72aee7a8ec4fefd6950afb99283acc5b9369b4"),
    rbad_len: 168,
    flags_30: 0,
    background_pair: Some((448, 460, 503)),
    room_forms: &[(472, 2), (3404, 0)],
};
const MAP163: Route = Route {
    map: 163,
    script_len: 816,
    script_hash: "e1e84db033b003a98880b98d20cecb00bf397bf24d34cfabd53c52f0c95518c6",
    rbad_hash: Some("d02c023af762f18b51c3ad6529f8eee1827dcbefaede5f3577214cfbee9689ed"),
    rbad_len: 208,
    flags_30: 0,
    background_pair: Some((304, 316, 388)),
    room_forms: &[(328, 2)],
};
const MAP394: Route = Route {
    map: 394,
    script_len: 1028,
    script_hash: "10f5ad604743f4e692785c6142379fbdb282aad302139a377c4317d591feb149",
    rbad_hash: Some("5c06185a31f9724cb0f23dcf917f4b6d7da3c65cfa493e405020f6d54f1260fa"),
    rbad_len: 1808,
    flags_30: 8,
    background_pair: None,
    room_forms: &[(240, 0), (1000, 0)],
};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn request(route: Route) -> io::Result<(PlayRequest, RbadSource, Value)> {
    let game_path = std::env::var_os("LYCORIS_USA_ISO")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("original USA source required"))?;
    let (mut assets, build, _) = SourceAssets::open(&game_path)?;
    assert_eq!(build, GameBuild::Usa);
    assets.prepare_map_for_script(route.map, || false)?;
    let payload = assets
        .map_script(route.map, 0)?
        .ok_or_else(|| io::Error::other(format!("map{}/script0 is missing", route.map)))?;
    assert_eq!(payload.len(), route.script_len);
    assert_eq!(Sha256::digest_hex(&payload), route.script_hash);
    let script = Script::parse(&payload, 1 << 20, 65_536)?;
    if let Some((phase, fallback, value)) = route.background_pair {
        let phase = script.instruction(phase)?;
        let fallback = script.instruction(fallback)?;
        assert_eq!(phase.header, 0x8000_024c);
        assert_eq!(phase.operands, &[4, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(fallback.header, 0x8000_024c);
        let bytes: Vec<_> = [8u32, value]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        assert_eq!(fallback.operands, bytes.as_slice());
    } else {
        let load = script.instruction(44)?;
        assert_eq!(load.header, 0x8000_0106);
        assert_eq!(load.operands, &[248, 2, 0, 0]); // actual event760 load
    }
    for &(offset, argument) in route.room_forms {
        let room = script.instruction(offset)?;
        assert_eq!(room.header, 0x8000_0078 | (u32::from(argument) << 16));
        assert!(room.operands.is_empty());
    }
    let getter_horizon = if route.map == 754 {
        let operands: Vec<_> = [0x210u32, 0x3e9, 0x2b00_0105]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        let offsets: Vec<_> = (12..payload.len())
            .step_by(4)
            .filter(|&offset| {
                script.instruction(offset).is_ok_and(|command| {
                    command.opcode() == 0x14 && command.operands == operands.as_slice()
                })
            })
            .collect();
        assert_eq!(
            offsets.len(),
            1,
            "the exact source getter43 assignment must have a unique authored location"
        );
        let command = script.instruction(offsets[0])?;
        Some(
            json!({"offset": command.offset, "header": format!("0x{:08x}", command.header),
            "argument": command.argument(),
            "operands": [0x210u32, 0x3e9, 0x2b00_0105], "character": 261, "variant": 0,
            "parameter": 43, "destination_local": 1001, "first_unqualified_tick": 7,
            "last_qualified_tick": 6, "native_result_and_downstream_consumers_qualified": false}),
        )
    } else {
        None
    };
    let rbad = match assets.prepared_background_rbad(route.map)? {
        Some(PreparedRbad::Present(value)) => (*value).clone(),
        _ => {
            return Err(io::Error::other(
                "actual entry has no qualified raw RBAD owner",
            ));
        }
    };
    assert_eq!(rbad.flags_30, route.flags_30);
    if let Some(hash) = route.rbad_hash {
        assert_eq!(hex(&rbad.sha256), hash);
        assert_eq!(rbad.byte_len, route.rbad_len);
        assert_eq!(rbad.initial_scratch, 0);
    }
    let rails = assets.camera_rail_table(Some(route.map))?;
    if route.map == 394 {
        assert!(rails.as_ref().is_some_and(|table| table.armable()));
    }
    let seed =
        crate::game::verification_field_seed(&mut assets, SeedSource::FreshR1, route.map, 1)?;
    let ready = seed
        .ready()
        .ok_or_else(|| io::Error::other("executed field seed is not ready"))?;
    assert_eq!(ready.entry.active_map, Some(route.map));
    assert!(ready.state.config.startup_script().is_none());
    let provenance = json!({"entry": "executed FreshR1 placed at actual authored stand1; complete map initializer",
        "map": route.map, "script0_bytes": payload.len(), "script0_sha256": route.script_hash,
        "hero_position_bits": ready.entry.hero_position, "hero_posture_bits": ready.entry.hero_posture,
        "rbad": {"sha256": hex(&rbad.sha256), "bytes": rbad.byte_len,
            "initial_scratch": rbad.initial_scratch, "flags_30": rbad.flags_30},
        "rail_cameras": rails.as_ref().map(|table| table.cameras.len()),
        "accuracy_preview": true, "historical_story_continuation": false,
        "historical_sc12_callers_425_675_qualified": false,
        "positive_duration_sc12_segments_injected": false,
        "native_room_bgm_startup_order_qualified": false,
        "full_native_map_or_mix_qualified": false,
        "getter43_horizon": getter_horizon,
        "room_forms": route.room_forms.iter().map(|&(offset, argument)| json!({"offset": offset,
            "header": format!("0x{:08x}", 0x8000_0078 | (u32::from(argument) << 16)),
            "argument": argument, "operands": [], "raw_hex": hex(&(0x8000_0078 | (u32::from(argument) << 16)).to_le_bytes()),
            "reachability": "authored form; only actual execution trace proves it was reached"})).collect::<Vec<_>>(),
        "room_bgm_timing_limitation": "Command78 room request, SetRoom/Main task9 and shared task+110 are omitted; argument0 is not proven already-current"});
    let request = PlayRequest {
        game_path,
        file: route.map,
        script: 0,
        mode: 3,
        seed: 806_704,
        fast_seed: Some(17),
        current_character: 1,
        widescreen: false,
        world_clock_start_ticks: DEFAULT_WORLD_CLOCK_TICKS,
        ticks: None,
        witness: None,
        fast_forward: None,
        capture_hold: None,
        window_capture_holds: Vec::new(),
        window_capture_fast_forward_lead: None,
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
        preload_trigger_map: false,
        starting_map: Some(route.map),
        dialogue_mode: Default::default(),
        accuracy_preview: true,
    };
    Ok((request, rbad, provenance))
}

fn strict_room_refusal(request: &PlayRequest, route: Route) -> io::Result<Value> {
    let mut strict_request = request.clone();
    strict_request.accuracy_preview = false;
    let (mut strict, _) = start_session(&strict_request, || false)?;
    for _ in 0..3 {
        match strict.run() {
            Ok(outcome) => assert!(
                outcome.tick.0 < 3,
                "Strict unexpectedly admitted the unowned source room request"
            ),
            Err(error) => {
                let fault = error
                    .get_ref()
                    .and_then(|inner| {
                        inner.downcast_ref::<lycoris_engine::accuracy::UnsupportedBehavior>()
                    })
                    .ok_or_else(|| {
                        io::Error::other(format!(
                            "entry refused before its expected room IN01: {error}"
                        ))
                    })?;
                assert_eq!(fault.finding, "IN01");
                assert_eq!(fault.tick, 3);
                assert_eq!(fault.opcode, Some(0x78));
                assert_eq!(fault.offset, Some(route.room_forms[0].0));
                assert_eq!(fault.slot, Some(0));
                assert_eq!(fault.script, Some(0));
                assert_eq!(
                    fault.form,
                    "opcode 0x78 positional/stack admission has no native owner"
                );
                return Ok(
                    json!({"finding": fault.finding, "tick": fault.tick, "opcode": fault.opcode,
                    "offset": fault.offset, "slot": fault.slot, "script": fault.script,
                    "production_reason": fault.form, "actual_source_form": "room/reverb request; not a stack operation",
                    "argument": route.room_forms[0].1, "possible_shared_bgm_task_dependency": true}),
                );
            }
        }
    }
    Err(io::Error::other(
        "Strict did not retain the exact source room request refusal",
    ))
}

fn channel(value: &ChannelValue) -> Value {
    match value {
        ChannelValue::Absent => json!({"kind": "absent"}),
        ChannelValue::Scalar(value) => json!({"scalar_bits": value.to_bits()}),
        ChannelValue::Vector(value) => json!({"vector_bits": value.map(f32::to_bits)}),
        ChannelValue::Refused(reason) => json!({"refused": reason}),
        ChannelValue::Unexpected(reason) => json!({"unexpected": reason}),
    }
}

fn consumers(prepared: &PreparedMap, map: &MapPresentation) -> io::Result<Value> {
    let phases = map
        .environment_phases
        .ok_or_else(|| io::Error::other("published map has no phase owner"))?;
    let ambient = prepared.live_ambient_at_frame(f64::from(map.day_frame()), phases.ambient)?;
    let lights = prepared.live_light_rates_with_objects_at_frame(
        phases.background,
        map.animation_frame(),
        &map.object_animation.frames,
    )?;
    let mut fog = prepared.live_fog_at_frames(phases.fog_distance, phases.fog_colour_controls)?;
    if let Some(fog) = fog.as_mut() {
        fog.apply_event_colour(
            map.environment_colour,
            map.environment_colour_animation_active,
        );
    }
    let pose = prepared.map_pose_with_objects_at_frame(
        phases.background,
        map.animation_frame(),
        &map.object_animation.frames,
    )?;
    let ambient = ambient.map(|ambient| {
        assert!(ambient.source.engine_derived(), "actual source ambient was substituted or refused");
        json!({"manager_bits": ambient.manager_310.map(f32::to_bits),
            "seed_bits": ambient.seed_310.map(f32::to_bits), "source": ambient.source.name(),
            "day_frame_bits": ambient.day_frame.to_bits(), "day_second_bits": ambient.day_second.to_bits(),
            "band": format!("{:?}", ambient.band), "writer": format!("{:?}", ambient.writer),
            "channel": ambient.channel.map(|value| json!({"frame_bits": value.frame.to_bits(),
                "colour_bits": value.colour.map(|v| v.map(f32::to_bits)),
                "lane_bits": value.lanes.map(|v| v.map(f32::to_bits)), "refusals": format!("{:?}", value.refusals)}))})
    });
    let fog = fog.map(|fog| {
        let camera = fog.camera;
        json!({"colour": camera.colour_540, "enabled": camera.enabled_544,
            "camera_bits": ([camera.coefficient_a_548, camera.coefficient_b_54c,
                camera.far_rate_550, camera.near_rate_554, camera.far_558, camera.near_55c,
                camera.max_560, camera.min_564].map(f32::to_bits)),
            "distance_frame_bits": fog.channels.frame.to_bits(),
            "colour_control_frame_bits": fog.channels.colour_control_frame.map(f32::to_bits),
            "colour_channel": channel(&fog.channels.colour), "near_channel": channel(&fog.channels.near_rate),
            "far_channel": channel(&fog.channels.far_rate), "source": format!("{:?}", fog.source),
            "record": format!("{:?}", fog.record), "notes": fog.notes,
            "environment_colour": fog.environment_colour, "environment_source": format!("{:?}", fog.environment_source)})
    });
    let pose = pose.map(|pose| {
        let mut sha = Sha256::new();
        for matrix in &pose.matrices {
            sha.update(&[u8::from(matrix.is_some())]);
            if let Some(matrix) = matrix {
                for value in matrix.base.iter().chain(&matrix.world).flatten() {
                    sha.update(&value.to_bits().to_le_bytes());
                }
            }
        }
        json!({"pose_digest": lycoris_render::map_pose::pose_digest(&pose.pose),
            "matrices_sha256": sha.finish_hex(), "nodes": pose.matrices.len(),
            "trees": pose.trees, "tree_index": pose.tree_index, "frame_bits": pose.day_frame.to_bits(),
            "map_frame_bits": pose.map_animation_frame.map(f32::to_bits)})
    });
    Ok(json!({"ambient": ambient, "fog": fog, "pose": pose,
        "lights": {"frame_bits": lights.day_frame.to_bits(), "map_frame_bits": lights.map_animation_frame.map(f32::to_bits),
            "rows": lights.lights.iter().map(|light| json!({"name": light.name, "clock": format!("{:?}", light.clock),
                "frame_bits": light.frame.to_bits(), "intensity_bits": light.intensity.map(f32::to_bits),
                "colour_bits": light.colour.map(|v| v.map(f32::to_bits)),
                "lane_bits": light.colour_lanes.map(|v| v.map(f32::to_bits)), "refusals": light.refusals})).collect::<Vec<_>>()}}))
}

#[derive(Clone, Debug, PartialEq)]
struct Boundary {
    tick: u64,
    digest: String,
    world_digest: String,
    map: MapPresentation,
    owners: Vec<BackgroundGlobalOwner>,
    phase_bits: Option<[u32; 5]>,
    fallback: u16,
    camera: CameraPresentation,
    camera_owner: SessionCamera,
    hero: Option<ActorPresentation>,
    input: InputContext,
    commands: Vec<TraceEntry>,
    consumers: Option<Value>,
    limitations: Value,
    unresolved_audio: u64,
}

fn boundary(session: &mut PlaybackSession, prepared: &PreparedMap) -> io::Result<Boundary> {
    let lease = session
        .latest()
        .ok_or_else(|| io::Error::other("ordinary Run published no source picture"))?;
    let snapshot = lease.snapshot();
    let world = session.world();
    assert_eq!(snapshot.tick, session.tick());
    assert_eq!(
        snapshot.map.background_owner,
        world
            .map
            .primary_background_owner()?
            .map(|owner| owner.resource)
    );
    assert_eq!(
        snapshot.map.environment_phases,
        world.map.environment_phases()?
    );
    assert_eq!(
        snapshot.camera.rail_busy,
        world.camera_system.system.rail_busy()
    );
    let valid_map = snapshot.map.displayed == Some(prepared.map)
        && snapshot
            .map
            .background_owner
            .is_some_and(|owner| owner.map == prepared.map);
    let phase_bits = snapshot.map.environment_phases.map(|phases| {
        [
            phases.background,
            phases.ambient,
            phases.flare_glare,
            phases.fog_distance,
            phases
                .fog_colour_controls
                .unwrap_or(f32::from_bits(0x7fc0_0000)),
        ]
        .map(f32::to_bits)
    });
    let limitations = session
        .diagnostics()
        .iter()
        .filter(|row| {
            row.code == "accuracy.preview.fallback"
                || row.code.starts_with("script.command.")
                || row.code == "session.audio.positional"
        })
        .collect::<Vec<_>>();
    Ok(Boundary {
        tick: session.tick().0,
        digest: session.last_digest().to_owned(),
        world_digest: world.seeded_digest("playtest_visual_source_v1".into()),
        map: snapshot.map.clone(),
        owners: world.map.background_globals.values().cloned().collect(),
        phase_bits,
        fallback: world.application.battle_fallback_map,
        camera: snapshot.camera,
        camera_owner: world.camera_system.clone(),
        hero: snapshot
            .actors
            .iter()
            .find(|actor| actor.character == 1 && actor.variant == 0)
            .cloned(),
        input: world.input_context(),
        commands: session
            .interpreter()
            .trace()
            .iter()
            .filter(|row| matches!(row.opcode, 0x14 | 0x4c | 0x51 | 0x55 | 0x03 | 0x78))
            .cloned()
            .collect(),
        consumers: valid_map
            .then(|| consumers(prepared, &snapshot.map))
            .transpose()?,
        limitations: serde_json::to_value(limitations)?,
        unresolved_audio: world.audio.unresolved_commands,
    })
}

fn report(row: &Boundary) -> Value {
    json!({"tick": row.tick, "digest": row.digest, "world_digest": row.world_digest,
        "map": row.map.displayed, "owner": row.map.background_owner.map(|owner|
            json!({"map": owner.map, "serial": owner.serial, "disk": owner.disk.map(|disk| disk.0)})),
        "phase_bits": row.phase_bits, "fallback": row.fallback,
        "owners": row.owners.iter().map(|owner| json!({"map": owner.resource.map,
            "serial": owner.resource.serial, "phase_offset_bits": owner.phase_offset.to_bits(),
            "rbad": owner.rbad.as_ref().map(|raw| json!({"sha256": hex(&raw.source.sha256),
                "bytes": raw.source.byte_len, "initial_scratch": raw.source.initial_scratch,
                "scratch": raw.scratch, "flags_30": raw.source.flags_30}))})).collect::<Vec<_>>(),
        "camera": {"mode": row.camera_owner.system.mode().as_byte(),
            "position_bits": row.camera.position.bits(), "target_bits": row.camera.target.bits(),
            "fov_bits": row.camera.fov.to_bits(), "busy": row.camera.rail_busy,
            "waiting": row.camera_owner.system.is_movement_waiting(), "suspended": row.camera_owner.system.is_suspended(),
            "current": row.camera_owner.rail_current, "frame_bits": row.camera_owner.rail_frame.to_bits(),
            "duration_bits": row.camera_owner.rail_duration.to_bits(),
            "switch_bits": row.camera_owner.rail_switch_duration.to_bits(),
            "transition": row.camera_owner.rail_transition.map(|transition|
                json!({"elapsed_bits": transition.elapsed().to_bits(), "duration_bits": transition.duration().to_bits()})),
            "published_frame": row.camera_owner.frame.map(|frame| format!("{frame:?}"))},
        "hero_position_bits": row.hero.as_ref().map(|hero| hero.placement.position.bits()),
        "input": format!("{:?}", row.input), "consumers": row.consumers, "limitations": row.limitations,
        "unresolved_audio_commands": row.unresolved_audio,
        "commands": row.commands.iter().map(|command| json!({"tick": command.tick, "mode": command.mode,
            "slot": command.slot, "script": command.script, "offset": command.offset, "opcode": command.opcode,
            "argument": command.argument, "operands": command.operands, "result": command.result})).collect::<Vec<_>>()})
}

fn assess_preview_omissions(row: &Boundary, route: Route) -> io::Result<()> {
    let expected_room = |command: &TraceEntry| {
        command.mode == 3
            && command.slot == 0
            && command.script == 0
            && command.opcode == 0x78
            && command.operand_count == 0
            && command.operands.is_empty()
            && route
                .room_forms
                .contains(&(command.offset, command.argument))
    };
    let unassessed_room: Vec<_> = row
        .commands
        .iter()
        .filter(|command| command.opcode == 0x78 && !expected_room(command))
        .collect();
    let diagnostics = row
        .limitations
        .as_array()
        .ok_or_else(|| io::Error::other("missing limitation list"))?;
    let unassessed_diagnostics: Vec<_> = diagnostics
        .iter()
        .filter(|diagnostic| {
            if diagnostic["opcode"].as_u64() != Some(0x78) {
                return true;
            }
            match diagnostic["code"].as_str() {
                Some("session.audio.positional") => false,
                Some("script.command.unimplemented") => {
                    !route.room_forms.iter().any(|&(offset, _)| {
                        diagnostic["message"].as_str().is_some_and(|message| {
                            message.contains(&format!("at byte {offset:#x}:"))
                        })
                    })
                }
                _ => true,
            }
        })
        .collect();
    if !unassessed_room.is_empty() || !unassessed_diagnostics.is_empty() {
        return Err(io::Error::other(format!(
            "map{} tick{} has additional Preview omissions requiring separate assessment: source78={unassessed_room:?}, diagnostics={unassessed_diagnostics:?}",
            route.map, row.tick
        )));
    }
    if row.tick >= 3 {
        assert!(row.commands.iter().any(|command| expected_room(command)
            && command.tick == 3
            && command.offset == route.room_forms[0].0));
        assert!(
            row.unresolved_audio > 0,
            "the omitted room request must remain in retained audio state"
        );
        assert!(diagnostics.iter().any(|diagnostic| diagnostic["code"]
            == "session.audio.positional"
            && diagnostic["opcode"].as_u64() == Some(0x78)));
        assert!(diagnostics.iter().any(|diagnostic| diagnostic["code"]
            == "script.command.unimplemented"
            && diagnostic["opcode"].as_u64() == Some(0x78)));
    }
    Ok(())
}

fn qualifies(row: &Boundary, route: Route, source: &RbadSource) -> bool {
    let Some(primary) = row
        .map
        .background_owner
        .filter(|owner| owner.map == route.map)
    else {
        return false;
    };
    let Some(owner) = row.owners.iter().find(|owner| owner.resource == primary) else {
        return false;
    };
    if !owner
        .rbad
        .as_ref()
        .is_some_and(|raw| raw.source.as_ref() == source)
        || row.phase_bits.is_none()
        || row.consumers.is_none()
    {
        return false;
    }
    if let Some((phase, fallback, value)) = route.background_pair {
        owner.phase_offset.to_bits() == 0
            && row.fallback == value as u16
            && owner
                .rbad
                .as_ref()
                .is_some_and(|raw| raw.scratch == source.initial_scratch)
            && [(phase, vec![4, 0]), (fallback, vec![8, value])]
                .iter()
                .all(|(offset, operands)| {
                    row.commands.iter().any(|command| {
                        command.mode == 3
                            && command.script == 0
                            && command.offset == *offset
                            && command.opcode == 0x4c
                            && command.operands == *operands
                            && command.result == 0
                    })
                })
    } else {
        row.camera_owner.system.mode() == CameraMode::Rail
            && row.camera_owner.rail_current.is_some()
            && row.camera_owner.rail_solve.is_some()
            && row.camera_owner.frame.is_some()
            && !row.camera_owner.rail_table_unresolved
            && !row.camera_owner.rail_player_unresolved
            && !row.camera_owner.rail_sample_refused
    }
}

fn complete_capture(session: &mut PlaybackSession) {
    if let Some(frame) = session
        .world()
        .dissolve_frame
        .filter(|frame| frame.capture_pending)
    {
        session.set_dissolve_capture_ready(frame.id);
    }
}

fn getter43_horizon(
    session: &mut PlaybackSession,
    prepared: &PreparedMap,
    provenance: &Value,
) -> io::Result<Value> {
    assert_eq!(session.tick().0, 6);
    let mut pad = Ps2PadState::default();
    pad.sample(true, 0, [128; 4], [0; 12]);
    session.set_pad_state(pad);
    complete_capture(session);
    let outcome = session.run()?;
    assert_eq!(outcome.tick.0, 7);
    let row = boundary(session, prepared)?;
    let offset = provenance["getter43_horizon"]["offset"]
        .as_u64()
        .ok_or_else(|| io::Error::other("missing qualified getter43 source location"))?
        as usize;
    let argument = provenance["getter43_horizon"]["argument"]
        .as_u64()
        .ok_or_else(|| io::Error::other("missing qualified getter43 source argument"))?
        as u8;
    assert!(row.commands.iter().any(|command| command.tick == 7
        && command.mode == 3
        && command.slot == 0
        && command.script == 0
        && command.offset == offset
        && command.opcode == 0x14
        && command.argument == argument
        && command.operand_count == 3
        && command.operands == [0x210, 0x3e9, 0x2b00_0105]
        && command.result == 0));
    let message = "value operation source operand kind 2 (no owner in this port): chara para code043 (pfnParamTbl entry 43, 12-byte ptmf) get for character 261 variant 0. control 0x00000210, destination word 0x000003e9, source word 0x2b000105; the read yielded zero and the store was skipped";
    let is_getter = |diagnostic: &&Value| {
        diagnostic["code"] == "script.command.submode_unimplemented"
            && diagnostic["event"] == 754
            && diagnostic["script"] == 0
            && diagnostic["tick"] == 7
            && diagnostic["opcode"] == 0x14
            && diagnostic["message"] == message
    };
    let diagnostics = row
        .limitations
        .as_array()
        .ok_or_else(|| io::Error::other("missing horizon diagnostics"))?;
    assert_eq!(
        diagnostics.iter().filter(is_getter).count(),
        1,
        "retain the exact unowned read/store-skipped diagnostic at the first excluded Run"
    );
    let rejection = assess_preview_omissions(&row, MAP754)
        .expect_err("getter43 must remain outside the qualified proof");
    // Verify that this fence has no additional unassessed omission. This row
    // remains excluded from every numeric/digest cold acceptance comparison.
    let mut room_only = row.clone();
    room_only.limitations = Value::Array(
        diagnostics
            .iter()
            .filter(|diagnostic| !is_getter(diagnostic))
            .cloned()
            .collect(),
    );
    assess_preview_omissions(&room_only, MAP754)?;
    Ok(
        json!({"source": provenance, "last_qualified_tick": 6, "first_unqualified_tick": 7,
        "fixture_audit_rejection": rejection.to_string(), "unqualified_boundary": report(&row),
        "all_diagnostics": session.diagnostics(), "getter_read_zero_store_skipped": true,
        "native_getter_result_qualified": false, "after_tick6_visual_future_qualified": false}),
    )
}

fn run_route(route: Route) -> io::Result<()> {
    let output = std::env::var_os("LYCORIS_APP_TEST_OUTPUT")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_APP_TEST_OUTPUT is required"))?
        .join(format!("playtest-visual-{}", std::process::id()))
        .join(format!("map{}", route.map));
    std::fs::create_dir_all(&output)?;
    let (request, rbad, provenance) = request(route)?;
    let strict_refusal = strict_room_refusal(&request, route)?;
    std::fs::write(
        output.join("strict-command78-refusal.json"),
        serde_json::to_vec_pretty(&strict_refusal)?,
    )?;
    let asset_source = source::open_source(&request.game_path, source::DEFAULT_READ_LIMIT)?;
    let prepared = crate::map_view::prepare_map(
        asset_source.as_ref(),
        route.map,
        &EnvironmentControls::default(),
        source::DEFAULT_READ_LIMIT as usize,
    )?
    .ok_or_else(|| io::Error::other("actual CPU map scene is absent"))?;
    assert!(
        prepared.blocked.is_none(),
        "actual map picture preparation refused: {:?}",
        prepared.blocked
    );
    let (mut live, facts) = start_session(&request, || false)?;
    assert_eq!(facts.build, GameBuild::Usa);
    let mut boundaries = Vec::new();
    let mut pads = Vec::new();
    let mut states = Vec::new();
    let mut first = None;
    let mut motion_start: Option<u64> = None;
    let mut pad = Ps2PadState::default();
    for tick in 1..=256u64 {
        // The complete map394 entry holds field control after its first rail
        // picture. Start motion only after an accepted Overworld boundary.
        // No authored command/cursor, world flag or saved history is injected.
        if route.map == 394
            && motion_start.is_none()
            && first.is_some()
            && boundaries
                .last()
                .is_some_and(|row: &Boundary| row.input == InputContext::Overworld)
        {
            motion_start = Some(tick);
        }
        let sticks = if route.map == 394 {
            match motion_start.map(|start| tick - start) {
                Some(0..=15) => [208, 128, 128, 128],
                Some(24..=39) => [48, 128, 128, 128],
                _ => [128; 4],
            }
        } else {
            match first.map(|first| tick - first) {
                Some(8..=15) => [208, 128, 128, 128],
                Some(20..=27) => [48, 128, 128, 128],
                _ => [128; 4],
            }
        };
        pad.sample(true, 0, sticks, [0; 12]);
        live.set_pad_state(pad);
        complete_capture(&mut live);
        let outcome = match live.run() {
            Ok(outcome) => outcome,
            Err(error) => {
                std::fs::write(
                    output.join("source-refusal.json"),
                    serde_json::to_vec_pretty(&json!({
                    "source": provenance, "attempted_tick": tick, "error": error.to_string(),
                    "diagnostics": live.diagnostics(), "boundaries": boundaries.iter().map(report).collect::<Vec<_>>()}))?,
                )?;
                return Err(error);
            }
        };
        assert_eq!(outcome.tick.0, tick);
        let row = boundary(&mut live, &prepared)?;
        assert_eq!(row.digest, outcome.digest);
        if let Err(error) = assess_preview_omissions(&row, route) {
            std::fs::write(
                output.join("unassessed-preview-omissions.json"),
                serde_json::to_vec_pretty(&json!({
                "source": provenance, "strict_refusal": strict_refusal, "error": error.to_string(),
                "unassessed_boundary": report(&row), "diagnostics": live.diagnostics(),
                "previous_boundaries": boundaries.iter().map(report).collect::<Vec<_>>()}))?,
            )?;
            return Err(error);
        }
        pads.push(pad);
        if first.is_none() && qualifies(&row, route, &rbad) {
            first = Some(tick);
        }
        let following_capture = if route.map == 394 {
            motion_start.map(|start| start + 8)
        } else if route.map == 754 {
            first.map(|first| first + 2)
        } else {
            first.map(|first| first + 32)
        };
        let capture = first == Some(tick) || following_capture == Some(tick);
        if capture {
            let transcript = live.export_replay_transcript_checked()?;
            assert_eq!(transcript.target_tick, row.tick);
            assert_eq!(transcript.target_digest, row.digest);
            let path = output.join(format!("owner-tick{tick}.lycostate"));
            let state = LycoState::capture(
                &request,
                transcript,
                json!({"source": provenance,
                "strict_command78_refusal": strict_refusal,
                "all_diagnostics": live.diagnostics(),
                "ordinary_motion_start_tick": motion_start,
                "boundary": report(&row), "consumer_scope": "actual CPU picture inputs; no GPU/pixel history",
                "authored_nonzero_background_offset_qualified": false}),
            )?;
            LycoState::write(&path, &state)?;
            live.resume_bgm_after_export()?;
            states.push(path);
        }
        boundaries.push(row);
        let finish = if route.map == 394 {
            motion_start.map(|start| start + 64)
        } else if route.map == 754 {
            Some(6)
        } else {
            first.map(|first| first + 64)
        };
        if finish.is_some_and(|finish| tick >= finish) {
            break;
        }
    }
    let horizon = if route.map == 754 {
        assert_eq!(
            first,
            Some(3),
            "actual4C source owner must be qualified before the getter horizon"
        );
        assert_eq!(boundaries.last().map(|row| row.tick), Some(6));
        let horizon = getter43_horizon(&mut live, &prepared, &provenance)?;
        std::fs::write(
            output.join("acceptance-horizon.json"),
            serde_json::to_vec_pretty(&horizon)?,
        )?;
        Some(horizon)
    } else {
        None
    };
    std::fs::write(
        output.join("source-boundaries.json"),
        serde_json::to_vec_pretty(&json!({
        "source": provenance, "strict_command78_refusal": strict_refusal,
        "all_diagnostics": live.diagnostics(),
        "boundaries": boundaries.iter().map(report).collect::<Vec<_>>(),
        "portable_states": states, "ordinary_motion_start_tick": motion_start,
        "acceptance_horizon": horizon,
        "cpu_consumers_only": true}))?,
    )?;
    let first = first.ok_or_else(|| {
        io::Error::other(format!(
            "full map{} entry never published its qualified owner; see source-boundaries.json",
            route.map
        ))
    })?;
    assert_eq!(
        states.len(),
        2,
        "capture both original and following accepted source cuts"
    );
    let active = &boundaries[first as usize - 1..];
    assert!(
        active
            .iter()
            .all(|row| row.map.displayed == Some(route.map) && row.consumers.is_some())
    );
    if route.map == 754 {
        assert!(
            active
                .iter()
                .all(|row| row.input == InputContext::DialogueEvents
                    && row.phase_bits == active[0].phase_bits),
            "the bounded initializer prefix retains its actual held clock/phase inputs"
        );
    } else {
        assert!(
            active
                .windows(2)
                .any(|rows| rows[0].phase_bits != rows[1].phase_bits),
            "following clock must drive the actual phase inputs"
        );
    }
    assert!(
        active.iter().all(|row| row
            .consumers
            .as_ref()
            .is_some_and(|value| !value["ambient"].is_null() && !value["pose"].is_null())),
        "sample actual ambient and composed node outputs"
    );
    if route.map == 394 {
        let start = motion_start
            .ok_or_else(|| io::Error::other("map394 never reopened ordinary field control"))?;
        assert_eq!(
            boundaries[start as usize - 2].input,
            InputContext::Overworld,
            "the source entry must admit field control before the first ordinary analog pulse"
        );
        assert!(
            active.windows(2).any(|rows| rows[0]
                .hero
                .as_ref()
                .map(|hero| hero.placement.position.bits())
                != rows[1]
                    .hero
                    .as_ref()
                    .map(|hero| hero.placement.position.bits())),
            "ordinary field pads must move the source hero"
        );
        assert!(
            active
                .windows(2)
                .any(|rows| rows[0].camera_owner.frame != rows[1].camera_owner.frame),
            "the production camera must publish a changed following frame"
        );
    }
    assert!(
        boundaries
            .iter()
            .any(|row| row
                .limitations
                .as_array()
                .is_some_and(|rows| rows
                    .iter()
                    .any(|value| value["code"] == "session.audio.positional"
                        && value["opcode"] == 120)))
    );
    // Release original mutable source/camera/scene owners before the cold launch.
    drop(live);
    drop(prepared);
    drop(asset_source);
    let mut receipts = Vec::new();
    for path in states {
        let state = LycoState::read(&path)?;
        let (restored_request, build) = state.restore_request(Some(&request.game_path))?;
        assert_eq!(build, GameBuild::Usa);
        assert_eq!(restored_request.starting_map, Some(route.map));
        assert_eq!(restored_request.field_entry, Some(SeedSource::FreshR1));
        assert_eq!(restored_request.accuracy_preview, request.accuracy_preview);
        assert!(restored_request.accuracy_preview);
        let cold_source =
            source::open_source(&restored_request.game_path, source::DEFAULT_READ_LIMIT)?;
        let cold_scene = crate::map_view::prepare_map(
            cold_source.as_ref(),
            route.map,
            &EnvironmentControls::default(),
            source::DEFAULT_READ_LIMIT as usize,
        )?
        .ok_or_else(|| io::Error::other("cold source CPU scene is absent"))?;
        let (mut cold, _) = start_session(&restored_request, || false)?;
        cold.install_replay_transcript(state.transcript()?)?;
        for expected in &boundaries[..state.saved_tick() as usize] {
            let outcome = cold.replay_transcript_step()?;
            assert_eq!(
                outcome.digest, expected.digest,
                "map{} cold prefix tick{}",
                route.map, expected.tick
            );
            let actual = boundary(&mut cold, &cold_scene)?;
            assess_preview_omissions(&actual, route)?;
            assert_eq!(
                actual, *expected,
                "map{} cold published owner/consumer prefix tick{}",
                route.map, expected.tick
            );
        }
        assert_eq!(cold.last_digest(), state.saved_digest());
        assert!(cold.replay_transcript_target().is_none());
        for expected in &boundaries[state.saved_tick() as usize..] {
            complete_capture(&mut cold);
            cold.set_pad_state(pads[expected.tick as usize - 1]);
            let outcome = cold.run()?;
            assert_eq!(
                outcome.digest, expected.digest,
                "map{} cold future tick{}",
                route.map, expected.tick
            );
            let actual = boundary(&mut cold, &cold_scene)?;
            assess_preview_omissions(&actual, route)?;
            assert_eq!(
                actual, *expected,
                "map{} cold composed camera/consumer future tick{}",
                route.map, expected.tick
            );
        }
        receipts.push(json!({"state": path, "saved_tick": state.saved_tick(), "saved_digest": state.saved_digest(),
            "verified_through_tick": cold.tick().0, "verified_digest": cold.last_digest(),
            "production_source_build_layout_digest_validator": true,
            "all_prefix_and_future_boundaries_equal": true, "following_consumers_equal": true,
            "cold_diagnostics": cold.diagnostics(),
            "accuracy_preview": restored_request.accuracy_preview}));
    }
    std::fs::write(
        output.join("cold-replay-results.json"),
        serde_json::to_vec_pretty(&json!({
        "source": provenance, "first_qualified_tick": first, "receipts": receipts,
        "ordinary_motion_start_tick": motion_start,
        "strict_command78_refusal": strict_refusal,
        "acceptance_horizon": horizon,
        "assessed_preview_omissions": "only the exact authored room78 forms; every other command/accuracy omission must fail for separate assessment",
        "observed_preview_omissions": boundaries.last().map(|row| &row.limitations),
        "cpu_consumers_only": true, "historical_sc12_callers_qualified": false,
        "positive_duration_arm_wait_cold_qualified": false, "authored_nonzero_phase_qualified": false}))?,
    )?;
    Ok(())
}

#[test]
#[ignore = "requires original USA source and LYCORIS_APP_TEST_OUTPUT; production visual cold acceptance"]
fn source_preview_4c_map754_and_map163_cold_replay_the_published_phase_consumers() -> io::Result<()>
{
    for route in [MAP754, MAP163] {
        run_route(route)?;
    }
    Ok(())
}

#[test]
#[ignore = "requires original USA source and LYCORIS_APP_TEST_OUTPUT; independent map394 entry/cold acceptance"]
fn source_preview_map394_entry_rail_and_following_camera_cold_replay_every_boundary()
-> io::Result<()> {
    run_route(MAP394)
}
