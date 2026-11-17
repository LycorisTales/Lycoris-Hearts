use super::*;
use crate::{
    accuracy::AccuracyPolicy,
    actors::AttributeFacts,
    background::{BackgroundSlot, BackgroundSlots},
    checkpoint::WorldState,
    world::{
        MapResource, PlaybackPolicy, background_global, fall_ground, field_landscape,
        movement_connect,
    },
};

struct Empty;
impl EventAssets for Empty {}

fn setup() -> io::Result<(World, ActorId)> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.actors.create(1, 0, None, 0)?;
    let id = world.actors.find(1, 0).unwrap();
    let actor = world.actors.get_mut(id).unwrap();
    actor.attach_move_collision_classes().unwrap();
    actor.data_attached = true;
    actor.attributes = Some(AttributeFacts {
        option_class: true,
        ..Default::default()
    });
    actor.setting_option_class();
    actor.floor.attribute = 2;
    actor.placement.position.y = -150.0;
    Ok((world, id))
}
fn actor_words(actor: &Actor) -> Vec<u32> {
    let mut words = Vec::new();
    actor.fold_fall_digest(&mut |word| words.push(word));
    words
}

#[test]
fn land_and_jump_conditional_battle_tail_are_one_actor_transaction() -> io::Result<()> {
    let (mut world, id) = setup()?;
    let actor = world.actors.get_mut(id).unwrap();
    actor.fall.as_mut().unwrap().section = 3;
    actor.fall.as_mut().unwrap().velocity = NativeQuad::from_f32([2.0, 3.0, 4.0, 1.0]);
    let before = actor.clone();
    let query = world.background_query.clone();
    let error = world
        .apply_fall_control_with_battle_flag(&mut Empty, id, FallControl::Land, Some(true))
        .unwrap_err();
    assert!(error.to_string().contains("AM02"));
    assert!(error.to_string().contains("502"));
    assert_eq!(
        actor_words(world.actors.get(id).unwrap()),
        actor_words(&before)
    );
    assert_eq!(
        world.actors.get(id).unwrap().animation.motion_speed,
        before.animation.motion_speed
    );
    assert_eq!(
        world.actors.get(id).unwrap().floor.attribute,
        before.floor.attribute
    );
    assert_eq!(world.background_query, query);
    world.apply_fall_control_with_battle_flag(&mut Empty, id, FallControl::Land, Some(false))?;
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.floor.attribute & 2, 0);
    assert_eq!(actor.fall.as_ref().unwrap().section, 10);
    assert_eq!(actor.fall_flags_0c() & 33, 32);
    assert_eq!(actor.animation.motion_speed.restore, 1.0);
    // Disabled primary Height returns the handler Y, so distance0 takes cap1.5.
    world.apply_fall_control_with_battle_flag(
        &mut Empty,
        id,
        FallControl::JumpDown { speed: 2.0 },
        Some(false),
    )?;
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.fall.as_ref().unwrap().section, 12);
    assert_eq!(actor.animation.motion_speed.fall, 1.5);
    assert_eq!(actor.fall.as_ref().unwrap().jump_term(), 0.0);
    Ok(())
}

#[test]
fn normal_actor_route_runs_fall_with_idle_ordinary_move_and_restores_future() -> io::Result<()> {
    let (mut world, id) = setup()?;
    assert_eq!(world.actors.get(id).unwrap().movement.state(), 0);
    world.run_actors(&mut Empty, 1.0)?;
    assert_eq!(
        world.actors.get(id).unwrap().fall.as_ref().unwrap().section,
        2,
        "Option automatic no-motion arm executes after the first Move tail"
    );
    let saved = WorldState::capture(&world);
    let mut future = Vec::new();
    for _ in 0..3 {
        world.run_actors(&mut Empty, 1.0)?;
        let actor = world.actors.get(id).unwrap();
        future.push((
            world.seeded_digest("fall-future".into()),
            actor.local_position(),
            actor_words(actor),
        ));
    }
    assert!(world.actors.get(id).unwrap().local_position().y < -150.0);
    saved.restore(&mut world)?;
    for (digest, position, words) in future {
        world.run_actors(&mut Empty, 1.0)?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(world.seeded_digest("fall-future".into()), digest);
        assert_eq!(actor.local_position(), position);
        assert_eq!(actor_words(actor), words);
        assert_eq!(actor.movement.state(), 0);
    }
    Ok(())
}

#[test]
fn collision_publishes_reciprocal_velocity_and_full_quaternion_for_next_option() -> io::Result<()> {
    let (mut world, id) = setup()?;
    // div.s rounds to nearest: 1/3 is 0x3EAAAAAB; the mul.s lanes truncate, so
    // 3 * (1/3) (exactly 1 + 2^-25) stores 1.0.
    for (sync, expected) in [
        (
            3.0,
            [
                f32::from_bits(0x3eaa_aaab),
                f32::from_bits(0x3f2a_aaab),
                1.0,
                0.0,
            ],
        ),
        (-2.0, [-0.5, -1.0, -1.5, 0.0]),
    ] {
        let actor = world.actors.get_mut(id).unwrap();
        actor.animation.root_delta = [1.0, 2.0, 3.0];
        actor.placement.posture = crate::placement::Posture {
            pitch: 0.4,
            yaw: 0.2,
            roll: 0.1,
        };
        let quaternion = crate::dynamics::root_quaternion([0.4, 0.2, 0.1]);
        world.floor_stage(&mut Empty, sync)?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.floor.previous_velocity, expected);
        assert_eq!(actor.floor.previous_posture, quaternion);
        assert_ne!(quaternion[3], 1.0);
    }
    // 1/0 is the EE's 0x7FFFFFFF, so every lane is a signed
    // zero or that clamped maximum, never an IEEE infinity.
    world.actors.get_mut(id).unwrap().animation.root_delta = [1.0, 2.0, 3.0];
    world.floor_stage(&mut Empty, 0.0)?;
    let velocity = world.actors.get(id).unwrap().floor.previous_velocity;
    for lane in &velocity[..3] {
        assert!(matches!(lane.to_bits() & 0x7fff_ffff, 0 | 0x7fff_ffff));
    }
    Ok(())
}

#[test]
fn ordinary_move_pause_and_controller_pause_have_distinct_effects() -> io::Result<()> {
    let (mut world, id) = setup()?;
    world.fall_option_stage(&mut Empty)?;
    world
        .actors
        .get_mut(id)
        .unwrap()
        .movement
        .straight_move(crate::movement::straight_set_param(
            [1.0, 0.0, 0.0, 1.0],
            None,
            None,
            None,
            3.0,
        ));
    let input = world.move_tick_input(id);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .movement
        .move_pause(1, &input);
    let before = world.actors.get(id).unwrap().fall.clone();
    world.move_stage(&mut Empty, 1.0)?;
    assert_eq!(world.actors.get(id).unwrap().fall, before);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .movement
        .move_pause(0, &input);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .fall
        .as_mut()
        .unwrap()
        .flags |= 32;
    world.move_stage(&mut Empty, 1.0)?;
    assert_eq!(
        world.actors.get(id).unwrap().fall.as_ref().unwrap().clock(),
        0.0
    );
    assert!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .root_delta_native_frame
    );
    Ok(())
}

#[test]
fn pending_set_reads_the_attribute_its_slot_last_attached() -> io::Result<()> {
    // The set check for index 7: Kods slot 14 present unless it is the
    // sentinel.
    let mut kods = b"Kods".to_vec();
    kods.extend_from_slice(&15u32.to_le_bytes());
    kods.extend_from_slice(&[0; 60]);
    assert!(motion_attribute_bit(&kods)?);
    kods[64..68].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(!motion_attribute_bit(&kods)?);
    let (mut world, id) = setup()?;
    let actor = world.actors.get_mut(id).unwrap();
    // Loading animation data leaves a pending kind 1 set without data.
    actor.set_animation_slot(0, 0x0400 | 7);
    actor.animation.motion_active_slot = 0;
    // Never attached: the set pointer reads as address 8.
    assert_eq!(automatic_motion(actor)?.clip7, None);
    // An earlier kind 1/3 attach of the slot left its attribute.
    actor.animation.motion_attributes[0] = Some(true);
    assert_eq!(
        automatic_motion(actor)?,
        AutomaticMotion {
            kind: 1,
            clip7: Some(true),
        }
    );
    Ok(())
}

impl World {
    /// The Move transaction on two whole-Actor copies with an unconditional
    /// driver copy, kept to check the single-copy transaction against.
    fn reference_fall_move(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        sync: f32,
    ) -> io::Result<()> {
        let Some(original) = self.actors.get(id).cloned() else {
            return Ok(());
        };
        if original.fall.is_none()
            || original.movement.flags() & crate::movement::move_flags::PAUSED != 0
        {
            return Ok(());
        }
        let connect_sample = if original.movement.connection().kind != 0 {
            self.movement_connect_capture(assets, original.movement.connection())?
        } else {
            None
        };
        let input = self.move_tick_input(id);
        let root_local = original.local_position().as_array();
        let mut candidate = original.clone();
        let mut movement = candidate.movement.clone();
        let mut connection = movement.connection().clone();
        let mut seed = self.faces.fast_random_state().seed();
        let (result, shadow) = {
            let lease = RefCell::new(QueryLease::new(self, assets, id));
            let query_error = RefCell::new(None);
            let mut height = |point: [f32; 3]| match lease
                .borrow_mut()
                .height(NativeQuad::from_f32([point[0], point[1], point[2], 1.0]))
            {
                Ok(height) => Some(height),
                Err(error) => {
                    *query_error.borrow_mut() = Some(error);
                    None
                }
            };
            let mut tail = |outcome: &mut crate::movement::TickOutcome| -> io::Result<()> {
                if let Some(error) = query_error.borrow_mut().take() {
                    return Err(error);
                }
                apply_move_outcome(&mut candidate, outcome);
                let connected = connection.process(crate::movement::connect::ConnectFrame {
                    sample: connect_sample,
                    self_position: if candidate.data_attached {
                        candidate.local_position().as_array()
                    } else {
                        [0.0; 3]
                    },
                    incoming_differ: movement_connect::connect_incoming_differ(&candidate),
                    sync,
                })?;
                movement_connect::apply_connect_outcome(&mut candidate, connected);
                let mut context = actor_context(&candidate);
                let mut fall = candidate
                    .fall
                    .take()
                    .ok_or_else(|| gap("native Move lost its Fall controller"))?;
                fall.process(sync, &mut context, &mut *lease.borrow_mut())?;
                apply_context(&mut candidate, &context);
                publish_fall_differ(&mut candidate, &fall, &context)?;
                candidate.fall = Some(fall);
                outcome.direct_differ = Some(candidate.animation.root_delta);
                outcome.world_position = None;
                Ok(())
            };
            let result = movement.run_with_special_root_native(
                &input,
                root_local,
                Some(&mut height),
                Some(&mut seed),
                self.camera_system.frame.as_ref(),
                Some(&mut tail),
            );
            let result = match query_error.into_inner() {
                Some(error) => Err(error),
                None => result,
            };
            (result, lease.into_inner().shadow)
        };
        let outcome = match result {
            Ok(outcome) => outcome,
            Err(error) => return self.fall_refusal(error),
        };
        *movement.connection_mut() = connection;
        candidate.movement = movement;
        apply_move_outcome(&mut candidate, &outcome);
        let animation_before = self.animation.clone();
        *self
            .actors
            .get_mut(id)
            .ok_or_else(|| gap("Fall Move actor changed before commit"))? = candidate;
        let owner_result = (|| -> io::Result<()> {
            if outcome.motion_data_arrival {
                self.animation.move_end_differ_bits(&mut self.actors, id);
            }
            if let Some(motion) = outcome.motion {
                self.request_ez_motion(assets, id, motion)?;
            }
            if outcome.motion_data_arrival && outcome.motion.is_none() {
                self.animation
                    .field_move_arrival(&mut self.actors, assets, id)?;
            }
            Ok(())
        })();
        let candidate = std::mem::replace(
            self.actors
                .get_mut(id)
                .ok_or_else(|| gap("Fall movement owner replaced its actor"))?,
            original,
        );
        if let Err(error) = owner_result {
            self.animation = animation_before;
            return self.fall_refusal(error);
        }
        if let Some(shadow) = shadow {
            if let Err(error) = shadow.commit(self, id) {
                self.animation = animation_before;
                return self.fall_refusal(error);
            }
        }
        *self
            .actors
            .get_mut(id)
            .ok_or_else(|| gap("Fall Move actor changed after query commit"))? = candidate;
        self.camera_system.system.set_noise_seed(seed);
        let fast = crate::particles::random::FastRandom::from_seed(seed);
        self.faces.set_fast_random_state(fast);
        self.particles.random_mut().set_fast_state(fast);
        for diagnostic in outcome.diagnostics.iter() {
            self.note_movement(diagnostic, 0x2a);
        }
        Ok(())
    }

    /// The Option stage on a whole-Actor working copy, kept to check the
    /// in-place prediction against.
    fn reference_fall_option(&mut self, assets: &mut dyn EventAssets) -> io::Result<()> {
        self.collect_stage_actors(None);
        let ids = std::mem::take(&mut self.stage_ids);
        for &id in &ids {
            let Some(actor) = self.actors.get(id) else {
                continue;
            };
            if actor.clone_of.is_some() || actor.fall.is_none() {
                continue;
            }
            if !actor.option_qualified {
                self.fall_refusal::<()>(gap(
                    "native Option presence requires the reached RCAD SettingCharacter facts",
                ))?;
                continue;
            }
            if !actor.option_present {
                continue;
            }
            let mut candidate = actor.clone();
            let result = (|| -> io::Result<Option<PreparedFallGround>> {
                let mut fall = candidate
                    .fall
                    .take()
                    .ok_or_else(|| gap("admitted Move/Fall disappeared"))?;
                let mut context = actor_context(&candidate);
                let mut queries = QueryLease::new(self, assets, id);
                let request = fall.check_start_with_motion(
                    &mut context,
                    &mut || automatic_motion(&candidate),
                    &mut queries,
                )?;
                apply_context(&mut candidate, &context);
                candidate.fall = Some(fall);
                if let Some(request) = request {
                    AnimationDriver::queue_motion_group_actor(&mut candidate, request)?;
                }
                Ok(queries.shadow)
            })();
            let shadow = match result {
                Ok(shadow) => shadow,
                Err(error) => {
                    self.fall_refusal::<()>(error)?;
                    continue;
                }
            };
            if let Some(shadow) = shadow {
                if let Err(error) = shadow.commit(self, id) {
                    self.fall_refusal::<()>(error)?;
                    continue;
                }
            }
            *self
                .actors
                .get_mut(id)
                .ok_or_else(|| gap("Fall Option actor changed before commit"))? = candidate;
        }
        self.stage_ids = ids;
        Ok(())
    }
}

type Prepare = fn(&mut World, ActorId) -> io::Result<()>;

/// Everything a Fall transaction can reach, in comparable form.
#[derive(Debug, PartialEq)]
struct Reach {
    digest: String,
    actor: String,
    words: Vec<u32>,
    root_delta: [u32; 3],
    driver: String,
    query: String,
}

fn reach(world: &World, id: ActorId) -> Reach {
    let actor = world.actors.get(id).unwrap();
    Reach {
        digest: world.seeded_digest("fall-transaction".into()),
        actor: format!("{actor:?}"),
        words: actor_words(actor),
        root_delta: actor.animation.root_delta.map(f32::to_bits),
        driver: format!("{:?}", world.animation),
        query: format!("{:?}", world.background_query),
    }
}

fn outcome(result: io::Result<()>) -> Result<(), String> {
    result.map_err(|error| error.to_string())
}

fn twins(prepare: Prepare) -> io::Result<(World, World, ActorId)> {
    let (mut new, id) = setup()?;
    let (mut old, _) = setup()?;
    prepare(&mut new, id)?;
    prepare(&mut old, id)?;
    Ok((new, old, id))
}

/// Runs the Move and Option transactions on `new` and the whole-Actor
/// references on `old`, comparing everything they reach after each.
fn compare_rounds(
    new: &mut World,
    old: &mut World,
    assets: &mut dyn EventAssets,
    id: ActorId,
    rounds: usize,
) {
    for _ in 0..rounds {
        assert_eq!(
            outcome(new.fall_move_actor(assets, id, 1.0)),
            outcome(old.reference_fall_move(assets, id, 1.0))
        );
        assert_eq!(reach(new, id), reach(old, id));
        assert_eq!(
            outcome(new.fall_option_stage(assets)),
            outcome(old.reference_fall_option(assets))
        );
        assert_eq!(reach(new, id), reach(old, id));
    }
}

fn idle(_: &mut World, _: ActorId) -> io::Result<()> {
    Ok(())
}

fn straight(world: &mut World, id: ActorId) -> io::Result<()> {
    let params = crate::movement::straight_set_param([1.0, 0.0, 0.0, 1.0], None, None, None, 3.0);
    let actor = world.actors.get_mut(id).unwrap();
    actor.movement.straight_move(params);
    Ok(())
}

/// A connection with no capture: the Run keeps its own rollback image.
fn connected(world: &mut World, id: ActorId) -> io::Result<()> {
    let actor = world.actors.get_mut(id).unwrap();
    actor.movement.connection_mut().kind = 1;
    Ok(())
}

/// A point walk whose motion byte asks the owner step for an Ez motion.
fn point_walk(world: &mut World, id: ActorId) -> io::Result<()> {
    let input = world.move_tick_input(id);
    let movement = &mut world.actors.get_mut(id).unwrap().movement;
    movement.alloc_buffer(2, 0)?;
    movement.set_point_data(0, Some([30.0, -150.0, 0.0]), 4, 1, 1.0, 0)?;
    movement.set_point_data(1, Some([60.0, -150.0, 0.0]), 4, 1, 1.0, 0)?;
    assert_eq!(movement.move_start(0, 0.0, &input).result, 0);
    Ok(())
}

/// The active kind 1 set with its attribute present: the Option check asks
/// for the automatic fall row.
fn automatic_fall_motion(world: &mut World, id: ActorId) -> io::Result<()> {
    let actor = world.actors.get_mut(id).unwrap();
    actor.set_animation_slot(0, 0x0400 | 7);
    actor.animation.motion_active_slot = 0;
    actor.animation.motion_attributes[0] = Some(true);
    Ok(())
}

/// The same request from a set word whose bits above the kind byte leave it
/// with no active processor.
fn unqualified_fall_motion(world: &mut World, id: ActorId) -> io::Result<()> {
    automatic_fall_motion(world, id)?;
    let actor = world.actors.get_mut(id).unwrap();
    actor.set_animation_slot(0, 0x0004_0407);
    Ok(())
}

#[test]
fn fall_move_matches_a_whole_actor_transaction() -> io::Result<()> {
    let scenarios: [Prepare; 4] = [idle, straight, connected, point_walk];
    for prepare in scenarios {
        let (mut new, mut old, id) = twins(prepare)?;
        compare_rounds(&mut new, &mut old, &mut Empty, id, 6);
    }
    Ok(())
}

#[test]
fn fall_option_writes_only_the_controller_context_and_immediate_row() -> io::Result<()> {
    let scenarios: [Prepare; 3] = [idle, automatic_fall_motion, unqualified_fall_motion];
    for prepare in scenarios {
        let (mut new, mut old, id) = twins(prepare)?;
        assert_eq!(
            outcome(new.fall_option_stage(&mut Empty)),
            outcome(old.reference_fall_option(&mut Empty))
        );
        assert_eq!(reach(&new, id), reach(&old, id));
        compare_rounds(&mut new, &mut old, &mut Empty, id, 4);
    }
    let (mut world, id) = setup()?;
    automatic_fall_motion(&mut world, id)?;
    world.fall_option_stage(&mut Empty)?;
    assert!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .field_immediate
            .is_some(),
        "the automatic fall row is admitted"
    );
    Ok(())
}

#[test]
fn refused_fall_option_leaves_the_stored_actor() -> io::Result<()> {
    for accuracy in [AccuracyPolicy::Strict, AccuracyPolicy::Preview] {
        let (mut world, id) = setup()?;
        world.policy.accuracy = accuracy;
        unqualified_fall_motion(&mut world, id)?;
        let before = reach(&world, id);
        let result = world.fall_option_stage(&mut Empty);
        match accuracy {
            AccuracyPolicy::Strict => assert!(result.unwrap_err().to_string().contains("AM02")),
            AccuracyPolicy::Preview => result?,
        }
        let after = reach(&world, id);
        assert_eq!(after.actor, before.actor);
        assert_eq!(after.driver, before.driver);
        assert_eq!(after.query, before.query);
    }
    Ok(())
}

/// Absent terrain whose runtime snapshot is refused, so a staged Fall query
/// fails at its commit.
struct RefusedRuntime(MapResource);
impl fall_ground::PreparedGroundSource for RefusedRuntime {
    fn admission(&self) -> fall_ground::GroundAdmission {
        fall_ground::GroundAdmission::Absent
    }
    fn identity(&self) -> Option<fall_ground::GroundSourceIdentity> {
        Some(fall_ground::GroundSourceIdentity {
            resource: self.0,
            archive_digest: [3; 32],
            geometry_digest: None,
        })
    }
    fn height(&mut self, point: NativeQuad) -> io::Result<fall_ground::NativeHeight> {
        Ok(fall_ground::NativeHeight {
            height: point.lane(1),
            cache_write: fall_ground::BackgroundWrite::Preserve,
            source: self.identity(),
        })
    }
    fn cross_line(
        &mut self,
        _: u8,
        _: NativeQuad,
        _: NativeQuad,
    ) -> io::Result<Option<crate::movement::CrossSegment>> {
        Ok(None)
    }
    fn runtime(&self) -> io::Result<Option<field_landscape::Runtime>> {
        Err(gap("fixture refuses its terrain runtime"))
    }
}
struct RefusingGround;
impl EventAssets for RefusingGround {
    fn prepare_native_fall_ground(
        &mut self,
        binding: fall_ground::GroundBinding,
        _: Option<&field_landscape::Runtime>,
        _: &fall_ground::GroundFrame,
    ) -> io::Result<Box<dyn fall_ground::PreparedGroundSource>> {
        let resource = binding
            .resource
            .ok_or_else(|| gap("fixture binding has no resource"))?;
        Ok(Box::new(RefusedRuntime(resource)))
    }
}

/// An attached background whose Fall queries refuse to commit, and a rising
/// fall that turns to falling, which reads the height.
fn refusing_ground(world: &mut World, id: ActorId) -> io::Result<()> {
    let resource = MapResource {
        map: 163,
        serial: 9,
        disk: None,
    };
    world.map.displayed = Some(resource.map);
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|slot| BackgroundSlot {
        map: if slot == 0 { resource.map as u16 } else { 0 },
        status: if slot == 0 { 0x40 } else { 0 },
        flags: 0,
        resource: (slot == 0).then_some(resource),
    }));
    background_global::attach_owner(
        &mut world.map.background_globals,
        resource,
        &background_global::PreparedRbad::Absent,
    )?;
    let fall = world.actors.get_mut(id).unwrap().fall.as_mut().unwrap();
    fall.section = 2;
    fall.velocity = NativeQuad::from_f32([0.0, 1.0, 0.0, 1.0]);
    fall.duration_bits = [10.0f32.to_bits(); 4];
    Ok(())
}

/// The refused commit after an owner step that wrote the driver.
fn refusing_ground_walk(world: &mut World, id: ActorId) -> io::Result<()> {
    refusing_ground(world, id)?;
    point_walk(world, id)
}

#[test]
fn refused_fall_move_commit_leaves_the_stored_actor_and_driver() -> io::Result<()> {
    let scenarios: [Prepare; 2] = [refusing_ground, refusing_ground_walk];
    for prepare in scenarios {
        let (mut new, mut old, id) = twins(prepare)?;
        let before = reach(&new, id);
        let result = outcome(new.fall_move_actor(&mut RefusingGround, id, 1.0));
        assert!(result.as_ref().unwrap_err().contains("AM02"), "{result:?}");
        assert_eq!(
            result,
            outcome(old.reference_fall_move(&mut RefusingGround, id, 1.0))
        );
        let after = reach(&new, id);
        assert_eq!(after.actor, before.actor);
        assert_eq!(after.driver, before.driver);
        assert_eq!(after.query, before.query);
        assert_eq!(after, reach(&old, id));
    }
    Ok(())
}
