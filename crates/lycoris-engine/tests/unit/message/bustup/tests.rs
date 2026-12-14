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
        "the maximum takes -100 — Jack, the game's own byte"
    );
    assert_eq!(
        table.last().copied(),
        Some(100),
        ": the minimum takes +100 — character 68, the game's own byte"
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
        "no bust-up leaves the plate side at 0, the left plate"
    );
    runtime.create(0, who(1), 0, 0, Some(clone_at(2, false)));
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
        no_render: false,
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
    assert_eq!(moved.0, 1, "it is stored in the requested slot");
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

/// Making a bust-up visible hides a rendered clone's "SHADOW" child (alpha
/// 0.0). A new bust-up leaves init with erase count 2, so the default clone
/// setup keeps it unrendered; the second process reaches 0 and makes the
/// call. Moving a live bust-up to the other slot calls it twice at once (on
/// create, then on re-init); a hide does not.
#[test]
fn a_new_bustup_renders_and_hides_its_shadow_on_its_second_process() {
    let mut runtime = BustupRuntime::new();
    let clone = CloneAttachment {
        actor: crate::actors::ActorId {
            index: 3,
            generation: 1,
        },
        offsets: None,
        no_render: false,
    };
    assert!(runtime.create(0, who(1), 0, 0, Some(clone)));
    let flags = runtime.slots()[0].map(|bustup| bustup.flags);
    assert_eq!(flags.map(|flags| flags & FLAG_ERASE_MASK), Some(4));
    assert!(runtime.take_shadow_hides().is_empty());
    runtime.run(1.0);
    assert!(runtime.take_shadow_hides().is_empty(), "count 2 -> 1");
    runtime.run(1.0);
    assert_eq!(runtime.take_shadow_hides(), vec![clone.actor], "1 -> 0");
    assert!(runtime.create(1, who(1), 1, 0, None));
    assert_eq!(runtime.take_shadow_hides(), vec![clone.actor, clone.actor]);
    runtime.disp(2, who(1), 1, 0, 0, 0.0, 0, None);
    assert!(runtime.take_shadow_hides().is_empty());
}

/// Mode 0 hides without deleting, mode 2 erases after its delay and fade.
#[test]
fn hide_and_erase_follow_their_own_clocks() {
    let mut runtime = BustupRuntime::new();
    runtime.disp(0, who(7), 0, 1, 0, 5.0, 0, Some(clone_at(2, false)));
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
fn the_bustup_projection_reproduces_the_captured_screen_matrix() {
    let camera = BustupCamera::configure(576, 416, true);

    assert!(
        (camera.scale_x() - 791.273_7).abs() < 0.01,
        "sx {} against the expected 791.27368",
        camera.scale_x()
    );
    // Row 1's gain, the screen matrix's m11.
    assert!(
        (camera.scale_y() - 1_088.524_3).abs() < 0.02,
        "sy {} against the expected 1088.52429",
        camera.scale_y()
    );

    assert!(
        (camera.near_plane() - 49.454_605).abs() < 0.001,
        "near {} against the game's 49.454605",
        camera.near_plane()
    );
    assert_eq!(camera.far_plane.to_bits(), 0x4B7F_E3D0);

    assert_eq!(camera.centre([210.0, 0.0, 0.0]), [1838.0, 2048.0]);
}

fn clone_at(index: u16, no_render: bool) -> CloneAttachment {
    CloneAttachment {
        actor: crate::actors::ActorId {
            index,
            generation: 1,
        },
        offsets: None,
        no_render,
    }
}

/// A bust-up's process counts the erase bits first; while the erase delay
/// runs, and in the call whose delay runs out and starts the fade, it returns
/// before the child checks and the position update. A working fade goes on
/// to the position update. Each `run` is one Run's process.
#[test]
fn process_takes_no_set_position_while_the_erase_delay_runs() {
    let mut runtime = BustupRuntime::new();
    let clone = clone_at(3, false);
    assert!(runtime.create(0, who(1), 0, 0, Some(clone)));
    assert_eq!(
        runtime.take_set_positions(),
        vec![clone.actor],
        "init sets the clone's default parameters"
    );
    runtime.run(1.0);
    assert_eq!(
        runtime.take_set_positions(),
        vec![clone.actor],
        "count 2 -> 1 and no delay: the position is set"
    );
    runtime.erase_start(0, 2.0, DEFAULT_FADE_FRAMES);
    runtime.run(1.0);
    assert!(runtime.take_set_positions().is_empty(), "delay 2 -> 1");
    runtime.run(1.0);
    assert!(
        runtime.take_set_positions().is_empty(),
        "delay 1 -> 0: FadeStart"
    );
    assert!(runtime.slots()[0].is_some_and(|bustup| bustup.fading()));
    runtime.run(1.0);
    assert_eq!(
        runtime.take_set_positions(),
        vec![clone.actor],
        "the fade works: SetPosition again"
    );
}

/// A bust-up moved to the other slot is made visible and re-initialised,
/// whose default clone setup updates the position in the same callback, as a
/// new bust-up's init does. A create for the slot it already holds returns
/// after un-erasing.
#[test]
fn a_slot_move_takes_set_position_inside_its_own_create_call() {
    let mut runtime = BustupRuntime::new();
    let moved = clone_at(3, false);
    let new = clone_at(4, false);
    assert!(runtime.create(0, who(1), 0, 0, Some(moved)));
    runtime.run(1.0);
    runtime.run(1.0);
    runtime.take_set_positions();
    // One Run's callbacks: speaker 1 moves to slot 1, speaker 2 is new.
    assert!(runtime.create(1, who(1), 1, 0, None));
    assert!(runtime.create(1, who(2), 0, 0, Some(new)));
    assert_eq!(runtime.take_set_positions(), vec![moved.actor, new.actor]);
    assert!(runtime.create(1, who(1), 1, 0, None));
    assert!(
        runtime.take_set_positions().is_empty(),
        "same slot: no ReInit"
    );
}

/// Init copies the clone's no-render bit into the bust-up's bit 0; the
/// default clone setup then sets it (visible), so either clone leaves create
/// visible with erase count 2.
#[test]
fn init_takes_bit_0_from_the_clone_before_set_default_clone_param_sets_it() {
    for no_render in [false, true] {
        let mut runtime = BustupRuntime::new();
        assert!(runtime.create(0, who(1), 0, 0, Some(clone_at(3, no_render))));
        let bustup = runtime.slots()[0].expect("created");
        assert!(bustup.visible(), "{no_render}");
        assert_eq!(bustup.flags & FLAG_ERASE_MASK, INIT_ERASE_COUNT << 1);
    }
}

#[test]
fn failed_creation_preserves_the_previous_occupant() {
    let mut runtime = BustupRuntime::new();
    let clone = clone_at(1, false);
    assert!(runtime.create(0, who(7), 0, 0, Some(clone)));
    assert!(!runtime.create(1, who(8), 0, 0, None));
    assert_eq!(runtime.search(who(7)).unwrap().1.clone, Some(clone.actor));
    assert!(runtime.take_retired().is_empty());
}

#[test]
fn automatic_portrait_slot_preserves_projection_sign() {
    let side = super::camera_side_table([0.; 3], [1., 0., 0.], &[Some([100., 0., 0.])]);
    assert_eq!(side, [100]);
    assert_eq!(super::slot_from_camera_side(side[0]), 1);
}
