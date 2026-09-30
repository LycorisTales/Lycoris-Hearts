use super::*;

#[test]
fn the_bustup_camera_reproduces_the_retail_screen_matrix() -> io::Result<()> {
    let draw = BustupDraw {
        slot: 0,
        // `RCAD+0x18`, Jack's pose 0.
        offset: [-70.0, 81.0, 319.0],
        rotation: [0.0; 3],

        nudge: [210.0, 0.0, 0.0],
        // Both 516 retail savestates were frozen with the option on.
        widescreen: true,
        scissor: None,
    };
    // The posed `BustupBase` node's world translation in the savestate.
    let camera = bustup_game_camera(&draw, [0.0, -81.590_675, 0.0])?;
    let world = camera.world();

    assert!((world[0][0] + 1.0).abs() < 1e-6, "yaw pi flips x");
    assert!((world[2][2] + 1.0).abs() < 1e-6, "yaw pi flips z");
    assert!(
        (world[1][3] + 162.5907).abs() < 1e-3,
        "camera y {} against the console's -162.5907",
        world[1][3]
    );
    assert!(
        (world[2][3] - 319.0).abs() < 1e-3,
        "camera z {} against the console's 319",
        world[2][3]
    );
    let screen = camera.screen_matrix()?;

    assert!(
        (screen[0][0] - 791.273_7).abs() < 0.01,
        "sx {} against the console's 791.27368",
        screen[0][0]
    );
    assert!(
        (screen[0][2] - 1838.0).abs() < 0.01,
        "cx {} against the console's 1838 — 2048 - 210, the whole reason \
         the portrait sits at the left",
        screen[0][2]
    );
    assert!(
        (screen[1][1] - 1_088.524_3).abs() < 0.02,
        "sy {} against the console's 1088.52429",
        screen[1][1]
    );
    assert!(
        (screen[1][2] - 2048.0).abs() < 0.01,
        "cy {} against the console's 2048 — the nudge has no y lane",
        screen[1][2]
    );

    assert!(
        (camera.near() - 49.454_605).abs() < 0.001,
        "near {} against the console's 49.454605",
        camera.near()
    );
    Ok(())
}

#[test]
fn four_three_takes_the_unmultiplied_words() -> io::Result<()> {
    let draw = BustupDraw {
        slot: 0,
        offset: [-70.0, 81.0, 319.0],
        rotation: [0.0; 3],
        nudge: [210.0, 0.0, 0.0],
        widescreen: false,
        scissor: None,
    };
    let camera = bustup_game_camera(&draw, [0.0, 0.0, 0.0])?;
    let window = camera.window();
    assert_eq!(
        [window[0], window[1], window[2], window[3]],
        [1760.0, 1840.0, 2336.0, 2256.0],
        "the draw window is the 576x416 target in both modes"
    );
    let wide = bustup_game_camera(
        &BustupDraw {
            widescreen: true,
            ..draw
        },
        [0.0, 0.0, 0.0],
    )?;
    assert!(
        wide.screen_scales()[0] < camera.screen_scales()[0],
        "the widescreen field of view is the wider one"
    );
    Ok(())
}

/// Slot 1's nudge is slot 0's negated, so the two portraits face each
/// other across the frame: `2048 - 210` against `2048 + 210`.
#[test]
fn the_two_slots_land_on_opposite_sides() -> io::Result<()> {
    let left = bustup_game_camera(
        &BustupDraw {
            slot: 0,
            offset: [-70.0, 81.0, 319.0],
            rotation: [0.0; 3],
            nudge: [210.0, 0.0, 0.0],
            widescreen: true,
            scissor: None,
        },
        [0.0; 3],
    )?;
    let right = bustup_game_camera(
        &BustupDraw {
            slot: 1,
            offset: [-70.0, 81.0, 319.0],
            rotation: [0.0; 3],
            nudge: [-210.0, 0.0, 0.0],
            widescreen: true,
            scissor: None,
        },
        [0.0; 3],
    )?;
    assert!((left.screen_matrix()?[0][2] - 1838.0).abs() < 0.01);
    assert!((right.screen_matrix()?[0][2] - 2258.0).abs() < 0.01);
    Ok(())
}

#[test]
fn the_bustup_clone_takes_the_map_manager_with_a_zero_light_mask() -> io::Result<()> {
    assert_eq!(
        clone_light_mask(true, 0x0000_0001),
        0,
        "0x00314A48: sw zero, 0x590(t7) on every drawable node of the clone"
    );
    assert_eq!(
        clone_light_mask(false, 0x0000_0001),
        1,
        "an ordinary package keeps its authored mask"
    );

    let record = lycoris_formats::tgil::parse(&[0u8; 80])?;
    let mut light = lycoris_assets::lights::PreparedLight::from_loaded_record(
        &record,
        lycoris_assets::lights::BaseParameters {
            position: [0.0, 0.0, 0.0, 1.0],
            direction: [0.0, 1.0, 0.0, 1.0],
        },
    )?;
    light.kind = 0;
    light.intensity = 1.0;
    light.guaranteed = true;
    light.eligibility.active = true;
    light.eligibility.group_mask = 0xFFFF_FFFF;
    light.eligibility.additional_only = false;
    let rows = lycoris_assets::lights::prepare_object(
        std::slice::from_ref(&light),
        clone_light_mask(true, 0xFFFF_FFFF),
        [0.0; 3],
        false,
        8,
    )?;
    assert!(
        rows.is_empty(),
        ": a light is accepted only when light+0x298 & object+0x590 != 0"
    );
    let lit = lycoris_assets::lights::prepare_object(
        std::slice::from_ref(&light),
        1,
        [0.0; 3],
        false,
        8,
    )?;
    assert!(
        !lit.is_empty(),
        "the same manager does light a masked object"
    );
    Ok(())
}
