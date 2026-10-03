//! Consolidated integration tests. Keep declarations unconditional and explicit.
//! Cargo/rustfmt follow every module; the guard detects unregistered sources.

#[path = "../../../test-support/suites.rs"]
mod test_support;

mod common;

mod abstraction;
mod accuracy;
mod accuracy_owner_guards;
mod actor_local_handles;
mod actor_semantics;
mod animation_driver;
mod arithmetic;
mod attached_placement;
mod audio_stop;
mod background;
mod background_colour_rate;
mod background_visibility;
mod bgm_session;
mod camera_frame;
mod camera_lens;
mod camera_move_wait;
mod camera_rail;
mod camera_runtime;
mod character_lookup;
mod character_wait;
mod checkpoint_map_state;
mod command_14;
mod commands;
mod complement;
mod condition;
mod control;
mod debug_block;
mod defaults;
mod dynamics;
mod equipment;
mod equipment_element;
mod equipment_list;
mod event_file_retirement;
mod event_values;
mod eye_control;
mod face;
mod fade;
mod flags;
mod fog_colour_anim;
mod generic_actor_dialogue;
mod head_look;
mod hero_loading;
mod interpreter;
mod inventory;
mod legacy_divergence;
mod live_world;
mod map_change;
mod map_detach_session;
mod map_script_retirement;
mod message;
mod message_live;
mod message_ruby;
mod model_selector;
mod movement;
mod movie_manager;
mod normal_save;
mod obi;
mod p02_finish_condition;
mod p02_line_of_sight;
mod p02_script_values;
mod p03_default_name;
mod p03_loading;
mod p09_request_scheduler;
mod p12_link_persistence;
mod particle_tree;
mod particles;
mod personal;
mod profile;
mod publication;
mod rng;
mod runtime;
mod sc11_particle_count;
mod script;
mod script_sprites;
mod session;
mod session_ground_dynamics_particles;
mod session_seed;
mod session_subsystems;
mod stand_placement;
mod timing;
mod trigger_bgm_entry;
mod trigger_map_entry;
mod wait;
mod windows;
mod world_clock;
mod world_conditions;
mod world_triggers;
mod world_wind;

#[test]
fn all_integration_sources_are_registered() -> std::io::Result<()> {
    test_support::verify(env!("CARGO_MANIFEST_DIR"), "suite.rs", &[])
}

mod script_immediate;

mod mission_window;

mod person_reaction_motion;

mod p02_conditions;
mod p02_item_parameters;

mod p02_system_parameters;

mod p02_transactions;

mod p04_signals;

mod p04_packing_files;
mod p04_script_pause;
mod p04_talk_resources;

mod p05_party;

mod p07_stand_routes;

mod map_preloading;
mod playtest2_field_routes;
mod sc11_world;
