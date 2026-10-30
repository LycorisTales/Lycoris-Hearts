use super::*;

fn who(character: u16) -> SpeakerEntry {
    SpeakerEntry {
        character,
        variant: 0,
    }
}

#[test]
fn three_speakers_rank_along_the_camera_axis() {
    let table = camera_side_table(
        [-2.42625, -378.09402, -1374.2705],
        [0.040_800_5, 0.209_913_5, 0.976_866_9],
        &[
            Some([64.0, -0.5, 102.0]),
            Some([140.0, -0.5, 341.0]),
            Some([212.0, -0.5, 102.0]),
        ],
    );
    assert_eq!(
        table.first().copied(),
        Some(-100),
        "0x0030FF50: the maximum takes -100 — Jack, the console's own byte"
    );
    assert_eq!(
        table.last().copied(),
        Some(100),
        ": the minimum takes +100 — character 68, the console's own byte"
    );
    assert_eq!(
        slot_from_camera_side(table[0]),
        0,
        "Bustup3's live slot 0, camera nudge +210"
    );
    assert_eq!(
        slot_from_camera_side(table[2]),
        1,
        "Bustup2/Bustup4's live slot 1, camera nudge -201"
    );
}

#[test]
fn the_name_plate_sits_opposite_the_portrait() {
    let mut runtime = BustupRuntime::new();
    assert!(
        !runtime.publish().name_plate_mirrored(who(1)),
        "0x00317534: no bust-up leaves param+0x07 at 0, the left plate"
    );
    runtime.create(0, who(1), 0, 0, None);
    assert!(
        runtime.publish().name_plate_mirrored(who(1)),
        "slot 0 puts the portrait left, so the plate is mirrored to the right"
    );
    runtime.create(0, who(1), 1, 0, None);
    assert!(
        !runtime.publish().name_plate_mirrored(who(1)),
        "slot 1 puts the portrait right, so the plate is the left one"
    );
}

#[test]
fn a_create_that_finds_its_bustup_asks_for_no_clone() {
    let mut runtime = BustupRuntime::new();
    let clone = CloneAttachment {
        actor: crate::actors::ActorId {
            index: 3,
            generation: 1,
        },
        offsets: Some(BustupOffsets {
            records: [[0; 6]; BUSTUP_POSES],
        }),
    };
    assert!(runtime.create(0, who(1), 0, 0, Some(clone)));
    assert!(
        runtime.refusals().is_empty(),
        "a clone and a table were given"
    );
    // The second Create finds the bust-up: no clone is offered and none is
    // needed, so neither refusal is raised and the clone is not replaced.
    assert!(runtime.create(1, who(1), 1, 0, None));
    assert!(
        runtime.refusals().is_empty(),
        "the hit path never calls Init, so it never asks for a clone"
    );
    let moved = runtime
        .search(who(1))
        .unwrap_or_else(|| panic!("the bust-up moved slot, it did not vanish"));
    assert_eq!(moved.0, 1, "0x003134D4: it is stored in the requested slot");
    assert_eq!(
        moved.1.clone,
        Some(clone.actor),
        "ReInit keeps the clone Init made"
    );
    assert!(
        runtime.take_retired().is_empty(),
        "nothing was deleted, so no clone is handed back to the world"
    );
}

/// CTalkBustup::SetVisiblity 2EF7C0: Create's visible call (2EED7C) hands the
/// clone to SetVisibilityWithChild(0.0, "SHADOW"); a hide (2EEE28) does not.
#[test]
fn a_visible_create_hides_the_clones_shadow_objects() {
    let mut runtime = BustupRuntime::new();
    let clone = CloneAttachment {
        actor: crate::actors::ActorId {
            index: 3,
            generation: 1,
        },
        offsets: None,
    };
    assert!(runtime.create(0, who(1), 0, 0, Some(clone)));
    assert_eq!(runtime.take_shadow_hides(), vec![clone.actor]);
    runtime.disp(1, who(1), 0, 0, 0, 0.0, 0, None);
    assert!(runtime.take_shadow_hides().is_empty());
}

/// Mode 0 hides without deleting, mode 2 erases after its delay and fade.
#[test]
fn hide_and_erase_follow_their_own_clocks() {
    let mut runtime = BustupRuntime::new();
    runtime.disp(0, who(7), 0, 1, 0, 5.0, 0, None);
    runtime.disp(1, who(7), 0, 0, 0, 5.0, 0, None);
    assert_eq!(runtime.live(), 1, "hide does not delete");
    assert_eq!(runtime.slots()[0].map(|slot| slot.visible()), Some(false));

    runtime.disp(2, who(7), 0, 2, 0, 4.0, 0, None);
    // 2.0 frames of delay, then a 4.0-frame fade.
    for _ in 0..2 {
        runtime.run(1.0);
    }
    assert_eq!(runtime.slots()[0].map(|slot| slot.fading()), Some(true));
    for _ in 0..4 {
        runtime.run(1.0);
    }
    assert_eq!(runtime.live(), 0);
    assert_eq!(runtime.deleted, 1);
}

#[test]
fn the_bustup_projection_reproduces_the_retail_screen_matrix() {
    let camera = BustupCamera::configure(576, 416, true);

    assert!(
        (camera.scale_x() - 791.273_7).abs() < 0.01,
        "sx {} against the console's 791.27368",
        camera.scale_x()
    );
    // Row 1's gain, the console's own +0x300 m11.
    assert!(
        (camera.scale_y() - 1_088.524_3).abs() < 0.02,
        "sy {} against the console's 1088.52429",
        camera.scale_y()
    );

    assert!(
        (camera.near_plane() - 49.454_605).abs() < 0.001,
        "near {} against the console's 49.454605",
        camera.near_plane()
    );
    assert_eq!(camera.far_plane.to_bits(), 0x4B7F_E3D0);

    assert_eq!(camera.centre([210.0, 0.0, 0.0]), [1838.0, 2048.0]);
}
