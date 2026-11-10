//! Ordered actor Fall commands and Move/Option transactions.
use super::{EventAssets, World, fall_ground::PreparedFallGround};
use crate::{
    actors::{Actor, ActorId},
    animation_driver::AnimationDriver,
    commands::actor_requests::FallControl,
    fall_control::{
        AutomaticMotion, CollisionFallView, FallContext, FallController, FallCross, FallQueries,
        NativeQuad, RigidHandlerFrame, ee,
    },
    placement::Attachment,
};
use std::{cell::RefCell, io};

/// A provider snapshot is leased only on the first native query branch.
struct QueryLease<'a> {
    world: &'a World,
    assets: &'a mut dyn EventAssets,
    shadow: Option<PreparedFallGround>,
}
impl<'a> QueryLease<'a> {
    fn new(world: &'a World, assets: &'a mut dyn EventAssets, _actor: ActorId) -> Self {
        Self {
            world,
            assets,
            shadow: None,
        }
    }
    fn prepared(&mut self) -> io::Result<&mut PreparedFallGround> {
        if self.shadow.is_none() {
            // CharacterManager's actor walk has published prior actors' Collision
            // state before this Move/Option prediction leases the shared query.
            self.shadow = Some(PreparedFallGround::new(self.world, self.assets)?);
        }
        self.shadow
            .as_mut()
            .ok_or_else(|| gap("prepared Fall query lease is absent"))
    }
}
impl FallQueries for QueryLease<'_> {
    fn height(&mut self, point: NativeQuad) -> io::Result<f32> {
        self.prepared()?.height(point)
    }
    fn cross(&mut self, selector: u32, from: NativeQuad, to: NativeQuad) -> io::Result<FallCross> {
        self.prepared()?.cross(selector, from, to)
    }
}

/// The handler's +0x30 rotation: the rotate's facing times body slope
/// (ReflectCharaDiffer 28B07C..28B0B0). An attached handler keeps it, like
/// +0x20, relative to its parent (MakeMatrix 1CEB70..1CEB8C).
/// The handler's +0x30 quaternion as `handler_quaternion` builds it, for the
/// collision manager (CharacterRun_Field 2A2630 reads +0x30, publishes it
/// to Collision+0x50 at 2A2CAC) and GetCharaRotate2 28A3E0.
pub(crate) fn handler_rotation(actor: &Actor) -> [f32; 4] {
    handler_quaternion(actor)
}

/// CCharacter::GetCharaRotate2 28A3E0: CQuaternion::ToEuler 1EA360 of the
/// handler's +0x30 (a null model leaves the caller's stack, not modelled).
pub(crate) fn chara_rotate2(actor: &Actor) -> [f32; 3] {
    crate::particles::frame::quaternion_to_euler(handler_quaternion(actor))
}

/// The handler's +0x90 translation (+0x9C/+0xAC/+0xBC), which
/// GetMoveCollisionPosition 2A1F40..2A1F60 and CharacterRun_Field 2A25E8 read;
/// zero without a model (+0x5C null, 2A1F28).
pub(crate) fn handler_translation(actor: &Actor) -> [f32; 3] {
    if !actor.data_attached {
        return [0.0; 3];
    }
    let matrix = actor.world_matrix();
    [matrix[0][3], matrix[1][3], matrix[2][3]]
}

pub(super) fn handler_quaternion(actor: &Actor) -> [f32; 4] {
    if actor.attachment.is_none() {
        return actor.world_quaternion();
    }
    let posture = actor.local_posture();
    let facing = crate::dynamics::root_quaternion([posture.pitch, posture.yaw, posture.roll]);
    let slope = actor.rotate.body_slope_quaternion();
    if slope == [0.0, 0.0, 0.0, 1.0] {
        facing
    } else {
        crate::dynamics::quaternion_multiply(facing, slope)
    }
}

pub(crate) fn actor_context(actor: &Actor) -> FallContext {
    // AddCharaDiffer 28B1E8..28B244 inverts the handler's +0x90 (slope too):
    // the folded world MakeMatrix 1CEAF0 builds, parent included.
    let matrix = actor.world_matrix();
    let handler = actor.data_attached.then(|| {
        let position = actor.local_position();
        RigidHandlerFrame {
            position: NativeQuad::from_f32([position.x, position.y, position.z, 1.0]),
            // SetInertiaMove 2B2EF4 turns by CQuaternion::ToEuler 1EA360 of +0x30.
            yaw: crate::particles::frame::quaternion_to_euler(handler_quaternion(actor))[1],
            world_to_local: crate::dynamics::inverse_rotate(&matrix),
        }
    });
    FallContext {
        main_counter: actor.anim.counter(),
        handler,
        character_flags08: (u32::from(actor.render.differential_motion) << 17)
            | (u32::from(actor.floor.landscape_follow) << 19),
        character_flags0c: actor.fall_flags_0c(),
        blocking_owner_present: matches!(actor.attachment, Some(Attachment::CharacterBone { .. })),
        collision: actor.collision_present.then_some(CollisionFallView {
            attribute: actor.floor.attribute,
            group: actor.floor.group,
            climb_limit: actor.floor.climb_limit,
            last_height: actor.floor.last_height,
            unlimited_once: actor.floor.unlimited_once,
            previous_velocity: NativeQuad::from_f32(actor.floor.previous_velocity),
        }),
        motion_speed: actor.animation.motion_speed,
    }
}
fn apply_context(actor: &mut Actor, context: &FallContext) {
    actor.set_fall_flags_0c(context.character_flags0c);
    actor.animation.motion_speed = context.motion_speed;
    if let Some(c) = context.collision {
        actor.floor.attribute = c.attribute;
        actor.floor.group = c.group;
        actor.floor.climb_limit = c.climb_limit;
        actor.floor.last_height = c.last_height;
        actor.floor.unlimited_once = c.unlimited_once;
    }
}
/// USA274B80..8C explicitly clears the surviving hero Move's embedded Fall.
/// This does not reconstruct a class or invent destructor/ChangeSection writes.
pub(super) fn clear_actor_fall(actor: &mut Actor) {
    let Some(mut fall) = actor.fall.take() else {
        return;
    };
    let mut context = actor_context(actor);
    fall.clear(&mut context);
    apply_context(actor, &context);
    actor.fall = Some(fall);
}
fn automatic_motion(actor: &Actor) -> io::Result<AutomaticMotion> {
    let slot = usize::from(actor.animation.motion_active_slot);
    let Some(set) = actor.animation_sets.get(slot).copied().flatten() else {
        return Ok(AutomaticMotion {
            kind: 0,
            clip7: None,
        });
    };
    let kind = ((set >> 10) & 0xff) as u8;
    // CheckFallStart 2B1FD0/2B206C reads CMotionSwitchData+334[slot]+8 bit0.
    // Attached data is what MakeMotionAtrb read at its attach; while a load
    // is pending (LoadAnimationData 2822F0 attaches none) the slot keeps the
    // attribute its last kind 1/3 attach made. `None` is a null pointer.
    let clip7 = if matches!(kind, 1 | 3) {
        let source = actor
            .animation
            .loaded_sources
            .get(slot)
            .and_then(Option::as_ref)
            .or_else(|| {
                actor
                    .animation
                    .precreated_sources
                    .get(slot)
                    .and_then(Option::as_ref)
                    .map(|table| table.source())
            });
        match source {
            Some(bytes) => Some(motion_attribute_bit(bytes)?),
            None => actor
                .animation
                .motion_attributes
                .get(slot)
                .copied()
                .flatten(),
        }
    } else {
        None
    };
    Ok(AutomaticMotion { kind, clip7 })
}
/// CFld/CBtlMotionAtrb::Init 2BC488/2BC1C0 set +8 bit0 from IsAnimOn(slot,
/// -1, 7) 28D760: GetKodsAddress 304DD0(set data, 14) is not -1. It is -1
/// without the Kods magic, for a slot number at or past the count, or for the
/// width's sentinel; table widths 2 and 3 answer the table pointer itself.
pub(super) fn motion_attribute_bit(source: &[u8]) -> io::Result<bool> {
    if source.get(..4) != Some(&b"Kods"[..]) {
        return Ok(false);
    }
    let read = |offset: usize, width: usize| {
        source
            .get(offset..offset + width)
            .map(|bytes| {
                bytes
                    .iter()
                    .rev()
                    .fold(0u32, |word, &byte| (word << 8) | u32::from(byte))
            })
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Kods table lies past the attached set data",
                )
            })
    };
    let control = read(4, 4)?;
    if 14 >= control & 0xffff {
        return Ok(false);
    }
    Ok(match (control >> 20) & 3 {
        0 => read(8 + 14 * 4, 4)? != u32::MAX,
        1 => read(8 + 14 * 2, 2)? != 0xffff,
        _ => true,
    })
}
/// Set/SetCharaDifferFromWorldPos's VU0 rows (28B47C..28B4BC): each row times
/// the differ (W 0), summed x: (x+y)+z, y: (y+x)+z, z: (z+y)+x, then +w.
pub(super) fn set_differ_transform(matrix: &crate::dynamics::Matrix, vector: [f32; 3]) -> [f32; 3] {
    let v = [vector[0], vector[1], vector[2], 0.0];
    let p: [[f32; 4]; 3] =
        std::array::from_fn(|row| std::array::from_fn(|lane| ee::mul(matrix[row][lane], v[lane])));
    [
        ee::add(ee::add(ee::add(p[0][0], p[0][1]), p[0][2]), p[0][3]),
        ee::add(ee::add(ee::add(p[1][1], p[1][0]), p[1][2]), p[1][3]),
        ee::add(ee::add(ee::add(p[2][2], p[2][1]), p[2][0]), p[2][3]),
    ]
}

/// CMatrix::ApplyVector 1EB700 (FPU mula/madd/adda per row) with W 0:
/// (m2*z + (m1*y + m0*x)) + m3*w.
pub(super) fn apply_vector(matrix: &crate::dynamics::Matrix, vector: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|row| {
        let m = matrix[row];
        let inner = ee::add(ee::mul(m[1], vector[1]), ee::mul(m[0], vector[0]));
        ee::add(ee::add(ee::mul(m[2], vector[2]), inner), ee::mul(m[3], 0.0))
    })
}

fn publish_fall_differ(
    actor: &mut Actor,
    fall: &FallController,
    context: &FallContext,
) -> io::Result<()> {
    if !actor.render.differential_motion {
        return Ok(());
    }
    let Some(handler) = context.handler else {
        return Ok(());
    };
    let mut output = fall.output.xyz();
    if !(2..=6).contains(&fall.section) && fall.section != 12 {
        // USA2982B0 clears Fall's vertical lane before AddCharaDiffer(...,1).
        // Adding a zero vector does not transform or replace the incoming
        // animation differ.
        output[1] = 0.0;
        if output.iter().all(|&lane| ee::eq(lane, 0.0)) && !actor.animation.root_delta_world_space {
            actor.animation.root_delta_native_frame = true;
            return Ok(());
        }
    }
    // The handler frame is the attached object's own: +0x90 includes its
    // parent, so the differ stays in the handler's local frame either way.
    let mut incoming = actor.animation.root_delta;
    if actor.animation.root_delta_world_space {
        // Deferred SetCharaDifferFromWorldPos 28B36C..28B3C0 (VU0 rows).
        incoming = set_differ_transform(&handler.world_to_local, incoming);
    }
    let local = if (2..=6).contains(&fall.section) {
        // SetCharaDiffer(output, 1) 28B464..28B4BC replaces the differ.
        set_differ_transform(&handler.world_to_local, output)
    } else {
        if fall.section == 12 {
            // 298274..29828C: SetCharaDiffer(differ with Y 0, 0) stores it.
            incoming[1] = 0.0;
        } else {
            output[1] = 0.0;
        }
        // AddCharaDiffer 28B244..28B278: ApplyVector, then add.s per lane.
        let addition = apply_vector(&handler.world_to_local, output);
        std::array::from_fn(|lane| ee::add(incoming[lane], addition[lane]))
    };
    actor.animation.root_delta = local;
    actor.animation.root_delta_world_space = false;
    actor.animation.root_delta_native_frame = true;
    Ok(())
}
fn apply_move_outcome(actor: &mut Actor, outcome: &crate::movement::TickOutcome) {
    if let Some(differ) = outcome.direct_differ {
        actor.animation.root_delta = differ;
        actor.animation.root_delta_world_space = false;
    }
    if let Some(world) = outcome.world_position {
        // SetCharaDifferFromWorldPos 28B2FC..28B31C: sub.s of the handler's
        // +0x90 translation; its VU0 rotation is deferred to the consumer.
        let current = actor.placement.position.as_array();
        actor.animation.root_delta =
            std::array::from_fn(|lane| ee::sub(world[lane], current[lane]));
        actor.animation.root_delta_world_space = true;
    }
    if let Some(posture) = outcome.posture {
        actor
            .rotate
            .set_chara_posture_smooth(crate::placement::Posture {
                pitch: posture[0],
                yaw: posture[1],
                roll: posture[2],
            });
    }
}
impl World {
    /// USA MoveFly::Process3A7D40..3A7F1C, after the request state runs:
    /// touching ground (Move+1C) or a falling section 2..6 sets Collision
    /// attribute bit1 (landscape follow); otherwise the bit is cleared and a
    /// grounded Fall (section0) changes to hovering section11.
    pub(super) fn battle_fly_ground_follow(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        touch_ground: bool,
    ) -> io::Result<()> {
        let Some(mut candidate) = self.actors.get(id).cloned() else {
            return Ok(());
        };
        let falling = candidate
            .fall
            .as_ref()
            .is_some_and(|fall| (2..=6).contains(&fall.section));
        let result = (|| -> io::Result<Option<PreparedFallGround>> {
            let mut context = actor_context(&candidate);
            let mut queries = QueryLease::new(self, assets, id);
            if touch_ground || falling {
                if let Some(c) = &mut context.collision {
                    c.attribute |= 2;
                }
            } else {
                if let Some(c) = &mut context.collision {
                    c.attribute &= !2;
                }
                if let Some(mut fall) = candidate.fall.take() {
                    let changed = if fall.section == 0 {
                        fall.change_section(11, &mut context, &mut queries)
                    } else {
                        Ok(())
                    };
                    candidate.fall = Some(fall);
                    changed?;
                }
            }
            apply_context(&mut candidate, &context);
            Ok(queries.shadow)
        })();
        let shadow = match result {
            Ok(shadow) => shadow,
            Err(error) => return self.fall_refusal(error),
        };
        if let Some(shadow) = shadow {
            if let Err(error) = shadow.commit(self, id) {
                return self.fall_refusal(error);
            }
        }
        *self
            .actors
            .get_mut(id)
            .ok_or_else(|| gap("Fly actor incarnation changed before commit"))? = candidate;
        Ok(())
    }
    pub fn apply_fall_control(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        request: FallControl,
    ) -> io::Result<bool> {
        let battle_flag = self
            .session_seed
            .as_ref()
            .map(|seed| seed.state.flags.get(220));
        self.apply_fall_control_with_battle_flag(assets, id, request, battle_flag)
    }
    /// One ordered Call owns the whole A0 action, including the conditional
    /// flag220/plugin tail. A missing Move returns before that tail for /5.
    pub fn apply_fall_control_with_battle_flag(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        request: FallControl,
        battle_flag: Option<bool>,
    ) -> io::Result<bool> {
        let Some(mut candidate) = self.actors.get(id).cloned() else {
            return Ok(false);
        };
        // Config flag 220 means step1_02 is resident; the port's resident
        // battle task is a live battle runtime.
        let overlay_resident = self.battle.active();
        let mut tail = None;
        let result = (|| -> io::Result<Option<PreparedFallGround>> {
            let mut context = actor_context(&candidate);
            let mut queries = QueryLease::new(self, assets, id);
            match request {
                FallControl::Land => {
                    if let Some(c) = &mut context.collision {
                        c.attribute &= !2;
                    }
                    if let Some(mut fall) = candidate.fall.take() {
                        fall.change_section(10, &mut context, &mut queries)?;
                        candidate.fall = Some(fall);
                    }
                    tail = admit_battle_tail(battle_flag, overlay_resident, 0x502)?;
                }
                FallControl::JumpDown { speed } => {
                    let Some(mut fall) = candidate.fall.take() else {
                        return Ok(None);
                    };
                    if !matches!(fall.section, 10 | 11) {
                        candidate.fall = Some(fall);
                        return Ok(None);
                    }
                    // 2D9EC8/2D9F08: the raw operand word is stored at +74.
                    fall.set_jump_speed(speed);
                    fall.change_section(12, &mut context, &mut queries)?;
                    candidate.fall = Some(fall);
                    tail = admit_battle_tail(battle_flag, overlay_resident, 0x501)?;
                }
                FallControl::FallStart { params } => {
                    let Some(mut fall) = candidate.fall.take() else {
                        return Ok(None);
                    };
                    fall.start(Some(params), &mut context, &mut queries)?;
                    candidate.fall = Some(fall);
                }
                FallControl::FallStartDefault => {
                    let Some(mut fall) = candidate.fall.take() else {
                        return Ok(None);
                    };
                    fall.start(None, &mut context, &mut queries)?;
                    candidate.fall = Some(fall);
                }
                FallControl::SetInertiaMove { velocity, flag } => {
                    let Some(mut fall) = candidate.fall.take() else {
                        return Ok(None);
                    };
                    // USACommand2A initializes XYZ only. Canonical W1 is the
                    // explicit port policy for its undefined stack lane.
                    fall.set_inertia(
                        NativeQuad::from_f32([velocity[0], velocity[1], velocity[2], 1.0]),
                        true,
                        flag,
                        &context,
                    )?;
                    candidate.fall = Some(fall);
                }
            }
            apply_context(&mut candidate, &context);
            Ok(queries.shadow)
        })();
        let shadow = match result {
            Ok(shadow) => shadow,
            Err(error) => return self.fall_refusal(error),
        };
        if let Some(shadow) = shadow {
            if let Err(error) = shadow.commit(self, id) {
                return self.fall_refusal(error);
            }
        }
        *self
            .actors
            .get_mut(id)
            .ok_or_else(|| gap("Fall actor incarnation changed before commit"))? = candidate;
        if let Some(plugin) = tail {
            // SieveByChrCls 3B6D48..3B6DA4 finds no battle character for an
            // actor outside the battle (A0 ends); 2D9E8C/2D9F70 skip when
            // its AF bit0 is set, else ActivatePlugin 3A4650(plugin, 0).
            if self.battle.character(id).is_some()
                && !self
                    .battle
                    .plugins
                    .get(&id)
                    .ok_or_else(|| io::Error::other("battle script plugins no longer exist"))?
                    .activation_locked
            {
                self.battle_activate_plugin(assets, None, id, plugin, 0)?;
            }
        }
        Ok(true)
    }
    fn fall_refusal<T: Default>(&mut self, error: io::Error) -> io::Result<T> {
        if error.kind() != io::ErrorKind::Unsupported {
            return Err(error);
        }
        self.accuracy_limitation(
            crate::accuracy::UnsupportedBehavior::new("AM02", error.to_string(), self.tick),
            "retain the prior actor/fall/query state; omit the unqualified branch",
        )?;
        Ok(T::default())
    }
    pub(super) fn fall_option_stage(&mut self, assets: &mut dyn EventAssets) -> io::Result<()> {
        self.fall_option_stage_selected(assets, None)
    }
    pub(super) fn fall_option_stage_selected(
        &mut self,
        assets: &mut dyn EventAssets,
        only: Option<ActorId>,
    ) -> io::Result<()> {
        self.collect_stage_actors(only);
        let ids = std::mem::take(&mut self.stage_ids);
        for &id in &ids {
            // The gates read the stored actor in place; only an actor that
            // enters the Option transaction needs its own working copy.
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
    pub(super) fn fall_move_actor(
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
                // USA29A520 ConnectProc is after ordinary Move and BEFORE FallProc.
                let connected = connection.process(crate::movement::connect::ConnectFrame {
                    sample: connect_sample,
                    self_position: if candidate.data_attached {
                        candidate.local_position().as_array()
                    } else {
                        [0.0; 3]
                    },
                    incoming_differ: super::movement_connect::connect_incoming_differ(&candidate),
                    sync,
                })?;
                super::movement_connect::apply_connect_outcome(&mut candidate, connected);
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
        // Camera catch is native AFTER FallProc and may replace its differ.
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
        // Put the rollback image back and take the Run's actor out in one
        // move rather than cloning a whole Actor per fall actor per Run.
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
}
/// A0 2D9E30/2D9F14: GetConfigEventFlag(220) gates the step1_02 tail. With
/// the flag set and no resident battle overlay, 3B6D10 is not
/// SieveByChrCls; the console would run whatever code is loaded there.
fn admit_battle_tail(
    flag: Option<bool>,
    overlay_resident: bool,
    plugin: u16,
) -> io::Result<Option<u16>> {
    match flag {
        Some(false) => Ok(None),
        Some(true) if overlay_resident => Ok(Some(plugin)),
        Some(true) => Err(gap(&format!(
            "A0 flag220 tail for plugin {plugin:03X} calls step1_02 3B6D10 with no battle overlay resident"
        ))),
        None => Err(gap(
            "A0 conditional battle tail requires actual caller/session flag220",
        )),
    }
}
fn gap(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, reason)
}

#[cfg(test)]
#[path = "../../tests/unit/world/fall_control_tests.rs"]
mod tests;
