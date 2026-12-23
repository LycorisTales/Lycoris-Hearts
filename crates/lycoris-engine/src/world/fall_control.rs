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

/// A provider snapshot is leased only on the first query branch.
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
            // The character manager's actor walk has published prior actors' Collision
            // state before this Move/Option prediction leases the shared query.
            self.shadow = Some(PreparedFallGround::new(self.world, self.assets)?);
        }
        self.shadow
            .as_mut()
            .ok_or_else(|| gap("prepared Fall ground query missing"))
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

/// The handler's rotation quaternion as `handler_quaternion` builds it: the
/// rotate's facing times body slope. An attached handler keeps it, like its
/// position, relative to its parent. The collision manager and
/// [`chara_rotate2`] read it.
pub(crate) fn handler_rotation(actor: &Actor) -> [f32; 4] {
    handler_quaternion(actor)
}

/// The Euler angles of the handler's rotation quaternion (a character with no
/// model is not modelled).
pub(crate) fn chara_rotate2(actor: &Actor) -> [f32; 3] {
    crate::particles::frame::quaternion_to_euler(handler_quaternion(actor))
}

/// The translation of the handler's world matrix, which the move collision
/// and the field character run read; zero without a model.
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
    // The differ add inverts the handler's world matrix (slope too), parent
    // included.
    let matrix = actor.world_matrix();
    let handler = actor.data_attached.then(|| {
        let position = actor.local_position();
        RigidHandlerFrame {
            position: NativeQuad::from_f32([position.x, position.y, position.z, 1.0]),
            // Inertia turns by the yaw of the handler's rotation quaternion.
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
/// Clears the surviving hero move's embedded fall state. This does not
/// reconstruct a class or invent destructor or section-change writes.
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
    // The fall-start check reads the slot's motion attribute bit 0. Attached
    // data is what the attribute read at its attach; while a load is pending
    // (which attaches none) the slot keeps the attribute its last kind 1/3
    // attach made. `None` is a missing attribute.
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
/// The motion attribute bit: whether the set data's Kods entry 14 is present.
/// It is absent without the Kods magic, for a slot number at or past the
/// count, or for the width's sentinel; table widths 2 and 3 always answer.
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
/// The differ set's VU0 rows: each row times the differ (W 0), summed
/// x: (x+y)+z, y: (y+x)+z, z: (z+y)+x, then +w.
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

/// A matrix applied to a vector on the FPU (mula/madd/adda per row) with W 0:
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
        // The fall's vertical lane is cleared before the differ add.
        // Adding a zero vector does not transform or replace the incoming
        // animation differ.
        output[1] = 0.0;
        if output.iter().all(|&lane| ee::eq(lane, 0.0)) && !actor.animation.root_delta_world_space {
            actor.animation.root_delta_native_frame = true;
            return Ok(());
        }
    }
    // The handler frame is the attached object's own: its world matrix
    // includes the parent, so the differ stays in the handler's local frame
    // either way.
    let mut incoming = actor.animation.root_delta;
    if actor.animation.root_delta_world_space {
        // The deferred world-position differ (VU0 rows).
        incoming = set_differ_transform(&handler.world_to_local, incoming);
    }
    let local = if (2..=6).contains(&fall.section) {
        // The fall output replaces the differ.
        set_differ_transform(&handler.world_to_local, output)
    } else {
        if fall.section == 12 {
            // The incoming differ is stored with Y 0.
            incoming[1] = 0.0;
        } else {
            output[1] = 0.0;
        }
        // The differ add: the matrix applied, then add.s per lane.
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
        // A world-position differ: sub.s of the handler's translation; its
        // VU0 rotation is deferred to the consumer.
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
    /// Mod feature `kh2-combo`'s jump: taking off clears the landscape
    /// follow and hovers a grounded fall (section 0 to 11); landing sets the
    /// follow again and grounds the hover.
    pub(super) fn battle_kh2_air_ground(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        airborne: bool,
    ) -> io::Result<()> {
        let Some(mut candidate) = self.actors.get(id).cloned() else {
            return Ok(());
        };
        // The attribute KH2 left at takeoff: landing gives the floor back
        // only while it is unchanged, so a script that took the actor
        // meanwhile and set its own (a climb clears the floor's hold too)
        // keeps it.
        // The record is only dropped once the change is committed: a refused
        // landing keeps it, and the field retries it.
        let lifted = self
            .application
            .kh2_lifted
            .iter()
            .find(|(actor, _, _)| *actor == id)
            .map(|(_, left, held)| (*left, *held));
        let result = (|| -> io::Result<Option<PreparedFallGround>> {
            let mut context = actor_context(&candidate);
            let mut queries = QueryLease::new(self, assets, id);
            if let Some(c) = &mut context.collision {
                if airborne {
                    c.attribute &= !2;
                } else if lifted.is_none_or(|(left, held)| held && left == c.attribute) {
                    c.attribute |= 2;
                }
            }
            if let Some(mut fall) = candidate.fall.take() {
                // KH2 owns the air: a fall start still waiting on its motion
                // is dropped.
                fall.flags &= !8;
                // Taking off hovers a grounded or falling move (a blow's arc
                // too); landing grounds any hover, and regrounds a ground whose climb
                // the field's own fall start had already lowered.
                let section = if airborne {
                    (fall.section == 0 || (2..=6).contains(&fall.section)).then_some(11)
                } else {
                    (fall.section == 0 || (10..=12).contains(&fall.section)).then_some(0)
                };
                let changed = match section {
                    Some(section) => fall.change_section(section, &mut context, &mut queries),
                    None => Ok(()),
                };
                candidate.fall = Some(fall);
                changed?;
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
        // The floor held the actor's height before this takeoff, or before an
        // earlier one it is still in the air from.
        let held = lifted.is_some_and(|(_, held)| held)
            || self
                .actors
                .get(id)
                .is_some_and(|actor| actor.floor.attribute & 2 != 0);
        let actors = &self.actors;
        self.application
            .kh2_lifted
            .retain(|(actor, _, _)| *actor != id && actors.get(*actor).is_some());
        if airborne {
            self.application
                .kh2_lifted
                .push((id, candidate.floor.attribute, held));
        }
        *self
            .actors
            .get_mut(id)
            .ok_or_else(|| gap("landing actor incarnation changed before commit"))? = candidate;
        Ok(())
    }

    /// A flying move, after the request state runs: touching ground or a
    /// falling section 2..6 sets collision attribute bit 1 (landscape
    /// follow); otherwise the bit is cleared and a grounded fall (section 0)
    /// changes to hovering section 11.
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
            .ok_or_else(|| gap("Fly actor removed before commit"))? = candidate;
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
        // Config flag 220 means the battle code is resident; here that is a
        // live battle runtime.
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
                    // The raw operand word is stored as the jump speed.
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
                    // The inertia command initializes XYZ only. Canonical W1 is the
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
            .ok_or_else(|| gap("Fall actor removed before commit"))? = candidate;
        if let Some(plugin) = tail {
            // An actor outside the battle has no battle character (command
            // 0xA0 ends); a locked plugin is skipped, else the plugin is
            // activated.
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
            "prior actor/fall/query state kept; branch skipped",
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
        let mut kh2_falls = Vec::new();
        for &id in &ids {
            // The gates and the Option prediction read the stored actor in place.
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
            // Only the controller, the context fields and the immediate motion
            // row can change; a refusal leaves the stored actor as it was.
            let result = (|| -> io::Result<_> {
                let mut fall = actor
                    .fall
                    .clone()
                    .ok_or_else(|| gap("Move/Fall state disappeared"))?;
                let mut context = actor_context(actor);
                let mut queries = QueryLease::new(self, assets, id);
                let request = fall.check_start_with_motion(
                    &mut context,
                    &mut || automatic_motion(actor),
                    &mut queries,
                )?;
                let mut immediate = actor.animation.field_immediate;
                if let Some(request) = request {
                    AnimationDriver::admit_motion_group_row(
                        &mut immediate,
                        actor.animation.motion_active_slot,
                        &actor.animation_sets,
                        request,
                    )?;
                }
                Ok((fall, context, immediate, queries.shadow))
            })();
            let (fall, context, immediate, shadow) = match result {
                Ok(staged) => staged,
                Err(error) => {
                    self.fall_refusal::<()>(error)?;
                    continue;
                }
            };
            // Mod feature `kh2-combo`: in the field, Jack with a Keyblade
            // walks off a drop into KH2's fall, not the automatic one.
            if immediate != actor.animation.field_immediate
                && actor.number == 1
                && self.battle.character(id).is_none()
                && self.kh2_keyblade_equipped()
                && !self.kh2_field_airborne()
                // While something else holds Jack (an event), the field's
                // own fall takes the drop, as it does without a Keyblade.
                && self.application.kh2_field_free
            {
                kh2_falls.push((id, actor.floor.previous_velocity));
                continue;
            }
            if let Some(shadow) = shadow {
                if let Err(error) = shadow.commit(self, id) {
                    self.fall_refusal::<()>(error)?;
                    continue;
                }
            }
            let actor = self
                .actors
                .get_mut(id)
                .ok_or_else(|| gap("Fall Option actor changed before commit"))?;
            apply_context(actor, &context);
            actor.fall = Some(fall);
            actor.animation.field_immediate = immediate;
        }
        self.stage_ids = ids;
        for (id, velocity) in kh2_falls {
            self.kh2_field_ledge_fall(assets, id, [velocity[0], velocity[2]])?;
        }
        Ok(())
    }
    pub(super) fn fall_move_actor(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        sync: f32,
    ) -> io::Result<()> {
        let Some(stored) = self.actors.get(id) else {
            return Ok(());
        };
        if stored.fall.is_none()
            || stored.movement.flags() & crate::movement::move_flags::PAUSED != 0
        {
            return Ok(());
        }
        // The Run works on one copy; the stored actor stays in its slot as the
        // rollback image. A connection capture can write the actor it targets,
        // which may be this one, so a connected actor keeps its image first.
        let mut candidate = stored.clone();
        let has_connection = candidate.movement.connection().kind != 0;
        let image = has_connection.then(|| candidate.clone());
        let connect_sample = if has_connection {
            self.movement_connect_capture(assets, candidate.movement.connection())?
        } else {
            None
        };
        let input = self.move_tick_input(id);
        // Mod feature `kh2-combo`: a KH2 knock sets this tick's fall velocity.
        let mut knock = self.kh2_take_knock(id);
        // A pulling spell's hold moves it around the attack instead.
        let tornado = self.kh2_tornado_step(id);
        if tornado.is_some() {
            knock = None;
        }
        let root_local = candidate.local_position().as_array();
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
                // The connection runs after the ordinary move and before the fall.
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
                if let Some((state, rules)) = knock.as_mut() {
                    let in_air = (2..=6).contains(&fall.section);
                    let lanes = match state.next(rules, in_air) {
                        Some(velocity) => {
                            // The rise counts only while the fall holds the
                            // height.
                            let rise = (state.lifts() && in_air).then_some(velocity[1]);
                            Some((velocity[0], rise, velocity[2]))
                        }
                        // A slide stops dead; a blow ends in the landing.
                        None => {
                            let slide = !state.lifts();
                            knock = None;
                            slide.then_some((0.0, None, 0.0))
                        }
                    };
                    if let Some((x, y, z)) = lanes {
                        fall.velocity.set_lane(0, x);
                        fall.velocity.set_lane(2, z);
                        if let Some(y) = y {
                            fall.velocity.set_lane(1, y);
                        }
                    }
                }
                if let Some([x, y, z]) = tornado {
                    fall.velocity.set_lane(0, x);
                    fall.velocity.set_lane(1, y);
                    fall.velocity.set_lane(2, z);
                }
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
        // The camera catch runs AFTER the fall step and may replace its differ.
        apply_move_outcome(&mut candidate, &outcome);
        // Every branch of the owner step below that can write the driver needs
        // one of these.
        let owner_writes = outcome.motion_data_arrival || outcome.motion.is_some();
        let animation_before = owner_writes.then(|| self.animation.clone());
        let stored = std::mem::replace(
            self.actors
                .get_mut(id)
                .ok_or_else(|| gap("Fall Move actor changed before commit"))?,
            candidate,
        );
        let original = image.unwrap_or(stored);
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
            if let Some(animation) = animation_before {
                self.animation = animation;
            }
            return self.fall_refusal(error);
        }
        if let Some(shadow) = shadow {
            if let Err(error) = shadow.commit(self, id) {
                if let Some(animation) = animation_before {
                    self.animation = animation;
                }
                return self.fall_refusal(error);
            }
        }
        *self
            .actors
            .get_mut(id)
            .ok_or_else(|| gap("Fall Move actor changed after query commit"))? = candidate;
        if let Some((state, _)) = knock {
            self.kh2_put_knock(id, Some(state));
        }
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
/// Command 0xA0's battle tail is gated by config flag 220. With the flag set
/// and no battle code resident, the tail has no defined target, so it is
/// refused.
fn admit_battle_tail(
    flag: Option<bool>,
    overlay_resident: bool,
    plugin: u16,
) -> io::Result<Option<u16>> {
    match flag {
        Some(false) => Ok(None),
        Some(true) if overlay_resident => Ok(Some(plugin)),
        Some(true) => Err(gap(&format!(
            "A0 flag220 tail for plugin {plugin:03X} calls battle code with none resident"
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
