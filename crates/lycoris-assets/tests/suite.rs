//! Consolidated integration tests. Keep declarations unconditional and explicit.
//! Cargo/rustfmt follow every module; the guard detects unregistered sources.

#[path = "../../../test-support/suites.rs"]
mod test_support;

mod animation;
mod camera;
mod camera_store;
mod complement;
#[path = "engine_evidence/main.rs"]
mod engine_evidence;
mod hierarchy;
mod item_parameters;
mod landscape;
mod lights;
mod map_archive;
mod material_animation;
#[path = "migration_equivalence/main.rs"]
mod migration_equivalence;
mod morph;
mod motion;
mod renderer_colour;
mod secondary_shadow;
mod shadow;
mod skin;
mod terrain_scene;
mod terrain_shadow;
mod texture_animation;
mod transform;
mod trig;
mod visibility;

#[test]
fn all_integration_sources_are_registered() -> std::io::Result<()> {
    test_support::verify(env!("CARGO_MANIFEST_DIR"), "suite.rs", &[])
}
