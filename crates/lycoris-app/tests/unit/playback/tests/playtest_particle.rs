//! Cold source replay of the two actor-owned effects in map121/event202.
//! GPU rendering is covered by item_pop::source_item_pop_publishes_animated_geometry.
use super::*;
use crate::lycostate::LycoState;
use lycoris_engine::{
    actors::ActorId,
    game_state::{ReturnLocation, SeedSource},
    pad::{CROSS, InputContext, Ps2PadState},
    particles::SpriteElement,
    session::{ActorParticlePresentation, ActorPosePresentation, ActorPresentation},
};
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq)]
struct EffectBoundary {
    actor: ActorPresentation,
    pose: Option<ActorPosePresentation>,
    particle_owner: Option<ActorParticlePresentation>,
    animation_finished: bool,
    animation_pending: bool,
    qualified_owner: bool,
    refused_tree: bool,
    drawn: Option<bool>,
    // Unique owned engines: emitter connection2 can share an engine.
    engines: Vec<(usize, u32, usize)>,
    emitters: Vec<(usize, usize, f32, f32)>,
    sprites: Vec<SpriteElement>,
}

#[derive(Debug, Clone, PartialEq)]
struct BoundaryWitness {
    tick: u64,
    map: Option<u32>,
    item856: u8,
    event202: bool,
    input_context: InputContext,
    control_blocked: bool,
    reward_window: bool,
    shared_model_status: Option<u16>,
    // The production world digest includes the crate-private native life
    // conditions/timers, complete pools and shared particle RNG.
    world_digest: String,
    effects: Vec<EffectBoundary>,
}

fn item_count(session: &PlaybackSession) -> u8 {
    let seed = session.session_seed().expect("field has a source seed");
    seed.state
        .people
        .get(u32::from(seed.state.config.current_character()))
        .expect("source hero has an inventory")
        .inventory
        .search(856, 0)
        .map_or(0, |(_, row)| row.quantity())
}

fn witness(session: &mut PlaybackSession) -> io::Result<BoundaryWitness> {
    let lease = session
        .latest()
        .ok_or_else(|| io::Error::other("Run published no source picture"))?;
    let snapshot = lease.snapshot();
    assert_eq!(snapshot.tick, session.tick());
    let world = session.world();
    let mut effects = Vec::new();
    for actor in snapshot
        .actors
        .iter()
        .filter(|actor| actor.character == 4013 && [0, 9].contains(&actor.variant))
    {
        let native = world
            .actors
            .get(actor.id)
            .expect("published actor owns the same boundary");
        let owner = world
            .actor_particle_owners
            .iter()
            .find(|owner| owner.actor == actor.id);
        let mut engine_ids = BTreeSet::new();
        let mut emitters = Vec::new();
        if let Some(owner) = owner {
            for &index in &owner.emitters {
                let emitter = world
                    .particles
                    .emitters
                    .get(index)
                    .expect("owned emitter is live");
                engine_ids.insert(emitter.engine);
                emitters.push((index, emitter.engine, emitter.age, emitter.accumulator));
            }
        }
        let engines = engine_ids
            .iter()
            .map(|&index| {
                let engine = world
                    .particles
                    .engines
                    .get(index)
                    .expect("owned engine is live");
                (index, engine.drawn_count, engine.pool.live())
            })
            .collect();
        let drawn = if !native.data_attached {
            Some(false)
        } else {
            owner.and_then(|owner| {
                if owner.particle_tree_refused {
                    None
                } else if owner.pack.is_none() {
                    Some(false)
                } else {
                    world.particles.any_drawn_for_emitters(&owner.emitters)
                }
            })
        };
        effects.push(EffectBoundary {
            actor: actor.clone(),
            pose: snapshot
                .poses
                .iter()
                .find(|pose| pose.actor == actor.id)
                .cloned(),
            particle_owner: snapshot
                .particle_actors
                .iter()
                .find(|owner| owner.actor == actor.id)
                .cloned(),
            animation_finished: native.anim.flags()
                & lycoris_engine::complement::running_flags::FINISHED
                != 0,
            // These source effects use kind-5 finite motions, so their native
            // animation wait holds while a request is parked or a nonzero,
            // finite main motion runs. A stopped main is settled even after
            // the transient FINISHED flag has cleared.
            animation_pending: native.anim.next_parked().is_some()
                || native.anim.running().is_some_and(|motion| {
                    motion.index & 0x00ff_ffff != 0 && !motion.loops_forever()
                }),
            qualified_owner: owner.is_some(),
            refused_tree: owner.is_some_and(|owner| owner.particle_tree_refused),
            drawn,
            engines,
            emitters,
            sprites: snapshot
                .sprites
                .iter()
                .filter(|sprite| engine_ids.contains(&sprite.engine))
                .copied()
                .collect(),
        });
    }
    Ok(BoundaryWitness {
        tick: snapshot.tick.0,
        map: world.map.displayed,
        item856: item_count(session),
        event202: session
            .interpreter()
            .slots()
            .iter()
            .any(|slot| slot.live() && slot.script_number == 202),
        input_context: world.input_context(),
        control_blocked: session.interpreter().flags.get(0),
        reward_window: world
            .messages
            .windows
            .processes()
            .iter()
            .any(|window| window.id == 24),
        shared_model_status: world
            .model_resources
            .model(lycoris_engine::model_resources::Key {
                character: 4013,
                selector: 1,
            })
            .map(|model| model.file.status),
        world_digest: world.seeded_digest("playtest-particle-life-and-pools".into()),
        effects,
    })
}

fn report(boundary: &BoundaryWitness) -> Value {
    json!({
        "tick": boundary.tick, "map": boundary.map, "item856": boundary.item856,
        "event202": boundary.event202, "world_digest": boundary.world_digest,
        "input_context": format!("{:?}", boundary.input_context),
        "control_blocked": boundary.control_blocked, "reward_window": boundary.reward_window,
        "shared_model_status": boundary.shared_model_status,
        "effects": boundary.effects.iter().map(|effect| json!({
            "actor_id": [u32::from(effect.actor.id.index), effect.actor.id.generation],
            "variant": effect.actor.variant, "attached": effect.actor.data_attached,
            "animation_finished": effect.animation_finished,
            "animation_pending": effect.animation_pending,
            "actor": format!("{:?}", effect.actor), "pose": format!("{:?}", effect.pose),
            "qualified_owner": effect.qualified_owner, "refused_tree": effect.refused_tree,
            "drawn": effect.drawn, "owned_engines_drawn_live": effect.engines,
            "owned_emitters_engine_age_accumulator": effect.emitters,
            "published_owner": effect.particle_owner.as_ref().map(|owner| json!({
                "disk": owner.disk.0, "selector": owner.selector,
                "source_address": owner.pack.source_address, "content_digest": owner.pack.content_digest,
                "drawn": owner.drawn, "bindings": format!("{:?}", owner.bindings),
                "drives": format!("{:?}", owner.drives), "colour_rate": owner.colour_rate,
                "object_colour_rates": owner.object_colour_rates,
            })),
            "published_sprites": effect.sprites.iter().map(|sprite| json!({
                "engine": sprite.engine, "slot": sprite.slot, "layer": sprite.layer,
                "position": sprite.position, "previous": sprite.previous,
                "quad": sprite.quad, "colour": sprite.colour, "element_colour": sprite.element_colour,
                "record": sprite.record, "corners": sprite.corners, "uvs": sprite.uvs,
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })
}

fn complete_dissolve(session: &mut PlaybackSession) {
    if let Some(frame) = session
        .world()
        .dissolve_frame
        .filter(|frame| frame.capture_pending)
    {
        session.set_dissolve_capture_ready(frame.id);
    }
}

fn kick_request() -> io::Result<PlayRequest> {
    let mut request = real_native_title_request()?;
    let (assets, _, _) = lycoris_session_assets::SourceAssets::open(&request.game_path)?;
    let (mut seed, initialized) = assets.session_initializer_assets()?.debug_r2_executed()?;
    assert!(initialized.finished);
    let ready = seed
        .ready_mut()
        .expect("source debug initializer completed");
    let location = ReturnLocation {
        map: 121,
        position: [-3010, 782, -1833],
    };
    let position = [-3010.0_f32, 782.0, -1833.0, 1.0];
    let posture = [0.0_f32, 0.0, 0.0, 1.0];
    ready.entry.active_map = Some(location.map);
    ready.entry.return_location = Some(location);
    ready.entry.hero_position = position.map(f32::to_bits);
    ready.entry.hero_posture = posture.map(f32::to_bits);
    ready.state.config.set_return_location(location);
    ready.state.config.set_hero_position(position);
    ready.state.config.set_hero_posture(posture);
    ready.state.config.set_startup_script(0, 0);
    ready.state.set_config_event_flag(0, false);
    ready
        .state
        .set_config_event_flag(lycoris_engine::flags::GAME_MODE_CHANGED_FLAG, false);
    request.accuracy_preview = true;
    request.seed = 806_701;
    request.fast_seed = None;
    request.field_entry = Some(SeedSource::DebugR2);
    request.session_seed = Some(seed);
    request.window_auto_confirm = Some(1);
    // Match the existing person_interaction source fixture's explicit policy
    // for pages that otherwise wait indefinitely for a player's confirmation.
    request.message_auto_advance = true;
    Ok(request)
}

fn reward_complete(boundary: &BoundaryWitness, before: u8) -> bool {
    boundary.item856 == before + 1
        && boundary.input_context == InputContext::Overworld
        && !boundary.control_blocked
        && !boundary.reward_window
        && !boundary.event202
        && !boundary
            .effects
            .iter()
            .any(|effect| effect.actor.variant == 0)
}

fn assert_native_retirement(boundaries: &[BoundaryWitness], variant: u8, actor: ActorId) -> Value {
    let first = boundaries
        .iter()
        .position(|boundary| {
            boundary
                .effects
                .iter()
                .any(|effect| effect.actor.id == actor)
        })
        .expect("authored event created this variant");
    let last = boundaries
        .iter()
        .rposition(|boundary| {
            boundary
                .effects
                .iter()
                .any(|effect| effect.actor.id == actor)
        })
        .expect("authored effect had a final boundary");
    let terminal = boundaries[last]
        .effects
        .iter()
        .find(|effect| effect.actor.id == actor)
        .unwrap();
    let deleted = boundaries
        .get(last + 1)
        .expect("test continued through native retirement");
    let last_draw = boundaries
        .iter()
        .rposition(|boundary| {
            boundary
                .effects
                .iter()
                .any(|effect| effect.actor.id == actor && effect.drawn == Some(true))
        })
        .expect("source effect produced drawn particles");
    assert!(
        last_draw < last,
        "native life waits for a particle procedure to publish settled count"
    );
    assert_eq!(
        terminal.drawn,
        Some(false),
        "native all-condition life retires after its own count settles"
    );
    assert!(
        !terminal.animation_pending,
        "native all-condition life also waits for its authored motion"
    );
    assert!(
        !deleted
            .effects
            .iter()
            .any(|effect| effect.actor.id == terminal.actor.id)
    );
    json!({"variant": variant, "created_tick": boundaries[first].tick,
        "last_drawn_tick": boundaries[last_draw].tick, "last_alive_tick": boundaries[last].tick,
        "deleted_tick": deleted.tick, "last_actor_id": format!("{:?}", terminal.actor.id)})
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source and LYCORIS_APP_TEST_OUTPUT"]
fn source_event202_both_particle_owners_cold_state_matches_through_retirement() -> io::Result<()> {
    let request = kick_request()?;
    let output = PathBuf::from(
        std::env::var_os("LYCORIS_APP_TEST_OUTPUT")
            .ok_or_else(|| io::Error::other("LYCORIS_APP_TEST_OUTPUT required"))?,
    )
    .join(format!("playtest-particle-{}", std::process::id()));
    std::fs::create_dir_all(&output)?;
    let (mut live, _) = start_session(&request, || false)?;
    let before = item_count(&live);
    let mut pad = Ps2PadState::default();
    let mut boundaries: Vec<BoundaryWitness> = Vec::new();
    let mut digests = Vec::new();
    let mut pads = Vec::new();
    let mut kicks = Vec::new();
    let mut confirmation_ticks = Vec::new();
    let mut warm_kick = None;
    let mut common_preload = None;
    let mut first_attached_9 = None;
    let mut repeated_9 = None;
    let mut repeated_9_tail_tick = None;
    let mut repeated_9_tail_state = None;
    let mut states: Vec<(u8, ActorId, PathBuf)> = Vec::new();
    for tick in 1..=1200 {
        // Native field boot preloads model4013/1 and animation1401. Event202's
        // first /9 attaches normally; repeat its authored pad kick after both
        // first-kick owners retire to verify the one-time reward gate.
        let second_kick = tick > 241
            && warm_kick.is_none()
            && states.len() == 2
            && boundaries.last().is_some_and(|boundary| {
                reward_complete(boundary, before) && boundary.effects.is_empty()
            });
        if second_kick {
            let preceding = boundaries.last().unwrap();
            assert!(
                preceding
                    .shared_model_status
                    .is_some_and(|status| status & 0x10 != 0),
                "ordinary warm reentry must use the source-developed shared model"
            );
            warm_kick = Some(tick);
        }
        if tick == 241 || second_kick {
            kicks.push(
                json!({"tick": tick, "kind": if second_kick { "repeat" } else { "field_preloaded" },
                "preceding_boundary": boundaries.last().map(report)}),
            );
        }
        // A real confirmation can settle the reward's player-wait page before
        // the source fixture's bounded automatic confirmation policy does.
        let confirm_window = confirmation_ticks.is_empty()
            && live.world().input_context() == InputContext::Menus
            && live.world().messages.windows.processes().iter().any(|window| {
                window.id == 24
                    && matches!(
                        &window.state,
                        lycoris_engine::message::window::WindowProcessState::FieldItemGet(state)
                            if state.phase == lycoris_engine::message::field_item_get::ItemGetPhase::Active
                    )
            });
        if confirm_window {
            confirmation_ticks.push(tick);
        }
        pad.sample(
            true,
            if tick == 241 || second_kick || confirm_window {
                CROSS
            } else {
                0
            },
            [128; 4],
            [0; 12],
        );
        pads.push(pad);
        live.set_pad_state(pad);
        let outcome = live.run()?;
        assert_eq!(outcome.tick.0, tick);
        assert!(
            outcome.publication_refused.is_none(),
            "source picture publication was refused"
        );
        let boundary = witness(&mut live)?;
        if tick == 240 {
            assert_eq!(boundary.map, Some(121));
            let model = live
                .world()
                .model_resources
                .model(lycoris_engine::model_resources::Key {
                    character: 4013,
                    selector: 1,
                })
                .expect("native field boot preloads common effect model4013/1");
            let animation = live
                .world()
                .model_resources
                .animation(lycoris_engine::model_resources::Key {
                    character: 4013,
                    selector: 0x1401,
                })
                .expect("native field boot preloads common effect animation1401");
            assert_ne!(model.file.status & 0x10, 0);
            assert_ne!(model.references & 0x8000_0000, 0);
            // Native GetCharaAnimationData2AB974 accepts loaded mask54;
            // bit10 is a developed-model requirement, not a direct-file one.
            assert_ne!(animation.file.status & 0x54, 0);
            assert!(
                animation
                    .file
                    .data
                    .as_ref()
                    .is_some_and(|data| !data.is_empty())
            );
            assert_ne!(animation.references & 0x8000_0000, 0);
            common_preload = Some(json!({
                "tick": tick, "model_status": model.file.status,
                "model_references": model.references,
                "animation_status": animation.file.status,
                "animation_references": animation.references,
            }));
        }
        for effect in boundary
            .effects
            .iter()
            .filter(|effect| effect.actor.variant == 9)
        {
            if warm_kick.is_none() {
                assert!(
                    effect.actor.data_attached && effect.qualified_owner && !effect.refused_tree,
                    "first source /9 must attach to the native common field preload at tick{tick}"
                );
                first_attached_9.get_or_insert(effect.actor.id);
            } else if effect.drawn == Some(true)
                && effect.engines.iter().any(|(_, _, live)| *live > 0)
                && !effect.sprites.is_empty()
            {
                assert!(
                    effect.actor.data_attached && effect.qualified_owner && !effect.refused_tree
                );
                assert!(
                    effect
                        .particle_owner
                        .as_ref()
                        .is_some_and(|owner| owner.drawn)
                );
                if repeated_9.is_none() {
                    assert!(effect.animation_pending);
                    assert_eq!(effect.actor.animation_index, Some(1));
                    assert_eq!(
                        effect
                            .pose
                            .as_ref()
                            .and_then(|pose| pose.clip)
                            .map(|clip| (clip.kind(), clip.index)),
                        Some((5, 1)),
                        "repeat impact first runs its native clip1"
                    );
                    repeated_9 = Some(effect.actor.id);
                } else {
                    assert_eq!(repeated_9, Some(effect.actor.id));
                }
                // Native all-condition Life retains a stopped Main while its
                // own previous particle Draw count still holds. Save that
                // distinct boundary through the production LycoState path.
                if effect.actor.animation_index.is_none()
                    && !effect.animation_pending
                    && repeated_9_tail_state.is_none()
                {
                    let path = output.join("4013-9-repeat-stopped-main-tail.lycostate");
                    let state = LycoState::capture(
                        &request,
                        live.export_replay_transcript(),
                        json!({"fixture": "source map121 repeated Cross impact",
                            "phase": "stopped_main_drawn_particle_tail",
                            "variant": 9, "boundary": report(&boundary)}),
                    )?;
                    LycoState::write(&path, &state)?;
                    repeated_9_tail_tick = Some(tick);
                    repeated_9_tail_state = Some((9, effect.actor.id, path));
                }
            }
        }
        for effect in boundary
            .effects
            .iter()
            .filter(|effect| effect.actor.data_attached)
        {
            assert!(
                effect.qualified_owner && !effect.refused_tree,
                "attached source4013/{} lacks a qualified owner at tick{tick}",
                effect.actor.variant
            );
            let Some(owner) = &effect.particle_owner else {
                continue;
            };
            assert_eq!((owner.disk.0, owner.selector), (2139, Some(1)));
            let expected_motion = if effect.actor.variant == 9 { 1 } else { 4 };
            if effect.drawn == Some(true)
                && owner.drawn
                && !effect.sprites.is_empty()
                && effect.animation_pending
                && effect.actor.animation_index == Some(expected_motion)
                && !states
                    .iter()
                    .any(|(variant, _, _)| *variant == effect.actor.variant)
            {
                if effect.actor.variant == 9 {
                    assert!(
                        warm_kick.is_none() && first_attached_9 == Some(effect.actor.id),
                        "the first source /9 must publish active ownership before repeat reentry"
                    );
                }
                assert_eq!(
                    effect
                        .pose
                        .as_ref()
                        .and_then(|pose| pose.clip)
                        .map(|clip| clip.kind()),
                    Some(5),
                    "authored effect wait uses a kind-5 motion, not a field/battle idle"
                );
                let path = output.join(format!("4013-{}-active.lycostate", effect.actor.variant));
                let state = LycoState::capture(
                    &request,
                    live.export_replay_transcript(),
                    json!({"fixture": "source327/2~0/202 via native map121 Cross kick",
                        "variant": effect.actor.variant, "boundary": report(&boundary)}),
                )?;
                LycoState::write(&path, &state)?;
                states.push((effect.actor.variant, effect.actor.id, path));
            }
        }
        digests.push(outcome.digest);
        boundaries.push(boundary);
        complete_dissolve(&mut live);
        if states.len() == 2
            && repeated_9.is_some()
            && repeated_9_tail_state.is_some()
            && reward_complete(boundaries.last().unwrap(), before)
            && states.iter().all(|(_, actor, _)| {
                !boundaries
                    .last()
                    .unwrap()
                    .effects
                    .iter()
                    .any(|effect| effect.actor.id == *actor)
            })
            && boundaries.last().unwrap().effects.iter().next().is_none()
        {
            break;
        }
    }
    std::fs::write(
        output.join("source-boundaries.json"),
        serde_json::to_vec_pretty(
            &boundaries
                .iter()
                .zip(&pads)
                .map(|(boundary, pad)| {
                    let mut row = report(boundary);
                    row["pad_sample"] = json!({"connected": pad.connected, "held": pad.held,
                        "pressed": pad.pressed, "released": pad.released, "sticks": pad.sticks,
                        "pressure": pad.pressure});
                    row
                })
                .collect::<Vec<_>>(),
        )?,
    )?;
    assert!(
        !states.is_empty(),
        "source kick published no active owned effect"
    );
    assert!(
        boundaries.iter().any(|boundary| boundary.event202),
        "pad kick must reach the actual map script202"
    );
    assert_eq!(
        item_count(&live),
        before + 1,
        "authored item grant finishes exactly once"
    );
    let mut grant_ticks = Vec::new();
    let mut previous_count = before;
    for boundary in &boundaries {
        if boundary.item856 != previous_count {
            assert_eq!(previous_count, before, "source inventory changes only once");
            assert_eq!(
                boundary.item856,
                before + 1,
                "the two authored kicks must not grant another item"
            );
            grant_ticks.push(boundary.tick);
        }
        previous_count = boundary.item856;
    }
    assert_eq!(
        grant_ticks.len(),
        1,
        "the source grants exactly once across both kick histories"
    );
    assert!(
        !live
            .world()
            .preview_limitations
            .counts()
            .keys()
            .any(|key| key.starts_with("LC01:")),
        "qualified source attach/life queries must not emit a missing-owner limitation"
    );
    let captured_variants: Vec<_> = states.iter().map(|(variant, _, _)| *variant).collect();
    let first_attached_ticks: Vec<_> = boundaries
        .iter()
        .filter(|boundary| {
            boundary.tick < warm_kick.unwrap_or(u64::MAX)
                && boundary.effects.iter().any(|effect| {
                    effect.actor.variant == 9
                        && effect.actor.data_attached
                        && effect.qualified_owner
                })
        })
        .map(|boundary| boundary.tick)
        .collect();
    assert!(
        first_attached_9.is_some() && !first_attached_ticks.is_empty(),
        "native common field preload admits the first authored /9 attachment"
    );
    let repeated_9 = repeated_9.expect("repeat kick must publish its own active /9 particles");
    let repeated_9_tail_state = repeated_9_tail_state
        .expect("repeat impact retains live drawn particles after its native Main stops");
    let all_effects_retired = boundaries.last().unwrap().effects.is_empty();
    let mut retirement: Vec<_> = states
        .iter()
        .map(|(variant, actor, _)| assert_native_retirement(&boundaries, *variant, *actor))
        .collect();
    retirement.push(assert_native_retirement(&boundaries, 9, repeated_9));
    states.push(repeated_9_tail_state);
    drop(live);
    let mut restored_reports = Vec::new();
    for (variant, actor, path) in states {
        // Read the actual production file and validate this executable and source.
        // No historical state, identity override, World clone or transcript edit.
        let state = LycoState::read(&path)?;
        let (restored_request, _) = state.restore_request(Some(&request.game_path))?;
        let (mut restored, _) = start_session(&restored_request, || false)?;
        restored.install_replay_transcript(state.transcript()?)?;
        for expected in &boundaries[..state.saved_tick() as usize] {
            let outcome = restored.replay_transcript_step()?;
            assert_eq!(
                outcome.digest,
                digests[expected.tick as usize - 1],
                "cold replay4013/{variant} tick{}",
                expected.tick
            );
            let actual = witness(&mut restored)?;
            assert!(
                actual == *expected,
                "cold published/life boundary4013/{variant} tick{} differs: {}",
                expected.tick,
                report(&actual)
            );
        }
        assert_eq!(restored.last_digest(), state.saved_digest());
        assert!(restored.replay_transcript_target().is_none());
        let active = witness(&mut restored)?;
        assert!(active.effects.iter().any(|effect| effect.actor.id == actor
            && effect.drawn == Some(true)
            && !effect.sprites.is_empty()));
        let stopped_main_tail = repeated_9_tail_tick == Some(state.saved_tick());
        if stopped_main_tail {
            let tail = active
                .effects
                .iter()
                .find(|effect| effect.actor.id == repeated_9)
                .expect("cold replay retains the repeated impact's same actor");
            assert_eq!(tail.actor.animation_index, None);
            assert!(!tail.animation_pending);
            assert!(tail.engines.iter().any(|(_, _, live)| *live > 0));
            assert!(tail.qualified_owner && !tail.refused_tree);
            assert!(
                tail.particle_owner
                    .as_ref()
                    .is_some_and(|owner| owner.drawn)
            );
        }
        for expected in &boundaries[state.saved_tick() as usize..] {
            complete_dissolve(&mut restored);
            restored.set_pad_state(pads[expected.tick as usize - 1]);
            let outcome = restored.run()?;
            assert_eq!(
                outcome.digest,
                digests[expected.tick as usize - 1],
                "cold continuation4013/{variant} tick{}",
                expected.tick
            );
            let actual = witness(&mut restored)?;
            assert!(
                actual == *expected,
                "continued published/life boundary4013/{variant} tick{} differs: {}",
                expected.tick,
                report(&actual)
            );
        }
        restored_reports.push(json!({"variant": variant, "state": path,
            "active_tick": state.saved_tick(), "active_digest": state.saved_digest(),
            "stopped_main_drawn_particle_tail": stopped_main_tail,
            "verified_through_tick": restored.tick().0, "verified_digest": restored.last_digest()}));
    }
    std::fs::write(
        output.join("cold-replay-results.json"),
        serde_json::to_vec_pretty(&json!({
            "fixture": "native map121 Cross kick", "retirement": retirement,
            "kicks": kicks, "grant_ticks": grant_ticks, "item856_before": before,
            "confirmation_ticks": confirmation_ticks,
            "common_field_preload": common_preload,
            "first_attached_9": {"first_tick": first_attached_ticks.first(),
                "last_tick": first_attached_ticks.last(), "boundaries": first_attached_ticks.len()},
            "repeated_9": format!("{repeated_9:?}"),
            "repeated_9_stopped_main_tail_tick": repeated_9_tail_tick,
            "item856_after": boundaries.last().unwrap().item856,
            "required_variants": [0, 9], "captured_variants": captured_variants,
            "all_required_variants_captured": captured_variants.len() == 2,
            "all_effects_retired": all_effects_retired, "states": restored_reports,
            "remaining_unattached_effects": boundaries.last().unwrap().effects.iter().map(|effect|
                json!({"actor_id": format!("{:?}", effect.actor.id), "variant": effect.actor.variant,
                    "attached": effect.actor.data_attached, "qualified_owner": effect.qualified_owner})
            ).collect::<Vec<_>>(),
            "per_run_digest_and_published_boundary_equal_for_captured_states": true,
        }))?,
    )?;
    assert_eq!(
        captured_variants.len(),
        2,
        "each native effect must publish active owned sprites before capture; inspect {}",
        output.display()
    );
    assert!(
        warm_kick.is_some(),
        "ordinary completed reward must permit the second source kick"
    );
    assert!(
        boundaries.last().unwrap().effects.iter().next().is_none(),
        "first-kick owners and the repeated /9 owner must retire"
    );
    eprintln!(
        "PLAYTEST_PARTICLE_ACCEPT output={} ticks={}",
        output.display(),
        boundaries.len()
    );
    Ok(())
}
