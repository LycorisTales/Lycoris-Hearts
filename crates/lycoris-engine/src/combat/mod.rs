//! Native battle runtime, source-backed rules, and retained presentation state.
//!
//! Field scripts construct [`setup::BattleSetup`]; [`runtime`] drives the
//! existing World tasks, actors, and ordinary EVD interpreter through combat
//! and return. Source providers prepare the retail data, while actions and AI
//! share the session RNG. Retained combat owners participate in checkpoints.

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

#[cfg(test)]
#[path = "../../tests/unit/combat/reference_states.rs"]
mod reference_states;
