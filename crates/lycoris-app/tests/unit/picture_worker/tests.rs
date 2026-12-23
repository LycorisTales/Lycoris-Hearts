use super::*;

#[test]
fn visual_map_batch_validates_once_and_never_returns_changed_source_results() -> io::Result<()> {
    use std::cell::Cell;
    struct Source {
        scans: Cell<u32>,
        version: Cell<u32>,
    }
    impl AssetSource for Source {
        fn revision(&self) -> io::Result<lycoris_formats::revision::SourceRevision> {
            self.scans.set(self.scans.get() + 1);
            Ok(lycoris_formats::revision::SourceRevision::Folder {
                root: format!("fixture-{}", self.version.get()).into(),
                files: Vec::new(),
            })
        }
        fn indices(&self) -> Vec<DiskIndex> {
            Vec::new()
        }
        fn size(&self, _: DiskIndex) -> io::Result<u64> {
            Err(io::Error::other("unused"))
        }
        fn read_range(&self, _: DiskIndex, _: u64, _: u64) -> io::Result<Vec<u8>> {
            Err(io::Error::other("unused"))
        }
    }
    let source = Source {
        scans: Cell::new(0),
        version: Cell::new(0),
    };
    let keys = [
        MapKey {
            map: 6,
            revision: 0,
        },
        MapKey {
            map: 7,
            revision: 0,
        },
    ];
    let results = prepare_validated_map_batch(&source, &keys, |_, key| {
        if key.map == 7 {
            Err(io::Error::other("malformed map"))
        } else {
            Ok(key.map)
        }
    })?;
    assert_eq!(source.scans.get(), 2);
    assert_eq!(*results[0].as_ref().unwrap(), 6);
    assert!(
        results[1]
            .as_ref()
            .unwrap_err()
            .to_string()
            .contains("malformed map")
    );
    let results = prepare_validated_map_batch(&source, &keys, |_, key| {
        source.version.set(1);
        Ok(key.map)
    });
    assert!(results.unwrap_err().to_string().contains("source changed"));
    assert_eq!(source.scans.get(), 4);
    assert!(prepare_validated_map_batch(&source, &[keys[0]; 5], |_, key| Ok(key.map)).is_err());
    assert_eq!(
        source.scans.get(),
        4,
        "oversized batch must fail before source work"
    );
    Ok(())
}

/// [`map_scene_fixture`] with the receiver every shipped map's terrain
/// makes it.
fn empty_map_scene(map: u32, revision: u64, bytes: usize) -> PreparedMapScene {
    map_scene_fixture(map, revision, bytes, true)
}
use crate::playback::{FRAME_BUFFER_SETS, SelectionBasis};
use lycoris_core::{SessionGeneration, Tick};
use lycoris_engine::{
    history::{HistoryLimits, TickHistory},
    session::{CameraPresentation, MapPresentation, MessagePresentation, TickSnapshot},
};
fn snapshot(tick: u64) -> TickSnapshot {
    TickSnapshot {
        global_visual: Default::default(),
        background_query: Default::default(),
        tick: Tick(tick),
        generation: SessionGeneration(1),
        sync: 1.0,
        actors: Vec::new(),
        poses: Vec::new(),
        camera_frame: None,
        // A closed window, published by the message runtime itself rather
        // than hand-built here, so the fixture cannot drift from what a
        // real Run publishes.
        message: lycoris_engine::message::TalkRuntime::default().snapshot(tick),
        audio: lycoris_engine::world::AudioPublication::default(),
        face: lycoris_engine::face::FacePublication::default(),
        debug_text: lycoris_engine::debug_text::DebugTextState::default(),
        in_game_pause: None,
        #[cfg(feature = "step2-debug")]
        debug_menu: None,
        #[cfg(feature = "step2-debug")]
        debug_free_camera: None,
        camera: CameraPresentation {
            position: lycoris_engine::placement::Vector3::ZERO,
            target: lycoris_engine::placement::Vector3::ZERO,
            fov: 0.0,
            selected: None,
            widescreen: false,
            rail_busy: false,
            event_framing: false,
        },
        camp_menu: None,
        camp_presentation: None,
        messages: MessagePresentation {
            open_windows: Vec::new(),
            unresolved_commands: 0,
        },
        map: MapPresentation {
            projectors: Default::default(),
            renderer_constructor_flags_59d: None,
            object_registration: 0,
            background_owner: None,
            root_position_before_animation: None,
            environment_phases: None,
            object_display: Vec::new(),
            object_rates: Vec::new(),
            palette_morphs: Vec::new(),
            waves: Vec::new(),
            lens_flares: std::sync::Arc::from([]),

            environment_colour: None,
            ambient: None,
            camp_clear: false,
            environment_colour_animation_active: false,
            camera_fog: Default::default(),
            hemisphere: [None; 2],
            light_filters: Default::default(),
            colour_rate: [1.0; 4],
            background_tint: [128; 3],
            focus: lycoris_engine::depth_of_field::FocusDepthState::off(),
            animation: lycoris_engine::world::map_animation::MapAnimationClock::default(),
            object_animation: Default::default(),
            displayed: None,
            transition: None,
            slots: [(0, 0); 4],
            // The unstated world clock: both counters at 0, day frame 0.
            clock: lycoris_engine::world::clock::WorldClock::default(),
            visibility: Default::default(),
            landscape_visibility: Default::default(),
            object_visibility: Default::default(),
            lod_members: Default::default(),
            field_landscape_digest: None,
        },
        fade: [None; 3],
        dissolve: None,
        battle_in: None,
        myopia: None,
        mosaics: Vec::new(),
        battle_windows: None,
        script_sprites: Vec::new(),
        // Additive publication fields: this fixture states them at their
        // empty value rather than pinning what another stage publishes.
        particles: Default::default(),
        sprites: Vec::new(),
        tails: Vec::new(),
        kh2_trails: Vec::new(),
        kh2_frame_history: false,
        particle_map: None,
        particle_actors: Vec::new(),
        active_slots: vec![0],
        script_files: Default::default(),
        script_file_ready_tick: 0,
        commands: 0,
    }
}

#[test]
fn the_mailbox_hands_back_the_newest_eligible_tick_and_releases_the_rest() -> Result<(), String> {
    let mut history = TickHistory::new(HistoryLimits::default());
    let mailbox = SnapshotMailbox::new(FRAME_BUFFER_SETS);
    for tick in 1..=3 {
        let _ = history.append(snapshot(tick));
        if let Some(lease) = history.acquire_latest() {
            let _ = mailbox.offer(lease, 0);
        }
    }
    // Audio has reached tick 2: tick 3 exists but is not due yet.
    let lease = mailbox
        .take_newest_at_or_before(Tick(2))
        .ok_or("tick 2 is retained")?;
    assert_eq!(lease.tick().0, 2);
    // Tick 1 was released rather than left for a collector.
    assert_eq!(mailbox.stats().superseded, 1);
    drop(lease);
    let lease = mailbox
        .take_newest_at_or_before(Tick(9))
        .ok_or("tick 3 is retained")?;
    assert_eq!(lease.tick().0, 3);
    Ok(())
}

#[test]
fn ordered_mailbox_preserves_oldest_dependencies_capacity_and_exact_hold() -> Result<(), String> {
    let mut history = TickHistory::new(HistoryLimits::default());
    let mailbox = SnapshotMailbox::new(2);
    mailbox.require_ordered(0);
    for tick in 1..=3 {
        history
            .append(snapshot(tick))
            .map_err(|error| format!("{error:?}"))?;
        let lease = history.acquire_latest().ok_or("ordered lease missing")?;
        if tick <= 2 {
            mailbox
                .offer(lease, 0)
                .map_err(|error| format!("{error:?}"))?;
        } else {
            assert_eq!(
                mailbox.offer(lease, 0),
                Err(crate::playback::MailboxRefusal::Full)
            );
        }
    }
    assert!(mailbox.ordered());
    assert!(!mailbox.has_capacity_in_epoch(0));
    assert!(!should_catch_up_after_preparation(
        &mailbox,
        Tick(1),
        Some((0, Tick(3))),
        0,
        false
    ));
    let first = mailbox
        .take_exact_in_epoch(Tick(3), 0)
        .ok_or("held predecessor missing")?;
    assert_eq!(first.tick(), Tick(1));
    drop(first);
    assert!(mailbox.has_capacity_in_epoch(0));
    mailbox
        .offer(
            history
                .acquire(Tick(3))
                .ok_or("refused lease no longer in history")?,
            0,
        )
        .map_err(|error| format!("{error:?}"))?;
    for tick in [2, 3] {
        let lease = mailbox
            .take_newest_in_epoch(Tick(99), 0)
            .ok_or("ordered predecessor missing")?;
        assert_eq!(lease.tick(), Tick(tick));
    }
    assert_eq!(mailbox.stats().superseded, 0);
    mailbox.retire(SessionGeneration(2), 8);
    assert!(!mailbox.ordered());
    Ok(())
}

#[test]
fn post_preparation_catch_up_uses_the_newest_due_snapshot_once() -> Result<(), String> {
    let mailbox = SnapshotMailbox::new(8);
    let mut history = TickHistory::new(HistoryLimits::default());
    for tick in 101..=106 {
        let _ = history.append(snapshot(tick));
        let lease = history.acquire_latest().ok_or("missing snapshot lease")?;
        mailbox
            .offer(lease, 0)
            .map_err(|error| format!("offer failed: {error:?}"))?;
    }
    assert!(should_catch_up_after_preparation(
        &mailbox,
        Tick(100),
        Some((0, Tick(104))),
        0,
        false,
    ));
    assert!(
        !should_catch_up_after_preparation(&mailbox, Tick(100), Some((0, Tick(104))), 0, true,),
        "the retry is forced through so a slow worker cannot chase forever"
    );
    assert!(
        !should_catch_up_after_preparation(&mailbox, Tick(104), Some((0, Tick(104))), 0, false,),
        "future tick 105 is not eligible and cannot supersede tick 104"
    );
    assert!(
        !should_catch_up_after_preparation(&mailbox, Tick(100), Some((1, Tick(106))), 0, false,),
        "another session epoch cannot replace this packet"
    );
    Ok(())
}

#[test]
fn selection_by_audio_position_never_shows_a_future_tick() -> Result<(), String> {
    let mut history = TickHistory::new(HistoryLimits::default());
    let mailbox = SnapshotMailbox::new(8);
    for tick in 1..=5 {
        let _ = history.append(snapshot(tick));
        if let Some(lease) = history.acquire_latest() {
            let _ = mailbox.offer(lease, 0);
        }
    }
    let selector = PictureSelector::default();
    // Two ticks of audio at 48 kHz.
    let (eligible, basis) = selector.eligible(Some((48_000 * 2 / 60, 48_000)), 0);
    assert_eq!(basis, SelectionBasis::AudioTimeline);
    let lease = mailbox
        .take_newest_at_or_before(eligible)
        .ok_or("an eligible tick")?;
    assert!(lease.tick().0 <= eligible.0);
    assert_eq!(lease.tick().0, 2);
    Ok(())
}

#[test]
fn an_old_epoch_read_cannot_consume_the_first_new_epoch_lease() -> Result<(), String> {
    let mailbox = SnapshotMailbox::new(3);
    let mut history = TickHistory::new(HistoryLimits::default());
    mailbox.retire(SessionGeneration(1), 7);
    // The worker read epoch 7, but a new epoch retires it before mailbox take.
    mailbox.retire(SessionGeneration(1), 8);
    let _ = history.append(snapshot(1));
    let lease = history.acquire_latest().ok_or("missing new-seek lease")?;
    mailbox
        .offer(lease, 8)
        .map_err(|error| format!("new-seek offer: {error:?}"))?;
    assert!(mailbox.take_newest_in_epoch(Tick(118), 7).is_none());
    assert_eq!(mailbox.stats().taken, 0);
    assert_eq!(mailbox.newest_tick(), Some(1));
    let lease = mailbox
        .take_newest_in_epoch(Tick(1), 8)
        .ok_or("old consumer lost new seek lease")?;
    assert_eq!(lease.tick(), Tick(1));
    assert_eq!(mailbox.stats().superseded, 0);
    assert!(
        mailbox.offer(lease, 7).is_err(),
        "a stale producer cannot repopulate the new epoch"
    );
    Ok(())
}

#[test]
fn a_full_mailbox_supersedes_the_oldest_and_never_the_newest() -> Result<(), String> {
    let mut history = TickHistory::new(HistoryLimits::default());
    let mailbox = SnapshotMailbox::new(2);
    let mut refusals = 0;
    for tick in 1..=4 {
        let _ = history.append(snapshot(tick));
        if let Some(lease) = history.acquire_latest()
            && mailbox.offer(lease, 0).is_err()
        {
            refusals += 1;
        }
    }
    assert_eq!(refusals, 2, "two offers superseded an older lease");
    let lease = mailbox
        .take_newest_at_or_before(Tick(4))
        .ok_or("the newest survives")?;
    assert_eq!(lease.tick().0, 4);
    Ok(())
}

/// One snapshot displaying a map, everything else as [`snapshot`] states it.
fn snapshot_on_map(tick: u64, map: u32) -> TickSnapshot {
    let clock = lycoris_engine::world::clock::WorldClock::default();
    let (owner, phases) = empty_map_phase_owner(map, clock);
    TickSnapshot {
        map: MapPresentation {
            projectors: Default::default(),
            renderer_constructor_flags_59d: None,
            object_registration: 0,
            background_owner: Some(owner),
            root_position_before_animation: None,
            environment_phases: Some(phases),
            object_display: Vec::new(),
            object_rates: Vec::new(),
            palette_morphs: Vec::new(),
            waves: Vec::new(),
            lens_flares: std::sync::Arc::from([]),

            environment_colour: None,
            ambient: None,
            camp_clear: false,
            environment_colour_animation_active: false,
            camera_fog: Default::default(),
            hemisphere: [None; 2],
            light_filters: Default::default(),
            colour_rate: [1.0; 4],
            background_tint: [128; 3],
            focus: lycoris_engine::depth_of_field::FocusDepthState::off(),
            animation: lycoris_engine::world::map_animation::MapAnimationClock::default(),
            object_animation: Default::default(),
            displayed: Some(map),
            transition: None,
            slots: [(map as u16, 0x40), (0, 0), (0, 0), (0, 0)],
            clock,
            visibility: Default::default(),
            landscape_visibility: Default::default(),
            object_visibility: Default::default(),
            lod_members: Default::default(),
            field_landscape_digest: None,
        },
        ..snapshot(tick)
    }
}

/// The complete picture fixture has no RBAD/SAF; its attached primary owner
/// nevertheless publishes the direct clock inputs for the empty scene.
fn empty_map_phase_owner(
    map: u32,
    clock: lycoris_engine::world::clock::WorldClock,
) -> (
    lycoris_engine::world::MapResource,
    lycoris_engine::world::background_global::EnvironmentPhases,
) {
    use lycoris_engine::world::{
        MapResource,
        background_global::{BackgroundGlobalOwner, PreparedRbad, environment_phases},
    };
    let resource = MapResource {
        map,
        serial: u64::from(map) + 1,
        disk: Some(DiskIndex(map + 206)),
    };
    let owner = BackgroundGlobalOwner::new(resource, &PreparedRbad::Absent)
        .expect("empty map fixture owner");
    let phases = environment_phases(&owner, clock.current() as u32, None, None)
        .expect("empty map fixture clock");
    (resource, phases)
}

/// A picture worker with no thread, no device and no session: everything
/// [`Picture::fill_map`] reads and nothing it does not.
fn idle_picture(loading: &Arc<LoadingService>) -> Picture {
    let sets = Arc::new(crate::playback::FrameBufferSets::new(FRAME_BUFFER_SETS));
    Picture {
        lens_flare_coverage: crate::simulation_worker::LensFlareCoverageSender::default(),
        mailbox: Arc::new(SnapshotMailbox::new(FRAME_BUFFER_SETS)),
        slot: Arc::new(PacketSlot::new(sets)),
        selector: PictureSelector::default(),
        audio: Arc::new(Mutex::new(Box::new(crate::playback::SilentTimeline))),
        published_tick: None,
        published_epoch: None,
        catchup_retry: false,
        simulation: Arc::new(Mutex::new(
            crate::simulation_worker::SimulationStatus::default(),
        )),
        accuracy_faults: crate::simulation_worker::AccuracyFaultSender::disconnected_for_test(),
        loading: Arc::clone(loading),
        status: Arc::new(Mutex::new(PictureStatus::default())),
        stop: Arc::new(AtomicBool::new(false)),
        prepared: BTreeMap::new(),
        prepared_fill: 0,
        layouts: crate::playback::LayoutTracker::default(),
        layout_key: Vec::new(),
        facts: PoseFacts::default(),
        map_controls: playback_map_controls(crate::playback::DEFAULT_WORLD_CLOCK_TICKS),
        map_facts: MapFacts::default(),
        map_announced: None,
        map_drawn: None,
        discovered_maps: std::collections::BTreeSet::new(),
        particles: None,
        particle_packs: Vec::new(),
        particle_notes: Vec::new(),
        tree_lights_absent: std::collections::BTreeSet::new(),
        tree_light_notes: Vec::new(),
        projectors: None,
        last_prepared: None,
    }
}

#[test]
fn a_new_epoch_starts_the_picture_state_afresh() {
    let loading = LoadingService::idle();
    let mut picture = idle_picture(&loading);
    picture.enter_epoch(7);
    assert_eq!(picture.published_epoch, Some(7));
    picture.published_tick = Some(3);
    picture.catchup_retry = true;
    picture.discovered_maps.insert(303);
    picture.last_prepared = Some(Arc::default());
    picture.enter_epoch(7);
    assert_eq!(
        picture.published_tick,
        Some(3),
        "the same epoch keeps its state"
    );
    assert!(picture.last_prepared.is_some());
    picture.enter_epoch(8);
    assert_eq!(picture.published_epoch, Some(8));
    assert_eq!(picture.published_tick, None);
    assert!(!picture.catchup_retry);
    assert!(picture.discovered_maps.is_empty());
    assert!(
        picture.last_prepared.is_none(),
        "a new epoch is never seeded from the old one's content"
    );
}

/// Reproduce the adverse phase from the 416/25 Vulkan trace: the presenter
/// owns the current packet while the worker keeps two successors prepared.
/// Advancing one deadline at a time must collect every tick in order; the
/// newer future packet may neither draw early nor supersede the packet before it.
#[test]
fn two_future_packets_cross_adverse_deadlines_without_a_skip() -> Result<(), String> {
    let sets = Arc::new(crate::playback::FrameBufferSets::new(FRAME_BUFFER_SETS));
    let slot = PacketSlot::new(Arc::clone(&sets));
    let epoch = 7;
    let now = Instant::now();
    let future = now + Duration::from_secs(30);

    for (tick, due) in [(117, now), (118, future)] {
        let mut packet = sets.acquire().ok_or("missing initial frame set")?;
        packet.tick = Tick(tick);
        packet.epoch = epoch;
        assert!(slot.publish(packet, due).is_none());
    }
    let current = slot.take().ok_or("eligible packet 117 missing")?;
    assert_eq!(current.tick, Tick(117));
    assert_eq!(slot.dropped(), 0);

    let horizon = preparation_horizon(Tick(117), Some(118));
    assert_eq!(horizon, Tick(119));
    let mut second_future = sets.acquire().ok_or("freed lookahead set missing")?;
    second_future.tick = horizon;
    second_future.epoch = epoch;
    assert!(slot.publish(second_future, future).is_none());
    assert!(
        !slot.refresh_due(epoch, |_| future),
        "normal two-future ownership fills the queue before rollback logic can republish an older tick"
    );
    assert!(slot.take().is_none(), "neither future tick is due");

    assert!(!slot.refresh_due(epoch, |tick| {
        if tick == Tick(118) { now } else { future }
    }));
    let next = slot.take().ok_or("eligible packet 118 missing")?;
    assert_eq!(next.tick, Tick(118));
    assert_eq!(slot.dropped(), 0);
    sets.release(current);

    let horizon = preparation_horizon(Tick(118), Some(119));
    assert_eq!(horizon, Tick(120));
    let mut next_future = sets.acquire().ok_or("steady lookahead set missing")?;
    next_future.tick = horizon;
    next_future.epoch = epoch;
    assert!(slot.publish(next_future, future).is_none());
    assert!(!slot.refresh_due(epoch, |tick| {
        if tick == Tick(119) { now } else { future }
    }));
    let following = slot.take().ok_or("eligible packet 119 missing")?;
    assert_eq!(following.tick, Tick(119));
    assert_eq!(slot.dropped(), 0);

    sets.release(next);
    assert!(slot.refresh_for_held_picture(epoch, Tick(121)));
    sets.release(following);
    assert_eq!(sets.free_sets(), FRAME_BUFFER_SETS);
    Ok(())
}

#[test]
fn worker_prepares_two_ticks_before_collection_with_only_three_sets() -> Result<(), String> {
    let mailbox = Arc::new(SnapshotMailbox::new(FRAME_BUFFER_SETS));
    mailbox.retire(SessionGeneration(1), 7);
    let mut history = TickHistory::new(HistoryLimits::default());
    for tick in 117..=119 {
        let _ = history.append(snapshot(tick));
        let lease = history.acquire_latest().ok_or("missing fixture lease")?;
        mailbox
            .offer(lease, 7)
            .map_err(|error| format!("fixture offer: {error:?}"))?;
    }
    let sets = Arc::new(crate::playback::FrameBufferSets::new(FRAME_BUFFER_SETS));
    let presenting = sets.acquire().ok_or("missing presenter set")?;
    let slot = Arc::new(PacketSlot::new(Arc::clone(&sets)));
    let stop = Arc::new(AtomicBool::new(false));
    let status = Arc::new(Mutex::new(PictureStatus::default()));
    let worker_mailbox = Arc::clone(&mailbox);
    let worker_slot = Arc::clone(&slot);
    let worker_stop = Arc::clone(&stop);
    let worker_status = Arc::clone(&status);
    let thread = std::thread::spawn(move || {
        let loading = LoadingService::idle();
        let mut picture = idle_picture(&loading);
        picture.mailbox = worker_mailbox;
        picture.slot = worker_slot;
        picture.stop = worker_stop;
        picture.status = worker_status;
        if let Ok(mut simulation) = picture.simulation.lock() {
            simulation.active_nanos = 117 * 1_000_000_000u128 / 60;
            simulation.epoch = 7;
        }
        picture.run();
    });
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && status.lock().is_ok_and(|status| status.prepared < 2) {
        std::thread::sleep(Duration::from_millis(1));
    }
    stop.store(true, Ordering::Release);
    thread
        .join()
        .map_err(|_| "picture fixture worker panicked")?;
    let prepared = status
        .lock()
        .map_err(|_| "picture fixture status poisoned")?
        .prepared;
    assert_eq!(
        prepared, 2,
        "successor must prepare before collection of tick 117"
    );
    assert_eq!(
        sets.free_sets(),
        0,
        "two queued plus presenter use exactly three sets"
    );
    assert_eq!(
        mailbox.newest_tick(),
        Some(119),
        "full queue leaves the later lease in its mailbox"
    );
    assert_eq!(slot.dropped(), 0);
    assert!(!slot.refresh_due(7, |_| Instant::now()));
    let newest = slot.take().ok_or("prepared successor missing")?;
    assert_eq!(newest.tick, Tick(118));
    assert_eq!(
        slot.dropped(),
        1,
        "only newest-due collection supersedes 117"
    );
    sets.release(newest);
    sets.release(presenting);
    assert_eq!(sets.free_sets(), FRAME_BUFFER_SETS);
    Ok(())
}

#[test]
fn a_current_boundary_first_picture_selects_its_snapshot_while_audio_is_behind()
-> Result<(), String> {
    let mailbox = Arc::new(SnapshotMailbox::new(FRAME_BUFFER_SETS));
    mailbox.retire(SessionGeneration(1), 7);
    let mut history = TickHistory::new(HistoryLimits::default());
    for tick in 1..=2 {
        let _ = history.append(snapshot(tick));
        let lease = history.acquire_latest().ok_or("missing held snapshot")?;
        mailbox
            .offer(lease, 7)
            .map_err(|error| format!("held snapshot offer: {error:?}"))?;
    }

    let sets = Arc::new(crate::playback::FrameBufferSets::new(FRAME_BUFFER_SETS));
    let slot = Arc::new(PacketSlot::new(Arc::clone(&sets)));
    let stop = Arc::new(AtomicBool::new(false));
    let picture_status = Arc::new(Mutex::new(PictureStatus::default()));
    let loading = LoadingService::idle();
    let mut picture = idle_picture(&loading);
    picture.mailbox = Arc::clone(&mailbox);
    picture.slot = Arc::clone(&slot);
    picture.stop = Arc::clone(&stop);
    picture.status = Arc::clone(&picture_status);
    if let Ok(mut simulation) = picture.simulation.lock() {
        simulation.active_nanos = 1_000_000_000u128.div_ceil(60);
        simulation.epoch = 7;
        simulation.tick = Tick(2);
        simulation.first_picture_pending = Some(Tick(2));
        simulation
            .boundary_reports
            .push(crate::simulation_worker::BoundaryOutcome {
                epoch: 7,
                target: 2,
                digest: "target".to_owned(),
            });
    }
    let thread = std::thread::spawn(move || picture.run());
    let deadline = Instant::now() + Duration::from_secs(2);
    // Preparation status is recorded before publication. Collect the
    // actual packet before stopping, or the stop can retire it between
    // those two boundaries even though `prepared` already reached one.
    let mut packet = None;
    while Instant::now() < deadline {
        if let Some(published) = slot.take() {
            packet = Some(published);
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    stop.store(true, Ordering::Release);
    thread
        .join()
        .map_err(|_| "capture picture worker panicked")?;
    let status = picture_status
        .lock()
        .map_err(|_| "capture picture status poisoned")?;
    assert_eq!(status.prepared, 1);
    assert_eq!(status.last_tick, 2);
    drop(status);
    assert_eq!(
        mailbox.stats().superseded,
        1,
        "the exact held lease supersedes its older predecessor"
    );
    let packet = packet.ok_or("held snapshot was prepared but not published")?;
    assert_eq!((packet.epoch, packet.tick), (7, Tick(2)));
    sets.release(packet);
    Ok(())
}

#[test]
fn prepared_material_source_pin_is_internal_but_external_owners_block_eviction()
-> Result<(), String> {
    use crate::materials::{PreparedMaterialSource, PreparedMaterials};
    let service = LoadingService::idle();
    let bytes = Arc::new(vec![0u8; 32]);
    let prepared = Arc::new(PreparedMaterials::empty(PreparedMaterialSource::Entity(
        Arc::clone(&bytes),
    )));
    let material_bytes = prepared.retained_bytes();
    let total = bytes.len() + material_bytes;
    {
        let mut state = service.state.lock().map_err(|_| "loader lock")?;
        state.packages.insert(
            PackageKey {
                disk: 1207,
                selector: Some(1),
            },
            PackageState::Ready {
                address: "fixture".to_owned(),
                bytes: Arc::clone(&bytes),
                prepared_materials: Some(Arc::clone(&prepared)),
            },
        );
        state.stats.active_bytes = total;
    }
    assert_eq!(service.stats().material_bytes, material_bytes);
    assert_eq!(service.stats().active_bytes, total);
    service.evict_unreferenced(0);
    assert!(service.get(DiskIndex(1207), Some(1)).is_some());
    drop(bytes);
    service.evict_unreferenced(0);
    assert!(
        service.get(DiskIndex(1207), Some(1)).is_some(),
        "an external preparation owner still pins the source"
    );
    drop(prepared);
    service.evict_unreferenced(0);
    assert!(service.get(DiskIndex(1207), Some(1)).is_none());
    assert_eq!(service.stats().active_bytes, 0);
    assert_eq!(service.stats().material_bytes, 0);
    assert_eq!(service.stats().evicted, 1);
    Ok(())
}

/// A preparation the shared pre-decode budget cannot cover first evicts
/// unreferenced entries holding pre-decoded materials, least recently used
/// first; an entry something else still holds is never taken.
#[test]
fn predecode_reclaim_evicts_unreferenced_materials_least_recently_used_first() -> Result<(), String>
{
    use crate::materials::{PredecodeLimits, PreparedMaterialSource, PreparedMaterials};
    let service = LoadingService::idle();
    let empty = PreparedMaterials::empty_retained_bytes();
    let key = |disk| PackageKey {
        disk,
        selector: Some(1),
    };
    let pinned = Arc::new(vec![0u8; 8]);
    {
        let mut state = service.state.lock().map_err(|_| "loader lock")?;
        for disk in [1, 2, 3] {
            let bytes = if disk == 3 {
                Arc::clone(&pinned)
            } else {
                Arc::new(vec![0u8; 8])
            };
            let prepared = Arc::new(PreparedMaterials::empty(PreparedMaterialSource::Entity(
                Arc::clone(&bytes),
            )));
            state.packages.insert(
                key(disk),
                PackageState::Ready {
                    address: "fixture".to_owned(),
                    bytes,
                    prepared_materials: Some(prepared),
                },
            );
        }
    }
    // Used in the order 3, 2, 1: disk 3 is the oldest, but held elsewhere.
    for disk in [3, 2, 1] {
        assert!(service.get(DiskIndex(disk), Some(1)).is_some());
    }
    let limits = PredecodeLimits {
        max_pixels: usize::MAX,
        max_bytes: 4 * empty,
        max_references: 1,
        mip_chains: false,
    };
    let mut state = service.state.lock().map_err(|_| "loader lock")?;
    // Three entries hold 3 * empty; room for 2 * empty takes one: disk 2.
    assert_eq!(state.reclaim_predecode(limits, (0, 2 * empty)), (1, 0));
    assert!(state.packages.contains_key(&key(1)));
    assert!(!state.packages.contains_key(&key(2)));
    // More than can ever fit takes every unreferenced entry, never disk 3.
    assert_eq!(state.reclaim_predecode(limits, (0, 4 * empty)), (1, 0));
    assert!(state.packages.contains_key(&key(3)));
    assert_eq!(state.packages.len(), 1);
    Ok(())
}

/// Room for a new source's upscaled pictures is taken from idle entries
/// only: never from one something holds, nor from one asked for since the
/// last picture.
#[test]
fn upscaled_room_is_reclaimed_from_idle_entries_only() -> Result<(), String> {
    use crate::materials::{PreparedMaterialSource, PreparedMaterials};
    let service = LoadingService::idle();
    let unit = PreparedMaterials::empty_retained_bytes();
    let key = |disk| PackageKey {
        disk,
        selector: Some(1),
    };
    let pinned = Arc::new(vec![0u8; 8]);
    {
        let mut state = service.state.lock().map_err(|_| "loader lock")?;
        for disk in [1, 2, 3] {
            let bytes = if disk == 3 {
                Arc::clone(&pinned)
            } else {
                Arc::new(vec![0u8; 8])
            };
            let prepared = Arc::new(PreparedMaterials::empty_upscaled(
                PreparedMaterialSource::Entity(Arc::clone(&bytes)),
            ));
            state.packages.insert(
                key(disk),
                PackageState::Ready {
                    address: "fixture".to_owned(),
                    bytes,
                    prepared_materials: Some(prepared),
                },
            );
        }
    }
    for disk in [3, 2, 1] {
        assert!(service.get(DiskIndex(disk), Some(1)).is_some());
    }
    {
        // Nothing is idle before a picture has gone by without asking.
        let mut state = service.state.lock().map_err(|_| "loader lock")?;
        assert_eq!(state.reclaim_upscaled(3 * unit, unit), 3 * unit);
        assert_eq!(state.packages.len(), 3);
    }
    // Two pictures go by, each well under its budget; only disk 1 is asked
    // for between them.
    service.evict_unreferenced(usize::MAX);
    assert!(service.get(DiskIndex(1), Some(1)).is_some());
    service.evict_unreferenced(usize::MAX);
    let mut state = service.state.lock().map_err(|_| "loader lock")?;
    // Three entries hold three units; one more unit takes disk 2 alone.
    assert_eq!(state.reclaim_upscaled(3 * unit, unit), 2 * unit);
    assert!(!state.packages.contains_key(&key(2)));
    // What cannot fit takes nothing more: disk 3 is held, disk 1 asked for.
    assert_eq!(state.reclaim_upscaled(3 * unit, 3 * unit), 2 * unit);
    assert_eq!(state.packages.len(), 2);
    Ok(())
}

/// The cache key is map id and structural preparation revision. The live
/// day frame stays out because the background step applies it to the
/// kept controller each frame. Eviction never takes an entry a picture
/// holds.
#[test]
fn the_map_cache_is_keyed_by_map_and_revision_and_evicts_only_what_no_picture_holds()
-> Result<(), String> {
    let service = LoadingService::idle();
    let controls = playback_map_controls(crate::playback::DEFAULT_WORLD_CLOCK_TICKS);
    let evening = EnvironmentControls {
        day_frame: 60.0,
        ..controls
    };
    let (dawn_key, _) = service.request_map(303, controls);
    let (evening_key, _) = service.request_map(303, evening);
    assert_eq!(
        dawn_key, evening_key,
        "another live day frame reuses the attached map"
    );
    assert_eq!(service.stats().maps_requested, 1);
    service.complete_map(dawn_key, Ok(empty_map_scene(303, dawn_key.revision, 4096)));
    assert_eq!(service.stats().maps_loaded, 1);
    // One budget for both job kinds: the map bytes are in `active_bytes`.
    assert_eq!(service.stats().active_bytes, 4096);
    // A picture holds the entry; it cannot be evicted.
    let Some(MapState::Ready(held)) = service.map(dawn_key) else {
        return Err("the dawn entry is ready".to_owned());
    };
    service.evict_unreferenced(0);
    assert!(
        matches!(service.map(dawn_key), Some(MapState::Ready(_))),
        "an entry a picture references is never evicted"
    );
    assert!(matches!(service.map(evening_key), Some(MapState::Ready(_))));
    assert_eq!(service.stats().maps_evicted, 0);
    assert_eq!(service.stats().active_bytes, 4096);
    // The picture releases it, and now it may be evicted.
    drop(held);
    service.evict_unreferenced(0);
    assert!(service.map(dawn_key).is_none());
    assert_eq!(service.stats().maps_evicted, 1);
    assert_eq!(service.stats().active_bytes, 0);
    Ok(())
}

#[test]
fn transition_picture_keeps_displayed_map_until_setting_map() -> Result<(), String> {
    let service = LoadingService::idle();
    service.discover_maps(&[303, 533]);
    let (key, _) = service.request_map(303, playback_map_controls(0));
    service.complete_map(key, Ok(empty_map_scene(303, key.revision, 4096)));
    let mut picture = idle_picture(&service);
    let mut snapshot = snapshot_on_map(1, 303);
    snapshot.map.transition = Some(lycoris_engine::world::MapTransition {
        from_slot: 0,
        to_slot: 1,
        map: 533,
        started_tick: 1,
        fade_frames: 60,
        state: 2,
        flags: 0x7f,
        script_file_wait_remaining: 0,
        saved_model_fast: false,
    });
    for state in 1..=7 {
        snapshot.map.transition.as_mut().unwrap().state = state;
        assert_eq!(picture.outstanding_dependencies(&snapshot), 0);
        let mut packet = crate::playback::FramePacket::default();
        picture.fill_map(&snapshot, &mut packet);
        assert_eq!(packet.map.as_ref().map(|map| map.map), Some(303));
        assert_eq!(packet.buffering, 0);
    }

    snapshot.map.displayed = Some(533);
    let (owner, phases) = empty_map_phase_owner(533, snapshot.map.clock);
    snapshot.map.background_owner = Some(owner);
    snapshot.map.environment_phases = Some(phases);
    snapshot.map.slots[0] = (533, 0x40);
    assert_eq!(picture.outstanding_dependencies(&snapshot), 1);
    let (key, _) = service.request_map(533, playback_map_controls(0));
    service.complete_map(key, Ok(empty_map_scene(533, key.revision, 4096)));
    let mut packet = crate::playback::FramePacket::default();
    picture.fill_map(&snapshot, &mut packet);
    assert_eq!(packet.map.as_ref().map(|map| map.map), Some(533));
    snapshot.map.displayed = None;
    snapshot.map.background_owner = None;
    snapshot.map.environment_phases = None;
    assert_eq!(picture.outstanding_dependencies(&snapshot), 0);
    let mut packet = crate::playback::FramePacket::default();
    picture.fill_map(&snapshot, &mut packet);
    assert!(packet.map.is_none());
    Ok(())
}

/// The defect this settle exists for: a tick the simulation is **held** on
/// gets exactly one picture, and a picture prepared while a dependency is
/// still being read is published as explicit buffering, never uploaded
/// (`presentation::Presenter::present` promotes only `Submission::Drawn`),
/// and therefore never painted — which is the very acknowledgement the hold
/// waits for. So the held tick's picture waits for its own dependencies,
/// and the wait costs no Run because the hold has already stopped the
/// simulation.
#[test]
fn a_held_tick_waits_for_the_dependencies_its_own_picture_names() -> Result<(), String> {
    retained_picture_waits_for_its_dependencies(false)
}

fn retained_picture_waits_for_its_dependencies(ordered: bool) -> Result<(), String> {
    let service = LoadingService::idle();
    service.discover_maps(&[303]);
    let mut picture = idle_picture(&service);
    if ordered {
        picture.mailbox.require_ordered(0);
    }
    if let Ok(mut status) = picture.simulation.lock() {
        status.preparation.map_ids = vec![303];
        if !ordered {
            status.first_picture_pending = Some(Tick(1));
        }
    }
    let filed = Arc::clone(&service);
    let reader = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        let (key, _) = filed.request_map(303, playback_map_controls(0));
        filed.complete_map(key, Ok(empty_map_scene(303, key.revision, 4096)));
    });
    let snapshot = snapshot_on_map(1, 303);
    let note = picture
        .settle_held_picture(&snapshot)
        .ok_or("the retained tick waited")?;
    reader.join().map_err(|_| "the fixture reader panicked")?;
    let admission = if ordered {
        "ordered picture admission"
    } else {
        "first-picture admission"
    };
    assert!(
        note.contains(admission) && note.contains("was retained throughout preparation"),
        "{note}"
    );
    // And the picture that follows the settle draws its map instead of
    // entering the buffering state that could never be painted.
    let mut packet = crate::playback::FramePacket::default();
    picture.fill_map(&snapshot, &mut packet);
    assert_eq!(packet.buffering, 0, "{:?}", packet.diagnostics);
    assert!(packet.map.is_some());
    Ok(())
}

/// Both holds stop the same thing and are released by the same painted
/// picture, so both settle. And a hold that ends while the settle waits —
/// it expired, or the transport moved — releases the picture at once
/// rather than holding it to the timeout.
#[test]
fn the_capture_hold_settles_too_and_a_hold_that_ends_releases_the_picture() {
    let service = LoadingService::idle();
    service.discover_maps(&[303]);
    let mut picture = idle_picture(&service);
    if let Ok(mut status) = picture.simulation.lock() {
        status.preparation.map_ids = vec![303];
        status.capture_hold_pending = Some(Tick(300));
    }
    assert_eq!(picture.hold_on(Tick(300)), Some("the capture hold"));
    assert_eq!(picture.hold_on(Tick(299)), None);
    let status = Arc::clone(&picture.simulation);
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        if let Ok(mut status) = status.lock() {
            status.capture_hold_pending = None;
        }
    });
    let started = Instant::now();
    // The map is never filed, so only the ending hold can end this wait.
    assert!(
        picture
            .settle_held_picture(&snapshot_on_map(300, 303))
            .is_none()
    );
    assert!(started.elapsed() < HELD_PICTURE_SETTLE_TIMEOUT);
    assert!(releaser.join().is_ok(), "the fixture releaser");
}

#[test]
fn preload_readiness_observes_inflight_work_failures_and_shutdown() -> Result<(), String> {
    let loading = LoadingService::idle();
    let worker = PictureWorker {
        stop: Arc::new(AtomicBool::new(false)),
        status: Arc::new(Mutex::new(PictureStatus::default())),
        loading: Arc::clone(&loading),
        thread: None,
    };
    assert!(worker.preload_status()?, "empty dependencies are ready");
    worker.preload(&[(1, DiskIndex(1207))]);
    assert!(!worker.preload_status()?);
    {
        let mut state = loading.state.lock().map_err(|_| "loading lock")?;
        state.queue.clear();
    }
    assert!(!worker.preload_status()?, "dequeued work is still pending");
    {
        let mut state = loading.state.lock().map_err(|_| "loading lock")?;
        state.packages.insert(
            PackageKey {
                disk: 1207,
                selector: None,
            },
            PackageState::Ready {
                address: "fixture".to_owned(),
                bytes: Arc::new(Vec::new()),
                prepared_materials: None,
            },
        );
    }
    assert!(worker.preload_status()?);
    worker.preload_maps(
        &[303],
        playback_map_controls(crate::playback::DEFAULT_WORLD_CLOCK_TICKS),
    );
    assert!(!worker.preload_status()?);
    let key = MapKey {
        map: 303,
        revision: playback_map_controls(crate::playback::DEFAULT_WORLD_CLOCK_TICKS).revision(),
    };
    loading.complete_map(key, Ok(empty_map_scene(303, key.revision, 0)));
    assert!(worker.preload_status()?);
    {
        let mut state = loading.state.lock().map_err(|_| "loading lock")?;
        state.packages.insert(
            PackageKey {
                disk: 1207,
                selector: None,
            },
            PackageState::Unavailable {
                reason: "fixture read failed".to_owned(),
            },
        );
    }
    assert_eq!(
        worker.preload_status(),
        Err("fixture read failed".to_owned())
    );
    loading.close();
    assert!(worker.preload_status().is_err());
    Ok(())
}
