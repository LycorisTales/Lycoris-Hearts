//! Historical input reconstruction for Playtest3 audio investigation. This is
//! research, not an assertion that earlier executable digests import cold.
use super::research_state::{open_source_state, replay_source_outcome};
use super::*;

#[test]
#[ignore = "requires source state, original USA source and explicit research output"]
fn playtest3_source_audio_diagnostics() -> io::Result<()> {
    let required = |key: &str| {
        std::env::var_os(key)
            .map(PathBuf::from)
            .ok_or_else(|| invalid(format!("{key} required")))
    };
    let input = required("LYCORIS_RESEARCH_STATE")?;
    let source = required("LYCORIS_GAME_PATH")?;
    let output = required("LYCORIS_RESEARCH_OUT")?;
    fs::create_dir_all(&output)?;
    let (mut session, _, target) = open_source_state(&input, &source)?;
    // Each observed row records that Run's digest.
    session.skip_unread_replay_digests(false);
    let from = std::env::var("LYCORIS_RESEARCH_FROM")
        .ok()
        .and_then(|word| word.parse::<u64>().ok())
        .unwrap_or(1800);
    let until = std::env::var("LYCORIS_RESEARCH_UNTIL")
        .ok()
        .and_then(|word| word.parse::<u64>().ok())
        .unwrap_or(target);
    let require_kick_lifetime =
        std::env::var("LYCORIS_RESEARCH_REQUIRE_KICK_LIFETIME").as_deref() == Ok("1");
    let mut contact_cues = 0;
    let mut observed_effects = Vec::<(lycoris_engine::actors::ActorId, bool)>::new();
    let mut trace = io::BufWriter::new(File::create(output.join("audio.jsonl"))?);
    for _ in 0..until {
        let outcome = if session.tick().0 < target {
            replay_source_outcome(&mut session, target)?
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
            Some(session.run()?)
        };
        if let Some(run) = &outcome {
            for request in &run.audio.requests {
                if run.tick.0 >= from
                    && matches!(
                        request.kind,
                        lycoris_engine::world::AudioRequestKind::SePlay {
                            bank: 0,
                            id: 22 | 50,
                            positional: true,
                            ..
                        }
                    )
                {
                    contact_cues += 1;
                }
                if matches!(
                    request.kind,
                    lycoris_engine::world::AudioRequestKind::SePlay {
                        bank: 0,
                        id: 22 | 50 | 51,
                        positional: true,
                        ..
                    }
                ) {
                    let effects: Vec<_> = session
                        .world()
                        .actors
                        .iter()
                        .filter(|actor| actor.number == 4013 && actor.field_effect)
                        .map(|actor| {
                            (
                                actor.packed,
                                actor.data_attached,
                                actor.anim.counter(),
                                actor.anim.running().map(|clip| clip.index),
                            )
                        })
                        .collect();
                    eprintln!(
                        "PLAYTEST3_KICK_CUE tick={} request={:?} effects={effects:?}",
                        run.tick.0, request.kind
                    );
                }
            }
        }
        if session.tick().0 < from {
            continue;
        }
        let publication = outcome
            .as_ref()
            .map(|run| format!("{:?}", run.audio.requests))
            .or_else(|| {
                session
                    .latest()
                    .map(|lease| format!("{:?}", lease.snapshot().audio.requests))
            });
        let world = session.world();
        for actor in world
            .actors
            .iter()
            .filter(|actor| actor.number == 4013 && actor.field_effect && actor.data_attached)
        {
            let running = actor
                .anim
                .running()
                .is_some_and(|clip| clip.slot == 3 && clip.index == 1);
            if let Some((_, observed)) = observed_effects.iter_mut().find(|(id, _)| *id == actor.id)
            {
                *observed |= running;
            } else {
                observed_effects.push((actor.id, running));
            }
        }
        let row = serde_json::json!({
            "tick": session.tick().0,
            "map": world.map.displayed,
            "digest": session.last_digest(),
            "publication": publication,
            "se_plays": world.audio.se_plays,
            "kick_common_model": world.model_resources.model(lycoris_engine::model_resources::Key {
                character: 4013, selector: 1,
            }).map(|node| serde_json::json!({
                "references": node.references, "status": node.file.status,
                "source_disk": node.file.source.disk, "source_offset": node.file.source.offset,
                "source_length": node.file.source.length,
                "input_bytes": node.file.data.as_ref().map(|data| data.len()),
                "attribute_bytes": node.attributes.as_ref().map(|data| data.len()),
            })),
            "kick_common_animations": ([0x1401, 0x1801].into_iter().filter_map(|selector| {
                let node = world.model_resources.animation(lycoris_engine::model_resources::Key {
                    character: 4013, selector,
                })?;
                Some(serde_json::json!({
                    "selector": selector, "references": node.references, "status": node.file.status,
                    "source_disk": node.file.source.disk, "source_offset": node.file.source.offset,
                    "source_length": node.file.source.length,
                    "bytes": node.file.data.as_ref().map(|data| data.len()),
                }))
            }).collect::<Vec<_>>()),
            "last_request_tick": world.audio.last_request_tick,
            "requests_published": world.audio.requests_published,
            "requests_dropped": world.audio_requests_dropped(),
            "spatial": format!("{:?}", world.audio.spatial),
            "native_bgm": world.audio.native_bgm.as_ref().map(|owner| format!("{:?}", owner.snapshot())),
            "window_ids": world.messages.windows.open_ids(),
            "talk": format!("{:?}", world.talk.runtime),
            "flags": ([0, 99, 888, 889, 892].map(|flag| (flag, session.interpreter().flags.get(flag)))),
            "actors": world.actors.iter().map(|actor| serde_json::json!({
                "number": actor.number, "packed": actor.packed, "action": actor.action,
                "position": actor.placement.position.as_array(),
                "motion": actor.anim.running().map(|run| format!("{run:?}")),
                "counter": actor.anim.counter(),
                "anim_flags": actor.anim.flags(),
                "next_parked": actor.anim.next_parked().map(|run| format!("{run:?}")),
                "animation_sets": actor.animation_sets,
                "motion_status": actor.animation.motion_status,
                "animation_clip": actor.animation.clip.map(|clip| clip.to_string()),
                "clone_of": actor.clone_of.map(|id| format!("{id:?}")),
                "bustup_local": ([b"BustupBase".as_slice(), b"Bip01".as_slice()].into_iter().filter_map(|name| {
                    let node = actor.animation.applied.node_named(name)?;
                    let local = actor.animation.applied.point(node)?;
                    Some(serde_json::json!({
                        "name": String::from_utf8_lossy(name), "node": node,
                        "position": local.position, "rotation": local.rotation, "scale": local.scale,
                    }))
                }).collect::<Vec<_>>()),
                "kick_requested": actor.kick_requested,
                "kick_contact": actor.kick_contact,
                "field_effect": actor.field_effect,
                "render": format!("{:?}", actor.render),
                "data_attached": actor.data_attached,
                "floor": format!("{:?}", actor.floor),
            })).collect::<Vec<_>>(),
            "events": format!("{:?}", world.events()),
        });
        serde_json::to_writer(&mut trace, &row).map_err(io::Error::other)?;
        writeln!(trace)?;
    }
    trace.flush()?;
    if require_kick_lifetime {
        assert_eq!(session.world().map.displayed, Some(165));
        assert!(
            contact_cues >= 3,
            "captured repeated kicks lost a contact cue: {contact_cues}"
        );
        assert!(
            observed_effects.len() >= 3,
            "captured contacts did not create distinct impact lifetimes"
        );
        for (id, ran) in &observed_effects {
            assert!(
                ran,
                "impact {id:?} never ran its native slot3/index1 motion"
            );
            assert!(
                session.world().actors.get(*id).is_none(),
                "impact {id:?} outlived its native motion/particle conditions"
            );
        }
        eprintln!(
            "PLAYTEST3_KICK_LIFETIME contacts={contact_cues} impacts={} all_ran_and_retired=true",
            observed_effects.len()
        );
    }
    eprintln!(
        "PLAYTEST3_AUDIO_RESEARCH input={} target={} traced={}..{} output={}",
        input.display(),
        target,
        from,
        session.tick().0,
        output.display()
    );
    Ok(())
}
