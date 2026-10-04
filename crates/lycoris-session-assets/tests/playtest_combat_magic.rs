//! Original USA NPC33 spell acceptance through ordinary Strict session entry.
//! The encounter and native fresh-person flag are declared before start_field;
//! live targets, AI, charging, projectiles and damage are never overwritten.
use lycoris_core::{DiskIndex, GameBuild, Tick, sha256::Sha256};
use lycoris_engine::{
    actors::ActorId,
    animation_driver::ClipAddress,
    combat::{
        assets::BattleSourceTables,
        character::BattleCharacter,
        parameters::BattleParameters,
        runtime::BattlePhase,
        setup::{BattleOrder, OrderFlags},
    },
    flags::EventFlags,
    game_state::PersistentGameState,
    pad::Ps2PadState,
    rng::EngineRandom,
    session::{
        DiscoveryLimits, EventEntry, LAYOUT_VERSION, PlaybackSession, PreparedEvent,
        PreparedIdentity, SessionOptions,
    },
    world::EventAssets,
};
use lycoris_formats::{evd::Script, kods::Kods};
use lycoris_session_assets::SourceAssets;
use std::{collections::BTreeMap, io, path::Path, sync::Arc};

const ARENA: u16 = 241;
const FIELD: u16 = 754;
const CASTER: u32 = 33;
const CASTER_DISK: DiskIndex = DiskIndex(1239);
const CASTER_STAND: u16 = 165;
const HERO_STAND: u16 = 164;
// Native person push/full-HP/ailment initialization, USA3B04A0. This saved
// encounter flag offers the original healthy G7 branch; it changes no stats,
// luck, APC power, action timing, hit probability or invulnerability.
const CASTER_FLAGS: u32 = (1 << 26) | 0x11;
const BATTLE_SET: u32 = (3 << 10) | 1;
const CHARGE_SCRIPT_SHA: &str = "71e18324e0d816c196d8b8c6c5d156312f26e6efa915de366bfa1b9a50bbede8";
const CAST_SCRIPT_SHA: &str = "8e3af68d600a04487a8b5c65eda403b99201789bafdef423510f24ce3e221360";
const BCB_SHA: &str = "2e0122511e72b22a1c4baf7c5d51355ca26045acec22e2a2ceead39cce3243c7";
// Normal BCB idle choices are 0..120; native charge times are 0/60/120,
// and the source facing refusal has its own 600-frame forced-cast bound.
// This test budget is a watchdog, not an implementation completion timer.
const CAST_RUNS: usize = 900;
// Includes ordinary entry, charge discovery, both spell branches and an entire
// origin-to-charge seek. Native sound currently rebuilds that exact prefix;
// the configured checkpoint interval does not bound its replay work.
const MAX_RUNS: usize = 2 * 360 + 4 * CAST_RUNS;

fn command(words: &mut Vec<u32>, opcode: u8, argument: u8, operands: &[u32]) {
    words.push(u32::from(opcode) | ((operands.len() as u32) << 8) | (u32::from(argument) << 16));
    words.extend_from_slice(operands);
}

fn encounter() -> Arc<[u8]> {
    let mut words = vec![0x0144_5645, 0, 0];
    command(
        &mut words,
        0x16,
        0,
        &[
            u32::from(ARENA) | (1 << 16),
            0,
            0x0006_0302,
            0,
            0,
            0,
            1,
            0,
            0,
        ],
    );
    command(&mut words, 0x17, 1, &[1, u32::from(HERO_STAND), 0, 0x10]);
    command(
        &mut words,
        0x17,
        1,
        &[CASTER, u32::from(CASTER_STAND), 0, CASTER_FLAGS],
    );
    command(&mut words, 0x0a, 6, &[]);
    command(&mut words, 0, 0, &[]);
    words
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>()
        .into()
}

fn source_command(bytes: &[u8], offset: usize, header: u32, operands: &[u32]) -> io::Result<()> {
    let parsed = Script::parse_slice(bytes, bytes.len(), 65535)?;
    let instruction = parsed.script.instruction(offset)?;
    assert_eq!(
        instruction.header, header,
        "original source command at{offset:x}"
    );
    let actual: Vec<_> = instruction
        .operands
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| u32::from_le_bytes(*word))
        .collect();
    assert_eq!(actual, operands, "original source operands at{offset:x}");
    Ok(())
}

fn member(bytes: &[u8], number: usize) -> io::Result<&[u8]> {
    let slice = Kods::parse(bytes, 0)?
        .internal_slices()?
        .into_iter()
        .find(|slice| slice.slot == number)
        .ok_or_else(|| io::Error::other("original caster FAS/EVD member is absent"))?;
    Ok(&bytes[slice.offset..slice.offset + slice.bytes])
}

fn qualify_source(
    assets: &mut SourceAssets,
    state: &PersistentGameState,
    tables: &BattleSourceTables,
) -> io::Result<()> {
    // File-span/alias queries are pure consumers of prepared DataCenter
    // metadata. Qualify that original index before inspecting the model lists.
    assets.prepare_script_resource_metadata()?;
    let own = assets
        .map_stand_position(u32::from(ARENA), u32::from(CASTER_STAND))?
        .unwrap();
    let target = assets
        .map_stand_position(u32::from(ARENA), u32::from(HERO_STAND))?
        .unwrap();
    assert!(!own.empty && !target.empty);
    let distance =
        (target.authored[0] - own.authored[0]).hypot(target.authored[2] - own.authored[2]);
    assert!(
        distance > 0.0 && distance < 400.0,
        "the original stands must offer the close source BCB choice"
    );
    let person = state.people.get(CASTER).unwrap();
    assert_eq!(person.armor_model(), 1);
    assert!(assets.character_file_span(CASTER as u16, 0, 1)?.is_some());
    assert!(assets.character_file_span(CASTER as u16, 0, 2)?.is_none());
    let parameters = BattleParameters::initialize(
        BattleOrder {
            character: CASTER,
            instance: 0,
            stand: CASTER_STAND,
            placement_a: 0,
            placement_b: 0,
            placement_c: 0,
            flags: OrderFlags(CASTER_FLAGS),
        },
        Some(person),
        tables,
    )?;
    assert!(parameters.hp_max() > 0);
    assert_eq!(
        parameters.hp(),
        parameters.hp_max(),
        "the native fresh-person initialization supplies the healthy source branch"
    );
    let group = tables
        .attack(CASTER as u16, [0, 1, parameters.weapon_class])
        .unwrap();
    assert_eq!(group.keys, [0; 3]);
    assert_eq!(group.combo_chain, [0xff; 5]);
    assert_eq!(
        group.sets().iter().map(|set| set.id).collect::<Vec<_>>(),
        [12, 14]
    );
    let magic = group.set(14).unwrap();
    assert_eq!(
        (
            magic.attack_class,
            magic.element,
            magic.target_filter,
            magic.value_04
        ),
        (1, 3, 3, 700)
    );
    assert!(distance < f32::from(magic.value_04));
    assert_eq!(magic.parameters().len(), 4);
    assert_eq!(magic.parameter(0).unwrap().power.to_bits(), 0);
    for level in 1..=3 {
        let damage = magic.parameter(level).unwrap();
        assert_eq!(damage.power.to_bits(), 1.9f32.to_bits());
        assert_eq!(damage.flags, 0x81);
        assert!(
            damage
                .add_effects
                .iter()
                .any(|effect| effect.id == 4 && effect.value == 1.0f32.to_bits())
        );
    }
    let algorithms = assets.prepare_battle_algorithms(&[CASTER as u16])?.unwrap();
    // NPC33's original kind8 contains list1 only. The native initial
    // selector0 load falls back to this program (USA3A1850).
    assert!(!algorithms.contains_key(&(CASTER as u16, 0)));
    let bcb = algorithms
        .get(&(CASTER as u16, 1))
        .ok_or_else(|| io::Error::other("original caster algorithm1 is absent"))?;
    assert_eq!(bcb.bytes().len(), 0x8dec);
    assert_eq!(Sha256::digest_hex(bcb.bytes()), BCB_SHA);
    // Read the original FAS and both private scripts through the same bounded
    // source addressing the live animation owner uses; no copied binary fixture.
    let source = assets
        .animation_set_source(CASTER_DISK, BATTLE_SET)?
        .unwrap();
    assert_eq!(
        Sha256::digest_hex(member(&source, 28)?),
        "719499a4744603642cebb62085f29035df1fb02cccbe96ffb529d7fb81ca85ed"
    );
    let charge = member(&source, 27)?;
    let cast = member(&source, 29)?;
    assert_eq!(charge.len(), 992);
    assert_eq!(Sha256::digest_hex(charge), CHARGE_SCRIPT_SHA);
    assert_eq!(cast.len(), 608);
    assert_eq!(Sha256::digest_hex(cast), CAST_SCRIPT_SHA);
    source_command(charge, 0x2c, 0x8041_0420, &[4055, 0x11, 0x10001, 0x11401])?;
    // Actual Chara051/052/053 reads, including the queued parked-animation
    // index/kind used by source charge cleanup. Completing the original spell
    // exercises these owners in Strict rather than allowing unknown getters.
    source_command(charge, 0x100, 0x8000_0314, &[0x210, 0x3f0, 0x3300_0000])?;
    source_command(charge, 0x314, 0x8000_0314, &[0x210, 1, 0x3400_0000])?;
    source_command(charge, 0x334, 0x8000_0314, &[0x210, 1, 0x3500_0000])?;
    source_command(
        cast,
        0xe8,
        0x8041_0520,
        &[4057, 0x13, 0x10001, 0x10001, 0x11401],
    )?;
    source_command(cast, 0x194, 0x8001_03d0, &[9962, 0x02ff_ffff, 0xff00_02ff])?;
    let projectile = assets
        .person_act_script_for_action(4057, 0, 1, 2, Some(1))?
        .unwrap();
    assert_eq!(
        Sha256::digest_hex(&projectile),
        "f2d766bb50e81e3dd7a9aba7b645a500e1908de698381f26895843fd8ba73029"
    );
    source_command(
        &projectile,
        0xe8,
        0x8041_0420,
        &[4015, 0x11, 0x10001, 0x11401],
    )?;
    // Relative D0 copies the parent motion14 and advances its APC parameter
    // from0 to the genuine damaging level. The higher branches use2/3.
    source_command(
        &projectile,
        0x190,
        0x8005_03d0,
        &[9962, 0x02ff_ffff, 0xff01_02ff],
    )?;
    for index in [13, 14] {
        let facts = assets
            .clip_facts_at(
                ClipAddress {
                    disk: CASTER_DISK,
                    set: BATTLE_SET,
                    index,
                    slot: 1,
                },
                0.0,
                false,
            )?
            .unwrap();
        assert!(
            facts.clip.length.is_finite() && facts.clip.length > 0.0 && facts.clip.length < 900.0
        );
    }
    eprintln!(
        "USA spell qualification NPC33 stands165/164 distance={distance}, magic14 range700, original charge/cast/projectile scripts verified"
    );
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ShotFact {
    param_plugin: u16,
    collision_plugin: u16,
    attack_slot: u16,
    attack_motion: u8,
    parameter: i32,
    class: Option<u8>,
    power: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct EffectFact {
    actor: ActorId,
    number: u32,
    owner: Option<ActorId>,
    model: Option<u8>,
    attached: bool,
    shot: Option<ShotFact>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FrameFact {
    tick: u64,
    digest: String,
    phase: Option<BattlePhase>,
    caster: Option<(
        ActorId,
        u8,
        u8,
        u8,
        u32,
        u8,
        Option<(u16, u16, u16)>,
        Option<u32>,
    )>,
    private: Option<(String, Option<usize>)>,
    hero: Option<(u32, u32, u32)>,
    damage: Option<(ActorId, Option<ActorId>, u32, u32)>,
    effects: Vec<EffectFact>,
}

struct SpellSession {
    session: PlaybackSession,
    pad: Ps2PadState,
    runs: usize,
    trace: Vec<FrameFact>,
}

impl SpellSession {
    fn start() -> io::Result<Self> {
        let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
        let (mut assets, build, revision) = SourceAssets::open(Path::new(&path))?;
        assert_eq!(build, GameBuild::Usa);
        let (mut seed, report) = assets.session_initializer_assets()?.fresh_r1_executed()?;
        assert!(report.finished);
        let tables = assets.prepare_battle_tables()?.unwrap();
        qualify_source(&mut assets, &seed.ready_mut().unwrap().state, &tables)?;
        let ready = seed.ready_mut().unwrap();
        assert_eq!(ready.entry.active_map, Some(u32::from(FIELD)));
        ready.state.config.set_current_character(1);
        ready.state.config.set_party([1, 0, 0, 0, 0]);
        ready.state.config.set_field_map_and_stand(FIELD, 0);
        ready.state.config.set_startup_script(500, 1);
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
            encounter(),
            DiscoveryLimits::default(),
            |entry| match (entry.map, entry.mode) {
                (Some(map), 3) => assets.map_script(map, entry.script),
                (_, 1) => assets.event_script(entry.file.unwrap_or(500), entry.script),
                _ => Ok(None),
            },
        )?;
        prepared.add_map_dependency(u32::from(ARENA));
        prepared.add_map_dependency(u32::from(FIELD));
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
        assert!(session.world().global_visual.source_qualified_host_aa());
        assert!(!session.world().global_visual.source_qualified_video());
        assert!(
            session
                .world()
                .audio
                .native_bgm
                .as_ref()
                .unwrap()
                .has_native_sound(),
            "Strict USA spell entry must use the genuine joined sound/DSP owner"
        );
        Ok(Self {
            session,
            pad: Ps2PadState::default(),
            runs: 0,
            trace: Vec::new(),
        })
    }

    fn character(&self, number: u32) -> Option<&BattleCharacter> {
        self.session
            .world()
            .battle
            .characters
            .iter()
            .find(|c| c.order.character == number && c.order.instance == 0)
    }

    fn fact(&self) -> FrameFact {
        let world = self.session.world();
        let caster = self.character(CASTER);
        let actor = caster.and_then(|c| world.actors.get(c.actor));
        let private = actor
            .and_then(|a| a.animation.script.current_slot())
            .and_then(|slot| {
                slot.payload
                    .as_ref()
                    .map(|bytes| (Sha256::digest_hex(bytes), slot.cursor.0))
            });
        let effects = world
            .actors
            .iter()
            .filter(|a| [4015, 4055, 4057].contains(&a.number))
            .map(|a| {
                let battle = world.battle.character(a.id);
                let plugin = world.battle.plugins.get(&a.id);
                EffectFact {
                    actor: a.id,
                    number: a.number,
                    owner: battle.and_then(|b| b.owner),
                    model: a.modelling_selector,
                    attached: a.data_attached,
                    shot: plugin.map(|p| ShotFact {
                        param_plugin: p.ids[3],
                        collision_plugin: p.ids[5],
                        attack_slot: p.attack_slot,
                        attack_motion: p.shot_attack_motion,
                        parameter: p.attack_parameter,
                        class: battle.and_then(|b| {
                            b.current_attack.as_ref().map(|ap| ap.damage.attack_class)
                        }),
                        power: battle.and_then(|b| {
                            b.current_attack
                                .as_ref()
                                .map(|ap| ap.damage.power.to_bits())
                        }),
                    }),
                }
            })
            .collect();
        FrameFact {
            tick: self.session.tick().0,
            digest: self.session.last_digest().into(),
            phase: world.battle.runtime.as_ref().map(|runtime| runtime.phase()),
            caster: caster.map(|c| {
                (
                    c.actor,
                    c.action.kind,
                    c.action.charge_state,
                    c.action.magic_level,
                    c.action.charge_elapsed.to_bits(),
                    c.attach_status,
                    world
                        .battle
                        .plugins
                        .get(&c.actor)
                        .and_then(|p| p.ai.as_ref().map(|ai| ai.flow())),
                    actor.and_then(|a| a.anim.running().map(|motion| motion.index)),
                )
            }),
            private,
            hero: self
                .character(1)
                .map(|c| (c.hp, c.damage_serial, c.attack_serial)),
            damage: self.character(1).and_then(|c| {
                c.last_damage
                    .map(|hit| (hit.other, hit.owner, hit.damage, hit.time.to_bits()))
            }),
            effects,
        }
    }

    fn snapshot(&self) -> String {
        let world = self.session.world();
        let details = self.character(CASTER).map(|c| {
            let p = &world.battle.plugins[&c.actor];
            (
                c.position,
                c.yaw,
                c.target,
                c.action.attack_target,
                c.action.charge_needed,
                c.action.animation_type,
                p.ids,
                p.movement.request.clone(),
                p.approach_result,
                p.ai.as_ref().map(|a| {
                    (
                        a.flow(),
                        a.register_m(0),
                        a.register_m(1),
                        a.timer_register(),
                        a.fault(),
                    )
                }),
            )
        });
        format!(
            "Runs={} task3/4={}/{} fact={:?} NPC33={details:?}",
            self.runs,
            world.application.task_readiness(3),
            world.application.task_readiness(4),
            self.fact()
        )
    }

    fn step(&mut self) -> io::Result<FrameFact> {
        if self.runs >= MAX_RUNS {
            return Err(io::Error::other(format!(
                "spell total Run budget exceeded: {}",
                self.snapshot()
            )));
        }
        if let Some(frame) = self
            .session
            .world()
            .battle
            .presentation
            .battle_in_frame()
            .filter(|frame| frame.capture_pending)
        {
            self.session.set_battle_capture_ready(frame.id);
        }
        if let Some(frame) = self
            .session
            .world()
            .dissolve_frame
            .filter(|frame| frame.capture_pending)
        {
            self.session.set_dissolve_capture_ready(frame.id);
        }
        self.pad.sample(true, 0, [128; 4], [0; 12]);
        self.session.set_pad_state(self.pad);
        self.session
            .run()
            .map_err(|error| io::Error::other(format!("{}: {error}", self.snapshot())))?;
        self.runs += 1;
        if let Some(fault) = self.session.accuracy_stop() {
            return Err(io::Error::other(format!("{}: {fault:?}", self.snapshot())));
        }
        super::playtest_combat::verify_combat_diagnostics(&self.session)?;
        let fact = self.fact();
        if self.trace.last().is_none_or(|previous| {
            (
                previous.caster,
                &previous.private,
                previous.hero,
                &previous.effects,
            ) != (fact.caster, &fact.private, fact.hero, &fact.effects)
        }) {
            if self.trace.len() == 80 {
                self.trace.remove(0);
            }
            self.trace.push(fact.clone());
        }
        if self.runs % 120 == 0 {
            eprintln!("spell {}", self.snapshot());
        }
        Ok(fact)
    }

    fn controlled(&self) -> bool {
        let world = self.session.world();
        world
            .battle
            .runtime
            .as_ref()
            .is_some_and(|runtime| runtime.phase() == BattlePhase::BattleLoop)
            && self.character(1).is_some_and(|c| {
                c.attach_status == 4
                    && world
                        .battle
                        .plugins
                        .get(&c.actor)
                        .is_some_and(|p| p.ids[0] == 0x101)
            })
            && self.character(CASTER).is_some_and(|c| {
                c.attach_status == 4
                    && world.battle.plugins.get(&c.actor).is_some_and(|p| {
                        p.ids[0] == 0x102
                            && p.ai
                                .as_ref()
                                .is_some_and(|ai| ai.initialized() && ai.fault().is_none())
                    })
            })
    }
}

#[test]
#[ignore = "requires original USA ISO through LYCORIS_GAME_PATH; Strict bounded source spell and replay"]
fn usa_npc33_magic_charge_cast_source_shot_damage_and_checkpoint_replay() -> io::Result<()> {
    let mut h = SpellSession::start()?;
    for _ in 0..360 {
        if h.controlled() {
            break;
        }
        h.step()?;
    }
    assert!(
        h.controlled(),
        "ordinary spell battle control never attached: {}",
        h.snapshot()
    );
    let caster = h.character(CASTER).unwrap().actor;
    assert_eq!(
        h.session.world().battle.plugins[&caster]
            .ai
            .as_ref()
            .unwrap()
            .source()
            .bytes()
            .len(),
        0x8dec
    );
    assert_eq!(
        Sha256::digest_hex(
            h.session.world().battle.plugins[&caster]
                .ai
                .as_ref()
                .unwrap()
                .source()
                .bytes()
        ),
        BCB_SHA
    );
    assert_eq!(h.character(CASTER).unwrap().action.animation_type, 2);
    assert_eq!(
        h.session
            .world()
            .actors
            .get(caster)
            .unwrap()
            .modelling_selector,
        Some(1)
    );
    let mut cut = None;
    for _ in 0..CAST_RUNS {
        let fact = h.fact();
        if fact
            .caster
            .is_some_and(|(_, kind, charge, level, _, _, _, motion)| {
                kind == 9
                    && matches!(charge, 3 | 4)
                    && (1..=3).contains(&level)
                    && motion == Some(13)
            })
            && fact
                .private
                .as_ref()
                .is_some_and(|(hash, _)| hash == CHARGE_SCRIPT_SHA)
        {
            cut = Some(fact);
            break;
        }
        h.step()?;
    }
    let cut = cut.unwrap_or_else(|| {
        panic!(
            "original NPC33 AI never entered actual charge13: {} trace={:#?}",
            h.snapshot(),
            h.trace
        )
    });
    let cut_pad = h.pad;
    let hp = cut.hero.unwrap().0;
    assert!(hp > 0);
    let mut expected = Vec::new();
    let mut damage_effects = BTreeMap::new();
    let mut charge_effect = false;
    let mut cast = false;
    let mut projectile = false;
    let mut hit = false;
    // Include any effect admitted on the checkpoint frame itself.
    for run in 0..=CAST_RUNS {
        let fact = if run == 0 { cut.clone() } else { h.step()? };
        cast |= fact
            .caster
            .is_some_and(|(_, kind, _, _, _, _, _, motion)| kind == 11 && motion == Some(14))
            && fact
                .private
                .as_ref()
                .is_some_and(|(hash, _)| hash == CAST_SCRIPT_SHA);
        for effect in &fact.effects {
            charge_effect |= effect.number == 4055 && effect.model == Some(1) && effect.attached;
            projectile |= effect.number == 4057
                && effect.owner == Some(caster)
                && effect.shot.as_ref().is_some_and(|shot| {
                    shot.param_plugin == 0x402
                        && shot.collision_plugin == 0x602
                        && shot.attack_slot == CASTER as u16
                        && shot.attack_motion == 14
                });
            if effect.number == 4015
                && effect.shot.as_ref().is_some_and(|shot| {
                    shot.param_plugin == 0x402
                        && shot.collision_plugin == 0x602
                        && shot.attack_slot == CASTER as u16
                        && shot.attack_motion == 14
                        && (1..=3).contains(&shot.parameter)
                        && shot.class == Some(1)
                        && shot.power == Some(1.9f32.to_bits())
                })
            {
                damage_effects.insert(effect.actor, effect.clone());
            }
        }
        hit |= fact.hero.is_some_and(|(now, serial, attack)| {
            now < hp && serial > cut.hero.unwrap().1 && attack == 0
        }) && fact.damage.is_some_and(|(other, owner, damage, _)| {
            owner == Some(caster) && damage > 0 && damage_effects.contains_key(&other)
        });
        if fact.tick > cut.tick {
            expected.push(fact);
        }
        if hit {
            break;
        }
    }
    assert!(
        charge_effect,
        "actual source charge4055 never admitted: {} trace={:#?}",
        h.snapshot(),
        h.trace
    );
    assert!(
        cast,
        "actual source motion14/private29 never cast: {} trace={:#?}",
        h.snapshot(),
        h.trace
    );
    assert!(
        projectile,
        "actual source4057 never inherited NPC33 APC14: {} trace={:#?}",
        h.snapshot(),
        h.trace
    );
    assert!(
        hit,
        "actual source4015 did not damage idle Jack through NPC33 APC14: {} trace={:#?}",
        h.snapshot(),
        h.trace
    );
    assert!(!expected.is_empty());
    assert!(expected.len() <= CAST_RUNS);
    let replay = h.session.seek(Tick(cut.tick), |_| false)?;
    h.runs += replay.replayed as usize;
    assert!(h.runs < MAX_RUNS);
    assert_eq!(
        replay.digest, cut.digest,
        "mid-charge checkpoint restored a different future state"
    );
    h.pad = cut_pad;
    assert_eq!(h.fact(), cut);
    for expected in &expected {
        assert_eq!(
            &h.step()?,
            expected,
            "original spell branch replay diverged at tick{}",
            expected.tick
        );
    }
    eprintln!(
        "USA NPC33 actual spell accepted: charge cut{} -> damage tick{}, {} replayed spell Runs / {} total; actual charge/cast/projectile4015 APC14 and shared RNG/sound digest match",
        cut.tick,
        h.session.tick().0,
        expected.len(),
        h.runs
    );
    Ok(())
}
