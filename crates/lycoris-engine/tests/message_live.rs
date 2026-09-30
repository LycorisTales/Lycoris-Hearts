//! Optional captured message-state comparisons.

use lycoris_engine::message::live::{
    EeMemory, LiveLimits, LiveMessageState, LiveTalkControl, roster_name,
};
use std::io;

/// The extracted software-renderer savestates.

fn read(stem: &str) -> io::Result<Vec<u8>> {
    crate::common::references::read(&format!("{stem}/eeMemory.bin"))
}

#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
fn state_five_reads_its_own_talk_and_message_data() -> io::Result<()> {
    let bytes = read("scripted-camera")?;
    let memory = EeMemory::new(&bytes)?;
    let state = LiveMessageState::read(&memory, &LiveLimits::default())?;
    assert!(
        state.notes.is_empty(),
        "unexpected notes: {:?}",
        state.notes
    );

    let talk = state
        .talk
        .ok_or_else(|| io::Error::other("state 5 has no live dialogue runtime"))?;
    assert_eq!(talk.address, 0x006D_EF80);
    assert_eq!(talk.vtable, lycoris_engine::message::live::TALK_VTABLE);

    assert_eq!(talk.file_slot, 2);
    assert!(talk.window_open());
    assert_eq!(talk.packet, 3);
    assert_eq!(talk.text_slot, 2);
    assert_eq!(talk.signal, 0);

    assert!((talk.wait_remaining - 60.0).abs() < f32::EPSILON);
    assert_eq!(talk.wait_flags, 1);
    assert_eq!(talk.data, 0x01DB_9330);

    // Three allocated `_MES_DATA`s: the template, the name plate's text at
    // priority 95 and the dialogue line at 50.
    let slots: Vec<_> = state.slots.iter().map(|slot| slot.slot).collect();
    assert_eq!(slots, vec![0, 1, 2]);

    let name = state
        .slots
        .iter()
        .find(|slot| slot.slot == 1)
        .ok_or_else(|| io::Error::other("no name-text slot"))?;
    assert_eq!(name.priority, 95);
    assert_eq!(name.colour, 0x0021_5A80);
    assert_eq!(name.extent, [67, 44]);
    assert_eq!(name.pen, [67, 0]);

    assert_eq!(name.sprite_capacity, 32);
    assert_eq!(name.sprite_count, 5);
    assert_eq!(name.sprites.len(), 5);

    let line = state
        .live_slot()
        .ok_or_else(|| io::Error::other("dialogue runtime+0x24 names no live slot"))?;
    assert_eq!(line.slot, 2);
    assert_eq!(line.address, 0x00BF_D2B0);
    assert_eq!(line.priority, 50);
    assert_eq!(line.colour, 0x805F_696A);
    assert_eq!(line.shadow, 0);
    assert_eq!(line.font_page, 1);
    assert_eq!(line.dimensions, [0x0B33, 0x1666]);
    // The authored `04 20` is x = -78, and the pen has walked the whole line to
    // +78: the centre rule `-(156 >> 1)` against live console state.
    assert_eq!(line.origin, [-78, 190]);
    assert_eq!(line.pen, [78, 190]);
    assert_eq!(line.speed, 0x0300);
    assert_eq!(line.cost, 0x0300);
    assert_eq!(line.owner, talk.address);
    assert_eq!(line.cursor, 0x01DB_957C);
    assert_eq!(line.sprite_count, 12);
    assert_eq!(line.sprites.len(), 12);

    assert_eq!(line.sprite_head - 4 * line.sprite_count, talk.text_sprites);
    Ok(())
}

/// The attached RMF and the packet the window is playing.
#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
fn state_five_reads_the_attached_rmf_and_its_live_packet() -> io::Result<()> {
    let bytes = read("scripted-camera")?;
    let memory = EeMemory::new(&bytes)?;
    let state = LiveMessageState::read(&memory, &LiveLimits::default())?;
    let rmf = state
        .rmf
        .as_ref()
        .ok_or_else(|| io::Error::other("state 5 has no attached RMF"))?;
    assert_eq!(rmf.address, 0x01DB_9330);
    assert_eq!(rmf.packet_count, 12);
    assert_eq!(rmf.packet_offsets.first().copied(), Some(0x48));

    let packet = rmf
        .packet(3)
        .ok_or_else(|| io::Error::other("packet 3 is absent"))?;
    // `packet+0x00` is the page's glyph count and `+0x04` the speaker count;
    // the one speaker is character 280.
    assert_eq!(packet.get(..4), Some([0x0c, 0, 0, 0].as_slice()));
    assert_eq!(packet.get(4..8), Some([0x01, 0, 0, 0].as_slice()));
    assert_eq!(packet.get(8..12), Some([0x18, 0x01, 0, 0].as_slice()));

    assert_eq!(packet.get(12..14), Some([0x0f, 0x25].as_slice()));
    // The authored `04 20` at offset 48 carries x = -78, y = 190.
    assert_eq!(
        packet.get(48..54),
        Some([0x04, 0x20, 0xb2, 0xff, 0xbe, 0x00].as_slice())
    );

    let line = state
        .live_slot()
        .ok_or_else(|| io::Error::other("no live slot"))?;

    assert_eq!(state.cursor_offset(line), Some(96));
    assert_eq!(
        packet.get(96..102),
        Some([0x0f, 0x20, 0x3c, 0x00, 0x03, 0x00].as_slice())
    );
    Ok(())
}

/// The name plate, the balloon, the cursor and the bust-up control.
#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
fn state_five_reads_its_name_plate_and_finds_no_balloon_or_bustup() -> io::Result<()> {
    let bytes = read("scripted-camera")?;
    let memory = EeMemory::new(&bytes)?;
    let state = LiveMessageState::read(&memory, &LiveLimits::default())?;

    let drawing: Vec<_> = state
        .name_windows
        .iter()
        .filter(|window| window.drawing())
        .collect();
    assert_eq!(drawing.len(), 1, "exactly one plate is drawing");
    let plate = drawing
        .first()
        .ok_or_else(|| io::Error::other("no drawing plate"))?;
    assert_eq!(plate.address, 0x01DB_6FDC);
    assert_eq!(plate.phase, 3);

    assert_eq!(plate.position, [-300, 118]);
    assert_eq!(plate.glyph_count, 5);
    assert_eq!(plate.sprites.len(), 5);
    assert_eq!(plate.colour, 0x0021_5A80);

    assert_eq!(
        plate.sprites.first().map(|sprite| sprite.rgbaq),
        Some(0x8021_5A80)
    );

    // "Adele" — roster character 280, the packet's own speaker entry.
    let name = roster_name(&memory, 280).ok_or_else(|| io::Error::other("no roster name"))?;
    assert_eq!(name, vec![0x63, 0x80, 0x81, 0x88, 0x81]);
    // `+0x188` is `Init`'s id and is *not* that character, which is why the
    // roster character comes from the page instead.
    assert_ne!(plate.init_id, 280);

    let control = state
        .control
        .ok_or_else(|| io::Error::other("no talk primitive control"))?;

    assert_eq!(control.balloon, 0);

    assert_eq!(control.cursor_mode, LiveTalkControl::CURSOR_MODE_ADVANCE);
    assert!((control.cursor_position[0] - 300.0).abs() < f32::EPSILON);
    assert!((control.cursor_position[1] - 220.0).abs() < f32::EPSILON);

    let bustup = state
        .bustup
        .ok_or_else(|| io::Error::other("no talk bustup total control"))?;
    assert_eq!(bustup.live(), 0, "no savestate has a live bust-up");
    assert_ne!(bustup.cameras[0], 0);
    assert_ne!(bustup.cameras[1], 0);
    Ok(())
}

/// Ten of the eleven states have no window at all, and the reader says so
/// without inventing one.
#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
fn the_other_states_have_no_window() -> io::Result<()> {
    for stem in [
        "field-two-actors",
        "equipped-actors",
        "interior-player",
        "rail-camera",
        "scripted-fade",
        "rail-camera-wide",
        "night-field",
        "title-scene",
    ] {
        let bytes = read(stem)?;
        let memory = EeMemory::new(&bytes)?;
        let state = LiveMessageState::read(&memory, &LiveLimits::default())?;
        let talk = state
            .talk
            .ok_or_else(|| io::Error::other(format!("{stem} has no CTalk")))?;
        assert!(!talk.window_open(), "{stem} unexpectedly has a window");
        assert_eq!(talk.data, 0, "{stem} unexpectedly has an attached RMF");
        assert!(state.rmf.is_none(), "{stem} unexpectedly read an RMF");
        assert!(
            state.drawing_slots().next().is_none(),
            "{stem} unexpectedly has a drawing message slot"
        );
        assert!(
            state.name_windows.iter().all(|window| !window.drawing()),
            "{stem} unexpectedly has a drawing name plate"
        );
        let control = state
            .control
            .ok_or_else(|| io::Error::other(format!("{stem} has no control")))?;
        assert_eq!(control.balloon, 0, "{stem} unexpectedly has a balloon");
        let bustup = state
            .bustup
            .ok_or_else(|| io::Error::other(format!("{stem} has no bustup control")))?;
        assert_eq!(bustup.live(), 0, "{stem} unexpectedly has a bust-up");
    }
    Ok(())
}

#[test]
fn the_bustup_camera_is_the_functions_own_arithmetic() {
    use lycoris_engine::message::live::{BUSTUP_FOV_RADIANS, LiveBustupControl};

    let aspect = LiveBustupControl::camera_aspect([640, 448], false);
    let wanted = 1.333_333_3 * (1.071_428_6 * 448.0) / 640.0;
    assert!((aspect - wanted).abs() < 1e-6, "{aspect} against {wanted}");
    // The widescreen arm multiplies both terms by the same 4/3.
    let wide = LiveBustupControl::camera_aspect([640, 448], true);
    assert!((wide - aspect * 1.333_333_3).abs() < 1e-5);
    assert!((LiveBustupControl::camera_fov(false) - BUSTUP_FOV_RADIANS).abs() < f32::EPSILON);
    assert!((LiveBustupControl::camera_fov(true) - BUSTUP_FOV_RADIANS * 1.333_333_3).abs() < 1e-6);
}
