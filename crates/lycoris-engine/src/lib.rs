//! Authoritative simulation components, independent of window and audio devices.
pub mod abstraction;
pub mod accuracy;
pub mod accuracy_guards;
pub mod actor_session;
pub mod actors;
pub mod animation_colour;
pub mod animation_context;
pub mod animation_driver;
pub mod animation_precreate;
mod animation_publication;
pub mod animation_request_scheduler;
pub mod animation_speed_differ;
pub mod arithmetic;
pub mod auto_rate;
pub mod auto_rate_named;
pub mod background;
pub mod boot;
pub mod camera_rail;
pub mod camera_runtime;
pub mod character_display;
pub mod character_files;
pub mod character_lookup;
pub mod checkpoint;
pub mod command_14;
pub mod commands;
pub mod complement;
pub mod condition;
pub mod control;
pub mod cursor_orbit;
#[cfg(feature = "step2-debug")]
pub mod debug_actions;
pub mod debug_block;
#[cfg(feature = "step2-debug")]
pub mod debug_editors;
#[cfg(feature = "step2-debug")]
pub mod debug_menu;
pub mod debug_text;
pub mod defaults;
pub mod depth_of_field;
pub mod dynamics;
pub mod entry_bgm;
pub mod equipment;
pub mod equipment_display;
pub mod equipment_element;
pub mod equipment_list;
pub mod equipment_session;
mod event_leave;
pub mod event_values;
pub mod experience;
pub mod face;
pub mod fade;
pub mod field_control;
pub mod field_transition;
pub mod flags;
pub mod game_state;
pub mod head_look;
pub mod history;
mod immutable_digest;
pub mod interpreter;
pub mod inventory;
pub mod life_controller;
pub mod live_world;
pub mod map_preloading;
pub mod message;
pub mod model_development;
pub mod model_resources;
pub mod movement;
pub mod movie;
pub mod node_billboard;
pub mod normal_save;
pub mod normal_save_native;
pub mod normal_save_strong;
pub mod pad;
pub mod particles;
pub mod person;
mod person_progress;
pub mod personal;
pub mod placement;
pub mod playtime;
pub mod profile;
pub mod profile_init;
pub mod rng;
pub mod runtime;
pub mod script;
pub mod script_sprites;
pub mod session;
pub mod timing;
pub mod trigger_entry;
pub mod wait;
pub mod world;

pub mod animation_script;

pub mod animation_texture_modifier;

#[cfg(test)]
#[path = "../tests/common/references.rs"]
mod test_references;
