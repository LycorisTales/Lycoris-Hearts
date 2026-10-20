use super::*;

#[path = "combat_gpu.rs"]
mod combat_gpu;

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

#[test]
fn visual_map_batches_stay_pending_are_bounded_and_keep_runtime_requests_separate()
-> Result<(), String> {
    let loading = LoadingService::idle();
    let worker = PictureWorker {
        stop: Arc::new(AtomicBool::new(false)),
        status: Arc::new(Mutex::new(PictureStatus::default())),
        loading: Arc::clone(&loading),
        thread: None,
    };
    let controls = playback_map_controls(crate::playback::DEFAULT_WORLD_CLOCK_TICKS);
    worker.preload_maps(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 1], controls);
    worker.preload_maps(&[1, 9], controls);
    assert_eq!(loading.stats().maps_requested, 9);
    assert_eq!(loading.stats().maps_undiscovered, 0);
    assert!(!worker.preload_status()?);
    let mut counts = Vec::new();
    {
        let mut state = loading.state.lock().map_err(|_| "loader lock")?;
        while let Some(job) = state.queue.pop_front() {
            match job {
                Job::MapBatch { keys, .. } => counts.push(keys.len()),
                _ => panic!("startup map not batched"),
            }
        }
    }
    assert_eq!(counts, [4, 4, 1]);
    assert!(
        !worker.preload_status()?,
        "dequeued but unvalidated maps remain pending"
    );
    let (key, discovered) = loading.request_map(10, controls);
    assert!(!discovered);
    assert_eq!(loading.stats().maps_undiscovered, 1);
    assert!(
        matches!(loading.state.lock().unwrap().queue.front(),Some(Job::Map{key:queued,..}) if *queued==key)
    );
    loading.close();
    loading.complete_map(key, Ok(empty_map_scene(10, key.revision, 0)));
    assert!(
        matches!(loading.map(key), Some(MapState::Pending)),
        "cancelled batch cannot publish"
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

#[test]
fn repeated_light_tracks_apply_later_written_lanes() {
    use lycoris_render::lighting::TreeLightDrive;
    let mut drives = Vec::new();
    push_tree_light_drive(
        &mut drives,
        TreeLightDrive {
            name: "Light_Map".to_owned(),
            intensity: Some(0.5),
            colour: [Some(0.1), Some(0.2), Some(0.3)],
        },
    );
    push_tree_light_drive(
        &mut drives,
        TreeLightDrive {
            name: "Light_Map".to_owned(),
            intensity: None,
            colour: [None, Some(0.0), None],
        },
    );
    push_tree_light_drive(
        &mut drives,
        TreeLightDrive {
            name: "Light_chr".to_owned(),
            intensity: None,
            colour: [None; 3],
        },
    );
    assert_eq!(drives.len(), 2);
    assert_eq!(drives[0].intensity, Some(0.5));
    assert_eq!(drives[0].colour, [Some(0.1), Some(0.0), Some(0.3)]);
    assert_eq!(drives[1].name, "Light_chr");
    push_tree_light_drive(
        &mut drives,
        TreeLightDrive {
            name: "Light_Map".to_owned(),
            intensity: None,
            colour: [Some(0.4), Some(0.5), Some(0.6)],
        },
    );
    assert_eq!(drives[0].colour, [Some(0.4), Some(0.5), Some(0.6)]);
}
#[test]
fn named_alpha_replaces_global_fallback_for_its_node() -> io::Result<()> {
    let mut poses = lycoris_render::published::PublishedPoses::default();
    let pose = poses.push_stored()?;
    let rows = [lycoris_engine::session::NodeColourRatePresentation {
        node: 1,
        value: [1.0, 1.0, 1.0, 0.25],
    }];
    apply_actor_node_alpha(&mut poses, pose, 3, 0.5, &rows)?;
    let pose = poses
        .get(pose)
        .ok_or_else(|| io::Error::other("pose missing"))?;
    assert_eq!(pose.node(0).colour_rate[3], 0.5);
    assert_eq!(pose.node(1).colour_rate[3], 0.25);
    assert_eq!(pose.node(2).colour_rate[3], 0.5);
    Ok(())
}

#[test]
fn particle_visibility_is_scoped_to_the_resolved_tree_node() {
    let values = [lycoris_engine::session::NodeVisibilityPresentation {
        node: 7,
        value: 0.0,
    }];
    assert!(particle_node_visible(&values, 6));
    assert!(!particle_node_visible(&values, 7));
    assert!(particle_node_visible(&values, 8));
}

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
        },
        camp_menu: None,
        camp_presentation: None,
        messages: MessagePresentation {
            open_windows: Vec::new(),
            unresolved_commands: 0,
        },
        map: MapPresentation {
            renderer_constructor_flags_59d: None,
            object_registration: 0,
            background_owner: None,
            root_position_before_animation: None,
            environment_phases: None,
            object_display: Vec::new(),
            object_rates: Vec::new(),

            environment_colour: None,
            ambient: None,
            environment_colour_animation_active: false,
            colour_rate: [1.0; 4],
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
            field_landscape_digest: None,
        },
        fade: [None; 3],
        dissolve: None,
        battle_in: None,
        myopia: None,
        battle_windows: None,
        script_sprites: Vec::new(),
        // Additive publication fields: this fixture states them at their
        // empty value rather than pinning what another stage publishes.
        particles: Default::default(),
        sprites: Vec::new(),
        tails: Vec::new(),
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
    // Audio has reached tick 2: tick 3 exists but is not eligible yet.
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
fn native_mailbox_preserves_oldest_dependencies_capacity_and_exact_hold() -> Result<(), String> {
    let mut history = TickHistory::new(HistoryLimits::default());
    let mailbox = SnapshotMailbox::new(2);
    let mut visual = lycoris_engine::world::global_visual::GlobalVisualState::default();
    visual
        .install_virtual_gs(lycoris_engine::world::global_visual::ORDINARY_USA_VIRTUAL_GS)
        .map_err(|error| error.to_string())?;
    for tick in 1..=3 {
        visual
            .begin_main_loop(&mut 0)
            .map_err(|error| error.to_string())?;
        let mut frame = snapshot(tick);
        frame.global_visual = visual.clone();
        history
            .append(frame)
            .map_err(|error| format!("{error:?}"))?;
        let lease = history.acquire_latest().ok_or("native lease missing")?;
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
    assert!(mailbox.native_fifo());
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
            .ok_or("native predecessor missing")?;
        assert_eq!(lease.tick(), Tick(tick));
    }
    assert_eq!(mailbox.stats().superseded, 0);
    mailbox.retire(SessionGeneration(2), 8);
    assert!(!mailbox.native_fifo());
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
fn an_old_epoch_read_cannot_consume_the_first_new_seek_lease() -> Result<(), String> {
    let mailbox = SnapshotMailbox::new(3);
    let mut history = TickHistory::new(HistoryLimits::default());
    mailbox.retire(SessionGeneration(1), 7);
    // The worker read epoch 7, but a seek retires it before mailbox take.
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
            renderer_constructor_flags_59d: None,
            object_registration: 0,
            background_owner: Some(owner),
            root_position_before_animation: None,
            environment_phases: Some(phases),
            object_display: Vec::new(),
            object_rates: Vec::new(),

            environment_colour: None,
            ambient: None,
            environment_colour_animation_active: false,
            colour_rate: [1.0; 4],
            focus: lycoris_engine::depth_of_field::FocusDepthState::off(),
            animation: lycoris_engine::world::map_animation::MapAnimationClock::default(),
            object_animation: Default::default(),
            displayed: Some(map),
            transition: None,
            slots: [(map as u16, 0x40), (0, 0), (0, 0), (0, 0)],
            clock,
            visibility: Default::default(),
            landscape_visibility: Default::default(),
            field_landscape_digest: None,
        },
        ..snapshot(tick)
    }
}

/// The complete picture fixture has no RBAD/SAF; its attached primary owner
/// nevertheless publishes the direct native clock inputs for the empty scene.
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
        mailbox: Arc::new(SnapshotMailbox::new(FRAME_BUFFER_SETS)),
        slot: Arc::new(PacketSlot::new(sets)),
        selector: PictureSelector::default(),
        audio: Arc::new(Mutex::new(Box::new(crate::playback::SilentTimeline))),
        published_tick: None,
        published_epoch: None,
        faulted_epoch: None,
        catchup_retry: false,
        simulation: Arc::new(Mutex::new(
            crate::simulation_worker::SimulationStatus::default(),
        )),
        accuracy_preview: false,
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
    }
}

#[test]
fn rejected_picture_holds_only_its_epoch() {
    let loading = LoadingService::idle();
    let mut picture = idle_picture(&loading);
    assert!(!picture.hold_faulted_epoch(7));
    picture.published_tick = Some(3);
    picture.faulted_epoch = Some(7);
    picture.catchup_retry = true;
    picture.discovered_maps.insert(303);
    assert!(picture.hold_faulted_epoch(7));
    assert!(!picture.hold_faulted_epoch(8));
    assert_eq!(picture.published_epoch, Some(8));
    assert_eq!(picture.published_tick, None);
    assert_eq!(picture.faulted_epoch, None);
    assert!(!picture.catchup_retry);
    assert!(picture.discovered_maps.is_empty());
}

#[test]
fn dynamic_event_maps_are_queued_once_before_they_are_displayed() -> Result<(), String> {
    let loading = LoadingService::idle();
    let mut picture = idle_picture(&loading);
    {
        let mut status = picture
            .simulation
            .lock()
            .map_err(|_| "simulation status lock poisoned")?;
        status.preparation.map_ids = vec![303];
        status.visual_map_ids = vec![548];
    }

    picture.sync_map_dependencies();
    assert_eq!(loading.stats().maps_requested, 2);

    {
        let mut status = picture
            .simulation
            .lock()
            .map_err(|_| "simulation status lock poisoned")?;
        status.visual_map_ids.push(174);
    }
    picture.sync_map_dependencies();
    picture.sync_map_dependencies();
    assert_eq!(
        loading.stats().maps_requested,
        3,
        "a cumulative status publication queues only its newly admitted map"
    );
    let (_, discovered) = loading.request_map(174, picture.map_controls);
    assert!(
        discovered,
        "the dynamic map is known before its first picture"
    );
    Ok(())
}

#[test]
fn picture_first_preload_uses_batches_and_later_dynamic_maps_keep_individual_validation()
-> Result<(), String> {
    let loading = LoadingService::idle();
    let mut picture = idle_picture(&loading);
    {
        let mut status = picture.simulation.lock().map_err(|_| "simulation lock")?;
        status.preparation_pending = true;
        status.preparation.map_ids = vec![303, 304, 305, 306, 307];
    }
    picture.sync_map_dependencies();
    // The runtime arrives after the picture worker; no duplicate jobs.
    loading.preload_maps(&[303, 304, 305, 306, 307], picture.map_controls);
    {
        let state = loading.state.lock().map_err(|_| "loader lock")?;
        assert_eq!(state.queue.len(), 2);
        assert!(matches!(&state.queue[0], Job::MapBatch { keys, .. } if keys.len() == 4));
        assert!(matches!(&state.queue[1], Job::MapBatch { keys, .. } if keys.len() == 1));
    }
    {
        let mut status = picture.simulation.lock().map_err(|_| "simulation lock")?;
        status.preparation_pending = false;
        status.visual_map_ids.push(548);
    }
    picture.sync_map_dependencies();
    let state = loading.state.lock().map_err(|_| "loader lock")?;
    assert_eq!(state.stats.maps_requested, 6);
    assert!(matches!(state.queue.back(), Some(Job::Map { key, .. }) if key.map == 548));
    Ok(())
}

#[test]
fn preparation_horizon_keeps_two_successors_without_crossing_a_rollback() {
    let eligible = Tick(117);
    assert_eq!(preparation_horizon(eligible, None), eligible);
    assert_eq!(preparation_horizon(eligible, Some(116)), eligible);
    assert_eq!(preparation_horizon(eligible, Some(117)), Tick(118));
    assert_eq!(preparation_horizon(eligible, Some(118)), Tick(119));
    assert_eq!(
        preparation_horizon(eligible, Some(119)),
        eligible,
        "a clock rollback cannot license more future preparation"
    );
    assert_eq!(
        preparation_horizon(Tick(u64::MAX), Some(u64::MAX)),
        Tick(u64::MAX),
        "lookahead saturates at the last representable tick"
    );
}

/// Reproduce the adverse phase from the 416/25 Vulkan trace: the presenter
/// owns the current packet while the worker keeps two successors prepared.
/// Advancing one deadline at a time must collect every tick in order; the
/// newer future packet may neither draw early nor supersede its predecessor.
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
fn a_current_seek_first_picture_selects_its_snapshot_while_audio_is_behind() -> Result<(), String> {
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
            .seek_reports
            .push(crate::simulation_worker::SeekOutcome {
                epoch: 7,
                target: 2,
                from_checkpoint: 0,
                replayed: 2,
                digest: "target".to_owned(),
                cancelled: false,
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

/// Plan section 3 allows **one** bounded loading service. A map is a second
/// job kind on it, not a second reader: the same queue, the same counters
/// and the same 512 MiB budget.
#[test]
fn a_map_is_a_second_job_kind_on_the_one_bounded_service() {
    let service = LoadingService::idle();
    service.discover_maps(&[303]);
    let controls = playback_map_controls(crate::playback::DEFAULT_WORLD_CLOCK_TICKS);
    let (key, discovered) = service.request_map(303, controls);
    assert!(discovered, "preparation named this map");
    assert_eq!(key.map, 303);
    assert!(matches!(service.map(key), Some(MapState::Pending)));
    // Idempotent: a second request for a key already known is not a second
    // read, exactly as it is for an entity package.
    let (again, _) = service.request_map(303, controls);
    assert_eq!(again, key);
    assert_eq!(service.stats().maps_requested, 1);
    // The entity half is untouched, and both kinds queue on the one queue.
    service.request(1064, DiskIndex(1064), None);
    assert_eq!(service.stats().requested, 1);
    assert_eq!(service.stats().queued, 2);
}

#[test]
fn a_model_change_is_a_different_package_and_a_repeat_is_not() {
    let service = LoadingService::idle();
    service.request(1, DiskIndex(1206), Some(1));
    service.request(1, DiskIndex(1206), Some(1));
    assert_eq!(service.stats().requested, 1, "one model, one read");
    service.request(1, DiskIndex(1206), Some(43));
    assert_eq!(
        service.stats().requested,
        2,
        "another model is another package"
    );
    assert!(matches!(
        service.get(DiskIndex(1206), Some(43)),
        Some(PackageState::Pending)
    ));
    // The two models never answer for each other, and an unrequested one
    // answers nothing rather than the neighbour that is loaded.
    assert!(service.get(DiskIndex(1206), Some(2)).is_none());
    assert!(service.get(DiskIndex(1206), None).is_none());
}

#[test]
fn a_default_request_resolves_to_its_entry_and_aliases_to_it() -> Result<(), String> {
    let service = LoadingService::idle();
    assert_eq!(entry_of_address("1206#0.43/1~0"), Some(43));
    assert_eq!(entry_of_address("1206/3~0"), None);
    let key = PackageKey {
        disk: 1206,
        selector: None,
    };
    service.request(1, DiskIndex(1206), None);
    {
        let mut state = service.state.lock().map_err(|_| "loader lock")?;
        let resolved = PackageKey {
            disk: 1206,
            selector: Some(1),
        };
        state.packages.remove(&key);
        state.aliases.insert(key, resolved);
        state.packages.insert(
            resolved,
            PackageState::Ready {
                address: "1206#0.1/1~0".to_owned(),
                bytes: Arc::new(vec![0u8; 8]),
                prepared_materials: None,
            },
        );
        state.stats.active_bytes = 8;
    }
    // Both spellings of the same model find the one entry.
    assert!(matches!(
        service.get(DiskIndex(1206), None),
        Some(PackageState::Ready { .. })
    ));
    assert!(matches!(
        service.get(DiskIndex(1206), Some(1)),
        Some(PackageState::Ready { .. })
    ));
    // An aliased key is not requested a second time.
    service.request(1, DiskIndex(1206), None);
    assert_eq!(service.stats().requested, 1);
    // Eviction retires the alias with the entry it pointed at, so a later
    // request reads again rather than following a dangling alias.
    service.evict_unreferenced(0);
    assert_eq!(service.stats().evicted, 1);
    assert!(service.get(DiskIndex(1206), None).is_none());
    service.request(1, DiskIndex(1206), None);
    assert_eq!(service.stats().requested, 2);
    Ok(())
}

/// The prepared-geometry cache is keyed by the model too: two models of one
/// character can carry the same tree segment and pose identically, so a key
/// without the selector reused the previous model's paint list.
#[test]
fn the_prepared_geometry_cache_key_separates_two_models_of_one_character() {
    let base = PlacementKey {
        model_camera_binding: None,
        disk: 1206,
        selector: Some(1),
        tree_segment: 0,
        animation_serial: 4,
        paint: 0x1234,
    };
    let other_model = PlacementKey {
        selector: Some(43),
        ..base
    };
    assert_ne!(base, other_model);
    let mut cache: BTreeMap<PlacementKey, PreparedPlacement> = BTreeMap::new();
    cache.insert(
        base,
        PreparedPlacement {
            items: 7,
            ..PreparedPlacement::default()
        },
    );
    assert!(
        !cache.contains_key(&other_model),
        "model 43 must not be answered with model 1's prepared list"
    );
    cache.insert(
        other_model,
        PreparedPlacement {
            items: 11,
            ..PreparedPlacement::default()
        },
    );
    assert_eq!(cache.get(&base).map(|entry| entry.items), Some(7));
    assert_eq!(cache.get(&other_model).map(|entry| entry.items), Some(11));
}

/// Every animation switch mints a new key; a long session must not keep them
/// all. Once full, entries the current fill did not use are swept.
#[test]
fn prepared_placements_sweep_retired_animation_serials() {
    let key = |serial: u64| PlacementKey {
        model_camera_binding: None,
        disk: 1206,
        selector: Some(1),
        tree_segment: 0,
        animation_serial: serial,
        paint: 0x1234,
    };
    let mut cache = BTreeMap::new();
    for serial in 0..(MAX_PREPARED_PLACEMENTS as u64 * 3) {
        // Fill N uses only serial N, as one actor switching every picture.
        remember_placement(
            &mut cache,
            key(serial),
            PreparedPlacement::default(),
            serial,
        );
        assert!(cache.len() <= MAX_PREPARED_PLACEMENTS);
    }
    // An entry the current fill already used survives the sweep.
    let fill = MAX_PREPARED_PLACEMENTS as u64 * 3;
    let live = key(fill - 1);
    cache.get_mut(&live).expect("newest entry retained").used = fill;
    assert_eq!(cache.len(), MAX_PREPARED_PLACEMENTS);
    remember_placement(
        &mut cache,
        key(u64::MAX),
        PreparedPlacement::default(),
        fill,
    );
    assert!(cache.contains_key(&live) && cache.contains_key(&key(u64::MAX)));
    assert!(cache.len() <= MAX_PREPARED_PLACEMENTS);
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

#[test]
fn prepared_map_charges_materials_once_and_keeps_original_scene_allocation() -> Result<(), String> {
    use crate::materials::PreparedMaterialSource;
    let service = LoadingService::idle();
    let key = MapKey {
        map: 303,
        revision: 1,
    };
    let mut scene = empty_map_scene(303, 1, 4096);
    scene.prepared_materials = service
        .prepare_materials(PreparedMaterialSource::Map(Arc::clone(&scene.prepared)))
        .map_err(|error| error.to_string())?;
    let prepared = scene.prepared_materials.as_ref().ok_or("cache absent")?;
    assert!(prepared.matches(&scene.prepared.scene));
    let charge = prepared.retained_bytes();
    scene.bytes += charge;
    service.complete_map(key, Ok(scene));
    assert_eq!(service.stats().active_bytes, 4096 + charge);
    assert_eq!(service.stats().material_bytes, charge);
    let held = service.map(key).ok_or("map absent")?;
    service.evict_unreferenced(0);
    assert_eq!(service.stats().active_bytes, 4096 + charge);
    drop(held);
    service.evict_unreferenced(0);
    assert_eq!(service.stats().active_bytes, 0);
    assert_eq!(service.stats().material_bytes, 0);
    Ok(())
}

#[test]
fn stopped_material_preparation_cannot_publish_a_ready_asset() -> Result<(), String> {
    let service = LoadingService::idle();
    service.stop.store(true, Ordering::Release);
    let result = service.prepare_materials(crate::materials::PreparedMaterialSource::Entity(
        Arc::new(Vec::new()),
    ));
    assert!(matches!(result, Err(error) if error.kind() == io::ErrorKind::Interrupted));
    assert_eq!(service.stats().active_bytes, 0);
    assert_eq!(service.stats().loaded, 0);
    service.complete_map(
        MapKey {
            map: 303,
            revision: 1,
        },
        Ok(empty_map_scene(303, 1, 4096)),
    );
    assert_eq!(service.stats().maps_loaded, 0);
    assert_eq!(service.stats().active_bytes, 0);
    Ok(())
}

#[test]
fn unpublished_batch_materials_share_the_ready_cache_budget() -> Result<(), String> {
    use crate::materials::{PredecodeLimits, PreparedMaterialSource, PreparedMaterials};
    let service = LoadingService::idle();
    let source = PreparedMaterialSource::Entity(Arc::new(Vec::new()));
    let capacity = PredecodeLimits::default().max_bytes;
    assert!(
        service
            .prepare_materials_with_pending(source.clone(), capacity, 0)
            .map_err(|error| error.to_string())?
            .is_none()
    );
    let first = service
        .prepare_materials_with_pending(
            source.clone(),
            capacity - PreparedMaterials::empty_retained_bytes(),
            0,
        )
        .map_err(|error| error.to_string())?
        .ok_or("last fitting entry refused")?;
    assert_eq!(
        first.retained_bytes(),
        PreparedMaterials::empty_retained_bytes()
    );
    assert!(
        service
            .prepare_materials_with_pending(
                source,
                capacity - PreparedMaterials::empty_retained_bytes() + first.retained_bytes(),
                0,
            )
            .map_err(|error| error.to_string())?
            .is_none()
    );
    assert_eq!(
        service.stats().material_bytes,
        0,
        "private entries were never published"
    );
    Ok(())
}

#[test]
fn separate_map_source_and_material_owners_keep_cache_accounting_live() -> Result<(), String> {
    use crate::materials::{PreparedMaterialSource, PreparedMaterials};
    let service = LoadingService::idle();
    let key = MapKey {
        map: 303,
        revision: 1,
    };
    let mut scene = empty_map_scene(303, 1, 4096);
    let source_owner = Arc::clone(&scene.prepared);
    let material_owner = Arc::new(PreparedMaterials::empty(PreparedMaterialSource::Map(
        Arc::clone(&scene.prepared),
    )));
    let total = scene.bytes + material_owner.retained_bytes();
    scene.bytes = total;
    scene.prepared_materials = Some(Arc::clone(&material_owner));
    service.complete_map(key, Ok(scene));
    service.evict_unreferenced(0);
    assert_eq!(service.stats().active_bytes, total);
    drop(material_owner);
    service.evict_unreferenced(0);
    assert_eq!(
        service.stats().active_bytes,
        total,
        "source-only owner remains"
    );
    drop(source_owner);
    service.evict_unreferenced(0);
    assert_eq!(service.stats().active_bytes, 0);
    assert_eq!(service.stats().maps_evicted, 1);
    Ok(())
}

#[test]
fn map_completion_after_close_does_not_install_or_charge_ready_data() {
    let service = LoadingService::idle();
    let key = MapKey {
        map: 303,
        revision: 1,
    };
    service.close();
    service.complete_map(key, Ok(empty_map_scene(303, 1, 4096)));
    assert!(service.map(key).is_none());
    assert_eq!(service.stats().maps_loaded, 0);
    assert_eq!(service.stats().active_bytes, 0);
}

/// The cache key is map id and structural preparation revision. The live
/// day frame stays out because BackGroundProcess0x00287870 applies it to
/// the retained controller through SetValues0x002879E8 and
/// SetOneValue0x00287E00. Eviction never takes an entry a picture holds.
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
fn playback_preload_starts_at_the_selected_world_clock() {
    let captured_500 = playback_map_controls(6_678_000);
    let default = playback_map_controls(crate::playback::DEFAULT_WORLD_CLOCK_TICKS);
    assert!((captured_500.day_frame - 34.295_158_7).abs() < 1e-5);
    assert_eq!(captured_500.revision(), default.revision());
    assert_eq!(
        captured_500.revision(),
        playback_map_controls(0).revision(),
        "world-clock samples must not create archive cache identities"
    );
}

/// Plan section 3: "Unexpected dependencies enter explicit buffering. Any
/// such buffering fails uninterrupted-playback acceptance." A map the
/// `PreparedEvent` dependency list never named is both — counted as
/// undiscovered, and a buffering picture that draws no map.
#[test]
fn a_map_no_dependency_list_named_buffers_the_picture_and_says_so() {
    let service = LoadingService::idle();
    // Preparation named map 500 only; the session displays 303.
    service.discover_maps(&[500]);
    let mut picture = idle_picture(&service);
    let mut packet = crate::playback::FramePacket::default();
    picture.fill_map(&snapshot_on_map(1, 303), &mut packet);
    assert!(
        packet.map.is_none(),
        "nothing is drawn under the actors yet"
    );
    assert_eq!(packet.buffering, 1, "the picture is explicitly buffering");
    assert!(
        packet
            .diagnostics
            .iter()
            .any(|line| line.contains("not named by the PreparedEvent dependency list")),
        "{:?}",
        packet.diagnostics
    );
    assert!(
        packet
            .diagnostics
            .iter()
            .any(|line| line.contains("still being prepared")),
        "{:?}",
        packet.diagnostics
    );
    assert_eq!(service.stats().maps_undiscovered, 1);
    // The next tick still buffers and still draws no map, and the facts are
    // stated once rather than once per picture.
    let mut second = crate::playback::FramePacket::default();
    picture.fill_map(&snapshot_on_map(2, 303), &mut second);
    assert_eq!(second.buffering, 1);
    assert!(second.diagnostics.is_empty(), "{:?}", second.diagnostics);
    assert_eq!(picture.map_facts.buffering, 2);
    // And a map preparation *did* name is not counted as unexpected. The
    // worker reads the list from the session's own published facts, so the
    // judgement does not depend on whether the main thread's preload ran
    // first.
    let named = LoadingService::idle();
    let mut picture = idle_picture(&named);
    if let Ok(mut status) = picture.simulation.lock() {
        status.preparation.map_ids = vec![303];
    }
    let mut packet = crate::playback::FramePacket::default();
    picture.fill_map(&snapshot_on_map(1, 303), &mut packet);
    assert_eq!(named.stats().maps_undiscovered, 0);
    assert!(
        !packet
            .diagnostics
            .iter()
            .any(|line| line.contains("not named by")),
        "{:?}",
        packet.diagnostics
    );
    assert_eq!(
        packet.buffering, 1,
        "a discovered map still buffers until it is prepared"
    );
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

/// A prepared map reaches the packet, enters the layout key ahead of every
/// actor, and is released back to the cache when the packet is reused.
#[test]
fn a_prepared_map_reaches_the_packet_and_leads_its_layout_key() -> Result<(), String> {
    let service = LoadingService::idle();
    service.discover_maps(&[303]);
    let mut picture = idle_picture(&service);
    let (key, _) = service.request_map(
        303,
        // `snapshot_on_map` uses WorldClock::default (midnight); this
        // topology test must prepare the same revision it publishes.
        playback_map_controls(0),
    );
    service.complete_map(key, Ok(empty_map_scene(303, key.revision, 4096)));
    let mut packet = crate::playback::FramePacket::default();
    picture.fill_map(&snapshot_on_map(1, 303), &mut packet);
    let map = packet.map.as_ref().ok_or("the map reached the packet")?;
    assert_eq!((map.map, map.disk), (303, 509));
    assert_eq!(map.revision, key.revision);
    assert_eq!(packet.buffering, 0, "a ready map buffers nothing");
    let mut layout = Vec::new();
    packet.write_layout_key(&mut layout);
    assert_eq!(
        layout.first().map(|row| row.0),
        Some(crate::map_view::MAP_MODEL_INDEX),
        "the map leads the topology as it leads the paint order"
    );
    // `reset` releases the reference, which is what lets the cache evict it.
    packet.reset();
    service.evict_unreferenced(0);
    assert!(service.map(key).is_none());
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

/// An ordered field picture also waits for its own map, even after ordinary
/// transitions stop using a simulation paint hold. A buffering packet cannot
/// be replaced by a newer one in that queue.
#[test]
fn an_ordered_tick_waits_for_its_dependencies_without_a_paint_hold() -> Result<(), String> {
    retained_picture_waits_for_its_dependencies(true)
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

/// A superseding viewer mailbox can offer a newer snapshot, so an unheld
/// picture still publishes its buffering state without waiting for assets.
#[test]
fn an_unheld_tick_is_prepared_as_it_stands() {
    let service = LoadingService::idle();
    service.discover_maps(&[303]);
    let mut picture = idle_picture(&service);
    if let Ok(mut status) = picture.simulation.lock() {
        status.preparation.map_ids = vec![303];
    }
    let started = Instant::now();
    assert!(
        picture
            .settle_held_picture(&snapshot_on_map(7, 303))
            .is_none()
    );
    assert!(started.elapsed() < HELD_PICTURE_SETTLE_TIMEOUT);
    let mut packet = crate::playback::FramePacket::default();
    picture.fill_map(&snapshot_on_map(7, 303), &mut packet);
    assert_eq!(packet.buffering, 1, "an unheld tick still buffers");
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
fn a_running_world_clock_reuses_one_ready_map_preparation() -> Result<(), String> {
    let service = LoadingService::idle();
    service.discover_maps(&[303]);
    let controls = playback_map_controls(6_678_000);
    let (key, _) = service.request_map(303, controls);
    service.complete_map(key, Ok(empty_map_scene(303, key.revision, 4096)));
    let mut picture = idle_picture(&service);

    for tick in 1..=300u64 {
        let mut snapshot = snapshot_on_map(tick, 303);
        snapshot.map.clock.set_counter(
            0,
            6_678_000 + i32::try_from(tick).map_err(|e| e.to_string())? * 60,
        );
        snapshot.map.environment_phases = Some(empty_map_phase_owner(303, snapshot.map.clock).1);
        let expected_day = snapshot.map.day_frame();
        let mut packet = crate::playback::FramePacket::default();
        picture.fill_map(&snapshot, &mut packet);
        let map = packet
            .map
            .as_ref()
            .ok_or_else(|| format!("tick {tick} lost its retained map"))?;
        assert_eq!(map.revision, key.revision);
        assert_eq!(packet.buffering, 0);
        assert_eq!(picture.map_facts.day_frame, Some(expected_day));
    }

    assert_eq!(service.stats().maps_requested, 1);
    assert_eq!(service.stats().maps_loaded, 1);
    assert_eq!(picture.map_facts.pictures, 300);
    assert_eq!(picture.map_facts.buffering, 0);
    Ok(())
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

/// A source the loading service cannot open must say **which** source and
/// **which** check refused, not "visual loader stopped before startup
/// completed". The generic closed message used to win, because the failed
/// open closes the service and the closed test came first, and the
/// workspace then sat at "preparing" with nothing to read.
#[test]
fn an_unopenable_source_names_itself_and_the_check_that_refused() -> Result<(), String> {
    let missing = std::path::PathBuf::from("Z:/no-such-lycoris-source.iso");
    let loading = LoadingService::spawn(missing.clone(), GameBuild::Unknown);
    let worker = PictureWorker {
        stop: Arc::new(AtomicBool::new(false)),
        status: Arc::new(Mutex::new(PictureStatus::default())),
        loading: Arc::clone(&loading),
        thread: None,
    };
    // The coordinator runs on its own thread; wait for it to publish.
    let mut reason = None;
    for _ in 0..200 {
        if let Some(found) = loading.source_failure() {
            reason = Some(found);
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let Some(reason) = reason else {
        return Err("the loading service published no source failure".to_owned());
    };
    assert!(
        reason.contains("no-such-lycoris-source.iso"),
        "the reason names the source: {reason}"
    );
    let Err(status) = worker.preload_status() else {
        return Err("readiness must refuse while the source is unavailable".to_owned());
    };
    assert_eq!(status, reason, "readiness answers with the same reason");
    assert!(
        worker
            .status()
            .diagnostics
            .iter()
            .any(|line| line.starts_with("loading.source-unavailable:")),
        "the report carries the reason as a diagnostic"
    );
    loading.close();
    Ok(())
}

#[test]
#[ignore = "requires original USA LYCORIS_GAME_PATH"]
fn real_source_live_map394_ladders_remain_until_executed_visibility_and_animation() -> io::Result<()>
{
    use lycoris_engine::background::{
        BackgroundVisibility, LandscapeVisibility, VISIBILITY_NAME_BYTES, VisibilityRequest,
        VisibilityTarget,
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(std::path::PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let archive =
        lycoris_assets::map_archive::PreparedMapArchive::load(source.as_ref(), 394, MAP_LIMIT)?
            .ok_or_else(|| io::Error::other("USA map394 archive missing"))?;
    let controls = playback_map_controls(crate::playback::DEFAULT_WORLD_CLOCK_TICKS);
    let live = prepare_map_scene_from_archive(
        &archive,
        MapKey {
            map: 394,
            revision: controls.revision(),
        },
        &controls,
    )?;
    assert_eq!(
        live.prepared.controls.script_visibility,
        lycoris_render::map_scene::ScriptVisibility::Ignore
    );
    assert!(!live.prepared.controls.requires_preparation(&controls));
    assert!(live.hidden_nodes.is_empty());
    let untouched = live.prepared.live_hidden_nodes(
        &BackgroundVisibility::default(),
        &LandscapeVisibility::default(),
    );
    for number in 1..=9 {
        let name = format!("EVA_bl{number:02}");
        let node = live
            .prepared
            .placements
            .iter()
            .flat_map(|placement| {
                placement
                    .visibility_nodes
                    .iter()
                    .map(move |node| (placement.tree_index, node))
            })
            .find(|(_, node)| {
                node.name
                    .as_deref()
                    .is_some_and(|raw| raw.split(|byte| *byte == 0).next() == Some(name.as_bytes()))
            })
            .ok_or_else(|| io::Error::other(format!("source {name} missing")))?;
        assert!(
            !untouched.contains(&(node.0, node.1.node_index)),
            "untried source {name} must remain visible"
        );
    }
    // The initializer's conditional0x47 and the attempt's authored SAF are
    // separate owners: neither may be folded into unconditional preparation.
    let mut visibility = BackgroundVisibility::default();
    let mut name = [0; VISIBILITY_NAME_BYTES];
    name[..8].copy_from_slice(b"EVA_bl01");
    visibility.push(
        VisibilityRequest {
            slot: 0,
            target: VisibilityTarget::Named,
            value: 0.0,
            with_children: true,
            light_shadow_mode: None,
            name,
            name_len: 8,
        },
        16,
    )?;
    let hidden = live
        .prepared
        .live_hidden_nodes(&visibility, &LandscapeVisibility::default());
    assert!(hidden.len() > untouched.len());
    // USA map394/script36 Command45@608 plays sections10->20, then@672
    // sections20->30 with flags12: every child resolves its own section times.
    // A raw root-only frame record does not represent this recursive play.
    use lycoris_engine::world::{EventAssets, map_object_animation::State};
    let (mut assets, _, _) = lycoris_session_assets::SourceAssets::open(&path)?;
    let payload = assets
        .map_script(394, 36)?
        .ok_or_else(|| io::Error::other("source ladder attempt script36 missing"))?;
    assert_eq!(
        lycoris_core::sha256::Sha256::digest_hex(&payload),
        "109eff8661d1c5b976099a4b88dfae9861834822dc52a8470127e54447e65389"
    );
    let parsed = lycoris_formats::evd::Script::parse_slice(&payload, MAP_LIMIT, 4096)?;
    let command = |offset| -> io::Result<lycoris_engine::commands::DecodedCommand> {
        lycoris_engine::commands::DecodedCommand::from_instruction(
            &parsed.script.instruction(offset)?,
        )
    };
    let first = command(608)?;
    let second = command(672)?;
    assert_eq!((first.opcode, first.argument), (0x45, 0x0b));
    assert_eq!((second.opcode, second.argument), (0x45, 0x0b));
    assert_eq!(
        first.operands,
        [
            0x12,
            0x5f415645,
            0x31306c62,
            0,
            0,
            10.0_f32.to_bits(),
            20.0_f32.to_bits()
        ]
    );
    assert_eq!(
        second.operands,
        [
            0x12,
            0x5f415645,
            0x31306c62,
            0,
            0,
            20.0_f32.to_bits(),
            30.0_f32.to_bits()
        ]
    );
    let pack = lycoris_session_assets::map_object_animation::decode(
        394,
        &live.prepared.scene,
        live.prepared.animation.as_deref(),
    )?
    .ok_or_else(|| io::Error::other("source ladder animation metadata missing"))?;
    let mut animation = State::default();
    animation.attach(Arc::new(pack));
    animation.play(
        b"EVA_bl01",
        first.operands[0] as u16,
        f32::from_bits(first.operands[5]),
        f32::from_bits(first.operands[6]),
        1.0,
        (first.operands[0] >> 16) as u16,
    )?;
    animation.run(1.0, true);
    let before = live
        .prepared
        .map_pose_with_objects_at_frame(0.0, Some(900.0), &animation.frames)?
        .ok_or_else(|| io::Error::other("source ladder pose missing"))?;
    for _ in 0..70 {
        animation.run(1.0, true);
    }
    animation.play(
        b"EVA_bl01",
        second.operands[0] as u16,
        f32::from_bits(second.operands[5]),
        f32::from_bits(second.operands[6]),
        1.0,
        (second.operands[0] >> 16) as u16,
    )?;
    // Child blo_hashira01 begins the second section at70; its authored
    // colour-rate alpha reaches0 at85. The root's own clock is only1->2.
    for _ in 0..=15 {
        animation.run(1.0, true);
    }
    let after = live
        .prepared
        .map_pose_with_objects_at_frame(0.0, Some(900.0), &animation.frames)?
        .ok_or_else(|| io::Error::other("source collapsed ladder pose missing"))?;
    let pillar = before
        .rows
        .iter()
        .find(|row| row.name == "blo_hashira01")
        .and_then(|row| row.node)
        .ok_or_else(|| io::Error::other("source fake pillar track missing"))?;
    assert_eq!(before.pose.node(pillar).colour_rate[3], 1.0);
    assert_eq!(after.pose.node(pillar).colour_rate[3], 0.0);
    eprintln!(
        "PLAYTEST3_LADDERS untouched=9 executed_hidden={} pillar={pillar} alpha=1->0",
        hidden.len()
    );
    Ok(())
}

#[test]
fn placement_cache_identity_distinguishes_model_camera_binding_without_changing_sc2d() {
    use lycoris_engine::session::ModelCameraBinding;
    let base = PlacementKey {
        disk: 2300,
        model_camera_binding: None,
        selector: Some(1),
        tree_segment: 0,
        animation_serial: 0,
        paint: 0,
    };
    let attached = PlacementKey {
        model_camera_binding: Some(ModelCameraBinding::Attached),
        ..base
    };
    let inherited = PlacementKey {
        model_camera_binding: Some(ModelCameraBinding::Inherited),
        ..base
    };
    assert_ne!(base, attached);
    assert_ne!(attached, inherited);
    assert_eq!(
        std::collections::BTreeSet::from([base, attached, inherited]).len(),
        3
    );
}

#[test]
#[ignore = "requires original USA LYCORIS_GAME_PATH; cursor model publication consumer"]
fn real_command_cursor_publication_hides_and_restores_ring_and_icon() -> io::Result<()> {
    use lycoris_engine::{
        actors::ActorId,
        animation_colour::ColourModelLayout,
        session::{ActorPosePresentation, NodeVisibilityPresentation, PosePage},
    };
    use lycoris_render::{published::PublishedPoses, scene};

    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut vfs = lycoris_formats::vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let bytes = vfs.read(&"2263#0.1/1~0".parse()?)?;
    assert_eq!(
        lycoris_core::sha256::Sha256::digest_hex(&bytes),
        "1778431ee991917b1c91302d8c461cefca05ad95ab0b7ff40def1ed2e2e03c95"
    );
    let layout = ColourModelLayout::from_package(&bytes)?;
    let expected = [
        ("Root", 0, 0, 420),
        ("maru_Command", 1, 4, 1235),
        ("BillDummy01", 9, 0, 1008),
        ("CommandIcon", 1, 0x20, 1096),
    ];
    assert_eq!(layout.nodes.len(), expected.len());
    for (index, (node, &(text, node_type, flags, hash))) in
        layout.nodes.iter().zip(&expected).enumerate()
    {
        let mut name = [0; 16];
        name[..text.len()].copy_from_slice(text.as_bytes());
        assert_eq!(node.name, name);
        assert_eq!(node.object.tree_offset, 0x2CD0);
        assert_eq!(node.object.node, index);
        assert_eq!(
            (node.source_node_type, node.render_flags, node.name_hash),
            (node_type, flags, hash)
        );
    }
    let segments = lycoris_formats::chain::segments(&bytes, 65_536)?;
    let publication = ActorPosePresentation {
        actor: ActorId {
            index: 0,
            generation: 1,
        },
        clip: None,
        frame: 0.0,
        blend: 0.0,
        refusals: 0,
        blended_channels: 0,
        unbound_channels: 0,
        cut_channels: 0,
        tracks: PosePage::shared(Vec::new()),
        billboards: Vec::new(),
        object_colours: None,
        link_parents: Vec::new(),
        target_rolls: Vec::new(),
        dynamics: Vec::new(),
        truncated: 0,
    };
    let mut poses = PublishedPoses::default();
    // The engine's companion Session regression produces these four rows
    // through RunTargetCursors/ShowTargetCursors, including checkpoint restore.
    // Exercise both ordinary picture-worker paths with the real source model.
    for published in [None, Some(&publication)] {
        let mut shown_paint = None;
        let mut hidden_paint = None;
        for value in [None, Some(0.0), Some(1.0), Some(0.0), Some(1.0)] {
            let visibility = value.map_or_else(Vec::new, |value| {
                (0..4)
                    .map(|node| NodeVisibilityPresentation { node, value })
                    .collect()
            });
            poses.begin();
            let posed = apply_pose(
                &bytes,
                published,
                &Default::default(),
                None,
                None,
                None,
                1.0,
                &[],
                &[],
                &visibility,
                &[],
                &mut poses,
            )?;
            let scene = scene::build_package_posed(
                &bytes,
                &segments,
                &scene::BuildOptions::default(),
                poses.get(posed.pose).unwrap(),
            )?;
            if value == Some(0.0) {
                assert!(
                    scene.list.items.is_empty(),
                    "native hide must remove both real meshes"
                );
                hidden_paint = Some(posed.paint);
            } else {
                let nodes = scene
                    .list
                    .items
                    .iter()
                    .map(|item| item.node_index)
                    .collect::<std::collections::BTreeSet<_>>();
                assert_eq!(
                    nodes,
                    std::collections::BTreeSet::from([1, 3]),
                    "missing publication reproduces the visible ring; showing must restore both meshes"
                );
                if value.is_some() {
                    shown_paint = Some(posed.paint);
                }
            }
        }
        assert_ne!(
            hidden_paint, shown_paint,
            "visibility changes must invalidate retained paint"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires original USA LYCORIS_GAME_PATH; attack cursor entry inheritance publication consumer"]
fn real_attack_cursor_entry_publication_honours_hidden_ancestors() -> io::Result<()> {
    use lycoris_engine::{
        actors::ActorId,
        session::{ActorPosePresentation, NodeVisibilityPresentation, PosePage},
    };
    use lycoris_render::{published::PublishedPoses, scene};

    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut vfs = lycoris_formats::vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let bytes = vfs.read(&"2161#0.1/1~0".parse()?)?;
    assert_eq!(
        lycoris_core::sha256::Sha256::digest_hex(&bytes),
        "9961fbcaddce875a8c75b7135ec13c929c0a599abc4e08cbe360735b4f155b3f"
    );
    let segments = lycoris_formats::chain::segments(&bytes, 65_536)?;
    let publication = ActorPosePresentation {
        actor: ActorId {
            index: 0,
            generation: 1,
        },
        clip: None,
        frame: 0.0,
        blend: 0.0,
        refusals: 0,
        blended_channels: 0,
        unbound_channels: 0,
        cut_channels: 0,
        tracks: PosePage::shared(Vec::new()),
        billboards: Vec::new(),
        object_colours: None,
        link_parents: Vec::new(),
        target_rolls: Vec::new(),
        dynamics: Vec::new(),
        truncated: 0,
    };

    let mut poses = PublishedPoses::default();
    let mesh_nodes = std::collections::BTreeSet::from([2, 4, 5, 6, 7, 8, 9, 10]);
    // Exact S2 mark1 publication at1398..1408: Root and both dummies are0;
    // source motion1 has raised every mesh back to1 after the owner's hide.
    let entry = [0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0];
    for published in [None, Some(&publication)] {
        let mut previous = None;
        for (visible, values) in [
            (false, entry),
            (true, [1.0; 11]),
            (false, entry),
            (true, [1.0; 11]),
        ] {
            let visibility = values
                .into_iter()
                .enumerate()
                .map(|(node, value)| NodeVisibilityPresentation {
                    node: node as u32,
                    value,
                })
                .collect::<Vec<_>>();
            poses.begin();
            let posed = apply_pose(
                &bytes,
                published,
                &Default::default(),
                None,
                None,
                None,
                1.0,
                &[],
                &[],
                &visibility,
                &[],
                &mut poses,
            )?;
            let scene = scene::build_package_posed(
                &bytes,
                &segments,
                &scene::BuildOptions::default(),
                poses.get(posed.pose).unwrap(),
            )?;
            let nodes = scene
                .list
                .items
                .iter()
                .map(|item| item.node_index)
                .collect::<std::collections::BTreeSet<_>>();
            if visible {
                assert_eq!(nodes, mesh_nodes);
            } else {
                assert!(
                    nodes.is_empty(),
                    "entry publication must suppress animated child meshes: {nodes:?}"
                );
            }
            if let Some(previous) = previous {
                assert_ne!(previous, posed.paint);
            }
            previous = Some(posed.paint);
        }
    }
    Ok(())
}
