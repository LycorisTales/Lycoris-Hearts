//! Consolidated integration tests. Keep declarations unconditional and explicit.
//! Cargo/rustfmt follow every module; the guard detects unregistered sources.

#[path = "../../../test-support/suites.rs"]
mod test_support;

mod bgm_map_lifecycle;
mod camera_rail;
mod condition_coverage;
mod field_motion;
mod field_runtime;
mod glyph_metrics;
mod map_object_play;
mod map_particles;
mod model_selector;
mod native_sound_work;
mod provider;
mod rmf_names;
mod rotation_look_runtime;
mod session_initializer;

#[test]
fn all_integration_sources_are_registered() -> std::io::Result<()> {
    test_support::verify(env!("CARGO_MANIFEST_DIR"), "suite.rs", &[])
}

mod person_schedule;

mod clock_transition;

mod person_runtime;

mod person_interaction;
mod person_lifecycle;

mod kick_items;

mod npc_talk_enable;

mod mission_selection;

mod person_reaction_motion;

mod person_bootstrap;

mod p02_item_parameters;

mod p04_talk_source;

mod p06_person_source;

mod p07_action_source;

mod p06_reaction_source;
mod p07_stand_source;

mod p09_colour_source;
mod p09_complement_source;
mod p09_precreation_source;
mod p09_root_visibility_source;
mod p09_scale_source;
mod p09_scale_world;
mod p09_speed_source;

mod p07_special_source;

mod p12_type136_source;

mod adjacency_source;
mod warp_source;

mod debug_tools;

mod playtest_antialias;
mod playtest_bgm;
mod playtest_bgm_work;
mod playtest_fall_actor;
mod playtest_script_particle;
mod playtest_vibration;
mod playtest_voice;

mod playtest_combat;
mod playtest_combat_actions;
mod playtest_combat_field;
mod playtest_combat_magic;
mod playtest_reward;
