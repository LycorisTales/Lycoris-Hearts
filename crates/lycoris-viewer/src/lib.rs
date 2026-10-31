//! Lycoris research viewer: the inspector, model and map workspaces, the
//! cutscene and movie viewers, and the capture harness. It draws through the
//! game's own presentation crate, `lycoris-app`, whose modules it reaches as
//! `crate::...` through the import below.
#![cfg_attr(not(any(debug_assertions, feature = "debug-ui")), allow(dead_code))]

#[allow(unused_imports)]
use lycoris_app::*;

mod browser;
mod console_compare;
mod live_actors;
mod map_workspace;
mod maps_tab;
mod model_view;
mod profile_tab;
mod shadow_gpu;
mod shell;
mod viewer;
mod viewport;

use std::process::ExitCode;

/// Run the research viewer.
pub fn run_viewer() -> ExitCode {
    let result = viewer::run();
    // A run that ends before the capture filled still writes what it holds.
    let _ = media_output::flush_audio_dump();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("application_failed: {error}");
            ExitCode::FAILURE
        }
    }
}
