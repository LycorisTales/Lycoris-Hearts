//! The mods framework: `mods/` discovery, `mod.toml`, `.zip` packages read in
//! place, the resolver (order, `requires`, clashes) and the modded disc layer
//! installed under `lycoris_formats::source::open_source`.
//!
//! Design: `docs/development/modding-phase2-3-design.md`.
pub mod catalog;
pub mod disc;
pub mod discover;
pub mod edits;
pub mod manifest;
pub mod package;
pub mod resolve;
pub mod session;
