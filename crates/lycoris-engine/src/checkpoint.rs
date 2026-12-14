//! `SessionCheckpoint`: complete restorable simulation state.
//!
//! A checkpoint holds script slots, world state, RNG, actor/dynamics/particle state, camera,
//! messages and logical audio decoder/sequence positions. A session snapshot (`.lycostate`) is a
//! checkpoint at the saved tick plus the few session fields outside it (`crate::session`). The
//! engine keeps no history of checkpoints: a host that rewinds keeps its own snapshots and the
//! inputs recorded between them.
//!
//! # What is deliberately absent
//!
//! GPU objects and physical device queues are absent. Dynamic particle state is copied; immutable
//! map particle assets are shared.
use crate::{
    actors::ActorStore,
    background::{BackgroundSlot, BackgroundSlots},
    fade::ColorFade,
    flags::EventFlags,
    interpreter::{Interpreter, ScriptSlot},
    rng::{EngineRandom, TABLE_WORDS},
    world::{
        AudioState, CameraState, CharaPutRecord, MapResource, MapTransition, MessageState,
        PendingScriptStart, World, camera::SessionCamera, talk::TalkState,
    },
};
use lycoris_core::SessionGeneration;
use std::{io, sync::Arc};

/// The world half of a checkpoint.
#[serde_with::serde_as]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WorldState {
    /// Reporting rows referenced by per-record loading progress.
    pub loading: crate::world::loading::LoadingWaits,
    pub storage_queue_idle: Option<bool>,
    pub model_reads_idle: Option<bool>,
    pub actors: ActorStore,
    /// The field-event enter list, per-slot verdicts and in-flight fades.
    pub event_leave: crate::event_leave::EventLeaveManager,

    pub session_seed: Option<crate::game_state::ReadySessionSeed>,
    /// The four background slots as `(map, status, flags, resource)`.
    pub map_slots: [(u16, u16, u8, Option<MapResource>); 4],
    pub secondary_map_animation_halts: [u8; 3],
    pub ready_maps: Vec<MapResource>,
    pub next_map_load_serial: u64,
    pub displayed_map: Option<u32>,
    pub transition: Option<MapTransition>,
    pub field_transition: Option<crate::world::field_transition_runtime::FieldTransition>,
    pub field_transition_flags: Vec<(u32, bool)>,
    pub field_party_weapon_preloads:
        [crate::world::field_transition_runtime::PartyWeaponPreload; 5],

    pub background_visibility: crate::background::BackgroundVisibility,

    pub landscape_visibility: crate::background::LandscapeVisibility,
    #[serde(default)]
    pub object_visibility: crate::background::ObjectVisibility,
    #[serde(default)]
    pub lod_members: std::collections::BTreeMap<u32, crate::lod::LodMembers>,
    pub landscape_runtimes: std::collections::BTreeMap<u64, crate::world::field_landscape::Runtime>,
    pub background_globals:
        std::collections::BTreeMap<u64, crate::world::background_global::BackgroundGlobalOwner>,

    pub background_auto_rate: crate::auto_rate::CharaAutoRate,

    pub environment_colour: Option<u32>,
    pub background_environment: crate::world::background_environment::BackgroundEnvironment,

    pub world_clock: crate::world::clock::WorldClock,

    pub packing_files: crate::world::packing_files::PackingFiles,
    pub character_files: crate::character_files::CharacterFiles,
    pub model_resources: crate::model_resources::ModelResources,
    pub tails: crate::world::tail_effects::TailRuntime,
    pub object_registration: crate::world::object_registration::ObjectRegistration,
    pub equipment_lists: crate::equipment_list::EquipmentSlots<crate::actors::ActorId>,
    pub(crate) equipment_fades: crate::world::equipment_fade::EquipmentFadeState,
    pub(crate) action_bindings: std::collections::BTreeMap<
        crate::actors::ActorId,
        crate::world::action_files::ActionBinding,
    >,
    pub talk_resources: crate::world::talk_resources::TalkResources,
    pub script_pause: crate::world::script_pause::ScriptPauseFloat,
    pub in_game_pause: crate::world::pause::PauseState,
    #[cfg(feature = "step2-debug")]
    pub debug_runtime: crate::debug_actions::DebugRuntimeState,
    #[cfg(feature = "step2-debug")]
    pub debug_menu: crate::debug_menu::DebugMenuState,
    #[cfg(feature = "step2-debug")]
    pub debug_editors: crate::debug_editors::DebugEditorState,
    pub application: crate::world::application::ApplicationTasks,
    pub game_mode: crate::world::game_mode::GameMode,
    /// Source geometry is immutable, but whether it is loaded decides whether
    /// a newly opened window can create a cursor in this Run.
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub(crate) camp_cursor_layout: Option<Arc<crate::world::camp_cursor_layout::CampCursorLayout>>,
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub(crate) camp_item_sort_keys: Option<Arc<[u16]>>,
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub(crate) card_cursor_layout: Option<Arc<crate::world::card_cursor_layout::CardCursorLayout>>,
    pub playtime: Option<crate::playtime::PlayTime>,
    pub system_parameters: crate::world::system_parameters::SystemParameterState,

    pub map_animation: crate::world::map_animation::MapAnimationClock,
    pub background_pose: crate::world::BackgroundPoseState,
    pub background_vibration: crate::world::background_vibration::BackgroundVibration,
    pub map_object_display: crate::world::map_display::State,
    pub map_object_animation: crate::world::map_object_animation::State,

    pub map_animation_halt_saved: Option<u8>,

    pub time_transition: Option<crate::world::clock::TimeTransition>,

    pub entry_stand: Option<crate::trigger_entry::EntryStand>,

    pub entry_context: crate::trigger_entry::EntryContext,
    pub camera: CameraState,

    pub camera_system: SessionCamera,

    pub camera_display_instant: [u64; 4],
    pub messages: MessageState,
    pub special_effects: Option<crate::world::special_effects::SpecialEffectCollection>,

    pub debug_text: crate::debug_text::DebugTextState,
    /// Pad policy progress and the last decision mask. Held/edge and the
    /// current `run_input` are rebuilt at the next Run boundary.
    pub pad: crate::world::pad::PadState,
    /// The pad's stored stick words; the next read's sign-flip zeroing reads
    /// them.
    pub warp_axis: [i16; 2],
    pub right_stick_axis: [i16; 2],

    pub talk: TalkState,

    pub faces: crate::face::FaceWorld,
    /// Logical audio positions only. Device queues are excluded by
    /// construction: this session never owns one.
    pub audio: AudioState,
    pub vibration: crate::vibration::VibrationRuntime,
    pub vibration_sources: crate::world::vibration::VibrationSources,
    pub bgm_work: Option<crate::bgm_service::BgmFrozenCut>,
    /// Requests created before the first Run, such as inherited field BGM.
    /// Periodic post-Publication checkpoints naturally capture this empty.
    pub audio_requests: Vec<crate::world::audio::AudioRequestRecord>,
    pub audio_camp_settings_opening_order: Option<usize>,

    pub movie: crate::movie::MovieManager,
    /// Concrete ColorFade slots. Dissolve is kept below and BattleIn
    /// (including capture generation and exclusive flags) in `battle`.
    pub fade: [Option<ColorFade>; 3],
    pub dissolve: Option<crate::fade::DissolveFade>,
    pub dissolve_frame: Option<crate::fade::DissolveFrame>,
    pub dissolve_generation: u64,
    pub fade_colors: [Option<[u32; 4]>; 3],
    pub script_sprites: crate::script_sprites::State,
    pub global_visual: crate::world::global_visual::GlobalVisualState,
    pub background_query: crate::world::fall_ground::BackgroundQueryState,
    #[serde(default)]
    pub hero_door_hit: crate::world::hero_door_hit::HeroDoorHit,
    pub game_speed: f32,
    pub event_file: Option<i32>,
    pub event_file_ready_tick: u64,
    pub script_files: crate::world::script_files::ScriptFiles,
    pub chara_put: Vec<CharaPutRecord>,
    pub chara_put_manager: crate::world::chara_put_groups::FieldManager,
    pub slot_defaults: (u16, u16),

    pub pending_script_starts: Vec<PendingScriptStart>,
    pub persons: crate::person::PersonManager,
    pub talk_action_running: bool,
    pub hero_speed_smoke_timer: f32,
    pub clock_environment: crate::world::clock::TimeTransitionEnvironment,
    pub script_environment: crate::world::script_environment::ScriptEnvironment,
    pub battle_transition: crate::world::battle_transition::BattleTransition,
    pub battle: crate::world::battle_runtime::BattleWorld,
    pub experience: crate::experience::State,

    pub pending_rail_arm: bool,
    /// Every emitter, engine and pool, and both generators' positions.
    ///
    /// The connect-dynamics half is not here: a rig lives on its actor
    /// (`Actor::dynamics`), so `actors` above already carries every joint's
    /// position, previous position, velocity and friction. The particle world
    /// is per session rather than per actor, so it is captured here, and with
    /// it the two random generator streams - a restore that lands mid-burst reproduces the
    /// same births because it restores the same seed positions.
    pub particles: crate::particles::ParticleWorld,
    /// Which actor each live emitter was created for.
    pub particle_owners: Vec<crate::world::ParticleOwner>,
    pub map_particle_owner: Option<crate::world::MapParticleOwner>,
    pub staged_particle_owners: Vec<(u32, crate::world::MapParticleOwner)>,
    pub map_wind: crate::world::world_wind::MapWindOwner,
    #[serde(default)]
    pub dynamics_world: crate::world::dynamics_world::DynamicsWorldOwner,

    pub actor_particle_owners: Vec<crate::world::ActorParticleOwner>,
    pub particle_observed_map: Option<u32>,
    #[serde(default)]
    pub particle_observed_tree: Option<(u64, u64)>,
    /// The Dynamics and Particles counters, so a restored world does not
    /// double-count a replayed tick.
    pub subsystems: crate::world::SubsystemStats,
    #[serde(default)]
    pub latched_sync: Option<f32>,
    #[serde(default)]
    pub event_skip: bool,
    #[serde(default)]
    pub event_skip_backoff: u32,
    #[serde(default)]
    pub event_skip_music: Vec<crate::world::audio::AudioRequestKind>,
    #[serde(default)]
    pub event_skip_one_shot: std::collections::BTreeMap<u32, bool>,
    #[serde(default)]
    pub event_skip_selected_once: std::collections::BTreeMap<i32, u32>,
}

impl WorldState {
    /// Copy the restorable half of a world.
    pub fn capture(world: &World) -> Self {
        let slots = world.map.slots.slots();
        Self {
            loading: world.loading.clone(),
            storage_queue_idle: world.storage_queue_idle,
            model_reads_idle: world.model_reads_idle,
            actors: world.actors.clone(),
            event_leave: world.event_leave.clone(),
            session_seed: world.session_seed.clone(),
            map_slots: std::array::from_fn(|index| {
                slots.get(index).map_or((0, 0, 0, None), |slot| {
                    (slot.map, slot.status, slot.flags, slot.resource)
                })
            }),
            ready_maps: world.map.ready_maps.clone(),
            secondary_map_animation_halts: world.map.secondary_animation_halts,
            next_map_load_serial: world.map.next_load_serial,
            displayed_map: world.map.displayed,
            transition: world.map.transition,
            field_transition: world.field_transition,
            field_transition_flags: world.field_transition_flags.clone(),
            field_party_weapon_preloads: world.field_party_weapon_preloads,
            background_visibility: world.map.visibility.clone(),
            landscape_visibility: world.map.landscape_visibility.clone(),
            object_visibility: world.map.object_visibility.clone(),
            lod_members: world.map.lod_members.clone(),
            landscape_runtimes: world.map.landscape_runtimes.clone(),
            background_globals: world.map.background_globals.clone(),
            background_auto_rate: world.map.auto_rate.clone(),
            environment_colour: world.map.environment_colour,
            background_environment: world.map.environment.clone(),
            world_clock: world.map.world_clock,
            packing_files: world.packing_files.clone(),
            character_files: world.character_files.clone(),
            model_resources: world.model_resources.clone(),
            tails: world.tails.clone(),
            object_registration: world.object_registration.clone(),
            equipment_lists: world.equipment_lists.clone(),
            equipment_fades: world.equipment_fades.clone(),
            action_bindings: world.action_bindings.clone(),
            talk_resources: world.talk_resources.clone(),
            script_pause: world.script_pause,
            in_game_pause: world.in_game_pause,
            #[cfg(feature = "step2-debug")]
            debug_runtime: world.debug_runtime.clone(),
            #[cfg(feature = "step2-debug")]
            debug_menu: world.debug_menu.clone(),
            #[cfg(feature = "step2-debug")]
            debug_editors: world.debug_editors.clone(),
            application: world.application.clone(),
            game_mode: world.game_mode.clone(),
            camp_cursor_layout: world.camp_cursor_layout.clone(),
            camp_item_sort_keys: world.camp_item_sort_keys.clone(),
            card_cursor_layout: world.card_cursor_layout.clone(),
            playtime: world.playtime,
            system_parameters: world.system_parameters,
            map_animation: world.map.animation,
            background_pose: world.map.background_pose.clone(),
            background_vibration: world.map.background_vibration,
            map_object_display: world.map.object_display.clone(),
            map_object_animation: world.map.object_animation.clone(),
            map_animation_halt_saved: world.map.animation_halt_saved,
            time_transition: world.map.time_transition,
            entry_stand: world.entry_stand,
            entry_context: world.entry_context,
            camera: world.camera,
            camera_system: world.camera_system.clone(),
            camera_display_instant: world.camera_display_instant,
            messages: world.messages.clone(),
            special_effects: world.special_effects.clone(),
            debug_text: world.debug_text.clone(),
            pad: world.pad,
            warp_axis: world.warp_axis,
            right_stick_axis: world.right_stick_axis,
            talk: world.talk.clone(),
            faces: world.faces.clone(),
            audio: world.audio.clone(),
            vibration: world.vibration.clone(),
            vibration_sources: world.vibration_sources.clone(),
            bgm_work: world.bgm_work.clone(),
            audio_requests: world.audio_requests.clone(),
            audio_camp_settings_opening_order: world.audio_camp_settings_opening_order,
            movie: world.movie.clone(),
            fade: std::array::from_fn(|index| world.fade.get(index).cloned()),
            dissolve: world.dissolve.clone(),
            dissolve_frame: world.dissolve_frame,
            dissolve_generation: world.dissolve_generation,
            fade_colors: world.fade_colors,
            script_sprites: world.script_sprites.clone(),
            global_visual: world.global_visual.clone(),
            background_query: world.background_query.clone(),
            hero_door_hit: world.hero_door_hit.clone(),
            game_speed: world.game_speed,
            latched_sync: world.latched_sync,
            event_skip: world.event_skip,
            event_skip_backoff: world.event_skip_backoff,
            event_skip_music: world.event_skip_music.clone(),
            event_skip_one_shot: world.event_skip_one_shot.clone(),
            event_skip_selected_once: world.event_skip_selected_once.clone(),
            event_file: world.event_file,
            event_file_ready_tick: world.event_file_ready_tick,
            script_files: world.script_files,
            chara_put: world.chara_put.clone(),
            chara_put_manager: world.chara_put_manager.clone(),
            slot_defaults: world.slot_defaults,
            pending_script_starts: world.pending_script_starts.clone(),
            persons: world.persons.clone(),
            talk_action_running: world.talk_action_running,
            hero_speed_smoke_timer: world.hero_speed_smoke_timer,
            clock_environment: world.clock_environment.clone(),
            script_environment: world.script_environment.clone(),
            battle_transition: world.battle_transition.clone(),
            battle: world.battle.clone(),
            experience: world.experience.clone(),
            pending_rail_arm: world.pending_rail_arm,
            particles: world.particles.clone(),
            particle_owners: world.particle_owners.clone(),
            map_particle_owner: world.map_particle_owner.clone(),
            staged_particle_owners: world.staged_particle_owners.clone(),
            map_wind: world.map_wind.clone(),
            dynamics_world: world.dynamics_world.clone(),
            actor_particle_owners: world.actor_particle_owners.clone(),
            particle_observed_map: world.particle_observed_map,
            particle_observed_tree: world.particle_observed_tree,
            subsystems: world.subsystems,
        }
    }

    /// Put it back. Diagnostics, session events and counters are **not**
    /// restored: they are the record of what a run did, not simulation state,
    /// and a silent replay must not re-emit them.
    pub fn restore(&self, world: &mut World) -> io::Result<()> {
        world.loading = self.loading.clone();
        world.storage_queue_idle = self.storage_queue_idle;
        world.model_reads_idle = self.model_reads_idle;
        world.actors = self.actors.clone();
        world.object_registration = self.object_registration.clone();
        world.event_leave = self.event_leave.clone();
        world.session_seed = self.session_seed.clone();
        if let Some(seed) = &world.session_seed {
            world.policy.current_character = seed.state.config.current_character();
        }
        world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|index| {
            let (map, status, flags, resource) = self
                .map_slots
                .get(index)
                .copied()
                .unwrap_or((0, 0, 0, None));
            BackgroundSlot {
                map,
                status,
                flags,
                resource,
            }
        }));
        world.map.ready_maps = self.ready_maps.clone();
        world.map.secondary_animation_halts = self.secondary_map_animation_halts;
        world.map.next_load_serial = self.next_map_load_serial;
        world.map.displayed = self.displayed_map;
        world.map.transition = self.transition;
        world.field_transition = self.field_transition;
        world.field_transition_flags = self.field_transition_flags.clone();
        world.field_party_weapon_preloads = self.field_party_weapon_preloads;
        world.map.visibility = self.background_visibility.clone();
        world.map.landscape_visibility = self.landscape_visibility.clone();
        world.map.object_visibility = self.object_visibility.clone();
        world.map.lod_members = self.lod_members.clone();
        world.map.landscape_runtimes = self.landscape_runtimes.clone();
        world.map.background_globals = self.background_globals.clone();
        world.map.auto_rate = self.background_auto_rate.clone();
        world.map.environment_colour = self.environment_colour;
        world.map.environment = self.background_environment.clone();
        world.map.world_clock = self.world_clock;
        world.packing_files = self.packing_files.clone();
        world.character_files = self.character_files.clone();
        world.model_resources = self.model_resources.clone();
        world.tails = self.tails.clone();
        world.equipment_lists = self.equipment_lists.clone();
        world.equipment_fades = self.equipment_fades.clone();
        world.action_bindings = self.action_bindings.clone();
        world.talk_resources = self.talk_resources.clone();
        world.script_pause = self.script_pause;
        world.in_game_pause = self.in_game_pause;
        #[cfg(feature = "step2-debug")]
        {
            world.debug_runtime = self.debug_runtime.clone();
            world.debug_menu = self.debug_menu.clone();
            world.debug_editors = self.debug_editors.clone();
        }
        world.application = self.application.clone();
        world.game_mode = self.game_mode.clone();
        world.camp_cursor_layout = self.camp_cursor_layout.clone();
        world.camp_item_sort_keys = self.camp_item_sort_keys.clone();
        world.card_cursor_layout = self.card_cursor_layout.clone();
        world.playtime = self.playtime;
        world.system_parameters = self.system_parameters;
        world.map.animation = self.map_animation;
        world.map.background_pose = self.background_pose.clone();
        world.map.background_vibration = self.background_vibration;
        world.map.object_display = self.map_object_display.clone();
        world.map.object_animation = self.map_object_animation.clone();
        world.map.animation_halt_saved = self.map_animation_halt_saved;
        world.map.time_transition = self.time_transition;
        world.entry_stand = self.entry_stand;
        world.entry_context = self.entry_context;
        world.camera = self.camera;
        world.camera_system = self.camera_system.clone();
        world.camera_display_instant = self.camera_display_instant;
        world.messages = self.messages.clone();
        world.special_effects = self.special_effects.clone();
        world.debug_text = self.debug_text.clone();
        world.pad = self.pad;
        world.warp_axis = self.warp_axis;
        world.right_stick_axis = self.right_stick_axis;
        world.talk = self.talk.clone();
        world.faces = self.faces.clone();
        world.audio = self.audio.clone();
        world.vibration = self.vibration.clone();
        world.vibration_sources = self.vibration_sources.clone();
        world.bgm_work = self.bgm_work.clone();
        world.audio_requests = self.audio_requests.clone();
        world.audio_camp_settings_opening_order = self.audio_camp_settings_opening_order;
        world.movie = self.movie.clone();
        world.fade = crate::fade::FadeManager::empty();
        for (index, effect) in self.fade.iter().enumerate() {
            if let Some(effect) = effect {
                world.fade.replace(index, effect.clone())?;
            }
        }
        world.dissolve = self.dissolve.clone();
        world.dissolve_frame = self.dissolve_frame;
        world.dissolve_generation = self.dissolve_generation;
        world.fade_colors = self.fade_colors;
        world.script_sprites.clone_from(&self.script_sprites);
        world.global_visual.clone_from(&self.global_visual);
        world.background_query.clone_from(&self.background_query);
        world.hero_door_hit.clone_from(&self.hero_door_hit);
        world.game_speed = self.game_speed;
        world.latched_sync = self.latched_sync;
        world.event_skip = self.event_skip;
        world.event_skip_backoff = self.event_skip_backoff;
        world.event_skip_music = self.event_skip_music.clone();
        world.event_skip_one_shot = self.event_skip_one_shot.clone();
        world.event_skip_selected_once = self.event_skip_selected_once.clone();
        world.event_file = self.event_file;
        world.event_file_ready_tick = self.event_file_ready_tick;
        world.script_files = self.script_files;
        world.chara_put = self.chara_put.clone();
        world.chara_put_manager.clone_from(&self.chara_put_manager);
        world.slot_defaults = self.slot_defaults;
        world.pending_script_starts = self.pending_script_starts.clone();
        world.persons = self.persons.clone();
        world.talk_action_running = self.talk_action_running;
        world.hero_speed_smoke_timer = self.hero_speed_smoke_timer;
        world.clock_environment = self.clock_environment.clone();
        world.script_environment = self.script_environment.clone();
        world.battle_transition = self.battle_transition.clone();
        world.battle = self.battle.clone();
        world.experience = self.experience.clone();
        world.pending_rail_arm = self.pending_rail_arm;
        world.particles = self.particles.clone();
        world.particle_owners = self.particle_owners.clone();
        world.map_particle_owner = self.map_particle_owner.clone();
        world.staged_particle_owners = self.staged_particle_owners.clone();
        world.map_wind = self.map_wind.clone();
        world.dynamics_world = self.dynamics_world.clone();
        world.actor_particle_owners = self.actor_particle_owners.clone();
        world.particle_observed_map = self.particle_observed_map;
        world.particle_observed_tree = self.particle_observed_tree;
        world.subsystems = self.subsystems;
        world.reset_run_latches_after_checkpoint_restore();
        Ok(())
    }

    /// Everything this state retains, for a host that budgets checkpoints.
    ///
    /// Every term below is capacity-based and every owned buffer answers for
    /// itself through its own `retained_bytes`, so a new per-actor `Vec` is
    /// counted the day it is added. The 196-slot actor array and the animation
    /// stage's buffers behind [`crate::animation_driver::ActorAnimation`] are
    /// most of a checkpoint.
    pub fn retained_bytes(&self) -> usize {
        #[cfg(feature = "step2-debug")]
        let debug_bytes = self.debug_runtime.retained_bytes()
            + self.debug_menu.retained_bytes()
            + self.debug_editors.retained_bytes();
        #[cfg(not(feature = "step2-debug"))]
        let debug_bytes = 0;
        std::mem::size_of::<Self>()
            + debug_bytes
            + self.actors.retained_bytes()
            + self.event_leave.retained_bytes()
            + self
                .session_seed
                .as_ref()
                .map_or(0, crate::game_state::ReadySessionSeed::retained_bytes)
            + self.packing_files.retained_bytes()
            + self.character_files.retained_bytes()
            + self.model_resources.retained_bytes()
            + self.tails.retained_bytes()
            + self.object_registration.retained_bytes()
            + self.equipment_lists.retained_bytes()
            + self.equipment_fades.retained_bytes()
            + (self.action_bindings.len()
                * std::mem::size_of::<(
                    crate::actors::ActorId,
                    crate::world::action_files::ActionBinding,
                )>())
            + self.application.retained_bytes()
            + self.game_mode.retained_bytes()
            + self
                .camp_cursor_layout
                .as_ref()
                .map_or(0, |layout| layout.retained_bytes())
            + self
                .camp_item_sort_keys
                .as_ref()
                .map_or(0, |keys| std::mem::size_of_val(&**keys))
            + self
                .card_cursor_layout
                .as_ref()
                .map_or(0, |layout| layout.retained_bytes())
            + self.talk_resources.retained_bytes()
            + self.loading.retained_bytes()
            + self.ready_maps.capacity() * std::mem::size_of::<MapResource>()
            + self.field_transition_flags.capacity() * std::mem::size_of::<(u32, bool)>()
            + self.background_visibility.retained_bytes()
            + self.landscape_visibility.retained_bytes()
            + self.object_visibility.retained_bytes()
            + self
                .lod_members
                .values()
                .map(|members| {
                    members.retained_bytes() + std::mem::size_of::<(u32, crate::lod::LodMembers)>()
                })
                .sum::<usize>()
            + self
                .landscape_runtimes
                .values()
                .map(|runtime| runtime.retained_bytes() + 64)
                .sum::<usize>()
            + self
                .background_globals
                .values()
                .map(|owner| owner.retained_bytes() + 64)
                .sum::<usize>()
            + self.persons.retained_bytes()
            + self.battle_transition.retained_bytes()
            + self.battle.retained_bytes()
            + self.clock_environment.retained_bytes()
            + self.script_environment.retained_bytes()
            + self.background_auto_rate.retained_bytes()
            + self.map_object_display.retained_bytes()
            + self.chara_put.capacity() * std::mem::size_of::<CharaPutRecord>()
            + self.chara_put_manager.retained_bytes()
            + self.experience.retained_bytes()
            + self.pending_script_starts.capacity() * std::mem::size_of::<PendingScriptStart>()
            + self.messages.retained_bytes()
            + self.special_effects.as_ref().map_or(
                0,
                crate::world::special_effects::SpecialEffectCollection::retained_bytes,
            )
            + self.debug_text.retained_bytes()
            + self.talk.retained_bytes()
            + self.faces.retained_bytes()
            + self.audio.spatial.retained_bytes()
            + self
                .vibration
                .retained_bytes()
                .saturating_sub(std::mem::size_of::<crate::vibration::VibrationRuntime>())
            + self.vibration_sources.retained_bytes()
            + self
                .audio
                .native_bgm
                .as_ref()
                .map_or(0, |owner| owner.retained_bytes())
            + self
                .bgm_work
                .as_ref()
                .map_or(0, |work| work.retained_bytes())
            + self.audio_requests.capacity()
                * std::mem::size_of::<crate::world::audio::AudioRequestRecord>()
            + self.movie.retained_bytes()
            + self
                .script_sprites
                .retained_bytes()
                .saturating_sub(std::mem::size_of::<crate::script_sprites::State>())
            + self.particles.retained_bytes()
            + self.map_wind.retained_bytes()
            + self.dynamics_world.retained_bytes()
            + self.particle_owners.capacity() * std::mem::size_of::<crate::world::ParticleOwner>()
            + self
                .map_particle_owner
                .as_ref()
                .map_or(0, crate::world::MapParticleOwner::retained_bytes)
            + self
                .staged_particle_owners
                .iter()
                .map(|(_, owner)| owner.retained_bytes())
                .sum::<usize>()
            + self
                .actor_particle_owners
                .iter()
                .map(crate::world::ActorParticleOwner::retained_bytes)
                .sum::<usize>()
    }
}

/// One complete restorable simulation state.
#[serde_with::serde_as]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SessionCheckpoint {
    pub tick: u64,
    /// The generation the checkpoint was taken under. Restoring across a
    /// generation boundary is refused: the prepared event behind it changed.
    pub generation: SessionGeneration,
    /// All 48 script-data slots, live and free.
    pub slots: Vec<ScriptSlot>,
    pub flags: EventFlags,
    #[serde_as(as = "[_; 256]")]
    pub values: [u32; 256],
    /// The Knuth subtractive generator's whole state (table and position), so
    /// a replay draws the identical sequence.
    #[serde_as(as = "([_; TABLE_WORDS], _)")]
    pub rng: ([u32; TABLE_WORDS], u32),
    #[serde(default)]
    pub vector_random: u32,
    pub world: WorldState,
    /// The digest of the snapshot published at this tick.
    pub digest: String,
    bytes: usize,
}

impl SessionCheckpoint {
    pub fn capture(
        generation: SessionGeneration,
        interpreter: &Interpreter,
        world: &World,
        digest: &str,
    ) -> Self {
        let world_state = WorldState::capture(world);
        let slots = interpreter.slots_snapshot();
        let bytes = std::mem::size_of::<Self>()
            + slots.capacity() * std::mem::size_of::<ScriptSlot>()
            + slots
                .iter()
                .map(|slot| slot.payload.as_ref().map_or(0, |bytes| bytes.len()))
                .sum::<usize>()
            + world_state.retained_bytes()
            + digest.len();
        Self {
            tick: interpreter.tick(),
            generation,
            slots,
            flags: interpreter.flags.clone(),
            values: interpreter.values.global,
            rng: interpreter.random.state(),
            vector_random: interpreter.random.vector_state(),
            world: world_state,
            digest: digest.to_owned(),
            bytes,
        }
    }

    /// What this checkpoint retains, measured once at capture: the script
    /// slots and their payloads, the digest and [`WorldState::retained_bytes`].
    pub fn retained_bytes(&self) -> usize {
        self.bytes
    }

    /// Restore into a live session's interpreter and world.
    pub fn restore(&self, interpreter: &mut Interpreter, world: &mut World) -> io::Result<()> {
        interpreter.restore_slots(self.slots.clone())?;
        interpreter.flags = self.flags.clone();
        interpreter.values.global = self.values;
        let mut random = EngineRandom::from_state(self.rng.0, self.rng.1)?;
        random.restore_vector(self.vector_random)?;
        interpreter.random = random;
        interpreter.set_tick(self.tick);
        self.world.restore(world)?;
        world.set_tick(self.tick);
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/unit/checkpoint/cursor_geometry_tests.rs"]
mod cursor_geometry_checkpoint_tests;
