//! Explicit immutable map facts for synthetic fixtures without RBAD or SAF.
//! Invoke this only in providers whose complete fixture catalog contains no
//! raw RBAD, day/ambient/fog controllers or flare/glare renderer sources.
//! Production and unknown-source providers keep EventAssets' refusal defaults.

#![allow(unused_macros, unused_imports)] // Each integration target includes common independently.

macro_rules! empty_controller_fixture {
    () => {
        fn prepared_background_rbad(
            &mut self,
            _map: u32,
        ) -> std::io::Result<Option<lycoris_engine::world::background_global::PreparedRbad>> {
            Ok(Some(
                lycoris_engine::world::background_global::PreparedRbad::Absent,
            ))
        }
        fn admit_background_environment(
            &mut self,
            _map: u32,
            _phases: lycoris_engine::world::background_global::EnvironmentPhases,
            _phase_changes: bool,
        ) -> std::io::Result<()> {
            Ok(())
        }
        fn sample_map_fog_colour_at_frame(
            &mut self,
            _map: u32,
            _frame: f32,
        ) -> std::io::Result<Option<[f32; 3]>> {
            Ok(None)
        }
    };
}

pub(crate) use empty_controller_fixture;
