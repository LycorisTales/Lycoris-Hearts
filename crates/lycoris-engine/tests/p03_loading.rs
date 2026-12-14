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
fn a_replay_restores_a_partial_mask_and_its_counter_without_new_account_rows() -> io::Result<()> {
    let mut straight = authored_session(130)?;
    straight.record_inputs(true);
    straight.advance(125)?;
    let at_125 = active_loading(&straight);
    assert_eq!(at_125.flags, 0x0008);
    assert_eq!(at_125.loading.held_runs, 124);
    assert_eq!(straight.world().loading.waits().len(), 1);

    straight.advance(10)?;
    let expected = straight.world().loading.clone();
    let expected_tick = straight.tick();

    let (mut replay, _) = common::replay_to(
        authored_session(130)?,
        &common::recorded(&mut straight)?,
        125,
    )?;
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
fn linked_work_holds_each_character_wait_until_it_finishes() -> io::Result<()> {
    let mut world = preview(0);
    world.model_reads_idle = Some(true);
    world.actors.create(7, 0, None, 1)?;
    world.actors.create(317, 7 << 8, None, 1)?;
    let child = world.actors.find(317, 0).unwrap();
    for bits in [1, 4, 0x100] {
        world.actors.get_mut(child).unwrap().shared_model_load = Some(bits);
        let mut pending = record(0x98);
        assert_eq!(check(&mut world, &mut pending), Some(true));
        assert_eq!(pending.flags, 0x98);
        world.actors.get_mut(child).unwrap().shared_model_load = Some(0);
        assert_eq!(check(&mut world, &mut pending), Some(false));
    }
    Ok(())
}

#[test]
fn time_change_waits_for_character_attachments() -> io::Result<()> {
    use lycoris_engine::world::clock::TimeTransition;
    let mut world = preview(0);
    world.map.time_transition = Some(TimeTransition {
        mode: 1,
        target_hour: 0,
        target_minute: 1,
        step: 4,
        sub_state: 10,
        started_tick: 0,
        applied_tick: None,
        load_hold: 0,
    });
    world.actors.create(7, 0, None, 1)?;
    let id = world.actors.find(7, 0).unwrap();
    world.actors.get_mut(id).unwrap().shared_model_load = Some(4);
    world.run_time_transition()?;
    assert_eq!(world.map.time_transition.unwrap().sub_state, 10);
    world.actors.get_mut(id).unwrap().shared_model_load = Some(0);
    world.run_time_transition()?;
    assert_eq!(world.map.time_transition.unwrap().sub_state, 12);
    Ok(())
}

#[test]
fn preview_keeps_selected_file_pending_through_map_cleanup() -> io::Result<()> {
    let mut world = preview(0);
    world.script_files.request(7);
    world.map.transition = Some(lycoris_engine::world::MapTransition {
        from_slot: 1,
        to_slot: 0,
        map: 1,
        started_tick: 0,
        fade_frames: 0,
        state: 9,
        flags: 0,
        script_file_wait_remaining: 0,
        saved_model_fast: false,
    });
    let mut pending = record(0x100);
    assert_eq!(check(&mut world, &mut pending), Some(true));
    world.run_background(&mut NoAssets, 1.)?;
    assert_eq!(world.map.transition.unwrap().state, 9);
    world.script_files.commit(0, Some(7));
    assert_eq!(check(&mut world, &mut pending), Some(false));
    world.run_background(&mut NoAssets, 1.)?;
    assert_eq!(world.map.transition.unwrap().state, 10);
    Ok(())
}

#[test]
fn missing_script_keeps_the_loaded_file() -> io::Result<()> {
    struct Missing;
    impl EventAssets for Missing {
        fn script_file_status(
            &mut self,
            _: i32,
        ) -> io::Result<Option<lycoris_engine::world::script_files::Readiness>> {
            Ok(Some(
                lycoris_engine::world::script_files::Readiness::Missing,
            ))
        }
    }
    let mut world = preview(0);
    world.event_file = Some(5);
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut Missing,
    };
    host.load_script_file(7)?;
    assert!(!host.script_file_pending());
    assert_eq!(world.event_file, Some(5));
    Ok(())
}

#[test]
fn pending_ui_reads_hold_storage_but_attachment_work_does_not() -> io::Result<()> {
    let mut world = preview(0);
    world.storage_queue_idle = Some(true);
    world.battle.sources.textures.insert(2, (0, 1, 0, false));
    world.battle.sources.pafs.insert(3, 1);
    let mut wait = record(0x8206);
    assert_eq!(check(&mut world, &mut wait), Some(true));
    assert_eq!(wait.flags, 0x8206);
    world.battle.sources.ready_textures.insert(2);
    world.battle.sources.ready_pafs.insert(3);
    world.actors.create(7, 0, None, 1)?;
    let id = world.actors.find(7, 0).unwrap();
    world.actors.get_mut(id).unwrap().shared_model_load = Some(4);
    assert_eq!(check(&mut world, &mut wait), Some(false));
    assert_eq!(check(&mut world, &mut record(0x10)), Some(true));
    Ok(())
}

#[test]
fn schedule_wait_uses_the_provider_even_without_a_resident_schedule() {
    struct Source(bool);
    impl EventAssets for Source {
        fn schedule_reads_idle(&self) -> Option<bool> {
            Some(self.0)
        }
    }
    let mut world = preview(0);
    let mut wait = record(0x400);
    for idle in [false, true] {
        let mut host = WorldHost {
            world: &mut world,
            assets: &mut Source(idle),
        };
        assert_eq!(host.check_trigger_mut(&mut wait), Some(!idle));
    }
}
