//! Production combat playback against the original USA source. The entry EVD
//! is a declared test scenario using ordinary Command16/17/0A. Every battle
//! script, model, animation, attack, AI program and result window comes from
//! the disc through the same provider and session used by the application.
#[path = "combat_countdown/tests.rs"]
mod countdown;
#[path = "combat_flee/tests.rs"]
mod flee;

use lycoris_core::GameBuild;
use lycoris_engine::{
    combat::{
        runtime::BattlePhase,
        tactics_presentation::{TacticsMode, TacticsPanel, TacticsRow},
    },
    flags::EventFlags,
    pad::{CIRCLE, CROSS, DOWN, L1, Ps2PadState},
    rng::EngineRandom,
    session::{
        DiscoveryLimits, EventEntry, LAYOUT_VERSION, PlaybackSession, PreparedEvent,
        PreparedIdentity, SessionOptions,
    },
    world::EventAssets,
};
use lycoris_session_assets::SourceAssets;
use std::{io, path::Path, sync::Arc};

// Fresh R1's qualified field entry is754 (profile_init / title_seed), while
// Command16 below selects arena241 only for the battle. The native field saver
// records the attached field, rather than retaining a stale config map.
const STARTING_FIELD_MAP: u16 = 754;

fn command(words: &mut Vec<u32>, opcode: u8, argument: u8, operands: &[u32]) {
    words.push(u32::from(opcode) | ((operands.len() as u32) << 8) | (u32::from(argument) << 16));
    words.extend_from_slice(operands);
}

fn scenario() -> Arc<[u8]> {
    outcome_scenario([2, 3, 6])
}

fn outcome_scenario(finish: [u8; 3]) -> Arc<[u8]> {
    let mut words = vec![0x0144_5645, 0, 0];
    // Supplied capture's arena241, with the original level1 Bitty Ant1008.
    // This declared encounter suits fresh R1 Jack and keeps native victory,
    // defeat and escape observable without modifying any combat state.
    let codes = u32::from(finish[0]) | (u32::from(finish[1]) << 8) | (u32::from(finish[2]) << 16);
    let mut settings = vec![241 | (1 << 16), 0, codes];
    settings.extend(finish.into_iter().filter(|code| *code != 0).map(|_| 0));
    settings.extend_from_slice(&[1, 0, 0]);
    command(&mut words, 0x16, 0, &settings);
    command(&mut words, 0x17, 1, &[1, 150, 0, 0x10]);
    // Command17's second placement word bits16..23 select MODEL3, which
    // matches Bitty Ant's sole battle animation alias00C0 (kind3/list1).
    command(&mut words, 0x17, 1, &[1008, 151, 3 << 16, 0x11]);
    command(&mut words, 0x0a, 6, &[]);
    command(&mut words, 0, 0, &[]);
    words
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>()
        .into()
}

fn start() -> io::Result<PlaybackSession> {
    start_outcome(scenario(), None, false)
}

/// The scenario declares its starting persistent loadout before session entry.
/// Every action and outcome thereafter runs through production owners.
fn start_outcome(
    entry: Arc<[u8]>,
    jack_hp: Option<i32>,
    flee_balls: bool,
) -> io::Result<PlaybackSession> {
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let path = Path::new(&path);
    let (mut assets, build, revision) = SourceAssets::open(path)?;
    assert_eq!(build, GameBuild::Usa);
    let (mut seed, report) = assets.session_initializer_assets()?.fresh_r1_executed()?;
    assert!(report.finished);
    let ready = seed.ready_mut().unwrap();
    assert_eq!(ready.entry.active_map, Some(u32::from(STARTING_FIELD_MAP)));
    let state = &mut ready.state;
    state.config.set_current_character(1);
    state.config.set_party([1, 0, 0, 0, 0]);
    state.config.set_field_map_and_stand(STARTING_FIELD_MAP, 0);
    // Enter the declared event through native CGame startup, which owns the
    // application pause inputs and installs real field/camp tasks first.
    state.config.set_startup_script(500, 1);
    if let Some(hp) = jack_hp {
        state.people.get_mut(1).unwrap().prefix_mut()[..4].copy_from_slice(&hp.to_le_bytes());
    }
    if flee_balls {
        // Item866's USA parameter row is Flee Ball (SE907A), not a test-only
        // escape operation. Keep multiple charges for its native RNG refusal.
        let items = lycoris_formats::item_parameters::ItemParameters::parse(
            &ready.resources.item_parameters,
            1024,
        )?;
        assert_eq!(
            state
                .people
                .get_mut(1)
                .unwrap()
                .inventory
                .set_possession_item(&items, 866, 8)?,
            0
        );
    }
    let mut prepared = PreparedEvent::discover_with_files(
        PreparedIdentity {
            source_revision: revision,
            build,
            semantic_version: env!("CARGO_PKG_VERSION"),
            layout_version: LAYOUT_VERSION,
        },
        EventEntry {
            file: 500,
            script: 1,
            mode: 1,
            schedule_percent: 0.0,
        },
        entry,
        DiscoveryLimits::default(),
        |entry| match (entry.map, entry.mode) {
            (Some(map), 3) => assets.map_script(map, entry.script),
            (_, 1) => assets.event_script(entry.file.unwrap_or(500), entry.script),
            _ => Ok(None),
        },
    )?;
    prepared.add_map_dependency(241);
    prepared.add_map_dependency(u32::from(STARTING_FIELD_MAP));
    assets.prepare_script_resource_metadata()?;
    assets.prewarm(&prepared.dependencies, || false)?;
    let mut options = SessionOptions::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    );
    options.policy.accuracy = lycoris_engine::accuracy::AccuracyPolicy::Strict;
    options.policy.preload_trigger_map = false;
    options.policy.message_auto_advance = true;
    options.policy.window_auto_confirm = Some(30);
    options.checkpoints.interval = 60;
    let session = PlaybackSession::start_field(prepared, Box::new(assets), options, &seed)?;
    assert!(session.world().application.installed);
    assert!(session.world().global_visual.source_qualified_host_aa());
    assert!(!session.world().global_visual.source_qualified_video());
    Ok(session)
}

fn step(session: &mut PlaybackSession, pad: &mut Ps2PadState, buttons: u16) -> io::Result<()> {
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
    session.run().map_err(|error| {
        io::Error::other(format!(
            "tick {} phase {:?}: {error}",
            session.tick().0,
            session
                .world()
                .battle
                .runtime
                .as_ref()
                .map(|runtime| runtime.phase())
        ))
    })?;
    if let Some(fault) = session.accuracy_stop() {
        return Err(io::Error::other(format!("combat stopped: {fault:?}")));
    }
    // A missing owner is fatal at the Run which emits it, before settlement.
    verify_combat_diagnostics(session)?;
    Ok(())
}

pub(super) fn verify_combat_diagnostics(session: &PlaybackSession) -> io::Result<()> {
    for diagnostic in session.diagnostics() {
        let unsupported = diagnostic.code == "accuracy.preview.fallback"
            || diagnostic.code.contains("unimplemented")
            || diagnostic.code.ends_with(".unowned");
        if unsupported {
            return Err(io::Error::other(format!(
                "combat reached an unqualified consumer: {diagnostic:?}"
            )));
        }
    }
    Ok(())
}

fn log_combat_actors(session: &PlaybackSession) {
    let world = session.world();
    let flee_remaining = world
        .session_seed
        .as_ref()
        .and_then(|seed| seed.state.people.get(1))
        .and_then(|person| person.inventory.search(866, 0))
        .map(|(_, item)| item.quantity());
    eprintln!(
        "combat item gates: config8001={} flee866_remaining={flee_remaining:?} tactics_mode={:?}",
        session.interpreter().flags.get(8001),
        world
            .battle
            .presentation
            .tactics
            .as_ref()
            .map(|manager| manager.mode),
    );
    for slot in session
        .interpreter()
        .slots()
        .iter()
        .filter(|slot| slot.live() && slot.mode() == 2 && slot.script_number == 8)
    {
        eprintln!(
            "combat item script8: slot={} actor={}/{} cursor={:?}",
            slot.index, slot.defaults.character, slot.defaults.variant, slot.cursor
        );
    }
    let results = world.battle.presentation.results.as_ref().map(|manager| {
        (
            manager.state,
            manager.result,
            manager.shown,
            manager.stopped,
            manager.pending_frame,
            manager.framing,
            manager.elapsed_exp,
            manager.total_exp,
        )
    });
    eprintln!(
        "combat owners: result=0x{:04x} tasks={:?} flags174=0x{:02x} flags176=0x{:02x} pause={} results(state,result,shown,stopped,pending,framing,exp,total)={results:?} field_boot={:?} field_return={:?}",
        world.battle.result_word,
        world.application.records,
        world.application.flags_174,
        world.application.flags_176,
        world.application.battle_tactics_pause_byte,
        world.battle.field_boot,
        world.battle.field_return,
    );
    let models = world
        .model_resources
        .models()
        .iter()
        .filter(|node| node.file.status & 0xf != 0)
        .map(|node| (node.key, node.file.status, node.references))
        .take(16)
        .collect::<Vec<_>>();
    let animations = world
        .model_resources
        .animations()
        .iter()
        .map(|node| (node.key, node.file.status, node.references))
        .take(16)
        .collect::<Vec<_>>();
    let attachments = world
        .actors
        .iter()
        .filter(|actor| {
            actor.model_load != lycoris_engine::actors::ModelLoadState::Idle
                || actor.shared_model_load.unwrap_or(0) != 0
        })
        .map(|actor| (actor.number, actor.model_load, actor.shared_model_load))
        .take(16)
        .collect::<Vec<_>>();
    let backgrounds = world
        .map
        .slots
        .slots()
        .iter()
        .map(|slot| (slot.map, slot.status))
        .collect::<Vec<_>>();
    eprintln!(
        "combat loading: model_idle={:?} busy_models={models:?} animations={animations:?} attachments={attachments:?} backgrounds={backgrounds:?} textures={}/{}",
        world.model_reads_idle,
        world.battle.sources.ready_textures.len(),
        world.battle.sources.textures.len(),
    );
    for character in &session.world().battle.characters {
        let plugin = &session.world().battle.plugins[&character.actor];
        let actor = session.world().actors.get(character.actor).unwrap();
        let target_distance = character.target.and_then(|target| {
            let target = session.world().battle.character(target)?;
            Some(
                character
                    .position
                    .into_iter()
                    .zip(target.position)
                    .map(|(a, b)| (a - b).powi(2))
                    .sum::<f32>()
                    .sqrt(),
            )
        });
        let motion = actor.anim.running().map(|motion| {
            (
                motion.index,
                motion.slot,
                motion.behaviour,
                motion.repeats,
                motion.play_speed,
            )
        });
        let attack = character.current_attack.as_ref().map(|attack| {
            (
                attack.damage.attack_class,
                attack.collision_attribute,
                attack.stop_range,
                attack.reach,
                attack.attack_angle,
            )
        });
        eprintln!(
            "combat actor {}/{}: attached={} loader={}/{} action={} param={} ai={} plugins={:?} field_attached={} hidden={} halt={} model={:?}/{:?}",
            character.order.character,
            character.order.instance,
            character.attach_status,
            plugin.loader_status,
            plugin.loader_action_stage,
            plugin.action_status,
            plugin.parameter_status,
            plugin.ai_aux.stage,
            plugin.ids,
            actor.data_attached,
            actor.render.no_render,
            actor.halt_mask,
            actor.model_load,
            actor.shared_model_load
        );
        eprintln!(
            "combat action {}/{}: hp={}/{} kind={} public={} attack_phase={} attack_index={} target={:?} attack_target={:?} position={:?} yaw={} distance={target_distance:?} plugin_attached={}",
            character.order.character,
            character.order.instance,
            character.hp,
            character.hp_max,
            character.action.kind,
            character.action.public_status(),
            character.action.attack_phase,
            character.action.attack_index,
            character.target,
            character.action.attack_target,
            character.position,
            character.yaw,
            plugin.attached,
        );
        let private = actor.animation.script.current_slot().map(|slot| {
            (
                slot.script_number,
                slot.cursor,
                actor.animation.script.next_frame(),
            )
        });
        eprintln!(
            "combat item {}/{}: item={:?} item_state={} private(script,cursor,next_frame)={private:?}",
            character.order.character,
            character.order.instance,
            character.action.item,
            character.action.item_state,
        );
        eprintln!(
            "combat target facts {}/{}: team={} live={} hp_writable={} targetable={} untargetable={} effect5d={} held_by={:?}",
            character.order.character,
            character.order.instance,
            character.team,
            character.live(),
            character.hp_writable,
            character.targetable(),
            character.action.untargetable,
            character.has_effect(0x5d),
            character.held_by,
        );
        eprintln!(
            "combat animation {}/{}: motion(index,slot,behaviour,repeats,speed)={motion:?} counter={} flags={:#04x} direct_count={} serial={} processor={:?} active_slot={} status={} halt={:#04x} source={:?}",
            character.order.character,
            character.order.instance,
            actor.anim.counter(),
            actor.anim.flags(),
            actor.animation.direct_motion_count,
            actor.animation.script_reset,
            actor.animation.motion_processor,
            actor.animation.motion_active_slot,
            actor.animation.motion_status,
            actor.animation.halt_flags_90,
            actor.animation.clip.map(|clip| clip.to_string()),
        );
        eprintln!(
            "combat movement {}/{}: request={:?} result={:?} approach={:?} detours={} direction_difference={} rotation_time={} floor_attribute={:#010x} collision_attribute={:#010x} ap_index={} ap(class,collision,stop,reach,angle)={attack:?}",
            character.order.character,
            character.order.instance,
            plugin.movement.request,
            plugin.movement.result,
            plugin.approach_result,
            plugin.movement.detour_count,
            plugin.direction_difference,
            character.action.rotation_time,
            actor.floor.attribute,
            character.collision.attribute,
            plugin.attack_parameter,
        );
        let collision = &actor.animation.collision_fields;
        let volumes = collision
            .volumes()
            .iter()
            .take(8)
            .map(|words| ([words[0], words[1], words[2]].map(f32::from_bits), words[3]))
            .collect::<Vec<_>>();
        eprintln!(
            "combat RTA {}/{}: installed={} nodes={} volumes={} range={} angle={} first_extents_and_tags={volumes:?}",
            character.order.character,
            character.order.instance,
            collision.installed(),
            collision.layout().nodes.len(),
            collision.volumes().len(),
            character.collision.attack_range,
            character.collision.attack_angle,
        );
        if let Some(ai) = &plugin.ai {
            eprintln!(
                "combat AI {}/{}: algorithm={:?} initialized={} control_mode={} mode={} stage={} paused={} halted={} flow={:?} elapsed={} timer={:?} fault={:?}",
                character.order.character,
                character.order.instance,
                plugin.ai_aux.algorithm,
                ai.initialized(),
                plugin.modes[0],
                plugin.ai_aux.mode,
                plugin.ai_aux.stage,
                plugin.ai_aux.paused,
                ai.halted(),
                ai.flow(),
                ai.elapsed_frames(),
                ai.timer_register(),
                ai.fault(),
            );
        }
    }
}

#[test]
#[ignore = "requires original USA ISO through LYCORIS_GAME_PATH"]
fn usa_native_combat_reaches_control_and_resolves_real_attacks() -> io::Result<()> {
    let mut session = start()?;
    let mut pad = Ps2PadState::default();
    let mut previous = None;
    let mut controlled = false;
    let mut control_tick = None;
    let mut before_hp = None;
    let mut damaged = false;
    let initial = session
        .world()
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(1)
        .unwrap();
    let initial_rewards = (lycoris_engine::experience::total(initial), initial.money());
    for run in 0..3600 {
        let phase = session
            .world()
            .battle
            .runtime
            .as_ref()
            .map(|runtime| runtime.phase());
        if phase != previous {
            eprintln!("combat tick {}: {phase:?}", session.tick().0);
            previous = phase;
        }
        let early_control = controlled
            && control_tick.is_some_and(|tick: lycoris_core::Tick| session.tick().0 - tick.0 < 180);
        if run != 0 && (run % 120 == 0 || early_control && run % 12 == 0) {
            eprintln!(
                "combat progress: tick={} phase={phase:?} characters={} sources_ready={} script_ready={}",
                session.tick().0,
                session.world().battle.characters.len(),
                session.world().battle.sources.ready,
                session.world().event_file_ready_tick
            );
            log_combat_actors(&session);
            for (index, slot) in session
                .interpreter()
                .slots()
                .iter()
                .enumerate()
                .filter(|(_, slot)| slot.live())
            {
                eprintln!(
                    "combat script {index}: mode={} script={} actor={}/{} cursor={:?}",
                    slot.mode(),
                    slot.script_number,
                    slot.defaults.character,
                    slot.defaults.variant,
                    slot.cursor
                );
            }
        }
        if phase == Some(BattlePhase::BattleLoop) {
            controlled = true;
            control_tick.get_or_insert(session.tick());
        }
        if controlled && session.world().battle.managers_present {
            let hp = session
                .world()
                .battle
                .characters
                .iter()
                .filter(|character| character.team == 1)
                .map(|character| character.hp)
                .sum::<u32>();
            let initial = *before_hp.get_or_insert(hp);
            damaged |= hp < initial;
        }
        // Native task 5 owns window 3. CROSS first completes an EXP count,
        // then advances each settled results page; battle attacks use CIRCLE.
        let buttons =
            if matches!(session.world().application.task_readiness(5), 3 | 4) && run % 30 == 0 {
                CROSS
            } else if phase == Some(BattlePhase::BattleLoop) && run % 12 == 0 {
                CIRCLE
            } else {
                0
            };
        step(&mut session, &mut pad, buttons)?;
        if returned_to_field(&session) {
            break;
        }
    }
    assert!(
        controlled,
        "battle never reached control: {:?}",
        session
            .world()
            .battle
            .runtime
            .as_ref()
            .map(|runtime| runtime.phase())
    );
    assert!(damaged, "native attack path did not damage the enemy");
    verify_field_return(&mut session, 0x0102, control_tick.unwrap())?;
    let settled = session
        .world()
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(1)
        .unwrap();
    assert!(
        lycoris_engine::experience::total(settled) > initial_rewards.0,
        "victory did not settle source EXP"
    );
    assert!(
        settled.money() > initial_rewards.1,
        "victory did not settle source money"
    );
    for diagnostic in session.diagnostics() {
        eprintln!("combat diagnostic: {diagnostic:?}");
    }
    Ok(())
}

fn returned_to_field(session: &PlaybackSession) -> bool {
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
        && world.map.displayed == Some(u32::from(STARTING_FIELD_MAP))
        && world.application.task_readiness(2) == 4
}

fn verify_field_return(
    session: &mut PlaybackSession,
    expected: u16,
    control: lycoris_core::Tick,
) -> io::Result<()> {
    verify_combat_diagnostics(session)?;
    assert!(
        returned_to_field(session),
        "battle did not complete field restore: phase {:?}, boot {:?}, map {:?}, task2 {}, transition {:?}",
        session
            .world()
            .battle
            .runtime
            .as_ref()
            .map(|runtime| runtime.phase()),
        session.world().battle.field_boot,
        session.world().map.displayed,
        session.world().application.task_readiness(2),
        session.world().field_transition
    );
    let world = session.world();
    assert_eq!(world.battle.result_word, expected);
    assert!(!world.clock_environment.scripts_halted);
    assert!(!world.clock_environment.camera_halted);
    assert_eq!(world.map.animation.halt_byte() & 8, 0);
    assert!(
        world
            .actors
            .find(1, 0)
            .and_then(|id| world.actors.get(id))
            .is_some_and(|actor| actor.data_attached)
    );
    assert!(!world.session_seed.as_ref().unwrap().state.flags.get(0xdc));
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .config
            .field_map_and_stand()
            .0,
        STARTING_FIELD_MAP
    );
    let end = session.tick();
    let digest = session.last_digest().to_owned();
    session.seek(control, |_| false)?;
    assert_eq!(
        session
            .world()
            .battle
            .runtime
            .as_ref()
            .map(|runtime| runtime.phase()),
        Some(BattlePhase::BattleLoop)
    );
    let replay = session.seek(end, |_| false)?;
    assert_eq!(
        replay.digest, digest,
        "battle outcome and field return must replay identically"
    );
    assert_eq!(session.world().battle.result_word, expected);
    assert!(returned_to_field(session));
    Ok(())
}

#[test]
#[ignore = "requires original USA ISO through LYCORIS_GAME_PATH"]
fn usa_native_hero_defeat_finishes_dying_and_resets_to_title() -> io::Result<()> {
    let mut session = start_outcome(outcome_scenario([9, 0, 0]), Some(1), false)?;
    let settings = {
        let bytes = session
            .world()
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .config
            .bytes();
        [bytes[0], bytes[1], bytes[4], bytes[5], bytes[6], bytes[7]]
    };
    let mut pad = Ps2PadState::default();
    let mut control = None;
    let mut saw_unfinished_dying = false;
    let mut saw_finished_dying = false;
    let mut saw_fatal_result = false;
    let mut previous = None;
    for run in 0..6000 {
        let phase = session
            .world()
            .battle
            .runtime
            .as_ref()
            .map(|runtime| runtime.phase());
        if phase != previous {
            eprintln!("defeat tick {}: {phase:?}", session.tick().0);
            previous = phase;
        }
        if run != 0 && run % 120 == 0 {
            eprintln!("defeat progress: tick={} phase={phase:?}", session.tick().0);
            log_combat_actors(&session);
            for (index, slot) in session
                .interpreter()
                .slots()
                .iter()
                .enumerate()
                .filter(|(_, slot)| slot.live())
            {
                eprintln!(
                    "defeat script {index}: mode={} script={} actor={}/{} cursor={:?}",
                    slot.mode(),
                    slot.script_number,
                    slot.defaults.character,
                    slot.defaults.variant,
                    slot.cursor
                );
            }
        }
        if session
            .world()
            .battle
            .runtime
            .as_ref()
            .is_some_and(|runtime| runtime.phase() == BattlePhase::BattleLoop)
        {
            control.get_or_insert(session.tick());
        }
        if let Some(hero) = session
            .world()
            .battle
            .characters
            .iter()
            .find(|character| character.controlled_hero)
        {
            saw_unfinished_dying |= hero.hp == 0 && !hero.action.is_dying_process_finished();
            saw_finished_dying |= hero.hp == 0 && hero.action.is_dying_process_finished();
            if phase == Some(BattlePhase::BattleLoop)
                && hero.hp == 0
                && !hero.action.is_dying_process_finished()
            {
                assert_eq!(
                    session.world().battle.result_word,
                    0,
                    "HP0 cannot substitute for native dying completion"
                );
            }
        }
        saw_fatal_result |= session.world().battle.result_word == 0x0400;
        // Original 8001/10 waits for CROSS or CIRCLE, then fades and issues
        // Command0A mode5/Reset1. Only actual native pad input advances it.
        let buttons = if saw_fatal_result && run % 30 == 0 {
            CROSS
        } else {
            0
        };
        step(&mut session, &mut pad, buttons)?;
        if session.native_title_reset().is_some() {
            break;
        }
    }
    assert!(
        saw_unfinished_dying,
        "enemy AI never drove the hero through native dying motion"
    );
    assert!(
        saw_finished_dying,
        "hero dying process never reached native stage4"
    );
    assert!(
        saw_fatal_result,
        "fatal finish did not publish list4/code0 result0400"
    );
    let control =
        control.ok_or_else(|| io::Error::other("defeat scenario never reached battle control"))?;
    let receipt = session.native_title_reset().ok_or_else(|| {
        io::Error::other("original game-over script never completed native Reset1")
    })?;
    assert_eq!(receipt.reason, 1);
    assert_eq!(receipt.game_mode_tag, 4);
    assert_eq!(receipt.settings, settings);
    assert!(receipt.requested_tick >= control.0 && receipt.tick > receipt.requested_tick);
    assert!(session.world().actors.iter().next().is_none());
    assert!(!session.world().field_active);
    assert!(session.world().battle.runtime.is_none());
    assert_eq!(session.world().application.records[0].number, 1);
    assert_eq!(session.world().application.records[0].status, 1);
    assert!(
        session.world().application.records[1..]
            .iter()
            .all(|row| row.status == 0)
    );
    let config = &session.world().session_seed.as_ref().unwrap().state.config;
    let bytes = config.bytes();
    assert_eq!(
        [bytes[0], bytes[1], bytes[4], bytes[5], bytes[6], bytes[7]],
        settings
    );
    assert_eq!(config.current_character(), 1);
    assert!(
        session
            .interpreter()
            .slots()
            .iter()
            .all(|slot| !slot.live())
    );
    let jack = session
        .world()
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(1)
        .unwrap()
        .prefix();
    assert_eq!(
        i32::from_le_bytes(jack[..4].try_into().unwrap()),
        1,
        "TaskEnd revives persistent KO at1HP"
    );
    assert_eq!(jack[0x54], 0);
    let end = session.tick();
    let digest = session.last_digest().to_owned();
    eprintln!(
        "fatal reset replay: {} -> {} -> {}",
        end.0, control.0, end.0
    );
    session.seek(control, |_| false)?;
    assert!(session.native_title_reset().is_none());
    let replay = session.seek(end, |_| false)?;
    assert_eq!(
        replay.digest, digest,
        "fatal battle, original game-over confirm and Reset1 must replay identically"
    );
    assert_eq!(session.native_title_reset(), Some(receipt));
    eprintln!("fatal reset replay complete at{}", session.tick().0);

    // OpeningTitleInit is a host-observed boundary after the native logo
    // phase. Admit the original title resources through the recorded public
    // continuation; this keeps the battle session's absolute clock and RNG.
    let reset_world = session
        .world()
        .seeded_digest("native-title-preparation".into());
    let reset_random = session.interpreter().random.clone();
    eprintln!("fatal title source preparation at{}", session.tick().0);
    session.prepare_native_title_after_reset()?;
    assert!(session.native_title_after_reset_prepared());
    assert_eq!(session.tick(), end);
    assert_eq!(
        session
            .world()
            .seeded_digest("native-title-preparation".into()),
        reset_world
    );
    assert_eq!(session.interpreter().random, reset_random);
    assert!(session.native_reset_display_masked());
    session.start_native_title_after_reset(false)?;
    assert_eq!(session.tick(), end);
    assert_eq!(session.native_title_reset(), Some(receipt));
    eprintln!("fatal title first Run at{}", session.tick().0 + 1);
    step(&mut session, &mut pad, 0)?;
    let title_tick = session.tick();
    assert_eq!(title_tick.0, end.0 + 1);
    assert_eq!(session.world().application.task_readiness(1), 4);
    assert_eq!(session.world().application.task_readiness(3), 3);
    assert_eq!(session.world().application.task_readiness(2), 2);
    assert_eq!(session.world().map.displayed, Some(990));
    assert!(
        session
            .interpreter()
            .slots()
            .iter()
            .any(|slot| { slot.live() && slot.mode() == 3 && slot.script_number == 256 })
    );
    assert!(!session.interpreter().flags.get(928));
    assert!(session.native_title_reset().is_none());
    assert!(!session.native_reset_display_masked());
    assert_eq!(
        session
            .world()
            .application
            .reset
            .unwrap()
            .title_started_tick,
        Some(title_tick.0)
    );
    assert!(
        session
            .export_replay_transcript()
            .boundaries
            .iter()
            .any(|boundary| {
                boundary.tick == title_tick.0 && boundary.title_after_reset == Some(false)
            })
    );
    let title_digest = session.last_digest().to_owned();
    eprintln!(
        "fatal title replay: {} -> {} -> {}",
        title_tick.0, end.0, title_tick.0
    );
    session.seek(end, |_| false)?;
    assert_eq!(session.native_title_reset(), Some(receipt));
    assert!(session.native_reset_display_masked());
    let replay = session.seek(title_tick, |_| false)?;
    assert_eq!(replay.digest, title_digest);
    assert_eq!(session.world().application.task_readiness(1), 4);
    assert_eq!(session.world().map.displayed, Some(990));
    assert!(session.native_title_reset().is_none());
    eprintln!("fatal title replay complete at{}", session.tick().0);
    Ok(())
}

#[test]
#[ignore = "requires original USA ISO through LYCORIS_GAME_PATH"]
fn usa_native_story_loss_finishes_dying_and_returns_to_the_field() -> io::Result<()> {
    // Original Command16 in 1208#7.1/2/300 (k7/e2), also its model variants,
    // declares finish1=0x0C and finish2=0x05 with common battle script1.
    // List2's leader-death term precedes fixed fatal list4. Original8001/1
    // returns0200 through Mode1 without opening Results or game-over script10.
    // This encounter keeps that authored finish policy and declares HP1 before
    // entry; every attack, KO, native TaskEnd revival and field load is live.
    let mut session = start_outcome(outcome_scenario([0x0c, 0x05, 0]), Some(1), false)?;
    let initial = session
        .world()
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(1)
        .unwrap();
    let initial_rewards = (lycoris_engine::experience::total(initial), initial.money());
    let mut pad = Ps2PadState::default();
    let mut control = None;
    let mut saw_unfinished_dying = false;
    let mut saw_finished_dying = false;
    let mut saw_nonfatal_result = false;
    let mut previous = None;
    for run in 0..3600 {
        let phase = session
            .world()
            .battle
            .runtime
            .as_ref()
            .map(|runtime| runtime.phase());
        if phase != previous {
            eprintln!("story loss tick {}: {phase:?}", session.tick().0);
            previous = phase;
        }
        if run != 0 && run % 120 == 0 {
            eprintln!(
                "story loss progress: tick={} phase={phase:?}",
                session.tick().0
            );
            log_combat_actors(&session);
        }
        if phase == Some(BattlePhase::BattleLoop) {
            control.get_or_insert(session.tick());
        }
        if let Some(hero) = session
            .world()
            .battle
            .characters
            .iter()
            .find(|character| character.controlled_hero)
        {
            saw_unfinished_dying |= hero.hp == 0 && !hero.action.is_dying_process_finished();
            saw_finished_dying |= hero.hp == 0 && hero.action.is_dying_process_finished();
            if phase == Some(BattlePhase::BattleLoop)
                && hero.hp == 0
                && !hero.action.is_dying_process_finished()
            {
                assert_eq!(session.world().battle.result_word, 0);
            }
        }
        saw_nonfatal_result |= session.world().battle.result_word == 0x0205;
        assert_ne!(session.world().battle.result_word, 0x0400);
        assert!(session.native_title_reset().is_none());
        assert!(session.world().battle.presentation.results.is_none());
        step(&mut session, &mut pad, 0)?;
        if returned_to_field(&session) {
            break;
        }
    }
    assert!(
        saw_unfinished_dying,
        "enemy AI never caused the native KO motion"
    );
    assert!(saw_finished_dying, "story loss skipped dying completion");
    assert!(saw_nonfatal_result, "authored list2 never published0205");
    let control =
        control.ok_or_else(|| io::Error::other("story loss never reached battle control"))?;
    verify_field_return(&mut session, 0x0205, control)?;
    assert!(session.native_title_reset().is_none());
    assert!(!session.world().battle.escaped);
    let jack = session
        .world()
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(1)
        .unwrap();
    assert_eq!(
        (lycoris_engine::experience::total(jack), jack.money()),
        initial_rewards,
        "nonfatal loss cannot award victory EXP or money"
    );
    assert_eq!(
        i32::from_le_bytes(jack.prefix()[..4].try_into().unwrap()),
        1,
        "native BattleTaskEnd must revive the persistent KO at1HP"
    );
    assert_eq!(jack.prefix()[0x54], 0);
    Ok(())
}

#[test]
#[ignore = "requires original USA ISO through LYCORIS_GAME_PATH"]
fn usa_native_flee_ball_item_escapes_and_restores_the_field() -> io::Result<()> {
    let mut session = start_outcome(outcome_scenario([9, 0, 6]), None, true)?;
    let mut pad = Ps2PadState::default();
    let mut control = None;
    let mut saw_items = false;
    let mut saw_escape_control = false;
    let mut previous = None;
    for run in 0..6000 {
        let phase = session
            .world()
            .battle
            .runtime
            .as_ref()
            .map(|runtime| runtime.phase());
        if phase != previous {
            eprintln!("escape tick {}: {phase:?}", session.tick().0);
            previous = phase;
        }
        if run != 0 && run % 120 == 0 {
            eprintln!("escape progress: tick={} phase={phase:?}", session.tick().0);
            log_combat_actors(&session);
        }
        let mut buttons = 0;
        if session
            .world()
            .battle
            .runtime
            .as_ref()
            .is_some_and(|runtime| runtime.phase() == BattlePhase::BattleLoop)
        {
            control.get_or_insert(session.tick());
            saw_escape_control |= session
                .world()
                .battle
                .plugins
                .values()
                .any(|plugin| plugin.ids[0] == 0x103);
            if !saw_escape_control && run % 12 == 0 {
                let manager = session.world().battle.presentation.tactics.as_ref();
                if let Some(manager) = manager.filter(|manager| manager.mode == TacticsMode::Items)
                {
                    let frames = manager.menu_frames();
                    if let Some(menu) = frames
                        .iter()
                        .find(|frame| frame.panel == TacticsPanel::Items)
                    {
                        let selected = menu
                            .rows
                            .iter()
                            .position(
                                |row| matches!(row, TacticsRow::Item(item) if item.number == 866),
                            )
                            .ok_or_else(|| {
                                io::Error::other("native Items menu omitted declared Flee Ball866")
                            })?;
                        saw_items = true;
                        buttons = if menu.selected_row == selected {
                            CROSS
                        } else {
                            DOWN
                        };
                    }
                } else if manager.is_none_or(|manager| manager.mode == TacticsMode::Normal) {
                    buttons = L1;
                }
            }
        }
        step(&mut session, &mut pad, buttons)?;
        if returned_to_field(&session) {
            break;
        }
    }
    assert!(
        saw_items,
        "battle Items menu never selected the source Flee Ball"
    );
    assert!(
        saw_escape_control,
        "Flee Ball did not admit the native escape plugin"
    );
    let control =
        control.ok_or_else(|| io::Error::other("escape scenario never reached battle control"))?;
    verify_field_return(&mut session, 0x8306, control)?;
    let inventory = &session
        .world()
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(1)
        .unwrap()
        .inventory;
    assert!(
        inventory
            .search(866, 0)
            .is_none_or(|(_, entry)| entry.quantity() < 8),
        "item action did not consume a Flee Ball charge"
    );
    assert!(session.world().battle.escaped);
    Ok(())
}

/// Executes the complete original Coliseum cutscene, stopping at the first
/// BattleLoop. This is an entry regression, with no attack or battle outcome.
#[test]
#[ignore = "requires original USA ISO through LYCORIS_GAME_PATH"]
fn usa_original_event500_2_reaches_battle_control() -> io::Result<()> {
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, build, revision) = SourceAssets::open(Path::new(&path))?;
    assert_eq!(build, GameBuild::Usa);
    // Match app playback.rs618..650 for a selected mode1 event: the
    // source-initialized personal roster, clear story flags and start_seeded.
    // A fresh field startup plus debug8000 would exercise a different route.
    let mut seed = assets.session_initializer_assets()?.event_preview(1)?;
    let start_ticks = 13 * lycoris_engine::world::clock::HOUR_TICKS;
    seed.ready_mut().unwrap().state.config.set_world_clock(
        lycoris_engine::world::clock::WorldClock {
            counters: [start_ticks, 0],
            running: [false, false],
            ..Default::default()
        },
    );
    let payload = assets
        .event_script(500, 2)?
        .ok_or_else(|| io::Error::other("original USA event500/2 is absent"))?;
    assert_eq!(payload.len(), 7340);
    let mut prepared = PreparedEvent::discover_with_files(
        PreparedIdentity {
            source_revision: revision,
            build,
            semantic_version: env!("CARGO_PKG_VERSION"),
            layout_version: LAYOUT_VERSION,
        },
        EventEntry {
            file: 500,
            script: 2,
            mode: 1,
            schedule_percent: 0.0,
        },
        payload,
        DiscoveryLimits::default(),
        |entry| match (entry.map, entry.mode) {
            (Some(map), 3) => assets.map_script(map, entry.script),
            (_, 1) => assets.event_script(entry.file.unwrap_or(500), entry.script),
            _ => Ok(None),
        },
    )?;
    for map in [135, 388] {
        prepared.add_map_dependency(map);
    }
    assets.prepare_script_resource_metadata()?;
    assets.prewarm(&prepared.dependencies, || false)?;
    // App startup_random consumes one draw for its independent fast RNG.
    let mut random = EngineRandom::from_seed(17);
    let fast_seed = random.draw();
    let mut options = SessionOptions::new(EventFlags::from_words([0; 256]), random);
    options.policy.particle_fast_seed = fast_seed;
    options.policy.world_clock_start_ticks = Some(start_ticks);
    // Match ordinary playtest policy. Any accuracy stop is reported below;
    // native readiness and script flags are never manufactured by this test.
    options.policy.accuracy = lycoris_engine::accuracy::AccuracyPolicy::Preview;
    options.policy.preload_trigger_map = true;
    options.policy.message_auto_advance = true;
    options.policy.window_auto_confirm = Some(30);
    options.checkpoints.interval = 600;
    let mut session = PlaybackSession::start_seeded(prepared, Box::new(assets), options, &seed)?;
    // The ordinary source-qualified event startup owns CPU display state;
    // it does not opt into reference video or invent a field process task.
    assert!(session.world().global_visual.source_qualified_host_aa());
    assert!(!session.world().global_visual.source_qualified_video());
    assert!(session.world().global_visual.native_dimensions().is_some());
    assert!(!session.world().application.installed);
    assert!(
        session
            .world()
            .application
            .records
            .iter()
            .all(|row| row.status == 0)
    );
    let mut pad = Ps2PadState::default();
    let mut previous = None;
    let mut entry_tick = None;
    // The first cap includes the authored cutscene and its voiced dialogue.
    // Once battle entry starts only 900 further Runs are permitted. Neither
    // cap releases a wait or changes any game state; expiry is test failure.
    for run in 0..12_000 {
        let phase = session.world().battle.runtime.as_ref().map(|r| r.phase());
        if phase != previous || run % 120 == 0 {
            eprintln!("EVENT500_2 {}", event500_2_entry_state(&session));
            previous = phase;
        }
        if phase.is_some() {
            let first = *entry_tick.get_or_insert(session.tick().0);
            assert!(
                session.tick().0 - first <= 900,
                "original event500/2 entry stalled: {}",
                event500_2_entry_state(&session)
            );
        }
        if phase == Some(BattlePhase::BattleLoop) {
            assert_eq!(session.world().map.displayed, Some(388));
            let roster: Vec<_> = session
                .world()
                .battle
                .characters
                .iter()
                .map(|c| (c.order.character, c.order.flags.team()))
                .collect();
            assert!(
                roster.contains(&(1, 0)) && roster.contains(&(3, 1)),
                "{roster:?}"
            );
            assert!(!session.interpreter().flags.get(0x213));
            assert!(!session.interpreter().flags.get(0x214));
            assert_eq!(session.world().application.task_readiness(4), 4);
            assert!(session.world().application.installed);
            assert_eq!(
                session
                    .world()
                    .session_seed
                    .as_ref()
                    .unwrap()
                    .state
                    .config
                    .startup_script(),
                Some((500, 3))
            );
            assert!(session.world().global_visual.source_qualified_host_aa());
            assert!(!session.world().global_visual.source_qualified_video());
            eprintln!("EVENT500_2_ENTRY_COMPLETE tick={}", session.tick().0);
            return Ok(());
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
        pad.sample(true, 0, [128; 4], [0; 12]);
        session.set_pad_state(pad);
        if let Err(error) = session.run() {
            return Err(io::Error::other(format!(
                "event500/2 Run failed: {error}; {}",
                event500_2_entry_state(&session)
            )));
        }
        assert!(
            session.accuracy_stop().is_none(),
            "event500/2 accuracy stop {:?}; {}",
            session.accuracy_stop(),
            event500_2_entry_state(&session)
        );
    }
    Err(io::Error::other(format!(
        "original event500/2 never reached BattleLoop: {}",
        event500_2_entry_state(&session)
    )))
}

fn event500_2_entry_state(session: &PlaybackSession) -> String {
    let world = session.world();
    let live: Vec<_> = session
        .interpreter()
        .slots()
        .iter()
        .enumerate()
        .filter(|(_, slot)| slot.live())
        .map(|(index, slot)| {
            (
                index,
                slot.mode(),
                slot.script_number,
                slot.cursor.0,
                format!("{:?}", slot.triggers),
            )
        })
        .collect();
    let actors: Vec<_> = world
        .actors
        .iter()
        .map(|actor| (actor.id, actor.number, actor.model_load))
        .collect();
    let windows: Vec<_> = world
        .messages
        .windows
        .processes()
        .iter()
        .map(|window| (window.id, window.result()))
        .collect();
    let map_slots: Vec<_> = world
        .map
        .slots
        .slots()
        .iter()
        .map(|slot| (slot.map, slot.status, slot.flags, slot.resource))
        .collect();
    format!(
        "tick={} phase={:?} map={:?} slots={:?} transition={:?} tasks={:?} \
         script_halt={} script_files={:?} script_ready_tick={} packing={:?} \
         character_files={:?} battle_sources={:?} intro={}/{} \
         fade={:?} actors={actors:?} windows={windows:?} live={live:?}",
        session.tick().0,
        world.battle.runtime.as_ref().map(|runtime| runtime.phase()),
        world.map.displayed,
        map_slots,
        world.map.transition,
        world.application.records,
        world.clock_environment.scripts_halted,
        world.script_files,
        world.event_file_ready_tick,
        world.packing_files.pending().collect::<Vec<_>>(),
        world.character_files.pending().collect::<Vec<_>>(),
        world.battle.sources,
        session.interpreter().flags.get(0x213),
        session.interpreter().flags.get(0x214),
        world.battle.presentation.battle_in_frame(),
    )
}
