use super::*;
use crate::world::{PlaybackPolicy, World};
use lycoris_core::GameBuild;

fn field() -> World {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.application.installed = true;
    world.application.flags_176 = 0x20;
    world.map.displayed = Some(754);
    world
}

#[test]
fn start_edges_toggle_the_native_flag_and_preserve_unrelated_parameter_bits() {
    let mut world = field();
    world.system_parameters =
        super::super::system_parameters::SystemParameterState::from_app_flags_177(0x21);
    let entered = world.run_native_pause(true);
    assert!(entered.holds_simulation());
    assert_eq!(entered.transition, PauseTransition::Entered);
    assert_eq!(world.system_parameters.app_flags_177(), 0x61);
    assert_eq!(world.in_game_pause.master_volume_word, PAUSED_MASTER_VOLUME);
    for _ in 0..24 {
        assert_eq!(
            world.run_native_pause(false).transition,
            PauseTransition::Unchanged
        );
    }
    let exited = world.run_native_pause(true);
    assert!(!exited.holds_simulation());
    assert_eq!(exited.transition, PauseTransition::Exited);
    assert_eq!(world.system_parameters.app_flags_177(), 0x21);
    assert_eq!(world.in_game_pause.snapshot(), None);
    assert!(world.in_game_pause.is_pristine());
}

#[test]
fn real_lifecycle_blockers_refuse_start_including_transition_and_pending_task() {
    for blocker in 0..6 {
        let mut world = field();
        match blocker {
            0 => world.application.flags_176 = 0,
            1 => world.application.flags_174 = 4,
            2 => world.application.pending_1ac = true,
            3 => {
                world.system_parameters =
                    super::super::system_parameters::SystemParameterState::from_app_flags_177(2);
            }
            4 => {
                world.map.transition = Some(crate::world::MapTransition {
                    from_slot: 0,
                    to_slot: 1,
                    map: 754,
                    started_tick: 0,
                    fade_frames: 30,
                    state: 3,
                    flags: 0,
                    script_file_wait_remaining: 0,
                    saved_model_fast: false,
                })
            }
            5 => {
                world.movie.play(
                    0,
                    1,
                    crate::movie::PlayMovieCommand {
                        id: 1,
                        x: 0,
                        y: 0,
                        extra: 0,
                    },
                    false,
                    16,
                );
            }
            _ => unreachable!(),
        }
        let step = world.run_native_pause(true);
        assert_eq!(step.admission, PauseAdmission::Denied, "blocker {blocker}");
        assert!(!step.holds_simulation(), "blocker {blocker}");
        assert_eq!(world.system_parameters.app_flags_177() & 0x40, 0);
        assert!(world.in_game_pause.is_pristine());
    }
    let mut unqualified = World::new(GameBuild::Usa, PlaybackPolicy::default());
    assert_eq!(
        unqualified.run_native_pause(true).admission,
        PauseAdmission::Unknown
    );
    assert!(unqualified.in_game_pause.is_pristine());
}

#[test]
fn four_outer_runs_per_sign_frame_survive_checkpoint_copy_and_reentry() {
    let mut world = field();
    world.run_native_pause(true);
    let mut frames = vec![world.in_game_pause.snapshot().unwrap().frame];
    for _ in 1..20 {
        world.run_native_pause(false);
        frames.push(world.in_game_pause.snapshot().unwrap().frame);
    }
    assert_eq!(
        frames,
        [0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 0, 0, 0, 0]
    );
    let mut restored = world.clone();
    for _ in 0..17 {
        world.run_native_pause(false);
        restored.run_native_pause(false);
        assert_eq!(world.in_game_pause, restored.in_game_pause);
    }
    world.run_native_pause(true);
    world.run_native_pause(true);
    assert_eq!(
        world.in_game_pause.snapshot(),
        Some(PauseSprite { frame: 0 })
    );
}

#[test]
fn a_new_blocker_drops_effective_pause_and_restore_does_not_require_readmission() {
    let mut world = field();
    world.run_native_pause(true);
    world.application.pending_1ac = true;
    let step = world.run_native_pause(false);
    assert_eq!(step.transition, PauseTransition::Exited);
    assert_eq!(world.in_game_pause.master_volume_word, FULL_MASTER_VOLUME);
    assert_eq!(world.system_parameters.app_flags_177() & 0x40, 0x40);
    // CRadiApp::Pause(0) may always clear a stale requested flag.
    world.run_native_pause(true);
    assert_eq!(world.system_parameters.app_flags_177() & 0x40, 0);
}

#[test]
fn timed_and_debug_causes_hold_scene_without_inventing_manual_duck_or_sign() {
    let mut world = field();
    world.script_pause = super::super::script_pause::ScriptPauseFloat::from_bits(2.0f32.to_bits());
    let step = world.run_native_pause(false);
    assert!(step.holds_simulation());
    assert_eq!(step.mask, 0x10);
    assert_eq!(world.in_game_pause.snapshot(), None);
    assert_eq!(world.in_game_pause.master_volume_word, FULL_MASTER_VOLUME);
    // Entering manual pause while an existing cause holds the scene does
    // not execute the native first-entry duck a second time.
    world.run_native_pause(true);
    assert!(world.in_game_pause.snapshot().is_some());
    assert_eq!(world.in_game_pause.master_volume_word, FULL_MASTER_VOLUME);
    world.system_parameters =
        super::super::system_parameters::SystemParameterState::from_app_flags_177(0xc0);
    assert!(world.run_native_pause(true).holds_simulation());
    assert_eq!(world.system_parameters.app_flags_177(), 0xc0);
    assert_eq!(world.in_game_pause.snapshot(), None);
}

#[test]
fn storage_backpressure_blocks_the_start_edge_without_showing_manual_art() {
    let mut world = field();
    world.system_parameters =
        super::super::system_parameters::SystemParameterState::from_app_flags_177(4);
    let step = world.run_native_pause(true);
    assert_eq!(step.mask, 2);
    assert_eq!(world.system_parameters.app_flags_177(), 4);
    assert_eq!(world.in_game_pause.snapshot(), None);
    assert_eq!(world.in_game_pause.master_volume_word, FULL_MASTER_VOLUME);
}

#[test]
fn a_live_watcher_can_finish_timed_pause_without_running_the_held_scene() {
    let mut world = field();
    world.script_pause = super::super::script_pause::ScriptPauseFloat::from_bits(3.0f32.to_bits());
    for expected_mask in [16, 16, 0] {
        // Native GameTaskWatcher subtracts sync before SceneFirstProc.
        world.script_pause.watcher_tick(1.0);
        assert_eq!(world.run_native_pause(false).mask, expected_mask);
    }
    assert_eq!(world.in_game_pause.snapshot(), None);
    assert!(world.in_game_pause.is_pristine());
}
