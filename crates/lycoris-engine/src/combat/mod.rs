//! Battle runtime, rules, and persistent presentation state.
//!
//! Field scripts construct [`setup::BattleSetup`]; [`runtime`] drives the
//! existing World tasks, actors, and ordinary EVD interpreter through combat
//! and return. Source providers prepare the disc data, while actions and AI
//! share the session RNG. Persistent combat state is saved in checkpoints.

pub mod action;
pub mod ai;
pub mod ailments;
pub mod assets;
pub mod character;
pub mod collision;
pub mod control;
pub mod conversation;
pub mod countdown;
pub mod damage;
pub mod effects;
pub mod finish;
pub mod formation;
pub mod formation_actions;
pub mod formation_navigation;
pub mod movement;
pub mod myopia;
pub mod parameters;
pub mod presentation;
pub mod results_presentation;
pub mod reward_results;
pub mod rewards;
pub mod runtime;
pub mod script;
pub mod setup;
pub mod tactics;
pub mod tactics_presentation;
pub mod window_frame;
