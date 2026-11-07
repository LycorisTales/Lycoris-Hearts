use super::*;

#[test]
fn gpu_stage_is_one_ordered_playing_successor_without_explicit_holds() {
    let playing = PlaybackPhase::Playing;
    assert_eq!(
        next_staging_tick(&playing, 7, Some((7, Tick(40))), Tick(40), None),
        Some(Tick(41)),
        "eligible + 1 may be rendered offscreen"
    );
    assert_eq!(
        next_staging_tick(&playing, 7, Some((7, Tick(40))), Tick(39), None),
        None,
        "lookahead never exceeds one tick beyond current eligibility"
    );
    assert_eq!(
        next_staging_tick(&playing, 7, Some((7, Tick(40))), Tick(80), None),
        Some(Tick(41)),
        "a late host still stages the immediate successor, never the newest packet"
    );
    assert_eq!(
        next_staging_tick(&playing, 8, Some((7, Tick(40))), Tick(40), None),
        None,
        "a stale painted epoch cannot select a new epoch's packet"
    );
    assert_eq!(
        next_staging_tick(
            &PlaybackPhase::Paused,
            7,
            Some((7, Tick(40))),
            Tick(40),
            None
        ),
        None
    );
    assert_eq!(
        next_staging_tick(&playing, 7, Some((7, Tick(40))), Tick(40), Some(Tick(41))),
        None,
        "first-picture and capture holds remain on the synchronous exact path"
    );
}

/// One resolved placement, for the layout and content fixtures. Only the
/// fields those two read are meaningful here.
fn placement(model_index: u32, disk: u32, position: [f32; 3]) -> ScenePlacement {
    let root = lycoris_render::published::placement_matrix(lycoris_engine::placement::Placement {
        position: lycoris_engine::placement::Vector3::new(position[0], position[1], position[2]),
        posture: lycoris_engine::placement::Posture::default(),
    })
    .unwrap_or(lycoris_assets::transform::NodeMatrices {
        base: [[0.0; 4]; 4],
        world: [[0.0; 4]; 4],
    });
    ScenePlacement {
        model_camera_binding: None,
        object_registration: 0,
        actor: ActorId {
            index: model_index as u16,
            generation: 1,
        },
        character: model_index,
        variant: 0,
        disk: Some(DiskIndex(disk)),
        selector: Some(1),
        address: Some(format!("{disk}#0.1/1~0")),
        package: Some(Arc::new(vec![0u8; 16])),
        prepared_materials: None,
        tree_segment: 0,
        tree_offset: 0,
        root,
        pose: None,
        pose_word: 0,
        page: None,
        pose_tracks: 0,
        pose_bound: 0,
        pose_unbound: 0,
        yaw_only: true,
        model_index,
        position,
        yaw: 0.0,
        visible: true,
        items: 1,
        triangles: 1,
        hidden_at_spawn: 0,
        unresolved: None,
        palette_morph: lycoris_formats::palette_morph::LiveParameters::default(),
        colour_rate: [1.0; 4],
        node_colour_rates: Vec::new(),
        node_palette_morphs: Vec::new(),
        texture_modifiers: Vec::new(),
        waves: Vec::new(),
        shadow_colour_rate: [1.0; 4],
        bustup: None,
    }
}

/// Plan section 3's reuse rule: a picture whose actors only moved keeps its
/// layout generation, because a generation is topology and a placement is
/// not.
#[test]
fn a_layout_generation_survives_every_tick_whose_topology_is_unchanged() {
    let mut tracker = LayoutTracker::default();
    let mut packet = FramePacket::default();
    packet.placements.push(placement(3, 1207, [0.0, 0.0, 0.0]));
    packet.placements.push(placement(7, 1029, [1.0, 0.0, 0.0]));
    let mut key = Vec::new();
    packet.write_layout_key(&mut key);
    let (first, reused) = tracker.observe(&key);
    assert_eq!(
        (first, reused),
        (1, false),
        "the first picture has no predecessor"
    );
    // Sixty ticks of motion: the same actors, moving.
    for tick in 1..=60 {
        packet.placements.clear();
        packet
            .placements
            .push(placement(3, 1207, [tick as f32, 0.0, 0.0]));
        packet
            .placements
            .push(placement(7, 1029, [1.0, tick as f32, 0.0]));
        packet.write_layout_key(&mut key);
        let (generation, reused) = tracker.observe(&key);
        assert_eq!(generation, first, "tick {tick} kept the generation");
        assert!(reused, "tick {tick} reused it");
    }
    assert_eq!((tracker.reused(), tracker.replaced()), (60, 1));
    assert_eq!(tracker.reuse_rate(), Some(60.0 / 61.0));
}

/// Topology, ordering and ownership each replace it.
#[test]
fn a_topology_change_replaces_the_generation() {
    let mut tracker = LayoutTracker::default();
    let one: Vec<LayoutEntry> = vec![(3, 1207, Some(1), 0), (7, 1029, Some(1), 0)];
    let (first, _) = tracker.observe(&one);
    // An actor appears.
    let (added, reused) = tracker.observe(&[
        (3, 1207, Some(1), 0),
        (7, 1029, Some(1), 0),
        (9, 3154, Some(1), 0),
    ]);
    assert!(!reused);
    assert_ne!(added, first);
    // The same actors in a different order — the console's object
    // registration order is the paint-order tie-break, so this is a
    // different scene and not the same one re-sorted.
    let (reordered, reused) = tracker.observe(&[
        (7, 1029, Some(1), 0),
        (3, 1207, Some(1), 0),
        (9, 3154, Some(1), 0),
    ]);
    assert!(!reused);
    assert_ne!(reordered, added);
    // A slot that changed owner: same index, different package.
    let (owner, reused) = tracker.observe(&[
        (7, 1029, Some(1), 0),
        (3, 1208, Some(1), 0),
        (9, 3154, Some(1), 0),
    ]);
    assert!(!reused);
    assert_ne!(owner, reordered);

    let (model, reused) = tracker.observe(&[
        (7, 1029, Some(1), 0),
        (3, 1208, Some(43), 0),
        (9, 3154, Some(1), 0),
    ]);
    assert!(!reused);
    assert_ne!(model, owner);
    // And back to the first topology: a generation is never reused by
    // value, because the geometry it named has been retired.
    let (again, reused) = tracker.observe(&one);
    assert!(!reused);
    assert_ne!(again, first);
    assert_eq!((tracker.reused(), tracker.replaced()), (0, 6));
    assert_eq!(tracker.reuse_rate(), Some(0.0));
}

/// The content word is what the presenter compares: it moves when a
/// placement moves and is stable when nothing does, so an upload decision
/// never depends on holding the previous packet.
#[test]
fn the_content_word_tracks_the_placements_and_not_the_topology() {
    let mut packet = FramePacket::default();
    packet.placements.push(placement(3, 1207, [0.0, 0.0, 0.0]));
    let still = packet.content_word();
    assert_eq!(
        still,
        packet.content_word(),
        "it is a function of the packet"
    );
    packet.placements.clear();
    packet.placements.push(placement(3, 1207, [0.0, 0.0, 0.25]));
    assert_ne!(
        still,
        packet.content_word(),
        "a moved actor is a new picture"
    );
    // A layout change is not required for the content to move, and an
    // unresolved placement contributes nothing either way.
    packet.placements.clear();
    packet.placements.push(placement(3, 1207, [0.0, 0.0, 0.0]));
    let mut unresolved = placement(9, 3154, [5.0, 0.0, 0.0]);
    unresolved.package = None;
    packet.placements.push(unresolved);
    assert_eq!(still, packet.content_word());
}

#[test]
fn selection_prefers_the_audio_timeline_and_names_the_fallback() {
    let selector = PictureSelector::default();
    // 48,000 frames at 48 kHz is one second, which is tick 60 at 60 Hz.
    let (tick, basis) = selector.eligible(Some((48_000, 48_000)), 0);
    assert_eq!((tick.0, basis), (60, SelectionBasis::AudioTimeline));
    // Half a tick of audio still selects the tick that has elapsed.
    let (tick, _) = selector.eligible(Some((48_000 / 120, 48_000)), 0);
    assert_eq!(tick.0, 0);
    let (tick, basis) = selector.eligible(Some((48_000 * 2 - 1, 48_000)), 0);
    assert_eq!((tick.0, basis), (119, SelectionBasis::AudioTimeline));
    // No audio: the session's own active nanoseconds, and the report must
    // be able to see that it was the fallback.
    let (tick, basis) = selector.eligible(None, 1_000_000_000);
    assert_eq!((tick.0, basis), (60, SelectionBasis::WallClock));
    // A zero sample rate cannot silently divide; it is the same fallback.
    let (_, basis) = selector.eligible(Some((100, 0)), 0);
    assert_eq!(basis, SelectionBasis::WallClock);
}

#[test]
fn frame_buffer_sets_are_exactly_three_and_stall_explicitly() {
    let sets = FrameBufferSets::new(FRAME_BUFFER_SETS);
    assert_eq!(sets.total(), 3);
    let held: Vec<_> = (0..3).filter_map(|_| sets.acquire()).collect();
    assert_eq!(held.len(), 3);
    assert!(sets.acquire().is_none(), "a fourth set is never allocated");
    assert_eq!(sets.stalls(), 1);
    for packet in held {
        sets.release(packet);
    }
    assert_eq!(sets.free_sets(), 3);
}

#[test]
fn the_packet_slot_keeps_the_newest_and_returns_the_rest() {
    let sets = Arc::new(FrameBufferSets::new(FRAME_BUFFER_SETS));
    let slot = PacketSlot::new(Arc::clone(&sets));
    let mut first = sets.acquire().unwrap_or_default();
    first.tick = Tick(1);
    let mut second = sets.acquire().unwrap_or_default();
    second.tick = Tick(2);
    let now = Instant::now();
    assert!(slot.publish(first, now).is_none());
    assert!(slot.publish(second, now).is_none());
    assert_eq!(
        slot.dropped(),
        0,
        "publication preserves the due predecessor"
    );
    let taken = slot.take().unwrap_or_default();
    assert_eq!(taken.tick.0, 2);
    assert_eq!(
        slot.dropped(),
        1,
        "collection explicitly supersedes the older due tick"
    );
    assert!(slot.take().is_none());
    sets.release(taken);
    assert_eq!(sets.free_sets(), 3);
}

/// The transition is gated on the tick's own deadline, which is what lets the
/// picture worker prepare a tick early: the packet waits here until the
/// audio clock reaches it, so no frame shows a tick that is not yet due and
/// no frame waits on a preparation that has not started.
#[test]
fn a_packet_is_not_collected_before_its_tick_falls_due() {
    let sets = Arc::new(FrameBufferSets::new(FRAME_BUFFER_SETS));
    let slot = PacketSlot::new(Arc::clone(&sets));
    let mut packet = sets.acquire().unwrap_or_default();
    packet.tick = Tick(9);
    assert!(
        slot.publish(packet, Instant::now() + Duration::from_secs(30))
            .is_none()
    );
    assert!(slot.take().is_none(), "not due for another thirty seconds");
    assert_eq!(slot.dropped(), 0);
    // The worker re-reads the clock and moves the deadline onto now.
    assert!(slot.refresh_due(0, |_| Instant::now()));
    let taken = slot.take().unwrap_or_default();
    assert_eq!(taken.tick.0, 9);
    assert!(slot.take().is_none());
    sets.release(taken);
    assert_eq!(sets.free_sets(), 3);
}

#[test]
fn two_pending_pictures_preserve_due_and_future_ownership() -> Result<(), String> {
    let sets = Arc::new(FrameBufferSets::new(3));
    let slot = PacketSlot::new(Arc::clone(&sets));
    let now = Instant::now();
    let later = now + Duration::from_millis(17);
    for (tick, due) in [(117, now), (118, later)] {
        let mut packet = sets.acquire().ok_or("missing initial set")?;
        packet.tick = Tick(tick);
        packet.epoch = 7;
        assert!(slot.publish(packet, due).is_none());
    }
    assert_eq!(sets.free_sets(), 1);
    let mut third = sets.acquire().ok_or("missing third set")?;
    third.tick = Tick(119);
    third.epoch = 7;
    let third = slot
        .publish(third, later)
        .ok_or("queue accepted a third pending packet")?;
    assert_eq!(third.tick, Tick(119));
    assert!(
        sets.acquire().is_none(),
        "two queued plus one owned exhaust three sets"
    );
    assert_eq!(
        slot.dropped(),
        0,
        "capacity returns ownership without superseding"
    );
    let due = slot
        .take_at(now)
        .ok_or("tick 117 was lost to future tick 118")?;
    assert_eq!(due.tick, Tick(117));
    assert!(slot.take_at(now).is_none(), "future picture remains gated");
    sets.release(third);
    sets.release(due);
    let future = slot
        .take_at(later)
        .ok_or("prepared successor was not retained")?;
    assert_eq!(future.tick, Tick(118));
    sets.release(future);
    assert_eq!(slot.dropped(), 0);
    assert_eq!(sets.free_sets(), 3);
    Ok(())
}

#[test]
fn ahead_owner_recycles_on_drop_and_restore_keeps_the_earliest_two() -> Result<(), String> {
    let sets = Arc::new(FrameBufferSets::new(3));
    let slot = PacketSlot::new(Arc::clone(&sets));
    let now = Instant::now();
    for tick in [11, 12] {
        let mut packet = sets.acquire().ok_or("missing queued set")?;
        packet.epoch = 7;
        packet.tick = Tick(tick);
        assert!(slot.publish(packet, now).is_none());
    }
    let mut packet = sets.acquire().ok_or("missing ahead set")?;
    packet.epoch = 7;
    packet.tick = Tick(10);
    let ahead = AheadPacket {
        packet: Some(packet),
        due_at: now,
        sets: Arc::clone(&sets),
    };
    slot.restore_ahead(ahead);
    let ticks = slot
        .inner
        .lock()
        .map_err(|_| "ahead slot fixture poisoned")?
        .packets
        .iter()
        .map(|(packet, _)| packet.tick.0)
        .collect::<Vec<_>>();
    assert_eq!(ticks, vec![10, 11]);
    assert_eq!(slot.dropped(), 1, "the furthest successor was retired");
    drop(slot);
    assert_eq!(sets.free_sets(), 3, "every lease returned after shutdown");

    let mut packet = sets.acquire().ok_or("missing drop-guard set")?;
    packet.tick = Tick(20);
    drop(AheadPacket {
        packet: Some(packet),
        due_at: now,
        sets: Arc::clone(&sets),
    });
    assert_eq!(sets.free_sets(), 3, "dropping the guard recycles its set");
    Ok(())
}

#[test]
fn queue_refresh_retires_old_epochs_and_never_admits_a_stale_producer() -> Result<(), String> {
    let sets = Arc::new(FrameBufferSets::new(3));
    let slot = PacketSlot::new(Arc::clone(&sets));
    let now = Instant::now();
    for tick in [117, 118] {
        let mut packet = sets.acquire().ok_or("missing epoch fixture set")?;
        packet.tick = Tick(tick);
        packet.epoch = 7;
        assert!(slot.publish(packet, now).is_none());
    }
    let mut in_flight = sets.acquire().ok_or("missing in-flight set")?;
    in_flight.epoch = 7;
    assert!(slot.refresh_due(8, |_| now));
    assert_eq!(slot.dropped(), 2);
    assert_eq!(sets.free_sets(), 2);
    let stale = slot
        .publish(in_flight, now)
        .ok_or("stale producer was admitted")?;
    slot.discard(stale);
    assert!(!slot.refresh_due(7, |_| now));
    assert!(slot.take_at(now).is_none());
    assert_eq!(slot.dropped(), 3);
    let mut current = sets.acquire().ok_or("missing current set")?;
    current.epoch = 8;
    current.tick = Tick(1);
    assert!(slot.publish(current, now).is_none());
    let current = slot
        .take_at(now)
        .ok_or("new epoch did not admit tick one")?;
    assert_eq!((current.epoch, current.tick), (8, Tick(1)));
    sets.release(current);
    assert_eq!(sets.free_sets(), 3);
    Ok(())
}

#[test]
fn exact_tick_deadlines_survive_backward_clock_basis_changes() -> Result<(), String> {
    let selector = PictureSelector::default();
    assert_eq!(
        selector.until_tick(Tick(4), Some((0, 48_000)), 0),
        Duration::from_nanos(66_666_667)
    );
    assert_eq!(
        selector.until_tick(Tick(1), Some((800, 48_000)), 0),
        Duration::ZERO
    );
    let sets = Arc::new(FrameBufferSets::new(3));
    let slot = PacketSlot::new(Arc::clone(&sets));
    let now = Instant::now();
    for tick in [4, 5] {
        let mut packet = sets.acquire().ok_or("missing clock fixture set")?;
        packet.tick = Tick(tick);
        assert!(slot.publish(packet, now).is_none());
    }
    assert!(!slot.refresh_due(0, |tick| now
        + selector.until_tick(tick, Some((0, 48_000)), 0)));
    assert!(slot.take_at(now + Duration::from_millis(17)).is_none());
    let fourth = slot
        .take_at(now + Duration::from_nanos(66_666_667))
        .ok_or("tick four not due")?;
    assert_eq!(fourth.tick, Tick(4));
    sets.release(fourth);
    assert_eq!(slot.dropped(), 0);
    drop(slot);
    assert_eq!(
        sets.free_sets(),
        3,
        "shutdown returns the uncollected future set"
    );
    Ok(())
}

#[test]
fn collection_reads_the_current_clock_after_pause_and_defers_on_contention() -> Result<(), String> {
    let sets = Arc::new(FrameBufferSets::new(3));
    let clock = SampleClockTimeline::new(48_000, "collection fixture".to_owned());
    clock.publish(800);
    let timeline: SharedTimeline = Arc::new(Mutex::new(Box::new(clock.clone())));
    let simulation = Arc::new(Mutex::new(crate::simulation_worker::SimulationStatus {
        epoch: 7,
        active_nanos: 1_000_000_000u128.div_ceil(60),
        ..Default::default()
    }));
    let slot = PacketSlot::with_clock(
        Arc::clone(&sets),
        Arc::clone(&timeline),
        Arc::clone(&simulation),
        PictureSelector::default(),
    );
    for tick in [1, 2] {
        let mut packet = sets.acquire().ok_or("missing collection fixture set")?;
        packet.epoch = 7;
        packet.tick = Tick(tick);
        // Both predictions have expired. Actual eligibility must prevail.
        assert!(slot.publish(packet, Instant::now()).is_none());
    }
    assert_eq!(slot.newest_due_tick(), Some((7, Tick(1))));
    let first = slot.take().ok_or("due picture was not collected")?;
    assert_eq!(first.tick, Tick(1));
    sets.release(first);
    clock.silence();
    assert_eq!(slot.newest_due_tick(), None);
    assert!(
        slot.take().is_none(),
        "paused clock must not admit tick two on an expired prediction"
    );
    assert_eq!(slot.dropped(), 0);
    clock.publish(1_600);
    let held_clock = timeline.lock().map_err(|_| "clock fixture poisoned")?;
    assert_eq!(slot.newest_due_tick(), None);
    assert!(
        slot.take().is_none(),
        "clock contention must defer, not select from wall time"
    );
    drop(held_clock);
    assert_eq!(slot.newest_due_tick(), Some((7, Tick(2))));
    let second = slot.take().ok_or("resumed clock did not admit tick two")?;
    assert_eq!(second.tick, Tick(2));
    sets.release(second);
    let mut stale = sets.acquire().ok_or("missing stale fixture set")?;
    stale.epoch = 7;
    assert!(slot.publish(stale, Instant::now()).is_none());
    simulation
        .lock()
        .map_err(|_| "status fixture poisoned")?
        .epoch = 8;
    assert_eq!(slot.newest_due_tick(), None);
    assert!(
        slot.take().is_none(),
        "collection must reject old-epoch packets before worker refresh"
    );
    assert!(slot.refresh_due(8, |_| Instant::now()));
    assert_eq!(sets.free_sets(), 3);
    Ok(())
}

#[test]
fn a_restored_successor_never_retires_the_held_picture() -> Result<(), String> {
    // Fix log §139: a state save held tick 857 while 854 was staged; the
    // mailbox held [855, 857], and restoring 854 retired 857.
    let sets = Arc::new(FrameBufferSets::new(4));
    let clock = SampleClockTimeline::new(48_000, "restore fixture".to_owned());
    clock.publish(800 * 853);
    let timeline: SharedTimeline = Arc::new(Mutex::new(Box::new(clock)));
    let simulation = Arc::new(Mutex::new(crate::simulation_worker::SimulationStatus {
        epoch: 1,
        tick: Tick(857),
        phase: PlaybackPhase::Playing,
        ..Default::default()
    }));
    let slot = PacketSlot::with_clock(
        Arc::clone(&sets),
        timeline,
        Arc::clone(&simulation),
        PictureSelector::default(),
    );
    let mut staged = sets.acquire().ok_or("missing staged set")?;
    staged.epoch = 1;
    staged.tick = Tick(854);
    for tick in [855, 857] {
        let mut packet = sets.acquire().ok_or("missing queued set")?;
        packet.epoch = 1;
        packet.tick = Tick(tick);
        assert!(slot.publish(packet, Instant::now()).is_none());
    }
    simulation
        .lock()
        .map_err(|_| "restore status fixture poisoned")?
        .capture_hold_pending = Some(Tick(857));
    slot.restore_ahead(AheadPacket {
        packet: Some(staged),
        due_at: Instant::now(),
        sets: Arc::clone(&sets),
    });
    let ticks = slot
        .inner
        .lock()
        .map_err(|_| "restore slot fixture poisoned")?
        .packets
        .iter()
        .map(|(packet, _)| packet.tick.0)
        .collect::<Vec<_>>();
    assert_eq!(ticks, vec![855, 857], "the held picture stays queued");
    assert_eq!(slot.dropped(), 1, "the returned predecessor was superseded");
    let held = slot.take().ok_or("the held picture was not collected")?;
    assert_eq!(held.tick, Tick(857));
    sets.release(held);
    Ok(())
}

#[test]
fn staged_successor_rechecks_pause_hold_and_epoch_before_promotion() -> Result<(), String> {
    let sets = Arc::new(FrameBufferSets::new(3));
    let clock = SampleClockTimeline::new(48_000, "ahead fixture".to_owned());
    clock.publish(800); // audio has reached tick 1
    let timeline: SharedTimeline = Arc::new(Mutex::new(Box::new(clock)));
    let simulation = Arc::new(Mutex::new(crate::simulation_worker::SimulationStatus {
        epoch: 7,
        tick: Tick(2),
        active_nanos: 1_000_000_000u128.div_ceil(60),
        phase: PlaybackPhase::Playing,
        ..Default::default()
    }));
    let slot = PacketSlot::with_clock(
        Arc::clone(&sets),
        timeline,
        Arc::clone(&simulation),
        PictureSelector::default(),
    );
    let mut packet = sets.acquire().ok_or("missing ahead fixture set")?;
    packet.epoch = 7;
    packet.tick = Tick(2);
    assert!(slot.publish(packet, Instant::now()).is_none());
    let ahead = slot
        .take_next_for_stage(Some((7, Tick(1))))
        .ok_or("successor was not staged")?;
    assert_eq!(slot.ahead_readiness(&ahead), AheadReadiness::Waiting);
    simulation
        .lock()
        .map_err(|_| "ahead status fixture poisoned")?
        .phase = PlaybackPhase::Paused;
    assert_eq!(slot.ahead_readiness(&ahead), AheadReadiness::Restore);
    {
        let mut status = simulation
            .lock()
            .map_err(|_| "ahead status fixture poisoned")?;
        status.phase = PlaybackPhase::Playing;
        status.capture_hold_pending = Some(Tick(2));
    }
    assert_eq!(
        slot.ahead_readiness(&ahead),
        AheadReadiness::Restore,
        "exact capture holds stay on ordinary synchronous collection"
    );
    {
        let mut status = simulation
            .lock()
            .map_err(|_| "ahead status fixture poisoned")?;
        status.capture_hold_pending = None;
        status.epoch = 8;
    }
    assert_eq!(slot.ahead_readiness(&ahead), AheadReadiness::Discard);
    drop(ahead);
    assert_eq!(sets.free_sets(), 3, "stale staged lease was recycled");
    Ok(())
}

#[test]
fn transition_endpoint_preserves_the_fade_pictures_due_before_it() -> Result<(), String> {
    let sets = Arc::new(FrameBufferSets::new(3));
    let clock = SampleClockTimeline::new(48_000, "transition collection fixture".to_owned());
    clock.publish(800);
    let timeline: SharedTimeline = Arc::new(Mutex::new(Box::new(clock.clone())));
    let simulation = Arc::new(Mutex::new(crate::simulation_worker::SimulationStatus {
        epoch: 7,
        tick: Tick(3),
        active_nanos: 3_000_000_000u128.div_ceil(60),
        transition_picture_pending: Some((
            Tick(3),
            crate::simulation_worker::TransitionPicture::OpaqueFade,
        )),
        ..Default::default()
    }));
    assert_eq!(
        held_picture_admission_tick(&simulation.lock().unwrap()),
        None
    );
    let slot = PacketSlot::with_clock(
        Arc::clone(&sets),
        timeline,
        Arc::clone(&simulation),
        PictureSelector::default(),
    );
    for tick in [1, 2] {
        let mut packet = sets.acquire().ok_or("missing transition fixture set")?;
        packet.epoch = 7;
        packet.tick = Tick(tick);
        assert!(slot.publish(packet, Instant::now()).is_none());
    }
    for tick in 1..=3 {
        assert!(
            !slot.discard_due_unheld_picture(),
            "a pending movie must retain every due fade picture until its endpoint paints"
        );
        assert_eq!(slot.newest_due_tick(), Some((7, Tick(tick))));
        let packet = slot.take().ok_or("fade picture was skipped")?;
        assert_eq!(packet.tick, Tick(tick));
        sets.release(packet);
        if tick == 1 {
            let mut endpoint = sets.acquire().ok_or("missing endpoint fixture set")?;
            endpoint.epoch = 7;
            endpoint.tick = Tick(3);
            assert!(slot.publish(endpoint, Instant::now()).is_none());
        }
        assert!(
            slot.take().is_none(),
            "transition admitted a future picture"
        );
        clock.publish((tick + 1) * 800);
    }
    assert_eq!(slot.dropped(), 0);
    assert_eq!(sets.free_sets(), 3);
    simulation.lock().unwrap().transition_picture_pending = None;
    let mut hidden_event = sets.acquire().ok_or("missing movie-owned fixture set")?;
    hidden_event.epoch = 7;
    hidden_event.tick = Tick(4);
    assert!(slot.publish(hidden_event, Instant::now()).is_none());
    assert!(slot.discard_due_unheld_picture());
    assert_eq!(slot.dropped(), 1);
    assert_eq!(sets.free_sets(), 3);
    Ok(())
}

#[test]
fn only_the_current_explicit_capture_hold_bypasses_audio_collection() -> Result<(), String> {
    let sets = Arc::new(FrameBufferSets::new(3));
    let clock = SampleClockTimeline::new(48_000, "capture collection fixture".to_owned());
    clock.publish(800); // audio has reached tick 1
    let timeline: SharedTimeline = Arc::new(Mutex::new(Box::new(clock)));
    let simulation = Arc::new(Mutex::new(crate::simulation_worker::SimulationStatus {
        epoch: 7,
        tick: Tick(2),
        active_nanos: 2_000_000_000u128.div_ceil(60),
        capture_hold_pending: Some(Tick(2)),
        ..Default::default()
    }));
    let slot = PacketSlot::with_clock(
        Arc::clone(&sets),
        timeline,
        Arc::clone(&simulation),
        PictureSelector::default(),
    );

    let mut predecessor = sets.acquire().ok_or("missing predecessor packet")?;
    predecessor.epoch = 7;
    predecessor.tick = Tick(1);
    assert!(slot.publish(predecessor, Instant::now()).is_none());
    let mut held = sets.acquire().ok_or("missing held packet")?;
    held.epoch = 7;
    held.tick = Tick(2);
    assert!(slot.publish(held, Instant::now()).is_none());
    assert_eq!(slot.newest_due_tick(), Some((7, Tick(2))));
    let held = slot
        .take()
        .ok_or("the explicit current capture hold stayed behind audio")?;
    assert_eq!((held.epoch, held.tick), (7, Tick(2)));
    sets.release(held);
    assert_eq!(
        slot.dropped(),
        1,
        "the held tick supersedes its predecessor"
    );

    // Two older prepared packets can occupy the whole pending queue. The
    // exact target has no buffer until capture admission retires them.
    for tick in [3, 4] {
        let mut old = sets.acquire().ok_or("missing full-queue predecessor")?;
        old.epoch = 7;
        old.tick = Tick(tick);
        assert!(slot.publish(old, Instant::now()).is_none());
    }
    {
        let mut status = simulation
            .lock()
            .map_err(|_| "capture status fixture poisoned")?;
        status.tick = Tick(5);
        status.capture_hold_pending = Some(Tick(5));
    }
    assert!(slot.refresh_for_held_picture(7, Tick(5)));
    assert_eq!(
        sets.free_sets(),
        3,
        "capture admission frees target capacity"
    );
    let mut target = sets.acquire().ok_or("missing exact target packet")?;
    target.epoch = 7;
    target.tick = Tick(5);
    assert!(slot.publish(target, Instant::now()).is_none());
    let target = slot
        .take()
        .ok_or("full-queue capture target was not admitted")?;
    assert_eq!(target.tick, Tick(5));
    sets.release(target);

    let mut future = sets.acquire().ok_or("missing future packet")?;
    future.epoch = 7;
    future.tick = Tick(6);
    assert!(slot.publish(future, Instant::now()).is_none());
    {
        let mut status = simulation
            .lock()
            .map_err(|_| "capture status fixture poisoned")?;
        status.capture_hold_pending = None;
    }
    assert!(
        slot.take().is_none(),
        "a released hold admitted a future tick"
    );
    {
        let mut status = simulation
            .lock()
            .map_err(|_| "capture status fixture poisoned")?;
        status.capture_hold_pending = Some(Tick(6));
        status.tick = Tick(5);
    }
    assert!(
        slot.take().is_none(),
        "a hold that was not on the current tick bypassed audio"
    );
    {
        let mut status = simulation
            .lock()
            .map_err(|_| "capture status fixture poisoned")?;
        status.tick = Tick(6);
        status.epoch = 8;
    }
    assert!(
        slot.take().is_none(),
        "a current hold admitted a packet from a retired epoch"
    );
    assert!(slot.refresh_due(8, |_| Instant::now()));
    assert_eq!(sets.free_sets(), 3);
    Ok(())
}

#[test]
fn ordered_packet_fifo_drains_predecessors_through_capture_and_retained_draw() -> Result<(), String>
{
    let sets = Arc::new(FrameBufferSets::new(3));
    let slot = PacketSlot::new(Arc::clone(&sets));
    for tick in [1, 2] {
        let mut packet = sets.acquire().ok_or("ordered packet set missing")?;
        packet.epoch = 7;
        packet.tick = Tick(tick);
        packet.ordered_presentation = true;
        assert!(slot.publish(packet, Instant::now()).is_none());
    }
    assert!(
        !slot.refresh_for_held_picture(7, Tick(3)),
        "full FIFO must await predecessor consumption"
    );
    let first = slot
        .take_matching(CollectionEligibility::Exact {
            epoch: 7,
            tick: Tick(3),
        })
        .ok_or("first retained predecessor missing")?;
    assert_eq!(first.tick, Tick(1));
    let retained = RetainedPicture::new(first, Arc::clone(&sets));
    let mut target = sets.acquire().ok_or("third ordered packet set missing")?;
    target.epoch = 7;
    target.tick = Tick(3);
    target.ordered_presentation = true;
    assert!(slot.publish(target, Instant::now()).is_none());
    assert!(
        sets.acquire().is_none(),
        "the previous prepared list owns its buffer until Draw/retirement"
    );
    for tick in [2, 3] {
        let packet = slot
            .take_matching(CollectionEligibility::Exact {
                epoch: 7,
                tick: Tick(3),
            })
            .ok_or("held dependency missing")?;
        assert_eq!(packet.tick, Tick(tick));
        sets.release(packet);
    }
    assert_eq!(slot.dropped(), 0);
    drop(retained);
    assert_eq!(sets.free_sets(), 3);
    Ok(())
}

#[test]
fn only_a_first_picture_from_the_current_republished_boundary_bypasses_audio() -> Result<(), String>
{
    let sets = Arc::new(FrameBufferSets::new(3));
    let clock = SampleClockTimeline::new(48_000, "seek picture fixture".to_owned());
    clock.publish(800); // audio has reached tick 1
    let timeline: SharedTimeline = Arc::new(Mutex::new(Box::new(clock)));
    let simulation = Arc::new(Mutex::new(crate::simulation_worker::SimulationStatus {
        epoch: 8,
        tick: Tick(2),
        active_nanos: 2_000_000_000u128.div_ceil(60),
        first_picture_pending: Some(Tick(2)),
        boundary_reports: vec![crate::simulation_worker::BoundaryOutcome {
            epoch: 7,
            target: 2,
            digest: "old target".to_owned(),
        }],
        ..Default::default()
    }));
    let slot = PacketSlot::with_clock(
        Arc::clone(&sets),
        timeline,
        Arc::clone(&simulation),
        PictureSelector::default(),
    );
    let mut target = sets.acquire().ok_or("missing seek target packet")?;
    target.epoch = 8;
    target.tick = Tick(2);
    assert!(slot.publish(target, Instant::now()).is_none());
    assert!(
        slot.take().is_none(),
        "an earlier seek record authorized a new epoch's first picture"
    );
    simulation
        .lock()
        .map_err(|_| "seek picture status fixture poisoned")?
        .boundary_reports
        .push(crate::simulation_worker::BoundaryOutcome {
            epoch: 8,
            target: 2,
            digest: "current target".to_owned(),
        });
    let target = slot
        .take()
        .ok_or("the current seek's first picture stayed behind paused audio")?;
    assert_eq!((target.epoch, target.tick), (8, Tick(2)));
    sets.release(target);
    Ok(())
}

// -----------------------------------------------------------------------
// The eligibility rule under a staircase device position
// -----------------------------------------------------------------------

/// Synthetic 48 kHz endpoint with 480-frame (10 ms) callbacks.
const CALLBACK_FRAMES: u64 = 480;
const TICK_FRAMES: u64 = 800;

/// The device's own report at `elapsed`: the staircase, floored onto the
/// callback grid, exactly as `rendered_frames` moves.
fn staircase(elapsed: Duration) -> u64 {
    let frames = (elapsed.as_nanos() * 48_000 / 1_000_000_000) as u64;
    frames / CALLBACK_FRAMES * CALLBACK_FRAMES
}

/// The fix: the same staircase through [`DevicePositionFilter`] advances
/// the eligible tick exactly once per vsync. This is the whole cadence
/// gate — a frame that finds no new tick is a redraw, and a frame that
/// finds two due pictures supersedes the older one at collection.
#[test]
fn the_filtered_position_advances_exactly_one_tick_per_vsync() {
    let selector = PictureSelector::default();
    let filter = DevicePositionFilter::default();
    let origin = Instant::now();
    let mut previous: Option<u64> = None;
    for frame in 0..600u64 {
        let at = Duration::from_nanos(frame * 1_000_000_000 / 60);
        let now = origin + at;
        let position = filter.position(staircase(at), CALLBACK_FRAMES, 48_000, now);
        let (tick, _) = selector.eligible(Some((position, 48_000)), 0);
        if let Some(previous) = previous {
            assert_eq!(
                tick.0,
                previous + 1,
                "frame {frame} advanced {} ticks, not one",
                tick.0 - previous
            );
        }
        previous = Some(tick.0);
    }
}

/// The bracket is the device's, so the filter can never claim more than the
/// endpoint has reported plus the one callback it has not reported yet —
/// the same bound `AudioClockReading::uncertainty_frames` publishes.
#[test]
fn the_filter_stays_inside_the_device_bracket_and_never_steps_back() {
    let filter = DevicePositionFilter::default();
    let origin = Instant::now();
    let mut last = 0u64;
    // A device that has stopped calling back: the position must hold, not
    // run away, however long this side keeps asking.
    for millis in 0..200u64 {
        let now = origin + Duration::from_millis(millis);
        let position = filter.position(9_600, CALLBACK_FRAMES, 48_000, now);
        assert!((9_600..=9_600 + CALLBACK_FRAMES).contains(&position));
        assert!(position >= last);
        last = position;
    }
    // And a device that jumps forward is followed, not averaged.
    let jumped = filter.position(
        48_000,
        CALLBACK_FRAMES,
        48_000,
        origin + Duration::from_millis(200),
    );
    assert_eq!(jumped, 48_000);
}

/// A granted lead (the Camp Config music hold returning) keeps the answer
/// moving on the wall clock while the device position stands still for the
/// held tail, never more than the grant past the device's bracket, and eases
/// back inside the bracket within `LEAD_SECONDS`.
#[test]
fn a_granted_lead_runs_through_a_held_tail_and_eases_back() {
    let filter = DevicePositionFilter::default();
    let origin = Instant::now();
    let held = 9_600u64;
    let before = filter.position(held, CALLBACK_FRAMES, 48_000, origin);
    let tail = 2_880u64; // 60 ms of held music still to play.
    filter.begin_lead(tail, origin);

    // The device stands still for the tail; the answer keeps moving.
    let mut last = before;
    for millis in [10u64, 20, 30, 40, 50] {
        let now = origin + Duration::from_millis(millis);
        let position = filter.position(held, CALLBACK_FRAMES, 48_000, now);
        assert!(
            position > last,
            "the picture clock does not freeze at {millis} ms"
        );
        assert!(position <= held + CALLBACK_FRAMES + tail);
        last = position;
    }

    // Then the device moves on at its own rate, `tail` behind the wall clock.
    let mut previous = last;
    for millis in (60..1_000u64).step_by(10) {
        let now = origin + Duration::from_millis(millis);
        let device = held + (millis - 60) * 48;
        let position = filter.position(device, CALLBACK_FRAMES, 48_000, now);
        assert!(position >= previous, "never steps back");
        previous = position;
    }
    // After the window the answer is back inside the device's bracket.
    let device = held + 1_100 * 48 - 60 * 48;
    let after = filter.position(
        device,
        CALLBACK_FRAMES,
        48_000,
        origin + Duration::from_millis(1_100),
    );
    assert!(after <= device + CALLBACK_FRAMES);

    // Without a grant the same held tail freezes inside the bracket.
    let plain = DevicePositionFilter::default();
    plain.position(held, CALLBACK_FRAMES, 48_000, origin);
    let frozen = plain.position(
        held,
        CALLBACK_FRAMES,
        48_000,
        origin + Duration::from_millis(50),
    );
    assert!(frozen <= held + CALLBACK_FRAMES);
}

/// `until_next_tick` is what the picture worker sleeps for. It must be the
/// time to the next boundary on whichever clock decided the eligible tick,
/// and never longer than one tick.
#[test]
fn the_wait_is_the_time_to_the_next_tick_boundary() {
    let selector = PictureSelector::default();
    let tick = Duration::from_nanos(1_000_000_000 / 60);
    // Audio basis: exactly on a boundary, a whole tick remains.
    assert_eq!(
        selector.until_next_tick(Some((TICK_FRAMES * 7, 48_000)), 0),
        tick
    );
    // Half a tick in, half remains.
    assert_eq!(
        selector.until_next_tick(Some((TICK_FRAMES * 7 + 400, 48_000)), 0),
        Duration::from_nanos(1_000_000_000 / 120)
    );
    // One frame short of the boundary: one frame of time.
    assert_eq!(
        selector.until_next_tick(Some((TICK_FRAMES * 8 - 1, 48_000)), 0),
        Duration::from_nanos(1_000_000_000 / 48_000)
    );
    // No audio: the same arithmetic on the session's active nanoseconds.
    // The division truncates, so the answer is at most one nanosecond
    // short — early, never late, which is the only safe direction for a
    // wait that must not overshoot the boundary it is aimed at.
    assert_eq!(selector.until_next_tick(None, 0), tick);
    assert_eq!(
        selector.until_next_tick(None, 1_000_000_000 / 120),
        Duration::from_nanos(1_000_000_000 / 120)
    );
    // Never more than one tick, on either basis.
    for frames in [0u64, 1, 799, 800, 801, 48_000, 123_457] {
        assert!(selector.until_next_tick(Some((frames, 48_000)), 0) <= tick);
    }
}

#[test]
fn startup_first_picture_receipt_admits_its_exact_tick_without_advancing_audio()
-> Result<(), String> {
    let sets = Arc::new(FrameBufferSets::new(3));
    let clock = SampleClockTimeline::new(48_000, "held startup audio fixture".to_owned());
    clock.publish(0); // Real held PCM has a constant logical picture position.
    let timeline: SharedTimeline = Arc::new(Mutex::new(Box::new(clock.clone())));
    let simulation = Arc::new(Mutex::new(crate::simulation_worker::SimulationStatus {
        epoch: 17,
        tick: Tick(1),
        first_picture_pending: Some(Tick(1)),
        first_picture_admission: Some((17, Tick(1))),
        ..Default::default()
    }));
    let slot = PacketSlot::with_clock(
        Arc::clone(&sets),
        timeline,
        Arc::clone(&simulation),
        PictureSelector::default(),
    );
    let mut first = sets.acquire().ok_or("missing startup picture set")?;
    first.epoch = 17;
    first.tick = Tick(1);
    assert!(
        slot.publish(first, Instant::now() + Duration::from_secs(60))
            .is_none()
    );
    assert_eq!(slot.newest_due_tick(), Some((17, Tick(1))));
    let first = slot
        .take()
        .ok_or("the live first picture stayed behind held audio")?;
    assert_eq!((first.epoch, first.tick), (17, Tick(1)));
    sets.release(first);
    assert_eq!(clock.position_frames(), Some(0));

    // Once acknowledged, an ordinary next picture still needs real audio time.
    {
        let mut status = simulation
            .lock()
            .map_err(|_| "startup status fixture poisoned")?;
        status.first_picture_pending = None;
        status.first_picture_admission = None;
        status.tick = Tick(2);
    }
    let mut next = sets.acquire().ok_or("missing ordinary picture set")?;
    next.epoch = 17;
    next.tick = Tick(2);
    assert!(slot.publish(next, Instant::now()).is_none());
    assert!(slot.newest_due_tick().is_none());
    assert!(slot.take().is_none());
    clock.publish(1600);
    let next = slot
        .take()
        .ok_or("ordinary picture missing after its real audio credit")?;
    assert_eq!(next.tick, Tick(2));
    sets.release(next);

    // A transition is a separate wait and must preserve its intervening fades.
    {
        let mut status = simulation
            .lock()
            .map_err(|_| "startup status fixture poisoned")?;
        status.tick = Tick(3);
        status.transition_picture_pending =
            Some((Tick(3), crate::simulation_worker::TransitionPicture::FadeIn));
        status.first_picture_admission = Some((17, Tick(1))); // Retired receipt is harmless.
    }
    let mut transition = sets.acquire().ok_or("missing transition picture set")?;
    transition.epoch = 17;
    transition.tick = Tick(3);
    assert!(slot.publish(transition, Instant::now()).is_none());
    assert!(slot.take().is_none());
    clock.publish(2400);
    let transition = slot
        .take()
        .ok_or("transition missing at its real audio boundary")?;
    assert_eq!(transition.tick, Tick(3));
    sets.release(transition);
    assert_eq!(slot.dropped(), 0);
    assert_eq!(sets.free_sets(), 3);
    Ok(())
}

#[test]
fn stale_first_picture_receipts_do_not_authorize_a_matching_numeric_tick() -> Result<(), String> {
    let sets = Arc::new(FrameBufferSets::new(3));
    let clock = SampleClockTimeline::new(48_000, "stale startup receipt fixture".to_owned());
    clock.publish(0);
    let timeline: SharedTimeline = Arc::new(Mutex::new(Box::new(clock)));
    let simulation = Arc::new(Mutex::new(crate::simulation_worker::SimulationStatus {
        epoch: 8,
        tick: Tick(1),
        first_picture_pending: Some(Tick(1)),
        ..Default::default()
    }));
    let slot = PacketSlot::with_clock(
        Arc::clone(&sets),
        timeline,
        Arc::clone(&simulation),
        PictureSelector::default(),
    );
    let mut first = sets.acquire().ok_or("missing stale-receipt picture set")?;
    first.epoch = 8;
    first.tick = Tick(1);
    assert!(slot.publish(first, Instant::now()).is_none());

    for receipt in [
        None,
        Some((7, Tick(1))),
        Some((8, Tick(0))),
        Some((8, Tick(2))),
    ] {
        simulation
            .lock()
            .map_err(|_| "receipt status fixture poisoned")?
            .first_picture_admission = receipt;
        assert!(slot.newest_due_tick().is_none());
        assert!(
            slot.take().is_none(),
            "stale receipt {receipt:?} admitted the packet"
        );
    }
    {
        let mut status = simulation
            .lock()
            .map_err(|_| "receipt status fixture poisoned")?;
        status.first_picture_admission = Some((8, Tick(1)));
        status.tick = Tick(2);
    }
    assert!(
        slot.take().is_none(),
        "the simulation already left the held tick"
    );
    {
        let mut status = simulation
            .lock()
            .map_err(|_| "receipt status fixture poisoned")?;
        status.tick = Tick(1);
        status.epoch = 9;
    }
    assert!(slot.take().is_none(), "a new epoch reused the old receipt");
    {
        let mut status = simulation
            .lock()
            .map_err(|_| "receipt status fixture poisoned")?;
        status.epoch = 8;
        status.first_picture_pending = None;
    }
    assert!(
        slot.take().is_none(),
        "a retired pending hold reused its receipt"
    );
    simulation
        .lock()
        .map_err(|_| "receipt status fixture poisoned")?
        .first_picture_pending = Some(Tick(1));
    let first = slot
        .take()
        .ok_or("current exact worker receipt was not admitted")?;
    assert_eq!((first.epoch, first.tick), (8, Tick(1)));
    sets.release(first);
    assert_eq!(slot.dropped(), 0);
    assert_eq!(sets.free_sets(), 3);
    Ok(())
}
