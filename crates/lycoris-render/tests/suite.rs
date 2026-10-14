//! Consolidated integration tests. Keep declarations unconditional and explicit.
//! Cargo/rustfmt follow every module; the guard detects unregistered sources.

#[path = "../../../test-support/suites.rs"]
mod test_support;

mod ambient;
mod common;
mod depth_of_field;
mod floor_morph;
mod fog;
mod kamikaze_sources;
mod lighting;
mod link_parent;
mod map_material;
mod map_pose;
mod map_scene;
mod material_state;
mod near_clip;
mod obi_package;
mod object_cull;
mod particle_draw;
mod pose;
mod published;
mod scene_preparation;
mod sprites;
mod text_layout;
mod transparent_override;
mod uv_shift;
mod view;
mod wave_filter;

#[test]
fn all_integration_sources_are_registered() -> std::io::Result<()> {
    test_support::verify(env!("CARGO_MANIFEST_DIR"), "suite.rs", &[])
}
