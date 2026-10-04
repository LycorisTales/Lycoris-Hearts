//! USA2F3338..3380: vibration CheckLoading is a global file predicate.
//! These controlled native status cuts do not manufacture a disc-read timer
//! or qualify positive Command80 metadata; startup and its refusal are real.
use super::*;
use crate::{
    accuracy::AccuracyPolicy,
    checkpoint::WorldState,
    commands::{
        DecodedCommand,
        request::{RequestOrigin, VibrationCommand},
    },
    vibration::VibState,
    world::{NoAssets, PlaybackPolicy},
};
use lycoris_core::GameBuild;
use std::io;

fn strict_world() -> World {
    World::new_session(
        GameBuild::Usa,
        PlaybackPolicy {
            accuracy: AccuracyPolicy::Strict,
            ..Default::default()
        },
    )
}
fn wait() -> TriggerRecord {
    TriggerRecord {
        kind: 2,
        flags: 1,
        ..Default::default()
    }
}

#[test]
fn constructor_idle_vibration_is_owned_in_strict_field_loading() {
    let mut world = strict_world();
    world.set_tick(31);
    assert!(!world.battle.active());
    assert_eq!(world.vibration.player.load_flags, 0);
    assert_eq!(world.vibration_sources.global_file_status, 0);
    let mut record = wait();
    assert_eq!(loading_mask(&mut world, &mut record), 0);
    assert!(world.accuracy_fault.is_none());
    let history = &world.loading.waits()[0];
    assert_eq!(history.owned_bits, 1);
    assert_eq!(history.policy_settled_bits, 0);
    assert_eq!(history.settled_tick, Some(31));
    assert!(
        !world
            .diagnostics()
            .iter()
            .any(|row| row.code == "session.trigger.loading_bit_unowned"
                || row.code == "accuracy.preview.fallback")
    );
}

#[test]
fn exact_player_read_state_and_global_file_read_bits_are_independent() {
    for (player, file, residual) in [
        (0, 0, 0),
        (1, 0, 0),
        (2, 0, 1),
        (3, 0, 0),
        (0x82, 4, 1),
        (0x81, 4, 0),
        (0x83, 4, 0),
        (0, 1, 1),
        (0, 2, 1),
        (0, 3, 1),
        (0, 4, 0),
        (0, 8, 0),
        (0, 0x100, 0),
        (0, 0x102, 1),
    ] {
        let mut world = strict_world();
        world.vibration.player.load_flags = player;
        world.vibration_sources.global_file_status = file;
        assert_eq!(
            loading_mask(&mut world, &mut wait()),
            residual,
            "player={player:#x}, file={file:#x}"
        );
        assert!(world.accuracy_fault.is_none());
        assert_eq!(world.loading.waits()[0].owned_bits, 1);
        assert_eq!(world.loading.waits()[0].policy_settled_bits, 0);
    }
}

#[test]
fn direct_or_paused_sequence_holds_type8_but_is_not_a_loading_read() -> io::Result<()> {
    let mut world = strict_world();
    world.vibration.direct_play(10, 192, 0);
    assert_eq!(world.vibration.player.state, VibState::Playing);
    assert!(world.vibration.holds_trigger8());
    assert_eq!(loading_mask(&mut world, &mut wait()), 0);
    world.vibration.pause(true)?;
    assert_eq!(world.vibration.player.state, VibState::Paused);
    assert!(world.vibration.holds_trigger8());
    assert_eq!(loading_mask(&mut world, &mut wait()), 0);
    assert!(world.accuracy_fault.is_none());
    Ok(())
}

#[test]
fn checkpoint_preserves_both_native_loading_causes_and_the_ready_cut() -> io::Result<()> {
    let mut world = strict_world();
    world.set_tick(31);
    world.vibration_sources.global_file_status = 2;
    let mut record = wait();
    assert_eq!(loading_mask(&mut world, &mut record), 1);
    let saved_record = record;
    let saved = WorldState::capture(&world);
    let saved_digest = world.seeded_digest("vibration-loading-cut".into());
    let complete = |world: &mut World, record: &mut TriggerRecord| {
        // Native raw-ready4 clears file reads; player state2 remains busy.
        world.set_tick(32);
        world.vibration_sources.global_file_status = 4;
        world.vibration.player.load_flags = 2;
        assert_eq!(loading_mask(world, record), 1);
        world.set_tick(33);
        world.vibration.player.load_flags = 1;
        assert_eq!(loading_mask(world, record), 0);
        assert!(world.accuracy_fault.is_none());
        let history = &world.loading.waits()[0];
        assert_eq!(history.owned_bits, 1);
        assert_eq!(history.policy_settled_bits, 0);
        assert_eq!(history.hold_runs, 2);
        assert_eq!(history.settled_tick, Some(33));
        world.seeded_digest("vibration-loading-cut".into())
    };
    let expected = complete(&mut world, &mut record);
    saved.restore(&mut world)?;
    world.set_tick(31);
    record = saved_record;
    assert_eq!(world.vibration_sources.global_file_status, 2);
    assert_eq!(world.vibration.player.load_flags, 0);
    assert_eq!(
        world.seeded_digest("vibration-loading-cut".into()),
        saved_digest
    );
    assert_eq!(complete(&mut world, &mut record), expected);
    Ok(())
}

#[test]
fn unqualified_global_command80_cannot_publish_or_clear_loading_state() {
    let mut world = strict_world();
    world.vibration_sources.global_file_status = 2;
    let before_player = world.vibration.clone();
    let before_source = world.vibration_sources.clone();
    let request = VibrationCommand {
        origin: RequestOrigin {
            tick: 0,
            slot: 1,
            mode: 3,
            script: 0,
        },
        command: DecodedCommand {
            offset: 12,
            header: 0x0000_0180,
            opcode: 0x80,
            argument: 0,
            operand_count: 1,
            keep_going: false,
            operands: vec![0],
        },
    };
    let error = world
        .vibration_command(&mut NoAssets, request, None)
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert!(error.to_string().contains("DataIndex member8"));
    assert_eq!(world.vibration, before_player);
    assert_eq!(world.vibration_sources, before_source);
    assert_eq!(loading_mask(&mut world, &mut wait()), 1);
}
