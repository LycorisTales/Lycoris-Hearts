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
            BattleEffect::AttachCharacterSecond(id) => {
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
fn quiet_entry_skips_only_native_battle_in_fade_hold_and_sound() {
    let mut runtime = runtime(FinishCondition::new(4, 600));
    runtime.quiet = true;
    let mut host = Host::ready();
    host.evidence.entry.as_mut().unwrap().battle_fade_at_hold = false;
    runtime.run_scene_host(&mut host).unwrap();
    let step = runtime.run_scene_host(&mut host).unwrap();
    assert!(!step.effects.iter().any(|e| matches!(
        e,
        BattleEffect::BattleInFade { .. }
            | BattleEffect::PauseBgm { .. }
            | BattleEffect::PlaySe { .. }
    )));
    assert_eq!(
        runtime.run_scene_host(&mut host).unwrap().after,
        BattlePhase::EntryLoadPacking
    );
}

#[test]
fn intro_flags_are_owned_by_script_and_finish_init_repeats_while_window_busy() {
    let mut runtime = runtime(FinishCondition::new(4, 600));
    let mut host = Host::ready();
    for _ in 0..30 {
        if runtime.phase() == BattlePhase::AttachEtcWait {
            break;
        }
        runtime.run_host(1.0, &mut host).unwrap();
    }
    assert_eq!(runtime.phase(), BattlePhase::AttachEtcWait);
    host.busy_window = Some(0xE);
    let a = runtime.run_host(1.0, &mut host).unwrap();
    let b = runtime.run_host(1.0, &mut host).unwrap();
    assert_eq!(a.effects, b.effects);
    assert_eq!(windows(&a.effects), [(8, 0xD), (0xE, 0xD)]);
    assert!(
        a.effects
            .contains(&BattleEffect::Finish(FinishEffect::WriteCountdown(
                super::super::finish::CountdownValue::Known(600)
            )))
    );
    host.busy_window = None;
    runtime.run_host(1.0, &mut host).unwrap();
    assert_eq!(runtime.phase(), BattlePhase::BattleStart);
    assert_eq!(
        runtime.run_host(1.0, &mut host).unwrap().after,
        BattlePhase::BattleStart
    );
    host.clear_intro();
    let started = runtime.run_host(1.0, &mut host).unwrap();
    assert_eq!(started.after, BattlePhase::BattleLoop);
    assert!(
        started
            .effects
            .contains(&BattleEffect::InitializeAcquisition)
    );
}

#[test]
fn native_main_order_and_pause_preserve_elapsed() {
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
fn immediate_camp_bracket_waits_for_real_scene_mode_exit() {
    let (mut runtime, mut host) = loop_runtime();
    let started = runtime.start_camp_host(&mut host).unwrap().unwrap();
    assert_eq!(
        windows(&started.effects),
        [(8, 0xA), (0xE, 0xA), (0x10, 4), (0x10, 8), (0x15, 0xA)]
    );
    assert_eq!(runtime.phase(), BattlePhase::CampLoop);
    assert!(runtime.start_camp_host(&mut host).unwrap().is_none());
    for _ in 0..3 {
        runtime.run_main_host(100.0, &mut host).unwrap();
    }
    assert_eq!(runtime.elapsed(), 0.0);
    assert_eq!(runtime.phase(), BattlePhase::CampLoop);
    host.evidence.scene_mode = Some(0);
    runtime.run_main_host(1.0, &mut host).unwrap();
    assert_eq!(runtime.phase(), BattlePhase::CampEnd);
    let ended = runtime.run_main_host(1.0, &mut host).unwrap();
    assert_eq!(ended.after, BattlePhase::BattleLoop);
    assert_eq!(
        windows(&ended.effects),
        [(8, 0xB), (0xE, 0xB), (0x10, 9), (0x10, 3), (0x15, 0xB)]
    );
    assert!(ended.effects.contains(&BattleEffect::PopEnvironment(
        SaveEnvironment::BattleCharacters
    )));
}

#[test]
fn pending_volty_failure_leaves_native_request_latched_and_pops_only_once() {
    let (mut runtime, mut host) = loop_runtime();
    assert!(
        runtime
            .set_volty_break_host(id(1), &mut host)
            .unwrap()
            .is_some()
    );
    host.evidence
        .characters
        .as_mut()
        .unwrap()
        .iter_mut()
        .find(|c| c.id == id(0x201))
        .unwrap()
        .live = false;
    let failed = runtime.run_main_host(1.0, &mut host).unwrap();
    assert_eq!(failed.after, BattlePhase::BattleLoop);
    assert!(failed.effects.contains(&BattleEffect::PopEnvironment(
        SaveEnvironment::BattleCharacters
    )));
    assert!(runtime.pending_volty().is_some());
    assert!(runtime.is_halting(true, &host.evidence));
    assert!(!runtime.is_halting(false, &host.evidence));
    assert!(
        runtime
            .set_volty_break_host(id(1), &mut host)
            .unwrap()
            .is_none()
    );
    assert!(
        !runtime
            .run_main_host(1.0, &mut host)
            .unwrap()
            .effects
            .contains(&BattleEffect::PopEnvironment(
                SaveEnvironment::BattleCharacters
            ))
    );
}

#[test]
fn volty_eligibility_rechecks_at_start_and_never_guesses_attack_script() {
    let (mut runtime, mut host) = loop_runtime();
    host.evidence.characters.as_mut().unwrap()[0].formation_member = true;
    assert!(
        runtime
            .set_volty_break_host(id(1), &mut host)
            .unwrap()
            .is_none()
    );
    host.evidence.characters.as_mut().unwrap()[0].formation_member = false;
    runtime.set_volty_break_host(id(1), &mut host).unwrap();
    runtime.run_main_host(1.0, &mut host).unwrap();
    assert_eq!(runtime.phase(), BattlePhase::VoltyBreakStart);
    host.evidence.characters.as_mut().unwrap()[0].volty_script = None;
    let saved = runtime.clone();
    assert_eq!(
        runtime.run_main_host(1.0, &mut host).unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(runtime, saved);
    host.evidence.characters.as_mut().unwrap()[0].action_can_volty = false;
    let refused = runtime.run_main_host(1.0, &mut host).unwrap();
    assert_eq!(refused.after, BattlePhase::BattleLoop);
    assert!(runtime.pending_volty().is_none());
}

#[test]
fn failed_volty_script_allocation_restores_characters_without_investigator_updates() {
    let (mut runtime, mut host) = loop_runtime();
    runtime.set_volty_break_host(id(1), &mut host).unwrap();
    runtime.run_main_host(1.0, &mut host).unwrap();
    host.volty_started = false;
    let step = runtime.run_main_host(1.0, &mut host).unwrap();
    assert_eq!(step.after, BattlePhase::BattleLoop);
    assert!(runtime.pending_volty().is_none());
    assert!(step.effects.contains(&BattleEffect::PopEnvironment(
        SaveEnvironment::BattleCharacters
    )));
    assert!(!step.effects.iter().any(|effect| matches!(
        effect,
        BattleEffect::ClearVoltyScriptFlag4 { .. }
            | BattleEffect::InvestigatorFlag { .. }
            | BattleEffect::LoadBattleSubMotion(_)
    )));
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
fn cleanup_and_pose_use_current_roster_and_controlled_character_native_exception() {
    let (mut runtime, mut host) = loop_runtime();
    runtime.phase = BattlePhase::BattleEnd;
    runtime.result_word = 0x104;
    host.evidence.characters.as_mut().unwrap().extend([
        LifecycleCharacter {
            effect: true,
            ..character(0x222, 0)
        },
        LifecycleCharacter {
            live: false,
            ..character(2, 0)
        },
    ]);
    host.evidence.script_flags.as_mut().unwrap().cleanup = true;
    host.evidence.script_flags.as_mut().unwrap().pose = true;
    let step = runtime.run_main_host(1.0, &mut host).unwrap();
    assert!(
        step.effects
            .contains(&BattleEffect::DeleteCharacter(id(0x222)))
    );
    assert!(step.effects.contains(&BattleEffect::DeleteCharacter(id(2))));
    assert!(
        step.effects
            .contains(&BattleEffect::DeleteCharacter(id(0x201)))
    );
    let poses = step
        .effects
        .iter()
        .filter_map(|effect| match effect {
            BattleEffect::Pose { character, pose } => Some((*character, *pose)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(poses, [(id(1), 5)]);
    let conversations = step
        .effects
        .iter()
        .filter(|effect| {
            matches!(
                effect,
                BattleEffect::SetConversationEnding(_)
                    | BattleEffect::DeleteConversationRequests
                    | BattleEffect::BattleWinMessage(_)
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        conversations,
        [
            &BattleEffect::SetConversationEnding(false),
            &BattleEffect::DeleteConversationRequests,
            &BattleEffect::BattleWinMessage(Some(id(1))),
            &BattleEffect::SetConversationEnding(true),
        ]
    );
    runtime.result_word = 0x400;
    host.evidence.characters.as_mut().unwrap()[0].team = 2;
    host.evidence.characters.as_mut().unwrap()[0].live = false;
    host.evidence.script_flags.as_mut().unwrap().cleanup = true;
    assert!(
        !runtime
            .run_main_host(1.0, &mut host)
            .unwrap()
            .effects
            .contains(&BattleEffect::DeleteCharacter(id(1)))
    );
}

#[test]
fn field_preload_uses_three_following_runs_and_due_load_precedes_rearm() {
    let (mut runtime, mut host) = loop_runtime();
    runtime.phase = BattlePhase::BattleEnd;
    host.evidence.script_flags.as_mut().unwrap().preload_field = true;
    let preload = BattleEffect::LoadMap {
        map: 9,
        mode: 1,
        preload: true,
    };
    assert!(
        !runtime
            .run_main_host(1.0, &mut host)
            .unwrap()
            .effects
            .contains(&preload)
    );
    for _ in 0..2 {
        assert!(
            !runtime
                .run_main_host(1.0, &mut host)
                .unwrap()
                .effects
                .contains(&preload)
        );
    }
    host.evidence.script_flags.as_mut().unwrap().preload_field = true;
    let due = runtime.run_main_host(1.0, &mut host).unwrap();
    let load = due
        .effects
        .iter()
        .position(|effect| effect == &preload)
        .unwrap();
    let arm = due
        .effects
        .iter()
        .position(|effect| {
            effect
                == &BattleEffect::ConfigFlag {
                    number: 0x11A8,
                    value: false,
                }
        })
        .unwrap();
    assert!(load < arm);
    host.evidence.end.as_mut().unwrap().event_return_enabled = true;
    for _ in 0..3 {
        assert!(
            !runtime
                .run_main_host(1.0, &mut host)
                .unwrap()
                .effects
                .contains(&preload)
        );
    }
}

#[test]
fn watcher_teardown_is_unpaused_and_exactly_five_requires_extra_step_zero_run() {
    let (mut runtime, mut host) = loop_runtime();
    host.evidence.paused = true;
    host.evidence.characters = Some((1..=5).map(|number| character(number, 0)).collect());
    let first = runtime.task_end_host(&mut host).unwrap();
    assert!(!first.complete);
    assert_eq!(first.effects.len(), 5);
    assert_eq!(runtime.teardown_step, 0);
    assert!(host.evidence.characters.as_ref().unwrap().is_empty());
    assert!(!runtime.task_end_host(&mut host).unwrap().complete);
    host.delete_reply = 1;
    assert!(!runtime.task_end_host(&mut host).unwrap().complete);
    host.delete_reply = 0;
    let done = runtime.task_end_host(&mut host).unwrap();
    assert!(done.complete);
    assert!(!runtime.setup().locked());
    assert!(
        done.effects
            .contains(&BattleEffect::RevivePersistentKnockedOutPersons)
    );
    assert!(done.effects.contains(&BattleEffect::ConfigFlag {
        number: 0xDC,
        value: false
    }));
    assert!(runtime.task_end_host(&mut host).unwrap().effects.is_empty());
}

#[test]
fn authored_field_return_starts_in_scene_before_battle_end_script_finishes() {
    let (mut runtime, mut host) = loop_runtime();
    runtime.phase = BattlePhase::BattleEnd;
    runtime.result_word = 0x0205;
    host.evidence.scene_mode = Some(1);
    host.evidence.end.as_mut().unwrap().battle_script_live = true;
    let step = runtime.run_scene_host(&mut host).unwrap();
    assert_eq!(step.before, BattlePhase::BattleEnd);
    assert_eq!(step.after, BattlePhase::ReturnWait);
    assert!(step.effects.contains(&BattleEffect::ReleaseTask(4)));
    assert!(step.effects.contains(&BattleEffect::SetTask {
        number: 2,
        flags: 3
    }));
    assert!(!runtime.teardown_complete());
    assert!(
        runtime
            .run_main_host(1.0, &mut host)
            .unwrap()
            .effects
            .is_empty()
    );
}

#[test]
fn return_fades_and_starts_live_field_then_clears_life_flag_only_for_list_one() {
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
        assert_eq!(
            field
                .effects
                .contains(&BattleEffect::ClearFieldPlacementLifeFlag(77)),
            result == 0x104
        );
        assert!(
            field
                .effects
                .contains(&BattleEffect::ClearInitiatingPlacementLifeFlag)
        );
        assert!(field.effects.iter().any(|effect| matches!(
            effect,
            BattleEffect::StartFieldFromBattle { map: 0x409, .. }
        )));
    }
}

#[test]
fn cloned_checkpoint_replays_effects_and_digest_accounts_for_hidden_native_state() {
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
fn locked_return_keeps_initiating_life_flag_but_still_clears_list_one_event_flag() {
    for result in [0x104, 0x204] {
        let (mut runtime, mut host) = loop_runtime();
        runtime.phase = BattlePhase::ReturnFieldStart;
        runtime.result_word = result;
        runtime.setup.settings.field_life_flag = 77;
        let end = host.evidence.end.as_mut().unwrap();
        end.field_initialized = true;
        end.battle_settings_locked = true;
        let step = runtime.run_scene_host(&mut host).unwrap();
        assert_eq!(
            step.effects
                .contains(&BattleEffect::ClearFieldPlacementLifeFlag(77)),
            result == 0x104
        );
        assert!(
            !step
                .effects
                .contains(&BattleEffect::ClearInitiatingPlacementLifeFlag)
        );
        assert_eq!(runtime.setup.settings.field_life_flag, 77);
    }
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
fn field_return_resumes_scripts_before_discarding_scene_environment() {
    let (mut runtime, mut host) = loop_runtime();
    runtime.phase = BattlePhase::ReturnReleaseHold;
    runtime.scene_environment = true;
    let step = runtime.run_scene_host(&mut host).unwrap();
    assert_eq!(
        step.effects,
        [
            BattleEffect::ScriptTransitionHalt(false),
            BattleEffect::PopEnvironment(SaveEnvironment::Scene),
            BattleEffect::RunTask {
                number: 2,
                flags: 0
            },
            BattleEffect::ConfigFlag {
                number: 0,
                value: false
            },
        ]
    );
}

#[test]
fn order_not_attach_is_separate_from_attached_ae_bit_and_failed_plugins_delete() {
    let (mut runtime, mut host) = loop_runtime();
    runtime.phase = BattlePhase::AttachPartyStart;
    host.evidence.characters.as_mut().unwrap()[0].attached = true;
    let attached = runtime.run_main_host(1.0, &mut host).unwrap();
    assert!(
        attached
            .effects
            .contains(&BattleEffect::AttachCharacter(id(1)))
    );
    runtime.phase = BattlePhase::AttachPartyStart;
    host.evidence.characters.as_mut().unwrap()[0].order_not_attached = true;
    let suppressed = runtime.run_main_host(1.0, &mut host).unwrap();
    assert!(
        !suppressed
            .effects
            .contains(&BattleEffect::AttachCharacter(id(1)))
    );
    runtime.phase = BattlePhase::LoadPartyStart;
    host.evidence.characters.as_mut().unwrap().clear();
    host.failed_plugin = Some((id(0x201), 0x401));
    let load = runtime.run_main_host(1.0, &mut host).unwrap();
    assert!(
        load.effects
            .contains(&BattleEffect::DeleteCharacter(id(0x201)))
    );
    assert!(
        !host
            .evidence
            .characters
            .as_ref()
            .unwrap()
            .iter()
            .any(|c| c.id == id(0x201))
    );
}

#[test]
fn common_load_table_retains_all_independent_native_revision_fields() {
    let orders = common_character_loads();
    assert_eq!(orders.len(), 35);
    assert_eq!(
        orders[0],
        CharacterLoadOrder {
            character: 0xFA1,
            model: 1,
            animation: 0x1401,
            action: 0
        }
    );
    assert_eq!(
        orders[17],
        CharacterLoadOrder {
            character: 0x1003,
            model: 2,
            animation: 0,
            action: 0
        }
    );
    assert_eq!(
        orders[26],
        CharacterLoadOrder {
            character: 0x108A,
            model: 1,
            animation: 0,
            action: 1
        }
    );
    assert_eq!(
        orders.last().unwrap(),
        &CharacterLoadOrder {
            character: 0x10C5,
            model: 1,
            animation: 0,
            action: 0
        }
    );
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
