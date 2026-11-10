use crate::{
    animation_driver::ActorAnimation,
    character_lookup::{self, CharacterCreationSlot, CharacterIdentity},
    complement::CharacterAnim,
    fall_control::FallController,
    head_look::{HeadLook, HeadLookOutput, LookAttributes, NodeOverrides},
    movement::{CharacterMove, FloorFollow},
    placement::{Attachment, CharacterFile, Placement},
};
use std::io;

pub const ANIMATION_SLOTS: usize = 8;

pub const ACTOR_SLOTS: usize = 196;

/// A typed generational identifier for one live actor.
///
/// `index` is the engine's own slot index. `generation` is this port's: it
/// increments every time the slot is re-created, so a stale id from an earlier
/// occupant resolves to nothing instead of to whoever moved in. Plan section 2
/// ("typed, generational identifiers"); it replaces the legacy `id()`-keyed
/// identity that `runtime-modules-audit.md` finding 10 records.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct ActorId {
    pub index: u16,
    pub generation: u32,
}

/// The separately allocated CChrGroundEffect's constructor D0 scale and EC
/// instance. EC is a native instance byte, so lookup deliberately follows a
/// current4014 incarnation rather than retaining a generational actor pointer.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GroundWaterEffectState {
    pub scale: [f32; 4],
    pub instance: Option<u8>,
    /// +E4: the wading wake's countdown (ChrGroundEffectRun294800, 2958D8).
    pub wake: f32,
    /// +E8: 180 on a water surface, then counting down; wet footprints
    /// follow while it is positive (294880, 294C38).
    pub wet: f32,
    /// +E0 bit31: the water-entry splash is armed (295398, 295518).
    pub splash_armed: bool,
}

impl GroundWaterEffectState {
    pub(crate) fn new(walk: Option<crate::character_display::CharacterWalk>) -> Self {
        let scale = match walk {
            None => [1.0; 4],
            Some(walk) if walk.kind != 0 => [walk.radius * f32::from_bits(0x3D23_D70A); 4],
            Some(walk) => {
                let x = walk.half_x * f32::from_bits(0x3D23_D70A);
                let z = walk.half_z * f32::from_bits(0x3D23_D70A);
                let middle = (x + z) * 0.5;
                [x, middle, z, middle]
            }
        };
        Self {
            scale,
            instance: None,
            wake: 0.0,
            wet: 0.0,
            splash_armed: false,
        }
    }

    pub(crate) fn fold_digest(self, fold: &mut impl FnMut(u32)) {
        for value in self.scale {
            fold(value.to_bits());
        }
        fold(self.instance.map_or(u32::MAX, u32::from));
        fold(self.wake.to_bits());
        fold(self.wet.to_bits());
        fold(u32::from(self.splash_armed));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct RenderState {
    /// Bit 0. The actor exists but draws nothing.
    pub no_render: bool,

    pub no_render_with_child: bool,
    /// Bit 1, as the handler writes it: `!(argument bit 2)`.
    pub differential_motion: bool,

    pub hierarchy_transform: bool,

    pub inhibited: bool,
    /// Bit 5, the clip-out flag CCharaDispManager::Run (USA 291C90) sets when
    /// every mesh on the character's clip-out list was culled by the last
    /// ViewFrustumCulling, and clears when one is back in the frustum.
    pub clip_out: bool,
}

impl RenderState {
    /// What the presentation layer draws. Visibility is `+0x0A` bit 0
    /// **inverted**; an actor whose data was never attached has nothing to draw
    /// however its flags read.
    pub fn drawn(self, data_attached: bool) -> bool {
        data_attached && !self.no_render
    }

    #[must_use]
    pub fn display_manager_runs(self, data_attached: bool) -> bool {
        data_attached && !self.no_render
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum ModelFacts {
    /// No package has been resolved for this actor yet.
    #[default]
    Unresolved,

    Installed(Option<u8>),
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct InteractionBounds {
    pub radius: f32,
    pub min_y: f32,
    pub max_y: f32,
    pub offset_x: f32,
    pub offset_z: f32,
}

impl ModelFacts {
    /// Whether facts installed under this record still describe `selector`.
    #[must_use]
    pub fn matches(self, selector: Option<u8>) -> bool {
        matches!(self, Self::Installed(previous) if previous == selector)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum ModelLoadState {
    #[default]
    Idle,
    Requested,
    SourceReady,
    Unowned,
}

/// One live character.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Actor {
    pub id: ActorId,

    pub halt_mask: u8,

    pub run_priority: i8,

    pub number: u32,

    pub packed: u32,

    pub file: Option<CharacterFile>,

    pub data_attached: bool,

    pub modelling_selector: Option<u8>,
    pub model_load: ModelLoadState,
    /// USA load-check mask for actors admitted through shared model resources.
    pub shared_model_load: Option<u16>,
    /// Which model the currently installed model-tied facts came from.
    pub model_facts: ModelFacts,
    /// The CharaAttrData facts the package carries, when the session's asset
    /// provider resolved the package. `None` means "not resolved", never "no
    /// face".
    pub attributes: Option<AttributeFacts>,

    pub default_rotation_speed: Option<f32>,

    pub movement_angle_limit: Option<f32>,
    /// `CharaAttrData+0x92..+0x9A`, used by field actor interaction.
    pub interaction_bounds: Option<InteractionBounds>,
    pub placement: Placement,

    pub rotate_target: Option<crate::placement::Posture>,

    pub rotate: crate::movement::CharacterRotate,
    pub render: RenderState,

    pub camera_fade: crate::character_display::CameraFade,

    pub auto_rate: crate::auto_rate::CharaAutoRate,
    pub animation_speed_from_differ: crate::animation_speed_differ::AnimationSpeedFromDiffer,

    pub walking_distance: f32,

    pub camera_walk: Option<crate::character_display::CharacterWalk>,
    pub attachment: Option<Attachment>,
    /// Parent+38 is a prepend list. A retained serial preserves sibling order
    /// across detach/reattach, slot reuse, cloning and checkpoint restore.
    pub attachment_serial: u64,
    pub anim: CharacterAnim,

    pub animation_sets: [Option<u32>; ANIMATION_SLOTS],
    /// The pose store, the applied state and the frozen complement snapshot.
    ///
    /// It lives here, on the actor, so [`crate::checkpoint::WorldState`]'s
    /// clone of this store carries the animation state a seek must restore:
    /// the ring and both cursors are in [`Actor::anim`], the complement
    /// snapshots and the sampled pose are in [`Actor::animation`].
    pub animation: ActorAnimation,
    /// Items the equipment family has put on this actor, in the order the
    /// requests arrived. Model resolution is the equipment modules' job; this
    /// is the actor-side record a snapshot publishes.
    pub equipped: Vec<u16>,

    pub equipment_item: Option<u16>,

    pub event_entered: bool,

    pub status_bit1: bool,

    pub event_leave_hold: bool,

    pub kick_contact: bool,

    pub kick_requested: bool,
    /// Field effect actor lifetime follows its authored one-shot animation.
    pub field_effect: bool,

    pub reaction_disabled: bool,

    pub event_leave_paused: bool,

    pub action: Option<u16>,

    pub script_parameters: [u32; 5],

    /// CommandD2's native character-parameter array (+14 pointer, +18 count).
    /// Indexed reads and failed stand/empty child selections retain this array.
    pub script_character_array: Vec<u32>,

    pub head_look: HeadLook,
    /// The `RCAD` head-look record: the joint count, the weights, the axis flag
    /// and the three clamps. `None` means the package was never resolved, never
    /// "no head-look".
    pub look_attributes: Option<LookAttributes>,
    /// Reusable per-tick head-look output. Fixed capacity, so a tick allocates
    /// nothing (`head-look.md` item 1).
    pub head_look_output: HeadLookOutput,
    /// The override set hierarchy evaluation consumes. `reset()` each tick
    /// keeps the buffers; **D007**: `apply_head_look` writes rotations only and
    /// cannot reach a per-axis position lane.
    pub overrides: NodeOverrides,

    pub billboards: crate::node_billboard::NodeBillboardState,

    pub movement: CharacterMove,

    /// Native Move owns Fall. Compatibility movement storage exists before
    /// mask1 AttachData and does not establish class presence.
    pub fall: Option<FallController>,
    /// Retained character+0C bits0/5 and inhibit bit10 for Fall, plus bit11
    /// written by Escape Activate/Deactivate and read by CharaPara24.
    /// Existing contact/event/reaction booleans remain their sole owners.
    pub fall_character_bits: u32,
    pub collision_present: bool,
    /// Identity of the native Collision allocation, distinct from actor-slot
    /// identity so a same-turn mask1 detach/reattach retires its cached pointer.
    pub(crate) collision_generation: u32,
    /// SettingCharacter qualifies this class from RCAD+09 bit4; an unanswered
    /// fact is distinct from a qualified absent Option.
    pub option_present: bool,
    pub option_qualified: bool,

    pub movement_motion_unresolved: bool,

    pub floor: FloorFollow,

    pub ground_airborne_mask: u8,
    /// CChrEffect's three initial Run calls (USA2945E8..294614).
    pub ground_effect_warmup: u8,
    /// GroundEffect+F0 bit0. Command37/FF toggles an existing record only.
    pub ground_effect_enabled: bool,
    /// CChrGroundEffect+F0 bit2: one smoke emission at next Run, requested by
    /// the battle navigator or field HeroProcess385CB0's speed-up trail.
    pub ground_navigator_pulse: bool,
    /// Native +330 Ground allocation; clones have no separate ground class.
    pub ground_water: Option<GroundWaterEffectState>,

    pub collision_override: bool,

    pub collision_stash: u32,

    pub face: FaceState,
    /// The model's wave modifiers (FSS 0x46/0x47); `None` until asked.
    pub waves: Option<Box<crate::wave_modifier::WaveRuntime>>,

    pub eye_uv_output: Option<crate::head_look::eye::EyeUvOutput>,

    pub dynamics: Option<Box<crate::world::DynamicsRig>>,
    /// Whether the asset provider has been asked for this actor's rig. One ask
    /// per actor: a package that owns no `NDNC` is reported once, not once a
    /// Run.
    pub dynamics_asked: bool,
    /// Node overrides the last Dynamics stage produced, and how many of them
    /// reached a track of the published pose by name.
    pub dynamics_overrides: usize,
    pub dynamics_applied: usize,

    pub dynamics_blend_serial: u32,
    pub dynamics_blend_frames: f32,

    pub floor_hit: bool,

    pub floor_regrounded: bool,
    pub created_tick: u64,

    pub display_world: Option<Placement>,
    /// CCharacter+5C's +0xD0 as its last MakeMatrix left it. Only a data
    /// attached, drawn, unhalted character is remade every Run (the
    /// CCharacterManager::Run 283500 masks); any other handler keeps this
    /// until a reader makes it again. `None` while its +0x61 is still clear
    /// from CHierarchicalObject 1CF024. The object outlives every model.
    pub handler_made: Option<crate::dynamics::Matrix>,

    pub clone_of: Option<ActorId>,

    pub clone_next: Option<ActorId>,

    pub specified_camera: Option<u8>,

    pub scissor: Option<[i32; 4]>,

    pub bustup_offsets: Option<crate::message::bustup::BustupOffsets>,

    pub fog: bool,
    /// CCharaFixObjectManager+0x20[character]: the four CFixObjects the first
    /// Command_3a allocates (USA 2CE71C); CharacterRun 284A40 drives them.
    pub fix_objects: Option<crate::world::fix_object::FixObjects>,
    /// CCharacter+5C's own `+0x6C` draw bits: 0x01 no-render, 0x20 the
    /// visibility gate, 0x40 hidden. The object outlives every model; see
    /// [`Actor::root_draw_flags`] for the bits while a model binds it.
    pub root_draw_flags_6c: u8,
    /// CCharacter+5C's own `+0x200` (constructor 1.0, 1CF0A4), kept like
    /// [`Actor::root_draw_flags_6c`] while no model binds the object.
    pub root_visibility_200: f32,
    /// CCharaDispManager+0x58[slot]: the clip-out record MakeClipOutList
    /// (USA 291E80) builds at every mask-1 AttachData and
    /// CharacterDettachData (291B60) frees.
    pub clip_out_list: Option<ClipOutList>,
}

/// One CCharaDispManager clip-out record (MakeClipOutList, USA 291E80).
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ClipOutList {
    /// Record +0x04/+0x08: the handler's mesh objects with SSF node type 1
    /// or 8 and no shadow class (+0x6E not 0x110/0x111/0x120/0x121). Retail
    /// fills the array from its end; CCharaDispManager::Run only asks
    /// whether all of them or any of them are culled, so the order is kept
    /// ascending here.
    pub meshes: Vec<ClipOutMesh>,
    /// Record +0x0A bit 0: Command 0x22 argument bit 1 (USA 2D3F44..2D3F60).
    /// MakeClipOutList clears it.
    pub armed: bool,
}

/// One mesh object on a clip-out list.
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ClipOutMesh {
    /// The node, in the actor node tree's concatenated FSS order.
    pub node: u32,
    /// The authored FPS sphere (+0x1C..+0x28), or (0, 0, 0, 1e6) without
    /// a body, before the node's world matrix places and scales it.
    pub centre: [f32; 3],
    pub radius: f32,
    /// The object's +0x6C bit 0x10 as the last ViewFrustumCulling (USA
    /// 1F3DA0) left it. A no-render handler's objects carry +0x6C bit 0
    /// (SetNoRenderFlag 239020), which the culling skips (`& 0x49`), so
    /// the bit keeps its last value.
    pub culled: bool,
}

impl Actor {
    /// Sorted mask1 Move/Collision construction, before SettingCharacter.
    pub fn attach_move_collision_classes(&mut self) -> io::Result<()> {
        let next = self
            .collision_generation
            .checked_add(1)
            .ok_or_else(|| io::Error::other("native Collision allocation generation exhausted"))?;
        if self.fall.take().is_some() {
            FallController::destructor_character_bits(&mut self.fall_character_bits);
        }
        self.movement = CharacterMove::new();
        self.movement_motion_unresolved = false;
        self.fall = Some(FallController::fresh());
        self.floor = FloorFollow::default();
        self.collision_present = true;
        self.collision_generation = next;
        // CharacterAttachData USA 0x29F870 constructs +104 as zero, then
        // 0x29F934 caches the first admitted current RTA volume. A previous
        // class's Guard-adjusted radius cannot survive this reallocation.
        self.animation
            .collision_fields
            .setup_move_collision_radius()?;
        Ok(())
    }

    /// Rotate Run 29F3A8..29F494 hands SetCharaRotateDifferFromQuaternion the
    /// facing (+0x30) times the body slope (+0x80). The world keeps the facing
    /// that rotate and movement read back; only the drawn object tilts.
    pub fn presented_placement(&self) -> crate::placement::Placement {
        if self.rotate.body_slope_quaternion() == [0.0, 0.0, 0.0, 1.0] {
            return self.placement;
        }
        crate::placement::Placement {
            position: self.placement.position,
            posture: crate::placement::Placement::from_matrix(&self.world_matrix()).posture,
        }
    }

    /// The handler's rotation (+0x30) once ReflectCharaDiffer 28B07C..28B0B0
    /// applies the rotate's differ: facing times body slope. Exactly the
    /// facing's quaternion without a slope.
    pub fn world_quaternion(&self) -> [f32; 4] {
        let posture = self.placement.posture;
        let facing = crate::dynamics::root_quaternion([posture.pitch, posture.yaw, posture.roll]);
        let slope = self.rotate.body_slope_quaternion();
        if slope == [0.0, 0.0, 0.0, 1.0] {
            facing
        } else {
            crate::dynamics::quaternion_multiply(facing, slope)
        }
    }

    /// The handler's object matrix (+0x90) with the body slope. Children
    /// (MakeMatrix 1CEB4C), CCharacterCapture 291588, ReflectCharaDiffer 28AF38
    /// and SetCharaDifferFromWorldPos 28B2F8 read it; the rotate reads only the
    /// facing, so the posture never takes the tilt and cannot compound it.
    /// Exactly `placement.matrix()` without a slope.
    pub fn world_matrix(&self) -> crate::dynamics::Matrix {
        if self.rotate.body_slope_quaternion() == [0.0, 0.0, 0.0, 1.0] {
            return self.placement.matrix();
        }
        crate::dynamics::quaternion_rows(
            self.world_quaternion(),
            self.placement.position.as_array(),
        )
    }

    /// USA281810 follows mask1 callbacks. Metadata reads do not allocate
    /// Option, and the disabled arm does not destroy an existing row.
    pub fn setting_option_class(&mut self) {
        let Some(attributes) = self.attributes else {
            self.option_qualified = false;
            return;
        };
        self.option_qualified = true;
        if attributes.option_class {
            self.option_present = true;
            self.rotate
                .set_body_slope_mode(u8::from(attributes.body_slope));
        }
        // USA281888..94 forces character+08 bit17. Later ordered Command20
        // flags can select a different final differ-publication gate.
        self.render.differential_motion = true;
    }

    /// Mask1 destructor clears bits0/5 only: no ChangeSection(0), speed restore
    /// or climb rewrite. Mask2 animation/action detach does not call this.
    pub fn detach_move_collision_option_classes(&mut self) -> io::Result<()> {
        let next = self
            .collision_generation
            .checked_add(1)
            .ok_or_else(|| io::Error::other("native Collision allocation generation exhausted"))?;
        if self.fall.take().is_some() {
            FallController::destructor_character_bits(&mut self.fall_character_bits);
        }
        self.collision_present = false;
        self.option_present = false;
        self.option_qualified = true;
        self.collision_generation = next;
        Ok(())
    }

    /// Recovered +0C lanes consumed by Fall, composed from their single owners.
    #[must_use]
    pub fn fall_flags_0c(&self) -> u32 {
        (self.fall_character_bits & 0x421)
            | (u32::from(self.kick_contact) << 2)
            | (u32::from(self.event_leave_hold) << 3)
            | (u32::from(self.reaction_disabled) << 4)
            | (u32::from(self.floor.battle.contact) << 8)
    }

    pub fn set_fall_flags_0c(&mut self, bits: u32) {
        self.fall_character_bits = (self.fall_character_bits & !0x21) | (bits & 0x21);
    }

    /// Portable class admission and exact controller future for World's
    /// digest. These fields are inline and ActorStore already charges them.
    pub fn fold_fall_digest(&self, fold: &mut dyn FnMut(u32)) {
        if self.animation.halt_flags_90 != 0 {
            fold(0xfa11_0090);
            fold(u32::from(self.animation.halt_flags_90));
        }
        fold(0xfa11_0002);
        fold(self.fall_character_bits);
        fold(u32::from(self.collision_present));
        fold(self.collision_generation);
        fold(u32::from(self.option_present));
        fold(u32::from(self.option_qualified));
        match self.attributes {
            Some(attributes) => {
                fold(1);
                fold(u32::from(attributes.option_class));
                fold(u32::from(attributes.weight_index));
                fold(u32::from(attributes.effect_root_sync));
            }
            None => fold(0),
        }
        fold(u32::from(self.fall.is_some()));
        if let Some(fall) = &self.fall {
            fall.fold_digest(fold);
        }
        if let Some(dynamics) = &self.dynamics {
            dynamics.rig.fold_native_halt_digest(fold);
        }
        fold(u32::from(self.animation.root_delta_native_frame));
        self.floor.battle.fold_digest(fold);
        for lane in self
            .floor
            .previous_velocity
            .into_iter()
            .chain(self.floor.previous_posture)
        {
            fold(lane.to_bits());
        }
        // SwitchMotionGrp retains the logical immediate row and re-resolves
        // the live active slot when animation later consumes it.
        fold(u32::from(self.animation.motion_active_slot));
        // CMotionSwitchData+334: CheckFallStart's per-slot attribute bit.
        for attribute in self.animation.motion_attributes {
            fold(match attribute {
                None => 0,
                Some(false) => 1,
                Some(true) => 2,
            });
        }
        fold(u32::from(self.animation.field_immediate.is_some()));
        if let Some((priority, row)) = self.animation.field_immediate {
            fold(u32::from(priority));
            fold(match row.resolution.processor {
                crate::animation_driver::EzProcessor::Field => 0,
                crate::animation_driver::EzProcessor::Battle => 1,
            });
            fold(u32::from(row.resolution.motion));
            fold(u32::from(row.resolution.group));
            fold(row.resolution.index);
            fold(row.resolution.set);
            fold(u32::from(row.resolution.slot));
            fold(u32::from(row.request.request));
            fold(u32::from(row.request.flags));
            fold(u32::from(row.request.pending_blend.is_some()));
            if let Some(value) = row.request.pending_blend {
                fold(value.to_bits());
            }
            fold(row.request.play_speed.to_bits());
            fold(u32::from(row.pending_blend.is_some()));
            if let Some(value) = row.pending_blend {
                fold(value.to_bits());
            }
        }
    }

    #[must_use]
    pub fn display_manager_runs(&self) -> bool {
        self.halt_mask == 0 && self.render.display_manager_runs(self.data_attached)
    }

    /// CCharacterManager::Run (USA 28368C..2836A4) withholds mask bit
    /// 0x20000000 from a clipped-out character, unless its +0x54 (the clone
    /// chain, [`Actor::clone_next`]) is set. Every sub-manager whose id
    /// carries that bit skips the character for the Run.
    #[must_use]
    pub fn clip_out_skips_managers(&self) -> bool {
        self.render.clip_out && self.clone_next.is_none()
    }

    #[must_use]
    pub fn hierarchy_root(&self) -> crate::dynamics::Matrix {
        self.display_world
            .map_or(crate::dynamics::IDENTITY, |placement| {
                self.animation
                    .applied
                    .scale_runtime_root(placement.matrix())
            })
    }

    pub fn run_display_matrix(&mut self) {
        if !self.data_attached {
            self.display_world = None;
        } else if self.display_manager_runs() {
            // The handler's +0x90 carries the body slope (rotate Run 29F3A8).
            self.display_world = Some(self.presented_placement());
            self.handler_made = Some(self.hierarchy_root());
        } else if !self.render.no_render && self.display_world.is_none() {
            // A halted model is still drawn but no manager remakes it.
            // ViewFrustumCulling 1F40CC..1F40E4 makes a drawn object only
            // while its +0x61 is clear, so the first draw is its last make.
            self.display_world = Some(self.presented_placement());
            self.handler_made.get_or_insert(self.hierarchy_root());
        }
    }

    /// The root the renderer draws: the +0x90 CharacterRun remakes every Run,
    /// or, for a halted model, the one it last made. Every
    /// CCharacterManager::Run 283500 mask and CBtlCharacterManager's
    /// 0x10000800 need +0x09 clear, and culling never remakes a made object.
    pub fn drawn_placement(&self) -> crate::placement::Placement {
        match self.display_world {
            Some(made) if self.data_attached && !self.render.no_render && self.halt_mask != 0 => {
                made
            }
            _ => self.presented_placement(),
        }
    }

    pub fn arm_attach_dynamics_blend(&mut self) {
        self.dynamics_blend_serial = self.dynamics_blend_serial.wrapping_add(1);
        self.dynamics_blend_frames = 8.0;
    }

    /// CCharacter::SetCharaPosition (USA 28ADB0): with a model handler the
    /// dynamics joints move by the same change (MoveAllJoints, 28AE20) before
    /// the position is written.
    pub fn set_chara_position(&mut self, position: crate::placement::Vector3) {
        let current = self.local_position();
        if self.data_attached
            && let Some(rig) = self.dynamics.as_mut()
        {
            rig.rig.move_all_joints([
                position.x - current.x,
                position.y - current.y,
                position.z - current.z,
            ]);
        }
        self.set_local_position(position);
    }

    pub fn set_local_position(&mut self, position: crate::placement::Vector3) {
        if let Some(
            Attachment::CharacterBone { transform, .. }
            | Attachment::BackgroundRoot { transform, .. },
        ) = self.attachment.as_mut()
        {
            transform.local.position = position;
        } else {
            self.placement.position = position;
        }
    }

    pub fn add_local_position(&mut self, delta: [f32; 3]) {
        let position = if let Some(
            Attachment::CharacterBone { transform, .. }
            | Attachment::BackgroundRoot { transform, .. },
        ) = self.attachment.as_mut()
        {
            &mut transform.local.position
        } else {
            &mut self.placement.position
        };
        position.x += delta[0];
        position.y += delta[1];
        position.z += delta[2];
    }

    pub fn set_local_posture(&mut self, posture: crate::placement::Posture) {
        if let Some(
            Attachment::CharacterBone { transform, .. }
            | Attachment::BackgroundRoot { transform, .. },
        ) = self.attachment.as_mut()
        {
            transform.local.posture = posture;
        } else {
            self.placement.posture = posture;
        }
    }

    pub fn local_posture(&self) -> crate::placement::Posture {
        match self.attachment {
            Some(
                Attachment::CharacterBone { transform, .. }
                | Attachment::BackgroundRoot { transform, .. },
            ) => transform.local.posture,
            _ => self.placement.posture,
        }
    }

    pub fn local_position(&self) -> crate::placement::Vector3 {
        match self.attachment {
            Some(
                Attachment::CharacterBone { transform, .. }
                | Attachment::BackgroundRoot { transform, .. },
            ) => transform.local.position,
            _ => self.placement.position,
        }
    }

    /// The selected model's category-3/type-0 object: CSsfHandler2::
    /// CreateObject 312F38 returns handler+0xB0, which AttachModeling
    /// 28B944..28B948 set to CCharacter+5C.
    pub fn bound_root_node(&self) -> Option<usize> {
        if !self.data_attached {
            return None;
        }
        self.animation
            .colours
            .as_ref()?
            .layout
            .nodes
            .iter()
            .position(|node| {
                matches!(
                    node.destination,
                    crate::animation_colour::ColourDestination::Unqualified {
                        category: 3,
                        node_type: 0
                    }
                )
            })
    }

    /// CCharacter+5C's `+0x6C` bits 0x01/0x20/0x40. While a model binds it,
    /// bit 0 is the handler's last SetNoRenderFlag 239020 (every +0x0A bit-0
    /// writer also calls it) and bit 0x40 the gated `+0x200 < 0.5` of
    /// SetVisibility 1CE870 (the root's +0x20C is 0, 23A95C). `None` while
    /// the attached model's layout is unprepared.
    pub fn root_draw_flags(&self) -> Option<u8> {
        if !self.data_attached {
            return Some(self.root_draw_flags_6c);
        }
        if self.animation.colours.is_none() {
            return None;
        }
        let Some(root) = self.bound_root_node() else {
            // Never bound, so no handler call reaches it.
            return Some(self.root_draw_flags_6c);
        };
        let gate = self.root_draw_flags_6c & 0x20;
        let fields = self.animation.applied.object_fields(root);
        let visibility = fields
            .and_then(|fields| fields.visibility_200)
            .unwrap_or(1.0);
        // Ungated, only CSsfHandler2::SetVisibility 312B04/312838 forces it.
        let forced = fields.and_then(|fields| fields.hidden_6c_40) == Some(true);
        let hidden = if (gate != 0 && visibility < 0.5) || (gate == 0 && forced) {
            0x40
        } else {
            0
        };
        Some(gate | hidden | u8::from(self.render.no_render))
    }

    /// DetachData destroys the handler but not CCharacter+5C, which keeps
    /// the bits it had.
    pub fn retain_root_draw_flags(&mut self) {
        if let Some(flags) = self.root_draw_flags() {
            self.root_draw_flags_6c = flags;
        }
        if let Some(visibility) = self
            .bound_root_node()
            .and_then(|root| self.animation.applied.object_fields(root))
            .and_then(|fields| fields.visibility_200)
        {
            self.root_visibility_200 = visibility;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FaceState {
    pub eyeball: Option<u8>,

    pub eye_move_type: Option<u8>,

    pub eye_manual: Option<[f32; 3]>,

    pub blink: Option<u8>,

    pub mouth: Option<(u8, u8, u8)>,

    pub face_number: Option<u8>,

    pub emotion: Option<u16>,
    pub eye_move_raw: Option<u16>,
}

impl Actor {
    /// The packed animation-set id one slot holds, or `None` when neither the
    /// model loader nor an explicit animation load installed it.
    pub fn animation_slot(&self, slot: u8) -> Option<u32> {
        self.animation_sets
            .get(usize::from(slot))
            .copied()
            .flatten()
    }

    pub fn set_animation_slot(&mut self, slot: u8, set: u32) {
        if let Some(entry) = self.animation_sets.get_mut(usize::from(slot)) {
            if *entry != Some(set) {
                self.animation.loaded_sources[usize::from(slot)] = None;
            }
            *entry = Some(set);
        }
    }

    pub fn invalidate_model_facts(&mut self) {
        self.model_facts = ModelFacts::Unresolved;
        self.auto_rate.clear_node_visibilities();
        self.attributes = None;
        self.default_rotation_speed = None;
        self.movement_angle_limit = None;
        self.interaction_bounds = None;
        self.look_attributes = None;
        self.camera_walk = None;

        self.ground_airborne_mask = 0;
        self.ground_effect_warmup = 0;
        self.ground_effect_enabled = false;
        self.ground_navigator_pulse = false;
        self.ground_water = None;
        self.dynamics = None;
        self.dynamics_asked = false;
        self.dynamics_overrides = 0;
        self.dynamics_applied = 0;
        self.billboards.clear();
        self.animation.colours = None;
        self.animation.renderer_constructors = None;
        self.animation.modifiers = Default::default();
        self.animation.texture_modifiers = Default::default();
        self.animation.collision_fields = Default::default();
        self.animation.clone_controller_serials = None;
        self.animation.main_pose = crate::animation_driver::ActorPose::default();
        self.animation.applied.invalidate_nodes();
        self.animation.complement.invalidate_nodes();
    }

    pub fn reset_model_face(&mut self) {
        self.face = FaceState::default();
        self.eye_uv_output = None;
        self.head_look.eye.clear();
    }

    /// Every heap buffer this actor owns, **on top of** `size_of::<Actor>()`.
    ///
    /// The inline half — [`Placement`], [`RenderState`], [`Attachment`], the
    /// eight `animation_sets` words and the whole of [`CharacterAnim`], whose
    /// ring is a fixed array and whose cursors are two `usize` — costs
    /// `size_of::<Actor>()` and is charged once by
    /// [`ActorStore::retained_bytes`] through the slot array, so counting it
    /// here would double it. What is *not* inline is the animation stage's
    /// three pose buffers, its clip log, the auto-rate channel vectors and the
    /// equipment record, and those are charged below.
    pub fn retained_bytes(&self) -> usize {
        self.animation.retained_bytes()
            + self.auto_rate.retained_bytes()
            + self.script_character_array.capacity() * std::mem::size_of::<u32>()
            + self.equipped.capacity() * std::mem::size_of::<u16>()
            + self.overrides.rotation.capacity() * std::mem::size_of::<(u32, [f32; 4])>()
            + self.overrides.position_axis.capacity()
                * std::mem::size_of::<crate::head_look::PositionAxis>()
            + self.billboards.retained_bytes()

            + std::mem::size_of_val(self.movement.points())
            // The connect-dynamics rig: the immutable tables, the skeleton and
            // the per-joint store, all sized once at `Rig::new`.
            + self
                .dynamics
                .as_ref()
                .map_or(0, |rig| std::mem::size_of::<crate::world::DynamicsRig>()
                    + rig.rig.retained_bytes()
                    + rig.node_names.capacity()
                        * crate::animation_driver::TRACK_NAME_BYTES)
            + self.fix_objects.as_ref().map_or(0, |_| {
                std::mem::size_of::<[crate::world::fix_object::FixObject; 4]>()
            })
    }
}

/// The parts of a package's `RCAD` block the world model needs.
///
/// Copied out of `lycoris_formats::catalog::CharaAttrData` so an actor does not
/// keep a borrow on package bytes; the immutable asset stays where it is and
/// only these facts are published.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AttributeFacts {
    pub face_morph: bool,
    pub attach_flag: bool,
    pub eye_control: bool,
    pub expressions: u16,

    /// RCAD+08 bit4 admits CChrGroundEffect (USA28197C..281994).
    pub ground_effect: bool,
    pub ground_sound_flags: u8,
    /// RCAD+09 bit4 admits native Option construction (USA2819D8..281B10).
    pub option_class: bool,
    /// RCAD+09 bit6, the rotate's body-slope mode 1 (USA281A00..281A28).
    pub body_slope: bool,
    /// RCAD+0A halfword bits6..9, used by Loader301 without reclassification.
    pub weight_index: u8,
    /// CharaAttrData+0A bit4 selects root-based fire-effect synchronization.
    pub effect_root_sync: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModelPackage {
    pub disk: u32,
    /// The selector asked for; `None` is the package default entry.
    pub selector: Option<u8>,
    /// The kind-0 entry slot the walk landed on.
    pub entry: u32,
    pub address: String,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Slot {
    actor: Option<Actor>,
    generation: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CreateOutcome {
    Created(ActorId),
    /// The manager found the identity already live and returned it without
    /// reinitialising anything (native error `0x01B2`).
    Existing(ActorId),
    /// Character number 0, or 9900 and above: an abstraction code that was
    /// never resolved (native error `0x01AB`).
    InvalidNumber,
    /// All 196 slots are occupied (native error `0x01B7`).
    Full,
}

pub const CLONE_WITH_CHILDREN: u32 = 0x100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CloneOutcome {
    Created(ActorId),
    /// The source id resolves to nothing.
    NoSource,

    NoModel,

    SourceIsClone,

    Full,
}

/// The 196 slots, reused in place.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ActorStore {
    slots: Vec<Slot>,
    active_run: Option<ManagerRun>,
    /// Slot indices in creation order. The engine's own walks are index walks
    /// over the array; this is kept only so a report can say what was created
    /// when, and it is never used to decide execution order.
    creation_order: Vec<u16>,
    live: usize,
    next_attachment_serial: u64,
}

/// Native manager+1C pointer array, +20 count, +24 active flag. Pointers
/// identify slots, not occupant generations; deletion nulls entries in place.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct ManagerRun {
    entries: Vec<Option<u16>>,
    cursor: usize,
    current: Option<ActorId>,
    failed: bool,
}

impl Default for ActorStore {
    fn default() -> Self {
        Self::new()
    }
}

impl ActorStore {
    pub fn new() -> Self {
        Self {
            slots: vec![Slot::default(); ACTOR_SLOTS],
            active_run: None,
            creation_order: Vec::new(),
            live: 0,
            next_attachment_serial: 1,
        }
    }

    pub fn live(&self) -> usize {
        self.live
    }

    /// CharacterManager.Initialize after DeleteAllCharacter has completed.
    /// Host generations and attachment serials outlive native pool resets,
    /// otherwise an old published ActorId could alias a newly created actor.
    pub(crate) fn reset_empty_manager(&mut self) -> io::Result<()> {
        if self.live != 0 || self.slots.iter().any(|slot| slot.actor.is_some()) {
            return Err(io::Error::other(
                "character manager reset requires an empty pool",
            ));
        }
        self.active_run = None;
        self.creation_order.clear();
        Ok(())
    }

    pub fn set_attachment_native(
        &mut self,
        id: ActorId,
        attachment: Option<Attachment>,
    ) -> io::Result<bool> {
        if self.get(id).is_none() {
            return Ok(false);
        }
        let serial = if matches!(attachment, Some(Attachment::CharacterBone { .. })) {
            let serial = self.next_attachment_serial;
            self.next_attachment_serial = serial
                .checked_add(1)
                .ok_or_else(|| io::Error::other("attachment serial exhausted"))?;
            serial
        } else {
            0
        };
        let actor = self
            .get_mut(id)
            .ok_or_else(|| io::Error::other("checked attachment actor is no longer live"))?;
        actor.attachment = attachment;
        actor.attachment_serial = serial;
        Ok(true)
    }

    /// USA28AB48 prepends to parent+38; GetChildrenClass28A680 walks+3C.
    /// Zero serials occur only in field-only fixtures that directly assign an
    /// attachment; their stable descending slot order remains deterministic.
    pub fn children_native(&self, parent: ActorId) -> Vec<ActorId> {
        let mut children: Vec<_> = self.iter().filter(|actor| matches!(actor.attachment, Some(Attachment::CharacterBone {parent: owner,..}) if owner==parent)).collect();
        children.sort_by(|a, b| {
            b.attachment_serial
                .cmp(&a.attachment_serial)
                .then_with(|| b.id.index.cmp(&a.id.index))
        });
        children.into_iter().map(|actor| actor.id).collect()
    }

    pub fn descendants_native(&self, root: ActorId) -> Vec<ActorId> {
        if self.get(root).is_none() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut stack = vec![root];
        let mut seen = [false; ACTOR_SLOTS];
        while let Some(id) = stack.pop() {
            let index = usize::from(id.index);
            if index >= ACTOR_SLOTS || seen[index] || self.get(id).is_none() {
                continue;
            }
            seen[index] = true;
            out.push(id);
            stack.extend(self.children_native(id).into_iter().rev());
        }
        out
    }

    pub(crate) fn fold_attachment_order_digest(&self, fold: &mut dyn FnMut(&[u8])) {
        if self.next_attachment_serial == 1 {
            return;
        }
        fold(b"native-attachment-order-v1\0");
        fold(&self.next_attachment_serial.to_le_bytes());
        for actor in self.iter() {
            fold(&actor.id.index.to_le_bytes());
            fold(&actor.id.generation.to_le_bytes());
            fold(&actor.attachment_serial.to_le_bytes());
        }
    }

    fn manager_run_slots(&self) -> Vec<Option<u16>> {
        let end = self
            .slots
            .iter()
            .rposition(|s| s.actor.is_some())
            .map_or(0, |i| i + 1);
        let priorities: Vec<_> = self.slots[..end]
            .iter()
            .map(|s| s.actor.as_ref().map_or(0, |a| a.run_priority))
            .collect();
        let mut order = Vec::with_capacity(end);
        for index in 0..end {
            let at = (0..index)
                .find(|&earlier| priorities[index] < priorities[earlier])
                .unwrap_or(index);
            order.insert(at, index);
        }
        order.into_iter().map(|index| Some(index as u16)).collect()
    }

    pub(crate) fn manager_run_order(&self) -> Vec<ActorId> {
        self.manager_run_slots()
            .into_iter()
            .flatten()
            .filter_map(|slot| self.id_at(usize::from(slot)))
            .collect()
    }

    pub(crate) fn begin_manager_run(&mut self) -> io::Result<()> {
        if self.active_run.is_some() {
            return Err(io::Error::other(
                "character manager Run already active or failed",
            ));
        }
        self.active_run = Some(ManagerRun {
            entries: self.manager_run_slots(),
            cursor: 0,
            current: None,
            failed: false,
        });
        Ok(())
    }

    pub(crate) fn next_manager_actor(&mut self) -> io::Result<Option<ActorId>> {
        loop {
            let run = self
                .active_run
                .as_mut()
                .ok_or_else(|| io::Error::other("character manager Run is not active"))?;
            if run.failed {
                return Err(io::Error::other("character manager Run previously failed"));
            }
            run.current = None;
            if run.cursor >= run.entries.len() {
                return Ok(None);
            }
            let slot = run.entries[run.cursor];
            run.cursor += 1;
            let Some(id) = slot.and_then(|slot| self.id_at(usize::from(slot))) else {
                continue;
            };
            self.active_run.as_mut().unwrap().current = Some(id);
            return Ok(Some(id));
        }
    }

    pub(crate) fn finish_manager_run(&mut self) {
        self.active_run = None;
    }

    pub(crate) fn fail_manager_run(&mut self) {
        if let Some(run) = &mut self.active_run {
            run.failed = true;
        }
    }

    /// Create282E74 and Clone282B7C fill the first null even when its index
    /// is already behind the cursor. With no null they append. They never
    /// search for an existing pointer to a formerly empty actor slot.
    fn created_during_manager_run(&mut self, slot: u16) {
        if let Some(run) = &mut self.active_run {
            if let Some(empty) = run.entries.iter_mut().find(|entry| entry.is_none()) {
                *empty = Some(slot);
            } else {
                run.entries.push(Some(slot));
            }
        }
    }

    pub(crate) fn manager_run_active(&self) -> bool {
        self.active_run.is_some()
    }

    pub(crate) fn fold_manager_run_digest(&self, fold: &mut dyn FnMut(&[u8])) {
        let Some(run) = &self.active_run else { return };
        fold(&(run.cursor as u64).to_le_bytes());
        fold(&[u8::from(run.failed)]);
        fold(&[u8::from(run.current.is_some())]);
        if let Some(id) = run.current {
            fold(&id.index.to_le_bytes());
            fold(&id.generation.to_le_bytes());
        }
        fold(&(run.entries.len() as u64).to_le_bytes());
        for slot in &run.entries {
            fold(&[u8::from(slot.is_some())]);
            if let Some(slot) = slot {
                fold(&slot.to_le_bytes());
            }
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &Actor> {
        self.slots.iter().filter_map(|slot| slot.actor.as_ref())
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut Actor> {
        self.slots.iter_mut().filter_map(|slot| slot.actor.as_mut())
    }

    pub fn get(&self, id: ActorId) -> Option<&Actor> {
        let slot = self.slots.get(usize::from(id.index))?;
        if slot.generation != id.generation {
            return None;
        }
        slot.actor.as_ref()
    }

    pub fn get_mut(&mut self, id: ActorId) -> Option<&mut Actor> {
        let slot = self.slots.get_mut(usize::from(id.index))?;
        if slot.generation != id.generation {
            return None;
        }
        slot.actor.as_mut()
    }

    /// The identity array `character_lookup` searches. Rebuilt on demand from
    /// the slots so there is exactly one copy of the truth.
    fn identities(&self) -> [CharacterIdentity; ACTOR_SLOTS] {
        let mut out = [CharacterIdentity::default(); ACTOR_SLOTS];
        for (index, slot) in self.slots.iter().enumerate() {
            if let (Some(entry), Some(actor)) = (out.get_mut(index), slot.actor.as_ref()) {
                *entry = CharacterIdentity {
                    number: actor.number,
                    packed: actor.packed,
                };
            }
        }
        out
    }

    /// The slot search alone, for a number that is already an actor number.
    /// A script's number goes through `World::find_character`, which gives
    /// [`Self::find_resolving`] GetCharacterClass2's 99xx pass.
    pub fn find(&self, number: u32, variant: u32) -> Option<ActorId> {
        self.find_resolving(number, variant, Ok)
    }

    /// CCharacterManager::GetCharacterClass2 (USA 280EB0..280F88): zero finds
    /// nothing, a number of 9900 or more is resolved again through
    /// `resolve_common`, the global GetAbstractionCharacterNumber
    /// (280EF0..280EFC, 2A88F0), then the slots are searched by number and the
    /// variant's low byte.
    pub fn find_resolving(
        &self,
        number: u32,
        variant: u32,
        resolve_common: impl FnOnce(u32) -> io::Result<u32>,
    ) -> Option<ActorId> {
        let identities = self.identities();
        let index = character_lookup::find_character(
            &identities,
            number as i32,
            variant,
            None,
            0xff,
            resolve_common,
        )
        .ok()
        .flatten()?;
        self.id_at(index)
    }

    /// The first live actor with this number, whatever its variant
    /// (`mask == 0`, the wildcard the manager uses internally).
    pub fn find_any_variant(&self, number: u32) -> Option<ActorId> {
        let identities = self.identities();
        let index = character_lookup::find_character(&identities, number as i32, 0, None, 0, Ok)
            .ok()
            .flatten()?;
        self.id_at(index)
    }

    fn id_at(&self, index: usize) -> Option<ActorId> {
        let slot = self.slots.get(index)?;
        slot.actor.as_ref().map(|actor| actor.id)
    }

    pub fn id_at_index(&self, index: usize) -> Option<ActorId> {
        self.id_at(index)
    }

    pub fn run_display_manager(&mut self) {
        for slot in &mut self.slots {
            if let Some(actor) = slot.actor.as_mut() {
                actor.run_display_matrix();
            }
        }
    }

    pub fn set_no_render_with_children(&mut self, root: ActorId, value: bool) {
        let mut selected = [false; ACTOR_SLOTS];
        let root_index = usize::from(root.index);
        if self.get(root).is_none() || root_index >= ACTOR_SLOTS {
            return;
        }
        selected[root_index] = true;
        for _ in 0..ACTOR_SLOTS {
            let mut changed = false;
            for index in 0..ACTOR_SLOTS {
                if selected[index] {
                    continue;
                }
                let Some(actor) = self.slots.get(index).and_then(|slot| slot.actor.as_ref()) else {
                    continue;
                };
                let Some(Attachment::CharacterBone { parent, .. }) = actor.attachment else {
                    continue;
                };
                let parent_index = usize::from(parent.index);
                if parent_index < ACTOR_SLOTS
                    && selected[parent_index]
                    && self.get(parent).is_some()
                {
                    selected[index] = true;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        for (index, selected) in selected.into_iter().enumerate() {
            if !selected {
                continue;
            }
            if let Some(actor) = self
                .slots
                .get_mut(index)
                .and_then(|slot| slot.actor.as_mut())
            {
                actor.render.no_render = value;
                actor.render.no_render_with_child = value;
            }
        }
    }

    /// CCharacterManager+0x10: one past the highest occupied slot. Create
    /// raises it to index + 1 (USA 282E40..282E50) and DeleteOneCharacter
    /// recomputes it as the last occupied index + 1 when the top slot goes
    /// (2827C0..282804), so it always equals that bound here.
    fn high_water(&self) -> usize {
        self.slots
            .iter()
            .rposition(|slot| slot.actor.is_some())
            .map_or(0, |index| index + 1)
    }

    pub fn empty_variant(&self, number: u32, initial: u32, mask: u32) -> io::Result<u32> {
        let identities = self.identities();
        character_lookup::empty_variant(&identities, number, initial, mask, Ok)
    }

    pub fn create(
        &mut self,
        number: u32,
        packed: u32,
        file: Option<CharacterFile>,
        tick: u64,
    ) -> io::Result<CreateOutcome> {
        let identities = self.identities();
        // GetCharacterClass2 (USA 282DD4) scans to the manager's high-water
        // mark at +0x10, not the live count: after a lower slot is deleted a
        // duplicate above `live` is still found.
        let outcome =
            character_lookup::creation_slot(&identities, self.high_water(), number, packed)?;
        match outcome {
            CharacterCreationSlot::InvalidNumber => Ok(CreateOutcome::InvalidNumber),
            CharacterCreationSlot::Full => Ok(CreateOutcome::Full),
            CharacterCreationSlot::Duplicate(index) => self
                .id_at(index)
                .map(CreateOutcome::Existing)
                .ok_or_else(|| io::Error::other("duplicate slot holds no actor")),
            CharacterCreationSlot::Free(index) => {
                let Some(slot) = self.slots.get_mut(index) else {
                    return Err(io::Error::other("free slot outside the character array"));
                };
                slot.generation = slot.generation.wrapping_add(1);
                let id = ActorId {
                    index: u16::try_from(index).map_err(io::Error::other)?,
                    generation: slot.generation,
                };
                slot.actor = Some(Actor {
                    id,
                    halt_mask: 0,
                    run_priority: 0,
                    number,
                    packed,
                    file,
                    data_attached: false,
                    modelling_selector: None,
                    model_load: ModelLoadState::Idle,
                    shared_model_load: None,
                    model_facts: ModelFacts::Unresolved,
                    attributes: None,
                    default_rotation_speed: None,
                    movement_angle_limit: None,
                    interaction_bounds: None,
                    placement: Placement::default(),
                    rotate_target: None,
                    rotate: crate::movement::CharacterRotate::new(Placement::default().posture),
                    render: RenderState::default(),
                    camera_fade: crate::character_display::CameraFade::default(),
                    auto_rate: crate::auto_rate::CharaAutoRate::default(),
                    animation_speed_from_differ: Default::default(),
                    walking_distance: 0.0,
                    camera_walk: None,
                    attachment: None,
                    attachment_serial: 0,
                    anim: CharacterAnim::new(),
                    animation_sets: [None; ANIMATION_SLOTS],
                    animation: ActorAnimation::default(),
                    equipped: Vec::new(),
                    equipment_item: None,
                    event_entered: false,
                    status_bit1: false,
                    event_leave_hold: false,
                    kick_contact: false,
                    kick_requested: false,
                    field_effect: false,
                    reaction_disabled: false,
                    event_leave_paused: false,
                    action: None,
                    script_parameters: [0; 5],
                    script_character_array: Vec::new(),

                    head_look: HeadLook::init_param(),
                    look_attributes: None,
                    head_look_output: HeadLookOutput::new(),
                    overrides: NodeOverrides::with_capacity(
                        crate::head_look::MAX_JOINTS,
                        crate::head_look::MAX_JOINTS,
                    ),
                    billboards: crate::node_billboard::NodeBillboardState::default(),
                    movement: CharacterMove::new(),
                    fall: None,
                    fall_character_bits: 0,
                    collision_present: false,
                    collision_generation: 0,
                    option_present: false,
                    option_qualified: true,
                    movement_motion_unresolved: false,
                    floor: FloorFollow::default(),
                    ground_airborne_mask: 0,
                    ground_navigator_pulse: false,
                    ground_effect_warmup: 0,
                    ground_effect_enabled: false,
                    ground_water: None,
                    collision_override: false,
                    collision_stash: 0,
                    face: FaceState::default(),
                    waves: None,
                    eye_uv_output: None,
                    dynamics: None,
                    dynamics_asked: false,
                    dynamics_overrides: 0,
                    dynamics_applied: 0,
                    dynamics_blend_serial: 0,
                    dynamics_blend_frames: 0.0,
                    floor_hit: false,
                    floor_regrounded: false,
                    created_tick: tick,
                    display_world: None,
                    handler_made: None,
                    clone_of: None,
                    clone_next: None,
                    specified_camera: None,
                    scissor: None,
                    bustup_offsets: None,
                    fog: true,
                    fix_objects: None,
                    // CHierarchicalObject::CHierarchicalObject 1CF054: 0x10.
                    root_draw_flags_6c: 0,
                    root_visibility_200: 1.0,
                    clip_out_list: None,
                });
                self.live = self.live.saturating_add(1);
                self.creation_order
                    .push(u16::try_from(index).map_err(io::Error::other)?);
                self.created_during_manager_run(id.index);
                Ok(CreateOutcome::Created(id))
            }
        }
    }

    pub fn create_clone(
        &mut self,
        source: ActorId,
        flags: u32,
        id: u32,
        tick: u64,
    ) -> io::Result<CloneOutcome> {
        // A typed unsupported child binding must not leave a half-built parent
        // or consume slot generations. Creation is infrequent; Run never takes
        // this transaction snapshot.
        let before = self.clone();
        match self.create_clone_inner(source, flags, id, tick) {
            Ok(outcome) => Ok(outcome),
            Err(error) => {
                *self = before;
                Err(error)
            }
        }
    }

    fn create_clone_inner(
        &mut self,
        source: ActorId,
        flags: u32,
        id: u32,
        tick: u64,
    ) -> io::Result<CloneOutcome> {
        let Some(origin) = self.get(source) else {
            return Ok(CloneOutcome::NoSource);
        };

        if !origin.data_attached {
            return Ok(CloneOutcome::NoModel);
        }

        if origin.clone_of.is_some() {
            return Ok(CloneOutcome::SourceIsClone);
        }
        let number = origin.number;
        let packed = self.empty_variant(number, id, 0xff)?;

        let Some(index) = self.slots.iter().position(|slot| slot.actor.is_none()) else {
            return Ok(CloneOutcome::Full);
        };
        let mut actor = self
            .get(source)
            .ok_or_else(|| io::Error::other("clone source vanished"))?
            .clone();
        let source_animation = actor.animation.clone();
        let source_main = actor.anim.running().and(source_animation.clip);
        let source_sub = source_animation
            .sub
            .running()
            .and(source_animation.sub_clip);
        let source_no_render = actor.render.no_render;
        let Some(slot) = self.slots.get_mut(index) else {
            return Err(io::Error::other("free slot outside the character array"));
        };
        slot.generation = slot.generation.wrapping_add(1);
        let clone_id = ActorId {
            index: u16::try_from(index).map_err(io::Error::other)?,
            generation: slot.generation,
        };
        actor.id = clone_id;
        actor.packed = packed;
        actor.created_tick = tick;
        // A clone (+0x50 set) gets no clip-out record: MakeClipOutList
        // returns at once for it (USA 291EB4..291EC0).
        actor.clip_out_list = None;
        actor.render.clip_out = false;
        actor.clone_of = Some(source);
        actor.shared_model_load = None; // Native clones do not own shared file counts.
        actor.model_load = ModelLoadState::Idle;

        actor.animation_speed_from_differ = Default::default();
        actor.walking_distance = 0.0;
        actor.animation.clone_source = Some(source);
        actor.animation.clone_next = None;
        actor.animation.clone_controller_serials = None;
        actor.animation.reset_raw_proxy_constructor();

        actor.animation.precreated_sources = Default::default();
        actor.animation.loaded_sources = Default::default();
        // The clone's own CMotionSwitchData starts with null attributes (2BBE3C).
        actor.animation.motion_attributes = Default::default();

        actor.animation.collision_fields =
            crate::animation_precreate::collision::CollisionRuntimeState::null_handler();
        actor.anim = CharacterAnim::new();
        actor.anim.clear_clone_differ_defaults(); // CreateCloneCharacter298FE0..90 clears91 bits0/1.
        actor.animation.publication_flags_91.clear_clone_bits();
        actor.anim.set_data_attached(); // Clone has its own attached handler (+00), despite no request clock.
        actor.animation.sub = crate::complement::SubAnimation::new();
        actor.animation.script = crate::animation_script::AnimationScript::default();

        if let Some(colours) = actor.animation.colours.as_mut() {
            colours.name_cursor = 0;
        }
        actor
            .animation
            .prepare_clone_bindings(&source_animation, source_main, source_sub)
            .map_err(|reason| {
                crate::accuracy::UnsupportedBehavior::new(
                    "AM11",
                    format!("clone construction: {reason}"),
                    tick,
                )
                .into_error()
            })?;

        let source_rate_records = actor.auto_rate.active_record_targets();
        if !source_rate_records.is_empty() {
            let colours = actor.animation.colours.as_ref().ok_or_else(|| {
                crate::accuracy::UnsupportedBehavior::new(
                    "AM04",
                    "AutoRate clone has named records without a model handler",
                    tick,
                )
                .into_error()
            })?;
            let mapping = colours
                .clone_auto_rate_node_mapping(&source_rate_records)
                .map_err(|reason| {
                    crate::accuracy::UnsupportedBehavior::new(
                        "AM04",
                        format!("AutoRate clone target: {reason}"),
                        tick,
                    )
                    .into_error()
                })?;
            actor
                .auto_rate
                .rebind_named_for_clone(&mapping)
                .map_err(|reason| {
                    crate::accuracy::UnsupportedBehavior::new(
                        "AM04",
                        format!("AutoRate clone record: {reason}"),
                        tick,
                    )
                    .into_error()
                })?;
        }

        actor.action = None;

        actor.movement = CharacterMove::new();
        // Clone callbacks allocate only from a present source row. Move/Fall
        // and Collision start fresh; Option's callback is a no-op.
        actor.fall = actor.fall.as_ref().map(|_| FallController::fresh());
        actor.fall_character_bits = 0;
        actor.collision_generation = u32::from(actor.collision_present);
        if actor.collision_present {
            actor.floor = FloorFollow::default();
        }
        actor.option_present = false;
        actor.option_qualified = true;
        // CharacterClone293D60 copies ordinary effects, leaving +330 null.
        actor.ground_water = None;
        actor.ground_effect_enabled = false;
        actor.ground_effect_warmup = 0;
        actor.ground_airborne_mask = 0;
        actor.ground_navigator_pulse = false;
        actor.run_priority = actor.run_priority.wrapping_add(1);
        actor.clone_next = None;
        // Owned, not shared: the clone starts unparented and unequipped, and
        // its own children are cloned below.
        actor.attachment = None;
        actor.attachment_serial = 0;
        actor.equipped = Vec::new();
        actor.equipment_item = None;
        actor.event_entered = false;

        actor.status_bit1 = false;
        actor.event_leave_hold = false;
        actor.event_leave_paused = false;

        let dynamics_was_asked = actor.dynamics_asked;
        actor.dynamics = match actor.dynamics.take() {
            Some(rig) => Some(Box::new(
                rig.fresh_clone_at_root(crate::dynamics::IDENTITY)?,
            )),
            None => None,
        };
        actor.dynamics_asked = actor.dynamics.is_some() || dynamics_was_asked;
        actor.dynamics_overrides = actor
            .dynamics
            .as_ref()
            .map_or(0, |rig| rig.rig.outputs().len());
        actor.dynamics_applied = actor.dynamics.as_ref().map_or(0, |rig| {
            rig.rig
                .outputs()
                .iter()
                .filter(|output| rig.track_nodes.contains(&Some(output.node)))
                .count()
        });
        actor.dynamics_blend_serial = 0;
        actor.dynamics_blend_frames = 0.0;

        actor.render = RenderState {
            no_render: source_no_render,
            ..RenderState::default()
        };
        actor.specified_camera = None;
        actor.scissor = None;
        actor.fog = true;
        // A new character slot has no CFixObject array (CharacterRelease 284990).
        actor.fix_objects = None;
        // The clone's own +5C is a fresh object; CSsfHandler::Clone 236048
        // binds it as the root without copying the source's +6C.
        actor.root_draw_flags_6c = 0;
        actor.root_visibility_200 = 1.0;
        actor.display_world = None;
        actor.handler_made = None;
        slot.actor = Some(actor);
        self.live = self.live.saturating_add(1);
        self.creation_order
            .push(u16::try_from(index).map_err(io::Error::other)?);
        self.created_during_manager_run(clone_id.index);

        let previous = self.get(source).and_then(|actor| actor.clone_next);
        if let Some(clone) = self.get_mut(clone_id) {
            clone.clone_next = previous;
        }
        if let Some(origin) = self.get_mut(source) {
            origin.clone_next = Some(clone_id);
        }

        let previous = self
            .get(source)
            .and_then(|actor| actor.animation.clone_next);
        self.get_mut(clone_id).unwrap().animation.clone_next = previous;
        self.get_mut(source).unwrap().animation.clone_next = Some(clone_id);
        let mut children = Vec::new();

        if flags & CLONE_WITH_CHILDREN != 0 {
            let attached: Vec<(ActorId, [u8; 16], Placement, Placement)> = self
                .children_native(source)
                .into_iter()
                .filter_map(|id| self.get(id))
                .filter_map(|actor| match actor.attachment {
                    Some(Attachment::CharacterBone {
                        parent,
                        bone,
                        transform,
                    }) if parent == source => {
                        Some((actor.id, bone, actor.placement, transform.local))
                    }
                    _ => None,
                })
                .collect();
            for (child, bone, placement, local) in attached {
                let outcome = self.create_clone_inner(child, flags, id, tick)?;
                if let CloneOutcome::Created(child_clone) = outcome {
                    self.get_mut(child_clone)
                        .ok_or_else(|| io::Error::other("new child clone is no longer live"))?
                        .placement = placement;
                    // CreateCloneCharacter 282C80..282D2C copies the child
                    // handler's position, rotation and scale, its pose in
                    // the parent's node, then AttachParent(flags 0) keeps
                    // them as the clone's local: a held weapon keeps its grip.
                    self.set_attachment_native(
                        child_clone,
                        Some(Attachment::CharacterBone {
                            parent: clone_id,
                            bone,
                            transform: crate::placement::AttachedTransform {
                                local,
                                ..Default::default()
                            },
                        }),
                    )?;
                    children.push(child_clone);
                }
            }
        }
        Ok(CloneOutcome::Created(clone_id))
    }

    /// Every live clone of one source, in slot order.
    pub fn clones_of(&self, source: ActorId) -> impl Iterator<Item = &Actor> {
        self.iter()
            .filter(move |actor| actor.clone_of == Some(source))
    }

    pub(crate) fn animation_clones_of(&self, source: ActorId) -> impl Iterator<Item = &Actor> {
        let mut next = self
            .get(source)
            .and_then(|actor| actor.animation.clone_next);
        let mut remaining = ACTOR_SLOTS;
        std::iter::from_fn(move || {
            if remaining == 0 {
                return None;
            }
            remaining -= 1;
            let actor = self.get(next?)?;
            next = actor.animation.clone_next;
            Some(actor)
        })
    }

    /// DetachData2A59C8..2A5A18 ignores the slot mask for a clone.
    /// This literal source-head store is not a predecessor-search unlink.
    pub(crate) fn detach_clone_animation(&mut self, id: ActorId) -> bool {
        let Some(actor) = self.get(id) else {
            return false;
        };
        let Some(source) = actor.animation.clone_source else {
            return false;
        };
        let next = actor.animation.clone_next;
        if let Some(origin) = self.get_mut(source) {
            origin.animation.clone_next = next;
        }
        let state = &mut self.get_mut(id).unwrap().animation;
        state.clear_controller_lifetime(false);
        state.clear_controller_lifetime(true);
        state.clone_source = None;
        state.clone_next = None;
        state.clone_controller_serials = None;
        true
    }

    pub(crate) fn clone_deletion_order(&self, id: ActorId) -> Vec<ActorId> {
        let mut chain = Vec::new();
        let mut next = Some(id);
        while let Some(current) = next {
            if chain.contains(&current) {
                break;
            } // corrupt host state, not a native cycle claim
            let Some(actor) = self.get(current) else {
                break;
            };
            chain.push(current);
            next = actor.clone_next;
        }
        chain.reverse();
        chain
    }

    /// Free a slot. The generation is bumped so every outstanding [`ActorId`]
    /// for the old occupant stops resolving at this instant, deterministically
    /// and without a collector.
    pub fn remove(&mut self, id: ActorId) -> bool {
        let Some(actor) = self.get(id) else {
            return false;
        };
        let source = actor.clone_of;
        let next = actor.clone_next;
        // Character::DetachData2A23F8..2424, separate from animation detach.
        // Keep the literal source-head store; do not repair a predecessor.
        if let Some(origin) = source.and_then(|source| self.get_mut(source)) {
            origin.clone_next = next;
        }
        self.detach_clone_animation(id);
        let Some(slot) = self.slots.get_mut(usize::from(id.index)) else {
            return false;
        };
        if slot.generation != id.generation || slot.actor.is_none() {
            return false;
        }
        slot.actor = None;
        slot.generation = slot.generation.wrapping_add(1);
        if let Some(run) = &mut self.active_run {
            for entry in &mut run.entries {
                if *entry == Some(id.index) {
                    *entry = None;
                }
            }
        }
        self.live = self.live.saturating_sub(1);
        self.creation_order.retain(|index| *index != id.index);
        // Anything parented to the removed actor loses its parent rather than
        // keeping a dangling one; the generation check would already refuse it.
        for slot in &mut self.slots {
            if let Some(actor) = slot.actor.as_mut()
                && matches!(
                    actor.attachment,
                    Some(Attachment::CharacterBone { parent, .. }) if parent == id
                )
            {
                actor.attachment = None;
                actor.attachment_serial = 0;
            }
        }
        true
    }

    /// Slot indices in creation order, for reporting only.
    pub fn creation_order(&self) -> &[u16] {
        &self.creation_order
    }

    /// Everything this store retains: the whole 196-slot array — occupied or
    /// not, because it is allocated in full at construction and never shrinks —
    /// the creation-order list, and every live actor's owned buffers.
    ///
    /// Sizes are capacity-based, so the figure is what the allocator is holding
    /// rather than what is currently addressed. It excludes
    /// `size_of::<ActorStore>()` itself: the store is inline in
    /// [`crate::checkpoint::WorldState`], which charges that.
    pub fn retained_bytes(&self) -> usize {
        self.slots.capacity() * std::mem::size_of::<Slot>()
            + self.creation_order.capacity() * std::mem::size_of::<u16>()
            + self.active_run.as_ref().map_or(0, |run| {
                run.entries.capacity() * std::mem::size_of::<Option<u16>>()
            })
            + self.iter().map(Actor::retained_bytes).sum::<usize>()
    }
}

#[cfg(test)]
#[path = "../tests/unit/actors/clone_tests.rs"]
mod clone_tests;

#[cfg(test)]
#[path = "../tests/unit/actors/active_manager_run_tests.rs"]
mod active_manager_run_tests;

#[cfg(test)]
#[path = "../tests/unit/actors/fall_lifetime_tests.rs"]
mod fall_lifetime_tests;
