use crate::common::{self, command, evd};
use lycoris_core::{DiskIndex, GameBuild, Tick};
use lycoris_engine::{
    accuracy::AccuracyPolicy,
    background::{BackgroundSlot, BackgroundSlots},
    interpreter::ScriptHost,
    session::PlaybackSession,
    wait::TriggerRecord,
    world::{EventAssets, MapResource, PlaybackPolicy, World, WorldHost},
};
use lycoris_formats::catalog;
use std::io;

struct NoAssets;
impl EventAssets for NoAssets {}

fn preview(runs: u32) -> World {
    World::new(
        GameBuild::Debug,
        PlaybackPolicy {
            accuracy: AccuracyPolicy::Preview,
            loading_wait_runs: runs,
            ..PlaybackPolicy::default()
        },
    )
}

fn record(flags: u16) -> TriggerRecord {
    TriggerRecord {
        kind: 2,
        flags,
        ..TriggerRecord::default()
    }
}

fn check(world: &mut World, record: &mut TriggerRecord) -> Option<bool> {
    WorldHost {
        world,
        assets: &mut NoAssets,
    }
    .check_trigger_mut(record)
}

fn background_status(world: &mut World, status: u16) {
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|index| {
        if index == 0 {
            BackgroundSlot {
                map: 303,
                status,
                flags: 0,
                resource: Some(MapResource {
                    serial: 1,
                    map: 303,
                    disk: Some(DiskIndex(catalog::MAP_BASE + 303)),
                }),
            }
        } else {
            BackgroundSlot {
                map: 0,
                status: 0,
                flags: 0,
                resource: None,
            }
        }
    }));
}

#[test]
fn residual_bit_does_not_reactivate_when_an_earlier_bit_becomes_busy() {
    // Bit 5 answers the background slot. Bit 6 is an unowned drive question
    // held by explicit Preview policy. After A clears, only B may be retested.
    let mut world = preview(2);
    let mut pending = record(0x0060);
    background_status(&mut world, 4);
    world.set_tick(1);
    assert_eq!(check(&mut world, &mut pending), Some(true));
    assert_eq!(pending.flags, 0x0040);
    assert_eq!(world.loading.waits()[0].flags, 0x0060);
    assert_eq!(world.loading.waits()[0].held_bits, 0x0040);

    background_status(&mut world, 2);
    world.set_tick(2);
    assert_eq!(check(&mut world, &mut pending), Some(true));
    assert_eq!(pending.flags, 0x0040, "a cleared native bit cannot return");
    world.set_tick(3);
    assert_eq!(check(&mut world, &mut pending), Some(false));
    assert_eq!(pending.flags, 0);
    let row = &world.loading.waits()[0];
    assert_eq!(row.flags, 0x0060);
    assert_eq!(row.held_bits, 0);
    assert_eq!(row.hold_runs, 2);
    assert_eq!(row.settled_tick, Some(3));
}

#[test]
fn simultaneous_records_keep_independent_duration_even_with_equal_masks() {
    let mut world = preview(2);
    let mut first = record(0x0008);
    let mut equal = record(0x0008);
    let mut different = record(0x0040);
    world.set_tick(10);
    for pending in [&mut first, &mut equal, &mut different] {
        assert_eq!(check(&mut world, pending), Some(true));
        assert_eq!(check(&mut world, pending), Some(true));
        assert_eq!(pending.loading.held_runs, 1, "duplicate check in one Run");
    }
    assert_eq!(world.loading.waits().len(), 3);
    assert_eq!(world.loading.hold_runs, 3);

    world.set_tick(11);
    assert_eq!(check(&mut world, &mut first), Some(true));
    assert_eq!(check(&mut world, &mut equal), Some(true));
    assert_eq!(check(&mut world, &mut different), Some(true));
    world.set_tick(12);
    for pending in [&mut first, &mut equal, &mut different] {
        assert_eq!(check(&mut world, pending), Some(false));
    }
    assert_eq!(world.loading.hold_runs, 6);
    assert_eq!(
        world
            .loading
            .waits()
            .iter()
            .map(|row| row.hold_runs)
            .collect::<Vec<_>>(),
        vec![2, 2, 2]
    );
    assert_eq!(
        world
            .loading
            .waits()
            .iter()
            .map(|row| row.flags)
            .collect::<Vec<_>>(),
        vec![0x0008, 0x0008, 0x0040]
    );

    // A later record with the same mask starts its own clock and account row.
    let mut later = record(0x0008);
    assert_eq!(check(&mut world, &mut later), Some(true));
    assert_eq!(later.loading.held_runs, 1);
    assert_eq!(world.loading.waits().len(), 4);
}

#[test]
fn strict_native_bits_and_reserved_tail_preserve_the_residual() {
    let mut world = World::new(GameBuild::Debug, PlaybackPolicy::default());
    background_status(&mut world, 2);
    world.event_file_ready_tick = 4;
    let mut pending = record(0x0120);
    world.set_tick(1);
    assert_eq!(check(&mut world, &mut pending), Some(true));
    assert_eq!(pending.flags, 0x0120);
    background_status(&mut world, 4);
    world.set_tick(2);
    assert_eq!(check(&mut world, &mut pending), Some(true));
    assert_eq!(pending.flags, 0x0100);
    world.set_tick(4);
    assert_eq!(check(&mut world, &mut pending), Some(false));
    assert_eq!(pending.flags, 0);
    assert_eq!(world.loading.waits()[0].owned_bits, 0x0120);
    assert_eq!(world.loading.waits()[0].policy_settled_bits, 0);

    let mut reserved = record(0x0800);
    assert_eq!(check(&mut world, &mut reserved), Some(true));
    assert_eq!(reserved.flags, 0x0800);
    assert_eq!(world.loading.waits()[1].owned_bits, 0x0800);
    assert!(
        WorldHost {
            world: &mut world,
            assets: &mut NoAssets
        }
        .accuracy_fault()
        .is_none()
    );
}

#[test]
fn a_legacy_value_check_is_a_fresh_one_shot() {
    let mut world = preview(2);
    world.set_tick(1);
    let mut assets = NoAssets;
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut assets,
    };
    assert_eq!(host.check_trigger(record(0x0008)), Some(true));
    assert_eq!(host.check_trigger(record(0x0008)), Some(true));
    assert_eq!(world.loading.waits().len(), 2);
    assert_eq!(world.loading.hold_runs, 2);
}

fn authored_session(runs: u32) -> io::Result<PlaybackSession> {
    let mut words = vec![0, 0];
    // Background is already idle, leaving only the preview drive bit pending.
    words.extend(command(0x03, 0, &[(0x0028 << 16) | 2]));
    words.extend(command(0x0f, 0, &[]));
    words.extend(command(0x00, 0, &[]));
    let mut options = common::session_options();
    options.policy = PlaybackPolicy {
        accuracy: AccuracyPolicy::Preview,
        loading_wait_runs: runs,
        ..PlaybackPolicy::default()
    };
    PlaybackSession::start(common::prepared(evd(&words)), Box::new(NoAssets), options)
}

fn active_loading(session: &PlaybackSession) -> TriggerRecord {
    session
        .interpreter()
        .slots()
        .iter()
        .flat_map(|slot| slot.triggers.iter().flatten())
        .find(|record| record.kind == 2)
        .copied()
        .expect("authored loading record remains installed")
}

#[test]
fn seek_restores_a_partial_mask_and_its_counter_without_new_account_rows() -> io::Result<()> {
    let mut straight = authored_session(130)?;
    straight.advance(125)?;
    let at_125 = active_loading(&straight);
    assert_eq!(at_125.flags, 0x0008);
    assert_eq!(at_125.loading.held_runs, 124);
    assert_eq!(straight.world().loading.waits().len(), 1);
    assert!(straight.checkpoints().ticks().contains(&120));

    straight.advance(10)?;
    let expected = straight.world().loading.clone();
    let expected_tick = straight.tick();

    let mut replay = authored_session(130)?;
    replay.advance(135)?;
    replay.seek(Tick(125), |_| false)?;
    assert_eq!(active_loading(&replay), at_125);
    assert_eq!(replay.world().loading.waits().len(), 1);
    replay.advance(10)?;
    assert_eq!(replay.tick(), expected_tick);
    assert_eq!(replay.world().loading, expected);
    assert_eq!(replay.world().loading.waits().len(), 1);
    Ok(())
}

#[test]
fn strict_unsupported_arm_rolls_back_residual_account_and_script_state() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(command(0x03, 0, &[(0x0160 << 16) | 2]));
    words.extend(command(0x0f, 0, &[]));
    let mut options = common::session_options();
    options.policy = PlaybackPolicy::default();
    let mut session =
        PlaybackSession::start(common::prepared(evd(&words)), Box::new(NoAssets), options)?;
    session.run()?;
    let before = active_loading(&session);
    let before_account = session.world().loading.clone();
    let before_trace = session.interpreter().trace().len();
    let error = session
        .run()
        .expect_err("manager bit 0x0040 is unsupported in Strict");
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    let fault = error
        .get_ref()
        .and_then(|source| source.downcast_ref::<lycoris_engine::accuracy::UnsupportedBehavior>())
        .expect("typed strict refusal");
    assert_eq!(fault.finding, "SC17");
    assert_eq!(session.tick(), Tick(1));
    assert_eq!(active_loading(&session), before);
    assert_eq!(session.world().loading, before_account);
    assert_eq!(session.interpreter().trace().len(), before_trace);
    assert_eq!(session.accuracy_stop(), Some(fault));
    Ok(())
}

#[test]
fn accounting_capacity_does_not_change_an_unrecorded_waits_duration() {
    use lycoris_engine::world::loading::MAX_WAITS;

    let mut world = preview(2);
    for index in 0..=MAX_WAITS {
        let mut pending = record(0x0008);
        let start = (index as u64) * 3 + 1;
        for tick in start..start + 2 {
            world.set_tick(tick);
            assert_eq!(check(&mut world, &mut pending), Some(true));
        }
        world.set_tick(start + 2);
        assert_eq!(check(&mut world, &mut pending), Some(false));
        assert_eq!(pending.loading.held_runs, 2);
        if index == MAX_WAITS {
            assert_eq!(pending.loading.accounting_row, None);
        }
    }
    assert_eq!(world.loading.waits().len(), MAX_WAITS);
    assert_eq!(world.loading.dropped, 1);
    assert_eq!(world.loading.hold_runs, (MAX_WAITS as u64 + 1) * 2);
    assert_eq!(world.loading.checks, (MAX_WAITS as u64 + 1) * 3);
}

#[test]
fn authored_check_now_is_a_readiness_probe_without_an_installed_timer() -> io::Result<()> {
    use crate::common::header;

    fn check_now_words(mask: u16, keep_going: bool) -> [u32; 2] {
        [
            header(0x03, 1, 0x80, keep_going),
            (u32::from(mask) << 16) | 2,
        ]
    }
    fn check_result(session: &PlaybackSession) -> u8 {
        (session
            .interpreter()
            .slot(0)
            .expect("script slot")
            .values
            .mode
            >> 2)
            & 1
    }
    fn no_installed_wait(session: &PlaybackSession) {
        assert!(
            session
                .interpreter()
                .slot(0)
                .expect("script slot")
                .triggers
                .iter()
                .all(Option::is_none)
        );
        assert!(session.world().loading.waits().is_empty());
        assert_eq!(session.world().loading.hold_runs, 0);
    }

    // Two authored checks in one Run and another on the next Run must not
    // restart Preview's artificial duration. The value 1101 is the readiness
    // answer, not a stored type-2 wait.
    let mut words = vec![0, 0];
    words.extend(check_now_words(0x0008, true));
    words.extend(check_now_words(0x0008, false));
    words.extend(check_now_words(0x0008, false));
    words.extend(command(0x00, 0, &[]));
    let mut options = common::session_options();
    options.policy = PlaybackPolicy {
        accuracy: AccuracyPolicy::Preview,
        loading_wait_runs: 20,
        ..PlaybackPolicy::default()
    };
    let mut preview =
        PlaybackSession::start(common::prepared(evd(&words)), Box::new(NoAssets), options)?;
    preview.run()?;
    assert_eq!(check_result(&preview), 0);
    assert_eq!(preview.world().loading.checks, 2);
    no_installed_wait(&preview);
    preview.run()?;
    assert_eq!(check_result(&preview), 0);
    assert_eq!(preview.world().loading.checks, 3);
    no_installed_wait(&preview);

    let mut words = vec![0, 0];
    words.extend(command(0x40, 0x01, &[303]));
    words.extend(check_now_words(0x0020, false));
    let mut options = common::session_options();
    options.policy = PlaybackPolicy {
        accuracy: AccuracyPolicy::Preview,
        map_load_completes_immediately: false,
        loading_wait_runs: 20,
        ..PlaybackPolicy::default()
    };
    let mut held =
        PlaybackSession::start(common::prepared(evd(&words)), Box::new(NoAssets), options)?;
    held.run()?;
    assert_eq!(held.world().map.slots.slots()[1].status & 3, 2);
    held.run()?;
    assert_eq!(check_result(&held), 1);
    assert_eq!(held.world().loading.checks, 1);
    no_installed_wait(&held);

    let mut words = vec![0, 0];
    words.extend(check_now_words(0x0020, false));
    let mut idle = PlaybackSession::start(
        common::prepared(evd(&words)),
        Box::new(NoAssets),
        common::session_options(),
    )?;
    idle.run()?;
    assert_eq!(check_result(&idle), 0);
    assert_eq!(idle.world().loading.checks, 1);
    no_installed_wait(&idle);
    Ok(())
}

#[test]
fn global_storage_receipt_holds_new_requests_and_restores_pending_state() -> io::Result<()> {
    use lycoris_engine::world::talk_resources::{LoadAdmission, SourceSpan as TalkSpan};
    use lycoris_engine::{
        character_files::{CharacterFileKey, SourceSpan},
        checkpoint::WorldState,
    };
    for kind in 0..7 {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        world.storage_queue_idle = Some(true);
        assert_eq!(check(&mut world, &mut record(0x8000)), Some(false));
        let idle = WorldState::capture(&world);
        match kind {
            0 => {
                world.packing_files.load(0, 1, Some(32), true);
            }
            1 => {
                world.character_files.load(
                    CharacterFileKey::action(1, 0),
                    Some(SourceSpan {
                        disk: 1,
                        offset: 0,
                        length: 32,
                    }),
                    None,
                );
            }
            2 => {
                world.talk_resources.load_fixed(
                    1,
                    TalkSpan {
                        disk: 1,
                        length: 32,
                        sector: 0,
                    },
                    LoadAdmission::Pending,
                );
            }
            3 => background_status(&mut world, 2),
            4 => {
                world.application.set_process_task(3, 2);
            }
            5 => world.application.request_talk_primitive(),
            6 => world.event_file_ready_tick = u64::MAX,
            _ => unreachable!(),
        }
        assert_eq!(
            check(&mut world, &mut record(0x8000)),
            Some(true),
            "pending request kind {kind}"
        );
        let pending = WorldState::capture(&world);
        idle.restore(&mut world)?;
        assert_eq!(check(&mut world, &mut record(0x8000)), Some(false));
        pending.restore(&mut world)?;
        assert_eq!(
            check(&mut world, &mut record(0x8000)),
            Some(true),
            "restored request kind {kind}"
        );
    }
    Ok(())
}

#[test]
fn global_storage_provider_busy_is_not_overridden_by_empty_engine_requests() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.storage_queue_idle = Some(false);
    assert_eq!(check(&mut world, &mut record(0x8000)), Some(true));
    world.storage_queue_idle = Some(true);
    assert_eq!(check(&mut world, &mut record(0x8000)), Some(false));
    assert!(
        world
            .loading
            .waits()
            .iter()
            .all(|row| row.policy_settled_bits == 0)
    );
    Ok(())
}
