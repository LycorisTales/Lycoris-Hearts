use super::*;
use crate::checkpoint::WorldState;
use crate::combat::{
    effects::EffectActor,
    formation::FormationController,
    formation_navigation::FormationHermitePool,
    movement::{LandscapeLine, find_cross_line_2d},
};
use crate::flags::EventFlags;
use crate::world::{PlaybackPolicy, World};
use lycoris_core::GameBuild;
use std::collections::BTreeMap;

fn id(index: u16) -> ActorId {
    ActorId {
        index,
        generation: 3,
    }
}
fn facts(index: u16, position: [f32; 3]) -> FormationActionFacts {
    FormationActionFacts {
        actor: FormationActor {
            identity: EffectActor {
                actor: id(index),
                character: u32::from(index) + 1000,
                instance: 0,
            },
            team: 1,
            rank: 1,
            native_order: true,
            party_index: -1,
            ailment: 0,
            volty: 100,
            action_status: 1,
            control_id: 0x100,
            previous_control: None,
            control_locked: false,
            formation_init_result: 0,
            skill: 0,
            skill_level: 0,
            intensify_link: [0; 4],
            intensify_link_max: 0,
            save_volty: 0,
            damage: None,
            last_attack_frame: None,
            hp: 100,
            hp_max: 100,
            position,
            yaw: 0.0,
            radius: 10.0,
            collision_radius: Some(10.0),
            model_motion_running: false,
        },
        attack_refused: false,
        can_first_attack: true,
        can_rotate: true,
        target: None,
        attack_hits: 0,
        attack_guards: 0,
        attack_parameter: -1,
        pad_controlled: false,
        touching_wall: false,
        posture: [0.0; 3],
    }
}
#[derive(Clone)]
struct Host {
    facts: BTreeMap<ActorId, FormationActionFacts>,
    effects: Vec<FormationEffectFacts>,
    commands: Vec<FormationActionCommand>,
    create: bool,
    hermite: bool,
    reserve: bool,
    selected: i32,
    camera: Option<FormationCameraFacts>,
    next: u16,
    lines: Vec<LandscapeLine>,
    native_hermite: Option<FormationHermitePool>,
}
impl Host {
    fn new() -> Self {
        Self {
            facts: [
                facts(0, [0.0, 0.0, 0.0]),
                facts(1, [20.0, 0.0, 0.0]),
                facts(2, [0.0, 0.0, 100.0]),
            ]
            .into_iter()
            .map(|facts| (facts.actor.identity.actor, facts))
            .collect(),
            effects: Vec::new(),
            commands: Vec::new(),
            create: true,
            hermite: true,
            reserve: true,
            selected: 4,
            camera: None,
            next: 100,
            lines: Vec::new(),
            native_hermite: None,
        }
    }
    fn manager(&self, formation: i32) -> FormationManager {
        let actors: Vec<_> = self.facts.values().map(|facts| facts.actor).collect();
        let mut controller = FormationController::default();
        assert!(
            controller
                .start(formation, id(0), &actors, &EventFlags::from_words([0; 256]))
                .unwrap()
                .accepted
        );
        let mut manager = controller.managers.remove(0);
        manager.state = FormationState::Active;
        manager.started = true;
        manager
    }
    fn actor_mut(&mut self, index: u16) -> &mut FormationActionFacts {
        self.facts.get_mut(&id(index)).unwrap()
    }
}
impl FormationActionHost for Host {
    fn actor(&self, id: ActorId) -> io::Result<FormationActionFacts> {
        self.facts
            .get(&id)
            .copied()
            .ok_or_else(|| invalid("test facts absent"))
    }
    fn effects(&self) -> &[FormationEffectFacts] {
        &self.effects
    }
    fn execute(&mut self, command: FormationActionCommand) -> io::Result<FormationActionReply> {
        self.commands.push(command.clone());
        match command {
            FormationActionCommand::ReserveWaveSummon { .. } => {
                Ok(FormationActionReply::Bool(self.reserve))
            }
            FormationActionCommand::AllocateHermite => Ok(FormationActionReply::Controller(
                if let Some(pool) = &mut self.native_hermite {
                    pool.allocate()?
                } else {
                    self.hermite.then_some(7)
                },
            )),
            FormationActionCommand::ConfigureHermite {
                controller,
                times,
                points,
            } => {
                if let Some(pool) = &mut self.native_hermite {
                    pool.configure(controller, times, points)?;
                }
                Ok(FormationActionReply::None)
            }
            FormationActionCommand::SampleHermite { controller, time } => Ok(
                FormationActionReply::Vector(if let Some(pool) = &self.native_hermite {
                    pool.sample(controller, time)?
                } else {
                    [time, 2.0 * time, 0.0]
                }),
            ),
            FormationActionCommand::ReleaseHermite { controller } => {
                if let Some(pool) = &mut self.native_hermite {
                    pool.release(controller)?;
                }
                Ok(FormationActionReply::None)
            }
            FormationActionCommand::TerrainHeight { .. } => Ok(FormationActionReply::Float(12.0)),
            FormationActionCommand::CrossTerrainLine { from, to } => {
                Ok(FormationActionReply::Point(
                    find_cross_line_2d(from, to, &self.lines)?.map(|cross| cross.point),
                ))
            }
            FormationActionCommand::NearestTerrainPoint { .. } => {
                Ok(FormationActionReply::Point(None))
            }
            FormationActionCommand::CameraFacts => Ok(FormationActionReply::Camera(self.camera)),
            FormationActionCommand::RotateTo { actor, yaw, .. } => {
                self.facts.get_mut(&actor).unwrap().actor.yaw = yaw;
                Ok(FormationActionReply::Int(0))
            }
            FormationActionCommand::SetPosition { actor, position } => {
                if let Some(facts) = self.facts.get_mut(&actor) {
                    facts.actor.position = position;
                }
                Ok(FormationActionReply::None)
            }
            FormationActionCommand::SetPosture { actor, posture } => {
                let facts = self.facts.get_mut(&actor).unwrap();
                facts.posture = posture;
                facts.actor.yaw = posture[1];
                Ok(FormationActionReply::None)
            }
            FormationActionCommand::SelectFormationAttack { .. } => {
                Ok(FormationActionReply::Int(self.selected))
            }
            FormationActionCommand::TacticsEffect { owner, .. }
            | FormationActionCommand::Shockwave { owner, .. } => {
                let made = self.create.then_some(id(self.next));
                self.next += 1;
                if let Some(actor) = made {
                    self.effects.push(FormationEffectFacts {
                        actor,
                        owner: Some(owner),
                        position: [0.0; 3],
                        attack_hits: 0,
                        attack_guards: 0,
                    });
                }
                Ok(FormationActionReply::Actor(made))
            }
            FormationActionCommand::PutHitmark { .. } => {
                let made = self.create.then_some(id(self.next));
                self.next += 1;
                Ok(FormationActionReply::Actor(made))
            }
            FormationActionCommand::SummonEffect { .. } => {
                let made = self.create.then_some(u32::from(self.next));
                self.next += 1;
                Ok(FormationActionReply::Controller(made))
            }
            _ => Ok(FormationActionReply::None),
        }
    }
}
fn frame(sync: f32) -> FormationActionFrame {
    FormationActionFrame {
        sync,
        square_accumulator: None,
    }
}

#[test]
fn arrow_runs_before_base_and_waits_for_contact_then_exact_timeout() {
    let mut host = Host::new();
    let mut manager = host.manager(7);
    let mut state = FormationActionState::default();
    host.actor_mut(0).attack_refused = true;
    state.pre_base(&mut manager, &mut host, frame(1.0)).unwrap();
    assert!(state.arrow.active);
    assert!(!manager.can_finish());
    assert_eq!(state.arrow.timer, 0.0);
    assert!(host.commands.iter().any(
        |cmd| matches!(cmd,FormationActionCommand::MoveToDirection {speed,..} if *speed==1.5)
    ));
    host.effects[0].attack_hits = 1;
    state.pre_base(&mut manager, &mut host, frame(1.0)).unwrap();
    assert_eq!(state.arrow.timer, 120.0);
    state
        .pre_base(&mut manager, &mut host, frame(119.0))
        .unwrap();
    assert_eq!(state.arrow.timer, 1.0);
    state.pre_base(&mut manager, &mut host, frame(1.0)).unwrap();
    assert!(!state.arrow.active);
    assert!(manager.can_finish());
    assert!(host.commands.iter().any(|cmd| matches!(
        cmd,
        FormationActionCommand::Bend {
            kind: 1,
            first: 5.0,
            second: 10.0,
            third: 15.0,
            ..
        }
    )));
}

#[test]
fn arrow_wall_upkeep_preserves_fraction_and_has_no_save_volty_reduction() {
    let mut host = Host::new();
    let mut manager = host.manager(7);
    let mut state = FormationActionState::default();
    host.actor_mut(0).attack_refused = true;
    host.actor_mut(0).touching_wall = true;
    host.actor_mut(0).actor.save_volty = 100;
    state.pre_base(&mut manager, &mut host, frame(4.0)).unwrap();
    assert_eq!(manager.carry, 0.0);
    state.pre_base(&mut manager, &mut host, frame(1.0)).unwrap();
    assert_eq!(manager.carry, -1.0);
    assert_eq!(state.arrow.wall_carry, 0.0);
    assert!(state.arrow.hitmark.is_some());
    host.actor_mut(0).touching_wall = false;
    state.pre_base(&mut manager, &mut host, frame(1.0)).unwrap();
    assert!(state.arrow.hitmark.is_none());
    assert!(
        host.commands
            .iter()
            .any(|cmd| matches!(cmd, FormationActionCommand::StopHitmark { .. }))
    );
}

#[test]
fn wide_completes_three_attacks_and_restores_attack_prohibition() {
    let mut host = Host::new();
    let mut manager = host.manager(6);
    let mut state = FormationActionState::default();
    host.actor_mut(0).attack_refused = true;
    host.actor_mut(0).pad_controlled = true;
    for _ in 0..10 {
        state
            .post_base(&mut manager, &mut host, frame(1.0))
            .unwrap();
    }
    assert_eq!(state.wide[0].stage, 0);
    let attacks: Vec<_> = host
        .commands
        .iter()
        .filter_map(|cmd| {
            if let FormationActionCommand::Attack { actor, attack, .. } = cmd {
                (*actor == id(0)).then_some(*attack)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(attacks, [-1, -1, -1]);
    let yaws: Vec<_> = host
        .commands
        .iter()
        .filter_map(|cmd| {
            if let FormationActionCommand::RotateTo { actor, yaw, .. } = cmd {
                (*actor == id(0)).then_some(yaw.to_bits())
            } else {
                None
            }
        })
        .collect();
    assert_eq!(yaws, [0, 0x4006_0a92, 0xc006_0a92, 0]);
    assert!(
        host.commands
            .contains(&FormationActionCommand::ProhibitAttack {
                actor: id(0),
                value: true
            })
    );
}

#[test]
fn wide_null_shockwave_still_charges_save_volty_cost() {
    let mut host = Host::new();
    let mut manager = host.manager(6);
    let mut state = FormationActionState::default();
    host.actor_mut(0).actor.action_status = 13;
    host.actor_mut(0).attack_parameter = 0;
    host.actor_mut(0).actor.save_volty = 20;
    host.create = false;
    state
        .post_base(&mut manager, &mut host, frame(1.0))
        .unwrap();
    assert_eq!(manager.carry, 0.0);
    state
        .post_base(&mut manager, &mut host, frame(1.0))
        .unwrap();
    assert_eq!(manager.carry, -0.4);
    state
        .post_base(&mut manager, &mut host, frame(1.0))
        .unwrap();
    assert_eq!(manager.carry, -0.4);
    assert!(state.wide[0].shockwave);
}

#[test]
fn square_portable_sum_uses_all_members_and_translates_with_the_formation() {
    let start = |translation: [f32; 3]| {
        let mut host = Host::new();
        for (slot, position) in [[3.0, 0.0, 9.0], [24.0, -6.0, -9.0], [-9.0, 18.0, 27.0]]
            .into_iter()
            .enumerate()
        {
            host.actor_mut(slot as u16).actor.position =
                std::array::from_fn(|axis| position[axis] + translation[axis]);
        }
        let mut manager = host.manager(9);
        let mut state = FormationActionState::default();
        state.mark_square_ready(1, true).unwrap();
        state.mark_square_ready(2, true).unwrap();
        host.actor_mut(0).attack_refused = true;
        state
            .post_base(&mut manager, &mut host, frame(1.0))
            .unwrap();
        assert_eq!(state.square.stage, SquareStage::Spinning);
        assert_eq!(state.square.active, [true, true, true, false]);
        assert!(
            host.commands
                .contains(&FormationActionCommand::SetPosition {
                    actor: state.square.spin.unwrap(),
                    position: state.square.center,
                })
        );
        state.square
    };
    let original = start([0.0; 3]);
    let translation = [30.0, -12.0, 60.0];
    let moved = start(translation);
    assert_eq!(original.center, [6.0, 4.0, 9.0]);
    for axis in 0..3 {
        assert!((moved.center[axis] - original.center[axis] - translation[axis]).abs() < 0.0001);
        assert!((moved.angles[axis] - original.angles[axis]).abs() < 0.0001);
    }
    assert_eq!(original.radius, 3.0);
    assert_eq!(moved.radius, original.radius);
}

#[test]
fn square_keeps_native_rotation_camera_restoration_and_cooldown() {
    let mut host = Host::new();
    let mut manager = host.manager(9);
    let mut state = FormationActionState::default();
    state.mark_square_ready(1, true).unwrap();
    state.mark_square_ready(2, true).unwrap();
    host.actor_mut(0).attack_refused = true;
    host.actor_mut(0).actor.save_volty = 50;
    host.camera = Some(FormationCameraFacts {
        target: Some(id(1)),
        coefficient: 0.25,
    });
    state
        .post_base(
            &mut manager,
            &mut host,
            FormationActionFrame {
                sync: 1.0,
                square_accumulator: Some([0.0; 3]),
            },
        )
        .unwrap();
    assert_eq!(manager.carry, -5.0);
    assert_eq!(state.square.stage, SquareStage::Spinning);
    assert!(!manager.can_finish());
    assert_eq!(
        state.square.center,
        [20.0 * (1.0 / 3.0), 0.0, 100.0 * (1.0 / 3.0)]
    );
    assert_eq!(state.square.camera_coefficient, Some(0.75));
    state
        .post_base(&mut manager, &mut host, frame(120.0))
        .unwrap();
    assert_eq!(state.square.stage, SquareStage::Cooldown);
    assert!(manager.can_finish());
    assert!(
        host.commands
            .contains(&FormationActionCommand::CameraCoefficient {
                coefficient: 0.75,
                frames: 60.0
            })
    );
    assert!(
        host.commands
            .contains(&FormationActionCommand::CollisionAttribute {
                actor: id(1),
                mask: 5,
                value: 5
            })
    );
    state
        .post_base(&mut manager, &mut host, frame(60.0))
        .unwrap();
    assert_eq!(state.square.stage, SquareStage::Ready);
}

#[test]
fn wave_leader_uses_wrapped_predecessor_and_native_hermite_owner() {
    let mut host = Host::new();
    let mut manager = host.manager(1);
    let mut state = FormationActionState::default();
    host.actor_mut(0).actor.action_status = 13;
    state
        .post_base(&mut manager, &mut host, frame(1.0))
        .unwrap();
    assert_eq!(state.wave[0].stage, WaveMemberStage::WaitingContact);
    host.actor_mut(0).actor.action_status = 1;
    state
        .post_base(&mut manager, &mut host, frame(1.0))
        .unwrap();
    let summon = state.wave[0].summon.unwrap();
    assert_eq!(summon.stage, WaveSummonStage::Moving);
    assert!((summon.target[2] - 400.0).abs() < 0.001);
    assert_eq!(summon.controller, Some(7));
    assert!(!manager.can_finish());
    assert!(host.commands.iter().any(|cmd|matches!(cmd,FormationActionCommand::ConfigureHermite {times,points,..} if times[0]==0.0 && times[1]==0.5*times[2] && points[0][1]==12.0 && points[2]==[0.0;3])));
    state
        .post_base(&mut manager, &mut host, frame(2.0))
        .unwrap();
    assert!(host.commands.contains(&FormationActionCommand::SetDiffer {
        actor: id(0),
        delta: [-2.0, -4.0, 0.0]
    }));
}

#[test]
fn wave_contact_delay_and_pool_failure_preserve_cleanup() {
    let mut host = Host::new();
    let mut manager = host.manager(1);
    let mut state = FormationActionState::default();
    state.wave[1].stage = WaveMemberStage::WaitingContact;
    host.actor_mut(1).actor.action_status = 13;
    host.actor_mut(1).attack_hits = 1;
    state
        .post_base(&mut manager, &mut host, frame(1.0))
        .unwrap();
    assert_eq!(state.wave[1].summon.unwrap().delay, 29.0);
    assert!(
        !host
            .commands
            .contains(&FormationActionCommand::AllocateHermite)
    );
    host.hermite = false;
    state
        .post_base(&mut manager, &mut host, frame(29.0))
        .unwrap();
    assert_eq!(
        state.wave[1].summon.unwrap().stage,
        WaveSummonStage::Finishing
    );
    state
        .post_base(&mut manager, &mut host, frame(1.0))
        .unwrap();
    assert_eq!(
        state.wave[1].summon.unwrap().stage,
        WaveSummonStage::Finished
    );
    assert!(
        !host
            .commands
            .iter()
            .any(|cmd| matches!(cmd, FormationActionCommand::ConfigureHermite { .. }))
    );
    assert!(
        host.commands
            .contains(&FormationActionCommand::SummonInvincible {
                actor: id(1),
                value: false
            })
    );
}

// Host facts stand in for the synchronous character/terrain callbacks. The
// actual formation and Hermite owners are saved through WorldState, including
// their serials, control points and active summon handles.
fn tick_world_wave(world: &mut World, host: &mut Host, sync: f32) -> io::Result<()> {
    let mut manager = world.battle.formations.managers.pop().unwrap();
    let mut actions = std::mem::take(&mut manager.actions);
    host.native_hermite = Some(std::mem::take(&mut world.battle.progression.hermite));
    let result = actions.post_base(&mut manager, host, frame(sync));
    world.battle.progression.hermite = host.native_hermite.take().unwrap();
    manager.actions = actions;
    world.battle.formations.managers.push(manager);
    result
}

fn checkpoint_wave_runs(world: &mut World, host: &mut Host, syncs: &[f32]) -> io::Result<()> {
    host.commands.clear();
    let saved = WorldState::capture(world);
    let saved_host = host.clone();
    let before = world.seeded_digest("Wave boundary".into());
    let mut expected = None;
    for pass in 0..2 {
        if pass != 0 {
            saved.restore(world)?;
            *host = saved_host.clone();
            assert_eq!(world.seeded_digest("Wave boundary".into()), before);
        }
        for &sync in syncs {
            tick_world_wave(world, host, sync)?;
        }
        let actual = (
            world.seeded_digest("Wave boundary".into()),
            world.battle.formations.managers[0].actions.clone(),
            world.battle.progression.hermite.clone(),
            host.commands.clone(),
            host.facts.clone(),
        );
        if let Some(expected) = &expected {
            assert_eq!(&actual, expected);
        } else {
            expected = Some(actual);
        }
    }
    Ok(())
}

fn boundary_world(host: &Host) -> World {
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.battle.formations.managers.push(host.manager(1));
    world
}

fn assert_zero_duration_summon_cleanup(
    world: &mut World,
    host: &mut Host,
    slot: usize,
) -> io::Result<()> {
    checkpoint_wave_runs(world, host, &[1.0, 1.0])?;
    let summon = world.battle.formations.managers[0].actions.wave[slot]
        .summon
        .unwrap();
    assert_eq!(summon.stage, WaveSummonStage::Finished);
    assert_eq!(summon.remaining, -1.0);
    assert_eq!((summon.controller, summon.effect), (None, None));
    assert!(host.commands.contains(&FormationActionCommand::SetDiffer {
        actor: id(slot as u16),
        delta: [0.0; 3],
    }));
    assert!(
        host.commands
            .contains(&FormationActionCommand::ReleaseHermite { controller: 1 })
    );
    assert!(
        host.commands
            .contains(&FormationActionCommand::DeleteSummonEffect {
                effect: 100,
                finish: true,
            })
    );
    assert!(world.battle.progression.hermite.sample(1, 0.0).is_err());
    Ok(())
}

#[test]
fn wave_leader_at_predecessor_gap_keeps_zero_vector_and_replays_its_native_summon() -> io::Result<()>
{
    let mut host = Host::new();
    host.actor_mut(2).actor.position = [64.0, 12.0, 300.0];
    host.actor_mut(1).actor.position = [64.0, 12.0, 450.0];
    let [cos, sin] = fast_sincos(0.0);
    let origin = [64.0 - 40.0 * sin, 12.0, 300.0 - 40.0 * cos];
    host.actor_mut(0).actor.position = origin;
    host.actor_mut(0).target = Some(id(1));
    let mut world = boundary_world(&host);
    host.actor_mut(0).actor.action_status = 13;
    tick_world_wave(&mut world, &mut host, 1.0)?;
    assert_eq!(
        world.battle.formations.managers[0].actions.wave[0].stage,
        WaveMemberStage::WaitingContact
    );
    host.actor_mut(0).actor.action_status = 1;
    checkpoint_wave_runs(&mut world, &mut host, &[1.0])?;
    let summon = world.battle.formations.managers[0].actions.wave[0]
        .summon
        .unwrap();
    assert_eq!(summon.stage, WaveSummonStage::Moving);
    assert_eq!(summon.target, origin);
    assert_eq!(summon.remaining.to_bits(), 0);
    assert_eq!(summon.controller, Some(1));
    assert!(
        host.commands
            .contains(&FormationActionCommand::ConfigureHermite {
                controller: 1,
                times: [0.0; 3],
                points: [origin, [origin[0], -58.0, origin[2]], origin],
            })
    );
    assert_zero_duration_summon_cleanup(&mut world, &mut host, 0)
}

#[test]
fn wave_summon_on_authored_boundary_accepts_endpoint_and_replays_zero_length_cleanup()
-> io::Result<()> {
    let mut host = Host::new();
    let origin = [20.0, 12.0, 0.0];
    let target = [100.0, 12.0, 0.0];
    host.actor_mut(1).actor.position = origin;
    host.lines.push(LandscapeLine {
        start: [20.0, -50.0],
        end: [20.0, 50.0],
        attribute: None,
    });
    let crossing = find_cross_line_2d(origin, target, &host.lines)?.unwrap();
    assert_eq!(crossing.count, 1);
    assert_eq!(crossing.point, origin);
    let mut world = boundary_world(&host);
    let member = &mut world.battle.formations.managers[0].actions.wave[1];
    member.stage = WaveMemberStage::Summoning;
    member.summon = Some(WaveSummonState {
        target,
        ..Default::default()
    });
    checkpoint_wave_runs(&mut world, &mut host, &[1.0])?;
    let summon = world.battle.formations.managers[0].actions.wave[1]
        .summon
        .unwrap();
    assert_eq!(summon.stage, WaveSummonStage::Moving);
    assert_eq!(
        summon.target, target,
        "the retained native request remains unchanged"
    );
    assert_eq!(summon.remaining.to_bits(), 0);
    assert_eq!(world.battle.progression.hermite.sample(1, 0.0)?, origin);
    assert!(
        host.commands
            .contains(&FormationActionCommand::ConfigureHermite {
                controller: 1,
                times: [0.0; 3],
                points: [origin, [20.0, -58.0, 0.0], origin],
            })
    );
    assert_zero_duration_summon_cleanup(&mut world, &mut host, 1)
}

#[test]
fn wave_summon_near_boundary_preserves_nonzero_radius_and_hermite_order() -> io::Result<()> {
    let mut host = Host::new();
    let origin = [20.0625, 12.0, 0.0];
    let target = [0.0, 12.0, 0.0];
    host.actor_mut(1).actor.position = origin;
    host.lines.push(LandscapeLine {
        start: [20.0, -50.0],
        end: [20.0, 50.0],
        attribute: None,
    });
    assert_eq!(
        find_cross_line_2d(origin, target, &host.lines)?
            .unwrap()
            .point,
        [20.0, 12.0, 0.0]
    );
    let mut world = boundary_world(&host);
    let member = &mut world.battle.formations.managers[0].actions.wave[1];
    member.stage = WaveMemberStage::Summoning;
    member.summon = Some(WaveSummonState {
        target,
        ..Default::default()
    });
    checkpoint_wave_runs(&mut world, &mut host, &[1.0])?;
    let duration = f32::from_bits(0x3d23_d70a) * 9.9375;
    let summon = world.battle.formations.managers[0].actions.wave[1]
        .summon
        .unwrap();
    assert_eq!(summon.remaining.to_bits(), duration.to_bits());
    assert_eq!(
        world.battle.progression.hermite.sample(1, 0.0)?,
        [30.0, 12.0, 0.0]
    );
    assert!(
        host.commands
            .contains(&FormationActionCommand::ConfigureHermite {
                controller: 1,
                times: [0.0, 0.5 * duration, duration],
                points: [[30.0, 12.0, 0.0], [25.03125, -58.0, 0.0], origin],
            })
    );
    Ok(())
}

#[test]
fn deleted_effect_updates_native_wide_counter_and_nonleader_breaks_link() {
    let host = Host::new();
    let mut manager = host.manager(6);
    let mut state = FormationActionState::default();
    state.wide[1].effect_count = Some(2);
    state.character_deleted(&mut manager, id(100), 2000, Some(id(1)));
    assert_eq!(state.wide[1].effect_count, Some(1));
    state.character_deleted(&mut manager, id(1), 1001, None);
    assert_eq!(manager.state, FormationState::Broken);
    assert!(manager.broken);
}
