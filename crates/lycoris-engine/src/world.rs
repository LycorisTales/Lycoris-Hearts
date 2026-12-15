#[cfg(test)]
#[path = "../tests/unit/world/accuracy_reaudit_tests.rs"]
mod accuracy_reaudit_tests;
pub(crate) mod action_files;
mod actor_attribute_setup;
mod actor_interaction;
mod animation_detach;
pub mod application;
pub mod application_reset;
mod application_runtime;
#[cfg(test)]
#[path = "../tests/unit/world/attach_made_matrix_tests.rs"]
mod attach_made_matrix_tests;
pub mod audio;
pub mod auto_focus;
mod auto_rate_colour;
mod auto_rate_scale;
pub mod background_environment;
pub mod background_global;
pub mod background_vibration;
pub mod battle_actors;
mod battle_ai;
mod battle_ailment_visuals;
mod battle_ailments;
#[cfg(test)]
#[path = "../tests/unit/world/battle_chara_getters.rs"]
mod battle_chara_getters;
mod battle_control;
mod battle_conversation;
mod battle_countdown;
pub(crate) mod battle_creation;
pub mod battle_effects;
#[cfg(test)]
#[path = "../tests/unit/world/battle_encounter_parameter_getters.rs"]
mod battle_encounter_parameter_getters;
pub mod battle_field_return;
mod battle_formation;
mod battle_formation_navigation;
pub mod battle_geometry;
mod battle_ground_effects;
mod battle_lifecycle;
#[cfg(test)]
#[path = "../tests/unit/world/battle_magic_parameter_getters.rs"]
mod battle_magic_parameter_getters;
#[cfg(test)]
#[path = "../tests/unit/world/battle_motion_condition_getters.rs"]
mod battle_motion_condition_getters;
mod battle_myopia;
mod battle_owner_state;
mod battle_presentation;
mod battle_results;
#[cfg(test)]
#[path = "../tests/unit/world/battle_retained_digest_tests.rs"]
mod battle_retained_digest_tests;
mod battle_reward_results;
pub mod battle_runtime;
mod battle_script;
#[cfg(test)]
#[path = "../tests/unit/world/battle_status_parameter_getters.rs"]
mod battle_status_parameter_getters;
pub mod battle_tactics;
mod battle_tactics_execution;
pub mod battle_transition;
pub(crate) mod battle_visual_effects;
mod battle_window_frame;
mod bustup_anchor;
#[cfg(test)]
#[path = "../tests/unit/world/bustup_display_tests.rs"]
mod bustup_display_tests;
pub mod camera;
pub mod camp_book;
pub mod camp_camera;
pub mod camp_cursor_layout;
pub mod camp_display;
pub mod camp_equipment;
pub mod camp_item_actions;
pub mod camp_item_use;
pub mod camp_items_parent;
pub mod camp_paf_window;
pub mod camp_personal;
pub mod camp_personal_info;
pub mod camp_presentation;
pub mod camp_status_lists;
pub mod camp_window_status;
pub mod card_cursor_layout;
pub mod chara_put_groups;
mod character_engine_flags;
mod character_halt;
pub(crate) mod clip_out;
pub mod clock;
mod conditions;
#[cfg(feature = "step2-debug")]
mod debug_actions;
#[cfg(feature = "step2-debug")]
mod debug_editors;
#[cfg(feature = "step2-debug")]
mod debug_native_actions;
mod draw_flags;
pub mod dynamics_world;
mod equipment_effects;
pub(crate) mod equipment_fade;
mod equipment_lookup;
mod equipment_run;
mod equipment_runtime;
#[cfg(test)]
#[path = "../tests/unit/world/equipment_runtime_tests.rs"]
mod equipment_runtime_tests;
pub mod fall_control;
pub mod fall_ground;
mod field_control_runtime;
pub mod field_entry;
pub mod field_landscape;
pub mod field_transition_runtime;
mod field_windows;
pub mod fix_object;
pub mod game_mode;
pub mod global_visual;
pub mod ground;
mod ground_effect_audio;
mod ground_type_effects;
mod ground_water_effects;
pub mod hero_door_hit;
pub mod item_parameters;
mod kick_runtime;
mod landscape_enable;
pub mod line_of_sight;
#[cfg(test)]
#[path = "../tests/unit/world/loadcheck_script_tests.rs"]
mod loadcheck_script_tests;
pub mod loading;
mod lod_groups;
pub mod map_animation;
pub mod map_change;
pub mod map_display;
pub mod map_object_animation;
pub mod map_particles;
mod map_sound;
mod model_files;
mod movement_connect;
mod native_bgm;
mod native_save;
mod normal_save;
pub mod object_registration;
pub(crate) mod occlusion;
mod p10_digest;
#[cfg(test)]
#[path = "../tests/unit/world/p10_eye_rng_tests.rs"]
mod p10_eye_rng_tests;
pub mod packing_files;
pub mod pad;
mod particle_culling;
mod particle_frames;
pub mod party;
pub mod pause;
mod person_actors;
mod person_form;
mod person_reaction;
mod person_runtime;
mod precreation_runtime;
mod proper_name;
#[cfg(test)]
#[path = "../tests/unit/world/scale_digest_tests.rs"]
mod scale_digest_tests;
pub mod script_environment;
pub mod script_files;
pub mod script_pause;
pub mod semantics;
mod shop_equipment;
pub mod spatial_audio;
pub mod special_effects;
pub mod stages;
mod stairs_check;
mod stand_routes;
mod status_effects;
pub mod stick_rotate;
pub mod system_parameters;
pub mod tail_effects;
pub mod talk;
pub mod talk_resources;
pub mod triggers;
pub mod vibration;
#[cfg(test)]
#[path = "../tests/unit/world/warp_win_init_tests.rs"]
mod warp_win_init_tests;
pub mod world_wind;

use crate::{
    actors::{ActorId, ActorStore, AttributeFacts, CreateOutcome},
    animation_driver::{
        ActorPose, AnimationDriver, AnimationLimits, AnimationStage, ClipAddress, EzResolution,
        PoseOutcome, PoseRequest, ResolvedClip,
    },
    background::{self, BackgroundLoad, BackgroundSlot, BackgroundSlots, LoadStart},
    camera_runtime::{CameraDiagnostic, PosePair, decode_camera_command},
    commands::{
        DecodedCommand, actor_semantics,
        request::{EngineRequest, RequestOrigin},
        table::{self, CommandFamily},
    },
    complement::ClipFacts,
    condition::BaseResult,
    equipment::EquipmentRequest,
    fade::{ColorFade, FadeManager, FadeRequest},
    head_look::LookAttributes,
    interpreter::{ConditionSlots, ScriptHost},
    message::TalkRmfRequest,
    movement::{CrossSegment, GroundHit, MovementDiagnostic},
    movie::{FeedbackOutcome, MovieFeedback, MovieInput, MovieManager, MoviePublication},
    placement::{self, Vector3},
    wait::TriggerRecord,
};
use camera::{CameraOutcome, SceneCameraName, SessionCamera};
use lycoris_core::{DiagnosticEvent, DiskIndex, EventId, GameBuild, ScriptId, Severity, Tick};
use std::{cell::RefCell, io, sync::Arc};
use talk::TalkState;

// ---------------------------------------------------------------------------
// Policy
// ---------------------------------------------------------------------------

/// One tunable that is **playback policy, not engine behaviour**.
#[serde_with::serde_as]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PolicyKnob {
    #[serde_as(as = "crate::snapshot::StaticStr")]
    pub name: crate::snapshot::StaticName,
    /// Why the knob exists at all: which engine behaviour this session does not
    /// own, or which save-state value it stands in for.
    #[serde_as(as = "crate::snapshot::StaticStr")]
    pub reason: crate::snapshot::StaticName,
    #[serde_as(as = "crate::snapshot::StaticStr")]
    pub default: crate::snapshot::StaticName,
}

/// Playback policy, kept deliberately separate from every engine
/// structure.
///
/// These are policy rather than engine behaviour. A correctness gate pins this
/// struct; changing a field changes what the simulation does, so a report that
/// quotes simulation results must quote the policy that produced them.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PlaybackPolicy {
    /// Strict stops known unsupported work; Preview explicitly permits continuation.
    pub accuracy: crate::accuracy::AccuracyPolicy,

    pub current_character: u16,

    pub unowned_condition_handler_result: bool,

    pub unowned_loading_bits_hold: bool,

    pub loading_wait_runs: u32,
    /// Retain a wait record when its host has no readiness answer. False keeps
    /// the previous reported continuation behavior; true leaves it pending.
    pub unresolved_host_triggers_hold: bool,
    /// Press the pad confirm bit on a page whose `0F 20` dwell is `0xFFFF`.
    pub message_auto_advance: bool,

    pub window_auto_confirm: Option<u32>,

    pub balloon_auto_row: Option<u32>,

    pub debug_pad_auto_press: Option<u32>,

    pub debug_pad_row: Option<u32>,

    pub time_transition_frames: u32,
    /// Engine behaviour that a replay may switch off: `change_map`/
    /// `setting_map` start the map's own mode-3 script 0 and wait for it.
    pub change_map_runs_map_script: bool,

    pub slot_zero_load_enters_settled: bool,
    /// Start an event the map's own trigger launches **on that map**, settled,
    /// with the player standing where the entrance put him.
    ///
    /// With this set, an event named by
    /// `crates/lycoris-session-assets/data/trigger_maps.tsv` enters its
    /// launching map before tick 1 through [`map_change::setting_map`] at the
    /// **field** argument [`map_change::FIELD_ENTRY_SETTING_MAP_ARGUMENT`], and
    /// the row's stand pose, launch-gate flags and (where the chain fixes one)
    /// world clock are applied. Like [`Self::slot_zero_load_enters_settled`]
    /// it is a session-entry stand-in: a body may then load another map.
    pub preload_trigger_map: bool,
    /// Optional user-selected map for a direct map/NPC-triggered event.
    ///
    /// Values outside the maps observed launching/authoring the event, or
    /// values with no matching selected-map context, are rejected. `None`
    /// chooses the first sorted source-valid map, the preview policy
    /// documented by [`crate::trigger_entry::entry_map`].
    pub starting_map_override: Option<u32>,

    pub hero_loaded_at_entry: bool,

    pub default_armour_modeling_type: u8,
    /// Items every character starts equipped with, as if saved.
    pub starting_equipment: Vec<u16>,

    pub widescreen: bool,
    /// Engine-time scale. Always `1.0` in live playback.
    pub frame_scale: f32,
    /// Hold a dialogue page for the length of its voice clip.
    pub voice_timing: bool,

    pub dual_voice_wait: bool,

    pub voice_slot_release_runs: u64,
    /// Runs every file sound (banks -1, -2, -3) is read before it plays.
    pub voice_load_runs: u64,
    /// A headless session owns no loading service. With this set, a background
    /// slot that has started a load reports itself complete on the next Run so
    /// a map wait can release; with it clear the application must call
    /// [`World::complete_map_load`]. Neither is engine behaviour: the game
    /// always has a loader.
    pub map_load_completes_immediately: bool,

    pub face_lip_envelope: bool,

    pub world_clock_start_ticks: Option<i32>,

    pub world_clock_running: bool,

    pub particle_fast_seed: u32,
    /// Keep the authored camera-relative fallback; map SAF writes live frames.
    /// Camera-relative emitter frame writers are not implemented. False
    /// refuses installation with a diagnostic; it never substitutes identity.
    pub particle_authored_map_frames: bool,

    pub map_particle_visibility: bool,
}

impl Default for PlaybackPolicy {
    /// Strict is the normal execution policy. Historical continuation knobs
    /// below apply only to an explicitly selected Preview.
    fn default() -> Self {
        Self {
            accuracy: crate::accuracy::AccuracyPolicy::Strict,
            current_character: 1,
            unowned_condition_handler_result: crate::condition::DEFAULT_UNOWNED_HANDLER_RESULT,
            unowned_loading_bits_hold: false,
            loading_wait_runs: 0,
            unresolved_host_triggers_hold: crate::wait::DEFAULT_UNRESOLVED_HOST_TRIGGERS_HOLD,
            message_auto_advance: false,
            window_auto_confirm: Some(0),
            balloon_auto_row: None,
            debug_pad_auto_press: None,
            debug_pad_row: None,
            time_transition_frames: 0,
            change_map_runs_map_script: true,
            slot_zero_load_enters_settled: true,
            preload_trigger_map: true,
            starting_map_override: None,
            hero_loaded_at_entry: true,
            default_armour_modeling_type: 1,
            starting_equipment: Vec::new(),
            widescreen: false,
            frame_scale: 1.0,
            voice_timing: true,
            dual_voice_wait: false,
            voice_slot_release_runs: 0,
            voice_load_runs: 12,
            map_load_completes_immediately: true,
            face_lip_envelope: true,
            world_clock_start_ticks: None,
            world_clock_running: false,
            particle_fast_seed: 0,
            particle_authored_map_frames: true,
            map_particle_visibility: true,
        }
    }
}

impl PlaybackPolicy {
    /// Every knob, with the reason it is policy. A report prints this next to
    /// its results so a result can never be read as an engine claim.
    pub fn knobs() -> &'static [PolicyKnob] {
        &[
            PolicyKnob {
                name: "accuracy",
                reason: "Strict stops unsupported semantic consumers; Preview explicitly permits historical continuation and is not native acceptance",
                default: "Strict",
            },
            PolicyKnob {
                name: "current_character",
                reason: "the configured current character, which the character-number lookup reads for 0x26AC; saved-world input seeded to Jack (1) by the parameter reset",
                default: "1 (Jack)",
            },
            PolicyKnob {
                name: "unowned_condition_handler_result",
                reason: "zero/nonzero predicate v0 assumed before the invert fold when a condition handler's engine state is unavailable; not a recovered answer",
                default: "false (v0 = 0)",
            },
            PolicyKnob {
                name: "unowned_loading_bits_hold",
                reason: "false clears non-background check loading bits for continuation and true holds them; manager inputs are unavailable, while reserved bits 0x0800..0x4000 are known engine holds explicitly overridden by false; visual readiness proves neither",
                default: "false",
            },
            PolicyKnob {
                name: "loading_wait_runs",
                reason: "Preview fallback for loading questions with no provider. Owned requests use the current completion state.",
                default: "0",
            },
            PolicyKnob {
                name: "unresolved_host_triggers_hold",
                reason: "an unowned trigger handler has no engine readiness answer; false settles its record and true retains it pending",
                default: "false",
            },
            PolicyKnob {
                name: "message_auto_advance",
                reason: "presses the pad confirm bit a player would press, and only on a page that would otherwise never end (a 0F 20 duration word of 0xFFFF, FLT_MAX); every other dwell finishes on its own and a press there takes the dwell's early-out on its first tick",
                default: "false",
            },
            PolicyKnob {
                name: "window_auto_confirm",
                reason: "the message box window's stage 3 waits on the controller forever and no player is part of the engine; Some(n) supplies the confirm bit n Runs after the window's own stage machine reaches that stage, None waits for a real session input",
                default: "Some(0)",
            },
            PolicyKnob {
                name: "balloon_auto_row",
                reason: "the row window_auto_confirm lands on when it answers a choice balloon choice. A run that only presses cross always answers row 0, so every script takes the same branch; Some(n) walks the cursor there first with the same selection cursor move presses a player would make. None is row 0",
                default: "None",
            },
            PolicyKnob {
                name: "debug_pad_auto_press",
                reason: "condition 03 reads the raw controller words and a headless session has no pad, so a flag-8000 debug menu loops on that base forever; Some(n) supplies one press after n consecutive Runs with an empty input queue, None waits for a real session input",
                default: "None",
            },
            PolicyKnob {
                name: "debug_pad_row",
                reason: "which row debug_pad_auto_press walks to before it commits. Event 516/1's \
                         armour menu steps its cursor on any direction (0x00F0 on the edge word) \
                         and commits on circle (0x2000); None commits on row 0, the menu's own \
                         leave-it-alone entry",
                default: "None",
            },
            PolicyKnob {
                name: "time_transition_frames",
                reason: "extra ticks step4 state 5 holds for the two file object load waits (the schedule-selection script and script file 800); the thirteen Step4 arms, both fifteen-frame fades and the set world time + one-day clock law are transcribed and run, so only that untimed wait is policy",
                default: "0",
            },
            PolicyKnob {
                name: "change_map_runs_map_script",
                reason: "engine behaviour a replay may disable; not a support decision",
                default: "true",
            },
            PolicyKnob {
                name: "slot_zero_load_enters_settled",
                reason: "opcode 0x40 into slot 0 takes the map load's early-out and leaves the record alone, so the map was already attached (0x40) and settled (0x1000) when the event reached it; no script command sets up a map on slot 0, so the state the session entered on is reproduced here. The counter restarts at zero: detaching the data zeroed it before the session began",
                default: "true",
            },
            PolicyKnob {
                name: "preload_trigger_map",
                reason: "a retained map/NPC field origin means the source map had already been entered and settled before the event body: the map change's state 7 settled that map and placed the player before the event's first command, with the field flags 0x33, whose bit 0 places the player at the configured stand and whose bit 1 starts the map script that launches the event. No script command reaches that state, so the session entry reproduces it for the events crates/lycoris-session-assets/data/trigger_maps.tsv names. A later map command in the event body does not erase this earlier source state",
                default: "true",
            },
            PolicyKnob {
                name: "starting_map_override",
                reason: "optional user selection for a direct-origin or authored-preview event; values outside the source candidate set or without a selected-map context are rejected",
                default: "none (first sorted source-valid candidate)",
            },
            PolicyKnob {
                name: "hero_loaded_at_entry",
                reason: "no script command creates the current character: hero loading does, at boot and on every map change, and the map change keeps id<1000 variant 0 alive across maps. So every event began with the current character already created, its modelling data loaded from personal record byte 0x77, animation slot 0 holding kind 1 | that selector, the package attached and the character's flag bits 1 and 2 set. The session entry reproduces that state; clearing it restores the cold start",
                default: "true",
            },
            PolicyKnob {
                name: "default_armour_modeling_type",
                reason: "the saved armour modelling type (personal record byte 0x77): save state, not engine behaviour",
                default: "1",
            },
            PolicyKnob {
                name: "starting_equipment",
                reason: "saved equipped-item state this session has no save file for",
                default: "empty",
            },
            PolicyKnob {
                name: "world_clock_start_ticks",
                reason: "the world clock counter as a session enters; nothing writes a power-on value, so the starting counter is an input and unstated means zero",
                default: "none (0 ticks, day frame 0.0)",
            },
            PolicyKnob {
                name: "world_clock_running",
                reason: "the world clock's enable bit (config bit 30); its other six gates are application state this session does not hold",
                default: "false",
            },
            PolicyKnob {
                name: "particle_fast_seed",
                reason: "random seed at the tick this session starts from; nothing on the particle path seeds it, so it is an input (D009)",
                default: "0",
            },
            PolicyKnob {
                name: "particle_authored_map_frames",
                reason: "map SAF updates live attachment matrices (set values); retain the authored fallback for particle emitter run camera-relative frame writers, which remain unowned; false refuses map particle installation",
                default: "true",
            },
            PolicyKnob {
                name: "map_particle_visibility",
                reason: "Apply set visibility and set no render flag to non-together particle engines; paint admission tests engine flags; a hidden or no-render engine's emitters stop (no rate clock, emission or random draws) while its live pool keeps ageing. False explicitly ignores map visibility writes",
                default: "true",
            },
            PolicyKnob {
                name: "widescreen",
                reason: "user config widescreen bit (value 2); both savestates are 4:3",
                default: "false",
            },
            PolicyKnob {
                name: "frame_scale",
                reason: "engine-time scale; always 1.0 in live playback",
                default: "1.0",
            },
            PolicyKnob {
                name: "voice_timing",
                reason: "dialogue page held for its voice clip",
                default: "true",
            },
            PolicyKnob {
                name: "dual_voice_wait",
                reason: "dual-language recording: a second voice lane is armed from a second asset source and a voiced page holds until both clips have ended. The page wait otherwise asks about one voice; off restores that single-lane wait exactly",
                default: "false",
            },
            PolicyKnob {
                name: "voice_slot_release_runs",
                reason: "Runs the playback slot stays allocated after its body; the slot is freed on the IOP's reply that the clip ended",
                default: "0",
            },
            PolicyKnob {
                name: "voice_load_runs",
                reason: "Runs a file sound (a page voice, a character sound, a scripted voice clip) is read from disc before it plays: a page voice holds the talk meanwhile and its lips start when it ends. The console reads each clip; the measured median of a page voice's read is used for all of them",
                default: "12",
            },
            PolicyKnob {
                name: "map_load_completes_immediately",
                reason: "a headless session owns no loading service; the game always has one",
                default: "true",
            },
            PolicyKnob {
                name: "face_lip_envelope",
                reason: "get lip sync(handle, 6.0f) reads a step function out of the voice clip's own LIP/VSC table; true evaluates that table at the checkpointed logical voice position, false leaves the mouth on random speaking's free-running arm only",
                default: "true",
            },
        ]
    }
}

// ---------------------------------------------------------------------------
// Assets
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LookFacts {
    pub attributes: LookAttributes,

    pub eye_enabled: bool,

    pub default_rotation_speed: Option<f32>,

    pub movement_angle_limit: Option<f32>,
    /// `RCAD+0x92..+0x9A`, the signed talk radius/Y/local-offset lanes.
    pub interaction_bounds: Option<crate::actors::InteractionBounds>,

    pub landscape_follow: bool,
    /// `RCAD+0x60`, the live collision attribute.
    pub collision_attribute: u32,

    pub bustup: Option<crate::message::bustup::BustupOffsets>,
}

/// A character package's facts, as the session needs them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PackageFacts {
    pub attributes: AttributeFacts,
    pub present: bool,
}

/// SE bank completion, checked against the source, at the preparation boundary. The
/// immutable bytes have been read and validated; this is not a frame timer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SoundBankAdmission {
    pub content_digest: [u8; 32],
    pub bytes: u64,
    /// (SEQW+0x24 - 4)/4, kept by the EE selector before an SE play can
    /// allocate an administration record.
    pub sequence_count: u32,
}

/// Additional owned parsed-clip storage, separate from raw source bytes and
/// all other provider caches. This does not claim total provider memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ParsedClipCacheStats {
    pub retained_bytes: u64,
    pub clips: u64,
    pub fallbacks: u64,
    pub allocation_refusals: u64,
    pub budget_bytes: u64,
}

/// Map particle packs kept by the source cache. Shared active packs cannot
/// be evicted. World/history/checkpoint byte charges may include the same Arc;
/// these categories are conservative charges, not additive RSS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ParticleCacheStats {
    /// Cached map lookups, including absent-pack results.
    pub maps: u64,
    pub active_bytes: u64,
    pub evictable_bytes: u64,
}

/// Prepared battle algorithm files, keyed by character and authored selector.
pub type PreparedBattleAlgorithms =
    std::collections::BTreeMap<(u16, u16), Arc<lycoris_formats::bcb::BcbFile>>;

/// Everything the session must read from outside a Run.
///
/// Every method returns `Ok(None)` by default: "this provider does not own
/// that". The world turns each such answer into a typed diagnostic and never
/// substitutes a plausible value. A provider that reads a disc must do its
/// reads at preparation time or through the application's loading service; the
/// simulation calls these only for the small, bounded lookups a nested start
/// and a character creation need.
pub trait EventAssets {
    /// Read back a byte buffer a saved state names by its disc location
    /// (`lycoris_core::snapshot::disc`) instead of storing it. `Ok(None)`:
    /// this provider has no disc to read it from.
    fn read_disc(
        &mut self,
        _key: &lycoris_core::snapshot::disc::DiscKey,
    ) -> io::Result<Option<Arc<[u8]>>> {
        Ok(None)
    }
    /// Validate the disc205 face archive outside the simulation Run.
    fn prepare_battle_face_icons(&mut self) -> io::Result<Option<[u8; 32]>> {
        Ok(None)
    }
    fn prepare_sound_bank(
        &mut self,
        _kind: u8,
        _alias: u32,
    ) -> io::Result<Option<SoundBankAdmission>> {
        Ok(None)
    }
    /// Immutable bank preparation outside Run for the accepted Csd/Csm work.
    fn prepare_native_sound_bank(
        &mut self,
        _slot: i32,
        _kind: u8,
        _alias: u32,
    ) -> io::Result<Option<crate::native_sound::NativeSoundBankAdmission>> {
        Ok(None)
    }

    /// Host-side loading of selected combat model chains and their RCAD
    /// facts, before model development/attachment executes in Run.
    fn prepare_battle_character_models(&mut self, _models: &[(u16, u8)]) -> io::Result<()> {
        Ok(())
    }
    /// Pure Kods second-table metadata lookup after character preparation.
    fn prepared_character_file_alias(
        &mut self,
        _character: u16,
        _kind: u8,
        _list: u16,
    ) -> io::Result<Option<u16>> {
        Ok(None)
    }
    /// Complete immutable battle tables, prepared before the next Run. Runtime
    /// stat and attack lookups never perform disc reads or decompression.
    fn prepare_battle_tables(
        &mut self,
    ) -> io::Result<Option<Arc<crate::combat::assets::BattleSourceTables>>> {
        Ok(None)
    }

    /// Prepare every authored algorithm list for the requested character
    /// archives, including selector zero and its possible choice targets.
    fn prepare_battle_algorithms(
        &mut self,
        _characters: &[u16],
    ) -> io::Result<Option<PreparedBattleAlgorithms>> {
        Ok(None)
    }

    /// Pure prepared root-member7 answer; None means provider has no owner.
    fn prepared_map_vibration(
        &mut self,
        _map: u32,
    ) -> io::Result<Option<vibration::PreparedVibMember>> {
        Ok(None)
    }
    /// The vibration file data for command 0x80, from the resident data index
    /// member 8; None means the provider has no data-center owner.
    fn global_vibration_lookup(
        &mut self,
        _number: u16,
    ) -> io::Result<Option<vibration::GlobalVibLookup>> {
        Ok(None)
    }
    fn prepare_global_vibration(
        &mut self,
        _sector: u32,
        _bytes: u32,
    ) -> io::Result<Option<Arc<[u8]>>> {
        Ok(None)
    }
    fn schedule_reads_idle(&self) -> Option<bool> {
        None
    }

    /// Pure member9 metadata, prepared with the actual map archive. Absent
    /// and failed/unprepared are distinct; this callback performs no I/O.
    fn prepared_map_sound_bank(&mut self, _map: u32) -> io::Result<Option<audio::MapSoundBank>> {
        Ok(None)
    }
    /// Actual decoded per-script Kods allocation already supplied with member0.
    fn retained_event_archive(&self, _file: i32, _script: u32) -> Option<Arc<[u8]>> {
        None
    }
    /// Independent BGM work service. Its mutable position lives in the
    /// engine's music service state, never in an opaque provider cache.
    fn bgm_service_port(
        &mut self,
    ) -> io::Result<Option<Arc<dyn crate::bgm_service::BgmServicePort>>> {
        Ok(None)
    }

    /// Immutable preparation outside Run; residence alone is not readiness.
    fn prepare_bgm_source(
        &mut self,
        _music: u32,
    ) -> io::Result<Option<crate::bgm_source::BgmPreparedAdmission>> {
        Ok(None)
    }

    #[cfg(feature = "step2-debug")]
    fn debug_map_exists(&mut self, map: u16) -> io::Result<bool> {
        Ok(self.map_display_pack(u32::from(map))?.is_some())
    }
    #[cfg(feature = "step2-debug")]
    fn debug_editor_source(
        &mut self,
    ) -> io::Result<Option<crate::debug_editors::DebugEditorSource>> {
        Ok(None)
    }
    fn packing_file_size(&mut self, _file: u16) -> io::Result<Option<u64>> {
        Ok(None)
    }
    fn prepare_packing_file(&mut self, _file: u16) -> io::Result<Option<std::sync::Arc<[u8]>>> {
        Ok(None)
    }
    fn set_packing_files(&mut self, _files: &packing_files::PackingFiles) {}
    fn prepare_script_resource_metadata(&mut self) -> io::Result<()> {
        Ok(())
    }
    /// Category-7/8 metadata is prepared before Run; bytes complete at the host boundary.
    fn character_file_source_owned(&self) -> bool {
        false
    }
    fn character_file_span(
        &mut self,
        _character: u16,
        _kind: u8,
        _list: u16,
    ) -> io::Result<Option<crate::character_files::SourceSpan>> {
        Ok(None)
    }
    fn prepare_character_file(
        &mut self,
        _span: crate::character_files::SourceSpan,
    ) -> io::Result<Option<std::sync::Arc<[u8]>>> {
        Ok(None)
    }
    fn fixed_message_source_owned(&self) -> bool {
        false
    }
    fn fixed_message_span(
        &mut self,
        _number: u16,
    ) -> io::Result<Option<talk_resources::SourceSpan>> {
        Ok(None)
    }
    fn prepare_fixed_message_data(
        &mut self,
        _number: u16,
    ) -> io::Result<Option<std::sync::Arc<[u8]>>> {
        Ok(None)
    }
    fn fixed_message_asset_from_bytes(
        &mut self,
        _bytes: &[u8],
        _packet: u16,
    ) -> io::Result<Option<crate::message::MessageAsset>> {
        Ok(None)
    }

    fn camp_technique_costs(
        &mut self,
        _character: u16,
        _style: u8,
        _weapon_class: u8,
    ) -> io::Result<Option<[u8; 12]>> {
        Ok(None)
    }

    /// Names from an already loaded in-memory camp technique archive.
    /// This accessor must not read or size the source while Results is running.
    fn prepared_camp_technique_names(
        &mut self,
        _character: u16,
        _style: u8,
        _weapon_class: u8,
    ) -> io::Result<Option<std::sync::Arc<[u8]>>> {
        Ok(None)
    }

    fn equipment_skill_effects(&mut self) -> io::Result<Option<Vec<[u32; 6]>>> {
        Ok(None)
    }

    fn camp_hero_skill_requirements(&mut self) -> io::Result<Option<[[u16; 11]; 4]>> {
        Ok(None)
    }

    fn camp_technique_selector(
        &mut self,
        _character: u16,
        _style: u8,
        _weapon_class: u8,
    ) -> io::Result<Option<u8>> {
        Ok(None)
    }

    /// OtherData 8 region members for the warp map (disc 206).
    fn warp_region(&mut self, _region: u8) -> io::Result<Option<crate::message::warp::WarpRegion>> {
        Ok(None)
    }

    /// One Camp message file's packets (one address per packet), as the Camp's
    /// message objects read them. `Ok(None)`: the
    /// provider has no such file, which the Camp treats as not loaded.
    fn camp_message_packets(
        &mut self,
        _source: crate::message::text_pool::CampTextSource,
    ) -> io::Result<Option<Arc<crate::message::text_pool::CampPackets>>> {
        Ok(None)
    }

    /// Item names (character parameter data kind 6), for the Camp text pool.
    fn camp_item_name_words(&mut self, _item: u16) -> io::Result<Option<Vec<u16>>> {
        Ok(None)
    }

    /// Encoded roster/item names from the source data for RMF Proper records.
    /// None means the provider has no names to give.
    fn proper_name_words(&mut self, _kind: u8, _id: u16) -> io::Result<Option<Vec<u16>>> {
        Ok(None)
    }
    /// Immutable kind-5 metadata. None leaves the script query unowned.
    fn item_parameter_table(&mut self) -> io::Result<Option<std::sync::Arc<[u8]>>> {
        Ok(None)
    }

    /// Whether the provider's gameplay I/O queue is idle. None means no provider
    /// tracks the queue. Engine requests queued after this answer are checked separately.
    fn storage_queue_idle(&self) -> Option<bool> {
        None
    }

    fn model_reads_idle(&self) -> Option<bool> {
        None
    }

    /// Does the source contain this selected modelling chain? None means the
    /// provider cannot answer; it must not be confused with an absent model.
    fn model_selection_exists(
        &mut self,
        _disk: DiskIndex,
        _selector: u8,
    ) -> io::Result<Option<bool>> {
        Ok(None)
    }

    fn model_read_complete(&mut self, _disk: DiskIndex, _selector: u8) -> io::Result<Option<bool>> {
        Ok(None)
    }

    /// Asynchronous providers can return pending. A missing file is terminal.
    fn script_file_status(&mut self, file: i32) -> io::Result<Option<script_files::Readiness>> {
        Ok(self.script_file_ready(file)?.map(|ready| {
            if ready {
                script_files::Readiness::Ready
            } else {
                script_files::Readiness::Pending
            }
        }))
    }

    /// Actual selected-file readiness; None means no owner. No synthetic load ticks.
    fn script_file_ready(&mut self, _file: i32) -> io::Result<Option<bool>> {
        Ok(None)
    }
    /// Actual decoded process overlay, prepared at the host boundary.
    /// Artifact availability is not task-start or window readiness.
    fn prepare_process_task(
        &mut self,
        _number: u8,
    ) -> io::Result<Option<application::TaskArtifact>> {
        Ok(None)
    }
    /// Exact main-program identity, prepared before Run. It enables the
    /// persistence bootstrap only; no AA/video configuration.
    fn persistence_main_loop_identity(&self) -> Option<[u8; 32]> {
        None
    }
    /// Exact main-program identity for the main loop's startup, which installs
    /// the host AA state and the persistence layer.
    fn host_aa_main_loop_identity(&self) -> Option<[u8; 32]> {
        None
    }
    /// Script primitive assets. Immutable decoded data is kept by checkpoints.
    fn script_texture(
        &mut self,
        index: u8,
        id: i16,
    ) -> io::Result<Option<std::sync::Arc<lycoris_formats::paf::TexturePageImage>>> {
        let _ = (index, id);
        Ok(None)
    }
    fn script_paf(
        &mut self,
        id: i16,
    ) -> io::Result<Option<std::sync::Arc<lycoris_formats::paf::PafArchive>>> {
        let _ = id;
        Ok(None)
    }

    /// Map archives named by event entries started after session startup.
    ///
    /// The source provider discovers these while resolving a dynamic mode-1
    /// script, before that script can issue its map load. Presentation owns a
    /// separate read/cache service, so the session drains the new ids and
    /// publishes them as host preparation hints. They are not simulation
    /// state, and the default keeps fixture providers allocation-free.
    fn take_visual_map_dependencies(&mut self) -> Vec<u32> {
        Vec::new()
    }

    /// Prepare every source-backed resource owned by `map` at the host's map
    /// loading boundary. This is deliberately separate from the bounded asset
    /// lookups below: implementations may open and decode the map archive here,
    /// but [`PlaybackSession`](crate::session::PlaybackSession) calls it only
    /// between Runs, never from a simulation phase.
    ///
    /// `true` means the provider owns the request and the map may be reported
    /// complete. The default keeps lightweight/test providers on the world's
    /// existing readiness policy.
    fn prepare_map_load(&mut self, map: u32) -> io::Result<bool> {
        let _ = map;
        Ok(false)
    }

    /// Host preparation has three distinct answers. Pending owns the request
    /// and must never take the fixture provider's immediate-completion policy.
    /// `wait` rehydrates an already-ready owner or a recorded replay boundary;
    /// it may hold host time, never execute an extra Run.
    /// The displayed map's host data while no slot holds it: deleting the data
    /// emptied its slot, and the picture and the per-map answers keyed on the
    /// displayed map still name it until the next swap. A live session still
    /// holds that data; a restored one prepares it here, before the Run.
    fn require_displayed_map(&mut self, _map: u32) -> io::Result<()> {
        Ok(())
    }

    fn poll_map_preparation(
        &mut self,
        resource: MapResource,
        _wait: bool,
    ) -> io::Result<MapPreparation> {
        Ok(if self.prepare_map_load(resource.map)? {
            MapPreparation::Ready
        } else {
            MapPreparation::Unowned
        })
    }
    /// Declare ownership before the first script can create a load. Otherwise
    /// that same Run's background phase could use a fixture completion policy.
    fn owns_map_readiness(&self) -> bool {
        false
    }
    fn reconcile_map_preparation(
        &mut self,
        _resources: &[MapResource],
        _displayed: Option<u32>,
    ) -> io::Result<()> {
        Ok(())
    }
    fn reset_map_preparation(&mut self) {}
    /// Host-only cold replay/restore wait, consumed by pacing after the Run.
    fn take_map_preparation_hold(&mut self) -> bool {
        false
    }
    fn hint_map_preparation(&mut self, _map: Option<u32>, _tick: u64) -> io::Result<()> {
        Ok(())
    }
    fn map_preparation_admitted(&mut self, _resource: MapResource, _tick: u64) {}

    fn camera_walk_for(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<crate::character_display::CharacterWalk>> {
        let _ = (disk, selector);
        Ok(None)
    }

    fn field_motion_presence(
        &mut self,
        disk: DiskIndex,
        set: u32,
        group: u8,
    ) -> io::Result<Option<u8>> {
        let _ = (disk, set, group);
        Ok(None)
    }

    fn field_action_present(
        &mut self,
        _disk: DiskIndex,
        _set: u32,
        _motion: u8,
    ) -> io::Result<Option<bool>> {
        Ok(None)
    }

    /// Host preparation diagnostics only; never part of a Run, snapshot or
    /// checkpoint. None means this provider does not report this cache.
    fn parsed_clip_cache_stats(&self) -> Option<ParsedClipCacheStats> {
        None
    }

    fn particle_cache_stats(&self) -> Option<ParticleCacheStats> {
        None
    }

    fn party_experience_threshold(&mut self, group: u8, level: u8) -> io::Result<Option<i32>> {
        let _ = (group, level);
        Ok(None)
    }

    /// Other-data block 6: 350 characters, 99 levels, five growth bytes per row.
    fn experience_growth(&mut self, character: u16, level: u8) -> io::Result<Option<[u8; 5]>> {
        let _ = (character, level);
        Ok(None)
    }

    fn party_name_sort(&mut self, character: u16) -> io::Result<Option<u16>> {
        let _ = character;
        Ok(None)
    }

    /// OtherData 1 member 9: one u16 sort key per item number.
    fn camp_item_sort_keys(&mut self) -> io::Result<Option<Arc<[u16]>>> {
        Ok(None)
    }

    fn event_script(&mut self, file: i32, script: u32) -> io::Result<Option<Arc<[u8]>>> {
        let _ = (file, script);
        Ok(None)
    }

    fn map_script(&mut self, map: u32, script: u32) -> io::Result<Option<Arc<[u8]>>> {
        let _ = (map, script);
        Ok(None)
    }

    /// Which map's own trigger launches this event, and the field state that
    /// trigger implies.
    ///
    /// This is a **static reading of the shipped scripts**, not an engine
    /// call: the provider answers from
    /// `crates/lycoris-session-assets/data/trigger_maps.tsv`, generated from
    /// `docs/event_chain` by `scripts/build-trigger-map-table.py`. The rule the
    /// answer feeds is [`crate::trigger_entry`]'s and is general; only the
    /// launching map is per-event. `Ok(None)` is "no row", which is every
    /// event whose own script loads a map.
    fn trigger_map_entry(
        &mut self,
        file: i32,
        script: u32,
    ) -> io::Result<Option<crate::trigger_entry::TriggerMapEntry>> {
        let _ = (file, script);
        Ok(None)
    }

    fn preload_field_weapon(&mut self, entity: u16) -> io::Result<bool> {
        let _ = entity;
        Ok(false)
    }

    fn select_field_landscape(
        &mut self,
        resource: MapResource,
        runtime: Option<&field_landscape::Runtime>,
    ) -> io::Result<()> {
        let _ = (resource, runtime);
        Ok(())
    }

    /// Copy bounded query outputs and halted animation history, without evaluating a new frame.
    fn capture_field_landscape(
        &mut self,
        runtime: &mut field_landscape::Runtime,
    ) -> io::Result<bool> {
        let _ = runtime;
        Ok(false)
    }

    fn update_field_landscape(
        &mut self,
        map: u32,
        frame: Option<f32>,
        day: f32,
        objects: &[map_object_animation::Frame],
        view: background::ObjectVisibilityView<'_>,
    ) -> io::Result<()> {
        let _ = (map, frame, day, objects, view);
        Ok(())
    }

    /// Which of the kind-0 groups 0x5A..0x5D the map's landscape holds, bit i
    /// for 0x5A + i, found as the group lookup finds them. None: no prepared
    /// answer.
    fn landscape_enable_groups(&mut self, map: u32) -> io::Result<Option<u8>> {
        let _ = map;
        Ok(None)
    }

    /// The selectable groups' last writes reach the live query states of the
    /// selected landscape now. Returns whether a state changed; None: no
    /// prepared answer, or `resource` is not the selected owner.
    fn apply_landscape_enable(
        &mut self,
        resource: MapResource,
        frame: Option<f32>,
        day: f32,
        objects: &[map_object_animation::Frame],
        view: background::ObjectVisibilityView<'_>,
    ) -> io::Result<Option<bool>> {
        let _ = (resource, frame, day, objects, view);
        Ok(None)
    }

    /// Snapshot an exact prepared slot0 landscape into a private Fall query
    /// transaction. Unprepared providers must refuse, rather than infer null
    /// terrain from an unanswered lookup.
    fn prepare_native_fall_ground(
        &mut self,
        _binding: fall_ground::GroundBinding,
        _runtime: Option<&field_landscape::Runtime>,
        _frame: &fall_ground::GroundFrame,
    ) -> io::Result<Box<dyn fall_ground::PreparedGroundSource>> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Fall native ground source is unprepared",
        ))
    }

    fn prepared_ground_admission(
        &mut self,
        _binding: fall_ground::GroundBinding,
    ) -> io::Result<fall_ground::GroundAdmission> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "prepared ground not provided",
        ))
    }

    fn prepared_ground_identity(
        &mut self,
        _binding: fall_ground::GroundBinding,
    ) -> io::Result<Option<fall_ground::GroundSourceIdentity>> {
        Ok(None)
    }

    /// The full ground-height query write for Collision's shared background owner.
    /// None is an unowned provider, never a fabricated initialized payload.
    fn native_ground_height(
        &mut self,
        _map: Option<u32>,
        _point: [f32; 3],
    ) -> io::Result<Option<fall_ground::NativeHeight>> {
        Ok(None)
    }

    /// Authored RBAD walked-exit records, in file order.
    fn map_exit_records(
        &mut self,
        map: u32,
    ) -> io::Result<Vec<crate::field_transition::ExitRecord>> {
        let _ = map;
        Ok(Vec::new())
    }

    fn map_stand_position(
        &mut self,
        map: u32,
        index: u32,
    ) -> io::Result<Option<crate::trigger_entry::StandPose>> {
        let _ = (map, index);
        Ok(None)
    }

    fn chara_put_groups(&mut self) -> io::Result<Option<Arc<[u8]>>> {
        Ok(None)
    }
    fn person_schedule_assets(&mut self) -> io::Result<Option<Arc<crate::person::ScheduleAssets>>> {
        Ok(None)
    }
    fn person_act_script(
        &mut self,
        character: u16,
        variant: u16,
        member: u8,
        script: Option<u32>,
    ) -> io::Result<Option<Arc<[u8]>>> {
        let _ = (character, variant, member, script);
        Ok(None)
    }

    /// The same action-data lookup after the caller has recovered the live
    /// character record's action-data id.
    ///
    /// Fixture providers implement [`Self::person_act_script`] and need not
    /// model the live load record: the default preserves that answer. The
    /// source provider overrides this method because the id is the input needed
    /// to address data-center kind 7 exactly.
    fn person_act_script_for_action(
        &mut self,
        character: u16,
        variant: u16,
        _action: u16,
        member: u8,
        script: Option<u32>,
    ) -> io::Result<Option<Arc<[u8]>>> {
        self.person_act_script(character, variant, member, script)
    }

    /// The `RCAD` facts of an entity package, for an actor being created.
    fn package_facts(&mut self, disk: DiskIndex) -> io::Result<Option<PackageFacts>> {
        let _ = disk;
        Ok(None)
    }

    /// The head-look and collision half of the same `CharaAttrData` block.
    ///
    /// Kept beside [`EventAssets::package_facts`] rather than inside it so a
    /// provider written before the head-look landed still compiles and is still
    /// reported by the same diagnostic when it answers nothing.
    fn look_facts(&mut self, disk: DiskIndex) -> io::Result<Option<LookFacts>> {
        let _ = disk;
        Ok(None)
    }

    fn face_facts(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<crate::face::FaceFacts>> {
        let _ = (disk, selector);
        Ok(None)
    }

    /// The clip facts `CharacterAnim::switch` needs. Loading animation packages
    /// is the preparation service's job; an unresolved clip is reported.
    fn clip_facts(&mut self, disk: DiskIndex, index: u32) -> io::Result<Option<ClipFacts>> {
        let _ = (disk, index);
        Ok(None)
    }

    fn fixed_message_asset(
        &mut self,
        data: u16,
        packet: u16,
    ) -> io::Result<Option<crate::message::MessageAsset>> {
        let _ = (data, packet);
        Ok(None)
    }

    fn animation_signal(
        &mut self,
        _address: ClipAddress,
        _name: &[u8],
        _frame: f32,
    ) -> io::Result<Option<f32>> {
        Ok(None)
    }

    /// Odd KODS member paired with the even FAS member.
    fn animation_script(
        &mut self,
        _address: crate::animation_driver::ClipAddress,
    ) -> io::Result<Option<Arc<[u8]>>> {
        Ok(None)
    }

    /// Exact decoded KODS set backing the precreated controller source pointers.
    /// Retain the returned allocation in the eventual slot owner; do not infer
    /// member count by probing clips or treat None as an empty allocated table.
    /// Source availability alone does not establish counted residency.
    fn animation_set_source(&mut self, disk: DiskIndex, set: u32) -> io::Result<Option<Arc<[u8]>>> {
        let _ = (disk, set);
        Ok(None)
    }

    /// Facts/sample reads for a controller whose slot retains the complete KODS
    /// allocation. Never fall back to the current address's source bytes.
    fn retained_clip_facts(
        &mut self,
        address: ClipAddress,
        source: Arc<[u8]>,
        frame: f32,
        had_controller: bool,
    ) -> io::Result<Option<ResolvedClip>> {
        let _ = (address, source, frame, had_controller);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "animation set facts not provided",
        ))
    }
    fn sample_retained_pose(
        &mut self,
        request: PoseRequest<'_>,
        source: Arc<[u8]>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        let _ = (request, source, pose);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "animation set sampling not provided",
        ))
    }

    fn retained_animation_binding_tracks(
        &mut self,
        address: ClipAddress,
        source: Arc<[u8]>,
    ) -> io::Result<Option<Vec<crate::animation_colour::ColourControllerTrack>>> {
        let _ = (address, source);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "animation set bindings not provided",
        ))
    }
    fn retained_animation_controller_flags(
        &mut self,
        address: ClipAddress,
        source: Arc<[u8]>,
    ) -> io::Result<Option<[u8; 2]>> {
        let _ = (address, source);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "animation set flags not provided",
        ))
    }
    fn retained_animation_signal(
        &mut self,
        address: ClipAddress,
        source: Arc<[u8]>,
        name: &[u8],
        frame: f32,
    ) -> io::Result<Option<f32>> {
        let _ = (address, source, name, frame);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "animation set signal not provided",
        ))
    }
    /// The paired odd KODS member belongs to the same kept allocation as
    /// the even animation member. Missing/short members do not use address fallback.
    fn retained_animation_script(
        &mut self,
        address: ClipAddress,
        source: Arc<[u8]>,
    ) -> io::Result<Option<Arc<[u8]>>> {
        let _ = (address, source);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "animation set script not provided",
        ))
    }

    fn animation_set_present(&mut self, disk: DiskIndex, set: u32) -> io::Result<Option<bool>> {
        let _ = (disk, set);
        Ok(None)
    }

    fn clip_facts_at(
        &mut self,
        address: ClipAddress,
        sample_frame: f32,
        had_controller: bool,
    ) -> io::Result<Option<ResolvedClip>> {
        let _ = (sample_frame, had_controller);
        Ok(self
            .clip_facts(address.disk, address.index)?
            .map(|clip| ResolvedClip {
                clip,
                tracks: 0,
                root_track: None,
                root_rotation_track: None,
                last_key_frame: 0.0,
            }))
    }

    fn animation_binding_tracks(
        &mut self,
        address: ClipAddress,
    ) -> io::Result<Option<Vec<crate::animation_colour::ColourControllerTrack>>> {
        let _ = address;
        Ok(None)
    }

    /// Raw HFAS +0x10/+0x11, which the controller normalizes into its sampling
    /// flag and its clone-recreation flag.
    fn animation_controller_flags(&mut self, address: ClipAddress) -> io::Result<Option<[u8; 2]>> {
        let _ = address;
        Ok(None)
    }

    /// Sample one clip into the caller's reusable pose storage.
    ///
    /// The provider owns `lycoris_assets::animation::{Pose, Scratch}` and
    /// `lycoris_assets::complement::{Snapshot, Binding}`; this crate owns the
    /// storage the answer lands in and the decision of when to ask. A `blend`
    /// of zero is `sample_into` at `frame`; a positive `blend` with a snapshot
    /// is `sample_complement_into`.
    ///
    /// `Ok(None)` is "this provider does not sample", which the animation stage
    /// turns into a named diagnostic — never into an invented pose.
    fn sample_pose(
        &mut self,
        request: PoseRequest<'_>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        let _ = (request, pose);
        Ok(None)
    }

    fn ez_motion(
        &mut self,
        disk: DiskIndex,
        request: u8,
        group: u8,
        slots: &[Option<u32>],
    ) -> io::Result<Option<EzResolution>> {
        let _ = (disk, request, group, slots);
        Ok(None)
    }

    fn camera_rail_table(
        &mut self,
        map: Option<u32>,
    ) -> io::Result<Option<Arc<crate::camera_rail::RailTable>>> {
        let _ = map;
        Ok(None)
    }

    fn camera_rail_sample(
        &mut self,
        map: Option<u32>,
        camera: usize,
        frame: f32,
    ) -> io::Result<Option<PosePair>> {
        let _ = (map, camera, frame);
        Ok(None)
    }

    /// The background SAF controllers bound to one scene camera or target
    /// object, as each one's whole frame count (last key time less the first,
    /// 0 below two keys). Empty is no bound controller; `None` means the
    /// provider cannot answer.
    fn camera_animation_spans(
        &mut self,
        _map: u32,
        _name: camera::SceneCameraName,
    ) -> io::Result<Option<Vec<f32>>> {
        Ok(None)
    }

    /// One SAF value pass on one scene camera or target object at `frame`:
    /// what the background SAF entries bound to it store, without the
    /// once-only entries (header +3 bit 0x20), which are skipped by then. Cut 0
    /// names the system's own object, which binds no entry. `None` means the
    /// provider cannot answer, or the background has no SAF.
    /// `controller` is the SAF controller's own fields before the call;
    /// the answer carries them after it.
    fn camera_animation_values(
        &mut self,
        _map: u32,
        _name: camera::SceneCameraName,
        _frame: f32,
        _controller: crate::camera_runtime::SafControllerFields,
    ) -> io::Result<Option<crate::camera_runtime::AnimationValues>> {
        Ok(None)
    }

    /// The value pass camera selection or target selection runs on one scene
    /// camera or target object at `frame`, right after both clear the SAF's
    /// once-only marks: every bound entry, once-only ones too.
    fn camera_selection_values(
        &mut self,
        _map: u32,
        _name: camera::SceneCameraName,
        _frame: f32,
        _controller: crate::camera_runtime::SafControllerFields,
    ) -> io::Result<Option<crate::camera_runtime::AnimationValues>> {
        Ok(None)
    }

    /// The background update's value pass on one scene camera or target
    /// object at the map frame: as [`Self::camera_animation_values`], but a
    /// track with the script-only flag or halted by map setting stores
    /// nothing, and every other entry of the pass still reaches the
    /// controller's own fields and the other live objects. Cut 0 answers the
    /// pass alone.
    /// `parent_208` is the object's parent matrix link before the pass, which
    /// type 26 compares; `None` is the tree parent tree building left.
    fn camera_background_values(
        &mut self,
        _map: u32,
        _name: camera::SceneCameraName,
        _frame: f32,
        _controller: crate::camera_runtime::SafControllerFields,
        _parent_208: Option<crate::camera_runtime::ObjectParent>,
    ) -> io::Result<Option<crate::camera_runtime::AnimationValues>> {
        Ok(None)
    }

    /// One scene camera's authored target (its record's target node), with
    /// that node's object at the map `frame`. `None` means the provider cannot
    /// answer.
    fn camera_scene_authored_look(
        &mut self,
        _map: Option<u32>,
        _selector: u8,
        _cut: u32,
        _frame: f32,
    ) -> io::Result<Option<camera::AuthoredLook>> {
        Ok(None)
    }

    /// Prepared source facts only; None means unknown, never absent controllers.
    fn prepared_background_environment(
        &mut self,
        _map: u32,
    ) -> io::Result<Option<background_environment::PreparedEnvironment>> {
        Ok(None)
    }

    /// Cache-only full ambient-colour output at the game's selected phase.
    /// None leaves the existing Picture sampler active and the saved environment
    /// partial; it does not mean the controller is absent.
    fn sample_background_ambient_quad(
        &mut self,
        _map: u32,
        _frame: f32,
    ) -> io::Result<Option<[u32; 4]>> {
        Ok(None)
    }

    fn map_environment_colour(&mut self, _map: u32) -> io::Result<Option<u32>> {
        Ok(None)
    }

    /// False when the map's slot-4 SAF creates no controllers (that needs an
    /// `HFAS` segment of version 9), so the attach fails and the caller deletes
    /// the slot. A map without slot 4 attaches.
    fn map_animation_attaches(&mut self, _map: u32) -> io::Result<bool> {
        Ok(true)
    }

    /// None is unprepared; PreparedRbad::Absent proves the raw pointer is absent.
    fn prepared_background_rbad(
        &mut self,
        _map: u32,
    ) -> io::Result<Option<background_global::PreparedRbad>> {
        Ok(None)
    }
    fn admit_background_environment(
        &mut self,
        _map: u32,
        _phases: background_global::EnvironmentPhases,
        _phase_changes: bool,
    ) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "background phase consumers are unprepared/unowned",
        ))
    }
    fn sample_map_fog_colour_at_frame(
        &mut self,
        _map: u32,
        _frame: f32,
    ) -> io::Result<Option<[f32; 3]>> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "direct background fog colour sampler is unowned",
        ))
    }

    fn sample_map_fog_colour_at_optional_frame(
        &mut self,
        map: u32,
        frame: Option<f32>,
    ) -> io::Result<Option<[f32; 3]>> {
        let frame = frame.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "fog sample has no RBAD GetPlayingAnimationFrame(0) frame",
            )
        })?;
        self.sample_map_fog_colour_at_frame(map, frame)
    }

    fn sample_map_fog_colour(&mut self, map: u32, day_ticks: u32) -> io::Result<Option<[f32; 3]>> {
        let _ = (map, day_ticks);
        Ok(None)
    }

    fn camera_scene_object(
        &mut self,
        map: Option<u32>,
        selector: u8,
        cut: u32,
        target: bool,
        frame: f32,
    ) -> io::Result<Option<[f32; 3]>> {
        let _ = (map, selector, cut, target, frame);
        Ok(None)
    }

    fn camera_scene_lens(
        &mut self,
        map: Option<u32>,
        selector: u8,
        cut: u32,
    ) -> io::Result<Option<crate::camera_runtime::AuthoredLens>> {
        let _ = (map, selector, cut);
        Ok(None)
    }

    /// Camera and target selection detach the selected node. This
    /// supplies its current local basis and pivot, rather than a world-space
    /// translation with the former parent already baked into it.
    fn camera_scene_local_object(
        &mut self,
        map: Option<u32>,
        selector: u8,
        cut: u32,
        target: bool,
        frame: f32,
    ) -> io::Result<Option<crate::camera_runtime::SceneObject>> {
        let _ = (map, selector, cut, target, frame);
        Ok(None)
    }

    /// Whether the map's slot-3 tree names the node the camera or camera-target
    /// search looks for. `Some(false)` is that search coming back null, so both
    /// answer the system's own camera and target; `None` means the provider
    /// holds no tree for the map and cannot say.
    fn camera_scene_names(
        &mut self,
        _map: u32,
        _name: camera::SceneCameraName,
    ) -> io::Result<Option<bool>> {
        Ok(None)
    }

    fn message_packet(
        &mut self,
        mode: crate::message::AttachMode,
        file: i32,
        script: u32,
        map: Option<u32>,
        character: (u16, u16),
        packet: u16,
    ) -> io::Result<Option<Arc<[u8]>>> {
        let _ = (mode, file, script, map, character, packet);
        Ok(None)
    }

    fn message_asset(
        &mut self,
        mode: crate::message::AttachMode,
        file: i32,
        script: u32,
        map: Option<u32>,
        character: (u16, u16),
        packet: u16,
    ) -> io::Result<Option<crate::message::MessageAsset>> {
        Ok(self
            .message_packet(mode, file, script, map, character, packet)?
            .map(crate::message::MessageAsset::packet_only))
    }

    /// The whole RMF the talk attaches for modes 2/3, independent of any
    /// packet: the script's KODS member 1 or the background's map messages.
    /// The same `Arc` answers repeated requests, which is the pointer identity
    /// the attach compares. `None` is null data.
    fn message_resource(
        &mut self,
        mode: crate::message::AttachMode,
        file: i32,
        script: u32,
        map: Option<u32>,
    ) -> io::Result<Option<Arc<[u8]>>> {
        let _ = (mode, file, script, map);
        Ok(None)
    }

    fn character_action_message_asset(
        &mut self,
        character: (u16, u16),
        _action: u16,
        packet: u16,
    ) -> io::Result<Option<crate::message::MessageAsset>> {
        self.message_asset(
            crate::message::AttachMode::CharacterActData,
            -1,
            0,
            None,
            character,
            packet,
        )
    }

    fn character_action_message_bytes(
        &mut self,
        _character: (u16, u16),
        _action: u16,
    ) -> io::Result<Option<Arc<[u8]>>> {
        Ok(None)
    }

    fn has_landscape(&mut self, map: u32) -> bool {
        let _ = map;
        false
    }

    fn landscape_group_exists(
        &mut self,
        _map: u32,
        _kind: u8,
        _id: u8,
    ) -> io::Result<Option<bool>> {
        Ok(None)
    }

    /// Exact prepared scene-node lookup, separate from matrix sampling.
    fn background_node_exists(&mut self, _map: u32, _name: &[u8; 16]) -> io::Result<Option<bool>> {
        Ok(None)
    }

    /// The prepared "Root" name search result, including the allocation's
    /// actual hierarchy node identity. None means the source data is unavailable.
    fn background_root_position_target(
        &mut self,
        _map: u32,
    ) -> io::Result<Option<background_vibration::RootPositionTarget>> {
        Ok(None)
    }

    fn ground_effect_height(
        &mut self,
        _map: Option<u32>,
        _point: [f32; 3],
        _max_distance: f32,
    ) -> io::Result<Option<f32>> {
        Ok(None)
    }

    fn ground_height(
        &mut self,
        map: Option<u32>,
        point: [f32; 3],
    ) -> io::Result<Option<GroundHit>> {
        let _ = (map, point);
        Ok(None)
    }

    fn orbit_camera_cross_line(
        &mut self,
        _map: Option<u32>,
        _from: [f32; 3],
        _to: [f32; 3],
    ) -> io::Result<Option<[f32; 3]>> {
        Ok(None)
    }

    fn kick_cross_line(
        &mut self,
        map: Option<u32>,
        group: u8,
        from: [f32; 3],
        to: [f32; 3],
    ) -> io::Result<Option<CrossSegment>> {
        self.ground_cross_line(map, group, from, to)
    }

    /// The landscape group header's id byte (+2, the id group lookup matches) of the
    /// `group`th header in `map`'s RLF2 landscape; `None` when the map has
    /// no landscape or no such group. A provider without the RLF2 bytes
    /// refuses rather than answering zero.
    fn landscape_group_id(&mut self, map: u32, group: u8) -> io::Result<Option<u8>> {
        let _ = (map, group);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "landscape group headers are not provided",
        ))
    }

    fn ground_cross_line(
        &mut self,
        map: Option<u32>,
        group: u8,
        from: [f32; 3],
        to: [f32; 3],
    ) -> io::Result<Option<CrossSegment>> {
        let _ = (map, group, from, to);
        Ok(None)
    }

    /// The connect-dynamics rig of one entity package: the FSS parent tree the
    /// `Skeleton` is built from and the `NDNC` tables bound to it.
    ///
    /// The rig is built from the package's FSS channels and parents, which this
    /// crate does not read, so the provider builds it with
    /// [`crate::dynamics::rig_from_tree`] and the session drives it. `actor`
    /// is passed so a provider may key per-actor state; `disk` is the entity
    /// package [`EventAssets::package_facts`] already answers for.
    ///
    /// `Ok(None)` is "this provider owns no rig for that package", which the
    /// Dynamics stage turns into a named diagnostic, never into a substituted
    /// cloth simulation.
    fn dynamics_rig(&mut self, actor: ActorId, disk: DiskIndex) -> io::Result<Option<DynamicsRig>> {
        let _ = (actor, disk);
        Ok(None)
    }

    /// [`EventAssets::package_facts`] for one model.
    fn package_facts_for(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<PackageFacts>> {
        let _ = selector;
        self.package_facts(disk)
    }

    /// [`EventAssets::look_facts`] for one model.
    fn look_facts_for(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<LookFacts>> {
        let _ = selector;
        self.look_facts(disk)
    }

    /// [`EventAssets::dynamics_rig`] for one model.
    fn dynamics_rig_for(
        &mut self,
        actor: ActorId,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<DynamicsRig>> {
        let _ = selector;
        self.dynamics_rig(actor, disk)
    }

    /// Which kind-0 entry each `(disk, selector)` this provider was asked for
    /// resolved to, and at which address. Host reporting only; never part of a
    /// Run, snapshot or checkpoint.
    fn model_packages(&self) -> Vec<crate::actors::ModelPackage> {
        Vec::new()
    }

    fn particle_pack(&mut self, package: DiskIndex) -> io::Result<Option<ParticlePack>> {
        let _ = package;
        Ok(None)
    }

    fn map_particle_pack(&mut self, _map: u32) -> io::Result<Option<Arc<MapParticlePack>>> {
        Ok(None)
    }

    fn sample_map_particles(
        &mut self,
        _pack: &MapParticlePack,
        _frame: Option<f32>,
        _day: f32,
        _objects: &[map_object_animation::Frame],
        _locals: &mut Vec<lycoris_formats::ssf::TransformChannels>,
        _euler: &mut [f32; 3],
    ) -> io::Result<Vec<map_particles::ParticleFrame>> {
        Ok(Vec::new())
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "The native SetValues boundary keeps time, mutable local fields, Euler scratch and Root publication separate."
    )]
    fn sample_map_particles_with_root(
        &mut self,
        pack: &MapParticlePack,
        frame: Option<f32>,
        day: f32,
        objects: &[map_object_animation::Frame],
        locals: &mut Vec<lycoris_formats::ssf::TransformChannels>,
        euler: &mut [f32; 3],
        root: Option<background_vibration::RootPosition>,
    ) -> io::Result<Vec<map_particles::ParticleFrame>> {
        if root.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "background Root position has no map-particle hierarchy consumer",
            ));
        }
        self.sample_map_particles(pack, frame, day, objects, locals, euler)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Camera Run adds factual camera and live-emitter inputs to the existing native SetValues boundary."
    )]
    /// `day` is the displayed map's day clock; `None` for a staged tree,
    /// whose SAF the background update never runs a value pass on.
    fn sample_map_particles_with_camera(
        &mut self,
        pack: &MapParticlePack,
        frame: Option<f32>,
        day: Option<f32>,
        objects: &[map_object_animation::Frame],
        locals: &mut Vec<lycoris_formats::ssf::TransformChannels>,
        euler: &mut [f32; 3],
        root: Option<background_vibration::RootPosition>,
        camera: Option<crate::particles::frame::CameraFrame>,
        active: &[bool],
    ) -> io::Result<Vec<map_particles::ParticleFrame>> {
        if camera.is_some()
            && pack
                .tree
                .iter()
                .zip(active)
                .any(|(node, active)| *active && node.camera_frame_flags & 0x380 != 0)
        {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "map particle camera fields have no prepared local hierarchy consumer",
            ));
        }
        let day = day.unwrap_or_default();
        self.sample_map_particles_with_root(pack, frame, day, objects, locals, euler, root)
    }

    fn map_wind_pack(&mut self, _map: u32) -> io::Result<Option<Arc<world_wind::MapWindPack>>> {
        Ok(None)
    }

    /// The map background tree's world-list nodes: its colliders and point
    /// constraints no manager of the tree claims. None: the tree has none, or
    /// this provider has no tree. WouldBlock: the map is not prepared yet.
    fn map_dynamics_world(
        &mut self,
        _map: u32,
    ) -> io::Result<Option<Arc<crate::dynamics::tables::WorldNodes>>> {
        Ok(None)
    }

    /// [`EventAssets::map_dynamics_world`] for a character's selected model.
    fn actor_dynamics_world(
        &mut self,
        _disk: DiskIndex,
        _selector: Option<u8>,
    ) -> io::Result<Option<Arc<crate::dynamics::tables::WorldNodes>>> {
        Ok(None)
    }

    /// The world-with-pivot matrix of every [`EventAssets::map_dynamics_world`]
    /// node at this frame, collisions then constraints, with the sampling
    /// `background_node_worlds` does. None: no prepared answer.
    fn map_dynamics_world_matrices(
        &mut self,
        _map: u32,
        _frame: Option<f32>,
        _day: f32,
        _objects: &[map_object_animation::Frame],
        _state: &mut BackgroundPoseState,
    ) -> io::Result<Option<Vec<Option<crate::dynamics::Matrix>>>> {
        Ok(None)
    }
    fn map_display_pack(&mut self, _map: u32) -> io::Result<Option<Arc<map_display::Pack>>> {
        Ok(None)
    }
    fn map_object_animation_pack(
        &mut self,
        _map: u32,
    ) -> io::Result<Option<Arc<map_object_animation::Pack>>> {
        Ok(None)
    }

    fn background_node_matrix(
        &mut self,
        _map: u32,
        _name: &[u8; 16],
        _frame: Option<f32>,
        _day: f32,
        _objects: &[map_object_animation::Frame],
        _state: &mut BackgroundPoseState,
    ) -> io::Result<Option<crate::dynamics::Matrix>> {
        Ok(None)
    }

    /// The first background object of this name: its tree entry's +0x0E
    /// category and +0x0F type. None is no prepared answer.
    fn background_node_class(
        &mut self,
        _map: u32,
        _name: &[u8; 16],
    ) -> io::Result<Option<(u8, u8)>> {
        Ok(None)
    }

    /// The same object's local translation, rotation and scale after the
    /// sampling `background_node_matrix` does. None is no prepared answer.
    fn background_node_locals(
        &mut self,
        _map: u32,
        _name: &[u8; 16],
        _frame: Option<f32>,
        _day: f32,
        _objects: &[map_object_animation::Frame],
        _state: &mut BackgroundPoseState,
    ) -> io::Result<Option<lycoris_formats::ssf::TransformChannels>> {
        Ok(None)
    }

    fn map_animation_section(
        &mut self,
        _map: u32,
        _name: &[u8],
        _frame: f32,
    ) -> io::Result<Option<f32>> {
        Ok(None)
    }
    fn sample_map_wind(
        &mut self,
        _pack: &world_wind::MapWindPack,
        _frame: Option<f32>,
        _day: f32,
        _locals: &mut Vec<lycoris_formats::ssf::TransformChannels>,
        _euler: &mut [f32; 3],
        _winds: &mut [world_wind::WorldWind],
    ) -> io::Result<()> {
        Ok(())
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "The native SetValues boundary keeps time, mutable local fields, Euler scratch, winds and Root publication separate."
    )]
    fn sample_map_wind_with_root(
        &mut self,
        pack: &world_wind::MapWindPack,
        frame: Option<f32>,
        day: f32,
        locals: &mut Vec<lycoris_formats::ssf::TransformChannels>,
        euler: &mut [f32; 3],
        winds: &mut [world_wind::WorldWind],
        root: Option<background_vibration::RootPosition>,
    ) -> io::Result<()> {
        if root.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "background Root position has no world-wind hierarchy consumer",
            ));
        }
        self.sample_map_wind(pack, frame, day, locals, euler, winds)
    }

    fn actor_particle_pack(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<Arc<MapParticlePack>>> {
        let _ = (disk, selector);
        Ok(None)
    }

    fn actor_node_tree(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<Arc<crate::particles::tree::Hierarchy>>> {
        let _ = (disk, selector);
        Ok(None)
    }

    /// The map's scene tree package (archive attachment 3), whose FSS
    /// type-0x1F nodes tree building turns into occluders. None: this provider
    /// has no map bytes, so no occluder is attached.
    fn map_scene_package(&mut self, map: u32) -> io::Result<Option<Arc<Vec<u8>>>> {
        let _ = map;
        Ok(None)
    }

    /// The clip-out list's mesh objects and their authored spheres for the
    /// selected model allocation. None means this provider has no model
    /// bytes, so no clip-out record is built.
    fn actor_clip_out_model(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<Arc<crate::clip_out_model::ClipOutModel>>> {
        let _ = (disk, selector);
        Ok(None)
    }

    /// The auto-focus depth query (`auto_focus::depth`): the drawn mesh
    /// triangles of a map's scene tree package or a character's model
    /// package. None: no model bytes, so nothing of it is in the query.
    fn depth_model(
        &mut self,
        source: auto_focus::depth::DepthSource,
    ) -> io::Result<Option<Arc<auto_focus::depth::DepthModel>>> {
        let _ = source;
        Ok(None)
    }

    /// Every node world of the map's background tree (the tree
    /// `background_node_matrix` searches) at this frame, in tree order.
    /// None: no prepared answer; the query uses the authored channels.
    fn background_node_worlds(
        &mut self,
        _map: u32,
        _frame: Option<f32>,
        _day: f32,
        _objects: &[map_object_animation::Frame],
        _state: &mut BackgroundPoseState,
    ) -> io::Result<Option<Vec<Option<crate::dynamics::Matrix>>>> {
        Ok(None)
    }

    /// The map's first FSS tree as the object visibility writers read it.
    /// None: named and landscape requests stay history only.
    fn background_visibility_tree(
        &mut self,
        _map: u32,
    ) -> io::Result<Option<Arc<background::VisibilityTree>>> {
        Ok(None)
    }

    /// The background animation's visibility and runtime parent link per
    /// object of the map's first tree at this frame; the rates are the
    /// World's own.
    fn background_node_inputs(
        &mut self,
        _map: u32,
        _frame: Option<f32>,
        _day: f32,
        _objects: &[map_object_animation::Frame],
        _state: &mut BackgroundPoseState,
    ) -> io::Result<Option<background::VisibilityInputs>> {
        Ok(None)
    }

    /// The listed objects' local positions of the map's first tree after this
    /// Run's background sampling, in list order. None: no animation writes
    /// any of them, so each keeps its created position.
    fn background_node_positions(
        &mut self,
        _map: u32,
        _nodes: &[u32],
        _frame: Option<f32>,
        _day: f32,
        _objects: &[map_object_animation::Frame],
        _state: &mut BackgroundPoseState,
    ) -> io::Result<Option<Vec<[f32; 3]>>> {
        Ok(None)
    }

    /// Colour destination identities from the selected model allocation.
    /// None means this provider does not qualify model-object colour targets.
    fn actor_colour_layout(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<Arc<crate::animation_colour::ColourModelLayout>>> {
        let _ = (disk, selector);
        Ok(None)
    }

    /// Immutable selected-model texture handlers. Preparing this layout does
    /// not register it: the attach supplies the live creation order.
    fn actor_texture_database_layout(
        &mut self,
        _disk: DiskIndex,
        _selector: Option<u8>,
    ) -> io::Result<Option<Arc<crate::tail_effects::TextureDatabaseLayout>>> {
        Ok(None)
    }

    /// Selected model's authored IDOM modifier ownership for precreated rows.
    fn actor_precreated_modifier_layout(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<Arc<crate::animation_precreate::modifiers::ModifierModelLayout>>> {
        let _ = (disk, selector);
        Ok(None)
    }

    /// Selected actor RTA collision names and volume targets for SAF F0..F3.
    /// None means unknown; handler_present=false is a known absent handler.
    fn actor_precreated_collision_layout(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<Arc<crate::animation_precreate::collision::CollisionControllerLayout>>>
    {
        let _ = (disk, selector);
        Ok(None)
    }

    /// Selected model's wave modifiers (FSS 0x46/0x47).
    fn actor_wave_layout(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<Arc<crate::wave_modifier::WaveLayout>>> {
        let _ = (disk, selector);
        Ok(None)
    }

    /// Selected model's SPF texture modifier identities and initial values.
    fn actor_texture_modifier_layout(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<Arc<crate::animation_texture_modifier::TextureModifierLayout>>> {
        let _ = (disk, selector);
        Ok(None)
    }

    fn actor_object_field_layout(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<Arc<crate::animation_driver::ObjectFieldLayout>>> {
        let _ = (disk, selector);
        Ok(None)
    }

    /// Handler entry order and name selection for character AutoRate.
    fn actor_auto_rate_layout(
        &mut self,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<Option<Arc<crate::auto_rate_named::AutoRateModelLayout>>> {
        let _ = (disk, selector);
        Ok(None)
    }

    fn glyph_metrics(&mut self) -> io::Result<crate::message::FontMetrics> {
        Ok(crate::message::FontMetrics::Unavailable(
            "provider has no basic font (disc file 26)".to_owned(),
        ))
    }

    fn voice_length(&mut self, alias: u32) -> io::Result<Option<VoiceLength>> {
        let _ = alias;
        Ok(None)
    }

    fn voice_length_secondary(&mut self, alias: u32) -> io::Result<Option<VoiceLength>> {
        let _ = alias;
        Ok(None)
    }

    /// The selected primary spoken-audio source; `None` is the game's own.
    fn primary_voice_source(&self) -> Option<std::path::PathBuf> {
        None
    }

    /// Which speakers take the primary spoken-audio source.
    fn primary_voice_plan(&self) -> lycoris_formats::voice_cast::VoicePlan {
        Default::default()
    }

    /// A live Audio Language change, applied at a recorded Run boundary.
    /// `None` returns speech to the game's own source.
    fn set_primary_voice_source(
        &mut self,
        path: Option<&std::path::Path>,
        plan: &lycoris_formats::voice_cast::VoicePlan,
    ) -> io::Result<()> {
        let _ = plan;
        if path.is_none() {
            return Ok(());
        }
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this provider cannot switch its spoken-audio source",
        ))
    }

    fn voice_lip(&mut self, alias: u32) -> io::Result<Option<VoiceLipEnvelope>> {
        let _ = alias;
        Ok(None)
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DynamicsRig {
    pub rig: crate::dynamics::Rig,
    /// One name per skeleton node, in node order. An unnamed node carries
    /// zeroes and reaches no track.
    pub node_names: Vec<[u8; crate::animation_driver::TRACK_NAME_BYTES]>,
    /// Track index → skeleton node, the binding the Dynamics stage walks in
    /// both directions. **Engine-maintained**: a provider builds an empty one
    /// through [`DynamicsRig::new`] and the stage refills it in place whenever
    /// the running clip changes, so a tick that keeps playing the same clip
    /// binds nothing and allocates nothing.
    pub track_nodes: Vec<Option<u32>>,
    /// The clip [`DynamicsRig::track_nodes`] was built for.
    pub track_clip: Option<ClipAddress>,
}

impl DynamicsRig {
    /// A provider hands over the rig and the node names; the binding cache is
    /// the engine's and starts empty.
    #[must_use]
    pub fn new(
        rig: crate::dynamics::Rig,
        node_names: Vec<[u8; crate::animation_driver::TRACK_NAME_BYTES]>,
    ) -> Self {
        Self {
            rig,
            node_names,
            track_nodes: Vec::new(),
            track_clip: None,
        }
    }

    pub(crate) fn fresh_clone_at_root(
        &self,
        root: crate::dynamics::Matrix,
        tick: u64,
    ) -> io::Result<Self> {
        Ok(Self {
            rig: self.rig.fresh_clone_at_root(root, tick)?,
            node_names: self.node_names.clone(),
            track_nodes: self.track_nodes.clone(),
            track_clip: self.track_clip,
        })
    }

    pub(crate) fn bind(&mut self, pose: &ActorPose, clip: Option<ClipAddress>) {
        if self.track_clip == clip && self.track_nodes.len() == pose.len() {
            return;
        }
        self.track_nodes.clear();
        self.track_nodes.reserve(pose.len());

        let mut cursor = 0usize;
        for track in 0..pose.len() {
            let name = pose.raw_name(track);
            let node = search_name_cached(&self.node_names, &name, cursor);
            if let Some(index) = node {
                cursor = index;
            }
            let node = node.and_then(|index| u32::try_from(index).ok());
            self.track_nodes.push(node);
        }
        self.track_clip = clip;
    }

    pub(crate) fn apply_blend_controls(&mut self, pose: &ActorPose) {
        for (track, node) in self.track_nodes.iter().enumerate() {
            let (Some(node), Some(value)) =
                (*node, pose.row(track).and_then(|row| row.dynamics_blend))
            else {
                continue;
            };
            self.rig.set_manager_blend(node, value);
        }
    }

    /// Apply SAF id 323 after name binding and before the dynamics Run. The
    /// handler stores one scalar in the bound object; this solver represents
    /// that word in every matching collider or point-constraint table row.
    pub(crate) fn apply_friction_controls(&mut self, pose: &ActorPose) {
        for (track, node) in self.track_nodes.iter().enumerate() {
            let (Some(node), Some(value)) = (
                *node,
                pose.row(track).and_then(|row| row.collision_friction),
            ) else {
                continue;
            };
            self.rig.set_collider_friction(node, value);
        }
    }

    pub(crate) fn locked_root_for_track(&self, root_track: Option<usize>) -> Option<u32> {
        root_track
            .and_then(|track| self.track_nodes.get(track))
            .and_then(|node| *node)
            .or_else(|| self.rig.locked_root())
    }
}

fn search_name_cached(
    nodes: &[[u8; crate::animation_driver::TRACK_NAME_BYTES]],
    name: &[u8; crate::animation_driver::TRACK_NAME_BYTES],
    cursor: usize,
) -> Option<usize> {
    if name[0] == 0 || nodes.is_empty() {
        return None;
    }
    let start = cursor.min(nodes.len().saturating_sub(1));
    (start..nodes.len())
        .chain(0..start)
        .find(|index| nodes.get(*index) == Some(name))
}

#[cfg(test)]
#[path = "../tests/unit/world/dynamics_binding_tests.rs"]
mod dynamics_binding_tests;

/// One `LCTP` emitter, decoded.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ParticleEmitterSpec {
    pub parameters: crate::particles::parameters::EmitterParameters,
    /// The `FISP` element's sprite records for render pass 0, and its loop
    /// mode (PSIF header +0x03). An emitter whose texture reference does
    /// not resolve offline gets an empty sequence and steps no frames, which is
    /// what [`crate::particles::ParticleWorld::add_emitter`] documents.
    pub sequence: Vec<lycoris_formats::fisp::SpriteRecord>,
    pub loop_mode: lycoris_formats::fisp::LoopMode,

    pub node_name: Option<[u8; crate::animation_driver::TRACK_NAME_BYTES]>,
    /// The chain offset of the `LCTP` segment, so a report can name it.
    pub segment_offset: usize,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ParticlePack {
    pub emitters: Vec<ParticleEmitterSpec>,
    /// Segments that carry `LCTP` and produced no parameters: a version other
    /// than 6, or a mode byte outside its dispatch table.
    pub refused: usize,
}

/// FISP material metadata kept with its original slot-3 package.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ParticleMaterial {
    pub fis_offset: usize,
    pub csa: u8,
    pub tex0: [u64; 2],
    pub alpha: Vec<u64>,
    pub sequences: Vec<Vec<lycoris_formats::fisp::SpriteRecord>>,
}

/// An identified engine branch whose map renderer is not implemented.
/// Kept distinct from all source, format and budget errors so policy cannot
/// convert malformed data into an absent cached map answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MapParticleRefusal {
    pub renderer: u8,
}
impl std::fmt::Display for MapParticleRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "create particles renderer {} unsupported; map particle tree refused",
            self.renderer
        )
    }
}
impl std::error::Error for MapParticleRefusal {}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ParticleVisibilityNode {
    pub name: [u8; 16],
    /// FSS hierarchy index in the flattened package, independent of SAF.
    pub parent: Option<usize>,
}

#[serde_with::serde_as]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MapParticlePack {
    pub map: u32,
    pub source_address: String,
    pub content_digest: String,
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    pub package: Arc<[u8]>,
    /// Map slot-4 SAF, absent for actor packages and maps without animation.
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub animation: Option<Arc<map_particles::PreparedAnimation>>,
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub camera_hierarchy: Option<Arc<map_particles::PreparedCameraHierarchy>>,
    /// FSS object order; material indices use this same order. Together nodes
    /// have no material: their owner's engine supplies every render pass.
    pub tree: Vec<crate::particles::ParticleTreeEmitter>,

    pub names: Vec<[u8; 16]>,

    pub visibility_nodes: Vec<ParticleVisibilityNode>,
    pub materials: Vec<Option<ParticleMaterial>>,
    pub diagnostics: Vec<String>,
}

impl MapParticlePack {
    /// Kept allocation estimate, including the two shared allocation
    /// headers. As with PosePage, allocator metadata and alignment padding
    /// beyond these Rust values are outside this accounting scope.
    pub fn retained_bytes(&self) -> usize {
        const ESTIMATED_ARC_HEADER: usize = 2 * std::mem::size_of::<usize>();
        std::mem::size_of::<Self>()
            + std::mem::size_of::<Vec<u8>>()
            + 2 * ESTIMATED_ARC_HEADER
            + self.package.len()
            + self.animation.as_ref().map_or(0, |animation| {
                animation.retained_bytes() + ESTIMATED_ARC_HEADER
            })
            + self.camera_hierarchy.as_ref().map_or(0, |hierarchy| {
                hierarchy.retained_bytes() + ESTIMATED_ARC_HEADER
            })
            + self.source_address.capacity()
            + self.content_digest.capacity()
            + self.tree.capacity() * std::mem::size_of::<crate::particles::ParticleTreeEmitter>()
            + self.names.capacity() * std::mem::size_of::<[u8; 16]>()
            + self.visibility_nodes.capacity() * std::mem::size_of::<ParticleVisibilityNode>()
            + self
                .tree
                .iter()
                .map(|entry| {
                    entry.sequence.capacity()
                        * std::mem::size_of::<lycoris_formats::fisp::SpriteRecord>()
                        + entry.parameters.deflectors.capacity()
                            * std::mem::size_of::<crate::particles::deflector::Deflector>()
                        + entry
                            .mesh
                            .as_ref()
                            .map_or(0, |mesh| mesh.retained_bytes() + ESTIMATED_ARC_HEADER)
                })
                .sum::<usize>()
            + self.materials.capacity() * std::mem::size_of::<Option<ParticleMaterial>>()
            + self
                .materials
                .iter()
                .flatten()
                .map(|material| {
                    material.alpha.capacity() * 8
                        + material.sequences.capacity()
                            * std::mem::size_of::<Vec<lycoris_formats::fisp::SpriteRecord>>()
                        + material
                            .sequences
                            .iter()
                            .map(|sequence| {
                                sequence.capacity()
                                    * std::mem::size_of::<lycoris_formats::fisp::SpriteRecord>()
                            })
                            .sum::<usize>()
                })
                .sum::<usize>()
            + self.diagnostics.capacity() * std::mem::size_of::<String>()
            + self.diagnostics.iter().map(String::capacity).sum::<usize>()
    }
}

#[serde_with::serde_as]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MapParticleOwner {
    /// Resource allocation and the particular tree created from it.
    #[serde(default)]
    pub tree_key: (u64, u64),
    #[serde_as(as = "crate::snapshot::Shared")]
    pub pack: Arc<MapParticlePack>,
    /// Absolute ParticleWorld emitter indices corresponding to pack.tree.
    pub emitters: Vec<usize>,
    /// Mutable SAF local fields; cloned with this owner by Checkpoint.
    pub locals: Vec<lycoris_formats::ssf::TransformChannels>,

    pub euler: [f32; 3],
    /// Per pack.tree slot: whether its resolved engine is hidden by either
    /// named visibility or whole-background display. Together slots observe
    /// their owner's flag; they never write it themselves.
    pub hidden: Vec<bool>,
}

impl MapParticleOwner {
    fn fold_camera_digest(&self, word: &mut dyn FnMut(u32)) {
        if self.pack.camera_hierarchy.is_none() {
            return;
        }
        // A partial-axis camera writer retains its unselected local axes even
        // when an empty or stationary engine publishes no changed sprite.
        word(0x5041_3034);
        word(self.locals.len() as u32);
        for local in &self.locals {
            for value in local
                .position
                .into_iter()
                .chain(local.rotation)
                .chain(local.scale)
            {
                word(value.to_bits());
            }
        }
        for value in self.euler {
            word(value.to_bits());
        }
    }

    pub fn retained_bytes(&self) -> usize {
        self.pack.retained_bytes()
            + self.emitters.capacity() * std::mem::size_of::<usize>()
            + self.locals.capacity()
                * std::mem::size_of::<lycoris_formats::ssf::TransformChannels>()
            + self.hidden.capacity() * std::mem::size_of::<bool>()
    }
}

#[serde_with::serde_as]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ActorParticleOwner {
    pub actor: ActorId,

    pub disk: DiskIndex,
    pub selector: Option<u8>,
    /// Absent package means no tree only when particle_tree_refused is false.
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub pack: Option<Arc<MapParticlePack>>,
    /// Provider refusal is distinct from a known tree with no particles.
    pub particle_tree_refused: bool,
    /// Absolute [`crate::particles::ParticleWorld`] emitter indices, parallel
    /// to `pack.tree`.
    pub emitters: Vec<usize>,
    /// One entry per FSS node of the package, in the concatenated node order
    /// `MapParticlePack::tree`'s `node_index` uses.
    pub names: Vec<[u8; crate::animation_driver::TRACK_NAME_BYTES]>,
    /// The live hierarchy. Rebuilt in place every Run, never per particle.
    pub skeleton: Option<Box<crate::dynamics::Skeleton>>,
    /// Track index -> node, rebuilt whenever the running clip changes, exactly
    /// as [`DynamicsRig::track_nodes`] is.
    pub track_nodes: Vec<Option<u32>>,
    pub track_clip: Option<ClipAddress>,
    /// Last successful ActorPose sample whose emitter sidecar was applied.
    /// `u64::MAX` on install forces the current pose through once.
    pub particle_pose_sample: u64,
    /// What this Run's pose wrote into each tree slot's emitter, parallel to
    /// `emitters`. It is a **record of the write**, not the emitter's state:
    /// the emitter keeps its rate after the channel stops driving it.
    pub drives: Vec<EmitterDrive>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AttachNodeGraph {
    pub actor: ActorId,

    pub disk: DiskIndex,
    pub selector: Option<u8>,
    /// One entry per FSS node of the chain, in `hierarchy`'s concatenated
    /// order. Empty when the provider answered no graph — the ask is recorded
    /// so a package is not decoded again every Run.
    pub names: Vec<[u8; crate::animation_driver::TRACK_NAME_BYTES]>,
    pub skeleton: Option<Box<crate::dynamics::Skeleton>>,
    /// Track index -> node, rebuilt whenever the running clip changes.
    pub track_nodes: Vec<Option<u32>>,
    pub track_clip: Option<ClipAddress>,
    /// Whether this Run has already posed the graph, so one Run poses it once
    /// however many children read it. Cleared at the head of every fold.
    pub posed_this_run: bool,
}

impl AttachNodeGraph {
    pub fn retained_bytes(&self) -> usize {
        self.names.capacity() * crate::animation_driver::TRACK_NAME_BYTES
            + self
                .skeleton
                .as_ref()
                .map_or(0, |skeleton| skeleton.retained_bytes())
            + self.track_nodes.capacity() * std::mem::size_of::<Option<u32>>()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct EmitterDrive {
    /// The emitter's particles per second.
    pub rate: Option<f32>,
    /// The emitter's rate-randomness percent.
    pub percent: Option<f32>,
}

impl EmitterDrive {
    pub fn is_driven(self) -> bool {
        self.rate.is_some() || self.percent.is_some()
    }
}

impl ActorParticleOwner {
    pub fn retained_bytes(&self) -> usize {
        self.pack.as_ref().map_or(0, |pack| pack.retained_bytes())
            + self.emitters.capacity() * std::mem::size_of::<usize>()
            + self.names.capacity() * crate::animation_driver::TRACK_NAME_BYTES
            + self
                .skeleton
                .as_ref()
                .map_or(0, |skeleton| skeleton.retained_bytes())
            + self.track_nodes.capacity() * std::mem::size_of::<Option<u32>>()
            + self.drives.capacity() * std::mem::size_of::<EmitterDrive>()
    }
}

/// The host ablation switch for the attached-character placement law:
/// `LYCORIS_ATTACH_FOLD=off` skips [`World::attached_placement_stage`], so one
/// build produces both halves of a before/after pair.
///
/// It does **not** touch [`World::attach_graph`]'s own zeroed-scale
/// correction, nor the runtime-root rule (switched by
/// [`crate::dynamics::runtime_root_rule_enabled`]). It is read once per
/// process and never enters a Run's state, a report or a digest. Any value
/// other than the literal `off` leaves the law on, the default.
pub fn attach_fold_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| !std::env::var_os("LYCORIS_ATTACH_FOLD").is_some_and(|v| v == "off"))
}

pub fn look_bone_name() -> [u8; crate::animation_driver::TRACK_NAME_BYTES] {
    let mut name = [0u8; crate::animation_driver::TRACK_NAME_BYTES];
    name[..crate::head_look::capture::LOOK_BONE_NAME.len()]
        .copy_from_slice(crate::head_look::capture::LOOK_BONE_NAME);
    name
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LookResolve {
    Full,
    CaptureOnly,
    Off,
}

pub fn look_resolve_mode() -> LookResolve {
    static MODE: std::sync::OnceLock<LookResolve> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| match std::env::var_os("LYCORIS_LOOK_RESOLVE") {
        Some(value) if value == "off" => LookResolve::Off,
        Some(value) if value == "capture" => LookResolve::CaptureOnly,
        _ => LookResolve::Full,
    })
}

/// A provider that owns nothing. Every lookup reports itself.
#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
pub struct NoAssets;
impl EventAssets for NoAssets {}

struct AssetCameraScene<'a> {
    assets: &'a mut dyn EventAssets,
    map: Option<u32>,
    /// The frame the request hands the value pass: 0.0 for command 0x50's
    /// camera and target selection.
    frame: f32,
    /// The map frame the background update's value pass stores at.
    map_frame: f32,
}

impl camera::CameraSceneSource for AssetCameraScene<'_> {
    fn object(&mut self, name: SceneCameraName) -> Option<[f32; 3]> {
        self.assets
            .camera_scene_object(self.map, name.selector, name.cut, name.target, self.frame)
            .ok()
            .flatten()
    }
    fn lens(&mut self, name: SceneCameraName) -> Option<crate::camera_runtime::AuthoredLens> {
        if name.target {
            return None;
        }
        self.assets
            .camera_scene_lens(self.map, name.selector, name.cut)
            .ok()
            .flatten()
    }
    fn local_object(
        &mut self,
        name: SceneCameraName,
    ) -> Option<crate::camera_runtime::SceneObject> {
        self.assets
            .camera_scene_local_object(self.map, name.selector, name.cut, name.target, self.frame)
            .ok()
            .flatten()
    }
    fn animation_spans(&mut self, name: SceneCameraName) -> Option<Vec<f32>> {
        self.assets
            .camera_animation_spans(self.map?, name)
            .ok()
            .flatten()
    }
    fn animation_values(
        &mut self,
        name: SceneCameraName,
        controller: crate::camera_runtime::SafControllerFields,
    ) -> io::Result<Option<crate::camera_runtime::AnimationValues>> {
        let Some(map) = self.map else {
            return Ok(None);
        };
        self.assets
            .camera_selection_values(map, name, self.frame, controller)
    }
    fn background_values(
        &mut self,
        name: SceneCameraName,
        controller: crate::camera_runtime::SafControllerFields,
    ) -> io::Result<Option<crate::camera_runtime::AnimationValues>> {
        let Some(map) = self.map else {
            return Ok(None);
        };
        // A kept node lost its parent matrix link when it was last selected.
        self.assets.camera_background_values(
            map,
            name,
            self.map_frame,
            controller,
            Some(crate::camera_runtime::ObjectParent::None),
        )
    }
    fn authored_look(&mut self, name: SceneCameraName) -> Option<camera::AuthoredLook> {
        self.assets
            .camera_scene_authored_look(self.map, name.selector, name.cut, self.map_frame)
            .ok()
            .flatten()
    }
}

// ---------------------------------------------------------------------------
// Sub-state
// ---------------------------------------------------------------------------

/// What a background slot holds once a load has been requested.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MapResource {
    pub map: u32,
    /// Deterministic load ownership, preserved by same-map reuse and swaps.
    pub serial: u64,

    pub disk: Option<DiskIndex>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MapPreparation {
    Unowned,
    Pending,
    Ready,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct MapState {
    pub background_pose: BackgroundPoseState,
    pub background_vibration: background_vibration::BackgroundVibration,
    pub slots: BackgroundSlots<MapResource>,
    /// Map numbers the application's loading service has reported complete, in
    /// the order it reported them. Kept beside the ported slot machine rather
    /// than inside its resource, so the loader answers at a tick boundary
    /// without the simulation reaching into the slot array — and so the answer
    /// does not depend on which slot the map happens to sit in.
    pub ready_maps: Vec<MapResource>,
    pub next_load_serial: u64,

    pub displayed: Option<u32>,

    pub transition: Option<MapTransition>,
    /// The world clock's two config words and the three config bits that
    /// steer them, in **ticks** (1/60 in-game second).
    /// [`crate::commands::flow::clock_index`] reduces modulo
    /// [`clock::DAY_TICKS`] and divides by 60. See [`clock`] for every writer
    /// and reader.
    pub world_clock: clock::WorldClock,

    pub visibility: background::BackgroundVisibility,

    pub landscape_visibility: background::LandscapeVisibility,
    /// The last explicit visibility write per object of slot 0's tree.
    #[serde(default)]
    pub object_visibility: background::ObjectVisibility,
    /// Draw bit 0x08 of each held tree's LOD group members, by map.
    #[serde(default)]
    pub lod_members: std::collections::BTreeMap<u32, crate::lod::LodMembers>,
    /// At most the four resource owners; never part of a passive bundle.
    pub landscape_runtimes: std::collections::BTreeMap<u64, field_landscape::Runtime>,
    /// Each RBAD runtime and phase offset, keyed by actual resource serial.
    pub background_globals:
        std::collections::BTreeMap<u64, background_global::BackgroundGlobalOwner>,

    pub auto_rate: crate::auto_rate::CharaAutoRate,

    pub environment_colour: Option<u32>,
    pub environment: background_environment::BackgroundEnvironment,

    pub animation: map_animation::MapAnimationClock,
    /// The halt bytes of secondary slots 1..3; slot 0's is `animation.halt`.
    pub secondary_animation_halts: [u8; 3],
    pub object_animation: map_object_animation::State,
    pub object_display: map_display::State,

    pub animation_halt_saved: Option<u8>,

    pub time_transition: Option<clock::TimeTransition>,
}

impl MapState {
    pub(crate) fn data_map(&self) -> Option<u32> {
        // The last published image can outlive its tree. Its map number
        // cannot supply fog, node transforms or projectors after detach.
        if self.environment.tree_detached && self.slots.slots()[0].status & 0x40 == 0 {
            return None;
        }
        match self.transition.map(|transition| transition.state) {
            Some(5 | 6) => None,
            Some(7) => self.slots.slots()[0].resource.map(|resource| resource.map),
            _ => self.displayed,
        }
    }

    pub(crate) fn data_resource(&self) -> Option<MapResource> {
        let map = self.data_map()?;
        let primary = &self.slots.slots()[0];
        // A repeated map number does not make a new raw load the kept
        // scene. A background swap can install status 4 before the event sets
        // up the map; only attached/decoded data decides landscape and RBAD state.
        // Keep the displayed picture independent.
        primary
            .resource
            .filter(|_| primary.status & 0x2040 != 0)
            .filter(|resource| resource.map == map)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MapTransition {
    pub from_slot: usize,
    /// The background's target slot.
    pub to_slot: usize,
    pub map: u32,
    pub started_tick: u64,
    pub fade_frames: u32,

    pub state: u8,

    pub flags: u16,

    pub script_file_wait_remaining: u32,
    /// The previous data-center fast bit.
    pub saved_model_fast: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PendingScriptStart {
    pub mode: u8,
    pub script: u32,
    pub character: u16,
    pub variant: u16,
}

/// Mutable map transform channels kept across halted SAF evaluations.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BackgroundPoseState {
    pub map: Option<u32>,
    pub resource: Option<MapResource>,
    pub position_before_animation: Option<background_vibration::RootPosition>,
    pub locals: Vec<lycoris_formats::ssf::TransformChannels>,
    pub euler: [f32; 3],
}

impl Default for MapState {
    fn default() -> Self {
        Self {
            slots: BackgroundSlots::from_slots(std::array::from_fn(|_| BackgroundSlot {
                map: 0,
                status: 0,
                flags: 0,
                resource: None,
            })),
            background_pose: BackgroundPoseState::default(),
            background_vibration: background_vibration::BackgroundVibration::default(),
            ready_maps: Vec::new(),
            next_load_serial: 1,
            displayed: None,
            transition: None,
            world_clock: clock::WorldClock::default(),
            visibility: background::BackgroundVisibility::default(),
            landscape_visibility: background::LandscapeVisibility::default(),
            object_visibility: background::ObjectVisibility::default(),
            lod_members: std::collections::BTreeMap::new(),
            landscape_runtimes: std::collections::BTreeMap::new(),
            background_globals: std::collections::BTreeMap::new(),
            auto_rate: crate::auto_rate::CharaAutoRate::default(),
            animation: map_animation::MapAnimationClock::default(),
            secondary_animation_halts: [0; 3],
            object_animation: map_object_animation::State::default(),
            object_display: map_display::State::default(),
            animation_halt_saved: None,
            time_transition: None,
            environment_colour: None,
            environment: Default::default(),
        }
    }
}

/// The camera state a snapshot publishes.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CameraState {
    pub position: Vector3,
    pub target: Vector3,
    pub fov: f32,

    pub selected: Option<u32>,
    pub widescreen: bool,
    /// Camera commands seen but not executed.
    pub unresolved_commands: u64,
}

impl Default for CameraState {
    fn default() -> Self {
        Self {
            position: Vector3::ZERO,
            target: Vector3::ZERO,
            fov: 0.0,
            selected: None,
            widescreen: false,
            unresolved_commands: 0,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MessageState {
    pub open_windows: Vec<u32>,
    pub unresolved_commands: u64,
    /// The last message opcode seen, for the report.
    pub last_opcode: Option<u8>,

    pub obi: crate::message::ObiWindow,

    pub obi_transitions: Vec<(u64, u8, u8)>,
    /// Transitions past the bound.
    pub obi_transitions_dropped: u64,

    pub obi_window_result: i32,

    pub windows: crate::message::WindowRuntime,

    pub bustup: crate::message::BustupRuntime,
}

impl MessageState {
    pub const OBI_TRANSITION_LIMIT: usize = 64;

    /// The heap buffers this state owns, on top of
    /// `size_of::<MessageState>()`, capacity-based like every other
    /// `retained_bytes` the checkpoint budget sums.
    pub fn retained_bytes(&self) -> usize {
        self.open_windows.capacity() * std::mem::size_of::<u32>()
            + self.obi_transitions.capacity() * std::mem::size_of::<(u64, u8, u8)>()
            + self.windows.retained_bytes()
    }

    /// The ticks the band was raised on and the ticks it settled or was
    /// lowered on, as `(raised, settled_up, lowered, settled_down)` tick lists.
    #[must_use]
    pub fn obi_state_changes(&self, to: u8) -> Vec<u64> {
        self.obi_transitions
            .iter()
            .filter(|(_, _, after)| *after == to)
            .map(|(tick, _, _)| *tick)
            .collect()
    }
}

pub use audio::{
    AudioFamily, AudioNote, AudioPublication, AudioRequestKind, AudioRequestRecord, AudioState,
    VoiceLength, VoiceLipEnvelope,
};

/// Things the session hands the application. Typed, ordered, drained per Run.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SessionEvent {
    MapLoadRequested {
        tick: u64,
        slot: usize,
        map: u32,
        disk: Option<DiskIndex>,
    },
    /// A slot was torn down.
    MapReleased {
        tick: u64,
        slot: usize,
    },

    MapTransitionStarted {
        tick: u64,
        transition: MapTransition,
    },

    MapTransitionFinished {
        tick: u64,
        map: u32,
    },

    EventFileSelected {
        tick: u64,
        file: i32,
    },
    /// An entity package is needed for a newly created actor.
    PackageNeeded {
        tick: u64,
        actor: ActorId,
        entity: u32,
        disk: Option<DiskIndex>,
    },
}

// ---------------------------------------------------------------------------
// The world
// ---------------------------------------------------------------------------

/// Bounds the world puts on its own diagnostic and event memory.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct WorldLimits {
    pub diagnostics: usize,
    pub events: usize,

    pub particle_emitters: usize,
    /// Sprite records the snapshot publishes per Run, across every engine.
    pub particle_sprites: usize,
    /// Audio requests one Run may publish. Eighteen is 757/2's whole first
    /// three hundred Runs, so this is four orders of magnitude of headroom and
    /// it is still a bound; a request past it is counted, not dropped
    /// silently.
    pub audio_requests: usize,

    pub movie_requests: usize,

    pub background_visibility: usize,
}

impl Default for WorldLimits {
    fn default() -> Self {
        Self {
            diagnostics: 20_000,
            events: 20_000,
            particle_emitters: 256,
            particle_sprites: 8_192,
            audio_requests: 1_024,
            movie_requests: crate::interpreter::InterpreterLimits::default().commands_per_step,
            background_visibility: 512,
        }
    }
}

/// Which actor an emitter was created for, and the node name that named it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ParticleOwner {
    pub actor: ActorId,
    /// Index into [`crate::particles::ParticleWorld::emitters`].
    pub emitter: usize,

    pub node_name: [u8; crate::animation_driver::TRACK_NAME_BYTES],

    pub id: u16,
}

/// What the Dynamics and Particles stages produced over the whole run.
///
/// Counters only. Nothing here is engine state; the state is on the actors
/// (dynamics) and in [`World::particles`], both of which a checkpoint carries.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SubsystemStats {
    /// Actors for which the provider answered a [`DynamicsRig`].
    pub dynamics_rigs: u64,
    /// Actors whose package resolved no rig — no FSS tree, or no `NDNC` node.
    pub dynamics_rigs_unresolved: u64,

    pub ground_casts: u64,
    pub ground_hits: u64,
    /// Casts a landscape answered on an actor whose follow is armed: the
    /// actor's Y **is** the surface's for that Run.
    pub ground_regroundings: u64,
    /// The subset of those that also moved the Y lane. Once an actor is
    /// sitting on the surface the differ is zero and it is still grounded, so
    /// this is a motion count, not a grounding count.
    pub ground_height_changes: u64,
    /// `Rig::advance` calls this run made.
    pub dynamics_ticks: u64,
    /// Joint node overrides the solver produced, summed over ticks.
    pub dynamics_joints: u64,
    /// Overrides that reached a published pose track by name.
    pub dynamics_pose_writes: u64,
    /// Overrides whose node name matched no track of the running clip.
    pub dynamics_pose_misses: u64,

    pub particle_requests: u64,

    pub particle_emitters: u64,

    pub particle_requests_unrouted: u64,

    pub particle_births: u64,
    /// Alive bits cleared, summed over ticks.
    pub particle_deaths: u64,
    /// Spawns that produced nothing: a full pool, or an unavailable volume.
    pub particle_drops: u64,
    /// Draws each generator consumed, summed over ticks (the two random streams).
    pub particle_fast_draws: u64,
    pub particle_knuth_draws: u64,

    pub particle_rate_writes: u64,

    pub attached_placements: u64,
}

/// The fifteen [`CommandFamily`] discriminants, in declaration order, so a
/// per-family counter is an array index rather than a map lookup.
pub const FAMILIES: [CommandFamily; 15] = [
    CommandFamily::Script,
    CommandFamily::Inventory,
    CommandFamily::Equipment,
    CommandFamily::Actor,
    CommandFamily::Background,
    CommandFamily::Camera,
    CommandFamily::Fade,
    CommandFamily::Effect,
    CommandFamily::Movie,
    CommandFamily::Audio,
    CommandFamily::Vibration,
    CommandFamily::Message,
    CommandFamily::Person,
    CommandFamily::Battle,
    CommandFamily::CharaPut,
];

/// The index of one family in [`FAMILIES`].
#[must_use]
pub fn family_index(family: CommandFamily) -> usize {
    match family {
        CommandFamily::Script => 0,
        CommandFamily::Inventory => 1,
        CommandFamily::Equipment => 2,
        CommandFamily::Actor => 3,
        CommandFamily::Background => 4,
        CommandFamily::Camera => 5,
        CommandFamily::Fade => 6,
        CommandFamily::Effect => 7,
        CommandFamily::Movie => 8,
        CommandFamily::Audio => 9,
        CommandFamily::Vibration => 10,
        CommandFamily::Message => 11,
        CommandFamily::Person => 12,
        CommandFamily::Battle => 13,
        CommandFamily::CharaPut => 14,
    }
}

/// Counters the report prints.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct WorldStats {
    pub requests_seen: u64,
    /// Requests acknowledged by a consumer. Partial work and the game's no-ops may
    /// acknowledge a request: this is never a completeness score.
    pub requests_executed: u64,
    pub requests_diagnosed: u64,
    pub actors_created: u64,
    pub actors_removed: u64,
    pub animation_switches: u64,
    pub nested_starts_resolved: u64,
    pub nested_starts_unresolved: u64,
    pub condition_bases_answered: u64,

    pub character_parameter_writes: u64,

    pub inventory_operations: u64,
    pub triggers_answered: u64,
    /// Per-[`CommandFamily`] request totals, indexed by [`family_index`]. The
    /// three arrays always sum to the three scalars above, so a report can
    /// state "acknowledged versus diagnosed per family" without a second pass.
    /// Neither count establishes completion.
    pub family_seen: [u64; 15],
    pub family_executed: [u64; 15],
    pub family_diagnosed: [u64; 15],

    pub trigger_answered_by_type: [u64; 16],
    pub trigger_held_by_type: [u64; 16],

    pub trigger_unresolved_by_type: [u64; 16],
}

impl WorldStats {
    /// `(family, seen, executed, diagnosed)` rows, in [`FAMILIES`] order,
    /// omitting families no request reached.
    #[must_use]
    pub fn families(&self) -> Vec<(CommandFamily, u64, u64, u64)> {
        FAMILIES
            .iter()
            .enumerate()
            .filter_map(|(index, family)| {
                let seen = self.family_seen.get(index).copied().unwrap_or(0);
                (seen != 0).then(|| {
                    (
                        *family,
                        seen,
                        self.family_executed.get(index).copied().unwrap_or(0),
                        self.family_diagnosed.get(index).copied().unwrap_or(0),
                    )
                })
            })
            .collect()
    }
}

/// The authoritative world state.
#[derive(Clone)]
pub struct World {
    pub(crate) accuracy_fault: Option<crate::accuracy::UnsupportedBehavior>,
    pub preview_limitations: crate::accuracy::PreviewLimitations,
    pub packing_files: packing_files::PackingFiles,
    pub character_files: crate::character_files::CharacterFiles,
    pub model_resources: crate::model_resources::ModelResources,
    pub tails: tail_effects::TailRuntime,
    pub object_registration: object_registration::ObjectRegistration,
    // These are transient outer-list cursors. A restored session collects
    // fresh membership at the next dispatch.
    scheduled_visuals: Option<Vec<ActorId>>,
    scheduled_focus: bool,
    scheduled_cures: Vec<ActorId>,
    scheduled_hitmarks: usize,
    scheduled_falls: usize,
    scheduled_formation: Option<ActorId>,
    pub equipment_lists: crate::equipment_list::EquipmentSlots<ActorId>,
    pub(crate) equipment_fades: equipment_fade::EquipmentFadeState,
    pub(crate) action_bindings: std::collections::BTreeMap<ActorId, action_files::ActionBinding>,
    pub talk_resources: talk_resources::TalkResources,
    pub script_pause: script_pause::ScriptPauseFloat,
    pub in_game_pause: pause::PauseState,
    #[cfg(feature = "step2-debug")]
    pub debug_runtime: crate::debug_actions::DebugRuntimeState,
    #[cfg(feature = "step2-debug")]
    pub debug_menu: crate::debug_menu::DebugMenuState,
    #[cfg(feature = "step2-debug")]
    pub debug_editors: crate::debug_editors::DebugEditorState,
    /// Host launch choice, not game state: whether the development Select
    /// menu may open and its processing-status overlay may be published.
    /// Checkpoints leave it with the live host session.
    #[cfg(feature = "step2-debug")]
    pub debug_menu_enabled: bool,
    /// Host launch choice, not game state: mod feature `camp-save`, where the
    /// camp's Load row offers Save as well ([`World::set_camp_save`]). Set
    /// before the first Run; checkpoints leave it with the live host session.
    pub(crate) camp_save: bool,
    /// Host launch choice, not game state: mod feature `global-friend-exp`,
    /// the percent of a won battle's EXP that every recruited friend who earned
    /// no award of their own gets, `None` when off ([`World::set_global_friend_exp`]).
    /// Set before the first Run; checkpoints leave it with the live host session.
    pub(crate) global_friend_exp: Option<u32>,
    /// Host window, not game state: how far the shown picture extends past
    /// the camera's own window, across and down ([`World::set_view_extent`]).
    /// Checkpoints leave it with the live host session.
    pub(crate) view_extent: [f32; 2],
    /// Host choice, not game state: Circle confirms and Cross cancels in
    /// windows and menus ([`World::set_confirm_swapped`]). Checkpoints leave
    /// it with the live host session.
    pub(crate) confirm_swapped: bool,
    pub application: application::ApplicationTasks,
    pub game_mode: game_mode::GameMode,
    pub(crate) camp_cursor_layout: Option<Arc<camp_cursor_layout::CampCursorLayout>>,
    /// Other-data block 1 member 9: the per-item u16 key the Items list's
    /// Select sort orders by. Immutable source data, loaded with the camp's
    /// PAF5 geometry.
    pub(crate) camp_item_sort_keys: Option<Arc<[u16]>>,
    pub(crate) card_cursor_layout: Option<Arc<card_cursor_layout::CardCursorLayout>>,
    /// Immutable source Tec costs keyed by (character, style, weapon class),
    /// filled by the Session's asset owner before the camp mode Run.
    pub camp_technique_costs: std::collections::BTreeMap<(u16, u8, u8), [u8; 12]>,
    /// Record byte +4 per key, filled with the costs.
    pub camp_technique_selectors: std::collections::BTreeMap<(u16, u8, u8), u8>,
    /// Camp OtherData 1 member 2, read once by the Session asset owner.
    pub camp_hero_skill_requirements: Option<[[u16; 11]; 4]>,

    pub playtime: Option<crate::playtime::PlayTime>,
    pub build: GameBuild,
    pub event: Option<EventId>,
    pub script: Option<ScriptId>,
    pub policy: PlaybackPolicy,
    /// A persistent profile, checked against the source, cloned at Play. `None`
    /// keeps the path without a profile for callers that do not use
    /// [`crate::session::PlaybackSession::start_seeded`].
    pub session_seed: Option<crate::game_state::ReadySessionSeed>,
    /// Content hash of the immutable seed source description. The equality key is a
    /// complete snapshot because `ReadySessionSeed` deliberately exposes its
    /// source description for profile tooling; direct public mutation must never leave
    /// a stale digest behind.
    seed_provenance_digest: RefCell<Option<SeedProvenanceDigest>>,
    immutable_digest_cache: RefCell<crate::immutable_digest::ImmutableDigestCache>,
    pub limits: WorldLimits,
    pub actors: ActorStore,
    /// The live effect manager; None means no installed owner, not flag-derived effects.
    pub special_effects: Option<special_effects::SpecialEffectCollection>,

    pub(crate) event_leave: crate::event_leave::EventLeaveManager,
    /// Config event flag zero as observed after this Run's script phase.
    event_flag_zero: bool,
    /// The animation stage: the order, the counters and the diagnostic channel.
    /// Every byte of per-actor animation state lives on the actor instead, so a
    /// checkpoint carries it.
    pub animation: AnimationDriver,

    pub loading: loading::LoadingWaits,
    /// The source provider's idle answer; dynamic engine requests remain separate.
    pub storage_queue_idle: Option<bool>,
    /// Whether the source DataCenter model-file queue is idle.
    pub model_reads_idle: Option<bool>,
    pub map: MapState,
    /// The published camera summary, refreshed from [`Self::camera_system`]'s
    /// frame each Run.
    pub camera: CameraState,

    pub system_parameters: system_parameters::SystemParameterState,
    pub camera_system: SessionCamera,

    pub(crate) camera_display_instant: [u64; 4],
    pub messages: MessageState,

    pub debug_text: crate::debug_text::DebugTextState,

    pub pad: pad::PadState,
    /// Calibrated left-stick words kept for the warp window's free cursor.
    pub warp_axis: [i16; 2],
    /// The right-stick words the pad read stores beside them, for system codes
    /// 9 and 10.
    pub right_stick_axis: [i16; 2],

    pub run_input: Option<crate::message::WindowInput>,

    pub talk: TalkState,

    pub faces: crate::face::FaceWorld,
    /// Every emitter, engine and pool of this session, and the two generators
    /// they share. Both seeds are explicit session inputs and arrive through
    /// [`PlaybackPolicy`].
    pub particles: crate::particles::ParticleWorld,

    pub particle_owners: Vec<ParticleOwner>,
    pub map_particle_owner: Option<MapParticleOwner>,
    /// Trees attached to slots 1..3 by map number: their engines run hidden.
    pub staged_particle_owners: Vec<(u32, MapParticleOwner)>,
    pub map_wind: world_wind::MapWindOwner,
    /// The connect dynamics' world lists and the trees registered in them.
    pub dynamics_world: dynamics_world::DynamicsWorldOwner,
    /// One entry per actor whose package has been asked for its own effect
    /// tree, in actor-slot order. An entry with `pack: None` records the ask,
    /// so a package that declares no particle node is never asked twice.
    pub actor_particle_owners: Vec<ActorParticleOwner>,
    /// One entry per parent character whose attached child names a bone. Built
    /// on demand by [`World::attached_placement_stage`] and rebuilt when the
    /// parent's `(disk, selector)` changes. Derived state only: it is rebuilt
    /// from the parent's pose every Run, so it is deliberately outside the
    /// checkpoint.
    pub attach_graphs: Vec<AttachNodeGraph>,
    /// Each actor slot's last posed battle hit hierarchy, reused only while
    /// its inputs are bit-identical. A cache outside the checkpoint.
    pub(crate) hit_pose_memo: Vec<Option<battle_geometry::HitPoseMemo>>,
    /// Occluders per attached map scene and Root shift, built once
    /// (`world/occlusion.rs`). A cache: rebuilt from the provider on demand.
    pub(crate) occluder_cache: Vec<occlusion::OccluderCacheEntry>,
    pub particle_observed_map: Option<u32>,
    pub(crate) particle_observed_tree: Option<(u64, u64)>,
    /// What the Dynamics and Particles stages produced.
    pub subsystems: SubsystemStats,
    pub audio: AudioState,
    pub vibration: crate::vibration::VibrationRuntime,
    pub vibration_sources: vibration::VibrationSources,
    /// Full immutable export of the accepted/staged work cut. External
    /// service handles and endpoints are excluded from World and checkpoints.
    pub bgm_work: Option<crate::bgm_service::BgmFrozenCut>,
    /// The typed audio requests this Run executed, in submission order,
    /// drained by the publication phase. Bounded by
    /// [`WorldLimits::audio_requests`]; a Run past the bound reports itself.
    pub audio_requests: Vec<AudioRequestRecord>,
    pub(crate) audio_camp_settings_opening_order: Option<usize>,
    /// The session generation the requests of this Run belong to. The session
    /// writes it before the Run; a batch carrying a retired generation is what
    /// a playback service refuses after a seek.
    pub audio_generation: u64,
    /// Typed notes the voice channel raised inside the message phase, folded
    /// into diagnostics after the borrow ends.
    audio_notes: Vec<AudioNote>,
    audio_requests_dropped: u64,

    pub movie: MovieManager,
    pub fade: FadeManager<ColorFade>,
    pub dissolve: Option<crate::fade::DissolveFade>,
    pub dissolve_frame: Option<crate::fade::DissolveFrame>,
    pub dissolve_generation: u64,
    /// The last colours the fade manager produced, published each tick.
    pub fade_colors: [Option<[u32; 4]>; 3],

    pub script_sprites: crate::script_sprites::State,

    /// Command 0x68's CDB stores and compiled ordinary copy descriptors,
    /// consumed by the host AA picture, plus the persistence main-loop stores.
    pub global_visual: global_visual::GlobalVisualState,

    pub background_query: fall_ground::BackgroundQueryState,
    /// The hero door-hit check: the map's EVA_DOOR rows and
    /// the hero's last pushed X/Z.
    pub(crate) hero_door_hit: hero_door_hit::HeroDoorHit,

    pub game_speed: f32,
    // Sample speed once per update. Changes from scripts or animation
    // markers take effect on the next update.
    pub(crate) latched_sync: Option<f32>,
    /// Event Skip is running: scenes play with their waits finished at once.
    pub event_skip: bool,
    /// Runs left before Event Skip again plays character waits to their end.
    pub(crate) event_skip_backoff: u32,
    /// Music requests an Event Skip has passed and not yet applied.
    pub(crate) event_skip_music: Vec<AudioRequestKind>,
    /// The held requests are being sent on.
    event_skip_music_flush: bool,
    /// Whether a song plays once (true) or loops, as far as known.
    pub(crate) event_skip_one_shot: std::collections::BTreeMap<u32, bool>,
    /// Per bank: the song last selected during the skip, when it plays once.
    pub(crate) event_skip_selected_once: std::collections::BTreeMap<i32, u32>,

    pub event_file: Option<i32>,
    pub event_file_ready_tick: u64,
    pub script_files: script_files::ScriptFiles,
    /// Persistent game field ownership, including authored script-driven travel.
    pub field_active: bool,
    pub(crate) warp_preparation_owner: Option<crate::map_preloading::WarpOwner>,
    pub field_transition: Option<field_transition_runtime::FieldTransition>,
    pub field_transition_flags: Vec<(u32, bool)>,
    pub field_party_weapon_preloads: [field_transition_runtime::PartyWeaponPreload; 5],

    pub chara_put: Vec<CharaPutRecord>,
    /// Field class2 registration and prepared file182 group metadata.
    pub chara_put_manager: chara_put_groups::FieldManager,

    pub slot_defaults: (u16, u16),

    pub pending_event_value_17: Option<u32>,

    pub pending_event_values: Vec<(i32, u32)>,

    pub pending_script_starts: Vec<PendingScriptStart>,
    pub persons: crate::person::PersonManager,
    pub clock_environment: clock::TimeTransitionEnvironment,
    pub script_environment: script_environment::ScriptEnvironment,
    pub battle_transition: battle_transition::BattleTransition,
    pub battle: battle_runtime::BattleWorld,
    pub experience: crate::experience::State,

    pub(crate) talk_action_running: bool,
    /// The hero's speed-up smoke accumulator (the field task start zeroes it).
    pub(crate) hero_speed_smoke_timer: f32,

    pub pending_rail_arm: bool,

    pub map_script_running: bool,

    pub entry_stand: Option<crate::trigger_entry::EntryStand>,

    pub entry_context: crate::trigger_entry::EntryContext,

    pending_map_wait: Option<TriggerRecord>,

    pub(crate) actor_view: Vec<actor_semantics::ActorView>,
    /// The slot-index walk order one sub-manager stage uses, refilled in place.
    pub(crate) stage_ids: Vec<ActorId>,

    pub(crate) pending_motions: Vec<(ActorId, crate::movement::EzMotionRequest)>,
    pub(crate) pending_move_arrivals: Vec<ActorId>,
    tick: u64,
    diagnostics: Vec<DiagnosticEvent>,
    diagnostics_dropped: u64,
    events: Vec<SessionEvent>,
    events_dropped: u64,
    stats: WorldStats,
    reported_once: Vec<&'static str>,
    reported_keys: Vec<String>,
    /// The family of the request being executed, so [`World::executed`] and
    /// [`World::diagnosed`] can bill it without threading it through every
    /// handler.
    current_family: CommandFamily,
}

enum AttachNode {
    /// The node was found; this is the matrix the object's parent link would
    /// fold under.
    Resolved(crate::dynamics::Matrix),

    NameAbsent,

    NotSearchable,
}

#[derive(Clone)]
struct SeedProvenanceDigest {
    key: Arc<crate::game_state::SeedProvenance>,
    digest: [u8; 32],
}

fn party_select_roster(
    flags: &crate::flags::EventFlags,
    people: &crate::personal::PersonalStore,
) -> Vec<u16> {
    let debug_party_override = flags.get(crate::debug_block::PARTY_SELECT_ALL_FLAG);
    people
        .iter()
        .enumerate()
        .skip(1)
        .filter_map(|(id, person)| {
            (debug_party_override || person.recruited()).then_some(id as u16)
        })
        .collect()
}

fn party_i16(bytes: &[u8], at: usize) -> i32 {
    i32::from(i16::from_le_bytes([bytes[at], bytes[at + 1]]))
}

fn party_i32(bytes: &[u8], at: usize) -> i32 {
    i32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn party_equipped_stat(
    person: &crate::personal::PersonalData,
    items: &lycoris_formats::item_parameters::ItemParameters<'_>,
    kind: u8,
) -> io::Result<i32> {
    for item in person.inventory.entries().filter(|item| item.equipped()) {
        let record = items.record(u32::from(item.item()))?;
        if record.kind() != kind {
            continue;
        }
        return Ok(item_param_value(record.bytes(), kind));
    }
    Ok(0)
}

/// The item parameter value for a record of `kind`:
/// a weapon's attack (word +0x18 bits 11..18) or armour's defense
/// (halfword +0x1A bits 7..14).
fn item_param_value(bytes: &[u8], kind: u8) -> i32 {
    let value = match kind {
        1 => {
            (u32::from_le_bytes([bytes[0x18], bytes[0x19], bytes[0x1a], bytes[0x1b]]) >> 11) & 0xff
        }
        2 => (u32::from(u16::from_le_bytes([bytes[0x1a], bytes[0x1b]])) >> 7) & 0xff,
        _ => 0,
    };
    i32::try_from(value).unwrap_or(0)
}

/// The shop parameter window's inputs for the shop customer.
fn shop_param_facts(
    person: &crate::personal::PersonalData,
    items: &lycoris_formats::item_parameters::ItemParameters<'_>,
    rows: &[crate::message::item_select_window::ItemSelectRow],
) -> io::Result<crate::message::item_select_window::ShopParamFacts> {
    let prefix = person.prefix();
    let life = crate::world::camp_item_use::CampUseLife::from_prefix(prefix);
    let [attack, defense, raw_1c, raw_20] =
        crate::world::camp_item_use::ability_stats(person, items)?;
    let pair = |offset: usize| party_i16(prefix, offset) + party_i16(prefix, offset + 2);
    let mut try_on: Vec<(u16, u8, i32)> = Vec::with_capacity(rows.len());
    for row in rows.iter().filter(|row| row.item != 0) {
        if try_on.iter().any(|(item, ..)| *item == row.item) {
            continue;
        }
        let record = items.record(u32::from(row.item))?;
        let kind = record.kind();
        try_on.push((row.item, kind, item_param_value(record.bytes(), kind)));
    }
    Ok(crate::message::item_select_window::ShopParamFacts {
        hp: life.hp,
        ceiling: life.ceiling(),
        attack,
        defense,
        attack_base: pair(0x14),
        defense_base: pair(0x18),
        raw: [raw_1c, raw_20],
        try_on,
    })
}

fn training_window_session(
    seed: &crate::game_state::ReadySessionSeed,
    live_flags: Option<&crate::flags::EventFlags>,
) -> io::Result<(u8, [u8; crate::message::training_window::LESSONS])> {
    let mut states = [0; crate::message::training_window::LESSONS];
    let character = seed.state.config.current_character();
    let Some(person) = seed.state.people.get(u32::from(character)) else {
        return Ok((0, states));
    };
    let bytes = &seed.resources.item_parameters;
    let items = lycoris_formats::item_parameters::ItemParameters::parse(bytes, bytes.len() / 28)?;
    let mut weapon = 0;
    for item in person.inventory.entries().filter(|entry| entry.equipped()) {
        let record = items.record(u32::from(item.item()))?;
        if record.kind() == 1 {
            let data = record.bytes();
            weapon = ((u16::from_le_bytes([data[0x18], data[0x19]]) >> 7) & 0x0f) as u8;
            break;
        }
    }
    if (1..=4).contains(&weapon) {
        for (lesson, state) in states.iter_mut().enumerate() {
            let base = 1100 + 100 * u32::from(weapon - 1) + 2 * lesson as u32;
            *state = u8::from(live_flags.unwrap_or(&seed.state.flags).get(base))
                | (u8::from(live_flags.unwrap_or(&seed.state.flags).get(base + 1)) << 1);
        }
    }
    Ok((weapon, states))
}
fn party_roster_entry(
    character: u16,
    person: &crate::personal::PersonalData,
    items: &lycoris_formats::item_parameters::ItemParameters<'_>,
    experience_threshold: Option<i32>,
    name_sort: Option<u16>,
    joined_party: bool,
    skill_known: bool,
) -> io::Result<crate::message::camp_windows::PartyRosterEntry> {
    let bytes = person.prefix();
    let level = bytes[0x25];
    let max_limit = party_i32(bytes, 0x0c).max(0);
    let max_hp = party_i32(bytes, 0x04)
        .saturating_add(party_i32(bytes, 0x08))
        .clamp(0, max_limit) as u32;

    let hp = if joined_party {
        party_i32(bytes, 0).max(0) as u32
    } else {
        max_hp
    };
    let strength = party_i16(bytes, 0x14)
        .saturating_add(party_i16(bytes, 0x16))
        .saturating_add(party_equipped_stat(person, items, 1)?)
        .clamp(0, 999) as u32;
    let defense = party_i16(bytes, 0x18)
        .saturating_add(party_i16(bytes, 0x1a))
        .saturating_add(party_equipped_stat(person, items, 2)?)
        .clamp(0, 999) as u32;
    let evasion = party_i16(bytes, 0x1c)
        .saturating_add(party_i16(bytes, 0x1e))
        .clamp(0, 999) as u32;
    let luck = party_i16(bytes, 0x20)
        .saturating_add(party_i16(bytes, 0x22))
        .clamp(0, 999) as u32;
    let total_experience = party_i32(bytes, 0x50);
    let experience_left = if level == 99 {
        0
    } else {
        experience_threshold.map_or(-1, |threshold| threshold.wrapping_sub(total_experience))
    };
    let skill = u16::from(bytes[0x58]);
    Ok(crate::message::camp_windows::PartyRosterEntry {
        info: crate::message::camp_windows::PartyCharacterInfo {
            character,
            level,
            experience_left,
            hp,
            max_hp,
            strength,
            defense,
            evasion,
            luck,
            skill: if (1..=39).contains(&skill) { skill } else { 0 },
            skill_rank: bytes[0x59].min(5),
            skill_known,
            face_variant: person.armor_model(),
        },
        race_sort: (u32::from(bytes[0x55]) << 16) | u32::from(bytes[0x57]),
        name_sort: name_sort.unwrap_or(0),
    })
}

impl World {
    /// Latch a semantic refusal, never a warning-text classification.
    pub(crate) fn refuse_accuracy(&mut self, finding: &str, form: impl Into<String>) {
        let mut fault = crate::accuracy::UnsupportedBehavior::new(finding, form, self.tick);
        fault.script = self.script.map(|script| u32::from(script.0));
        if self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict {
            if self.accuracy_fault.is_none() {
                self.accuracy_fault = Some(fault);
            }
        } else {
            // These callers already have an explicit partial/no-op preview
            // branch. Keep it, but always report the limitation.
            let _ = self
                .accuracy_limitation(fault, "continue with the caller's partial preview result");
        }
    }

    /// Standalone World harness. Its particle-only Knuth starts at zero;
    /// production sessions instead lend the interpreter's explicit RNG state.
    pub fn new(build: GameBuild, policy: PlaybackPolicy) -> Self {
        Self::new_inner(build, policy, false)
    }

    pub(crate) fn new_session(build: GameBuild, policy: PlaybackPolicy) -> Self {
        Self::new_inner(build, policy, true)
    }

    fn new_inner(build: GameBuild, policy: PlaybackPolicy, shared_random: bool) -> Self {
        let widescreen = policy.widescreen;
        let fast_seed = policy.particle_fast_seed;
        let lip_envelope = policy.face_lip_envelope;
        // The two stated clock inputs. Everything else about `WorldClock` —
        // bit 28, bit 29, counter 1 — is the engine's default; a session that
        // owns the config block supplies the whole structure instead.
        let map = MapState {
            world_clock: clock::WorldClock {
                counters: [policy.world_clock_start_ticks.unwrap_or(0), 0],
                running: [policy.world_clock_running, false],
                ..clock::WorldClock::default()
            },
            ..MapState::default()
        };
        Self {
            accuracy_fault: None,
            preview_limitations: Default::default(),
            packing_files: packing_files::PackingFiles::default(),
            character_files: crate::character_files::CharacterFiles::default(),
            model_resources: crate::model_resources::ModelResources::default(),
            tails: tail_effects::TailRuntime::default(),
            object_registration: object_registration::ObjectRegistration::default(),
            scheduled_visuals: None,
            scheduled_focus: true,
            scheduled_cures: Vec::new(),
            scheduled_hitmarks: usize::MAX,
            scheduled_falls: usize::MAX,
            scheduled_formation: None,
            equipment_lists: crate::equipment_list::EquipmentSlots::default(),
            equipment_fades: equipment_fade::EquipmentFadeState::default(),
            action_bindings: std::collections::BTreeMap::new(),
            talk_resources: talk_resources::TalkResources::default(),
            script_pause: script_pause::ScriptPauseFloat::default(),
            in_game_pause: pause::PauseState::default(),
            #[cfg(feature = "step2-debug")]
            debug_runtime: Default::default(),
            #[cfg(feature = "step2-debug")]
            debug_menu: Default::default(),
            #[cfg(feature = "step2-debug")]
            debug_editors: Default::default(),
            #[cfg(feature = "step2-debug")]
            debug_menu_enabled: true,
            camp_save: false,
            global_friend_exp: None,
            view_extent: [1.0; 2],
            confirm_swapped: false,
            application: application::ApplicationTasks::default(),
            game_mode: game_mode::GameMode::default(),
            camp_technique_costs: std::collections::BTreeMap::new(),
            camp_cursor_layout: None,
            camp_item_sort_keys: None,
            card_cursor_layout: None,
            camp_technique_selectors: std::collections::BTreeMap::new(),
            camp_hero_skill_requirements: None,
            playtime: None,
            build,
            event: None,
            script: None,
            policy,
            session_seed: None,
            seed_provenance_digest: RefCell::new(None),
            immutable_digest_cache: RefCell::default(),
            limits: WorldLimits::default(),
            actors: ActorStore::new(),
            special_effects: None,
            event_leave: crate::event_leave::EventLeaveManager::default(),
            event_flag_zero: false,
            animation: AnimationDriver::new(AnimationLimits::default()),
            loading: loading::LoadingWaits::default(),
            storage_queue_idle: None,
            model_reads_idle: None,
            map,
            camera: CameraState {
                widescreen,
                ..CameraState::default()
            },
            system_parameters: system_parameters::SystemParameterState::default(),
            camera_system: SessionCamera::entered(
                crate::world::camera::DisplayOption::from_policy(widescreen),
            ),
            camera_display_instant: [0; 4],
            messages: {
                // Windows start in the launch mode rather than 4:3 until the
                // first per-Run sync of the live configuration bit.
                let mut messages = MessageState::default();
                messages.windows.set_display_mode(widescreen);
                messages
            },
            debug_text: crate::debug_text::DebugTextState::default(),
            pad: pad::PadState::default(),
            warp_axis: [0; 2],
            right_stick_axis: [0; 2],
            run_input: None,
            talk: {
                let mut talk = TalkState::default();
                talk.runtime.config.build = build;
                talk
            },
            // The fast-random seed is one engine-wide word. FaceWorld mirrors the
            // canonical ParticleWorld word only between task phases; both
            // start from the one explicit playback input.
            faces: crate::face::FaceWorld::new(fast_seed, lip_envelope),
            particles: if shared_random {
                crate::particles::ParticleWorld::with_shared_random(fast_seed)
            } else {
                crate::particles::ParticleWorld::new(fast_seed, 0)
            },
            particle_owners: Vec::new(),
            map_particle_owner: None,
            staged_particle_owners: Vec::new(),
            map_wind: world_wind::MapWindOwner::default(),
            dynamics_world: dynamics_world::DynamicsWorldOwner::default(),
            actor_particle_owners: Vec::new(),
            attach_graphs: Vec::new(),
            hit_pose_memo: Vec::new(),
            occluder_cache: Vec::new(),
            particle_observed_map: None,
            particle_observed_tree: None,
            subsystems: SubsystemStats::default(),
            audio: AudioState::default(),
            vibration: crate::vibration::VibrationRuntime::default(),
            vibration_sources: vibration::VibrationSources::default(),
            bgm_work: None,
            audio_requests: Vec::new(),
            audio_camp_settings_opening_order: None,
            audio_generation: 1,
            audio_notes: Vec::new(),
            audio_requests_dropped: 0,
            movie: MovieManager::default(),
            fade: FadeManager::empty(),
            dissolve: None,
            dissolve_frame: None,
            dissolve_generation: 0,
            fade_colors: [None; 3],
            script_sprites: crate::script_sprites::State::default(),
            global_visual: global_visual::GlobalVisualState::default(),
            background_query: fall_ground::BackgroundQueryState::default(),
            hero_door_hit: hero_door_hit::HeroDoorHit::default(),
            game_speed: 1.0,
            latched_sync: None,
            event_skip: false,
            event_skip_backoff: 0,
            event_skip_music: Vec::new(),
            event_skip_music_flush: false,
            event_skip_one_shot: std::collections::BTreeMap::new(),
            event_skip_selected_once: std::collections::BTreeMap::new(),
            event_file: None,
            event_file_ready_tick: 0,
            script_files: script_files::ScriptFiles::default(),
            field_active: false,
            warp_preparation_owner: None,
            field_transition: None,
            field_transition_flags: Vec::new(),
            field_party_weapon_preloads: Default::default(),
            chara_put: Vec::new(),
            chara_put_manager: Default::default(),
            slot_defaults: (0, 0),
            pending_event_value_17: None,
            pending_event_values: Vec::new(),
            pending_script_starts: Vec::new(),
            persons: crate::person::PersonManager::default(),
            clock_environment: Default::default(),
            script_environment: Default::default(),
            battle_transition: Default::default(),
            battle: Default::default(),
            experience: crate::experience::State::default(),
            talk_action_running: false,
            hero_speed_smoke_timer: 0.0,
            pending_rail_arm: false,
            map_script_running: false,
            entry_stand: None,
            entry_context: crate::trigger_entry::EntryContext::default(),
            pending_map_wait: None,
            actor_view: Vec::with_capacity(crate::actors::ACTOR_SLOTS),
            stage_ids: Vec::with_capacity(crate::actors::ACTOR_SLOTS),
            pending_motions: Vec::new(),
            pending_move_arrivals: Vec::new(),
            tick: 0,
            diagnostics: Vec::new(),
            diagnostics_dropped: 0,
            events: Vec::new(),
            events_dropped: 0,
            stats: WorldStats::default(),
            reported_once: Vec::new(),
            reported_keys: Vec::new(),
            current_family: CommandFamily::Script,
        }
    }

    pub fn set_wide_display(&mut self, on: bool) {
        self.set_display_option(self.camera_system.display_option.with_wide_display(on));
    }

    /// The whole configuration byte, for a host that reads a real one.
    pub fn set_display_option(&mut self, option: crate::world::camera::DisplayOption) {
        let widescreen = option.widescreen();
        let changed = self.camera_system.display_option.widescreen() != widescreen;
        self.camera_system.display_option = option;
        // Setting the wide display writes bit 1 into the live config,
        // which normal saves copy and the title reset reads back.
        if let Some(seed) = self.session_seed.as_mut() {
            seed.state.config.set_wide_display(widescreen);
        }
        // Windows created on this Run read the new bit, not the per-Run sync.
        self.messages.windows.set_display_mode(widescreen);
        if changed {
            // Changing the window mode renews every open window.
            self.renew_battle_windows_for_display(widescreen);
        }
    }

    /// The live configuration byte this Run will read.
    #[must_use]
    pub fn display_option(&self) -> crate::world::camera::DisplayOption {
        self.camera_system.display_option
    }

    pub fn install_session_seed(&mut self, mut seed: crate::game_state::ReadySessionSeed) {
        // The live option owns config bit 1.
        let widescreen = self.camera_system.display_option.widescreen();
        seed.state.config.set_wide_display(widescreen);
        // Windows the first Run creates read it before the per-Run sync.
        self.messages.windows.set_display_mode(widescreen);
        self.vibration
            .set_option(seed.state.config.vibration_enabled());
        self.policy.current_character = seed.state.config.current_character();
        self.map.world_clock = seed.state.config.world_clock();
        self.session_seed = Some(seed);
    }

    pub fn sync_session_seed(
        &mut self,
        flags: &crate::flags::EventFlags,
        global_values: [u32; 256],
    ) {
        if let Some(seed) = &mut self.session_seed {
            seed.state.update_script_domains(flags, global_values);
            seed.state.update_world_clock(self.map.world_clock);
            self.policy.current_character = seed.state.config.current_character();
        }
    }

    fn cached_seed_provenance_digest(
        &self,
        seed: &crate::game_state::ReadySessionSeed,
    ) -> [u8; 32] {
        let mut cached = self.seed_provenance_digest.borrow_mut();
        if let Some(cached) = cached.as_ref()
            && cached.key.as_ref() == &seed.provenance
        {
            return cached.digest;
        }
        let digest = seed.provenance.content_digest();
        *cached = Some(SeedProvenanceDigest {
            key: Arc::new(seed.provenance.clone()),
            digest,
        });
        digest
    }

    pub fn seeded_digest(&self, snapshot_digest: String) -> String {
        let mut ownership = lycoris_core::digest::Digest::new();
        ownership.update(b"lycoris-map-ownership-v57\0");
        ownership.update(snapshot_digest.as_bytes());
        // TickSnapshot owns published draw state. Combat decisions
        // remain in the battle owner even before they change a draw packet:
        // private Action/motion state, targets, AI, the finish check and teardown.
        ownership.update(b"native-battle-retained-state-v1\0");
        self.battle
            .fold_digest(&mut |word| ownership.update(&word.to_le_bytes()));
        ownership.update(b"native-object-registration-v1\0");
        self.object_registration
            .fold_digest(&mut |word| ownership.update(&word.to_le_bytes()));
        ownership.update(b"native-experience-results-v1\0");
        self.experience
            .fold_digest(&mut |word| ownership.update(&word.to_le_bytes()));
        ownership.update(b"native-field-chara-put-manager-v1\0");
        self.chara_put_manager
            .fold_digest(&mut |word| ownership.update(&word.to_le_bytes()));
        ownership.update(b"native-field-life-flag-bindings-v1\0");
        ownership.update(&self.chara_put_binding_image());
        ownership.update(b"native-window-pad-v1\0");
        self.messages
            .windows
            .fold_pad_digest(|word| ownership.update(&word.to_le_bytes()));
        if let Some(work) = &self.bgm_work {
            ownership.update(b"native-bgm-work-v2\0");
            // The BGS2 cut freshly hashes every work word into a typed runtime
            // fingerprint. Asset and file checksums remain SHA-256.
            ownership.update_words_le(|word| work.fold_digest(word));
        }
        ownership.update(b"native-rail-state-v1\0");
        self.camera_system
            .fold_rail_digest(&mut |word| ownership.update(&word.to_le_bytes()));
        ownership.update(&[u8::from(self.pending_rail_arm)]);
        ownership.update(b"native-actor-fall-v1\0");
        ownership.update(&(self.actors.iter().count() as u32).to_le_bytes());
        for actor in self.actors.iter() {
            ownership.update(&actor.id.index.to_le_bytes());
            ownership.update(&actor.id.generation.to_le_bytes());
            actor.fold_fall_digest(&mut |word| ownership.update(&word.to_le_bytes()));
            actor
                .billboards
                .fold_particle_digest(&mut |word| ownership.update(&word.to_le_bytes()));
            ownership.update(b"native-script-character-array-v1\0");
            ownership.update(&(actor.script_character_array.len() as u32).to_le_bytes());
            for value in &actor.script_character_array {
                ownership.update(&value.to_le_bytes());
            }
            // Command 0x3A's fix objects, once the first command allocates them.
            if let Some(objects) = &actor.fix_objects {
                ownership.update(b"native-fix-objects-v1\0");
                for object in objects.iter() {
                    object.fold_digest(&mut |word| ownership.update(&word.to_le_bytes()));
                }
            }
            // The root's kept draw flag bits, once any was set.
            if actor.root_draw_flags_6c != 0 {
                ownership.update(b"native-root-draw-flags-v1\0");
                ownership.update(&[actor.root_draw_flags_6c]);
            }
            // Its kept root visibility, once it left the constructor's 1.0.
            if actor.root_visibility_200.to_bits() != 1.0f32.to_bits() {
                ownership.update(b"native-root-visibility-v1\0");
                ownership.update(&actor.root_visibility_200.to_bits().to_le_bytes());
            }
        }
        self.particles
            .fold_emitter_halt_digest(&mut |word| ownership.update(&word.to_le_bytes()));
        self.particles
            .fold_attenuation_digest(&mut |word| ownership.update(&word.to_le_bytes()));
        if let Some(owner) = &self.map_particle_owner {
            owner.fold_camera_digest(&mut |word| ownership.update(&word.to_le_bytes()));
        }
        self.faces
            .fold_suspend_digest(&mut |word| ownership.update(&word.to_le_bytes()));
        self.actors
            .fold_attachment_order_digest(&mut |bytes| ownership.update(bytes));
        if self.map.environment != background_environment::BackgroundEnvironment::default() {
            ownership.update(b"background-environment-v1\0");
            self.map
                .environment
                .fold_digest(&mut |word| ownership.update(&word.to_le_bytes()));
        }
        ownership.update(b"background-global-owners-v1\0");
        ownership.update(b"background-position-vibration-v1\0");
        self.map
            .background_vibration
            .fold_digest(&mut |word| ownership.update(&word.to_le_bytes()));
        ownership.update(&(self.map.background_globals.len() as u32).to_le_bytes());
        for owner in self.map.background_globals.values() {
            owner.fold_digest(&mut |word| ownership.update(&word.to_le_bytes()));
        }
        ownership.update(&self.map.next_load_serial.to_le_bytes());
        ownership.update(&self.map.secondary_animation_halts);
        for slot in self.map.slots.slots() {
            ownership.update(&slot.resource.map_or(0, |r| r.serial).to_le_bytes());
        }
        for resource in &self.map.ready_maps {
            ownership.update(&resource.serial.to_le_bytes());
        }
        if !self.script_environment.is_pristine() {
            ownership.update(b"native-script-scene-environment-v1\0");
            self.script_environment
                .fold_digest(&mut |word| ownership.update(&word.to_le_bytes()));
        }
        let snapshot_digest = ownership.finish_hex();
        use std::sync::{
            OnceLock,
            atomic::{AtomicU64, Ordering},
        };

        static PROBE_ENABLED: OnceLock<bool> = OnceLock::new();
        static PROBE_ROWS: AtomicU64 = AtomicU64::new(0);
        let probe = *PROBE_ENABLED.get_or_init(|| {
            std::env::var_os("LYCORIS_PUBLICATION_PROBE").is_some_and(|value| value != "0")
        }) && PROBE_ROWS
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |rows| {
                (rows < 4_096).then_some(rows + 1)
            })
            .is_ok();
        let mut cursor = probe.then(std::time::Instant::now);
        let base = if let Some(seed) = &self.session_seed {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-playback-digest-with-seed-v1\0");
            hasher.update(&[u8::from(self.special_effects.is_some())]);
            if let Some(effects) = &self.special_effects {
                effects.fold_digest(&mut hasher);
            }
            hasher.update(snapshot_digest.as_bytes());
            let provenance_digest = self.cached_seed_provenance_digest(seed);
            seed.fold_digest_with_provenance_digest(&mut hasher, &provenance_digest);
            hasher.finish_hex()
        } else {
            snapshot_digest
        };
        let base = if self.in_game_pause.is_pristine() {
            base
        } else {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-native-pause-v1\0");
            hasher.update(base.as_bytes());
            self.in_game_pause
                .fold_digest(&mut |word| hasher.update(&word.to_le_bytes()));
            hasher.finish_hex()
        };
        #[cfg(feature = "step2-debug")]
        let base = if self.debug_runtime.is_pristine()
            && self.debug_menu.is_pristine()
            && self.debug_editors.is_pristine()
        {
            base
        } else {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-step2-debug-v1\0");
            hasher.update(base.as_bytes());
            self.debug_runtime
                .fold_digest(&mut |word| hasher.update(&word.to_le_bytes()));
            self.debug_menu
                .fold_digest(&mut |word| hasher.update(&word.to_le_bytes()));
            self.debug_editors
                .fold_digest(&mut |word| hasher.update(&word.to_le_bytes()));
            hasher.finish_hex()
        };
        let base = if self.actors.iter().any(|actor| {
            actor.anim.play_speed().to_bits() != 1.0f32.to_bits()
                || actor.animation.field_lasting.is_some()
        }) {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p09-live-main-speed-v1\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                hasher.update(&actor.id.index.to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                hasher.update(&actor.anim.play_speed().to_bits().to_le_bytes());
                hasher.update(&[u8::from(actor.animation.field_lasting.is_some())]);
                if let Some(lasting) = actor.animation.field_lasting {
                    hasher.update(&lasting.request.play_speed.to_bits().to_le_bytes());
                }
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self
            .actors
            .iter()
            .any(|actor| actor.anim.running().is_some() || actor.anim.differ_defaults() != 3)
        {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p09-differ-control-v1\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                hasher.update(&actor.id.index.to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                hasher.update(&[
                    actor.anim.differ_defaults(),
                    u8::from(actor.anim.running().is_some()),
                ]);
                if let Some(block) = actor.anim.running() {
                    hasher.update(&block.behaviour.to_le_bytes());
                }
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self.actors.iter().any(|actor| actor.anim.frame_pending()) {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p09-frame-request-v1\0");
            hasher.update(base.as_bytes());
            for actor in self
                .actors
                .iter()
                .filter(|actor| actor.anim.frame_pending())
            {
                hasher.update(&actor.id.index.to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                hasher.update(&actor.anim.counter().to_bits().to_le_bytes());
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self.actors.iter().any(|actor| {
            actor.animation.direct_motion_count != 0 || actor.animation.motion_status != 0
        }) {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p09-motion-switch-status-v1\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                hasher.update(&actor.id.index.to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                hasher.update(&actor.animation.direct_motion_count.to_le_bytes());
                hasher.update(&[actor.animation.motion_status]);
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self.actors.iter().any(|actor| {
            actor
                .animation
                .root_rotation_state()
                .iter()
                .any(Option::is_some)
        }) {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p09-root-rotation-v1\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                hasher.update(&actor.id.index.to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                for quaternion in actor.animation.root_rotation_state() {
                    hasher.update(&[u8::from(quaternion.is_some())]);
                    if let Some(quaternion) = quaternion {
                        for lane in quaternion {
                            hasher.update(&lane.to_bits().to_le_bytes());
                        }
                    }
                }
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self.actors.iter().any(|actor| {
            let (position, rotation) = actor.animation.raw_proxy_differential();
            position
                .into_iter()
                .chain(rotation)
                .any(|lane| lane.to_bits() != 0)
                || actor.animation.stored_proxy_values().0.is_some()
                || actor.animation.stored_proxy_values().1.is_some()
        }) {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p09-raw-differential-v1\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                hasher.update(&actor.id.index.to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                let (position, rotation) = actor.animation.raw_proxy_differential();
                for lane in position.into_iter().chain(rotation) {
                    hasher.update(&lane.to_bits().to_le_bytes());
                }
                let (stored_position, stored_posture) = actor.animation.stored_proxy_values();
                hasher.update(&[u8::from(stored_position.is_some())]);
                if let Some(stored_position) = stored_position {
                    for lane in stored_position {
                        hasher.update(&lane.to_bits().to_le_bytes());
                    }
                }
                hasher.update(&[u8::from(stored_posture.is_some())]);
                if let Some(stored_posture) = stored_posture {
                    for lane in stored_posture {
                        hasher.update(&lane.to_bits().to_le_bytes());
                    }
                }
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self.actors.iter().any(|actor| actor.anim.has_context()) {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p09-animation-context-v1\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                hasher.update(&actor.id.index.to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                actor
                    .anim
                    .fold_context_digest(|word| hasher.update(&word.to_le_bytes()));
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self
            .actors
            .iter()
            .any(|actor| actor.auto_rate.has_object_state())
        {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p09-object-auto-rate-v1\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                hasher.update(&actor.id.index.to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                actor
                    .auto_rate
                    .fold_named_digest(|word| hasher.update(&word.to_le_bytes()));
            }
            hasher.finish_hex()
        } else {
            base
        };
        // The manager caches its last Scale write, while the hierarchy owns
        // the final scale. SAF can subsequently write that same object
        // without changing the AutoRate row. Fold both kept values.
        let base = if self
            .actors
            .iter()
            .any(|actor| !actor.auto_rate.node_scales().is_empty())
        {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p09-object-scale-applied-v1\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                hasher.update(&actor.id.index.to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                hasher.update(&(actor.auto_rate.node_scales().len() as u32).to_le_bytes());
                for row in actor.auto_rate.node_scales() {
                    hasher.update(&row.node.to_le_bytes());
                    let value = actor.animation.node_scale(row.node);
                    hasher.update(&[u8::from(value.is_some())]);
                    if let Some(value) = value {
                        for lane in value {
                            hasher.update(&lane.to_bits().to_le_bytes());
                        }
                    }
                }
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = p10_digest::digest(&self.actors, base);
        let base = if !self.tails.is_pristine() {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-native-tail-v1\0");
            hasher.update(base.as_bytes());
            self.tails
                .fold_digest(&mut |word| hasher.update(&word.to_le_bytes()));
            hasher.finish_hex()
        } else {
            base
        };
        let base = {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-character-ground-history-v1\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                hasher.update(&actor.id.index.to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                hasher.update(&[
                    actor.ground_airborne_mask,
                    actor.ground_effect_warmup,
                    u8::from(actor.ground_navigator_pulse),
                    u8::from(actor.ground_effect_enabled),
                    u8::from(actor.floor.touched),
                ]);
                hasher.update(&[u8::from(actor.ground_water.is_some())]);
                if let Some(water) = actor.ground_water {
                    water.fold_digest(&mut |word| hasher.update(&word.to_le_bytes()));
                }
            }
            hasher.finish_hex()
        };
        let base = if self.hero_speed_smoke_timer.to_bits() != 0 {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-hero-speed-smoke-v1 ");
            hasher.update(base.as_bytes());
            hasher.update(&self.hero_speed_smoke_timer.to_bits().to_le_bytes());
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self.actors.iter().any(|actor| actor.status_bit1) {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p09-character-status-bit1-v1\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                hasher.update(&actor.id.index.to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                hasher.update(&[u8::from(actor.status_bit1)]);
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self
            .particles
            .engines
            .iter()
            .any(|engine| engine.drawn_count != 0)
        {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p09-particle-drawn-count-v1\0");
            hasher.update(base.as_bytes());
            for (index, engine) in self.particles.engines.iter().enumerate() {
                hasher.update(&(index as u32).to_le_bytes());
                hasher.update(&engine.drawn_count.to_le_bytes());
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self.particles.engines.iter().any(|engine| {
            engine
                .emitters
                .first()
                .and_then(|&emitter| self.particles.emitters.get(emitter))
                .is_some_and(|emitter| {
                    engine.life_param.to_bits() != emitter.parameters.life_param.to_bits()
                })
        }) {
            // SAF value type 90 mutates the pool's life threshold without changing
            // its constructing emitter. A checkpoint/restored world must
            // distinguish that latent death-test state before any element dies.
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p12-particle-pool-life-param-v1\0");
            hasher.update(base.as_bytes());
            for (index, engine) in self.particles.engines.iter().enumerate() {
                hasher.update(&(index as u32).to_le_bytes());
                hasher.update(&engine.life_param.to_bits().to_le_bytes());
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self
            .actor_particle_owners
            .iter()
            .any(|owner| owner.particle_tree_refused)
        {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p09-particle-tree-refusal-v1\0");
            hasher.update(base.as_bytes());
            for owner in &self.actor_particle_owners {
                hasher.update(&owner.actor.index.to_le_bytes());
                hasher.update(&owner.actor.generation.to_le_bytes());
                hasher.update(&[u8::from(owner.particle_tree_refused)]);
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self
            .actors
            .iter()
            .any(|actor| actor.animation.publication_flags_91.raw() != 3)
        {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p09-publication-flag91-v1\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                hasher.update(&actor.id.index.to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                hasher.update(&[actor.animation.publication_flags_91.raw()]);
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self
            .actors
            .iter()
            .any(|actor| actor.animation.modifiers != Default::default())
        {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p09-live-modifiers-v1\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                hasher.update(&actor.id.index.to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                actor
                    .animation
                    .modifiers
                    .fold_digest(&mut |word| hasher.update(&word.to_le_bytes()));
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self
            .actors
            .iter()
            .any(|actor| actor.animation.texture_modifiers != Default::default())
        {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p09-texture-modifiers-v1\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                hasher.update(&actor.id.index.to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                actor
                    .animation
                    .texture_modifiers
                    .fold_digest(&mut |word| hasher.update(&word.to_le_bytes()));
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self
            .actors
            .iter()
            .any(|actor| actor.animation.collision_fields != Default::default())
        {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p09-collision-fields-v1\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                hasher.update(&actor.id.index.to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                actor
                    .animation
                    .collision_fields
                    .fold_digest(&mut |word| hasher.update(&word.to_le_bytes()));
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self.actors.iter().any(|actor| {
            actor
                .dynamics
                .as_ref()
                .is_some_and(|bound| bound.rig.friction_written())
        }) {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p12-live-collider-friction-v1\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                hasher.update(&actor.id.index.to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                if let Some(bound) = actor.dynamics.as_ref() {
                    hasher.update(&[u8::from(bound.rig.friction_written())]);
                    if bound.rig.friction_written() {
                        bound
                            .rig
                            .fold_friction_digest(|word| hasher.update(&word.to_le_bytes()));
                    }
                } else {
                    hasher.update(&[0]);
                }
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self
            .actors
            .iter()
            .any(|actor| actor.walking_distance.to_bits() != 0)
        {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p24-walking-distance-v1\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                hasher.update(&actor.id.index.to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                hasher.update(&actor.walking_distance.to_bits().to_le_bytes());
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self.actors.iter().any(|actor| {
            actor
                .attributes
                .is_some_and(|facts| facts.weight_index != 0 || facts.ground_sound_flags != 0)
        }) {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-combat-rcad-weight-sound-v1\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                hasher.update(&actor.id.index.to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                if let Some(facts) = actor.attributes {
                    hasher.update(&[1, facts.weight_index, facts.ground_sound_flags]);
                } else {
                    hasher.update(&[0]);
                }
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self
            .actors
            .iter()
            .any(|actor| actor.interaction_bounds.is_some())
        {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-combat-rcad-interaction-bounds-v1\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                hasher.update(&actor.id.index.to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                if let Some(bounds) = actor.interaction_bounds {
                    hasher.update(&[1]);
                    for lane in [
                        bounds.radius,
                        bounds.min_y,
                        bounds.max_y,
                        bounds.offset_x,
                        bounds.offset_z,
                    ] {
                        hasher.update(&lane.to_bits().to_le_bytes());
                    }
                } else {
                    hasher.update(&[0]);
                }
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self
            .actors
            .iter()
            .any(|actor| actor.animation_speed_from_differ.rate.to_bits() != 0)
        {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p09-speed-from-differ-v1\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                hasher.update(&actor.id.index.to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                actor
                    .animation_speed_from_differ
                    .fold_digest(|word| hasher.update(&word.to_le_bytes()));
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self.actors.iter().any(|actor| {
            actor.animation.field_deferred.is_some()
                || actor.animation.motion_active_slot != 0
                || actor.animation.motion_processor.is_some()
        }) {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p09-deferred-request-v2\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                hasher.update(&actor.id.index.to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                hasher.update(&[
                    actor.animation.motion_active_slot,
                    actor
                        .animation
                        .motion_processor
                        .map_or(0, |processor| processor as u8 + 1),
                    u8::from(actor.animation.field_deferred.is_some()),
                ]);
                if let Some((priority, row)) = actor.animation.field_deferred {
                    hasher.update(&[
                        priority,
                        row.request.request,
                        row.request.flags,
                        row.resolution.processor as u8,
                        row.resolution.motion,
                        row.resolution.group,
                        row.resolution.slot,
                    ]);
                    hasher.update(&row.resolution.index.to_le_bytes());
                    hasher.update(&row.resolution.set.to_le_bytes());
                    hasher.update(&row.request.play_speed.to_bits().to_le_bytes());
                    for value in [row.request.pending_blend, row.pending_blend] {
                        hasher.update(&[u8::from(value.is_some())]);
                        if let Some(value) = value {
                            hasher.update(&value.to_bits().to_le_bytes());
                        }
                    }
                }
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self.actors.iter().any(|actor| {
            actor.animation.motion_speed.fall.to_bits() != 0
                || actor.animation.motion_speed.restore.to_bits() != 0
                || actor.animation.motion_speed.applied
        }) {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p09-motion-speed-v1\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                hasher.update(&actor.id.index.to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                let speed = actor.animation.motion_speed;
                hasher.update(&speed.fall.to_bits().to_le_bytes());
                hasher.update(&speed.restore.to_bits().to_le_bytes());
                hasher.update(&[u8::from(speed.applied)]);
            }
            hasher.finish_hex()
        } else {
            base
        };
        let finish_mask = crate::complement::running_flags::SCRIPT_ACTIVE
            | crate::complement::running_flags::FINISHED;
        let base = if self
            .actors
            .iter()
            .any(|actor| actor.anim.flags() & finish_mask != 0)
        {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p09-script-finish-flags-v1\0");
            hasher.update(base.as_bytes());
            for actor in self
                .actors
                .iter()
                .filter(|actor| actor.anim.flags() & finish_mask != 0)
            {
                hasher.update(&actor.id.index.to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                hasher.update(&[actor.anim.flags() & finish_mask]);
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if !self.application.is_pristine() || !self.game_mode.is_pristine() {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p25-application-v1\0");
            hasher.update(base.as_bytes());
            self.application
                .fold_digest(&mut |word| hasher.update(&word.to_le_bytes()));
            self.game_mode
                .fold_digest(&mut |word| hasher.update(&word.to_le_bytes()));
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self.camp_cursor_layout.is_some() || self.card_cursor_layout.is_some() {
            // Loaded geometry survives window retirement and determines
            // first-opening cursor work. Hash source content, never Arc identity.
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-native-cursor-geometry-v1\0");
            hasher.update(base.as_bytes());
            hasher.update(&[u8::from(self.camp_cursor_layout.is_some())]);
            if let Some(layout) = &self.camp_cursor_layout {
                hasher.update(layout.source_digest());
            }
            hasher.update(&[u8::from(self.card_cursor_layout.is_some())]);
            if let Some(layout) = &self.card_cursor_layout {
                hasher.update(layout.source_digest());
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if let Some(clock) = self.playtime {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p26-playtime-v1\0");
            hasher.update(base.as_bytes());
            clock.fold_digest(|word| hasher.update(&word.to_le_bytes()));
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self.actors.iter().any(|a| a.run_priority != 0) {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p24-character-run-priority-v1\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                hasher.update(&actor.id.index.to_le_bytes());
                hasher.update(&actor.run_priority.to_le_bytes());
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self.actors.manager_run_active() {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p24-active-manager-run-v1\0");
            hasher.update(base.as_bytes());
            self.actors
                .fold_manager_run_digest(&mut |bytes| hasher.update(bytes));
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self.equipment_fades.is_pristine() {
            base
        } else {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p24-equipment-fades-v1\0");
            hasher.update(base.as_bytes());
            self.equipment_fades
                .fold_digest(&mut |bytes| hasher.update(bytes));
            hasher.finish_hex()
        };
        let base = if self.equipment_lists.is_pristine() {
            base
        } else {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p24-equipment-lists-v1\0");
            hasher.update(base.as_bytes());
            self.equipment_lists
                .fold_digest(&mut |bytes| hasher.update(bytes));
            hasher.finish_hex()
        };
        let base = if self.field_transition.is_some()
            || !self.field_transition_flags.is_empty()
            || self
                .field_party_weapon_preloads
                .iter()
                .any(|slot| *slot != Default::default())
        {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-field-transition-v1\0");
            hasher.update(base.as_bytes());
            hasher.update(&[u8::from(self.field_transition.is_some())]);
            if let Some(t) = self.field_transition {
                hasher.update(&[
                    t.state,
                    t.fade_seen_held as u8,
                    t.attach_data_held as u8,
                    t.staged_map.is_some() as u8,
                ]);
                hasher.update(&t.staged_map.unwrap_or(0).to_le_bytes());
            }
            hasher.update(&(self.field_transition_flags.len() as u64).to_le_bytes());
            for (flag, value) in &self.field_transition_flags {
                hasher.update(&flag.to_le_bytes());
                hasher.update(&[*value as u8]);
            }
            for slot in &self.field_party_weapon_preloads {
                hasher.update(&slot.character.to_le_bytes());
                for weapon in slot.weapons {
                    hasher.update(&weapon.to_le_bytes());
                }
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self.model_resources.is_pristine()
            && !self
                .map
                .transition
                .is_some_and(|transition| transition.saved_model_fast)
            && !self
                .actors
                .iter()
                .any(|actor| actor.shared_model_load.is_some())
        {
            base
        } else {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p24-model-resources-content-v2\0");
            hasher.update(base.as_bytes());
            self.model_resources.fold_content_digest(
                &mut |bytes| hasher.update(bytes),
                &mut self.immutable_digest_cache.borrow_mut(),
            );
            hasher.update(&[self.map.transition.is_some_and(|t| t.saved_model_fast) as u8]);
            for actor in self.actors.iter() {
                if let Some(pending) = actor.shared_model_load {
                    hasher.update(&actor.id.index.to_le_bytes());
                    hasher.update(&actor.id.generation.to_le_bytes());
                    hasher.update(&pending.to_le_bytes());
                }
            }
            hasher.finish_hex()
        };
        let base = if self.packing_files.is_pristine()
            && self.character_files.is_pristine()
            && self.action_bindings.is_empty()
            && self.talk_resources.is_pristine()
            && self.script_pause.bits() == 0
        {
            base
        } else {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p04-resources-v1\0");
            hasher.update(base.as_bytes());
            self.packing_files
                .fold_digest(&mut |word| hasher.update(&word.to_le_bytes()));
            self.character_files
                .fold_digest(&mut |word| hasher.update(&word.to_le_bytes()));
            for (id, binding) in &self.action_bindings {
                for word in [
                    u32::from(id.index),
                    id.generation,
                    u32::from(binding.key.character),
                    u32::from(binding.key.list),
                    u32::from(binding.pending),
                ] {
                    hasher.update(&word.to_le_bytes());
                }
            }
            self.talk_resources
                .fold_digest(&mut |word| hasher.update(&word.to_le_bytes()));
            hasher.update(&self.script_pause.bits().to_le_bytes());
            hasher.finish_hex()
        };
        let base = if self
            .actors
            .iter()
            .any(|actor| actor.animation.colours.is_some())
        {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p09-model-colours-v1\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                if let Some(state) = &actor.animation.colours {
                    hasher.update(&u32::from(actor.id.index).to_le_bytes());
                    hasher.update(&actor.id.generation.to_le_bytes());
                    state.fold_digest(&mut |word| hasher.update(&word.to_le_bytes()));
                    actor
                        .animation
                        .applied
                        .fold_object_digest(&mut |word| hasher.update(&word.to_le_bytes()));
                    actor
                        .animation
                        .complement
                        .fold_capture_digest(&mut |word| hasher.update(&word.to_le_bytes()));
                }
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self
            .actors
            .iter()
            .any(|actor| actor.animation.renderer_constructors.is_some())
        {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-renderer-constructor-v1\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                if let Some(birth) = actor.animation.renderer_constructors {
                    for word in [
                        u32::from(actor.id.index),
                        actor.id.generation,
                        u32::from(birth.flags_59d),
                        u32::from(birth.force_shadow_volume),
                    ] {
                        hasher.update(&word.to_le_bytes());
                    }
                }
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self
            .actors
            .iter()
            .any(|actor| actor.animation.main_pose.clip().is_some())
        {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p09-main-sample-v1\0");
            hasher.update(base.as_bytes());
            for actor in self
                .actors
                .iter()
                .filter(|actor| actor.animation.main_pose.clip().is_some())
            {
                hasher.update(&u32::from(actor.id.index).to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                actor
                    .animation
                    .main_pose
                    .fold_sample_digest(&mut |word| hasher.update(&word.to_le_bytes()));
            }
            hasher.finish_hex()
        } else {
            base
        };
        // SAF value type 26 changes model topology and persists after its clip
        // stops. Fold that live applied state for ordinary actors too, not only
        // for clones.
        let base = if self
            .actors
            .iter()
            .any(|actor| actor.animation.applied.link_candidates().next().is_some())
        {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p12-live-link-parent-v1\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                if actor.animation.applied.link_candidates().next().is_none() {
                    continue;
                }
                hasher.update(&u32::from(actor.id.index).to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                for (ordinal, node, candidates) in actor.animation.applied.link_candidates() {
                    hasher.update(&(ordinal as u32).to_le_bytes());
                    hasher.update(&node);
                    hasher.update(&(candidates.len() as u32).to_le_bytes());
                    for name in candidates {
                        hasher.update(name);
                    }
                }
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self
            .actors
            .iter()
            .any(|actor| actor.animation.clone_controller_serials.is_some())
        {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p09-clone-controllers-v1\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                if let Some((main, sub)) = actor.animation.clone_controller_serials {
                    hasher.update(&u32::from(actor.id.index).to_le_bytes());
                    hasher.update(&actor.id.generation.to_le_bytes());
                    hasher.update(&main.to_le_bytes());
                    hasher.update(&sub.to_le_bytes());
                    actor
                        .animation
                        .sub_pose
                        .fold_sample_digest(&mut |word| hasher.update(&word.to_le_bytes()));
                    actor
                        .animation
                        .applied
                        .fold_state_digest(&mut |word| hasher.update(&word.to_le_bytes()));
                }
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self.actors.iter().any(|actor| {
            actor.animation.clone_source.is_some() || actor.animation.clone_next.is_some()
        }) {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p09-animation-clone-links-v1\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                hasher.update(&u32::from(actor.id.index).to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                for link in [actor.animation.clone_source, actor.animation.clone_next] {
                    hasher.update(&[u8::from(link.is_some())]);
                    if let Some(id) = link {
                        hasher.update(&u32::from(id.index).to_le_bytes());
                        hasher.update(&id.generation.to_le_bytes());
                    }
                }
            }
            hasher.finish_hex()
        } else {
            base
        };
        let loaded_source_started = probe.then(std::time::Instant::now);
        let mut loaded_source_bytes = 0usize;
        let base = if self
            .actors
            .iter()
            .any(|actor| actor.animation.loaded_sources.iter().any(Option::is_some))
        {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p09-loaded-animation-sources-content-v2\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                hasher.update(&u32::from(actor.id.index).to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                for source in &actor.animation.loaded_sources {
                    hasher.update(&[u8::from(source.is_some())]);
                    if let Some(source) = source {
                        if probe {
                            loaded_source_bytes += source.len();
                        }
                        hasher.update(&(source.len() as u64).to_le_bytes());
                        hasher.update(&self.immutable_digest_cache.borrow_mut().digest(source));
                    }
                }
            }
            hasher.finish_hex()
        } else {
            base
        };
        let loaded_source_us = loaded_source_started.map_or(0, |t| t.elapsed().as_micros());
        let precreated_source_started = probe.then(std::time::Instant::now);
        let base = if self.actors.iter().any(|actor| {
            actor
                .animation
                .precreated_sources
                .iter()
                .any(Option::is_some)
        }) {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p09-precreated-sources-content-v2\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                hasher.update(&u32::from(actor.id.index).to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                for table in &actor.animation.precreated_sources {
                    hasher.update(&[u8::from(table.is_some())]);
                    if let Some(table) = table {
                        table.fold_content_digest(
                            &mut hasher,
                            &mut self.immutable_digest_cache.borrow_mut(),
                        );
                    }
                }
            }
            hasher.finish_hex()
        } else {
            base
        };
        let precreated_source_us = precreated_source_started.map_or(0, |t| t.elapsed().as_micros());
        let base = if self
            .actors
            .iter()
            .any(|actor| actor.movement.has_special_state())
        {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p07-special-movement-v1\0");
            hasher.update(base.as_bytes());
            for actor in self
                .actors
                .iter()
                .filter(|actor| actor.movement.has_special_state())
            {
                hasher.update(&u32::from(actor.id.index).to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                actor
                    .movement
                    .fold_special_digest(&mut |word| hasher.update(&word.to_le_bytes()));
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if !self.messages.windows.card_cursors().is_empty() {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-card-cursors-v1\0");
            hasher.update(base.as_bytes());
            for owner in self.messages.windows.card_cursors() {
                owner.fold_digest(&mut |word| hasher.update(&word.to_le_bytes()));
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if let Some(cursor) = self.messages.windows.dictionary_cursor_state() {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-dictionary-cursor-v1\0");
            hasher.update(base.as_bytes());
            cursor.fold_digest(&mut |word| hasher.update(&word.to_le_bytes()));
            hasher.finish_hex()
        } else {
            base
        };
        let base = if let Some(window) = self.messages.windows.message_box_cursor_state() {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-message-box-cursor-v1\0");
            hasher.update(base.as_bytes());
            window.fold_cursor_digest(&mut |word| hasher.update(&word.to_le_bytes()));
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self.messages.windows.save_load_digest_active() {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-save-load-window-v1\0");
            hasher.update(base.as_bytes());
            self.messages
                .windows
                .fold_save_load_digest(|word| hasher.update(&word.to_le_bytes()));
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self.messages.windows.warp_digest_active() {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p16-warp-v3\0");
            hasher.update(base.as_bytes());
            self.messages
                .windows
                .fold_warp_digest(|word| hasher.update(&word.to_le_bytes()));
            if self.warp_axis != [0; 2] {
                for axis in self.warp_axis {
                    hasher.update(&axis.to_le_bytes());
                }
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if let Some(window) =
            self.messages
                .windows
                .get(20)
                .and_then(|process| match &process.state {
                    crate::message::window::WindowProcessState::CampStyle(window) => Some(window),
                    _ => None,
                }) {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p05-party-v1\0");
            hasher.update(base.as_bytes());
            window.fold_event_party_digest(|word| hasher.update(&word.to_le_bytes()));
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self.persons.initialized || self.talk_action_running {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p06-person-v1\0");
            hasher.update(base.as_bytes());
            hasher.update(&[
                u8::from(self.persons.initialized),
                u8::from(self.talk_action_running),
            ]);
            for person in &self.persons.people {
                hasher.update(&person.number.to_le_bytes());
                hasher.update(&person.phase.to_le_bytes());
                hasher.update(&person.map.to_le_bytes());
                hasher.update(&person.flags);
                hasher.update(&[person.priority, person.attributes]);
                for word in person.includes {
                    hasher.update(&word.to_le_bytes());
                }
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if let Some(idle) = self.storage_queue_idle {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-storage-queue-owner-v1\0");
            hasher.update(base.as_bytes());
            hasher.update(&[u8::from(idle)]);
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self.model_reads_idle.is_some()
            || self
                .actors
                .iter()
                .any(|actor| actor.model_load != crate::actors::ModelLoadState::Idle)
        {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-model-read-owner-v1\0");
            hasher.update(base.as_bytes());
            hasher.update(&[self
                .model_reads_idle
                .map_or(0, |idle| if idle { 2 } else { 1 })]);
            for actor in self.actors.iter() {
                hasher.update(&actor.id.index.to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                hasher.update(&[match actor.model_load {
                    crate::actors::ModelLoadState::Idle => 0,
                    crate::actors::ModelLoadState::Requested => 1,
                    crate::actors::ModelLoadState::SourceReady => 2,
                    crate::actors::ModelLoadState::Unowned => 3,
                }]);
            }
            hasher.finish_hex()
        } else {
            base
        };
        let system5 = self.battle_transition.script_system_parameter_5();
        let finish_known = self
            .battle_transition
            .script_condition_finish_word()
            .is_some();
        let base = if self.system_parameters.app_flags_177() == 0
            && system5.is_none()
            && !finish_known
            && !self.battle_transition.native_reset_parameter_ready
        {
            base
        } else {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-p02-system-state-v1\0");
            hasher.update(base.as_bytes());
            hasher.update(&[
                self.system_parameters.app_flags_177(),
                system5.map_or(0, |v| v as u8 + 1),
                u8::from(finish_known),
                u8::from(self.battle_transition.native_reset_parameter_ready),
            ]);
            hasher.finish_hex()
        };
        let base = if self.battle_transition.has_preparation_state() {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-battle-preparation-v1\0");
            hasher.update(base.as_bytes());
            self.battle_transition
                .fold_digest(|word| hasher.update(&word.to_le_bytes()));
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self.battle.runtime.is_some() {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-native-combat-v1\0");
            hasher.update(base.as_bytes());
            self.battle
                .fold_digest(&mut |word| hasher.update(&word.to_le_bytes()));
            hasher.finish_hex()
        } else {
            base
        };
        let seed_fold_us = cursor.map_or(0, |started| started.elapsed().as_micros());
        cursor = probe.then(std::time::Instant::now);
        let sprites_pristine = self.script_sprites.is_pristine();
        let base = if sprites_pristine {
            base
        } else {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-playback-script-sprites-v1\0");
            hasher.update(base.as_bytes());
            self.script_sprites
                .fold_digest(|word| hasher.update(&word.to_le_bytes()));
            hasher.finish_hex()
        };
        let script_sprites_us = cursor.map_or(0, |started| started.elapsed().as_micros());
        let base = if self.global_visual.is_pristine() {
            base
        } else {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-global-visual-cdb-v1\0");
            hasher.update(base.as_bytes());
            self.global_visual
                .fold_digest(|word| hasher.update(&word.to_le_bytes()));
            hasher.finish_hex()
        };
        let base = if self.background_query.is_pristine() {
            base
        } else {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-native-background-query-v1\0");
            hasher.update(base.as_bytes());
            self.background_query
                .fold_digest(|word| hasher.update(&word.to_le_bytes()));
            hasher.finish_hex()
        };
        let base = if self.actors.iter().any(|actor| {
            actor.animation.field_pending_stop.is_some()
                || actor.animation.field_switch_countdown != 0
        }) {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-playtest2-field-stop-v1\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                hasher.update(&actor.id.index.to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                hasher.update(&[
                    actor.animation.field_switch_countdown,
                    u8::from(actor.animation.field_pending_stop.is_some()),
                ]);
                if let Some(pending) = actor.animation.field_pending_stop {
                    hasher.update(&[
                        pending.plan.row.start_motion,
                        pending.plan.row.blend_flags,
                        pending.plan.row.blend_frames,
                        pending.plan.group,
                        pending.request_flags,
                    ]);
                }
            }
            hasher.finish_hex()
        } else {
            base
        };
        let base = if self.actors.iter().any(|actor| {
            actor.animation.battle_pending_transition.is_some()
                || actor.animation.battle_switch_countdown != 0
        }) {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-native-battle-transition-v1\0");
            hasher.update(base.as_bytes());
            for actor in self.actors.iter() {
                hasher.update(&actor.id.index.to_le_bytes());
                hasher.update(&actor.id.generation.to_le_bytes());
                hasher.update(&[
                    actor.animation.battle_switch_countdown,
                    u8::from(actor.animation.battle_pending_transition.is_some()),
                ]);
                if let Some(pending) = actor.animation.battle_pending_transition {
                    hasher.update(&[
                        pending.plan.row.start_motion,
                        pending.plan.row.blend_flags,
                        pending.plan.row.blend_frames,
                        pending.plan.group,
                        pending.request_flags,
                    ]);
                    hasher.update(&pending.plan.repeats.to_le_bytes());
                }
            }
            hasher.finish_hex()
        } else {
            base
        };
        cursor = probe.then(std::time::Instant::now);
        let movie = self.movie.state();
        let movie_pristine = movie.pristine();
        let digest = if movie_pristine {
            base
        } else {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-playback-digest-with-movie-v1\0");
            hasher.update(base.as_bytes());
            movie.fold_digest(&mut |word| hasher.update(&word.to_le_bytes()));
            hasher.finish_hex()
        };
        let movie_state_us = cursor.map_or(0, |started| started.elapsed().as_micros());
        let digest = if self.pad.window_repeat_pristine() {
            digest
        } else {
            let mut hasher = lycoris_core::digest::Digest::new();
            hasher.update(b"lycoris-playback-window-pad-repeat-v1\0");
            hasher.update(digest.as_bytes());
            self.pad
                .fold_window_repeat_digest(&mut |word| hasher.update(&word.to_le_bytes()));
            hasher.finish_hex()
        };
        let digest = {
            let mut hash = lycoris_core::digest::Digest::new();
            hash.update(b"lycoris-native-vibration-v1\0");
            hash.update(digest.as_bytes());
            self.vibration
                .fold_digest(&mut |word| hash.update(&word.to_le_bytes()));
            self.vibration_sources
                .fold_digest(&mut |word| hash.update(&word.to_le_bytes()));
            hash.finish_hex()
        };
        if probe {
            eprintln!(
                "SEEDED_DIGEST_PROBE tick={} seed_fold_us={} script_sprites_us={} \
                 movie_state_us={} sprites_pristine={} movie_pristine={} loaded_source_us={} loaded_source_bytes={} precreated_source_us={}",
                self.tick,
                seed_fold_us,
                script_sprites_us,
                movie_state_us,
                sprites_pristine,
                movie_pristine,
                loaded_source_us,
                loaded_source_bytes,
                precreated_source_us,
            );
        }
        digest
    }

    pub fn tick(&self) -> u64 {
        self.tick
    }
    pub(crate) fn latch_frame_sync(&mut self) -> f32 {
        let sync = crate::camera_runtime::r5900::mul(self.game_speed, self.policy.frame_scale);
        self.latched_sync = Some(sync);
        sync
    }

    pub(crate) fn frame_sync(&self) -> f32 {
        self.latched_sync.unwrap_or_else(|| {
            crate::camera_runtime::r5900::mul(self.game_speed, self.policy.frame_scale)
        })
    }

    pub fn set_tick(&mut self, tick: u64) {
        if tick != self.tick {
            self.pad.begin_run();

            self.run_input = self.messages.windows.take_input();
            if let Some(input) = self.run_input {
                self.pad.press_input(input, false);
            }
        }
        self.tick = tick;
    }

    /// Clear values that cannot survive a completed Run boundary.
    ///
    /// Checkpoints are captured after Publication. Every parked cross-owner
    /// request has already been drained in its owning phase, pad held/edge and
    /// `run_input` will be rebuilt by the next [`Self::set_tick`], and the
    /// attachment graphs and stage vectors are derived scratch. Keeping any
    /// of them from the abandoned future timeline would make the first replay
    /// Run depend on where playback had reached before the restore.
    pub(crate) fn reset_run_latches_after_checkpoint_restore(&mut self) {
        self.run_input = None;
        self.pending_event_value_17 = None;
        self.pending_event_values.clear();
        // `pending_script_starts`, `pending_rail_arm`, and `audio_requests` are
        // checkpointed: trigger-map preload can create them before tick one,
        // outside a Run. Periodic post-Publication checkpoints naturally
        // capture them empty.
        self.map_script_running = false;
        // WorldState restores the prior Run reaction bit used by the next clock phase.
        self.pending_map_wait = None;
        self.actor_view.clear();
        self.stage_ids.clear();
        self.pending_motions.clear();
        self.pending_move_arrivals.clear();
        self.attach_graphs.clear();
        self.hit_pose_memo.clear();
        self.audio_notes.clear();
    }
    pub fn stats(&self) -> WorldStats {
        self.stats
    }
    pub fn diagnostics(&self) -> &[DiagnosticEvent] {
        &self.diagnostics
    }
    pub fn diagnostics_dropped(&self) -> u64 {
        self.diagnostics_dropped
    }
    pub fn take_diagnostics(&mut self) -> Vec<DiagnosticEvent> {
        std::mem::take(&mut self.diagnostics)
    }
    pub fn events(&self) -> &[SessionEvent] {
        &self.events
    }
    pub fn take_events(&mut self) -> Vec<SessionEvent> {
        std::mem::take(&mut self.events)
    }

    /// The opcodes this session applies rather than only decoding.
    ///
    /// The interpreter consults this before reporting an opcode as
    /// unimplemented, so a request the world executes is not simultaneously
    /// announced as having "no world effect applied". Every opcode outside this
    /// list is still decoded, still emitted as a typed request, and still
    /// reported with its handler address.
    pub fn executes(opcode: u8) -> bool {
        // The actor family is exactly `actor_semantics::OPCODES`: every one of
        // them reaches `actor_semantics::execute`, and an unimplemented
        // sub-mode reports itself from inside the mutation rather than from the
        // interpreter's "no world effect applied" arm.
        actor_semantics::owns(opcode)
            || crate::script_sprites::State::handles(opcode)
            // The raw global CDB and persistence writers have an owner;
            // an absent owner, rows past nine or out-of-field XY refuse.
            || opcode == 0x68
            // the world-clock family: 0x11 push/pop, 0x12 set/get, 0x13
            // enable/select and 0xC5's day write (`world::clock`)
            || clock::owns(opcode)
            || matches!(opcode,0x0a|0x16|0x17|0xd0..=0xd6|0xc0..=0xc7)
            || matches!(
                opcode,

0x42 | 0x43 | 0x44 | 0x45 | 0x46 | 0x47 | 0x48 | 0x49 | 0x4a | 0x4b | 0x4c | 0x4d | 0x4e | 0x4f
                // camera family (`camera_runtime::decode_camera_command`)
                | 0x50
                    ..=0x5a
                // audio family (`world::audio::decode`): the BGM four, the
                // bank/voice-base load, the two SE commands and `0x78`-`0x7A`,
                // which play without a 3D volume. `0x77` and `0x7B` have no
                // implemented layout and stay reported.
                | 0x70..=0x76 | 0x78..=0x7a

                | 0x7c | 0x7d | 0x80..=0x83
                // message family: talk_rmf, set_window_mode, talk_bustup_display
                | 0x88 | 0x89 | 0x8a | 0x8b

                | 0x19

                | 0x1b

                | 0x18 | 0x1c | 0x1e | 0x1f | 0x41
                // the debug block's own text pair (`crate::debug_text`)
                | 0x8e | 0x8f
            )
    }

    /// Use only at an owner boundary with a known safe continuation. Unknown
    /// errors and corruption cannot become successful Runs through this API.
    pub(crate) fn accuracy_limitation(
        &mut self,
        fault: crate::accuracy::UnsupportedBehavior,
        action: &str,
    ) -> io::Result<()> {
        let opcode = fault.opcode;
        if let Some(message) = self.preview_limitations.encounter(
            self.policy.accuracy,
            fault,
            self.map.displayed,
            action,
        )? {
            self.note(Severity::Warning, "runtime.fallback", message, opcode);
        }
        Ok(())
    }

    /// Preview recovery after a phase or Run stopped part-way. Strict rolls
    /// the whole Run back; Preview keeps what ran, so the per-Run guards a
    /// failure latches are released here and the next Run retries instead of
    /// refusing forever (a latched character manager freezes every actor).
    pub(crate) fn release_failed_run_guards(&mut self) {
        self.actors.finish_manager_run();
        self.equipment_lists.release_failures();
    }

    pub(crate) fn note(
        &mut self,
        severity: Severity,
        code: &str,
        message: String,
        opcode: Option<u8>,
    ) {
        if self.diagnostics.len() >= self.limits.diagnostics {
            self.diagnostics_dropped = self.diagnostics_dropped.saturating_add(1);
            return;
        }
        self.diagnostics.push(DiagnosticEvent {
            severity,
            code: code.to_owned(),
            message,
            build: self.build,
            source: None,
            event: self.event,
            script: self.script,
            opcode,
            tick: Some(Tick(self.tick)),
        });
    }

    /// Report a whole-session limitation exactly once, so a 300-tick run does
    /// not bury its real findings under a repeated structural one.
    fn note_once(&mut self, code: &'static str, message: String, opcode: Option<u8>) {
        if self.reported_once.contains(&code) {
            return;
        }
        self.reported_once.push(code);
        self.note(Severity::Warning, code, message, opcode);
    }

    /// [`Self::note_once`] keyed on a value rather than on the code alone, so
    /// one code can report each distinct sub-mode, address or opcode it names
    /// exactly once. The key list is bounded by the diagnostic limit.
    fn note_once_dynamic(
        &mut self,
        key: String,
        code: &'static str,
        message: String,
        opcode: Option<u8>,
    ) {
        if self.reported_keys.contains(&key) {
            return;
        }
        if self.reported_keys.len() >= self.limits.diagnostics {
            return;
        }
        self.reported_keys.push(key);
        self.note(Severity::Warning, code, message, opcode);
    }

    /// One `movement::MovementDiagnostic`, folded onto its stable code.
    fn note_movement(&mut self, diagnostic: MovementDiagnostic, opcode: u8) {
        // Typed, reached omissions only. Numerical risks and absent volumes
        // remain diagnostics, not blockers.
        // The box/cylinder pair solver (collision_check_of_chara,
        // character_box_push) is ported, so no box form is refused here.
        if let MovementDiagnostic::UnmodelledRunState(state) = diagnostic {
            self.refuse_accuracy(
                "AM01",
                format!("movement Run state {state} has no consumer"),
            );
        }
        let code = diagnostic.code();
        self.note_once_dynamic(
            code.to_owned(),
            "session.movement.diagnostic",
            format!("{code}: movement behavior is unavailable"),
            Some(opcode),
        );
    }

    fn emit(&mut self, event: SessionEvent) {
        if self.events.len() >= self.limits.events {
            self.events_dropped = self.events_dropped.saturating_add(1);
            return;
        }
        self.events.push(event);
    }

    // -----------------------------------------------------------------------
    // Per-Run phases
    // -----------------------------------------------------------------------

    pub fn run_background(&mut self, assets: &mut dyn EventAssets, sync: f32) -> io::Result<()> {
        self.run_background_with_scripts(assets, sync, None)
    }
    pub(crate) fn run_background_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
    ) -> io::Result<()> {
        self.apply_entry_stand();
        let immediate = self.policy.map_load_completes_immediately;
        let ready = std::mem::take(&mut self.map.ready_maps);
        self.reconcile_object_registration_maps();
        self.map.slots.poll_loads(
            |_, slot| {
                slot.status = 2;
                Ok(())
            },
            |resource| {
                let complete = immediate || ready.contains(resource);
                Ok(if complete { 4 } else { 0 })
            },
        )?;
        self.map.ready_maps = ready;

        map_change::process_with_scripts(self, assets, interpreter)?;

        self.run_map_object_display(assets, sync)?;
        self.run_background_vibration(assets, sync)?;
        self.map.animation.run(sync);
        let actors = &self.actors;
        self.map.object_animation.run_with_character_rate(
            sync,
            self.map.animation.settled && self.map.animation.halt == 0,
            |number, variant| {
                actors
                    .find(number, variant)
                    .and_then(|id| actors.get(id))
                    .map(|actor| actor.anim.map_animation_rate())
            },
        );

        // The background's rates advance only inside the same settled,
        // un-halted gate as its animation clock.
        if self.map.animation.settled && self.map.animation.halt == 0 {
            self.map.auto_rate.run(sync);
        }
        // The animation and rates above rewrote values after this stage's
        // explicit writes.
        self.map.object_visibility.advance_stage();
        self.run_background_environment(assets)?;
        Ok(())
    }

    /// The projector manager, a level-9 task ahead of the kicker's culling and
    /// the level-11 modifier managers, for the data map's tree; a tree with
    /// no projector has none.
    pub(crate) fn run_map_projectors_task(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
    ) -> io::Result<()> {
        let Some(map) = self.map.data_map() else {
            return Ok(());
        };
        if let Some(pack) = assets.map_display_pack(map)?
            && !pack.projectors.is_empty()
        {
            self.map.object_display.attach(Arc::clone(&pack));
            self.run_map_projectors(assets, map, &pack, sync);
        }
        Ok(())
    }

    /// The level-11 modifier-manager tasks of the displayed map tree and every
    /// character model, in task-list order: each tree's managers are appended
    /// when it is created and the task list walks them oldest first, so the
    /// order is the trees' creation order (`task_serial`). The run gates: the
    /// hooked polygon object's modifier flag is set for every built mesh and
    /// the global disable switch is never set. A mesh whose flags `& 0x59`
    /// are set skips its Run unless its mode is 2: tree creation sets 2 on a
    /// mesh with modifiers that another mesh instances, and a character's
    /// handler sets 2 on every mesh while a clone of it lives and 0 when the
    /// last clone detaches. A clone hooks its meshes onto the source's
    /// managers and runs none.
    pub(crate) fn run_wave_modifiers(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
        random: &mut crate::rng::EngineRandom,
    ) -> io::Result<()> {
        // Trees created while no shared Random was at hand are built here.
        let pack = match self.map.data_map() {
            Some(map) => assets.map_display_pack(map)?,
            None => None,
        };
        if let Some(pack) = &pack {
            if !pack.waves.lens_flares.is_empty() {
                self.map.object_display.attach(Arc::clone(pack));
                self.map.object_display.create_lens_flares(random);
            }
            if !pack.waves.owners.is_empty() {
                self.map.object_display.attach(Arc::clone(pack));
            }
            if self.map.object_display.modifier_task == 0
                && let Some(resource) = self.map.data_resource()
            {
                self.map.object_display.modifier_task = self.object_registration.map(resource);
            }
        }
        self.create_actor_wave_runtimes(assets, random)?;

        // (serial, None = map tree / Some = character)
        let mut tasks: Vec<(u64, Option<ActorId>)> = Vec::new();
        if pack.is_some() {
            tasks.push((self.map.object_display.modifier_task, None));
        }
        for actor in self.actors.iter() {
            // A clone's meshes draw the source's grids.
            if actor.clone_of.is_some() {
                continue;
            }
            if let Some(waves) = &actor.waves {
                tasks.push((waves.task_serial, Some(actor.id)));
            }
        }
        tasks.sort_by_key(|(serial, _)| *serial);
        for (serial, owner) in tasks {
            if !self.object_registration.admitted(serial) {
                continue;
            }
            match owner {
                None => {
                    let Some(pack) = &pack else {
                        continue;
                    };
                    if pack.waves.owners.is_empty() {
                        continue;
                    }
                    let skip = self.map_wave_skip(assets, pack);
                    let display = &mut self.map.object_display;
                    display.run_waves(crate::timing::seconds(sync), random, &skip);
                }
                Some(id) => {
                    let Some(actor) = self.actors.get(id) else {
                        continue;
                    };
                    let Some(waves) = actor.waves.as_ref() else {
                        continue;
                    };
                    if !actor.anim.data_attached() || waves.layout.owners.is_empty() {
                        continue;
                    }
                    let skip = self.actor_wave_skip(assets, id);
                    if let Some(actor) = self.actors.get_mut(id)
                        && let Some(waves) = actor.waves.as_mut()
                    {
                        waves.run(crate::timing::seconds(sync), random, &skip);
                    }
                }
            }
        }
        Ok(())
    }

    /// Each map wave owner's mesh bits as the modifier gate reads them: 0x01
    /// from the slot's no-render and zone writes, 0x08 from its LOD group,
    /// 0x10 as the last culling walk left it and 0x40 from slot 0's first
    /// tree. Only first-tree meshes are that tree's objects; a tree that
    /// cannot answer leaves 0x08 and 0x40 clear.
    pub(super) fn map_wave_flags(
        &self,
        assets: &mut dyn EventAssets,
        pack: &map_display::Pack,
    ) -> Vec<u8> {
        let map = pack.map;
        let owners = &pack.waves.owners;
        let first_tree = owners.iter().any(|owner| owner.tree == 0);
        let slot0 = if first_tree {
            self.slot0_tree_for_reading(assets)
                .ok()
                .flatten()
                .filter(|(tree_map, _)| *tree_map == map)
                .map(|(_, tree)| tree)
        } else {
            None
        };
        let lod_tree = match &slot0 {
            Some(tree) => Some(Arc::clone(tree)),
            None if first_tree => assets.background_visibility_tree(map).ok().flatten(),
            None => None,
        };
        let reads_animation = slot0.as_ref().is_some_and(|tree| {
            owners
                .iter()
                .any(|owner| owner.tree == 0 && tree.needs_inputs(owner.mesh.node as u32))
        });
        let inputs = if reads_animation {
            self.visibility_inputs(assets, map).unwrap_or_default()
        } else if slot0.is_some() {
            background::VisibilityInputs {
                rates: self.object_visibility_rates(map),
                ..background::VisibilityInputs::default()
            }
        } else {
            background::VisibilityInputs::default()
        };
        let state = &self.map.object_visibility;
        owners
            .iter()
            .enumerate()
            .map(|(index, owner)| {
                let mut flags = 0;
                if self.map.visibility.object_no_render(
                    0,
                    &owner.name,
                    owner.category,
                    owner.node_type,
                ) {
                    flags |= 0x01;
                }
                if owner.tree == 0 {
                    let node = owner.mesh.node as u32;
                    if lod_tree
                        .as_deref()
                        .is_some_and(|tree| self.lod_member_hidden(map, tree, node))
                    {
                        flags |= 0x08;
                    }
                    if slot0.as_deref().is_some_and(|tree| {
                        matches!(tree.hidden_40(node, false, &inputs, state, map), Ok(true))
                    }) {
                        flags |= 0x40;
                    }
                }
                if self.map.object_display.wave_culled.get(index) == Some(&true) {
                    flags |= 0x10;
                }
                flags
            })
            .collect()
    }

    /// Each map wave owner that skips its Run: a mesh with `flags & 0x59`,
    /// unless another mesh instances it.
    fn map_wave_skip(&self, assets: &mut dyn EventAssets, pack: &map_display::Pack) -> Vec<bool> {
        self.map_wave_flags(assets, pack)
            .into_iter()
            .zip(&pack.waves.owners)
            .map(|(flags, owner)| !owner.instanced && flags & 0x59 != 0)
            .collect()
    }

    /// Each wave owner of a character model that skips its Run. Mode 2 runs a
    /// hidden mesh: the handler's last modifier status, or before any, tree
    /// creation's mode for an instanced mesh. Otherwise the mesh's
    /// `flags & 0x59` skips it; a mesh whose bits cannot be read runs.
    fn actor_wave_skip(&mut self, assets: &mut dyn EventAssets, id: ActorId) -> Vec<bool> {
        let Some(actor) = self.actors.get(id) else {
            return Vec::new();
        };
        let status = actor.modifier_status;
        let Some(layout) = actor.waves.as_ref().map(|waves| Arc::clone(&waves.layout)) else {
            return Vec::new();
        };
        let mut skip = Vec::with_capacity(layout.owners.len());
        for owner in &layout.owners {
            let mode_2 = match status {
                Some(status) => status == 2,
                None => owner.instanced,
            };
            if mode_2 {
                skip.push(false);
                continue;
            }
            let flags = match self.actor_wave_mesh(assets, id, owner) {
                Some(node) => self.character_object_flags(assets, id, node).unwrap_or(0),
                None => 0,
            };
            skip.push(flags & 0x59 != 0);
        }
        skip
    }

    /// The handler object of a wave owner's mesh: a first-tree mesh's node is
    /// its own, another tree's is found through the model's layout.
    fn actor_wave_mesh(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        owner: &crate::wave_modifier::WaveOwner,
    ) -> Option<usize> {
        use crate::animation_driver::AnimationDriver;
        if owner.tree == 0 {
            return Some(owner.mesh.node);
        }
        let prepared = AnimationDriver::prepare_colour_model(&mut self.actors, assets, id);
        prepared.ok()?;
        let model = self.actors.get(id)?.animation.colours.as_ref()?;
        model
            .layout
            .nodes
            .iter()
            .position(|node| node.object == owner.mesh)
    }

    /// A model whose tree the attach could not build with the shared Random
    /// (no interpreter at hand) gets its tree-building draws here, appended to
    /// the task list at this point.
    fn create_actor_wave_runtimes(
        &mut self,
        assets: &mut dyn EventAssets,
        random: &mut crate::rng::EngineRandom,
    ) -> io::Result<()> {
        let ids: Vec<_> = self.actors.iter().map(|actor| actor.id).collect();
        for id in ids {
            let Some(actor) = self.actors.get(id) else {
                continue;
            };
            let Some(file) = actor.file else {
                continue;
            };
            if !actor.anim.data_attached() {
                continue;
            }
            let selector = actor.modelling_selector;
            let current = actor
                .waves
                .as_ref()
                .is_some_and(|waves| waves.disk == file.disk && waves.selector == selector);
            if !current {
                self.build_actor_tree(assets, id, random)?;
            }
        }
        Ok(())
    }

    fn run_map_object_display(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
    ) -> io::Result<()> {
        // The state belongs to the attached slot-0 tree: the map change's state
        // 6 attaches it (and tree building draws its flares) Runs before map
        // setting makes it the displayed map, and that tree must not be rebuilt.
        let attached = self.map.slots.slots()[0]
            .resource
            .map(|resource| resource.map);
        if self
            .map
            .object_display
            .pack
            .as_ref()
            .is_some_and(|p| Some(p.map) != self.map.displayed && Some(p.map) != attached)
        {
            self.map.object_display = Default::default();
        }
        let source = self.map.object_display.config.and_then(|c| match c.target {
            map_display::Target::Camera => self.camera_system.frame.as_ref().map(|f| f.world),
            // The map-object collision display captures the handler's slot.
            map_display::Target::Character(n, v) => self
                .actors
                .find(n, v)
                .and_then(|id| self.actors.get(id))
                .map(|a| a.world_matrix()),
        });
        let mut worlds = Vec::new();
        if let Some(pack) = self.map.object_display.pack.clone() {
            for n in &pack.nodes {
                worlds.push(assets.background_node_matrix(
                    pack.map,
                    &n.name,
                    self.map.animation.evaluated_frame(),
                    self.map.background_phase()?,
                    &self.map.object_animation.frames,
                    &mut self.map.background_pose,
                )?);
            }
        }
        let source = source.filter(|_| self.map.animation.settled && self.map.animation.halt == 0);
        self.map.object_display.run(source, &worlds, sync);
        Ok(())
    }

    /// A window that asks the player to choose is open: a message box with
    /// options, or a shop, save, warp, lottery, training or mission window.
    pub(crate) fn event_skip_window_choice(&self) -> bool {
        use crate::message::window::WindowProcessState;
        self.message_box_kind()
            .is_some_and(|kind| kind != crate::message::window::box_kind::PLAIN)
            || self.messages.windows.processes().iter().any(|window| {
                !window.finished()
                    && match &window.state {
                        WindowProcessState::ItemSelect(_)
                        | WindowProcessState::SaveLoad(_)
                        | WindowProcessState::Lottery(_)
                        | WindowProcessState::Training(_)
                        | WindowProcessState::Mission(_) => true,
                        // Money, party, friend and item notices only wait
                        // for a confirm, unless a full party or bag makes
                        // them ask; the other list windows are choices.
                        WindowProcessState::CampStyle(camp) => {
                            camp.asks_choice() || !matches!(window.id, 0x02 | 0x14 | 0x17 | 0x18)
                        }
                        _ => false,
                    }
            })
    }

    /// Event Skip starts: every sound effect that is playing stops, and so
    /// does the dialogue voice, also one whose read has not ended yet.
    /// A colour fade or a dissolve is playing.
    pub(crate) fn event_skip_fading(&self) -> bool {
        self.fade.get(0).is_some_and(|fade| fade.working() == 1)
            || self
                .dissolve
                .as_ref()
                .is_some_and(|fade| fade.working() != 0)
    }

    /// One actor pass of the running colour fade and dissolve.
    pub(crate) fn event_skip_step_fades(&mut self, delta: f32) -> io::Result<()> {
        if self.fade.get(0).is_some_and(|fade| fade.working() == 1) {
            self.fade_colors = self.fade.run(delta, false)?;
        }
        if let Some(effect) = self.dissolve.as_mut() {
            let id = effect.id;
            effect.capture_ready(id);
            if effect.working() != 0 {
                effect.run(delta)?;
            }
        }
        Ok(())
    }

    pub(crate) fn silence_for_event_skip(&mut self) {
        self.audio.cut_voices();
        self.event_skip_selected_once.clear();
        self.push_audio_request(AudioRequestKind::SeStop {
            key: 0,
            mask: 0,
            fade: 0,
        });
    }

    /// Event Skip ends: no dialogue voice of the passed scene is left sounding.
    pub(crate) fn silence_after_event_skip(&mut self) {
        self.audio.cut_voices();
        self.push_audio_request(audio::stop_type_se(2, 0));
    }

    /// The songs the waiting music requests select whose kind (looping, or
    /// played once) is not known yet.
    pub(crate) fn event_skip_unknown_songs(&self) -> Vec<u32> {
        let mut songs = Vec::new();
        for request in &self.event_skip_music {
            if let AudioRequestKind::BgmSet { music, .. } = *request
                && !self.event_skip_one_shot.contains_key(&music)
                && !songs.contains(&music)
            {
                songs.push(music);
            }
        }
        songs
    }

    /// Send the music requests an Event Skip held for one Run to the music
    /// owner, in their order, so its own rules decide what plays. Fades are
    /// made instant. A song that plays once (a jingle, or a sound effect
    /// packed as music) takes its bank as it would, already played to its
    /// end: the music it replaces stops and nothing sounds.
    pub(crate) fn flush_event_skip_music(&mut self) {
        let held = std::mem::take(&mut self.event_skip_music);
        self.event_skip_music_flush = true;
        for request in held {
            let mut played_out = None;
            let request = match request {
                AudioRequestKind::BgmSet { bank, music, .. } => {
                    if self.event_skip_one_shot.get(&music) == Some(&true) {
                        self.event_skip_selected_once.insert(bank, music);
                        played_out = Some((bank, music));
                    } else {
                        self.event_skip_selected_once.remove(&bank);
                    }
                    request
                }
                AudioRequestKind::BgmPlay { bank } => {
                    played_out = self
                        .event_skip_selected_once
                        .get(&bank)
                        .map(|music| (bank, *music));
                    request
                }
                AudioRequestKind::BgmVolume { bank, volume, .. } => AudioRequestKind::BgmVolume {
                    bank,
                    volume,
                    time: 0,
                },
                AudioRequestKind::BgmStop { bank, .. } => {
                    AudioRequestKind::BgmStop { bank, fade: 0 }
                }
                AudioRequestKind::BgmPause { bank, .. } => {
                    AudioRequestKind::BgmPause { bank, fade: 0 }
                }
                other => other,
            };
            self.push_audio_request(request);
            if let Some((bank, music)) = played_out
                && let Some(owner) = self.audio.native_bgm.as_mut()
            {
                owner.pending_played_out(bank, music);
            }
        }
        self.event_skip_music_flush = false;
    }

    /// The kind of the message box that is open, if one is.
    pub(crate) fn message_box_kind(&self) -> Option<u8> {
        match &self.messages.windows.get(9)?.state {
            crate::message::window::WindowProcessState::MessageBox(window) => Some(window.kind),
            _ => None,
        }
    }

    /// The fade phase. `delta` is the engine's frame sync count for this Run.
    pub fn run_fade(&mut self, delta: f32) -> io::Result<()> {
        self.run_fade_with_random(delta, None)
    }

    /// The fade run visits the colour (0), battle-in (1) and dissolve (2)
    /// fades in that order. Both the battle-in fade and the scheduled fade
    /// stage use this single pass; the random draw belongs to the calling
    /// interpreter.
    fn run_fade_with_random(
        &mut self,
        delta: f32,
        random: Option<&mut crate::rng::EngineRandom>,
    ) -> io::Result<()> {
        if random.is_none()
            && self
                .battle
                .presentation
                .battle_in
                .as_ref()
                .is_some_and(|effect| effect.working() & 5 == 1)
        {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "BattleInFade Run needs shared RNG",
            ));
        }
        let color_exclusive = self
            .fade
            .get(0)
            .is_some_and(crate::fade::FadeEffect::exclusive);
        self.fade_colors = self.fade.run(delta, false)?;
        if color_exclusive
            && self
                .fade
                .get(0)
                .is_some_and(|effect| effect.working() & 5 == 1)
        {
            self.battle.presentation.stop_battle_in();
            if let Some(effect) = self.dissolve.as_mut() {
                effect.stop();
            }
            self.dissolve_frame = None;
        }
        if let Some(random) = random {
            self.battle.presentation.run_fade(delta, random)?;
        } else {
            // The battle entry's Run returns before blur/time/RNG while its
            // capture is pending, and an absent/stopped slot is inert.
            self.battle.presentation.set_sync(delta)?;
        }
        if self
            .battle
            .presentation
            .battle_in
            .as_mut()
            .is_some_and(crate::combat::presentation::BattleInFade::take_exclusive)
        {
            for slot in 0..3 {
                self.fade.stop(slot);
            }
            self.fade_colors = [None; 3];
            if let Some(effect) = self.dissolve.as_mut() {
                effect.stop();
            }
            self.dissolve_frame = None;
        }
        // Event Skip draws nothing, so a dissolve has no picture to wait for:
        // it counts as captured.
        if self.event_skip
            && let Some(effect) = self.dissolve.as_mut()
        {
            let id = effect.id;
            effect.capture_ready(id);
        }
        self.dissolve_frame = match self.dissolve.as_mut() {
            Some(effect) => effect.run(delta)?,
            None => None,
        };
        if self
            .dissolve
            .as_mut()
            .is_some_and(crate::fade::DissolveFade::take_exclusive)
        {
            for slot in 0..3 {
                self.fade.stop(slot);
            }
            self.fade_colors = [None; 3];
            self.battle.presentation.stop_battle_in();
        }
        Ok(())
    }

    /// Freeze scheduled tree tasks, leaving immediate attachment and explicit
    /// emission available to script callbacks throughout the update.
    pub(crate) fn begin_task_dispatch(&mut self, assets: &mut dyn EventAssets) -> io::Result<()> {
        self.map_particles_stage(assets)?;
        self.actor_particle_trees_stage(assets)?;
        self.particles.begin_dispatch();
        self.object_registration.begin_dispatch();
        let ids = self.scheduled_visuals.get_or_insert_with(Vec::new);
        ids.clear();
        ids.extend(
            self.battle
                .visual_effects
                .effects
                .iter()
                .filter_map(|(&id, effect)| effect.synchronizer.is_some().then_some(id)),
        );
        ids.sort_by_key(|&id| self.object_registration.actor_task(id));
        self.scheduled_focus = self.camera_system.system.auto_focus.exists;
        self.scheduled_cures.clear();
        self.scheduled_cures
            .extend(self.battle.myopia.cures.iter().map(|task| task.effect));
        self.scheduled_hitmarks = self.battle.visual_effects.hitmark_rotation_tasks.len();
        self.scheduled_falls = self.battle.ailment_visuals.confusion_falls.len();
        self.scheduled_formation = self
            .battle
            .progression
            .formation_pause
            .as_ref()
            .map(|p| p.leader);
        Ok(())
    }

    pub fn run_actors(&mut self, assets: &mut dyn EventAssets, sync: f32) -> io::Result<()> {
        self.run_actors_with_scripts(assets, sync, None)
    }

    /// Host application-boundary reads for load-check requests made by prior Runs.
    /// Completion is applied by the next character stage, never here.
    pub fn prepare_pending_model_reads(&mut self, assets: &mut dyn EventAssets) -> io::Result<()> {
        let pending: Vec<_> = self
            .actors
            .iter()
            .filter_map(|actor| {
                if actor.shared_model_load.is_some()
                    || !matches!(
                        actor.model_load,
                        crate::actors::ModelLoadState::Requested
                            | crate::actors::ModelLoadState::Unowned
                    )
                {
                    return None;
                }
                Some((actor.id, actor.file?.disk, actor.modelling_selector?))
            })
            .collect();
        for (id, disk, selector) in pending {
            let status = assets.model_read_complete(disk, selector)?;
            if let Some(actor) = self.actors.get_mut(id) {
                actor.model_load = match status {
                    Some(true) => crate::actors::ModelLoadState::SourceReady,
                    Some(false) => crate::actors::ModelLoadState::Requested,
                    None => crate::actors::ModelLoadState::Unowned,
                };
            }
        }
        self.model_reads_idle = assets.model_reads_idle();
        Ok(())
    }

    pub(crate) fn complete_ready_model_reads(&mut self) {
        for actor in self.actors.iter_mut() {
            if actor.model_load == crate::actors::ModelLoadState::SourceReady {
                actor.model_load = crate::actors::ModelLoadState::Idle;
            }
        }
    }

    /// Character Run with the live scheduler required by synchronous cleanup.
    pub fn run_actors_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
    ) -> io::Result<()> {
        self.begin_task_dispatch(assets)?;
        self.run_actor_stages(
            assets,
            sync,
            interpreter,
            &crate::animation_driver::ENGINE_STAGES,
            true,
        )
    }

    pub(crate) fn run_actor_animation(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
        interpreter: &mut crate::interpreter::Interpreter,
    ) -> io::Result<()> {
        self.run_actor_stages(
            assets,
            sync,
            Some(interpreter),
            &crate::animation_driver::ENGINE_STAGES[..1],
            true,
        )
    }

    pub(crate) fn run_actor_managers(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
        interpreter: &mut crate::interpreter::Interpreter,
    ) -> io::Result<()> {
        self.run_actor_stages(
            assets,
            sync,
            Some(interpreter),
            &crate::animation_driver::ENGINE_STAGES[1..7],
            false,
        )
    }

    pub(crate) fn run_late_simulation(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
        interpreter: &mut crate::interpreter::Interpreter,
    ) -> io::Result<()> {
        self.run_actor_stages(
            assets,
            sync,
            Some(interpreter),
            &crate::animation_driver::ENGINE_STAGES[7..],
            false,
        )
    }

    /// Shared stage bodies. The debug stand-position callback runs the
    /// animation process before the function run, then the character manager
    /// after it.
    pub(crate) fn run_actor_stages(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        stages: &[AnimationStage],
        character_setup: bool,
    ) -> io::Result<()> {
        if character_setup {
            self.complete_ready_model_reads();
        }
        // Script/message face controls can draw while handling a command. Hand
        // that resulting global word to the actor tasks before their ordered
        // walk. Face-specific draws are not charged to particle diagnostics.
        self.particles
            .random_mut()
            .set_fast_state(self.faces.fast_random_state());
        // Host diagnostics only: no timing read or output in a normal run.
        // The process-wide 32,768-Run bound also covers repeated Play/Stop and
        // seek; each successful Run emits at most ENGINE_STAGES.len() rows.
        static PROBE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        static RUNS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let probe = *PROBE.get_or_init(|| {
            std::env::var_os("LYCORIS_ANIMATION_PROBE").is_some_and(|value| value == "1")
        }) && RUNS
            .fetch_update(
                std::sync::atomic::Ordering::Relaxed,
                std::sync::atomic::Ordering::Relaxed,
                |rows| (rows < 32768).then(|| rows + 1),
            )
            .is_ok();
        self.animation.accuracy = self.policy.accuracy;
        self.animation.accuracy_tick = self.tick;
        let native_character_walk = stages.windows(6).any(|row| {
            row == [
                AnimationStage::Move,
                AnimationStage::Rotate,
                AnimationStage::HeadLookStep,
                AnimationStage::HeadLookApply,
                AnimationStage::Collision,
                AnimationStage::Differ,
            ]
        });
        for &stage in stages {
            let started = probe.then(std::time::Instant::now);
            match stage {
                AnimationStage::AllAnimationProcess => {
                    {
                        let Self {
                            actors, animation, ..
                        } = self;
                        if interpreter.is_none() {
                            animation.all_animation_process(actors, assets, sync)?;
                        }
                    }
                    if let Some(interpreter) = interpreter.as_deref_mut() {
                        for index in 0..self.actors.high_water() {
                            let Some(id) = self.actors.id_at_index(index) else {
                                continue;
                            };
                            if self.actors.get(id).is_some_and(
                                crate::animation_driver::AnimationDriver::implicit_main_stop_needed,
                            ) {
                                crate::animation_script::stop_current(
                                    self,
                                    assets,
                                    interpreter,
                                    id,
                                )?;
                            }
                            if self.animation.begin_actor_tick(
                                &mut self.actors,
                                assets,
                                id,
                                sync,
                            )? {
                                let changed = self
                                    .actors
                                    .get(id)
                                    .is_some_and(|actor| actor.anim.frame_pending());
                                if changed {
                                    self.animation.change_frame_root(
                                        &mut self.actors,
                                        assets,
                                        id,
                                    )?;
                                    crate::animation_script::seek_current(
                                        self,
                                        assets,
                                        interpreter,
                                        id,
                                        sync,
                                    )?;
                                }
                                let Some(was_finished) = self.animation.advance_actor_clock(
                                    &mut self.actors,
                                    id,
                                    sync,
                                    changed,
                                ) else {
                                    continue;
                                };
                                let mut accumulated = [0.0f32; 3];
                                let mut accumulated_rotation = None;
                                let mut exited = false;
                                for _ in 0..1024 {
                                    let mut prepared = if !crate::animation_script::needs_seek(
                                        self, id,
                                    ) {
                                        let mut phase = self.animation.prepare_actor_markers(
                                            &self.actors,
                                            assets,
                                            id,
                                        )?;
                                        if let Some(ref mut phase) = phase {
                                            let control = self.actors.get(id).map(|actor|
                                                (actor.anim.next_parked(), actor.anim.parked(), actor.anim.cursors(),
                                                    actor.anim.flags() & (crate::complement::running_flags::FRAME_SET
                                                        | crate::complement::running_flags::RING_CLEARED
                                                        | crate::complement::running_flags::FINISHED),
                                                    actor.animation.clip, actor.animation.switches, actor.animation.script_reset));
                                            let marker_dispatched =
                                                crate::animation_script::run_markers(
                                                    self,
                                                    assets,
                                                    interpreter,
                                                    id,
                                                    sync,
                                                    phase.previous,
                                                    phase.endpoint,
                                                )?;
                                            let after = self.actors.get(id).map(|actor|
                                                (actor.anim.next_parked(), actor.anim.parked(), actor.anim.cursors(),
                                                    actor.anim.flags() & (crate::complement::running_flags::FRAME_SET
                                                        | crate::complement::running_flags::RING_CLEARED
                                                        | crate::complement::running_flags::FINISHED),
                                                    actor.animation.clip, actor.animation.switches, actor.animation.script_reset));

                                            if marker_dispatched && after == control
                                                && self.actors.get(id).is_some_and(|actor|
                                                    !actor.anim.frame_pending() && actor.anim.flags()
                                                        & crate::complement::running_flags::RING_CLEARED != 0) {
                                                phase.reread_marker_ring(&self.actors.get(id).unwrap().anim);
                                            }
                                            // The frame/ring bits are read after EVERY dispatch,
                                            // including a flag kept from the transition seek.
                                            if after != control
                                                || (marker_dispatched
                                                    && self.actors.get(id).is_some_and(|actor| {
                                                        actor.anim.frame_pending()
                                                    }))
                                            {
                                                let frame =
                                                    self.actors.get(id).is_some_and(|actor| {
                                                        actor.anim.frame_pending()
                                                    });
                                                let ring_only = match (control, after) {
                                                    (Some(before), Some(after)) => !frame
                                                        && (before.3 & crate::complement::running_flags::FRAME_SET,
                                                            before.4, before.5, before.6)
                                                        == (after.3 & crate::complement::running_flags::FRAME_SET,
                                                            after.4, after.5, after.6),
                                                    _ => false,
                                                };
                                                let same_owner = match (control, after) {
                                                    (Some(before), Some(after)) => {
                                                        (before.4, before.5, before.6)
                                                            == (after.4, after.5, after.6)
                                                    }
                                                    _ => false,
                                                };
                                                if ring_only {
                                                    phase.reread_marker_ring(
                                                        &self.actors.get(id).unwrap().anim,
                                                    );
                                                } else if frame
                                                    && same_owner
                                                    && phase.is_queued_arm2()
                                                {
                                                } else if frame
                                                    && same_owner
                                                    && phase.permits_marker_frame_seek()
                                                {
                                                    self.animation.marker_frame_seek_root(
                                                        &mut self.actors,
                                                        assets,
                                                        id,
                                                        phase,
                                                    )?;
                                                    crate::animation_script::seek_current(
                                                        self,
                                                        assets,
                                                        interpreter,
                                                        id,
                                                        sync,
                                                    )?;
                                                    // Seek callbacks can mutate the ring again; it
                                                    // is reread after clearing s1/s2, without
                                                    // testing bit5.
                                                    let seek_identity =
                                                        self.actors.get(id).map(|actor| {
                                                            (
                                                                actor.animation.clip,
                                                                actor.animation.switches,
                                                                actor.animation.script_reset,
                                                            )
                                                        });
                                                    let before_identity = control.map(|before| {
                                                        (before.4, before.5, before.6)
                                                    });
                                                    if seek_identity != before_identity {
                                                        return Err(crate::accuracy::UnsupportedBehavior::new("AM05",
                                                            "frame seek callback changed controller identity", self.tick()).into_error());
                                                    }
                                                    phase.cancel_for_marker_frame_seek();
                                                } else {
                                                    return Err(crate::accuracy::UnsupportedBehavior::new(if frame { "AM04" } else { "AM05" },
                                                        "outgoing marker changed controller state before native frame/ring commit",
                                                        self.tick()).into_error());
                                                }
                                            }
                                        }
                                        phase
                                    } else {
                                        None
                                    };
                                    if let Some(phase) = prepared.as_mut()
                                        && self.animation.prepare_main_finish(
                                            &mut self.actors,
                                            assets,
                                            id,
                                            phase,
                                        )?
                                    {
                                        self.animation.marker_frame_seek_root(
                                            &mut self.actors,
                                            assets,
                                            id,
                                            phase,
                                        )?;
                                        crate::animation_script::seek_current(
                                            self,
                                            assets,
                                            interpreter,
                                            id,
                                            sync,
                                        )?;
                                        phase.cancel_for_marker_frame_seek();
                                    }
                                    let transition = self.animation.prepare_actor_transition(
                                        &mut self.actors,
                                        assets,
                                        id,
                                        prepared,
                                    )?;
                                    if transition.is_some_and(|phase| phase.switches_controller())
                                        && self
                                            .actors
                                            .get(id)
                                            .is_some_and(|actor| actor.animation.clip.is_some())
                                    {
                                        // Old script-data cleanup
                                        // runs before the new controller and its
                                        // private script are published. The
                                        // cleanup can mutate the live ring or
                                        // retire this ActorId generation.
                                        crate::animation_script::stop_private(
                                            self,
                                            assets,
                                            interpreter,
                                            id,
                                        )?;
                                    }
                                    let transition_seek = if let Some(phase) = transition {
                                        self.animation.commit_actor_transition(
                                            &mut self.actors,
                                            assets,
                                            id,
                                            sync,
                                            was_finished,
                                            phase,
                                        )?
                                    } else {
                                        None
                                    };
                                    let seek_before_pose =
                                        crate::animation_script::needs_seek(self, id)
                                            && !self
                                                .actors
                                                .get(id)
                                                .is_some_and(|actor| actor.anim.frame_pending());
                                    if seek_before_pose {
                                        if let Some(seek) = transition_seek {
                                            if let Some(actor) = self.actors.get_mut(id) {
                                                actor.anim.set_phase_counter(seek.frame);
                                            }
                                        }
                                        crate::animation_script::run(
                                            self,
                                            assets,
                                            interpreter,
                                            id,
                                            sync,
                                        )?;
                                        if let Some(seek) = transition_seek {
                                            if let Some(actor) = self.actors.get_mut(id) {
                                                actor.anim.set_phase_counter(
                                                    crate::camera_runtime::r5900::add(
                                                        actor.anim.counter(),
                                                        seek.overshoot,
                                                    ),
                                                );
                                            }
                                        }
                                    }
                                    if transition_seek.is_some_and(|seek| seek.reenter) {
                                        crate::animation_driver::AnimationDriver::accumulate_main_translation(
                                            &mut self.actors, id, &mut accumulated, &mut accumulated_rotation);
                                        continue;
                                    }
                                    crate::animation_driver::AnimationDriver::restore_main_translation(
                                        &mut self.actors, id, accumulated, accumulated_rotation);
                                    self.animation.publish_actor_tick(
                                        &mut self.actors,
                                        assets,
                                        id,
                                        sync,
                                        prepared.map(|phase| phase.endpoint),
                                    )?;
                                    exited = true;
                                    break;
                                }
                                if !exited {
                                    return Err(crate::accuracy::UnsupportedBehavior::new("AM05",
                                        "animation main re-entry budget exhausted before publication",
                                        self.tick()).into_error());
                                }
                                crate::animation_script::finish_current(
                                    self,
                                    assets,
                                    interpreter,
                                    id,
                                )?;
                                crate::animation_driver::AnimationDriver::clear_main_requests(
                                    &mut self.actors,
                                    id,
                                );
                            }
                        }
                    }
                }

                AnimationStage::Move => {
                    if native_character_walk {
                        self.run_character_motion_walk(assets, sync, interpreter.as_deref_mut())?;
                    } else {
                        // The per-actor load check -> equipment boundary, with
                        // the run check captured before load-check can attach a handler.
                        self.equipment_loadcheck_stage_timed(
                            assets,
                            interpreter.as_deref_mut(),
                            sync,
                        )?;
                        let Self { actors, .. } = self;

                        for actor in actors.iter_mut() {
                            if crate::animation_speed_differ::AnimationSpeedFromDiffer::admitted(
                                actor.data_attached,
                                actor.render.no_render,
                                actor.halt_mask,
                            ) {
                                auto_rate_colour::run(actor, sync, self.tick)?;
                            }
                            // Auto-rate inverts the ancestor's slope matrix,
                            // which carries the handler's body slope.
                            // The billboard manager (0x6000B000) skips a
                            // clipped-out character.
                            if !actor.clip_out_skips_managers() {
                                let root_rotation = actor.world_quaternion();
                                actor.billboards.compensate(root_rotation);
                            }
                        }
                        self.move_stage(assets, sync)?;
                    }
                }

                AnimationStage::Rotate => {
                    if !native_character_walk {
                        self.rotation_capture_stage(assets, None)?;
                        self.rotate_stage(sync);
                    }
                }

                AnimationStage::HeadLookStep => {
                    if !native_character_walk {
                        self.head_look_stage(assets, sync)?;

                        self.run_faces(assets, sync)?;
                        self.particles
                            .random_mut()
                            .set_fast_state(self.faces.fast_random_state());

                        self.eye_control_stage(interpreter.as_deref_mut().map(|i| &mut i.random))?;
                        self.fall_option_stage(assets)?;
                    }
                }
                AnimationStage::HeadLookApply => {
                    if !native_character_walk {
                        self.head_look_apply_stage();
                    }
                }

                AnimationStage::Collision => {
                    if !native_character_walk {
                        self.floor_stage(assets, sync)?;

                        for index in 0..crate::actors::ACTOR_SLOTS {
                            let Some(id) = self.actors.id_at_index(index) else {
                                continue;
                            };
                            let actor = self.actors.get(id).ok_or_else(|| {
                                io::Error::other("collision stage selected a missing actor")
                            })?;
                            if !actor.data_attached
                                || actor.render.no_render
                                || actor.halt_mask != 0
                            {
                                continue;
                            }
                            if let Some(speed) = actor.animation_speed_from_differ.playing_speed(
                                actor.animation.root_delta,
                                actor.anim.data_attached(),
                            ) {
                                self.animation.set_play_speed(&mut self.actors, id, speed);
                            }
                        }
                    }
                }

                AnimationStage::Differ => {
                    if !native_character_walk {
                        self.ground_effects_stage_selected(
                            assets,
                            interpreter.as_deref_mut(),
                            sync,
                            None,
                        )?;
                        self.animation.reflect_differ(&mut self.actors);
                        // The character run at priority 0x9400.
                        self.fix_object_stage(assets, sync)?;
                        self.close_landscape_enable(assets, None)?;
                    }

                    self.attached_placement_stage(assets)?;
                }

                AnimationStage::Dynamics => {
                    self.world_wind_stage(assets)?;
                    self.dynamics_world_stage(assets);
                    self.dynamics_stage(assets, sync)?;
                }

                AnimationStage::Particles => {
                    self.map_particles_stage(assets)?;

                    self.actor_particle_trees_stage(assets)?;
                    self.run_actor_particle_camera_frames()?;
                    self.map_particle_frames(assets)?;
                    self.sync_character_engine_flags(assets);
                    self.particles_with_ground(
                        assets,
                        sync,
                        interpreter
                            .as_deref_mut()
                            .map(|interpreter| &mut interpreter.random),
                    )?;
                }
            }
            if let Some(started) = started {
                eprintln!(
                    "ANIMATIONTIMING tick={} stage={stage:?} ms={:.6}",
                    self.tick,
                    started.elapsed().as_secs_f64() * 1000.0,
                );
            }
        }
        // Dynamics/world-wind and particles have now consumed the canonical
        // word. Mirror it back for any later message face command and for the
        // independently cloned face checkpoint state.
        let fast = self.particles.random().parts().0;
        self.faces.set_fast_random_state(fast);
        for diagnostic in self.animation.take_diagnostics() {
            let severity = Severity::Warning;
            self.note(
                severity,
                diagnostic.code(),
                diagnostic.message(),
                Some(0x23),
            );
        }
        Ok(())
    }

    /// Completes the ordered managers for one actor before
    /// advancing the live priority-sorted list. That order owns shared terrain
    /// prediction/cache writes, immediate map scripts and the option RNG stream.
    fn run_character_motion_walk(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
    ) -> io::Result<()> {
        self.actors.begin_manager_run()?;
        let mut collision = stages::CollisionFrame::default();
        let mut face_weighted = false;
        let result = (|| -> io::Result<()> {
            while let Some(id) = self.actors.next_manager_actor()? {
                // The manager's run check (attached, drawn, not halted) is captured
                // before the load check attaches or destroys classes; the newly
                // attached handler runs next time.
                let admitted = self.actors.get(id).is_some_and(|actor| {
                    actor.data_attached && !actor.render.no_render && actor.halt_mask == 0
                });
                // Mask bit 0x20000000, captured with it: the
                // 0x7000xxxx managers below skip a clipped-out character
                // without a clone chain.
                let clipped = self
                    .actors
                    .get(id)
                    .is_some_and(crate::actors::Actor::clip_out_skips_managers);
                // The battle callback requires an unhalted slot even when
                // the model is hidden or waiting for attachment. It observes
                // the previous load mask. The remaining gates were latched above.
                if self
                    .actors
                    .get(id)
                    .is_some_and(|actor| actor.halt_mask == 0)
                {
                    self.battle_actor_run(assets, interpreter.as_deref_mut(), id, sync)?;
                    if self.actors.get(id).is_none() {
                        continue;
                    }
                }
                self.shared_model_load_check_actor_with_scripts(
                    assets,
                    interpreter.as_deref_mut(),
                    id,
                )?;
                if !admitted || self.actors.get(id).is_none() {
                    continue;
                }
                if self.character_life_run_timed(assets, interpreter.as_deref_mut(), id, sync)? {
                    if self.actors.get(id).is_some() {
                        return Err(io::Error::new(
                            io::ErrorKind::Unsupported,
                            "life controller stopped a surviving actor: unsupported",
                        ));
                    }
                    continue;
                }
                self.run_equipment_list_with_scripts(assets, interpreter.as_deref_mut(), id)?;
                let Some(actor) = self.actors.get_mut(id) else {
                    continue;
                };
                auto_rate_colour::run(actor, sync, self.tick)?;
                self.move_stage_selected(assets, sync, Some(id))?;
                self.rotation_capture_stage(assets, Some(id))?;
                self.rotate_stage_selected(sync, Some(id));
                // Priorities: rotate 6000, ground effect 6800, option 7000,
                // collision 8000, speed from differ 8800, reflect 9000.
                // Ground effects consume this actor's pending differ before
                // Collision replaces it and Reflect clears it. Priority
                // 0x70006800 carries the clip-out bit.
                if !clipped {
                    self.ground_effects_stage_selected(
                        assets,
                        interpreter.as_deref_mut(),
                        sync,
                        Some(id),
                    )?;
                }
                self.head_look_stage_selected(assets, sync, Some(id))?;
                // IK applies before Face/Eye/Fall in this Option.
                self.head_look_apply_stage_selected(Some(id));
                face_weighted |= self.run_faces_selected(assets, sync, Some(id))?;
                self.particles
                    .random_mut()
                    .set_fast_state(self.faces.fast_random_state());
                self.eye_control_stage_selected(
                    interpreter
                        .as_deref_mut()
                        .map(|scripts| &mut scripts.random),
                    Some(id),
                )?;
                self.fall_option_stage_selected(assets, Some(id))?;
                let battle_floor = interpreter.as_deref().map_or_else(
                    || {
                        self.session_seed
                            .as_ref()
                            .is_some_and(|seed| seed.state.flags.get(220))
                    },
                    |scripts| scripts.flags.get(220),
                );
                // The hero door hit reads config event flags 0
                // and 99 on the walk's first field Collision call.
                collision.door_event = interpreter
                    .as_deref()
                    .map(|scripts| scripts.flags.get(0) || scripts.flags.get(99));
                self.floor_stage_selected_mode(
                    assets,
                    sync,
                    Some(id),
                    &mut collision,
                    battle_floor,
                )?;
                if let Some(scripts) = interpreter.as_deref_mut() {
                    self.dispatch_pending_script_starts(assets, scripts)?;
                }
                if let Some(actor) = self.actors.get(id) {
                    if let Some(speed) = actor
                        .animation_speed_from_differ
                        .playing_speed(actor.animation.root_delta, actor.anim.data_attached())
                    {
                        self.animation.set_play_speed(&mut self.actors, id, speed);
                    }
                }
                self.animation.reflect_actor_differ(&mut self.actors, id);
                // Fix object 0x70009400 follows Reflect 0x9000 and carries the
                // clip-out bit.
                if !clipped {
                    self.fix_object_run(assets, id, sync)?;
                }
                // Stairs check 0x70009800 follows Fix object 0x9400 and
                // carries the clip-out bit. Only the field task registers it
                // (and removes it when it ends).
                if !clipped
                    && self.field_active
                    && let Some(actor) = self.actors.get_mut(id)
                {
                    stairs_check::character_run(actor)?;
                }
                self.event_leave.character_run(&mut self.actors, id);
                if let Some(scripts) = interpreter.as_deref_mut() {
                    self.event_leave.apply_pauses(&self.actors, scripts);
                }
                if !clipped {
                    self.camera_fade_actor(id);
                    if let Some(actor) = self.actors.get_mut(id) {
                        actor.billboards.compensate(actor.world_quaternion());
                    }
                }
            }
            // Every character has run, or none did: the selectable landscape
            // groups close.
            self.close_landscape_enable(assets, Some(&mut collision.enable))?;
            Ok(())
        })();
        if result.is_ok() {
            self.actors.finish_manager_run();
            self.faces.finish_actor_run(face_weighted);
        } else {
            // Earlier callbacks and shared Collision/Fall publications already
            // belong to the Run. Retain the exact failed cursor and refuse retry.
            self.actors.fail_manager_run();
        }
        result
    }

    pub(crate) fn run_event_leave_field(&mut self, flag: bool) {
        self.event_flag_zero = flag;
        let mut manager = std::mem::take(&mut self.event_leave);
        manager.field_run(&mut self.actors, flag);
        self.event_leave = manager;
    }

    pub(crate) fn event_leave_character_attach(&mut self, id: ActorId) {
        let mut manager = std::mem::take(&mut self.event_leave);
        manager.character_attach(&mut self.actors, id);
        self.event_leave = manager;
    }

    pub(crate) fn event_leave_parent_changed(&mut self, id: ActorId, parented: bool) {
        self.event_leave.character_parent_changed(id, parented);
    }

    pub(crate) fn eye_control_stage(
        &mut self,
        random: Option<&mut crate::rng::EngineRandom>,
    ) -> io::Result<()> {
        self.eye_control_stage_selected(random, None)
    }
    pub(crate) fn eye_control_stage_selected(
        &mut self,
        mut random: Option<&mut crate::rng::EngineRandom>,
        only: Option<ActorId>,
    ) -> io::Result<()> {
        use crate::head_look::eye::EyeDiagnostic;
        let strict_eye = self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict;
        let tick = self.tick;
        const NOTES: usize = 8;
        let mut notes: [Option<(u16, EyeDiagnostic)>; NOTES] = [None; NOTES];
        let mut written = 0usize;
        let mut bound = 0usize;
        for actor in self
            .actors
            .iter_mut()
            .filter(|actor| only.is_none_or(|id| id == actor.id))
        {
            if actor.clone_of.is_some()
                || !actor.data_attached
                || (only.is_none() && (actor.render.no_render || actor.halt_mask != 0))
            {
                continue;
            }
            actor.eye_uv_output = None;
            let slot = actor.id.index;
            let head = &mut actor.head_look;

            if !head.eye.enabled || !head.eye.bound {
                continue;
            }
            bound += 1;
            let random_mode = head.eye.move_byte & 0x0f;
            if strict_eye
                && random.is_none()
                && head.eye.halt == 0
                && !head.eye.travelling()
                && matches!(random_mode, 1 | 2)
            {
                // A bound automatic eye must draw from the shared session
                // Knuth stream at this exact option-manager position.
                let fault = crate::accuracy::UnsupportedBehavior::new(
                    "AM13",
                    format!(
                        "actor slot {slot} random eye mode {random_mode}: shared session RNG unavailable"
                    ),
                    tick,
                );
                return Err(fault.into_error());
            }
            if strict_eye && head.eye.halt == 0 && head.eye.model_morph_object.is_none() {
                return Err(crate::accuracy::UnsupportedBehavior::new(
                    "AM13",
                    format!("actor slot {slot} bound eye has no FSS object"),
                    tick,
                )
                .into_error());
            }
            let (published, diagnostic) = head.eye.process(
                random
                    .as_deref_mut()
                    .map(|rng| rng as &mut dyn crate::head_look::eye::EyeRandom),
            );
            let pair = head.eye.uv_shift();
            if published {
                actor.eye_uv_output = head
                    .eye
                    .model_morph_object
                    .map(|object| crate::head_look::eye::EyeUvOutput { object, pair });
            }
            if let Some(diagnostic) = diagnostic
                && let Some(entry) = notes.get_mut(written)
            {
                *entry = Some((slot, diagnostic));
                written += 1;
            }
        }

        let clone_copies: Vec<_> = self
            .actors
            .iter()
            .filter(|clone| only.is_none_or(|id| id == clone.id))
            .filter_map(|clone| {
                let master = self.actors.get(clone.clone_of?)?;
                Some((clone.id, master.head_look.eye.uv_shift()))
            })
            .collect();
        for (id, pair) in clone_copies {
            let Some(clone) = self.actors.get_mut(id) else {
                continue;
            };
            if clone.head_look.eye.model_morph_node.is_none() {
                continue;
            }
            let Some(object) = clone.head_look.eye.model_morph_object else {
                if strict_eye {
                    return Err(crate::accuracy::UnsupportedBehavior::new(
                        "AM13",
                        format!("clone slot {} has MorphObject but no FSS object", id.index),
                        tick,
                    )
                    .into_error());
                }
                continue;
            };
            clone.eye_uv_output = Some(crate::head_look::eye::EyeUvOutput { object, pair });
        }
        if bound != 0 {
            self.note_once(
                "session.eye.binding_gate",
                format!("eye control ran for {bound} model-bound character(s)"),
                Some(0x33),
            );
        }
        for entry in notes.into_iter().flatten() {
            let (slot, diagnostic) = entry;
            match diagnostic {
                EyeDiagnostic::AutomaticTypeNeedsRandom { kind } => self.note_once_dynamic(
                    format!("session.eye.random_unavailable:{kind}"),
                    "session.eye.random_unavailable",
                    format!(
                        "actor slot {slot} eye move type {kind} ({} eye move, {}): no session RNG, eye holds",
                        if kind == 1 { "normal" } else { "around" },
                        if kind == 1 {
                            "an occasional small glance"
                        } else {
                            "a wide random look"
                        },
                    ),
                    Some(0x33),
                ),
                EyeDiagnostic::EyeBallNumberOutOfRange { number } => self.note_once_dynamic(
                    format!("session.eye.eyeball_number:{number}"),
                    "session.eye.eyeball_number",
                    format!(
                        "set eye ball no({number}) on actor slot {slot} is four or above: refused"
                    ),
                    Some(0x33),
                ),
                EyeDiagnostic::NotBoundToPolygonObject => {}
            }
        }
        Ok(())
    }

    /// Report a map's file complete. The application's loading service calls
    /// this at a tick boundary; it is never called from inside a Run, so
    /// loading completion order cannot change script decisions or RNG
    /// consumption.
    pub fn complete_map_load(&mut self, map: u32) -> bool {
        let resources: Vec<_> = self
            .map
            .slots
            .slots()
            .iter()
            .filter_map(|slot| slot.resource)
            .filter(|resource| resource.map == map)
            .collect();
        resources.into_iter().fold(false, |changed, resource| {
            self.complete_map_request(resource) || changed
        })
    }

    pub fn complete_map_request(&mut self, resource: MapResource) -> bool {
        if !self
            .map
            .slots
            .slots()
            .iter()
            .any(|slot| slot.resource == Some(resource))
            || self.map.ready_maps.contains(&resource)
        {
            return false;
        }
        self.map.ready_maps.push(resource);
        true
    }

    fn prepare_map_entry(&mut self, assets: &mut dyn EventAssets, map: u32) -> io::Result<()> {
        if assets.prepare_map_load(map)? || self.policy.map_load_completes_immediately {
            self.complete_map_load(map);
            self.map.slots.mark_prepared(0);
        }
        Ok(())
    }

    /// Maps currently owned by the four background slots, in slot order. The
    /// host loading service uses this fixed-size view to
    /// reconstruct work after checkpoint restore: transient `SessionEvent`s
    /// are intentionally absent from checkpoints, while the slot
    /// records are part of the restored simulation state.
    #[must_use]
    pub fn resident_maps(&self) -> [Option<u32>; 4] {
        std::array::from_fn(|slot| {
            self.map.slots.slots()[slot]
                .resource
                .map(|resource| resource.map)
        })
    }

    /// Count ordinary and synchronous interpreter-owned requests consistently.
    fn record_request_seen(&mut self, request: &EngineRequest) {
        self.stats.requests_seen = self.stats.requests_seen.saturating_add(1);
        self.current_family = request.family();
        if let Some(slot) = self
            .stats
            .family_seen
            .get_mut(family_index(self.current_family))
        {
            *slot = slot.saturating_add(1);
        }
    }

    /// Execute one typed request.
    pub fn execute(
        &mut self,
        assets: &mut dyn EventAssets,
        request: EngineRequest,
    ) -> io::Result<()> {
        self.execute_with_script_values(assets, request, None)
    }

    fn check_script_request_accuracy(&mut self, request: &EngineRequest) -> io::Result<()> {
        if let Some(command) = request.command()
            && let Some((finding, form)) =
                crate::accuracy_guards::command_gap_in_world(command, self, self.slot_defaults)
            && !matches!(finding, "CB04" | "CB05" | "MA02")
        {
            let mut fault = crate::accuracy::UnsupportedBehavior::new(finding, form, self.tick);
            fault.opcode = Some(command.opcode);
            fault.offset = Some(command.offset);
            self.accuracy_limitation(fault, "continue with the partial preview handler")?;
        }
        Ok(())
    }

    fn execute_with_script_values(
        &mut self,
        assets: &mut dyn EventAssets,
        request: EngineRequest,
        mut script_values: Option<&mut crate::interpreter::ScriptValueAccess<'_>>,
    ) -> io::Result<()> {
        if let EngineRequest::Background(command) = &request
            && command.command.opcode == 0x4c
        {
            return self
                .background_global_command(assets, command.clone())
                .map(|_| ());
        }
        self.check_script_request_accuracy(&request)?;
        let mut owner_native_noop = false;
        if self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict {
            if let Some(command) = request.command() {
                if command.opcode == 0x4d
                    && crate::accuracy_guards::command_gap(command)
                        .is_some_and(|gap| gap.0 == "CB05")
                {
                    if self.map.data_map().is_none() {
                        owner_native_noop = true;
                    } else {
                        let name_mode = (command.argument >> 1) & 3;
                        let name = if name_mode == 1 {
                            let mut name = [0u8; 16];
                            if let Some(words) = command.operands.get(2..6) {
                                for (index, word) in words.iter().enumerate() {
                                    name[index * 4..index * 4 + 4]
                                        .copy_from_slice(&word.to_le_bytes());
                                }
                                Some(name)
                            } else {
                                None
                            }
                        } else if name_mode == 2 {
                            script_values.as_ref().and_then(|values| {
                                let defaults = values.character_context().0;
                                (defaults.status & 0x80 != 0).then_some(defaults.object_name)
                            })
                        } else {
                            None
                        };
                        let lookup = if matches!(name_mode, 1 | 2) {
                            match (self.map.data_map(), name) {
                                (Some(map), Some(name)) => {
                                    assets.background_node_exists(map, &name)?
                                }
                                // Cleared default-name bit selects a global effect.
                                (_, None) if name_mode == 2 => Some(true),
                                _ => None,
                            }
                        } else {
                            Some(true)
                        };
                        match lookup {
                            Some(false) => owner_native_noop = true,
                            Some(true) | None => {
                                let (finding, form) = if lookup == Some(true) {
                                    ("CB05", "resolved background auto-rate element")
                                } else {
                                    ("IN01", "background auto-rate owner lookup unavailable")
                                };
                                let mut fault = crate::accuracy::UnsupportedBehavior::new(
                                    finding, form, self.tick,
                                );
                                fault.opcode = Some(command.opcode);
                                fault.offset = Some(command.offset);
                                return Err(fault.into_error());
                            }
                        }
                    }
                }
            }
        }
        self.record_request_seen(&request);
        if owner_native_noop {
            self.executed();
            return Ok(());
        }
        match request {
            EngineRequest::LoadScriptFile { origin, id, .. } => {
                let tick = origin.tick;
                self.emit(SessionEvent::EventFileSelected { tick, file: id });
                self.executed();
            }
            EngineRequest::ReleaseScriptBuffer { script, .. } => {
                self.vibration.stop_source_kind(3)?;
                self.vibration_sources.scripts.remove(&script);
                self.sync_talk_window_owner();
                if let Some(release) = self.talk_resources.release_script(script) {
                    if release.closed_window {
                        self.release_talk_window(assets);
                    }
                } else if self.talk.runtime.window_open()
                    && self.talk.attach_mode == crate::message::AttachMode::ScriptMessages
                    && self.talk.origin_script == Some(script)
                {
                    self.refuse_accuracy(
                        "SC22",
                        "legacy talk provider did not retain the script RMF resource".to_owned(),
                    );
                }
                if self.accuracy_fault.is_none() {
                    self.executed();
                }
            }
            EngineRequest::GameSpeed { speed, .. } => {
                self.game_speed = speed;
                self.executed();
            }
            EngineRequest::SetSchedulePercent {
                character,
                percent_hundredths,
                ..
            } => {
                // Mode 2 does nothing without submanager 0x11 (battle).
                // Otherwise only the slot's character, through the person
                // lookup (which rewrites event values 9900..9911 only), selects
                // the record below 0x131; the slot variant takes no part.
                if !self.persons.retired {
                    let number = u32::from(character);
                    let number = if number < 9912 {
                        self.resolve_inventory_character(number)?
                    } else {
                        number
                    };
                    if let Ok(number) = u16::try_from(number)
                        && let Some(person) = self.persons.get_mut(number)
                    {
                        person.set_percent(percent_hundredths);
                        crate::person_progress::update_percent_bounds(
                            self,
                            assets,
                            number,
                            percent_hundredths,
                        )?;
                        self.sync_person_record(number);
                    }
                }
                self.executed();
            }
            EngineRequest::BackgroundLoad { origin, request } => {
                self.background_load_with_entry_random(
                    assets,
                    origin,
                    request,
                    map_change::ENTRY_SETTING_MAP_ARGUMENT,
                    script_values
                        .as_deref_mut()
                        .map(crate::interpreter::ScriptValueAccess::shared_random),
                )?;
                self.executed();
            }
            EngineRequest::Fade { request, .. } => {
                self.apply_fade(
                    request,
                    script_values
                        .as_deref_mut()
                        .map(crate::interpreter::ScriptValueAccess::shared_random),
                )?;
                self.executed();
            }
            EngineRequest::DebugText {
                layout,
                output,
                value,
                ..
            } => {
                if let Some(layout) = layout {
                    self.debug_text.layout(layout);
                }
                if let Some(output) = output {
                    use crate::debug_text::Output;
                    use crate::message::text_pool::{DEBUG_TEXT_ID, TextPoolOp};
                    // SJIS debug text converts the bytes before printing them.
                    let tokens = crate::debug_text::DebugTextState::print_bytes(&output, value)
                        .map(|bytes| {
                            let font = self.talk.font();
                            crate::message::text_pool::convert_sjis(&bytes, |code| {
                                font.and_then(|font| font.glyph_for_shift_jis(code))
                            })
                        });
                    let pool = &mut self.talk.runtime.text_pool;
                    // Command 0x8F: sub-modes 0 and 1 print SJIS text, which
                    // takes a slot for id 0xFA or answers -1 and makes nothing;
                    // with speed 0 every glyph looks up its cell at once, and a
                    // glyph with no cell has no sprite. Sub-mode 7 clears the
                    // id's messages and cells.
                    let (printed, dropped) = match &output {
                        Output::Literal { .. } | Output::Number { .. } => {
                            let (slot, dropped) = pool.text_out_sjis(
                                DEBUG_TEXT_ID,
                                crate::debug_text::OUTPUT_FONT_PAGE,
                                tokens.as_deref().unwrap_or_default(),
                            );
                            (slot >= 0, dropped)
                        }
                        Output::Clear => {
                            pool.apply(TextPoolOp::ClearById(i32::from(DEBUG_TEXT_ID)));
                            pool.apply(TextPoolOp::ClearTextCache(i32::from(DEBUG_TEXT_ID)));
                            (true, Vec::new())
                        }
                        Output::NoArm { .. } => (true, Vec::new()),
                    };
                    let tick = self.tick;
                    if printed {
                        self.debug_text.output_pooled(tick, &output, value, dropped);
                    } else {
                        self.debug_text.refuse();
                    }
                }
                self.executed();
            }
            EngineRequest::Equipment { request, .. } => {
                if let (Some(values), Some(seed)) =
                    (script_values.as_deref_mut(), self.session_seed.as_mut())
                {
                    seed.state.set_hero_speed_setting(values.get(52)? as i32);
                    for flag in special_effects::field_effect_flags() {
                        seed.state
                            .set_config_event_flag(flag, values.flags().get(flag));
                    }
                }
                self.apply_equipment(assets, request)?;
                if let (Some(values), Some(seed)) =
                    (script_values.as_deref_mut(), self.session_seed.as_ref())
                {
                    values.set(52, seed.state.global_values[52]);
                    for flag in special_effects::field_effect_flags() {
                        values.set_flag(flag, seed.state.flags.get(flag));
                    }
                }
                self.executed();
            }
            EngineRequest::HeadLook {
                character,
                variant,
                request,
                ..
            } => match self.actors.find(u32::from(character), u32::from(variant)) {
                Some(id) => {
                    self.apply_head_look(id, &request);
                    self.executed();
                }
                None => {
                    self.note_once_dynamic(
                        format!("session.actor.head_look_missing:{character}"),
                        "session.actor.head_look_missing",
                        format!(
                            "EngineRequest::HeadLook target character {character}/{variant} not live"
                        ),
                        Some(0x2d),
                    );
                    self.diagnosed();
                }
            },
            EngineRequest::WorldClock {
                request,
                event_value,
                ..
            } => {
                let write = self.world_clock_command(request, event_value)?;
                if let (Some(values), Some((id, value))) = (script_values.as_deref_mut(), write) {
                    values.set(id, value);
                } else if let Some(write) = write
                    && self.pending_event_values.len() < crate::actors::ACTOR_SLOTS
                {
                    // Direct World probes have no script-data owner. Retain their
                    // bounded pending fallback for the caller to observe.
                    self.pending_event_values.push(write);
                }
            }
            EngineRequest::Actor(command) => {
                self.actor_semantics_command_with_values(
                    assets,
                    command.origin,
                    &command.command,
                    script_values,
                )?;
            }
            EngineRequest::Background(command) => {
                if command.command.opcode == 0x4e {
                    self.background_animation_query(assets, &command.command, script_values)?;
                } else {
                    self.background_command(
                        assets,
                        command.origin,
                        &command.command,
                        script_values,
                    )?;
                }
            }
            EngineRequest::Camera(command) => {
                self.camera_command_with_values(
                    assets,
                    command.origin,
                    &command.command,
                    script_values,
                )?;
            }
            EngineRequest::Message(command) => {
                self.message_command(
                    assets,
                    command.origin,
                    &command.command,
                    command.resolved_character,
                    script_values,
                )?;
            }
            EngineRequest::Audio(command) => {
                self.audio_command(
                    assets,
                    command.origin,
                    &command.command,
                    script_values.as_deref_mut(),
                )?;
            }
            EngineRequest::Effect(command) => {
                let opcode = command.command.opcode;
                if opcode == 0x68 {
                    // The AA store is made before reading the persistence
                    // control, so a refused remainder keeps it.
                    let changed = match self
                        .global_visual
                        .command(&command.command, &mut self.application.flags_174)
                    {
                        Ok(changed) => changed,
                        Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                            self.diagnosed();
                            let mut fault = crate::accuracy::UnsupportedBehavior::new(
                                "CB10d",
                                format!("command 0x68 persistence stores: {error}"),
                                self.tick,
                            );
                            fault.opcode = Some(opcode);
                            fault.offset = Some(command.command.offset);
                            self.accuracy_limitation(
                                fault,
                                "keep the AA store and omit the persistence stores",
                            )?;
                            false
                        }
                        Err(error) => return Err(error),
                    };
                    if changed {
                        let message = if command.command.argument & 1 == 0 {
                            "command 0x68 kept its selected persistence stores for the main loop"
                        } else if self.global_visual.source_qualified_host_aa() {
                            "command 0x68 kept its raw AA store and pending main-loop packet"
                        } else {
                            "command 0x68 kept its raw AA store and rebuild request; no host AA"
                        };
                        self.note_once(
                            "session.global-visual.raw-store",
                            message.to_owned(),
                            Some(opcode),
                        );
                    }
                } else if crate::script_sprites::State::handles(opcode) {
                    if self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict
                        && self.script_sprites.move_native_noop(&command.command)
                    {
                        return Ok(());
                    }
                    let result = self
                        .script_sprites
                        .command_with_assets(&command.command, assets)?;
                    if opcode == 0x61 && command.command.argument & 31 == 3 {
                        self.application.invalidate_talk_primitive();
                    }
                    for diagnostic in result.diagnostics {
                        self.note(
                            Severity::Warning,
                            diagnostic.code(),
                            format!("{diagnostic:?}"),
                            Some(opcode),
                        );
                    }
                } else {
                    self.note_effect_unrouted(opcode);
                    self.unowned_family("effect", &command.command)
                }
            }
            EngineRequest::Movie(command) => self.movie_command(command.origin, &command.command),
            EngineRequest::Vibration(command) => {
                self.vibration_command(assets, command, script_values.as_deref())?;
            }
            EngineRequest::Person(command) => {
                self.person_command(
                    assets,
                    command.origin,
                    &command.command,
                    script_values.as_deref_mut(),
                )?;
            }
            EngineRequest::Battle(command) => {
                if command.command.opcode == 0x18 {
                    self.party_command(assets, &command.command, script_values.as_deref_mut())?;
                } else if matches!(command.command.opcode, 0x16 | 0x17) {
                    self.prepare_battle_transition(&command.command, script_values.as_deref_mut())?;
                } else if self.battle_script_command(
                    assets,
                    &command.command,
                    script_values.as_deref_mut(),
                )? {
                } else if !self.special_effect_command(
                    assets,
                    &command.command,
                    script_values.as_deref_mut(),
                )? {
                    self.unowned_family("battle", &command.command);
                }
            }
            EngineRequest::CharaPut(command) => {
                // `0xE0`-`0xE2` are `actor_semantics::OPCODES` rows: the
                // life-flag attach and file-182 group commands execute through
                // the actor planner. E2 uses the interpreter's own RNG.
                self.actor_semantics_command_with_values(
                    assets,
                    command.origin,
                    &command.command,
                    script_values,
                )?;
            }
            EngineRequest::Inventory(command) => {
                self.apply_inventory(&command.command, script_values)?;
            }
            EngineRequest::ScriptSystem(command) => match command.command.opcode {
                0x1e => {
                    self.packing_command(assets, &command.command)?;
                }
                0x1f => {
                    let gate = self.native_pause_gate();
                    if self.script_pause.command_1f(command.command.word(0)?, gate)
                        == script_pause::PauseAdmission::Unknown
                    {
                        self.refuse_accuracy(
                            "SC21",
                            "pause gate unknown: application or background state missing"
                                .to_owned(),
                        );
                    } else {
                        self.executed();
                    }
                }
                0x0a if self.apply_zero_mode_request(&command.command) => {}
                0x0a if self.apply_battle_transition(command.origin, &command.command) => {}
                0x0a if self.apply_camp_mode_request(&command.command) => {}
                0x0a if self.apply_title_mode_request(&command.command) => {}
                0x0a if self.apply_unhandled_mode_request(&command.command) => {}

                0x1c => {
                    self.apply_entry_context(assets, &command.command, script_values.as_deref());
                    self.executed();
                }
                _ => self.unowned_family("script", &command.command),
            },
        }
        Ok(())
    }

    /// Source I/O occurs at the host boundary before the next Run, never on
    /// an invented optical-drive countdown. Requests and immutable bytes are checkpointed.
    pub(crate) fn prepare_pending_script_resources(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<()> {
        assets.prepare_script_resource_metadata()?;
        let pending: Vec<_> = self.packing_files.pending().collect();
        for (row, file, _, generation) in pending {
            let bytes = assets.prepare_packing_file(file)?.ok_or_else(|| {
                crate::accuracy::UnsupportedBehavior::new(
                    "SC20",
                    "packing source preparation is unowned",
                    self.tick,
                )
                .into_error()
            })?;
            self.packing_files.complete(row, generation, bytes)?;
        }
        assets.set_packing_files(&self.packing_files);
        self.prepare_pending_shared_model_reads(assets)?;
        let pending: Vec<_> = self.character_files.pending().collect();
        for request in pending {
            let bytes = match request.source.packed_bytes() {
                Some(bytes) => Some(bytes),
                None => match assets.prepare_character_file(request.source.span()) {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        self.character_files.fail(request.key, request.incarnation);
                        return Err(error);
                    }
                },
            };
            if let Some(bytes) = bytes {
                self.character_files
                    .complete_loaded(request.key, request.incarnation, bytes)?;
            } else {
                self.character_files.fail(request.key, request.incarnation);
            }
        }
        let pending: Vec<_> = self.talk_resources.pending().collect();
        for (slot, number, ticket) in pending {
            let bytes = assets.prepare_fixed_message_data(number)?;
            self.talk_resources.complete(slot as u8, ticket, bytes);
        }
        self.prepare_global_vibration(assets)?;
        self.prepare_vibration_sources()?;
        Ok(())
    }

    fn sync_talk_window_owner(&mut self) {
        if !self.talk.runtime.window_open() {
            self.talk_resources.close_window();
        }
    }

    fn release_talk_window(&mut self, assets: &mut dyn EventAssets) {
        let mut channel = audio::VoiceChannel {
            tick: self.tick,
            generation: self.audio_generation,
            voice_timing: self.policy.voice_timing,
            dual_voice_wait: self.policy.dual_voice_wait,
            voice_slot_release: self.policy.voice_slot_release_runs,
            voice_load: self.policy.voice_load_runs,
            state: &mut self.audio,
            assets,
            requests: &mut self.audio_requests,
            notes: &mut self.audio_notes,
            speaker_pans: &[],
        };
        self.talk.release_resource(self.tick, &mut channel);
        self.drain_message_events();
    }

    fn packing_command(
        &mut self,
        assets: &mut dyn EventAssets,
        command: &DecodedCommand,
    ) -> io::Result<()> {
        let row = usize::from(command.argument >> 4);
        if command.argument & 1 != 0 {
            self.packing_files.release(row);
            assets.set_packing_files(&self.packing_files);
            self.executed();
            return Ok(());
        }
        let file = command.word(0)? as u16;
        self.request_packing_file(assets, row, file)?;
        self.executed();
        Ok(())
    }

    pub(crate) fn request_packing_file(
        &mut self,
        assets: &mut dyn EventAssets,
        row: usize,
        file: u16,
    ) -> io::Result<()> {
        if row >= packing_files::ROWS || file == 0 {
            return Ok(());
        }
        let Some(size) = assets.packing_file_size(file)? else {
            self.refuse_accuracy("SC20", "packing source metadata is unowned");
            return Ok(());
        };
        if size == 0 || self.packing_files.rows()[row].disk() == Some(2425 + u32::from(file)) {
            return Ok(());
        }
        let admission = match self.build {
            GameBuild::Usa | GameBuild::Japan => Some(true),
            GameBuild::Debug => self
                .session_seed
                .as_ref()
                .map(|seed| seed.entry.global_status & (1u64 << 33) != 0),
            _ => None,
        };
        let Some(admission) = admission else {
            self.refuse_accuracy("SC20", "packing flag unknown for this build/state");
            return Ok(());
        };
        self.packing_files.load(row, file, Some(size), admission);
        assets.set_packing_files(&self.packing_files);
        Ok(())
    }

    fn executed(&mut self) {
        self.stats.requests_executed = self.stats.requests_executed.saturating_add(1);
        if let Some(slot) = self
            .stats
            .family_executed
            .get_mut(family_index(self.current_family))
        {
            *slot = slot.saturating_add(1);
        }
    }
    fn diagnosed(&mut self) {
        self.stats.requests_diagnosed = self.stats.requests_diagnosed.saturating_add(1);
        if let Some(slot) = self
            .stats
            .family_diagnosed
            .get_mut(family_index(self.current_family))
        {
            *slot = slot.saturating_add(1);
        }
    }

    /// A family this session does not own at all. Reported once per opcode, so
    /// a long run keeps the diagnostic set readable while the per-execution
    /// count stays exact in [`WorldStats`].
    fn unowned_family(&mut self, family: &'static str, command: &DecodedCommand) {
        if self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict
            && !crate::accuracy_guards::known_native_noop(command)
            && self.accuracy_fault.is_none()
        {
            let mut fault = crate::accuracy::UnsupportedBehavior::new(
                "IN01",
                format!("{family} unsupported"),
                self.tick,
            );
            fault.opcode = Some(command.opcode);
            fault.offset = Some(command.offset);
            self.accuracy_fault = Some(fault);
        }
        self.diagnosed();
        if self.policy.accuracy == crate::accuracy::AccuracyPolicy::Preview
            && !crate::accuracy_guards::known_native_noop(command)
        {
            let finding = crate::accuracy_guards::command_gap(command).map_or("IN01", |gap| gap.0);
            let mut fault = crate::accuracy::UnsupportedBehavior::new(
                finding,
                format!("{family} unsupported"),
                self.tick,
            );
            fault.opcode = Some(command.opcode);
            fault.offset = Some(command.offset);
            let _ = self.accuracy_limitation(
                fault,
                "record request without applying the unowned effect; continue simulation",
            );
        }
        let row = table::info(command.opcode);
        let opcode = command.opcode;
        let code: &'static str = match family {
            "camera" => "session.camera.unowned",
            "message" => "session.message.unowned",
            "audio" => "session.audio.unowned",
            "effect" => "session.effect.unowned",
            "movie" => "session.movie.unowned",
            "vibration" => "session.vibration.unowned",
            "person" => "session.person.unowned",
            "battle" => "session.battle.unowned",
            "charaput" => "session.charaput.unowned",
            "inventory" => "session.inventory.unowned",
            _ => "session.script.unowned",
        };
        // One row per opcode: keying on the code alone would collapse a whole
        // family into one line and hide which opcodes an event actually used.
        let key = format!("{code}:{opcode:#04x}");
        if self
            .diagnostics
            .iter()
            .any(|event| event.message.starts_with(&key))
        {
            return;
        }
        let message = format!(
            "{key} — {}; {family} unsupported, request not applied",
            row.name,
        );
        self.note(Severity::Warning, code, message, Some(opcode));
    }

    /// Deleting the primary slot's data releases scene camera movement and
    /// initializes the rail owner; empty/unattached and secondary deletion do
    /// neither.
    fn detach_primary_scene(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
    ) -> io::Result<()> {
        if self.map.slots.slots()[0].status & 0x40 == 0 {
            return Ok(());
        }
        let outgoing = self.map.slots.slots()[0].resource;
        self.map.environment_colour = Some(0);
        self.camera_system.system.set_environment_colour(0);
        for actor in self.actors.iter_mut() {
            if let Some(crate::placement::Attachment::BackgroundRoot { transform, .. }) =
                actor.attachment
            {
                actor.placement = transform.local;
                actor.attachment = None;
                actor.attachment_serial = 0;
                actor.display_world = None;
            }
        }
        self.map.object_display = Default::default();
        self.map.object_visibility.clear_writes();
        self.camera_system.native_primary_detach();
        self.map.environment.detach_primary();
        self.vibration.stop_source_kind(2)?;
        self.pending_script_starts
            .retain(|start| start.mode != map_change::MAP_SCRIPT_MODE);
        if let Some(scripts) = interpreter {
            scripts.stop_mode(
                &mut WorldHost {
                    world: self,
                    assets,
                },
                map_change::MAP_SCRIPT_MODE,
            )?;
            if self.map.slots.slots()[0].resource != outgoing {
                return Err(io::Error::other(
                    "primary map replaced during script cleanup",
                ));
            }
        }
        self.map_script_running = false;
        self.sync_talk_window_owner();
        if self.talk_resources.release(3).closed_window {
            self.release_talk_window(assets);
        }
        self.stop_map_sound_bank()?;
        self.map.animation.detach();
        self.map.object_animation.clear();
        self.map.slots.detach_primary_tree();
        self.map.environment.tree_detached = true;
        self.reconcile_background_globals()?;
        Ok(())
    }

    fn replaces_primary(&self, request: &BackgroundLoad) -> bool {
        let slot = &self.map.slots.slots()[0];
        request.slot == 0
            && request.map < lycoris_formats::catalog::MAP_ID_LIMIT
            && (u32::from(slot.map) != request.map || slot.status & 1 != 0)
    }

    pub(crate) fn delete_background_data(&mut self, index: usize) -> io::Result<bool> {
        let existed = self
            .map
            .slots
            .slots()
            .get(index)
            .is_some_and(|slot| slot.status != 0);
        if index == 0 {
            self.detach_primary_scene(&mut NoAssets, None)?;
        }
        let result = self.map.slots.delete_data(index, |_, entry| {
            entry.resource = None;
            Ok(())
        });
        self.reconcile_background_globals()?;
        result?;
        if existed {
            if index == 0 {
                self.map.animation.set_halt(0, 0xff);
                self.map.object_visibility.clear_writes();
            } else if let Some(halt) = self.map.secondary_animation_halts.get_mut(index - 1) {
                *halt = 0;
            }
        }
        Ok(existed)
    }

    #[cfg(test)]
    pub(crate) fn swap_background_data(
        &mut self,
        selected: usize,
        delete_current: bool,
    ) -> io::Result<bool> {
        self.swap_background_with_scripts(selected, delete_current, &mut NoAssets, None)
    }

    fn swap_background_with_scripts(
        &mut self,
        selected: usize,
        delete_current: bool,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
    ) -> io::Result<bool> {
        let attached = self.map.slots.slots()[0].status & 0x40 != 0;
        let can_change = selected != 0
            && selected < self.map.slots.slots().len()
            && self.map.slots.slots()[0].status & 3 == 0
            && self.map.slots.slots()[selected].status & 3 == 0;
        if can_change && attached {
            self.detach_primary_scene(assets, interpreter)?;
        }
        let changed = self.map.slots.swap_bg_data(selected, delete_current);
        if changed {
            let incoming = self.map.secondary_animation_halts[selected - 1];
            self.map.secondary_animation_halts[selected - 1] = if delete_current {
                0
            } else {
                self.map.animation.halt_byte()
            };
            self.map.animation.set_halt(incoming, 0xff);
            // Slot 0 now holds another tree.
            self.map.object_visibility.clear_writes();
        }
        self.reconcile_background_globals()?;
        Ok(changed)
    }

    fn background_load(
        &mut self,
        assets: &mut dyn EventAssets,
        origin: RequestOrigin,
        request: BackgroundLoad,
    ) -> io::Result<()> {
        self.background_load_with_entry(
            assets,
            origin,
            request,
            map_change::ENTRY_SETTING_MAP_ARGUMENT,
        )
    }

    fn background_load_with_entry(
        &mut self,
        assets: &mut dyn EventAssets,
        origin: RequestOrigin,
        request: BackgroundLoad,
        entry_argument: u16,
    ) -> io::Result<()> {
        self.background_load_with_entry_random(assets, origin, request, entry_argument, None)
    }

    /// Loads the data with the shared Random a slot-0 map setting's tree
    /// building draws its flares from (`None` leaves them to the Modifiers
    /// phase).
    fn background_load_with_entry_random(
        &mut self,
        assets: &mut dyn EventAssets,
        origin: RequestOrigin,
        request: BackgroundLoad,
        entry_argument: u16,
        random: Option<&mut crate::rng::EngineRandom>,
    ) -> io::Result<()> {
        let build = self.build;
        let slot = usize::from(request.slot);
        let map = request.map;
        let mut released = false;
        let mut replaced = false;
        if self.replaces_primary(&request) {
            self.detach_primary_scene(assets, None)?;
        }
        let next_serial = &mut self.map.next_load_serial;
        let result = self.map.slots.load_ordinary(
            request,
            |map| {
                // The map file number is 0 for an id >= 1000, and the load
                // returns -1 before deleting the old data.
                Ok((map < lycoris_formats::catalog::MAP_ID_LIMIT)
                    .then(|| Some(DiskIndex(lycoris_formats::catalog::MAP_BASE + map))))
            },
            |_, slot| {
                replaced = true;
                if slot.status != 0 {
                    released = true;
                }
                slot.resource = None;
                slot.status = 0;
                Ok(())
            },
            |disk| {
                let serial = *next_serial;
                *next_serial = next_serial
                    .checked_add(1)
                    .ok_or_else(|| io::Error::other("map request serial exhausted"))?;
                Ok(LoadStart::Started(MapResource { map, disk, serial }))
            },
        );
        // The replacement may have retired the old owner before a later
        // allocation/serial error. Reconcile the actual slots on either path.
        self.reconcile_background_globals()?;
        if replaced {
            if slot == 0 {
                self.map.animation.set_halt(0, 0xff);
            } else if let Some(halt) = self.map.secondary_animation_halts.get_mut(slot - 1) {
                *halt = 0;
            }
        }
        let result = result?;
        let _ = build;
        let tick = origin.tick;
        if released {
            self.emit(SessionEvent::MapReleased { tick, slot });
        }
        if result >= 0 {
            let disk = self
                .map
                .slots
                .slots()
                .get(slot)
                .and_then(|entry| entry.resource)
                .and_then(|resource| resource.disk);
            self.emit(SessionEvent::MapLoadRequested {
                tick,
                slot,
                map,
                disk,
            });
            if slot == 0 {
                if result != 1 {
                    self.map.animation.detach();
                    self.map.environment.detach_primary();
                    self.map.object_animation.clear();
                    self.camera_system.reset_scene_objects();
                }
                if self.field_active {
                    if result != 1 {
                        self.map.displayed = None;
                    }
                } else {
                    self.enter_slot_zero_map(assets, map, result == 1, entry_argument, random)?;
                }
            }
        } else {
            self.note(
                Severity::Warning,
                "session.map.load_refused",
                format!(
                    "opcode 0x40 map {map} slot {slot}: load data refused (map ids below 1000 only)"
                ),
                Some(0x40),
            );
        }
        Ok(())
    }

    pub(crate) fn enter_native_title_map(
        &mut self,
        assets: &mut dyn EventAssets,
        map: u32,
    ) -> io::Result<()> {
        self.background_load_with_entry(
            assets,
            RequestOrigin {
                tick: self.tick,
                slot: 0,
                mode: 3,
                script: 256,
            },
            crate::background::BackgroundLoad {
                slot: 0,
                map,
                option: false,
            },
            0,
        )?;

        self.prepare_map_entry(assets, map)?;
        let _ = map_change::setting_map_with_init_suppressed(self, assets, 2, true)?;

        self.map.visibility.set_display(0, true);
        self.camera_system = SessionCamera {
            display_option: self.camera_system.display_option,
            ..SessionCamera::default()
        };
        let outcomes = {
            let mut source = AssetCameraScene {
                assets,
                map: Some(map),
                frame: 0.0,
                map_frame: self.map.animation.frame,
            };
            let mut scene = camera::CameraScene {
                source: &mut source,
                screen: camera::DEFAULT_SCREEN,
            };
            [
                crate::camera_runtime::CameraRequest::SelectCamera {
                    selector: 1,
                    cut: 2,
                },
                crate::camera_runtime::CameraRequest::SetCameraTarget {
                    selector: 1,
                    cut: 2,
                },
            ]
            .map(|request| self.camera_system.apply(request, &mut scene))
        };
        for outcome in outcomes {
            match outcome {
                CameraOutcome::Applied => {}
                CameraOutcome::SceneUnresolved(name) => self.note(
                    Severity::Warning,
                    "session.title.camera_unresolved",
                    format!(
                        "title camera selector{} cut{} target{} unresolved",
                        name.selector, name.cut, name.target
                    ),
                    None,
                ),
                CameraOutcome::Reported(diagnostic) => self.note_camera(diagnostic, 0x50),
                CameraOutcome::Unowned(message) => {
                    return Err(io::Error::new(io::ErrorKind::Unsupported, message));
                }
            }
        }
        Ok(())
    }

    fn enter_slot_zero_map(
        &mut self,
        assets: &mut dyn EventAssets,
        map: u32,
        already_resident: bool,
        argument: u16,
        random: Option<&mut crate::rng::EngineRandom>,
    ) -> io::Result<()> {
        self.map.displayed = Some(map);
        if !self.policy.slot_zero_load_enters_settled || self.map.animation.settled {
            return Ok(());
        }
        self.note_once(
            "session.map.slot_zero_entry",
            format!(
                "opcode 0x40 slot 0 for map {map}: entered as already settled, counter at zero{}",
                if already_resident {
                    " (this load was already resident)"
                } else {
                    ""
                }
            ),
            Some(0x40),
        );
        self.diagnosed();

        self.prepare_map_entry(assets, map)?;
        let _ = map_change::setting_map_with_random(self, assets, argument, false, random)?;
        Ok(())
    }

    pub(crate) fn enter_trigger_map(
        &mut self,
        assets: &mut dyn EventAssets,
        origin: &crate::trigger_entry::TriggerMapOrigin,
        preview_pose: Option<crate::trigger_entry::AuthoredPreviewPose>,
        init_entry: bool,
        terminal_init: bool,
    ) -> io::Result<()> {
        let map = origin.map;
        let entry_argument = if terminal_init {
            map_change::INIT_TRIGGER_RESUME_SETTING_MAP_ARGUMENT
        } else {
            map_change::FIELD_ENTRY_SETTING_MAP_ARGUMENT
        };
        self.note(
            Severity::Info,
            "session.entry.trigger_map",
            format!(
                "map {map} entered before tick 1 from starting-map source {}, stand {} ({}), map setting argument {entry_argument}",
                origin.selected_trigger,
                origin.stand,
                origin.stand_source.as_str(),
            ),
            Some(0x40),
        );

        if let Ok(word) = u16::try_from(map) {
            self.entry_context.set_map(word);
        }
        if let Some(pose) = preview_pose {
            self.entry_context.set_stand(0);
            self.entry_context.set_saved(
                Some([pose.position[0], pose.position[1], pose.position[2], 1.0]),
                None,
            );
            self.note(
                Severity::Info,
                "session.entry.authored_preview_pose",
                format!(
                    "authored-preview map {map} has no stand position; uses opcode 0x30 at payload offset {:#x}, position {:?}",
                    pose.offset, pose.position,
                ),
                Some(0x30),
            );
        } else {
            self.entry_context.set_stand(origin.stand);
        }
        if init_entry {
            self.fade.replace(
                0,
                ColorFade::new(
                    0,
                    map_change::CHANGE_FADE_END,
                    0.0,
                    map_change::CHANGE_FADE_FLAGS,
                    0,
                )?,
            )?;
            self.note(
                Severity::Info,
                "session.entry.init_fade_inherited",
                format!("init-trigger map {map} starts with fade slot 0 held black"),
                Some(0x67),
            );
        }
        self.background_load_with_entry(
            assets,
            RequestOrigin {
                tick: 0,
                slot: 0,
                mode: 0,
                script: 0,
            },
            crate::background::BackgroundLoad {
                slot: 0,
                map,
                option: false,
            },
            entry_argument,
        )?;
        Ok(())
    }

    pub(crate) fn inherit_entry_visibility(
        &mut self,
        map: u32,
        visibility: background::BackgroundVisibility,
        runs: u32,
        run_limit: u32,
    ) -> io::Result<()> {
        if self.map.displayed != Some(map) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "entry visibility does not belong to the displayed map",
            ));
        }
        let applied = visibility.applied();
        self.map.visibility = visibility;
        self.note(
            Severity::Info,
            "session.entry.visibility_inherited",
            format!(
                "map {map} inherits {applied} opcode 0x47 writes from field setup after {runs} frames (cap {run_limit})"
            ),
            Some(0x47),
        );
        Ok(())
    }

    pub(crate) fn prewarm_authored_preview_ground(
        &mut self,
        assets: &mut dyn EventAssets,
        pose: crate::trigger_entry::AuthoredPreviewPose,
    ) -> io::Result<()> {
        self.floor_stage(assets, 0.0)?;
        self.close_landscape_enable(assets, None)?;
        self.note(
            Severity::Info,
            "session.entry.authored_preview_ground",
            format!(
                "field floor tail evaluated at tick 0 after opcode 0x30 offset {:#x}",
                pose.offset,
            ),
            Some(0x30),
        );
        Ok(())
    }

    fn apply_entry_context(
        &mut self,
        assets: &mut dyn EventAssets,
        command: &DecodedCommand,
        script_values: Option<&crate::interpreter::ScriptValueAccess<'_>>,
    ) {
        let decoded = crate::trigger_entry::command_1c(command.argument, &command.operands);
        if let Some(map) = decoded.map {
            self.entry_context.set_map(map);
        }
        // The quads a row that keeps its number at 1000 or more leaves in the
        // caller's two saved vectors.
        let mut saved = (None, None);
        if let Some(stand) = decoded.stand {
            if decoded.abstraction {
                // The abstract stand number: `Some(None)` when the row resolves
                // below 1000, `Some(Some(quads))` when it keeps the number and
                // copies the caller's vectors.
                let row = match stand {
                    1000..=1009 => script_values
                        .filter(|values| {
                            values.character_context().1.local[(stand - 1000) as usize] < 1000
                        })
                        .map(|_| None),
                    // The default character's collision byte
                    // replaces the number only when that class exists.
                    1010 => {
                        let (raw, variant) = self.slot_defaults;
                        let character = match raw {
                            1..=9899 => Some(u32::from(raw)),
                            9900 => Some(u32::from(self.policy.current_character)),
                            other => self.resolve_inventory_character(u32::from(other)).ok(),
                        };
                        character
                            .and_then(|character| self.actors.find(character, u32::from(variant)))
                            .and_then(|id| self.actors.get(id))
                            .is_some_and(|actor| actor.collision_present)
                            .then_some(None)
                    }
                    // The script's position/rotation values, swapped for 1013.
                    1011 | 1013 => script_values.map(|values| {
                        let (float_slot, angle_slot) = values.stand_vectors();
                        Some(if stand == 1011 {
                            (float_slot, angle_slot)
                        } else {
                            (angle_slot, float_slot)
                        })
                    }),
                    // With config flag 220 set, the caller's battle character
                    // names the stand whose position lookup writes both quads,
                    // except the rotation's w. Only an inline rotation leaves
                    // nothing unwritten.
                    1012 if decoded.rotation.is_some() => script_values
                        .filter(|values| values.flags().get(220))
                        .and_then(|values| {
                            let (defaults, _) = values.character_context();
                            self.battle_formation_stand(defaults.character, defaults.variant)?
                        })
                        .and_then(|stand| {
                            let map = self.map.data_map()?;
                            assets
                                .map_stand_position(map, stand)
                                .ok()?
                                .filter(|pose| !pose.empty)
                        })
                        .map(|pose| {
                            let [x, y, z] = pose.authored;
                            let [rx, ry, rz] = pose.rotation;
                            Some(([x, y, z, 1.0], [rx, ry, rz, 0.0]))
                        }),
                    _ => None,
                };
                match row {
                    // The original code's low six bits are stored,
                    // not the resolved stand.
                    Some(None) => self.entry_context.set_stand(stand),
                    Some(Some((position, rotation))) => {
                        self.entry_context.set_stand(0);
                        saved = (Some(position), Some(rotation));
                    }
                    // Stand 0 is kept and both saved quads point at stack the
                    // row left unwritten; inline position and rotation replace
                    // both, which defines it.
                    None if decoded.position.is_some() && decoded.rotation.is_some() => {
                        self.entry_context.set_stand(0);
                    }
                    None => self.note_once_dynamic(
                        format!("session.entry.stand_abstraction:{stand}"),
                        "session.entry.stand_abstraction",
                        format!(
                            "opcode 0x1c stand-position number {stand} resolves no vectors; configured stand word kept"
                        ),
                        Some(0x1c),
                    ),
                }
            } else {
                self.entry_context.set_stand(stand);
            }
        }

        // Inline quads replace the row's, and either one
        // present writes both saved quads (a missing one is zeroed).
        let position = decoded.position.or(saved.0);
        let rotation = decoded.rotation.or(saved.1);
        if position.is_some() || rotation.is_some() {
            self.entry_context.set_saved(position, rotation);
        }
    }

    pub(crate) fn setting_map_placement(
        &mut self,
        assets: &mut dyn EventAssets,
        opcode: u8,
    ) -> io::Result<()> {
        let Some(map) = self.map.displayed else {
            return Ok(());
        };
        if !self.entry_context.written {
            self.note_once(
                "session.entry.context_unwritten",
                "map setting placement: configured stand word never written; character keeps its position"
                    .to_owned(),
                Some(opcode),
            );
            return Ok(());
        }
        let stand = self.entry_context.stand();
        let character = u32::from(self.policy.current_character);
        let mut ground = None;
        let (position, rotation, snapped) = if stand == 0 {
            let saved = self.entry_context.position;
            let hit = assets.ground_height(Some(map), [saved[0], saved[1], saved[2]])?;
            ground = hit;
            let (y, snapped) = match hit {
                Some(hit) if hit.accepted => (hit.height, true),
                _ => (saved[1], false),
            };
            let rotation = self.entry_context.rotation;
            (
                [saved[0], y, saved[2]],
                [rotation[0], rotation[1], rotation[2]],
                snapped,
            )
        } else {
            let Some(pose) = assets.map_stand_position(map, stand)? else {
                self.note(
                    Severity::Warning,
                    "session.entry.stand_unresolved",
                    format!("map {map} has no stand record {stand}; character keeps its position"),
                    Some(opcode),
                );
                return Ok(());
            };
            if pose.empty {
                self.note(
                    Severity::Warning,
                    "session.entry.stand_empty",
                    format!("map {map} stand record {stand} is empty; character placed at origin"),
                    Some(opcode),
                );
                ([0.0; 3], [0.0; 3], false)
            } else {
                let hit = assets.ground_height(Some(map), pose.authored)?;
                ground = hit;
                let (y, snapped) = match hit {
                    Some(hit) if hit.accepted => (hit.height, true),
                    _ => (pose.authored[1], false),
                };
                if !snapped {
                    self.note(
                        Severity::Info,
                        "session.entry.stand_unsnapped",
                        format!("map {map} has no landscape under stand {stand}; record Y kept"),
                        Some(opcode),
                    );
                }
                (
                    [pose.authored[0], y, pose.authored[2]],
                    pose.rotation,
                    snapped,
                )
            }
        };
        self.entry_stand = Some(crate::trigger_entry::EntryStand {
            character,
            stand,
            map,
            position,
            rotation,
            snapped,
            ground,
        });

        self.apply_entry_stand();
        Ok(())
    }

    pub(crate) fn apply_entry_stand(&mut self) {
        let Some(stand) = self.entry_stand else {
            return;
        };
        let Some(id) = self
            .actors
            .iter()
            .find(|actor| actor.number == stand.character)
            .map(|actor| actor.id)
        else {
            return;
        };
        let Some(actor) = self.actors.get_mut(id) else {
            return;
        };

        actor.floor.land_normal = stand.ground.map_or(0, |hit| hit.payload);
        actor.floor.land_event = stand.ground.map_or(0, |hit| hit.land_event);
        actor.floor.land_camera = stand.ground.map_or(0, |hit| hit.camera_payload);
        actor.floor.group = stand.ground.map_or(0, |hit| hit.group);

        actor.floor.unlimited_once = true;
        actor.floor.climb_limit = crate::movement::CLIMB_LIMIT_DEFAULT;
        // The hair and cloth joints move with the character, so a model kept
        // across the map change does not swing in from the old position.
        actor.set_chara_position(crate::placement::Vector3::new(
            stand.position[0],
            stand.position[1],
            stand.position[2],
        ));
        let posture = crate::placement::Posture {
            pitch: stand.rotation[0],
            yaw: stand.rotation[1],
            roll: stand.rotation[2],
        };
        actor.placement.posture = posture;

        actor.rotate.set_chara_posture(posture);
        // Map setting follows character placement and posture with
        // InhibitionCharacter: the placed hero rests three ground Runs with
        // no foot history, so the old pose cannot sound a step here.
        ground_effect_audio::inhibition_character(actor);
        self.entry_stand = None;
        self.note(
            Severity::Info,
            "session.entry.stand_applied",
            format!(
                "character {} placed at map {} stand {} ({:?}, yaw {}); Y is {}",
                stand.character,
                stand.map,
                stand.stand,
                stand.position,
                stand.rotation[1],
                if stand.snapped {
                    "get height's"
                } else {
                    "the record's own, no landscape answered"
                },
            ),
            Some(0x40),
        );
    }

    fn background_command(
        &mut self,
        assets: &mut dyn EventAssets,
        origin: RequestOrigin,
        command: &DecodedCommand,
        mut script_values: Option<&mut crate::interpreter::ScriptValueAccess<'_>>,
    ) -> io::Result<()> {
        let slot = usize::from(command.argument & 3);
        // Commands 0x45/0x46/0x4B name mode 2 reads the script's name value
        // while status bit 7 is set.
        let default_name = script_values.as_ref().and_then(|values| {
            let defaults = values.character_context().0;
            (defaults.status & 0x80 != 0).then_some(defaults.object_name)
        });
        match command.opcode {
            0x41 => {
                if self.persons.initialized {
                    for priority in (0..=5).rev() {
                        for person in &self.persons.people {
                            if person.number != 0
                                && person.number < 305
                                && person.priority == priority
                            {
                                self.persons.map_requests.push((person.number, 1));
                            }
                        }
                    }
                }
                self.executed();
            }
            0x42 => {
                let result = map_change::setting_map_with_random(
                    self,
                    assets,
                    u16::from(command.argument & 0x0f),
                    false,
                    script_values
                        .as_deref_mut()
                        .map(crate::interpreter::ScriptValueAccess::shared_random),
                )?;
                if result >= 0 {
                    self.pending_map_wait = Some(TriggerRecord {
                        loading: Default::default(),
                        kind: 7,
                        argument: 0,
                        flags: 0,
                        payload: u32::from(map_change::MAP_SCRIPT_NUMBER as u16)
                            | (u32::from(map_change::MAP_SCRIPT_MODE) << 16)
                            | (0xffu32 << 24),
                    });
                }
                self.executed();
            }
            0x44 => {
                let outcome = map_change::change_map(self, 1, u16::from(command.argument));
                match outcome {
                    map_change::ChangeMapResult::Started => {
                        self.pending_map_wait = Some(TriggerRecord {
                            loading: Default::default(),
                            kind: 9,
                            argument: 0,
                            flags: 0,
                            payload: 0,
                        });
                    }
                    refusal => {
                        self.note(
                            Severity::Warning,
                            "session.map.change_refused",
                            format!(
                                "opcode 0x44 change map(1, {:#04x}) refused ({refusal:?}); no wait installed",
                                command.argument
                            ),
                            Some(0x44),
                        );
                        self.diagnosed();
                        return Ok(());
                    }
                }
                // Accepted ChangeMap installs its type9 wait before the
                // resident tail calls the registered field class2 manager.
                self.chara_put_manager.revive(0x80, script_values)?;
                self.executed();
            }
            0x47 => {
                self.background_visibility(assets, command, default_name)?;
            }
            0x4a => {
                self.map.background_vibration.command(command)?;
                self.executed();
            }
            0x4d => {
                // Argument bit 4 reads the rate from an event value.
                let event_value = match script_values {
                    Some(values) if command.argument & 0x10 != 0 => {
                        let id = command.operands.get(1).copied().unwrap_or(0) & 0xffff;
                        Some(values.get(id as i32)?)
                    }
                    _ => None,
                };
                self.background_auto_rate(assets, command, default_name, event_value)?;
            }
            0x49 => {
                // Command 0x49: look up the group header on the displayed
                // landscape (none while the background's status is 0x2000),
                // then set its position; an unknown group is a no-op.
                let request = background::command_49(command)?;
                self.map
                    .landscape_visibility
                    .push_position(request, self.limits.background_visibility)?;
                self.executed();
            }
            0x48 => {
                let request = background::command_48(command)?;
                self.map
                    .landscape_visibility
                    .push(request, self.limits.background_visibility)?;
                self.landscape_object_visibility(assets, request)?;
                self.executed();
            }
            0x43 => {
                if slot == 0 {
                    self.detach_primary_scene(assets, None)?;
                }
                let released = self.delete_background_data(slot)?;
                if released {
                    let tick = origin.tick;
                    self.emit(SessionEvent::MapReleased { tick, slot });
                }
                self.executed();
            }
            0x45 => {
                if !self.background_object_animation(assets, command, default_name)? {
                    self.background_play_animation(command);
                }
            }
            0x46 => {
                if !self.background_object_animation(assets, command, default_name)? {
                    self.background_stop_animation(command);
                }
            }
            0x4b => {
                self.background_object_animation(assets, command, default_name)?;
            }
            0x4f => {
                use map_display::{Config, Target};
                let kind = command.argument >> 5;
                match kind {
                    5 => self.map.object_display.force_visible = true,
                    6 => self.map.object_display.force_visible = false,
                    7 => self.map.object_display.reset(),
                    _ => {
                        let mut words = command.operands.iter().copied();
                        let packed = if command.argument & 1 != 0 {
                            words
                                .next()
                                .ok_or_else(|| io::Error::other("Command4F character missing"))?
                        } else {
                            u32::from(self.slot_defaults.0)
                                | (u32::from(self.slot_defaults.1) << 16)
                        };
                        let flags = words
                            .next()
                            .ok_or_else(|| io::Error::other("Command4F flags missing"))?;
                        let duration = f32::from_bits(
                            words
                                .next()
                                .ok_or_else(|| io::Error::other("Command4F duration missing"))?,
                        ) * 60.0;
                        let radius = f32::from_bits(
                            words
                                .next()
                                .ok_or_else(|| io::Error::other("Command4F radius missing"))?,
                        );
                        let mut offset = [0.0; 3];
                        if command.argument & 2 != 0 {
                            for v in &mut offset {
                                *v =
                                    f32::from_bits(words.next().ok_or_else(|| {
                                        io::Error::other("Command4F offset missing")
                                    })?);
                            }
                        }
                        if kind <= 1 {
                            if let Some(map) = self.map.data_map() {
                                if let Some(pack) = assets.map_display_pack(map)? {
                                    self.map.object_display.attach(pack);
                                    self.map.object_display.reset();
                                    // The setter takes a1/a2 as character and a3 as index.
                                    let number = u32::from(camera::resolve_capture_character(
                                        (packed & 0xffff) as u16,
                                        self.policy.current_character,
                                    ));
                                    let (target, index) = if kind == 1 {
                                        (Target::Camera, 2)
                                    } else {
                                        (Target::Character(2, number), (packed >> 16) & 255)
                                    };
                                    self.map.object_display.config = Some(Config {
                                        target,
                                        index,
                                        offset,
                                        duration,
                                        radius,
                                        flags: flags | 0x02000000,
                                    });
                                }
                            }
                        }
                    }
                }
                self.executed();
            }
            _ => {
                self.unowned_family("background", command);
            }
        }
        Ok(())
    }

    fn background_animation_query(
        &mut self,
        assets: &mut dyn EventAssets,
        command: &DecodedCommand,
        values: Option<&mut crate::interpreter::ScriptValueAccess<'_>>,
    ) -> io::Result<()> {
        let Some(&word) = command.operands.first() else {
            return Err(io::Error::other("Command4e missing operand"));
        };
        let selector = (word >> 16) & 0xff;
        // Name mode (arg >> 3) & 3 is 1 inline, 2 the script's object name
        // under status bit 7; a null name searches "Root".
        let default_name = values.as_ref().and_then(|values| {
            let defaults = values.character_context().0;
            (defaults.status & 0x80 != 0).then_some(defaults.object_name)
        });
        let mut name = [0u8; 16];
        match ((command.argument >> 3) & 3, default_name) {
            (1, _) => {
                for (index, chunk) in name.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    *chunk = command
                        .operands
                        .get(index + 1)
                        .ok_or_else(|| io::Error::other("Command4e inline name truncated"))?
                        .to_le_bytes();
                }
            }
            (2, Some(default)) => name = default,
            _ => name[..4].copy_from_slice(b"Root"),
        }
        // No background handler, or no such object, returns
        // -1 before any write.
        let Some(map) = self.map.data_map() else {
            return Ok(());
        };
        let found = assets.background_node_exists(map, &name)?;
        if found == Some(false) {
            return Ok(());
        }
        let name_end = name.iter().position(|byte| *byte == 0).unwrap_or(16);
        // Selectors: 0 visible bit, 1..3 world position, 4..6 local
        // position, 7..9 world Euler, 10..12 local Euler, 13 frame,
        // 14 section; anything else reads 0.
        let unported = match selector {
            _ if found.is_none() => Some(("IN01", "background query owner or name unavailable")),
            _ => None,
        };
        if let Some((finding, form)) = unported {
            if self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict {
                let mut fault = crate::accuracy::UnsupportedBehavior::new(finding, form, self.tick);
                fault.opcode = Some(command.opcode);
                fault.offset = Some(command.offset);
                return Err(fault.into_error());
            }
            self.note_once_dynamic(
                format!("session.background.animation_query_unowned:{selector}"),
                "session.background.animation_query_unowned",
                format!(
                    "Command4e selector {selector} ({form}) unsupported; no event value written"
                ),
                Some(0x4e),
            );
            self.diagnosed();
            return Ok(());
        }
        let Some(values) = values else {
            return Err(io::Error::other(
                "Command4e requires exact calling script values",
            ));
        };
        let property = match selector {
            0 => {
                // The object's hide bit 0, which the slot's no-render flag and
                // background zone changes write.
                let Some((category, node_type)) = assets.background_node_class(map, &name)? else {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "Command4e found object has no tree class",
                    ));
                };
                i32::from(self.map.visibility.object_no_render(
                    0,
                    &name[..name_end],
                    category,
                    node_type,
                ))
            }
            4..=6 | 10..=12 => {
                let Some(local) = assets.background_node_locals(
                    map,
                    &name,
                    self.map.animation.evaluated_frame(),
                    self.map.background_phase()?,
                    &self.map.object_animation.frames,
                    &mut self.map.background_pose,
                )?
                else {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "Command4e found object has no local channels",
                    ));
                };
                if selector <= 6 {
                    // The local translation (w 1.0 from the position setter)
                    // into the script's position value; the lane is cvt.w.s.
                    let position = [local.position[0], local.position[1], local.position[2], 1.0];
                    values.write_slot_field(
                        0x60,
                        crate::commands::actor_semantics::FieldValue::Vec4(position),
                    );
                    crate::camera_runtime::r5900::cvt_w_s(position[selector as usize - 4])
                } else {
                    // The Euler angles of the local rotation (the matrix built
                    // from the unnormalised quaternion, then its angles) into
                    // the script's rotation value; the lane in degrees,
                    // cvt.w.s, plus 180. The result's w is a stack word that is
                    // never written; it stays untouched here, as command 0x36
                    // keeps it.
                    let euler = crate::node_billboard::matrix_to_euler(
                        &crate::dynamics::quaternion_rows(local.rotation, [0.0; 3]),
                    );
                    let w = values.stand_vectors().1[3];
                    values.write_slot_field(
                        0x70,
                        crate::commands::actor_semantics::FieldValue::Vec4([
                            euler[0], euler[1], euler[2], w,
                        ]),
                    );
                    let degrees = crate::camera_runtime::r5900::div(
                        crate::camera_runtime::r5900::mul(180.0, euler[selector as usize - 10]),
                        std::f32::consts::PI,
                    );
                    crate::camera_runtime::r5900::cvt_w_s(degrees).wrapping_add(180)
                }
            }
            1..=3 => {
                // Build the matrix, then its translation into the script's
                // position value with w 1.0; the selected lane is cvt.w.s.
                let Some(matrix) = assets.background_node_matrix(
                    map,
                    &name,
                    self.map.animation.evaluated_frame(),
                    self.map.background_phase()?,
                    &self.map.object_animation.frames,
                    &mut self.map.background_pose,
                )?
                else {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "Command4e found object has no sampled world matrix",
                    ));
                };
                let position = [matrix[0][3], matrix[1][3], matrix[2][3], 1.0];
                values.write_slot_field(
                    0x60,
                    crate::commands::actor_semantics::FieldValue::Vec4(position),
                );
                position[selector as usize - 1] as i32
            }
            7..=9 => {
                // Build the matrix, then the Euler angles of its rotation into
                // the script's rotation value (w untouched), the lane in degrees
                // (cvt.w.s) plus 180, as command 0x36 without the 180.
                let Some(matrix) = assets.background_node_matrix(
                    map,
                    &name,
                    self.map.animation.evaluated_frame(),
                    self.map.background_phase()?,
                    &self.map.object_animation.frames,
                    &mut self.map.background_pose,
                )?
                else {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "Command4e found object has no sampled world matrix",
                    ));
                };
                let euler = crate::node_billboard::camera_euler(&matrix);
                let w = values.stand_vectors().1[3];
                values.write_slot_field(
                    0x70,
                    crate::commands::actor_semantics::FieldValue::Vec4([
                        euler[0], euler[1], euler[2], w,
                    ]),
                );
                (((180.0 * euler[selector as usize - 7]) / std::f32::consts::PI) as i32)
                    .wrapping_add(180)
            }
            13 | 14 => {
                // A playing slot's frame, else the global animation frame; the
                // section is slot 10's value there.
                let pack = assets.map_object_animation_pack(map)?;
                if let Some(pack) = &pack {
                    self.map.object_animation.attach(pack.clone());
                }
                let node = pack.as_ref().and_then(|pack| {
                    pack.objects.iter().position(|object| {
                        let end = object.name.iter().position(|byte| *byte == 0).unwrap_or(16);
                        object.name[..end] == name[..name_end]
                    })
                });
                let frame = self
                    .map
                    .object_animation
                    .entries
                    .iter()
                    .flatten()
                    .find(|entry| Some(entry.node) == node)
                    .map_or(self.map.animation.frame, |entry| entry.frame);
                let value = if selector == 13 {
                    frame
                } else {
                    assets
                        .map_animation_section(map, &name[..name_end], frame)?
                        .unwrap_or(0.0)
                };
                value as i32
            }
            _ => 0,
        };
        // op = arg & 7 against the event value;
        // division and remainder are skipped when that value is 0.
        // R5900 div does not trap: a zero divisor leaves LO -1 or 1 by the
        // dividend's sign and HI the dividend.
        let ee_divide = |dividend: i32, divisor: i32| -> (i32, i32) {
            if divisor == 0 {
                (if dividend < 0 { 1 } else { -1 }, dividend)
            } else {
                (
                    dividend.wrapping_div(divisor),
                    dividend.wrapping_rem(divisor),
                )
            }
        };
        let id = (word & 0xffff) as i32;
        let result = match command.argument & 7 {
            0 => property,
            op => {
                let value = values.get(id)? as i32;
                match op {
                    1 => property.wrapping_add(value),
                    2 => value.wrapping_sub(property),
                    3 => property.wrapping_mul(value),
                    4 | 5 if value == 0 => property,
                    4 => ee_divide(value, property).0,
                    5 => ee_divide(value, property).1,
                    6 => property & value,
                    _ => property | value,
                }
            }
        };
        values.set(id, result as u32);
        self.executed();
        Ok(())
    }

    /// Mode 1 names the object inline. Mode 2 names the calling script's
    /// default object (the script's object name, e.g. a house door the map
    /// script set);
    /// with that name cleared it passes null, the background-wide path mode 0
    /// takes, and carries no name words either way.
    fn background_object_animation(
        &mut self,
        assets: &mut dyn EventAssets,
        command: &DecodedCommand,
        default_name: Option<[u8; 16]>,
    ) -> io::Result<bool> {
        let mode = if command.opcode == 0x45 {
            (command.argument >> 3) & 3
        } else {
            command.argument & 3
        };
        let default_name = default_name.filter(|_| mode == 2);
        if mode != 1 && default_name.is_none() {
            if command.opcode == 0x4b {
                let value = command
                    .operands
                    .first()
                    .ok_or_else(|| io::Error::other("opcode 0x4b missing speed"))?;
                self.map.animation.speed = f32::from_bits(*value);
                self.executed();
                return Ok(true);
            }
            return Ok(false);
        }
        let mut next = usize::from(command.opcode == 0x45);
        let name = if let Some(name) = default_name {
            name
        } else {
            let mut name = [0; 16];
            for chunk in name.as_chunks_mut::<4>().0 {
                let value = command
                    .operands
                    .get(next)
                    .ok_or_else(|| io::Error::other("map animation inline name truncated"))?;
                *chunk = value.to_le_bytes();
                next += 1;
            }
            name
        };
        let Some(map) = self.map.data_map() else {
            self.executed();
            return Ok(true);
        };
        let Some(pack) = assets.map_object_animation_pack(map)? else {
            self.note_once(
                "session.background.animation_no_controller",
                format!("map {map}: the background animation has no decoded map controller"),
                Some(command.opcode),
            );
            self.diagnosed();
            return Ok(true);
        };
        self.map.object_animation.attach(pack);
        let mut scalar = || {
            let value = command
                .operands
                .get(next)
                .copied()
                .ok_or_else(|| io::Error::other("map animation float operand truncated"));
            next += 1;
            value.map(f32::from_bits)
        };
        let result = match command.opcode {
            0x45 => {
                let flags = *command
                    .operands
                    .first()
                    .ok_or_else(|| io::Error::other("Command45 flags missing"))?;
                let start = if command.argument & 1 != 0 {
                    scalar()?
                } else {
                    0.0
                };
                let end = if command.argument & 2 != 0 {
                    scalar()?
                } else {
                    0.0
                };
                // Bit 4 + flags 0x8000 consumes a character reference, not a
                // speed float. Without arg 0x20 it reads the script defaults.
                let synchronized = command.argument & 4 != 0 && flags & 0x8000 != 0;
                let speed = if command.argument & 4 != 0 && !synchronized {
                    scalar()?
                } else {
                    1.0
                };
                let character = if synchronized {
                    let reference = if command.argument & 0x20 != 0 {
                        *command.operands.get(next).ok_or_else(|| {
                            io::Error::other("map animation character operand truncated")
                        })?
                    } else {
                        u32::from(self.slot_defaults.0) | (u32::from(self.slot_defaults.1) << 16)
                    };
                    let number = reference & 0xffff;
                    let variant = (reference >> 16) & 0xff;
                    let (number, variant) = match number {
                        0 => (
                            u32::from(self.slot_defaults.0),
                            u32::from(self.slot_defaults.1),
                        ),
                        1..9900 => (number, variant),
                        9900 => (u32::from(self.policy.current_character), variant),
                        _ => {
                            return Err(io::Error::other(
                                "map animation abstract character requires calling-script values",
                            ));
                        }
                    };
                    if variant >= 200 {
                        return Err(io::Error::other(
                            "map animation abstract variant requires calling-script values",
                        ));
                    }
                    Some((number, variant))
                } else {
                    None
                };
                self.map.object_animation.play_with_character(
                    &name,
                    flags as u16,
                    start,
                    end,
                    speed,
                    (flags >> 16) as u16,
                    character,
                )
            }
            0x46 => {
                self.map
                    .object_animation
                    .stop(&name, u16::from(command.argument >> 4));
                Ok(())
            }
            0x4b => {
                self.map.object_animation.set_speed(
                    &name,
                    u16::from(command.argument >> 4),
                    scalar()?,
                );
                Ok(())
            }
            _ => unreachable!(),
        };
        if let Err(error) = result {
            self.note(
                Severity::Warning,
                "session.background.object_animation",
                error.to_string(),
                Some(command.opcode),
            );
            self.diagnosed();
        } else {
            self.executed();
        }
        Ok(true)
    }

    fn background_play_animation(&mut self, command: &DecodedCommand) {
        let name_mode = (command.argument >> 3) & 3;
        let mut next = 1usize;
        // Mode 2 only reaches here with the default name cleared: null name.
        let named = match name_mode {
            1 => {
                next += 4;
                true
            }
            _ => false,
        };
        let operand = |index: usize| command.operands.get(index).copied();

        let start = if command.argument & 1 != 0 {
            let word = operand(next);
            next += 1;
            word.map(f32::from_bits)
        } else {
            Some(0.0)
        };

        let _ = next;
        if named {
            self.note_once(
                "session.background.play_animation_named",
                format!("opcode 0x45 name mode {name_mode} reached the background-wide path"),
                Some(0x45),
            );
            self.diagnosed();
            return;
        }
        let Some(start) = start else {
            self.note(
                Severity::Warning,
                "session.background.play_animation_operands",
                "opcode 0x45 argument bit 0 set without a start-frame operand; frame unchanged"
                    .to_owned(),
                Some(0x45),
            );
            self.diagnosed();
            return;
        };

        self.map.animation.set_frame(start);
        self.executed();
    }

    fn background_stop_animation(&mut self, command: &DecodedCommand) {
        // Mode 2 only reaches here with the default name cleared: null name.
        let name_mode = command.argument & 3;
        if name_mode == 1 {
            self.note_once(
                "session.background.stop_animation_named",
                format!("opcode 0x46 name mode {name_mode} reached the background-wide path"),
                Some(0x46),
            );
            self.diagnosed();
            return;
        }

        self.map.animation.speed = 0.0;
        self.executed();
    }

    fn background_visibility(
        &mut self,
        assets: &mut dyn EventAssets,
        command: &DecodedCommand,
        default_name: Option<[u8; 16]>,
    ) -> io::Result<()> {
        let request = background::command_47(command, default_name.as_ref().map(|n| &n[..]))?;
        // Mode 2 names the script's object while status bit 7 is set;
        // otherwise its null name takes the unnamed background display arm.
        let named = match request.target {
            background::VisibilityTarget::Named => true,
            background::VisibilityTarget::DefaultObject => default_name.is_some(),
            background::VisibilityTarget::Background => false,
        };
        if named {
            self.map
                .visibility
                .push(request, self.limits.background_visibility)?;
            self.named_object_visibility(assets, &request)?;
        } else {
            self.map
                .visibility
                .set_display(usize::from(request.slot), request.value >= 0.5);
            self.note_once(
                "session.background.visibility_whole",
                "opcode 0x47 mode 0 unnamed arm: no-render flag set for the whole map".to_owned(),
                Some(0x47),
            );
        }
        if let Some(value) = request.light_shadow_mode {
            // The unnamed arm passes a null name: every light changes. Mode 2
            // passes the same name as its visibility half.
            let name_len = if named { request.name_len } else { 0 };
            self.map.visibility.push_light_shadow(
                background::LightShadowRequest {
                    value,
                    name: request.name,
                    name_len,
                },
                self.limits.background_visibility,
            )?;
        }
        // Changing background visibility re-syncs each attached landscape
        // group's bit 15 from its object's flags & 0x41. The field terrain
        // binding evaluates the same rule from these ops at every query
        // (session-assets field_landscape.rs update_query_targets).
        self.executed();
        Ok(())
    }

    /// The map whose tree slot 0's handler holds, once its data is attached.
    fn slot0_tree_map(&self) -> Option<u32> {
        let slot = &self.map.slots.slots()[0];
        slot.resource
            .filter(|_| slot.status & 0x40 != 0)
            .map(|resource| resource.map)
    }

    /// Slot 0's tree for a writer, noting once when the provider has none.
    fn slot0_tree(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<Option<(u32, Arc<background::VisibilityTree>)>> {
        let Some(map) = self.slot0_tree_map() else {
            return Ok(None);
        };
        let Some(tree) = assets.background_visibility_tree(map)? else {
            self.note_once(
                "session.background.object_visibility_tree",
                format!("map {map} has no visibility tree; visibility writes kept as history"),
                Some(0x47),
            );
            return Ok(None);
        };
        Ok(Some((map, tree)))
    }

    /// Slot 0's tree for a reader of bit 0x40; without one nothing is hidden
    /// by it.
    pub(crate) fn slot0_tree_for_reading(
        &self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<Option<(u32, Arc<background::VisibilityTree>)>> {
        let Some(map) = self.slot0_tree_map() else {
            return Ok(None);
        };
        Ok(assets
            .background_visibility_tree(map)?
            .map(|tree| (map, tree)))
    }

    /// The inputs the previous background stage left on `map`'s tree: the
    /// sampled frame, the object animations and the object display rates.
    pub(crate) fn visibility_inputs(
        &self,
        assets: &mut dyn EventAssets,
        map: u32,
    ) -> io::Result<background::VisibilityInputs> {
        let mut inputs = match self.map.background_phase() {
            Ok(day) => {
                let frame = self.map.animation.evaluated_frame();
                let mut scratch = self.map.background_pose.clone();
                assets
                    .background_node_inputs(
                        map,
                        frame,
                        day,
                        &self.map.object_animation.frames,
                        &mut scratch,
                    )?
                    .unwrap_or_default()
            }
            Err(_) => background::VisibilityInputs::default(),
        };
        inputs.rates = self.object_visibility_rates(map);
        Ok(inputs)
    }

    /// The background manager's visibility per object of `map`'s tree; empty
    /// when its records belong to another map.
    pub(crate) fn object_visibility_rates(&self, map: u32) -> Vec<Option<f32>> {
        let display = &self.map.object_display;
        if !display.pack.as_ref().is_some_and(|pack| pack.map == map) {
            return Vec::new();
        }
        (0..display.rates.len())
            .map(|node| self.object_rate(map, node as u32))
            .collect()
    }

    /// One object's background manager visibility on `map`'s tree.
    pub(crate) fn object_rate(&self, map: u32, node: u32) -> Option<f32> {
        let display = &self.map.object_display;
        if !display.pack.as_ref().is_some_and(|pack| pack.map == map) {
            return None;
        }
        display
            .rates
            .get(node as usize)?
            .node_visibilities()
            .iter()
            .find(|channel| channel.node == node)
            .map(|channel| channel.value)
    }

    /// A named request reaches slot 0's tree at call time; with no handler
    /// it changes nothing.
    fn named_object_visibility(
        &mut self,
        assets: &mut dyn EventAssets,
        request: &background::VisibilityRequest,
    ) -> io::Result<()> {
        if request.slot != 0 {
            return Ok(());
        }
        let Some((map, tree)) = self.slot0_tree(assets)? else {
            return Ok(());
        };
        let inputs = self.visibility_inputs(assets, map)?;
        tree.resolve_named(request, &inputs, map, &mut self.map.object_visibility)?;
        Ok(())
    }

    /// Command 0x48 writes the object its group attached.
    fn landscape_object_visibility(
        &mut self,
        assets: &mut dyn EventAssets,
        request: background::LandscapeVisibilityRequest,
    ) -> io::Result<()> {
        if request.slot != 0 {
            return Ok(());
        }
        let Some((map, tree)) = self.slot0_tree(assets)? else {
            return Ok(());
        };
        let Some(node) = tree.attached_node(request.kind, request.id) else {
            return Ok(());
        };
        let inputs = self.visibility_inputs(assets, map)?;
        tree.write_attached(
            node,
            request.hidden,
            &inputs,
            map,
            &mut self.map.object_visibility,
        )
    }

    /// The battle's landscape hide: every group of `kind` with an id below
    /// `count` sets its hidden bit, and each object a group attached stores 0.
    pub fn hide_landscape_groups(
        &mut self,
        assets: &mut dyn EventAssets,
        kind: u8,
        count: u32,
    ) -> io::Result<()> {
        for id in 0..count {
            self.map.landscape_visibility.push(
                background::LandscapeVisibilityRequest {
                    slot: 0,
                    kind,
                    id: id as u8,
                    hidden: true,
                },
                1024,
            )?;
        }
        let Some((map, tree)) = self.slot0_tree(assets)? else {
            return Ok(());
        };
        let mut nodes = Vec::new();
        for id in 0..count {
            let Ok(id) = u8::try_from(id) else {
                break;
            };
            if let Some(node) = tree.attached_node(kind, id) {
                nodes.try_reserve(1).map_err(io::Error::other)?;
                nodes.push(node);
            }
        }
        if nodes.is_empty() {
            return Ok(());
        }
        let rates = self.object_visibility_rates(map);
        let animated = nodes.iter().any(|&node| {
            tree.needs_inputs(node) || rates.get(node as usize).copied().flatten().is_some()
        });
        let inputs = if animated {
            self.visibility_inputs(assets, map)?
        } else {
            background::VisibilityInputs {
                rates,
                ..Default::default()
            }
        };
        for node in nodes {
            tree.write_attached(node, true, &inputs, map, &mut self.map.object_visibility)?;
        }
        Ok(())
    }

    fn background_auto_rate(
        &mut self,
        assets: &mut dyn EventAssets,
        command: &DecodedCommand,
        default_name: Option<[u8; 16]>,
        event_value: Option<u32>,
    ) -> io::Result<()> {
        let request = background::command_4d_with_event_value(command, event_value)?;
        // The stop arm passes no name to the element stop, so a named
        // stop also stops the kind on every background element.
        if let Some(stop) = request.stop_elements {
            stop.apply(&mut self.map.auto_rate);
            for rates in &mut self.map.object_display.rates {
                stop.apply(rates);
            }
            self.executed();
            return Ok(());
        }
        // Command 0x4D: mode 1 names the inline words, mode 2 the script's
        // object while status bit 7 is set. Otherwise the name is null and each
        // by-name overload walks the whole handler, which is the
        // background-wide colour rate below.
        let name = match request.name_mode {
            1 => request.name,
            2 => default_name,
            _ => None,
        };
        if let Some(name) = name {
            return self.background_named_auto_rate(assets, command, &request, name);
        }
        if let Some(arm) = request.colour {
            self.map.auto_rate.play_colour_rate(
                arm.flags,
                arm.index,
                request.duration,
                arm.from,
                arm.to,
            );
        }
        // The other null-name overloads
        // walk every renderer entry of the map handler without recursion.
        if request.unowned_elements != 0 {
            let others = background::BackgroundAutoRateRequest {
                colour: None,
                ..request
            };
            return self.background_named_auto_rate(assets, command, &others, [0; 16]);
        }
        self.executed();
        Ok(())
    }

    /// Command 0x4D's by-name overloads on the background auto-rate manager over
    /// the map scene handler: colour rate, transparency, scale and visibility
    /// match the name prefix (bit 26 inverts it), recurse into children under
    /// bit 25 and play one record per renderer object. Those records sit on the
    /// map display's per-object rates, the same manager the map-object
    /// collision display plays its transparency on.
    fn background_named_auto_rate(
        &mut self,
        assets: &mut dyn EventAssets,
        command: &DecodedCommand,
        request: &background::BackgroundAutoRateRequest,
        name: [u8; 16],
    ) -> io::Result<()> {
        use crate::commands::actor_requests::AutoRateChannel;
        // A detached background leaves the handler NULL and every overload
        // returns -1 before its walk.
        let Some(map) = self.map.data_map() else {
            self.executed();
            return Ok(());
        };
        let Some(pack) = assets.map_display_pack(map)? else {
            let mut fault = crate::accuracy::UnsupportedBehavior::new(
                "IN01",
                "background auto-rate handler layout unavailable",
                self.tick,
            );
            fault.opcode = Some(command.opcode);
            fault.offset = Some(command.offset);
            self.accuracy_limitation(fault, "record the named background rate without a write")?;
            self.diagnosed();
            return Ok(());
        };
        let layout = &pack.auto_rate;
        let mut gap = None;
        let mut select = |flags: u32, channel: AutoRateChannel| -> Vec<usize> {
            let selected = match channel {
                AutoRateChannel::Visibility => layout.select_visibility(name, flags),
                _ => layout.select_for(name, flags, channel),
            };
            match selected {
                Ok(nodes) => nodes
                    .into_iter()
                    .map(|node| node as usize)
                    .filter(|&node| {
                        // Type 10's One target is its particle engine's
                        // renderer, which the map particle draw owns.
                        let particle = layout.nodes[node].node_type == 10;
                        if particle {
                            gap.get_or_insert("background auto-rate particle-engine object");
                        }
                        !particle
                    })
                    .collect(),
                Err(_) => {
                    gap.get_or_insert("background auto-rate node has no supported renderer");
                    Vec::new()
                }
            }
        };
        let colour = request
            .colour
            .map(|arm| (arm, select(arm.flags, AutoRateChannel::ColorRate)));
        let transparency = request
            .transparency
            .map(|arm| (arm, select(arm.flags, AutoRateChannel::Transparent)));
        let scale = request
            .scale
            .map(|arm| (arm, select(arm.flags, AutoRateChannel::Scale)));
        let palette = request
            .palette_morph
            .map(|arm| (arm, select(arm.flags, AutoRateChannel::PaletteMorph)));
        let visibility = request
            .visibility
            .map(|arm| (arm, select(arm.flags, AutoRateChannel::Visibility)));
        if let Some(form) = gap {
            let mut fault = crate::accuracy::UnsupportedBehavior::new("CB05", form, self.tick);
            fault.opcode = Some(command.opcode);
            fault.offset = Some(command.offset);
            self.accuracy_limitation(fault, "play the named rate on supported objects only")?;
            self.diagnosed();
        }
        self.map.object_display.attach(Arc::clone(&pack));
        let duration = request.duration;
        // Palette morph: a negative start reads the object's
        // current value; no ramp (duration <= 0) writes the end at once.
        let palette = palette.map(|(arm, nodes)| {
            let starts: Vec<f32> = nodes
                .iter()
                .map(|&node| {
                    if arm.from < 0.0 {
                        self.map.object_display.palette_value(node, arm.index)
                    } else {
                        arm.from
                    }
                })
                .collect();
            (arm, nodes, starts)
        });
        let rates = &mut self.map.object_display.rates;
        // The game's order: colour, transparency, scale, palette morph, visibility.
        if let Some((arm, nodes)) = colour {
            for node in nodes {
                if let Some(rate) = rates.get_mut(node) {
                    rate.play_colour_rate(arm.flags, arm.index, duration, arm.from, arm.to);
                }
            }
        }
        if let Some((arm, nodes)) = transparency {
            for node in nodes {
                if let Some(rate) = rates.get_mut(node) {
                    rate.play_transparency(arm.flags, arm.index, duration, Some(arm.from), arm.to);
                }
            }
        }
        if let Some((arm, nodes)) = scale {
            for node in nodes {
                if let Some(rate) = rates.get_mut(node) {
                    rate.play_scale_nodes(&[node as u32], arm.flags, duration, arm.from, arm.to);
                }
            }
        }
        let mut immediate = Vec::new();
        if let Some((arm, nodes, starts)) = palette {
            for (node, start) in nodes.into_iter().zip(starts) {
                if let Some(rate) = rates.get_mut(node) {
                    if rate.play_palette_morph(arm.flags, arm.index, duration, Some(start), arm.to)
                        && duration <= 0.0
                    {
                        immediate.push((node, arm.index, arm.to));
                    }
                }
            }
        }
        if let Some((arm, nodes)) = visibility {
            for node in nodes {
                if let Some(rate) = rates.get_mut(node) {
                    rate.play_visibility(
                        arm.flags,
                        &[node as u32],
                        duration,
                        Some(arm.from),
                        arm.to,
                    );
                }
            }
        }
        for (node, index, value) in immediate {
            self.map
                .object_display
                .set_palette_value(node, index, value);
        }
        self.executed();
        Ok(())
    }

    // The setter invokes the whole fade manager immediately, even when
    // called by a task that follows the scheduled fade pass.
    fn set_color_fade(
        &mut self,
        effect: ColorFade,
        random: Option<&mut crate::rng::EngineRandom>,
    ) -> io::Result<()> {
        self.fade.replace(0, effect)?;
        self.run_fade_with_random(self.frame_sync(), random)
    }

    fn apply_fade(
        &mut self,
        request: FadeRequest,
        random: Option<&mut crate::rng::EngineRandom>,
    ) -> io::Result<()> {
        match request {
            FadeRequest::Color {
                start,
                end,
                duration,
                flags,
                curve,
            } => {
                let effect = ColorFade::new(start, end, duration, flags, curve)?;
                self.set_color_fade(effect, random)
            }
            FadeRequest::Dissolve {
                start,
                end,
                duration,
                flags,
                value,
            } => {
                self.dissolve_generation = self.dissolve_generation.wrapping_add(1).max(1);
                self.dissolve = Some(crate::fade::DissolveFade::new(
                    self.dissolve_generation,
                    start,
                    end,
                    duration,
                    flags,
                    value,
                )?);
                self.run_fade_with_random(self.frame_sync(), random)
            }
            FadeRequest::BattleIn { duration, flags } => {
                let random = random.ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::Unsupported,
                        "script BattleInFade needs shared RNG",
                    )
                })?;
                self.battle_set_battle_in_fade(flags, duration, random)
            }
        }
    }

    fn apply_equipment(
        &mut self,
        assets: &mut dyn EventAssets,
        request: EquipmentRequest,
    ) -> io::Result<()> {
        self.apply_equipment_with_scripts(assets, None, request)
    }
    fn apply_equipment_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        request: EquipmentRequest,
    ) -> io::Result<()> {
        let character = u32::from(request.character);
        if request.update_inventory_equipment && request.item != 0 && character < 305 {
            self.require_camp_use_write_access(
                Some(character),
                "script equipment HP/Finish writer",
            )?;
        }
        let variant = u32::from(request.variant);
        // Command 0x1A's character lookup resolves a 99xx number a local
        // still holds after script abstraction.
        let actor = self.find_character(character, variant);

        if self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict
            && request.update_inventory_equipment
            && request.item != 0
            && character < 305
            && self
                .special_effects
                .as_ref()
                .and_then(|manager| manager.for_character(character, variant))
                .is_some()
            && let Some(seed) = self.session_seed.as_ref()
            && seed.state.config.party().contains(&request.character)
            && let Some(person) = seed.state.people.get(character)
            && let Some((index, _)) = person.inventory.search(u32::from(request.item), 0)
        {
            let table = lycoris_formats::item_parameters::ItemParameters::parse(
                &seed.resources.item_parameters,
                1024,
            )?;
            let mut inventory = person.inventory.clone();
            let mut missing = Vec::new();
            crate::equipment::set_equipped_index(
                Some(&mut inventory),
                &table,
                character,
                index as u32,
                u32::from(request.equipment_flags) | 0x100,
                true,
                |effect| {
                    missing.push(effect);
                    Ok(())
                },
            )?;
            if let Some(effect) = missing.first()
                && !self
                    .special_effects
                    .as_ref()
                    .is_some_and(|e| e.equipment_owned)
            {
                return Err(crate::accuracy::UnsupportedBehavior::new(
                    "IN02",
                    format!(
                        "equipment item {} would issue {effect:?} for character {character}",
                        request.item
                    ),
                    self.tick,
                )
                .into_error());
            }
        }
        if request.update_inventory_equipment {
            self.require_field_effect_context()?;
        }
        let mut persistent_equipped = None;
        if let Some(seed) = &mut self.session_seed {
            if request.update_inventory_equipment && request.item != 0 {
                let table = lycoris_formats::item_parameters::ItemParameters::parse(
                    &seed.resources.item_parameters,
                    1024,
                )?;
                let party = seed.state.config.party();
                let mut state = seed.state.clone();
                state.config.set_world_clock(self.map.world_clock);
                let mut effects = self.special_effects.clone();
                let mut calls = Vec::new();
                crate::equipment::update_personal_equipment(
                    &mut state.people,
                    &table,
                    crate::equipment::InventoryEquipmentUpdate {
                        character,
                        item: u32::from(request.item),
                        flags: u32::from(request.equipment_flags)
                            | if party.contains(&request.character) {
                                0x100
                            } else {
                                0
                            },
                        effects_available: effects.as_ref().is_some_and(|e| e.equipment_owned),
                    },
                    |call| {
                        calls.push(call);
                        Ok(())
                    },
                    || Ok(false),
                )?;
                // The equipment special effect shares the global Random and
                // the 2082 person forms with every Execute caller.
                let mut host = equipment_effects::FieldEffectHost::new(
                    interpreter
                        .as_deref_mut()
                        .map(|interpreter| &mut interpreter.random),
                    Some(person_form::PersonForms::new(
                        self.build,
                        &mut *assets,
                        seed.resources.item_parameters.clone(),
                    )),
                );
                if let Some(effects) = effects.as_mut() {
                    for call in calls {
                        use crate::equipment::EquipmentEffect;
                        match call {
                            EquipmentEffect::Abort {
                                id,
                                character,
                                parameter,
                            } => effects.abort_equipment_effect(
                                &mut state,
                                character,
                                u32::from(id),
                                parameter,
                            )?,
                            EquipmentEffect::Execute {
                                id,
                                character,
                                parameter,
                            } => effects.execute_equipment_effect(
                                &mut state,
                                character,
                                u32::from(id),
                                parameter,
                                &mut host,
                            )?,
                        }
                    }
                }
                seed.state = state;
                self.special_effects = effects;
            } else if request.update_inventory_equipment && character < 305 {
                // Command 0x1A with item 0: the item search ends each bank at
                // its first zero id before the compare, so the index is -1 and
                // equipping is skipped. The armour modeling refresh then asks
                // for the first equipped entry (flag bit 0) whose item record is
                // kind 2. The answer only gates: record 0 is still indexed. No
                // item table ends the call.
                let table = lycoris_formats::item_parameters::ItemParameters::parse(
                    &seed.resources.item_parameters,
                    1024,
                )
                .ok();
                let armor_equipped = table.as_ref().is_some_and(|table| {
                    seed.state.people.get(character).is_some_and(|person| {
                        person.inventory.entries().any(|entry| {
                            entry.0[3] & 1 != 0
                                && table
                                    .record(u32::from(entry.item()))
                                    .is_ok_and(|record| record.kind() == 2)
                        })
                    })
                });
                let people = &mut seed.state.people;
                crate::equipment::reflect_armor_model(
                    table.as_ref(),
                    0,
                    || Ok(armor_equipped),
                    |model| {
                        if let Some(person) = people.get_mut(character) {
                            person.set_armor_model(model);
                        }
                        Ok(())
                    },
                )?;
            }
            persistent_equipped = Some(
                seed.state
                    .people
                    .get(character)
                    .map(|person| {
                        person
                            .inventory
                            .entries()
                            .filter(|entry| entry.0[3] & 1 != 0)
                            .map(crate::inventory::ItemInfo::item)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default(),
            );
        } else if let Some(id) = actor
            && let Some(actor) = self.actors.get_mut(id)
            && request.item != 0
            && !actor.equipped.contains(&request.item)
        {
            // Compatibility for unseeded callers. Seeded playback never reads
            // `PlaybackPolicy::starting_equipment` or the universal armour
            // byte; it follows the personal record above.
            actor.equipped.push(request.item);
        }

        if let (Some(parent), Some(equipped)) = (actor, persistent_equipped.as_deref()) {
            if let Some(parent_actor) = self.actors.get_mut(parent) {
                parent_actor.equipped = equipped.to_vec();
            }
        }
        if let Some(parent) = actor
            && request.display_operation != 0
        {
            let items = if character < 305 {
                persistent_equipped.unwrap_or_default()
            } else {
                vec![request.item]
            };
            self.display_equipment_owned_with_scripts(
                assets,
                interpreter.as_deref_mut(),
                parent,
                &items,
                request.display_type,
                request.display_operation - 1,
            )?;
        }

        if actor.is_none() && request.display_operation != 0 {
            self.note(
                Severity::Warning,
                "session.equipment.no_character",
                format!(
                    "opcode 0x1a target character {}/{} not live",
                    request.character, request.variant
                ),
                Some(0x1a),
            );
        }
        Ok(())
    }

    fn apply_inventory(
        &mut self,
        command: &DecodedCommand,
        values: Option<&mut crate::interpreter::ScriptValueAccess<'_>>,
    ) -> io::Result<()> {
        if command.opcode != 0x19 {
            self.unowned_family("inventory", command);
            return Ok(());
        }
        if self.session_seed.is_none() {
            self.note_once(
                "session.inventory.unseeded",
                "opcode 0x19 item-bank write not applied: no session seed".to_owned(),
                Some(0x19),
            );
            self.diagnosed();
            return Ok(());
        }
        let fields = crate::inventory::decode_command_19(
            command.argument,
            &command.operands,
            self.slot_defaults.0,
        );
        let mut values = values;
        let mut resolve = |raw: u32| -> io::Result<u32> {
            match values.as_deref_mut() {
                Some(values) => values.get(raw as i32),
                None => Ok(raw),
            }
        };
        let mut item = fields.item_word;
        let mut count = fields.count_word;
        if fields.item_from_value {
            item = resolve(item)?;
        }
        if fields.count_from_value {
            count = resolve(count)?;
        }

        // Abstract item numbers: a number above 9909 stays the item;
        // command 0x19 ignores the -1 return.
        if (9900..9910).contains(&item) {
            item = match values.as_deref_mut() {
                Some(values) => values.get((item - 9900 + 1000) as i32)?,
                None => 0,
            };
        }
        // The word is abstracted through the caller's script data; the
        // personal lookup resolves a surviving 99xx number again before its
        // 305 bound.
        let (character, _) =
            self.resolve_script_character_in(values.as_deref(), fields.character_word, 0)?;
        let character = self.resolve_inventory_character(character)?;
        let outcome = if character >= crate::personal::PERSONAL_COUNT as u32 {
            crate::inventory::Command19Outcome {
                result: crate::inventory::COMMAND_19_NO_PERSON,
                publish: None,
            }
        } else {
            let seed = self
                .session_seed
                .as_mut()
                .ok_or_else(|| io::Error::other("the session seed vanished"))?;
            let table_bytes = seed.resources.item_parameters.clone();
            let table =
                lycoris_formats::item_parameters::ItemParameters::parse(&table_bytes, 1024)?;
            match seed.state.people.get_mut(character) {
                Some(person) => crate::inventory::apply_command_19(
                    &mut person.inventory,
                    &table,
                    fields,
                    item,
                    count,
                )?,
                None => crate::inventory::Command19Outcome {
                    result: crate::inventory::COMMAND_19_NO_PERSON,
                    publish: None,
                },
            }
        };
        if let Some(values) = values {
            if let Some((id, published)) = outcome.publish {
                values.set(id, published);
            }
            values.set(
                crate::inventory::COMMAND_19_RESULT_VALUE,
                outcome.result as u32,
            );
        }
        self.stats.inventory_operations = self.stats.inventory_operations.saturating_add(1);
        self.executed();
        Ok(())
    }

    /// Global abstract character numbers: 9900..9911 from the config party and
    /// the talk speaker; every other number is unchanged. The character lookup
    /// and the personal lookups run it on any number >= 9900 before they
    /// search.
    fn resolve_inventory_character(&self, number: u32) -> io::Result<u32> {
        if number < 9900 {
            return Ok(number);
        }
        // The talk's current speaker character, or 9906 itself.
        let talk = || -> io::Result<Option<u32>> {
            Ok(self
                .talk
                .snapshot
                .speaker
                .map(|(_, speaker)| u32::from(speaker.character)))
        };
        let Some(seed) = &self.session_seed else {
            return match number {
                9900 => Ok(u32::from(self.policy.current_character)),
                9906 => Ok(talk()?.unwrap_or(number)),
                _ => Ok(number),
            };
        };
        let common = crate::abstraction::CommonCharacters {
            current: seed.state.config.current_character(),
            party: seed.state.config.party(),
        };
        let people = &seed.state.people;
        common.resolve(number, talk, |character| {
            Ok(people.get(u32::from(character)).map(|p| p.ranking_key()))
        })
    }

    /// Script abstract character numbers against the caller's script data: 0 is
    /// the default character, 9900..9949 go through the global abstraction,
    /// 9950..9952 and 9970..9971 are external references, 9953..9962 are
    /// packed locals, anything else is (0, 0). A local that still names a 99xx
    /// code is resolved by the caller's lookup.
    pub(crate) fn resolve_script_character(
        &self,
        number: u32,
        variant: u32,
        defaults: &crate::defaults::ScriptDefaults,
        locals: &crate::event_values::ScriptValues,
    ) -> io::Result<(u32, u32)> {
        crate::abstraction::character(
            number,
            variant,
            defaults,
            locals,
            |code| self.resolve_inventory_character(code),
            |code| {
                let pair = match code {
                    9950..=9952 => {
                        self.equipment_reference(code, (defaults.character, defaults.variant))?
                    }
                    _ => self
                        .person_attachment_reference(code, defaults.character)
                        .ok_or_else(|| {
                            io::Error::other("person attachment reference unavailable")
                        })?,
                };
                Ok((u32::from(pair.0), u32::from(pair.1)))
            },
        )
    }

    /// [`Self::resolve_script_character`] with a request's script view, or
    /// the published slot defaults and zero locals when it has none.
    pub(crate) fn resolve_script_character_in(
        &self,
        values: Option<&crate::interpreter::ScriptValueAccess<'_>>,
        number: u32,
        variant: u32,
    ) -> io::Result<(u32, u32)> {
        let fallback_defaults = crate::defaults::ScriptDefaults {
            status: 0,
            character: self.slot_defaults.0,
            variant: self.slot_defaults.1,
            object_name: [0; 16],
        };
        let fallback_locals = crate::event_values::ScriptValues {
            local: [0; 10],
            mode: 0,
        };
        let (defaults, locals) = values.map_or((&fallback_defaults, &fallback_locals), |values| {
            values.character_context()
        });
        self.resolve_script_character(number, variant, defaults, locals)
    }

    /// Character lookup: zero finds nothing, and a number >= 9900 is resolved
    /// through the global abstraction before the slot search. Every lookup of a
    /// script's character number goes through here.
    pub(crate) fn find_character(&self, number: u32, variant: u32) -> Option<ActorId> {
        self.actors.find_resolving(number, variant, |code| {
            self.resolve_inventory_character(code)
        })
    }

    // -----------------------------------------------------------------------
    // The camera family
    // -----------------------------------------------------------------------

    /// One `CameraDiagnostic`, folded onto one line per distinct value.
    fn note_camera(&mut self, diagnostic: CameraDiagnostic, opcode: u8) {
        self.note_once_dynamic(
            format!("session.camera.diagnostic:{diagnostic:?}"),
            "session.camera.diagnostic",
            format!("camera_runtime reports {diagnostic:?}"),
            Some(opcode),
        );
    }

    /// A scene camera or target object a request named and the handler did
    /// not place. The camera and target lookups answer the system's own camera
    /// and target when no background data is attached (status 0x2000 or a null
    /// handler) and when the name search finds no node. The handler has already
    /// taken that object, so neither is a gap; only a node the displayed tree
    /// does name, or a tree the provider cannot search, is.
    fn note_camera_scene_unresolved(
        &mut self,
        assets: &mut dyn EventAssets,
        map: Option<u32>,
        name: SceneCameraName,
        opcode: u8,
    ) {
        let (role, object) = if name.target {
            ("target", "+0x104")
        } else {
            ("camera", "+0x100")
        };
        let Some(map) = map else {
            self.note_once_dynamic(
                format!(
                    "session.camera.scene_no_map:{}:{}:{}",
                    name.selector, name.cut, name.target
                ),
                "session.camera.scene_no_map",
                format!(
                    "get camera object selector {} cut {} ({role}): no map attached, system {object} object kept",
                    name.selector, name.cut
                ),
                Some(opcode),
            );
            return;
        };
        // A provider error is treated as a tree it cannot search.
        if assets.camera_scene_names(map, name).ok().flatten() == Some(false) {
            return;
        }
        self.note_once_dynamic(
            format!(
                "session.camera.scene_unresolved:{}:{}:{}",
                name.selector, name.cut, name.target
            ),
            "session.camera.scene_unresolved",
            format!(
                "get camera object selector {} cut {} ({role}): node of map {map} not placed; object keeps its position",
                name.selector, name.cut
            ),
            Some(opcode),
        );
    }

    #[cfg(test)]
    fn camera_command(
        &mut self,
        assets: &mut dyn EventAssets,
        origin: RequestOrigin,
        command: &DecodedCommand,
    ) -> io::Result<()> {
        self.camera_command_with_values(assets, origin, command, None)
    }

    fn camera_command_with_values(
        &mut self,
        assets: &mut dyn EventAssets,
        origin: RequestOrigin,
        command: &DecodedCommand,
        mut script_values: Option<&mut crate::interpreter::ScriptValueAccess<'_>>,
    ) -> io::Result<()> {
        let _ = origin;
        if command.opcode == 0x59 && command.argument >> 4 == 15 {
            return self.ambient_colour_command(command);
        }
        let opcode = command.opcode;
        let mut decoded = Vec::new();
        let requests = match decode_camera_command(command, &mut decoded) {
            Ok(requests) => requests,
            Err(error) => {
                self.note_once_dynamic(
                    format!("session.camera.decode_refused:{opcode:#04x}"),
                    "session.camera.decode_refused",
                    format!(
                        "decode_camera_command refused opcode {opcode:#04x} argument {:#04x}: \
                         {error}",
                        command.argument
                    ),
                    Some(opcode),
                );
                self.camera.unresolved_commands = self.camera.unresolved_commands.saturating_add(1);
                self.diagnosed();
                return Ok(());
            }
        };
        if opcode == 0x57 && command.argument & 3 == 0 {
            return Ok(()); // no camera or target manager selected
        }
        let set_display_instant = requests
            .iter()
            .any(|r| matches!(r, crate::camera_runtime::CameraRequest::HardCut));
        if set_display_instant {
            self.camera_display_instant = crate::character_display::set_instant_mode();
            // The background's instant flag is set beside instant mode:
            // occluding map objects snap on the cut.
            self.map.object_display.instant = true;
        }
        for diagnostic in decoded {
            self.note_camera(diagnostic, opcode);
        }
        let map = self.map.displayed;
        self.camera_system.set_scene_map(map);

        let mut requests = requests;
        for request in &mut requests {
            self.resolve_camera_move_source(assets, request, script_values.as_deref_mut())?;
            self.resolve_camera_node(assets, request)?;
            if let crate::camera_runtime::CameraRequest::CaptureTarget {
                coefficient,
                character,
                variant,
                node,
            } = request
                && *coefficient != 0.0
            {
                (*character, *variant) = self.resolve_script_capture_target(
                    (*character, *variant),
                    script_values
                        .as_deref()
                        .map(|values| values.character_context()),
                )?;
                // Name mode 2 reads the script's object name while status bit 7
                // is set, else passes null (the character root).
                if *node == crate::camera_runtime::MoveSourceNodeName::ScriptObjectName {
                    *node = script_values
                        .as_deref()
                        .map(|values| values.character_context().0)
                        .filter(|defaults| defaults.status & 0x80 != 0)
                        .map_or(
                            crate::camera_runtime::MoveSourceNodeName::CharacterRoot,
                            |defaults| {
                                crate::camera_runtime::MoveSourceNodeName::Operand(
                                    defaults.object_name,
                                )
                            },
                        );
                }
            }
            if let crate::camera_runtime::CameraRequest::OrbitTransform {
                relative: true,
                yaw: Some(yaw),
                ..
            } = request
            {
                if let Some(actor) = self
                    .camera_system
                    .capture_character
                    .and_then(|(number, variant)| {
                        self.find_character(u32::from(number), u32::from(variant))
                    })
                    .and_then(|id| self.actors.get(id))
                {
                    // The captured object's forward axis: the handler matrix,
                    // body slope included.
                    let matrix = actor.world_matrix();
                    let heading = matrix[0][2].atan2(if matrix[2][2] == 0.0 {
                        matrix[1][2]
                    } else {
                        matrix[2][2]
                    });
                    *yaw = crate::camera_runtime::orbit::wrap(crate::camera_runtime::r5900::add(
                        *yaw, heading,
                    ));
                }
            }
        }
        let mut outcomes = Vec::new();
        let bound_before = self.camera_system.stats.lens_bound;
        {
            let map_frame = self.map.animation.frame;
            for request in requests {
                // Command 0x50 hands camera and target selection frame 0.0 for
                // their value pass.
                let selection = matches!(
                    request,
                    crate::camera_runtime::CameraRequest::SelectCamera { .. }
                        | crate::camera_runtime::CameraRequest::SetCameraTarget { .. }
                );
                let mut source = AssetCameraScene {
                    assets: &mut *assets,
                    map,
                    frame: if selection { 0.0 } else { map_frame },
                    map_frame,
                };
                let mut scene = camera::CameraScene {
                    source: &mut source,
                    screen: camera::DEFAULT_SCREEN,
                };
                outcomes.push(self.camera_system.apply(request, &mut scene));
            }
        }
        if self.camera_system.stats.lens_bound != bound_before {
            let tick = self.tick;
            if let Some(bound) = self.camera_system.bound_lens.as_mut() {
                bound.tick = tick;
            }
        }
        let mut applied = 0u64;
        let mut reported = 0u64;
        for outcome in outcomes {
            match outcome {
                CameraOutcome::Applied => applied = applied.saturating_add(1),
                CameraOutcome::SceneUnresolved(name) => {
                    applied = applied.saturating_add(1);
                    self.note_camera_scene_unresolved(assets, map, name, opcode);
                }
                CameraOutcome::Reported(diagnostic) => {
                    reported = reported.saturating_add(1);
                    self.note_camera(diagnostic, opcode);
                }
                CameraOutcome::Unowned(message) => {
                    self.refuse_accuracy("CB07", message);
                    reported = reported.saturating_add(1);
                    self.note_once_dynamic(
                        format!("session.camera.arm_unowned:{opcode:#04x}"),
                        "session.camera.arm_unowned",
                        message.to_owned(),
                        Some(opcode),
                    );
                }
            }
        }
        self.camera_system.stats.requests_applied = self
            .camera_system
            .stats
            .requests_applied
            .saturating_add(applied);
        self.camera_system.stats.requests_reported = self
            .camera_system
            .stats
            .requests_reported
            .saturating_add(reported);
        if applied != 0 {
            self.executed();
        } else {
            self.camera.unresolved_commands = self.camera.unresolved_commands.saturating_add(1);
            self.diagnosed();
        }
        Ok(())
    }

    /// The camera animation's value passes: what each live slot's object takes
    /// from the background SAF at that slot's frame. Slot 0 is the selected
    /// target, slot 1 the selected camera. The system's own camera and target
    /// bind no entry, so the pass returns 0 and stores nothing. `None` when
    /// the provider cannot answer.
    fn camera_animation_objects(
        &mut self,
        assets: &mut dyn EventAssets,
        map: Option<u32>,
    ) -> io::Result<Option<crate::camera_runtime::AnimationObjects>> {
        let Some(map) = map else {
            return Ok(None);
        };
        let selected = [
            self.camera_system.selected_target,
            self.camera_system.selected_camera,
        ];
        let frames = self.camera_system.system.animation_frames();
        let mut objects = [crate::camera_runtime::AnimationValues::default(); 2];
        // The target's value pass, then the camera's, each from the SAF
        // controller's fields as the one before left them.
        let mut controller = self.camera_system.saf_controller;
        for (index, frame) in frames.into_iter().enumerate() {
            let Some(frame) = frame else {
                continue;
            };
            let name = selected[index].unwrap_or(camera::SceneCameraName {
                selector: 0,
                cut: 0,
                target: index == 0,
            });
            let Some(values) = assets.camera_animation_values(map, name, frame, controller)? else {
                return Ok(None);
            };
            controller = values.controller;
            objects[index] = values;
        }
        self.camera_system.saf_controller = controller;
        Ok(Some(objects))
    }

    /// SAF value types 25/26's background nodes as the camera's and the target's
    /// parents: building each matrix multiplies it by its node's world matrix
    /// as it is this Run.
    fn refresh_camera_node_parent(&mut self, assets: &mut dyn EventAssets) -> io::Result<()> {
        let Some(map) = self.map.displayed else {
            return Ok(());
        };
        if let Some(name) = self.camera_system.parent_node {
            match self.background_node_object(assets, map, &name)? {
                Some(parent) => self.camera_system.system.set_node_parent(parent),
                None => self.note_once(
                    "session.camera.node_parent_unresolved",
                    "SetValue type 25/26 camera parent node unresolved; previous parent kept"
                        .to_owned(),
                    None,
                ),
            }
        }
        match self.camera_system.target_parent_node {
            None => self.camera_system.system.set_target_node_parent(None),
            Some(name) => match self.background_node_object(assets, map, &name)? {
                Some(parent) => self.camera_system.system.set_target_node_parent(Some(parent)),
                None => self.note_once(
                    "session.camera.target_node_parent_unresolved",
                    "SetValue type 25/26 camera target parent node unresolved; previous parent kept".to_owned(),
                    None,
                ),
            },
        }
        Ok(())
    }

    /// A background node's world matrix as it is this Run, as a hierarchy
    /// parent.
    fn background_node_object(
        &mut self,
        assets: &mut dyn EventAssets,
        map: u32,
        name: &[u8; 16],
    ) -> io::Result<Option<crate::camera_runtime::SceneObject>> {
        let frame = self.map.animation.evaluated_frame();
        let day = self.map.background_phase()?;
        let matrix = assets.background_node_matrix(
            map,
            name,
            frame,
            day,
            &self.map.object_animation.frames,
            &mut self.map.background_pose,
        )?;
        Ok(matrix.map(|matrix| crate::camera_runtime::SceneObject {
            position: [matrix[0][3], matrix[1][3], matrix[2][3]],
            basis: Some(std::array::from_fn(|row| {
                std::array::from_fn(|column| matrix[row][column])
            })),
            posture: None,
            ..Default::default()
        }))
    }

    /// The background update's value pass on the camera's and the target's
    /// objects when they are scene nodes and the map clock ran this Run, at the
    /// frame it ran at. A refused entry is reported and leaves the camera
    /// animation's objects.
    fn camera_background_objects(
        &mut self,
        assets: &mut dyn EventAssets,
        map: Option<u32>,
        before_background: bool,
    ) -> Option<crate::camera_runtime::AnimationObjects> {
        let clock = &self.map.animation;
        if !clock.settled || clock.halt != 0 {
            return None;
        }
        // The view precedes the background value pass, but projection uses
        // the same SAF sample that the background is about to evaluate.
        let frame = if before_background {
            clock.frame
        } else {
            clock.evaluated_frame()?
        };
        let map = map?;
        let camera = if self.camera_system.scene_camera_active {
            self.camera_system.selected_camera
        } else {
            None
        };
        let selected = [self.camera_system.selected_target, camera];
        let mut objects = [crate::camera_runtime::AnimationValues::default(); 2];
        // One value pass: each answer folds the whole pass from the
        // controller's fields before it, so either carries them after it.
        // With no scene node there, cut 0 answers the pass alone.
        let before = self.camera_system.saf_controller;
        let mut after = None;
        let pass_only = camera::SceneCameraName {
            selector: 0,
            cut: 0,
            target: false,
        };
        let queries = if selected.iter().all(Option::is_none) {
            [None, Some(pass_only)]
        } else {
            selected
        };
        // Each object's parent link as this pass's type 26 compares it.
        use crate::camera_runtime::ObjectParent;
        let camera_parent = match (
            self.camera_system.parent_node,
            self.camera_system.parent_target,
        ) {
            (Some(node), _) => ObjectParent::Node(node),
            (None, Some(target)) if self.camera_system.system.camera_has_parent() => {
                ObjectParent::Scene(target)
            }
            (None, _) if self.camera_system.system.camera_has_parent() => ObjectParent::Object,
            (None, _) => ObjectParent::None,
        };
        let target_parent = self
            .camera_system
            .target_parent_node
            .map_or(ObjectParent::None, ObjectParent::Node);
        let parents = [target_parent, camera_parent];
        for (index, name) in queries.into_iter().enumerate() {
            let Some(name) = name else {
                continue;
            };
            match assets.camera_background_values(map, name, frame, before, Some(parents[index])) {
                Ok(Some(values)) => {
                    after = Some(values.controller);
                    if selected[index].is_some() {
                        objects[index] = values;
                    } else {
                        // The pass's stores outside the objects only.
                        objects[index].controller = values.controller;
                        objects[index].ambient_310 = values.ambient_310;
                        objects[index].fog = values.fog;
                        objects[index].hemisphere_370 = values.hemisphere_370;
                        objects[index].hemisphere_380 = values.hemisphere_380;
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    self.note_once(
                        "session.camera.background_set_values_refused",
                        error.to_string(),
                        None,
                    );
                    return None;
                }
            }
        }
        if let Some(after) = after {
            self.camera_system.saf_controller_before_pass = before;
            self.camera_system.saf_controller = after;
        }
        Some(objects)
    }

    /// The active camera's look object when it is a scene node other than the
    /// target: what the background update's value pass stored into it this
    /// Run, which the next camera update's matrix build looks at.
    fn refresh_camera_look(&mut self, assets: &mut dyn EventAssets) {
        use camera::{AuthoredLook, LookRef};
        let clock = &self.map.animation;
        if !clock.settled || clock.halt != 0 {
            return;
        }
        let (Some(map), Some(frame)) = (self.camera_system.scene_map, clock.evaluated_frame())
        else {
            return;
        };
        let look = self.camera_system.camera_look;
        let owner = match look {
            Some(LookRef::CameraTarget(owner)) => Some(owner),
            _ => self.camera_system.selected_camera,
        };
        let authored = match (look, owner) {
            (Some(LookRef::Node(name)), _) if self.camera_system.scene_node(name).is_some() => None,
            (Some(LookRef::Node(_) | LookRef::CameraTarget(_)), Some(owner)) => assets
                .camera_scene_authored_look(Some(map), owner.selector, owner.cut, frame)
                .ok()
                .flatten(),
            _ => None,
        };
        let object = match look {
            Some(LookRef::Node(name)) => match self.camera_system.scene_node(name) {
                Some(state) => {
                    let mut object = state.object;
                    match assets.camera_background_values(
                        map,
                        name,
                        frame,
                        self.camera_system.saf_controller_before_pass,
                        Some(crate::camera_runtime::ObjectParent::None),
                    ) {
                        Ok(Some(values)) => values.apply(&mut object, None),
                        Ok(None) => {}
                        Err(error) => {
                            self.note_once(
                                "session.camera.background_set_values_refused",
                                error.to_string(),
                                None,
                            );
                            return;
                        }
                    }
                    object
                }
                None => match authored {
                    Some(AuthoredLook::Node {
                        name: Some(found),
                        object,
                    }) if found == name => object,
                    _ => return,
                },
            },
            Some(LookRef::CameraTarget(_)) => match authored {
                Some(AuthoredLook::Node { object, .. }) => object,
                _ => return,
            },
            _ => return,
        };
        self.camera_system
            .system
            .set_camera_look(crate::camera_runtime::CameraLook::Object(object));
    }

    fn run_rail_camera(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
    ) -> io::Result<Option<crate::camera_runtime::PosePair>> {
        use crate::camera_rail;
        let map = self.map.displayed;
        self.camera_system.set_scene_map(map);
        let Some(table) = assets.camera_rail_table(map)? else {
            self.camera_system.rail_table_unresolved = true;
            return Ok(None);
        };
        if !table.armable() {
            return Ok(None);
        }

        let follow = camera::resolve_capture_character(0x26AC, self.policy.current_character);
        let Some((player, land_camera)) = self
            .actors
            .find(u32::from(follow), 0)
            .and_then(|id| self.actors.get(id))
            .map(|actor| {
                let position = actor.placement.position;
                (
                    [position.x, position.y, position.z],
                    actor.floor.land_camera,
                )
            })
        else {
            self.camera_system.rail_player_unresolved = true;
            return Ok(None);
        };

        let rail_number = (land_camera & 0xff) as u8;
        if rail_number != 0 {
            if let Some(forced) = table
                .cameras
                .iter()
                .position(|facts| facts.index == rail_number)
            {
                self.camera_system.rail_forced = Some(forced);
            }

            if self.camera_system.rail_landscape_duration_pending {
                let raw = ((land_camera >> 16) & 0xff) as u8;
                self.camera_system.rail_switch_duration = match raw {
                    0 => crate::camera_rail::RAIL_TRANSITION_DEFAULT_FRAMES,
                    u8::MAX => 0.0,
                    frames => f32::from(frames),
                };
            }
        }
        self.camera_system.rail_landscape_duration_pending = false;

        let mut refused = false;
        let forced = self.camera_system.rail_forced;
        let solve = camera_rail::calcu_frame(&table, player, forced, |camera, frame| match assets
            .camera_rail_sample(map, camera, frame)
        {
            Ok(Some(pose)) => Some(pose.target),
            Ok(None) => {
                refused = true;
                None
            }
            Err(_) => {
                refused = true;
                None
            }
        });
        let Some(solve) = solve else {
            self.camera_system.rail_sample_refused |= refused;
            return Ok(None);
        };
        self.camera_system.rail_sample_refused |= refused;
        if refused {
            return Ok(None);
        }
        self.camera_system.rail_frame = solve.frame;
        self.camera_system.rail_solve = Some(solve);
        self.camera_system.stats.rail_rounds = self
            .camera_system
            .stats
            .rail_rounds
            .saturating_add(u64::from(solve.rounds));
        if solve.rounds_exhausted {
            self.camera_system.stats.rail_rounds_exhausted = self
                .camera_system
                .stats
                .rail_rounds_exhausted
                .saturating_add(1);
        }
        let facts = &table.cameras[solve.camera];
        let sampled = assets.camera_rail_sample(map, solve.camera, solve.frame)?;
        if sampled.is_none() && (facts.camera_animated || facts.target_animated) {
            self.camera_system.rail_sample_refused = true;
            return Ok(None);
        }
        let incoming = camera_rail::rail_pose(facts, sampled);

        if self.camera_system.rail_current != Some(solve.camera) {
            let first = self.camera_system.rail_current.is_none();
            let outgoing = crate::camera_runtime::PosePair {
                camera: self
                    .camera_system
                    .system
                    .current_value(crate::camera_runtime::MoveKind::CameraPosition),
                target: self
                    .camera_system
                    .system
                    .current_value(crate::camera_runtime::MoveKind::TargetPosition),
            };
            let outgoing_fov = self.camera_system.system.lens().angle_260;
            self.camera_system.rail_current = Some(solve.camera);
            let name = SceneCameraName {
                selector: 1,
                cut: u32::from(facts.index),
                target: false,
            };
            // The camera selection gets the rail frame.
            let mut source = AssetCameraScene {
                assets,
                map,
                frame: solve.frame,
                map_frame: self.map.animation.frame,
            };
            let mut scene = camera::CameraScene {
                source: &mut source,
                screen: camera::DEFAULT_SCREEN,
            };
            let outcome = self.camera_system.apply(
                crate::camera_runtime::CameraRequest::SelectCamera {
                    selector: 1,
                    cut: u32::from(facts.index),
                },
                &mut scene,
            );
            // Rail byte 5 bit 1 (the rail start's flag) adds the pair's target
            // selection.
            if self.camera_system.rail_target {
                let _ = self.camera_system.apply(
                    crate::camera_runtime::CameraRequest::SetCameraTarget {
                        selector: 1,
                        cut: u32::from(facts.index),
                    },
                    &mut scene,
                );
            }
            if let CameraOutcome::SceneUnresolved(_) = outcome {
                self.note_once_dynamic(
                    format!("session.camera.rail_scene_unresolved:{}", name.cut),
                    "session.camera.rail_scene_unresolved",
                    format!(
                        "rail camera selected RailCam{:02} but it has no scene position",
                        facts.index
                    ),
                    None,
                );
            }
            let incoming_fov = self.camera_system.system.lens().angle_260;
            let duration = if first {
                self.camera_system.rail_duration
            } else {
                self.camera_system.rail_switch_duration
            };
            self.camera_system.release_rail_interpolator();
            self.camera_system.rail_transition =
                camera_rail::RailTransition::start(outgoing, outgoing_fov, incoming_fov, duration);
        }
        let Some(transition) = self.camera_system.rail_transition.as_mut() else {
            return Ok(Some(incoming));
        };
        let sample = transition.run(incoming, sync);
        self.camera_system.system.lens_mut().angle_260 = sample.fov;
        if sample.finished {
            self.camera_system.release_rail_interpolator();
        }
        Ok(Some(sample.pose))
    }

    /// Speaker Settings: the config angles positional SE volume pans between,
    /// from the next positional SE on.
    pub fn set_speaker_angles(&mut self, angles: [f32; 4]) {
        if let Some(seed) = self.session_seed.as_mut() {
            seed.state.config.set_speaker_angles(angles);
        }
    }

    pub fn run_camera(&mut self, assets: &mut dyn EventAssets, sync: f32) -> io::Result<()> {
        self.advance_camera(assets, sync, false)?;
        self.finish_camera_tasks(assets);
        self.run_auto_focus(assets, sync);
        Ok(())
    }

    pub(crate) fn process_scene_camera(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
    ) -> io::Result<()> {
        self.advance_camera(assets, sync, true)
    }

    fn advance_camera(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
        before_background: bool,
    ) -> io::Result<()> {
        // Only this Run's camera completes a talk start's camera side.
        let pending_camera_side = self.talk.pending_camera_side.take();
        // A later target selection changes the camera's target and look
        // object, not the object kept as its parent. Its original
        // background task may still animate it; resolve that named object's
        // prepared local channels.
        if !self.camera_system.system.camera_parent_follows_target()
            && self.camera_system.system.camera_has_parent()
            && let Some(name) = self.camera_system.parent_target
        {
            // That node is the object target selection left, with what the
            // background update's value pass last stored.
            let frame = self.map.animation.frame;
            let kept = match (
                self.camera_system.scene_node(name),
                self.camera_system.scene_map,
            ) {
                (Some(state), Some(map)) => {
                    let stored = match self.map.animation.evaluated_frame() {
                        Some(stored) => assets.camera_background_values(
                            map,
                            name,
                            stored,
                            self.camera_system.saf_controller_before_pass,
                            Some(crate::camera_runtime::ObjectParent::None),
                        ),
                        None => Ok(None),
                    };
                    stored.ok().map(|values| {
                        let mut object = state.object;
                        if let Some(values) = values {
                            values.apply(&mut object, None);
                        }
                        object
                    })
                }
                _ => None,
            };
            let parent = match kept {
                Some(object) => object,
                None => assets
                    .camera_scene_local_object(
                        self.camera_system.scene_map,
                        name.selector,
                        name.cut,
                        true,
                        frame,
                    )?
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::Unsupported,
                            "camera hierarchy parent has no SSF local channels",
                        )
                    })?,
            };
            self.camera_system
                .system
                .update_retained_camera_parent(parent);
        }
        let fast = self.particles.random().parts().0;
        self.camera_system.system.set_noise_seed(fast.seed());
        use crate::camera_runtime::CameraMode;

        if std::mem::take(&mut self.pending_rail_arm) {
            // Map setting moves the camera rail (true, 0.0).
            self.camera_system.system.move_camera_rail(0.0)?;
            self.camera_system.rail_target = true;
            self.camera_system.rail_current = None;
            self.camera_system.rail_solve = None;
            self.camera_system.rail_frame = 0.0;
            self.camera_system.rail_duration = 0.0;
            self.camera_system.rail_switch_duration = -1.0;
            self.camera_system.rail_forced = None;
            self.camera_system.rail_landscape_duration_pending = true;
            self.camera_system.rail_transition = None;
        }
        let map = self.map.displayed;
        let mode = self.camera_system.system.mode();
        let suspended = self.camera_system.system.is_suspended();
        let rail = if matches!(mode, CameraMode::Rail) && !suspended {
            self.run_rail_camera(assets, sync)?
        } else {
            None
        };
        // A new Run: every fog store so far precedes this Run's world fog,
        // the selections' ones of this Run last.
        // The fog stores are the active camera's own fields.
        let selected_fog = std::mem::take(&mut self.camera_system.pending_fog);
        let fog = &mut self.camera_system.system.lens_mut().fog;
        fog.begin_run();
        fog.before_wld_fog.merge(selected_fog);
        let animation = if matches!(mode, CameraMode::Animation) && !suspended {
            self.camera_animation_objects(assets, map)?
        } else {
            None
        };
        if rail.is_some() {
            self.camera_system.stats.rail_poses =
                self.camera_system.stats.rail_poses.saturating_add(1);
        }
        if animation.is_some() {
            self.camera_system.stats.animation_poses =
                self.camera_system.stats.animation_poses.saturating_add(1);
        }
        // SAF value type 25's parent: a selection's value pass follows the
        // camera selection's parent clear, and the camera animation's precedes
        // this Run's matrix build. The node's world matrix is resolved again
        // every Run.
        if let Some(name) = self.camera_system.pending_parent_node.take() {
            self.camera_system.parent_target = None;
            self.camera_system.parent_node = Some(name);
        }
        if let Some([_, camera]) = animation
            && let Some(name) = camera.parent_208
        {
            self.camera_system.parent_target = None;
            self.camera_system.parent_node = Some(name);
        }
        // The same on the target: target selection's value pass follows its
        // parent clear, and the camera animation's precedes its matrix build.
        if let Some(name) = self.camera_system.pending_target_parent_node.take() {
            self.camera_system.target_parent_node = Some(name);
        }
        if let Some([target, _]) = animation
            && let Some(name) = target.parent_208
        {
            self.camera_system.target_parent_node = Some(name);
        }
        self.refresh_camera_node_parent(assets)?;

        let capture = if self.camera_system.wants_capture_source() {
            let character =
                self.camera_system
                    .capture_character
                    .and_then(|(character, variant)| {
                        // The character lookup resolves a 99xx capture again.
                        self.find_character(u32::from(character), u32::from(variant))
                    });
            if let Some(character) = character {
                // Capture rejects a missing model, then copies the world matrix
                // including the current parent hierarchy. Reuse the
                // position-query owner rather than a display snapshot or a
                // decomposed, possibly stale attachment placement. A named node
                // is searched first; command 0x55 sets the fallback bit, so a
                // miss falls back to the root.
                let node = self.camera_system.capture_node;
                let named = if node[0] != 0 {
                    self.position_character_matrix(
                        assets,
                        character,
                        crate::commands::actor_semantics::NodeName::Inline(node),
                        &mut Vec::new(),
                    )?
                } else {
                    None
                };
                match named {
                    Some(world) => Some(world),
                    None => self.position_character_matrix(
                        assets,
                        character,
                        crate::commands::actor_semantics::NodeName::None,
                        &mut Vec::new(),
                    )?,
                }
                .map(|world| crate::camera_runtime::CapturedObject {
                    world,
                    ground_height: None,
                })
            } else {
                None
            }
        } else {
            None
        };
        if capture.is_some() {
            self.camera_system.stats.capture_resolutions = self
                .camera_system
                .stats
                .capture_resolutions
                .saturating_add(1);
        }

        let option = self.camera_system.display_option;
        let widescreen = option.widescreen();
        let background = self.camera_background_objects(assets, map, before_background);
        let mut input = self
            .camera_system
            .tick_input_for_option(sync, option, capture, rail, animation);
        input.background = background;
        // The stores into the other live objects, in order: the selections'
        // value passes, the camera animation's, then the background update's.
        // The active camera's fog splits around the camera update's world fog;
        // the light manager's ambient all precedes the background update's
        // ambient copy, which the light manager owner keeps.
        let selected_ambient =
            std::mem::replace(&mut self.camera_system.pending_ambient_310, [None; 4]);
        self.map.environment.store_saf_ambient(selected_ambient);
        let [sky, ground] =
            std::mem::replace(&mut self.camera_system.pending_hemisphere, [None; 2]);
        self.map.environment.store_saf_hemisphere(sky, ground);
        for values in animation.iter().flatten() {
            self.map.environment.store_saf_ambient(values.ambient_310);
            self.map
                .environment
                .store_saf_hemisphere(values.hemisphere_370, values.hemisphere_380);
            self.camera_system
                .system
                .lens_mut()
                .fog
                .before_wld_fog
                .merge(values.fog);
        }
        // The background update's types 25/26 on the camera or the target take
        // effect from the next matrix build; this Run's view is already made.
        let background_parent = background.and_then(|[_, camera]| camera.parent_208);
        let background_target_parent = background.and_then(|[target, _]| target.parent_208);
        for values in background.iter().flatten() {
            self.map.environment.store_saf_ambient(values.ambient_310);
            self.map
                .environment
                .store_saf_hemisphere(values.hemisphere_370, values.hemisphere_380);
            self.camera_system
                .system
                .lens_mut()
                .fog
                .after_wld_fog
                .merge(values.fog);
        }
        // The free camera reads the right stick and the new-press word when its
        // flag bit 31 is set; the orbit ignores both otherwise.
        self.camera_system
            .system
            .orbit
            .set_field_pad(self.right_stick_axis.map(i32::from), self.pad.edge);
        let map_state = &mut self.map;
        match self
            .camera_system
            .system
            .run_with_orbit_scene(&input, |flags, target, eye| {
                let root_y = if flags & 1 != 0 {
                    if let Some(map) = map {
                        let mut name = [0u8; 16];
                        name[..4].copy_from_slice(b"Root");
                        assets
                            .background_node_matrix(
                                map,
                                &name,
                                map_state.animation.evaluated_frame(),
                                map_state.background_phase()?,
                                &map_state.object_animation.frames,
                                &mut map_state.background_pose,
                            )?
                            .map_or(0.0, |matrix| matrix[1][3])
                    } else {
                        0.0
                    }
                } else {
                    0.0
                };
                let cross = if flags & 2 != 0 {
                    assets.orbit_camera_cross_line(map, target, eye)?
                } else {
                    None
                };
                Ok((root_y, cross))
            }) {
            Ok(frame) => {
                self.camera_system.frame = Some(frame);
                if self.camera_system.first_frame.is_none() {
                    self.camera_system.first_frame = Some(frame);
                    self.camera_system.first_frame_tick = Some(self.tick);
                }
                self.camera_system.stats.frames = self.camera_system.stats.frames.saturating_add(1);

                if let Some((name, bound)) = self.camera_system.pending_cut.take()
                    && self.camera_system.cuts.len() < camera::MAX_CAMERA_CUTS
                {
                    let tick = self.tick;
                    self.camera_system.cuts.push(camera::CameraCut {
                        tick,
                        name,
                        bound,
                        frame,
                    });
                }
                self.camera.position = Vector3::new(frame.eye[0], frame.eye[1], frame.eye[2]);
                self.camera.target =
                    Vector3::new(frame.target[0], frame.target[1], frame.target[2]);
                self.camera.fov = frame.angle_260;
                self.camera.widescreen = widescreen;
                if let Some(pending) = pending_camera_side {
                    let look = [
                        frame.target[0] - frame.eye[0],
                        frame.target[1] - frame.eye[1],
                        frame.target[2] - frame.eye[2],
                    ];
                    let table = crate::message::bustup::camera_side_table(
                        pending.eye,
                        look,
                        &pending.speakers,
                    );
                    self.talk.runtime.set_camera_side(table);
                }
            }
            Err(error) => {
                self.note_once(
                    "session.camera.frame_refused",
                    format!(
                        "make matrix refused this frame's pose: {error}; previous frame stands"
                    ),
                    None,
                );
            }
        }

        // The character-position camera mode 5 zeroed the active camera's look
        // object and parent this Run.
        self.camera_system.settle_character_position();
        if let Some(name) = background_target_parent {
            self.camera_system.target_parent_node = Some(name);
        }
        if let Some(name) = background_parent {
            self.camera_system.parent_target = None;
            self.camera_system.parent_node = Some(name);
        }
        if background_parent.is_some() || background_target_parent.is_some() {
            self.refresh_camera_node_parent(assets)?;
        }

        let day_colour = match self.map.data_map() {
            Some(map) => {
                let phases = self.map.environment_phases()?;
                let frame = match phases {
                    Some(phases) => phases.fog_colour_controls,
                    None => Some(self.map.background_phase()?),
                };
                assets.sample_map_fog_colour_at_optional_frame(map, frame)?
            }
            None => None,
        };
        let sync_count = sync;
        if let Some(word) = self
            .camera_system
            .system
            .set_wld_fog_colour(day_colour, sync_count)
        {
            self.map.environment_colour = Some(word);
        }

        if !suspended {
            self.camera_system.rail_frame += sync;
        }
        let fast =
            crate::particles::random::FastRandom::from_seed(self.camera_system.system.noise_seed());
        self.particles.random_mut().set_fast_state(fast);
        self.faces.set_fast_random_state(fast);
        let diagnostics = self.camera_system.system.take_diagnostics();
        for diagnostic in diagnostics {
            self.note_camera(diagnostic, 0x51);
        }
        Ok(())
    }

    // Late camera consumers need the updated background and actor transforms.
    // They never advance the camera or its capture timers a second time.
    pub(crate) fn finish_camera_tasks(&mut self, assets: &mut dyn EventAssets) {
        self.refresh_camera_look(assets);
        self.manage_auto_focus();
        self.run_lod_groups(assets);
    }

    fn camera_fade_actor(&mut self, id: ActorId) {
        let Some(frame) = self.camera_system.frame else {
            return;
        };
        let Some(actor) = self.actors.get_mut(id) else {
            return;
        };

        if actor.auto_rate.transparency_is_working(2) {
            actor.camera_fade.value = actor.auto_rate.transparency(2);
            return;
        }
        actor.camera_fade.value = actor.auto_rate.transparency(2);
        // The character manager runs a character only when it satisfies
        // the 0x7000_A000 priority mask: data attached and drawn (display
        // bit 0 clear), not clipped out (display bit 5) unless it has a
        // clone chain, and not halted. A no-render or clipped-out actor is
        // never tested against the camera, so a camera passing through it
        // starts no fade, and its instant bit stays pending.
        if actor.clone_of.is_some()
            || !actor.display_manager_runs()
            || actor.clip_out_skips_managers()
            || matches!(
                actor.attachment,
                Some(crate::placement::Attachment::CharacterBone { .. })
            )
        {
            return;
        }
        let Some(walk) = actor.camera_walk else {
            return;
        };
        let hidden = crate::character_display::camera_intersects(
            walk,
            actor.placement.position.as_array(),
            actor.placement.posture.yaw,
            frame.eye,
            false,
        );

        let instant = crate::character_display::take_instant(
            &mut self.camera_display_instant,
            usize::from(id.index),
        );
        let target = if hidden { 0.0 } else { 1.0 };
        let duration = if instant { 0.0 } else { 6.0 };

        for target_id in self.auto_rate_targets(id, true, false) {
            let Some(target_actor) = self.actors.get_mut(target_id) else {
                continue;
            };
            target_actor.auto_rate.play_transparency(
                crate::auto_rate::TRANSPARENT_FLAG_KEEP_RUNNING,
                2,
                duration,
                None,
                target,
            );
            target_actor.camera_fade.value = target_actor.auto_rate.transparency(2);
        }
    }

    // -----------------------------------------------------------------------
    // The message family
    // -----------------------------------------------------------------------

    /// One `crate::message::MessageDiagnostic`, folded on its stable code.
    fn note_message(&mut self, diagnostic: crate::message::MessageDiagnostic) {
        let code = diagnostic.code();
        self.note_once_dynamic(
            format!("session.message.diagnostic:{code}"),
            "session.message.diagnostic",
            format!("message runtime reports {code}: {diagnostic:?}"),
            Some(0x89),
        );
    }

    fn bind_talk_source(
        &mut self,
        slot: u8,
        identity: u32,
        character: (u16, u16),
        bytes: Arc<[u8]>,
    ) -> Option<talk_resources::Release> {
        let key = match slot {
            0 => self
                .actors
                .find(character.0.into(), character.1.into())
                .and_then(|id| {
                    self.action_bindings
                        .get(&id)
                        .and_then(|binding| self.character_files.incarnation(binding.key))
                        .or_else(|| self.actors.get(id)?.action.map(u64::from))
                }),
            2 => self.event_file.map(|file| file as u64),
            3 => self.map.data_resource().map(|r| r.serial),
            _ => None,
        };
        self.talk_resources
            .attach_source(slot, identity, bytes, key)
    }

    fn resolve_message_asset(
        &mut self,
        assets: &mut dyn EventAssets,
        mode: crate::message::AttachMode,
        origin: RequestOrigin,
        character: (u16, u16),
        packet: u16,
    ) -> io::Result<Option<crate::message::MessageAsset>> {
        if mode == crate::message::AttachMode::None {
            return match self.talk_resources.mode_zero_bytes() {
                Some(bytes) => assets.fixed_message_asset_from_bytes(bytes, packet),
                None => Ok(None),
            };
        }
        if mode == crate::message::AttachMode::CharacterActData
            && assets.character_file_source_owned()
        {
            let Some(id) = self
                .actors
                .find(u32::from(character.0), u32::from(character.1))
            else {
                return Ok(None);
            };
            let Some(bytes) = self.resident_action_member(id, 1)? else {
                return Ok(None);
            };
            let mut asset = assets.fixed_message_asset_from_bytes(&bytes, packet)?;
            if let Some(asset) = asset.as_mut() {
                asset.resource_bytes = Some(bytes);
            }
            return Ok(asset);
        }
        let action = self
            .actors
            .find(u32::from(character.0), u32::from(character.1))
            .and_then(|id| self.actors.get(id))
            .and_then(|actor| actor.action);
        if mode == crate::message::AttachMode::CharacterActData
            && let Some(action) = action
        {
            assets.character_action_message_asset(character, action, packet)
        } else {
            assets.message_asset(
                mode,
                self.event_file.unwrap_or(-1),
                origin.script,
                self.map.data_map(),
                character,
                packet,
            )
        }
    }

    fn message_command(
        &mut self,
        assets: &mut dyn EventAssets,
        origin: RequestOrigin,
        command: &DecodedCommand,
        resolved_character: Option<(u16, u16)>,
        mut script_values: Option<&mut crate::interpreter::ScriptValueAccess<'_>>,
    ) -> io::Result<()> {
        self.messages.last_opcode = Some(command.opcode);
        match command.opcode {
            0x88 => {
                if !assets.fixed_message_source_owned() {
                    self.refuse_accuracy(
                        "WG13",
                        "fixed-message source metadata has no owner".to_owned(),
                    );
                    return Ok(());
                }
                let number = command.word(0)? as u16;
                if let Some(span) = assets.fixed_message_span(number)? {
                    self.sync_talk_window_owner();
                    let result = self.talk_resources.load_fixed(
                        number,
                        span,
                        talk_resources::LoadAdmission::Pending,
                    );
                    let close = match result {
                        talk_resources::LoadResult::Started { closed_window, .. }
                        | talk_resources::LoadResult::Ready { closed_window }
                        | talk_resources::LoadResult::Refused { closed_window } => closed_window,
                        talk_resources::LoadResult::Reused => false,
                    };
                    if close {
                        self.release_talk_window(assets);
                    }
                }
                self.executed();
                Ok(())
            }
            0x1b => self.window_dispatch(assets, origin, command, script_values),
            0x89 => {
                let defaults = talk::slot_speaker(self.slot_defaults);
                let request = match TalkRmfRequest::decode(command, defaults) {
                    Ok(request) => request,
                    Err(error) => {
                        self.note_once(
                            "session.message.decode_refused",
                            format!("opcode 0x89's operands could not be decoded: {error}"),
                            Some(0x89),
                        );
                        self.messages.unresolved_commands =
                            self.messages.unresolved_commands.saturating_add(1);
                        self.diagnosed();
                        return Ok(());
                    }
                };
                let character = (request.character.character, request.character.variant);

                let asset = if request.attach_mode == crate::message::AttachMode::None {
                    let Some(bytes) = self.talk_resources.mode_zero_bytes().cloned() else {
                        self.talk.stats.packets_unresolved =
                            self.talk.stats.packets_unresolved.saturating_add(1);
                        self.executed();
                        return Ok(());
                    };
                    assets.fixed_message_asset_from_bytes(&bytes, request.packet)?
                } else {
                    self.resolve_message_asset(
                        assets,
                        request.attach_mode,
                        origin,
                        character,
                        request.packet,
                    )?
                };
                let Some(asset) = asset else {
                    self.talk.stats.packets_unresolved =
                        self.talk.stats.packets_unresolved.saturating_add(1);
                    self.note_once_dynamic(
                        format!(
                            "session.message.packet_unresolved:{:?}",
                            request.attach_mode
                        ),
                        "session.message.packet_unresolved",
                        format!(
                            "message attach mode {:?} selected no RMF packet {}",
                            request.attach_mode, request.packet
                        ),
                        Some(0x89),
                    );
                    self.messages.unresolved_commands =
                        self.messages.unresolved_commands.saturating_add(1);
                    self.diagnosed();
                    return Ok(());
                };
                self.sync_talk_window_owner();
                if request.attach_mode != crate::message::AttachMode::None {
                    if let Some(bytes) = asset.resource_bytes.as_ref() {
                        let identity = match request.attach_mode {
                            crate::message::AttachMode::ScriptMessages => origin.script,
                            crate::message::AttachMode::MapMessages => 0,
                            crate::message::AttachMode::CharacterActData => u32::from(character.0),
                            crate::message::AttachMode::None => unreachable!(),
                        };
                        if self
                            .bind_talk_source(
                                request.attach_mode.file_slot() as u8,
                                identity,
                                character,
                                bytes.clone(),
                            )
                            .is_none()
                        {
                            if request.attach_mode == crate::message::AttachMode::CharacterActData
                                && !assets.character_file_source_owned()
                                && self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict
                            {
                                self.refuse_accuracy(
                                    "WG13",
                                    "character-action RMF pointer after packing selection unsupported".to_owned(),
                                );
                            } else {
                                self.executed();
                            }
                            return Ok(());
                        }
                    } else if self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict {
                        self.refuse_accuracy(
                            "WG13",
                            "Command89 attachment: RMF resource not provided".to_owned(),
                        );
                        return Ok(());
                    }
                }

                if self.talk.runtime.window_open() {
                    self.release_talk_window(assets);
                    self.talk_resources.close_window();
                }
                let tick = self.tick;
                self.talk.runtime.set_accuracy_boundary(
                    self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict,
                    tick,
                );
                let opened =
                    self.talk
                        .start_asset(&request, asset, tick, self.policy.current_character)?;
                if opened {
                    self.talk.origin_script = Some(origin.script);
                    self.talk_resources
                        .open_window(request.attach_mode.file_slot() as u8);
                }

                self.drain_message_events();
                if opened {
                    self.calc_cam_side();
                }
                let diagnostics = std::mem::take(&mut self.talk.diagnostics);
                for diagnostic in diagnostics {
                    self.note_message(diagnostic);
                }
                if !opened && !self.talk.runtime.window_open() {
                    self.note_once(
                        "session.message.empty_packet",
                        "rmf start got a NULL first record; window never opened".to_owned(),
                        Some(0x89),
                    );
                }
                self.talk.stats.requests_applied =
                    self.talk.stats.requests_applied.saturating_add(1);
                self.executed();
                Ok(())
            }
            0x8a => {
                let request = match crate::message::WindowModeRequest::decode(command) {
                    Ok(request) => request,
                    Err(error) => {
                        self.note_once(
                            "session.message.decode_refused",
                            format!("opcode 0x8a's argument could not be decoded: {error}"),
                            Some(0x8a),
                        );
                        self.diagnosed();
                        return Ok(());
                    }
                };
                use crate::message::obi::message as obi_message;

                self.obi_send(obi_message::PUBLISH_RESULT);
                let published = self.messages.obi_window_result;

                let argument = if request.config_dependent {
                    if published >= 2 {
                        self.talk.stats.requests_applied =
                            self.talk.stats.requests_applied.saturating_add(1);
                        self.executed();
                        return Ok(());
                    }
                    u8::from(published != 1)
                } else {
                    request.argument
                };

                if self.pending_event_values.len() < crate::actors::ACTOR_SLOTS {
                    let value = u32::from_ne_bytes(published.to_ne_bytes());
                    self.pending_event_values.push((18, value));
                }

                self.obi_send(obi_message::START);
                self.obi_send(if argument & 0x7F != 0 {
                    obi_message::RAISE
                } else {
                    obi_message::LOWER
                });
                if argument & 0x80 != 0 {
                    self.obi_send(obi_message::SET_HEIGHT);
                }
                self.talk.stats.requests_applied =
                    self.talk.stats.requests_applied.saturating_add(1);
                self.executed();
                Ok(())
            }
            0x8b => {
                let defaults = talk::slot_speaker(self.slot_defaults);
                let mut request = match crate::message::BustupDisplay::decode(command, defaults) {
                    Ok(request) => request,
                    Err(error) => {
                        self.note_once(
                            "session.message.decode_refused",
                            format!("opcode 0x8b's operands could not be decoded: {error}"),
                            Some(0x8b),
                        );
                        self.diagnosed();
                        return Ok(());
                    }
                };
                if let Some((character, variant)) = resolved_character {
                    request.character = crate::message::SpeakerEntry { character, variant };
                }
                // An absent character returns -1 before the bust-up display, so
                // no bust-up slot changes.
                if self
                    .find_character(
                        u32::from(request.character.character),
                        u32::from(request.character.variant),
                    )
                    .is_none()
                {
                    self.executed();
                    return Ok(());
                }

                let tick = self.tick;
                let clone = (request.bustup_mode() == 1)
                    .then(|| {
                        self.attach_bustup_clone(
                            request.character,
                            request.bustup_slot(),
                            request.bustup_variant(),
                            script_values
                                .as_deref_mut()
                                .map(crate::interpreter::ScriptValueAccess::shared_random),
                        )
                    })
                    .flatten();
                self.messages.bustup.disp(
                    tick,
                    request.character,
                    request.bustup_slot(),
                    request.bustup_mode(),
                    request.bustup_variant(),
                    request.fade,
                    0x002F_87B0,
                    clone,
                );
                self.drain_bustup_clones();
                self.note_once(
                    "session.message.bustup_is_a_character_clone",
                    format!(
                        "opcode 0x8b bustup disp(character {}, slot {}, mode {}, variant {}, fade {}): slot, pose and fade applied, no clone drawn",
                        request.character.character,
                        request.bustup_slot(),
                        request.bustup_mode(),
                        request.bustup_variant(),
                        request.fade
                    ),
                    Some(0x8b),
                );
                self.talk.stats.requests_applied =
                    self.talk.stats.requests_applied.saturating_add(1);
                self.executed();
                Ok(())
            }
            _ => {
                if command.opcode == 0x88
                    && self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict
                {
                    let mut fault = crate::accuracy::UnsupportedBehavior::new(
                        "WG13",
                        "talk_load_data message attachment unsupported",
                        self.tick,
                    );
                    fault.opcode = Some(command.opcode);
                    fault.offset = Some(command.offset);
                    return Err(fault.into_error());
                }
                self.messages.unresolved_commands =
                    self.messages.unresolved_commands.saturating_add(1);
                self.unowned_family("message", command);
                Ok(())
            }
        }
    }

    /// The warp window's init, which runs in the first Run of a window 18 that
    /// is not suspended: it looks up the hero (9900, variant 0) and where the
    /// hero is, and only then reads the location code. It saves the pause
    /// permission bit (masked by the pause-lock bit) and clears it. The world
    /// runs it just before that window Run. Warp data a dispatch already built
    /// from the old location is rebuilt from the new one, as the window's
    /// frame-in reads the fresh code.
    fn run_warp_win_init(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
    ) -> io::Result<()> {
        let due = self
            .messages
            .windows
            .get(18)
            .is_some_and(|process| match &process.state {
                crate::message::window::WindowProcessState::CampStyle(window) => {
                    window.has_manager
                        && !window.suspended()
                        && window.state == crate::message::window_camp::BaseState::Init
                }
                _ => false,
            });
        if !due {
            return Ok(());
        }
        let before = self
            .session_seed
            .as_ref()
            .map(|seed| seed.state.config.warp_location_code());
        // The location code is also script global 35, so the found code
        // survives the Run's script-value sync.
        if let Some(hero) = self
            .actors
            .find(u32::from(self.policy.current_character), 0)
            && let Some(code) = self.where_is_hero(assets, hero)?
            && let Some(interpreter) = interpreter
        {
            interpreter.values.global[crate::game_state::WARP_LOCATION_GLOBAL] = code;
        }
        self.application.flags_176 &= !0x20;
        let after = self
            .session_seed
            .as_ref()
            .map(|seed| seed.state.config.warp_location_code());
        if after != before && self.messages.windows.session_warp_region.is_some() {
            self.install_warp_region(assets, None)?;
        }
        Ok(())
    }

    /// The warp display's region data (other-data block 8 points and names, the
    /// allowed ids, the town/castle base and the world display's base and goal
    /// icons) for the current location code, which the warp window's init and
    /// frame-in read. `strict_command` is the dispatch that asked for it, whose
    /// Strict policy refuses a missing region.
    fn install_warp_region(
        &mut self,
        assets: &mut dyn EventAssets,
        strict_command: Option<&DecodedCommand>,
    ) -> io::Result<()> {
        let region_number = self
            .session_seed
            .as_ref()
            .and_then(|seed| crate::message::warp::region(seed.state.config.warp_location_code()));
        let source_region = match region_number {
            Some(number) => assets.warp_region(number)?,
            None => None,
        };
        if let Some(command) = strict_command
            && source_region.is_none()
            && self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict
        {
            let mut fault = crate::accuracy::UnsupportedBehavior::new(
                "WG03",
                "warp OtherData 8 point/name members are unavailable",
                self.tick,
            );
            fault.opcode = Some(command.opcode);
            fault.offset = Some(command.offset);
            return Err(fault.into_error());
        }
        let selected = source_region.as_ref().map_or_else(Vec::new, |source| {
            if region_number != Some(1)
                || self
                    .session_seed
                    .as_ref()
                    .is_some_and(|seed| seed.state.flags.get(787))
            {
                return Vec::new();
            }
            source.selected_ids(|flag| {
                self.session_seed
                    .as_ref()
                    .is_some_and(|seed| seed.state.flags.get(u32::from(flag)))
            })
        });
        let cursor_ids: Vec<u16> = selected
            .iter()
            .copied()
            .filter(|id| {
                !self
                    .session_seed
                    .as_ref()
                    .is_some_and(|seed| seed.state.flags.get(4657 + u32::from(*id)))
            })
            .collect();
        let mut names = Vec::with_capacity(selected.len());
        let metrics = if source_region.is_none() {
            None
        } else {
            Some(assets.glyph_metrics()?)
        };
        for point in source_region.iter().flat_map(|source| &source.points) {
            let Some(source) = source_region
                .as_ref()
                .filter(|_| matches!(point.kind, 2 | 3))
            else {
                names.push(None);
                continue;
            };
            let packet_number = crate::message::warp::name_packet(point.map);
            let asset = assets.fixed_message_asset_from_bytes(&source.name_rmf, packet_number)?;
            let page = if let Some(asset) = asset {
                let packet = crate::message::MessagePacket::parse(
                    usize::from(packet_number),
                    &asset.packet,
                    crate::message::PageStyle::default(),
                    talk::MAX_PACKET_TOKENS,
                )?;
                match metrics.as_ref().and_then(|metrics| metrics.font()) {
                    Some(font) => Some(packet.simple_page(
                        [0, 0],
                        crate::message::PageStyle::default().dimensions,
                        &crate::message::SpacingTable::new(font),
                    )),
                    None => Some(packet.simple_page(
                        [0, 0],
                        crate::message::PageStyle::default().dimensions,
                        &crate::message::FixedPitch,
                    )),
                }
            } else {
                None
            };
            names.push(page);
        }
        let base = source_region
            .as_ref()
            .filter(|_| matches!(region_number, Some(0 | 2)))
            .map(|points| {
                let seed = self.session_seed.as_ref();
                let location = seed.map_or(0, |seed| seed.state.config.warp_location_code());
                let targets = seed.map_or([0; 4], |seed| seed.state.config.map_icon_targets());
                let yaw = seed
                    .and_then(|seed| {
                        self.actors
                            .find_any_variant(u32::from(seed.state.config.current_character()))
                    })
                    .and_then(|id| self.actors.get(id))
                    .map(|actor| actor.placement.posture.yaw);
                let mut base = game_mode::MapCamp::new(location);
                base.attach_source(
                    points,
                    self.messages.windows.session_map,
                    yaw,
                    targets,
                    |id| seed.is_some_and(|seed| seed.state.flags.get(id)),
                );
                base
            });
        self.messages.windows.set_warp_base_seed(base);
        let icons = source_region
            .as_ref()
            .filter(|_| region_number == Some(1))
            .map_or(crate::message::warp::WarpIcons::EMPTY, |points| {
                let seed = self.session_seed.as_ref();
                crate::message::warp::WarpIcons::new(
                    points,
                    seed.map_or(0, |seed| seed.state.config.warp_location_code()),
                    seed.map_or([0; 4], |seed| seed.state.config.map_icon_targets()),
                )
            });
        self.messages.windows.set_warp_icons_seed(icons);
        self.messages
            .windows
            .set_warp_region(source_region, selected, names);
        self.messages.windows.set_warp_cursor_ids(cursor_ids);
        Ok(())
    }

    fn window_dispatch(
        &mut self,
        assets: &mut dyn EventAssets,
        origin: RequestOrigin,
        command: &DecodedCommand,
        mut script_values: Option<&mut crate::interpreter::ScriptValueAccess<'_>>,
    ) -> io::Result<()> {
        use crate::message::window::{PlainAttach, WindowParam, message as window_message};
        let defaults = talk::slot_speaker(self.slot_defaults);
        let mut dispatch = match crate::message::WindowDispatch::decode(
            command,
            (defaults.character, defaults.variant),
        ) {
            Ok(dispatch) => dispatch,
            Err(error) => {
                self.note_once(
                    "session.message.decode_refused",
                    format!("opcode 0x1b's operands could not be decoded: {error}"),
                    Some(0x1b),
                );
                self.messages.unresolved_commands =
                    self.messages.unresolved_commands.saturating_add(1);
                self.diagnosed();
                return Ok(());
            }
        };
        // Command 0x1B abstracts its operands before any message is sent, battle
        // windows (4) included.
        self.resolve_window_parameter(&mut dispatch.param, script_values.as_deref());
        let native_countdown = dispatch.window == 0x0f;
        if native_countdown
            || self.battle.active()
                && matches!(dispatch.window, 3 | 4 | 8 | 0xe | 0x10 | 0x15 | 0x1b)
        {
            if let WindowParam::VoltyDamage {
                amount,
                amount_from_event_value,
                ..
            } = &mut dispatch.param
                && *amount_from_event_value
            {
                let values = script_values.as_mut().ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::Unsupported,
                        "Volty damage parameter needs the calling script's event-value context",
                    )
                })?;
                *amount = values.get(i32::from(*amount))? as u16;
                *amount_from_event_value = false;
            }
            let mut countdown_value_write = false;
            for send in dispatch.sends() {
                let countdown_existed = self.battle.presentation.countdown.is_some();
                if send.with_param && !native_countdown {
                    self.battle_window_parameter(assets, dispatch.window as u16, &dispatch.param)?;
                }
                self.battle_window_message(dispatch.window as u16, send.message as u32)?;
                if native_countdown {
                    // Constructor clears R18; duplicate Start preserves it.
                    // Unsupported messages on a present facade also preserve it.
                    countdown_value_write |= match send.message {
                        1 => !countdown_existed && self.battle.presentation.countdown.is_some(),
                        5 | 13 => true,
                        _ => !countdown_existed,
                    };
                }
            }
            if countdown_value_write
                || !native_countdown
                    && dispatch
                        .sends()
                        .iter()
                        .any(|send| matches!(send.message, 5 | 6 | 13))
            {
                let value = self.messages.obi_window_result as u32;
                if let Some(values) = script_values {
                    values.set(18, value);
                } else {
                    self.pending_event_values.push((18, value));
                }
            }
            self.talk.stats.requests_applied = self.talk.stats.requests_applied.saturating_add(1);
            self.executed();
            return Ok(());
        }
        // Message 7 only reaches a class if its process exists. Keep the
        // manager's absent-window no-op, and qualify window 20's
        // already-member/absent-member abort before refusing its missing work.
        if self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict {
            let missing = match &dispatch.param {
                WindowParam::EventChrInOut { character, flags }
                    if self.messages.windows.get(20).is_some() =>
                {
                    let party = self.session_seed.as_ref().map(|seed| {
                        crate::message::camp_windows::party_list(&seed.state.config.party())
                    });
                    match party {
                        Some(party) => {
                            use crate::message::camp_windows::{ChrInOutArm, chr_in_out_arm};
                            match chr_in_out_arm(flags[2], flags[1], *character, &party) {
                                ChrInOutArm::Abort
                                | ChrInOutArm::Select
                                | ChrInOutArm::InChrDisp
                                | ChrInOutArm::OutChrDisp
                                | ChrInOutArm::PartyBreakup => None,
                            }
                        }
                        None => Some(("WG01", "live event-party window has no party state")),
                    }
                }
                _ => None,
            };
            if let Some((finding, form)) = missing {
                let mut fault = crate::accuracy::UnsupportedBehavior::new(finding, form, self.tick);
                fault.opcode = Some(command.opcode);
                fault.offset = Some(command.offset);
                return Err(fault.into_error());
            }
        }
        // Command 0x1B (windows 5/6, mode = control bits 4..6; window 9, the
        // whole halfword mode with character 0) attaches its message data
        // before any message is sent. A failed attach returns -1 and the
        // window gets no START, SET or OPEN.
        let attach = match &dispatch.param {
            WindowParam::Name {
                character,
                variant,
                attach_mode,
                ..
            } => Some((u32::from(*attach_mode), (*character, *variant))),
            WindowParam::MessageBox(box_param) => Some((
                box_param.message_data,
                (defaults.character, defaults.variant),
            )),
            _ => None,
        };
        if let Some((mode, character)) = attach
            && self
                .attach_message_data(assets, origin, mode, character)?
                .is_none()
        {
            if self.accuracy_fault.is_none() {
                self.executed();
            }
            return Ok(());
        }
        if let WindowParam::Plain {
            attach: Some(attach),
        } = &dispatch.param
            && matches!(attach, PlainAttach::WarpCharacterActData)
        {
            self.messages.windows.set_warp_name(None);

            let actor_id = self
                .actors
                .find(u32::from(defaults.character), u32::from(defaults.variant));
            let action_bytes = if assets.character_file_source_owned() {
                match actor_id {
                    Some(id) => self.resident_action_member(id, 1)?,
                    None => None,
                }
            } else {
                let action = actor_id
                    .and_then(|id| self.actors.get(id))
                    .and_then(|actor| actor.action);
                match action {
                    Some(action) => assets.character_action_message_bytes(
                        (defaults.character, defaults.variant),
                        action,
                    )?,
                    None => None,
                }
            };
            if let Some(bytes) = action_bytes {
                let identity = u32::from(defaults.character);
                if self
                    .bind_talk_source(0, identity, (defaults.character, defaults.variant), bytes)
                    .is_none()
                    && self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict
                {
                    let mut fault = crate::accuracy::UnsupportedBehavior::new(
                        "WG03",
                        "warp action RMF cannot replace an active dialogue runtime slot",
                        self.tick,
                    );
                    fault.opcode = Some(command.opcode);
                    fault.offset = Some(command.offset);
                    return Err(fault.into_error());
                }
            } else if assets.character_file_source_owned()
                && self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict
            {
                let mut fault = crate::accuracy::UnsupportedBehavior::new(
                    "WG03",
                    "warp caller has no resident actor action RMF",
                    self.tick,
                );
                fault.opcode = Some(command.opcode);
                fault.offset = Some(command.offset);
                return Err(fault.into_error());
            }
            self.install_warp_region(assets, Some(command))?;
        }
        if matches!(dispatch.param, WindowParam::Ignored) {
            self.note_once_dynamic(
                format!("session.window.no_parameter_arm:{}", dispatch.window),
                "session.window.no_parameter_arm",
                format!(
                    "opcode 0x1b message 7 has no arm for window {}; nothing sent",
                    dispatch.window
                ),
                Some(0x1b),
            );
        }
        let param = dispatch.param;
        if dispatch.window == 17
            && dispatch
                .sends()
                .iter()
                .any(|send| send.message == window_message::START)
        {
            let mut packets = std::collections::BTreeMap::new();
            for packet in 0u16..=84 {
                if let Some(asset) = self.resolve_message_asset(
                    assets,
                    crate::message::AttachMode::ScriptMessages,
                    origin,
                    (defaults.character, defaults.variant),
                    packet,
                )? {
                    packets.insert(packet, asset);
                }
            }
            self.messages.windows.set_training_packets(packets);
        }
        if dispatch.window == 18 {
            let location = self
                .session_seed
                .as_ref()
                .map_or(0, |seed| seed.state.config.warp_location_code());
            let blocked = self
                .session_seed
                .as_ref()
                .is_some_and(|seed| seed.state.flags.get(787));
            let fade = self.fade.get(0).is_some_and(|effect| effect.working() == 1);
            self.messages
                .windows
                .set_warp_session(location, blocked, fade);
        }
        for send in dispatch.sends() {
            let carried = if send.with_param { Some(&param) } else { None };
            if dispatch.window == 17 && matches!(send.message, 1 | 11) {
                if let Some(seed) = self.session_seed.as_ref() {
                    let flags = script_values.as_deref().map(|values| values.flags());
                    let (weapon, states) = training_window_session(seed, flags)?;
                    self.messages.windows.set_training_session(weapon, states);
                }
            }
            if dispatch.window == 1 && matches!(send.message, 6 | 11) {
                let current = script_values
                    .as_deref_mut()
                    .map(|values| values.get(19))
                    .transpose()?;
                let flags = script_values.as_deref().map(|values| values.flags());
                self.prepare_mission_window(current, flags);
            }
            self.window_send(dispatch.window, send.message, carried);
            if dispatch.window == 18 && send.message == window_message::OPEN {
                self.warp_preparation_owner = script_values.as_deref().and_then(|values| {
                    self.messages.windows.get(18).and_then(|window| {
                        values.preparation_caller(command.offset, window.opened_tick)
                    })
                });
                assets.hint_map_preparation(None, self.tick)?;
            }
            if dispatch.window == 24 && send.message == window_message::SET_PARAMETER {
                self.prepare_event_item_parameter()?;
            }
            if dispatch.window == 10 && send.message == window_message::SET_PARAMETER {
                self.apply_field_item_get_grant()?;
            }
        }
        if let WindowParam::Name {
            character,
            variant,
            attach_mode,
            words,
            ..
        } = param
            && self.messages.windows.get(dispatch.window).is_some()
        {
            let mode = crate::message::AttachMode::from_bits(attach_mode);
            let packet = self
                .resolve_message_asset(assets, mode, origin, (character, variant), words[1] as u16)?
                .map(|asset| crate::message::window::NamePacket {
                    packet: asset.packet,
                    local_tiles: asset.local_tiles,
                });
            self.apply_window_text(packet);
        }
        if let WindowParam::MessageBox(box_param) = &param {
            let box_param = *box_param;
            self.attach_message_box_text(assets, origin, &box_param)?;
        }

        if dispatch.sends().iter().any(|send| {
            (dispatch.window == 1 && send.message == 6)
                || matches!(
                    send.message,
                    window_message::PUBLISH_RESULT | window_message::WINDOW_STATUS | 1000 | 1001
                )
        }) {
            let value = u32::from_ne_bytes(self.messages.obi_window_result.to_ne_bytes());
            if let Some(values) = script_values {
                values.set(18, value);
            } else if self.pending_event_values.len() < crate::actors::ACTOR_SLOTS {
                self.pending_event_values.push((18, value));
            }
        }
        self.talk.stats.requests_applied = self.talk.stats.requests_applied.saturating_add(1);
        self.executed();
        Ok(())
    }

    /// The message-data attach for command 0x1B: the talk kind it attached, or
    /// `None` for its -1. Modes 4.. fail. Mode 0 needs the loaded fixed file in
    /// kind 1; modes 1/2/3 attach the act data, the script's RMF or the map
    /// messages to kinds 0/2/3, where null data returns the kind without
    /// attaching and new data fails on the kind the open talk window holds.
    fn attach_message_data(
        &mut self,
        assets: &mut dyn EventAssets,
        origin: RequestOrigin,
        mode: u32,
        character: (u16, u16),
    ) -> io::Result<Option<u8>> {
        use crate::message::AttachMode;
        let attach = match mode {
            0 => AttachMode::None,
            1 => AttachMode::CharacterActData,
            2 => AttachMode::ScriptMessages,
            3 => AttachMode::MapMessages,
            _ => return Ok(None),
        };
        let kind = attach.file_slot() as u8;
        if attach == AttachMode::None {
            return Ok(self.talk_resources.mode_zero_bytes().map(|_| kind));
        }
        let (bytes, identity) = match attach {
            AttachMode::CharacterActData => {
                // The character manager's act data.
                let actor = self
                    .actors
                    .find(u32::from(character.0), u32::from(character.1));
                let bytes = if assets.character_file_source_owned() {
                    match actor {
                        Some(id) => self.resident_action_member(id, 1)?,
                        None => None,
                    }
                } else {
                    let action = actor
                        .and_then(|id| self.actors.get(id))
                        .and_then(|actor| actor.action);
                    match action {
                        Some(action) => assets.character_action_message_bytes(character, action)?,
                        None => None,
                    }
                };
                (bytes, u32::from(character.0))
            }
            AttachMode::ScriptMessages => (
                assets.message_resource(
                    attach,
                    self.event_file.unwrap_or(-1),
                    origin.script,
                    None,
                )?,
                origin.script,
            ),
            _ => (
                assets.message_resource(attach, -1, 0, self.map.data_map())?,
                0,
            ),
        };
        let Some(bytes) = bytes else {
            return Ok(Some(kind));
        };
        self.sync_talk_window_owner();
        if self
            .bind_talk_source(kind, identity, character, bytes)
            .is_some()
        {
            return Ok(Some(kind));
        }
        if attach == AttachMode::CharacterActData
            && !assets.character_file_source_owned()
            && self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict
        {
            // As command 0x89: without the resident action owner the act-data
            // pointer the attach compares is not this code's identity.
            self.refuse_accuracy(
                "WG13",
                "character-action RMF pointer after packing selection unsupported".to_owned(),
            );
        }
        Ok(None)
    }

    fn attach_message_box_text(
        &mut self,
        assets: &mut dyn EventAssets,
        origin: RequestOrigin,
        param: &crate::message::window::MessageBoxParam,
    ) -> io::Result<()> {
        use crate::message::layout::{
            Dimensions, FixedPitch, GlyphMetrics, LaidPage, PageStyle, SpacingTable,
        };
        use crate::message::window::{self, BoxTextBlock};
        use crate::message::{AttachMode, MessagePacket};
        if let Some(reason) = self.talk.attach_font(assets) {
            self.note_once(
                "session.message.spacing_table_unavailable",
                reason,
                Some(0x1b),
            );
        }
        // Command 0x1B's attach gate admits modes 0..3 only, so the halfword
        // maps to its talk kind without masking.
        let mode = AttachMode::from_bits(param.message_data as u8);
        let packet = (param.field_08 & 0xFFFF) as u16;
        let defaults = talk::slot_speaker(self.slot_defaults);
        let character = (defaults.character, defaults.variant);
        let main_asset = self.resolve_message_asset(assets, mode, origin, character, packet)?;
        self.messages.windows.set_message_box_local_tiles(
            main_asset
                .as_ref()
                .and_then(|asset| asset.local_tiles.clone()),
        );
        let main_bytes = main_asset.map(|asset| asset.packet.to_vec());
        let option_bytes = self
            .resolve_message_asset(assets, mode, origin, character, packet.saturating_add(1))?
            .map(|asset| asset.packet.to_vec());
        let Some(main_bytes) = main_bytes else {
            self.note_once(
                "session.window.message_packet_unresolved",
                format!(
                    "message box attach message data mode {mode:?} packet {packet}: no data from provider; box has no text"
                ),
                Some(0x1b),
            );
            return Ok(());
        };

        let dimensions = window::box_text_dimensions(self.build);
        let style = PageStyle {
            speed: 0,
            colour: window::BOX_TEXT_COLOUR,
            shadow: 0,
            font_page: 1,
            dimensions: Dimensions {
                width: dimensions[0],
                height: dimensions[1],
            },
        };
        let font = self.talk.font().cloned();
        let table = font.as_ref().map(SpacingTable::new);
        let metrics: &dyn GlyphMetrics = match table.as_ref() {
            Some(table) => table,
            None => &FixedPitch,
        };
        let main_packet = MessagePacket::parse(
            usize::from(packet),
            &main_bytes,
            style,
            crate::world::talk::MAX_PACKET_TOKENS,
        )?;
        let text_origin = window::box_text_origin(self.build);
        let mut main_page = main_packet.simple_page_with_style(text_origin, style, metrics);
        // The message box's stage 1 makes the question's message under id 0x16
        // at speed 0, so the text takes a slot and every glyph looks up its
        // cell at once. With no slot the stage answers 1.
        let text_due = self.messages.windows.message_box_text_due();
        if text_due.is_some() {
            use crate::message::text_pool::MESSAGE_BOX_TEXT_ID;
            let pool = &mut self.talk.runtime.text_pool;
            if pool.text_out(MESSAGE_BOX_TEXT_ID) < 0 {
                self.messages.windows.refuse_message_box_text();
                return Ok(());
            }
            let dropped = pool.page_glyph_cells(MESSAGE_BOX_TEXT_ID, &main_page);
            if !dropped.is_empty() {
                main_page = main_packet.simple_page_dropping(text_origin, style, metrics, &dropped);
            }
        }
        let measure_lines = |page: &mut LaidPage| {
            if self.build == GameBuild::Japan {
                page.extent[1]
                    .checked_div(window::box_first_sprite_height(page))
                    .unwrap_or(0)
                    .max(0) as u32
            } else {
                window::repitch_lines(page)
            }
        };
        let main_lines = measure_lines(&mut main_page);
        let mut option_page = LaidPage::default();
        let mut option_lines = 0u32;
        if let Some(bytes) = option_bytes.as_ref() {
            let parsed = MessagePacket::parse(
                usize::from(packet.saturating_add(1)),
                bytes,
                style,
                crate::world::talk::MAX_PACKET_TOKENS,
            )?;
            option_page = parsed.simple_page_with_style(text_origin, style, metrics);
            // Only the choice box (type 2) makes the options' message, the
            // next packet under the same id; no slot answers 1 as the question
            // does.
            if text_due == Some(true) {
                use crate::message::text_pool::MESSAGE_BOX_TEXT_ID;
                let pool = &mut self.talk.runtime.text_pool;
                if pool.text_out(MESSAGE_BOX_TEXT_ID) < 0 {
                    self.messages.windows.refuse_message_box_text();
                    return Ok(());
                }
                let dropped = pool.page_glyph_cells(MESSAGE_BOX_TEXT_ID, &option_page);
                if !dropped.is_empty() {
                    option_page =
                        parsed.simple_page_dropping(text_origin, style, metrics, &dropped);
                }
            }
            option_lines = measure_lines(&mut option_page);
        }
        let main_block = BoxTextBlock {
            width: main_page.extent[0],
            lines: main_lines,
            first_line_height: window::box_first_sprite_height(&main_page),
        };
        let mut option_block = BoxTextBlock {
            width: option_page.extent[0],
            lines: option_lines,
            first_line_height: window::box_first_sprite_height(&option_page),
        };

        let plain = self
            .messages
            .windows
            .get(crate::message::window::MESSAGE_BOX_ID)
            .and_then(|process| match &process.state {
                crate::message::window::WindowProcessState::MessageBox(window) => {
                    Some(window.kind == crate::message::window::box_kind::PLAIN)
                }
                _ => None,
            })
            .unwrap_or(false);
        if plain || option_lines == 0 {
            option_block = BoxTextBlock::default();
            option_page = LaidPage::default();
        }
        let text_metrics = window::BoxTextMetrics::for_build(
            self.build,
            main_block,
            option_block,
            [main_page.extent[1], option_page.extent[1]],
        );
        let layout = window::message_box_layout_with_metrics(
            main_block,
            option_block,
            param.field_15,
            param.field_14 != 0,
            window::BOX_EMBLEM_SIZE,
            if option_block.lines == 0 {
                [0, 0]
            } else {
                window::BOX_DECORATION_SIZE
            },
            param.cursor,
            text_metrics,
        );
        window::translate_page(&mut main_page, layout.text_origin);
        window::translate_page(&mut option_page, layout.option_origin);
        if !self.messages.windows.attach_message_box_text(
            main_page,
            option_page,
            main_block,
            option_block,
            text_metrics,
        ) {
            self.note_once(
                "session.window.message_packet_unresolved",
                "opcode 0x1b id 9: no live message box window for its packets".to_owned(),
                Some(0x1b),
            );
        }
        Ok(())
    }

    pub(crate) fn sync_save_load_audio(&mut self) {
        if !self.field_active {
            return;
        }
        let mut requests = Vec::new();
        if let Some(bank) = self.audio.save_load_resume
            && !self.save_load_bank_fading(bank)
        {
            self.audio.save_load_resume = None;
            requests.push(audio::AudioRequestKind::BgmPlay { bank });
        }
        requests.extend(
            self.messages
                .windows
                .take_save_load_bgm_requests(self.audio.bgm_playing_bank),
        );
        for request in requests {
            // Leaving the page before its pause fade ends would lose the
            // music: the replay waits for the fade to stop the bank.
            if let audio::AudioRequestKind::BgmPlay { bank } = request
                && self.save_load_bank_fading(bank)
            {
                self.audio.save_load_resume = Some(bank);
                continue;
            }
            self.audio.apply(&request);
            self.push_audio_request(request);
            self.audio.last_request_tick = Some(self.tick);
        }
    }

    /// Whether `bank` is still the active bank while paused: its pause fade
    /// has not stopped it yet.
    fn save_load_bank_fading(&self, bank: i32) -> bool {
        self.audio.native_bgm.as_ref().is_some_and(|controller| {
            controller.playing() == bank && controller.bank(bank).is_some_and(|bank| bank.paused)
        })
    }

    fn window_send(
        &mut self,
        window: u32,
        message: i32,
        param: Option<&crate::message::WindowParam>,
    ) -> bool {
        let tick = self.tick;

        self.messages.windows.result = self.messages.obi_window_result;
        let handled = self.messages.windows.send(tick, window, message, param);
        self.sync_save_load_audio();
        self.messages.obi_window_result = self.messages.windows.result;
        self.window_list_changed();
        handled
    }

    /// Keep `MessageState::open_windows` in step with the manager, obi
    /// included.
    fn window_list_changed(&mut self) {
        // The warp window's end, run by the window's destructor, sets the pause
        // permission bit unconditionally; the copy its init saved is not
        // written back.
        if self.messages.windows.take_warp_manager_ended() {
            self.application.flags_176 |= 0x20;
        }
        let mut live = self.messages.windows.open_ids();
        live.extend(
            self.battle
                .presentation
                .windows
                .keys()
                .map(|id| u32::from(*id)),
        );
        if self.battle.presentation.results.is_some() {
            live.push(3);
        }
        if self.battle.presentation.analysis.is_some() {
            live.push(4);
        }
        if self.battle.presentation.countdown.is_some() {
            live.push(0x0f);
        }
        if self.battle.presentation.tactics.is_some() {
            live.push(0x15);
        }
        if self.messages.obi.running {
            live.push(crate::message::OBI_WINDOW);
        }
        // Preserve the shared process-list order across the separate
        // Obi and ordinary-window owners. New processes append at creation.
        self.messages.open_windows.retain(|id| live.contains(id));
        for id in live {
            if !self.messages.open_windows.contains(&id) {
                self.messages.open_windows.push(id);
            }
        }
    }

    pub fn push_window_input(&mut self, input: crate::message::WindowInput) {
        self.messages.windows.push_input(input);
    }

    /// Modal ownership remains with an opening/closing window, even before
    /// it accepts a press; a held confirm must not leak into field control.
    /// Resident field HUD windows do not take ownership.
    #[must_use]
    pub fn input_context(&self) -> crate::pad::InputContext {
        use crate::pad::InputContext;
        #[cfg(feature = "step2-debug")]
        if self.debug_menu.is_open() {
            return InputContext::Menus;
        }
        // The debug menu's Add Item holds the player as an item event does,
        // from its first send to its window's STOP.
        #[cfg(feature = "step2-debug")]
        if self.debug_runtime.item_event.is_some() {
            return InputContext::DialogueEvents;
        }
        if self.game_mode.menu.active && self.game_mode.menu.map.is_some()
            || self.messages.windows.get(18).is_some_and(|process| {
                matches!(&process.state, crate::message::WindowProcessState::CampStyle(window)
                    if window.frame == crate::message::window_camp::camp_state::ON)
            })
        {
            return InputContext::FreeCursor;
        }
        if self.field_has_modal_window() {
            InputContext::Menus
        } else if self.talk.runtime.window_open()
            || self.talk_action_running
            || !self.field_active
            || self.map.time_transition.is_some()
            || self.persons.rebuild_stage != 0
            || self
                .session_seed
                .as_ref()
                .is_some_and(|s| s.state.flags.get(0) || s.state.flags.get(99))
        {
            InputContext::DialogueEvents
        } else {
            InputContext::Overworld
        }
    }

    /// Whether a live window, camp cursor or choice balloon owns button input.
    #[must_use]
    pub fn window_accepting_input(&self) -> bool {
        self.game_mode.menu.active
            || self.messages.windows.accepting_input()
            || self.battle.presentation.results.as_ref().is_some_and(
                crate::combat::results_presentation::ResultsWindowManager::accepting_input,
            )
            || self.talk.runtime.balloon_accepting_input()
    }

    fn calc_cam_side(&mut self) {
        let camera_position = self.camera.position.as_array();

        let target = self.camera.target.as_array();
        let look = [
            target[0] - camera_position[0],
            target[1] - camera_position[1],
            target[2] - camera_position[2],
        ];
        let speakers: Vec<crate::message::SpeakerEntry> = self.talk.speakers.clone();
        self.talk.participants = speakers
            .iter()
            .filter_map(|entry| self.find_character(entry.character.into(), entry.variant.into()))
            .filter(|&id| self.actors.get(id).is_some_and(|actor| actor.data_attached))
            .collect();
        let worlds: Vec<Option<[f32; 3]>> = speakers
            .iter()
            .map(|entry| {
                self.actors
                    .find(u32::from(entry.character), u32::from(entry.variant))
                    .or_else(|| self.actors.find_any_variant(u32::from(entry.character)))
                    .and_then(|id| self.actors.get(id))
                    .map(|actor| actor.placement.position.as_array())
            })
            .collect();
        let table = crate::message::bustup::camera_side_table(camera_position, look, &worlds);
        self.talk.runtime.set_camera_side(table);
        // The camera side reads the eye once from the camera world matrix as
        // it stands (the previous picture's), but takes the look from the
        // camera the script has just set. That camera exists here only after
        // this Run's camera phase, which recomputes the table from the eye and
        // positions kept now (a packet that opens on a cut can flip sides).
        // Until then, this table stands.
        self.talk.pending_camera_side = Some(crate::world::talk::PendingCameraSide {
            eye: camera_position,
            speakers: worlds,
        });

        let settled: Vec<bool> = speakers
            .iter()
            .map(|entry| {
                self.messages
                    .bustup
                    .search(*entry)
                    .is_some_and(|(_, bustup)| bustup.settled())
            })
            .collect();
        self.talk
            .runtime
            .seed_release_counts(&|index| settled.get(index).copied().unwrap_or(false));
    }

    fn bustup_slot(&mut self, parameter: u8, index: usize, opcode: u8) -> u8 {
        if parameter != crate::message::bustup::SLOT_FROM_TABLE {
            return parameter;
        }
        match self.talk.runtime.camera_side(index) {
            Some(side) => crate::message::bustup::slot_from_camera_side(side),
            None => {
                self.note_once(
                    "session.bustup.camera_side_missing",
                    "bust-up 0xFF parameter: speaker has no camera-side row; slot 0 used"
                        .to_owned(),
                    Some(opcode),
                );
                0
            }
        }
    }

    fn attach_bustup_clone(
        &mut self,
        character: crate::message::SpeakerEntry,
        slot: u8,
        variant: u8,
        mut random: Option<&mut crate::rng::EngineRandom>,
    ) -> Option<crate::message::bustup::CloneAttachment> {
        if self.messages.bustup.suspended || self.messages.bustup.search(character).is_some() {
            return None;
        }
        let source = self
            .actors
            .find(u32::from(character.character), u32::from(character.variant))?;
        let offsets = self
            .actors
            .get(source)
            .and_then(|actor| actor.bustup_offsets);
        let tick = self.tick;
        let before: Vec<_> = self.actors.iter().map(|a| a.id).collect();
        let outcome = match self.actors.create_clone(
            source,
            crate::actors::CLONE_WITH_CHILDREN,
            crate::message::bustup::CLONE_ID,
            tick,
        ) {
            Ok(outcome) => outcome,
            Err(error) => {
                if let Some(gap) = error
                    .get_ref()
                    .and_then(|e| e.downcast_ref::<crate::accuracy::UnsupportedBehavior>())
                {
                    self.refuse_accuracy(&gap.finding, gap.form.clone());
                }
                self.note_once("session.bustup.clone_error", error.to_string(), Some(0x8b));
                return None;
            }
        };
        let crate::actors::CloneOutcome::Created(clone) = outcome else {
            self.note_once(
                "session.bustup.clone_refused",
                format!(
                    "bust-up clone of character {} refused: {outcome:?}",
                    character.character
                ),
                Some(0x8b),
            );
            return None;
        };
        let mut created: Vec<_> = self
            .actors
            .iter()
            .filter(|a| !before.contains(&a.id))
            .map(|a| a.id)
            .collect();
        created.sort_by_key(|id| {
            self.actors
                .creation_order()
                .iter()
                .position(|slot| *slot == id.index)
        });
        for id in created {
            if let Err(error) = self.object_registration.register_actor(id) {
                self.refuse_accuracy("native-object-registration", error.to_string());
                return None;
            }
            self.clone_tree_created(id, random.as_deref_mut());
        }

        if let Some(actor) = self.actors.get_mut(clone) {
            actor.placement = crate::placement::Placement::default();
            actor.rotate = crate::movement::CharacterRotate::new(
                crate::placement::Placement::default().posture,
            );
            actor.display_world = None;
        }
        self.initialize_bustup_clone(clone, slot, variant);
        // The bust-up init reads the new clone's no-render flag as clone
        // creation leaves it.
        let no_render = self
            .actors
            .get(clone)
            .is_none_or(|actor| !actor.data_attached || actor.render.no_render);
        Some(crate::message::bustup::CloneAttachment {
            actor: clone,
            offsets,
            no_render,
        })
    }

    fn initialize_bustup_clone(&mut self, clone: ActorId, slot: u8, variant: u8) {
        if let Some(actor) = self.actors.get_mut(clone) {
            actor.render.differential_motion = false;
            actor.render.hierarchy_transform = true;
            actor.floor.attribute = u32::MAX;
            actor.floor.landscape_follow = false;
        }
        self.configure_bustup_clone_tree(clone, slot, variant);
    }

    fn configure_bustup_clone_tree(&mut self, root: ActorId, slot: u8, variant: u8) {
        let scissor = crate::message::bustup::clone_scissor(variant);
        for id in self.auto_rate_targets(root, true, false) {
            if let Some(actor) = self.actors.get_mut(id) {
                actor.fog = false;
                actor.specified_camera = Some(slot & 1);
                actor.scissor = scissor;
            }
        }
    }

    fn drain_bustup_clones(&mut self) {
        for clone in self.messages.bustup.take_retired() {
            if let Err(error) = self.delete_actor_with_scripts(&mut NoAssets, None, clone, 1) {
                self.refuse_accuracy("P24", format!("bustup equipment release failed: {error}"));
            }
        }

        let portraits: Vec<_> = self
            .messages
            .bustup
            .slots()
            .iter()
            .flatten()
            .copied()
            .collect();
        for bustup in portraits {
            if let Some(root) = bustup.clone {
                self.configure_bustup_clone_tree(root, bustup.slot(), bustup.variant);
                self.actors.set_no_render_with_children(
                    root,
                    !bustup.visible()
                        || bustup.flags & crate::message::bustup::FLAG_ERASE_MASK != 0,
                );
            }
        }
    }

    fn run_bustup(&mut self, sync: f32) {
        let (width, height) = crate::message::bustup::DISPLAY_BUFFER;
        // The bust-up camera reads bit 1 of the live configuration byte, not
        // the launch policy, so a 16:9 <-> 4:3 switch reaches the bust-up
        // camera on the next Run.
        let widescreen = self.camera_system.display_option.widescreen();
        self.messages
            .bustup
            .configure_camera(width, height, widescreen);
        self.messages.bustup.run(sync);

        let fades: Vec<(crate::actors::ActorId, f32)> = self
            .messages
            .bustup
            .slots()
            .iter()
            .flatten()
            .filter_map(|bustup| {
                let clone = bustup.clone?;
                let alpha = if bustup.fading() && bustup.erase_fade > 0.0 {
                    (1.0 - bustup.fade_clock / bustup.erase_fade).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                Some((clone, alpha))
            })
            .collect();
        for (clone, alpha) in fades {
            for id in self.auto_rate_targets(clone, true, false) {
                if let Some(actor) = self.actors.get_mut(id) {
                    actor.auto_rate.play_transparency(0, 2, 0.0, None, alpha);
                    actor.camera_fade.value = alpha;
                }
            }
        }
        self.drain_bustup_clones();
        for refusal in self.messages.bustup.refusals().to_vec() {
            self.note_once(refusal.code(), refusal.detail().to_owned(), Some(0x8b));
        }
        self.talk.snapshot.bustup = self.messages.bustup.publish();
    }

    /// Each bust-up clone a visible call reached hides its "SHADOW" node with
    /// visibility 0.0 and its children.
    fn apply_bustup_shadow_hides(&mut self, assets: &mut dyn EventAssets) -> io::Result<()> {
        for clone in self.messages.bustup.take_shadow_hides() {
            self.character_set_visibility(assets, clone, 0.0, Some(b"SHADOW".as_slice()), false)?;
        }
        Ok(())
    }

    /// The hero's bust-up slot when its mirror bit 0 is set, else 0, read
    /// while the text is put.
    fn arm_balloon_mirror(&mut self) {
        let mirror = self
            .messages
            .bustup
            .balloon_mirror(crate::message::SpeakerEntry {
                character: crate::message::bustup::PLAYER_CHARACTER,
                variant: 0,
            })
            .unwrap_or(0);
        self.talk.runtime.set_balloon_mirror(mirror);
    }

    fn arm_balloon(&mut self) {
        let accepting = self.talk.runtime.balloon_accepting_input();
        let input = if accepting {
            self.run_input.take()
        } else {
            None
        };
        // The select waits read the repeat word and the new-press latch
        // themselves, so a direction and a button of one Run both act.
        let (pressed, repeated) = if accepting {
            self.messages.windows.run_pad_words()
        } else {
            (0, 0)
        };
        self.talk.runtime.set_balloon_pad(pressed, repeated);
        self.talk
            .runtime
            .set_balloon_input(input, self.policy.window_auto_confirm);
        self.talk
            .runtime
            .set_balloon_auto_row(self.policy.balloon_auto_row);
    }

    /// The SE plays a live choice made, through the same audio lane the
    /// window family uses.
    fn drain_balloon_sounds(&mut self) {
        let mut se = Vec::new();
        self.talk.runtime.balloon.take_se(&mut se);
        for request in se {
            self.push_audio_request(audio::AudioRequestKind::SePlay {
                bank: request.bank,
                id: u32::from(request.id),
                packed: 0,
                positional: false,
                in_world: false,
                spatial: None,
                params: audio::SeParams {
                    p5: 0,
                    p6: crate::message::window::WINDOW_SE_P6,
                    p7: crate::message::window::WINDOW_SE_P7,
                    p8: 0,
                },
            });
        }
    }

    /// The gramophone window's decision, subtype 4 only: the item search
    /// (holder, item, 0) finds an entry whose count byte +2 is 1, and the
    /// item's parameter halfword +0x18 equals event value 26. No item kind is
    /// tested here.
    fn gramophone_take_out_stops(
        table: &lycoris_formats::item_parameters::ItemParameters<'_>,
        holder: &crate::inventory::PersonalInventory,
        item: u16,
        playing: u32,
    ) -> io::Result<bool> {
        let Some((_, entry)) = holder.search(u32::from(item), 0) else {
            return Ok(false);
        };
        if entry.quantity() != 1 {
            return Ok(false);
        }
        Ok(u32::from(table.record(u32::from(item))?.record_music()) == playing)
    }

    /// The item move of the bookshelf, library and gramophone windows'
    /// decisions (subtypes 4/5). Item 0 or an absent holder does nothing. The
    /// holder loses the item (deleted at the row's possession index when the
    /// parameter byte +0x16 bit 4 is set, else set to -1), then the receiver
    /// gets (item, 1). Neither result is checked: a full receiver loses the
    /// item.
    fn transfer_window_item(
        seed: &mut crate::game_state::ReadySessionSeed,
        from: u16,
        to: u16,
        item: u16,
        source_slot: u32,
    ) -> io::Result<()> {
        if item == 0 {
            return Ok(());
        }
        let bytes = seed.resources.item_parameters.clone();
        let table =
            lycoris_formats::item_parameters::ItemParameters::parse(&bytes, bytes.len() / 28)?;
        let Some(holder) = seed.state.people.get_mut(u32::from(from)) else {
            return Ok(());
        };
        let individual = table.record(u32::from(item))?.bytes()[0x16] & 0x10 != 0;
        if individual {
            holder.inventory.delete_possession_item(source_slot);
        } else {
            holder
                .inventory
                .set_possession_item(&table, u32::from(item), -1)?;
        }
        if let Some(receiver) = seed.state.people.get_mut(u32::from(to)) {
            receiver
                .inventory
                .set_possession_item(&table, u32::from(item), 1)?;
        }
        Ok(())
    }

    /// One Run of every live window process, and the SE plays it made.
    fn run_windows(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        sync: f32,
        random: &mut crate::rng::EngineRandom,
    ) -> io::Result<()> {
        if let Some(interpreter) = interpreter.as_deref_mut() {
            interpreter.random = random.clone();
        }
        let equipment = self.finish_shop_equipment_load(assets, interpreter.as_deref_mut());
        if let Some(interpreter) = interpreter.as_deref_mut() {
            *random = interpreter.random.clone();
        }
        equipment?;
        self.sync_save_load_audio();
        let tick = self.tick;
        // Event Skip confirms every window that offers no choice.
        let skip_confirms = self.event_skip && !self.event_skip_window_choice();
        let auto = if skip_confirms {
            Some(0)
        } else {
            self.policy.window_auto_confirm
        };
        let mut input = self.run_input.take();
        if skip_confirms && input.is_none() {
            input = Some(crate::message::WindowInput::Confirm);
        }
        // The world display (internal region 1) owns its free cursor: analog
        // integration, hover snap, L1/R1 and Cross/Circle. A free cursor
        // whose floats no write has placed (the default point
        // excluded, so memory the constructors leave unwritten) stays outside
        // it. Town/castle displays run their own MapCamp base (cursor, snap,
        // L1 shortcut, castle floors) inside the window; without that base
        // they can only publish Circle's cancel.
        let mut unmodelled_town_view = false;
        let unowned_warp_selection =
            self.messages
                .windows
                .get(18)
                .is_some_and(|process| match &process.state {
                    crate::message::window::WindowProcessState::CampStyle(window) => {
                        let live = window.accepting_input()
                            && !window.warp_blocked
                            && !window.warp_fade_working;
                        unmodelled_town_view = live
                            && window.warp_base.is_none()
                            && matches!(window.warp_region, Some(0 | 2))
                            && (self.warp_axis != [0; 2]
                                || input.is_some_and(|button| {
                                    button != crate::message::WindowInput::Cancel
                                }));
                        live && window.warp_region == Some(1)
                            && self.warp_axis != [0; 2]
                            && window.warp_cursor_position().is_none()
                            && window.warp_move_remaining() == 0.0
                    }
                    _ => false,
                });
        if unowned_warp_selection {
            if self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict {
                return Err(crate::accuracy::UnsupportedBehavior::new(
                    "WG03",
                    "warp free cursor has no native position (default point excluded)",
                    tick,
                )
                .into_error());
            }
            self.note_once(
                "session.warp.free_cursor_unavailable",
                "warp free cursor has no native position (default point excluded)".into(),
                Some(0x1b),
            );
            input = None;
            // The windows read the Run's pad words themselves, so the guard
            // has to silence those too.
            self.messages.windows.set_save_load_pad(0, 0);
        }
        if unmodelled_town_view {
            self.note_once(
                "session.warp.town_view_presentation",
                "town/castle warp cursor, snap and floor not modelled; only Circle publishes"
                    .into(),
                Some(0x1b),
            );
        }

        self.messages.windows.set_warp_input(self.warp_axis, true);
        if self.messages.windows.needs_camp_paf_metadata() {
            if let Some(archive) = assets.script_paf(8)? {
                self.messages.windows.install_camp_paf_archive(&archive)?;
            }
        }

        // Window 20's select arm builds the same party parameter window for
        // the member under the list cursor and for the joiner, whose update
        // reads any personal record the window names.
        let event_joiner = self
            .messages
            .windows
            .get(20)
            .and_then(|process| match &process.state {
                crate::message::window::WindowProcessState::CampStyle(window) => {
                    Some(window.character)
                }
                _ => None,
            })
            .filter(|character| *character != 0);
        let selector_live = self.messages.windows.get(13).is_some() || event_joiner.is_some();
        let mut missing_experience_table = false;
        let mut missing_name_sort = false;
        let party_protected = self.session_seed.as_ref().map_or([false; 4], |seed| {
            let words = seed.state.config.party_words();
            std::array::from_fn(|slot| ((words[slot] >> 16) & 2) != 0)
        });
        let mut members = Vec::new();
        let (party, money, recruited, roster, current_character) = match &self.session_seed {
            Some(seed) => {
                let character = seed.state.config.current_character();

                let recruited = party_select_roster(&seed.state.flags, &seed.state.people);
                let configured_party = seed.state.config.party();
                let mut roster = Vec::new();
                if selector_live {
                    let item_bytes = &seed.resources.item_parameters;
                    let item_records = item_bytes.len() / 28;
                    let items = lycoris_formats::item_parameters::ItemParameters::parse(
                        item_bytes,
                        item_records,
                    )?;
                    roster.reserve(recruited.len());
                    // The party parameter window fills from whatever personal
                    // record it names, and the party list names the hovered
                    // slot's member. A member the party list leaves off the
                    // friends list (no personal bit 4, e.g. the hero) still
                    // shows its stats, so it gets a row outside the list.
                    let mut unlisted: Vec<u16> = Vec::new();
                    for member in configured_party[..crate::message::camp_windows::PARTY_SLOTS]
                        .iter()
                        .copied()
                        .chain(event_joiner)
                    {
                        if member != 0
                            && !recruited.contains(&member)
                            && !unlisted.contains(&member)
                        {
                            unlisted.push(member);
                        }
                    }
                    let unlisted = unlisted.into_iter();
                    let rows = recruited
                        .iter()
                        .map(|character| (*character, true))
                        .chain(unlisted.map(|character| (character, false)));
                    for (recruited_character, listed) in rows {
                        let Some(person) = seed.state.people.get(u32::from(recruited_character))
                        else {
                            continue;
                        };
                        let bytes = person.prefix();
                        let level = bytes[0x25];
                        let group_word = u32::from_le_bytes([
                            bytes[0x10],
                            bytes[0x11],
                            bytes[0x12],
                            bytes[0x13],
                        ]);
                        let group = u8::try_from((group_word >> 9) & 3).unwrap_or(0);
                        let experience_threshold = if level == 99 {
                            Some(0)
                        } else {
                            assets.party_experience_threshold(group, level)?
                        };
                        // The name order only keys the friends list's By Name
                        // sort.
                        let name_sort = if listed {
                            assets.party_name_sort(recruited_character)?
                        } else {
                            None
                        };
                        let skill = u32::from(bytes[0x58]);
                        let skill_known = (1..=39).contains(&skill)
                            && (0..3)
                                .any(|flag| seed.state.flags.get(1800 + 3 * (skill - 1) + flag));
                        missing_experience_table |= level != 99 && experience_threshold.is_none();
                        missing_name_sort |= listed && name_sort.is_none();
                        let entry = party_roster_entry(
                            recruited_character,
                            person,
                            &items,
                            experience_threshold,
                            name_sort,
                            configured_party.contains(&recruited_character),
                            skill_known,
                        )?;
                        if listed {
                            roster.push(entry);
                        } else {
                            members.push(entry);
                        }
                    }
                }
                (
                    configured_party,
                    seed.state
                        .people
                        .get(u32::from(character))
                        .map_or(0, |person| i64::from(person.money())),
                    recruited,
                    roster,
                    character,
                )
            }
            None => ([0; 5], 0, Vec::new(), Vec::new(), 0),
        };
        let mut param_facts = None;
        let mut carried_count = None;
        let (item_select_rows, item_select_money) = if let (
            Some((subtype, variant, characters)),
            Some(seed),
        ) = (
            self.messages.windows.item_select_request(),
            self.session_seed.as_ref(),
        ) {
            let bytes = &seed.resources.item_parameters;
            let table =
                lycoris_formats::item_parameters::ItemParameters::parse(bytes, bytes.len() / 28)?;
            // Every manager lists parameter A. Selling (9) changes A's money;
            // buying (8) changes B's money. No subtype parity swaps these parameters.
            let source = self.resolve_inventory_character(u32::from(characters[0]))?;
            let recipient = self.resolve_inventory_character(u32::from(characters[1]))?;
            let customer = if subtype == 9 { source } else { recipient };
            let item_money = seed
                .state
                .people
                .get(customer)
                .map_or(0, |p| i64::from(p.money()));
            let mut rows = seed
                .state
                .people
                .get(source)
                .map(|person| {
                    crate::message::item_select_data::build_rows(
                        &table,
                        crate::message::item_select_data::ItemSelectData {
                            source: person,
                            recipient: seed.state.people.get(recipient),
                            owned_by: seed
                                .state
                                .people
                                .get(u32::from(seed.state.config.current_character())),
                            subtype,
                            variant,
                            discount_percent: self.shop_discount_percent(),
                        },
                    )
                })
                .transpose()?
                .unwrap_or_default();
            if matches!(subtype, 8 | 9) {
                // The shop window's stat preview is for the customer: the
                // recipient when buying, the source when selling.
                param_facts = seed
                    .state
                    .people
                    .get(customer)
                    .map(|person| shop_param_facts(person, &table, &rows))
                    .transpose()?;
                carried_count = seed
                    .state
                    .people
                    .get(u32::from(seed.state.config.current_character()))
                    .map(|person| crate::message::item_select_data::carried_count(&table, person))
                    .transpose()?;
                crate::message::item_select_data::set_collection_markers(
                    &mut rows,
                    &table,
                    seed.state.people.get(260),
                    |flag| seed.state.flags.get(flag),
                )?;
            }
            (rows, item_money)
        } else {
            (Vec::new(), money)
        };

        let dictionary_rows = if self.messages.windows.get(22).is_some()
            || (self.game_mode.menu.active
                && self.game_mode.menu.page == crate::world::game_mode::CampPage::Dictionary)
        {
            let mut rows = Vec::new();
            if let Some(seed) = self.session_seed.as_ref() {
                for character in 0u16..305 {
                    let Some(person) = seed.state.people.get(u32::from(character)) else {
                        continue;
                    };
                    let bytes = person.prefix();
                    if bytes[0x55] == 0 {
                        continue;
                    }
                    let name_sort = assets.party_name_sort(character)?;
                    missing_name_sort |= name_sort.is_none();
                    rows.push(crate::message::friend_dictionary_window::DictionaryRow {
                        character,
                        state: {
                            let state = (bytes[0x11] >> 3) & 3;
                            #[cfg(feature = "step2-debug")]
                            let state = self.debug_friend_dictionary_state(state);
                            state
                        },
                        name_sort: name_sort.unwrap_or(u16::MAX),
                        race_sort: (u32::from(bytes[0x55]) << 16) | u32::from(bytes[0x57]),
                    });
                }
            }
            rows
        } else {
            Vec::new()
        };
        let (training_weapon, training_states) = if self.messages.windows.get(17).is_some() {
            match self.session_seed.as_ref() {
                Some(seed) => training_window_session(seed, None)?,
                None => (0, [0; crate::message::training_window::LESSONS]),
            }
        } else {
            (0, [0; crate::message::training_window::LESSONS])
        };
        let displayed_map = self.map.displayed.unwrap_or(0);
        if selector_live {
            self.messages
                .windows
                .set_party_roster_entries(&roster, &members, current_character);
        } else {
            self.messages
                .windows
                .set_party_roster(&recruited, current_character);
        }
        if missing_experience_table {
            self.note_once(
                "session.window.party_experience_table_unavailable",
                "window 13's camp exp table support table is unavailable; experience-left is blank"
                    .into(),
                Some(0x89),
            );
        }
        if missing_name_sort {
            self.note_once(
                "session.window.party_name_sort_unavailable",
                "window 13 frend list name-order table unavailable; By Name has no key".into(),
                Some(0x89),
            );
        }
        self.messages
            .windows
            .set_training_session(training_weapon, training_states);
        self.messages.windows.set_party_protection(party_protected);
        self.messages
            .windows
            .set_item_select_rows(&item_select_rows, item_select_money);
        self.messages.windows.set_shop_param_facts(param_facts);
        self.messages.windows.set_shop_carried_count(carried_count);
        self.messages
            .windows
            .set_friend_dictionary_rows(&dictionary_rows);
        let personal_names = self.live_personal_names();
        self.messages.windows.set_personal_names(personal_names);
        let face_selectors: Vec<u8> = self.session_seed.as_ref().map_or_else(Vec::new, |seed| {
            let people = &seed.state.people;
            (0..people.len() as u32)
                .map(|character| {
                    people
                        .get(character)
                        .map_or(0, |person| person.armor_model())
                })
                .collect()
        });
        self.messages.windows.set_face_selectors(&face_selectors);
        self.messages
            .windows
            .set_session(&party, money, displayed_map);
        self.messages
            .windows
            .set_display_mode(self.camera_system.display_option.widescreen());
        self.run_warp_win_init(assets, interpreter.as_deref_mut())?;
        let warp_location = self
            .session_seed
            .as_ref()
            .map_or(0, |seed| seed.state.config.warp_location_code());
        let warp_blocked = self
            .session_seed
            .as_ref()
            .is_some_and(|seed| seed.state.flags.get(787));
        let warp_fade = self.fade.get(0).is_some_and(|effect| effect.working() == 1);
        self.messages
            .windows
            .set_warp_session(warp_location, warp_blocked, warp_fade);
        if let Some(seed) = self.session_seed.as_ref() {
            self.messages
                .windows
                .set_warp_covers(crate::message::warp::world_map_covers(|flag| {
                    seed.state.flags.get(flag)
                }));
            self.messages
                .windows
                .refresh_warp_name_points(|flag| seed.state.flags.get(flag));
        }
        let lottery_lucky = self.lottery_lucky_effect();
        let clock_invalidated = self.talk_action_running
            || interpreter.as_ref().map_or_else(
                || {
                    self.session_seed
                        .as_ref()
                        .map_or(self.event_flag_zero, |seed| {
                            seed.state.flags.get(0) || seed.state.flags.get(99)
                        })
                },
                |interpreter| interpreter.flags.get(0) || interpreter.flags.get(99),
            );
        // The game always holds a manager: it builds an empty one at startup
        // and parameter reset, and adding to the party refills it. Its readers
        // answer a null and an empty one alike: the lottery card keeps four
        // faces and the shop keeps 100, which is what `lottery_lucky_effect`
        // and `shop_discount_percent` return for `None`. So after a reset the
        // values are right; the note is for a seed whose party equipment never
        // installed a manager.
        if self.special_effects.is_none()
            && (self.messages.windows.get(12).is_some()
                || self
                    .messages
                    .windows
                    .item_select_request()
                    .is_some_and(|(subtype, _, _)| subtype == 8))
        {
            self.note_once(
                "session.window.special_effect_manager_unavailable",
                "Lottery luck and Shop discounts: no special-effect manager state".into(),
                Some(0x1b),
            );
        }
        self.messages.windows.set_field_window_session(
            lottery_lucky,
            self.map.world_clock.current(),
            !clock_invalidated,
            clock_invalidated,
        );
        // These battle-class processes have only the generic Opaque Run.
        // Stop when a process is live and about to do that work; an absent
        // process and the manager's refused messages remain no-ops.
        if self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict
            && let Some(process) = self.messages.windows.processes().iter().find(|process| {
                matches!(process.id, 3 | 4 | 8 | 14 | 15 | 16 | 21 | 27)
                    && matches!(
                        process.state,
                        crate::message::window::WindowProcessState::Opaque(_)
                    )
            })
        {
            return Err(crate::accuracy::UnsupportedBehavior::new(
                "WG09",
                format!("live battle window {} has no class Run owner", process.id),
                tick,
            )
            .into_error());
        }

        if self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict
            && self.messages.windows.get(2).is_some_and(|process| {
                matches!(&process.state, crate::message::window::WindowProcessState::CampStyle(window)
                    if window.state == crate::message::window_camp::BaseState::Run
                        && window.active_paf_duration().is_none()
                        && ((window.frame == crate::message::window_camp::camp_state::PENDING_ON
                                && window.data_loaded())
                            || (window.card.is_some()
                                && window.money_status == crate::message::camp_windows::money_status::ENTERING)))
            })
        {
            return Err(crate::accuracy::UnsupportedBehavior::new(
                "WG08", "window 2 money entry animation completion", tick
            ).into_error());
        }
        if self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict
            && self.messages.windows.get(20).is_some_and(|process| {
                matches!(&process.state, crate::message::window::WindowProcessState::CampStyle(window) if window.event_party_needs_animation())
            }) {
            return Err(crate::accuracy::UnsupportedBehavior::new("WG08",
                "P05 event-party notice needs P16 check anim moving, card target state",tick).into_error());
        }
        self.messages.windows.set_held_pad(self.pad.held);
        self.messages
            .windows
            .run_with_random(tick, sync, input, auto, Some(random));
        if let Some(layout) = &self.camp_cursor_layout
            && !self.messages.windows.run_native_cursors(layout, sync)
        {
            self.refuse_accuracy(
                "CB10c",
                "Dictionary cursor stop has no PAF5 geometry; cursor position kept",
            );
        }
        if let Some(layout) = &self.card_cursor_layout {
            let failures = self.messages.windows.run_card_cursors(layout, sync);
            for (window, error) in failures {
                self.refuse_accuracy(
                    "CB10c",
                    format!("window {window} cursor stop: {error}; cursor position kept"),
                );
            }
        }
        let party_action = self
            .messages
            .windows
            .get(20)
            .and_then(|process| match &process.state {
                crate::message::window::WindowProcessState::CampStyle(window) => {
                    window.event_party.pending
                }
                _ => None,
            });
        if let Some(action) = party_action {
            self.apply_event_party(action, assets, Some(&mut *random))?;
            self.messages.windows.resolve_event_party();
        }

        self.run_field_window_effects(assets)?;
        let lottery_effects = self.messages.windows.take_lottery_effects();
        if !lottery_effects.is_empty()
            && let Some(seed) = self.session_seed.as_mut()
        {
            for effects in lottery_effects {
                seed.state.increment_lottery_counters(
                    interpreter.as_deref_mut().map(|vm| &mut vm.values.global),
                    effects.played,
                    effects.won,
                );
            }
        }
        if let Some(party) = self.messages.windows.take_party_change() {
            self.apply_party_mutation(
                party::PartyMutation::Selection(party),
                assets,
                Some(&mut *random),
            )?;
        }
        let dictionary_reflections = self.messages.windows.take_friend_dictionary_reflections();
        #[cfg(feature = "step2-debug")]
        let reflect_dictionary = !self.debug_show_all_friends();
        #[cfg(not(feature = "step2-debug"))]
        let reflect_dictionary = true;
        if reflect_dictionary
            && !dictionary_reflections.is_empty()
            && let Some(seed) = self.session_seed.as_mut()
        {
            for (character, state) in dictionary_reflections {
                if let Some(person) = seed.state.people.get_mut(u32::from(character)) {
                    let byte = &mut person.prefix_mut()[0x11];
                    *byte = (*byte & 0xe7) | ((state & 3) << 3);
                }
            }
        }

        let mut gramophone = None;
        let item_select_subtype = self
            .messages
            .windows
            .item_select_request()
            .map(|(subtype, _, _)| subtype);
        if let Some(action) = self.messages.windows.take_item_select_action() {
            use crate::message::item_select_window::ItemSelectAction;
            match action {
                ItemSelectAction::Gift {
                    from,
                    to,
                    item,
                    source_slot,
                } => {
                    let from = self.resolve_inventory_character(u32::from(from))?;
                    let to = self.resolve_inventory_character(u32::from(to))?;
                    if let Some(seed) = self.session_seed.as_mut()
                        && seed.state.people.get(to).is_some()
                    {
                        let bytes = &seed.resources.item_parameters;
                        let table = lycoris_formats::item_parameters::ItemParameters::parse(
                            bytes,
                            bytes.len() / 28,
                        )?;
                        if let Some(donor) = seed.state.people.get_mut(from) {
                            crate::message::item_select_data::give_present(
                                &table,
                                donor,
                                item,
                                source_slot,
                            )?;
                        }
                    }
                }
                ItemSelectAction::PlayRecord { item: None } => gramophone = Some(None),
                ItemSelectAction::PlayRecord { item: Some(item) } => {
                    gramophone = self.session_seed.as_ref().and_then(|seed| {
                        let bytes = &seed.resources.item_parameters;
                        let table = lycoris_formats::item_parameters::ItemParameters::parse(
                            bytes,
                            bytes.len() / 28,
                        )
                        .ok()?;
                        let record = table.record(u32::from(item)).ok()?;
                        (record.kind() == 5 && record.record_music() != 0)
                            .then_some(Some(record.record_music()))
                    });
                }
                ItemSelectAction::Transfer {
                    from,
                    to,
                    item,
                    count: _,
                    source_slot,
                } => {
                    let from = self.resolve_inventory_character(u32::from(from))? as u16;
                    let to = self.resolve_inventory_character(u32::from(to))? as u16;
                    // The gramophone's decision runs only for window subtype 4
                    // (take a record out), and before the item leaves the
                    // holder. A write to event value 26 queued this Run is the
                    // value the check reads.
                    let playing = self
                        .pending_event_values
                        .iter()
                        .rev()
                        .find(|(id, _)| *id == 26)
                        .map(|&(_, value)| value)
                        .or_else(|| interpreter.as_deref().map(|i| i.values.global[26]));
                    if item_select_subtype == Some(4)
                        && item != 0
                        && let Some(playing) = playing
                        && let Some(seed) = self.session_seed.as_ref()
                        && let Some(holder) = seed.state.people.get(u32::from(from))
                    {
                        let bytes = &seed.resources.item_parameters;
                        let table = lycoris_formats::item_parameters::ItemParameters::parse(
                            bytes,
                            bytes.len() / 28,
                        )?;
                        if Self::gramophone_take_out_stops(
                            &table,
                            &holder.inventory,
                            item,
                            playing,
                        )? {
                            gramophone = Some(None);
                        }
                    }
                    if let Some(seed) = self.session_seed.as_mut() {
                        Self::transfer_window_item(seed, from, to, item, source_slot)?;
                    }
                }
                ItemSelectAction::Shop {
                    player,
                    buying,
                    item,
                    count,
                    unit_price,
                    source_slot,
                    ..
                } => {
                    let customer = self.resolve_inventory_character(u32::from(player))?;
                    if let Some(seed) = self.session_seed.as_mut() {
                        let bytes = &seed.resources.item_parameters;
                        let table = lycoris_formats::item_parameters::ItemParameters::parse(
                            bytes,
                            bytes.len() / 28,
                        )?;
                        if let Some(person) = seed.state.people.get_mut(customer) {
                            crate::message::item_select_data::shop_transaction(
                                &table,
                                person,
                                buying,
                                item,
                                count,
                                unit_price,
                                source_slot,
                            )?;
                        }
                    }
                }
                ItemSelectAction::Equip { player, item } => {
                    let customer = self.resolve_inventory_character(u32::from(player))?;
                    if let Some(interpreter) = interpreter.as_deref_mut() {
                        interpreter.random = random.clone();
                    }
                    let equipment = self.apply_shop_equipment(
                        assets,
                        interpreter.as_deref_mut(),
                        customer,
                        item,
                    );
                    if let Some(interpreter) = interpreter.as_deref_mut() {
                        *random = interpreter.random.clone();
                    }
                    equipment?;
                }
            }
        }
        if let Some(selection) = gramophone {
            if self.pending_event_values.len() < crate::actors::ACTOR_SLOTS {
                self.pending_event_values
                    .push((26, selection.map_or(0, u32::from)));
            }
            match selection {
                None => {
                    self.push_audio_request(audio::AudioRequestKind::BgmStop { bank: 0, fade: 0 })
                }
                Some(music) => {
                    self.push_audio_request(audio::AudioRequestKind::BgmSet {
                        bank: 0,
                        music: u32::from(music),
                        volume: 25_000,
                        field_08: 30,
                        field_0c: 0,
                        flags: 0,
                    });
                    self.push_audio_request(audio::AudioRequestKind::BgmPlay { bank: 0 });
                }
            }
        }
        // SE play requests are transferred from the window runtime here.
        for (_, _, request) in self.messages.windows.take_sounds() {
            self.push_audio_request(audio::AudioRequestKind::SePlay {
                bank: request.bank,
                id: request.id,
                packed: 0,
                positional: false,
                in_world: false,
                spatial: None,
                params: audio::SeParams {
                    p5: 0,
                    p6: crate::message::window::WINDOW_SE_P6,
                    p7: crate::message::window::WINDOW_SE_P7,
                    p8: 0,
                },
            });
        }
        self.window_list_changed();
        self.talk.snapshot.windows = self.messages.windows.publish();
        Ok(())
    }

    fn obi_send(&mut self, message: i32) -> bool {
        use crate::message::obi::{WINDOW_RESULT_ABSENT, message as obi_message};
        if !self.messages.obi.running {
            if message == obi_message::START {
                self.messages.obi.start();

                self.obi_opened();
                return true;
            }
            self.messages.obi_window_result = WINDOW_RESULT_ABSENT;
            return false;
        }
        match message {
            obi_message::START => false,
            obi_message::STOP => {
                self.messages.obi.stop();
                self.obi_opened();
                true
            }
            other => {
                let before = self.messages.obi.state;
                let handled = self.messages.obi.send(other);
                self.note_obi_transition(before, self.messages.obi.state);

                if other == obi_message::PUBLISH_RESULT {
                    self.messages.obi_window_result = i32::from(self.messages.obi.state);
                } else if other == obi_message::WINDOW_STATUS {
                    self.messages.obi_window_result = self.messages.obi.window_status();
                }
                self.obi_opened();
                handled
            }
        }
    }

    fn note_obi_transition(&mut self, before: u8, after: u8) {
        if before == after {
            return;
        }
        let tick = self.tick;
        if self.messages.obi_transitions.len() < MessageState::OBI_TRANSITION_LIMIT {
            self.messages.obi_transitions.push((tick, before, after));
        } else {
            self.messages.obi_transitions_dropped =
                self.messages.obi_transitions_dropped.saturating_add(1);
        }
    }

    /// Keep `MessageState::open_windows` — the session's list of live window
    /// ids — in step with the obi process.
    fn obi_opened(&mut self) {
        let live = self.messages.obi.running;
        let present = self
            .messages
            .open_windows
            .contains(&crate::message::OBI_WINDOW);
        if live && !present {
            self.messages.open_windows.push(crate::message::OBI_WINDOW);
        } else if !live && present {
            self.messages
                .open_windows
                .retain(|id| *id != crate::message::OBI_WINDOW);
        }
    }

    fn raise_obi(&mut self, raise: bool) {
        use crate::message::obi::message as obi_message;
        self.obi_send(obi_message::PUBLISH_RESULT);
        self.obi_send(obi_message::START);
        self.obi_send(if raise {
            obi_message::RAISE
        } else {
            obi_message::LOWER
        });
    }

    fn run_obi(&mut self, sync: f32) {
        let before = self.messages.obi.state;
        self.messages.obi.run(sync);
        self.note_obi_transition(before, self.messages.obi.state);
        self.talk.snapshot.obi = self.messages.obi.publish();
    }

    // -----------------------------------------------------------------------
    // The audio family
    // -----------------------------------------------------------------------

    fn movie_command(&mut self, origin: RequestOrigin, command: &DecodedCommand) {
        match command.opcode {
            0x7c => {
                let Some(play) = crate::movie::decode_play(command) else {
                    self.note(
                        Severity::Warning,
                        "session.movie.truncated",
                        "opcode 0x7c has fewer than three operand words; play movie not called"
                            .to_owned(),
                        Some(0x7c),
                    );
                    self.diagnosed();
                    return;
                };
                let outcome = self.movie.play(
                    origin.tick,
                    self.movie.state().request_generation,
                    play,
                    self.camera_system.display_option.widescreen(),
                    self.limits.movie_requests,
                );
                self.executed();
                if let crate::movie::PlayOutcome::Failed(reason) = outcome {
                    self.note(
                        Severity::Warning,
                        "session.movie.play_failed",
                        format!("play movie refused movie {}: {reason:?}", play.id),
                        Some(0x7c),
                    );
                    self.diagnosed();
                }
            }
            0x7d => {
                self.movie.stop(
                    origin.tick,
                    crate::movie::MovieStopReason::Script,
                    self.limits.movie_requests,
                );
                self.executed();
            }
            _ => self.unowned_family("movie", command),
        }
    }

    pub(crate) fn run_movie_boundary(
        &mut self,
        sync: f32,
        input: MovieInput,
        feedback: Option<MovieFeedback>,
    ) {
        // Event Skip stops a movie the way Start does.
        let input = if self.event_skip {
            MovieInput::new(crate::movie::PAD_START)
        } else {
            input
        };
        let outcome = self
            .movie
            .run(self.tick, sync, input, feedback, self.limits.movie_requests);
        if outcome == FeedbackOutcome::Stale {
            self.note_once_dynamic(
                "session.movie.feedback_stale".to_owned(),
                "session.movie.feedback_stale",
                "movie feedback matches no live request; ignored".to_owned(),
                Some(0x7c),
            );
        }
    }

    /// Drain the bounded host request batch produced by this Run.
    #[must_use]
    pub fn take_movie_publication(&mut self, generation: u64, sync: f32) -> MoviePublication {
        self.movie.take_publication(self.tick, generation, sync)
    }

    fn audio_command(
        &mut self,
        assets: &mut dyn EventAssets,
        origin: RequestOrigin,
        command: &DecodedCommand,
        mut values: Option<&mut crate::interpreter::ScriptValueAccess<'_>>,
    ) -> io::Result<()> {
        self.audio.requests_seen = self.audio.requests_seen.saturating_add(1);
        self.audio.last_request_tick = Some(self.tick);
        if self.spatial_listener_command(command, values.as_deref())? {
            self.executed();
            return Ok(());
        }
        let opcode = command.opcode;
        if matches!(opcode, 0x78 | 0x7a)
            && !self
                .audio
                .native_bgm
                .as_ref()
                .is_some_and(|owner| owner.has_native_sound())
        {
            if self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict {
                let mut fault = crate::accuracy::UnsupportedBehavior::new(
                    "IN01",
                    format!("opcode {opcode:#04x}: sound driver unavailable"),
                    self.tick,
                );
                fault.opcode = Some(opcode);
                fault.offset = Some(command.offset);
                return Err(fault.into_error());
            }
            self.audio.unresolved_commands = self.audio.unresolved_commands.saturating_add(1);
            self.note_once_dynamic(
                format!("session.audio.positional:{opcode:#04x}"),
                "session.audio.positional",
                format!("opcode {opcode:#04x}: sound driver unavailable"),
                Some(opcode),
            );
            self.diagnosed();
            return Ok(());
        }
        // A class-3 0x76 stop resolves its character through the abstract
        // character numbers against the caller's script data.
        let defaults = values.as_deref().map_or(self.slot_defaults, |values| {
            let defaults = values.character_context().0;
            (defaults.character, defaults.variant)
        });
        let stop_character = match audio::stop_se_character_word(
            command.argument,
            command.operands.first().copied().unwrap_or(0),
            command.operands.get(1).copied().unwrap_or(0),
            defaults,
        ) {
            Some((number, variant)) if opcode == 0x76 => {
                Some(self.resolve_script_character_in(values.as_deref(), number, variant)?)
            }
            _ => None,
        };
        let identity = audio::ScriptIdentity {
            mode: origin.mode,
            script: origin.script,
            stop_character,
        };
        match audio::decode(command, identity) {
            audio::Decoded::Requests(requests) => {
                for mut kind in requests {
                    if !self.native_sound_bank_request(&kind)? {
                        continue;
                    }
                    if let AudioRequestKind::LoadBank {
                        slot: slot @ 1..=7,
                        alias,
                    } = kind
                        && self.audio.battle_bank_aliases[(slot - 1) as usize] == Some(alias)
                    {
                        // Loading a battle voice returns before stopping or
                        // loading an already resident alias.
                        continue;
                    }
                    if self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict
                        && !self
                            .audio
                            .native_bgm
                            .as_ref()
                            .is_some_and(|owner| owner.has_native_sound())
                        && command.opcode == 0x75
                        && command.argument >> 6 == 2
                        && (command.argument >> 1) & 3 == 2
                    {
                        let default_name = values.as_ref().and_then(|values| {
                            let defaults = values.character_context().0;
                            (defaults.status & 0x80 != 0).then_some(defaults.object_name)
                        });
                        let Some(map) = self.map.data_map() else {
                            continue; // No displayed background can own the source.
                        };
                        let Some(name) = default_name else {
                            let mut fault = crate::accuracy::UnsupportedBehavior::new(
                                "IN01",
                                "sound source without default name unsupported",
                                self.tick,
                            );
                            fault.opcode = Some(command.opcode);
                            fault.offset = Some(command.offset);
                            return Err(fault.into_error());
                        };
                        let lookup = assets.background_node_exists(map, &name)?;
                        if lookup == Some(false) {
                            continue;
                        }
                        let (finding, form) = if lookup == Some(true) {
                            ("MA02", "resolved default-name background positional SE")
                        } else {
                            ("IN01", "default-name sound source lookup unavailable")
                        };
                        let mut fault =
                            crate::accuracy::UnsupportedBehavior::new(finding, form, self.tick);
                        fault.opcode = Some(command.opcode);
                        fault.offset = Some(command.offset);
                        return Err(fault.into_error());
                    }
                    if !self.bind_character_sound(
                        assets,
                        command,
                        &mut kind,
                        values.as_deref_mut(),
                    )? {
                        continue;
                    }
                    if !self.bind_background_sound(assets, command, &mut kind, values.as_deref())? {
                        continue;
                    }
                    if !self.native_sound_play_request(&mut kind) {
                        continue;
                    }
                    let applied = self.audio.apply(&kind);
                    self.push_audio_request(kind);
                    if !applied {
                        // The engine's own state machine refused it — a bank
                        // of three or more, or a play the playing bank keeps.
                        // The request is still published so a service sees
                        // exactly what the script asked for.
                        self.note_once_dynamic(
                            format!("session.audio.refused:{opcode:#04x}"),
                            "session.audio.refused",
                            format!(
                                "opcode {opcode:#04x}: audio guard refused the request; no state changed"
                            ),
                            Some(opcode),
                        );
                    }
                }
                self.executed();
            }
            audio::Decoded::Positional { opcode } => {
                if self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict {
                    let mut fault = crate::accuracy::UnsupportedBehavior::new(
                        "IN01",
                        format!("opcode {opcode:#04x} positional/stack sound unsupported"),
                        self.tick,
                    );
                    fault.opcode = Some(opcode);
                    fault.offset = Some(command.offset);
                    return Err(fault.into_error());
                }
                self.audio.unresolved_commands = self.audio.unresolved_commands.saturating_add(1);
                self.note_once_dynamic(
                    format!("session.audio.positional:{opcode:#04x}"),
                    "session.audio.positional",
                    format!(
                        "opcode {opcode:#04x}: 3-D volume inputs unknown; no level or pan derived"
                    ),
                    Some(opcode),
                );
                self.diagnosed();
            }
            audio::Decoded::Truncated { opcode } => {
                self.audio.unresolved_commands = self.audio.unresolved_commands.saturating_add(1);
                self.note_once_dynamic(
                    format!("session.audio.truncated:{opcode:#04x}"),
                    "session.audio.truncated",
                    format!("opcode {opcode:#04x} has too few operand words; no request composed"),
                    Some(opcode),
                );
                self.diagnosed();
            }
            audio::Decoded::Unowned { .. } => {
                self.audio.unresolved_commands = self.audio.unresolved_commands.saturating_add(1);
                self.unowned_family("audio", command);
            }
        }
        Ok(())
    }

    fn push_audio_request(&mut self, kind: AudioRequestKind) {
        let file_read_runs = self.policy.voice_load_runs;
        self.push_audio_request_read(kind, file_read_runs);
    }

    /// Steps the page voice's channel and publishes its held voice on the Run
    /// its read ends. That read is over, so the voice's row takes no second
    /// one.
    fn advance_page_voice(&mut self) {
        if let Some(request) = self.audio.advance_voice_with_sync(self.frame_sync()) {
            self.push_audio_request_read(request, 0);
        }
    }

    /// `file_read_runs` is the disc read a file sound waits for before it
    /// plays.
    fn push_audio_request_read(&mut self, kind: AudioRequestKind, file_read_runs: u64) {
        // Event Skip plays no sound effect of the scene it passes over.
        if self.event_skip {
            if matches!(
                kind,
                AudioRequestKind::SePlay { .. } | AudioRequestKind::Voice { .. }
            ) {
                return;
            }
            // Music requests wait for the next Run, where the songs that
            // play once are known and left out.
            if !self.event_skip_music_flush && kind.family() == audio::AudioFamily::Bgm {
                self.event_skip_music.push(kind);
                return;
            }
        }
        // A later music request replaces a held save/load replay.
        if matches!(
            kind,
            audio::AudioRequestKind::BgmSet { .. }
                | audio::AudioRequestKind::BgmPlay { .. }
                | audio::AudioRequestKind::BgmStop { .. }
                | audio::AudioRequestKind::BgmPause { .. }
        ) {
            self.audio.save_load_resume = None;
        }
        if let AudioRequestKind::SeStop { key, mask, fade } = kind {
            self.audio.spatial.stop(key, mask, fade, self.tick);
        }
        if self.audio_requests.len() >= self.limits.audio_requests {
            self.audio_requests_dropped = self.audio_requests_dropped.saturating_add(1);
            if self.audio.native_bgm.is_some()
                && (self
                    .audio
                    .native_bgm
                    .as_ref()
                    .is_some_and(|owner| owner.has_native_sound())
                    || kind.family() == audio::AudioFamily::Bgm
                    || matches!(kind, AudioRequestKind::SeStack { .. }))
            {
                self.refuse_accuracy("SC17", "audio request queue full");
            }
            return;
        }
        let order = self.audio_requests.len();
        self.publish_native_bgm_request(&kind, order, file_read_runs);
        self.audio_requests.push(AudioRequestRecord {
            tick: self.tick,
            generation: self.audio_generation,
            order,
            kind,
        });
    }

    /// Install the BGM state a selected field map's standalone setup names.
    ///
    /// These are ordinary typed requests placed before tick one's script
    /// requests. The initial checkpoint retains the queue, so restoring tick
    /// zero republishes the same Set/Play pair instead of retaining only the
    /// logical [`AudioState`]. Later script Stop/Set/Play commands append after
    /// it and keep their normal precedence.
    pub(crate) fn install_entry_bgm(&mut self, bgm: crate::entry_bgm::EntryBgm) -> bool {
        let mut accepted = true;
        for request in bgm.requests() {
            accepted &= self.audio.apply(&request);
            self.push_audio_request(request);
        }
        self.audio.last_request_tick = Some(self.tick);
        accepted
    }

    /// Audio requests one Run published, past [`WorldLimits::audio_requests`].
    #[must_use]
    pub fn audio_requests_dropped(&self) -> u64 {
        self.audio_requests_dropped
    }

    /// Drain this Run's audio publication.
    ///
    /// Called once by the publication phase, which is also where the
    /// generation is stamped: the world executes the requests and the session
    /// owns the invalidation token.
    pub fn take_audio_publication(&mut self, generation: u64, sync: f32) -> AudioPublication {
        let mut requests = std::mem::take(&mut self.audio_requests);
        for record in &mut requests {
            record.generation = generation;
        }
        self.audio_generation = generation;
        AudioPublication {
            tick: self.tick,
            generation,
            sync,
            pause: audio::InGameAudioPause {
                scene_held: self.in_game_pause.last_mask != 0,
                master_volume: self.in_game_pause.master_volume_word,
            },
            requests,
            camp_settings_opening_order: self.audio_camp_settings_opening_order.take(),
            state: self.audio.clone(),
            bgm_dispatch: crate::bgm_service::BgmDispatch::default(),
        }
    }

    /// One [`AudioNote`] the voice channel raised, folded onto its code.
    fn note_audio(&mut self, note: AudioNote) {
        match note {
            AudioNote::VoiceBaseUnset { page_voice } => self.note_once(
                "session.audio.voice_base_unset",
                format!(
                    "play sound page voice {page_voice}: voice base not set (opcode 0x74 selector 0x1F)"
                ),
                Some(0x89),
            ),
            AudioNote::VoiceAliasOverflow {
                base_word,
                page_voice,
            } => self.note_once(
                "session.audio.voice_alias_overflow",
                format!(
                    "the page-voice alias {base_word} * 1000 + {page_voice} does not fit a word"
                ),
                Some(0x89),
            ),
            AudioNote::VoiceLengthUnavailable { alias } => self.note_once_dynamic(
                format!("session.audio.voice_length:{alias}"),
                "session.audio.voice_length_unavailable",
                format!(
                    "no body length for kind-3 voice alias {alias}; page not held"
                ),
                Some(0x89),
            ),
            AudioNote::VoiceLengthFailed { alias } => self.note_once_dynamic(
                format!("session.audio.voice_length_failed:{alias}"),
                "session.audio.voice_length_failed",
                format!("the provider's read of kind-3 voice alias {alias} failed"),
                Some(0x89),
            ),
            AudioNote::VoiceTimingDisabled { alias } => self.note_once(
                "session.audio.voice_timing_disabled",
                format!(
                    "PlaybackPolicy::voice_timing clear: voice alias {alias} published, page not held"
                ),
                Some(0x89),
            ),
            AudioNote::SecondaryVoiceUnavailable { alias } => self.note_once_dynamic(
                format!("session.audio.secondary_voice_unavailable:{alias}"),
                "session.audio.secondary_voice_unavailable",
                format!(
                    "second voice source has no kind-3 alias {alias}; page waits on the first lane"
                ),
                Some(0x89),
            ),
            AudioNote::SecondaryVoiceArmed { alias, ticks } => self.note_once_dynamic(
                format!("session.audio.secondary_voice_armed:{alias}"),
                "session.audio.secondary_voice_armed",
                format!(
                    "second voice lane armed kind-3 alias {alias} for {ticks} frame(s)"
                ),
                Some(0x89),
            ),
            AudioNote::NonVoiceSound { bank, id } => self.note_once_dynamic(
                format!("session.audio.page_sound:{bank}"),
                "session.audio.page_sound",
                format!(
                    "play sound played sound {id} on bank {bank}, not the voice channel"
                ),
                Some(0x89),
            ),
        }
    }

    pub fn run_message(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
        random: &mut crate::rng::EngineRandom,
    ) -> io::Result<()> {
        let values = self
            .session_seed
            .as_ref()
            .map_or([0; 256], |seed| seed.state.global_values);
        self.run_message_with_values(assets, sync, random, &values)
    }

    /// Session entry with the interpreter's live config event-value array.
    pub fn run_message_with_values(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
        random: &mut crate::rng::EngineRandom,
        event_values: &[u32; 256],
    ) -> io::Result<()> {
        self.run_message_core(assets, sync, random, event_values, None, false)
    }

    pub fn run_message_with_interpreter(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
        interpreter: &mut crate::interpreter::Interpreter,
    ) -> io::Result<()> {
        self.run_message_pass(assets, sync, interpreter, false)
    }

    pub(crate) fn run_message_pass(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
        interpreter: &mut crate::interpreter::Interpreter,
        full_scene: bool,
    ) -> io::Result<()> {
        let warp_before = self
            .messages
            .windows
            .get(18)
            .map(|w| (w.opened_tick, w.result()));
        let mut random = interpreter.random.clone();
        let values = interpreter.values.global;
        let result = self.run_message_core(
            assets,
            sync,
            &mut random,
            &values,
            Some(interpreter),
            full_scene,
        );
        interpreter.random = random;
        if result.is_ok() {
            let valid = self.warp_preparation_owner.as_ref().is_some_and(|owner| {
                interpreter.slot(owner.slot).is_some_and(|slot| {
                    slot.cursor.0.is_some()
                        && std::sync::Arc::ptr_eq(&slot.invocation, &owner.invocation)
                })
            });
            if !valid {
                if self.warp_preparation_owner.take().is_some() {
                    assets.hint_map_preparation(None, self.tick)?;
                }
            } else if let Some(owner) = &mut self.warp_preparation_owner {
                if !owner.consumed
                    && let Some(window) = self.messages.windows.get(18)
                    && window.opened_tick == owner.opened
                    && warp_before == Some((owner.opened, 0))
                    && window.result() >= 2
                {
                    owner.consumed = true;
                    let destination = crate::map_preloading::warp_destination(
                        &owner.payload,
                        owner.start,
                        window.result(),
                    );
                    assets.hint_map_preparation(destination, self.tick)?;
                }
            }
        }
        result
    }

    fn resolve_talk_proper(
        &mut self,
        assets: &mut dyn EventAssets,
        event_values: &[u32; 256],
    ) -> io::Result<()> {
        self.talk.runtime.clear_proper_words();
        if let Some(bytes) = self.talk.packet_bytes.as_ref() {
            // A Jump into a record walks from its target.
            let packet = crate::message::MessagePacket::parse_stream(
                usize::from(self.talk.stream_packet_index),
                bytes,
                self.talk.runtime.config.initial_style,
                talk::MAX_PACKET_TOKENS,
                self.talk.jump_stream,
            )?;

            let mut speaker_characters = std::collections::BTreeSet::new();
            for entry in &packet.speakers {
                let character = if entry.character == 0 {
                    self.talk.runtime.config.default_character.character
                } else {
                    entry.character
                };
                speaker_characters.insert(character);
            }
            if let Some(entry) = self.talk.runtime.current_speaker_entry() {
                speaker_characters.insert(entry.character);
            }
            for character in speaker_characters {
                if let Some(words) = self.live_proper_character_words(u32::from(character)) {
                    self.talk.runtime.set_proper_speaker_name(character, words);
                }
            }

            let mut layout_speaker = self.talk.runtime.current_speaker_entry();
            for token in packet
                .tokens
                .iter()
                .skip(self.talk.runtime.cursor_token_index())
            {
                if token.dispatch() == Some(0x10) {
                    layout_speaker = token
                        .half(2)
                        .and_then(|selector| packet.speaker(selector))
                        .map(|(_, entry)| {
                            if entry.character == 0 {
                                self.talk.runtime.config.default_character
                            } else {
                                entry
                            }
                        });
                } else if token.dispatch() == Some(0x26)
                    && matches!(
                        crate::message::talk::proper_request(token, event_values),
                        Some(crate::message::talk::ProperRequest::Character(9906))
                    )
                    && let Some(speaker) = layout_speaker
                    && let Some(words) =
                        self.live_proper_character_words(u32::from(speaker.character))
                {
                    self.talk.runtime.set_proper_words(token.offset, words);
                }
            }
            for token in packet.proper_tokens()? {
                use crate::message::talk::{ProperRequest, proper_number_words, proper_request};
                let words = match proper_request(&token, event_values) {
                    Some(ProperRequest::Character(9906)) => {
                        self.talk.runtime.set_proper_current_speaker(token.offset);
                        None
                    }
                    Some(ProperRequest::Character(id)) => self.live_proper_character_words(id),
                    Some(ProperRequest::Item(id)) => assets.proper_name_words(2, id)?,
                    Some(ProperRequest::Number { value, width }) => self
                        .talk
                        .font()
                        .and_then(|font| proper_number_words(font, value, width)),
                    None => None,
                };
                if let Some(words) = words {
                    self.talk.runtime.set_proper_words(token.offset, words);
                }
            }
        }
        Ok(())
    }

    fn run_message_core(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
        random: &mut crate::rng::EngineRandom,
        event_values: &[u32; 256],
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        full_scene: bool,
    ) -> io::Result<()> {
        let auto = self.policy.message_auto_advance;

        // The talk latches the pad's new-press word and tests Cross on that
        // copy: no direction or shoulder of the same Run takes the press away.
        let session_confirm =
            talk::session_trigger(self.run_input, self.messages.windows.run_pad_words().0)
                || (self.event_skip && !self.talk.runtime.balloon.is_live());
        let tick = self.tick;

        if self.talk.packet_bytes.is_some()
            && let Some(reason) = self.talk.attach_font(assets)
        {
            self.note_once(
                "session.message.spacing_table_unavailable",
                format!("{reason}; text laid at fixed pitch"),
                Some(0x89),
            );
        }
        self.resolve_talk_proper(assets, event_values)?;

        self.arm_balloon();
        // The voice channel plays on regardless of the frame sync count: one Run is
        // one NTSC field of the IOP's own clock.
        self.advance_page_voice();
        let persisted_message_speed = self
            .session_seed
            .as_ref()
            .map_or(self.talk.runtime.config.message_speed, |seed| {
                (seed.state.config.bytes()[0] >> 4) & 3
            });
        // The after-scene run: the window list (the obi and every other window
        // process) runs before the talk, the bust-ups and the text put. A
        // message the talk sends a window this Run is first acted on by that
        // window's next Run; one a script sent (earlier in the frame) is acted
        // on by this Run's.
        self.run_obi(sync);
        // Party windows can install/finish the speed-up. Its config word
        // aliases global 52;
        // transfer at the window boundary.
        if let (Some(interpreter), Some(seed)) =
            (interpreter.as_deref_mut(), self.session_seed.as_mut())
        {
            seed.state
                .set_hero_speed_setting(interpreter.values.global[52] as i32);
            for flag in special_effects::field_effect_flags() {
                seed.state
                    .set_config_event_flag(flag, interpreter.flags.get(flag));
            }
        }
        self.run_windows(assets, interpreter.as_deref_mut(), sync, random)?;
        if let (Some(interpreter), Some(seed)) =
            (interpreter.as_deref_mut(), self.session_seed.as_ref())
        {
            interpreter.values.global[52] = seed.state.global_values[52];
            for flag in special_effects::field_effect_flags() {
                interpreter.flags.set(flag, seed.state.flags.get(flag));
            }
        }
        // What the window list released from the shared text pool (a message
        // box's Delete, a name plate's Clear) happened inside the list, ahead
        // of the talk's text output below.
        self.apply_window_text(None);
        // The field camp-style windows' Updates and deletes (their
        // message-object text, inside the same window list).
        self.apply_field_window_text(assets);
        // An ended talk sends window 0x19 message 5 and reads the result it
        // published before the talk exits.
        if self.talk.runtime.window_state() == crate::message::WindowState::Ended {
            self.obi_send(crate::message::obi::message::PUBLISH_RESULT);
            let result = self.messages.obi_window_result;
            self.talk.runtime.set_exit_obi_result(result);
        }
        // The talk's run: the pad latch, the text skip, the lip request and
        // the exit. What the exit sends (the obi's 0x0C, the bust-up release)
        // reaches the bust-ups' update below in this Run and the windows in the
        // next.
        let put_text = {
            let speaker_pans = self.voice_speaker_pans();
            let Self {
                talk,
                audio,
                audio_requests,
                audio_notes,
                audio_generation,
                policy,
                ..
            } = self;
            let mut channel = audio::VoiceChannel {
                tick,
                generation: *audio_generation,
                voice_timing: policy.voice_timing,
                dual_voice_wait: policy.dual_voice_wait,
                voice_slot_release: policy.voice_slot_release_runs,
                voice_load: policy.voice_load_runs,
                state: audio,
                assets,
                requests: audio_requests,
                notes: audio_notes,
                speaker_pans: &speaker_pans,
            };
            talk.runtime.set_accuracy_boundary(
                policy.accuracy == crate::accuracy::AccuracyPolicy::Strict,
                tick,
            );
            talk.runtime
                .set_observed_message_speed(persisted_message_speed);
            talk.runtime.set_jump_defer(interpreter.is_some());
            talk.process_with_random(sync, tick, auto, session_confirm, &mut channel, random)
        };
        self.drain_message_events_with(Some(&mut *random));
        let diagnostics = std::mem::take(&mut self.talk.diagnostics);
        for diagnostic in diagnostics {
            self.note_message(diagnostic);
        }
        // The bust-up update runs between the talk and the text put: a bust-up
        // a talk callback creates or releases this Run is first counted down by
        // the next Run's. Each bust-up counts its erase bits first and only
        // then, unless the erase delay holds it, takes its position. The
        // position calls are applied in call order after it, behind any a
        // script's 0x8B Create made earlier in the frame. The attached children
        // are folded afterwards, built from the anchor when they are drawn.
        self.run_bustup(sync);
        self.sync_bustup_children(random)?;
        self.apply_bustup_set_positions(assets)?;
        self.fold_bustup_children(assets)?;
        self.apply_bustup_shadow_hides(assets)?;
        if full_scene {
            self.run_experience(assets, sync)?;
        }
        // The select wait reads the hero's bust-up (mirror bit 0 and slot)
        // inside the text put, after that update.
        self.arm_balloon_mirror();
        let mut resume_target: Option<Option<u32>> = None;
        let mut jump_count = 0usize;
        // A bust-up Create callback yields the text put (TalkRuntime's clone
        // yield) so the clone is made, drawing its flares from the shared
        // stream, before the callbacks after it run: one stream, in the
        // order the callbacks draw from it.
        let mut continue_clone = false;
        loop {
            if let Some(Some(target)) = resume_target {
                self.talk.retarget_jump(target)?;
                self.resolve_talk_proper(assets, event_values)?;
                resume_target = Some(None);
            }
            {
                let speaker_pans = self.voice_speaker_pans();
                let Self {
                    talk,
                    audio,
                    audio_requests,
                    audio_notes,
                    audio_generation,
                    policy,
                    ..
                } = self;
                let mut channel = audio::VoiceChannel {
                    tick,
                    generation: *audio_generation,
                    voice_timing: policy.voice_timing,
                    dual_voice_wait: policy.dual_voice_wait,
                    voice_slot_release: policy.voice_slot_release_runs,
                    voice_load: policy.voice_load_runs,
                    state: audio,
                    assets,
                    requests: audio_requests,
                    notes: audio_notes,
                    speaker_pans: &speaker_pans,
                };
                talk.runtime.set_accuracy_boundary(
                    policy.accuracy == crate::accuracy::AccuracyPolicy::Strict,
                    tick,
                );
                talk.runtime
                    .set_observed_message_speed(persisted_message_speed);
                talk.runtime.set_jump_defer(interpreter.is_some());
                talk.runtime.set_clone_yield(true);
                let result = if std::mem::take(&mut continue_clone) {
                    talk.continue_put_text_with_random(tick, &mut channel, random)
                } else if let Some(target) = resume_target.take() {
                    talk.runtime.balloon.set_random_state(random);
                    let result = talk.resume_jump(target, tick, &mut channel);
                    talk.runtime.balloon.copy_random_state_to(random);
                    result
                } else if put_text {
                    talk.put_text_with_random(tick, &mut channel, random)
                } else {
                    Ok(())
                };
                talk.runtime.set_clone_yield(false);
                result?;
            }

            self.drain_message_events_with(Some(&mut *random));
            // A bust-up a callback created or moved to the other slot takes
            // its position inside that callback, not at the next update.
            if self.apply_bustup_set_positions(assets)? {
                self.fold_bustup_children(assets)?;
            }
            // The select waits store the choice byte here in the Run, after
            // this Run's windows, which read the byte on the next Run.
            self.messages
                .windows
                .push_stick_dpad_stores(self.talk.runtime.take_stick_dpad_stores());
            let diagnostics = std::mem::take(&mut self.talk.diagnostics);
            for diagnostic in diagnostics {
                self.note_message(diagnostic);
            }
            if self.talk.runtime.clone_yielded() {
                continue_clone = true;
                continue;
            }
            let Some(jump) = self.talk.runtime.take_pending_jump() else {
                break;
            };
            let Some(interpreter) = interpreter.as_deref_mut() else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "WG05: RMF Jump reached without an interpreter",
                ));
            };
            jump_count += 1;
            if jump_count > 4096 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "WG05: RMF Jump cycle exceeds one Run's safety bound",
                ));
            }

            interpreter.random = random.clone();

            let outcome = interpreter.field_condition(
                &mut WorldHost {
                    world: self,
                    assets,
                },
                jump.condition,
                jump.operand,
            );
            *random = interpreter.random.clone();
            if let Some(diagnostic) = outcome.diagnostic {
                return Err(io::Error::other(format!(
                    "WG05: RMF Jump condition at byte {} unavailable: {}",
                    jump.offset, diagnostic.message,
                )));
            }
            resume_target = Some(outcome.result.then_some(jump.target));
        }
        self.sync_talk_window_owner();
        self.drain_balloon_sounds();
        self.bind_voice_pans();

        self.audio.voice_state = self.talk.runtime.voice_state();
        let notes = std::mem::take(&mut self.audio_notes);
        for note in notes {
            self.note_audio(note);
        }
        self.apply_bustup_shadow_hides(assets)?;

        // The window text work the talk's messages to the windows made (the
        // name window runs inside the text put, between the talk's own text
        // output calls).
        self.apply_window_text(None);

        // The talk step rebuilt its snapshot after the window list and the
        // bust-ups published theirs, and its callbacks may have sent them
        // messages since: the Run publishes what the frame's draw reads.
        self.talk.snapshot.obi = self.messages.obi.publish();
        self.window_list_changed();
        self.talk.snapshot.windows = self.messages.windows.publish();
        self.talk.snapshot.bustup = self.messages.bustup.publish();

        // The after-scene's last text step: the cache refresh, after every
        // window, the talk and the text put for slots 1..0xFF ran this frame.
        self.talk.runtime.text_pool.refresh_cache();

        self.particles
            .random_mut()
            .set_fast_state(self.faces.fast_random_state());
        Ok(())
    }

    /// The windows' work on the shared text pool since the last call, in the
    /// order it was made: their own releases (a message box's Delete), then
    /// the name plates' releases and new text in windows 5 and 6.
    fn apply_window_text(&mut self, packet: Option<crate::message::window::NamePacket>) {
        use crate::message::{
            MessagePacket,
            layout::{FixedPitch, GlyphMetrics, PageStyle, SpacingTable},
        };
        for op in self.messages.windows.take_text_ops() {
            self.talk.runtime.text_pool.apply(op);
        }
        let (releases, requests) = self.messages.windows.take_name_plate_text();
        for op in releases {
            self.talk.runtime.text_pool.apply(op);
        }
        if requests.is_empty() {
            return;
        }
        let question = self
            .talk
            .font()
            .and_then(|font| font.glyph_for_shift_jis(0x4881));
        for (record, param, id) in requests {
            let source = packet.as_ref().filter(|_| param.simple);
            let style = PageStyle {
                speed: 0,
                ..PageStyle::default()
            };
            let page = source.and_then(|source| {
                let message = match MessagePacket::parse(
                    usize::from(param.simple_packet),
                    &source.packet,
                    style,
                    talk::MAX_PACKET_TOKENS,
                ) {
                    Ok(message) => message,
                    Err(error) => {
                        self.note_once(
                            "session.window.name_packet_invalid",
                            error.to_string(),
                            None,
                        );
                        return None;
                    }
                };
                let table = self.talk.font().map(SpacingTable::new);
                let metrics: &dyn GlyphMetrics = match table.as_ref() {
                    Some(table) => table,
                    None => &FixedPitch,
                };
                Some(message.simple_page_with_style([0, 0], style, metrics))
            });
            self.messages.windows.name_packets[record] = source.cloned();
            let text =
                self.talk
                    .runtime
                    .text_pool
                    .name_plate_page(id, &param, question, page.as_ref());
            for op in self.messages.windows.set_name_plate_text(
                record,
                text.slot,
                text.dropped,
                text.cleared,
            ) {
                self.talk.runtime.text_pool.apply(op);
            }
        }
    }

    /// The field windows' text step (`message::window_manager::field_text`):
    /// the message files they read are loaded first (a file the provider
    /// cannot give stays not loaded and starting its message answers -1), then
    /// each window's Update and each deleted window's or manager's releases
    /// reach the shared pool.
    fn apply_field_window_text(&mut self, assets: &mut dyn EventAssets) {
        let (sources, items) = self.messages.windows.field_text_wanted();
        for source in sources {
            match assets.camp_message_packets(source) {
                Ok(Some(packets)) => {
                    self.messages
                        .windows
                        .field_text
                        .sources
                        .files
                        .insert(source, packets);
                }
                _ => {
                    self.messages.windows.field_text.missing.insert(source);
                }
            }
        }
        for item in items {
            match assets.camp_item_name_words(item) {
                Ok(Some(words)) => {
                    self.messages
                        .windows
                        .field_text
                        .sources
                        .item_names
                        .insert(item, words);
                }
                _ => {
                    self.messages.windows.field_text.missing_items.insert(item);
                }
            }
        }
        // The question mark `？` (SJIS 0x8148) and the full-width digits
        // (0x824F + digit) as the font's glyph words.
        let font = self.talk.font();
        let question = font.and_then(|font| font.glyph_for_shift_jis(0x4881));
        let mut digits = [None; 10];
        for (digit, word) in digits.iter_mut().enumerate() {
            *word = font.and_then(|font| font.glyph_for_shift_jis(0x4F82 + ((digit as u16) << 8)));
        }
        let text = &mut self.messages.windows.field_text;
        text.sources.question = question;
        text.digits = digits;
        self.messages
            .windows
            .apply_field_text(&mut self.talk.runtime.text_pool);
    }

    fn drain_message_events(&mut self) {
        self.drain_message_events_with(None);
    }

    /// [`Self::drain_message_events`] for the message phase, which holds the
    /// shared stream: a bust-up the talk creates draws its clone's flares
    /// from it (the bust-up init creates the clone character inside the text
    /// put callback).
    fn drain_message_events_with(&mut self, mut random: Option<&mut crate::rng::EngineRandom>) {
        let events = std::mem::take(&mut self.talk.events);
        for event in &events {
            self.route_message_event_with(event, random.as_deref_mut());
        }
        let mut events = events;
        events.clear();
        self.talk.events = events;
    }

    fn run_faces(&mut self, assets: &mut dyn EventAssets, sync: f32) -> io::Result<()> {
        self.run_faces_selected(assets, sync, None).map(|_| ())
    }
    fn run_faces_selected(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
        only: Option<ActorId>,
    ) -> io::Result<bool> {
        self.collect_stage_actors(only);
        self.stage_ids.retain(|id| {
            self.actors
                .get(*id)
                .is_some_and(|actor| actor.clone_of.is_none())
        });
        let ids = std::mem::take(&mut self.stage_ids);
        let mut unresolved = false;
        for id in &ids {
            if self.faces.has(*id) {
                continue;
            }
            let Some(actor) = self.actors.get(*id) else {
                continue;
            };
            let Some(disk) = actor.file.map(|file| file.disk) else {
                continue;
            };
            let selector = actor.modelling_selector;
            // Expression control initializes the face morph control only when
            // the RCAD's +0x09 bit 7 names a CHRFM table. Objects, weapons,
            // effects and the faceless characters carry none and build nothing,
            // which having no control already is; only a package whose RCAD
            // names the table, or one never resolved, is a provider miss.
            let faceless = actor.model_facts.matches(selector)
                && actor.attributes.is_some_and(|facts| !facts.face_morph);
            match assets.face_facts(disk, selector)? {
                Some(facts) => {
                    self.faces.initialise(*id, &facts);
                }
                None => unresolved |= !faceless,
            }
        }

        for id in &ids {
            let Some(actor) = self.actors.get(*id) else {
                continue;
            };
            let requested = actor.face;
            self.faces.apply_actor_requests(*id, requested);
        }
        self.stage_ids = ids;
        self.stage_ids.clear();
        if unresolved {
            self.note_once(
                "session.face.package_unresolved",
                "no face facts for a package with a CHRFM table; no expressions for that actor"
                    .to_owned(),
                Some(0x34),
            );
        }

        let mut live: Vec<crate::actors::ActorId> = Vec::new();
        for index in 0..crate::actors::ACTOR_SLOTS {
            if let Some(id) = self.actors.id_at_index(index) {
                live.push(id);
            }
        }
        self.faces.retain(|id| live.contains(&id));
        let lip = self
            .audio
            .voice
            .alias
            .map(|alias| assets.voice_lip(alias))
            .transpose()?
            .flatten();
        let mut voice = FaceVoiceChannel {
            state: self.audio.voice,
            envelope: self.policy.face_lip_envelope && self.audio.page_voice_ready() == Some(true),
            lip,
        };
        let actors = &self.actors;
        let admitted = |id| {
            actors.get(id).is_some_and(|actor| {
                actor.data_attached
                    && actor.clone_of.is_none()
                    && (only.is_some() || (!actor.render.no_render && actor.halt_mask == 0))
            })
        };
        let weighted = if let Some(id) = only {
            self.faces.run_actor(sync, &mut voice, id, admitted)
        } else {
            self.faces.run_admitted(sync, &mut voice, admitted);
            false
        };
        Ok(weighted)
    }

    /// The face publication this Run produced.
    #[must_use]
    pub fn face_publication(&self) -> &crate::face::FacePublication {
        self.faces.publication()
    }

    /// Route one drained [`crate::message::MessageEvent`] to the subsystem that
    /// owns it.
    fn route_message_event(&mut self, event: &crate::message::MessageEvent) {
        self.route_message_event_with(event, None);
    }

    fn route_message_event_with(
        &mut self,
        event: &crate::message::MessageEvent,
        mut random: Option<&mut crate::rng::EngineRandom>,
    ) {
        use crate::message::MessageEvent as Event;
        let speaker = |index: Option<usize>, talk: &TalkState| -> Option<(u16, u16)> {
            let entry = talk.speakers.get(index?)?;
            Some((entry.character, entry.variant))
        };
        match event {
            Event::RmfSpeakerInitialised { entry } => {
                // Starting the RMF finds each speaker through the character
                // lookup, whose abstraction also resolves 9901..9911; the
                // events below reach the same character.
                let target =
                    self.find_character(u32::from(entry.character), u32::from(entry.variant));
                if let Some(target) = target {
                    self.faces.rmf_start_speaking_cycle(target);
                }
            }
            // The name window callback: the bust-up search runs when the command
            // does, after the page's earlier bust-up commands; window 6 then
            // gets START, its parameter and OPEN, CLOSE, or nothing.
            Event::NameWindow(window) => {
                let entry = window
                    .speaker
                    .and_then(|index| self.talk.speakers.get(index).copied());
                let slot = entry
                    .and_then(|entry| self.messages.bustup.search(entry))
                    .map(|(_, bustup)| bustup.slot());
                let (tick, file_slot) = (self.tick, self.talk.snapshot.file_slot);
                self.messages.windows.result = self.messages.obi_window_result;
                let sent = self
                    .messages
                    .windows
                    .talk_name_command(tick, window, entry, slot, file_slot);
                self.messages.obi_window_result = self.messages.windows.result;
                self.window_list_changed();
                if !sent {
                    self.talk.snapshot.name_window = self.talk.runtime.refuse_flipped_name_window();
                } else {
                    // Resolve this callback's packet before another speaker replaces it.
                    let packet = self.talk.message_asset.as_ref().and_then(|asset| {
                        Some(crate::message::window::NamePacket {
                            packet: asset.simple_packet(window.message)?.clone(),
                            local_tiles: asset.local_tiles.clone(),
                        })
                    });
                    self.apply_window_text(packet);
                }
            }
            // The dialogue's end hides the name plate.
            Event::MessageEnded => {
                self.window_send(6, crate::message::window::message::CLOSE, None);
            }
            Event::WindowClosed => {
                // Exiting the talk sends window 6 nothing itself: its end
                // callback hides the plate only when the stream never reached
                // its end, and `rmf_exit` raises that as
                // `MessageEnded` above.
                let speakers: Vec<crate::message::SpeakerEntry> = self.talk.speakers.clone();
                for (index, character) in speakers.into_iter().enumerate() {
                    let delay = self
                        .talk
                        .snapshot
                        .portraits
                        .get(index)
                        .map_or(0u16, |state| state.release_count);
                    if delay == crate::message::bustup::RELEASE_COUNT_NEVER {
                        continue;
                    }
                    if let Some((slot, _)) = self.messages.bustup.search(character) {
                        self.messages.bustup.erase_start(
                            slot,
                            f32::from(delay),
                            crate::message::bustup::DEFAULT_FADE_FRAMES,
                        );
                    }
                }
                self.drain_bustup_clones();
            }
            Event::PlaySound {
                channel,
                speaker: index,
                lip,
                ..
            } => {
                // The talk's SE play: a voice (channel -1) sets the speaker's
                // face voice-driven with its handle, unless the speaker's mode
                // byte carries bit 2. A speaker whose mouth the script poses (a
                // held scream) is left out, so the voice starts no flaps on it.
                if *channel == crate::message::talk::VOICE_CHANNEL && *lip {
                    let handle = self.audio.voice.alias.unwrap_or(0);
                    let target = speaker(*index, &self.talk).and_then(|(character, variant)| {
                        self.find_character(u32::from(character), u32::from(variant))
                    });
                    if target.is_some() {
                        self.faces.stats.voices_attached =
                            self.faces.stats.voices_attached.saturating_add(1);
                    }
                    self.faces.with(target, |face| face.attach_voice(handle));
                }
            }
            Event::Face {
                speaker: index,
                kind,
                value,
            } => {
                let target = speaker(*index, &self.talk);
                if let Some(id) = target.and_then(|(character, variant)| {
                    self.find_character(u32::from(character), u32::from(variant))
                }) && let Some(actor) = self.actors.get_mut(id)
                {
                    match kind {
                        0 => actor.face.face_number = Some(*value),
                        1 => actor.face.blink = Some(*value),
                        2 => actor.face.mouth = Some((*value, 255, 255)),
                        _ => {}
                    }
                }

                let target = target.and_then(|(character, variant)| {
                    self.find_character(u32::from(character), u32::from(variant))
                });
                match kind {
                    0 => {
                        if let Some(id) = target {
                            self.faces.route_face(id, *value);
                        }
                    }
                    1 => {
                        self.faces.blink_control(target, *value, 0.0);
                        // The blink draws from the one fast-random word; the
                        // particle copy must see it.
                        self.particles
                            .random_mut()
                            .set_fast_state(self.faces.fast_random_state());
                    }
                    2 => {
                        let value = *value;
                        self.faces
                            .with(target, |face| face.mouth_control(value, 0xFF, 0xFF));
                    }
                    _ => {}
                }
            }
            Event::Speak {
                speaker: index,
                mouth_mode,
            } => {
                if let Some(id) = speaker(*index, &self.talk).and_then(|(character, variant)| {
                    self.find_character(u32::from(character), u32::from(variant))
                }) && let Some(actor) = self.actors.get_mut(id)
                {
                    actor.face.mouth = Some((*mouth_mode, 255, 255));
                }

                let target = speaker(*index, &self.talk).and_then(|(character, variant)| {
                    self.find_character(u32::from(character), u32::from(variant))
                });
                let mode = *mouth_mode;
                self.faces
                    .with(target, |face| face.mouth_control(mode, 0xFF, 0xFF));
            }
            Event::SpeakerLip { speaker: index } => {
                let target = speaker(Some(*index), &self.talk).and_then(|(character, variant)| {
                    self.find_character(u32::from(character), u32::from(variant))
                });
                self.faces
                    .with(target, crate::face::FaceControl::set_lip_active);
            }
            Event::SpeakingCycle {
                speaker: index,
                low,
                high,
            } => {
                let target = speaker(*index, &self.talk).and_then(|(character, variant)| {
                    self.find_character(u32::from(character), u32::from(variant))
                });
                let (low, high) = (*low, *high);
                self.faces
                    .with(target, |face| face.set_speaking_cycle(low, high));
            }
            Event::EyeNumber {
                speaker: index,
                eye,
            } => {
                if let Some(id) = speaker(*index, &self.talk).and_then(|(character, variant)| {
                    self.find_character(u32::from(character), u32::from(variant))
                }) && let Some(actor) = self.actors.get_mut(id)
                {
                    actor.face.eyeball = Some(*eye);
                    let _ = actor.head_look.eye.set_eye_ball_no(*eye);
                }
            }
            Event::Emotion {
                speaker: index,
                raw,
            } => {
                if let Some(id) = speaker(*index, &self.talk).and_then(|(character, variant)| {
                    self.find_character(u32::from(character), u32::from(variant))
                }) && let Some(actor) = self.actors.get_mut(id)
                {
                    actor.face.emotion = Some(*raw);
                }
            }
            Event::EyeMove {
                speaker: index,
                raw,
            } => {
                if let Some(id) = speaker(*index, &self.talk).and_then(|(character, variant)| {
                    self.find_character(u32::from(character), u32::from(variant))
                }) && let Some(actor) = self.actors.get_mut(id)
                {
                    actor.face.eye_move_raw = Some(*raw);
                }
            }
            Event::Speaker {
                speaker,
                previous,
                action,
                mode,
                ..
            } => {
                let tick = self.tick;
                self.messages.bustup.speaker_modes[usize::from(*mode & 3)] += 1;

                if let Some(index) = *previous
                    && let Some(character) = self.talk.speakers.get(index).copied()
                    && let Some((slot, _)) = self.messages.bustup.search(character)
                {
                    let delay = self
                        .talk
                        .snapshot
                        .portraits
                        .get(index)
                        .map_or(0u16, |state| state.release_count);

                    if delay != crate::message::bustup::RELEASE_COUNT_NEVER {
                        self.messages.bustup.erase_start(
                            slot,
                            f32::from(delay),
                            crate::message::bustup::DEFAULT_FADE_FRAMES,
                        );
                    }
                }
                if let Some(crate::message::talk::BustupAction::Create { parameter }) = action
                    && let Some(index) = *speaker
                    && let Some(character) = self.talk.speakers.get(index).copied()
                {
                    let slot = self.bustup_slot(*parameter, index, 0x0E);

                    let clone = if self.messages.bustup.search(character).is_none() {
                        self.attach_bustup_clone(character, slot, 0, random.as_deref_mut())
                    } else {
                        None
                    };
                    self.messages.bustup.disp(
                        tick,
                        character,
                        slot,
                        1,
                        0,
                        crate::message::bustup::DEFAULT_FADE_FRAMES,
                        0x0030_F990,
                        clone,
                    );
                }
                self.drain_bustup_clones();
            }
            Event::BustupVisibility {
                speaker,
                mode,
                action,
            } => {
                let Some(index) = *speaker else {
                    return;
                };
                let Some(character) = self.talk.speakers.get(index).copied() else {
                    return;
                };
                let tick = self.tick;
                match action {
                    crate::message::talk::BustupAction::Release => {
                        let delay = self
                            .talk
                            .snapshot
                            .portraits
                            .get(index)
                            .map_or(0u16, |state| state.release_count);
                        if delay != crate::message::bustup::RELEASE_COUNT_NEVER
                            && let Some((slot, _)) = self.messages.bustup.search(character)
                        {
                            self.messages.bustup.erase_start(
                                slot,
                                f32::from(delay),
                                crate::message::bustup::DEFAULT_FADE_FRAMES,
                            );
                        }
                    }
                    crate::message::talk::BustupAction::Create { parameter } => {
                        let slot = self.bustup_slot(*parameter, index, 0x89);
                        let clone = if self.messages.bustup.search(character).is_none() {
                            self.attach_bustup_clone(character, slot, 0, random.as_deref_mut())
                        } else {
                            None
                        };
                        self.messages.bustup.disp(
                            tick,
                            character,
                            slot,
                            1,
                            0,
                            crate::message::bustup::DEFAULT_FADE_FRAMES,
                            0x0030_F990,
                            clone,
                        );
                        self.drain_bustup_clones();
                    }
                    crate::message::talk::BustupAction::None => {
                        let mode = *mode;
                        self.note_once_dynamic(
                            format!("session.bustup.mode:{mode}"),
                            "session.bustup.mode_unhandled",
                            format!(
                                "portrait visibility mode {mode} falls off the switch and does nothing"
                            ),
                            Some(0x89),
                        );
                    }
                }
            }
            Event::ObiWindow { message } => {
                self.raise_obi(*message != 0x0C);
            }
            Event::SelectionRequested { offset, dispatch } => {
                self.note_once_dynamic(
                    format!("session.message.selection:{dispatch}"),
                    "session.message.selection",
                    format!(
                        "choice cursor / choice balloon (dispatch {dispatch}) at packet offset {offset} stops the stream"
                    ),
                    Some(0x89),
                );
            }
            Event::Jump { offset } => self.note_once(
                "session.message.jump_unowned",
                format!("message jump at packet offset {offset} unsupported; stream stops"),
                Some(0x89),
            ),
            _ => {}
        }
    }

    // -----------------------------------------------------------------------
    // The actor family
    // -----------------------------------------------------------------------

    pub(crate) fn move_tick_input(&self, id: ActorId) -> crate::movement::TickInput {
        let sync = self.frame_sync();
        let Some(actor) = self.actors.get(id) else {
            return crate::movement::TickInput {
                sync_count: sync,
                position: [0.0; 3],
                posture_yaw: 0.0,
                root_delta: [0.0; 3],
                collision_attribute: 0,
                idle_request: None,
                motion_switch_present: false,
            };
        };

        let idle_request = actor
            .animation_sets
            .iter()
            .enumerate()
            .find_map(|(slot, entry)| {
                let kind = (*entry)? >> crate::animation_driver::ANIM_KIND_SHIFT;
                matches!(kind, 1 | 3).then_some((slot, kind))
            })
            .map(|(slot, kind)| {
                let real = actor
                    .anim
                    .running()
                    .filter(|block| usize::from(block.slot) == slot)
                    .map_or(0, |block| (block.index & 0xff) as u8);
                crate::movement::idle_request_id((kind & 0xff) as u8, real)
            });
        crate::movement::TickInput {
            sync_count: sync,
            position: actor.placement.position.as_array(),

            posture_yaw: actor.rotate.target.yaw,
            root_delta: actor.animation.root_delta,
            collision_attribute: actor.floor.attribute,
            idle_request,

            motion_switch_present: true,
        }
    }

    fn ez_animation_unbilled(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        request: crate::complement::EzRequest,
    ) -> io::Result<()> {
        let executed = self.stats.requests_executed;
        let diagnosed = self.stats.requests_diagnosed;
        let family = family_index(self.current_family);
        let family_executed = self.stats.family_executed.get(family).copied().unwrap_or(0);
        let family_diagnosed = self
            .stats
            .family_diagnosed
            .get(family)
            .copied()
            .unwrap_or(0);
        let result = self.ez_animation(assets, id, request);
        self.stats.requests_executed = executed;
        self.stats.requests_diagnosed = diagnosed;
        if let Some(slot) = self.stats.family_executed.get_mut(family) {
            *slot = family_executed;
        }
        if let Some(slot) = self.stats.family_diagnosed.get_mut(family) {
            *slot = family_diagnosed;
        }
        result
    }

    pub(crate) fn request_ez_motion(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        motion: crate::movement::EzMotionRequest,
    ) -> io::Result<()> {
        let request = crate::complement::EzRequest {
            request: motion.request,
            flags: motion.flags,
            pending_blend: None,
            play_speed: motion.play_speed,
        };
        let before = self.animation.stats().ez_unresolved;
        self.ez_animation_unbilled(assets, id, request)?;
        if self.animation.stats().ez_unresolved != before
            && let Some(actor) = self.actors.get_mut(id)
        {
            actor.movement_motion_unresolved = true;
        }
        Ok(())
    }

    fn ez_animation(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        request: crate::complement::EzRequest,
    ) -> io::Result<()> {
        let Some(actor) = self.actors.get(id) else {
            self.diagnosed();
            return Ok(());
        };
        let kinds: Vec<u32> = actor
            .animation_sets
            .iter()
            .filter_map(|entry| entry.map(|set| set >> 10))
            .collect();
        let Some(file) = actor.file else {
            self.animation.record_ez(false);
            self.animation
                .note_ez_unresolved(id, request.request, 0, kinds);
            self.diagnosed();
            return Ok(());
        };
        let slots = actor.animation_sets;
        let running = actor.anim.running();
        let now_motion = running.and_then(|running| {
            let set = slots.get(usize::from(running.slot)).copied().flatten()?;
            let index = match set >> 10 {
                1 => running.index % 30,
                3 => running.index % 50,
                _ => return None,
            };
            u8::try_from(index).ok()
        });
        let Some(resolution) = assets.ez_motion(file.disk, request.request, 0, &slots)? else {
            if let Some(actor) = self.actors.get_mut(id) {
                actor.animation.motion_active_slot = 0;
            }
            self.animation.record_ez(false);
            self.animation
                .note_ez_unresolved(id, request.request, 0, kinds);
            self.diagnosed();
            return Ok(());
        };
        self.animation.record_ez(true);
        if let Some(actor) = self.actors.get_mut(id) {
            actor.animation.motion_active_slot = resolution.slot;
        }
        // The next-row read observes a row only when its motion byte is nonzero.
        // Both authored field and battle Ez tables contain no-request rows.
        if resolution.motion == 0 {
            if let Some(actor) = self.actors.get_mut(id) {
                actor.animation.field_lasting = None;
            }
            self.executed();
            return Ok(());
        }
        if (resolution.processor == crate::animation_driver::EzProcessor::Field
            && resolution.group <= 6
            && resolution.motion <= 7
            && now_motion.is_none_or(|now| now <= 11)
            && running
                .is_none_or(|running| running.slot != resolution.slot || running.index / 30 <= 6))
            || (resolution.processor == crate::animation_driver::EzProcessor::Battle
                && (1..=3).contains(&resolution.motion))
        {
            if let Some(actor) = self.actors.get_mut(id) {
                let previous = actor.animation.field_lasting;
                let pending = request.pending_blend.or_else(|| {
                    previous
                        .and_then(|old| old.pending_blend)
                        .or_else(|| (previous.is_none() && request.flags & 1 == 0).then_some(10.0))
                });
                actor.animation.field_lasting = Some(crate::animation_driver::FieldLasting {
                    resolution,
                    request,
                    pending_blend: pending,
                });
            }
            self.executed();
            return Ok(());
        }
        // Ez rows outside the bounded processor tables are kept as
        // an explicit unsupported form; never turn them into a direct clip.
        if self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict {
            return Err(crate::accuracy::UnsupportedBehavior::new(
                "AM05",
                format!(
                    "actor slot {} Ez request {} resolves to unsupported {:?} motion {} group {}",
                    id.index,
                    request.request,
                    resolution.processor,
                    resolution.motion,
                    resolution.group
                ),
                self.tick,
            )
            .into_error());
        }
        self.animation
            .note_ez_unresolved(id, request.request, resolution.group, kinds);
        self.diagnosed();
        Ok(())
    }
}

impl World {
    pub(crate) fn actor_particle_trees_stage(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<()> {
        // Retire first, so a package change frees its emitters before the new
        // tree asks for its own budget.
        let mut retire = Vec::new();
        for (index, owner) in self.actor_particle_owners.iter().enumerate() {
            let live = self.actors.get(owner.actor).is_some_and(|actor| {
                actor.data_attached
                    && actor.file.map(|file| file.disk) == Some(owner.disk)
                    && actor.modelling_selector == owner.selector
            });
            if !live {
                retire.push(index);
            }
        }
        for index in retire.into_iter().rev() {
            self.retire_actor_particle_tree_at(index)?;
        }
        // Then create, in actor-slot order, which is the order the character
        // manager attaches data in.
        let mut ids = std::mem::take(&mut self.stage_ids);
        ids.clear();
        for index in 0..crate::actors::ACTOR_SLOTS {
            if let Some(id) = self.actors.id_at_index(index) {
                ids.push(id);
            }
        }
        for id in &ids {
            if let Err(error) = self.ensure_actor_particle_tree(assets, *id) {
                self.stage_ids = ids;
                return Err(error);
            }
        }
        self.stage_ids = ids;
        Ok(())
    }

    /// The tree is created with the model handler, before animation and
    /// equipment attachment callbacks can query or emit its particles.
    fn ensure_actor_particle_tree(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
    ) -> io::Result<()> {
        let package = self.actors.get(actor).and_then(|entry| {
            entry.data_attached.then_some(())?;
            Some((entry.file?.disk, entry.modelling_selector))
        });
        // Also retire an imported stale generation occupying this actor slot.
        // A live handler with no readable package stays unknown.
        while let Some(index) = self.actor_particle_owners.iter().position(|owner| {
            owner.actor.index == actor.index
                && (owner.actor != actor || package != Some((owner.disk, owner.selector)))
        }) {
            self.retire_actor_particle_tree_at(index)?;
        }
        let Some((disk, selector)) = package else {
            return Ok(());
        };
        if !self
            .actor_particle_owners
            .iter()
            .any(|owner| owner.actor == actor)
        {
            self.install_actor_particle_tree(assets, actor, disk, selector)?;
        }
        Ok(())
    }

    /// Destroys the handler and its own effect tree synchronously.
    fn retire_actor_particle_tree(&mut self, actor: ActorId) -> io::Result<()> {
        while let Some(index) = self
            .actor_particle_owners
            .iter()
            .position(|owner| owner.actor == actor)
        {
            self.retire_actor_particle_tree_at(index)?;
        }
        Ok(())
    }

    fn retire_actor_particle_tree_at(&mut self, index: usize) -> io::Result<()> {
        let emitters = self.actor_particle_owners[index].emitters.clone();
        if !emitters.is_empty() {
            self.retire_particle_emitters(&emitters, index)?;
        }
        self.actor_particle_owners.remove(index);
        Ok(())
    }

    fn record_empty_actor_particle_tree(
        &mut self,
        actor: ActorId,
        disk: DiskIndex,
        selector: Option<u8>,
        refused: bool,
    ) {
        self.actor_particle_owners.push(ActorParticleOwner {
            actor,
            disk,
            selector,
            pack: None,
            particle_tree_refused: refused,
            emitters: Vec::new(),
            names: Vec::new(),
            skeleton: None,
            track_nodes: Vec::new(),
            track_clip: None,
            particle_pose_sample: u64::MAX,
            drives: Vec::new(),
        });
    }

    /// Ask the provider for one package's effect tree and, when it has one,
    /// build its emitters, engines and node hierarchy.
    fn install_actor_particle_tree(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        disk: DiskIndex,
        selector: Option<u8>,
    ) -> io::Result<()> {
        let pack = match assets.actor_particle_pack(disk, selector) {
            Ok(pack) => pack,
            Err(error) => {
                let refusal = error
                    .get_ref()
                    .and_then(|error| error.downcast_ref::<MapParticleRefusal>())
                    .copied();
                let Some(refusal) = refusal else {
                    return Err(error);
                };
                self.note_once_dynamic(
                    format!(
                        "session.particles.actor_unsupported_tree:{}:{selector:?}",
                        disk.0
                    ),
                    "session.particles.actor_unsupported_tree",
                    format!(
                        "actor package disk {} selector {selector:?}: {refusal}; actor effect tree refused",
                        disk.0
                    ),
                    Some(0x38),
                );
                // Record the ask so the package is not decoded again per Run.
                self.record_empty_actor_particle_tree(actor, disk, selector, true);
                return Ok(());
            }
        };
        let Some(pack) = pack else {
            self.record_empty_actor_particle_tree(actor, disk, selector, false);
            return Ok(());
        };
        if self
            .particles
            .emitters
            .len()
            .saturating_add(pack.tree.len())
            > self.limits.particle_emitters
        {
            self.note_once(
                "session.particles.actor_emitter_budget",
                format!(
                    "actor effect tree exceeds WorldLimits::particle_emitters ({}); create tree refused",
                    self.limits.particle_emitters
                ),
                Some(0x38),
            );
            self.record_empty_actor_particle_tree(actor, disk, selector, true);
            return Ok(());
        }
        let pool_slots = self
            .particles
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
            self.note_once(
                "session.particles.actor_pool_budget",
                "actor effect tree exceeds WorldLimits::particle_sprites; create particles refused"
                    .to_owned(),
                Some(0x38),
            );
            self.record_empty_actor_particle_tree(actor, disk, selector, true);
            return Ok(());
        }
        let (names, channels, parents, _) = crate::particles::tree::hierarchy(&pack.package)?;
        let camera_sources = particle_frames::camera_sources(&pack, &names, &channels, &parents)?;
        let emitters = self.particles.add_tree(&pack.tree)?;
        self.subsystems.particle_emitters = self
            .subsystems
            .particle_emitters
            .saturating_add(emitters.len() as u64);
        for note in &pack.diagnostics {
            self.note_once_dynamic(
                format!("session.particles.actor:{}:{note}", pack.source_address),
                "session.particles.actor",
                note.clone(),
                Some(0x38),
            );
        }
        let skeleton =
            crate::dynamics::Skeleton::new(&channels, &parents, crate::dynamics::IDENTITY)?;
        if let Some(entry) = self.actors.get_mut(actor) {
            entry
                .billboards
                .register_particle_sources(camera_sources, entry.animation.pose.sample_serial());
        }
        self.actor_particle_owners.push(ActorParticleOwner {
            actor,
            disk,
            selector,
            pack: Some(pack),
            particle_tree_refused: false,
            emitters,
            names,
            skeleton: Some(Box::new(skeleton)),
            track_nodes: Vec::new(),
            track_clip: None,
            particle_pose_sample: u64::MAX,
            drives: Vec::new(),
        });
        Ok(())
    }

    fn validate_particle_retirement(
        &self,
        emitters: &[usize],
        retiring_actor: usize,
    ) -> io::Result<Vec<Option<usize>>> {
        // Validate every external owner before remove_tree mutates the pools.
        // A failed teardown must retain the old owner so retry cannot leak it
        // or qualify a second tree beside its orphaned emitters.
        let mut removed = vec![false; self.particles.emitters.len()];
        for emitter in emitters {
            let Some(entry) = removed.get_mut(*emitter) else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "particle teardown has an invalid emitter index",
                ));
            };
            if *entry {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "particle teardown has duplicate emitter indices",
                ));
            }
            *entry = true;
        }
        let mut next = 0;
        let mapping: Vec<_> = removed
            .iter()
            .map(|removed| {
                if *removed {
                    None
                } else {
                    let index = next;
                    next += 1;
                    Some(index)
                }
            })
            .collect();
        let remap = |index: usize| -> io::Result<usize> {
            mapping
                .get(index)
                .copied()
                .flatten()
                .ok_or_else(|| io::Error::other("particle teardown lost an emitter owner"))
        };
        for owner in &self.particle_owners {
            if !emitters.contains(&owner.emitter) {
                remap(owner.emitter)?;
            }
        }
        if let Some(owner) = self.map_particle_owner.as_ref() {
            for emitter in &owner.emitters {
                remap(*emitter)?;
            }
        }
        for (index, owner) in self.actor_particle_owners.iter().enumerate() {
            if index != retiring_actor {
                for emitter in &owner.emitters {
                    remap(*emitter)?;
                }
            }
        }
        self.particles.validate_remove_tree(emitters)?;
        Ok(mapping)
    }

    fn retire_particle_emitters(
        &mut self,
        emitters: &[usize],
        retiring_actor: usize,
    ) -> io::Result<()> {
        let mapping = self.validate_particle_retirement(emitters, retiring_actor)?;
        let remap = |index: usize| -> io::Result<usize> {
            mapping
                .get(index)
                .copied()
                .flatten()
                .ok_or_else(|| io::Error::other("particle teardown lost an emitter owner"))
        };
        self.particles.remove_tree(emitters)?;
        // Command 0x38 tags belong to the destroyed emitter. Only surviving
        // tags participate in the compaction of actor and map tree indices.
        self.particle_owners
            .retain(|owner| !emitters.contains(&owner.emitter));
        for owner in &mut self.particle_owners {
            owner.emitter = remap(owner.emitter)?;
        }
        if let Some(owner) = self.map_particle_owner.as_mut() {
            for emitter in &mut owner.emitters {
                *emitter = remap(*emitter)?;
            }
        }
        for (_, owner) in &mut self.staged_particle_owners {
            for emitter in &mut owner.emitters {
                *emitter = remap(*emitter)?;
            }
        }
        for (index, owner) in self.actor_particle_owners.iter_mut().enumerate() {
            if index == retiring_actor {
                continue;
            }
            for emitter in &mut owner.emitters {
                *emitter = remap(*emitter)?;
            }
        }
        Ok(())
    }

    pub(crate) fn actor_particle_frames(&mut self) {
        for index in 0..self.actor_particle_owners.len() {
            self.actor_particle_frame(index);
        }
    }

    pub(crate) fn attached_placement_stage(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<()> {
        if !attach_fold_enabled() {
            return Ok(());
        }

        self.actors.run_display_manager();
        self.run_node_billboards();
        self.refresh_node_graphs();
        let mut pending: Vec<ActorId> = Vec::new();
        for index in 0..crate::actors::ACTOR_SLOTS {
            let Some(id) = self.actors.id_at_index(index) else {
                continue;
            };
            if self.actors.get(id).is_some_and(|actor| {
                matches!(
                    actor.attachment,
                    Some(
                        crate::placement::Attachment::CharacterBone { .. }
                            | crate::placement::Attachment::BackgroundRoot { .. }
                    )
                )
            }) {
                pending.push(id);
            }
        }
        if pending.is_empty() {
            return Ok(());
        }
        let mut folded: Vec<ActorId> = Vec::new();
        while !pending.is_empty() {
            // A child is ready when its parent is not itself waiting to fold.
            let ready: Vec<ActorId> = pending
                .iter()
                .copied()
                .filter(|id| {
                    let parent = self.attach_parent(*id);
                    parent.is_none_or(|parent| !pending.contains(&parent))
                })
                .collect();
            if ready.is_empty() {
                for id in pending.drain(..) {
                    self.note_once_dynamic(
                        format!("session.placement.attach_cycle:{}", id.index),
                        "session.placement.attach_cycle",
                        format!(
                            "actor slot {} is in an opcode 0x26 parent cycle; local placement kept",
                            id.index
                        ),
                        Some(0x26),
                    );
                }
                break;
            }
            for id in &ready {
                self.fold_attached_placement(assets, *id)?;
                folded.push(*id);
            }
            pending.retain(|id| !ready.contains(id));
        }
        self.subsystems.attached_placements = folded.len() as u64;
        Ok(())
    }

    fn run_node_billboards(&mut self) {
        let Some(camera) = self.camera_system.frame.map(|frame| frame.world) else {
            return;
        };
        for actor in self.actors.iter_mut() {
            // The billboard manager's priority is 0x6000B000: the character
            // run needs the handler attached and drawn (mask 0x40000000) and
            // the character not clipped out unless it has a clone chain
            // (0x20000000). It runs halted.
            if actor.render.drawn(actor.data_attached)
                && !actor.clip_out_skips_managers()
                && actor.specified_camera.is_none()
            {
                actor
                    .billboards
                    .run(&camera, &actor.animation.pose, &mut actor.overrides);
            }
        }
    }

    pub(crate) fn refresh_node_graphs(&mut self) {
        self.attach_graphs.retain(|graph| {
            self.actors.get(graph.actor).is_some_and(|actor| {
                actor.data_attached
                    && actor.file.map(|file| file.disk) == Some(graph.disk)
                    && actor.modelling_selector == graph.selector
            })
        });
        for graph in &mut self.attach_graphs {
            graph.posed_this_run = false;
        }
    }

    fn attach_parent(&self, id: ActorId) -> Option<ActorId> {
        match self.actors.get(id)?.attachment {
            Some(crate::placement::Attachment::CharacterBone { parent, .. }) => {
                self.actors.get(parent).map(|actor| actor.id)
            }
            _ => None,
        }
    }

    fn fold_attached_placement(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
    ) -> io::Result<()> {
        if let Some(crate::placement::Attachment::BackgroundRoot {
            name,
            mut transform,
        }) = self.actors.get(id).and_then(|actor| actor.attachment)
        {
            let Some(map) = self.map.data_map() else {
                return Ok(());
            };
            let Some(node) = assets.background_node_matrix(
                map,
                &name,
                self.map.animation.evaluated_frame(),
                self.map.background_phase()?,
                &self.map.object_animation.frames,
                &mut self.map.background_pose,
            )?
            else {
                return Ok(());
            };
            let actor = self.actors.get_mut(id).unwrap();
            if transform.keep_world && !transform.resolved {
                transform.local =
                    crate::placement::Placement::from_matrix(&crate::dynamics::multiply(
                        &crate::dynamics::inverse_rotate(&node),
                        &actor.placement.matrix(),
                    ));
                transform.keep_world = false;
            }
            transform.world = crate::placement::Placement::from_matrix(&crate::dynamics::multiply(
                &node,
                &transform.local.matrix(),
            ));
            transform.resolved = true;
            actor.placement = transform.world;
            actor.attachment =
                Some(crate::placement::Attachment::BackgroundRoot { name, transform });
            actor.run_display_matrix();
            return Ok(());
        }
        let Some((parent, bone, transform, published)) =
            self.actors
                .get(id)
                .and_then(|actor| match actor.attachment {
                    Some(crate::placement::Attachment::CharacterBone {
                        parent,
                        bone,
                        transform,
                    }) => Some((parent, bone, transform, actor.placement)),
                    _ => None,
                })
        else {
            return Ok(());
        };
        let node = match self.attachment_parent_matrix(assets, parent, &bone)? {
            AttachNode::Resolved(node) => node,

            AttachNode::NameAbsent => return Ok(()),
            AttachNode::NotSearchable => return Ok(()),
        };

        let mut local = transform.local;
        let mut keep_world = transform.keep_world;
        let rebased = keep_world && !transform.resolved;
        if rebased {
            // Attaching to a parent rebases the initial local pose through the
            // target's own matrix. Later inheritance still uses its world
            // matrix above. The matrix build runs on the target itself: a bare
            // handler remakes its dirty PRS, a named node keeps what was last
            // made.
            let named = bone.iter().any(|byte| *byte != 0);
            let render_node =
                match self.attach_node_matrix_with_pivot(assets, parent, &bone, true, named)? {
                    AttachNode::Resolved(node) => node,
                    AttachNode::NameAbsent | AttachNode::NotSearchable => return Ok(()),
                };
            let inverse = crate::dynamics::inverse_rotate(&render_node);
            local = crate::placement::Placement::from_matrix(&crate::dynamics::multiply(
                &inverse,
                &published.matrix(),
            ));
            keep_world = false;
        }
        let world = crate::placement::Placement::from_matrix(&crate::dynamics::multiply(
            &node,
            &local.matrix(),
        ));
        if let Some(actor) = self.actors.get_mut(id) {
            actor.placement = world;
            actor.attachment = Some(crate::placement::Attachment::CharacterBone {
                parent,
                bone,
                transform: crate::placement::AttachedTransform {
                    local,
                    world,
                    resolved: true,
                    keep_world,
                },
            });
            // Attaching to a parent writes the rebased rotation straight into
            // the handler; an idle rotate class must not replace it with the
            // posture it held before the attach.
            if rebased {
                actor.rotate.set_chara_posture(local.posture);
            }

            actor.run_display_matrix();
        }
        Ok(())
    }

    fn attach_node_matrix(
        &mut self,
        assets: &mut dyn EventAssets,
        parent: ActorId,
        bone: &[u8; 16],
    ) -> io::Result<AttachNode> {
        self.attach_node_matrix_with_pivot(assets, parent, bone, true, false)
    }

    fn attachment_parent_matrix(
        &mut self,
        assets: &mut dyn EventAssets,
        parent: ActorId,
        bone: &[u8; 16],
    ) -> io::Result<AttachNode> {
        // A hierarchy matrix build reads the parent's world matrix, while
        // camera/node world readers keep the named object's own pivot matrix.
        self.attach_node_matrix_with_pivot(assets, parent, bone, false, true)
    }

    /// The handler world matrix a plain matrix-build reader finds on a parent
    /// that no manager remakes this Run, or `None` when one does. A parent is
    /// remade only while its made flag is clear. Every character-manager
    /// dispatch mask needs bit 30, set only for a model without no-render, and
    /// bit 28 (halt clear). So a model-less, no-render or halted parent keeps
    /// what it last made, while character placement only dirties its PRS. A
    /// model-less handler is made once, by the first child matrix build that
    /// finds the made flag clear, from the PRS it has then.
    ///
    /// So a hidden, dirty handler still at identity carries a visible child on
    /// its hand node at the identity offset, and model-less characters are made
    /// only when a child hangs from them.
    fn made_parent_root(&mut self, parent: ActorId) -> Option<crate::dynamics::Matrix> {
        let actor = self.actors.get(parent)?;
        if actor.display_manager_runs() {
            return None;
        }
        if let Some(made) = actor.handler_made {
            return Some(made);
        }
        let made = if actor.data_attached {
            // A model gets its make when it attaches; one set up without
            // that keeps the handler matrix `display_world` holds.
            actor.hierarchy_root()
        } else {
            actor.world_matrix()
        };
        self.actors.get_mut(parent)?.handler_made = Some(made);
        Some(made)
    }

    fn attach_node_matrix_with_pivot(
        &mut self,
        assets: &mut dyn EventAssets,
        parent: ActorId,
        bone: &[u8; 16],
        include_pivot: bool,
        made: bool,
    ) -> io::Result<AttachNode> {
        // The extended matrix build refreshes dirty ancestors before reading
        // the node, even before this Run's later attached-placement fold.
        // Character placement writes model PRS while hidden, too; the
        // extended build follows those dirty ancestors, not display_world. A
        // plain matrix-build reader (`made`) takes what a model-less or
        // no-render parent last made instead. A model-less parent has no SSF
        // to search, so only its bare handler links.
        let named = bone.iter().any(|byte| *byte != 0);
        let model_less = self
            .actors
            .get(parent)
            .is_some_and(|actor| !actor.data_attached);
        let made_root = if made && !(named && model_less) {
            self.made_parent_root(parent)
        } else {
            None
        };
        let root = match made_root {
            Some(root) => root,
            None => {
                let Some(root) = self.position_character_matrix(
                    assets,
                    parent,
                    crate::commands::actor_semantics::NodeName::None,
                    &mut Vec::new(),
                )?
                else {
                    return Ok(AttachNode::NotSearchable);
                };
                root
            }
        };
        if bone.iter().all(|byte| *byte == 0) {
            return Ok(AttachNode::Resolved(root));
        }
        let Some(index) = self.attach_graph(assets, parent)? else {
            return Ok(AttachNode::NotSearchable);
        };
        let Some(node) = self.attach_graphs.get(index).and_then(|graph| {
            graph
                .names
                .iter()
                .position(|name| name == bone && name[0] != 0)
        }) else {
            let name =
                String::from_utf8_lossy(&bone[..bone.iter().position(|b| *b == 0).unwrap_or(16)])
                    .into_owned();
            self.note_once_dynamic(
                format!("session.placement.attach_node_unresolved:{name}"),
                "session.placement.attach_node_unresolved",
                format!(
                    "opcode 0x26 parent node {name:?} not found; child keeps its local placement"
                ),
                Some(0x26),
            );
            return Ok(AttachNode::NameAbsent);
        };
        self.attach_graphs[index].posed_this_run = false;
        self.pose_attach_graph(index, root)?;
        self.turn_attach_graph_head(index);
        let answer = self
            .attach_graphs
            .get_mut(index)
            .and_then(|graph| graph.skeleton.as_mut())
            .map(|skeleton| {
                if include_pivot {
                    skeleton.render_world(node)
                } else {
                    skeleton.world(node)
                }
            });
        // Later readers this Run pose the graph again: under their own root,
        // and unturned for the head-look stage's chain.
        self.attach_graphs[index].posed_this_run = false;

        // Host diagnostics only, like `LYCORIS_ANIMATION_PROBE`: read once and
        // never part of a Run's state, a report or a digest.
        static PROBE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *PROBE.get_or_init(|| std::env::var_os("LYCORIS_ATTACH_PROBE").is_some())
            && let Some(matrix) = answer
        {
            let graph = &self.attach_graphs[index];
            eprintln!(
                "ATTACHPROBE tick={} disk={} node={node}/{} bound={} root=({:.3},{:.3},{:.3}) \
                 world=({:.3},{:.3},{:.3})",
                self.tick,
                graph.disk.0,
                graph.names.len(),
                graph.track_nodes.iter().flatten().count(),
                root[0][3],
                root[1][3],
                root[2][3],
                matrix[0][3],
                matrix[1][3],
                matrix[2][3],
            );
        }
        // A graph with no skeleton was already refused by `attach_graph`, so a
        // `None` here is only a node index the skeleton does not hold.
        Ok(answer.map_or(AttachNode::NotSearchable, AttachNode::Resolved))
    }

    /// Command 0x54's script-dependent sources: the source-3 identity (an
    /// abstract character number) and default node name, the source-4
    /// background object and the source-5 stand. A source-4 miss leaves
    /// `destination` unset, the handler's -1 before the camera move.
    fn resolve_camera_move_source(
        &mut self,
        assets: &mut dyn EventAssets,
        request: &mut crate::camera_runtime::CameraRequest,
        mut script_values: Option<&mut crate::interpreter::ScriptValueAccess<'_>>,
    ) -> io::Result<()> {
        use crate::camera_runtime::{CameraRequest, MoveSourceNodeName, MoveSourceObject};
        let CameraRequest::MoveCamera {
            offset_mode,
            offset,
            destination,
            node,
            object,
            ..
        } = request
        else {
            return Ok(());
        };
        // Name mode 2 reads the script's object name while status bit 7 is
        // set, else null.
        let default_name = script_values.as_deref().and_then(|values| {
            let defaults = values.character_context().0;
            (defaults.status & 0x80 != 0).then_some(defaults.object_name)
        });
        let resolve_name = |name: &mut MoveSourceNodeName| {
            if *name == MoveSourceNodeName::ScriptObjectName {
                *name = default_name.map_or(
                    MoveSourceNodeName::CharacterRoot,
                    MoveSourceNodeName::Operand,
                );
            }
        };
        // Here and in the two copies below: offset mode 2 rotates the
        // offset by the source's matrix rows.
        let rotate = |offset: &mut Option<[f32; 3]>, matrix: &crate::dynamics::Matrix| {
            if let Some(values) = offset.as_mut() {
                *values = crate::dynamics::transform_direction(matrix, *values);
            }
        };
        if let Some(node) = node.as_mut() {
            resolve_name(&mut node.name);
            let packed = node
                .character
                .map_or((0, 0), |(number, variant)| (number as u16, variant as u16));
            let (number, variant) = self.resolve_script_capture_target(
                packed,
                script_values
                    .as_deref()
                    .map(|values| values.character_context()),
            )?;
            node.character = Some((u32::from(number), u32::from(variant)));
            return Ok(());
        }
        match object {
            Some(MoveSourceObject::MapObject(name)) => {
                resolve_name(name);
                let mut search = [0u8; 16];
                match *name {
                    MoveSourceNodeName::Operand(bytes) => search = bytes,
                    _ => search[..4].copy_from_slice(b"Root"),
                }
                // No attached background handler answers null.
                let Some(map) = self.map.data_map() else {
                    return Ok(());
                };
                let matrix = assets.background_node_matrix(
                    map,
                    &search,
                    self.map.animation.evaluated_frame(),
                    self.map.background_phase()?,
                    &self.map.object_animation.frames,
                    &mut self.map.background_pose,
                )?;
                let Some(matrix) = matrix else {
                    let end = search.iter().position(|byte| *byte == 0).unwrap_or(16);
                    let label = String::from_utf8_lossy(&search[..end]).into_owned();
                    self.note_once_dynamic(
                        format!("session.camera.move_source_object:{map}:{label}"),
                        "session.camera.move_source_object",
                        format!(
                            "opcode 0x54 source selector 4: background object {label:?} of map {map} not found; no move"
                        ),
                        Some(0x54),
                    );
                    return Ok(());
                };
                if *offset_mode == 2 {
                    rotate(offset, &matrix);
                }
                *destination = Some([matrix[0][3], matrix[1][3], matrix[2][3]]);
            }
            Some(MoveSourceObject::Stand(code)) => {
                let code = *code;
                let pose = self.stand_pose(assets, code, 0x54, script_values.as_deref_mut())?;
                // A refused lookup zeroes both the position and the
                // rotation, and the move still runs.
                let (position, rotation) =
                    pose.map_or(([0.0; 3], [0.0; 3]), |pose| (pose.authored, pose.rotation));
                if *offset_mode == 2 {
                    // Quaternion from Euler, then the matrix rows.
                    let quaternion = crate::particles::frame::euler_quaternion(rotation)?;
                    rotate(
                        offset,
                        &crate::dynamics::quaternion_rows(quaternion, [0.0; 3]),
                    );
                }
                *destination = Some(position);
            }
            _ => {}
        }
        Ok(())
    }

    pub fn resolve_camera_node(
        &mut self,
        assets: &mut dyn EventAssets,
        request: &mut crate::camera_runtime::CameraRequest,
    ) -> io::Result<()> {
        use crate::camera_runtime::{CameraRequest, MoveSourceNodeName};
        let (node, offset_mode) = match &*request {
            CameraRequest::MoveCamera {
                node: Some(node),
                offset_mode,
                ..
            } => (*node, *offset_mode),
            _ => return Ok(()),
        };

        let (raw_number, variant) = node.character.unwrap_or((
            u32::from(self.slot_defaults.0),
            u32::from(self.slot_defaults.1),
        ));
        let number = u32::from(camera::resolve_capture_character(
            u16::try_from(raw_number).unwrap_or(u16::MAX),
            self.policy.current_character,
        ));
        let Some(id) = self
            .actors
            .iter()
            .find(|actor| actor.number == number && actor.packed & 0xFF == variant & 0xFF)
            .map(|actor| actor.id)
        else {
            self.note_once_dynamic(
                format!("session.camera.move_source_character:{number}"),
                "session.camera.move_source_character",
                format!(
                    "opcode 0x54 source selector 3: character {number} variant {variant} not live; no destination posed"
                ),
                Some(0x54),
            );
            return Ok(());
        };
        let bone = match node.name {
            MoveSourceNodeName::Operand(bytes) => bytes,
            MoveSourceNodeName::CharacterRoot => [0u8; 16],
            // Command 0x54: name mode 2 is the script's object name while the
            // script status bit 7 is set, else null (the root).
            // `resolve_camera_move_source` makes that choice for every script
            // request, so only a caller that skipped it arrives here.
            MoveSourceNodeName::ScriptObjectName => {
                self.note_once(
                    "session.camera.move_source_script_name",
                    "opcode 0x54 source selector 3 with (flags >> 1) & 3 == 2: object-name node not searched"
                        .to_owned(),
                    Some(0x54),
                );
                return Ok(());
            }
        };
        let matrix = match self.attach_node_matrix(assets, id, &bone)? {
            AttachNode::Resolved(matrix) => matrix,
            AttachNode::NameAbsent | AttachNode::NotSearchable => {
                let name = String::from_utf8_lossy(
                    &bone[..bone.iter().position(|byte| *byte == 0).unwrap_or(16)],
                )
                .into_owned();
                self.note_once_dynamic(
                    format!("session.camera.move_source_node:{name}"),
                    "session.camera.move_source_node",
                    format!(
                        "opcode 0x54 source selector 3: node {name:?} of character {number} not found"
                    ),
                    Some(0x54),
                );
                return Ok(());
            }
        };
        if let CameraRequest::MoveCamera {
            offset,
            destination,
            ..
        } = request
        {
            if offset_mode == 2
                && let Some(values) = offset.as_mut()
            {
                let source = *values;
                for (lane, slot) in values.iter_mut().enumerate() {
                    *slot = matrix[lane][0] * source[0]
                        + matrix[lane][1] * source[1]
                        + matrix[lane][2] * source[2];
                }
            }
            *destination = Some([matrix[0][3], matrix[1][3], matrix[2][3]]);
        }
        Ok(())
    }

    /// The index of one parent's node graph, asking the provider once.
    fn attach_graph(
        &mut self,
        assets: &mut dyn EventAssets,
        parent: ActorId,
    ) -> io::Result<Option<usize>> {
        if let Some(index) = self
            .attach_graphs
            .iter()
            .position(|graph| graph.actor == parent)
        {
            return Ok(self.attach_graphs[index]
                .skeleton
                .is_some()
                .then_some(index));
        }
        let Some((disk, selector)) = self.actors.get(parent).and_then(|actor| {
            (actor.data_attached)
                .then(|| (actor.file.map(|file| file.disk), actor.modelling_selector))
        }) else {
            return Ok(None);
        };
        let Some(disk) = disk else { return Ok(None) };
        let answer = assets.actor_node_tree(disk, selector)?;
        let mut graph = AttachNodeGraph {
            actor: parent,
            disk,
            selector,
            names: Vec::new(),
            skeleton: None,
            track_nodes: Vec::new(),
            track_clip: None,
            posed_this_run: false,
        };
        if let Some(tree) = answer.as_ref() {
            let (names, channels, parents, _) = tree.as_ref();

            let mut channels = channels.clone();
            for node in &mut channels {
                if !node.scale.iter().any(|value| value.abs() > 1e-8) {
                    node.scale = [1.; 3];
                }
            }
            graph.skeleton = Some(Box::new(crate::dynamics::Skeleton::new(
                &channels,
                parents,
                crate::dynamics::IDENTITY,
            )?));
            graph.names = names.clone();
        } else {
            self.note_once_dynamic(
                format!("session.placement.attach_graph_unowned:{}", disk.0),
                "session.placement.attach_graph_unowned",
                format!(
                    "opcode 0x26 child bone: disk {} package has no node graph; child keeps its local placement",
                    disk.0
                ),
                Some(0x26),
            );
        }
        let index = self.attach_graphs.len();
        self.attach_graphs.push(graph);
        Ok(self.attach_graphs[index]
            .skeleton
            .is_some()
            .then_some(index))
    }

    /// Pose one parent's graph for this Run: the authored channels with the
    /// running clip's sampled rows written over them by track name, under the
    /// parent's own world matrix. The same walk
    /// [`World::actor_particle_frame`] performs, and once per Run however many
    /// children read the graph.
    fn pose_attach_graph(&mut self, index: usize, root: crate::dynamics::Matrix) -> io::Result<()> {
        if self
            .attach_graphs
            .get(index)
            .is_some_and(|graph| graph.posed_this_run)
        {
            return Ok(());
        }
        let Some(actor) = self
            .attach_graphs
            .get(index)
            .and_then(|graph| self.actors.get(graph.actor))
        else {
            return Ok(());
        };
        let clip = actor.animation.clip;
        let pose_len = actor.animation.pose.len();
        {
            let names: &[[u8; crate::animation_driver::TRACK_NAME_BYTES]] =
                &self.attach_graphs[index].names;
            let rebind = self.attach_graphs[index].track_clip != clip
                || self.attach_graphs[index].track_nodes.len() != pose_len;
            if rebind {
                let mut bound = Vec::with_capacity(pose_len);
                for track in 0..pose_len {
                    let name = actor.animation.pose.raw_name(track);
                    bound.push(
                        names
                            .iter()
                            .position(|candidate| *candidate == name && candidate[0] != 0)
                            .and_then(|node| u32::try_from(node).ok()),
                    );
                }
                let graph = &mut self.attach_graphs[index];
                graph.track_nodes = bound;
                graph.track_clip = clip;
            }
        }
        let Some(graph) = self.attach_graphs.get_mut(index) else {
            return Ok(());
        };
        let Some(skeleton) = graph.skeleton.as_mut() else {
            return Ok(());
        };
        let Some(actor) = self.actors.get(graph.actor) else {
            return Ok(());
        };

        let locked_root = actor
            .animation
            .root_track()
            .and_then(|track| graph.track_nodes.get(track))
            .and_then(|node| *node);
        skeleton.begin_input(root);
        let retained_layout = actor.animation.applied.len() == graph.names.len()
            && graph
                .names
                .iter()
                .enumerate()
                .all(|(node, name)| actor.animation.applied.raw_name(node) == Some(*name));
        // A matching kept snapshot already contains the exact bound node
        // writes. Rebinding those rows by name would also drive the wrong
        // first occurrence when the model contains duplicate names.
        for (track, node) in graph
            .track_nodes
            .iter()
            .enumerate()
            .filter(|_| !retained_layout)
        {
            let Some(node) = *node else { continue };
            let Some(row) = actor.animation.pose.row(track) else {
                continue;
            };
            if actor.animation.is_motion_proxy_track(track) {
                continue;
            }
            let node = node as usize;
            if let Some(position) = row.position {
                skeleton.input_position(node, position, locked_root);
            }
            for (axis, lane) in row.position_axis.iter().enumerate() {
                if let Some(value) = *lane {
                    skeleton.input_position_axis(node, axis, value, locked_root);
                }
            }
            if let Some(rotation) = row.rotation {
                skeleton.input_rotation(node, rotation);
            }
            if let Some(scale) = row.scale {
                skeleton.input_scale(node, scale);
            }
        }

        for node in 0..skeleton.nodes() {
            if actor.animation.applied.raw_name(node) != graph.names.get(node).copied() {
                continue;
            }
            if let Some(local) = actor
                .animation
                .applied
                .point(node)
                .filter(|local| local.stamped)
            {
                skeleton.input_position(node, local.position, locked_root);
                skeleton.input_rotation(node, local.rotation);
                skeleton.input_scale(node, local.scale);
            }
        }

        let mut parents = None;
        for (node, name, candidates) in actor.animation.applied.link_candidates() {
            if graph.names.get(node) != Some(&name) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "attachment link target differs from model node",
                ));
            }
            let parent = candidates.iter().rev().find_map(|candidate| {
                graph.names.iter().position(|name| {
                    name[0] != 0 && crate::animation_colour::native_name_equal(name, candidate)
                })
            });
            if let Some(parent) = parent
                && skeleton.parent(node) != Some(parent as u32)
            {
                parents.get_or_insert_with(|| {
                    (0..skeleton.nodes())
                        .map(|index| skeleton.parent(index))
                        .collect::<Vec<_>>()
                })[node] = Some(parent as u32);
            }
        }
        if let Some(parents) = parents {
            skeleton.set_parents(&parents)?;
        }
        skeleton.commit_input();
        for billboard in actor.billboards.rotations() {
            if let Ok(node) = usize::try_from(billboard.node) {
                skeleton.set_rotation(node, billboard.rotation);
            }
        }
        graph.posed_this_run = true;
        Ok(())
    }

    /// Inverse kinematics writes the turned LOOK chain into the character's
    /// hierarchy, so a character hung below it, a sword in the hand, follows
    /// the turned body. The renderer turns the drawn body the same way
    /// (`published.rs`); this is that solve on the attach graph's pose. The
    /// head-look stage reads its own chain from the unturned pose, so the
    /// caller re-poses the graph for later readers.
    fn turn_attach_graph_head(&mut self, index: usize) {
        use crate::head_look::{ChainJoint, HeadLookOutput, MAX_JOINTS};
        let Some(graph) = self.attach_graphs.get_mut(index) else {
            return;
        };
        let Some(actor) = self.actors.get(graph.actor) else {
            return;
        };
        let look_name = look_bone_name();
        let Some(look) = graph
            .names
            .iter()
            .position(|name| *name == look_name && name[0] != 0)
        else {
            return;
        };
        let Some(skeleton) = graph.skeleton.as_mut() else {
            return;
        };
        if actor.clone_of.is_some() {
            // A clone carries its master's solved rotations, nearest first.
            let mut node = skeleton.parent(look);
            for joint in actor.head_look_output.joints() {
                let Some(current) = node else { break };
                skeleton.set_rotation(current as usize, joint.rotation);
                node = skeleton.parent(current as usize);
            }
            return;
        }
        if actor.head_look.flags & crate::head_look::flags::IK_ENABLED == 0 {
            return;
        }
        let Some(attributes) = actor.look_attributes else {
            return;
        };
        let mut chain = [ChainJoint {
            node: 0,
            rotation: [0., 0., 0., 1.],
        }; MAX_JOINTS];
        let mut length = 0usize;
        let mut node = skeleton.parent(look);
        while length < usize::from(attributes.joints).min(MAX_JOINTS) {
            let Some(current) = node else { break };
            chain[length] = ChainJoint {
                node: current,
                rotation: skeleton.node_rotation(current as usize),
            };
            length += 1;
            node = skeleton.parent(current as usize);
        }
        let mut output = HeadLookOutput::new();
        // The head-look stage notes a refused solve; the pose stays unturned.
        if crate::head_look::solve_chain(
            actor.head_look.current,
            &attributes,
            &chain[..length],
            &mut output,
        )
        .is_err()
        {
            return;
        }
        for joint in output.joints() {
            skeleton.set_rotation(joint.node as usize, joint.rotation);
        }
    }

    // -----------------------------------------------------------------------
    // r_chrcapture.cpp — the node reads the head-look capture performs
    // -----------------------------------------------------------------------

    fn actor_node_index(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        name: &[u8; crate::animation_driver::TRACK_NAME_BYTES],
    ) -> io::Result<Option<(usize, usize, crate::dynamics::Matrix)>> {
        // Capture reads the handler's own matrix, body slope included.
        let Some(root) = self.actors.get(actor).map(|entry| {
            entry
                .animation
                .applied
                .scale_runtime_root(entry.world_matrix())
        }) else {
            return Ok(None);
        };
        let Some(index) = self.attach_graph(assets, actor)? else {
            return Ok(None);
        };
        let Some(node) = self.attach_graphs.get(index).and_then(|graph| {
            graph
                .names
                .iter()
                .position(|candidate| candidate == name && candidate[0] != 0)
        }) else {
            return Ok(None);
        };
        // Its extended matrix build remakes a handler no manager runs, too.
        if let Some(entry) = self.actors.get_mut(actor)
            && !entry.display_manager_runs()
        {
            entry.handler_made = Some(root);
        }
        Ok(Some((index, node, root)))
    }

    pub(crate) fn actor_node_matrix(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        name: &[u8; crate::animation_driver::TRACK_NAME_BYTES],
    ) -> io::Result<Option<crate::dynamics::Matrix>> {
        let Some((index, node, root)) = self.actor_node_index(assets, actor, name)? else {
            return Ok(None);
        };
        self.pose_attach_graph(index, root)?;
        Ok(self
            .attach_graphs
            .get_mut(index)
            .and_then(|graph| graph.skeleton.as_mut())
            .map(|skeleton| skeleton.render_world(node)))
    }

    pub(crate) fn actor_look_chain(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        joints: u8,
        out: &mut [crate::head_look::ChainJoint; crate::head_look::MAX_JOINTS],
    ) -> io::Result<usize> {
        if joints == 0 {
            return Ok(0);
        }
        let name = look_bone_name();
        let Some((index, look, root)) = self.actor_node_index(assets, actor, &name)? else {
            return Ok(0);
        };
        self.pose_attach_graph(index, root)?;
        let Some(skeleton) = self
            .attach_graphs
            .get_mut(index)
            .and_then(|graph| graph.skeleton.as_mut())
        else {
            return Ok(0);
        };
        let mut length = 0usize;
        let mut node = skeleton.parent(look);
        while length < usize::from(joints) {
            let Some(current) = node else { break };
            let current = current as usize;
            let Some(slot) = out.get_mut(length) else {
                break;
            };
            *slot = crate::head_look::ChainJoint {
                node: current as u32,
                rotation: skeleton.node_rotation(current),
            };
            length += 1;
            node = skeleton.parent(current);
        }
        Ok(length)
    }

    fn actor_particle_frame(&mut self, index: usize) {
        let Some(owner) = self.actor_particle_owners.get(index) else {
            return;
        };
        if owner.emitters.is_empty() || owner.skeleton.is_none() {
            return;
        }
        let actor = owner.actor;
        let Some(entry) = self.actors.get(actor) else {
            return;
        };
        // Node emitters hang under the handler, whose own matrix carries the
        // slope.
        let root = entry
            .animation
            .applied
            .scale_runtime_root(entry.world_matrix());
        let clip = entry.animation.clip;
        let pose_len = entry.animation.pose.len();
        // The track binding, rebuilt only when the running clip changes, which
        // is exactly `DynamicsRig::bind`'s rule.
        {
            let names: &[[u8; crate::animation_driver::TRACK_NAME_BYTES]] =
                &self.actor_particle_owners[index].names;
            let rebind = self.actor_particle_owners[index].track_clip != clip
                || self.actor_particle_owners[index].track_nodes.len() != pose_len;
            if rebind {
                let mut bound = Vec::with_capacity(pose_len);
                for track in 0..pose_len {
                    let name = entry.animation.pose.raw_name(track);
                    bound.push(
                        names
                            .iter()
                            .position(|candidate| *candidate == name && candidate[0] != 0)
                            .and_then(|node| u32::try_from(node).ok()),
                    );
                }
                let owner = &mut self.actor_particle_owners[index];
                owner.track_nodes = bound;
                owner.track_clip = clip;
            }
        }
        let Some(owner) = self.actor_particle_owners.get_mut(index) else {
            return;
        };
        let Some(skeleton) = owner.skeleton.as_mut() else {
            return;
        };
        let Some(actor_entry) = self.actors.get(actor) else {
            return;
        };
        let particle_pose_wrote =
            owner.particle_pose_sample != actor_entry.animation.pose.sample_serial();
        skeleton.begin_input(root);
        let retained_layout =
            actor_entry.animation.applied.len() == owner.names.len()
                && owner.names.iter().enumerate().all(|(node, name)| {
                    actor_entry.animation.applied.raw_name(node) == Some(*name)
                });
        for (track, node) in owner
            .track_nodes
            .iter()
            .enumerate()
            .filter(|_| !retained_layout)
        {
            let Some(node) = *node else { continue };
            let Some(row) = actor_entry.animation.pose.row(track) else {
                continue;
            };
            if actor_entry.animation.is_motion_proxy_track(track) {
                continue;
            }
            let node = node as usize;
            if let Some(position) = row.position {
                skeleton.input_position(node, position, None);
            }
            for (axis, lane) in row.position_axis.iter().enumerate() {
                if let Some(value) = *lane {
                    skeleton.input_position_axis(node, axis, value, None);
                }
            }
            if let Some(rotation) = row.rotation {
                skeleton.input_rotation(node, rotation);
            }
            if let Some(scale) = row.scale {
                skeleton.input_scale(node, scale);
            }
        }
        // Actual object setters and SAF writes share kept node fields,
        // exactly as the attachment graph. Track indices are not node indices.
        for node in 0..skeleton.nodes() {
            if actor_entry.animation.applied.raw_name(node) != owner.names.get(node).copied() {
                continue;
            }
            if let Some(local) = actor_entry
                .animation
                .applied
                .point(node)
                .filter(|local| local.stamped)
            {
                skeleton.input_position(node, local.position, None);
                skeleton.input_rotation(node, local.rotation);
                skeleton.input_scale(node, local.scale);
            }
        }
        skeleton.commit_input();

        for (node, rotation) in &actor_entry.overrides.rotation {
            skeleton.set_rotation(*node as usize, *rotation);
        }
        for billboard in actor_entry.billboards.rotations() {
            if let Ok(node) = usize::try_from(billboard.node) {
                skeleton.set_rotation(node, billboard.rotation);
            }
        }

        let mut writes: Vec<(usize, EmitterDrive)> = Vec::new();
        let mut parameter_writes: Vec<(usize, crate::world::map_particles::ParticleWrite)> =
            Vec::new();
        let mut frames: Vec<(
            usize,
            crate::particles::Matrix,
            Option<crate::particles::Matrix>,
            Option<crate::particles::Matrix>,
        )> = Vec::with_capacity(owner.emitters.len());
        if let Some(pack) = owner.pack.as_ref() {
            owner.drives.clear();
            owner
                .drives
                .resize(pack.tree.len(), EmitterDrive::default());
            for (slot, node) in pack.tree.iter().enumerate() {
                let Some(emitter) = owner.emitters.get(slot).copied() else {
                    continue;
                };
                let live =
                    crate::particles::math::transpose(&skeleton.render_world(node.node_index));
                // A together emitter owns no engine; its partner's stands.
                let engine = if node.parameters.together {
                    None
                } else if node.parameters.follow_node {
                    Some(live)
                } else {
                    Some(node.engine_matrix)
                };
                // Emitting refreshes the volume-11 object's own matrix.
                let mesh = node
                    .mesh
                    .as_ref()
                    .and_then(|mesh| mesh.object)
                    .filter(|object| object.node < skeleton.nodes())
                    .map(|object| {
                        crate::particles::math::transpose(&skeleton.render_world(object.node))
                    });
                if (!node.parameters.deflectors.is_empty() || !node.parameters.winds.is_empty())
                    && let Some(runtime) = self.particles.emitters.get_mut(emitter)
                {
                    for w in &mut runtime.parameters.winds {
                        if w.node < skeleton.nodes() {
                            w.world =
                                crate::particles::math::transpose(&skeleton.render_world(w.node));
                        }
                    }
                    for deflector in &mut runtime.parameters.deflectors {
                        if let Some(w) = &mut deflector.wave
                            && w.node < skeleton.nodes()
                        {
                            w.world =
                                crate::particles::math::transpose(&skeleton.render_world(w.node));
                        }
                        if deflector.node < skeleton.nodes() {
                            deflector.world = crate::particles::math::transpose(
                                &skeleton.render_world(deflector.node),
                            );
                        }
                    }
                }
                frames.push((emitter, live, engine, mesh));

                let mut drive = EmitterDrive::default();
                for (track, bound) in owner.track_nodes.iter().enumerate() {
                    if *bound != u32::try_from(node.node_index).ok() {
                        continue;
                    }
                    let Some(row) = actor_entry.animation.pose.row(track) else {
                        continue;
                    };
                    if let Some(rate) = row.emit_rate {
                        drive.rate = Some(rate);
                    }
                    if let Some(percent) = row.emit_random {
                        drive.percent = Some(percent);
                    }
                }
                if let Some(slot) = owner.drives.get_mut(slot) {
                    *slot = drive;
                }
                if drive.is_driven() {
                    writes.push((emitter, drive));
                }
                if particle_pose_wrote {
                    for write in actor_entry.animation.pose.particle_writes() {
                        if owner.track_nodes.get(write.track).copied().flatten()
                            == u32::try_from(node.node_index).ok()
                        {
                            parameter_writes.push((emitter, write.write));
                        }
                    }
                }
            }
        }
        for (emitter, live, engine, mesh) in frames {
            self.particles.set_live_frame(emitter, live, engine);
            if let Some(mesh) = mesh {
                self.particles.set_mesh_frame(emitter, mesh);
            }
        }
        for (emitter, write) in parameter_writes {
            let _ = write.apply_to(&mut self.particles, emitter);
        }
        owner.particle_pose_sample = actor_entry.animation.pose.sample_serial();
        let mut written = 0u64;
        for (emitter, drive) in writes {
            if self
                .particles
                .set_emit_rate(emitter, drive.rate, drive.percent)
            {
                written += 1;
            }
        }
        self.subsystems.particle_rate_writes =
            self.subsystems.particle_rate_writes.saturating_add(written);
        self.battle_myopia_particle_frame(index);
    }

    pub(crate) fn particle_emit_request(
        &mut self,
        actor: ActorId,
        name: Option<[u8; crate::animation_driver::TRACK_NAME_BYTES]>,
        id: u16,
        position: Option<Vector3>,
        random: Option<&mut crate::rng::EngineRandom>,
    ) -> io::Result<bool> {
        self.subsystems.particle_requests = self.subsystems.particle_requests.saturating_add(1);
        let Some(index) = self
            .actor_particle_owners
            .iter()
            .position(|owner| owner.actor == actor)
        else {
            self.subsystems.particle_requests_unrouted =
                self.subsystems.particle_requests_unrouted.saturating_add(1);
            self.note_once(
                "session.particles.actor_tree_absent",
                "opcode 0x38 actor has no effect tree; nothing emitted".to_owned(),
                Some(0x38),
            );
            return Ok(false);
        };

        self.actor_particle_frame(index);
        let owner = &self.actor_particle_owners[index];
        if owner.particle_tree_refused {
            let disk = owner.disk.0;
            self.subsystems.particle_requests_unrouted =
                self.subsystems.particle_requests_unrouted.saturating_add(1);
            self.note_once_dynamic(
                format!("session.particles.actor_tree_refused:{disk}"),
                "session.particles.actor_tree_refused",
                format!("opcode 0x38 cannot search package disk {disk}: particle tree refused"),
                Some(0x38),
            );
            return Ok(false);
        }
        let Some(pack) = owner.pack.as_ref() else {
            self.subsystems.particle_requests_unrouted =
                self.subsystems.particle_requests_unrouted.saturating_add(1);
            self.note_once_dynamic(
                format!("session.particles.actor_tree_empty:{}", owner.disk.0),
                "session.particles.actor_tree_empty",
                format!(
                    "opcode 0x38 emitter on package disk {}: no type-10 FSS node",
                    owner.disk.0
                ),
                Some(0x38),
            );
            return Ok(false);
        };

        let wildcard = name.is_none_or(|name| name[0] == 0);
        let slot = pack.tree.iter().position(|node| {
            wildcard
                || owner
                    .names
                    .get(node.node_index)
                    .copied()
                    .zip(name)
                    .is_some_and(|(candidate, name)| candidate == name)
        });
        let Some(slot) = slot else {
            self.subsystems.particle_requests_unrouted =
                self.subsystems.particle_requests_unrouted.saturating_add(1);
            let text = name
                .map(|name| {
                    String::from_utf8_lossy(
                        name.split(|byte| *byte == 0).next().unwrap_or_default(),
                    )
                    .into_owned()
                })
                .unwrap_or_default();
            let nodes = pack.tree.len();
            self.note_once_dynamic(
                format!("session.particles.name_unmatched:{text}"),
                "session.particles.name_unmatched",
                format!(
                    "opcode 0x38 particle node {text:?} not found among {nodes} particle node(s)"
                ),
                Some(0x38),
            );
            return Ok(false);
        };
        let Some(emitter) = self.actor_particle_owners[index]
            .emitters
            .get(slot)
            .copied()
        else {
            return Ok(false);
        };
        let origin = position.map(|point| [point.x, point.y, point.z]);
        if origin.is_none() {
            self.note_once(
                "session.particles.emit_actor_frame",
                "opcode 0x38 position source unresolved; Emit takes its NULL-vector arm".to_owned(),
                Some(0x38),
            );
        }
        // Script face commands and command 0x38 share the independent LCG
        // too. Publish the advanced word back before the actor phase reads it.
        self.particles
            .random_mut()
            .set_fast_state(self.faces.fast_random_state());
        let before = self.particles.random().counts();
        let born = match random {
            Some(random) => {
                self.particles
                    .emit_now_with_random(emitter, u32::from(id), origin, random)
            }
            None => self.particles.emit_now(emitter, u32::from(id), origin),
        };
        self.faces
            .set_fast_random_state(self.particles.random().parts().0);
        let after = self.particles.random().counts();
        self.subsystems.particle_fast_draws = self
            .subsystems
            .particle_fast_draws
            .saturating_add(u64::from(after.fast - before.fast));
        self.subsystems.particle_knuth_draws = self
            .subsystems
            .particle_knuth_draws
            .saturating_add(u64::from(after.knuth - before.knuth));
        self.subsystems.particle_births =
            self.subsystems.particle_births.saturating_add(born as u64);

        if let Some(existing) = self
            .particle_owners
            .iter_mut()
            .find(|owner| owner.actor == actor && owner.emitter == emitter)
        {
            existing.id = id;
        } else if self.particle_owners.len() < self.limits.particle_emitters {
            let node_name = name.unwrap_or([0; crate::animation_driver::TRACK_NAME_BYTES]);
            self.particle_owners.push(ParticleOwner {
                actor,
                emitter,
                node_name,
                id,
            });
        }
        Ok(true)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CharaPutRecord {
    /// The character number, the low twenty-four bits of the record's `+0x00`.
    pub character: u16,
    /// The variant, the record's `+0x03`.
    pub variant: u8,
    /// The record's `+0x04`, a config event flag number.
    pub flag: u16,
}

/// The `ScriptHost` the interpreter runs against: the world plus its asset
/// provider, borrowed together for the duration of one Run.
pub struct WorldHost<'a> {
    pub world: &'a mut World,
    pub assets: &'a mut dyn EventAssets,
}

impl WorldHost<'_> {
    /// The character lookup resolves the common-number range once more,
    /// including defaults/locals which script abstraction leaves untouched.
    fn native_character_number(&self, number: u32) -> Option<u32> {
        // Other numbers stay literal. An absent character then follows the
        // normal null-pointer return.
        self.world.resolve_inventory_character(number).ok()
    }

    fn character_state_trigger(&mut self, record: TriggerRecord) -> Option<bool> {
        // The stored identity goes through the character lookup, which
        // resolves common codes again: a command 0x15 default may still be
        // 9900 after script abstraction.
        let (character, variant) = record.character();
        let character = self.native_character_number(u32::from(character))?;
        let record = TriggerRecord {
            payload: character | (u32::from(variant) << 16),
            ..record
        };
        let result = self.character_state_trigger_native(record);
        if result.is_none() {
            let (character, variant) = record.character();
            self.world.refuse_accuracy("SC11", format!(
                "character wait has unresolved selected predicates {:#06x} for {character}/{variant}", record.flags));
            if self.world.policy.accuracy == crate::accuracy::AccuracyPolicy::Preview {
                // Preserve the declared reduced-wait fallback only when the
                // complete predicate cannot be answered.
                return self.character_state_trigger_owned(record);
            }
        }
        result
    }

    fn character_state_trigger_native(&mut self, record: TriggerRecord) -> Option<bool> {
        let (character, variant) = record.character();
        let Some(id) = self
            .world
            .actors
            .find(u32::from(character), u32::from(variant))
        else {
            return Some(false);
        };
        let result = crate::wait::character_wait_pending_with(record.flags, |flag| match flag {
            0x0001 | 0x0100 => self.character_state_trigger_owned(TriggerRecord {
                flags: flag,
                ..record
            }),

            0x0002 => self
                .world
                .actors
                .get(id)
                .map(|actor| actor.movement.state() != 0),

            0x0004 | 0x0008 => self.world.actors.get(id).map(|actor| actor.status_bit1),

            0x0010 | 0x0020 | 0x0040 => {
                let actor = self.world.actors.get(id)?;
                let active = match flag {
                    0x0010 => {
                        actor.auto_rate.named_transparency_is_working()
                            || actor
                                .auto_rate
                                .colour_rates()
                                .iter()
                                .any(|row| row.alpha_ramp.is_some())
                    }
                    0x0020 => {
                        actor.auto_rate.named_colour_is_working()
                            || actor
                                .auto_rate
                                .colour_rates()
                                .iter()
                                .any(|row| row.ramp.is_some())
                    }
                    // Kind 5 is Scale. Visibility belongs to kind 7 and
                    // cannot hold bit 0x40, even on the same model node.
                    _ => actor.auto_rate.scale_is_working(),
                };
                // Supported setters now own every selected row; unsupported
                // target construction stops at the command boundary.
                Some(active)
            }

            0x0080 => {
                let actor = self.world.actors.get(id)?;
                if !actor.data_attached {
                    Some(false)
                } else {
                    let owner = self
                        .world
                        .actor_particle_owners
                        .iter()
                        .find(|owner| owner.actor == id)?;
                    if owner.particle_tree_refused {
                        None
                    } else if owner.pack.is_none() {
                        Some(false)
                    } else {
                        self.world.particles.any_drawn_for_emitters(&owner.emitters)
                    }
                }
            }
            _ => unreachable!(),
        });
        result
    }

    fn character_state_trigger_owned(&mut self, record: TriggerRecord) -> Option<bool> {
        const ANIMATION_FLAG: u16 = 0x0001;
        const MOVE_FLAG: u16 = 0x0002;
        const SUB_ANIMATION_FLAG: u16 = 0x0100;
        const OWNED_FLAGS: u16 = ANIMATION_FLAG | MOVE_FLAG | SUB_ANIMATION_FLAG;
        if record.flags & OWNED_FLAGS == 0 {
            return None;
        }
        if record.flags & !OWNED_FLAGS != 0 {
            self.world.note_once(
                "session.trigger.character_state_partial",
                format!(
                    "preview character wait flags {:#06x} use the reduced animation/move path",
                    record.flags
                ),
                Some(0x03),
            );
        }
        let (character, variant) = record.character();
        let id = self
            .world
            .actors
            .find(u32::from(character), u32::from(variant))?;

        if record.flags & SUB_ANIMATION_FLAG != 0
            && self
                .world
                .actors
                .get(id)
                .is_some_and(|actor| actor.animation.sub.running().is_some())
        {
            return Some(true);
        }
        if record.flags & (ANIMATION_FLAG | MOVE_FLAG) == 0 {
            return Some(false);
        }

        if record.flags & MOVE_FLAG != 0 {
            let (moving, stalled) = self.world.actors.get(id).map_or((false, false), |actor| {
                (
                    actor.movement.state() != 0,
                    actor.movement_motion_unresolved,
                )
            });
            if stalled {
                self.world.note_once_dynamic(
                    format!("session.trigger.move_stalled:{}", id.index),
                    "session.trigger.move_stalled",
                    format!(
                        "trigger type 6 flag 0x0002 on actor slot {}: walk has no clip, move wait unresolved",
                        id.index
                    ),
                    Some(0x03),
                );
                if record.flags & ANIMATION_FLAG == 0 {
                    return None;
                }
            } else {
                if moving {
                    return Some(true);
                }
                if record.flags & ANIMATION_FLAG == 0 {
                    return Some(false);
                }
            }
        }
        let actor = self.world.actors.get(id)?;

        if actor.anim.next_parked().is_some() {
            return Some(true);
        }
        // `beqz a1`: the running clip word's low 24 bits. Nothing running, or
        // a clip that has reached its end with nothing parked (its finished
        // bit), is settled.
        let Some(running) = actor
            .anim
            .running()
            .filter(|running| running.index & 0x00ff_ffff != 0)
        else {
            return Some(false);
        };

        if running.loops_forever() {
            return Some(false);
        }
        let kind = actor
            .animation_slot(running.slot)
            .map(|set| set >> crate::animation_driver::ANIM_KIND_SHIFT);
        let stride = match kind {
            Some(1) => Some(30u32),
            Some(3) => Some(50u32),
            _ => None,
        };
        if let Some(stride) = stride
            && running.index % stride == 1
        {
            // Field/battle motion 1 is the idle: it releases as soon as the
            // complement blend ends, not when the clip does.
            return Some(actor.anim.counter() < 0.0);
        }
        Some(true)
    }
}

impl ScriptHost for WorldHost<'_> {
    fn resolve_background_object(&mut self, name: Option<&[u8]>) -> Option<u32> {
        let Some(map) = self.world.map.data_map() else {
            return Some(0);
        };

        if self.world.map.object_animation.pack.is_none() {
            match self.assets.map_object_animation_pack(map) {
                Ok(Some(pack)) => self.world.map.object_animation.attach(pack),
                Ok(None) => return Some(0),
                Err(_) => return None,
            }
        }
        let Some(pack) = self.world.map.object_animation.pack.clone() else {
            return Some(0);
        };
        let query = name.unwrap_or(triggers::DEFAULT_OBJECT_NAME);
        let query = &query[..query
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(query.len())];
        let index = pack.objects.iter().position(|object| {
            let end = object
                .name
                .iter()
                .position(|byte| *byte == 0)
                .unwrap_or(object.name.len());
            &object.name[..end] == query
        });
        Some(index.map_or(0, |index| index as u32 + 1))
    }

    fn resolve_common_character(&mut self, code: u32) -> Option<(u16, u16)> {
        if matches!(code, 9950..=9952) {
            return self
                .world
                .equipment_reference(code, self.world.slot_defaults)
                .ok();
        }
        if matches!(code, 9970..=9971) {
            return self
                .world
                .person_attachment_reference(code, self.world.slot_defaults.0);
        }
        // Without a seeded config the party is unknown; the interpreter keeps
        // the code and reports it.
        if self.world.session_seed.is_none() && matches!(code, 9901..=9905 | 9907..=9911) {
            return None;
        }
        // Script abstraction hands 9900..9949 to the global abstraction:
        // current character, party slots, talk speaker and party ranking;
        // others stay literal.
        self.world
            .resolve_inventory_character(code)
            .ok()
            .map(|character| (character as u16, 0))
    }

    fn script_address(
        &mut self,
        mode: u8,
        script: u32,
        character: u16,
        variant: u16,
    ) -> io::Result<Option<Arc<[u8]>>> {
        let resolved = match mode {
            1 => {
                let file = self.world.event_file.unwrap_or(-1);
                let payload = self.assets.event_script(file, script)?;
                if payload.is_some() {
                    if let Some(archive) = self.assets.retained_event_archive(file, script) {
                        self.world.retain_script_vibration(file, script, archive)?;
                    }
                }
                payload
            }
            3 => match self.world.map.data_map() {
                // The arm guards on the background's status != 0x2000
                // ("no map") before it reads the nested Kods.
                Some(map) => self.assets.map_script(map, script)?,
                None => {
                    self.world.note(
                        Severity::Warning,
                        "session.start.no_map",
                        format!(
                            "script lookup mode 3: no map data attached; script {script} did not start"
                        ),
                        None,
                    );
                    None
                }
            },

            2 | 4 | 0x0c | 0x0d => {
                // Field person actions are unavailable until the actor load
                // stage has reached 2.
                if self.world.field_active
                    && variant == 0
                    && self
                        .world
                        .persons
                        .get(character)
                        .is_some_and(|p| p.list != 0 && (p.phase < 2 || p.flags[1] & 64 != 0))
                {
                    return Ok(None);
                }
                let (member, nested) = match mode {
                    2 => (2, Some(script)),
                    4 => (0, Some(script)),
                    0x0c => (5, None),
                    0x0d => (4, None),
                    _ => unreachable!(),
                };

                let action = self
                    .world
                    .actors
                    .find(u32::from(character), u32::from(variant))
                    .and_then(|id| self.world.actors.get(id))
                    .and_then(|actor| actor.action);
                if self.assets.character_file_source_owned() {
                    match self
                        .world
                        .actors
                        .find(u32::from(character), u32::from(variant))
                    {
                        Some(id) => self.world.resident_action_script(id, member, nested)?,
                        None => None,
                    }
                } else {
                    match action {
                        Some(action) => self.assets.person_act_script_for_action(
                            character, variant, action, member, nested,
                        )?,
                        None => self
                            .assets
                            .person_act_script(character, variant, member, nested)?,
                    }
                }
            }
            0x0b => self
                .assets
                .person_schedule_assets()?
                .and_then(|pack| pack.selection.get(&script).cloned()),
            _ => {
                self.world.note(
                    Severity::Info,
                    "session.start.mode_unhandled",
                    format!("get script address has no arm for mode {mode}"),
                    None,
                );
                None
            }
        };
        if resolved.is_some() {
            self.world.stats.nested_starts_resolved =
                self.world.stats.nested_starts_resolved.saturating_add(1);
        } else {
            self.world.stats.nested_starts_unresolved =
                self.world.stats.nested_starts_unresolved.saturating_add(1);
        }
        Ok(resolved)
    }

    fn load_script_file(&mut self, id: i32) -> io::Result<()> {
        self.world.script_files.seed(self.world.event_file);
        self.world.script_files.request(id);
        self.world.event_file = self.world.script_files.file();
        if id <= 0 {
            self.world.event_file_ready_tick = 0;
            return Ok(());
        }
        self.world.refresh_script_file(self.assets)
    }

    fn script_file_pending(&self) -> bool {
        self.world.script_file_busy()
    }

    fn script_file_run_bank(&mut self) -> u8 {
        self.world.script_files.seed(self.world.event_file);
        self.world.script_files.selected
    }

    fn finish_script_file_run(
        &mut self,
        interpreter: &mut crate::interpreter::Interpreter,
        bank: u8,
    ) -> io::Result<()> {
        let request = self.world.script_files.requested[usize::from(bank)];
        if self.world.script_files.replaces(bank) {
            interpreter.stop_loaded_event_scripts(self)?;
        }
        self.world.script_files.commit(bank, request);
        self.world.event_file = self.world.script_files.file();
        Ok(())
    }

    fn background_global_command(
        &mut self,
        command: crate::commands::request::BackgroundCommand,
    ) -> io::Result<i32> {
        self.world.background_global_command(self.assets, command)
    }

    fn request(&mut self, request: EngineRequest) -> io::Result<()> {
        self.world.execute(self.assets, request)
    }

    fn request_with_script_values(
        &mut self,
        request: EngineRequest,
        values: &mut crate::interpreter::ScriptValueAccess<'_>,
    ) -> io::Result<()> {
        self.world
            .execute_with_script_values(self.assets, request, Some(values))
    }

    fn diagnostic(&mut self, event: DiagnosticEvent) {
        if self.world.diagnostics.len() >= self.world.limits.diagnostics {
            self.world.diagnostics_dropped = self.world.diagnostics_dropped.saturating_add(1);
            return;
        }
        self.world.diagnostics.push(event);
    }

    fn sync(&self) -> f32 {
        self.world.frame_sync()
    }

    fn game_clock(&self) -> i32 {
        self.world.map.world_clock.current()
    }

    /// The fade's end colour parameter, zero when absent.
    fn fade_end_color(&self) -> Option<u32> {
        Some(self.world.fade.get(0).map_or(0, ColorFade::target_color))
    }

    fn command_gap(
        &self,
        command: &DecodedCommand,
        defaults: &crate::defaults::ScriptDefaults,
    ) -> Option<(&'static str, &'static str)> {
        let gap = crate::accuracy_guards::command_gap_in_world(
            command,
            self.world,
            (defaults.character, defaults.variant),
        );
        if gap.is_some_and(|(finding, _)| matches!(finding, "CB04" | "CB05" | "MA02")) {
            return None; // World resolves the default/global or named owner path.
        }
        gap
    }

    fn accuracy_policy(&self) -> crate::accuracy::AccuracyPolicy {
        self.world.policy.accuracy
    }

    fn accuracy_fault(&self) -> Option<crate::accuracy::UnsupportedBehavior> {
        self.world.accuracy_fault.clone()
    }

    fn accuracy_limitation(
        &mut self,
        fault: crate::accuracy::UnsupportedBehavior,
        action: &str,
    ) -> io::Result<()> {
        self.world.accuracy_limitation(fault, action)
    }

    fn executes(&self, opcode: u8) -> bool {
        World::executes(opcode)
    }

    fn script_start_is_gated(&self, mode: u8, character: u16, variant: u16) -> bool {
        matches!(mode, 2 | 4 | 12 | 13)
            && (self
                .world
                .actors
                .find(u32::from(character), u32::from(variant))
                .is_none()
                || (self.world.field_active
                    && variant == 0
                    && self
                        .world
                        .persons
                        .get(character)
                        .is_some_and(|p| p.list != 0 && (p.phase < 2 || p.flags[1] & 64 != 0))))
    }
    fn schedule_action(&mut self, person: u16, mode: u8, script: u16) {
        if let Some(person) = self.world.persons.get_mut(person) {
            person.action_script = script as i16;
            person.flags[0] = (person.flags[0] & 15) | ((mode & 15) << 4);
        }
    }
    fn scripts_halted(&self) -> bool {
        self.world.clock_environment.scripts_halted
    }
    fn slot_character_halt(&self, slot: &crate::interpreter::ScriptSlot) -> Option<u8> {
        let defaults = &slot.defaults;
        let (number, variant) = self
            .world
            .resolve_script_character(
                u32::from(defaults.character),
                u32::from(defaults.variant),
                defaults,
                &slot.values,
            )
            .ok()?;
        let number = self.native_character_number(number)?;
        let id = self.world.actors.find(number, variant)?;
        Some(self.world.actors.get(id)?.halt_mask)
    }
    fn character_halt(&self, character: u16, variant: u16) -> Option<u8> {
        self.world
            .actors
            .find(character as u32, variant as u32)
            .and_then(|id| self.world.actors.get(id))
            .map(|a| a.halt_mask)
    }
    fn prepare_script_request(
        &mut self,
        request: &EngineRequest,
        interpreter: &mut crate::interpreter::Interpreter,
    ) -> io::Result<bool> {
        let replacing = match request {
            EngineRequest::Background(command) => {
                command.command.opcode == 0x43 && command.command.argument & 3 == 0
            }
            EngineRequest::BackgroundLoad { request, .. } => self.world.replaces_primary(request),
            _ => false,
        };
        if replacing {
            self.world
                .detach_primary_scene(self.assets, Some(interpreter))?;
        }
        if let EngineRequest::Message(command) = request
            && command.command.opcode == 0x1b
            && command
                .command
                .operands
                .first()
                .is_some_and(|word| word & 0xffff == 0x0f)
        {
            self.world.check_script_request_accuracy(request)?;
            self.world.record_request_seen(request);
            let defaults = self.world.slot_defaults;
            let result = self.world.battle_countdown_script_command(
                self.assets,
                &command.command,
                interpreter,
            );
            self.world.slot_defaults = defaults;
            self.world.current_family = request.family();
            result?;
            return Ok(true);
        }
        if let EngineRequest::Battle(command) = request
            && command.command.opcode == 0xd5
            && self.world.battle.active()
        {
            self.world.check_script_request_accuracy(request)?;
            self.world.record_request_seen(request);
            let defaults = self.world.slot_defaults;
            let result = self.world.battle_special_effect_command_with_interpreter(
                self.assets,
                &command.command,
                command.origin,
                interpreter,
            );
            self.world.slot_defaults = defaults;
            self.world.current_family = request.family();
            result?;
            return Ok(true);
        }
        if let EngineRequest::Battle(command) = request
            && matches!(command.command.opcode, 0xd0..=0xd4 | 0xd6)
        {
            self.world.check_script_request_accuracy(request)?;
            self.world.record_request_seen(request);
            let defaults = self.world.slot_defaults;
            let result = self.world.battle_script_command_with_interpreter(
                self.assets,
                &command.command,
                command.origin,
                interpreter,
            );
            self.world.slot_defaults = defaults;
            self.world.current_family = request.family();
            result?;
            return Ok(true);
        }
        if let EngineRequest::Actor(command) = request {
            if command.command.opcode == 0xa0 {
                self.world.check_script_request_accuracy(request)?;
                self.world.record_request_seen(request);
                let defaults = self.world.slot_defaults;
                let result = self.world.battle_motion_script_command_with_interpreter(
                    self.assets,
                    &command.command,
                    command.origin,
                    interpreter,
                );
                self.world.slot_defaults = defaults;
                self.world.current_family = request.family();
                return result;
            }
            let context = interpreter
                .slot(command.origin.slot)
                .map(|slot| (&slot.defaults, &slot.values));
            if let Ok(mutation) = self.world.decode_actor_mutation(&command.command, context)
                && World::should_own_script_mutation(&mutation)
            {
                self.world.check_script_request_accuracy(request)?;
                self.world.record_request_seen(request);
                let defaults = self.world.slot_defaults;
                let result = self.world.apply_actor_mutation_with_scripts(
                    self.assets,
                    command.origin,
                    &command.command,
                    mutation,
                    interpreter,
                );
                self.world.slot_defaults = defaults;
                self.world.current_family = request.family();
                result?;
                return Ok(true);
            }
        }
        if let EngineRequest::Equipment {
            origin,
            request: equipment,
        } = request
        {
            self.world.check_script_request_accuracy(request)?;
            self.world.record_request_seen(request);
            interpreter.with_script_value_access(origin.slot, |values| -> io::Result<()> {
                if let (Some(values), Some(seed)) = (values, self.world.session_seed.as_mut()) {
                    seed.state.set_hero_speed_setting(values.get(52)? as i32);
                    for flag in special_effects::field_effect_flags() {
                        seed.state
                            .set_config_event_flag(flag, values.flags().get(flag));
                    }
                }
                Ok(())
            })?;
            let defaults = self.world.slot_defaults;
            let result = self.world.apply_equipment_with_scripts(
                self.assets,
                Some(interpreter),
                equipment.clone(),
            );
            self.world.slot_defaults = defaults;
            self.world.current_family = request.family();
            result?;
            interpreter.with_script_value_access(origin.slot, |values| {
                if let (Some(values), Some(seed)) = (values, self.world.session_seed.as_ref()) {
                    values.set(52, seed.state.global_values[52]);
                    for flag in special_effects::field_effect_flags() {
                        values.set_flag(flag, seed.state.flags.get(flag));
                    }
                }
            });
            self.world.executed();
            return Ok(true);
        }
        let EngineRequest::Person(request) = request else {
            return Ok(false);
        };
        let c = &request.command;
        // Without submanager 0x11 the ordinary path's no-op runs.
        if c.opcode != 0xc0 || self.world.persons.retired {
            return Ok(false);
        }
        self.world.initialize_person_records();
        let explicit = c.argument & 1 != 0;
        let raw = if explicit {
            c.word(0)?
        } else {
            self.world.slot_defaults.0 as u32
        };
        let number = self
            .world
            .resolve_inventory_character(if raw & 0xffff == 0 {
                self.world.slot_defaults.0 as u32
            } else {
                raw & 0xffff
            })? as u16;
        let Some(person) = self.world.persons.get(number) else {
            return Ok(false);
        };
        let priority = (c.word(usize::from(explicit))? >> 16) as u8;
        if priority < person.priority
            || (self.world.map.time_transition.is_some() && priority == person.priority)
        {
            return Ok(false);
        }
        let defaults = self.world.slot_defaults;
        crate::person_progress::release_private_schedule(
            self.world,
            self.assets,
            interpreter,
            number,
        )?;
        self.world.slot_defaults = defaults;
        // Priority is checked once before the authored cleanup.
        self.world.person_command_preaccepted(
            self.assets,
            request.origin,
            c,
            None,
            true,
            Some(interpreter),
        )?;
        Ok(true)
    }
    fn flush_script_side_effects(
        &mut self,
        interpreter: &mut crate::interpreter::Interpreter,
    ) -> io::Result<()> {
        for (flag, value) in std::mem::take(&mut self.world.field_transition_flags) {
            interpreter.flags.set(flag, value);
        }
        let requests = std::mem::take(&mut self.world.persons.map_requests);
        for (number, flags) in requests {
            self.world
                .run_person_map_membership(self.assets, interpreter, number, flags)?;
        }
        Ok(())
    }
    fn slot_defaults(&mut self, character: u16, variant: u16) {
        self.world.slot_defaults = (character, variant);
    }

    fn character_parameter(
        &mut self,
        character: u32,
        variant: u32,
        code: u32,
        store: Option<u32>,
    ) -> Option<u32> {
        if matches!(code, 10 | 11 | 70 | 71) {
            // These are live battle virtuals, including script-owned counters,
            // not personal data.
            if self.world.application.task_readiness(4) != 4 {
                return Some(0);
            }
            let character = self.native_character_number(character)?;
            return Some(
                self.world
                    .battle_script_progress_parameter(character, variant, code, store),
            );
        }
        if matches!(code, 0 | 1 | 12) {
            // Selected battle parameter virtuals dispatch at readiness 4; other
            // task states use direct personal life. Code 12 reads raw ailment;
            // the field level getter is code 67.
            let character = if self.world.application.task_readiness(4) == 4
                && !(store.is_some() && code != 0)
            {
                self.native_character_number(character)?
            } else {
                character
            };
            return self
                .world
                .battle_script_status_parameter(character, variant, code, store)
                .ok();
        }
        if code == 43 {
            // The supplied number is tested < 305 before abstraction; every
            // accepted number is therefore already a literal personal record.
            // Variant, physical actors and task 4 are not consulted. The
            // special and normal item counts count each bank's occupied
            // prefix, independently of quantity or flags.
            return Some(if store.is_none() && character < 305 {
                self.world
                    .session_seed
                    .as_ref()
                    .and_then(|seed| seed.state.people.get(character))
                    .map_or(0, |person| {
                        (person.inventory.special_count() + person.inventory.normal_count()) as u32
                    })
            } else {
                0
            });
        }
        if code == 26 {
            // The supplied identity is packed without a character lookup or
            // task gate. Script abstraction has already resolved its caller.
            return Some(if store.is_none() {
                character | (variant << 16)
            } else {
                0
            });
        }
        if code == 63 {
            let number = self.native_character_number(character)?;
            if self.world.application.task_readiness(4) == 4 {
                let Some(actor) = self
                    .world
                    .battle_action_parameter_character(number, variant)
                else {
                    return Some(0);
                };
                // Only the standard parameter implements these two script virtuals.
                if !self
                    .world
                    .battle
                    .plugins
                    .get(&actor)
                    .is_some_and(|plugin| plugin.ids[3] == 0x401)
                {
                    return Some(0);
                }
                let Some(value) = store else {
                    return self
                        .world
                        .battle_get_volty(actor)
                        .ok()
                        .map(|g| u32::from(g.value));
                };
                let owner = self.world.battle_volty_owner(actor).ok()?;
                let mut gauge = crate::combat::character::VoltyGauge::default();
                gauge.set(value as i32);
                self.world.battle_commit_volty(owner, gauge).ok()?;
            } else {
                let Some(person) = self
                    .world
                    .session_seed
                    .as_mut()
                    .and_then(|seed| seed.state.people.get_mut(number))
                else {
                    return Some(0);
                };
                let Some(value) = store else {
                    return Some(u32::from(person.prefix()[0x24]));
                };
                person.prefix_mut()[0x24] = (value as i32).clamp(0, 100) as u8;
            }
            self.world.stats.character_parameter_writes = self
                .world
                .stats
                .character_parameter_writes
                .saturating_add(1);
            return Some(0);
        }
        if code == 62 {
            // Ready task 4, getter mode, a search by number id, then the battle
            // character's status byte & 0x1F. This is the enemy status variant;
            // neither the declared instance nor the model selector is read.
            if store.is_some() || self.world.application.task_readiness(4) != 4 {
                return Some(0);
            }
            let character = self.native_character_number(character)?;
            return Some(
                self.world
                    .battle_action_parameter_character(character, variant)
                    .and_then(|actor| self.world.battle.character(actor))
                    .map_or(0, |character| {
                        u32::from(character.order.flags.enemy_variant())
                    }),
            );
        }
        if code == 66 {
            // Code 66's getter asks the active battle parameter: the standard
            // parameter reads the first theft record; the base and shot
            // parameters return 0.
            if store.is_some() || self.world.application.task_readiness(4) != 4 {
                return Some(0);
            }
            let character = self.native_character_number(character)?;
            let Some(actor) = self
                .world
                .battle_action_parameter_character(character, variant)
            else {
                return Some(0);
            };
            return Some(
                if self
                    .world
                    .battle
                    .plugins
                    .get(&actor)
                    .is_some_and(|plugin| plugin.ids[3] == 0x401)
                {
                    self.world
                        .battle
                        .progression
                        .last_stolen_items
                        .get(&actor)
                        .and_then(|items| items.first())
                        .map_or(0, |&item| u32::from(item))
                } else {
                    0
                },
            );
        }
        if matches!(code, 51..=53) {
            // Task 4 is checked before the battle search. The two
            // parked-animation getters use the character lookup instead.
            if store.is_some() || (code == 51 && self.world.application.task_readiness(4) != 4) {
                return Some(0);
            }
            let character = self.native_character_number(character)?;
            return self
                .world
                .battle_effect_script_parameter(character, variant, code, None)
                .ok();
        }
        if matches!(code, 8 | 50 | 55 | 58) {
            // The field fallback for code 50 ignores the requested identity.
            // Other arms use the character lookup's common-number resolution.
            let character = if code == 50 && self.world.application.task_readiness(4) != 4 {
                character
            } else {
                self.native_character_number(character)?
            };
            return self
                .world
                .battle_effect_script_parameter(character, variant, code, store)
                .ok();
        }
        if code == 54 {
            // A getter returns 1 while task 4 is not ready. Otherwise the
            // search asks the active action, not the parameter: the base action
            // returns 0; the standard action reads magic level only while its
            // charge byte is nonzero and its prayer byte is zero.
            if store.is_some() {
                return Some(0);
            }
            if self.world.application.task_readiness(4) != 4 {
                return Some(1);
            }
            let character = self.native_character_number(character)?;
            return Some(
                self.world
                    .battle_action_parameter_character(character, variant)
                    .filter(|actor| {
                        self.world
                            .battle
                            .plugins
                            .get(actor)
                            .is_some_and(|plugin| plugin.ids[2] == 0x301)
                    })
                    .and_then(|actor| self.world.battle.character(actor))
                    .filter(|character| {
                        character.action.charge_state != 0 && !character.action.prayer
                    })
                    .map_or(0, |character| u32::from(character.action.magic_level)),
            );
        }
        if code == 64 {
            // The character lookup (mask 0xFF), then its model selection byte.
            // Its constructor/actual-clear value is 0; model selection writes
            // this kept byte without a task, attachment or render gate.
            return Some(if store.is_none() {
                let character = self.native_character_number(character)?;
                self.world
                    .actors
                    .find(character, variant)
                    .and_then(|actor| self.world.actors.get(actor))
                    .map_or(0, |actor| u32::from(actor.modelling_selector.unwrap_or(0)))
            } else {
                0
            });
        }
        if code == 57 {
            // Only a ready battle task and the getter arm enter the battle
            // search; stores and other task states return 0.
            if store.is_some() || self.world.application.task_readiness(4) != 4 {
                return Some(0);
            }
            let character = self.native_character_number(character)?;
            return Some(self.world.battle_using_item_number(character, variant));
        }
        if code == 59 {
            // Code 59 first requires task 4 readiness 4. Getter mode 1 then
            // asks the active action whether it is faking death, a separate
            // byte from HP==0 and the dying-process status.
            // Store mode and an absent battle character return zero.
            return Some(
                if store.is_none() && self.world.application.task_readiness(4) == 4 {
                    let character = self.native_character_number(character)?;
                    self.world
                        .battle_action_parameter_character(character, variant)
                        .map_or(0, |id| {
                            if self
                                .world
                                .battle
                                .plugins
                                .get(&id)
                                .is_some_and(|p| p.ids[2] == 0x301)
                            {
                                self.world
                                    .battle
                                    .character(id)
                                    .map_or(0, |c| u32::from(c.action.fake_death))
                            } else {
                                0
                            }
                        })
                } else {
                    0
                },
            );
        }
        if (36..=41).contains(&code) {
            // Codes 36..41: the character lookup (mask 0xFF), then a getter
            // reads one collision byte: bytes 0..2 of the terrain word, or bytes
            // 0..2 of the land-event word (condition 11 reads the same bytes as
            // its indices 0..5). Stores and absent character/collision pointers
            // return zero.
            return Some(if store.is_none() {
                let character = self.native_character_number(character)?;
                self.world
                    .actors
                    .find(character, variant)
                    .and_then(|id| self.world.actors.get(id))
                    .filter(|actor| actor.collision_present)
                    .and_then(|actor| {
                        crate::movement::land_attribute_byte(
                            (code - 36) as u8,
                            actor.floor.land_normal,
                            actor.floor.land_event,
                            actor.floor.land_camera,
                        )
                    })
                    .unwrap_or(0)
            } else {
                0
            });
        }
        if code == 33 {
            // Code 33: numbers 1..=304 at variant 0, the person sub-manager
            // 0x11 (present during the field task) and getter mode; then the
            // person's schedule percent (0..10000) / 100.0 truncated by
            // cvt.w.s. Everything else returns zero.
            return Some(
                if store.is_none()
                    && (1..305).contains(&character)
                    && variant == 0
                    && self.world.field_active
                {
                    self.world
                        .persons
                        .get(character as u16)
                        .map_or(0, |person| (person.percent() as f32 / 100.0) as u32)
                } else {
                    0
                },
            );
        }
        if code == 56 {
            // Code 56: a literal number < 305 selects the person record and its
            // personal data; bit 0 of its flag word, the neighbour of code 13's
            // bit 4. The variant is not read and a store returns zero. Without
            // a personal record (no seed) answer zero.
            if character >= 305 {
                return Some(0);
            }
            let Some(record) = self
                .world
                .session_seed
                .as_mut()
                .and_then(|seed| seed.state.people.get_mut(character))
            else {
                return Some(0);
            };
            let Some(value) = store else {
                return Some(u32::from(record.prefix()[0x10] & 1));
            };
            let byte = &mut record.prefix_mut()[0x10];
            *byte = (*byte & !1) | (value as u8 & 1);
            self.world.stats.character_parameter_writes = self
                .world
                .stats
                .character_parameter_writes
                .saturating_add(1);
            return Some(0);
        }
        if code == 14 {
            // Code 14: the character lookup (mask 0xFF), then in getter mode
            // its collision ground group (land_normal >> 24) indexes slot 0's
            // landscape (none while the background status is 0x2000): count at
            // RLF2 +4, header table +34, and the header's byte 2. Every absent
            // link returns zero.
            if store.is_some() {
                return Some(0);
            }
            let character = self.native_character_number(character)?;
            let Some(group) = self
                .world
                .actors
                .find(character, variant)
                .and_then(|id| self.world.actors.get(id))
                .filter(|actor| actor.collision_present)
                .map(|actor| (actor.floor.land_normal >> 24) as u8)
            else {
                return Some(0);
            };
            let slot = &self.world.map.slots.slots()[0];
            let Some(resource) = slot
                .resource
                .filter(|_| slot.status != 0x2000 && slot.status & 0x40 != 0)
            else {
                return Some(0);
            };
            return self
                .assets
                .landscape_group_id(resource.map, group)
                .ok()
                .map(|id| id.map_or(0, u32::from));
        }
        if code == 31 {
            // Read the character's own main motion, not its rendered clip or
            // parked request. Stores are inert.
            return Some(if store.is_none() {
                self.world
                    .actors
                    .find(character, variant)
                    .and_then(|id| self.world.actors.get(id))
                    .and_then(|actor| actor.anim.running())
                    .map_or(0, |motion| motion.index & 0x00ff_ffff)
            } else {
                0
            });
        }
        if code == 32 {
            // The same main motion's slot byte (< 8) selects the animation-set
            // halfword at +18+slot*16; the getter returns its kind (>> 10).
            // Missing anim/slot and stores return zero.
            return Some(if store.is_none() {
                self.world
                    .actors
                    .find(character, variant)
                    .and_then(|id| self.world.actors.get(id))
                    .and_then(|actor| {
                        let motion = actor.anim.running()?;
                        (motion.slot < 8).then(|| actor.animation_slot(motion.slot))?
                    })
                    .map_or(0, |set| {
                        (set & 0xffff) >> crate::animation_driver::ANIM_KIND_SHIFT
                    })
            } else {
                0
            });
        }
        if code == 61 {
            // Getter mode: the character lookup (mask 0xFF), its move class,
            // then cvt.w.s; neither task 4 nor data attachment gates this field
            // Move-class query. Compatibility movement storage alone does not
            // establish class presence.
            return Some(if store.is_none() {
                let character = self.native_character_number(character)?;
                self.world
                    .actors
                    .find(character, variant)
                    .and_then(|id| self.world.actors.get(id))
                    .filter(|actor| actor.fall.is_some())
                    .map_or(0, |actor| {
                        actor.movement.progress_percentage() as i32 as u32
                    })
            } else {
                0
            });
        }
        if matches!(code, 4 | 5 | 73) {
            // Rows 4, 5 and 73 return 0: getter and store both answer zero.
            return Some(0);
        }
        if code == 42 {
            // Code 42: the character lookup (mask 0xFF), then the getter reads
            // the whole collision attribute word (codes 36..41 read single
            // bytes). Stores and absent links return zero.
            return Some(if store.is_none() {
                let character = self.native_character_number(character)?;
                self.world
                    .actors
                    .find(character, variant)
                    .and_then(|id| self.world.actors.get(id))
                    .filter(|actor| actor.collision_present)
                    .map_or(0, |actor| actor.floor.land_camera)
            } else {
                0
            });
        }
        if code == 44 {
            // Code 44: a number < 305 at variant 0 selects the person record,
            // whose flag bit 7 the getter reads (code 35 owns bit 6). Stores
            // return zero.
            return Some(if store.is_none() && character < 305 && variant == 0 {
                self.world
                    .persons
                    .get(character as u16)
                    .map_or(0, |person| u32::from(person.flags[2] >> 7))
            } else {
                0
            });
        }
        if code == 65 {
            // Code 65: the getter asks the field's event-leave sub-manager
            // (0x13). Stores and an absent manager return zero.
            return Some(if store.is_none() && self.world.field_active {
                u32::from(self.world.event_leave.check_leave(character, variant))
            } else {
                0
            });
        }
        if code == 69 {
            // Row 69: the character lookup (mask 0xFF), then the getter
            // truncates the main motion's frame with cvt.w.s. Stores and absent
            // links return zero.
            return Some(if store.is_none() {
                let character = self.native_character_number(character)?;
                self.world
                    .actors
                    .find(character, variant)
                    .and_then(|id| self.world.actors.get(id))
                    .map_or(0, |actor| actor.anim.counter() as i32 as u32)
            } else {
                0
            });
        }
        if code == 60 {
            // The getter reads the collision flags' bit 1; stores and an absent
            // character/collision object return zero.
            return Some(if store.is_none() {
                self.world
                    .actors
                    .find(character, variant)
                    .and_then(|id| self.world.actors.get(id))
                    .map_or(0, |actor| u32::from(actor.floor.touched))
            } else {
                0
            });
        }
        if code == 22 || code == 23 {
            if store.is_some() || character >= 305 {
                return Some(0);
            }
            let Some(seed) = &self.world.session_seed else {
                return Some(0);
            };
            let Some(person) = seed.state.people.get(character) else {
                return Some(0);
            };
            let bytes = &seed.resources.item_parameters;
            let mut equipped = person.inventory.entries().filter(|entry| entry.equipped());
            // The table is not touched until an equipped entry.
            let Some(first) = equipped.next() else {
                return Some(0);
            };
            let table =
                lycoris_formats::item_parameters::ItemParameters::parse(bytes, 1024).ok()?;
            for entry in std::iter::once(first).chain(equipped) {
                let item = u32::from(entry.item());
                if table.record(item).ok()?.kind() == if code == 22 { 1 } else { 2 } {
                    return Some(item);
                }
            }
            return Some(0);
        }

        if code == 25 {
            return Some(
                if store.is_none() && self.world.persons.initialized && character < 305 {
                    self.world
                        .persons
                        .get(character as u16)
                        .map_or(0, |person| u32::from(person.map))
                } else {
                    0
                },
            );
        }

        if code == 35 {
            if variant != 0 {
                return Some(0);
            }
            let Some(person) = self
                .world
                .persons
                .get_mut(character as u16)
                .filter(|_| character < 305)
            else {
                return Some(0);
            };
            return Some(match store {
                None => u32::from(person.flags[2] & 64 != 0),
                Some(value) => {
                    person.flags[2] = (person.flags[2] & !64) | (u8::from(value != 0) << 6);
                    0
                }
            });
        }
        if code == 74 {
            return Some(if store.is_none() {
                self.world
                    .persons
                    .get(character as u16)
                    .filter(|_| character < 305)
                    .map_or(0, |p| u32::from(p.attributes & 64 != 0))
            } else {
                0
            });
        }
        if code == 68 {
            let current = self
                .world
                .session_seed
                .as_ref()
                .and_then(|seed| seed.state.people.get(character))
                .map(crate::experience::total);
            return Some(match (current, store) {
                (Some(value), None) => value,
                (Some(value), Some(target)) => {
                    self.world.experience.request(character, value, target);
                    0
                }
                _ => 0,
            });
        }

        if code == 24 {
            if store.is_some() {
                return Some(0);
            }
            let character = self.native_character_number(character)?;
            let status = self
                .world
                .actors
                .find(character, variant)
                .and_then(|id| self.world.actors.get(id))
                .map_or(0, |actor| actor.status_word());
            return Some(status);
        }

        if (45..=49).contains(&code) {
            let id = self.world.actors.find(character, variant);
            let Some(actor) = id.and_then(|id| self.world.actors.get_mut(id)) else {
                return Some(0);
            };
            let parameter = &mut actor.script_parameters[(code - 45) as usize];
            return Some(match store {
                None => *parameter,
                Some(value) => {
                    *parameter = value;
                    self.world.stats.character_parameter_writes = self
                        .world
                        .stats
                        .character_parameter_writes
                        .saturating_add(1);
                    0 // the store arm leaves its return accumulator zero
                }
            });
        }
        let spec = crate::profile::chara_para_code_field(u8::try_from(code).ok()?)?;
        if store.is_some()
            && !spec.read_only
            && spec.offset == 0
            && let Err(error) = self
                .world
                .require_camp_use_write_access(Some(character), "script character HP writer")
        {
            self.world
                .refuse_accuracy("FL02", &format!("character HP store refused: {error}"));
            return None;
        }
        if code == 17 {
            // The return value starts at zero, and both reads and writes are
            // skipped when no personal record exists. Map-owned
            // actors use this getter in their conditional dialogue endings.
            let Some(record) = self
                .world
                .session_seed
                .as_mut()
                .and_then(|seed| seed.state.people.get_mut(character))
            else {
                return Some(0);
            };
            let Some(value) = store else {
                return Some(u32::from(record.prefix()[0x7e]));
            };
            // The raw request is compared BEFORE the signed <256 branch.
            if u32::from(record.prefix()[0x7e]) != value
                && self.world.persons.initialized
                && let Some(person) = self
                    .world
                    .persons
                    .get_mut(character as u16)
                    .filter(|_| character < 305)
                && person.flags[2] & 64 != 0
            {
                if person.attributes & 64 == 0 {
                    for byte in &mut record.prefix_mut()[0x7c..0x7e] {
                        if *byte != 0 {
                            *byte = 1;
                        }
                    }
                }
                person.attributes &= !64;
            }
            // Negative signed requests take the low-byte store, not a zero clamp.
            record.prefix_mut()[0x7e] = if (value as i32) < 256 {
                value as u8
            } else {
                255
            };
            self.world.stats.character_parameter_writes = self
                .world
                .stats
                .character_parameter_writes
                .saturating_add(1);
            return Some(0);
        }
        if let (15 | 16, Some(value)) = (code, store) {
            // Codes 15/16: a nonzero request into an unset byte stores one more
            // (0 means never set, so the first count lands on 2), then takes the
            // signed <256 low-byte store or saturates at 255. The store arm
            // returns zero.
            let Some(record) = self
                .world
                .session_seed
                .as_mut()
                .and_then(|seed| seed.state.people.get_mut(character))
            else {
                return Some(0);
            };
            let byte = &mut record.prefix_mut()[spec.offset];
            let mut value = value as i32;
            if value != 0 && *byte == 0 {
                value += 1;
            }
            *byte = if value < 256 { value as u8 } else { 255 };
            self.world.stats.character_parameter_writes = self
                .world
                .stats
                .character_parameter_writes
                .saturating_add(1);
            return Some(0);
        }
        let seed = self.world.session_seed.as_mut()?;
        match store {
            None => {
                let record = seed.state.people.get(character)?;
                Some(crate::profile::read_personal_field(record, spec) as u32)
            }
            Some(value) => {
                // A code whose engine arm has no store body writes nothing and
                // returns zero: code 67 skips to its zero return when the mode
                // word is a store.
                if spec.read_only {
                    return Some(0);
                }
                let record = seed.state.people.get_mut(character)?;
                let stored =
                    crate::profile::write_personal_field(record, spec, value as i32 as i64);
                self.world.stats.character_parameter_writes = self
                    .world
                    .stats
                    .character_parameter_writes
                    .saturating_add(1);
                Some(stored as u32)
            }
        }
    }

    fn system_parameter(&mut self, code: u32, store: Option<u32>) -> Option<u32> {
        if let Some(value) = store {
            return match code {
                0 => {
                    self.world.set_wide_display(value != 0);
                    Some(0)
                }
                // System code 1: set progressive mode and rebuild the display
                // database, then the wide display setting re-applies config
                // byte 0 bit 1. The host consumes the rebuilt packet from the
                // published state.
                1 => {
                    self.world.global_visual.initialize_db(value != 0).ok()?;
                    let wide = self.world.display_option().widescreen();
                    self.world.set_wide_display(wide);
                    Some(0)
                }
                11 => Some(self.world.system_parameters.store_11(value)),
                2..=10 | 12..=u32::MAX => Some(0),
            };
        }
        match code {
            0 => return Some(u32::from(self.world.display_option().widescreen())),
            // System code 1's getter reads the BIOS progressive byte.
            1 => {
                return self
                    .world
                    .global_visual
                    .native_dimensions()
                    .map(|dimensions| u32::from(dimensions.progressive));
            }
            2 => return Some(305),
            4 => return self.world.playtime.map(|clock| clock.seconds()),
            // Codes 7..10 read pad 0's analog words while its analog byte is
            // set, else zero. The pad read writes both every frame from the
            // analog position, which zeroes the axes it answers false for, so
            // the stored words carry the gate.
            7 => return Some(self.world.warp_axis[0] as i32 as u32),
            8 => return Some(self.world.warp_axis[1] as i32 as u32),
            9 => return Some(self.world.right_stick_axis[0] as i32 as u32),
            10 => return Some(self.world.right_stick_axis[1] as i32 as u32),
            5 => {
                return self
                    .world
                    .battle
                    .runtime
                    .as_ref()
                    .map(|runtime| u32::from(runtime.settings().flags & 1))
                    .or_else(|| self.world.battle_transition.script_system_parameter_5());
            }
            11 => return Some(self.world.system_parameters.read_11()),
            12 if self.world.application.installed => {
                return Some(self.world.application.first_ready_task_number());
            }
            13 if self.world.application.installed => {
                if self.world.map.time_transition.is_some() {
                    return Some(1);
                }
                return Some(u32::from(
                    self.world
                        .application
                        .mode_task_busy(self.world.background_mode_low6()),
                ));
            }
            14..=u32::MAX => return Some(0),
            _ => {}
        }
        let config = &self.world.session_seed.as_ref()?.state.config;
        match code {
            3 => Some(u32::from(config.bytes().first()? >> 2 & 3)),
            6 => Some(config.party().iter().take_while(|slot| **slot != 0).count() as u32),
            _ => None,
        }
    }

    fn item_parameter(&mut self, item: u32, code: u32, config_flag_dc: bool) -> Option<u32> {
        if code >= 6 {
            return Some(if code == 6 { item } else { 0 });
        }
        let bytes = if let Some(seed) = &self.world.session_seed {
            seed.resources.item_parameters.clone()
        } else {
            self.assets.item_parameter_table().ok()??
        };
        let table = lycoris_formats::item_parameters::ItemParameters::parse(&bytes, 1024).ok()?;
        item_parameters::read(&table, item, code, config_flag_dc).ok()
    }

    fn chara_put_life_flag(&mut self, character: u32, variant: u32) -> Option<Option<u32>> {
        // Command 0x14 abstracts the number once more; the field character
        // placement manager (sub-manager 2) answers -1 without a record.
        let character = self.native_character_number(character)?;
        let flag = self.world.chara_put_life_flag(character, variant);
        Some((flag != -1).then_some(u32::from(flag as u16)))
    }

    fn stand_position(&mut self, stand: u32, exit_of: Option<(u16, u16)>) -> Option<[f32; 3]> {
        // The stand position reads the attached background's stand table;
        // without map data it answers -1.
        let map = self.world.map.data_map()?;
        let stand = match exit_of {
            Some((character, variant)) => {
                // The character lookup and its collision class, whose byte 2 is
                // the land exit; stand exit + 250 first.
                let character = self.native_character_number(u32::from(character))?;
                let exit = self
                    .world
                    .actors
                    .find(character, u32::from(variant))
                    .and_then(|id| self.world.actors.get(id))
                    .filter(|actor| actor.collision_present)
                    .map(|actor| (actor.floor.land_normal >> 16) & 0xff)?;
                match self.assets.map_stand_position(map, exit + 250).ok()? {
                    Some(pose) if !pose.empty => return Some(pose.authored),
                    _ => exit,
                }
            }
            None => stand,
        };
        self.assets
            .map_stand_position(map, stand)
            .ok()?
            .filter(|pose| !pose.empty)
            .map(|pose| pose.authored)
    }

    fn battle_formation_stand(&mut self, character: u16, variant: u16) -> Option<Option<u32>> {
        self.world.battle_formation_stand(character, variant)
    }

    fn map_command_wait(&mut self) -> Option<TriggerRecord> {
        self.world.pending_map_wait.take()
    }

    fn check_trigger(&mut self, mut record: TriggerRecord) -> Option<bool> {
        self.check_trigger_mut(&mut record)
    }

    fn check_trigger_mut(&mut self, record: &mut TriggerRecord) -> Option<bool> {
        use crate::accuracy::{SemanticOutcome, UnsupportedBehavior};
        let outcome = if record.kind >= 14 {
            SemanticOutcome::NativeNoOp
        } else {
            match triggers::check_trigger(self, record) {
                Some(true) => SemanticOutcome::Pending,
                Some(false) => SemanticOutcome::Applied,
                None => SemanticOutcome::Unsupported(UnsupportedBehavior::new(
                    "SC17",
                    format!(
                        "unowned wait kind {} flags {:#06x} payload {:#010x}",
                        record.kind, record.flags, record.payload
                    ),
                    self.world.tick,
                )),
            }
        };
        let answer = match outcome {
            SemanticOutcome::Applied | SemanticOutcome::NativeNoOp => Some(false),
            SemanticOutcome::Pending => Some(true),
            SemanticOutcome::Unsupported(fault) => {
                self.world.refuse_accuracy(&fault.finding, fault.form);
                None
            }
        };
        let index = usize::from(record.kind & 0x0f);
        match answer {
            Some(held) => {
                self.world.stats.triggers_answered =
                    self.world.stats.triggers_answered.saturating_add(1);
                if let Some(slot) = self.world.stats.trigger_answered_by_type.get_mut(index) {
                    *slot = slot.saturating_add(1);
                }
                if held && let Some(slot) = self.world.stats.trigger_held_by_type.get_mut(index) {
                    *slot = slot.saturating_add(1);
                }
            }
            None => {
                if let Some(slot) = self.world.stats.trigger_unresolved_by_type.get_mut(index) {
                    *slot = slot.saturating_add(1);
                }
            }
        }
        answer
    }

    fn unresolved_host_triggers_hold(&self) -> bool {
        self.world.policy.unresolved_host_triggers_hold
    }

    fn unowned_condition_handler_result(&self) -> bool {
        self.world.policy.unowned_condition_handler_result
    }

    fn condition_base(
        &mut self,
        base: u8,
        word0: u32,
        word1: u32,
        slots: &ConditionSlots<'_>,
    ) -> Option<BaseResult> {
        self.condition_base_with_values(base, word0, word1, slots, &mut |_| None)
    }

    fn condition_base_with_values(
        &mut self,
        base: u8,
        word0: u32,
        word1: u32,
        slots: &ConditionSlots<'_>,
        get_value: &mut dyn FnMut(i32) -> Option<u32>,
    ) -> Option<BaseResult> {
        let answer =
            conditions::condition_base_with_values(self, base, word0, word1, slots, get_value);
        // Bases 0..2 are owned by the interpreter.
        if answer.is_none() && base > 2 {
            let finding = match base {
                0x06 if word1 & 0x4000_0000 != 0 => "SC05",
                0x12 if word0 & 0x1000_0000 != 0 => "SC05",
                0x08 => "SC07",
                0x0a => "SC03",
                0x0b if word0 & 0x1000_0000 != 0 => "SC06",
                0x0f => "SC08",
                0x11 => "SC09",
                0x06 | 0x09 | 0x0b..=0x0e | 0x10 | 0x12 => "SC04",
                _ => "SC17",
            };
            self.world.refuse_accuracy(
                finding,
                format!("unowned condition base {base:#04x} words {word0:#010x}/{word1:#010x}"),
            );
        }
        answer
    }
}

struct FaceVoiceChannel {
    state: audio::VoiceChannelState,
    envelope: bool,
    lip: Option<VoiceLipEnvelope>,
}

impl crate::face::FaceVoice for FaceVoiceChannel {
    fn is_playing_se(&mut self, handle: u32) -> bool {
        self.state.alias == Some(handle) && self.state.playing()
    }
    fn lip_sync(&mut self, handle: u32) -> bool {
        if !self.envelope || self.state.alias != Some(handle) || !self.state.audible() {
            return false;
        }
        let Some(lip) = &self.lip else {
            return false;
        };

        // The lip clock starts with the body, once the clip's read has ended.
        let position = self.state.lip_position();
        lip.value_at(position, 6.0) != 0
    }
}

#[cfg(test)]
#[path = "../tests/unit/world/accuracy_field_tests.rs"]
mod accuracy_field_tests;
#[cfg(test)]
#[path = "../tests/unit/world/bustup_command_tests.rs"]
mod bustup_command_tests;

#[cfg(test)]
#[path = "../tests/unit/world/talk_frame_order_tests.rs"]
mod talk_frame_order_tests;

#[cfg(test)]
#[path = "../tests/unit/world/p06_tests.rs"]
mod p06_tests;

#[cfg(test)]
#[path = "../tests/unit/world/p07_movement_tests.rs"]
mod p07_movement_tests;

#[cfg(test)]
#[path = "../tests/unit/world/message_box_regional_tests.rs"]
mod message_box_regional_tests;

#[cfg(test)]
#[path = "../tests/unit/world/playtest_script_particle_tests.rs"]
mod playtest_script_particle_tests;

#[cfg(test)]
#[path = "../tests/unit/world/provider_miss_tests.rs"]
mod provider_miss_tests;

#[cfg(test)]
#[path = "../tests/unit/world/gramophone_take_out_tests.rs"]
mod gramophone_take_out_tests;
