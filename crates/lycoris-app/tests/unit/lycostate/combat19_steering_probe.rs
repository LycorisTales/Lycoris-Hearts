//! Bounded diagnostic for snapshot18 session1; never writes the supplied state.
//! The test binary explicitly adapts the copied executable/version envelope.
//! Recorded seed/source revision, inputs, readiness and target digest remain
//! unchanged; historical versions and any digest drift are reported separately.
use super::*;
use crate::playback::start_session;
use lycoris_engine::session::PlaybackSession;
use std::collections::{BTreeSet, VecDeque};

/// Read only: no frame sampling, publication, or mutation of native clocks.
fn volty_clock_row(session: &PlaybackSession) -> Value {
    let world = session.world();
    let system = &world.camera_system.system;
    let actors = world
        .actors
        .iter()
        .map(|actor| {
            serde_json::json!({
                "id": format!("{:?}", actor.id),
                "number": actor.number, "variant": actor.packed,
                "clone_of": format!("{:?}", actor.clone_of),
                "attachment": format!("{:?}", actor.attachment),
                "position": actor.placement.position.as_array(),
                "local_position": actor.local_position().as_array(),
                "posture": format!("{:?}", actor.placement.posture),
                "render": format!("{:?}", actor.render),
                "modelling_selector": actor.modelling_selector,
                "script_parameters": actor.script_parameters,
                "animation_script_next_frame": actor.animation.script.next_frame(),
                "animation_script": actor.animation.script.current_slot().map(|slot| {
                    serde_json::json!({
                        "slot": slot.index, "mode": slot.mode(),
                        "script": slot.script_number, "cursor": slot.cursor.0,
                        "status": slot.defaults.status,
                        "character": slot.defaults.character,
                        "variant": slot.defaults.variant,
                        "locals": slot.values.local,
                        "triggers": format!("{:?}", slot.triggers),
                    })
                }),
                "data_attached": actor.data_attached,
                "anim_data_attached": actor.anim.data_attached(),
                "no_render": actor.render.no_render,
                "halt_mask": actor.halt_mask,
                "animation_halt_flags_90": actor.animation.halt_flags_90,
                "direct_motion_count": actor.animation.direct_motion_count,
                "animation_sets": actor.animation_sets,
                "counter": actor.anim.counter(),
                "retained_animation_root_delta": actor.anim.root_delta(),
                "map_animation_rate": actor.anim.map_animation_rate(),
                "end_frame": actor.anim.end_frame(),
                "flags": actor.anim.flags(),
                "running": format!("{:?}", actor.anim.running()),
                "next_parked": format!("{:?}", actor.anim.next_parked()),
            })
        })
        .collect::<Vec<_>>();
    let rates = (0..8)
        .filter_map(|index| {
            let kind = lycoris_engine::camera_runtime::MoveKind::from_index(index)?;
            system.slot(kind).map(|rate| {
                serde_json::json!({
                    "slot": index, "time": rate.time(), "end": rate.end(),
                })
            })
        })
        .collect::<Vec<_>>();
    serde_json::json!({
        "tick": session.tick().0,
        "game_speed": world.game_speed,
        "frame_scale": world.policy.frame_scale,
        "sync": world.game_speed * world.policy.frame_scale,
        "native_pause_mask": world.in_game_pause.last_mask,
        "native_pause_counter": world.in_game_pause.counter,
        "app_flags_177": world.system_parameters.app_flags_177(),
        "script_pause_bits": world.script_pause.bits(),
        "camera_halt_byte": system.halt_byte(),
        "camera_rates": rates,
        "environment_pristine": world.script_environment.is_pristine(),
        "fade_capture": {
            "dissolve_generation": world.dissolve_generation,
            "dissolve": world.dissolve.as_ref().map(|effect| serde_json::json!({
                "id": effect.id, "working": effect.working(),
                "state": format!("{effect:?}"),
            })),
            "dissolve_frame": format!("{:?}", world.dissolve_frame),
            "battle_in": world.battle.presentation.battle_in.as_ref().map(|effect| serde_json::json!({
                "working": effect.working(), "frame": format!("{:?}", effect.frame()),
            })),
            "model_reads_idle": world.model_reads_idle,
            "ready_maps": world.map.ready_maps.iter().map(|resource| {
                (resource.map, resource.serial)
            }).collect::<Vec<_>>(),
        },
        "map_display_0": world.map.visibility.display(0),
        "map_visibility": format!("{:?}", world.map.visibility),
        "landscape_visibility": format!("{:?}", world.map.landscape_visibility),
        "background_query": format!("{:?}", world.background_query),
        "landscape_runtimes": world.map.landscape_runtimes.values().map(|runtime| {
            serde_json::json!({
                "resource": format!("{:?}", runtime.resource),
                "source": format!("{:?}", runtime.ground_source),
                "binding": runtime.binding,
                "groups": runtime.groups.iter().map(|group| serde_json::json!({
                    "flags": group.flags, "origin": group.origin,
                })).collect::<Vec<_>>(),
            })
        }).collect::<Vec<_>>(),
        "battle_pending_volty": world.battle.runtime.as_ref().and_then(|runtime| runtime.pending_volty()).map(|value| format!("{value:?}")),
        "scripts": session.interpreter().slots().iter().filter(|slot| slot.live()).map(|slot| {
            serde_json::json!({
                "slot": slot.index, "mode": slot.mode(), "script": slot.script_number,
                "cursor": slot.cursor.0, "status": slot.defaults.status,
                "character": slot.defaults.character, "variant": slot.defaults.variant,
                "locals": slot.values.local, "triggers": format!("{:?}", slot.triggers),
            })
        }).collect::<Vec<_>>(),
        "actors": actors,
    })
}

fn battle_row(session: &PlaybackSession) -> Value {
    let world = session.world();
    let actors = world.battle.characters.iter().map(|character| {
        let plugin = world.battle.plugins.get(&character.actor);
        let actor = world.actors.get(character.actor);
        serde_json::json!({
            "actor": format!("{:?}", character.actor),
            "order": format!("{:?}", character.order),
            "position": character.position, "yaw": character.yaw,
            "target": format!("{:?}", character.target),
            "action_kind": character.action.kind,
            "action_status": character.action.public_status(),
            "attack_phase": character.action.attack_phase,
            "status_invincibility": character.action.status_invincibility,
            "item_state": character.action.item_state,
            "item": character.action.item.map(|item| serde_json::json!({
                "number": item.number,
                "target_type": item.target_type,
                "motion_variant": item.motion_variant,
                "target": format!("{:?}", item.target),
                "revive_identity": item.revive_identity,
            })),
            "escape_control_phase": plugin.and_then(|plugin| plugin.escape.as_ref()).map(|escape| escape.phase()),
            "halt_mask": actor.map(|actor| actor.halt_mask),
            "render_no_render": actor.map(|actor| actor.render.no_render),
            "can_first_attack": plugin.map(|plugin| character.action.capabilities(character.action_parameters(), &plugin.catalog).can_first_attack),
            "control": plugin.map(|plugin| plugin.ids[0]),
            "ai_flow": plugin.and_then(|plugin| plugin.ai.as_ref()).map(|ai| ai.flow()),
            "ai_m": plugin.and_then(|plugin| plugin.ai.as_ref()).map(|ai| (0..8).map(|i| format!("{:?}", ai.register_m(i))).collect::<Vec<_>>()),
            "movement": plugin.map(|plugin| format!("{:?}", plugin.movement)),
            "approach": plugin.map(|plugin| format!("{:?}", plugin.approach_result)),
            "catalog": plugin.map(|plugin| format!("{:?}", plugin.ai_aux.attack_select)),
            "field_position": actor.map(|actor| actor.placement.position.as_array()),
            "field_root_delta": actor.map(|actor| format!("{:?}", actor.animation.root_delta)),
            "motion": actor.map(|actor| format!("{:?}", actor.anim.running())),
        })
    }).collect::<Vec<_>>();
    // Read the actual immutable window frame, after HeroHud visibility filtering.
    // BattleHudFrame has no visibility field: a hidden HUD is absent from huds.
    let published_windows = session
        .history()
        .newest_tick()
        .and_then(|tick| session.history().peek(tick))
        .map(|snapshot| {
            serde_json::json!({
                "tick": snapshot.tick.0,
                "frame_present": snapshot.battle_windows.is_some(),
                "hud_count": snapshot.battle_windows.as_ref().map_or(0, |frame| frame.huds.len()),
            })
        });
    serde_json::json!({
        "tick": session.tick().0,
        "map": world.map.displayed,
        "phase": format!("{:?}", world.battle.runtime.as_ref().map(|runtime| runtime.phase())),
        "field_active": world.field_active,
        "finish_escape_enabled": world.battle.runtime.as_ref()
            .and_then(|runtime| runtime.finish()).map(|finish| finish.escape_enabled()),
        "hud_visible": world.battle.presentation.hud.as_ref().map(|hud| hud.visible),
        "retiring_hud_visibility": world.battle.presentation.retiring_huds.iter()
            .map(|hud| hud.visible).collect::<Vec<_>>(),
        "published_battle_windows": published_windows,
        "volty_clocks": volty_clock_row(session),
        "actors": actors,
    })
}

#[test]
#[ignore = "requires original USA ISO and snapshot18 source capture; explicitly bounded diagnosis"]
fn source_combat19_steering_probe() -> io::Result<()> {
    let path = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .ok_or_else(|| invalid(format!("{name} required")))
    };
    let input = path("LYCORIS_RESEARCH_STATE")?;
    let source = path("LYCORIS_GAME_PATH")?;
    let output = path("LYCORIS_RESEARCH_OUT")?;
    let bytes = fs::read(&input)?;
    assert_eq!(bytes.get(..MAGIC.len()), Some(MAGIC.as_slice()));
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
    let state: LycoState = serde_json::from_slice(&json).map_err(io::Error::other)?;
    let source_name = input.to_string_lossy();
    if source_name.contains("session-1791162032249-30008-0")
        && source_name.contains("capture-0003-manual")
    {
        assert_eq!(state.saved_tick, 823, "expected S1 capture3 at823");
        assert_eq!(
            state.saved_digest,
            "b6ac7988f1d39f454f84c5c99c29fe10cea74bae23d945c204c02fa24a4af8d3"
        );
    }
    // A declared research branch, never an alteration of recorded inputs.
    // The capture ended manually paused; continuing its unchanged last pad
    // correctly preserves that pause. One physical Start edge tests resumption.
    let resume_start = match std::env::var("LYCORIS_RESEARCH_S2_RESUME_START") {
        Ok(value) if value == "1" => true,
        Ok(value) if value == "0" => false,
        Err(std::env::VarError::NotPresent) => false,
        _ => return Err(invalid("LYCORIS_RESEARCH_S2_RESUME_START must be 0 or 1")),
    };
    if resume_start
        && (state.saved_tick != 4399
            || state.saved_digest
                != "39dd6feae62feb5fcec0f0d8a9a08a0ae68bb95ab7b85181c37666e8e6d64f77")
    {
        return Err(invalid("Start resume branch requires original S2 capture6"));
    }
    // The authored camera keys end at phase753; this capture is at94.
    // The larger bound is only for the explicitly requested resumed branch.
    let continuation_budget = if resume_start { 900 } else { 237 };
    let cap = std::env::var("LYCORIS_RESEARCH_UNTIL")
        .ok()
        .map(|value| value.parse::<u64>().map_err(io::Error::other))
        .transpose()?
        .unwrap_or(state.saved_tick + continuation_budget);
    if cap == 0
        || cap > state.saved_tick + continuation_budget
        || (resume_start && cap < state.saved_tick + 2)
    {
        return Err(invalid(format!(
            "probe cap exceeds {continuation_budget}-tick continuation budget or omits Start release"
        )));
    }
    let mut selected_ticks = BTreeSet::new();
    for item in std::env::var("LYCORIS_RESEARCH_TICKS")
        .unwrap_or_default()
        .split(',')
        .filter(|item| !item.trim().is_empty())
    {
        let item = item.trim();
        if let Some((first, last)) = item.split_once("..") {
            let first = first.parse::<u64>().map_err(io::Error::other)?;
            let last = last.parse::<u64>().map_err(io::Error::other)?;
            if last < first || last - first > 15 {
                return Err(invalid("sparse probe windows must contain at most16 ticks"));
            }
            selected_ticks.extend(first..=last);
        } else {
            selected_ticks.insert(item.parse::<u64>().map_err(io::Error::other)?);
        }
    }
    if resume_start {
        selected_ticks.extend(state.saved_tick..=state.saved_tick + 2);
    }
    if selected_ticks.len() > 128 || selected_ticks.iter().any(|tick| *tick > cap) {
        return Err(invalid("sparse probe ticks exceed output/cap budget"));
    }
    // Explicit research only: retain the captured version/digest in the report
    // while replaying its unchanged inputs with this executable's semantics.
    // Ordinary LycoState loading still rejects mismatched versions and builds.
    if !matches!(
        state.transcript.version,
        76 | 77 | REPLAY_TRANSCRIPT_VERSION
    ) {
        return Err(invalid("unsupported historical combat research transcript"));
    }
    let mut envelope = state.clone();
    envelope.application_build = executable_identity()?;
    envelope.transcript.version = REPLAY_TRANSCRIPT_VERSION;
    let (request, _) = envelope.restore_request(Some(&source))?;
    let transcript = envelope.transcript()?;
    let mut last_pad = transcript
        .boundaries
        .iter()
        .rev()
        .find_map(|record| record.pad)
        .unwrap_or_default();
    last_pad.pressed = 0;
    last_pad.released = 0;
    if resume_start
        && (!last_pad.connected
            || last_pad.held != 0
            || last_pad.sticks != [128; 4]
            || last_pad.pressure != [0; 12])
    {
        return Err(invalid(
            "S2 Start resume requires the captured neutral connected pad",
        ));
    }
    let (mut session, _) = start_session(&request, || false)?;
    session.install_replay_transcript(transcript)?;
    let mut recent = VecDeque::new();
    let mut checkpoint = Value::Null;
    let mut drift = None;
    let mut failure = None;
    let mut sparse = Vec::new();
    let mut injected_inputs = Vec::new();
    while session.tick().0 < cap {
        if resume_start && session.tick().0 == state.saved_tick {
            // Qualify the exact cause first. No flag, clock, script, readiness,
            // animation, capture, or trigger is patched by this diagnostic.
            if session.world().in_game_pause.last_mask != 1
                || session.world().system_parameters.app_flags_177() & 0x40 == 0
            {
                failure = Some(
                    "Start resume refused: saved boundary is not solely manually paused".into(),
                );
                break;
            }
            let pad = lycoris_engine::pad::Ps2PadState {
                held: lycoris_engine::pad::START,
                pressed: lycoris_engine::pad::START,
                ..last_pad
            };
            injected_inputs.push(serde_json::json!({
                "tick": state.saved_tick + 1, "held": pad.held,
                "pressed": pad.pressed, "released": pad.released,
                "reason": "explicit post-capture physical Start resume",
            }));
            session.set_pad_state(pad);
        } else if resume_start && session.tick().0 == state.saved_tick + 1 {
            let pad = lycoris_engine::pad::Ps2PadState {
                released: lycoris_engine::pad::START,
                ..last_pad
            };
            injected_inputs.push(serde_json::json!({
                "tick": state.saved_tick + 2, "held": pad.held,
                "pressed": pad.pressed, "released": pad.released,
                "reason": "release injected Start; retain captured neutral pad",
            }));
            session.set_pad_state(pad);
        }
        let result = if session.tick().0 < state.saved_tick {
            session.replay_transcript_step()
        } else {
            // No retained input exists beyond the selected saved boundary.
            // Default continuation retains the last recorded pad. The
            // explicit S2 branch above supplies only its logged Start edge and
            // release; neither branch supplies readiness or gameplay overrides.
            session.run()
        };
        if let Err(error) = result {
            if session.tick().0 == state.saved_tick
                && error
                    .to_string()
                    .starts_with("replay transcript digest mismatch")
            {
                drift = Some(error.to_string());
            } else {
                failure = Some(error.to_string());
                break;
            }
        }
        if session.tick().0 == state.saved_tick {
            checkpoint = battle_row(&session);
        }
        if selected_ticks.contains(&session.tick().0) {
            let mut row = super::research_state::observation(&session);
            row["combat19"] = battle_row(&session);
            row["contact19"] = contact_observation(&session);
            row["effects20"] = effect_observation(&session);
            sparse.push(row);
        }
        if session.tick().0 >= cap.saturating_sub(16) || session.tick().0 >= state.saved_tick {
            recent.push_back(battle_row(&session));
            if recent.len() > 8 {
                recent.pop_front();
            }
        }
        if let Some(stop) = session.accuracy_stop() {
            failure = Some(format!("accuracy stop: {stop:?}"));
            break;
        }
    }
    let record = serde_json::json!({
        "input": input, "input_bytes": bytes.len(),
        "historical_application_identity": state.application_build,
        "probe_application_identity": envelope.application_build,
        "transcript_version": state.transcript.version,
        "probe_transcript_version": REPLAY_TRANSCRIPT_VERSION,
        "source": state.source,
        "saved_tick": state.saved_tick, "saved_digest": state.saved_digest,
        "expected_digest_drift": drift,
        "continuation": if resume_start {
            "recorded inputs/readiness unchanged through original saved tick; explicit physical Start press then release after saved tick; no injected readiness"
        } else {
            "recorded inputs/readiness through original saved tick; unchanged last pad and no injected readiness after saved tick"
        },
        "input_branch": { "s2_resume_start": resume_start, "queued_inputs": injected_inputs },
        "continuation_budget": continuation_budget,
        "cap": cap, "selected_ticks": selected_ticks,
        "sparse": sparse, "stopped_tick": session.tick().0,
        "failure": failure, "checkpoint": checkpoint, "recent": recent,
        "at_stop": battle_row(&session),
    });
    fs::create_dir_all(&output)?;
    fs::write(
        output.join("combat19-steering-probe.json"),
        serde_json::to_vec_pretty(&record).map_err(io::Error::other)?,
    )?;
    eprintln!(
        "COMBAT19_STEERING stopped_tick={} failure={:?} drift={:?}",
        session.tick().0,
        record["failure"],
        record["expected_digest_drift"]
    );
    assert_eq!(
        fs::read(&input)?,
        bytes,
        "probe must preserve original state"
    );
    Ok(())
}

/// Supplemental, read-only observation for research_state::observation.
/// The caller should only emit selected ticks; this does not advance gameplay.
pub(crate) fn contact_observation(
    session: &lycoris_engine::session::PlaybackSession,
) -> serde_json::Value {
    let world = session.world();
    let actors = world
        .actors
        .iter()
        .filter(|actor| world.battle.character(actor.id).is_some())
        .map(|actor| {
            let character = world.battle.character(actor.id).unwrap();
            let plugin = world.battle.plugins.get(&actor.id);
            let mut row = serde_json::json!({
                "slot": actor.id.index,
                "number": actor.number,
                "instance": character.order.instance,
                "position": actor.placement.position.as_array(),
                "character_position": character.position,
                "local_position": actor.local_position().as_array(),
                "hp": character.hp, "hp_max": character.hp_max,
                "hp_writable": character.hp_writable, "live": character.live(),
                "dying_stage": character.action.dying_stage,
                "dying_time": character.action.dying_time,
                "root_delta": actor.animation.root_delta,
                "root_delta_world_space": actor.animation.root_delta_world_space,
                "root_delta_native_frame": actor.animation.root_delta_native_frame,
                "data_attached": actor.data_attached,
                "halt_mask": actor.halt_mask,
                "render_no_render": actor.render.no_render,
                "collision_present": actor.collision_present,
                "attached_to": format!("{:?}", actor.attachment),
            });
            let remaining = serde_json::json!({
                "attribute": actor.floor.attribute,
                "landscape_follow": actor.floor.landscape_follow,
                "last_height": actor.floor.last_height,
                "floor_hit": actor.floor_hit,
                "floor_regrounded": actor.floor_regrounded,
                "collision_handler_present": actor.animation.collision_fields.layout().handler_present,
                "battle_floor_payload": actor.floor.battle.payload,
                "battle_floor_accepted": {
                    "position": actor.floor.battle.accepted.position,
                    "height": actor.floor.battle.accepted.height,
                    "payload": actor.floor.battle.accepted.payload,
                },
                "battle_floor_walkable": {
                    "position": actor.floor.battle.walkable.position,
                    "height": actor.floor.battle.walkable.height,
                    "payload": actor.floor.battle.walkable.payload,
                },
                "move_radius": actor.animation.collision_fields.move_collision_radius(),
                "contact": actor.floor.battle.contact,
                "boundary_corrected": actor.floor.battle.boundary_corrected,
                "no_hit_back": actor.floor.battle.no_hit_back,
                "previous_velocity": actor.floor.previous_velocity,
                "super_armour": character.action.super_armour,
                "team": character.team,
                "teammate_collision_disabled": character.teammate_collision_disabled,
                "rushing": character.rushing,
                "action_kind": character.action.kind,
                "action_status": character.action.public_status(),
                "target": format!("{:?}", character.target),
                "collision_owner": format!("{:?}", character.collision.parameter_owner),
                "plugins": plugin.map(|plugin| plugin.ids),
                "collision_status": plugin.map(|plugin| plugin.collision_status),
                "battle_movement": plugin.map(|plugin| format!("{:?}", plugin.movement)),
                "animation_counter": plugin.map(|plugin| plugin.animation_counter),
                "motion": actor.anim.running().map(|run| run.index),
                "posture": format!("{:?}", actor.placement.posture),
                "rotate": format!("{:?}", actor.rotate),
            });
            if let serde_json::Value::Object(remaining) = remaining {
                row.as_object_mut().expect("contact row is an object").extend(remaining);
            }
            row
        })
        .collect::<Vec<_>>();
    serde_json::json!({
        "tick": session.tick().0,
        "map": world.map.displayed,
        "battle_floor": session.interpreter().flags.get(220),
        "field_active": world.field_active,
        "actors": actors,
    })
}

// Supplemental snapshot20 effect admission/lifetime observer, selected ticks only.
pub(crate) fn effect_observation(
    session: &lycoris_engine::session::PlaybackSession,
) -> serde_json::Value {
    use serde_json::json;
    let world = session.world();
    let characters = world
        .battle
        .characters
        .iter()
        .map(|character| {
            json!({
                "actor": format!("{:?}", character.actor),
                "number": world.actors.get(character.actor).map(|actor| actor.number),
                "team": character.team,
                "volty_enabled": character.volty_enabled,
                "volty": format!("{:?}", character.volty),
                "volty_percent": character.volty.percent(),
                "ailment": character.ailment,
                "action_kind": character.action.kind,
                "action_status": character.action.public_status(),
                "motion_attribute": character.action.motion_attribute,
                "volty_cooldown": character.action.volty_cooldown,
                "aura": world.battle.plugins.get(&character.actor)
                    .and_then(|plugin| plugin.full_volty_aura)
                    .map(|id| format!("{id:?}")),
            })
        })
        .collect::<Vec<_>>();
    let actors = world
        .actors
        .iter()
        .filter(|actor| {
            actor.number >= 2000
                || world.battle.visual_effects.effects.contains_key(&actor.id)
                || world
                    .actor_particle_owners
                    .iter()
                    .any(|owner| owner.actor == actor.id && !owner.emitters.is_empty())
        })
        .map(|actor| {
            json!({
                "id": format!("{:?}", actor.id),
                "number": actor.number,
                "variant": actor.packed,
                "local": actor.local_position().as_array(),
                "published_placement": actor.placement.position.as_array(),
                "data_attached": actor.data_attached,
                "clone_of": format!("{:?}", actor.clone_of),
                "attachment": format!("{:?}", actor.attachment),
                "field_effect": actor.field_effect,
                "no_render": actor.render.no_render,
                "render": format!("{:?}", actor.render),
                "halt_mask": actor.halt_mask,
                "animation_halt_flags_90": actor.animation.halt_flags_90,
                "counter": actor.anim.counter(),
                "end_frame": actor.anim.end_frame(),
                "anim_flags": actor.anim.flags(),
                "running": format!("{:?}", actor.anim.running()),
                "next_parked": format!("{:?}", actor.anim.next_parked()),
                "direct_motion_count": actor.animation.direct_motion_count,
                "motion_status": actor.animation.motion_status,
                "clip": format!("{:?}", actor.animation.clip),
                "visual_effect": world.battle.visual_effects.effects.get(&actor.id)
                    .map(|effect| format!("{effect:?}")),
                "root_alpha": actor.auto_rate.named_rate(0)
                    .map(|rate| (rate.transparency(1), rate.transparency_is_working(1))),
                "node_visibility": (0..actor.animation.applied.len()).take(96)
                    .filter_map(|node| {
                        let visibility = actor.animation.applied.object_fields(node)?.visibility_200?;
                        Some((node, actor.animation.applied.raw_name(node), visibility))
                    }).collect::<Vec<_>>(),
            })
        })
        .collect::<Vec<_>>();
    let particles = world
        .particle_owners
        .iter()
        .take(512)
        .filter_map(|owner| {
            let emitter = world.particles.emitters.get(owner.emitter)?;
            let engine = world.particles.engines.get(emitter.engine)?;
            Some(json!({
                "actor": format!("{:?}", owner.actor),
                "number": world.actors.get(owner.actor).map(|actor| actor.number),
                "node": String::from_utf8_lossy(&owner.node_name).trim_end_matches('\0'),
                "emitter": owner.emitter,
                "engine": emitter.engine,
                "alive": emitter.alive,
                "age": emitter.age,
                "halt": emitter.halt_flags_4a0,
                "rate": emitter.parameters.rate,
                "rate_percent": emitter.parameters.rate_percent,
                "accumulator": emitter.accumulator,
                "frame": format!("{:?}", emitter.frame),
                "follow_node": engine.follows_node,
                "matrix": engine.matrix,
                "live": world.particles.live(emitter.engine).count(),
                "life": format!("{:?}", engine.life),
                "life_param": engine.life_param,
            }))
        })
        .collect::<Vec<_>>();
    let attached_particles = world
        .actor_particle_owners
        .iter()
        .flat_map(|owner| {
            owner
                .emitters
                .iter()
                .enumerate()
                .map(move |(slot, emitter)| (owner, slot, *emitter))
        })
        .take(1024)
        .filter_map(|(owner, slot, emitter_index)| {
            let emitter = world.particles.emitters.get(emitter_index)?;
            let engine = world.particles.engines.get(emitter.engine)?;
            Some(json!({
                "actor": format!("{:?}", owner.actor),
                "number": world.actors.get(owner.actor).map(|actor| actor.number),
                "disk": format!("{:?}", owner.disk),
                "selector": owner.selector,
                "tree_slot": slot,
                "emitter": emitter_index,
                "engine": emitter.engine,
                "alive": emitter.alive,
                "age": emitter.age,
                "halt": emitter.halt_flags_4a0,
                "rate": emitter.parameters.rate,
                "rate_percent": emitter.parameters.rate_percent,
                "accumulator": emitter.accumulator,
                "frame": format!("{:?}", emitter.frame),
                "follow_node": engine.follows_node,
                "matrix": engine.matrix,
                "live": world.particles.live(emitter.engine).count(),
                "life": format!("{:?}", engine.life),
                "life_param": engine.life_param,
                "pose_sample": owner.particle_pose_sample,
                "drive": owner.drives.get(slot).map(|drive| format!("{drive:?}")),
            }))
        })
        .collect::<Vec<_>>();
    let published = session
        .history()
        .newest_tick()
        .and_then(|tick| session.history().peek(tick))
        .map(|snapshot| {
            let owners = snapshot.particle_actors.iter().map(|owner| {
                json!({
                    "actor": format!("{:?}", owner.actor),
                    "drawn": owner.drawn,
                    "colour_rate": owner.colour_rate,
                    "node_visibility": format!("{:?}", owner.node_visibility),
                    "engines": owner.bindings.iter().map(|binding| {
                        let sprites = snapshot.sprites.iter()
                            .filter(|sprite| sprite.engine == binding.engine).collect::<Vec<_>>();
                        json!({
                            "engine": binding.engine,
                            "count": sprites.len(),
                            "visible_alpha": sprites.iter().filter(|sprite| sprite.colour[3] > 0.0).count(),
                            "first": sprites.iter().take(4).map(|sprite| {
                                json!({"position": sprite.position, "colour": sprite.colour,
                                    "record": sprite.record})
                            }).collect::<Vec<_>>(),
                        })
                    }).collect::<Vec<_>>(),
                })
            }).collect::<Vec<_>>();
            json!({
                "tick": snapshot.tick.0,
                "particle_stats": format!("{:?}", snapshot.particles),
                "owners": owners,
                "result_panels": snapshot.battle_windows.as_ref().map(|windows| {
                    windows.results.iter().map(|frame| format!("{:?}", frame.panel)).collect::<Vec<_>>()
                }),
            })
        });
    json!({
        "tick": session.tick().0,
        "map": world.map.displayed,
        "field_active": world.field_active,
        "characters": characters,
        "effect_actors": actors,
        "particles": particles,
        "attached_particles": attached_particles,
        "published": published,
        "animation_diagnostics": world.animation.diagnostics().iter().rev().take(16)
            .map(|row| format!("{row:?}")).collect::<Vec<_>>(),
    })
}
