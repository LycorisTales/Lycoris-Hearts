//! Battle plugins attached to the existing field actor and animation owners.
use super::battle_formation::BattleFormationRuntime;
use super::*;
use crate::combat::{
    action::{
        ActionAnimationEvent, ActionCatalog, ActionEffect, ActionFrameFacts, ActionState,
        ApproachStatus, DirectMotionRequest,
    },
    ai::ComThinkEngine,
    character::{BattleCharacter, CharacterParameters},
    collision::{CollisionKind, RuntimeAttack},
    control::{BattleCameraControl, BattleRotationControl, EscapeControl, PadControl},
    damage::DamageStats,
    movement::{MovementKind, MovementResult, MovementState},
    parameters::BattleParameters,
    runtime::{BattleEffect, BattleId, BattleReply},
    setup::BattleOrder,
};
use crate::{character_files::CharacterFileKey, fall_control::MotionGroupRequest};
use crate::{complement::AnimationRequest, placement::Posture};
use crate::{
    interpreter::Interpreter,
    model_resources::{Key, SourceLocator},
    rng::EngineRandom,
};
use std::collections::BTreeMap;
#[path = "battle_parameter_state.rs"]
mod parameter_state;
pub use parameter_state::RetainedBattleParameter;
#[path = "battle_equipment_reload.rs"]
mod equipment_reload;

fn combo_compensation_frames(
    group: &lycoris_formats::apc::ApcGroup,
    combo: [u8; 5],
) -> BTreeMap<(u8, u8), u8> {
    let mut frames = BTreeMap::new();
    let count = usize::from(group.compe_count);
    let table = group.compe_frames();
    if count == 0 {
        return frames;
    }
    let motion = |id: u8| {
        25u8.wrapping_add(50u8.wrapping_mul(id / 10))
            .wrapping_add(id % 10)
    };
    for previous in 0..5 {
        for next in 0..5 {
            let a = combo[previous];
            let b = combo[next];
            if a == 255 || b == 255 {
                continue;
            }
            if let (Some(ia), Some(ib)) = (
                table[..count].iter().position(|key| *key == motion(a)),
                table[..count].iter().position(|key| *key == motion(b)),
            ) {
                frames.insert((previous as u8, next as u8), table[(ia + 1) * count + ib]);
            }
        }
    }
    frames
}

#[cfg(test)]
impl World {
    pub(super) fn battle_test_retain_parameter(
        &mut self,
        id: ActorId,
        selected: u16,
    ) -> io::Result<()> {
        self.battle_retain_parameter(id, selected)
    }
    pub(super) fn battle_test_clear_parameter_view(&mut self, id: ActorId) -> io::Result<()> {
        self.battle_clear_parameter_view(id)
    }
    pub(super) fn battle_test_restore_parameter(
        &mut self,
        id: ActorId,
        selected: u16,
    ) -> io::Result<()> {
        self.battle_restore_parameter(id, selected)
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BattlePlugins {
    pub ids: [u16; 6],
    /// Instantiated plugin list, in insertion order, excluding nulls.
    pub cached_ids: [Vec<u16>; 6],
    pub activation_locked: bool,
    /// The character's attached bit; independent of the attachment state machine.
    pub attached: bool,
    /// The attach-request bit, set by a request and consumed by the actor owner.
    pub attach_pending: bool,
    pub attachment: i16,
    pub attack_parameter: i32,
    /// Mod feature `kh2-combo`: Jack's live combo state.
    #[serde(default)]
    pub kh2_combo: Option<crate::combat::kh2_combo::State>,
    /// Mod feature `kh2-combo`: Jack's spells in this battle.
    #[serde(default)]
    pub kh2_magic: Option<Box<crate::combat::kh2_magic::Spells>>,
    /// Mod feature `kh2-combo`: Jack's running limit.
    #[serde(default)]
    pub kh2_limit: Option<Box<crate::combat::kh2_limit::Limit>>,
    /// Mod feature `kh2-combo`: the background tint Jack's limit put on,
    /// until it has faded back after the limit.
    #[serde(default)]
    pub kh2_tint: Option<crate::combat::kh2_limit::Tint>,
    /// Mod feature `kh2-combo`: Jack's battle command menu.
    #[serde(default)]
    pub kh2_menu: Option<Box<crate::combat::kh2_menu::Menu>>,
    /// Mod feature `kh2-combo`: the stop Jack's limit puts on an enemy as it
    /// starts, in Runs left counting the Run that lets it go; 0 when none
    /// holds it.
    #[serde(default)]
    pub kh2_stop: u8,
    pub attack_slot: u16,
    pub attack_keys: [u8; 3],
    /// The shot parameter's capture of the creator's resolved animation/set number.
    pub shot_attack_motion: u8,
    /// The standard parameter's remap of an authored animation to another APC set.
    pub attack_bypass: [u8; 2],
    pub catalog: ActionCatalog,
    pub pad: Option<PadControl>,
    pub movement: MovementState,
    pub camera: Option<BattleCameraControl>,
    pub rotation: BattleRotationControl,
    pub ai: Option<ComThinkEngine>,
    pub ai_aux: super::battle_ai::BattleAiAux,
    pub leader_status_owner: Option<ActorId>,
    pub escape: Option<EscapeControl>,
    pub modes: [u32; 6],
    pub control_halt_masks: BTreeMap<u16, u8>,
    pub loader_started: bool,
    /// The loader's reload task; independent of halted character Process.
    pub loader_reload_pending: bool,
    pub loader_status: u8,
    pub loader_animation_type: u8,
    pub loader_animation_lists: [u16; 2],
    pub loader_action_stage: u8,
    pub loader_action_number: u16,
    pub move_variant_attributes: [u8; 4],
    pub motion_attributes_ready: bool,
    pub parameter_status: u8,
    pub action_status: u8,
    /// The standard/shot collision status; the base collision reports ready (4).
    pub collision_status: u8,
    /// Set by the selected collision's model-changed hook.
    pub collision_model_changed: bool,
    pub parameter_alias: Option<ActorId>,
    /// Param401/402 return zero from Deactivate and retain separate objects.
    pub retained_parameters: BTreeMap<u16, RetainedBattleParameter>,
    pub item_attacks: Option<Vec<RuntimeAttack>>,
    pub item_target: Option<ActorId>,
    pub tactics_attack_id: Option<u32>,
    pub runtime_set_flag: u8,
    pub runtime_set_flags: BTreeMap<u8, u8>,
    pub pending_scripts: Vec<u16>,
    pub pending_conversations: Vec<u16>,
    pub approach_result: ApproachStatus,
    pub direction_difference: f32,
    pub struggle: f32,
    pub animation_counter: f32,
    pub animation_counter_valid: bool,
    pub battle_start_hooked: bool,
    pub motion_kinds: BTreeMap<u8, u8>,
    /// The motion controller's flags; default root position and rotation reflection.
    pub motion_flags: u16,
    /// The motion controller's slot, independent of the slot script Ez calls select.
    pub motion_slot: u8,
    /// The motion controller's stored group request. Setting it only stores
    /// the request; Process consumes it before publishing the ordinary idle row.
    pub pending_motion_group: Option<MotionGroupRequest>,
    pub observed_motion_serial: u64,
    pub observed_direct_count: u32,
    pub bend_stiffness: [f32; 3],
    pub bend_replay_time: f32,
    pub freeze_saved_frame: f32,
    pub native_motion_kind: u8,
    pub grab_connection: Option<BattleGrabConnection>,
    pub grab_restore_follow: bool,
    /// The standard action holds the sign-aura class until its conditions
    /// stop holding or the action plugin is destroyed.
    pub full_volty_aura: Option<ActorId>,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BattleGrabConnection {
    pub target: ActorId,
    pub offset: [f32; 3],
    pub controller: Option<u32>,
    pub time: f32,
}

impl Default for BattlePlugins {
    fn default() -> Self {
        Self {
            ids: [0x100, 0x200, 0x300, 0x400, 0x500, 0x600],
            cached_ids: std::array::from_fn(|_| Vec::new()),
            activation_locked: false,
            attached: false,
            attach_pending: false,
            attachment: 0,
            attack_parameter: -1,
            kh2_combo: None,
            kh2_magic: None,
            kh2_limit: None,
            kh2_tint: None,
            kh2_menu: None,
            kh2_stop: 0,
            attack_slot: 0,
            attack_keys: [0; 3],
            shot_attack_motion: 0,
            attack_bypass: [0; 2],
            catalog: ActionCatalog::default(),
            pad: None,
            movement: MovementState::default(),
            camera: None,
            rotation: BattleRotationControl::default(),
            ai: None,
            ai_aux: super::battle_ai::BattleAiAux::default(),
            leader_status_owner: None,
            escape: None,
            modes: [0; 6],
            control_halt_masks: BTreeMap::new(),
            loader_started: false,
            loader_reload_pending: false,
            loader_status: 4,
            loader_animation_type: 0,
            loader_animation_lists: [0; 2],
            loader_action_stage: 3,
            loader_action_number: 0,
            move_variant_attributes: [0; 4],
            motion_attributes_ready: false,
            parameter_status: 4,
            action_status: 4,
            collision_status: 4,
            collision_model_changed: false,
            parameter_alias: None,
            retained_parameters: BTreeMap::new(),
            item_attacks: None,
            item_target: None,
            tactics_attack_id: None,
            runtime_set_flag: 0,
            runtime_set_flags: BTreeMap::new(),
            pending_scripts: Vec::new(),
            pending_conversations: Vec::new(),
            approach_result: ApproachStatus::Moving,
            direction_difference: 0.0,
            struggle: 0.0,
            animation_counter: 0.0,
            animation_counter_valid: false,
            battle_start_hooked: false,
            motion_kinds: BTreeMap::new(),
            motion_flags: 6,
            motion_slot: 0,
            pending_motion_group: None,
            observed_motion_serial: 0,
            observed_direct_count: 0,
            bend_stiffness: [0.0; 3],
            bend_replay_time: 0.0,
            freeze_saved_frame: 0.0,
            native_motion_kind: 0,
            grab_connection: None,
            grab_restore_follow: false,
            full_volty_aura: None,
        }
    }
}

impl BattlePlugins {
    /// Whether the selected move plugin is moving; inactive request caches
    /// cannot override the base move plugin (0x500), which always answers yes.
    pub(super) fn selected_move_is_moving(&self) -> io::Result<bool> {
        match self.ids[4] {
            0x500 => Ok(true),
            0x501 | 0x502 => Ok(self.movement.is_moving()),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "battle action has an unknown movement plugin",
            )),
        }
    }
    /// The action process queries the selected move plugin in this order:
    /// moving first, then the stop status only after movement has stopped.
    /// Move start/stop preserve the result word, so that word alone does not
    /// describe an active request.
    fn action_approach_status(&self) -> io::Result<ApproachStatus> {
        if self.selected_move_is_moving()? {
            return Ok(ApproachStatus::Moving);
        }
        Ok(if self.movement.result == MovementResult::Arrived {
            ApproachStatus::Arrived
        } else {
            // Explicit StopMove retains -1; it cannot become arrival.
            ApproachStatus::Failed
        })
    }
    /// The standard parameter's attack lookup reads the bypass set for the
    /// bypassed animation, so a prayer's (14, id) bypass also redirects the
    /// action's own motion-14 reads, e.g. the cast script.
    fn action_catalog(&self) -> ActionCatalog {
        let mut catalog = self.catalog.clone();
        let [motion, set] = self.attack_bypass;
        if self.ids[3] == 0x401 && motion != set {
            match catalog.attacks.get(&set).copied() {
                Some(properties) => catalog.attacks.insert(motion, properties),
                None => catalog.attacks.remove(&motion),
            };
        }
        catalog
    }
    /// The action tests the avert status's bit 0, for character avoidance.
    /// Landscape-only avoidance sets bit1 and resets the abandonment timer.
    fn action_detouring(&self) -> io::Result<bool> {
        match self.ids[4] {
            // The base move plugin's avert status is 0, irrespective of caches.
            0x500 => Ok(false),
            0x501 | 0x502 => Ok(self.movement.detour_count & 1 != 0),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "battle action has an unknown movement plugin",
            )),
        }
    }
    pub fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Option<ActorId>>()
            + self.catalog.motions.len() * std::mem::size_of::<u8>()
            + self.catalog.pose_motions.len() * std::mem::size_of::<u8>()
            + self.catalog.attacks.len()
                * std::mem::size_of::<(u8, crate::combat::action::AttackProperties)>()
            + self.catalog.compensation_frames.len() * std::mem::size_of::<((u8, u8), u8)>()
            + self.ai.as_ref().map_or(0, ComThinkEngine::retained_bytes)
            + self.ai_aux.retained_bytes()
            + self
                .cached_ids
                .iter()
                .map(|ids| ids.capacity() * 2)
                .sum::<usize>()
            + self.motion_kinds.len() * std::mem::size_of::<(u8, u8)>()
            + self.runtime_set_flags.len() * std::mem::size_of::<(u8, u8)>()
            + self.control_halt_masks.len() * std::mem::size_of::<(u16, u8)>()
            + self
                .retained_parameters
                .values()
                .map(RetainedBattleParameter::retained_bytes)
                .sum::<usize>()
            + self.pending_scripts.capacity() * std::mem::size_of::<u16>()
            + self.pending_conversations.capacity() * std::mem::size_of::<u16>()
            + self.item_attacks.as_ref().map_or(0, |attacks| {
                attacks.capacity() * std::mem::size_of::<RuntimeAttack>()
                    + attacks
                        .iter()
                        .map(|attack| {
                            attack.add_effects.capacity()
                                * std::mem::size_of::<lycoris_formats::apc::ApcAddEffect>()
                        })
                        .sum::<usize>()
            })
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for id in self.ids {
            fold(u32::from(id));
        }
        for ids in &self.cached_ids {
            fold(ids.len() as u32);
            for id in ids {
                fold(u32::from(*id));
            }
        }
        self.rotation.fold_digest(fold);
        fold(self.animation_counter.to_bits());
        fold(u32::from(self.animation_counter_valid));
        fold(u32::from(self.battle_start_hooked));
        fold(self.observed_motion_serial as u32);
        fold((self.observed_motion_serial >> 32) as u32);
        fold(self.observed_direct_count);
        fold(self.motion_kinds.len() as u32);
        for (motion, kind) in &self.motion_kinds {
            fold(u32::from(*motion));
            fold(u32::from(*kind));
        }
        fold(self.runtime_set_flags.len() as u32);
        for (motion, flag) in &self.runtime_set_flags {
            fold(u32::from(*motion));
            fold(u32::from(*flag));
        }
        for value in self.bend_stiffness {
            fold(value.to_bits());
        }
        fold(self.bend_replay_time.to_bits());
        fold(self.freeze_saved_frame.to_bits());
        fold(u32::from(self.motion_flags));
        fold(u32::from(self.motion_slot));
        fold(u32::from(self.pending_motion_group.is_some()));
        if let Some(request) = self.pending_motion_group {
            fold(u32::from(request.motion));
            fold(u32::from(request.group));
            fold(u32::from(request.priority));
            fold(request.speed.to_bits());
            fold(u32::from(request.flags));
        }
        fold(u32::from(self.native_motion_kind));
        fold(u32::from(self.grab_restore_follow));
        crate::combat::character::fold_actor(self.full_volty_aura, fold);
        fold(u32::from(self.grab_connection.is_some()));
        if let Some(grab) = self.grab_connection {
            crate::combat::character::fold_actor(Some(grab.target), fold);
            for value in grab.offset {
                fold(value.to_bits());
            }
            fold(grab.controller.unwrap_or(u32::MAX));
            fold(grab.time.to_bits());
        }
        if let Some(state) = &self.kh2_combo {
            state.fold_digest(fold);
        }
        if let Some(spells) = &self.kh2_magic {
            spells.fold_digest(fold);
        }
        if let Some(limit) = &self.kh2_limit {
            limit.fold_digest(fold);
        }
        if let Some(tint) = &self.kh2_tint {
            fold(0x4b32_5449);
            tint.fold_digest(fold);
        }
        if let Some(menu) = &self.kh2_menu {
            menu.fold_digest(fold);
        }
        if self.kh2_stop != 0 {
            fold(0x4b32_5354);
            fold(u32::from(self.kh2_stop));
        }
        for value in [
            u32::from(self.activation_locked),
            u32::from(self.attached),
            u32::from(self.attach_pending),
            self.attachment as u32,
            self.attack_parameter as u32,
            u32::from(self.attack_slot),
            self.approach_result as u32,
            self.direction_difference.to_bits(),
            self.struggle.to_bits(),
        ] {
            fold(value);
        }
        for key in self.attack_keys {
            fold(u32::from(key));
        }
        fold(u32::from(self.shot_attack_motion));
        fold(u32::from(self.attack_bypass[0]));
        fold(u32::from(self.attack_bypass[1]));
        fold(self.catalog.motions.len() as u32);
        for motion in &self.catalog.motions {
            fold(u32::from(*motion));
        }
        fold(self.catalog.pose_motions.len() as u32);
        for motion in &self.catalog.pose_motions {
            fold(u32::from(*motion));
        }
        fold(self.catalog.playing_motion.map_or(256, u32::from));
        for (motion, properties) in &self.catalog.attacks {
            for value in [
                u32::from(*motion),
                u32::from(properties.class),
                u32::from(properties.target_filter),
                u32::from(properties.script),
            ] {
                fold(value);
            }
        }
        for ((previous, next), frame) in &self.catalog.compensation_frames {
            for value in [u32::from(*previous), u32::from(*next), u32::from(*frame)] {
                fold(value);
            }
        }
        fold(u32::from(self.pad.is_some()));
        if let Some(pad) = &self.pad {
            pad.fold_digest(fold);
        }
        self.movement.fold_digest(fold);
        fold(u32::from(self.camera.is_some()));
        if let Some(camera) = &self.camera {
            camera.fold_digest(fold);
        }
        fold(u32::from(self.ai.is_some()));
        if let Some(ai) = &self.ai {
            ai.fold_digest(&mut *fold);
        }
        self.ai_aux.fold_digest(fold);
        crate::combat::character::fold_actor(self.leader_status_owner, fold);
        fold(u32::from(self.escape.is_some()));
        if let Some(escape) = &self.escape {
            escape.fold_digest(fold);
        }
        for mode in self.modes {
            fold(mode);
        }
        fold(self.control_halt_masks.len() as u32);
        for (id, mask) in &self.control_halt_masks {
            fold(u32::from(*id));
            fold(u32::from(*mask));
        }
        for value in [
            u32::from(self.loader_started),
            u32::from(self.loader_reload_pending),
            u32::from(self.loader_status),
            u32::from(self.loader_animation_type),
            u32::from(self.parameter_status),
            u32::from(self.action_status),
            u32::from(self.collision_status),
            u32::from(self.collision_model_changed),
            u32::from(self.runtime_set_flag),
        ] {
            fold(value);
        }
        for list in self.loader_animation_lists {
            fold(u32::from(list));
        }
        fold(u32::from(self.loader_action_stage));
        fold(u32::from(self.loader_action_number));
        fold(u32::from(self.motion_attributes_ready));
        for attribute in self.move_variant_attributes {
            fold(u32::from(attribute));
        }
        crate::combat::character::fold_actor(self.parameter_alias, fold);
        fold(self.retained_parameters.len() as u32);
        for (id, state) in &self.retained_parameters {
            fold(u32::from(*id));
            state.fold_digest(fold);
        }
        crate::combat::character::fold_actor(self.item_target, fold);
        fold(self.tactics_attack_id.unwrap_or(u32::MAX));
        fold(u32::from(self.item_attacks.is_some()));
        if let Some(attacks) = &self.item_attacks {
            fold(attacks.len() as u32);
            for attack in attacks {
                attack.fold_digest(fold);
            }
        }
        for queue in [&self.pending_scripts, &self.pending_conversations] {
            fold(queue.len() as u32);
            for value in queue {
                fold(u32::from(*value));
            }
        }
    }
}

/// A stand is refused when its floor query accepted nothing or met a floor
/// marked 0x40 or 0x80. Before any query the background holds a rejection.
fn stand_floor_refused(payload: Option<super::fall_ground::BackgroundPayload>) -> bool {
    let payload = payload.unwrap_or(super::fall_ground::BackgroundPayload::reset(true));
    !payload.accepted() || payload.words_1430_145f[0] & 0xc0 != 0
}

fn absent(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Deleting a battle character notifies every other slot of the character
/// array, ascending, skipping the deleted slot.
fn deletion_notification_order(characters: &[BattleCharacter], deleted: ActorId) -> Vec<ActorId> {
    let mut others: Vec<ActorId> = characters
        .iter()
        .map(|character| character.actor)
        .filter(|actor| *actor != deleted)
        .collect();
    others.sort_by_key(|actor| actor.index);
    others
}

/// The shared Random for deletion callbacks: the caller's stream, else the
/// session interpreter's.
fn deletion_stream<'a>(
    random: &'a mut Option<&mut EngineRandom>,
    interpreter: &'a mut Option<&mut Interpreter>,
) -> Option<&'a mut EngineRandom> {
    if let Some(random) = random.as_deref_mut() {
        return Some(random);
    }
    interpreter
        .as_deref_mut()
        .map(|interpreter| &mut interpreter.random)
}

/// The grab start's goal: atan2f of the own - target deltas, the fast
/// sine/cosine, and (0, _, radius) turned by `mula.s`/`madd.s`.
fn suck_goal_plane(start: [f32; 3], radius: f32) -> [f32; 3] {
    use crate::fall_control::ee;
    let yaw = crate::world::fall_ground::atan2f(start[0], start[2]);
    let [cos, sin] = crate::particles::math::fast_sincos(yaw);
    [
        ee::add(ee::mul(0.0, cos), ee::mul(radius, sin)),
        0.0,
        ee::add(ee::mul(0.0, ee::neg(sin)), ee::mul(radius, cos)),
    ]
}

fn missing_deletion_stream() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "battle deletion callbacks need the shared RNG",
    )
}

impl World {
    pub(crate) fn battle_make_character(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut Interpreter>,
        mut order: BattleOrder,
        existing: Option<ActorId>,
    ) -> io::Result<Option<ActorId>> {
        if !self.battle.managers_present {
            return Ok(None);
        }
        let id = if let Some(id) = existing {
            let Some(actor) = self.actors.get(id) else {
                return Ok(None);
            };
            order.character = actor.number;
            order.instance = actor.packed & 255;
            id
        } else if let Some(id) = self.actors.find(order.character, order.instance) {
            id
        } else {
            let file = placement::character_file(order.character, self.build);
            match self
                .actors
                .create(order.character, order.instance & 255, file, self.tick)?
            {
                CreateOutcome::Created(id) => {
                    self.equipment_character_created(id)?;
                    self.stats.actors_created = self.stats.actors_created.saturating_add(1);
                    id
                }
                CreateOutcome::Existing(id) => id,
                CreateOutcome::InvalidNumber | CreateOutcome::Full => return Ok(None),
            }
        };
        if self.battle.character(id).is_some() {
            self.battle_delete_character(assets, interpreter, id, true)?;
        }
        let hero = self
            .session_seed
            .as_ref()
            .map_or(u32::from(self.policy.current_character), |seed| {
                u32::from(seed.state.config.current_character())
            });
        let mut character = BattleCharacter::new(
            id,
            order,
            CharacterParameters {
                hp: 1,
                hp_max: 1,
                damage: DamageStats::base_parameter(),
                volty: 0,
                ailment: 0,
            },
            ActionState::new(
                order.character == hero && order.instance as u8 == 0,
                [0xff; 5],
                0,
            ),
        )?;
        character.attach_status = 4;
        character.hp_writable = false;
        character.volty_enabled = false;
        if character.team == 0 && character.order.character < 2000 {
            character.party_slot = self
                .session_seed
                .as_ref()
                .and_then(|seed| {
                    seed.state
                        .config
                        .party_words()
                        .iter()
                        .take(4)
                        .position(|word| (*word as u16) as u32 == order.character)
                })
                .map(|index| index as u8);
        }
        if let Some(actor) = self.actors.get(id) {
            character.position = actor.local_position().as_array();
            character.yaw = actor.local_posture().yaw;
        }
        self.battle.characters.push(character);
        self.battle.characters.sort_by_key(|c| c.actor.index);
        self.battle.plugins.insert(
            id,
            BattlePlugins {
                // The order's placement word is the AI loader's attachment.
                attachment: order.placement_a,
                ..BattlePlugins::default()
            },
        );
        Ok(Some(id))
    }

    pub(crate) fn battle_activate_plugin(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut Interpreter>,
        id: ActorId,
        plugin: u16,
        mode: u32,
    ) -> io::Result<i32> {
        let group = usize::from(plugin >> 8);
        if !(1..=6).contains(&group) {
            return Ok(-1);
        }
        let index = group - 1;
        let current = self
            .battle
            .plugins
            .get(&id)
            .ok_or_else(|| absent("battle plugin actor absent"))?;
        if current.activation_locked {
            return Ok(-1);
        }
        if current.ids[index] == plugin {
            self.battle_set_plugin_mode(id, index, mode)?;
            return Ok(1);
        }
        let previous = current.ids[index];
        self.battle_deactivate_plugin(assets, interpreter.as_deref_mut(), id, previous)?;
        let current = &self.battle.plugins[&id];
        let fresh = !current.cached_ids[index].contains(&plugin);
        if !matches!(plugin,0x100..=0x104|0x200..=0x201|0x300..=0x301|0x400..=0x402|0x500..=0x502|0x600..=0x602)
        {
            self.battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| absent("battle plugin actor absent"))?
                .ids[index] = (group as u16) << 8;
            return Ok(-1);
        }
        let order = self
            .battle
            .character(id)
            .ok_or_else(|| absent("battle character absent"))?
            .order;
        if group == 4 && !fresh && matches!(plugin, 0x401 | 0x402) {
            self.battle_restore_parameter(id, plugin)?;
        }
        if plugin == 0x401 && fresh {
            if interpreter.is_none() {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "standard parameter initialization needs the shared RNG",
                ));
            }
            let tables = self
                .battle
                .tables
                .clone()
                .ok_or_else(|| absent("standard parameters require prepared battle tables"))?;
            let person = self
                .session_seed
                .as_ref()
                .and_then(|seed| seed.state.people.get(order.character));
            let parameters = BattleParameters::initialize(order, person, &tables)?;
            let character = self
                .battle
                .character_mut(id)
                .ok_or_else(|| absent("battle character absent"))?;
            character.hp = parameters.hp();
            character.hp_max = parameters.hp_max();
            character.hp_writable = true;
            character.damage_stats = parameters.damage_stats();
            character.status_reference = None;
            character.volty.set(i32::from(parameters.volty()));
            character.owned_volty = character.volty;
            character.volty_reference = None;
            character.ailment = parameters.ailment();
            self.battle.parameters.insert(id, parameters);
            // Only team 0xF skips this; every other fresh standard parameter
            // owns an empty tactics user before reaching status 2.
            if order.flags.team() != 0xf {
                self.battle
                    .progression
                    .tactics_users
                    .insert(id, crate::combat::tactics::TacticsUser::default());
            }
            self.battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| absent("battle plugin actor absent"))?
                .parameter_status = 2;
            let live = interpreter.as_deref_mut().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "standard parameter initialization needs the shared RNG",
                )
            })?;
            self.battle_parameter_normal_item(id, &mut live.random)?;
        } else if plugin == 0x402 && fresh {
            let Some(owner) = self
                .battle
                .character(id)
                .ok_or_else(|| absent("battle character absent"))?
                .owner
            else {
                self.battle
                    .plugins
                    .get_mut(&id)
                    .ok_or_else(|| absent("battle plugin actor absent"))?
                    .ids[index] = 0x400;
                return Ok(-1);
            };
            if !self
                .battle
                .plugins
                .get(&owner)
                .is_some_and(|plugin| matches!(plugin.ids[3], 0x401 | 0x402))
            {
                return Ok(-1);
            }
            let status_owner = self.battle_own_status_owner(owner)?;
            let Some(mut parameters) = self.battle_status_parameters(status_owner).cloned() else {
                self.battle
                    .plugins
                    .get_mut(&id)
                    .ok_or_else(|| absent("battle plugin actor absent"))?
                    .ids[index] = 0x400;
                return Ok(-1);
            };
            // The shot retains the creator's status parameter and owns no
            // separate pointer to persistent personal data.
            parameters.persistent_person = None;
            let source = self
                .battle
                .character(owner)
                .ok_or_else(|| absent("shot creator absent"))?
                .clone();
            let volty_owner = self.battle_volty_owner(owner)?;
            let current_volty = self.battle_get_volty(owner)?;
            let shot_attack_motion = self.battle_animation_for_attack(owner)?;
            let owner_plugin = self
                .battle
                .plugins
                .get(&owner)
                .cloned()
                .ok_or_else(|| absent("shot creator plugins absent"))?;
            let revisions = self
                .battle_status_revisions(status_owner)
                .ok_or_else(|| absent("shot creator own status revisions absent"))?;
            let retains_own_status = self.battle.plugins[&id]
                .retained_parameters
                .contains_key(&0x401);
            let character = self
                .battle
                .character_mut(id)
                .ok_or_else(|| absent("battle character absent"))?;
            character.hp = 1;
            character.hp_max = 1;
            character.hp_writable = false;
            character.damage_stats = parameters.damage_stats();
            character.status_reference = Some(status_owner);
            character.volty = current_volty;
            if !retains_own_status {
                character.owned_volty = source.owned_volty;
            }
            character.volty_reference = Some(volty_owner);
            character.ailment = if source.ailment == 2 { 2 } else { 0 };
            character.revisions = revisions;
            character.target = source.target;
            self.battle.parameters.insert(id, parameters);
            let destination = self
                .battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| absent("battle plugin actor absent"))?;
            destination.parameter_alias = Some(status_owner);
            destination.leader_status_owner = Some(volty_owner);
            destination.parameter_status = 4;
            destination.attack_slot = if shot_attack_motion == 0 {
                0
            } else {
                owner_plugin.attack_slot
            };
            destination.attack_keys = owner_plugin.attack_keys;
            destination.shot_attack_motion = shot_attack_motion;
            destination.runtime_set_flags = owner_plugin.runtime_set_flags;
            destination.item_attacks = owner_plugin.item_attacks;
        } else if plugin == 0x102 && fresh {
            let destination = self
                .battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| absent("battle AI actor absent"))?;
            // Capture the authored selector at activation. -2 has no engine;
            // -1 has no loader.
            destination.ai_aux.algorithm = u16::try_from(destination.attachment).ok();
            destination.ai_aux.stage = if destination.ai_aux.algorithm.is_some() {
                1
            } else {
                4
            };
        } else if plugin == 0x301 && fresh {
            // The interrupt test queries the active loader's animation type.
            // A script may recreate Action while its loader is already ready.
            let animation_type = self
                .battle
                .plugins
                .get(&id)
                .filter(|p| p.ids[1] == 0x201)
                .map_or(0, |p| p.loader_animation_type);
            let character = self
                .battle
                .character_mut(id)
                .ok_or_else(|| absent("battle character absent"))?;
            let untargetable = character.action.untargetable;
            character.action =
                ActionState::new(character.controlled_hero, [0xff; 5], animation_type);
            // The untargetable byte belongs to the kept parameter object.
            character.action.untargetable = untargetable;
            let destination = self
                .battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| absent("battle plugin actor absent"))?;
            destination.action_status = 2;
            destination.native_motion_kind = 0;
            destination.motion_slot = 0;
        } else if plugin == 0x201 {
            let destination = self
                .battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| absent("battle plugin actor absent"))?;
            destination.loader_started = false;
            destination.loader_reload_pending = false;
            destination.loader_status = 1;
        } else if plugin == 0x101 {
            // Pad control init clears its own lock and releases the attack
            // target lock (without easing, with the announce).
            if fresh {
                self.battle_release_attack_lock(assets, true)?;
            }
            self.battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| absent("battle plugin actor absent"))?
                .pad
                .get_or_insert_with(PadControl::default);
            self.battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| absent("battle plugin actor absent"))?
                .camera
                .get_or_insert_with(BattleCameraControl::default);
        } else if plugin == 0x103 {
            self.battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| absent("battle plugin actor absent"))?
                .escape
                .get_or_insert_with(EscapeControl::default);
            // Activating Escape sets the character's bit 11 (0x800). Jack's
            // item 8 reads it through character parameter 24 before its
            // follow-up.
            self.actors
                .get_mut(id)
                .ok_or_else(|| absent("escape field actor absent"))?
                .fall_character_bits |= 0x800;
        } else if matches!(plugin, 0x601 | 0x602) {
            let character = self
                .battle
                .character_mut(id)
                .ok_or_else(|| absent("battle character absent"))?;
            character.collision.kind = if plugin == 0x602 {
                CollisionKind::Shot
            } else {
                CollisionKind::Character
            };
            character.collision.parameter_owner = Some(id);
            let destination = self.battle.plugins.get_mut(&id).unwrap();
            destination.collision_status = 2;
            destination.collision_model_changed = false;
        } else if matches!(plugin, 0x501 | 0x502) {
            // Standard and flying movement are distinct objects: flying owns
            // avert 350, flying speed 10, height 200, height speed 10. One
            // Move slot is kept, so a selection whose class differs from
            // the kept state is a fresh construction.
            let kind = if plugin == 0x502 {
                MovementKind::Flying
            } else {
                MovementKind::Ground
            };
            let destination = self
                .battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| absent("battle plugin actor absent"))?;
            if fresh || destination.movement.kind != kind {
                destination.movement = MovementState::new(kind);
            }
        }
        let destination = self
            .battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| absent("battle plugin actor absent"))?;
        destination.ids[index] = plugin;
        if plugin & 255 != 0 && !destination.cached_ids[index].contains(&plugin) {
            destination.cached_ids[index].push(plugin);
        }
        if plugin & 255 == 0 {
            match group {
                2 => destination.loader_status = 4,
                3 => destination.action_status = 4,
                4 => destination.parameter_status = 4,
                6 => destination.collision_status = 4,
                _ => {}
            }
        }
        if group == 4 {
            self.battle
                .character_mut(id)
                .ok_or_else(|| absent("battle character absent"))?
                .volty_enabled = matches!(plugin, 0x401 | 0x402);
        }
        self.battle_set_plugin_mode(id, index, mode)?;
        if group == 4 {
            self.battle_sync_shared_volty()?;
            // SE hooks query the newly selected parameter's effect revisions
            // immediately, including cached Standard/Shot objects.
            self.battle_stage_effect_revisions()?;
            self.battle_refresh_current_attack(id)?;
        }
        self.battle_update_attach_status(id)?;
        if plugin == 0x201 {
            self.battle_loader_run(assets, interpreter, id)?;
        }
        Ok(0)
    }

    fn battle_set_plugin_mode(&mut self, id: ActorId, index: usize, mode: u32) -> io::Result<()> {
        let plugin = self
            .battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| absent("plugin mode actor absent"))?;
        if plugin.modes[index] == mode {
            return Ok(());
        }
        let clear_confusion = index == 3 && plugin.ids[index] == 0x402 && matches!(mode, 1 | 2);
        if clear_confusion {
            // The stored APC pointer is released and the shot's local
            // confusion byte cleared before the new mode is published.
            plugin.attack_slot = 0;
            plugin.attack_keys = [0; 3];
            plugin.runtime_set_flags.clear();
        }
        plugin.modes[index] = mode;
        if clear_confusion {
            self.battle
                .character_mut(id)
                .ok_or_else(|| absent("battle character absent"))?
                .ailment = 0;
        }
        Ok(())
    }

    fn battle_deactivate_plugin(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut Interpreter>,
        id: ActorId,
        plugin: u16,
    ) -> io::Result<()> {
        let index = usize::from(plugin >> 8) - 1;
        if plugin == 0x102 {
            // Deactivating clears the AI (without a full reset) before
            // answering 0. The engine remains cached; its exit requests use
            // the same script/random owner as this activation.
            self.battle_ai_function_halt(assets, id, interpreter.as_deref_mut(), None)?;
        }
        if matches!(plugin, 0x401 | 0x402) {
            self.battle_retain_parameter(id, plugin)?;
        }
        if plugin == 0x101 {
            // Pad control deactivation: release the attack target lock, ease
            // an active hit-camera scale back over 24 frames, then retire the
            // tactics announce (window 0x15, message 0x3ED).
            let hit_camera = self
                .battle
                .plugins
                .get(&id)
                .and_then(|state| state.pad.as_ref())
                .is_some_and(PadControl::hit_camera_active);
            self.battle_release_attack_lock(assets, false)?;
            if hit_camera {
                use crate::camera_runtime::{MoveFlags, MoveKind};
                self.camera_system.system.move_camera_etc2(
                    MoveKind::Scale254,
                    MoveFlags(2),
                    -1.0,
                    1.0,
                    24.0,
                );
            }
            self.battle_window_message(0x15, 0x3ED)?;
        }
        if plugin == 0x103 {
            // Deactivating Escape clears only this bit; the Escape object
            // itself remains in the plugin cache.
            self.actors
                .get_mut(id)
                .ok_or_else(|| absent("escape field actor absent"))?
                .fall_character_bits &= !0x800;
        }
        // Deactivating the base, pad, move, flying and both collision
        // plugins returns 1 (deleted). AI, escape and parameters return 0.
        let deleted = plugin & 255 != 0 && !matches!(plugin, 0x102 | 0x103 | 0x401 | 0x402);
        if plugin == 0x301 && deleted {
            let formation = self
                .battle
                .formations
                .managers
                .iter()
                .any(|manager| manager.leader.actor == id);
            let grabbed = self
                .battle
                .character(id)
                .is_some_and(|character| character.action.grab.is_some());
            if formation {
                let live = interpreter.as_deref_mut().ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::Unsupported,
                        "action destructor needs live script and RNG",
                    )
                })?;
                self.battle_end_formation_with_scripts(assets, id, true, live)?;
            }
            self.battle_end_full_volty_aura_with_scripts(assets, interpreter.as_deref_mut(), id)?;
            if grabbed {
                let live = interpreter.as_deref_mut().ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::Unsupported,
                        "action destructor needs live RNG",
                    )
                })?;
                self.battle_suck_end(assets, id, false, &mut live.random)?;
            }
        }
        if plugin == 0x104 && self.battle.progression.navigators.contains_key(&id) {
            let live = interpreter.ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "formation control destructor requires live scripts",
                )
            })?;
            self.battle_navigation_delete_with_scripts(assets, id, live)?;
        }
        if deleted {
            let state = self
                .battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| absent("battle plugin actor absent"))?;
            state.cached_ids[index].retain(|id| *id != plugin);
            state.modes[index] = 0;
            match index {
                0 => {
                    state.pad = None;
                    state.camera = None;
                    state.control_halt_masks.remove(&plugin);
                }
                1 => {
                    state.loader_started = false;
                    state.loader_reload_pending = false;
                    state.loader_status = 4;
                    state.loader_action_stage = 3;
                }
                2 => {
                    state.action_status = 4;
                    state.motion_kinds.clear();
                    state.pending_motion_group = None;
                    state.bend_replay_time = 0.0;
                }
                4 => {
                    state.movement = MovementState::default();
                    state.approach_result = ApproachStatus::Moving;
                }
                5 => {
                    state.collision_status = 4;
                    state.collision_model_changed = false;
                    self.battle
                        .character_mut(id)
                        .ok_or_else(|| absent("battle character absent"))?
                        .collision = crate::combat::collision::CollisionState::default()
                }
                _ => {}
            }
        }
        if plugin == 0x301 && deleted {
            let character = self
                .battle
                .character_mut(id)
                .ok_or_else(|| absent("battle character absent"))?;
            let untargetable = character.action.untargetable;
            character.action = ActionState::new(character.controlled_hero, [0xff; 5], 0);
            character.action.untargetable = untargetable;
            self.battle.presentation.colour_controllers.remove(&id);
        }
        // A null parameter exposes its zero/default results,
        // while the private status object remains alive for existing aliases.
        if index == 3 {
            self.battle_clear_parameter_view(id)?;
        }
        self.battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| absent("battle plugin actor absent"))?
            .ids[index] = ((index + 1) as u16) << 8;
        Ok(())
    }

    fn battle_update_attach_status(&mut self, id: ActorId) -> io::Result<u8> {
        let plugin = self
            .battle
            .plugins
            .get(&id)
            .ok_or_else(|| absent("battle plugin actor absent"))?;
        // The attach status exposes the reload sentinel 0xFF as status 1.
        let loader_status = if plugin.loader_status == 0xff {
            1
        } else {
            plugin.loader_status
        };
        let status = loader_status
            .min(plugin.action_status)
            .min(plugin.parameter_status)
            .min(plugin.collision_status)
            .min(self.battle_ai_attach_status(id));
        self.battle
            .character_mut(id)
            .ok_or_else(|| absent("battle character absent"))?
            .attach_status = status;
        Ok(status)
    }

    pub(crate) fn battle_attach_attack_parameters(&mut self, id: ActorId) -> io::Result<()> {
        let flags = self
            .session_seed
            .as_ref()
            .map(|seed| seed.state.flags.clone());
        self.battle_attach_attack_parameters_with_flags(id, flags.as_ref())
    }

    /// The camp exit resets the action only when the loader's reload answers
    /// 1. The base/shot action's reset is empty.
    pub(crate) fn battle_reset_action(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        _interpreter: Option<&mut Interpreter>,
    ) -> io::Result<()> {
        if self
            .battle
            .plugins
            .get(&id)
            .is_none_or(|plugin| plugin.ids[2] != 0x301)
        {
            return Ok(());
        }
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| absent("action reset actor absent"))?;
        let attached = actor.data_attached;
        if attached {
            crate::animation_driver::AnimationDriver::prepare_colour_model(
                &mut self.actors,
                assets,
                id,
            )?;
        }
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| absent("action reset actor absent"))?;
        let has_root = attached
            && actor.animation.colours.as_ref().is_some_and(|model| {
                model.layout.nodes.iter().any(|node| {
                    matches!(
                        node.destination,
                        crate::animation_colour::ColourDestination::Unqualified {
                            category: 3,
                            node_type: 0
                        }
                    )
                })
            });
        // The character model's runtime hierarchy root uses the stored character
        // quaternion. Copy it directly so its sign is not lost through Euler.
        let quaternion = if has_root {
            actor.rotate.current_quaternion()
        } else {
            [0.0, 0.0, 0.0, 1.0]
        };
        if quaternion.iter().any(|value| !value.is_finite()) {
            return Err(absent("action reset root quaternion is nonfinite"));
        }
        let effects = self
            .battle
            .character_mut(id)
            .ok_or_else(|| absent("action reset battle character absent"))?
            .action
            .reset_action();
        for effect in effects {
            self.battle_control_action_effect(assets, id, &effect)?;
        }
        let plugin = self
            .battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| absent("action reset plugin absent"))?;
        plugin.pending_motion_group = None;
        plugin.bend_replay_time = 0.0;
        plugin.native_motion_kind = 0;
        let actor = self
            .actors
            .get_mut(id)
            .ok_or_else(|| absent("action reset actor absent"))?;
        actor.rotate.set_chara_quaternion(quaternion);
        actor.set_local_posture(actor.rotate.current);
        self.battle_sync_actor_facts(id)
    }

    /// Refreshes the selected current hero, instance 0, after the technique
    /// list closes. Missing battle characters are a no-op.
    pub(crate) fn battle_camp_reflect_hero_combo(
        &mut self,
        selected: u16,
        flags: &crate::flags::EventFlags,
    ) -> io::Result<()> {
        let hero = self
            .session_seed
            .as_ref()
            .ok_or_else(|| absent("Camp technique refresh has no config owner"))?
            .state
            .config
            .current_character();
        if selected != hero {
            return Ok(());
        }
        let actor = self
            .battle
            .characters
            .iter()
            .filter(|character| {
                character.order.character == u32::from(selected) && character.order.instance == 0
            })
            .min_by_key(|character| character.actor.index)
            .map(|character| character.actor);
        if let Some(actor) = actor {
            self.battle_reflect_hero_combo_with_flags(actor, flags)?;
        }
        Ok(())
    }

    /// Reflecting the hero's combo chain changes only the shared group's five
    /// chain bytes. Attack-select info and runtime attack state survive.
    pub(crate) fn battle_reflect_hero_combo_with_flags(
        &mut self,
        id: ActorId,
        flags: &crate::flags::EventFlags,
    ) -> io::Result<()> {
        let plugin = self
            .battle
            .plugins
            .get(&id)
            .ok_or_else(|| absent("combo reflection plugin absent"))?;
        if plugin.ids[3] != 0x401 || !matches!(plugin.attack_slot, 1 | 0x108) {
            return Ok(()); // Base, shot and non-hero parameters do nothing.
        }
        let (slot, keys) = (plugin.attack_slot, plugin.attack_keys);
        let tables = self
            .battle
            .tables
            .as_ref()
            .ok_or_else(|| absent("combo reflection has no prepared APC tables"))?;
        let Some(group) = tables.attack(slot, keys) else {
            return Ok(()); // No attack group when building it failed.
        };
        let combo = crate::combat::action::reflect_hero_combo(
            slot,
            keys[2],
            group.combo_chain,
            &tables.hero_combo_presets,
            flags,
        )?;
        let frames = combo_compensation_frames(group, combo);
        let users = self
            .battle
            .plugins
            .iter()
            .filter(|(_, plugin)| {
                plugin.ids[3] == 0x401 && plugin.attack_slot == slot && plugin.attack_keys == keys
            })
            .map(|(actor, _)| *actor)
            .collect::<Vec<_>>();
        if users
            .iter()
            .any(|actor| self.battle.character(*actor).is_none())
        {
            return Err(absent("shared APC group user has no battle character"));
        }
        // The group search compares the full zero-initialized tag; building
        // one increments the reference count of matching groups.
        for plugin in self.battle.plugins.values_mut() {
            if plugin.ids[3] == 0x401 && plugin.attack_slot == slot && plugin.attack_keys == keys {
                plugin.catalog.compensation_frames = frames.clone();
            }
            if let Some(parameter) = plugin.retained_parameters.get_mut(&0x401) {
                parameter.reflect_combo_group(slot, keys, combo, &frames);
            }
        }
        for actor in users {
            self.battle
                .character_mut(actor)
                .ok_or_else(|| absent("shared APC group user has no battle character"))?
                .action
                .combo = combo;
        }
        Ok(())
    }

    pub(crate) fn battle_attach_attack_parameters_with_flags(
        &mut self,
        id: ActorId,
        flags: Option<&crate::flags::EventFlags>,
    ) -> io::Result<()> {
        if self
            .battle
            .plugins
            .get(&id)
            .is_none_or(|plugin| plugin.ids[3] != 0x401)
        {
            return Ok(());
        }
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| absent("attack parameter actor absent"))?;
        let model = actor.modelling_selector.unwrap_or(0);
        let keys = [
            0,
            if model & 1 == 0 {
                model.wrapping_sub(1)
            } else {
                model
            },
            // A Keyblade attacks with its base class's data.
            self.kh2_class_alias(
                self.battle
                    .parameters
                    .get(&id)
                    .map_or(0, |parameter| parameter.weapon_class),
            ),
        ];
        let slot = actor.number as u16;
        let tables =
            self.battle.tables.clone().ok_or_else(|| {
                absent("standard APC attachment requires prepared technique tables")
            })?;
        let group = tables.attack(slot, keys);
        let tactics_mask = tables
            .attacks
            .get(usize::from(slot))
            .and_then(Option::as_ref)
            .and_then(|file| file.value_0c);
        let combo = if let Some(group) = group {
            if matches!(slot, 1 | 0x108) {
                let flags = flags.ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::Unsupported,
                        "hero APC attachment needs current config flags",
                    )
                })?;
                crate::combat::action::reflect_hero_combo(
                    slot,
                    keys[2],
                    group.combo_chain,
                    &tables.hero_combo_presets,
                    flags,
                )?
            } else {
                group.combo_chain
            }
        } else {
            [u8::MAX; 5]
        };
        let plugin = self
            .battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| absent("attack parameter plugin absent"))?;
        plugin.attack_slot = slot;
        plugin.attack_keys = keys;
        plugin.catalog.attacks.clear();
        plugin.catalog.compensation_frames.clear();
        plugin.runtime_set_flags.clear();
        plugin.runtime_set_flag = 0;
        if let Some(group) = group {
            for set in group.sets() {
                let attack = set
                    .parameter(0)
                    .map(|parameter| RuntimeAttack::from_apc(set, parameter))
                    .transpose()?
                    .unwrap_or_else(|| RuntimeAttack::from_set_dummy(set));
                plugin
                    .catalog
                    .attacks
                    .insert(set.id as u8, attack.properties());
            }
            plugin.catalog.compensation_frames = combo_compensation_frames(group, combo);
        }
        self.battle
            .character_mut(id)
            .ok_or_else(|| absent("battle character absent"))?
            .action
            .combo = combo;
        if let Some(mask) = tactics_mask {
            self.battle_set_tactics_acceptance(id, true, Some(mask))?;
        }
        self.battle_prepare_ai_attack_select(id)?;
        Ok(())
    }

    pub(crate) fn battle_set_attack_parameter(&mut self, id: ActorId, value: u8) -> io::Result<()> {
        self.battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| absent("attack parameter plugin absent"))?
            .attack_parameter = i32::from(value);
        self.battle_refresh_current_attack(id)
    }

    pub(crate) fn battle_set_item_attack_parameter(
        &mut self,
        id: ActorId,
        item: u32,
        target: Option<ActorId>,
    ) -> io::Result<()> {
        let item = u16::try_from(item).map_err(|_| absent("item attack id exceeds native u16"))?;
        let attacks = self.battle.progression.item_attacks.get(&item).cloned();
        let source = self
            .battle
            .character(id)
            .ok_or_else(|| absent("item attack actor absent"))?;
        let same_team = source.team != 0xf
            && target
                .and_then(|target| self.battle.character(target))
                .is_some_and(|target| target.team == source.team);
        let mut attacks = attacks.unwrap_or_default();
        for attack in &mut attacks {
            if target == source.owner && target.is_some() && attack.target_filter != 1 {
                attack.target_filter = 0;
            } else if matches!(attack.target_filter, 3 | 4) {
                attack.target_filter = if same_team { 4 } else { 3 };
            }
        }
        let plugin = self
            .battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| absent("item attack plugin absent"))?;
        plugin.item_attacks = Some(attacks);
        plugin.item_target = target;
        // The shot parameter's item attack replaces the copied set without
        // writing the parameter index. Authored item scripts select that
        // index before installing the copy.
        self.battle
            .character_mut(id)
            .ok_or_else(|| absent("battle character absent"))?
            .target = target;
        self.battle_refresh_current_attack(id)
    }

    pub(crate) fn battle_set_tactics_attack_parameter(
        &mut self,
        id: ActorId,
        tactic: u32,
    ) -> io::Result<()> {
        let plugin = self
            .battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| absent("tactics attack parameter plugin absent"))?;
        plugin.tactics_attack_id = Some(tactic);
        self.battle_refresh_current_attack(id)
    }

    pub(crate) fn battle_attack_for_motion(
        &self,
        id: ActorId,
        motion: u8,
        parameter: i32,
    ) -> io::Result<RuntimeAttack> {
        let plugin = self
            .battle
            .plugins
            .get(&id)
            .ok_or_else(|| absent("attack parameter plugin absent"))?;
        let parameter = if parameter == -1 || (plugin.ids[3] == 0x401 && parameter < 0) {
            plugin.attack_parameter
        } else {
            parameter
        };
        if parameter == -1 || !matches!(plugin.ids[3], 0x401 | 0x402) {
            return Ok(RuntimeAttack::native_dummy());
        }
        let motion = if plugin.ids[3] == 0x402 {
            plugin.shot_attack_motion
        } else if motion == plugin.attack_bypass[0] {
            plugin.attack_bypass[1]
        } else {
            motion
        };
        // Both concrete getters narrow the resolved index to a byte.
        let index = usize::from(parameter as u8);
        if plugin.ids[3] == 0x402 && plugin.modes[3] == 1 {
            return Ok(plugin
                .tactics_attack_id
                .and_then(|id| u16::try_from(id).ok())
                .and_then(|id| self.battle.progression.tactics_attacks.get(&id))
                .and_then(|attacks| attacks.get(index))
                .cloned()
                .unwrap_or_else(RuntimeAttack::native_dummy));
        } else if plugin.ids[3] == 0x402 && plugin.modes[3] == 2 {
            return Ok(plugin
                .item_attacks
                .as_ref()
                .and_then(|attacks| attacks.get(index))
                .cloned()
                .unwrap_or_else(RuntimeAttack::native_dummy));
        }
        let tables = self
            .battle
            .tables
            .as_ref()
            .ok_or_else(|| absent("attack parameter source tables were not prepared"))?;
        let Some(parameter) = tables
            .attack(plugin.attack_slot, plugin.attack_keys)
            .and_then(|group| group.set(u16::from(motion)))
            .and_then(|set| set.parameter(index).map(|parameter| (set, parameter)))
        else {
            // Missing data returns the global dummy AP and its owning
            // dummy set. It never inherits an authored set's runtime flag.
            return Ok(RuntimeAttack::native_dummy());
        };
        let mut result = RuntimeAttack::from_apc(parameter.0, parameter.1)?;
        result.runtime_set_flag = plugin.runtime_set_flags.get(&motion).copied().unwrap_or(0);
        Ok(result)
    }
    pub(crate) fn battle_current_attack(&self, id: ActorId) -> io::Result<RuntimeAttack> {
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| absent("attack actor absent"))?;
        let motion = actor
            .anim
            .running()
            .map_or(0, |request| request.index as u8);
        let motion = self.kh2_combo_attack_motion(id, motion);
        let parameter = self
            .battle
            .plugins
            .get(&id)
            .ok_or_else(|| absent("attack parameter plugin absent"))?
            .attack_parameter;
        self.battle_attack_for_motion(id, motion, parameter)
    }

    /// The animation number for the attack parameter, or the shot's captured
    /// one. It is a set ID, independent of the shot's motion.
    fn battle_animation_for_attack(&self, id: ActorId) -> io::Result<u8> {
        let plugin = self
            .battle
            .plugins
            .get(&id)
            .ok_or_else(|| absent("attack animation parameter absent"))?;
        match plugin.ids[3] {
            0x402 => Ok(plugin.shot_attack_motion),
            0x401 => {
                let motion = self
                    .actors
                    .get(id)
                    .ok_or_else(|| absent("attack animation actor absent"))?
                    .anim
                    .running()
                    .map_or(0, |request| request.index as u8);
                Ok(if motion == plugin.attack_bypass[0] {
                    plugin.attack_bypass[1]
                } else {
                    motion
                })
            }
            _ => Ok(0),
        }
    }
    fn battle_refresh_current_attack(&mut self, id: ActorId) -> io::Result<()> {
        let attack = self.battle_current_attack(id)?;
        self.battle
            .character_mut(id)
            .ok_or_else(|| absent("attack actor absent"))?
            .current_attack = Some(attack);
        Ok(())
    }

    /// The animation test reads the live selected animation owner. Slot 3 can finish
    /// loading after the main action catalog was built; read its prepared
    /// bytes here without issuing file I/O or substituting the main set.
    fn battle_action_catalog_snapshot(&self, id: ActorId) -> io::Result<ActionCatalog> {
        let mut catalog = self
            .battle
            .plugins
            .get(&id)
            .ok_or_else(|| absent("action plugin actor absent"))?
            .action_catalog();
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| absent("action field actor absent"))?;
        catalog.playing_motion = actor.anim.data_attached().then(|| {
            actor
                .anim
                .running()
                .map_or(0, |request| request.index as u8)
        });
        catalog.pose_motions.clear();
        if let Some(source) = actor.animation.loaded_sources[3].as_ref() {
            let kods = lycoris_formats::kods::Kods::parse(source, 0)?;
            for motion in 0..=u8::MAX {
                let member = usize::from(motion) * 2;
                if member < kods.count && kods.internal_address(member)?.is_some() {
                    catalog.pose_motions.insert(motion);
                }
            }
        }
        Ok(catalog)
    }

    pub(crate) fn dispatch_battle_action(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        random: &mut EngineRandom,
        operation: impl FnOnce(
            &mut BattleCharacter,
            &ActionCatalog,
            &mut EngineRandom,
        ) -> io::Result<Vec<ActionEffect>>,
    ) -> io::Result<()> {
        self.battle_sync_shared_volty()?;
        let catalog = self.battle_action_catalog_snapshot(id)?;
        let mut staged = self
            .battle
            .character(id)
            .ok_or_else(|| absent("action actor absent"))?
            .clone();
        staged.clock = self.battle.elapsed;
        let mut staged_random = random.clone();
        let effects = match operation(&mut staged, &catalog, &mut staged_random) {
            Ok(effects) => effects,
            // An action refusal still publishes prior latch/flag writes.
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                self.battle_publish_runtime_set_write(id, &mut staged)?;
                *self
                    .battle
                    .character_mut(id)
                    .ok_or_else(|| absent("battle character absent"))? = staged;
                *random = staged_random;
                return Err(error);
            }
            Err(error) => return Err(error),
        };
        staged.apply_action_effects(&effects)?;
        self.battle_publish_runtime_set_write(id, &mut staged)?;
        *self
            .battle
            .character_mut(id)
            .ok_or_else(|| absent("battle character absent"))? = staged;
        *random = staged_random;
        self.apply_battle_action_effects(assets, id, &effects, random)
    }

    fn battle_publish_runtime_set_write(
        &mut self,
        id: ActorId,
        character: &mut BattleCharacter,
    ) -> io::Result<()> {
        if let Some((motion, flag)) = character.action.runtime_set_write.take() {
            self.battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| absent("runtime attack set writer absent"))?
                .runtime_set_flags
                .insert(motion, flag);
        }
        Ok(())
    }

    pub(crate) fn dispatch_battle_action_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        interpreter: &mut Interpreter,
        operation: impl FnOnce(
            &mut BattleCharacter,
            &ActionCatalog,
            &mut EngineRandom,
        ) -> io::Result<Vec<ActionEffect>>,
    ) -> io::Result<()> {
        self.battle_sync_shared_volty()?;
        let catalog = self.battle_action_catalog_snapshot(id)?;
        let mut staged = self
            .battle
            .character(id)
            .ok_or_else(|| absent("action actor absent"))?
            .clone();
        staged.clock = self.battle.elapsed;
        let mut random = interpreter.random.clone();
        let effects = match operation(&mut staged, &catalog, &mut random) {
            Ok(effects) => effects,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                self.battle_publish_runtime_set_write(id, &mut staged)?;
                *self
                    .battle
                    .character_mut(id)
                    .ok_or_else(|| absent("battle character absent"))? = staged;
                interpreter.random = random;
                return Err(error);
            }
            Err(error) => return Err(error),
        };
        staged.apply_action_effects(&effects)?;
        self.battle_publish_runtime_set_write(id, &mut staged)?;
        *self
            .battle
            .character_mut(id)
            .ok_or_else(|| absent("battle character absent"))? = staged;
        interpreter.random = random;
        self.apply_battle_action_effects_with_scripts(assets, id, &effects, interpreter)
    }

    /// Character load-order pins are accepted before Run, without applying
    /// them to a live actor. Every source selector keeps its packing rule.
    pub(crate) fn battle_prepare_character_orders(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<()> {
        while let Some(order) = self.battle.sources.character_orders.first().copied() {
            if order.character == 0 {
                self.battle.sources.character_orders.clear();
                break;
            }
            self.admit_character_order(assets, order)?;
            self.battle.sources.character_orders.remove(0);
        }
        Ok(())
    }

    /// One character load-order row: permanent model, animation and action
    /// references, all or nothing.
    pub(crate) fn admit_character_order(
        &mut self,
        assets: &mut dyn EventAssets,
        order: crate::combat::runtime::CharacterLoadOrder,
    ) -> io::Result<()> {
        if order.model != 0 {
            let selector = u8::try_from(order.model)
                .map_err(|_| absent("pinned battle model selector exceeds native actor field"))?;
            assets.prepare_battle_character_models(&[(order.character, selector)])?;
        }
        let mut models = self.model_resources.clone();
        let mut files = self.character_files.clone();
        {
            let mut locator = SourceLocator {
                assets,
                packing: &self.packing_files,
            };
            if order.model != 0
                && models.load_model(
                    Key {
                        character: order.character,
                        selector: order.model,
                    },
                    0,
                    0x8000_0000,
                    &mut locator,
                )? < 0
            {
                return Err(absent("pinned battle model is absent from source"));
            }
            if order.animation != 0
                && models.load_animation(
                    Key {
                        character: order.character,
                        selector: order.animation,
                    },
                    0x8000_0000,
                    false,
                    None,
                    &mut locator,
                )? < 0
            {
                return Err(absent("pinned battle animation is absent from source"));
            }
        }
        if order.action != 0 {
            let key = CharacterFileKey::action(order.character, order.action);
            let span = if files.contains(key) {
                None
            } else {
                assets.character_file_span(key.character, key.kind, key.list)?
            };
            let packed = if span.is_some() {
                self.packing_files
                    .character_member(key.character, key.kind, key.list as u8)?
            } else {
                None
            };
            let result = files.load_count(key, span, packed, 0x8000_0000);
            if result.incarnation().is_none() {
                return Err(absent("pinned battle action is absent from source"));
            }
        }
        self.model_resources = models;
        self.character_files = files;
        Ok(())
    }

    fn battle_loader_run(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut Interpreter>,
        id: ActorId,
    ) -> io::Result<()> {
        if self
            .battle
            .plugins
            .get(&id)
            .is_none_or(|plugin| plugin.ids[1] != 0x201)
        {
            return Ok(());
        }
        if !self.battle.plugins[&id].loader_started {
            let order = self
                .battle
                .character(id)
                .ok_or_else(|| absent("battle loader actor absent"))?
                .order;
            let character = u16::try_from(order.character)
                .map_err(|_| absent("battle loader character exceeds native u16"))?;
            let reload = self.battle.plugins[&id].loader_reload_pending;
            let mut model = self.battle_loader_model_selection(assets, id)?;
            let previous_model = self
                .actors
                .get(id)
                .and_then(|actor| actor.modelling_selector);
            // The loader's load start asks for no handler attachment; its
            // separate flag is the resource request, not automatic hidden
            // handler attachment. Attaching later shows the model at status 2.
            if self.load_shared_actor_model_with_scripts(
                assets,
                interpreter.as_deref_mut(),
                id,
                model,
                0,
                false,
            )? < 0
            {
                model = 1;
                if self.load_shared_actor_model_with_scripts(
                    assets,
                    interpreter.as_deref_mut(),
                    id,
                    model,
                    0,
                    false,
                )? < 0
                {
                    return Err(absent("battle loader model and native fallback are absent"));
                }
            }
            let (animation_type, selected) =
                self.battle_loader_animation_selection(assets, id, model)?;
            let changed =
                self.battle_loader_selection_changed(id, model, animation_type, selected)?
                    | u8::from(previous_model != Some(model));
            if animation_type == 1 {
                if !self.load_shared_actor_animation_with_scripts(
                    assets,
                    interpreter.as_deref_mut(),
                    id,
                    0,
                    u16::from(model) | 0x400,
                )? {
                    return Err(absent("battle field-only animation is absent"));
                }
            } else {
                for (slot, list) in selected[..2].iter().copied().enumerate() {
                    if list != 0
                        && !self.load_shared_actor_animation_with_scripts(
                            assets,
                            interpreter.as_deref_mut(),
                            id,
                            slot as u8,
                            list | 0xc00,
                        )?
                    {
                        return Err(absent("selected battle animation is absent"));
                    }
                }
            }
            // Reload retains its existing action-script controller. The load
            // start runs action 20 only from controller state 0.
            let action_present =
                !reload && assets.character_file_span(character, 7, 0x14)?.is_some();
            if action_present && !self.load_actor_action(assets, id, 0x14)? {
                return Err(absent("battle loader action20 load failed"));
            }
            self.battle_loader_display_equipment(assets, interpreter.as_deref_mut(), id)?;
            let plugin = self
                .battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| absent("battle plugin actor absent"))?;
            plugin.loader_started = true;
            plugin.loader_animation_type = animation_type;
            plugin.loader_animation_lists = [selected[0], selected[1]];
            if !reload {
                plugin.loader_action_stage = if action_present { 1 } else { 3 };
                plugin.loader_action_number = 1;
            }
            plugin.loader_status = 1;
            if reload && changed & 1 != 0 {
                // The loader notifies selected plugins only after a body
                // change, before replacing the attack parameters.
                self.battle_collision_modeling_changed(id)?;
            }
            // APC is replaced only when the model/animations changed.
            // A no-change camp exit preserves runtime set bytes and AI state.
            if !reload || changed & 3 != 0 {
                self.battle_attach_attack_parameters_with_flags(
                    id,
                    interpreter.as_deref().map(|interpreter| &interpreter.flags),
                )?;
            }
            if reload {
                // The loader's reload arm returns after the load-start/APC hooks.
                self.battle_update_attach_status(id)?;
                return Ok(());
            }
        }
        if self.battle.plugins[&id].loader_status == 4 {
            self.battle_loader_check_animation_precreate(assets, interpreter.as_deref_mut(), id)?;
        }
        self.battle_loader_action_run(assets, interpreter, id)?;
        let ready = self.battle_loader_resources_ready(id);
        let stage = self.battle.plugins[&id].loader_action_stage;
        if self.battle.plugins[&id].loader_status == 1 && stage == 3 && ready {
            self.battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| absent("battle plugin actor absent"))?
                .loader_status = 2;
        }
        if self.battle.plugins[&id].loader_status == 3 && stage == 3 {
            self.battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| absent("battle plugin actor absent"))?
                .loader_status = 4;
        }
        if ready {
            self.battle_refresh_action_catalog(id)?;
        }
        self.battle_update_attach_status(id)?;
        Ok(())
    }

    fn battle_loader_action_run(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut Interpreter>,
        id: ActorId,
    ) -> io::Result<()> {
        let stage = self.battle.plugins[&id].loader_action_stage;
        if stage == 1
            && self
                .actors
                .get(id)
                .is_some_and(|actor| !super::loading::character_loading(self, actor, 2))
        {
            let Some(interpreter) = interpreter else {
                return Ok(());
            };
            let order = self
                .battle
                .character(id)
                .ok_or_else(|| absent("battle character absent"))?
                .order;
            let script = self.battle.plugins[&id].loader_action_number;
            let outcome = self.start_field_script(
                assets,
                interpreter,
                PendingScriptStart {
                    mode: 2,
                    script: u32::from(script),
                    character: order.character as u16,
                    variant: order.instance as u16,
                },
            )?;
            self.battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| absent("battle plugin actor absent"))?
                .loader_action_stage = if outcome.slot.is_some() { 2 } else { 3 };
        } else if stage == 2 {
            let Some(interpreter) = interpreter else {
                return Ok(());
            };
            let order = self
                .battle
                .character(id)
                .ok_or_else(|| absent("battle character absent"))?
                .order;
            let script = self.battle.plugins[&id].loader_action_number;
            let running = interpreter.slots().iter().any(|slot| {
                slot.live()
                    && slot.mode() == 2
                    && slot.script_number == u32::from(script)
                    && slot.defaults.character == order.character as u16
                    && slot.defaults.variant == order.instance as u16
            });
            if !running {
                self.battle
                    .plugins
                    .get_mut(&id)
                    .ok_or_else(|| absent("battle plugin actor absent"))?
                    .loader_action_stage = 3;
            }
        }
        Ok(())
    }

    fn battle_refresh_action_catalog(&mut self, id: ActorId) -> io::Result<()> {
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| absent("motion source actor absent"))?;
        // The animation test and direct motion use the controller's slot,
        // even while a scripted Ez request temporarily selects a field slot.
        let slot = usize::from(self.battle.plugins[&id].motion_slot);
        let source = actor
            .animation
            .loaded_sources
            .get(slot)
            .and_then(Option::as_ref)
            .or_else(|| actor.animation.loaded_sources[0].as_ref());
        let Some(source) = source else { return Ok(()) };
        let kods = lycoris_formats::kods::Kods::parse(source, 0)?;
        let present = |motion: u8| -> io::Result<bool> {
            let member = usize::from(motion) * 2;
            Ok(member < kods.count && kods.internal_address(member)?.is_some())
        };
        let mut motions = std::collections::BTreeSet::new();
        for motion in 1..=u8::MAX {
            if present(motion)? {
                motions.insert(motion);
            }
        }
        let mut attributes = [0u8; 5];
        for (variant, attribute) in attributes.iter_mut().enumerate() {
            let base = variant as u8 * 50;
            if present(base + 2)? {
                *attribute |= 0x10;
            }
            if present(base + 4)? {
                *attribute |= 1;
            } else if present(base + 3)? {
                *attribute |= 2;
            }
            if present(base + 5)? {
                *attribute |= 4;
            }
            if present(base + 6)? {
                *attribute |= 8;
            }
        }
        let flags = u32::from(present(51)?)
            + 2 * u32::from(present(11)?)
            + 4 * u32::from(present(13)? && present(14)?);
        let plugin = self
            .battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| absent("battle plugin actor absent"))?;
        plugin.catalog.motions = motions;
        plugin
            .move_variant_attributes
            .copy_from_slice(&attributes[..4]);
        plugin.motion_attributes_ready = true;
        for motion in plugin.catalog.motions.iter().copied() {
            plugin
                .catalog
                .attacks
                .entry(motion)
                .or_insert_with(|| RuntimeAttack::native_dummy().properties());
        }
        let character = self
            .battle
            .character_mut(id)
            .ok_or_else(|| absent("battle character absent"))?;
        character.action.motion_attribute = flags;
        Ok(())
    }

    /// Publishes the non-local side of an already applied action result. HP,
    /// Volty and investigator changes are applied exactly once by the character.
    pub(crate) fn apply_battle_action_effects(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        effects: &[ActionEffect],
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        for effect in effects {
            if self.battle_control_action_effect(assets, id, effect)? {
                continue;
            }
            if self.battle_progression_action_effect(assets, id, effect, random)? {
                continue;
            }
            if self.battle_presentation_action_effect(assets, id, effect, random)? {
                continue;
            }
            match *effect {
                ActionEffect::DirectMotion(request) => {
                    self.battle_direct_motion_request(id, request, false)?;
                }
                ActionEffect::ResetMotion => {
                    self.battle_force_idle_motion_reset(assets, id, None)?;
                }
                ActionEffect::MotionRequest {
                    motion,
                    action_kind,
                    compensation,
                } => self.battle_motion_request(id, motion, action_kind, compensation, false)?,
                ActionEffect::QueueMotion {
                    motion,
                    action_kind,
                    compensation,
                } => self.battle_motion_request(id, motion, action_kind, compensation, true)?,
                ActionEffect::SetMotionSpeed(speed) => {
                    if !speed.is_finite() {
                        return Err(absent("non-finite battle motion speed"));
                    }
                    let character = self
                        .battle
                        .character(id)
                        .ok_or_else(|| absent("motion speed character absent"))?;
                    let speed =
                        if character.ailment == 1 || character.revisions.move_speed_down != 0 {
                            speed * 0.5
                        } else {
                            speed
                        };
                    // The move supplies speed to the motion request. It must
                    // not change the currently running direct motion.
                    if let Some(request) = self
                        .battle
                        .plugins
                        .get_mut(&id)
                        .and_then(|plugin| plugin.pending_motion_group.as_mut())
                    {
                        request.speed = speed;
                    }
                }
                ActionEffect::SetAttackParameter { parameter, .. } => {
                    self.battle
                        .plugins
                        .get_mut(&id)
                        .ok_or_else(|| absent("attack parameter actor absent"))?
                        .attack_parameter = if parameter == 255 {
                        -1
                    } else {
                        i32::from(parameter)
                    };
                    self.battle_refresh_current_attack(id)?;
                }
                ActionEffect::SetAttackBypass { animation, source } => {
                    if self.battle.plugins[&id].ids[3] == 0x401 {
                        self.battle
                            .plugins
                            .get_mut(&id)
                            .ok_or_else(|| absent("battle plugin actor absent"))?
                            .attack_bypass = [
                            if source == 0 || source == animation {
                                0
                            } else {
                                animation
                            },
                            source,
                        ];
                        self.battle_refresh_current_attack(id)?;
                    }
                }
                ActionEffect::AttackStarted { .. } => self.battle_refresh_current_attack(id)?,
                ActionEffect::AttackFinished { .. } => {}
                ActionEffect::StartScript { number } => self
                    .battle
                    .plugins
                    .get_mut(&id)
                    .ok_or_else(|| absent("battle plugin actor absent"))?
                    .pending_scripts
                    .push(number),
                ActionEffect::Conversation(number) => self
                    .battle
                    .plugins
                    .get_mut(&id)
                    .ok_or_else(|| absent("battle plugin actor absent"))?
                    .pending_conversations
                    .push(number),
                ActionEffect::DeathAnnouncement => self
                    .battle
                    .plugins
                    .get_mut(&id)
                    .ok_or_else(|| absent("battle plugin actor absent"))?
                    .pending_conversations
                    .push(0xc8),
                ActionEffect::PartyDownConversation => self
                    .battle
                    .plugins
                    .get_mut(&id)
                    .ok_or_else(|| absent("battle plugin actor absent"))?
                    .pending_conversations
                    .push(u16::MAX),
                ActionEffect::CheckSuddenDeath => {
                    self.battle_check_sudden_death(assets, id, random)?
                }
                ActionEffect::GrabStarted { victim } => {
                    let mut runtime = BattleFormationRuntime::Random(&mut *random);
                    self.battle_grab_start(assets, id, victim, &mut runtime)?
                }
                ActionEffect::GrabReleased { .. } => {
                    self.battle_suck_end(assets, id, true, random)?
                }
                ActionEffect::DeleteRequest => {
                    self.battle
                        .character_mut(id)
                        .ok_or_else(|| absent("battle character absent"))?
                        .delete_requested = true
                }
                ActionEffect::AddVolty(_) => {
                    let gauge = self
                        .battle
                        .character(id)
                        .ok_or_else(|| absent("action Volty character absent"))?
                        .volty;
                    let owner = self.battle_volty_owner(id)?;
                    self.battle_commit_volty(owner, gauge)?;
                }
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "battle action effect has no concrete owner",
                    ));
                }
            }
        }
        self.battle_publish_effect_parameters();
        Ok(())
    }

    pub(crate) fn apply_battle_action_effects_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        effects: &[ActionEffect],
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        for effect in effects {
            if *effect == ActionEffect::ResetMotion {
                self.battle_force_idle_motion_reset(assets, id, Some(&mut *interpreter))?;
                continue;
            }
            if let ActionEffect::GrabStarted { victim } = *effect {
                // The grab start's ailment cure runs with the live script owner.
                let mut runtime = BattleFormationRuntime::Full(&mut *interpreter);
                self.battle_grab_start(assets, id, victim, &mut runtime)?;
                self.battle_publish_effect_parameters();
                continue;
            }
            if !self.battle_progression_action_effect_with_scripts(
                assets,
                id,
                effect,
                interpreter,
            )? && !self.battle_presentation_action_effect_with_scripts(
                assets,
                Some(&mut *interpreter),
                id,
                effect,
            )? {
                self.apply_battle_action_effects(assets, id, &[*effect], &mut interpreter.random)?;
            }
        }
        Ok(())
    }

    /// Forcing idle invokes the real animation Stop before zeroing the
    /// controller's direct counter, bend timer and request/kind latches.
    fn battle_force_idle_motion_reset(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        interpreter: Option<&mut Interpreter>,
    ) -> io::Result<()> {
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| absent("forced idle field actor absent"))?;
        if !actor.anim.data_attached() {
            return Ok(());
        }
        if let Some(interpreter) = interpreter {
            crate::animation_script::stop_current(self, assets, interpreter, id)?;
        } else {
            if actor.anim.flags() & crate::complement::running_flags::SCRIPT_ACTIVE == 0
                && actor.animation.script.requires_stop_interpreter()
            {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "forced idle needs the animation script interpreter",
                ));
            }
            self.animation.stop_animation(&mut self.actors, id);
        }
        // Stop's authored cleanup may have deleted this exact generation.
        let Some(plugin) = self.battle.plugins.get_mut(&id) else {
            return Ok(());
        };
        plugin.pending_motion_group = None;
        plugin.observed_direct_count = 0;
        plugin.bend_replay_time = 0.0;
        if let Some(character) = self.battle.character_mut(id) {
            character.action.pending_kind = Some(0);
            character.action.priority_floor = Some(0);
        }
        Ok(())
    }

    fn battle_motion_request(
        &mut self,
        id: ActorId,
        motion: u8,
        kind: u8,
        compensation: f32,
        queued: bool,
    ) -> io::Result<()> {
        if !compensation.is_finite() {
            return Err(absent("battle motion compensation is non-finite"));
        }
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| absent("battle motion actor absent"))?;
        let plugin = self
            .battle
            .plugins
            .get(&id)
            .ok_or_else(|| absent("battle motion plugin absent"))?;
        if !matches!(kind, 1 | 3) && !plugin.catalog.motions.contains(&motion) {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "battle motion absent from loaded source",
            ));
        }
        let character = self
            .battle
            .character(id)
            .ok_or_else(|| absent("battle character absent"))?;
        let facts = crate::combat::action::MotionBlendFacts {
            current_motion: actor
                .anim
                .running()
                .map_or(0, |request| request.index & 0xff_ffff),
            unfreeze_requested: character.action.unfreeze_requested,
            bend_end_compensation: plugin.bend_stiffness[2],
            use_fb_request: character.action.use_fb_request,
            initial_idle_request: character.action.initial_idle_request,
        };
        let ordinary = crate::combat::action::motion_compensation(
            if queued {
                16
            } else {
                plugin.native_motion_kind
            },
            kind,
            facts,
        );
        let blend = match kind {
            4 => {
                -if compensation < 0.0 {
                    ordinary
                } else {
                    compensation
                }
            }
            16 => -ordinary,
            6 if let Some(blend) = self.kh2_combo_move_blend(id, motion) => blend,
            15 => compensation,
            2 => {
                if compensation < 0.0 {
                    ordinary
                } else {
                    compensation
                }
            }
            _ => ordinary,
        };
        let speed = if matches!(kind, 4 | 9 | 10 | 11) {
            character.action.attack_speed
        } else {
            1.0
        };
        if !queued && matches!(kind, 1 | 3) {
            let speed = if character.ailment == 1 || character.revisions.move_speed_down != 0 {
                speed * 0.5
            } else {
                speed
            };
            let request = MotionGroupRequest {
                motion: if kind == 1 { 1 } else { 2 },
                group: motion / 50,
                priority: 3,
                speed,
                flags: (plugin.motion_flags as u8) | 0x40,
            };
            self.battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| absent("battle plugin actor absent"))?
                .pending_motion_group = Some(request);
            let plugin = self
                .battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| absent("battle plugin actor absent"))?;
            plugin.motion_kinds.insert(motion, kind);
            let action = &mut self
                .battle
                .character_mut(id)
                .ok_or_else(|| absent("battle character absent"))?
                .action;
            action.priority_floor = Some(kind);
            action.pending_kind = Some(1);
        } else {
            // A KH2 roll, guard or block restarts even over the same motion,
            // so rolls chain.
            let kh2_restart = self.kh2_combo_quiet_motion(id, motion, kind);
            self.battle_direct_motion_request(
                id,
                DirectMotionRequest {
                    motion: motion % 50,
                    variant: motion / 50,
                    action_kind: kind,
                    slot: None,
                    speed,
                    compensation: Some(blend),
                    end_frame: if kind == 15 { 1.0 } else { 0.0 },
                    repeats: if queued
                        || matches!(kind, 2 | 9 | 10 | 15)
                        || kind == 5 && matches!(motion % 50, 5 | 6)
                    {
                        -1
                    } else {
                        0
                    },
                    restart: matches!(kind, 4 | 16) || kh2_restart,
                },
                queued,
            )?;
        }
        Ok(())
    }

    /// Preserve the setter's actual direct arguments. Pose, provoke and the
    /// grab loop differ from an ordinary attack's negative blend/once play.
    fn battle_direct_motion_request(
        &mut self,
        id: ActorId,
        request: DirectMotionRequest,
        queued: bool,
    ) -> io::Result<()> {
        if request.action_kind >= 19
            || request.slot.is_some_and(|slot| slot >= 8)
            || !request.speed.is_finite()
            || !request.end_frame.is_finite()
            || request.compensation.is_some_and(|frame| !frame.is_finite())
            || request.repeats < -1
        {
            return Err(absent("invalid native direct motion request"));
        }
        let motion = request.encoded_motion();
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| absent("direct motion actor absent"))?;
        let plugin = self
            .battle
            .plugins
            .get(&id)
            .ok_or_else(|| absent("direct motion plugin absent"))?;
        let slot = request.slot.unwrap_or(plugin.motion_slot);
        let catalog = self.battle_action_catalog_snapshot(id)?;
        let present = if request.slot == Some(3) {
            catalog.pose_motions.contains(&motion)
        } else {
            catalog.motions.contains(&motion)
        };
        if !present {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "direct motion is absent from its source slot",
            ));
        }
        let character = self
            .battle
            .character(id)
            .ok_or_else(|| absent("direct motion character absent"))?;
        let compensation = request.compensation.unwrap_or_else(|| {
            crate::combat::action::motion_compensation(
                if queued {
                    16
                } else {
                    plugin.native_motion_kind
                },
                request.action_kind,
                crate::combat::action::MotionBlendFacts {
                    current_motion: actor
                        .anim
                        .running()
                        .map_or(0, |current| current.index & 0xff_ffff),
                    unfreeze_requested: character.action.unfreeze_requested,
                    bend_end_compensation: plugin.bend_stiffness[2],
                    use_fb_request: character.action.use_fb_request,
                    initial_idle_request: character.action.initial_idle_request,
                },
            )
        });
        let speed = if request.motion != 16
            && (character.ailment == 1 || character.revisions.move_speed_down != 0)
        {
            request.speed * 0.5
        } else {
            request.speed
        };
        let kh2_quiet = self.kh2_combo_quiet_motion(id, motion, request.action_kind);
        let duplicate = !queued
            && !request.restart
            && actor
                .anim
                .running()
                .is_some_and(|current| current.index & 0xff_ffff == u32::from(motion));
        if !duplicate {
            let native = AnimationRequest {
                index: u32::from(motion),
                slot,
                behaviour: (plugin.motion_flags & !0x80)
                    | if queued { 0 } else { 1 }
                    | if kh2_quiet { 0x20 } else { 0 },
                repeats: if plugin.motion_flags & 0x80 != 0 {
                    -1
                } else {
                    request.repeats
                },
                play_speed: speed,
                blend: compensation,
                start_frame: self.kh2_combo_move_start(id, motion),
                end_frame: request.end_frame,
                ..AnimationRequest::default()
            };
            // The direct motion switch's refusal (animation absent, dedupe or
            // full ring) returns -1 to the setter before any of the writes
            // below.
            if !self.animation.park_direct(&mut self.actors, id, native) {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "native battle motion queue refused request",
                ));
            }
        }
        // These writes also happen for a suppressed duplicate.
        let plugin = self
            .battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| absent("battle plugin actor absent"))?;
        plugin.pending_motion_group = None;
        plugin.motion_kinds.insert(motion, request.action_kind);
        self.actors
            .get_mut(id)
            .ok_or_else(|| absent("battle field actor absent"))?
            .animation
            .field_immediate = None;
        if !queued {
            plugin.bend_replay_time = 0.0;
            plugin.observed_direct_count = 0;
            self.battle
                .character_mut(id)
                .ok_or_else(|| absent("battle character absent"))?
                .action
                .priority_floor = Some(request.action_kind);
        }
        self.battle
            .character_mut(id)
            .ok_or_else(|| absent("battle character absent"))?
            .action
            .direct_motion_requested = true;
        Ok(())
    }

    /// The motion controller restarts a held bend exactly once when
    /// t0+t1 crosses zero. The remaining once-play clip reaches queued idle.
    fn battle_process_bend_timer(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        sync: f32,
        interpreter: Option<&mut Interpreter>,
    ) -> io::Result<()> {
        let plugin = self
            .battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| absent("bend timer actor absent"))?;
        if plugin.bend_replay_time <= 0.0 {
            return Ok(());
        }
        plugin.bend_replay_time -= sync;
        if plugin.bend_replay_time > 0.0 {
            return Ok(());
        }
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| absent("bend timer field actor absent"))?;
        let Some(running) = actor.anim.running() else {
            return Ok(());
        };
        let character = self
            .battle
            .character(id)
            .ok_or_else(|| absent("bend timer character absent"))?;
        let mut speed = actor.anim.play_speed();
        if running.index % 50 != 16
            && (character.ailment == 1 || character.revisions.move_speed_down != 0)
        {
            speed *= 0.5;
        }
        let request = AnimationRequest {
            index: running.index,
            slot: running.slot,
            behaviour: running.behaviour | 1,
            repeats: 0,
            play_speed: speed,
            ..AnimationRequest::default()
        };
        if !self.animation.park_direct(&mut self.actors, id, request) {
            // A refused replay (animation absent, dedupe or full ring) stops
            // the motion switch's animation, which stops the held clip and
            // clears its script state. Process then goes on; the spent timer
            // never asks again.
            if let Some(interpreter) = interpreter {
                crate::animation_script::stop_current(self, assets, interpreter, id)?;
                return Ok(());
            }
            let actor = self
                .actors
                .get(id)
                .ok_or_else(|| absent("bend timer field actor absent"))?;
            if actor.anim.data_attached()
                && actor.anim.flags() & crate::complement::running_flags::SCRIPT_ACTIVE == 0
                && actor.animation.script.requires_stop_interpreter()
            {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "refused bend replay stop needs the animation script interpreter",
                ));
            }
            self.animation.stop_animation(&mut self.actors, id);
            return Ok(());
        }
        self.battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| absent("battle plugin actor absent"))?
            .pending_motion_group = None;
        self.battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| absent("battle plugin actor absent"))?
            .observed_direct_count = 0;
        Ok(())
    }

    fn battle_flush_character_requests(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut Interpreter>,
        id: ActorId,
    ) -> io::Result<()> {
        let Some(plugin) = self.battle.plugins.get(&id) else {
            return Ok(());
        };
        let needs = !(plugin.pending_scripts.is_empty() && plugin.pending_conversations.is_empty())
            || self
                .battle
                .progression
                .pending_tactics_announcements
                .contains_key(&id)
            || self
                .battle
                .progression
                .pending_tactics_cancellations
                .iter()
                .any(|entry| entry.0 == id)
            || !self.battle.progression.pending_tactics_replies.is_empty();
        let Some(interpreter) = interpreter else {
            return if needs {
                Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "battle script or conversation needs the live interpreter",
                ))
            } else {
                Ok(())
            };
        };
        self.battle_flush_tactics_lines(assets, interpreter, id)?;
        while let Some(number) = self
            .battle
            .plugins
            .get(&id)
            .and_then(|plugin| plugin.pending_scripts.first().copied())
        {
            let order = self
                .battle
                .character(id)
                .ok_or_else(|| absent("battle script actor disappeared"))?
                .order;
            self.start_field_script(
                assets,
                interpreter,
                PendingScriptStart {
                    mode: 2,
                    script: u32::from(number),
                    character: order.character as u16,
                    variant: order.instance as u16,
                },
            )?;
            if let Some(plugin) = self.battle.plugins.get_mut(&id) {
                plugin.pending_scripts.remove(0);
            } else {
                return Ok(());
            }
        }
        while let Some(number) = self
            .battle
            .plugins
            .get(&id)
            .and_then(|plugin| plugin.pending_conversations.first().copied())
        {
            if number == u16::MAX {
                self.battle_party_down_conversation(assets, Some(interpreter))?;
            } else {
                self.battle_request_conversation(assets, Some(interpreter), id, number)?;
            }
            if let Some(plugin) = self.battle.plugins.get_mut(&id) {
                plugin.pending_conversations.remove(0);
            } else {
                return Ok(());
            }
        }
        Ok(())
    }

    /// The standard action removes the first matching subject from its re-hit
    /// lock list. The base action does nothing, so the stored standard state
    /// is untouched while inactive.
    pub(crate) fn battle_damage_invincibility_disable(
        &mut self,
        victim: ActorId,
        subject: ActorId,
    ) -> io::Result<()> {
        if self
            .battle
            .plugins
            .get(&victim)
            .is_some_and(|plugin| plugin.ids[2] == 0x301)
        {
            self.battle
                .character_mut(victim)
                .ok_or_else(|| absent("damage invincibility recipient absent"))?
                .action
                .set_rehit_lock(subject, 0.0);
        }
        Ok(())
    }

    pub(crate) fn battle_animation_event(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut Interpreter>,
        id: ActorId,
        event: ActionAnimationEvent,
    ) -> io::Result<()> {
        if self.battle.character(id).is_none() {
            return Ok(());
        }
        self.battle_sync_shared_volty()?;
        if matches!(event, ActionAnimationEvent::ComboBranch)
            && self
                .battle
                .plugins
                .get(&id)
                .is_some_and(|plugin| plugin.ids[0] == 0x102)
        {
            let live = interpreter.as_deref_mut().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "battle combo callback needs live interpreter",
                )
            })?;
            self.battle_ai_combo_branch(assets, id, live)?;
        }
        if matches!(event, ActionAnimationEvent::ComboBranch)
            && self
                .battle
                .plugins
                .get(&id)
                .is_some_and(|plugin| plugin.ids[0] == 0x104)
        {
            let live = interpreter.as_deref_mut().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "formation combo callback needs live interpreter",
                )
            })?;
            self.battle_navigation_combo_branch(assets, id, &mut live.random)?;
        }
        let catalog = self
            .battle
            .plugins
            .get(&id)
            .ok_or_else(|| absent("animation event plugin absent"))?
            .catalog
            .clone();
        let elapsed = self.battle.elapsed;
        let mut character = self
            .battle
            .character(id)
            .ok_or_else(|| absent("battle character absent"))?
            .clone();
        character.clock = elapsed;
        let effects = character.animation_event(event, &catalog)?;
        if interpreter.is_none() && !effects.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "battle action event needs live interpreter",
            ));
        }
        *self
            .battle
            .character_mut(id)
            .ok_or_else(|| absent("battle character absent"))? = character;
        if let Some(live) = interpreter.as_deref_mut() {
            self.apply_battle_action_effects_with_scripts(assets, id, &effects, live)?;
        }
        self.battle_flush_character_requests(assets, interpreter, id)
    }

    pub(crate) fn battle_action_message(
        &mut self,
        _assets: &mut dyn EventAssets,
        _interpreter: Option<&mut Interpreter>,
        id: ActorId,
        message: u16,
        payload: u32,
    ) -> io::Result<i32> {
        let standard = self
            .battle
            .plugins
            .get(&id)
            .is_some_and(|plugin| plugin.ids[2] == 0x301);
        let Some(character) = self.battle.character_mut(id) else {
            return Ok(-1);
        };
        match message {
            // Messages go to the selected action. The base action (0x300)
            // ignores this one; the standard action (0x301) stores it.
            2 if standard => character.action.prohibit_conversation = payload as u8,
            2 => {}
            3 => character.action.use_fb_request = payload != 0,
            _ => return Ok(-1),
        }
        Ok(0)
    }

    pub(crate) fn battle_attach_character(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut Interpreter>,
        id: ActorId,
    ) -> io::Result<i32> {
        let status = self.battle_update_attach_status(id)?;
        if status < 2 {
            return Ok(-1);
        }
        if status >= 3 {
            return Ok(1);
        }
        if self.battle.plugins[&id].loader_status < 3 {
            if !self.actors.get(id).is_some_and(|actor| actor.data_attached)
                && !self.attach_actor_model_handler_with_scripts(
                    assets,
                    interpreter.as_deref_mut(),
                    id,
                    false,
                )?
            {
                return Ok(-1);
            }
            self.battle_loader_check_animation_precreate(assets, interpreter.as_deref_mut(), id)?;
            let plugin = self
                .battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| absent("battle plugin actor absent"))?;
            plugin.loader_status = 3;
            if self.action_bindings.contains_key(&id) {
                plugin.loader_action_stage = 1;
                plugin.loader_action_number = 2;
            }
            self.battle_refresh_action_catalog(id)?;
            self.battle
                .character_mut(id)
                .ok_or_else(|| absent("battle character absent"))?
                .action
                .animation_type = self.battle.plugins[&id].loader_animation_type;
        }
        if self.battle.plugins[&id].action_status < 3 {
            let actor = self
                .actors
                .get(id)
                .ok_or_else(|| absent("action attach actor absent"))?;
            if let Some(attributes) = actor.attributes {
                self.battle
                    .character_mut(id)
                    .ok_or_else(|| absent("battle character absent"))?
                    .action
                    .super_armour = attributes.weight_index == 0;
                if let Some(fall) = self
                    .actors
                    .get_mut(id)
                    .and_then(|actor| actor.fall.as_mut())
                {
                    let tables = self
                        .battle
                        .tables
                        .as_ref()
                        .ok_or_else(|| absent("action attach fall coefficients missing"))?;
                    let coefficients =
                        tables.fall_coefficients[usize::from(attributes.weight_index)];
                    fall.gravity_scale_bits = coefficients[0];
                    fall.drag_scale_bits = coefficients[1];
                }
            }
            self.battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| absent("battle plugin actor absent"))?
                .action_status = 4;
        }
        if self.battle.plugins[&id].parameter_status < 3 {
            self.battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| absent("battle plugin actor absent"))?
                .parameter_status = 3;
        }
        if self.battle.plugins[&id].ids[0] == 0x102 && self.battle_ai_attach_status(id) < 3 {
            let live = interpreter.as_deref_mut().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "AI attachment needs live interpreter",
                )
            })?;
            self.battle_ai_attach(assets, id, live)?;
        }
        // Attaching a character visits each plugin below status 3. Collision
        // attaches at aggregate 2; waiting for aggregate 4 here would
        // deadlock on its own newly initialized status 2.
        self.battle_collision_attach(id)?;
        if !self.battle.plugins[&id].battle_start_hooked && self.battle.parameters.contains_key(&id)
        {
            let live = interpreter.ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "battle-start effects need live interpreter",
                )
            })?;
            // Attaching calls each element's battle start with no flag; the
            // ailment's silent onset comes from task 4's state alone, so a
            // mid-battle attach is not "setup".
            self.battle_character_battle_start_effects(assets, id, &mut live.random, false)?;
            self.battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| absent("battle plugin actor absent"))?
                .battle_start_hooked = true;
        }
        self.battle_update_attach_status(id)?;
        Ok(0)
    }

    pub(crate) fn battle_attach_character_second(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut Interpreter>,
        id: ActorId,
        ambush: bool,
    ) -> io::Result<()> {
        if self.battle.plugins[&id].loader_status == 3 {
            self.battle_loader_action_run(assets, interpreter.as_deref_mut(), id)?;
            self.battle_set_stand_position(assets, id, -1)?;
            if ambush {
                let member = self
                    .battle
                    .character(id)
                    .ok_or_else(|| absent("ambush actor absent"))?;
                let hero = self
                    .session_seed
                    .as_ref()
                    .map_or(u32::from(self.policy.current_character), |seed| {
                        u32::from(seed.state.config.current_character())
                    });
                // The loader excludes only instance zero of the active hero.
                // Parameter attachment below has its own susceptibility test.
                if member.action.revive_state == 0
                    && member.team == 0
                    && (member.order.character != hero || member.order.instance as u8 != 0)
                    && self.battle_can_ever_inflict_ailment(id, 2)?
                {
                    let random = &mut interpreter
                        .as_deref_mut()
                        .ok_or_else(|| absent("ambush posture requires shared random state"))?
                        .random;
                    let actor = self
                        .actors
                        .get_mut(id)
                        .ok_or_else(|| absent("ambush model absent"))?;
                    let posture = Posture {
                        yaw: crate::fall_control::ee::mul(
                            f32::from_bits(0x40c9_0fdb),
                            random.draw_float(),
                        ),
                        ..actor.local_posture()
                    };
                    actor.rotate.set_chara_posture(posture);
                    actor.set_local_posture(actor.rotate.current);
                    actor.display_world = Some(actor.placement);
                    self.battle_sync_actor_facts(id)?;
                }
            }
        }
        if self.battle.plugins[&id].parameter_status == 3 {
            let snapshot = self
                .battle
                .character(id)
                .ok_or_else(|| absent("parameter attach actor absent"))?
                .clone();
            let rebirth = snapshot.action.revive_state != 0;
            let mut ailment = if rebirth || snapshot.team != 0 {
                0
            } else {
                snapshot.ailment
            };
            if !rebirth {
                if let Some(value) = snapshot.order.flags.starting_ailment()
                    && self.battle_can_ever_inflict_ailment(id, value)?
                {
                    ailment = value;
                }
                if snapshot.team == 0 && ambush && self.battle_can_ever_inflict_ailment(id, 2)? {
                    ailment = 2;
                }
            }
            let live = interpreter.as_deref_mut().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "battle-start ailment needs live interpreter",
                )
            })?;
            self.battle_set_ailment(
                assets,
                id,
                ailment,
                -1.0,
                &mut super::battle_formation::BattleFormationRuntime::Full(live),
            )?;
            if ailment != 0 && ailment == snapshot.ailment && snapshot.team == 0 && !rebirth {
                // Carried field ailments use the standard parameter's
                // constructor path and suppress the battle-onset line. Avoid a duplicate
                // queued initializer when the stored ailment already matches.
                self.battle.progression.pending_effects.retain(|effect|!matches!(effect,crate::combat::effects::EffectCommand::SetAilment{actor,..}if *actor==id));
                let live = interpreter.as_deref_mut().ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::Unsupported,
                        "carried ailment needs live interpreter",
                    )
                })?;
                self.battle_initialize_ailment_control(
                    assets,
                    id,
                    ailment,
                    true,
                    &mut live.random,
                )?;
            }
            if !rebirth && snapshot.order.flags.full_hp() {
                let character = self
                    .battle
                    .character_mut(id)
                    .ok_or_else(|| absent("battle character absent"))?;
                character.hp = character.hp_max;
                // Mod feature `kh2-combo`: a fight that starts Jack at full HP
                // starts him at full MP too.
                if snapshot.team == 0 && snapshot.order.character == crate::combat::kh2_ether::JACK
                {
                    self.kh2_mp_refill();
                }
            }
            let live = interpreter.ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "parameter attachment needs live interpreter",
                )
            })?;
            self.battle_flush_effects_with_scripts(assets, live)?;
            self.battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| absent("battle plugin actor absent"))?
                .parameter_status = 4;
        }
        self.battle_update_attach_status(id)?;
        self.battle_publish_effect_parameters();
        Ok(())
    }

    fn battle_can_ever_inflict_ailment(&self, id: ActorId, ailment: u8) -> io::Result<bool> {
        let subject = super::battle_effects::effect_subject(
            &self.battle.characters,
            &self.battle.parameters,
            &self.battle.progression,
            id,
        )?;
        crate::combat::effects::can_ever_inflict(
            &subject,
            ailment,
            self.battle.effects.contains(subject.identity, 0x3d, 0xfff),
        )
    }

    pub(super) fn battle_set_stand_position(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        number: i32,
    ) -> io::Result<()> {
        let stand = if number == -1 {
            u32::from(
                self.battle
                    .character(id)
                    .ok_or_else(|| absent("stand actor absent"))?
                    .order
                    .stand,
            )
        } else {
            number as u32
        };
        if stand != 0 {
            // The stand lookup reads the primary landscape, returning -1
            // while it is absent or detached (status 0x2000). A staged raw
            // map is not a stand owner, and displayed may still name the old
            // map. Placing at the stand uses zero position/posture on failure.
            let mut pose = None;
            if stand == u32::from(u16::MAX) {
                for number in (150..249).chain(1..149) {
                    if let Some(candidate) = self.battle_primary_stand_pose(assets, number)? {
                        pose = Some(candidate);
                        break;
                    }
                }
            } else {
                pose = self.battle_primary_stand_pose(assets, stand)?;
                // A character that walks the floor goes to the origin when
                // its stand has no floor or the floor turns it away.
                if let Some(found) = pose
                    && self.actors.get(id).is_some_and(|actor| {
                        actor.collision_present && actor.floor.attribute & 4 != 0
                    })
                    && self.battle_stand_floor_refused(assets, id, found.authored)?
                {
                    pose = None;
                }
            }
            let (position, rotation) =
                pose.map_or(([0.0; 3], [0.0; 3]), |pose| (pose.authored, pose.rotation));
            let actor = self
                .actors
                .get_mut(id)
                .ok_or_else(|| absent("stand field actor absent"))?;
            actor.set_local_position(Vector3::new(position[0], position[1], position[2]));
            actor.rotate.set_chara_posture(Posture {
                pitch: rotation[0],
                yaw: rotation[1],
                roll: rotation[2],
            });
            actor.placement.posture = actor.rotate.current;
            actor.display_world = Some(actor.placement);
        }
        if let Some(actor) = self.actors.get_mut(id) {
            actor.floor.unlimited_once = true;
            super::fall_control::clear_actor_fall(actor);
        }
        self.battle_sync_actor_facts(id)
    }

    /// A stand of the primary landscape; none while that landscape is absent
    /// or detached, or when the stand is empty.
    pub(super) fn battle_primary_stand_pose(
        &self,
        assets: &mut dyn EventAssets,
        stand: u32,
    ) -> io::Result<Option<crate::trigger_entry::StandPose>> {
        let primary = &self.map.slots.slots()[0];
        let Some(map) = primary
            .resource
            .filter(|_| primary.status & 0x40 != 0)
            .map(|resource| resource.map)
        else {
            return Ok(None);
        };
        Ok(assets
            .map_stand_position(map, stand)?
            .filter(|pose| !pose.empty))
    }

    /// The floor height query at a stand point, sharing the background query
    /// state; whether it refuses the stand.
    fn battle_stand_floor_refused(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        point: [f32; 3],
    ) -> io::Result<bool> {
        use crate::fall_control::{FallQueries, NativeQuad};
        let mut ground = super::fall_ground::PreparedFallGround::new(self, assets)?;
        ground.height(NativeQuad::from_f32([point[0], point[1], point[2], 1.0]))?;
        let refused = stand_floor_refused(ground.query_state().payload);
        ground.commit(self, id)?;
        Ok(refused)
    }

    fn battle_sync_actor_facts(&mut self, id: ActorId) -> io::Result<()> {
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| absent("battle field actor absent"))?;
        let position = actor.local_position().as_array();
        let yaw = actor.local_posture().yaw;
        let section = actor.fall.as_ref().map_or(0, |fall| fall.section);
        let attribute = actor.floor.attribute;
        if let Some(character) = self.battle.character_mut(id) {
            character.position = position;
            character.yaw = yaw;
            character.airborne = (2..=6).contains(&section);
            character.collision.attribute = attribute;
            character.collision.on_ground = attribute & 2 != 0;
            character.collision.hurt_enabled = attribute & 0x8000_0000 != 0;
        }
        Ok(())
    }

    /// Every character's status reads its model's live blend, so each run
    /// refreshes them all.
    fn battle_sync_motion_blending(&mut self) {
        for character in &mut self.battle.characters {
            character.action.motion_blending = self
                .actors
                .get(character.actor)
                .is_some_and(|actor| actor.anim.blending());
        }
    }

    /// Process consumes the stored group request at priority 3.
    /// A lower-priority refusal still clears the latch; it does not
    /// cancel the action-kind callback that follows the request.
    fn battle_consume_motion_group(&mut self, id: ActorId, kind: u8) -> io::Result<()> {
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| absent("motion request actor absent"))?;
        let character = self
            .battle
            .character(id)
            .ok_or_else(|| absent("motion request character absent"))?;
        let force =
            actor.animation.direct_motion_count != 0 || character.action.initial_idle_request;
        let plugin = self
            .battle
            .plugins
            .get(&id)
            .ok_or_else(|| absent("motion request plugin absent"))?;
        let blend = crate::combat::action::motion_compensation(
            plugin.native_motion_kind,
            kind,
            crate::combat::action::MotionBlendFacts {
                current_motion: actor
                    .anim
                    .running()
                    .map_or(0, |request| request.index & 0xff_ffff),
                unfreeze_requested: character.action.unfreeze_requested,
                bend_end_compensation: plugin.bend_stiffness[2],
                use_fb_request: character.action.use_fb_request,
                initial_idle_request: character.action.initial_idle_request,
            },
        );
        let blend = self.kh2_combo_idle_blend(id, kind, blend);
        let Some(mut request) = self
            .battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| absent("battle plugin actor absent"))?
            .pending_motion_group
            .take()
        else {
            return Ok(());
        };
        if force {
            request.flags |= 1;
        }
        if self
            .animation
            .queue_motion_group(&mut self.actors, id, request)?
        {
            self.battle_finish_motion_group(id, blend)?;
        }
        Ok(())
    }

    fn battle_finish_motion_group(&mut self, id: ActorId, blend: f32) -> io::Result<()> {
        let use_field = self
            .battle
            .character(id)
            .ok_or_else(|| absent("motion request character absent"))?
            .action
            .use_fb_request;
        let actor = self
            .actors
            .get_mut(id)
            .ok_or_else(|| absent("motion request actor absent"))?;
        if let Some((_, row)) = actor.animation.field_immediate.as_mut() {
            row.pending_blend = Some(if blend == 0.0 { f32::MAX } else { blend });
        }
        // Only an accepted group request that uses the field request selects
        // type 1. A missing field package leaves the slot unchanged.
        if use_field
            && let Some((slot, _)) =
                crate::animation_request_scheduler::ez_active_slot(&actor.animation_sets, 1)
        {
            actor.animation.motion_active_slot = slot;
        }
        Ok(())
    }

    fn battle_process_motion_state(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        // Every Process restores the motion switch's active slot from the
        // controller. Scripted Ez idle/walk may have selected a field package
        // while the base action owned the character between lessons.
        self.actors
            .get_mut(id)
            .ok_or_else(|| absent("motion actor absent"))?
            .animation
            .motion_active_slot = self.battle.plugins[&id].motion_slot;
        // Process clears the one-frame interrupt lock, while the freeze's
        // independent mask remains owned by its release path.
        self.battle
            .character_mut(id)
            .ok_or_else(|| absent("motion character absent"))?
            .action
            .motion_locked = false;
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| absent("motion actor absent"))?;
        let serial = actor.anim.serial();
        let count = actor.animation.direct_motion_count;
        let motion = actor.anim.running().map(|request| request.index as u8);
        let plugin = self
            .battle
            .plugins
            .get(&id)
            .ok_or_else(|| absent("motion plugin absent"))?;
        let decreased = count < plugin.observed_direct_count;
        let mut kind = self
            .battle
            .character(id)
            .ok_or_else(|| absent("battle character absent"))?
            .action
            .priority_floor;
        if decreased {
            kind = self
                .battle
                .character_mut(id)
                .ok_or_else(|| absent("battle character absent"))?
                .action
                .pending_kind
                .take();
            if self
                .battle
                .character(id)
                .ok_or_else(|| absent("battle character absent"))?
                .action
                .no_down_freeze
            {
                self.battle_on_motion_freeze_with_scripts(assets, id, 1, Some(interpreter))?;
                kind = self
                    .battle
                    .character(id)
                    .ok_or_else(|| absent("battle character absent"))?
                    .action
                    .priority_floor;
            }
        } else if kind.is_none() && serial != self.battle.plugins[&id].observed_motion_serial {
            kind = motion
                .and_then(|motion| self.battle.plugins[&id].motion_kinds.get(&motion).copied());
        }
        if let Some(kind) = kind {
            self.battle_consume_motion_group(id, kind)?;
        }
        let plugin = self
            .battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| absent("battle plugin actor absent"))?;
        plugin.observed_motion_serial = serial;
        plugin.observed_direct_count = count;
        if let Some(kind) = kind {
            self.battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| absent("battle plugin actor absent"))?
                .native_motion_kind = kind;
        }
        if let Some(kind) = kind
            && (self
                .battle
                .character(id)
                .ok_or_else(|| absent("battle character absent"))?
                .action
                .kind
                != kind
                || kind == 4)
        {
            let catalog = self.battle.plugins[&id].catalog.clone();
            let effects = self
                .battle
                .character_mut(id)
                .ok_or_else(|| absent("battle character absent"))?
                .animation_event(ActionAnimationEvent::ChangeKind(kind), &catalog)?;
            self.apply_battle_action_effects_with_scripts(assets, id, &effects, interpreter)?;
        }
        if kind.is_some() {
            let action = &mut self
                .battle
                .character_mut(id)
                .ok_or_else(|| absent("battle character absent"))?
                .action;
            action.unfreeze_requested = false;
            action.priority_floor = None;
        }
        // Process supplies idle even without literal clip 1;
        // the active motion processor owns missing-clip handling.
        if self.battle.character(id).is_some_and(|character| {
            character.action.initial_idle_request
                || (character.action.freeze_flags == 0 && !character.action.no_down_freeze)
        }) {
            let plugin = &self.battle.plugins[&id];
            let character = self
                .battle
                .character(id)
                .ok_or_else(|| absent("battle character absent"))?;
            let force =
                character.action.initial_idle_request && !character.action.direct_motion_requested;
            let blend = crate::combat::action::motion_compensation(
                plugin.native_motion_kind,
                1,
                crate::combat::action::MotionBlendFacts {
                    current_motion: self
                        .actors
                        .get(id)
                        .ok_or_else(|| absent("battle field actor absent"))?
                        .anim
                        .running()
                        .map_or(0, |request| request.index & 0xff_ffff),
                    unfreeze_requested: character.action.unfreeze_requested,
                    bend_end_compensation: plugin.bend_stiffness[2],
                    use_fb_request: character.action.use_fb_request,
                    initial_idle_request: character.action.initial_idle_request,
                },
            );
            let admitted = self.animation.queue_motion_group(
                &mut self.actors,
                id,
                MotionGroupRequest {
                    motion: 1,
                    group: 0,
                    priority: 1,
                    speed: 1.0,
                    flags: plugin.motion_flags as u8 | u8::from(force),
                },
            )?;
            if admitted {
                let blend = self.kh2_combo_idle_blend(id, 1, blend);
                self.battle_finish_motion_group(id, blend)?;
            }
            self.battle
                .plugins
                .get_mut(&id)
                .ok_or_else(|| absent("battle plugin actor absent"))?
                .motion_kinds
                .insert(1, 1);
        }
        // Process consumes the constructor latch after the idle
        // fallback, including when the animation switch refuses priority.
        self.battle
            .character_mut(id)
            .ok_or_else(|| absent("battle character absent"))?
            .action
            .initial_idle_request = false;
        // The standard action sets idle (-1) immediately after Process. It is
        // a queued request; it does not end the active attack or down clip.
        if self
            .battle
            .character(id)
            .ok_or_else(|| absent("battle character absent"))?
            .action
            .can_interrupt(1)
        {
            let ailment = self
                .battle
                .character(id)
                .ok_or_else(|| absent("battle character absent"))?
                .ailment;
            let variant = if matches!(ailment, 6 | 9)
                && self.battle.plugins[&id].catalog.motions.contains(&51)
            {
                1
            } else {
                0
            };
            let motion = 1 + 50 * variant;
            // Setting idle falls back to variant 0 after the requested
            // variant misses; it submits that request without a second test.
            self.battle
                .character_mut(id)
                .ok_or_else(|| absent("battle character absent"))?
                .action
                .pending_kind = Some(1);
            self.battle_motion_request(id, motion, 1, 0.0, false)?;
        }
        Ok(())
    }

    /// The battle character's Process visits the six active plugin groups in
    /// this exact order. Field Move/Rotate/FAS still advance in their own stage.
    pub(crate) fn battle_actor_run(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut Interpreter>,
        id: ActorId,
        sync: f32,
    ) -> io::Result<()> {
        if self.battle.character(id).is_none() {
            return Ok(());
        }
        if !sync.is_finite() || sync < 0.0 {
            return Err(absent("battle actor sync is invalid"));
        }
        self.battle_sync_actor_facts(id)?;
        self.battle_sync_motion_blending();
        self.battle_sync_shared_volty()?;
        let elapsed = self.battle.elapsed;
        self.battle
            .character_mut(id)
            .ok_or_else(|| absent("battle character absent"))?
            .clock = elapsed;
        if self.battle.plugins[&id].attach_pending {
            let status = self.battle_update_attach_status(id)?;
            if status == 2 {
                if self.battle_attach_character(assets, interpreter.as_deref_mut(), id)? >= 0 {
                    let ambush = self
                        .battle
                        .runtime
                        .as_ref()
                        .is_some_and(|r| r.settings().flags & 1 != 0);
                    self.battle_attach_character_second(
                        assets,
                        interpreter.as_deref_mut(),
                        id,
                        ambush,
                    )?;
                    self.battle
                        .plugins
                        .get_mut(&id)
                        .ok_or_else(|| absent("battle plugin actor absent"))?
                        .attach_pending = false;
                }
            } else if status >= 3 {
                self.battle
                    .plugins
                    .get_mut(&id)
                    .ok_or_else(|| absent("battle plugin actor absent"))?
                    .attach_pending = false;
            }
        }
        let control = self.battle.plugins[&id].ids[0];
        if matches!(control, 0x101..=0x104) {
            let live = interpreter.as_deref_mut().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "battle control needs live interpreter",
                )
            })?;
            if control == 0x102 {
                self.battle_ai_run(assets, id, sync, live)?;
            } else {
                self.battle_control_run(assets, id, sync, live)?;
            }
        }
        self.battle_loader_run(assets, interpreter.as_deref_mut(), id)?;
        if self.battle.plugins[&id].ids[2] == 0x301
            && self
                .battle
                .character(id)
                .ok_or_else(|| absent("battle character absent"))?
                .attach_status
                >= 4
        {
            let live = interpreter.as_deref_mut().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "battle action needs live interpreter",
                )
            })?;
            self.battle
                .character_mut(id)
                .ok_or_else(|| absent("battle character absent"))?
                .action
                .advance_latches(ActionFrameFacts {
                    delta: sync,
                    ..ActionFrameFacts::default()
                })?;
            self.battle_process_bend_timer(assets, id, sync, Some(&mut *live))?;
            self.battle_process_motion_state(assets, id, live)?;
            self.battle_grab_process(id, sync)?;
            self.battle_rotation_difference(id)?;
            let character = self
                .battle
                .character(id)
                .ok_or_else(|| absent("battle character absent"))?
                .clone();
            let plugin = &self.battle.plugins[&id];
            let victim = character
                .action
                .grab
                .and_then(|grab| self.battle.character(grab.victim));
            let facts = ActionFrameFacts {
                delta: sync,
                attach_status: character.attach_status,
                target: character.target,
                approach: plugin.action_approach_status()?,
                detouring: plugin.action_detouring()?,
                direction_difference: plugin.direction_difference,
                // The action process and the charge/item/backstep gates query
                // the action's stored target, not the parameter's target.
                target_holding: character
                    .action
                    .attack_target
                    .and_then(|target| self.battle.character(target))
                    .is_some_and(|target| target.action.grab.is_some()),
                airborne: character.airborne,
                tactics_line_waiting: self
                    .battle
                    .conversation
                    .search(Some(id), None)
                    .is_some_and(|request| (0xdb..=0xdf).contains(&request.id)),
                death_line_waiting: self
                    .battle
                    .conversation
                    .search(Some(id), Some(0xc8))
                    .is_some(),
                death_fade_working: self.battle_death_fade_working(id)?,
                model_ready: self.actors.get(id).is_some_and(|actor| actor.data_attached),
                revive_colour_working: self.battle_revive_colour_working(id)?,
                grabbed_victim_allowed: victim.is_some_and(|victim| {
                    victim.live()
                        && !matches!(victim.action.public_status(), 9 | 10)
                        && self
                            .battle
                            .runtime
                            .as_ref()
                            .and_then(|runtime| runtime.pending_volty())
                            .is_none_or(|pending| pending.user != BattleId::from(victim.order))
                }),
                grabbed_victim_pad_controlled: victim.is_some_and(|victim| {
                    self.battle
                        .plugins
                        .get(&victim.actor)
                        .is_some_and(|plugin| plugin.ids[0] == 0x101)
                }),
                grabbed_victim_struggle: victim
                    .and_then(|victim| self.battle.plugins.get(&victim.actor))
                    .map_or(0.0, |plugin| plugin.struggle),
                // The battle task's conversation manager; the battle managers
                // include it.
                conversation_manager: self.battle.managers_present,
                motion_blending: self
                    .actors
                    .get(id)
                    .is_some_and(|actor| actor.anim.blending()),
            };
            let catalog = plugin.action_catalog();
            let parameters = character.action_parameters();
            let effects = self
                .battle
                .character_mut(id)
                .ok_or_else(|| absent("battle character absent"))?
                .action
                .advance_requests_before_colour(facts, parameters, &catalog, &mut live.random)?;
            let damage_turn = effects
                .iter()
                .any(|effect| matches!(effect, ActionEffect::TurnToYaw(_)));
            self.battle
                .character_mut(id)
                .ok_or_else(|| absent("battle character absent"))?
                .apply_action_effects(&effects)?;
            self.apply_battle_action_effects_with_scripts(assets, id, &effects, live)?;
            if self.kh2_combo_owner(id) {
                self.kh2_combo_settle_input(id);
                self.kh2_combo_tick(assets, id, &mut live.random)?;
            } else if let Some(plugin) = self.battle.plugins.get_mut(&id) {
                // A weapon changed away from a Keyblade drops its KH2 state.
                plugin.kh2_combo = None;
                plugin.kh2_menu = None;
            }
            self.battle_colour_controller_run(assets, id, sync)?;
            let facts = ActionFrameFacts {
                revive_colour_working: self.battle_revive_colour_working(id)?,
                ..facts
            };
            let parameters = self
                .battle
                .character(id)
                .ok_or_else(|| absent("battle character absent"))?
                .action_parameters();
            let effects = self
                .battle
                .character_mut(id)
                .ok_or_else(|| absent("battle character absent"))?
                .action
                .advance_tactics_after_colour(facts, parameters)?;
            self.battle
                .character_mut(id)
                .ok_or_else(|| absent("battle character absent"))?
                .apply_action_effects(&effects)?;
            self.apply_battle_action_effects_with_scripts(assets, id, &effects, live)?;
            self.battle_rotation_run(id, damage_turn)?;
            self.battle_action_tactics_run_with_scripts(assets, id, live)?;
            self.battle_formation_run_with_scripts(assets, id, sync, live)?;
            self.battle_full_volty_aura_run_with_scripts(assets, Some(&mut *live), id, sync)?;
            let tail_facts = ActionFrameFacts {
                model_ready: self.actors.get(id).is_some_and(|actor| actor.data_attached),
                revive_colour_working: self.battle_revive_colour_working(id)?,
                motion_blending: self
                    .actors
                    .get(id)
                    .is_some_and(|actor| actor.anim.blending()),
                ..facts
            };
            let effects = self
                .battle
                .character_mut(id)
                .ok_or_else(|| absent("battle character absent"))?
                .action
                .advance_revival_tail(tail_facts)?;
            self.battle
                .character_mut(id)
                .ok_or_else(|| absent("battle character absent"))?
                .apply_action_effects(&effects)?;
            self.apply_battle_action_effects_with_scripts(assets, id, &effects, live)?;
            // A body that died standing starts its fall in place.
            self.battle_dead_stander_fall(assets, id, &mut live.random)?;
        }
        self.battle_publish_effect_parameters();
        if self.battle.plugins[&id].ids[3] == 0x401
            && self
                .battle
                .character(id)
                .ok_or_else(|| absent("battle character absent"))?
                .attach_status
                >= 4
        {
            let live = interpreter.as_deref_mut().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "battle ailment needs live interpreter",
                )
            })?;
            self.battle_ailment_run(assets, live, id, sync)?;
            self.battle_tick_tactics(assets, id, sync, &mut live.random)?;
            let endured = self
                .battle
                .character_mut(id)
                .map(|character| std::mem::take(&mut character.endured_pending))
                .unwrap_or(false);
            if endured {
                self.battle_cure_effect_with_scripts(assets, Some(&mut *live), id, 0)?;
                self.battle_damage_number(id, 1, 3, 55.0, -1.0)?;
            }
        }
        if matches!(self.battle.plugins[&id].ids[4], 0x501 | 0x502) {
            let live = interpreter.as_deref_mut().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "battle movement needs live interpreter",
                )
            })?;
            self.battle_movement_run(assets, id, sync, &mut live.random)?;
        }
        if self.kh2_combo_owner(id) {
            if let Some(live) = interpreter.as_deref_mut() {
                self.kh2_limit_run(assets, id, &mut live.random)?;
            }
            self.kh2_air_move(assets, id)?;
        }
        if matches!(self.battle.plugins[&id].ids[5], 0x601 | 0x602) {
            let live = interpreter.as_deref_mut().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "battle collision needs live interpreter",
                )
            })?;
            self.battle_collision_run(assets, live, id)?;
        }
        if self.kh2_combo_owner(id)
            && let Some(live) = interpreter.as_deref_mut()
        {
            self.kh2_magic_run(assets, live, id)?;
        }
        self.battle_flush_character_requests(assets, interpreter.as_deref_mut(), id)?;
        if let Some(live) = interpreter.as_deref_mut() {
            self.battle_flush_effects_with_scripts(assets, live)?;
        }
        if self
            .battle
            .character(id)
            .is_some_and(|character| character.delete_requested)
        {
            self.battle_delete_character(assets, interpreter, id, false)?;
        }
        Ok(())
    }

    pub(crate) fn battle_ai_damage_motion_only(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        pitch: f32,
        yaw: f32,
        side: u8,
        random: &mut EngineRandom,
    ) -> io::Result<i32> {
        self.battle_damage_motion_only(assets, id, 0.0, pitch, yaw, side, false, random)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "native DoBend keeps the side and three ordered stiffness arguments separate"
    )]
    pub(crate) fn battle_bend(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        side: u8,
        first: f32,
        second: f32,
        third: f32,
        random: &mut EngineRandom,
    ) -> io::Result<i32> {
        let stiffness = [first, second, third];
        match self.dispatch_battle_action(assets, id, random, |character, catalog, _| {
            character
                .action
                .do_bend(side, stiffness, character.action_parameters(), catalog)
        }) {
            Ok(()) => {
                let plugin = self
                    .battle
                    .plugins
                    .get_mut(&id)
                    .ok_or_else(|| absent("battle plugin actor absent"))?;
                plugin.bend_stiffness = stiffness;
                plugin.bend_replay_time = first + second;
                Ok(0)
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(-1),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn battle_formation_forward(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        direction: i32,
        speed: f32,
        reverse: bool,
        random: &mut EngineRandom,
    ) -> io::Result<i32> {
        if !speed.is_finite() {
            return Err(absent("non-finite forward motion speed"));
        }
        let character = self
            .battle
            .character(id)
            .ok_or_else(|| absent("forward motion character absent"))?;
        let plugin = self
            .battle
            .plugins
            .get(&id)
            .ok_or_else(|| absent("forward motion plugin absent"))?;
        if !plugin.motion_attributes_ready {
            return Err(absent("forward motion attributes not loaded"));
        }
        let variant = if direction == -1 {
            match character.ailment {
                9 => 3,
                2 => 2,
                4 => 1,
                _ => 0,
            }
        } else {
            u8::try_from(direction).map_err(|_| absent("forward variant outside native byte"))?
        };
        let attribute = plugin
            .move_variant_attributes
            .get(usize::from(variant))
            .copied()
            .ok_or_else(|| absent("forward variant outside loaded attributes"))?;
        let variant = if attribute & 3 == 0 { 0 } else { variant };
        let bonus = if character.controlled_hero && character.revisions.move_speed == 0 {
            20
        } else {
            character.revisions.move_speed.min(50)
        };
        let speed = speed * (100.0 + f32::from(bonus)) / 100.0;
        match self.dispatch_battle_action(assets, id, random, |character, catalog, _| {
            character.action.do_forward(
                3 + 50 * variant,
                speed,
                reverse,
                character.action_parameters(),
                catalog,
            )
        }) {
            Ok(()) => Ok(0),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(-1),
            Err(error) => Err(error),
        }
    }

    fn battle_grab_start(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        target: ActorId,
        runtime: &mut BattleFormationRuntime<'_>,
    ) -> io::Result<()> {
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| absent("grab owner field actor absent"))?;
        let other = self
            .actors
            .get(target)
            .ok_or_else(|| absent("grab target field actor absent"))?;
        let identity = (other.number, other.packed & 255);
        let (controller, offset) = if actor.fall.is_some() {
            let own = if actor.data_attached {
                actor.local_position().as_array()
            } else {
                [0.0; 3]
            };
            let destination = if other.data_attached {
                other.local_position().as_array()
            } else {
                [0.0; 3]
            };
            // The start is OWN minus TARGET. Both knots are
            // directions in the target handler's frame, not world positions.
            use crate::fall_control::ee;
            let start: [f32; 3] = std::array::from_fn(|lane| ee::sub(own[lane], destination[lane]));
            // The grab start: `add.s` radii, atan2f of the `sub.s` deltas,
            // the fast sine/cosine, and (0, y, radius) turned by
            // `mula.s`/`madd.s`.
            let radius = ee::add(
                actor.camera_walk.map_or(0.0, |walk| walk.radius),
                other.camera_walk.map_or(0.0, |walk| walk.radius),
            );
            let height_difference = other.camera_walk.map_or(0.0, |walk| walk.height)
                - actor.camera_walk.map_or(0.0, |walk| walk.height);
            let [x, _, z] = suck_goal_plane(start, radius);
            let goal = [x, start[1].max(-height_difference).min(0.0), z];
            let inverse = crate::dynamics::inverse_rotate(&other.hierarchy_root());
            let start = crate::dynamics::transform_direction(&inverse, start);
            let goal = crate::dynamics::transform_direction(&inverse, goal);
            let delta = std::array::from_fn(|lane| goal[lane] - start[lane]);
            let duration = crate::movement::length3(delta) / 3.0;
            let controller = self.battle.progression.hermite.allocate()?;
            if let Some(controller) = controller {
                self.battle.progression.hermite.configure_two(
                    controller,
                    [0.0, duration],
                    [start, goal],
                )?;
            }
            // The grab uses the common Move connection, with no extra target
            // object name. Its priority delta has one owner.
            self.movement_connect_character(id, 1, identity.0, identity.1);
            let params = &mut self
                .actors
                .get_mut(id)
                .ok_or_else(|| absent("battle field actor absent"))?
                .movement
                .connection_mut()
                .params;
            params.field_152 = 0;
            params.angle_x = 0.0;
            params.angle_y = 0.0;
            let offset = if controller.is_some() { start } else { goal };
            params.offset = [offset[0], offset[1], offset[2], 1.0];
            (controller, offset)
        } else {
            // The NULL Move branch skips Hermite and connection setup.
            (None, [0.0; 3])
        };
        if let Some(previous) = self
            .battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| absent("battle plugin actor absent"))?
            .grab_connection
            .take()
            && let Some(controller) = previous.controller
        {
            self.battle.progression.hermite.release(controller)?;
        }
        self.battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| absent("battle plugin actor absent"))?
            .grab_connection = Some(BattleGrabConnection {
            target,
            offset,
            controller,
            time: 0.0,
        });
        let actor = self
            .actors
            .get_mut(id)
            .ok_or_else(|| absent("battle field actor absent"))?;
        actor.floor.landscape_follow = false;
        if actor.collision_present {
            actor.floor.attribute &= !1;
        }
        for character in &mut self.battle.characters {
            if character.target == Some(id) {
                character.target = None;
            }
        }
        // The grabber cures its own ailment.
        self.battle_cure_ailment_runtime(assets, id, runtime)?;
        self.battle_sync_actor_facts(id)?;
        // Source setup keeps the connection even if its grab-loop attack
        // refuses. The ordinary -1 is therefore a quiet refusal.
        match self.dispatch_battle_action(assets, id, runtime.random(), |character, catalog, _| {
            character.action.do_attack(
                crate::combat::action::AttackRequest::GrabLoop,
                Some(target),
                character.action_parameters(),
                catalog,
            )
        }) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn battle_grab_process(&mut self, id: ActorId, sync: f32) -> io::Result<()> {
        let Some(plugin) = self.battle.plugins.get_mut(&id) else {
            return Ok(());
        };
        if plugin.grab_restore_follow {
            if let Some(actor) = self.actors.get_mut(id) {
                actor.floor.landscape_follow = true;
            }
            plugin.grab_restore_follow = false;
        }
        let Some(mut connection) = plugin.grab_connection else {
            return Ok(());
        };
        let target = self.actors.get(connection.target).ok_or_else(|| {
            absent("connected grab target disappeared before native deletion callback")
        })?;
        let identity = (target.number, target.packed & 255);
        if let Some(controller) = connection.controller {
            connection.time += sync;
            if self
                .actors
                .get(id)
                .is_some_and(|actor| actor.fall.is_some())
            {
                connection.offset = self
                    .battle
                    .progression
                    .hermite
                    .sample(controller, connection.time)?;
                // The grab process changes ONLY the radial quad. A
                // scripted reconnect retains its current type/target/limits.
                self.actors
                    .get_mut(id)
                    .ok_or_else(|| absent("battle field actor absent"))?
                    .movement
                    .connection_mut()
                    .params
                    .offset = [
                    connection.offset[0],
                    connection.offset[1],
                    connection.offset[2],
                    1.0,
                ];
            }
        }
        self.battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| absent("battle plugin actor absent"))?
            .grab_connection = Some(connection);
        if let Some(actor) = self.actors.get_mut(id) {
            actor.floor.landscape_follow = false;
            actor.rotate.arm(
                crate::movement::RotateCapture::Character {
                    character: identity.0,
                    variant: identity.1,
                    offset: [0.0; 3],
                    copy_posture: false,
                },
                -1.0,
                2,
                Posture::default(),
                actor.local_posture(),
            );
        }
        Ok(())
    }

    pub(crate) fn battle_suck_end(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        damaged: bool,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        let Some(connection) = self
            .battle
            .plugins
            .get_mut(&id)
            .and_then(|plugin| plugin.grab_connection.take())
        else {
            if let Some(character) = self.battle.character_mut(id) {
                character.action.grab = None;
            }
            return Ok(());
        };
        if let Some(controller) = connection.controller {
            self.battle.progression.hermite.release(controller)?;
        }
        // Restore whichever shared connection is current now, including one
        // replaced by command 0x2A during this grab.
        self.movement_connect_stop(id);
        let actor = self
            .actors
            .get_mut(id)
            .ok_or_else(|| absent("grab release field actor absent"))?;
        let posture = actor.rotate.current;
        actor.rotate.set_chara_posture(posture);
        actor.set_local_posture(posture);
        if actor.collision_present {
            actor.floor.attribute = (actor.floor.attribute | 1) & !0xffc0_0000;
        }
        let plugin = self
            .battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| absent("battle plugin actor absent"))?;
        plugin.grab_restore_follow = true;
        let attached = plugin.attached;
        let output = self.battle_abort_special_effect(id, 0x54, 0xff, None, attached)?;
        self.battle_apply_effect_output_with_random(output, Some(random))?;
        self.battle
            .character_mut(id)
            .ok_or_else(|| absent("grab release character absent"))?
            .action
            .grab = None;
        self.battle_sync_actor_facts(id)?;
        if damaged && let Some(target) = self.actors.get(connection.target) {
            let target = target.placement.position.as_array();
            let own = self
                .actors
                .get(id)
                .ok_or_else(|| absent("battle field actor absent"))?
                .placement
                .position
                .as_array();
            // The grab end: atan2f of the `sub.s` deltas own - target.
            let yaw = crate::world::fall_ground::atan2f(
                crate::fall_control::ee::sub(own[0], target[0]),
                crate::fall_control::ee::sub(own[2], target[2]),
            );
            self.battle_damage_motion_only(
                assets,
                id,
                10.0,
                f32::from_bits(0xbf5f_66f3),
                yaw,
                255,
                true,
                random,
            )?;
        }
        Ok(())
    }
    /// The model's facing yaw; zero without a loaded model.
    pub(super) fn battle_handler_yaw(&self, id: ActorId) -> f32 {
        self.actors
            .get(id)
            .filter(|actor| actor.data_attached)
            .map_or(0.0, |actor| super::fall_control::chara_rotate2(actor)[1])
    }
    /// A dead body still standing idle takes a zero damage launch facing its
    /// own way; a refused launch leaves it standing.
    pub(super) fn battle_dead_stander_fall(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        let Some(character) = self.battle.character(id) else {
            return Ok(());
        };
        let parameters = character.action_parameters();
        if !character.action.dead_stander(parameters) {
            return Ok(());
        }
        let yaw = self.battle_handler_yaw(id);
        self.battle_damage_motion_only(
            assets,
            id,
            0.0,
            f32::from_bits(0xbf49_0fdb),
            yaw,
            255,
            false,
            random,
        )?;
        Ok(())
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "native damage motion call keeps polar components, side and forced-fall flag separate"
    )]
    pub(crate) fn battle_damage_motion_only(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        magnitude: f32,
        pitch: f32,
        yaw: f32,
        side: u8,
        force_fall: bool,
        random: &mut EngineRandom,
    ) -> io::Result<i32> {
        if ![magnitude, pitch, yaw].into_iter().all(f32::is_finite) {
            return Err(absent("non-finite damage motion argument"));
        }
        let side = if side < 2 {
            side
        } else {
            // Within a quarter turn of the model's facing is the front.
            use crate::fall_control::ee;
            let current = self.battle_handler_yaw(id);
            let difference = crate::combat::control::folded_difference(yaw, current);
            u8::from(!ee::lt(f32::from_bits(0x3fc9_0fdb), difference))
        };
        let result = self.dispatch_battle_action(assets, id, random, |character, catalog, _| {
            character.action.do_damage_motion_only(
                magnitude,
                side,
                force_fall,
                character.action_parameters(),
                catalog,
            )
        });
        if let Err(error) = result {
            if error.kind() == io::ErrorKind::WouldBlock {
                return Ok(-1);
            }
            return Err(error);
        }
        let skip = self
            .actors
            .get(id)
            .and_then(|actor| actor.fall.as_ref())
            .is_some_and(|fall| {
                (fall.flags & 8 != 0 || (2..=6).contains(&fall.section)) && magnitude == 0.0
            });
        if !skip {
            self.battle_polar_inertia(id, magnitude, pitch, yaw)?;
            if self
                .actors
                .get(id)
                .is_some_and(|actor| actor.fall.is_some())
            {
                self.battle
                    .character_mut(id)
                    .ok_or_else(|| absent("battle character absent"))?
                    .action
                    .damage_yaw = yaw
                    + if side == 0 {
                        f32::from_bits(0x4049_0fdb)
                    } else {
                        0.0
                    };
            }
        }
        if force_fall
            && self
                .actors
                .get(id)
                .is_some_and(|actor| actor.fall.is_some())
        {
            self.apply_fall_control(
                assets,
                id,
                crate::commands::actor_requests::FallControl::FallStartDefault,
            )?;
        }
        Ok(0)
    }
    pub(super) fn battle_polar_inertia(
        &mut self,
        id: ActorId,
        magnitude: f32,
        pitch: f32,
        yaw: f32,
    ) -> io::Result<()> {
        let actor = self
            .actors
            .get_mut(id)
            .ok_or_else(|| absent("inertia actor absent"))?;
        let Some(fall) = actor.fall.as_mut() else {
            return Ok(());
        };
        fall.set_polar_inertia(magnitude, pitch, yaw, true)
    }

    pub(super) fn battle_sync_parameter_aliases(&mut self) -> io::Result<()> {
        let aliases = self
            .battle
            .plugins
            .iter()
            .filter_map(|(id, plugin)| {
                (plugin.ids[3] == 0x402)
                    .then_some(plugin.parameter_alias)
                    .flatten()
                    .map(|owner| (*id, owner))
            })
            .collect::<Vec<_>>();
        for (id, owner) in aliases {
            let revisions = self
                .battle_status_revisions(owner)
                .ok_or_else(|| absent("shot shared status revisions absent"))?;
            let mut parameter = self
                .battle_status_parameters(owner)
                .cloned()
                .ok_or_else(|| absent("shot shared status owner absent"))?;
            parameter.persistent_person = None;
            let destination = self
                .battle
                .character_mut(id)
                .ok_or_else(|| absent("shot alias character absent"))?;
            destination.hp = 1;
            destination.hp_max = 1;
            destination.hp_writable = false;
            destination.damage_stats = parameter.damage_stats();
            destination.status_reference = Some(owner);
            destination.revisions = revisions;
            self.battle.parameters.insert(id, parameter);
        }
        Ok(())
    }

    fn battle_hit_facts(&self, id: ActorId) -> io::Result<crate::combat::collision::HitFacts> {
        use crate::combat::{
            action::ActionSource,
            collision::{HitFacts, ReactionMotions},
        };
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| absent("hit victim actor absent"))?;
        let character = self
            .battle
            .character(id)
            .ok_or_else(|| absent("hit victim character absent"))?;
        let catalog = &self
            .battle
            .plugins
            .get(&id)
            .ok_or_else(|| absent("hit victim plugin absent"))?
            .catalog;
        let fall = actor.fall.as_ref();
        Ok(HitFacts {
            victim_move_available: fall.is_some(),
            victim_collision_available: actor.collision_present,
            victim_fall_section: fall.map_or(0, |fall| fall.section),
            victim_fall_kind: fall.map_or(0, |fall| fall.section),
            victim_air_hit_side: character.action.damage_side,
            can_pause: self.battle_can_pause()?,
            reaction_motions: ReactionMotions {
                bend: [catalog.motion_exists(24), catalog.motion_exists(74)],
                guard_break: catalog.motion_exists(9),
                fire_jump: catalog.motion_exists(21),
                ex_die: catalog.motion_exists(19),
                damage: [catalog.motion_exists(16), catalog.motion_exists(66)],
                down: [catalog.motion_exists(17), catalog.motion_exists(67)],
                damage_down_compensation: 0.0,
            },
            owner_tactics_target: None,
            protection: self.kh2_protection(id),
            keyblade_swing: character.action.kind == 4 && self.kh2_combo_running(id),
            kh2_revenge: None,
        })
    }

    /// The standard collision's flag init writes the selected field class only.
    fn battle_collision_init_flags(&mut self, id: ActorId) -> io::Result<()> {
        let actor = self
            .actors
            .get_mut(id)
            .ok_or_else(|| absent("collision initialization actor absent"))?;
        if actor.collision_present {
            actor.floor.attribute = 0x003f_018f;
            self.battle_sync_actor_facts(id)?;
        }
        Ok(())
    }

    fn battle_collision_attach(&mut self, id: ActorId) -> io::Result<()> {
        let plugin = self
            .battle
            .plugins
            .get(&id)
            .ok_or_else(|| absent("collision attach plugin absent"))?;
        if plugin.collision_status >= 3 || !matches!(plugin.ids[5], 0x601 | 0x602) {
            return Ok(());
        }
        if plugin.ids[5] == 0x601 {
            // The standard collision's attach initializes flags and authored
            // attack spheres before publishing status 4; the shot's only sets 4.
            self.battle_collision_init_flags(id)?;
            self.battle_set_collision_area(id, 350.0, f32::from_bits(0x4006_0a92))?;
        }
        self.battle.plugins.get_mut(&id).unwrap().collision_status = 4;
        Ok(())
    }

    fn battle_collision_modeling_changed(&mut self, id: ActorId) -> io::Result<()> {
        let plugin = self
            .battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| absent("collision model-change plugin absent"))?;
        // The character calls the selected collision's model-changed hook.
        // The standard collision sets its flag; the shot keeps the base no-op.
        if plugin.ids[5] == 0x601 {
            plugin.collision_model_changed = true;
        }
        Ok(())
    }

    fn battle_collision_process_ready(&mut self, id: ActorId) -> io::Result<bool> {
        let plugin = self
            .battle
            .plugins
            .get(&id)
            .ok_or_else(|| absent("collision process plugin absent"))?;
        let reinitialize = plugin.ids[5] == 0x601 && plugin.collision_model_changed;
        // Process defers only the flag reset to aggregate ready (4).
        // The ordinary collision check below uses its own phase, even if a
        // different plugin is temporarily loading during an equipment reload.
        if reinitialize && self.battle_update_attach_status(id)? == 4 {
            self.battle_collision_init_flags(id)?;
            self.battle
                .plugins
                .get_mut(&id)
                .unwrap()
                .collision_model_changed = false;
        }
        Ok(self.battle.plugins[&id].collision_status == 4)
    }

    fn battle_collision_run(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        id: ActorId,
    ) -> io::Result<()> {
        use crate::combat::collision::{CollisionSource, collect_candidates};
        if !self.battle_collision_process_ready(id)? {
            return Ok(());
        }
        // The standard collision publishes the action's no-down state to the
        // field collision's bit 4 before the attack-window filter. The shot
        // collision does not write it; the base action answers false.
        if self.battle.plugins[&id].ids[5] == 0x601
            && self
                .actors
                .get(id)
                .is_some_and(|actor| actor.collision_present)
        {
            let no_hit_back = self.battle.plugins[&id].ids[2] == 0x301
                && self
                    .battle
                    .character(id)
                    .ok_or_else(|| absent("collision action owner absent"))?
                    .action
                    .super_armour;
            self.actors.get_mut(id).unwrap().floor.battle.no_hit_back = no_hit_back;
        }
        self.battle_sync_parameter_aliases()?;
        self.battle_refresh_current_attack(id)?;
        if self
            .battle
            .character(id)
            .ok_or_else(|| absent("battle character absent"))?
            .collision
            .attribute
            & 0xffc0_0000
            == 0
        {
            return Ok(());
        }
        let mut geometry = self.battle_prepare_hit_geometry(assets)?;
        // A swing Jack's barrier turns away strikes nobody.
        let use_y = self.battle.character(id).is_some_and(|c| {
            c.collision.kind == crate::combat::collision::CollisionKind::Character
        });
        if self.kh2_reflect_touch(id, &geometry, use_y)? {
            return Ok(());
        }
        // A KH2 window strikes with its own shapes on Jack's pose.
        let strike = self.kh2_strike_shapes(assets, id)?;
        let character = self
            .battle
            .character(id)
            .ok_or_else(|| absent("battle character absent"))?;
        let source = CollisionSource {
            actor: id,
            state: character.collision,
            position: character.position,
        };
        let candidates = match &strike {
            Some(shapes) => collect_candidates(
                &self.battle.characters,
                source,
                &mut super::kh2_combo::Kh2Strike {
                    geometry: &mut geometry,
                    attacker: id,
                    shapes,
                    struck: Vec::new(),
                },
            )?,
            None => collect_candidates(&self.battle.characters, source, &mut geometry)?,
        };
        for candidate in candidates {
            // The hit sets the victim action's intersected point and deals
            // damage. The base action's are no-ops (damage answers -1): only
            // the standard action is damaged.
            if !self.battle_victim_takes_damage(candidate.victim) {
                continue;
            }
            if strike.is_some() && self.kh2_window_landed(id, candidate.victim) {
                continue;
            }
            let outcome = self.battle_resolve_hit(
                assets,
                interpreter,
                id,
                candidate.victim,
                candidate.point,
                None,
            )?;
            if strike.is_some() {
                self.kh2_note_test(id, candidate.victim, &outcome);
            }
            if outcome.disposition == crate::combat::collision::HitDisposition::Hit {
                self.kh2_combo_hit_landed(id);
            }
            if outcome.guarded {
                self.kh2_combo_blocked(assets, candidate.victim, id, &mut interpreter.random)?;
            }
        }
        Ok(())
    }

    pub(crate) fn battle_resolve_hit(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        attacker: ActorId,
        victim: ActorId,
        point: [f32; 3],
        volty_index: Option<u8>,
    ) -> io::Result<crate::combat::collision::HitOutcome> {
        self.battle_resolve_hit_as(
            assets,
            interpreter,
            attacker,
            victim,
            point,
            volty_index,
            None,
        )
    }

    /// [`Self::battle_resolve_hit`], with mod feature `kh2-combo`'s spell hit
    /// in place of the attacker's own attack when `spell` is given.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn battle_resolve_hit_as(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        attacker: ActorId,
        victim: ActorId,
        point: [f32; 3],
        volty_index: Option<u8>,
        spell: Option<&super::kh2_combo::kh2_magic::SpellHit>,
    ) -> io::Result<crate::combat::collision::HitOutcome> {
        use crate::combat::{
            character::damage_owner_index,
            collision::{HitRequest, resolve_hit},
        };
        self.battle_sync_effect_attached();
        self.battle_sync_parameter_aliases()?;
        self.battle_sync_shared_volty()?;
        // Mod feature `kh2-combo`: Reflect, Leaf Bracer and a running limit
        // drop every hit on Jack while they last.
        if spell.is_none()
            && let Some(outcome) = self
                .kh2_magic_shield(attacker, victim)
                .or_else(|| self.kh2_limit_shield(attacker, victim))
        {
            return Ok(outcome);
        }
        let original_gauges = self
            .battle
            .characters
            .iter()
            .map(|character| {
                let owner = character.volty_reference.unwrap_or(character.actor);
                let gauge = self
                    .battle
                    .character(owner)
                    .map_or(character.volty, |owner| owner.owned_volty);
                (owner, gauge)
            })
            .collect::<BTreeMap<_, _>>();
        let mut attack = if let Some(index) = volty_index {
            self.battle_attack_for_motion(attacker, 12, i32::from(index))?
        } else if let Some(spell) = spell {
            self.kh2_spell_attack(attacker, victim, spell)?
        } else {
            self.battle_current_attack(attacker)?
        };
        if volty_index.is_none() && spell.is_none() {
            self.kh2_combo_adjust_attack(attacker, victim, &mut attack);
        }
        // Berserk Charge: a KH2 swing during MP Charge gains strength.
        let berserk = if volty_index.is_none()
            && spell.is_none()
            && self.kh2_open_window(attacker).is_some()
            && self.kh2_combo_owner(attacker)
        {
            self.kh2_combo
                .as_ref()
                .and_then(|data| data.support)
                .map_or(0, |support| {
                    self.kh2_abilities()
                        .berserk_strength(&support, self.kh2_mp_charging())
                })
        } else {
            0
        };
        let own_mark = (attack.hit_effect_character, attack.hit_effect_number);
        let own_sound = attack.hit_sound;
        let mut facts = self.battle_hit_facts(victim)?;
        // Mod feature `kh2-combo`: a KH2 swing or spell carries its revenge
        // value and the victim's limit in place of Radiata's stagger rules.
        let kh2_revenge = if let Some(spell) = spell {
            Some(spell.hit.revenge)
        } else if volty_index.is_none() && self.kh2_combo_owner(attacker) {
            self.kh2_open_window(attacker).map(|hit| hit.revenge)
        } else {
            None
        };
        facts.kh2_revenge = kh2_revenge.map(|value| {
            let character = self.actors.get(victim).map_or(0, |actor| actor.number);
            (value, crate::combat::kh2_combo::revenge_limit(character))
        });
        let owner = damage_owner_index(&self.battle.characters, attacker)?
            .map(|index| self.battle.characters[index].actor);
        facts.owner_tactics_target = owner
            .and_then(|owner| self.battle_active_tactics(owner, 0))
            .map(|tactics| tactics.target);
        let equipment_effects = owner
            .map(|owner| {
                self.battle
                    .effects
                    .attack_effects(self.battle_effect_identity(owner)?, 16)
            })
            .transpose()?
            .unwrap_or_default()
            .into_iter()
            .map(|(id, value)| lycoris_formats::apc::ApcAddEffect { id, value })
            .collect();
        let request = HitRequest {
            attacker,
            victim,
            attack,
            point,
            volty_index,
            equipment_effects,
            kh2_percent: spell.and_then(|spell| self.kh2_spell_boost(spell)),
        };
        let tables = self
            .battle
            .tables
            .clone()
            .ok_or_else(|| absent("hit has no prepared combat tables"))?;
        let items =
            lycoris_formats::item_parameters::ItemParameters::parse(&tables.item_parameters, 1024)?;
        let mut revision_stage = self.battle_stage_effect_revisions()?;
        let mut characters = self.battle.characters.clone();
        for character in &mut characters {
            character.clock = self.battle.elapsed;
        }
        let mut effects = self.battle.effects.clone();
        let mut parameters = self.battle.parameters.clone();
        let mut acquisition = self.battle.acquisition.clone();
        let mut progression = self.battle.progression.clone();
        let mut seed = self.session_seed.clone();
        let mut random = interpreter.random.clone();
        let frame = self.battle_effect_frame(false);
        let hero = seed
            .as_ref()
            .map_or(u32::from(self.policy.current_character), |seed| {
                u32::from(seed.state.config.current_character())
            });
        let battle_lookup_ready = self.application.task_readiness(4) == 4;
        let personal_effects_owned = self
            .special_effects
            .as_ref()
            .is_some_and(|manager| manager.equipment_owned);
        let mut host = super::battle_effects::BattleHitEffectHost {
            manager: &mut effects,
            parameters: &mut parameters,
            acquisition: &mut acquisition,
            progression: &mut progression,
            revision_stage: &mut revision_stage,
            seed: &mut seed,
            frame,
            battle_lookup_ready,
            personal_effects_owned,
            hero,
            item_table: &items,
            item_boost: self.kh2_item_boost(),
            charge_per_mp: self.kh2_magic_data().map(|magic| magic.charge_per_mp),
        };
        // Mod feature `kh2-combo`: a KH2 guard takes no damage and never breaks.
        let kh2_guard = self.kh2_combo_guarding(victim);
        let mut saved_revisions = None;
        if kh2_guard && let Some(character) = characters.iter_mut().find(|c| c.actor == victim) {
            saved_revisions = Some((
                character.revisions.guard_damage_zero,
                character.revisions.disable_guard_break,
            ));
            character.revisions.guard_damage_zero = 100;
            character.revisions.disable_guard_break = 100;
        }
        if berserk > 0
            && let Some(character) = characters.iter_mut().find(|c| c.actor == attacker)
        {
            character.damage_stats.attack = character.damage_stats.attack.saturating_add(berserk);
        }
        let mut outcome = resolve_hit(&mut characters, &request, facts, &mut random, &mut host)?;
        if berserk > 0
            && let Some(character) = characters.iter_mut().find(|c| c.actor == attacker)
        {
            character.damage_stats.attack = character.damage_stats.attack.saturating_sub(berserk);
        }
        if let Some((zero, unbreakable)) = saved_revisions
            && let Some(character) = characters.iter_mut().find(|c| c.actor == victim)
        {
            character.revisions.guard_damage_zero = zero;
            character.revisions.disable_guard_break = unbreakable;
        }
        // The shot parameter borrows attack stats/revisions, while its HP
        // mutations are stubs. A hit cannot write through its captured status.
        self.battle.characters = characters;
        self.battle.effects = effects;
        self.battle.parameters = parameters;
        self.battle.acquisition = acquisition;
        self.battle.progression = progression;
        self.session_seed = seed;
        // A hit may create an owner without the World Execute wrapper. Record
        // its owner-order tail before any ensuing animation/script callback can
        // create another field or combat owner.
        self.battle_sync_effect_owner_order()?;
        self.battle_commit_effect_revisions(&revision_stage)?;
        let gauges = self
            .battle
            .characters
            .iter()
            .map(|character| {
                let owner = character.volty_reference.unwrap_or(character.actor);
                let gauge = self
                    .battle
                    .character(owner)
                    .map_or(character.volty, |owner| owner.owned_volty);
                (owner, gauge)
            })
            .collect::<BTreeMap<_, _>>();
        for (owner, gauge) in gauges {
            if original_gauges.get(&owner) != Some(&gauge) {
                self.battle_commit_volty(owner, gauge)?;
            }
        }
        interpreter.random = random;
        // Mod feature `kh2-combo`: a KH2 hit spark takes the place of the
        // attack's own hit mark and of the link's additional one (the red
        // mark or surround smoke a link gives its members' hits).
        if volty_index.is_none()
            && outcome.disposition == crate::combat::collision::HitDisposition::Hit
            && !outcome.guarded
            && match spell {
                Some(spell) => self.kh2_spell_hit_spark(attacker, victim, point, spell),
                None => self.kh2_hit_spark(attacker, victim, point),
            }
        {
            outcome.events.retain(|event| {
                !matches!(
                    event,
                    crate::combat::collision::HitEvent::HitMark { character, number, .. }
                        if (*character, *number) == own_mark
                ) && !matches!(
                    event,
                    crate::combat::collision::HitEvent::AdditionalHitMark { .. }
                )
            });
        }
        // A KH2 window's or spell's own hit sound takes the place of the
        // attack's; the guard and guard-break sounds stay.
        if volty_index.is_none()
            && outcome.disposition == crate::combat::collision::HitDisposition::Hit
            && !outcome.guarded
            && outcome.reaction != crate::combat::collision::Reaction::GuardBreak
            && match spell {
                Some(spell) => spell.hit.sound.is_some(),
                None => self.kh2_window_hit_sound(attacker).is_some(),
            }
        {
            outcome.events.retain(|event| {
                !matches!(
                    event,
                    crate::combat::collision::HitEvent::HitSound(sound) if *sound == own_sound
                )
            });
        }
        // A KH2 window's hit moves the victim by the KH2 rules; a blow lifts
        // it after the hit's own events.
        let lift = if volty_index.is_none() {
            self.kh2_start_knock(attacker, victim, &outcome, spell.map(|s| s.hit.clone()))
        } else {
            None
        };
        if outcome.disposition == crate::combat::collision::HitDisposition::Hit {
            // A spell hit's own sound; MP Rage for a hit that hurt Jack.
            if let Some(clip) = spell.and_then(|spell| spell.hit.sound)
                && let Some(from) = self.battle.character(attacker).map(|c| c.position)
            {
                self.kh2_magic_sound(
                    attacker,
                    clip,
                    from.map(|v| v / crate::combat::kh2_casters::SCALE),
                );
            }
            self.kh2_mp_rage(victim, outcome.damage);
        }
        self.battle_apply_hit_events(assets, interpreter, attacker, victim, &outcome.events)?;
        if let Some(lift) = lift {
            self.kh2_lift(assets, victim, lift)?;
        }
        self.battle_flush_effects_with_scripts(assets, interpreter)?;
        self.battle_publish_effect_parameters();
        Ok(outcome)
    }

    pub(crate) fn battle_victim_takes_damage(&self, victim: ActorId) -> bool {
        self.battle
            .plugins
            .get(&victim)
            .is_some_and(|plugin| plugin.ids[2] == 0x301)
    }

    /// The selected victim's action owns the direct damage call, which
    /// selects attacker APC set 12 and the supplied parameter index.
    pub(crate) fn battle_do_damage_for_volty(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        attacker: ActorId,
        victim: ActorId,
        parameter: u8,
    ) -> io::Result<i32> {
        // The base action's Volty damage answers -1 without effect.
        if attacker == victim
            || self.battle.character(attacker).is_none()
            || self.battle.character(victim).is_none()
            || !self.battle_victim_takes_damage(victim)
        {
            return Ok(-1);
        }
        let point = self
            .battle
            .character(victim)
            .ok_or_else(|| absent("battle character absent"))?
            .last_intersected_point;
        let outcome = self.battle_resolve_hit(
            assets,
            interpreter,
            attacker,
            victim,
            point,
            Some(parameter),
        )?;
        Ok(outcome.damage as i32)
    }

    fn battle_apply_hit_events(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        attacker: ActorId,
        victim: ActorId,
        events: &[crate::combat::collision::HitEvent],
    ) -> io::Result<()> {
        use crate::combat::collision::HitEvent;
        for event in events {
            match *event {
                HitEvent::Motion { actor, effect } => self
                    .apply_battle_action_effects_with_scripts(
                        assets,
                        actor,
                        &[effect],
                        interpreter,
                    )?,
                HitEvent::Conversation { actor, id } => {
                    self.battle_request_conversation(assets, Some(interpreter), actor, id)?
                }
                HitEvent::Inertia {
                    victim,
                    magnitude,
                    launch_angle,
                    direction,
                } => self.battle_polar_inertia(victim, magnitude, launch_angle, direction)?,
                HitEvent::Knockback {
                    victim, stop, half, ..
                } => {
                    if let Some(fall) = self
                        .actors
                        .get_mut(victim)
                        .and_then(|actor| actor.fall.as_mut())
                    {
                        if stop {
                            fall.flags &= !8;
                        } else if half {
                            let inertia = fall.inertia.to_f32();
                            fall.velocity.set_lane(0, inertia[0] * 0.5);
                            fall.velocity.set_lane(2, inertia[2] * 0.5);
                            fall.flags &= !8;
                        } else {
                            fall.inertia.set_lane(1, 0.0);
                        }
                    }
                    if !stop
                        && !half
                        && self
                            .actors
                            .get(victim)
                            .is_some_and(|actor| actor.fall.is_some())
                    {
                        self.apply_fall_control(
                            assets,
                            victim,
                            crate::commands::actor_requests::FallControl::FallStartDefault,
                        )?;
                    }
                }
                HitEvent::HitSound(sound) => self.battle_play_se(
                    victim,
                    0,
                    u32::from(sound),
                    0x8000_0000,
                    audio::SeParams {
                        p5: 0,
                        p6: 0x40,
                        p7: 0x40,
                        p8: 0,
                    },
                )?,
                HitEvent::ClearAilment { victim } => {
                    // The cure ends the ailment's control even with no effect
                    // behind it.
                    if let Some(character) = self.battle.character(victim)
                        && character.hp_writable
                    {
                        self.battle_delete_ailment_control(assets, victim)?;
                    }
                }
                HitEvent::CopyAilment { .. } => {}
                HitEvent::HpDamage {
                    victim, died: true, ..
                } => {
                    // Setting damage: KO state, field emotion, then withdraw
                    // only the waiting low-HP conversation.
                    self.battle_parameter_damage_feedback_runtime(
                        assets,
                        victim,
                        true,
                        false,
                        &mut super::battle_formation::BattleFormationRuntime::Full(
                            &mut *interpreter,
                        ),
                    )?;
                }
                HitEvent::HpDamage {
                    victim,
                    died: false,
                    low_hp: true,
                    ..
                } => {
                    self.battle_request_conversation(assets, Some(&mut *interpreter), victim, 0xcd)?
                }
                HitEvent::HpDamage { .. } => {}
                HitEvent::DeathCredit {
                    owner,
                    party_credit,
                    ..
                } => {
                    if party_credit {
                        self.battle_record_party_killer(owner);
                        self.battle_add_kill_skill_points(owner)?;
                    }
                }
                HitEvent::BendStiffness(stiffness) => {
                    let plugin = self
                        .battle
                        .plugins
                        .get_mut(&victim)
                        .ok_or_else(|| absent("bend actor absent"))?;
                    plugin.bend_stiffness = stiffness;
                    plugin.bend_replay_time = stiffness[0] + stiffness[1];
                }
                _ => {
                    if !self.battle_presentation_hit_event(
                        assets,
                        attacker,
                        victim,
                        event,
                        &mut interpreter.random,
                    )? {
                        return Err(io::Error::new(
                            io::ErrorKind::Unsupported,
                            "hit presentation event has no concrete owner",
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    pub(crate) fn battle_play_se(
        &mut self,
        id: ActorId,
        bank: u32,
        se: u32,
        packed: u32,
        params: audio::SeParams,
    ) -> io::Result<()> {
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| absent("battle SE actor absent"))?;
        let spatial = self.position_sound_volume(
            actor.placement.position.as_array(),
            self.audio.requests_seen,
        )?;
        self.push_audio_request(audio::AudioRequestKind::SePlay {
            bank: bank as i32,
            id: se,
            packed,
            positional: true,
            in_world: true,
            spatial,
            params,
        });
        Ok(())
    }

    pub(crate) fn battle_use_item(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        mut item: crate::combat::action::ItemUse,
        random: &mut EngineRandom,
    ) -> io::Result<i32> {
        let tables = self.battle_effect_tables()?;
        let items =
            lycoris_formats::item_parameters::ItemParameters::parse(&tables.item_parameters, 1024)?;
        let record = items.record(item.number)?;
        let bytes = record.bytes();
        item.motion_variant = if item.target == Some(id)
            || u16::from_le_bytes([bytes[6], bytes[7]]) & 0xfff == 0x7b
        {
            0
        } else {
            u8::from(matches!((bytes[0x15] >> 3) & 7, 3 | 5))
        };
        if item.target_type == 4 && item.revive_identity.is_none() {
            return Err(absent("revive item target has no native identity"));
        }
        // Using an item retains the recipient as the action's target only.
        // The user's parameter target remains the combat target, including
        // when the recipient is self or the action refuses the item request.
        match self.dispatch_battle_action(assets, id, random, |character, _, _| {
            // The action reads the motion controller's interrupt lock, set on
            // motion reset. The camp exit deliberately sets this latch before
            // the battle item use, bypassing the ordinary interrupt query.
            character
                .action
                .do_use_item(item, character.action.motion_locked)
        }) {
            Ok(()) => Ok(0),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(-1),
            Err(error) => Err(error),
        }
    }

    /// The manager performs notifications before the slot is retired. Field
    /// character release passes keep_field=true to this same path.
    pub(crate) fn battle_delete_character(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut Interpreter>,
        id: ActorId,
        keep_field: bool,
    ) -> io::Result<()> {
        self.battle_delete_character_with_random(assets, interpreter, id, keep_field, None)
    }
    pub(crate) fn battle_delete_character_with_random(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut Interpreter>,
        id: ActorId,
        keep_field: bool,
        mut random: Option<&mut EngineRandom>,
    ) -> io::Result<()> {
        let Some(character) = self.battle.character(id).cloned() else {
            return Ok(());
        };
        if !keep_field
            && interpreter.is_none()
            && self
                .actors
                .get(id)
                .is_some_and(|actor| actor.clone_of.is_none())
        {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "battle field deletion needs the global-script interpreter",
            ));
        }
        let owns_formation = self
            .battle
            .formations
            .managers
            .iter()
            .any(|manager| manager.leader.actor == id);
        let needs_random = owns_formation
            || self.battle.parameters.contains_key(&id)
            || self
                .battle
                .plugins
                .values()
                .any(|plugin| plugin.ai.is_some())
            || self
                .battle
                .characters
                .iter()
                .any(|character| character.action.grab.is_some());
        if needs_random && random.is_none() && interpreter.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "battle deletion callbacks need the shared RNG",
            ));
        }
        self.battle_sync_parameter_aliases()?;
        // Deleting a battle character, in order:
        // (A) Every other slot, ascending, is told of the deletion; each runs
        //     plugin groups 1..6, then relinks its creator.
        for other in deletion_notification_order(&self.battle.characters, id) {
            // Notify the battle AI and its navigator, then the formation
            // navigator. The AI callback can consume a random value.
            // Effect retirement needs this even without an RNG owner.
            let stream = deletion_stream(&mut random, &mut interpreter);
            self.battle_ai_character_deleted_for(assets, other, id, stream)?;
            if self
                .battle
                .plugins
                .get(&other)
                .is_some_and(|plugin| plugin.ids[0] == 0x104)
                && let Some(navigation) = self.battle.progression.navigators.get_mut(&other)
            {
                navigation.character_deleted(id);
            }
            // Group 3, the standard action: end the grab when this slot holds
            // the deleted one, then tell its formation manager.
            if needs_random {
                let holds = self
                    .battle
                    .character(other)
                    .and_then(|c| c.action.grab)
                    .is_some_and(|grab| grab.victim == id);
                if holds {
                    let stream = deletion_stream(&mut random, &mut interpreter)
                        .ok_or_else(missing_deletion_stream)?;
                    self.battle_suck_end(assets, other, true, stream)?;
                }
                let stream = deletion_stream(&mut random, &mut interpreter)
                    .ok_or_else(missing_deletion_stream)?;
                self.battle_formation_character_deleted_for(assets, other, id, stream)?;
            }
            let effects = self
                .battle
                .character_mut(other)
                .map(|character_other| character_other.character_deleted(id, character.owner))
                .unwrap_or_default();
            // An approach on the deleted character stops moving.
            if effects.contains(&ActionEffect::StopMovement) {
                self.battle_stop_movement(other)?;
            }
            // Group 4, the shot parameter, only clears its target. Its
            // captured status and Volty reference remain alive by reference
            // count after the creating actor retires.
            if let Some(plugin) = self.battle.plugins.get_mut(&other)
                && plugin.item_target == Some(id)
            {
                plugin.item_target = None;
            }
        }
        // (B) The conversation manager is told.
        self.battle_conversation_character_deleted(assets, interpreter.as_deref_mut(), id)?;
        // (C) The acquisition is told (the drop roll). The effects of (A)
        // take effect at once, so the queued ones are flushed before the roll.
        if needs_random {
            let stream = deletion_stream(&mut random, &mut interpreter)
                .ok_or_else(missing_deletion_stream)?;
            self.battle_flush_effects(assets, stream)?;
            if self.battle.parameters.contains_key(&id) {
                self.battle_collect_deleted_reward(id, stream)?;
            }
        }
        // (D) The team's defeat count goes up unless team 15 or -1.
        if character.team != 0xf
            && self.battle.deleted_by_team[usize::from(character.team)] != u32::MAX
        {
            self.battle.deleted_by_team[usize::from(character.team)] =
                self.battle.deleted_by_team[usize::from(character.team)].wrapping_add(1);
        }
        // (E) The array slot is cleared. The row is kept here until the end
        // because the destructor below still reads its own state.
        // (F) The destructor returns every plugin group to its base plugin,
        // even when activation was locked.
        // Group 1 first: release Escape's character flag before
        // retaining the field actor after a successful battle.
        if self
            .battle
            .plugins
            .get(&id)
            .is_some_and(|plugin| plugin.ids[0] == 0x103)
        {
            self.battle_deactivate_plugin(assets, interpreter.as_deref_mut(), id, 0x103)?;
        }
        // Group 3, the standard action's destructor: its manager, the sign
        // aura, then the grab controller.
        if owns_formation {
            if let Some(live) = interpreter.as_deref_mut() {
                self.battle_end_formation_with_scripts(assets, id, true, live)?;
            } else {
                let stream = random.as_deref_mut().ok_or_else(missing_deletion_stream)?;
                self.battle_end_formation(assets, id, true, stream)?;
            }
        }
        self.battle_end_full_volty_aura_with_scripts(assets, interpreter.as_deref_mut(), id)?;
        self.battle_release_deleted_grab(id)?;
        // The other plugin destructors (tactics, parameter lists, the other
        // slots' lists) are bookkeeping here; this runs after the
        // destructor so state it re-creates for the deleted one is dropped,
        // and its effect flush covers what the destructor queued.
        if needs_random {
            let stream = deletion_stream(&mut random, &mut interpreter)
                .ok_or_else(missing_deletion_stream)?;
            self.battle_progression_character_deleted(assets, id, stream)?;
        }
        // Group 4, the standard parameter's destructor: pop the parameters,
        // then its ailment control.
        let owns_standard = self.battle.plugins.get(&id).is_some_and(|plugin| {
            plugin.ids[3] == 0x401 || plugin.retained_parameters.contains_key(&0x401)
        });
        if owns_standard && let Some(mut parameter) = self.battle_status_parameters(id).cloned() {
            let person = parameter.persistent_person.and_then(|number| {
                self.session_seed
                    .as_mut()
                    .and_then(|seed| seed.state.people.get_mut(u32::from(number)))
            });
            let restored_emotion = parameter.finish(person);
            // Popping the parameters writes field PMF entry 9 by the declared
            // character, including private nonzero-instance life copies.
            if let Some(restored) = restored_emotion
                && let Some(person) = self
                    .session_seed
                    .as_mut()
                    .and_then(|seed| seed.state.people.get_mut(character.order.character))
            {
                person.prefix_mut()[0x7a..0x7c]
                    .copy_from_slice(&i16::from(restored.value).to_le_bytes());
            }
            self.battle
                .character_mut(id)
                .ok_or_else(|| absent("battle character absent"))?
                .owned_volty
                .value = parameter.life[0x24];
            *self
                .battle_status_parameters_mut(id)
                .ok_or_else(|| absent("battle own status parameters absent"))? = parameter;
        }
        self.battle_delete_ailment_control(assets, id)?;
        // Abort the battle-finish special effects after every plugin group
        // has been returned to its base.
        self.battle_finish_deleted_effects(assets, id)?;
        self.battle_publish_effect_parameters();
        self.battle_retire_referenced_status(id)?;
        self.battle.characters.retain(|c| c.actor != id);
        self.battle.parameters.remove(&id);
        self.battle.plugins.remove(&id);
        self.battle.presentation.colour_controllers.remove(&id);
        if !keep_field {
            self.remove_actor_with_scripts(assets, interpreter, id)?;
        }
        Ok(())
    }

    /// The grab controller's destructor for a deleted holder: no grab end,
    /// only the release of its Hermite controller (back to the pool, or
    /// deleted when not pooled). The holder's posture, collision and special
    /// effects are left as they are.
    pub(crate) fn battle_release_deleted_grab(&mut self, id: ActorId) -> io::Result<()> {
        let Some(connection) = self
            .battle
            .plugins
            .get_mut(&id)
            .and_then(|plugin| plugin.grab_connection.take())
        else {
            return Ok(());
        };
        if let Some(controller) = connection.controller {
            self.battle.progression.hermite.release(controller)?;
        }
        Ok(())
    }

    pub(crate) fn battle_character_lifecycle_effect(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut Interpreter>,
        effect: &BattleEffect,
    ) -> io::Result<Option<BattleReply>> {
        use BattleEffect as E;
        let reply = match *effect {
            E::MakeCharacter(order) => BattleReply::Boolean(
                self.battle_make_character(assets, interpreter, order, None)?
                    .is_some(),
            ),
            E::SetCharacterAttached { character, value } => {
                if let Some(id) = self.battle.identity(character) {
                    self.battle
                        .plugins
                        .get_mut(&id)
                        .ok_or_else(|| absent("attached actor plugin absent"))?
                        .attached = value;
                }
                BattleReply::Done
            }
            E::ActivatePlugin {
                character,
                number,
                mode,
            } => {
                let Some(id) = self.battle.identity(character) else {
                    return Ok(Some(BattleReply::Boolean(false)));
                };
                let accepted = self.battle_activate_plugin(
                    assets,
                    interpreter.as_deref_mut(),
                    id,
                    number,
                    mode,
                )? >= 0;
                if !accepted {
                    self.battle_delete_character(assets, interpreter, id, false)?;
                }
                BattleReply::Boolean(accepted)
            }
            E::SetLeader(character) => {
                if let Some(id) = self.battle.identity(character) {
                    self.battle_change_leader_with_scripts(
                        assets,
                        interpreter.as_deref_mut(),
                        id,
                        true,
                    )?;
                }
                BattleReply::Done
            }
            E::ReadAnimationType(character) => BattleReply::Integer(
                self.battle
                    .identity(character)
                    .and_then(|id| self.battle.plugins.get(&id))
                    .map_or(0, |plugin| i32::from(plugin.loader_animation_type)),
            ),
            E::AttachCharacter(character) => {
                if let Some(id) = self.battle.identity(character) {
                    self.battle_attach_character(assets, interpreter, id)?;
                }
                BattleReply::Done
            }
            E::AttachCharacterSecond { character, ambush } => {
                if let Some(id) = self.battle.identity(character) {
                    self.battle_attach_character_second(assets, interpreter, id, ambush)?;
                }
                BattleReply::Done
            }
            E::AttachAttackParameters(character) => {
                if let Some(id) = self.battle.identity(character) {
                    self.battle_attach_attack_parameters_with_flags(
                        id,
                        interpreter.as_deref().map(|interpreter| &interpreter.flags),
                    )?;
                }
                BattleReply::Done
            }
            E::StopRotate(character) => {
                if let Some(id) = self.battle.identity(character) {
                    self.battle_stop_rotation(id)?;
                }
                BattleReply::Done
            }
            E::DisablePluginActivation(character) => {
                if let Some(id) = self.battle.identity(character) {
                    self.battle
                        .plugins
                        .get_mut(&id)
                        .ok_or_else(|| absent("battle plugin actor absent"))?
                        .activation_locked = true;
                }
                BattleReply::Done
            }
            E::LoadBattleSubMotion(character) => {
                if let Some(id) = self.battle.identity(character) {
                    let actor = self
                        .actors
                        .get(id)
                        .ok_or_else(|| absent("battle submotion field actor absent"))?;
                    let selector = actor.animation_sets[0].unwrap_or(0) as u16;
                    if selector >> 10 == 3 {
                        let list = selector & 0x3ff;
                        if assets
                            .character_file_span(actor.number as u16, 4, list)?
                            .is_some()
                        {
                            self.load_shared_actor_animation_with_scripts(
                                assets,
                                interpreter,
                                id,
                                3,
                                list | 0x1000,
                            )?;
                        }
                    }
                }
                BattleReply::Done
            }
            E::AddVolty { character, amount } => {
                if let Some(id) = self.battle.identity(character) {
                    self.battle_add_volty(id, amount)?;
                    self.battle_publish_effect_parameters();
                }
                BattleReply::Done
            }
            E::InvestigatorFlag { character, bit } => {
                if let Some(id) = self.battle.identity(character)
                    && let Some(investigator) = self
                        .battle
                        .character_mut(id)
                        .ok_or_else(|| absent("battle character absent"))?
                        .investigator
                        .as_mut()
                {
                    // `bit` is a bit index: a Volty Break start sets byte-0
                    // mask 0x08 on the user and 0x20 on its target. The hero
                    // action check's cases 1/7 test exactly those masks.
                    investigator.finish.flags |= 1 << bit;
                }
                BattleReply::Done
            }
            E::DetachCharacterData { character, flags } => {
                if let Some(id) = self.battle.identity(character) {
                    let model = flags & 1 != 0;
                    self.detach_animation_data_with_scripts(
                        assets,
                        interpreter.as_deref_mut(),
                        id,
                        (flags >> 2) & 255,
                        model,
                    )?;
                    if model {
                        self.detach_shared_actor_model_resource(id);
                        self.detach_actor_model_with_scripts(
                            assets,
                            interpreter.as_deref_mut(),
                            id,
                        )?;
                    }
                }
                BattleReply::Done
            }
            E::ClearParticles(character) => {
                if let Some(id) = self.battle.identity(character)
                    && self.actors.get(id).is_some_and(|actor| actor.data_attached)
                {
                    for owner in self
                        .actor_particle_owners
                        .iter()
                        .filter(|owner| owner.actor == id)
                    {
                        self.particles.clear_live_particles(&owner.emitters)?;
                    }
                }
                BattleReply::Done
            }
            E::SetStandPosition { character, number } => {
                if let Some(id) = self.battle.identity(character) {
                    self.battle_set_stand_position(assets, id, number)?;
                }
                BattleReply::Done
            }
            E::Pose { character, pose } => {
                if let Some(id) = self.battle.identity(character) {
                    let live = interpreter.as_deref_mut().ok_or_else(|| {
                        io::Error::new(io::ErrorKind::Unsupported, "battle pose needs shared RNG")
                    })?;
                    let result = self.dispatch_battle_action_with_scripts(
                        assets,
                        id,
                        live,
                        |character, catalog, _| {
                            // The battle end passes force = 1.
                            character.action.do_pose(
                                pose,
                                true,
                                character.action_parameters(),
                                catalog,
                            )
                        },
                    );
                    if let Err(error) = result {
                        if error.kind() != io::ErrorKind::WouldBlock {
                            return Err(error);
                        }
                        self.dispatch_battle_action_with_scripts(
                            assets,
                            id,
                            live,
                            |character, catalog, _| {
                                character.action.do_idle(
                                    true,
                                    character.action_parameters(),
                                    catalog,
                                )
                            },
                        )?;
                        if let Some(actor) = self.actors.get_mut(id) {
                            super::fall_control::clear_actor_fall(actor);
                        }
                    }
                }
                BattleReply::Done
            }
            E::DeleteCharacter(character) => {
                if let Some(id) = self.battle.identity(character) {
                    self.battle_delete_character(assets, interpreter, id, false)?;
                }
                BattleReply::Done
            }
            _ => return Ok(None),
        };
        Ok(Some(reply))
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/battle_actors.rs"]
mod tests;

#[cfg(test)]
#[path = "../../tests/unit/world/battle_grab_connection.rs"]
mod grab_connection_tests;
