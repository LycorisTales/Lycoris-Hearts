use super::*;
use crate::combat::{
    effects::EffectActor,
    formation::FormationActor,
    formation_actions::{FormationActionFacts, FormationActionReply, FormationEffectFacts},
};

fn id(index: u16) -> ActorId {
    ActorId {
        index,
        generation: 1,
    }
}
fn facts(_index: u16) -> NavigatorActorFacts {
    NavigatorActorFacts {
        position: [0.0; 3],
        yaw: 0.0,
        radius: 20.0,
        status: 1,
        displacement: [0.0; 3],
        suitable_distance: 25.0,
        speed_bonus: 0,
        held: false,
        touching_wall: false,
        fall_state: 0,
        target: None,
        chain: 0,
        combo_accept: false,
    }
}
struct Host {
    actors: BTreeMap<ActorId, NavigatorActorFacts>,
    effects: BTreeMap<ActorId, NavigatorExplosionFacts>,
    next_effect: u16,
    point: [f32; 3],
    direction: f32,
    manager: NavigatorManagerFacts,
    actions: Vec<FormationActionCommand>,
    commands: Vec<NavigationCommand>,
    walk: bool,
    collisions: Vec<NavigatorCollisionFacts>,
    pool: FormationHermitePool,
}
impl Host {
    fn new() -> Self {
        Self {
            actors: BTreeMap::from([(id(0), facts(0)), (id(1), facts(1))]),
            effects: BTreeMap::new(),
            next_effect: 2,
            point: [100.0, 0.0, 0.0],
            direction: 0.0,
            manager: NavigatorManagerFacts {
                members: [Some(id(0)), Some(id(1)), None, None],
                surround_besiege: true,
                rush_active: false,
                ready: [false; 4],
            },
            actions: Vec::new(),
            commands: Vec::new(),
            walk: true,
            collisions: Vec::new(),
            pool: FormationHermitePool::default(),
        }
    }
}
impl FormationActionHost for Host {
    fn actor(&self, actor: ActorId) -> io::Result<FormationActionFacts> {
        let f = self.navigator_actor(actor)?;
        Ok(FormationActionFacts {
            actor: FormationActor {
                identity: EffectActor {
                    actor,
                    character: u32::from(actor.index) + 1,
                    instance: 0,
                },
                team: 0,
                rank: 0,
                native_order: true,
                party_index: 0,
                ailment: 0,
                volty: 0,
                action_status: f.status,
                control_id: 0x104,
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
                position: f.position,
                yaw: f.yaw,
                radius: f.radius,
                collision_radius: Some(f.radius),
                model_motion_running: false,
            },
            attack_refused: false,
            can_first_attack: true,
            can_rotate: true,
            target: f.target,
            attack_hits: 0,
            attack_guards: 0,
            attack_parameter: -1,
            pad_controlled: false,
            touching_wall: f.touching_wall,
            posture: [0.0, f.yaw, 0.0],
        })
    }
    fn effects(&self) -> &[FormationEffectFacts] {
        &[]
    }
    fn execute(&mut self, command: FormationActionCommand) -> io::Result<FormationActionReply> {
        self.actions.push(command.clone());
        Ok(match command {
            FormationActionCommand::SetPosition { actor, position } => {
                self.actors.get_mut(&actor).unwrap().position = position;
                FormationActionReply::None
            }
            FormationActionCommand::TerrainHeight { .. } => FormationActionReply::Float(0.0),
            FormationActionCommand::CrossTerrainLine { .. } => FormationActionReply::Point(None),
            FormationActionCommand::AllocateHermite => {
                FormationActionReply::Controller(self.pool.allocate()?)
            }
            FormationActionCommand::ConfigureHermite {
                controller,
                times,
                points,
            } => {
                self.pool.configure(controller, times, points)?;
                FormationActionReply::None
            }
            FormationActionCommand::SampleHermite { controller, time } => {
                FormationActionReply::Vector(self.pool.sample(controller, time)?)
            }
            FormationActionCommand::ReleaseHermite { controller } => {
                self.pool.release(controller)?;
                FormationActionReply::None
            }
            FormationActionCommand::SummonEffect { .. } => FormationActionReply::Actor(None),
            _ => FormationActionReply::None,
        })
    }
}
impl FormationNavigationHost for Host {
    fn navigator_actor(&self, actor: ActorId) -> io::Result<NavigatorActorFacts> {
        self.actors
            .get(&actor)
            .copied()
            .ok_or_else(|| invalid("missing mock actor"))
    }
    fn manager(&self, _: ActorId) -> io::Result<NavigatorManagerFacts> {
        Ok(self.manager)
    }
    fn regulation(&self, _: &FormationNavigation) -> io::Result<([f32; 3], f32)> {
        Ok((self.point, self.direction))
    }
    fn can_walk(&mut self, _: ActorId, _: [f32; 3]) -> io::Result<bool> {
        Ok(self.walk)
    }
    fn team_collisions(&self, _: ActorId) -> io::Result<Vec<NavigatorCollisionFacts>> {
        Ok(self.collisions.clone())
    }
    fn normal_enemies(&self, _: ActorId) -> io::Result<Vec<NavigatorCollisionFacts>> {
        Ok(Vec::new())
    }
    fn first_formation_attack(&mut self, _: ActorId) -> io::Result<Option<i16>> {
        Ok(Some(0))
    }
    fn explosion(&self, effect: ActorId) -> io::Result<NavigatorExplosionFacts> {
        self.effects
            .get(&effect)
            .copied()
            .ok_or_else(|| invalid("navigator effect character is absent"))
    }
    fn execute_navigation(&mut self, command: NavigationCommand) -> io::Result<NavigationReply> {
        self.commands.push(command.clone());
        Ok(match command {
            NavigationCommand::SuitableDistance { actor, distance } => {
                self.actors.get_mut(&actor).unwrap().suitable_distance = distance;
                NavigationReply::None
            }
            NavigationCommand::Target { actor, target } => {
                self.actors.get_mut(&actor).unwrap().target = target;
                NavigationReply::None
            }
            NavigationCommand::EffectCreate { .. } => NavigationReply::Effect(None),
            NavigationCommand::TorpedoCreate { .. } | NavigationCommand::ExplosionCreate { .. } => {
                let effect = id(self.next_effect);
                self.next_effect += 1;
                self.effects.insert(
                    effect,
                    NavigatorExplosionFacts {
                        contacts: 0,
                        point: [0.0; 3],
                        damage: -1,
                    },
                );
                NavigationReply::Actor(Some(effect))
            }
            NavigationCommand::TorpedoDelete { effect } => {
                self.effects.remove(&effect);
                NavigationReply::None
            }
            _ => NavigationReply::None,
        })
    }
}

#[test]
fn hermite_pool_preserves_native_endpoints_and_invalidates_released_handle() {
    let mut pool = FormationHermitePool::default();
    let handle = pool.allocate().unwrap().unwrap();
    pool.configure(
        handle,
        [0.0, 5.0, 10.0],
        [[10.0, 0.0, 0.0], [5.0, -70.0, 0.0], [0.0, 0.0, 0.0]],
    )
    .unwrap();
    assert_eq!(pool.sample(handle, -1.0).unwrap(), [10.0, 0.0, 0.0]);
    assert_eq!(pool.sample(handle, 5.0).unwrap(), [5.0, -70.0, 0.0]);
    assert_eq!(pool.sample(handle, 11.0).unwrap(), [0.0, 0.0, 0.0]);
    let cloned = pool.clone();
    pool.release(handle).unwrap();
    assert!(pool.sample(handle, 1.0).is_err());
    assert_ne!(pool.allocate().unwrap().unwrap(), handle);
    assert_eq!(cloned.sample(handle, 5.0).unwrap(), [5.0, -70.0, 0.0]);
}
#[test]
fn hermite_pool_allocation_bound_returns_native_failure_reply() {
    let mut pool = FormationHermitePool::default();
    for _ in 0..MAX_FORMATION_HERMITE {
        assert!(pool.allocate().unwrap().is_some());
    }
    assert_eq!(pool.allocate().unwrap(), None);
    assert!(pool.sample(1, 0.0).is_err());
    pool.release(1).unwrap();
    assert!(pool.allocate().unwrap().is_some());
}
#[test]
fn summon_completion_starts_and_processes_navigation_in_same_frame() {
    let mut host = Host::new();
    let mut nav = FormationNavigation::new(id(1), id(0), 1, 3).unwrap();
    nav.initialize(&mut host, 8.0).unwrap();
    nav.summon.stage = WaveSummonStage::Finished;
    nav.tick(&mut host, 1.0).unwrap();
    assert_eq!(nav.stage, FormationControlStage::Running);
    assert_eq!(nav.state, 1);
    assert_eq!(host.actors[&id(1)].suitable_distance, 0.0);
    assert_eq!(nav.saved_suitable_distance, Some(25.0));
    assert!(matches!(
        host.commands[1],
        NavigationCommand::SummonFinished { .. }
    ));
    nav.delete(&mut host).unwrap();
    assert_eq!(host.actors[&id(1)].suitable_distance, 25.0);
}
#[test]
fn leader_link_sync_pending_state_survives_current_move_process() {
    let mut host = Host::new();
    host.point = [0.0; 3];
    // Move's sync mask is4: it accepts leader Link(status13), while leader
    // Guard(status5) is excluded until the navigator reaches Idle.
    host.actors.get_mut(&id(0)).unwrap().status = 13;
    let mut nav = FormationNavigation::new(id(1), id(0), 1, 3).unwrap();
    nav.state = 1;
    nav.stage = FormationControlStage::Running;
    nav.dist_per_time = 8.0;
    nav.tick(&mut host, 1.0).unwrap();
    assert_eq!(nav.state, 5);
    assert_eq!(nav.pending, 0xff);
    assert!(nav.changed);
    assert!(
        host.actions
            .iter()
            .any(|action| matches!(action, FormationActionCommand::SetPosition { .. }))
    );
}
#[test]
fn arrival_uses_native_displacement_and_speed_changes_use_sync() {
    let mut host = Host::new();
    let mut nav = FormationNavigation::new(id(1), id(0), 1, 3).unwrap();
    nav.dist_per_time = 8.0;
    assert!(!nav.arrived([2.0, 1000.0, 0.0], 0.0, &host).unwrap());
    host.actors.get_mut(&id(1)).unwrap().displacement = [0.0, 2.0, 0.0];
    assert!(nav.arrived([2.0, 1000.0, 0.0], 0.0, &host).unwrap());
    nav.adjust_animation_speed([10000.0, 0.0, 0.0], &host, 2.0)
        .unwrap();
    assert_eq!(nav.animation_rate, 1.0 + f32::from_bits(0x3cf5_c28f) * 2.0);
}
#[test]
fn wide_wait_counts_five_process_calls_without_sync_scaling() {
    let mut host = Host::new();
    let mut nav = FormationNavigation::new(id(1), id(0), 1, 6).unwrap();
    nav.state = 5;
    nav.wide_wait = 5;
    for _ in 0..5 {
        nav.process_state(&mut host, 30.0).unwrap();
        assert_eq!(nav.pending, 0xff);
    }
    nav.process_state(&mut host, 0.1).unwrap();
    assert_eq!(nav.pending, 0);
}
#[test]
fn hold_keeps_relative_xz_and_own_y_after_leader_moves() {
    let mut host = Host::new();
    let mut nav = FormationNavigation::new(id(1), id(0), 1, 4).unwrap();
    nav.held = true;
    nav.held_offset = [10.0, 7.0, -20.0];
    nav.held_direction = 1.2;
    host.actors.get_mut(&id(0)).unwrap().position = [100.0, 200.0, 300.0];
    host.actors.get_mut(&id(1)).unwrap().position[1] = 5.0;
    assert_eq!(nav.regulation(&host).unwrap(), ([110.0, 5.0, 280.0], 1.2));
}

#[test]
fn kamikaze_torpedo_deletion_resets_only_its_contact_counter() {
    let mut nav = FormationNavigation::new(id(1), id(0), 1, 8).unwrap();
    nav.torpedo = Some(id(2));
    nav.contacts = 7;
    nav.explosions[0] = Some(id(3));
    nav.explosions[7] = Some(id(4));
    nav.exploded = true;

    nav.character_deleted(ActorId {
        generation: 2,
        ..id(2)
    });
    assert_eq!(nav.torpedo, Some(id(2)));
    assert_eq!(nav.contacts, 7);
    nav.character_deleted(id(3));
    assert_eq!(nav.explosions[0], None);
    assert_eq!(nav.explosions[7], Some(id(4)));
    assert_eq!(nav.contacts, 7);

    nav.character_deleted(id(2));
    assert_eq!(nav.torpedo, None);
    assert_eq!(nav.contacts, 0);
    assert_eq!(nav.explosions[7], Some(id(4)));
    assert!(nav.exploded);
    assert!(!nav.removed);
}

#[test]
fn kamikaze_expired_explosions_release_all_slots_for_later_attacks() -> io::Result<()> {
    let mut host = Host::new();
    let mut nav = FormationNavigation::new(id(1), id(0), 1, 8)?;
    for round in 0..3 {
        for slot in 0..8 {
            nav.make_explosion(&mut host, Some([10.0, 20.0, 30.0]))?;
            assert_eq!(nav.explosions[slot], Some(id(2 + round * 8 + slot as u16)));
        }
        nav.process_specialized(&mut host, 1.0)?;
        for effect in nav.explosions.into_iter().flatten() {
            host.effects.remove(&effect);
            nav.character_deleted(effect);
            // The next Process must not query an effect whose script ended.
            nav.process_specialized(&mut host, 1.0)?;
        }
        assert_eq!(nav.explosions, [None; 8]);
    }
    assert_eq!(host.next_effect, 26);

    nav.torpedo = actor_reply(&mut host, NavigationCommand::TorpedoCreate { actor: id(1) })?;
    nav.contacts = 7;
    // The active navigator is temporarily outside the World's map, so its
    // explicit deletion path must also release its own reference.
    nav.delete_torpedo(&mut host, false)?;
    assert_eq!(nav.contacts, 0);
    assert!(host.effects.is_empty());
    nav.process_specialized(&mut host, 1.0)
}
