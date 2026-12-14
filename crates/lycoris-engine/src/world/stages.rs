use super::{EventAssets, World, fall_ground::PreparedFallGround, ground::AssetGround};
use crate::{
    actors::{ACTOR_SLOTS, Actor, ActorId},
    animation_driver::AnimationDiagnostic,
    head_look::{
        CaptureResolution, ChainJoint, HeadLookDiagnostic, LookAttributes, LookLimits, LookTarget,
        MAX_JOINTS, StepInput, capture, flags as look_flags,
    },
    movement::{FloorInput, LAND_EVENT_SCRIPT_MODE, character_run_field, check_land_event},
    placement::{Posture, Vector3},
};
use std::io;

fn head_look_turning(head_look: &crate::head_look::HeadLook) -> bool {
    head_look.current != [0., 0.] || head_look.target != [0., 0.] || head_look.previous != [0., 0.]
}

const NO_LOOK_RECORD: LookAttributes = LookAttributes {
    joints: 0,
    weights: [0.0; MAX_JOINTS],
    axis_z: false,
    limits: LookLimits {
        pitch_min: 0.0,
        pitch_max: 0.0,
        yaw: 0.0,
    },
};

/// R5900 COP1 `div.s`/`mul.s` on stored words. The EE has no Inf or NaN:
/// exponent 255 is an ordinary binade, denormal operands read as zero,
/// results below 2^-126 store a signed zero and results at or past
/// 0x7FFFFFFF clamp to it; a zero divisor gives that signed maximum.
/// The multiply is `camera_runtime::r5900`'s inside the IEEE range; the
/// divide is `r5900::div_register` (nearest).
mod ee_float {
    use crate::camera_runtime::r5900;

    const SIGN: u32 = 0x8000_0000;
    const MAX: u32 = 0x7fff_ffff;

    /// Denormal operands read as a signed zero.
    fn operand(bits: u32) -> u32 {
        if bits & 0x7f80_0000 == 0 {
            bits & SIGN
        } else {
            bits
        }
    }

    /// The word's EE value; exponent 255 is 2^128 times 1.mantissa.
    fn value(bits: u32) -> f64 {
        r5900::pattern_value(operand(bits))
    }

    /// An exact value stored as the EE does: truncated toward zero.
    fn store(exact: f64) -> u32 {
        let sign = if exact.is_sign_negative() { SIGN } else { 0 };
        let magnitude = exact.abs();
        if magnitude < 2f64.powi(-126) {
            return sign;
        }
        if magnitude >= value(MAX) {
            return sign | MAX;
        }
        let bits = magnitude.to_bits();
        let exponent = (((bits >> 52) & 0x7ff) as i32 - 1023 + 127) as u32;
        sign | (exponent << 23) | ((bits >> 29) & 0x7f_ffff) as u32
    }

    pub(super) fn mul(a: u32, b: u32) -> u32 {
        let (a, b) = (operand(a), operand(b));
        let (x, y) = (f32::from_bits(a), f32::from_bits(b));
        if x.is_finite() && y.is_finite() {
            let product = r5900::mul(x, y);
            if product.is_finite() {
                return operand(product.to_bits());
            }
        }
        // The product of two words is exact in f64.
        store(value(a) * value(b))
    }

    /// `div.s`: `r5900::div_register`, rounded to nearest (ties to even), with
    /// its +/-MAX zero divisor, clamp and flush.
    pub(super) fn div(a: u32, b: u32) -> u32 {
        r5900::div_register(f32::from_bits(a), f32::from_bits(b)).to_bits()
    }
}

/// Collision cache for one character-manager walk. The first-setting pass is lazy;
/// the previous character's collider is refreshed before the next call.
#[derive(Default)]
pub(super) struct CollisionFrame {
    initialized: bool,
    actors: Vec<(ActorId, u32)>,
    candidates: Vec<crate::movement::CollisionCandidate>,
    previous: Option<ActorId>,
    /// Live config event flag 0 or 99 for the hero's door test.
    /// `None` reads the saved flags, as flag 220 below.
    pub(super) door_event: Option<bool>,
    /// The selectable landscape groups the walk's casts open.
    pub(super) enable: super::landscape_enable::WalkEnable,
}

impl World {
    pub(super) fn equipment_loadcheck_stage_timed(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        sync: f32,
    ) -> io::Result<()> {
        self.actors.begin_manager_run()?;
        let result = (|| {
            while let Some(id) = self.actors.next_manager_actor()? {
                let actor = self.actors.get(id).ok_or_else(|| {
                    io::Error::other("character manager cursor selected a missing actor")
                })?;
                let equipment_admitted =
                    actor.data_attached && !actor.render.no_render && actor.halt_mask == 0;
                // The load check at priority 0x00001000 requires none of the
                // attached/render/halt conditions above.
                self.shared_model_load_check_actor_with_scripts(
                    assets,
                    interpreter.as_deref_mut(),
                    id,
                )?;
                if self.actors.get(id).is_none() {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "current character deleted or replaced during load-check callback",
                    ));
                }
                // The managers return 1 after death; the main run then
                // advances without invoking any later manager for this actor.
                if equipment_admitted {
                    if self.character_life_run_timed(
                        assets,
                        interpreter.as_deref_mut(),
                        id,
                        sync,
                    )? {
                        if self.actors.get(id).is_some() {
                            return Err(io::Error::new(
                                io::ErrorKind::Unsupported,
                                "life controller stopped a surviving actor: unsupported",
                            ));
                        }
                        continue;
                    }
                    self.run_equipment_list_with_scripts(assets, interpreter.as_deref_mut(), id)?;
                }
                if self.actors.get(id).is_none() {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "current character deleted or replaced during equipment callback",
                    ));
                }
            }
            Ok(())
        })();
        if result.is_ok() {
            self.actors.finish_manager_run();
        } else {
            // Partial callbacks may already have released resources; retain
            // their active list/cursor and refuse an accidental retry.
            self.actors.fail_manager_run();
        }
        result
    }

    pub(super) fn rotate_stage(&mut self, sync: f32) {
        self.rotate_stage_selected(sync, None);
    }

    pub(super) fn rotate_stage_selected(&mut self, sync: f32, only: Option<ActorId>) {
        self.collect_stage_actors(only);
        let ids = std::mem::take(&mut self.stage_ids);
        // The type 3 body rotation reads the pad and the camera only, so the
        // yaw is the same for every character of the run.
        let stick_yaw = self.stick_rotate_yaw();
        for id in &ids {
            // The rotation run: the body slope precedes the body rotation.
            if let Some(actor) = self.actors.get_mut(*id) {
                let words = actor.floor.battle.payload;
                let land = actor
                    .collision_present
                    .then(|| (words[0], [8, 9, 10].map(|word| f32::from_bits(words[word]))));
                actor.rotate.body_slope(land, sync);
            }
            let resolved = self.resolve_rotate_target(*id);

            let movement_angle_limit = self.actors.get(*id).and_then(|actor| {
                let source = match actor.clone_of {
                    Some(master) => self.actors.get(master)?,
                    None => actor,
                };
                source.movement_angle_limit
            });
            if let Some(actor) = self.actors.get_mut(*id) {
                let root_rotation = actor.animation.take_root_rotation_delta();
                if let Some(differ) = root_rotation {
                    let object_posture = actor.local_posture();
                    actor.rotate.absorb_root_rotation(object_posture, differ);
                }
                // In type 3 the stick replaces the target while its radius is
                // 10 or more.
                if actor.rotate.stick_turn()
                    && let Some(yaw) = stick_yaw
                {
                    actor.rotate.set_stick_yaw(yaw);
                }

                if !actor.rotate.active {
                    actor.rotate.run(sync);

                    actor.rotate.set_chara_posture(actor.local_posture());
                } else {
                    if let Some(target) = resolved {
                        actor.rotate.set_resolved_target(target);
                        actor.rotate_target = Some(actor.rotate.target);
                    }
                    let posture = actor.rotate.run(sync);
                    actor.set_local_posture(posture);
                }

                // Every rotation run publishes the character's status bit 1.
                // Type 6 flags 4/8 wait on it before starting a scripted walk.
                actor.status_bit1 = actor.rotate.rotation_pending();
                if movement_angle_limit.is_some_and(|limit| !actor.rotate.movement_allowed(limit)) {
                    actor.animation.root_delta = [0.0; 3];
                }
            }
        }
        self.stage_ids = ids;
    }

    pub(super) fn resolve_rotate_target(&self, id: ActorId) -> Option<Posture> {
        let actor = self.actors.get(id)?;
        if !actor.rotate.capture_running() {
            return None;
        }
        match actor.rotate.capture.as_ref()? {
            crate::movement::RotateCapture::Vector(target) => {
                let (pitch, yaw) =
                    crate::movement::look_at(actor.placement.position.as_array(), *target);
                Some(Posture {
                    pitch,
                    yaw,
                    roll: 0.0,
                })
            }
            crate::movement::RotateCapture::Character {
                character,
                variant,
                offset,
                copy_posture,
            } => {
                let target = self.find_character(*character, *variant)?;
                let target = self.actors.get(target)?;
                if *copy_posture {
                    Some(target.placement.posture)
                } else {
                    let point = target.placement.position.as_array();
                    let point = [
                        point[0] + offset[0],
                        point[1] + offset[1],
                        point[2] + offset[2],
                    ];
                    let (pitch, yaw) =
                        crate::movement::look_at(actor.placement.position.as_array(), point);
                    Some(Posture {
                        pitch,
                        yaw,
                        roll: 0.0,
                    })
                }
            }
            crate::movement::RotateCapture::Posture(posture) => Some(*posture),
            // The asset-bearing capture stage publishes its actual node first.
            crate::movement::RotateCapture::Node { .. } => None,
            // The character's differ, through the handler when it is local,
            // without the disabled lanes; a differ
            // under 0.1 squared keeps the previous target.
            crate::movement::RotateCapture::Differ {
                character,
                variant,
                lanes,
            } => {
                let target = self
                    .actors
                    .get(self.find_character(*character, *variant)?)?;
                let mut differ = super::movement_connect::connect_incoming_differ(target);
                if lanes & 1 == 0 {
                    differ[1] = 0.0;
                }
                if lanes & 2 == 0 {
                    differ[0] = 0.0;
                }
                let square =
                    (differ[0] * differ[0] + differ[1] * differ[1]) + differ[2] * differ[2];
                if square < 0.1 {
                    return None;
                }
                let (pitch, yaw) = crate::movement::look_at([0.0; 3], differ);
                Some(Posture {
                    pitch,
                    yaw,
                    roll: 0.0,
                })
            }
        }
    }

    pub(super) fn collect_slot_order(&mut self) {
        self.stage_ids.clear();
        for index in 0..ACTOR_SLOTS {
            if let Some(id) = self.actors.id_at_index(index) {
                self.stage_ids.push(id);
            }
        }
    }

    pub(super) fn collect_unhalted_slot_order(&mut self) {
        self.stage_ids.clear();
        for index in 0..ACTOR_SLOTS {
            if let Some(id) = self.actors.id_at_index(index)
                && self.actors.get(id).is_some_and(|actor| {
                    actor.data_attached && !actor.render.no_render && actor.halt_mask == 0
                })
            {
                self.stage_ids.push(id);
            }
        }
    }

    pub(super) fn collect_stage_actors(&mut self, only: Option<ActorId>) {
        if let Some(id) = only {
            self.stage_ids.clear();
            if self.actors.get(id).is_some() {
                self.stage_ids.push(id);
            }
        } else {
            self.collect_unhalted_slot_order();
        }
    }

    pub(super) fn move_stage(&mut self, assets: &mut dyn EventAssets, sync: f32) -> io::Result<()> {
        self.move_stage_selected(assets, sync, None)
    }

    pub(super) fn move_stage_selected(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
        only: Option<ActorId>,
    ) -> io::Result<()> {
        self.collect_stage_actors(only);
        let ids = std::mem::take(&mut self.stage_ids);
        self.pending_motions.clear();
        self.pending_move_arrivals.clear();
        for id in &ids {
            let id = *id;
            if self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict {
                if let Some(actor) = self.actors.get(id) {
                    let state = actor.movement.state();
                    if actor
                        .movement
                        .catch_camera()
                        .is_some_and(|params| params.field_40 != 0.0)
                        && actor.movement.flags() & crate::movement::move_flags::PAUSED == 0
                        && self.camera_system.frame.is_none()
                    {
                        let mut fault = crate::accuracy::UnsupportedBehavior::new(
                            "AM01",
                            format!(
                                "actor slot {} camera catch has no published camera frame (movement state {state})",
                                id.index
                            ),
                            self.tick,
                        );
                        fault.opcode = Some(0x2a);
                        return Err(fault.into_error());
                    }
                }
            }
            if self
                .actors
                .get(id)
                .is_some_and(|actor| actor.fall.is_some())
            {
                self.fall_move_actor(assets, id, sync)?;
                continue;
            }
            let running = self.actors.get(id).is_some_and(|actor| {
                actor.movement.running() || actor.movement.catch_camera().is_some()
            });
            if !running {
                continue;
            }
            let input = self.move_tick_input(id);
            let mut vibration_seed = self.faces.fast_random_state().seed();
            let Some(actor) = self.actors.get_mut(id) else {
                continue;
            };
            let previous = actor.movement.clone();
            let mut query_error = None;
            let map = self.map.data_map();
            let mut height = |point| match assets.ground_height(map, point) {
                Ok(Some(hit)) => Some(hit.height),
                Ok(None) => Some(point[1]),
                Err(error) => {
                    query_error = Some(error);
                    None
                }
            };
            let root_local = actor.local_position().as_array();
            let outcome = actor.movement.run_with_special_root(
                &input,
                root_local,
                Some(&mut height),
                Some(&mut vibration_seed),
                self.camera_system.frame.as_ref(),
            );
            if let Some(error) = query_error {
                actor.movement = previous;
                return Err(error);
            }
            self.camera_system.system.set_noise_seed(vibration_seed);
            let fast = crate::particles::random::FastRandom::from_seed(vibration_seed);
            self.faces.set_fast_random_state(fast);
            self.particles.random_mut().set_fast_state(fast);
            if let Some(actor) = self.actors.get_mut(id) {
                if let Some(differ) = outcome.direct_differ {
                    actor.animation.root_delta = differ;
                    actor.animation.root_delta_world_space = false;
                }
                if let Some(world) = outcome.world_position {
                    let current = actor.placement.position.as_array();
                    actor.animation.root_delta =
                        std::array::from_fn(|lane| world[lane] - current[lane]);
                    actor.animation.root_delta_world_space = true;
                }
                if let Some(posture) = outcome.posture {
                    actor.rotate.set_chara_posture_smooth(Posture {
                        pitch: posture[0],
                        yaw: posture[1],
                        roll: posture[2],
                    });
                }
            }
            if outcome.motion_data_arrival {
                self.animation.move_end_differ_bits(&mut self.actors, id);
            }
            if let Some(motion) = outcome.motion
                && self.pending_motions.len() < ACTOR_SLOTS
            {
                self.pending_motions.push((id, motion));
            }
            if outcome.motion_data_arrival
                && outcome.motion.is_none()
                && self.pending_move_arrivals.len() < ACTOR_SLOTS
            {
                self.pending_move_arrivals.push(id);
            }
            for diagnostic in outcome.diagnostics.iter() {
                self.note_movement(diagnostic, 0x2a);
            }
        }
        self.stage_ids = ids;
        let motions = std::mem::take(&mut self.pending_motions);
        for (id, motion) in &motions {
            self.request_ez_motion(assets, *id, *motion)?;
        }
        self.pending_motions = motions;
        self.pending_motions.clear();
        let arrivals = std::mem::take(&mut self.pending_move_arrivals);
        for id in &arrivals {
            self.animation
                .field_move_arrival(&mut self.actors, assets, *id)?;
        }
        self.pending_move_arrivals = arrivals;
        self.pending_move_arrivals.clear();
        Ok(())
    }

    pub(super) fn head_look_stage(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
    ) -> io::Result<()> {
        self.head_look_stage_selected(assets, sync, None)
    }

    pub(super) fn head_look_stage_selected(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
        only: Option<ActorId>,
    ) -> io::Result<()> {
        let resolve = crate::world::look_resolve_mode();
        if resolve != crate::world::LookResolve::Off {
            // One Run poses each graph once, whichever stage reaches it first.
            self.refresh_node_graphs();
        }
        self.collect_stage_actors(only);
        let ids = std::mem::take(&mut self.stage_ids);
        let mut errors = 0usize;
        let mut reported: Vec<(ActorId, HeadLookDiagnostic)> = Vec::new();
        let mut chain_storage = [ChainJoint {
            node: 0,
            rotation: [0., 0., 0., 1.],
        }; MAX_JOINTS];
        for id in &ids {
            let Some(actor) = self.actors.get(*id) else {
                continue;
            };

            if actor.clone_of.is_some() {
                continue;
            }
            if actor.head_look.flags == 0 && !actor.animation.head_look_requested {
                continue;
            }
            let attributes = actor.look_attributes.unwrap_or(NO_LOOK_RECORD);
            let ik = actor.head_look.flags & look_flags::IK_ENABLED != 0;
            let turning = head_look_turning(&actor.head_look);
            let capture = if resolve == crate::world::LookResolve::Off {
                if actor.head_look.flags & look_flags::CAPTURE != 0 {
                    CaptureResolution::MatricesUnavailable
                } else {
                    CaptureResolution::NoCapture
                }
            } else {
                let answer = self.resolve_look_capture(assets, *id)?;
                // Host diagnostics only, like `LYCORIS_ATTACH_PROBE`: read once
                // per process, never part of a Run's state, a report or a
                // digest, and never emitted for an option with no capture.
                static PROBE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
                if *PROBE.get_or_init(|| std::env::var_os("LYCORIS_LOOK_PROBE").is_some())
                    && answer != CaptureResolution::NoCapture
                {
                    eprintln!("LOOKPROBE tick={} slot={} {answer:?}", self.tick, id.index);
                }
                answer
            };

            let chain_length = if resolve == crate::world::LookResolve::Full && ik && turning {
                self.actor_look_chain(assets, *id, attributes.joints, &mut chain_storage)?
            } else {
                0
            };
            let Some(actor) = self.actors.get_mut(*id) else {
                continue;
            };
            let Actor {
                head_look,
                head_look_output,
                ..
            } = actor;
            let input = StepInput {
                sync,
                attached_clone: false,
                attributes: &attributes,
                capture,
                chain: chain_storage.get(..chain_length).unwrap_or(&[]),
            };
            if head_look.step(&input, head_look_output).is_err() {
                errors += 1;
                continue;
            }
            for diagnostic in head_look_output.diagnostics() {
                if reported.len() < ACTOR_SLOTS {
                    reported.push((*id, diagnostic));
                }
            }
        }

        for id in &ids {
            let Some(clone) = self.actors.get(*id) else {
                continue;
            };
            let Some(master_id) = clone.clone_of else {
                continue;
            };
            let Some(master) = self.actors.get(master_id) else {
                continue;
            };
            let master_flags = master.head_look.flags;
            let master_attributes = master.look_attributes.unwrap_or(NO_LOOK_RECORD);
            let master_solved = master.head_look_output.clone();
            let clone_attributes = clone.look_attributes.unwrap_or(NO_LOOK_RECORD);
            let mut master_chain = [ChainJoint {
                node: 0,
                rotation: [0., 0., 0., 1.],
            }; MAX_JOINTS];
            let mut clone_chain = master_chain;
            let copy_enabled = resolve == crate::world::LookResolve::Full
                && master_flags & look_flags::IK_ENABLED != 0
                && master_attributes.joints != 0;
            let master_length = if copy_enabled {
                self.actor_look_chain(
                    assets,
                    master_id,
                    master_attributes.joints,
                    &mut master_chain,
                )?
            } else {
                0
            };
            let clone_length = if master_length != 0 {
                self.actor_look_chain(assets, *id, master_attributes.joints, &mut clone_chain)?
            } else {
                0
            };
            let Some(clone) = self.actors.get_mut(*id) else {
                continue;
            };
            clone.head_look.step(
                &StepInput {
                    sync,
                    attached_clone: true,
                    attributes: &clone_attributes,
                    capture: CaptureResolution::NoCapture,
                    chain: &[],
                },
                &mut clone.head_look_output,
            )?;
            if master_length != 0 {
                let copy = clone.head_look_output.copy_master_chain(
                    &master_chain[..master_length],
                    &master_solved,
                    &clone_chain[..clone_length],
                );
                if let Err(error) = copy {
                    let fault = crate::accuracy::UnsupportedBehavior::new(
                        "AM08",
                        format!("actor slot {} clone LOOK correspondence: {error}", id.index),
                        self.tick,
                    );
                    return Err(fault.into_error());
                }
            }
        }
        self.stage_ids = ids;
        for (id, diagnostic) in reported {
            match diagnostic {
                HeadLookDiagnostic::AwaitingLookMatrices => {
                    self.animation
                        .note(AnimationDiagnostic::HeadLookCaptureUnavailable { actor: id });
                }
                other => self.note_once_dynamic(
                    format!("session.head_look.diagnostic:{other:?}"),
                    "session.head_look.diagnostic",
                    format!(
                        "charactor option process on actor slot {} reports {other:?}; head_look.rs states it rather than guessing",
                        id.index
                    ),
                    Some(0x2d),
                ),
            }
        }
        if errors != 0 {
            self.note_once(
                "session.head_look.step_refused",
                format!(
                    "{errors} head-look solves were refused this run: head_look.rs returns Unsupported for a non-finite operand (trigonometry range or result, a quaternion or pitch axis with no length, or a degenerate matrix-to-quaternion factor)"
                ),
                Some(0x2d),
            );
        }
        Ok(())
    }

    fn resolve_look_capture(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
    ) -> io::Result<CaptureResolution> {
        let Some(actor) = self.actors.get(id) else {
            return Ok(CaptureResolution::NoCapture);
        };
        if actor.head_look.flags & look_flags::CAPTURE == 0 {
            return Ok(CaptureResolution::NoCapture);
        }

        #[allow(clippy::neg_cmp_op_on_partial_ord)]
        if !(actor.head_look.duration > 0.) {
            return Ok(CaptureResolution::NoCapture);
        }
        let Some(selection) = actor.head_look.target_selection.clone() else {
            return Ok(CaptureResolution::Failed);
        };

        let root_yaw = actor.placement.posture.yaw;
        let name = crate::world::look_bone_name();
        let matrix = match &selection {
            LookTarget::Vector(vector) => {
                let mut stored = crate::dynamics::IDENTITY;
                stored[0][3] = vector[0];
                stored[1][3] = vector[1];
                stored[2][3] = vector[2];
                Some(stored)
            }
            LookTarget::Character {
                character,
                variant,
                name: target_name,
                ..
            } => {
                if *character == 0 {
                    None
                } else {
                    // The capture holds the script's node; only a null name
                    // became "LOOK".
                    let node = target_name.unwrap_or(name);
                    // The capture's character search resolves a 99xx number
                    // again.
                    match self.find_character(u32::from(*character), u32::from(*variant)) {
                        None => None,
                        Some(target) => match self.actor_node_matrix(assets, target, &node)? {
                            Some(matrix) => Some(matrix),

                            // The handler's world matrix.
                            None => self.actors.get(target).map(|entry| entry.world_matrix()),
                        },
                    }
                }
            }
            // The named background node, with no "Root" fallback (the option
            // capture's root flag stays clear).
            LookTarget::MapObject {
                name: target_name, ..
            } => self
                .movement_connect_target(
                    assets,
                    Some(crate::movement::connect::CaptureTarget::Map),
                    &target_name.unwrap_or([0; 16]),
                )?
                .map(|sample| sample.matrix),
            LookTarget::Camera => {
                return Ok(CaptureResolution::MatricesUnavailable);
            }
        };
        let Some(matrix) = matrix else {
            return Ok(CaptureResolution::Failed);
        };
        let offset = match &selection {
            LookTarget::Character { offset, .. } | LookTarget::MapObject { offset, .. } => *offset,
            _ => crate::head_look::CaptureOffset::default(),
        };

        let target = capture::calculate_position(
            &matrix,
            [offset.vector[0], offset.vector[1], offset.vector[2], 0.],
            offset.local,
            [true, true, true],
        );
        let Some(look) = self.actor_node_matrix(assets, id, &name)? else {
            return Ok(CaptureResolution::ResolvedWithoutLookNode);
        };
        let look_origin = [look[0][3], look[1][3], look[2][3]];
        Ok(CaptureResolution::Resolved {
            look_origin,
            target,
            root_yaw,
        })
    }

    /// `NodeOverrides::apply_head_look` before hierarchy evaluation.
    ///
    /// `HeadLookOutput` carries rotations only, so a per-axis position lane the
    /// animation sampled cannot be reached from here; the test
    /// `a_head_look_tick_preserves_every_per_axis_position_lane` checks this bit
    /// for bit.
    pub(super) fn head_look_apply_stage(&mut self) {
        self.head_look_apply_stage_selected(None);
    }
    pub(super) fn head_look_apply_stage_selected(&mut self, only: Option<ActorId>) {
        for actor in self
            .actors
            .iter_mut()
            .filter(|actor| only.is_none_or(|id| id == actor.id))
        {
            actor.overrides.reset();
            actor.overrides.apply_head_look(&actor.head_look_output);
        }
    }

    fn collision_cache_geometry(&self, id: ActorId) -> Option<crate::movement::CollisionCandidate> {
        let actor = self.actors.get(id)?;
        let volume = actor.camera_walk?.volume();
        // The move-collision position, at first setting and in the next run:
        // the row's yaw is the Euler y of the collision's previous posture,
        // not wrapped, and the centre is the move-collision position of the
        // handler's world translation with that yaw.
        let yaw = crate::particles::frame::quaternion_to_euler(actor.floor.previous_posture)[1];
        Some(crate::movement::CollisionCandidate {
            slot: usize::from(id.index),
            yaw,
            centre: crate::movement::move_collision_position(
                super::fall_control::handler_translation(actor),
                volume,
                yaw,
            ),
            volume,
        })
    }

    fn collision_candidate(&self, id: ActorId) -> Option<crate::movement::CollisionCandidate> {
        let actor = self.actors.get(id)?;
        #[cfg(feature = "step2-debug")]
        if self.debug_avoid_enemies() {
            return None;
        }
        // First setting only installs an existing collision class with an
        // attached, visible handler and attribute bit 0. It also skips a
        // clipped-out character whose clone chain is empty, as the run's
        // mask bit 0x20000000 does.
        if !actor.collision_present
            || !actor.render.drawn(actor.data_attached)
            || actor.clip_out_skips_managers()
            || actor.floor.attribute & 1 == 0
        {
            return None;
        }
        self.collision_cache_geometry(id)
    }

    fn collision_candidates(&self) -> Vec<crate::movement::CollisionCandidate> {
        self.actors
            .iter()
            .filter_map(|actor| self.collision_candidate(actor.id))
            .collect()
    }

    pub(super) fn floor_stage(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
    ) -> io::Result<()> {
        let mut frame = CollisionFrame::default();
        self.floor_stage_selected(assets, sync, None, &mut frame)
    }

    pub(super) fn floor_stage_selected(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
        only: Option<ActorId>,
        frame: &mut CollisionFrame,
    ) -> io::Result<()> {
        let battle = self
            .session_seed
            .as_ref()
            .is_some_and(|seed| seed.state.flags.get(220));
        self.floor_stage_selected_mode(assets, sync, only, frame, battle)
    }

    /// Selects the battle floor stage using live configuration flag 220. Standalone
    /// callers above use the saved flag; the manager passes live flags.
    pub(super) fn floor_stage_selected_mode(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
        only: Option<ActorId>,
        frame: &mut CollisionFrame,
        battle: bool,
    ) -> io::Result<()> {
        // The cache is initialized or refreshed before loading the nullable
        // per-character collision row. A present row's collision tail takes
        // 1/sync in EE arithmetic (ee_float below).
        if frame.initialized {
            // Retiring a class clears only its cache pointer. Creation or
            // reattachment does not rerun first setting or admit a new cache
            // row until the next character manager run.
            let owners = &frame.actors;
            frame.candidates.retain(|row| {
                owners.iter().any(|(id, generation)| {
                    usize::from(id.index) == row.slot
                        && self.actors.get(*id).is_some_and(|actor| {
                            actor.collision_present && actor.collision_generation == *generation
                        })
                })
            });
        }
        if !frame.initialized {
            // The field walk's first call runs the hero's door test before
            // first setting. The battle stage has no door test.
            if !battle {
                let event = frame.door_event.unwrap_or_else(|| {
                    self.session_seed
                        .as_ref()
                        .is_some_and(|seed| seed.state.flags.get(0) || seed.state.flags.get(99))
                });
                self.hero_door_hit_run(assets, event)?;
            }
            // The collision manager's first setting.
            for actor in self
                .actors
                .iter_mut()
                .filter(|actor| actor.collision_present)
            {
                actor.floor.touched = false;
            }
            // The height query refreshes attached terrain in battle as well as
            // field, and restoring the map display clears the temporary hidden
            // group bit. Rebind the stored runtime before evaluating the
            // current map state, so hidden cinematic/fall queries cannot pin
            // the battle stage to its last floor position after display
            // restoration. Only attached terrain is refreshed: a map whose
            // slot was deleted has none (bind and capture use one resource).
            let mut bound = false;
            if (self.field_active || battle)
                && let Some(map) = self.map.data_resource().map(|resource| resource.map)
            {
                self.bind_field_landscape(assets)?;
                let rates = self.object_visibility_rates(map);
                let view = crate::background::ObjectVisibilityView {
                    requests: &self.map.visibility,
                    landscape: &self.map.landscape_visibility,
                    objects: &self.map.object_visibility,
                    rates: &rates,
                };
                assets.update_field_landscape(
                    map,
                    self.map.animation.evaluated_frame(),
                    self.map.background_phase()?,
                    &self.map.object_animation.frames,
                    view,
                )?;
                self.capture_field_landscape(assets)?;
                bound = true;
            }
            self.resolve_landscape_enable(assets, &mut frame.enable, bound)?;
            frame.actors = self
                .actors
                .iter()
                .map(|actor| (actor.id, actor.collision_generation))
                .collect();
            frame.candidates = self.collision_candidates();
            frame.previous = None;
            frame.initialized = true;
        } else if let Some(previous) = frame.previous.take() {
            // Only the preceding collision cache is refreshed.
            if let Some(current) = self.collision_cache_geometry(previous)
                && let Some(cached) = frame
                    .candidates
                    .iter_mut()
                    .find(|row| row.slot == current.slot)
            {
                *cached = current;
            }
        }
        if let Some(id) = only
            && !self
                .actors
                .get(id)
                .is_some_and(|actor| actor.collision_present)
        {
            // The first-setting pass still belongs to this manager run;
            // only the absent class's landscape/collider work is skipped.
            return Ok(());
        }
        self.collect_stage_actors(only);
        let ids = std::mem::take(&mut self.stage_ids);
        let map = self.map.data_map();
        #[cfg(feature = "step2-debug")]
        let walk_freely = self.debug_walk_freely();
        let mut battle_lines = if battle
            && self.actors.iter().any(|actor| {
                only.is_none_or(|id| id == actor.id)
                    && actor.collision_present
                    && actor.floor.landscape_follow
                    && actor.floor.attribute & 4 != 0
                    && actor.attachment.is_none()
            }) {
            PreparedFallGround::new(self, assets)?.battle_lines()?
        } else {
            Vec::new()
        };
        let mut query = AssetGround::with_background_query(
            assets,
            map,
            super::fall_ground::GroundBinding::from_world(self),
            self.background_query.clone(),
        );
        #[cfg(feature = "step2-debug")]
        query.set_debug_walk_freely(walk_freely);
        if let Some(fault) = query.admission_fault() {
            let fault = fault.to_string();
            self.note_once_dynamic(
                format!("session.ground.admission:{map:?}"),
                "session.ground.admission",
                format!("map {map:?}: {fault}; floor follows provider landscape"),
                None,
            );
        }

        let landscape_owned = query.landscape();
        let mut outcomes: Vec<(ActorId, crate::movement::Diagnostics)> = Vec::new();

        let mut casts = 0u64;
        let mut hits = 0u64;
        let mut regrounded = 0u64;
        let mut changes = 0u64;

        let mut land_events: Vec<super::PendingScriptStart> = Vec::new();
        for id in &ids {
            let id = *id;
            // Standalone multi-actor callers also retain the prior cache edge.
            if let Some(previous) = frame.previous.take() {
                if let Some(current) = self.collision_cache_geometry(previous)
                    && let Some(cached) = frame
                        .candidates
                        .iter_mut()
                        .find(|row| row.slot == current.slot)
                {
                    *cached = current;
                }
            }
            // Battle choices read each current root and radius directly, in
            // physical slot order; they do not use Field's cached walk centres,
            // vertical overlap, visibility filter, or walk-box dimensions.
            let battle_bodies: Vec<_> = if battle {
                self.actors
                    .iter()
                    .map(|actor| {
                        let character = self.battle.character(actor.id);
                        crate::movement::battle_floor::BattleBody {
                            slot: usize::from(actor.id.index),
                            // The average normal and touch check use zero
                            // when the peer's independent model is null.
                            position: if actor.data_attached {
                                actor.local_position().as_array()
                            } else {
                                [0.0; 3]
                            },
                            radius: actor.animation.collision_fields.move_collision_radius(),
                            // The minimum requires the RTA handler,
                            // independently of model attachment.
                            eligible: actor.animation.collision_fields.layout().handler_present
                                && actor.collision_present
                                && actor.attachment.is_none()
                                && actor.floor.attribute & 1 != 0,
                            team: character.map(|character| character.team),
                            teammate_collision_disabled: character
                                .is_some_and(|character| character.teammate_collision_disabled),
                        }
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let rushing = self
                .battle
                .character(id)
                .is_some_and(|character| character.rushing);
            // The character's collision attribute bits 12..15 open the kind-0
            // groups 0x5A..0x5D its casts see; the selection stays until the
            // next writer.
            let selection = self
                .actors
                .get(id)
                .filter(|actor| actor.collision_present && actor.floor.landscape_follow)
                .map(|actor| (actor.floor.attribute >> 12) & 0xf);
            if let Some(mask) = selection
                && self.select_landscape_enable(query.assets_mut(), &mut frame.enable, mask)?
                && battle
                && !battle_lines.is_empty()
            {
                let mut ground = PreparedFallGround::new(self, query.assets_mut())?;
                battle_lines = ground.battle_lines()?;
            }
            let Some(actor) = self.actors.get_mut(id) else {
                continue;
            };
            if actor.fall.is_some() && !actor.collision_present {
                continue;
            }
            // 1/sync is computed once (div.s) before the collision tail;
            // a zero or denormal sync gives the EE's signed 0x7FFFFFFF.
            let native_reciprocal = actor
                .collision_present
                .then(|| ee_float::div(1f32.to_bits(), sync.to_bits()));
            let input = FloorInput {
                sync_count: sync,

                world_position: actor.placement.position.as_array(),

                // The battle stage transforms the local differ before adding
                // it to the world root, independently of field state, through
                // the handler's world matrix, body slope included.
                differ: if self.field_active || battle {
                    actor
                        .animation
                        .world_root_delta_in_frame(&actor.world_matrix())
                } else {
                    actor.animation.root_delta
                },
                // The Euler yaw of the handler's rotation (character_run_field
                // wraps it by fmodf for the moving check and the settle; the
                // standing check reads the collision's previous posture).
                yaw: crate::particles::frame::quaternion_to_euler(
                    super::fall_control::handler_rotation(actor),
                )[1],
            };
            let collision = crate::movement::CharacterCollision {
                slot: usize::from(id.index),
                yaw: input.yaw,
                volume: actor
                    .camera_walk
                    .map(crate::character_display::CharacterWalk::volume),
                candidates: &frame.candidates,

                resolve: actor.floor.attribute & 0x100 != 0,
                enrolled: frame
                    .candidates
                    .iter()
                    .any(|row| row.slot == usize::from(id.index)),
            };
            let follow = actor.floor.landscape_follow;
            let outcome = if battle {
                let body = battle_bodies
                    .iter()
                    .find(|body| body.slot == usize::from(id.index))
                    .copied()
                    .ok_or_else(|| {
                        io::Error::other("Battle2 current collision body disappeared")
                    })?;
                crate::movement::battle_floor::character_run_battle(
                    &mut actor.floor,
                    &input,
                    body,
                    &battle_bodies,
                    actor.attachment.is_some(),
                    rushing,
                    &battle_lines,
                    &mut query,
                )
            } else {
                character_run_field(&mut actor.floor, &input, &collision, &mut query)
            };
            if let Some(state) = query.background_query() {
                self.background_query.clone_from(state);
            }
            let outcome = outcome?;
            if !battle
                && outcome.hit
                && let Some(payload) = query.background_query().and_then(|state| state.payload)
            {
                actor.floor.battle.payload = payload.words_1430_145f;
            }
            let contacted = outcome.character_contacts;
            let player = actor.number == u32::from(self.policy.current_character);
            let moved = outcome.differ[1].to_bits() != input.differ[1].to_bits();
            // Re-grounded: the follow is armed, a landscape exists and the cast
            // answered, so this actor's Y **is** the surface's this run: a
            // following character is re-grounded every frame. Whether the Y
            // lane also *moved* is a separate fact: once
            // the actor sits on the surface the differ is zero and it is still
            // grounded.
            let grounded = follow
                && landscape_owned
                && outcome.hit
                && (!battle
                    || outcome.world_position[1].to_bits() == actor.floor.last_height.to_bits());
            actor.floor_hit = outcome.hit;
            actor.floor_regrounded = grounded;
            casts = casts.saturating_add(1);
            hits = hits.saturating_add(u64::from(outcome.hit));
            regrounded = regrounded.saturating_add(u64::from(grounded));
            changes = changes.saturating_add(u64::from(grounded && moved));
            actor.animation.root_delta = outcome.differ;

            // Publish the completed collision velocity and the live handler
            // quaternion; the option reads these next run.
            if let Some(reciprocal) = native_reciprocal {
                // Three mul.s lanes, stored as the EE leaves them (clamped,
                // never Inf or NaN).
                let lane = |value: f32| f32::from_bits(ee_float::mul(value.to_bits(), reciprocal));
                actor.floor.previous_velocity = [
                    lane(outcome.differ[0]),
                    lane(outcome.differ[1]),
                    lane(outcome.differ[2]),
                    0.0,
                ];
                actor.floor.previous_posture = super::fall_control::handler_rotation(actor);
            }

            // The battle stage sets the character differ from the world
            // position. Preserve that world correction through the reflect even when the
            // field application is inactive; a second yaw rotation feeds the
            // saved landscape recovery point back away from its anchor.
            if self.field_active || battle {
                actor.animation.root_delta_world_space = true;
            }

            let character = actor.number as u16;
            let variant = actor.packed as u16;
            for start in check_land_event(actor.floor.attribute, outcome.land_event)
                .into_iter()
                .flatten()
            {
                land_events.push(super::PendingScriptStart {
                    mode: LAND_EVENT_SCRIPT_MODE,
                    script: start,
                    character,
                    variant,
                });
            }
            if outcomes.len() < ACTOR_SLOTS {
                outcomes.push((id, outcome.diagnostics));
            }
            frame.previous = frame
                .candidates
                .iter()
                .any(|row| row.slot == usize::from(id.index))
                .then_some(id);
            // Set the other actor when this is the hero, or this actor when
            // the hit character is the hero.
            for slot in contacted.into_iter().flatten().filter(|_| !battle) {
                if let Some(other) = self.actors.id_at_index(slot) {
                    if player {
                        if let Some(actor) = self.actors.get_mut(other) {
                            actor.floor.touched = true;
                        }
                    } else if self.actors.get(other).is_some_and(|actor| {
                        actor.number == u32::from(self.policy.current_character)
                    }) {
                        if let Some(actor) = self.actors.get_mut(id) {
                            actor.floor.touched = true;
                        }
                    }
                }
            }
        }
        for start in land_events {
            self.pending_script_starts.push(start);
        }
        let landscape = query.landscape();
        let height_misses = query.height_misses;
        self.stage_ids = ids;
        self.subsystems.ground_casts = self.subsystems.ground_casts.saturating_add(casts);
        self.subsystems.ground_hits = self.subsystems.ground_hits.saturating_add(hits);
        self.subsystems.ground_regroundings = self
            .subsystems
            .ground_regroundings
            .saturating_add(regrounded);
        self.subsystems.ground_height_changes = self
            .subsystems
            .ground_height_changes
            .saturating_add(changes);
        for (id, diagnostics) in outcomes {
            let _ = id;
            for diagnostic in diagnostics.iter() {
                self.note_movement(diagnostic, 0x2f);
            }
        }
        if !landscape {
            self.note_once(
                "session.movement.no_landscape",
                "the displayed zone carries no landscape for this session: the cross-vector query returns its target unchanged and the floor follow re-grounds nobody. This is the engine's own behaviour in that state; supplying EventAssets::ground_height and ground_cross_line over the map's RLF2 closes it"
                    .to_owned(),
                Some(0x2f),
            );
        } else if height_misses != 0 {
            self.note_once(
                "session.movement.ground_miss",
                format!(
                    "{height_misses} get height queries found no triangle under the point this Run; the character keeps its own y and the cast reports blocked"
                ),
                Some(0x2f),
            );
        }
        Ok(())
    }

    #[must_use]
    pub fn root_delta(&self, id: ActorId) -> Option<Vector3> {
        self.actors.get(id).map(|actor| {
            Vector3::new(
                actor.animation.root_delta[0],
                actor.animation.root_delta[1],
                actor.animation.root_delta[2],
            )
        })
    }
}

// ---------------------------------------------------------------------------
// Dynamics and particles
// ---------------------------------------------------------------------------

/// Bit i set: manager i's owning object has `flags & 0x59`. A manager with no
/// owner, or whose owner's bits cannot be read, runs.
pub(super) fn hidden_manager_mask(
    owners: &[Option<u32>],
    mut flags: impl FnMut(u32) -> io::Result<u16>,
) -> u64 {
    let mut mask = 0u64;
    for (index, owner) in owners.iter().enumerate().take(64) {
        let Some(node) = *owner else {
            continue;
        };
        if flags(node).is_ok_and(|bits| bits & 0x59 != 0) {
            mask |= 1u64 << index;
        }
    }
    mask
}

impl World {
    pub(super) fn dynamics_stage(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
    ) -> io::Result<()> {
        self.collect_slot_order();
        let mut ids = std::mem::take(&mut self.stage_ids);
        let tick = self.tick();
        let mut unresolved = 0usize;
        let mut refused: Vec<(ActorId, crate::dynamics::Diagnostic)> = Vec::new();
        // The force emitters in list order: the map's world winds and every
        // model's circle/omni winds.
        let emitters = self.force_emitter_list(assets)?;
        if !emitters.is_empty() {
            self.object_registration.order_receivers(&mut ids);
        }
        // The background's landscape answers landscape-constrained joints.
        let landscape_map = self.map.data_map();
        let mut landscape_fault: Option<io::Error> = None;
        // The world lists, built only while some manager reads them; a rig
        // created this Run copies the default switch.
        let mut world_collisions = Vec::new();
        let mut world_constraints = Vec::new();
        let reads_world_lists = self.actors.iter().any(|actor| {
            actor
                .dynamics
                .as_ref()
                .is_some_and(|rig| rig.rig.uses_world_lists())
        });
        if crate::dynamics::DEFAULT_ENABLE_WORLD || reads_world_lists {
            self.dynamics_world_inputs(assets, &mut world_collisions, &mut world_constraints);
        }
        let world_lists = crate::dynamics::WorldInputs {
            collisions: &world_collisions,
            constraints: &world_constraints,
        };
        for id in &ids {
            let id = *id;
            if !self
                .object_registration
                .admitted(self.object_registration.actor_task(id))
            {
                continue;
            }
            // One ask per actor. `EventAssets::dynamics_rig` reads the entity
            // package's FSS tree and its `NDNC` nodes; a package that carries
            // neither answers nothing, which is a fact about the package.
            let ask = self
                .actors
                .get(id)
                .is_some_and(|actor| !actor.dynamics_asked && actor.data_attached);
            if ask {
                let model = self
                    .actors
                    .get(id)
                    .map(|actor| (actor.file.map(|file| file.disk), actor.modelling_selector));
                let answer = match model {
                    Some((Some(disk), selector)) => assets.dynamics_rig_for(id, disk, selector)?,
                    _ => None,
                };
                if let Some(actor) = self.actors.get_mut(id) {
                    actor.dynamics_asked = true;
                    match answer {
                        Some(rig) => actor.dynamics = Some(Box::new(rig)),
                        None => unresolved += 1,
                    }
                }
            }
            // A manager whose header names an owning object reads that
            // object's draw bits.
            let owned = self
                .actors
                .get(id)
                .and_then(|actor| actor.dynamics.as_ref())
                .is_some_and(|rig| rig.rig.manager_owners().any(|owner| owner.is_some()));
            let hidden_managers = if owned {
                let owners: Vec<Option<u32>> = self
                    .actors
                    .get(id)
                    .and_then(|actor| actor.dynamics.as_ref())
                    .map(|rig| rig.rig.manager_owners().collect())
                    .unwrap_or_default();
                hidden_manager_mask(&owners, |node| {
                    self.character_object_flags(assets, id, node as usize)
                })
            } else {
                0
            };
            let Some(actor) = self.actors.get_mut(id) else {
                continue;
            };
            // The rig hangs under the handler, whose world matrix carries the
            // slope.
            let root = actor.world_matrix();
            let Actor {
                dynamics,
                animation,
                auto_rate,
                overrides,
                dynamics_overrides,
                dynamics_applied,
                dynamics_blend_serial,
                dynamics_blend_frames,
                ..
            } = actor;
            let Some(rig) = dynamics.as_mut() else {
                continue;
            };
            rig.bind(&animation.pose, animation.clip);

            rig.apply_blend_controls(&animation.pose);
            rig.apply_friction_controls(&animation.pose);

            let locked = rig.locked_root_for_track(animation.root_track());
            {
                let skeleton = rig.rig.skeleton_mut();
                skeleton.begin_input(root);
                for (track, node) in rig.track_nodes.iter().enumerate() {
                    let Some(node) = *node else {
                        continue;
                    };
                    let Some(row) = animation.pose.row(track) else {
                        continue;
                    };
                    if animation.is_motion_proxy_track(track) {
                        continue;
                    }
                    let node = node as usize;
                    if let Some(position) = row.position {
                        skeleton.input_position(node, position, locked);
                    }
                    for (axis, lane) in row.position_axis.iter().enumerate() {
                        if let Some(value) = *lane {
                            skeleton.input_position_axis(node, axis, value, locked);
                        }
                    }
                    if let Some(rotation) = row.rotation {
                        skeleton.input_rotation(node, rotation);
                    }
                    if let Some(scale) = row.scale {
                        skeleton.input_scale(node, scale);
                    }
                }

                for row in auto_rate.node_scales() {
                    let value = animation.node_scale(row.node).unwrap_or(row.value);
                    skeleton.input_scale(row.node as usize, value);
                }
                skeleton.commit_input();

                if crate::dynamics::pre_fold_override_rule_enabled() {
                    for (node, rotation) in &overrides.rotation {
                        skeleton.set_rotation(*node as usize, *rotation);
                    }
                }
            }
            let prior = self.particles.random().counts();
            let produced = rig
                .rig
                .advance_with_world_lists(
                    crate::dynamics::Tick {
                        tick,
                        sync,
                        root,
                        command_serial: *dynamics_blend_serial,
                        strong_frames: *dynamics_blend_frames,
                        hidden_managers,
                    },
                    &emitters,
                    self.particles.random_mut(),
                    &mut |point: [f32; 3]| {
                        crate::dynamics::background_landscape(point, |probe| {
                            // A landscape not ready yet, or one that cannot
                            // answer, is no ground.
                            match assets.ground_effect_height(landscape_map, probe, 0.0) {
                                Ok(height) => height,
                                Err(error) => {
                                    if error.kind() != io::ErrorKind::WouldBlock
                                        && landscape_fault.is_none()
                                    {
                                        landscape_fault = Some(error);
                                    }
                                    None
                                }
                            }
                        })
                    },
                    world_lists,
                )
                .len();
            self.particles
                .random_mut()
                .record_draws(5, usize::from(id.index), prior);
            *dynamics_overrides = produced;
            let mut applied = 0usize;
            for index in 0..produced {
                let Some(output) = rig.rig.outputs().get(index).copied() else {
                    continue;
                };

                animation.applied.apply_dynamics_node(
                    output.node,
                    output.position,
                    output.rotation,
                );
                let Some(track) = rig
                    .track_nodes
                    .iter()
                    .position(|node| *node == Some(output.node))
                else {
                    continue;
                };
                let Some(row) = animation.pose.row_mut(track) else {
                    continue;
                };
                row.position = Some(output.position);
                row.rotation = Some(output.rotation);
                applied += 1;
            }
            *dynamics_applied = applied;
            for diagnostic in rig.rig.diagnostics() {
                if refused.len() < ACTOR_SLOTS {
                    refused.push((id, *diagnostic));
                }
            }
            self.subsystems.dynamics_ticks = self.subsystems.dynamics_ticks.saturating_add(1);
            self.subsystems.dynamics_joints = self
                .subsystems
                .dynamics_joints
                .saturating_add(produced as u64);
            self.subsystems.dynamics_pose_writes = self
                .subsystems
                .dynamics_pose_writes
                .saturating_add(applied as u64);
            self.subsystems.dynamics_pose_misses = self
                .subsystems
                .dynamics_pose_misses
                .saturating_add(produced.saturating_sub(applied) as u64);
        }
        if let Some(error) = landscape_fault {
            self.note_once(
                "session.dynamics.landscape",
                format!(
                    "a landscape-constrained joint's height query failed ({error}); \
                     that joint found no ground"
                ),
                Some(0x23),
            );
        }
        self.stage_ids = ids;
        self.subsystems.dynamics_rigs = self
            .actors
            .iter()
            .filter(|actor| actor.dynamics.is_some())
            .count() as u64;
        if unresolved != 0 {
            self.subsystems.dynamics_rigs_unresolved = self
                .subsystems
                .dynamics_rigs_unresolved
                .saturating_add(unresolved as u64);
            self.note_once(
                "session.dynamics.rig_unresolved",
                format!(
                    "{unresolved} actor package(s) resolved no connect dynamics manager: create tree builds one per FSS node whose type byte is 0x17 and binds its NDNC tables, and these packages carry no such node. Their nodes keep whatever the animation produced"
                ),
                Some(0x23),
            );
        }
        for (id, diagnostic) in refused {
            self.note_once_dynamic(
                format!("session.dynamics.diagnostic:{diagnostic:?}"),
                "session.dynamics.diagnostic",
                format!(
                    "the connect-dynamics rig on actor slot {} reports {diagnostic:?}; \
                     it is reported rather than substituted, and an affected manager keeps \
                     its animation",
                    id.index
                ),
                Some(0x23),
            );
        }
        Ok(())
    }

    /// The maps whose trees the background slots hold: the displayed map while
    /// a slot still holds it, then each other staged slot's map, each once.
    /// Deleting a slot's data deletes its tree; the picture may still name the
    /// deleted map until the next swap, but no slot holds its tree.
    pub(super) fn held_map_trees(&self) -> (Option<u32>, Vec<u32>) {
        let displayed = self.map.displayed.filter(|map| {
            self.map.slots.slots().iter().any(|slot| {
                slot.status != 0 && slot.resource.is_some_and(|resource| resource.map == *map)
            })
        });
        (displayed, self.staged_map_trees(displayed))
    }

    fn staged_map_trees(&self, primary: Option<u32>) -> Vec<u32> {
        let mut staged: Vec<u32> = Vec::new();
        for slot in self.map.slots.slots().iter().skip(1) {
            if slot.status & 0x40 == 0 {
                continue;
            }
            if let Some(resource) = slot.resource
                && Some(resource.map) != primary
                && !staged.contains(&resource.map)
            {
                staged.push(resource.map);
            }
        }
        staged
    }

    /// The slot resources whose trees [`Self::held_map_trees`] names, in its
    /// order.
    pub(super) fn held_map_resources(&self) -> Vec<super::MapResource> {
        let (displayed, staged) = self.held_map_trees();
        displayed
            .into_iter()
            .chain(staged)
            .filter_map(|map| self.held_map_resource(map))
            .collect()
    }

    /// The resource holding `map`'s tree by [`Self::held_map_trees`]' rule:
    /// the displayed map's first slot holding it, else the first staged slot
    /// 1..3 holding it.
    pub(super) fn held_map_resource(&self, map: u32) -> Option<super::MapResource> {
        let slots = self.map.slots.slots();
        let holding = |slot: &crate::background::BackgroundSlot<super::MapResource>| {
            slot.resource.filter(|resource| resource.map == map)
        };
        if self.map.displayed == Some(map)
            && let Some(resource) = slots
                .iter()
                .filter(|slot| slot.status != 0)
                .find_map(holding)
        {
            return Some(resource);
        }
        slots
            .iter()
            .skip(1)
            .filter(|slot| slot.status & 0x40 != 0)
            .find_map(holding)
    }

    /// Slot 0 starts its emitters at attachment, before the packing file
    /// finishes loading. Secondary slots carry the no-render bit.
    pub(super) fn map_particles_stage(&mut self, assets: &mut dyn EventAssets) -> io::Result<()> {
        let trees = self.map.slots.slots().each_ref().map(|slot| {
            let resource = slot.resource.filter(|_| slot.status & 0x40 != 0)?;
            Some((
                resource.map,
                (resource.serial, self.object_registration.map(resource)),
            ))
        });
        let primary = trees[0];
        let held = |map, key| trees.contains(&Some((map, key)));
        let mut index = 0;
        while index < self.staged_particle_owners.len() {
            let (map, owner) = &self.staged_particle_owners[index];
            if held(*map, owner.tree_key) {
                index += 1;
            } else {
                let (_, owner) = self.staged_particle_owners.remove(index);
                self.retire_map_tree_emitters(&owner.emitters)?;
            }
        }
        let observed = self.particle_observed_map.zip(self.particle_observed_tree);
        if primary != observed || (primary.is_none() && self.map_particle_owner.is_some()) {
            if let Some(owner) = self.map_particle_owner.take() {
                if held(owner.pack.map, owner.tree_key) {
                    self.staged_particle_owners.push((owner.pack.map, owner));
                } else {
                    self.retire_map_tree_emitters(&owner.emitters)?;
                }
            }
            if let Some((map, key)) = primary {
                if let Some(index) = self
                    .staged_particle_owners
                    .iter()
                    .position(|(id, owner)| *id == map && owner.tree_key == key)
                {
                    self.map_particle_owner = Some(self.staged_particle_owners.remove(index).1);
                } else {
                    self.map_particle_owner = self.create_map_particle_owner(assets, map, key)?;
                }
            }
            self.particle_observed_map = primary.map(|p| p.0);
            self.particle_observed_tree = primary.map(|p| p.1);
        }
        for &(map, key) in trees[1..].iter().flatten() {
            if Some((map, key)) != primary
                && !self
                    .staged_particle_owners
                    .iter()
                    .any(|(id, owner)| *id == map && owner.tree_key == key)
                && let Some(owner) = self.create_map_particle_owner(assets, map, key)?
            {
                self.staged_particle_owners.push((map, owner));
            }
        }
        Ok(())
    }

    /// `map_particle_pack`, except that a tree refused for a known renderer
    /// with no runtime owner is noted and skipped whole so the session
    /// continues.
    fn resolve_map_particle_pack(
        &mut self,
        assets: &mut dyn EventAssets,
        map: Option<u32>,
    ) -> io::Result<Option<std::sync::Arc<super::MapParticlePack>>> {
        match map.map(|map| assets.map_particle_pack(map)).transpose() {
            Ok(pack) => Ok(pack.flatten()),
            Err(error) => {
                if error
                    .get_ref()
                    .and_then(|error| error.downcast_ref::<super::MapParticleRefusal>())
                    .is_none()
                {
                    return Err(error);
                }
                self.note_once_dynamic(
                    format!("session.particles.unsupported_tree:{map:?}"),
                    "session.particles.unsupported_tree",
                    format!("map {map:?}: {error}; continuing session with this entire tree refused. No substitute renderer or partial tree is installed; source and malformed-data errors always propagate"),
                    None,
                );
                Ok(None)
            }
        }
    }

    fn create_map_particle_owner(
        &mut self,
        assets: &mut dyn EventAssets,
        map: u32,
        tree_key: (u64, u64),
    ) -> io::Result<Option<super::MapParticleOwner>> {
        let Some(pack) = self.resolve_map_particle_pack(assets, Some(map))? else {
            return Ok(None);
        };
        let mut particles = self.particles.clone();
        if !self.policy.particle_authored_map_frames {
            return Ok(None);
        }
        if particles.emitters.len().saturating_add(pack.tree.len()) > self.limits.particle_emitters
        {
            return Err(io::Error::other(
                "map particle tree exceeds WorldLimits::particle_emitters",
            ));
        }
        let pool_slots = particles
            .engines
            .iter()
            .map(|engine| engine.pool.capacity())
            .sum::<usize>()
            .saturating_add(
                pack.tree
                    .iter()
                    .filter(|entry| !entry.parameters.together)
                    .map(|entry| entry.parameters.pool_size.max(1) as usize)
                    .sum::<usize>(),
            );
        if pool_slots > self.limits.particle_sprites {
            return Err(io::Error::other(
                "particle creation exceeds WorldLimits::particle_sprites pool budget; no truncation performed",
            ));
        }
        let emitters = particles.add_tree(&pack.tree)?;
        self.subsystems.particle_emitters = self
            .subsystems
            .particle_emitters
            .saturating_add(emitters.len() as u64);
        for note in &pack.diagnostics {
            self.note_once_dynamic(
                format!("session.particles.map:{}:{note}", pack.map),
                "session.particles.map",
                note.clone(),
                None,
            );
        }
        let hidden = vec![false; pack.tree.len()];
        self.particles = particles;
        Ok(Some(super::MapParticleOwner {
            tree_key,
            pack,
            emitters,
            locals: Vec::new(),
            euler: [0.0; 3],
            hidden,
        }))
    }

    /// Remove one tree's emitters and renumber every other owner's indices.
    fn retire_map_tree_emitters(&mut self, emitters: &[usize]) -> io::Result<()> {
        let mut particles = self.particles.clone();
        let mapping = particles.remove_tree(emitters)?;
        let remap = |index: usize| -> io::Result<usize> {
            mapping
                .get(index)
                .copied()
                .flatten()
                .ok_or_else(|| io::Error::other("map particle teardown lost an emitter owner"))
        };
        let mut actor_owners = self.particle_owners.clone();
        for owner in &mut actor_owners {
            owner.emitter = remap(owner.emitter)?;
        }
        let mut actor_trees = self.actor_particle_owners.clone();
        for tree in &mut actor_trees {
            for emitter in &mut tree.emitters {
                *emitter = remap(*emitter)?;
            }
        }
        let mut map_owner = self.map_particle_owner.clone();
        if let Some(owner) = &mut map_owner {
            for emitter in &mut owner.emitters {
                *emitter = remap(*emitter)?;
            }
        }
        let mut staged = self.staged_particle_owners.clone();
        for (_, owner) in &mut staged {
            for emitter in &mut owner.emitters {
                *emitter = remap(*emitter)?;
            }
        }
        self.particles = particles;
        self.particle_owners = actor_owners;
        self.actor_particle_owners = actor_trees;
        self.map_particle_owner = map_owner;
        self.staged_particle_owners = staged;
        Ok(())
    }

    pub(super) fn particles_with_ground(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
        random: Option<&mut crate::rng::EngineRandom>,
    ) -> io::Result<()> {
        let Some(random) = random else {
            self.particles_stage(sync, None);
            return Ok(());
        };
        self.actor_particle_frames();
        let map = self.map.data_map();
        let mut failure = None;
        self.particles
            .tick_with_ground(
                crate::timing::seconds(sync),
                sync,
                random,
                &mut |point| match assets.ground_effect_height(map, point, 0.) {
                    Ok(value) => value,
                    Err(error) => {
                        if error.kind() != io::ErrorKind::WouldBlock && failure.is_none() {
                            failure = Some(error);
                        }
                        None
                    }
                },
            );
        self.collect_particle_events();
        failure.map_or(Ok(()), Err)
    }

    pub(super) fn particles_stage(
        &mut self,
        sync: f32,
        random: Option<&mut crate::rng::EngineRandom>,
    ) {
        self.actor_particle_frames();
        self.particles.tick_frames(sync, random);
        self.collect_particle_events();
    }

    pub(crate) fn held_dynamics_tasks(&mut self, sync: f32) {
        for actor in self.actors.iter_mut() {
            if let Some(binding) = actor.dynamics.as_mut()
                && self
                    .object_registration
                    .admitted(self.object_registration.actor_task(actor.id))
            {
                binding.rig.held_update(
                    sync,
                    actor.dynamics_blend_serial,
                    actor.dynamics_blend_frames,
                );
            }
        }
    }

    /// The scene clears elapsed seconds but leaves the task clock running.
    /// Emitter motion sampling and conditional rate draws precede integration.
    pub(crate) fn held_particle_tasks(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
        random: &mut crate::rng::EngineRandom,
    ) {
        self.sync_character_engine_flags(assets);
        self.actor_particle_frames();
        self.particles.tick_timed(0., sync, random);
        self.collect_particle_events();
    }

    fn collect_particle_events(&mut self) {
        for hit in self.particles.impacts.drain(..) {
            let target = if self
                .map_particle_owner
                .as_ref()
                .is_some_and(|o| o.emitters.contains(&hit.emitter))
            {
                let display = &mut self.map.object_display;
                display
                    .pack
                    .as_ref()
                    .map(|p| (&p.waves.owners, &mut display.waves))
            } else {
                self.actor_particle_owners
                    .iter()
                    .find(|o| o.emitters.contains(&hit.emitter))
                    .and_then(|o| self.actors.get_mut(o.actor))
                    .and_then(|actor| actor.waves.as_mut())
                    .map(|w| (&w.layout.owners, &mut w.states))
            };
            if let Some((owners, states)) = target
                && let Some((owner, state)) = owners
                    .iter()
                    .zip(states)
                    .find(|(owner, _)| owner.mesh == hit.mesh)
            {
                state.impact(owner, hit.point, hit.force);
            }
        }
        let (births, deaths, drops, draws) = {
            let report = self.particles.report();
            let mut births = 0u64;
            let mut deaths = 0u64;
            let mut drops = 0u64;
            for event in &report.events {
                match event {
                    crate::particles::ParticleEvent::Born { .. } => births += 1,
                    crate::particles::ParticleEvent::Died { .. } => deaths += 1,
                    crate::particles::ParticleEvent::Dropped { .. } => drops += 1,
                }
            }
            (births, deaths, drops, report.draws)
        };
        self.subsystems.particle_births = self.subsystems.particle_births.saturating_add(births);
        self.subsystems.particle_deaths = self.subsystems.particle_deaths.saturating_add(deaths);
        self.subsystems.particle_drops = self.subsystems.particle_drops.saturating_add(drops);
        self.subsystems.particle_fast_draws = self
            .subsystems
            .particle_fast_draws
            .saturating_add(draws.fast as u64);
        self.subsystems.particle_knuth_draws = self
            .subsystems
            .particle_knuth_draws
            .saturating_add(draws.knuth as u64);
        let diagnostics = self.particles.take_diagnostics();
        for diagnostic in diagnostics {
            if matches!(
                diagnostic,
                crate::particles::Diagnostic::InvalidAngleRadius
                    | crate::particles::Diagnostic::LaunchNormalUnported
                    | crate::particles::Diagnostic::PositionBasedColourUnported
            ) {
                self.refuse_accuracy("PA02", format!("particle birth used {diagnostic:?}"));
            }
            self.note_once_dynamic(
                format!("session.particles.diagnostic:{diagnostic:?}"),
                "session.particles.diagnostic",
                format!(
                    "the particle world reports {diagnostic:?}; it is reported rather than \
                     given a default, and the affected spawn or mode is not reproduced"
                ),
                Some(0x38),
            );
        }
        if let Some((finding, form)) = self.active_particle_gap() {
            self.refuse_accuracy(finding, form);
        }
    }

    // A dormant tree does not activate its draw or life consumer.
    // Callback life with no installed callback is a valid no-op.
    pub(super) fn active_particle_gap(&self) -> Option<(&'static str, String)> {
        let gap_in_pack = |pack: &super::MapParticlePack,
                           emitters: &[usize],
                           actor: Option<ActorId>| {
            pack.tree
                .iter()
                .zip(emitters)
                .enumerate()
                .find_map(|(slot, (node, &emitter))| {
                    let entry = self.particles.emitters.get(emitter)?;
                    let engine = self.particles.engines.get(entry.engine)?;

                    let camera_owned = node.camera_frame_flags & 4 == 0 && (actor.is_none() && pack.camera_hierarchy.is_some() || actor.is_some_and(|id| {
                        self.actors.get(id).is_some_and(|actor| {
                            u32::try_from(node.node_index).ok().is_some_and(|node| actor.billboards.owns_particle_node(node))
                        })
                    }));
                    if entry.alive && node.camera_frame_flags & 0x384 != 0 && !camera_owned {
                        return Some((
                            "PA04",
                            format!(
                                "{} node {} camera-frame flags {:#05x} reach unowned frame writers",
                                pack.source_address, node.node_index, node.camera_frame_flags
                            ),
                        ));
                    }
                    if matches!(node.parameters.renderer, 1 | 5)
                        && !node.parameters.together
                        && !pack.materials.get(slot).is_some_and(Option::is_some)
                        && engine.draw_flags & 0x41 == 0
                        && engine.pool.live_slots().next().is_some()
                    {
                        return Some((
                            "PA01",
                            format!(
                                "{} node {} renderer {} has live visible particles but no draw consumer",
                                pack.source_address, node.node_index, node.parameters.renderer
                            ),
                        ));
                    }
                    None
                })
        };
        if let Some(owner) = &self.map_particle_owner
            && let Some(gap) = gap_in_pack(&owner.pack, &owner.emitters, None)
        {
            return Some(gap);
        }
        for owner in &self.actor_particle_owners {
            if let Some(pack) = &owner.pack
                && let Some(gap) = gap_in_pack(pack, &owner.emitters, Some(owner.actor))
            {
                return Some(gap);
            }
        }
        None
    }

    pub(super) fn particle_control(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        name: Option<[u8; crate::animation_driver::TRACK_NAME_BYTES]>,
        id: u16,
        position: Option<crate::placement::Vector3>,
        random: Option<&mut crate::rng::EngineRandom>,
    ) -> io::Result<bool> {
        let _ = assets;
        self.particle_emit_request(actor, name, id, position, random)
    }

    /// An effect-family request (`0x60`-`0x6F`) that reached no emitter.
    ///
    /// No opcode there is established as reaching an emitter, so nothing here
    /// creates one on an effect opcode; the counter says how many arrived.
    pub(super) fn note_effect_unrouted(&mut self, opcode: u8) {
        self.subsystems.particle_requests = self.subsystems.particle_requests.saturating_add(1);
        self.subsystems.particle_requests_unrouted =
            self.subsystems.particle_requests_unrouted.saturating_add(1);
        self.note_once_dynamic(
            format!("session.particles.effect_unrouted:{opcode:#04x}"),
            "session.particles.effect_unrouted",
            format!(
                "effect opcode {opcode:#04x} is decoded and counted; no opcode of the 0x60-0x6F family is established as reaching a particle emitter, so it creates none"
            ),
            None,
        );
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/stages/tests.rs"]
mod tests;
