use super::*;

#[test]
fn native_reset_retains_cpp_history_once_across_the_title_runtime() -> Result<(), String> {
    let media = crate::picture_media::PersistenceMediaState::new(Some(vec![59; 128 * 256 * 4]))?;
    let mut presenter = Presenter {
        epoch: 7,
        persistence_draw: Some(crate::picture_media::PreparedStamp {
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
    // Title initialization resets its reporting once the game start is confirmed.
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
    let prepared = crate::picture_media::PreparedStamp {
        tick: 72,
        identity: [9; 32],
    };
    let media = crate::picture_media::PersistenceMediaState::new(Some(vec![35; 128 * 256 * 4]))?;
    let mut presenter = Presenter {
        epoch: 6,
        persistence_draw: Some(prepared),
        staged_persistence_media: Some(media.clone()),
        ..Default::default()
    };
    presenter.set_texture_filter(crate::materials::TextureFilter::Nearest);
    presenter.enter_epoch(6, None);
    assert_eq!(presenter.persistence_draw, Some(prepared));
    assert_eq!(presenter.staged_persistence_media.as_ref(), Some(&media));
    presenter.enter_epoch(7, None);
    assert!(presenter.persistence_draw.is_none());
    assert!(presenter.staged_persistence_media.is_none());

    // A saved cut is staged before the restored runtime chooses its new host
    // epoch. Its portable owner must survive this cold attachment boundary.
    let portable = crate::picture_media::PersistenceDrawMediaState {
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
    Ok(())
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
fn an_unseen_picture_is_retired_apart_from_swaps_and_intervals() {
    let mut presenter = Presenter {
        texture: Some(egui::TextureId::User(7)),
        uploaded_tick: Some(20),
        pending_picture: Some(PendingPicture {
            tick: 20,
            preparation_ms: 1.0,
            submission_ms: Some(2.0),
        }),
        last_swap: Some(
            Instant::now()
                .checked_sub(std::time::Duration::from_secs(5))
                .unwrap_or_else(Instant::now),
        ),
        ..Default::default()
    };
    presenter.counters.swapped(19);
    assert_eq!(presenter.mark_unseen(), Some(20));
    assert!(
        !presenter.picture_pending_paint(),
        "the next due picture can be collected"
    );
    assert_eq!(presenter.unseen_pictures(), 1);
    assert_eq!(presenter.counters.swaps, 1);
    assert_eq!(presenter.counters.redraws, 0);
    assert_eq!(presenter.counters.last_tick(), Some(19));
    assert!(presenter.joined_window().0.is_empty());
    assert!(presenter.last_swap.is_none());
    // Nothing waits for a paint now.
    assert_eq!(presenter.mark_unseen(), None);
    assert_eq!(presenter.unseen_pictures(), 1);

    // The first painted picture after the hidden span records no interval.
    presenter.uploaded_tick = Some(21);
    presenter.pending_picture = Some(PendingPicture {
        tick: 21,
        preparation_ms: 1.1,
        submission_ms: Some(2.1),
    });
    assert_eq!(presenter.mark_painted(true), Some(21));
    assert_eq!(presenter.counters.swaps, 2);
    assert_eq!(presenter.timings.presentation_interval.count(), 0);
    assert_eq!(presenter.joined_window().0, &[21]);

    // A reset runtime's picture is not retired: its texture is gone.
    presenter.pending_picture = Some(PendingPicture {
        tick: 22,
        preparation_ms: 1.2,
        submission_ms: Some(2.2),
    });
    presenter.runtime_reset_pending = true;
    assert_eq!(presenter.mark_unseen(), None);
    assert_eq!(presenter.unseen_pictures(), 1);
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

/// The counters must separate the four tick-tagged figures from redraws: a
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
        waves: Vec::new(),
        shadow_colour_rate: [1.0; 4],
        bustup: None,
    }
}

/// The paint order of a picture with a map: the map is one package at
/// `model_index` 0, `receiver` from its own terrain and no live placement,
/// and every actor follows at its own offset slot ordinal. This is the
/// order `PaintList::shadow_resolve_index` needs: receivers, resolve,
/// casters.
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
            palette_morphs: Vec::new(),
            lights: None,
            animation_frame: None,
            pose: None,
            wave_pose: None,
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
            lod_hidden: Vec::new(),
            display_visible: true,

            colour_rate: [0.5, 0.5, 0.5, 1.0],
            environment_colour: None,
            camp_clear: false,
            fog: None,
            transition: None,
            scene,
        }),
        placements: vec![actor(1), actor(4)],
        map_facing_hidden: {
            let mut slots: [crate::playback::MapHiddenSlot; crate::playback::MAP_HIDDEN_SLOTS] =
                Default::default();
            slots[0] = std::sync::OnceLock::from((
                lycoris_render::view::CanvasExtent::NONE,
                vec![(0, 7), (0, 19)],
            ));
            slots
        },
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

/// The map's LOD hides are the engine's member bits on its first tree, with
/// a camera or without one (which keeps the last selection), and stay out of
/// the geometry key.
#[test]
fn lod_hides_come_from_the_engine_bits_with_or_without_a_camera() {
    let packet = |frame: Option<lycoris_engine::camera_runtime::CameraFrame>| {
        let scene = std::sync::Arc::new(crate::picture_worker::map_scene_fixture(
            20, 0x20, 4096, true,
        ));
        let mut packet = FramePacket {
            map: Some(crate::playback::MapPlacement {
                renderer_constructor_flags_59d: None,
                object_registration: 0,
                object_alphas: Vec::new(),
                object_rates: Vec::new(),
                palette_morphs: Vec::new(),
                lights: None,
                animation_frame: None,
                pose: None,
                wave_pose: None,
                pose_digest: 0,
                pose_parts: lycoris_render::map_pose::PoseDigestParts::default(),
                map: 20,
                disk: 226,
                revision: 0x20,
                address: "226/3~0".to_owned(),
                receiver: true,
                items: 0,
                hidden_by_script: 1,
                hidden_nodes: vec![(0, 7)],
                lod_hidden: vec![5],
                display_visible: true,
                colour_rate: [1.0; 4],
                environment_colour: None,
                camp_clear: false,
                fog: None,
                transition: None,
                scene,
            }),
            ..FramePacket::default()
        };
        packet.camera.frame = frame;
        packet
    };
    let frame = lycoris_engine::camera_runtime::CameraFrame {
        world: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ],
        eye: [0.0; 3],
        target: [0.0, 0.0, 1.0],
        roll: 0.0,
        ratio_27c: 1.0,
        viewport_290: [0.0; 4],
        viewport_2a0: [0.0; 4],
        scale_254: 1.0,
        scale_258: 1.0,
        angle_260: 1.0,
        field_274: 1.0,
        flag_3dd: 0,
        shake_3f0: 0.0,
        shake_3f4: 0.0,
        scale_x: 1.0,
        scale_y: 1.0,
        near_z: 10.0,
        centre_284: None,
        centre_288: None,
        depth_3cc: None,
        depth_3d0: None,
        context_3dc: None,
    };
    for frame in [None, Some(frame)] {
        let packet = packet(frame);
        assert_eq!(
            map_hidden_nodes(&packet),
            &[(0, 5), (0, 7)],
            "camera {}",
            frame.is_some()
        );
        assert_eq!(map_geometry_hidden_nodes(&packet), &[(0, 7)]);
    }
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
fn host_aa_prepared_stamp_rejects_regressions_changed_duplicates_and_missing_identity()
-> Result<(), String> {
    let first = crate::picture_media::PreparedStamp {
        tick: 41,
        identity: [7; 32],
    };
    let next = crate::picture_media::PreparedStamp {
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
            crate::picture_media::PreparedStamp {
                identity: [9; 32],
                ..first
            }
        )
        .is_err()
    );
    assert!(
        host_aa_advance(
            None,
            crate::picture_media::PreparedStamp {
                identity: [0; 32],
                ..first
            }
        )
        .is_err()
    );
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

/// A picture-worker line that says something was left out, or that a picture
/// could not be prepared, gets a log code. An informational line does not.
#[test]
fn worker_faults_get_a_log_code_and_plain_lines_do_not() {
    let code = diagnostic_fault_code;
    assert_eq!(
        code("picture.package-left-out: actor 3 could not be prepared"),
        Some("picture.package-left-out")
    );
    assert_eq!(
        code("picture geometry preparation failed: missing prepared package"),
        Some("picture.preparation-failed")
    );
    assert_eq!(
        code("particles.pack-refused: 4:120 (bad header); no particle is drawn"),
        Some("picture.particles-left-out")
    );
    assert_eq!(
        code("particles.draw-refused: 4:120 (bad draw); this picture draws none"),
        Some("picture.particles-left-out")
    );
    assert_eq!(
        code("picture: 5:77 produced no paint items: truncated record"),
        Some("picture.actor-degraded")
    );
    assert_eq!(code("picture: map 12 has no phase owner"), None);
    assert_eq!(code("particles.ablated: draw switched off"), None);
    assert_eq!(code("map.facing_fade: tick 3 tree 0"), None);
}

/// An overlay step that fails part-way takes back what it had emitted and
/// keeps what the earlier steps drew. It is noted once per code, and it does
/// not refuse the picture.
#[test]
fn a_failed_overlay_step_takes_its_own_quads_back_out() {
    use lycoris_render::overlay::{OverlayImage, PlaneRect, TextureKey, plane_quad};
    let quad = |sequence| {
        let rect = PlaneRect {
            x: 0,
            y: 0,
            width: 8,
            height: 8,
        };
        plane_quad(rect, [0x8080_8080; 4], None, 10, sequence)
    };
    let image = |id| OverlayImage {
        key: TextureKey { id, revision: 0 },
        dimensions: [1, 1],
        pixels: vec![[0; 4]].into(),
        sdf: None,
    };
    let mut presenter = Presenter::default();
    let mut composed = crate::live_message::PresentedOverlay::default();
    composed.items.push(quad(1));
    composed.images.push(image(1));
    let mark = overlay_mark(&composed);
    composed.items.push(quad(2));
    composed.items.push(quad(3));
    composed.images.push(image(2));
    presenter.leave_overlay_step_out(&mut composed, mark, "overlay.test", 7, "bad page");
    assert_eq!(composed.items, [quad(1)]);
    assert_eq!(composed.images, [image(1)]);
    let notes = presenter.notes().to_vec();
    assert_eq!(notes.len(), 1);
    assert!(notes[0].starts_with("overlay.test: left out at tick 7: bad page"));
    // The same step failing on a later picture is counted by the log and
    // stays one line in the notes.
    presenter.leave_overlay_step_out(&mut composed, mark, "overlay.test", 8, "bad page");
    assert_eq!(presenter.notes().len(), 1);
    assert_eq!(composed.items.len(), 1);
}

/// A missing Camp source leaves its quads out and never refuses the picture.
#[test]
fn a_missing_camp_source_is_noted_once_and_does_not_refuse_the_picture() {
    let mut presenter = Presenter::default();
    let mut packet = FramePacket::default();
    for tick in [5, 6] {
        packet.tick = lycoris_core::Tick(tick);
        let outcome = presenter.require_camp_asset(&packet, "overlay.test-camp", "no page");
        assert_eq!(outcome, Ok(()));
    }
    let notes = presenter.notes().to_vec();
    assert_eq!(notes.len(), 1);
    assert!(notes[0].starts_with("overlay.test-camp: omitted at tick 5: no page"));
}
