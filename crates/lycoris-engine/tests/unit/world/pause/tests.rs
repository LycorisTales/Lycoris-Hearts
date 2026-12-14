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
fn second_sample_observes_transition_without_repeating_entry() {
    let mut world = field();
    assert_eq!(world.run_native_pause(true).mask, 1);
    let entry = world.in_game_pause;
    world.application.pending_1ac = true;
    assert_eq!(world.scene_pause_mask(), 0);
    assert_eq!(world.in_game_pause, entry);
}

#[test]
fn start_edges_toggle_the_pause_flag_and_preserve_unrelated_parameter_bits() {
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
