use crate::{
    actors::{ActorId, FaceState},
    animation_driver::ANIM_KIND_SHIFT,
    commands::{
        DecodedCommand,
        request::{ActorCommand, EngineRequest, RequestOrigin},
    },
    face::FacePresentation,
    head_look::{HeadLookCommand, HeadLookRequest, LookTarget},
    placement::{Placement, Posture, Vector3},
    session::{
        ActorPosePresentation, HeadLookPresentation, LookChain, PosePage, PublishedDynamicsMatrix,
        PublishedTrack,
    },
    world::{EventAssets, PlaybackPolicy, World},
};
use lycoris_core::GameBuild;
use std::io;

pub const RUN_SYNC: f32 = 1.0;

pub const DEFAULT_ANIMATION_SLOT: u8 = 0;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

// ---------------------------------------------------------------------------
// Command construction
// ---------------------------------------------------------------------------

fn command(opcode: u8, argument: u8, operands: Vec<u32>) -> DecodedCommand {
    let operand_count = u8::try_from(operands.len()).unwrap_or(u8::MAX);
    let header = u32::from(opcode) | (u32::from(operand_count) << 8) | (u32::from(argument) << 16);
    DecodedCommand {
        offset: 0,
        header,
        opcode,
        argument,
        operand_count,
        keep_going: false,
        operands,
    }
}

fn selector_word(entity: u32, variant: u8) -> u32 {
    (entity & 0xFFFF) | (u32::from(variant) << 16)
}

// ---------------------------------------------------------------------------
// The published frame
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct ActorFrame {
    pub actor: ActorId,
    pub tick: u64,
    pub placement: Placement,
    /// `None` when the animation stage sampled nothing this Run — no clip is
    /// running, or the provider resolved none. That absence is the honest
    /// publication of "this session posed nothing", exactly as it is for a
    /// cutscene actor, and a consumer keeps the package's authored channels.
    pub pose: Option<ActorPosePresentation>,
    pub head_look: HeadLookPresentation,
    pub eye_uv: Option<crate::head_look::eye::EyeUvOutput>,

    pub face: Option<FacePresentation>,

    pub counter: f32,

    pub end_frame: Option<f32>,

    pub sub_clip: Option<crate::animation_driver::ClipAddress>,
    pub sub_frame: f32,
    pub sub_overlay: crate::animation_driver::Overlay,

    pub dynamics_managers: usize,
    pub dynamics_joints: usize,
    pub dynamics_overrides: usize,
    pub dynamics_applied: usize,
}

// ---------------------------------------------------------------------------
// The session
// ---------------------------------------------------------------------------

/// A complete one-actor Run boundary, including the session's publication clock.
/// The asset provider remains attached and uses its ordinary cache after restore.
pub struct ActorSessionCheckpoint {
    world: crate::checkpoint::WorldState,
    tick: u64,
    actor: Option<ActorId>,
    entity: u32,
    variant: u8,
    dynamics_enabled: bool,
}

/// A [`World`] holding exactly one character, driven one Run at a time.
pub struct ActorSession {
    world: World,
    assets: Box<dyn EventAssets>,
    actor: Option<ActorId>,
    entity: u32,
    variant: u8,
    tick: u64,
    dynamics_enabled: bool,
    /// The page encoder's reusable buffer, so a warm Run allocates nothing for
    /// the pose digest — the same rule [`crate::session::PublicationCache`]
    /// follows.
    scratch: Vec<PublishedTrack>,
}

impl ActorSession {
    /// A world with no map, no script and no actor yet.
    #[must_use]
    pub fn new(build: GameBuild, assets: Box<dyn EventAssets>) -> Self {
        Self::with_policy(build, PlaybackPolicy::default(), assets)
    }

    /// The same, with a stated [`PlaybackPolicy`].
    #[must_use]
    pub fn with_policy(
        build: GameBuild,
        policy: PlaybackPolicy,
        assets: Box<dyn EventAssets>,
    ) -> Self {
        Self {
            world: World::new(build, policy),
            assets,
            actor: None,
            entity: 0,
            variant: 0,
            tick: 0,
            dynamics_enabled: true,
            scratch: Vec::new(),
        }
    }

    /// The world, for a caller that wants a stage's counters or a diagnostic.
    #[must_use]
    pub fn world(&self) -> &World {
        &self.world
    }

    /// The one actor, once [`Self::install`] has created it.
    #[must_use]
    pub fn actor(&self) -> Option<ActorId> {
        self.actor
    }

    /// Runs executed since the session was created.
    #[must_use]
    pub fn tick(&self) -> u64 {
        self.tick
    }

    #[must_use]
    pub fn checkpoint(&self) -> ActorSessionCheckpoint {
        ActorSessionCheckpoint {
            world: crate::checkpoint::WorldState::capture(&self.world),
            tick: self.tick,
            actor: self.actor,
            entity: self.entity,
            variant: self.variant,
            dynamics_enabled: self.dynamics_enabled,
        }
    }

    /// Resume this session from a captured Run boundary. Publication scratch
    /// is transient and is rebuilt from the restored actor on [`Self::frame`].
    pub fn restore(&mut self, checkpoint: ActorSessionCheckpoint) -> io::Result<()> {
        checkpoint.world.restore(&mut self.world)?;
        self.tick = checkpoint.tick;
        // WorldState is the simulation half; PlaybackSession owns the tick
        // separately. This headless session must restore that same clock too.
        self.world.set_tick(checkpoint.tick);
        self.actor = checkpoint.actor;
        self.entity = checkpoint.entity;
        self.variant = checkpoint.variant;
        self.dynamics_enabled = checkpoint.dynamics_enabled;
        self.scratch.clear();
        Ok(())
    }

    /// Diagnostics the stages have raised, drained.
    pub fn take_diagnostics(&mut self) -> Vec<lycoris_core::DiagnosticEvent> {
        self.world.take_diagnostics()
    }

    fn origin(&self) -> RequestOrigin {
        RequestOrigin {
            tick: self.tick,
            slot: 0,
            mode: 1,
            script: 0,
        }
    }

    fn actor_command(&mut self, opcode: u8, argument: u8, operands: Vec<u32>) -> io::Result<()> {
        let origin = self.origin();
        let request = EngineRequest::Actor(ActorCommand {
            origin,
            command: command(opcode, argument, operands),
        });
        let Self { world, assets, .. } = self;
        world.execute(assets.as_mut(), request)
    }

    pub fn install(&mut self, entity: u32, variant: u8, selector: u8) -> io::Result<ActorId> {
        self.assets.prepare_script_resource_metadata()?;

        let second = if self.assets.character_file_source_owned() {
            u32::from(
                self.assets
                    .character_file_span(entity as u16, 1, u16::from(selector))?
                    .is_some(),
            )
        } else {
            1
        };
        let model_word = u32::from(selector) | (second << 8);
        self.actor_command(
            0x20,
            0x01,
            vec![selector_word(entity, variant), 0x0000_0001, model_word],
        )?;
        // The viewer API returns a usable model. Complete the native loader
        // before Command_22: an early attach is refused, and auto-attach later
        // installs the handler hidden until the script explicitly shows it.
        self.world
            .settle_entry_shared_models(self.assets.as_mut())?;
        self.actor_command(0x22, 0x01, vec![selector_word(entity, variant)])?;
        let id = self
            .world
            .actors
            .find(entity, u32::from(variant))
            .ok_or_else(|| {
                invalid(format!(
                    "opcode 0x20's create form did not leave character {entity}/{variant} live; entity file lookup accepts no band for it, or every slot is taken"
                ))
            })?;
        self.actor = Some(id);
        self.entity = entity;
        self.variant = variant;
        Ok(id)
    }

    pub fn load_animation_set(&mut self, slot: u8, set: u32) -> io::Result<()> {
        if slot >= 8 {
            return Err(invalid(format!(
                "opcode 0x20's flags word names animation slots 0..7; {slot} is outside it"
            )));
        }
        let flags = 1u32 << (u32::from(slot) + 2);
        self.actor_command(
            0x20,
            0x01,
            vec![
                selector_word(self.entity, self.variant),
                flags,
                set & 0xFFFF,
            ],
        )?;
        // The next viewer operation can select this set immediately, without
        // an intervening simulated Run. Use the same settled-load boundary.
        self.world.settle_entry_shared_models(self.assets.as_mut())
    }

    /// The packed set id for one datacenter kind and entry.
    #[must_use]
    pub fn animation_set(kind: u32, entry: u32) -> u32 {
        (kind << ANIM_KIND_SHIFT) | (entry & 0x3FF)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn switch_direct(
        &mut self,
        slot: u8,
        index: u32,
        behaviour: u16,
        repeats: i32,
        start_frame: f32,
        end_frame: f32,
        play_speed: f32,
        blend: f32,
    ) -> io::Result<()> {
        let (argument, operands) = Self::switch_operands(
            self.entity,
            self.variant,
            slot,
            index,
            behaviour,
            repeats,
            start_frame,
            end_frame,
            play_speed,
            blend,
        );
        self.actor_command(0x23, argument, operands)
    }

    #[allow(clippy::too_many_arguments)]
    fn switch_operands(
        entity: u32,
        variant: u8,
        slot: u8,
        index: u32,
        behaviour: u16,
        repeats: i32,
        start_frame: f32,
        end_frame: f32,
        play_speed: f32,
        blend: f32,
    ) -> (u8, Vec<u32>) {
        let animation_word = (u32::from(slot).saturating_add(1) << 24) | (index & 0x00FF_FFFF);

        let mut argument = 0x01u8 | 0x02;
        let mut operands = vec![
            selector_word(entity, variant),
            u32::from(behaviour),
            animation_word,
            blend.to_bits(),
        ];
        if start_frame != 0.0 {
            argument |= 0x04;
            operands.push(start_frame.to_bits());
        }
        argument |= 0x08;
        operands.push(end_frame.to_bits());
        argument |= 0x10;
        operands.push(play_speed.to_bits());
        argument |= 0x20;
        operands.push(repeats.cast_unsigned());
        (argument, operands)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn sub_animation(
        &mut self,
        slot: u8,
        index: u32,
        behaviour: u16,
        repeats: i32,
        start_frame: f32,
        end_frame: f32,
        play_speed: f32,
        blend: f32,
    ) -> io::Result<()> {
        let (argument, operands) = Self::switch_operands(
            self.entity,
            self.variant,
            slot,
            index,
            behaviour,
            repeats,
            start_frame,
            end_frame,
            play_speed,
            blend,
        );

        self.actor_command(0x23, argument | 0x40, operands)
    }

    pub fn stop_sub_animation(&mut self) -> io::Result<()> {
        self.actor_command(0x25, 0x41, vec![selector_word(self.entity, self.variant)])
    }

    pub fn look_at(&mut self, target: [f32; 3], duration: f32) -> io::Result<()> {
        let origin = self.origin();
        let request = EngineRequest::HeadLook {
            origin,
            character: u16::try_from(self.entity).unwrap_or(0),
            variant: u16::from(self.variant),
            request: HeadLookCommand {
                pitch_offset: None,
                yaw_offset: None,
                request: HeadLookRequest::Capture {
                    target: LookTarget::Vector(target),
                    // `postprocess` bit 0 is the ease flag; a viewer that drags
                    // a target point wants the engine's own ease, not a snap.
                    postprocess: 1,
                    duration,
                },
            },
        };
        let Self { world, assets, .. } = self;
        world.execute(assets.as_mut(), request)
    }

    pub fn clear_look(&mut self) -> io::Result<()> {
        let origin = self.origin();
        let request = EngineRequest::HeadLook {
            origin,
            character: u16::try_from(self.entity).unwrap_or(0),
            variant: u16::from(self.variant),
            request: HeadLookCommand {
                pitch_offset: None,
                yaw_offset: None,
                request: HeadLookRequest::ClearCapture,
            },
        };
        let Self { world, assets, .. } = self;
        world.execute(assets.as_mut(), request)
    }

    #[must_use]
    pub fn dynamics_enabled(&self) -> bool {
        self.dynamics_enabled
    }

    pub fn set_dynamics_enabled(&mut self, on: bool) {
        if self.dynamics_enabled == on {
            return;
        }
        self.dynamics_enabled = on;
        let Some(id) = self.actor else {
            return;
        };
        let Some(actor) = self.world.actors.get_mut(id) else {
            return;
        };
        actor.dynamics = None;
        actor.dynamics_asked = !on;
        actor.dynamics_overrides = 0;
        actor.dynamics_applied = 0;
    }

    pub fn set_placement(&mut self, position: [f32; 3], posture: Posture) {
        let Some(id) = self.actor else {
            return;
        };
        let Some(actor) = self.world.actors.get_mut(id) else {
            return;
        };
        actor.placement = Placement {
            position: Vector3::new(position[0], position[1], position[2]),
            posture,
        };
    }

    pub fn set_face_request(&mut self, face: FaceState) {
        let Some(id) = self.actor else {
            return;
        };
        if let Some(actor) = self.world.actors.get_mut(id) {
            actor.face = face;
        }
    }

    /// The face record as it currently stands.
    #[must_use]
    pub fn face_request(&self) -> FaceState {
        self.actor
            .and_then(|id| self.world.actors.get(id))
            .map(|actor| actor.face)
            .unwrap_or_default()
    }

    pub fn play_palette_morph(
        &mut self,
        node: usize,
        index: u32,
        duration: u32,
        from: Option<f32>,
        to: f32,
    ) -> io::Result<()> {
        if duration > i32::MAX as u32
            || !to.is_finite()
            || from.is_some_and(|value| !value.is_finite())
        {
            return Err(invalid(
                "palette capture needs finite values and a signed-frame duration",
            ));
        }
        let id = self
            .actor
            .ok_or_else(|| invalid("palette capture has no installed actor"))?;
        let model = self
            .world
            .actors
            .get(id)
            .and_then(|actor| actor.animation.colours.as_ref())
            .ok_or_else(|| invalid("palette capture has no selected model handler"))?;

        let mut matching = model.layout.nodes.iter().filter(|entry| {
            entry.object.node == node
                && matches!(
                    entry.destination,
                    crate::animation_colour::ColourDestination::Mesh(_)
                )
        });
        let name = matching
            .next()
            .ok_or_else(|| invalid("palette capture FSS mesh node has no selected handler"))?
            .name;
        if matching.next().is_some() {
            return Err(invalid(
                "palette capture FSS node is ambiguous across model trees",
            ));
        }
        let mut operands = vec![
            selector_word(self.entity, self.variant),
            0x4000 | if from.is_some() { 0x2000 } else { 0 },
            duration,
        ];
        operands.extend(
            name.chunks_exact(4)
                .map(|word| u32::from_le_bytes(word.try_into().expect("four-byte name word"))),
        );
        if let Some(value) = from {
            operands.push(value.to_bits());
        }
        operands.extend([to.to_bits(), index]);
        // bit 0: explicit actor; (argument >> 1) & 3 == 1: inline name.
        self.actor_command(0x32, 0x03, operands)
    }

    pub fn run(&mut self) -> io::Result<()> {
        // Match the full session's host preparation and SceneAfter owners.
        // Publication alone cannot turn a pending model into an attached one.
        self.world
            .prepare_pending_script_resources(self.assets.as_mut())?;
        self.world
            .prepare_pending_model_reads(self.assets.as_mut())?;

        let sync = self.world.game_speed * self.world.policy.frame_scale;
        self.world.advance_world_clock(sync);
        self.tick = self.tick.saturating_add(1);
        let tick = self.tick;
        self.world.set_tick(tick);
        let Self { world, assets, .. } = self;
        world.run_actors(assets.as_mut(), sync)?;
        world.run_shared_model_resources(assets.as_mut())?;
        world.run_vibration(sync, tick)
    }

    /// Execute `runs` Runs.
    pub fn advance(&mut self, runs: u32) -> io::Result<()> {
        for _ in 0..runs {
            self.run()?;
        }
        Ok(())
    }

    #[must_use]
    pub fn frame(&mut self) -> Option<ActorFrame> {
        let id = self.actor?;
        let limit = self.world.animation.limits().published_tracks;
        let actor = self.world.actors.get(id)?;
        let pose = &actor.animation.pose;
        let published = if (pose.is_empty() || pose.clip().is_none())
            && actor.billboards.is_empty()
            && actor.animation.colours.is_none()
            && actor.animation.applied.link_candidates().next().is_none()
        {
            None
        } else {
            let rows = pose.len().min(limit);
            self.scratch.clear();
            if self.scratch.try_reserve(rows).is_err() {
                return None;
            }
            for track in 0..rows {
                self.scratch.push(PublishedTrack {
                    name: pose.raw_name(track),
                    pose: pose.row(track).unwrap_or_default(),
                });
            }
            Some(ActorPosePresentation {
                actor: id,
                clip: pose.clip(),
                frame: pose.frame(),
                blend: pose.blend(),
                refusals: pose.refusals(),
                blended_channels: pose.blended_channels(),
                unbound_channels: pose.unbound_channels(),
                cut_channels: pose.cut_channels(),
                tracks: PosePage::shared(std::mem::take(&mut self.scratch)),
                link_parents: crate::session::publish_link_parents(
                    actor.animation.colours.as_ref(),
                    &actor.animation.applied,
                ),
                target_rolls: crate::session::publish_target_rolls(
                    actor.animation.colours.as_ref(),
                    &actor.animation.applied,
                ),
                object_colours: crate::session::publish_object_colours(
                    actor.animation.colours.as_ref(),
                ),
                billboards: actor
                    .billboards
                    .rotations()
                    .map(|billboard| crate::session::PublishedBillboardRotation {
                        node: billboard.node,
                        name: billboard.name,
                        rotation: billboard.rotation,
                    })
                    .collect(),
                dynamics: actor
                    .dynamics
                    .as_ref()
                    .into_iter()
                    .flat_map(|rig| rig.rig.outputs())
                    .filter_map(|output| {
                        let rig = actor.dynamics.as_ref()?;
                        let node = usize::try_from(output.node).ok()?;
                        Some(PublishedDynamicsMatrix {
                            node: output.node,
                            name: *rig.node_names.get(node)?,
                            base: output.base,
                            world: output.world,
                        })
                    })
                    .collect(),
                truncated: pose.len().saturating_sub(rows),
            })
        };
        let head_look = HeadLookPresentation {
            flags: actor.head_look.flags,
            raw: actor.head_look.raw,
            target: actor.head_look.target,
            current: actor.head_look.current,
            counters: actor.head_look.counters,
            duration: actor.head_look.duration,
            gaze: actor.head_look_output.gaze,
            joints: actor.head_look_output.joints().len(),
            chain: actor.look_attributes.map(|attributes| LookChain {
                joints: attributes.joints,
                weights: attributes.weights,
                axis_z: attributes.axis_z,
            }),
            copied_chain: actor
                .clone_of
                .map(|_| crate::session::CopiedLookChain::from_output(&actor.head_look_output)),
        };
        let face = self
            .world
            .face_publication()
            .actors
            .iter()
            .find(|row| row.actor == id)
            .cloned();
        Some(ActorFrame {
            actor: id,
            tick: self.tick,
            placement: actor.placement,
            pose: published,
            head_look,
            eye_uv: actor.eye_uv_output,
            face,
            counter: actor.anim.counter(),
            end_frame: actor.anim.end_frame(),
            sub_clip: actor.animation.sub_clip,
            sub_frame: actor.animation.sub_frame,
            sub_overlay: actor.animation.sub_overlay,
            dynamics_managers: actor
                .dynamics
                .as_ref()
                .map_or(0, |rig| rig.rig.active_managers()),
            dynamics_joints: actor.dynamics.as_ref().map_or(0, |rig| rig.rig.joints()),
            dynamics_overrides: actor.dynamics_overrides,
            dynamics_applied: actor.dynamics_applied,
        })
    }
}

#[cfg(test)]
#[path = "../tests/unit/actor_session/tests.rs"]
mod tests;
