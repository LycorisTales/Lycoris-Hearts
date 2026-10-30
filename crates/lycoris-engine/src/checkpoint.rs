//! `SessionCheckpoint`: complete restorable simulation state.
//!
//! Plan section 3, deterministic seeking:
//!
//! * capture every 120 ticks, under a **separate 256 MiB** budget;
//! * store script slots, world state, RNG, actor/dynamics/particle state,
//!   camera, messages and logical audio decoder/sequence positions;
//! * exclude GPU handles and physical audio-device queues;
//! * retain the initial state so evicted checkpoints affect seek *time*, not
//!   correctness.
//!
//! `runtime-modules-audit.md` finding 18 records that nothing in the legacy
//! family supplies this: its "seeking" replays from the current position and
//! costs time linear in the target tick. The 120-tick interval and the 256 MiB
//! budget have no legacy ancestor, so they are configuration
//! ([`CheckpointLimits`]) rather than constants at the call sites.
//!
//! # What is deliberately absent
//!
//! GPU objects and physical device queues are absent. Dynamic particle state
//! is copied; immutable map particle assets are shared and conservatively
//! charged to each checkpoint retaining them.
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

pub const CHECKPOINT_INTERVAL: u64 = 120;
/// Plan section 3, "subject to a separate 256 MiB checkpoint budget".
pub const CHECKPOINT_BUDGET_BYTES: usize = 256 * 1024 * 1024;

/// The interval and the budget, as configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckpointLimits {
    pub interval: u64,
    pub bytes: usize,
}

impl Default for CheckpointLimits {
    fn default() -> Self {
        Self {
            interval: CHECKPOINT_INTERVAL,
            bytes: CHECKPOINT_BUDGET_BYTES,
        }
    }
}

/// The world half of a checkpoint.
#[derive(Debug, Clone)]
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
    /// Source geometry is immutable, but its admitted presence decides whether
    /// a newly opened window can create a cursor in this Run.
    pub(crate) camp_cursor_layout: Option<Arc<crate::world::camp_cursor_layout::CampCursorLayout>>,
    pub(crate) camp_item_sort_keys: Option<Arc<[u16]>>,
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
    /// CRadiPad::ReadPad's stored stick words (USA 2BE1F0..2BE220); the next
    /// ReadPad's sign-flip zeroing (2BDEE0) reads them.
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
    /// Concrete ColorFade slots. Dissolve is retained below and BattleIn
    /// (including capture generation and exclusive flags) in `battle`.
    pub fade: [Option<ColorFade>; 3],
    pub dissolve: Option<crate::fade::DissolveFade>,
    pub dissolve_frame: Option<crate::fade::DissolveFrame>,
    pub dissolve_generation: u64,
    pub fade_colors: [Option<[u32; 4]>; 3],
    pub script_sprites: crate::script_sprites::State,
    pub global_visual: crate::world::global_visual::GlobalVisualState,
    pub background_query: crate::world::fall_ground::BackgroundQueryState,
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
    /// The connect-dynamics half is **not** here: a rig lives on its actor
    /// (`Actor::dynamics`), so `actors` above already carries every joint's
    /// position, previous position, velocity and friction. The particle world
    /// is per session rather than per actor, so it is captured here, and with
    /// it the two D009 streams - a seek that lands mid-burst reproduces the
    /// same births because it restores the same seed positions.
    pub particles: crate::particles::ParticleWorld,
    /// Which actor each live emitter was created for.
    pub particle_owners: Vec<crate::world::ParticleOwner>,
    pub map_particle_owner: Option<crate::world::MapParticleOwner>,
    pub staged_particle_owners: Vec<(u32, crate::world::MapParticleOwner)>,
    pub map_wind: crate::world::world_wind::MapWindOwner,

    pub actor_particle_owners: Vec<crate::world::ActorParticleOwner>,
    pub particle_observed_map: Option<u32>,
    /// The Dynamics and Particles counters, so a restored world does not
    /// double-count a replayed tick.
    pub subsystems: crate::world::SubsystemStats,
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
            game_speed: world.game_speed,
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
            actor_particle_owners: world.actor_particle_owners.clone(),
            particle_observed_map: world.particle_observed_map,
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
        world.game_speed = self.game_speed;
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
        world.actor_particle_owners = self.actor_particle_owners.clone();
        world.particle_observed_map = self.particle_observed_map;
        world.subsystems = self.subsystems;
        world.reset_run_latches_after_checkpoint_restore();
        Ok(())
    }

    /// Everything this state retains, for the 256 MiB budget.
    ///
    /// `playback-session.md` section 8 open item (d): the figure this replaces
    /// costed an actor at `live() * size_of::<Actor>()`, which sees neither the
    /// 196-slot array a store always holds nor a single one of the animation
    /// stage's buffers — the sampled pose, the applied state and the complement
    /// copy frozen at the last switch are three `Vec`s behind
    /// [`crate::animation_driver::ActorAnimation`], and on `757/2` they are
    /// most of a checkpoint. Every term below is capacity-based and every owned
    /// buffer answers for itself through its own `retained_bytes`, so a new
    /// per-actor `Vec` is counted the day it is added rather than the day
    /// someone notices the budget drifting.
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
#[derive(Debug, Clone)]
pub struct SessionCheckpoint {
    pub tick: u64,
    /// The generation the checkpoint was taken under. Restoring across a
    /// generation boundary is refused: the prepared event behind it changed.
    pub generation: SessionGeneration,
    /// All 48 `SCR_DATA` slots, live and free.
    pub slots: Vec<ScriptSlot>,
    pub flags: EventFlags,
    pub values: [u32; 256],
    /// `gdwRBuf` and `gnRandPos`: the Knuth subtractive generator's whole
    /// state, so a replay draws the identical sequence.
    pub rng: ([u32; TABLE_WORDS], u32),
    pub world: WorldState,
    /// The digest of the snapshot published at this tick, so a seek that lands
    /// exactly on a checkpoint can answer without replaying a Run it would then
    /// have to publish twice.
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
            world: world_state,
            digest: digest.to_owned(),
            bytes,
        }
    }

    /// What this checkpoint costs the 256 MiB budget, measured once at capture:
    /// the script slots and their payloads, the digest and
    /// [`WorldState::retained_bytes`].
    pub fn retained_bytes(&self) -> usize {
        self.bytes
    }

    /// Restore into a live session's interpreter and world.
    pub fn restore(&self, interpreter: &mut Interpreter, world: &mut World) -> io::Result<()> {
        interpreter.restore_slots(self.slots.clone())?;
        interpreter.flags = self.flags.clone();
        interpreter.values.global = self.values;
        interpreter.random = EngineRandom::from_state(self.rng.0, self.rng.1)?;
        interpreter.set_tick(self.tick);
        self.world.restore(world)?;
        world.set_tick(self.tick);
        Ok(())
    }
}

/// Counters a report prints.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CheckpointStats {
    pub captured: u64,
    pub evicted: u64,
    pub refused_over_budget: u64,
    pub peak_bytes: usize,
}

/// The retained checkpoints of one session.
///
/// The initial state is retained unconditionally, so seeking is always
/// *correct* even when every later checkpoint has been evicted — only slower.
#[derive(Debug, Default, Clone)]
pub struct CheckpointStore {
    limits: CheckpointLimits,
    initial: Option<SessionCheckpoint>,
    retained: Vec<SessionCheckpoint>,
    bytes: usize,
    stats: CheckpointStats,
}

impl CheckpointStore {
    pub fn new(limits: CheckpointLimits) -> Self {
        Self {
            limits,
            initial: None,
            retained: Vec::new(),
            bytes: 0,
            stats: CheckpointStats::default(),
        }
    }

    pub fn limits(&self) -> CheckpointLimits {
        self.limits
    }
    pub fn stats(&self) -> CheckpointStats {
        self.stats
    }
    pub fn retained_bytes(&self) -> usize {
        self.bytes
    }
    pub fn len(&self) -> usize {
        self.retained.len() + usize::from(self.initial.is_some())
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn initial(&self) -> Option<&SessionCheckpoint> {
        self.initial.as_ref()
    }

    /// Replace tick zero after the host has applied entry-time settings.
    ///
    /// A session is constructed before the app installs debug/config flags and
    /// the wide-display option. The initial checkpoint remains the one
    /// unconditionally retained state, but its bytes must describe the state
    /// immediately before the first Run rather than the constructor's earlier
    /// draft.
    pub(crate) fn refresh_initial(&mut self, checkpoint: SessionCheckpoint) {
        let bytes = checkpoint.retained_bytes();
        if let Some(previous) = self.initial.replace(checkpoint) {
            self.bytes = self.bytes.saturating_sub(previous.retained_bytes());
        } else {
            self.stats.captured = self.stats.captured.saturating_add(1);
        }
        self.bytes = self.bytes.saturating_add(bytes);
        while self.bytes > self.limits.bytes && !self.retained.is_empty() {
            let evicted = self.retained.remove(0);
            self.bytes = self.bytes.saturating_sub(evicted.retained_bytes());
            self.stats.evicted = self.stats.evicted.saturating_add(1);
        }
        self.stats.peak_bytes = self.stats.peak_bytes.max(self.bytes);
    }
    /// Retained ticks, oldest first, initial state included.
    pub fn ticks(&self) -> Vec<u64> {
        let mut out: Vec<u64> = self
            .initial
            .iter()
            .map(|entry| entry.tick)
            .chain(self.retained.iter().map(|entry| entry.tick))
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Whether a Run at `tick` is a capture point.
    pub fn is_capture_tick(&self, tick: u64) -> bool {
        self.limits.interval != 0 && tick.is_multiple_of(self.limits.interval)
    }

    /// Retain one checkpoint. The first one offered becomes the initial state
    /// and is never evicted.
    pub fn insert(&mut self, checkpoint: SessionCheckpoint) {
        let bytes = checkpoint.retained_bytes();
        if self.initial.is_none() {
            self.bytes = self.bytes.saturating_add(bytes);
            self.stats.captured = self.stats.captured.saturating_add(1);
            self.stats.peak_bytes = self.stats.peak_bytes.max(self.bytes);
            self.initial = Some(checkpoint);
            return;
        }
        if bytes > self.limits.bytes {
            self.stats.refused_over_budget = self.stats.refused_over_budget.saturating_add(1);
            return;
        }
        // Evict the oldest non-initial checkpoint first: the ones nearest the
        // playhead are the ones a seek is most likely to want, and the initial
        // state guarantees correctness whatever is dropped.
        while self.bytes.saturating_add(bytes) > self.limits.bytes && !self.retained.is_empty() {
            let evicted = self.retained.remove(0);
            self.bytes = self.bytes.saturating_sub(evicted.retained_bytes());
            self.stats.evicted = self.stats.evicted.saturating_add(1);
        }
        if self.bytes.saturating_add(bytes) > self.limits.bytes {
            self.stats.refused_over_budget = self.stats.refused_over_budget.saturating_add(1);
            return;
        }
        self.bytes = self.bytes.saturating_add(bytes);
        self.stats.captured = self.stats.captured.saturating_add(1);
        self.stats.peak_bytes = self.stats.peak_bytes.max(self.bytes);
        self.retained.push(checkpoint);
    }

    /// The newest retained checkpoint at or before `tick`.
    ///
    /// An empty answer is impossible once a session has started: the initial
    /// state is always there, which is what makes eviction a cost and not a
    /// correctness question.
    pub fn nearest_at_or_before(&self, tick: u64) -> Option<&SessionCheckpoint> {
        let from_retained = self
            .retained
            .iter()
            .filter(|entry| entry.tick <= tick)
            .max_by_key(|entry| entry.tick);
        match (from_retained, self.initial.as_ref()) {
            (Some(entry), Some(initial)) if entry.tick >= initial.tick => Some(entry),
            (_, Some(initial)) if initial.tick <= tick => Some(initial),
            (entry, _) => entry,
        }
    }

    /// Discard abandoned future states; replay can retain checkpoints out of order.
    pub(crate) fn truncate_after(&mut self, tick: u64) {
        let mut released = 0usize;
        let mut dropped = 0u64;
        self.retained.retain(|entry| {
            if entry.tick <= tick {
                true
            } else {
                released = released.saturating_add(entry.retained_bytes());
                dropped = dropped.saturating_add(1);
                false
            }
        });
        self.bytes = self.bytes.saturating_sub(released);
        self.stats.evicted = self.stats.evicted.saturating_add(dropped);
    }

    /// Drop everything but the initial state, e.g. when a generation retires.
    pub fn retire(&mut self) {
        let dropped = self.retained.len() as u64;
        for entry in self.retained.drain(..) {
            self.bytes = self.bytes.saturating_sub(entry.retained_bytes());
        }
        self.stats.evicted = self.stats.evicted.saturating_add(dropped);
    }
}

#[cfg(test)]
#[path = "../tests/unit/checkpoint/cursor_geometry_tests.rs"]
mod cursor_geometry_checkpoint_tests;
