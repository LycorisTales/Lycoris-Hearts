use super::*;

fn who(character: u16) -> SpeakerEntry {
    SpeakerEntry {
        character,
        variant: 0,
    }
}

#[test]
fn one_speaker_takes_the_sign_of_its_own_side() {
    let table = camera_side_table(
        [7.653014, -361.25577, -1322.2506],
        [0.186_607_2, 0.181_146_9, 0.965_593_5],
        &[Some([375.0, -34.959_49, -190.0])],
    );
    assert_eq!(
        table,
        vec![100],
        "0x0030FEE0: side < 0 writes +100, which is 401_01 - Bustup1's own byte"
    );
    assert_eq!(
        slot_from_camera_side(100),
        1,
        "0x0030F8F4: bgez takes slot 1, and the live bust-up is in slot 1"
    );
    assert_eq!(slot_from_camera_side(-100), 0, "a negative byte is slot 0");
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
fn a_speaker_with_no_character_has_no_side() {
    let table = camera_side_table([0.0; 3], [0.0, 0.0, 1.0], &[None]);
    assert_eq!(table, vec![-100], "side 0 is not < 0, so the byte is -100");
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

/// `ReInit`'s bit layout, field by field.
#[test]
fn reinit_writes_every_field() {
    let mut bustup = Bustup {
        character: who(1),
        flags: 0,
        pose_flags: 0,
        erase_delay: 0.0,
        erase_fade: 0.0,
        position_scale: 0.0,
        position_flag: false,
        variant: 0,
        fade_clock: 0.0,
        created_tick: 0,
        offsets: None,
        clone: None,
    };
    bustup.reinit(1, 0b1111_0011);
    assert_eq!(bustup.slot(), 1, "bits 6-7 hold the slot");
    assert_eq!(bustup.pose(), 3, "+0x11 bits 0-1 hold the pose index");
    assert!(bustup.flags & FLAG_VARIANT_HIGH != 0, "variant bit 7");
    assert!(bustup.flags & FLAG_ROTATED != 0, "variant bit 6");
    assert_eq!(bustup.position_scale, 1.0, "variant bit 5");
    assert!(bustup.position_flag, "variant bit 4");
    assert_eq!(bustup.flags & FLAG_FADING, 0, "ReInit clears the fade bit");
}

/// Two slots, and a create for a character already held moves it.
#[test]
fn create_moves_an_existing_bustup_between_slots() {
    let mut runtime = BustupRuntime::new();
    assert!(runtime.disp(0, who(5), 0, 1, 0, 5.0, 0, None));
    assert_eq!(runtime.live(), 1);
    assert_eq!(runtime.search(who(5)).map(|(slot, _)| slot), Some(0));
    assert!(runtime.disp(1, who(5), 1, 1, 0, 5.0, 0, None));
    assert_eq!(runtime.live(), 1);
    assert_eq!(runtime.search(who(5)).map(|(slot, _)| slot), Some(1));
    assert_eq!(runtime.reinitialised, 1);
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

/// The balloon's mirror is the player's own slot, and only while visible.
#[test]
fn the_balloon_mirror_is_the_players_slot() {
    let mut runtime = BustupRuntime::new();
    assert_eq!(runtime.balloon_mirror(who(9900)), None);
    runtime.disp(0, who(9900), 1, 1, 0, 5.0, 0, None);
    assert_eq!(runtime.balloon_mirror(who(9900)), Some(1));
    runtime.disp(1, who(9900), 1, 0, 0, 5.0, 0, None);
    assert_eq!(runtime.balloon_mirror(who(9900)), None, "bit 0 gates it");
}

/// The camera, with and without the 16:9 flag.
#[test]
fn the_camera_takes_the_transcribed_literals() {
    let camera = BustupCamera::configure(640, 448, false);

    assert_eq!(camera.field_of_view.to_bits(), 0x3F06_0A92);
    let expected = 4.0f32 / 3.0 * (15.0 / 14.0) * 448.0 / 640.0;
    assert!((camera.aspect - expected).abs() < 1e-5);
    assert_eq!(camera.gs_z_min, 0x00F0_1000);
    assert_eq!(camera.gs_z_max, 0x00FB_FFFF);

    let wide = BustupCamera::configure(640, 448, true);
    assert!((wide.field_of_view - camera.field_of_view * WIDESCREEN_FACTOR).abs() < 1e-6);
    assert!((wide.aspect - camera.aspect * WIDESCREEN_FACTOR).abs() < 1e-6);
}

#[test]
fn the_camera_reproduces_the_retail_savestates_own_words() {
    let camera = BustupCamera::configure(576, 416, true);
    let ulp = |got: f32, want: u32| {
        let delta = i64::from(got.to_bits()) - i64::from(want);
        assert!(
            delta.abs() <= 4,
            "{:#010X} against the console's {want:#010X}",
            got.to_bits()
        );
    };
    ulp(camera.field_of_view, 0x3F32_B8C1);
    ulp(camera.aspect, 0x3FB0_15A9);
    assert_eq!(camera.gs_z_min, 0x00F0_1000);
    assert_eq!(camera.gs_z_max, 0x00FB_FFFF);
    // `+0x290`/`+0x294`/`+0x2A0`/`+0x2A4` on the live camera.
    assert_eq!(camera.window, [1760.0, 1840.0, 2336.0, 2256.0]);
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

#[test]
fn the_offset_table_is_the_sources_own_rcad_records() {
    let mut block = vec![0u8; 0x80];
    block[..4].copy_from_slice(b"RCAD");
    let mut put = |at: usize, value: f32| {
        block[at..at + 4].copy_from_slice(&value.to_bits().to_le_bytes());
    };
    put(0x18, -70.0);
    put(0x1C, 81.0);
    put(0x20, 319.0);
    put(0x30, -65.0);
    put(0x34, 91.0);
    put(0x38, 382.0);
    put(0x48, -67.0);
    put(0x4C, 81.0);
    put(0x50, 319.0);
    let Some(offsets) = BustupOffsets::from_chara_attr(&block) else {
        panic!("the block is a CharaAttrData");
    };
    assert_eq!(offsets.position(0), [-70.0, 81.0, 319.0]);
    assert_eq!(offsets.position(1), [-65.0, 91.0, 382.0]);
    assert_eq!(offsets.position(2), [-67.0, 81.0, 319.0]);
    assert_eq!(offsets.rotation(0), [0.0; 3]);
    // A block that is not an RCAD answers nothing rather than zeros.
    assert!(BustupOffsets::from_chara_attr(&[0u8; 0x80]).is_none());
}

#[test]
fn the_retail_bustup_nudges_its_camera_by_two_hundred_and_ten() {
    let mut block = vec![0u8; 0x80];
    block[..4].copy_from_slice(b"RCAD");
    block[0x18..0x1C].copy_from_slice(&(-70.0f32).to_bits().to_le_bytes());
    block[0x1C..0x20].copy_from_slice(&81.0f32.to_bits().to_le_bytes());
    block[0x20..0x24].copy_from_slice(&319.0f32.to_bits().to_le_bytes());
    let offsets = BustupOffsets::from_chara_attr(&block);
    let mut runtime = BustupRuntime::new();
    runtime.configure_camera(576, 416, true);
    runtime.disp(
        0,
        who(1),
        0,
        1,
        0,
        DEFAULT_FADE_FRAMES,
        0x0030_F990,
        Some(CloneAttachment {
            actor: crate::actors::ActorId {
                index: 7,
                generation: 1,
            },
            offsets,
        }),
    );
    let Some(slot) = runtime.slots()[0] else {
        panic!("slot 0 is live");
    };
    assert_eq!(slot.offset(), [-70.0, 81.0, 319.0]);
    assert_eq!(slot.camera_nudge(), [210.0, 0.0, 0.0]);
    assert_eq!(slot.flags, FLAG_VISIBLE);
    // With a clone and a table, neither refusal is raised.
    assert!(runtime.refusals().is_empty());
    let published = runtime.publish();
    let Some(row) = published.slots[0] else {
        panic!("slot 0 publishes");
    };
    assert_eq!(row.centre, [1838.0, 2048.0]);
    assert!(row.offsets_resolved);
}

#[test]
fn the_clone_scissor_needs_variant_bit_seven() {
    assert_eq!(clone_scissor(0), None);
    assert_eq!(clone_scissor(0x80), Some([14, 253, 174, 403]));
}

/// Slot 1's camera nudge is slot 0's, negated.
#[test]
fn the_two_slots_face_each_other() {
    let mut runtime = BustupRuntime::new();
    runtime.disp(0, who(1), 0, 1, 0, 5.0, 0, None);
    runtime.disp(0, who(2), 1, 1, 0, 5.0, 0, None);
    let left = runtime.slots()[0]
        .map(|slot| slot.camera_nudge())
        .unwrap_or_default();
    let right = runtime.slots()[1]
        .map(|slot| slot.camera_nudge())
        .unwrap_or_default();
    assert_eq!(left[0], -right[0]);
    assert_eq!(left[0], -CAMERA_NUDGE_GAIN * DEFAULT_OFFSET[0]);
}

/// A run that made a bust-up says what it could not build.
#[test]
fn the_clone_refusal_is_named() {
    let mut runtime = BustupRuntime::new();
    runtime.disp(0, who(3), 0, 1, 0, 5.0, 0, None);
    assert!(runtime.refusals().contains(&BustupRefusal::CloneUnowned));
    assert!(
        runtime
            .refusals()
            .contains(&BustupRefusal::OffsetTableUnowned)
    );
}
