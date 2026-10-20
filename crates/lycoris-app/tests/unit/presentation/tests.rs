use super::*;

#[test]
fn native_reset_retains_cpp_history_once_across_the_title_runtime() -> Result<(), String> {
    let media = crate::native_visual::PersistenceMediaState::new(Some(vec![59; 128 * 256 * 4]))?;
    let mut presenter = Presenter {
        epoch: 7,
        persistence_draw: Some(crate::native_visual::PreparedStamp {
            tick: 900,
            identity: [17; 32],
        }),
        staged_persistence_media: Some(media.clone()),
        uploaded_tick: Some(900),
        layout: Some(4),
        ..Default::default()
    };
    presenter.retire_for_native_reset(None)?;
    assert!(presenter.texture().is_none());
    assert!(presenter.native_reset_pending);
    // Title initialization resets its reporting after the CGame receipt.
    presenter.reset_measurements();
    presenter.enter_epoch(8, None);
    assert_eq!(presenter.staged_persistence_media.as_ref(), Some(&media));
    assert!(presenter.persistence_draw.is_none());
    assert!(presenter.layout.is_none());
    assert!(!presenter.native_reset_pending);
    // An unrelated new runtime still releases the old game's media.
    presenter.enter_epoch(9, None);
    assert!(presenter.staged_persistence_media.is_none());

    presenter.staged_persistence_media = Some(media);
    presenter.retire_for_native_reset(None)?;
    presenter.retire(None);
    presenter.enter_epoch(10, None);
    assert!(presenter.staged_persistence_media.is_none());
    Ok(())
}

#[test]
fn ordinary_persistence_history_survives_preferences_but_not_a_new_epoch() -> Result<(), String> {
    let prepared = crate::native_visual::PreparedStamp {
        tick: 72,
        identity: [9; 32],
    };
    let media = crate::native_visual::PersistenceMediaState::new(Some(vec![35; 128 * 256 * 4]))?;
    let mut presenter = Presenter {
        epoch: 6,
        persistence_draw: Some(prepared),
        staged_persistence_media: Some(media.clone()),
        ..Default::default()
    };
    assert!(presenter.native_video.is_none());
    presenter.set_texture_filter(crate::materials::TextureFilter::Nearest);
    presenter.enter_epoch(6, None);
    assert_eq!(presenter.persistence_draw, Some(prepared));
    assert_eq!(presenter.staged_persistence_media.as_ref(), Some(&media));
    presenter.enter_epoch(7, None);
    assert!(presenter.persistence_draw.is_none());
    assert!(presenter.staged_persistence_media.is_none());

    // A saved cut is staged before the restored runtime chooses its new host
    // epoch. Its portable owner must survive this cold attachment boundary.
    let portable = crate::native_visual::PersistenceDrawMediaState {
        cut_tick: 72,
        prepared,
        pixels: media,
    };
    presenter.stage_persistence_media(Some(portable.clone()), 72)?;
    presenter.enter_epoch(8, None);
    assert_eq!(presenter.staged_persistence_draw.as_ref(), Some(&portable));
    assert!(
        presenter
            .stage_persistence_media(Some(portable.clone()), 73)
            .is_err()
    );
    assert_eq!(presenter.staged_persistence_draw.as_ref(), Some(&portable));
    Ok(())
}

fn native_wait_packet(
    sets: &crate::playback::FrameBufferSets,
    epoch: u64,
    tick: u64,
) -> Result<FramePacket, String> {
    let mut packet = sets
        .acquire()
        .ok_or("native wait fixture has no free set")?;
    packet.epoch = epoch;
    packet.tick = lycoris_core::Tick(tick);
    packet.prepared_identity = [tick.saturating_add(1) as u8; 32];
    packet
        .global_visual
        .install_virtual_gs(lycoris_engine::world::global_visual::ORDINARY_USA_VIRTUAL_GS)
        .map_err(|error| error.to_string())?;
    for _ in 0..tick {
        packet
            .global_visual
            .begin_main_loop(&mut 0)
            .map_err(|error| error.to_string())?;
    }
    Ok(packet)
}

#[test]
fn ordered_field_overlay_wait_keeps_the_predecessor_ready_until_text_arrives() -> Result<(), String>
{
    let sets = std::sync::Arc::new(crate::playback::FrameBufferSets::new(3));
    let slot = PacketSlot::new(std::sync::Arc::clone(&sets));
    let mut presenter = Presenter {
        epoch: 7,
        ..Default::default()
    };
    for tick in 25..=26 {
        let mut packet = sets.acquire().ok_or("missing field packet")?;
        packet.epoch = 7;
        packet.tick = lycoris_core::Tick(tick);
        packet.ordered_presentation = true;
        assert!(slot.publish(packet, Instant::now()).is_none());
    }
    for _ in 0..3 {
        let packet = presenter
            .take_for_presentation(&slot)
            .ok_or("missing waiting field picture")?;
        assert_eq!(packet.tick.0, 25);
        presenter.wait_for_overlay(&slot, packet);
        assert_eq!(
            presenter.ready_tick(&slot),
            Some((7, lycoris_core::Tick(25)))
        );
        assert_eq!(slot.newest_due_tick(), Some((7, lycoris_core::Tick(26))));
    }
    for tick in 25..=26 {
        let packet = presenter
            .take_for_presentation(&slot)
            .ok_or("field order was lost")?;
        assert_eq!(packet.tick.0, tick);
        sets.release(packet);
    }
    assert_eq!(slot.dropped(), 0);
    assert_eq!(sets.free_sets(), 3);
    assert!(presenter.native_video.is_none());
    Ok(())
}

#[test]
fn native_overlay_wait_retains_predecessor_order_and_three_set_backpressure() -> Result<(), String>
{
    use crate::playback::{FrameBufferSets, RetainedPicture};
    use std::sync::Arc;
    let sets = Arc::new(FrameBufferSets::new(3));
    let slot = PacketSlot::new(Arc::clone(&sets));
    let previous = native_wait_packet(&sets, 2, 28)?;
    let mut video = crate::native_visual::NativeVideo::new(
        &previous.global_visual,
        crate::native_visual::PreparedStamp {
            tick: 28,
            identity: previous.prepared_identity,
        },
    )?;
    let receipt = video.draw_submitted(video.prepared)?;
    video.finish(receipt)?;
    video.startup_copy()?;
    let mut presenter = Presenter {
        epoch: 2,
        native_video: Some(video),
        native_prepared: Some(RetainedPicture::new(previous, Arc::clone(&sets))),
        ..Default::default()
    };
    assert!(
        slot.publish(native_wait_packet(&sets, 2, 29)?, Instant::now())
            .is_none()
    );
    assert!(
        slot.publish(native_wait_packet(&sets, 2, 30)?, Instant::now())
            .is_none()
    );
    let predecessor = presenter
        .take_for_presentation(&slot)
        .ok_or("missing predecessor")?;
    assert_eq!(predecessor.tick.0, 29);
    presenter.wait_for_overlay(&slot, predecessor);
    assert_eq!(
        presenter.ready_tick(&slot),
        Some((2, lycoris_core::Tick(29)))
    );
    assert_eq!(slot.newest_due_tick(), Some((2, lycoris_core::Tick(30))));
    assert_eq!(sets.free_sets(), 0);
    assert!(
        sets.acquire().is_none(),
        "pending overlay allocated a fourth set"
    );
    assert_eq!(
        presenter
            .native_video
            .as_ref()
            .ok_or("missing video")?
            .cpu
            .main_loop_serial,
        28
    );
    // The source read can remain pending for multiple UI polls. No successor
    // is collected and no CPU/video boundary is committed by those retries.
    for _ in 0..3 {
        let predecessor = presenter
            .take_for_presentation(&slot)
            .ok_or("wait owner disappeared")?;
        assert_eq!(predecessor.tick.0, 29);
        presenter.wait_for_overlay(&slot, predecessor);
    }
    for tick in [29, 30] {
        let packet = presenter
            .take_for_presentation(&slot)
            .ok_or("native successor disappeared")?;
        assert_eq!(packet.tick.0, tick);
        let video = presenter.native_video.as_mut().ok_or("missing video")?;
        video.main_loop(&packet.global_visual)?;
        let receipt = video.draw_submitted(video.prepared)?;
        video.finish(receipt)?;
        video.prepared_and_half(crate::native_visual::PreparedStamp {
            tick,
            identity: packet.prepared_identity,
        })?;
        presenter.native_prepared = Some(RetainedPicture::new(packet, Arc::clone(&sets)));
    }
    assert!(slot.take().is_none());
    assert_eq!(slot.dropped(), 0);
    assert_eq!(sets.free_sets(), 2);
    presenter.retire(None);
    assert_eq!(sets.free_sets(), 3);
    Ok(())
}

#[test]
fn native_overlay_wait_keeps_empty_capture_queue_ready_and_retires_the_original_pool()
-> Result<(), String> {
    use crate::playback::{FrameBufferSets, PictureSelector, SampleClockTimeline, SharedTimeline};
    use std::sync::{Arc, Mutex};
    let old_sets = Arc::new(FrameBufferSets::new(3));
    let clock = SampleClockTimeline::new(48_000, "held native overlay fixture".to_owned());
    clock.publish(0);
    let timeline: SharedTimeline = Arc::new(Mutex::new(Box::new(clock)));
    let status = Arc::new(Mutex::new(crate::simulation_worker::SimulationStatus {
        epoch: 2,
        tick: lycoris_core::Tick(29),
        capture_hold_pending: Some(lycoris_core::Tick(29)),
        ..Default::default()
    }));
    let slot = PacketSlot::with_clock(
        Arc::clone(&old_sets),
        timeline,
        status,
        PictureSelector::default(),
    );
    assert!(
        slot.publish(native_wait_packet(&old_sets, 2, 29)?, Instant::now())
            .is_none()
    );
    let mut presenter = Presenter {
        epoch: 2,
        ..Default::default()
    };
    let held = presenter
        .take_for_presentation(&slot)
        .ok_or("capture did not admit its exact packet")?;
    presenter.wait_for_overlay(&slot, held);
    let persistence_history = crate::native_visual::PersistenceMediaState::new(Some(
        (0..128 * 256 * 4)
            .map(|index| (index % 251) as u8)
            .collect(),
    ))?;
    presenter.staged_persistence_media = Some(persistence_history.clone());
    assert_eq!(slot.newest_due_tick(), None);
    assert_eq!(
        crate::paced_redraw_admission(
            true,
            false,
            true,
            false,
            Some((2, crate::PacingPhase::Paused)),
            Some((2, 28)),
            presenter.ready_tick(&slot),
        ),
        crate::RedrawAdmission::Picture,
        "an empty held queue must retry the retained predecessor after the read completes"
    );
    presenter.set_texture_filter(crate::materials::TextureFilter::Nearest);
    presenter.enter_epoch(2, None);
    assert_eq!(
        presenter.staged_persistence_media,
        Some(persistence_history)
    );
    assert_eq!(
        presenter.ready_tick(&slot),
        Some((2, lycoris_core::Tick(29)))
    );
    assert_eq!(old_sets.free_sets(), 2);
    let new_sets = Arc::new(FrameBufferSets::new(3));
    let replacement = PacketSlot::new(Arc::clone(&new_sets));
    presenter.enter_epoch(3, None);
    assert!(presenter.staged_persistence_media.is_none());
    assert!(presenter.staged_persistence_pass.is_none());
    assert_eq!(old_sets.free_sets(), 3);
    assert_eq!(presenter.ready_tick(&replacement), None);
    assert_eq!(new_sets.free_sets(), 3);
    assert_eq!(slot.dropped(), 0);
    Ok(())
}

#[test]
fn native_h_texel_grid_keeps_full_uv_and_user_screen_format() {
    let mut cpu = lycoris_engine::world::global_visual::GlobalVisualState::default();
    cpu.install_virtual_gs(lycoris_engine::world::global_visual::ORDINARY_USA_VIRTUAL_GS)
        .unwrap();
    let video = crate::native_visual::NativeVideo::new(
        &cpu,
        crate::native_visual::PreparedStamp {
            tick: 0,
            identity: [3; 32],
        },
    )
    .unwrap();
    let mut presenter = Presenter {
        native_video: Some(video),
        ..Default::default()
    };
    for display in [DisplayMode::FourThree, DisplayMode::SixteenNine] {
        presenter.display = display;
        let aspect = display.display_aspect();
        assert_eq!(presenter.display_dimensions(), [640, 448]);
        assert_eq!(presenter.display_content_rect(aspect), None);
        let uv = crate::picture_placement::content_uv(
            presenter.display_dimensions(),
            presenter.display_content_rect(aspect),
        );
        assert_eq!(uv.min, egui::pos2(0.0, 0.0));
        assert_eq!(uv.max, egui::pos2(1.0, 1.0));
        let fitted = crate::picture_placement::fit(egui::vec2(1920.0, 1080.0), aspect);
        assert!((fitted.x / fitted.y - aspect).abs() < 0.0001);
        assert!(
            !presenter
                .native_video
                .as_ref()
                .unwrap()
                .config()
                .progressive
        );
    }
}

#[test]
fn after_seek_capture_rejects_its_origin_epoch_and_accepts_the_target_epoch() {
    assert!(
        capture_epoch_admitted(None, 7),
        "ordinary captures keep their epoch behavior"
    );
    assert!(!capture_epoch_admitted(Some(7), 6));
    assert!(!capture_epoch_admitted(Some(7), 7));
    assert!(capture_epoch_admitted(Some(7), 8));
}

#[test]
fn the_overlay_is_composited_by_default_and_starts_with_nothing_attached() {
    let presenter = Presenter::default();
    assert!(
        presenter.overlay_enabled,
        "the console draws its primitive group over every finished frame, so the \
         viewer does too unless a measurement asks it not to"
    );
    assert!(!presenter.overlay_ready(), "no source is attached yet");
    assert_eq!(presenter.overlay_counters(), (0, 0, 0, 0));
    assert_eq!(presenter.last_overlay(), None);
    let spans = presenter.overlay_spans();
    assert!(spans.open_windows.is_empty() && spans.published_pages.is_empty());
}

#[test]
fn open_window_ticks_merge_into_contiguous_spans_and_stay_bounded() {
    let mut spans = Vec::new();
    for tick in [4, 5, 6, 9, 10, 10, 20] {
        push_span(&mut spans, tick);
    }
    assert_eq!(spans, vec![(4, 6), (9, 10), (20, 20)]);
    // A run that opens more windows than the cap keeps the first spans and
    // the counters still state how many pictures there were.
    let mut spans = Vec::new();
    for tick in 0..(MAX_SPANS as u64 * 4) {
        push_span(&mut spans, tick * 2);
    }
    assert_eq!(spans.len(), MAX_SPANS);
}

#[test]
fn a_new_runtime_clears_the_overlay_report_but_keeps_the_policy() {
    let mut presenter = Presenter {
        overlay_pictures: 7,
        overlay_items: 41,
        overlay_open_windows: 3,
        overlay_pages_drawn: 2,
        last_overlay: Some("tick 9".to_owned()),
        noted_codes: vec!["overlay.assets-absent".to_owned()],
        ..Presenter::default()
    };
    push_span(&mut presenter.overlay_window_spans, 9);
    presenter.reset_measurements();
    assert_eq!(presenter.overlay_counters(), (0, 0, 0, 0));
    assert_eq!(presenter.last_overlay(), None);
    assert!(presenter.overlay_spans().open_windows.is_empty());
    assert!(presenter.noted_codes.is_empty());
    assert!(
        presenter.overlay_enabled,
        "the policy is an inspection setting and survives a new runtime"
    );
}

#[test]
fn a_code_keyed_note_states_itself_once_however_many_ticks_raise_it() {
    let mut presenter = Presenter::default();
    for tick in 0..64 {
        presenter.note_once(
            "overlay.talk-cursor-page-unresolved",
            format!("[overlay.talk-cursor-page-unresolved] cursor clock {tick}"),
        );
    }
    assert_eq!(
        presenter.notes().len(),
        1,
        "a per-tick producer names itself once, not once per Run: {:?}",
        presenter.notes()
    );
    assert!(presenter.notes()[0].ends_with("cursor clock 0"));
}

#[test]
fn hidden_submissions_never_count_as_painted_and_held_images_keep_their_tick() {
    let mut presenter = Presenter {
        texture: Some(egui::TextureId::User(7)),
        uploaded_tick: Some(10),
        pending_picture: Some(PendingPicture {
            tick: 10,
            preparation_ms: 1.0,
            submission_ms: Some(2.0),
        }),
        ..Default::default()
    };
    assert!(presenter.picture_pending_paint());
    assert_eq!(presenter.mark_painted(false), None);
    assert!(
        presenter.picture_pending_paint(),
        "an unavailable/hidden surface retains the exact uploaded packet for retry"
    );
    assert_eq!(presenter.counters.last_tick(), None);
    assert!(presenter.joined_window().0.is_empty());
    // Another offscreen picture supersedes the hidden one. Only the
    // picture whose texture was actually painted can enter the gate rows.
    presenter.uploaded_tick = Some(11);
    presenter.pending_picture = Some(PendingPicture {
        tick: 11,
        preparation_ms: 1.1,
        submission_ms: Some(2.1),
    });
    assert_eq!(presenter.mark_painted(true), Some(11));
    assert!(!presenter.picture_pending_paint());
    assert_eq!(presenter.counters.swaps, 1);
    assert_eq!(presenter.joined_window().0, &[11]);
    assert_eq!(presenter.joined_window().2, &[Some(1.1)]);
    assert_eq!(presenter.joined_submission_ms(), &[Some(2.1)]);
    assert_eq!(presenter.mark_painted(true), Some(11));
    assert_eq!(presenter.counters.swaps, 1);
    assert_eq!(presenter.counters.redraws, 2);
    presenter.uploaded_tick = Some(12);
    presenter.pending_picture = Some(PendingPicture {
        tick: 12,
        preparation_ms: 1.2,
        submission_ms: Some(2.2),
    });
    presenter.retire(None);
    assert!(!presenter.picture_pending_paint());
    assert_eq!(presenter.mark_painted(true), None);
    assert_eq!(
        presenter.counters.last_tick(),
        Some(11),
        "retirement never acknowledges the unseen final tick"
    );
    assert!(presenter.pending_picture.is_none());
}

#[test]
fn a_renderer_reset_does_not_retain_an_invisible_pending_picture() {
    let mut presenter = Presenter {
        texture: Some(egui::TextureId::User(7)),
        uploaded_tick: Some(10),
        pending_picture: Some(PendingPicture {
            tick: 10,
            preparation_ms: 1.0,
            submission_ms: Some(2.0),
        }),
        runtime_reset_pending: true,
        ..Default::default()
    };
    assert!(
        !presenter.picture_pending_paint(),
        "sync must enter the reset path rather than retry an unavailable texture forever"
    );
    assert_eq!(presenter.texture(), None);
    assert_eq!(presenter.mark_painted(true), None);
    assert_eq!(presenter.counters.swaps, 0);
}

#[test]
fn valid_empty_picture_is_distinct_from_pending_assets() {
    let mut packet = FramePacket::default();
    assert!(!empty_picture_is_pending(&packet));
    packet.buffering = 1; // Also covers a requested map with no actor.
    assert!(empty_picture_is_pending(&packet));
    packet.buffering = 0;
    let mut pending = actor(1);
    pending.package = None;
    pending.visible = true;
    packet.placements.push(pending);
    assert!(empty_picture_is_pending(&packet));
    packet.placements[0].visible = false;
    assert!(!empty_picture_is_pending(&packet));
}

/// The counters must separate the four tick-tagged figures from redraws.
/// This is `validation-tools-audit.md` finding 2 expressed as a test: a
/// redraw-only swap must not become a duplicate.
#[test]
fn redraws_are_never_counted_as_duplicate_presentations() {
    let mut presenter = Presenter::default();
    presenter.counters.swapped(1);
    presenter.redraw();
    presenter.redraw();
    presenter.counters.swapped(2);
    assert_eq!(
        (
            presenter.counters.swaps,
            presenter.counters.duplicates,
            presenter.counters.skipped,
            presenter.counters.regressions,
            presenter.counters.redraws,
        ),
        (2, 0, 0, 0, 2)
    );
}

#[test]
fn a_repeated_tick_is_a_duplicate_and_a_gap_is_a_skip() {
    let mut presenter = Presenter::default();
    for tick in [1, 1, 5, 4] {
        presenter.counters.swapped(tick);
    }
    assert_eq!(presenter.counters.swaps, 4);
    assert_eq!(presenter.counters.duplicates, 1);
    assert_eq!(presenter.counters.skipped, 3);
    assert_eq!(presenter.counters.regressions, 1);
    assert_eq!(presenter.counters.redraws, 0);
}

/// A published position/target/fov triple is **not** a script camera: only
/// a `CameraFrame` carries the viewport, angle and near the projection
/// needs, so a packet without one is drawn from the free camera and says so.
#[test]
fn a_camera_without_a_frame_is_not_a_script_camera() {
    let mut presenter = Presenter {
        camera_mode: CameraMode::Script,
        ..Presenter::default()
    };
    let packet = FramePacket {
        camera: crate::playback::CameraPlan {
            position: [1.0, 2.0, 3.0],
            fov: 0.7,
            script_camera: false,
            ..FramePacket::default().camera
        },
        ..FramePacket::default()
    };
    presenter.observe(&packet);
    let camera = presenter.last_camera().unwrap_or_default();
    assert!(camera.contains("free camera"), "{camera}");
    assert!(camera.contains("no CameraFrame"), "{camera}");
    assert!(
        presenter.last_message().is_none(),
        "an unfilled packet publishes no message state"
    );
}

/// One resolved actor placement, with only the fields the composition
/// reads.
fn actor(model_index: u32) -> crate::playback::ScenePlacement {
    crate::playback::ScenePlacement {
        model_camera_binding: None,
        object_registration: 0,
        actor: lycoris_engine::actors::ActorId {
            index: model_index as u16,
            generation: 1,
        },
        character: 1000 + model_index,
        variant: 0,
        disk: Some(lycoris_core::DiskIndex(1200 + model_index)),
        selector: Some(1),
        address: Some(format!("{}#0.1/1~0", 1200 + model_index)),
        package: Some(std::sync::Arc::new(vec![0u8; 16])),
        prepared_materials: None,
        tree_segment: 0,
        tree_offset: 0,
        root: lycoris_assets::transform::NodeMatrices {
            base: [[0.0; 4]; 4],
            world: [[0.0; 4]; 4],
        },
        pose: None,
        pose_word: 0,
        page: None,
        pose_tracks: 0,
        pose_bound: 0,
        pose_unbound: 0,
        yaw_only: true,
        model_index,
        position: [0.0; 3],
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
        shadow_colour_rate: [1.0; 4],
        bustup: None,
    }
}

/// The paint order of a picture with a map: the map is one package at
/// `model_index` 0, `receiver` from its own terrain and no live placement,
/// and every actor follows at its own offset slot ordinal. This is the
/// order `PaintList::shadow_resolve_index` needs — receivers, resolve,
/// casters — and the tie-break `render-evidence-decisions.md` §4 row 1
/// states.
#[test]
fn the_map_composes_under_the_actors_in_one_paint_order() -> Result<(), String> {
    let scene = std::sync::Arc::new(crate::picture_worker::map_scene_fixture(
        303, 0x1234, 4096, true,
    ));
    let mut packet = FramePacket {
        map: Some(crate::playback::MapPlacement {
            renderer_constructor_flags_59d: Some(0x09),
            object_registration: 0,
            object_alphas: Vec::new(),
            object_rates: Vec::new(),
            lights: None,
            animation_frame: None,
            pose: None,
            pose_digest: 0,
            pose_parts: lycoris_render::map_pose::PoseDigestParts::default(),
            map: 303,
            disk: 509,
            revision: 0x1234,
            address: "509/3~0".to_owned(),
            receiver: true,
            items: 365,
            hidden_by_script: 3,
            hidden_nodes: vec![(0, 7)],
            display_visible: true,

            colour_rate: [0.5, 0.5, 0.5, 1.0],
            environment_colour: None,
            fog: None,
            transition: None,
            scene,
        }),
        placements: vec![actor(1), actor(4)],
        map_facing_hidden: std::sync::OnceLock::from(vec![(0, 7), (0, 19)]),
        ..FramePacket::default()
    };
    let resolved: Vec<&crate::playback::ScenePlacement> = packet.placements.iter().collect();
    let (packages, live) = compose_scene(&packet, &resolved);
    assert_eq!(packages.len(), 3, "one map and two actors");
    assert_eq!(live.len(), packages.len(), "the two lists stay parallel");
    assert_eq!(packages[0].model_index, crate::map_view::MAP_MODEL_INDEX);
    assert_eq!(
        packages[0].hidden_nodes,
        &[(0, 7)],
        "camera hides stay out of the geometry key"
    );
    assert_eq!(packages[0].renderer_constructor_flags_59d, Some(0x09));
    assert!(
        packages[1..]
            .iter()
            .all(|package| package.renderer_constructor_flags_59d.is_none())
    );
    assert!(packages[0].receiver, "the map's terrain bound to its scene");
    assert!(!packages[0].focus, "the orbit is fitted to the actors");
    assert!(
        live[0].is_none(),
        "the map is not a live actor: it composes from its authored channels"
    );
    let ordinals: Vec<u32> = packages[1..]
        .iter()
        .map(|package| package.model_index)
        .collect();
    assert_eq!(ordinals, vec![1, 4], "actors keep their slot order");
    assert!(
        ordinals
            .iter()
            .all(|index| *index > crate::map_view::MAP_MODEL_INDEX),
        "every actor paints after the map"
    );
    assert!(
        packages[1..].iter().all(|package| !package.receiver),
        "a character is a caster, never a receiver"
    );

    assert_eq!(packages[0].colour_rate, [0.5, 0.5, 0.5, 1.0]);
    assert!(
        packages[1..]
            .iter()
            .all(|package| package.colour_rate == [1.0; 4]),
        "the map's colour rate must not reach an actor"
    );
    assert!(live[1..].iter().all(Option::is_some));
    let scene = std::sync::Arc::get_mut(&mut packet.map.as_mut().unwrap().scene).unwrap();
    std::sync::Arc::get_mut(&mut scene.prepared)
        .unwrap()
        .retain_camera_visibility = false;
    assert_eq!(
        map_geometry_hidden_nodes(&packet),
        &[(0, 7), (0, 19)],
        "special map effects keep their visibility rebuild"
    );
    // The same picture with no map is exactly the actor-only scene the
    // previous wave built: nothing is inserted where a map is absent.
    let mapless = FramePacket {
        placements: vec![actor(1), actor(4)],
        ..FramePacket::default()
    };
    let resolved: Vec<&crate::playback::ScenePlacement> = mapless.placements.iter().collect();
    let (packages, live) = compose_scene(&mapless, &resolved);
    assert_eq!(packages.len(), 2);
    assert_eq!(packages[0].model_index, 1);
    assert!(live[0].is_some());
    Ok(())
}

#[test]
fn the_upload_stage_budget_is_the_plan_table() {
    let mut presenter = Presenter::default();
    presenter.timings.record(Stage::UploadSubmit, 1.0);
    assert_eq!(
        presenter.timings.within_budget(Stage::UploadSubmit),
        Some(true)
    );
    presenter.timings.record(Stage::UploadSubmit, 40.0);
    assert_eq!(
        presenter.timings.within_budget(Stage::UploadSubmit),
        Some(false)
    );
}

/// The policy default is the gate-relevant one: a picture must be a pure
/// function of its tick, which `PerLayout` is not.
#[test]
fn the_default_upload_policy_is_per_tick() {
    assert_eq!(PoseUploadPolicy::default(), PoseUploadPolicy::PerTick);
    assert_eq!(Presenter::default().pose_upload, PoseUploadPolicy::PerTick);
    assert_eq!(PoseUploadPolicy::PerLayout.label(), "per-layout");
    assert_eq!(PoseUploadPolicy::PerTick.label(), "per-tick");
}

/// The run totals are the sum of the per-picture rewrites, and the report
/// line quotes both them and the last picture's own figures — counts of
/// what reached the GPU, never an estimate.
#[test]
fn the_rewrite_totals_are_the_sum_of_the_pictures() {
    let mut presenter = Presenter::default();
    assert!(
        presenter.rewrite_summary().contains("no rewrite ran"),
        "a run with no rewrite says so rather than reporting zeros as a result"
    );
    presenter.record_rewrite(crate::scene_pass::ContentRewrite {
        placements: 9,
        unchanged: 9,
        vertex_bytes: 0,
        unpack_bytes: 802_216,
        ..Default::default()
    });
    presenter.record_rewrite(crate::scene_pass::ContentRewrite {
        placements: 9,
        unchanged: 7,
        rewritten: 2,
        replanned: 1,
        vertex_bytes: 150_528,
        items: 247,
        unpack_hits: 7,
        unpack_misses: 1,
        unpack_bytes: 802_216,
        ..Default::default()
    });
    assert_eq!(presenter.rewrite.pictures, 2);
    assert_eq!(presenter.rewrite.placements, 18);
    assert_eq!(presenter.rewrite.unchanged, 16);
    assert_eq!(presenter.rewrite.rewritten, 2);
    assert_eq!(presenter.rewrite.vertex_bytes, 150_528);
    assert_eq!(presenter.rewrite.unpack_hits, 7);
    assert_eq!(presenter.rewrite.unpack_misses, 1);
    assert_eq!(
        presenter.rewrite.unpack_bytes, 802_216,
        "the retained bytes are a level, not a total, so the last value stands"
    );
    let summary = presenter.rewrite_summary();
    assert!(
        summary.contains("2 picture(s) rewrote content"),
        "{summary}"
    );
    assert!(
        summary.contains("16 unchanged (wrote nothing)"),
        "{summary}"
    );
    assert!(summary.contains("1.00 placement(s) rewritten"), "{summary}");
    assert!(summary.contains("75264.00 vertex byte(s)"), "{summary}");
    assert!(
        summary.contains("Retained unpack: 7 attachment(s)")
            && summary.contains("1 unpacked, 802216 byte(s) retained"),
        "the retained unpack is reported beside what it saved: {summary}"
    );
    assert!(
        summary.contains("Last picture: 9 placement(s)"),
        "{summary}"
    );
}

/// The scene pass compares page **addresses**, so every page whose content
/// is uploaded must still be allocated: a freed page's address could
/// otherwise be handed to a different page and read as "unchanged". The
/// presenter holds one `Arc` per uploaded placement for exactly as long as
/// the content built from it is on the GPU, and lets go at `retire`.
#[test]
fn the_uploaded_pages_are_pinned_until_the_scene_is_retired() {
    use lycoris_engine::{animation_driver::TrackPose, session::PosePage};
    let page = PosePage::shared(vec![lycoris_engine::session::PublishedTrack {
        name: *b"root\0\0\0\0\0\0\0\0\0\0\0\0",
        pose: TrackPose::default(),
    }]);
    let mut posed = actor(1);
    posed.page = Some(std::sync::Arc::clone(&page));
    let unposed = actor(2);
    let placements = [&posed, &unposed];
    let mut presenter = Presenter::default();
    presenter.pin_pages(&placements);
    assert_eq!(
        presenter.uploaded_pages.len(),
        1,
        "only the placement that was posed from a published page pins one"
    );
    assert_eq!(
        std::sync::Arc::strong_count(&page),
        3,
        "the placement, this test and the presenter each hold one"
    );
    presenter.retire(None);
    assert!(presenter.uploaded_pages.is_empty());
    assert_eq!(std::sync::Arc::strong_count(&page), 2);
}

#[test]
fn uploaded_package_identity_stays_pinned_until_retirement() {
    let bytes = std::sync::Arc::new(vec![1, 2, 3]);
    let mut placement = actor(1);
    placement.package = Some(std::sync::Arc::clone(&bytes));
    let mut presenter = Presenter::default();
    presenter.pin_pages(&[&placement]);
    assert_eq!(std::sync::Arc::strong_count(&bytes), 3);
    presenter.retire(None);
    assert_eq!(std::sync::Arc::strong_count(&bytes), 2);
    assert!(presenter.uploaded_packages.is_empty());
}

#[test]
fn a_new_runtime_hides_and_retires_the_old_picture_and_starts_fresh_reports() {
    let package = std::sync::Arc::new(vec![1, 2, 3]);
    let mut presenter = Presenter {
        epoch: 11,
        texture: Some(egui::TextureId::User(17)),
        layout: Some(8),
        content: Some(9),
        map: Some("old map".to_owned()),
        last_camera: Some("old camera".to_owned()),
        last_message: Some("old message".to_owned()),
        refused_layout: Some(8),
        uploads: 3,
        map_pictures: 4,
        pictures: 5,
        rewrite: RewriteTotals {
            pictures: 2,
            ..Default::default()
        },
        ticks: vec![180],
        gui_seconds: vec![3.0],
        picture_ms: vec![Some(2.0)],
        submission_ms: vec![Some(4.0)],
        notes: vec!["old diagnostic".to_owned()],
        uploaded_packages: vec![std::sync::Arc::clone(&package)],
        pose_upload: PoseUploadPolicy::PerLayout,
        camera_mode: CameraMode::Script,
        map_shadows_enabled: false,
        ..Default::default()
    };
    presenter.counters.swapped(180);
    presenter.timings.record(Stage::UploadSubmit, 42.0);
    presenter.reset_measurements();
    assert!(
        presenter.texture().is_none(),
        "old native texture must not enter the new UI mesh"
    );
    assert!(presenter.counters.last_tick().is_none());
    assert!(presenter.joined_window().0.is_empty());
    assert_eq!(presenter.timings.within_budget(Stage::UploadSubmit), None);
    assert_eq!(
        std::sync::Arc::strong_count(&package),
        2,
        "ownership remains until the safe retirement point"
    );

    let slot = PacketSlot::new(std::sync::Arc::new(crate::playback::FrameBufferSets::new(
        3,
    )));
    assert!(
        slot.publish(
            FramePacket {
                epoch: 11,
                tick: lycoris_core::Tick(180),
                ..Default::default()
            },
            Instant::now(),
        )
        .is_none()
    );
    assert_eq!(presenter.present_headless(&slot, 12), None);
    assert_eq!(presenter.stale_packets(), 1);
    assert_eq!(std::sync::Arc::strong_count(&package), 1);
    assert!(presenter.layout.is_none());
    assert!(presenter.content.is_none());
    assert!(presenter.last_map().is_none());
    assert!(presenter.last_camera().is_none());
    assert!(presenter.last_message().is_none());
    assert!(presenter.refused_layout.is_none());
    assert!(presenter.notes().is_empty());
    assert_eq!(presenter.uploads(), 0);
    assert_eq!(presenter.rewrite.pictures, 0);
    assert_eq!(presenter.pose_upload, PoseUploadPolicy::PerLayout);
    assert_eq!(presenter.camera_mode, CameraMode::Script);
    assert!(!presenter.map_shadows_enabled);

    assert!(
        slot.publish(
            FramePacket {
                epoch: 12,
                tick: lycoris_core::Tick(1),
                ..Default::default()
            },
            Instant::now(),
        )
        .is_none()
    );
    assert_eq!(presenter.present_headless(&slot, 12), Some(1));
    assert_eq!(presenter.counters.last_tick(), Some(1));
    assert_eq!(presenter.counters.regressions, 0);
    assert_eq!(presenter.joined_window().0, &[1]);
    assert!(presenter.timings.presentation_interval.samples().is_empty());
}

#[test]
fn a_new_layout_keeps_the_full_presentation_gap() -> Result<(), String> {
    let previous = Instant::now()
        .checked_sub(std::time::Duration::from_millis(150))
        .ok_or("test clock cannot represent the previous swap")?;
    let mut presenter = Presenter {
        epoch: 1,
        last_swap: Some(previous),
        layout: Some(1),
        ..Default::default()
    };
    presenter.retire(None);
    assert_eq!(presenter.last_swap, Some(previous));
    let slot = PacketSlot::new(std::sync::Arc::new(crate::playback::FrameBufferSets::new(
        3,
    )));
    assert!(
        slot.publish(
            FramePacket {
                epoch: 1,
                layout: 2,
                tick: lycoris_core::Tick(2),
                ..Default::default()
            },
            Instant::now(),
        )
        .is_none()
    );
    assert_eq!(presenter.present_headless(&slot, 1), Some(2));
    let interval = presenter
        .timings
        .presentation_interval
        .samples()
        .last()
        .copied()
        .ok_or("layout interval was omitted")?;
    assert!(
        interval >= 150.0,
        "the full layout gap must remain: {interval}"
    );
    assert!(
        slot.publish(
            FramePacket {
                epoch: 2,
                ..Default::default()
            },
            Instant::now(),
        )
        .is_none()
    );
    let count = presenter.timings.presentation_interval.samples().len();
    assert!(presenter.present_headless(&slot, 2).is_some());
    assert_eq!(
        presenter.timings.presentation_interval.samples().len(),
        count,
        "a new epoch has no previous swap"
    );
    assert_eq!(
        presenter.joined_window().0,
        &[2, 0],
        "a seek preserves the same runtime's earlier evidence"
    );
    Ok(())
}

#[test]
fn source_qualified_host_aa_keeps_the_host_target_and_explicit_reference_keeps_console_target()
-> Result<(), String> {
    use lycoris_engine::world::global_visual::{GlobalVisualState, ORDINARY_USA_VIRTUAL_GS};
    let mut owner = GlobalVisualState::default();
    owner
        .install_host_aa(ORDINARY_USA_VIRTUAL_GS)
        .map_err(|error| error.to_string())?;
    assert!(owner.source_qualified_host_aa());
    assert!(!owner.source_qualified_video());
    assert_eq!(
        picture_target(&owner),
        CaptureTarget {
            width: 1280,
            height: 720,
            sample_count: 4
        }
    );
    let presenter = Presenter::default();
    assert!(!presenter.native_video_active());
    assert!(!presenter.host_aa_active());
    assert_eq!(presenter.display_dimensions(), [1280, 720]);
    owner
        .install_virtual_gs(ORDINARY_USA_VIRTUAL_GS)
        .map_err(|error| error.to_string())?;
    assert_eq!(
        picture_target(&owner),
        CaptureTarget {
            width: 576,
            height: 416,
            sample_count: 1
        }
    );
    Ok(())
}

#[test]
fn host_aa_uses_the_old_compiled_swap_packet_including_enabled_zero() -> Result<(), String> {
    use lycoris_engine::{commands::DecodedCommand, world::global_visual::ORDINARY_USA_VIRTUAL_GS};
    use lycoris_formats::evd::Instruction;
    let sets = crate::playback::FrameBufferSets::new(1);
    let mut packet = sets.acquire().ok_or("host AA test has no frame set")?;
    packet
        .global_visual
        .install_host_aa(ORDINARY_USA_VIRTUAL_GS)
        .map_err(|error| error.to_string())?;
    assert!(!host_aa_plan(&packet)?.enabled); // Constructor picture, before Run.
    packet.tick = lycoris_core::Tick(1);
    let mut flags = 0;
    packet
        .global_visual
        .begin_main_loop(&mut flags)
        .map_err(|error| error.to_string())?;
    let apply = |packet: &mut FramePacket, flags: &mut u8, blend: f32| -> Result<(), String> {
        let words = [blend.to_bits().to_le_bytes(), 0u32.to_le_bytes()].concat();
        let command = DecodedCommand::from_instruction(&Instruction {
            offset: 0xf5c,
            header: 0x0001_0268,
            operands: &words,
        })
        .map_err(|error| error.to_string())?;
        packet
            .global_visual
            .command(&command, flags)
            .map_err(|error| error.to_string())?;
        Ok(())
    };
    apply(&mut packet, &mut flags, 0.5)?;
    // A setter executed later in this Run cannot replace its selected packet.
    assert!(!host_aa_plan(&packet)?.enabled);
    packet.tick = lycoris_core::Tick(2);
    packet
        .global_visual
        .begin_main_loop(&mut flags)
        .map_err(|error| error.to_string())?;
    assert!(!host_aa_plan(&packet)?.enabled);
    apply(&mut packet, &mut flags, 1.0 / 256.0)?;
    packet.tick = lycoris_core::Tick(3);
    packet
        .global_visual
        .begin_main_loop(&mut flags)
        .map_err(|error| error.to_string())?;
    assert_eq!(host_aa_plan(&packet)?.coefficient, 64);
    assert!(host_aa_plan(&packet)?.enabled);
    packet.tick = lycoris_core::Tick(4);
    packet
        .global_visual
        .begin_main_loop(&mut flags)
        .map_err(|error| error.to_string())?;
    assert_eq!(host_aa_plan(&packet)?.coefficient, 0);
    assert!(host_aa_plan(&packet)?.enabled);
    assert_eq!(
        (
            packet.global_visual.event_serial,
            packet.global_visual.copy_serial
        ),
        (0, 0)
    );
    Ok(())
}

#[test]
fn host_aa_prepared_stamp_rejects_regressions_changed_duplicates_and_missing_identity()
-> Result<(), String> {
    let first = crate::native_visual::PreparedStamp {
        tick: 41,
        identity: [7; 32],
    };
    let next = crate::native_visual::PreparedStamp {
        tick: 42,
        identity: [8; 32],
    };
    assert!(host_aa_advance(None, first)?);
    let accepted = Some(first);
    assert!(!host_aa_advance(accepted, first)?);
    assert!(host_aa_advance(accepted, next)?);
    assert!(!host_aa_advance(Some(next), next)?);
    assert!(host_aa_advance(Some(next), first).is_err());
    assert!(
        host_aa_advance(
            Some(first),
            crate::native_visual::PreparedStamp {
                identity: [9; 32],
                ..first
            }
        )
        .is_err()
    );
    assert!(
        host_aa_advance(
            None,
            crate::native_visual::PreparedStamp {
                identity: [0; 32],
                ..first
            }
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn host_aa_portable_cut_is_separate_validated_and_survives_cold_epoch_attachment()
-> Result<(), String> {
    let prepared = crate::native_visual::PreparedStamp {
        tick: 72,
        identity: [9; 32],
    };
    let pixels = crate::host_aa_pass::HostAaMediaState::new([1280, 720], vec![35; 1280 * 720 * 4])?;
    // A movie may advance the CPU cut without accepting another scene picture.
    let portable = HostAaDrawMediaState {
        cut_tick: 91,
        prepared,
        pixels,
    };
    portable.validate(91)?;
    let encoded = serde_json::to_value(&portable).map_err(|error| error.to_string())?;
    let restored: HostAaDrawMediaState =
        serde_json::from_value(encoded.clone()).map_err(|error| error.to_string())?;
    assert_eq!(portable, restored);
    let mut presenter = Presenter::default();
    presenter.stage_host_aa_media(Some(restored.clone()), 91)?;
    presenter.enter_epoch(8, None);
    assert_eq!(presenter.staged_host_aa.as_ref(), Some(&restored));
    assert!(
        presenter
            .stage_host_aa_media(Some(restored.clone()), 92)
            .is_err()
    );
    assert_eq!(presenter.staged_host_aa.as_ref(), Some(&restored));

    let mut malformed = encoded;
    malformed["pixels"]["pixels"][0] = serde_json::json!(44);
    let malformed: HostAaDrawMediaState =
        serde_json::from_value(malformed).map_err(|error| error.to_string())?;
    assert!(presenter.stage_host_aa_media(Some(malformed), 91).is_err());
    let wrong_extent = HostAaDrawMediaState {
        pixels: crate::host_aa_pass::HostAaMediaState::new([67, 7], vec![1; 67 * 7 * 4])?,
        ..restored.clone()
    };
    assert!(
        presenter
            .stage_host_aa_media(Some(wrong_extent), 91)
            .is_err()
    );
    assert_eq!(presenter.staged_host_aa.as_ref(), Some(&restored));
    let future = HostAaDrawMediaState {
        prepared: crate::native_visual::PreparedStamp {
            tick: 92,
            ..prepared
        },
        ..restored.clone()
    };
    assert!(future.validate(91).is_err());
    let no_identity = HostAaDrawMediaState {
        prepared: crate::native_visual::PreparedStamp {
            identity: [0; 32],
            ..prepared
        },
        ..restored
    };
    assert!(no_identity.validate(91).is_err());
    Ok(())
}

#[test]
fn host_aa_stamp_survives_sampler_rebuild_but_restarts_at_native_reset() -> Result<(), String> {
    let prepared = crate::native_visual::PreparedStamp {
        tick: 72,
        identity: [9; 32],
    };
    let mut presenter = Presenter {
        epoch: 6,
        host_aa_draw: Some(prepared),
        ..Default::default()
    };
    presenter.set_texture_filter(crate::materials::TextureFilter::Nearest);
    presenter.enter_epoch(6, None);
    assert_eq!(presenter.host_aa_draw, Some(prepared));
    presenter.retire_for_native_reset(None)?;
    presenter.enter_epoch(7, None);
    assert!(presenter.host_aa_draw.is_none());
    assert!(host_aa_advance(
        presenter.host_aa_draw,
        crate::native_visual::PreparedStamp {
            tick: 1,
            identity: [3; 32]
        }
    )?);
    presenter.host_aa_draw = Some(prepared);
    presenter.enter_epoch(8, None);
    assert!(presenter.host_aa_draw.is_none());
    Ok(())
}

#[test]
fn empty_pictures_keep_scene_passes_and_only_plain_clears_retain_the_field() -> std::io::Result<()>
{
    use lycoris_engine::{
        combat::myopia::MyopiaFrame, world::global_visual::persistence::PersistenceState,
    };
    let mut packet = FramePacket::default();
    assert!(
        !clear_only_picture(&packet, true, false),
        "unprepared picture"
    );
    let mut prepared = crate::scene_pass::PreparedSceneContent::default();
    prepared.prepare(&[], &[], None)?;
    packet.prepared_scene = std::sync::Arc::new(prepared);
    assert!(
        clear_only_picture(&packet, true, false),
        "plain empty picture"
    );
    assert!(!clear_only_picture(&packet, false, false), "visible actor");
    assert!(
        !clear_only_picture(&packet, true, true),
        "active focus filter"
    );
    for cpp in [
        PersistenceState::default(),
        PersistenceState {
            enabled: false,
            ..PersistenceState::ordinary_main_loop()
        },
    ] {
        packet.global_visual.persistence = Some(cpp);
        assert!(packet.global_visual.source_qualified_persistence());
        assert!(
            clear_only_picture(&packet, true, false),
            "disabled CPP retains its history without a scene draw"
        );
    }
    packet.global_visual.persistence = Some(PersistenceState::ordinary_main_loop());
    assert!(
        !clear_only_picture(&packet, true, false),
        "enabled CPP owns alpha/history work even with no geometry"
    );
    packet.global_visual.persistence.as_mut().unwrap().enabled = false;
    assert!(
        clear_only_picture(&packet, true, false),
        "disabling CPP restores the resident-field optimization"
    );
    for intensity in [0.0, 0.5, 1.0] {
        packet.myopia = Some(MyopiaFrame::single(intensity));
        assert!(
            !clear_only_picture(&packet, true, false),
            "a registered Myopia draw keeps its framebuffer capture"
        );
    }
    packet.myopia = None;
    assert!(clear_only_picture(&packet, true, false), "filters retired");
    Ok(())
}
