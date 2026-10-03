//! Batch-2 USA authored operands and native actor-effect ownership.
//! The condition cases control main-motion state; they do not identify an
//! unnamed caller from the historical playtest. App tests cover cold LycoState.
use lycoris_core::{GameBuild, Tick};
use lycoris_engine::{
    actors::{ActorId, CreateOutcome},
    checkpoint::{SessionCheckpoint, WorldState},
    commands::DecodedCommand,
    complement::{AnimationRequest, ClipFacts, SwitchArm},
    condition::{ConditionContext, check_condition_with},
    defaults::ScriptDefaults,
    event_values::{EventValues, ScriptValues},
    flags::EventFlags,
    interpreter::{ConditionSlots, Interpreter, ScriptHost, ScriptSlot},
    pad::{CROSS, InputContext, Ps2PadState},
    placement::character_file,
    rng::EngineRandom,
    script::Cursor,
    session::{ActorParticlePresentation, ActorPosePresentation, PlaybackSession},
    wait::{TRIGGER_SLOTS, TriggerRecord},
    world::{EventAssets, NoAssets, PlaybackPolicy, World, WorldHost},
};
use lycoris_formats::evd::Script;
use lycoris_session_assets::SourceAssets;
use std::{collections::BTreeSet, io, path::PathBuf, sync::Arc};

fn source_path() -> io::Result<PathBuf> {
    std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))
}

fn command(payload: &[u8], offset: usize) -> io::Result<DecodedCommand> {
    let parsed = Script::parse_slice(payload, payload.len(), 65_536)?;
    DecodedCommand::from_instruction(&parsed.script.instruction(offset)?)
}

fn caller(character: u16, variant: u16, script: u32, payload: Arc<[u8]>) -> ScriptSlot {
    ScriptSlot {
        invocation: Arc::new(()),
        index: 0,
        defaults: ScriptDefaults {
            status: 0x42,
            character,
            variant,
            object_name: [0; 16],
        },
        values: ScriptValues {
            local: [0; 10],
            mode: 0,
        },
        script_number: script,
        payload: Some(payload),
        cursor: Cursor(None),
        word_2c: 0,
        last_signal: None,
        schedule_percent: 0.0,
        pause_mask: 0,
        triggers: [None; TRIGGER_SLOTS],
        float_slot: [0; 4],
        angle_slot: [0; 4],
    }
}

fn create(world: &mut World, character: u32, variant: u32) -> io::Result<ActorId> {
    match world.actors.create(
        character,
        variant,
        character_file(character, GameBuild::Usa),
        0,
    )? {
        CreateOutcome::Created(id) => Ok(id),
        other => Err(io::Error::other(format!(
            "controlled source actor: {other:?}"
        ))),
    }
}

fn main_motion(world: &mut World, actor: ActorId, index: u32) -> io::Result<()> {
    let anim = &mut world.actors.get_mut(actor).unwrap().anim;
    anim.stop();
    anim.set_animation(AnimationRequest {
        index,
        slot: 3,
        ..Default::default()
    })
    .map_err(io::Error::from)?;
    anim.switch(
        SwitchArm::NothingRunning,
        &ClipFacts {
            length: 100.0,
            ..Default::default()
        },
        1.0,
    )?;
    Ok(())
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn usa_parameter31_three_authored_forms_use_caller_and_owned_main_motion() -> io::Result<()> {
    let (mut assets, build, _) = SourceAssets::open(&source_path()?)?;
    assert_eq!(build, GameBuild::Usa);
    assets.prepare_map_for_script(754, &mut || false)?;
    let hero = assets
        .map_script(754, 101)?
        .ok_or_else(|| io::Error::other("USA map754/event101 absent"))?;
    let motion57 = assets
        .person_act_script_for_action(15, 7, 1, 2, Some(3))?
        .ok_or_else(|| io::Error::other("USA1221#7.1/2/3 absent"))?;
    let motion1 = assets
        .person_act_script_for_action(4, 7, 1, 2, Some(299))?
        .ok_or_else(|| io::Error::other("USA1210#7.1/2/299 absent"))?;
    let schedules = assets
        .person_schedule_assets()?
        .ok_or_else(|| io::Error::other("USA schedule185 absent"))?;
    for (person, offset, map) in [(15, 0x1d4, 504), (4, 0xd0, 560)] {
        let schedule = schedules
            .lists
            .get(&(person, 1))
            .ok_or_else(|| io::Error::other("USA schedule list1 absent"))?;
        let assign = command(schedule, offset)?;
        assert_eq!(assign.opcode, 0xc1);
        assert_eq!(assign.operands[0] & 0xffff, map);
    }
    for (payload, offset, bytes, character, variant, script, word0, index, inverted) in [
        (hero, 0xe4, 572, 1, 0, 101, 0x001f_26ac, 8, false),
        (motion57, 0xbc, 684, 15, 7, 3, 0x001f_0000, 57, true),
        (motion1, 0xac, 1404, 4, 7, 299, 0x001f_0000, 1, false),
    ] {
        assert_eq!(payload.len(), bytes);
        let condition = command(&payload, offset)?;
        assert_eq!(condition.opcode, 2);
        let id = (condition.operands[0] >> 24) as u8;
        assert_eq!(id & 0x7f, 7);
        assert_eq!(id & 0x80 != 0, inverted);
        assert_eq!(&condition.operands[1..3], &[word0, index]);
        let slots = [caller(character, variant, script, payload)];
        let view = ConditionSlots::new(&slots, 0).with_inversion(inverted);
        let mut world = World::new(build, PlaybackPolicy::default());
        world.slot_defaults = (99, 3); // The current caller's defaults must win.
        let actor = create(&mut world, u32::from(character), u32::from(variant))?;
        let mut flags = EventFlags::from_words([0; 256]);
        flags.set(0, false);
        let mut values = EventValues { global: [0; 256] };
        for owned in [index + 1, index] {
            main_motion(&mut world, actor, owned)?;
            world
                .actors
                .get_mut(actor)
                .unwrap()
                .anim
                .set_animation(AnimationRequest {
                    index: index + 2,
                    slot: 3,
                    ..Default::default()
                })
                .map_err(io::Error::from)?;
            let mut no_random = || panic!("parameter31 cannot consume RNG");
            let mut context = ConditionContext {
                flags: &flags,
                values: &mut values,
                slot: Some(&slots[0].values),
                random: &mut no_random,
            };
            let mut host = WorldHost {
                world: &mut world,
                assets: &mut assets,
            };
            let outcome = check_condition_with(
                id,
                condition.condition_payload(1)?,
                &mut context,
                &mut |base, first, second| host.condition_base(base, first, second, &view),
            );
            assert!(
                outcome.diagnostic.is_none(),
                "the native form must be answered without SC17 fallback"
            );
            assert_eq!((outcome.left, outcome.right), (owned as i32, index as i32));
            assert_eq!(outcome.result, (owned == index) != inverted);
        }
        let saved = WorldState::capture(&world);
        world.actors.get_mut(actor).unwrap().anim.stop();
        saved.restore(&mut world)?;
        assert_eq!(
            WorldHost {
                world: &mut world,
                assets: &mut NoAssets
            }
            .character_parameter(u32::from(character), u32::from(variant), 31, None),
            Some(index)
        );
        eprintln!(
            "SC17_SOURCE character={character}/{variant} script={script} offset={offset:#x} operand={word0:#010x}/{index} inverted={inverted} current-main={index}"
        );
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
struct EffectSample {
    actor: ActorId,
    variant: u8,
    motion: Option<u32>,
    pending: bool,
    engines: Vec<(usize, u32, usize)>,
    owner: Option<ActorParticlePresentation>,
    pose: Option<ActorPosePresentation>,
    sprites: Vec<lycoris_engine::particles::SpriteElement>,
}

fn item_count(session: &PlaybackSession) -> u8 {
    let seed = session.world().session_seed.as_ref().unwrap();
    seed.state
        .people
        .get(u32::from(seed.state.config.current_character()))
        .unwrap()
        .inventory
        .search(856, 0)
        .map_or(0, |(_, row)| row.quantity())
}

fn digest_witness(session: &mut PlaybackSession) -> io::Result<[String; 3]> {
    let lease = session
        .latest()
        .ok_or_else(|| io::Error::other("USA Run has no digest witness picture"))?;
    Ok([
        session.world().seeded_digest("USA-boundary-world".into()),
        session
            .interpreter()
            .signal_digest("USA-boundary-signals".into()),
        lease.snapshot().digest(),
    ])
}

fn sample(session: &mut PlaybackSession) -> io::Result<Vec<EffectSample>> {
    let lease = session
        .latest()
        .ok_or_else(|| io::Error::other("USA Run has no published picture"))?;
    let snapshot = lease.snapshot();
    let mut samples = Vec::new();
    for actor in session
        .world()
        .actors
        .iter()
        .filter(|actor| actor.number == 4013 && [0, 9].contains(&(actor.packed as u8)))
    {
        if !actor.data_attached {
            continue;
        }
        let owner = session
            .world()
            .actor_particle_owners
            .iter()
            .find(|owner| owner.actor == actor.id)
            .expect("native handler attachment installs an owner before life polling");
        assert!(!owner.particle_tree_refused);
        assert_eq!((owner.disk.0, owner.selector), (2139, Some(1)));
        assert_eq!(
            owner
                .pack
                .as_ref()
                .expect("actual USA4013 has a qualified tree")
                .tree
                .len(),
            3
        );
        let engines = owner
            .emitters
            .iter()
            .map(|&emitter| session.world().particles.emitters[emitter].engine)
            .collect::<BTreeSet<_>>();
        let pending = session
            .world()
            .particles
            .any_drawn_for_emitters(&owner.emitters)
            .expect("every source engine is owned");
        samples.push(EffectSample {
            actor: actor.id,
            variant: actor.packed as u8,
            motion: actor.anim.running().map(|motion| motion.index),
            pending,
            engines: engines
                .iter()
                .map(|&index| {
                    let engine = &session.world().particles.engines[index];
                    (index, engine.drawn_count, engine.pool.live())
                })
                .collect(),
            owner: snapshot
                .particle_actors
                .iter()
                .find(|owner| owner.actor == actor.id)
                .cloned(),
            pose: snapshot
                .poses
                .iter()
                .find(|pose| pose.actor == actor.id)
                .cloned(),
            sprites: snapshot
                .sprites
                .iter()
                .filter(|sprite| engines.contains(&sprite.engine))
                .copied()
                .collect(),
        });
    }
    Ok(samples)
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn usa_event202_first_window_card_cursor_seek_preserves_opening_boundary() -> io::Result<()> {
    let mut session = super::person_interaction::start_near_at_with_accuracy(
        Some([-3010.0, 782.0, -1833.0]),
        Some(121),
        8 * 3600 * 60,
        Some(1),
        0.0,
        lycoris_engine::accuracy::AccuracyPolicy::Preview,
    )?;
    for _ in 0..240 {
        session.run()?;
    }
    assert!(
        !session
            .world()
            .messages
            .windows
            .processes()
            .iter()
            .any(|window| window.id == 24)
    );
    let mut pad = Ps2PadState::default();
    let mut trace = Vec::new();
    let mut previous = (
        session.tick(),
        session.last_digest().to_owned(),
        session.world().messages.windows.card_cursors().to_vec(),
        session.world().talk.snapshot.windows.card_cursors.clone(),
    );
    let mut opening_tick = None;
    for local in 0..900 {
        pad.sample(true, if local == 0 { CROSS } else { 0 }, [128; 4], [0; 12]);
        session.set_pad_state(pad);
        let outcome = session.run()?;
        let current = (
            session.tick(),
            outcome.digest,
            session.world().messages.windows.card_cursors().to_vec(),
            session.world().talk.snapshot.windows.card_cursors.clone(),
        );
        if opening_tick.is_some() {
            trace.push(current);
            break;
        }
        if session
            .world()
            .messages
            .windows
            .processes()
            .iter()
            .any(|window| window.id == 24)
        {
            opening_tick = Some(session.tick());
            trace.push(previous.clone());
            trace.push(current);
        } else {
            previous = current;
        }
    }
    assert_eq!(trace.len(), 3, "authored reward must open its actual card");
    assert_eq!(Some(trace[1].0), opening_tick);
    assert_eq!(trace[0].0.0 + 1, trace[1].0.0);
    assert_eq!(trace[1].0.0 + 1, trace[2].0.0);
    assert!(trace[0].2.iter().all(|cursor| cursor.window != 24));
    assert!(trace[2].2.iter().any(|cursor| cursor.window == 24));
    assert!(trace[2].3.iter().any(|cursor| cursor.window == 24));
    for (tick, digest, cursors, published) in trace {
        let seek = session.seek(tick, |_| false)?;
        eprintln!(
            "LC01_WINDOW_SEEK tick={} from={} original_card={cursors:?} replayed_card={:?} original_published={published:?} replayed_published={:?}",
            tick.0,
            seek.from.0,
            session.world().messages.windows.card_cursors(),
            session.world().talk.snapshot.windows.card_cursors
        );
        assert_eq!(
            session.world().messages.windows.card_cursors(),
            cursors,
            "actual card cursor owner at source opening tick{}",
            tick.0
        );
        assert_eq!(
            session.world().talk.snapshot.windows.card_cursors,
            published,
            "published card cursor at source opening tick{}",
            tick.0
        );
        assert_eq!(
            session.last_digest(),
            digest,
            "complete original source digest at opening tick{}",
            tick.0
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn usa_event202_both_particle_targets_publish_restore_and_retire_at_native_life_boundary()
-> io::Result<()> {
    let (mut assets, build, _) = SourceAssets::open(&source_path()?)?;
    assert_eq!(build, GameBuild::Usa);
    assets.prepare_map_for_script(121, &mut || false)?;
    let payload = assets
        .map_script(121, 202)?
        .ok_or_else(|| io::Error::other("USA327/2~0/202 absent"))?;
    for (offset, target, motion) in [(0xc0, 0x0009_0fad, 1), (0x284, 9953, 4)] {
        let select = command(&payload, offset)?;
        assert_eq!(select.opcode, 0x23);
        assert_eq!(
            select.operands,
            [
                target,
                if target == 9953 { 1 } else { 7 },
                0x0400_0000 | motion
            ]
        );
    }
    for (offset, target) in [(0xd0, 0x0009_0fad), (0x254, 9953)] {
        let life = command(&payload, offset)?;
        assert_eq!((life.opcode, life.argument), (0x35, 0x11));
        assert_eq!(life.operands, [target, 0x12, 0, 0]);
    }
    let mut session = super::person_interaction::start_near_at_with_accuracy(
        Some([-3010.0, 782.0, -1833.0]),
        Some(121),
        8 * 3600 * 60,
        Some(1),
        0.0,
        lycoris_engine::accuracy::AccuracyPolicy::Preview,
    )?;
    for _ in 0..240 {
        session.run()?;
    }
    assert_eq!(session.world().map.displayed, Some(121));
    let common_model = session
        .world()
        .model_resources
        .model(lycoris_engine::model_resources::Key {
            character: 4013,
            selector: 1,
        })
        .expect("native field boot preloads common effect model4013/1");
    assert_ne!(common_model.file.status & 0x10, 0);
    assert_ne!(common_model.references & 0x8000_0000, 0);
    let common_animation = session
        .world()
        .model_resources
        .animation(lycoris_engine::model_resources::Key {
            character: 4013,
            selector: 0x1401,
        })
        .expect("native field boot preloads common effect animation1401");
    // USA GetCharaAnimationData2AB974 accepts file/decode mask54; unlike
    // models, the direct common animation does not require development bit10.
    assert_ne!(common_animation.file.status & 0x54, 0);
    assert!(
        common_animation
            .file
            .data
            .as_ref()
            .is_some_and(|data| !data.is_empty())
    );
    assert_ne!(common_animation.references & 0x8000_0000, 0);
    let start = session.tick();
    let before = item_count(&session);
    let mut pad = Ps2PadState::default();
    let mut trace = Vec::new();
    let mut checkpoints = Vec::new();
    let mut seen = [false; 2];
    let mut active = [false; 2];
    let mut deleted = [false; 2];
    let mut warm_kick = None;
    let mut first_attached_9 = false;
    let mut repeated_9 = None;
    let mut repeated_9_tail = None;
    let mut repeated_9_retired = false;
    let mut reward_confirmed = false;
    let mut previous = Vec::<EffectSample>::new();
    for tick in 0..900 {
        let ready_for_warm = active == [true; 2]
            && deleted == [true; 2]
            && warm_kick.is_none()
            && item_count(&session) == before + 1
            && session.world().input_context() == InputContext::Overworld
            && !session.interpreter().flags.get(0)
            && !session
                .world()
                .messages
                .windows
                .processes()
                .iter()
                .any(|window| window.id == 24)
            && !session
                .interpreter()
                .slots()
                .iter()
                .any(|slot| slot.live() && slot.script_number == 202);
        let confirm_reward = !reward_confirmed
            && item_count(&session) == before + 1
            && session.world().input_context() == InputContext::Menus
            && session
                .world()
                .messages
                .windows
                .processes()
                .iter()
                .any(|window| {
                    window.id == 24
                        && matches!(
                            &window.state,
                            lycoris_engine::message::window::WindowProcessState::FieldItemGet(state)
                                if state.phase == lycoris_engine::message::field_item_get::ItemGetPhase::Active
                        )
                });
        let cross = tick == 0 || confirm_reward || ready_for_warm;
        if confirm_reward {
            reward_confirmed = true;
            eprintln!(
                "LC01_SOURCE reward_window_Cross_tick={}",
                session.tick().0 + 1
            );
        }
        if ready_for_warm {
            let model = session
                .world()
                .model_resources
                .model(lycoris_engine::model_resources::Key {
                    character: 4013,
                    selector: 1,
                })
                .expect("first authored effect keeps its shared ready model");
            assert_ne!(model.file.status & 0x10, 0);
            warm_kick = Some(Tick(session.tick().0 + 1));
            eprintln!(
                "LC01_SOURCE warm_Cross_tick={} ready_model_status={:#x}",
                session.tick().0 + 1,
                model.file.status
            );
        }
        pad.sample(true, if cross { CROSS } else { 0 }, [128; 4], [0; 12]);
        session.set_pad_state(pad);
        let outcome = session.run()?;
        if warm_kick.is_none() {
            for actor in session
                .world()
                .actors
                .iter()
                .filter(|actor| actor.number == 4013 && actor.packed & 255 == 9)
            {
                assert!(
                    actor.data_attached,
                    "the first authored /9 attach uses the native field preload"
                );
                first_attached_9 = true;
            }
        }
        let current = sample(&mut session)?;
        for effect in &current {
            let slot = usize::from(effect.variant == 9);
            seen[slot] = true;
            let drawn_live = effect.pending
                && effect.engines.iter().any(|(_, _, live)| *live > 0)
                && !effect.sprites.is_empty();
            let mut capture_boundary = false;
            if effect.variant == 9 && warm_kick.is_some() && drawn_live {
                assert!(effect.owner.as_ref().is_some_and(|owner| owner.drawn));
                if repeated_9.is_none() {
                    assert_eq!(effect.motion, Some(1));
                    assert_eq!(
                        effect
                            .pose
                            .as_ref()
                            .and_then(|pose| pose.clip)
                            .map(|clip| (clip.kind(), clip.index)),
                        Some((5, 1)),
                        "the repeated impact must first run its native clip1"
                    );
                    repeated_9 = Some(effect.actor);
                    capture_boundary = true;
                    eprintln!(
                        "LC01_SOURCE repeated_9_active_tick={} actor={:?}",
                        session.tick().0,
                        effect.actor
                    );
                } else {
                    assert_eq!(repeated_9, Some(effect.actor));
                }
                // PlayCharacterEffect installs separate animation and particle
                // predicates. Ordinary Main Stop clears the running request;
                // its own drawn particle tail must still hold this actor alive.
                if effect.motion.is_none() && repeated_9_tail.is_none() {
                    assert!(
                        session
                            .world()
                            .actors
                            .get(effect.actor)
                            .unwrap()
                            .anim
                            .next_parked()
                            .is_none()
                    );
                    repeated_9_tail = Some(session.tick());
                    capture_boundary = true;
                    eprintln!(
                        "LC01_SOURCE repeated_9_stopped_main_tail_tick={} actor={:?} drawn_live={:?}",
                        session.tick().0,
                        effect.actor,
                        effect.engines
                    );
                }
            }
            if drawn_live && !active[slot] {
                assert_eq!(effect.motion, Some(if effect.variant == 9 { 1 } else { 4 }));
                assert!(effect.owner.as_ref().is_some_and(|owner| owner.drawn));
                active[slot] = true;
                capture_boundary = true;
            }
            if capture_boundary {
                let checkpoint = SessionCheckpoint::capture(
                    session.generation(),
                    session.interpreter(),
                    session.world(),
                    &outcome.digest,
                );
                let digest = session
                    .world()
                    .seeded_digest("USA-active4013-checkpoint".into());
                let mut restored_world = World::new(build, session.world().policy.clone());
                let mut restored_scripts =
                    Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(0));
                checkpoint.restore(&mut restored_scripts, &mut restored_world)?;
                assert_eq!(
                    restored_world.seeded_digest("USA-active4013-checkpoint".into()),
                    digest
                );
                assert_eq!(
                    restored_scripts.random.state(),
                    session.interpreter().random.state()
                );
                assert_eq!(
                    restored_world
                        .actors
                        .get(effect.actor)
                        .unwrap()
                        .anim
                        .running()
                        .map(|motion| motion.index),
                    effect.motion,
                    "checkpoint retains running or stopped Main independently of its live particle tail"
                );
                assert_eq!(
                    restored_world
                        .actors
                        .get(effect.actor)
                        .unwrap()
                        .anim
                        .next_parked(),
                    session
                        .world()
                        .actors
                        .get(effect.actor)
                        .unwrap()
                        .anim
                        .next_parked()
                );
                let owner = restored_world
                    .actor_particle_owners
                    .iter()
                    .find(|owner| owner.actor == effect.actor)
                    .unwrap();
                assert_eq!(
                    restored_world
                        .particles
                        .any_drawn_for_emitters(&owner.emitters),
                    Some(true)
                );
                assert!(owner.emitters.iter().any(|&emitter| {
                    restored_world.particles.engines
                        [restored_world.particles.emitters[emitter].engine]
                        .pool
                        .live()
                        > 0
                }));
                let mut original_sprites = Vec::new();
                let mut restored_sprites = Vec::new();
                session
                    .world()
                    .particles
                    .world_sprite_elements(usize::MAX, &mut original_sprites);
                restored_world
                    .particles
                    .world_sprite_elements(usize::MAX, &mut restored_sprites);
                assert_eq!(restored_sprites, original_sprites);
                let trigger = TriggerRecord {
                    kind: 6,
                    flags: 0x80,
                    payload: 4013 | (u32::from(effect.variant) << 16),
                    ..Default::default()
                };
                assert_eq!(
                    WorldHost {
                        world: &mut restored_world,
                        assets: &mut NoAssets
                    }
                    .check_trigger(trigger),
                    Some(true)
                );
                checkpoints.push((session.tick(), effect.variant, current.clone()));
            }
        }
        for effect in &previous {
            if !current.iter().any(|next| next.actor == effect.actor) {
                let slot = usize::from(effect.variant == 9);
                deleted[slot] = true;
                if repeated_9 == Some(effect.actor) {
                    repeated_9_retired = true;
                }
                assert!(
                    !effect.pending,
                    "life must poll the preceding settled procedure count before deletion"
                );
                assert!(
                    !session
                        .world()
                        .actor_particle_owners
                        .iter()
                        .any(|owner| owner.actor == effect.actor)
                );
                assert!(
                    !session
                        .world()
                        .particle_owners
                        .iter()
                        .any(|owner| owner.actor == effect.actor)
                );
                eprintln!(
                    "LC01_SOURCE target=4013/{} deleted_tick={} preceding_drawn_live={:?}",
                    effect.variant,
                    session.tick().0,
                    effect.engines
                );
            }
        }
        previous = current.clone();
        trace.push((
            session.tick(),
            outcome.digest,
            current,
            digest_witness(&mut session)?,
        ));
        if active == [true; 2] && deleted == [true; 2] && repeated_9_retired {
            break;
        }
    }
    assert_eq!(seen, [true; 2]);
    assert!(
        first_attached_9,
        "the first authored /9 must attach to the native common field preload"
    );
    assert!(
        warm_kick.is_some(),
        "the completed reward must permit a second authored pad kick"
    );
    assert!(repeated_9.is_some() && repeated_9_retired);
    assert!(
        repeated_9_tail.is_some(),
        "the repeated impact must retain its drawn live particles after Main stops"
    );
    assert_eq!(
        item_count(&session),
        before + 1,
        "the original one-time reward remains one award across both kicks"
    );
    assert_eq!(
        active, [true; 2],
        "both authored targets must publish actual live owned sprites"
    );
    assert_eq!(
        deleted, [true; 2],
        "both finite native lifetimes must delete"
    );
    assert!(
        !session
            .world()
            .preview_limitations
            .counts()
            .keys()
            .any(|key| key.starts_with("LC01:"))
    );
    let end = session.tick();
    let final_digest = session.last_digest().to_owned();
    for (tick, variant, expected) in checkpoints {
        session.seek(tick, |_| false)?;
        assert_eq!(
            sample(&mut session)?,
            expected,
            "seek restores source4013/{variant} at owned boundary tick{}",
            tick.0
        );
        assert_eq!(
            session.last_digest(),
            trace.iter().find(|(at, _, _, _)| *at == tick).unwrap().1,
            "owned source checkpoint digest at tick{}",
            tick.0
        );
        for (next_tick, digest, expected, witnesses) in
            trace.iter().filter(|(at, _, _, _)| *at > tick)
        {
            let outcome = session.run()?;
            assert_eq!(outcome.tick, *next_tick);
            assert_eq!(
                outcome.digest, *digest,
                "restored source4013/{variant} future from tick{} at tick{}",
                tick.0, next_tick.0
            );
            assert_eq!(sample(&mut session)?, *expected);
            assert_eq!(digest_witness(&mut session)?, *witnesses);
        }
        assert_eq!(session.tick(), end);
        assert_eq!(session.last_digest(), final_digest);
    }
    // Continue the recorded native inputs from one restored boundary. Every
    // Run is compared; the independent first-window regression also scrubs
    // its opening boundary directly.
    session.seek(start, |_| false)?;
    for (tick, digest, expected, witnesses) in &trace {
        let outcome = session.run()?;
        assert_eq!(
            outcome.tick, *tick,
            "recorded continuation advances exactly one Run"
        );
        let actual = digest_witness(&mut session)?;
        assert_eq!(
            session.last_digest(),
            digest,
            "recorded source continuation tick{}: world expected={} actual={}; signals expected={} actual={}; publication expected={} actual={}",
            tick.0,
            witnesses[0],
            actual[0],
            witnesses[1],
            actual[1],
            witnesses[2],
            actual[2]
        );
        assert_eq!(
            &sample(&mut session)?,
            expected,
            "replayed own pools/pose/sprites at tick{}",
            tick.0
        );
    }
    assert_eq!(session.tick(), end);
    assert_eq!(session.last_digest(), final_digest);
    eprintln!(
        "LC01_SOURCE replayed_boundaries={} start={} end={}",
        trace.len(),
        start.0,
        end.0
    );
    Ok(())
}
