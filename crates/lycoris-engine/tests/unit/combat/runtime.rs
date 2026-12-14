use super::*;
use crate::combat::finish::{FinishCondition, FinishInvestigator};
use crate::combat::setup::OrderFlags;

#[derive(Clone)]
struct Host {
    evidence: BattleEvidence,
    effects: Vec<BattleEffect>,
    delete_reply: i32,
    liquidated: bool,
    volty_started: bool,
    busy_window: Option<u16>,
    failed_plugin: Option<(BattleId, u16)>,
    saved_field_map: Option<u16>,
    fail_next: bool,
}

fn id(number: u32) -> BattleId {
    BattleId {
        number,
        instance: 0,
    }
}

fn order(number: u32, team: u8) -> BattleOrder {
    BattleOrder {
        character: number,
        instance: 0,
        stand: 0,
        placement_a: 0,
        placement_b: 0,
        placement_c: 0,
        flags: OrderFlags(u32::from(team)),
    }
}

fn character(number: u32, team: u8) -> LifecycleCharacter {
    LifecycleCharacter {
        id: id(number),
        team,
        role: 1,
        attached: true,
        attach_status: 4,
        live: true,
        controlled: number == 1,
        hero: number == 1,
        action_can_volty: true,
        ailment_can_attack: true,
        volty_percent: 1.0,
        volty_script: Some(77),
        target: (number == 1).then_some(id(0x201)),
        ..LifecycleCharacter::default()
    }
}

impl Host {
    fn ready() -> Self {
        let mut party = [PartySlotEvidence::default(); 5];
        party[0] = PartySlotEvidence {
            number: 1,
            used: true,
        };
        Self {
            evidence: BattleEvidence {
                entry: Some(EntryEvidence {
                    current_map: 9,
                    fallback_map: 9,
                    field_running: true,
                    field_return_map: 0x409,
                    talk_window_status: 0,
                    task4_readiness: 2,
                    battle_fade_at_hold: true,
                    ..EntryEvidence::default()
                }),
                loading: Some(LoadingEvidence {
                    technique_loaded: true,
                    other_data2_loaded: true,
                    cursors_running: true,
                    ..LoadingEvidence::default()
                }),
                script_flags: Some(ScriptFlags::default()),
                characters: Some(Vec::new()),
                finish: Some(FinishEvidence {
                    characters: vec![
                        FinishCharacter {
                            team: 0,
                            hero: true,
                            leader: true,
                            hp: 10,
                            hp_max: 10,
                            ..FinishCharacter::default()
                        },
                        FinishCharacter {
                            team: 1,
                            leader: true,
                            hp: 10,
                            hp_max: 10,
                            ..FinishCharacter::default()
                        },
                    ],
                    hero_action: Some(HeroActionEvidence {
                        investigator: Some(FinishInvestigator::default()),
                        action_status: 0,
                    }),
                    ..FinishEvidence::default()
                }),
                controlled_character: Some(id(1)),
                party: Some(party),
                world_clock: Some(0),
                scene_mode: Some(0),
                end: Some(EndEvidence {
                    battle_script_live: true,
                    volty_script_live: true,
                    field_task_readiness: 2,
                    ..EndEvidence::default()
                }),
                ..BattleEvidence::default()
            },
            effects: Vec::new(),
            delete_reply: 0,
            liquidated: true,
            volty_started: true,
            busy_window: None,
            failed_plugin: None,
            saved_field_map: None,
            fail_next: false,
        }
    }

    fn clear_intro(&mut self) {
        self.evidence.script_flags.as_mut().unwrap().intro_low = false;
        self.evidence.script_flags.as_mut().unwrap().intro_high = false;
    }
}

impl BattleLifecycleHost for Host {
    fn observe(&self, _: BattlePhase) -> io::Result<BattleEvidence> {
        Ok(self.evidence.clone())
    }

    fn execute(&mut self, effect: &BattleEffect) -> io::Result<BattleReply> {
        if self.fail_next {
            self.fail_next = false;
            return Err(io::Error::other("native test failure"));
        }
        self.effects.push(effect.clone());
        match effect {
            BattleEffect::SaveFieldState => {
                if let Some(map) = self.saved_field_map {
                    self.evidence.entry.as_mut().unwrap().field_return_map = map;
                }
                Ok(BattleReply::Done)
            }
            BattleEffect::DeleteAllCharacters(_) => {
                if self.delete_reply == 0 {
                    self.evidence.characters.as_mut().unwrap().clear();
                }
                Ok(BattleReply::Integer(self.delete_reply))
            }
            BattleEffect::DeleteCharacter(id) => {
                self.evidence
                    .characters
                    .as_mut()
                    .unwrap()
                    .retain(|c| c.id != *id);
                Ok(BattleReply::Done)
            }
            BattleEffect::MakeCharacter(order) => {
                let mut new = character(order.character, order.flags.team());
                new.id.instance = order.instance;
                new.role = order.flags.role();
                new.attached = false;
                new.order_not_attached = order.flags.not_attached();
                new.attach_status = 2;
                self.evidence.characters.as_mut().unwrap().push(new);
                Ok(BattleReply::Boolean(true))
            }
            BattleEffect::SetCharacterAttached { character, value } => {
                self.evidence
                    .characters
                    .as_mut()
                    .unwrap()
                    .iter_mut()
                    .find(|c| c.id == *character)
                    .unwrap()
                    .attached = *value;
                Ok(BattleReply::Done)
            }
            BattleEffect::ActivatePlugin {
                character, number, ..
            } => {
                if self.failed_plugin == Some((*character, *number)) {
                    return Ok(BattleReply::Boolean(false));
                }
                if *number == 0x102 {
                    self.evidence
                        .characters
                        .as_mut()
                        .unwrap()
                        .iter_mut()
                        .find(|c| c.id == *character)
                        .unwrap()
                        .has_comthink_control = true;
                }
                Ok(BattleReply::Boolean(true))
            }
            BattleEffect::SetLeader(id) => {
                self.evidence
                    .characters
                    .as_mut()
                    .unwrap()
                    .iter_mut()
                    .find(|c| c.id == *id)
                    .unwrap()
                    .role = 1;
                Ok(BattleReply::Done)
            }
            BattleEffect::ReadAnimationType(_) => Ok(BattleReply::Integer(0)),
            BattleEffect::AttachCharacter(id) => {
                self.evidence
                    .characters
                    .as_mut()
                    .unwrap()
                    .iter_mut()
                    .find(|c| c.id == *id)
                    .unwrap()
                    .attach_status = 3;
                Ok(BattleReply::Done)
            }
            BattleEffect::AttachCharacterSecond {
                character: id,
                ambush,
            } => {
                // This host always accepts negation.
                assert!(!*ambush);
                self.evidence
                    .characters
                    .as_mut()
                    .unwrap()
                    .iter_mut()
                    .find(|c| c.id == *id)
                    .unwrap()
                    .attach_status = 4;
                Ok(BattleReply::Done)
            }
            BattleEffect::Window {
                number,
                parameter: WindowParameter::ReadyQuery,
                ..
            } => Ok(BattleReply::WindowBusy(self.busy_window == Some(*number))),
            BattleEffect::LiquidateAcquisition { .. } => Ok(BattleReply::Boolean(self.liquidated)),
            BattleEffect::StartVoltyScript { .. } => Ok(BattleReply::Boolean(self.volty_started)),
            BattleEffect::RollAmbushNegation => Ok(BattleReply::Boolean(true)),
            BattleEffect::ConfigFlag { number, value } => {
                let flags = self.evidence.script_flags.as_mut().unwrap();
                match number {
                    0x213 => flags.intro_low = *value,
                    0x214 => flags.intro_high = *value,
                    0xDA => flags.cleanup = *value,
                    0xDB => flags.pose = *value,
                    0x11A8 => flags.preload_field = *value,
                    0x1299 => flags.charge_volty = *value,
                    _ => {}
                }
                Ok(BattleReply::Done)
            }
            BattleEffect::ChangeGameMode(mode) => {
                self.evidence.scene_mode = Some(u32::from(*mode));
                Ok(BattleReply::Done)
            }
            BattleEffect::RunTask { number: 2, .. } => {
                self.evidence.end.as_mut().unwrap().field_initialized = true;
                Ok(BattleReply::Done)
            }
            _ => Ok(BattleReply::Done),
        }
    }
}

fn runtime(condition: FinishCondition) -> BattleRuntime {
    let mut setup = BattleSetup::default();
    setup.settings.map = 9;
    setup.settings.finish = [
        condition,
        FinishCondition::default(),
        FinishCondition::default(),
    ];
    setup.add(order(1, 0));
    setup.add(order(0x201, 1));
    BattleRuntime::new(setup, false)
}

#[test]
fn successful_negation_precedes_the_loader_and_parameter_callbacks() {
    let mut battle = runtime(FinishCondition::new(4, 600));
    battle.setup.settings.flags |= 1;
    let mut host = Host::ready();
    for _ in 0..40 {
        let frame = battle.run_host(1., &mut host).unwrap();
        if let Some(roll) = frame
            .effects
            .iter()
            .position(|e| matches!(e, BattleEffect::RollAmbushNegation))
        {
            assert!(
                frame.effects[roll + 1..].iter().any(|e| matches!(
                    e,
                    BattleEffect::AttachCharacterSecond { ambush: false, .. }
                ))
            );
            return;
        }
    }
    panic!("party attachment did not run");
}

fn loop_runtime() -> (BattleRuntime, Host) {
    let mut runtime = runtime(FinishCondition::new(4, 600));
    let mut host = Host::ready();
    for _ in 0..40 {
        if runtime.phase() == BattlePhase::BattleStart {
            host.clear_intro();
        }
        if runtime.phase() == BattlePhase::BattleLoop {
            return (runtime, host);
        }
        runtime.run_host(1.0, &mut host).unwrap();
    }
    panic!("qualified preparation did not reach BattleLoop");
}

fn windows(effects: &[BattleEffect]) -> Vec<(u16, u32)> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            BattleEffect::Window {
                number, message, ..
            } => Some((*number, *message)),
            _ => None,
        })
        .collect()
}

#[test]
fn operational_entry_waits_for_overlay_fade_packing_and_current_deletion() {
    let mut runtime = runtime(FinishCondition::new(4, 600));
    let mut host = Host::ready();
    let step = runtime.run_scene_host(&mut host).unwrap();
    assert_eq!(step.after, BattlePhase::EntryFadeAndSave);
    assert_eq!(windows(&step.effects), [(0x19, 5), (0x19, 1), (0x19, 0xC)]);
    host.evidence.entry.as_mut().unwrap().talk_window_status = 1;
    assert_eq!(
        runtime.run_scene_host(&mut host).unwrap().after,
        BattlePhase::EntryFadeAndSave
    );
    host.evidence.entry.as_mut().unwrap().talk_window_status = 0;
    let step = runtime.run_scene_host(&mut host).unwrap();
    assert_eq!(step.after, BattlePhase::EntryLoadOverlay);
    assert_eq!(
        step.effects
            .iter()
            .filter_map(|effect| match effect {
                BattleEffect::ReleaseTask(n) => Some(*n),
                _ => None,
            })
            .collect::<Vec<_>>(),
        [0, 1, 2, 3, 5, 6, 7]
    );
    assert!(runtime.setup().locked());
    host.evidence.entry.as_mut().unwrap().battle_fade_at_hold = false;
    assert!(
        runtime
            .run_scene_host(&mut host)
            .unwrap()
            .effects
            .is_empty()
    );
    host.evidence.entry.as_mut().unwrap().battle_fade_at_hold = true;
    host.evidence.entry.as_mut().unwrap().task4_readiness = 1;
    assert!(
        runtime
            .run_scene_host(&mut host)
            .unwrap()
            .effects
            .is_empty()
    );
    host.evidence.entry.as_mut().unwrap().task4_readiness = 2;
    assert_eq!(
        runtime.run_scene_host(&mut host).unwrap().after,
        BattlePhase::EntryLoadPacking
    );
    runtime.run_scene_host(&mut host).unwrap();
    host.delete_reply = 1;
    assert_eq!(
        runtime.run_scene_host(&mut host).unwrap().after,
        BattlePhase::EntryDeleteCharacters
    );
    host.delete_reply = 0;
    assert_eq!(
        runtime.run_scene_host(&mut host).unwrap().after,
        BattlePhase::EntryReleaseHold
    );
    host.evidence.entry.as_mut().unwrap().packing_busy = true;
    assert!(
        runtime
            .run_scene_host(&mut host)
            .unwrap()
            .effects
            .is_empty()
    );
    host.evidence.entry.as_mut().unwrap().packing_busy = false;
    let step = runtime.run_scene_host(&mut host).unwrap();
    assert_eq!(step.after, BattlePhase::TaskStart);
    assert!(step.effects.contains(&BattleEffect::RunTask {
        number: 4,
        flags: 0
    }));
    assert!(!step.effects.contains(&BattleEffect::PublishTaskStarted(4)));
    assert_eq!(
        runtime.task_start_host(&mut host).unwrap().after,
        BattlePhase::Start
    );
}

#[test]
fn main_order_and_pause_preserve_elapsed() {
    let (mut runtime, mut host) = loop_runtime();
    host.evidence.paused = true;
    assert!(
        runtime
            .run_main_host(5.0, &mut host)
            .unwrap()
            .effects
            .is_empty()
    );
    assert_eq!(runtime.elapsed(), 0.0);
    host.evidence.paused = false;
    host.evidence.tactics_window_doing = true;
    assert_eq!(
        runtime.run_main_host(5.0, &mut host).unwrap().effects,
        [
            BattleEffect::RunTargetCursors,
            BattleEffect::RunConversation,
            BattleEffect::RunScreenFlash
        ]
    );
    assert_eq!(runtime.elapsed(), 0.0);
    host.evidence.tactics_window_doing = false;
    let step = runtime.run_main_host(5.0, &mut host).unwrap();
    assert_eq!(step.effects.first(), Some(&BattleEffect::RunTargetCursors));
    assert_eq!(
        &step.effects[step.effects.len() - 2..],
        [BattleEffect::RunConversation, BattleEffect::RunScreenFlash]
    );
    assert_eq!(runtime.elapsed(), 5.0);
}

#[test]
fn missing_source_gate_and_host_error_do_not_commit_runtime_candidate() {
    let (mut runtime, mut host) = loop_runtime();
    let saved = runtime.clone();
    host.evidence.finish = None;
    assert_eq!(
        runtime.run_main_host(1.0, &mut host).unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(runtime, saved);
    host.fail_next = true;
    assert!(runtime.run_main_host(1.0, &mut host).is_err());
    assert_eq!(runtime, saved);
}

#[test]
fn volty_script_flags_charge_signed_upper_only_revision_and_restore_resources() {
    let (mut runtime, mut host) = loop_runtime();
    runtime.set_volty_break_host(id(1), &mut host).unwrap();
    runtime.run_main_host(1.0, &mut host).unwrap();
    let start = runtime.run_main_host(1.0, &mut host).unwrap();
    assert_eq!(start.after, BattlePhase::VoltyBreakLoop);
    assert!(start.effects.contains(&BattleEffect::InvestigatorFlag {
        character: id(1),
        bit: 3
    }));
    assert!(start.effects.contains(&BattleEffect::InvestigatorFlag {
        character: id(0x201),
        bit: 5
    }));
    host.evidence.characters.as_mut().unwrap()[0].save_volty_revision = -10;
    host.evidence.script_flags.as_mut().unwrap().charge_volty = true;
    let charge = runtime.run_main_host(1.0, &mut host).unwrap();
    assert!(charge.effects.contains(&BattleEffect::AddVolty {
        character: id(1),
        amount: -110.0
    }));
    host.evidence.characters.as_mut().unwrap()[0].save_volty_revision = 140;
    host.evidence.script_flags.as_mut().unwrap().charge_volty = true;
    assert!(
        runtime
            .run_main_host(1.0, &mut host)
            .unwrap()
            .effects
            .contains(&BattleEffect::AddVolty {
                character: id(1),
                amount: -0.0
            })
    );
    host.evidence.end.as_mut().unwrap().volty_script_live = false;
    assert_eq!(
        runtime.run_main_host(1.0, &mut host).unwrap().after,
        BattlePhase::VoltyBreakEnd
    );
    assert_eq!(
        runtime.run_main_host(1.0, &mut host).unwrap().after,
        BattlePhase::BattleLoop
    );
    assert!(runtime.pending_volty().is_none());
}

#[test]
fn finish_wins_before_pending_volty_dispatch_and_results_wait_for_liquidate() {
    let (mut runtime, mut host) = loop_runtime();
    runtime.elapsed = 599.0;
    runtime.record_killer(id(1));
    runtime.set_volty_break_host(id(1), &mut host).unwrap();
    assert_eq!(
        runtime.run_main_host(1.0, &mut host).unwrap().after,
        BattlePhase::BattlePreEnd
    );
    assert_eq!(runtime.result_word(), 0x104);
    let pre = runtime.run_main_host(1.0, &mut host).unwrap();
    assert!(pre.effects.contains(&BattleEffect::SetScriptSubject {
        mode: 1,
        script: 1,
        subject: Some(id(1))
    }));
    assert!(pre.effects.contains(&BattleEffect::SetTask {
        number: 5,
        flags: 2
    }));
    host.liquidated = false;
    let wait = runtime.run_main_host(1.0, &mut host).unwrap();
    assert_eq!(wait.after, BattlePhase::BattlePreEndWait);
    assert!(
        wait.effects
            .contains(&BattleEffect::LiquidateAcquisition { result: 0x104 })
    );
    host.liquidated = true;
    host.evidence.loading.as_mut().unwrap().trigger_busy = 1;
    assert_eq!(
        runtime.run_main_host(1.0, &mut host).unwrap().after,
        BattlePhase::BattlePreEndWait
    );
    host.evidence.loading.as_mut().unwrap().trigger_busy = 0;
    let ready = runtime.run_main_host(1.0, &mut host).unwrap();
    assert_eq!(ready.after, BattlePhase::BattleEnd);
    assert!(ready.effects.contains(&BattleEffect::SetTask {
        number: 2,
        flags: 3
    }));
}

#[test]
fn return_fades_and_starts_live_field_leaving_the_life_flag_to_step0() {
    for result in [0x104, 0x204, 0x400] {
        let (mut runtime, mut host) = loop_runtime();
        runtime.phase = BattlePhase::BattleEnd;
        runtime.result_word = result;
        runtime.setup.settings.field_life_flag = 77;
        host.evidence.end.as_mut().unwrap().battle_script_live = false;
        assert_eq!(
            runtime.run_main_host(1.0, &mut host).unwrap().after,
            BattlePhase::End
        );
        let begin = runtime.run_scene_host(&mut host).unwrap();
        assert_eq!(begin.after, BattlePhase::ReturnWait);
        assert!(begin.effects.contains(&BattleEffect::ColorFade {
            from: 0,
            to: 0x8000_0000,
            frames: 60.0,
            slot: 0,
            flags: 1
        }));
        assert_eq!(
            runtime.run_scene_host(&mut host).unwrap().after,
            BattlePhase::ReturnWait
        );
        host.evidence.end.as_mut().unwrap().field_fade_complete = true;
        runtime.run_scene_host(&mut host).unwrap();
        runtime.run_scene_host(&mut host).unwrap();
        runtime.run_scene_host(&mut host).unwrap();
        let field = runtime.run_scene_host(&mut host).unwrap();
        assert!(runtime.finished());
        // The game step's route 4 owns the placement life-flag tail.
        assert!(!field.effects.iter().any(|effect| matches!(
            effect,
            BattleEffect::ClearFieldPlacementLifeFlag(_)
                | BattleEffect::ClearInitiatingPlacementLifeFlag
                | BattleEffect::SetGameModeTag(_)
        )));
        assert_eq!(runtime.setup.settings.field_life_flag, 77);
        assert!(field.effects.iter().any(|effect| matches!(
            effect,
            BattleEffect::StartFieldFromBattle { map: 0x409, .. }
        )));
    }
}

#[test]
fn cloned_checkpoint_replays_effects_and_digest_accounts_for_hidden_state() {
    let (mut runtime, mut host) = loop_runtime();
    let saved = runtime.clone();
    let mut replay = saved.clone();
    let mut replay_host = host.clone();
    assert_eq!(
        runtime.run_main_host(3.0, &mut host).unwrap(),
        replay.run_main_host(3.0, &mut replay_host).unwrap()
    );
    assert_eq!(runtime, replay);
    let words = |runtime: &BattleRuntime| {
        let mut words = Vec::new();
        runtime.fold_digest(|word| words.push(word));
        words
    };
    assert_ne!(words(&saved), words(&runtime));
    replay.field_preload_countdown = 3;
    assert_ne!(words(&runtime), words(&replay));
    assert_eq!(runtime.retained_bytes(), runtime.setup().retained_bytes());
}

#[test]
fn live_field_save_supplies_the_return_map_before_tasks_are_released() {
    let mut runtime = BattleRuntime::new(BattleSetup::default(), false);
    let mut host = Host::ready();
    runtime.phase = BattlePhase::EntryFadeAndSave;
    host.saved_field_map = Some(388);
    let step = runtime.run_scene_host(&mut host).unwrap();
    assert_eq!(runtime.return_map, 388);
    let save = step
        .effects
        .iter()
        .position(|effect| *effect == BattleEffect::SaveFieldState)
        .unwrap();
    let release = step
        .effects
        .iter()
        .position(|effect| matches!(effect, BattleEffect::ReleaseTask(_)))
        .unwrap();
    assert!(save < release);

    runtime.phase = BattlePhase::EntryFadeAndSave;
    host.evidence.entry.as_mut().unwrap().field_running = false;
    host.evidence.entry.as_mut().unwrap().field_return_map = 97;
    host.saved_field_map = Some(490);
    let step = runtime.run_scene_host(&mut host).unwrap();
    assert_eq!(runtime.return_map, 97);
    assert!(!step.effects.contains(&BattleEffect::SaveFieldState));
}

#[test]
fn loading_holds_comthink_until_the_authored_intro_releases_battle_start() {
    let mut runtime = runtime(FinishCondition::new(4, 600));
    runtime.setup.add(order(2, 0));
    let mut host = Host::ready();
    for _ in 0..40 {
        if runtime.phase() == BattlePhase::BattleStart {
            break;
        }
        runtime.run_host(1.0, &mut host).unwrap();
    }
    assert_eq!(runtime.phase(), BattlePhase::BattleStart);
    for number in [2, 0x201] {
        let modes = host
            .effects
            .iter()
            .filter_map(|effect| match effect {
                BattleEffect::ActivatePlugin {
                    character,
                    number: 0x102,
                    mode,
                } if character.number == number => Some(*mode),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(modes, vec![1], "initial party/enemy AI must load held");
    }
    for (intro_low, intro_high) in [(true, false), (false, true), (true, true)] {
        host.evidence.script_flags.as_mut().unwrap().intro_low = intro_low;
        host.evidence.script_flags.as_mut().unwrap().intro_high = intro_high;
        let held = runtime.run_main_host(1.0, &mut host).unwrap();
        assert_eq!(runtime.phase(), BattlePhase::BattleStart);
        // BattleMain's cursor/conversation/flash managers run around every
        // state call. Either intro bit must still prevent all start effects,
        // including ComThink mode0 activation and finish-check release.
        assert_eq!(
            held.effects,
            vec![
                BattleEffect::RunTargetCursors,
                BattleEffect::RunConversation,
                BattleEffect::RunScreenFlash,
            ]
        );
    }
    host.clear_intro();
    let started = runtime.run_main_host(1.0, &mut host).unwrap();
    for number in [2, 0x201] {
        assert!(started.effects.iter().any(|effect| matches!(effect,
            BattleEffect::ActivatePlugin { character, number: 0x102, mode: 0 }
                if character.number == number)));
    }
    assert_eq!(runtime.phase(), BattlePhase::BattleLoop);
    let running = runtime.run_main_host(1.0, &mut host).unwrap();
    assert!(!running.effects.iter().any(|effect| matches!(
        effect,
        BattleEffect::ActivatePlugin {
            number: 0x102,
            mode: 1,
            ..
        }
    )));
}

#[test]
fn queer_state_setup_flag_covers_state_start_through_battle_start() {
    // The setup states are Start and LoadMapStart..BattleStart. No other
    // battle task state matches.
    use BattlePhase as P;
    let setup = [
        P::Start,
        P::LoadMapStart,
        P::LoadMapWait,
        P::ChangeMapWait,
        P::LoadPartyStart,
        P::LoadPartyWait,
        P::AttachPartyStart,
        P::AttachPartyWait,
        P::ProvisionalStart,
        P::LoadEtcStart,
        P::LoadEtcWait,
        P::AttachEtcStart,
        P::AttachEtcWait,
        P::BattleStart,
    ];
    for phase in setup {
        assert!(phase.is_battle_setup_state(), "{phase:?}");
    }
    for phase in [
        P::EntryBegin,
        P::TaskStart,
        P::BattleLoop,
        P::CampStart,
        P::CampLoop,
        P::VoltyBreakLoop,
        P::BattlePreEnd,
        P::BattleEnd,
        P::End,
        P::ReturnBegin,
        P::Finished,
    ] {
        assert!(!phase.is_battle_setup_state(), "{phase:?}");
    }
}

fn pre_end_pass(effect: &BattleEffect) -> Option<u8> {
    match effect {
        BattleEffect::DeleteTactics(_)
        | BattleEffect::StopStartingTactics(_)
        | BattleEffect::EndFormation(_) => Some(0),
        BattleEffect::ClearAilment { .. } => Some(1),
        BattleEffect::EndSuck(_) => Some(2),
        BattleEffect::AbortFinishSpecialEffects(_) => Some(3),
        _ => None,
    }
}

#[test]
fn pre_end_runs_tactics_cures_suck_ends_and_aborts_as_separate_passes() {
    // Each pass finishes for every character before the next starts, so a
    // cure never runs between another character's suck end and abort.
    let mut runtime = runtime(FinishCondition::new(4, 600));
    let mut host = Host::ready();
    host.evidence.characters = Some(
        [1, 2]
            .map(|number| LifecycleCharacter {
                ailment: 6,
                ailment_cured_by_event: true,
                ..character(number, 0)
            })
            .to_vec(),
    );
    let evidence = host.evidence.clone();
    let mut out = Vec::new();
    runtime.pre_end(&evidence, &mut host, &mut out).unwrap();
    let passes = out.iter().filter_map(pre_end_pass).collect::<Vec<_>>();
    assert_eq!(passes, [0, 0, 0, 0, 0, 0, 1, 1, 2, 2, 3, 3]);
    let cures = out
        .iter()
        .filter(|effect| matches!(effect, BattleEffect::ClearAilment { .. }))
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(
        cures,
        [1, 2].map(|number| BattleEffect::ClearAilment {
            character: id(number),
            neglect: false,
        })
    );
}

fn battle_end_pass(effect: &BattleEffect) -> Option<u8> {
    match effect {
        BattleEffect::ClearAilment { neglect: true, .. } | BattleEffect::CureEffect(_) => Some(0),
        BattleEffect::DeleteCharacter(_) | BattleEffect::StopRotate(_) => Some(1),
        _ => None,
    }
}

#[test]
fn battle_end_cures_every_member_before_deleting_any() {
    let mut runtime = runtime(FinishCondition::new(4, 600));
    let mut host = Host::ready();
    host.evidence.script_flags.as_mut().unwrap().cleanup = true;
    host.evidence.characters = Some(
        [(1, 0), (0x201, 1)]
            .map(|(number, team)| LifecycleCharacter {
                ailment: 6,
                cure_on_finish_effect: true,
                ..character(number, team)
            })
            .to_vec(),
    );
    let evidence = host.evidence.clone();
    let mut out = Vec::new();
    runtime.battle_end(&evidence, &mut host, &mut out).unwrap();
    let passes = out.iter().filter_map(battle_end_pass).collect::<Vec<_>>();
    assert_eq!(passes, [0, 0, 0, 0, 1, 1]);
    // The enemy is deleted; the controlled hero only stops.
    assert!(out.contains(&BattleEffect::DeleteCharacter(id(0x201))));
    assert!(out.contains(&BattleEffect::StopRotate(id(1))));
}

#[test]
fn map_wait_uses_the_slot_selected_at_load_start() {
    for slot in [0u8, 2] {
        let mut runtime = runtime(FinishCondition::new(4, 600));
        let mut host = Host::ready();
        if slot == 2 {
            let entry = host.evidence.entry.as_mut().unwrap();
            entry.current_map = 8;
            entry.secondary_map = Some(9);
        }
        for _ in 0..40 {
            if runtime.phase() == BattlePhase::LoadMapWait {
                break;
            }
            runtime.run_host(1.0, &mut host).unwrap();
        }
        assert_eq!(runtime.phase(), BattlePhase::LoadMapWait);
        host.evidence.loading.as_mut().unwrap().loading_slots = 1 << slot;
        runtime.run_host(1.0, &mut host).unwrap();
        assert_eq!(runtime.phase(), BattlePhase::LoadMapWait);
        host.evidence.loading.as_mut().unwrap().loading_slots = 2;
        let result = runtime.run_host(1.0, &mut host).unwrap();
        assert_ne!(runtime.phase(), BattlePhase::LoadMapWait);
        if slot == 2 {
            assert!(result.effects.iter().any(|e| matches!(
                e,
                BattleEffect::ChangeMap {
                    slot: 2,
                    map: 9,
                    ..
                }
            )));
        } else {
            assert!(
                result
                    .effects
                    .iter()
                    .any(|e| matches!(e, BattleEffect::SettingMap(2)))
            );
        }
    }
}
