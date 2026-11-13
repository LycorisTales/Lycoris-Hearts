use super::*;

/// An unrotated anchor at `t`, as Jack's standing pose leaves `BustupBase`.
fn anchor_at(t: [f32; 3]) -> lycoris_assets::skin::MatrixRows {
    [
        [1.0, 0.0, 0.0, t[0]],
        [0.0, 1.0, 0.0, t[1]],
        [0.0, 0.0, 1.0, t[2]],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

#[test]
fn the_bustup_camera_reproduces_the_captured_screen_matrix() -> io::Result<()> {
    let draw = BustupDraw {
        slot: 0,
        // `RCAD+0x18`, Jack's pose 0.
        offset: [-70.0, 81.0, 319.0],
        rotation: [0.0; 3],

        nudge: [210.0, 0.0, 0.0],
        // Both reference captures of map 516 were taken with the option on.
        widescreen: true,
        scissor: None,
    };
    // The posed `BustupBase` node's world translation in the savestate.
    let camera = bustup_game_camera(&draw, &anchor_at([0.0, -81.590_675, 0.0]))?;
    let world = camera.world();

    assert!((world[0][0] + 1.0).abs() < 1e-6, "yaw pi flips x");
    assert!((world[2][2] + 1.0).abs() < 1e-6, "yaw pi flips z");
    assert!(
        (world[1][3] + 162.5907).abs() < 1e-3,
        "camera y {} against the expected -162.5907",
        world[1][3]
    );
    assert!(
        (world[2][3] - 319.0).abs() < 1e-3,
        "camera z {} against the expected 319",
        world[2][3]
    );
    let screen = camera.screen_matrix()?;

    assert!(
        (screen[0][0] - 791.273_7).abs() < 0.01,
        "sx {} against the expected 791.27368",
        screen[0][0]
    );
    assert!(
        (screen[0][2] - 1838.0).abs() < 0.01,
        "cx {} against the expected 1838 — 2048 - 210, the whole reason \
         the portrait sits at the left",
        screen[0][2]
    );
    assert!(
        (screen[1][1] - 1_088.524_3).abs() < 0.02,
        "sy {} against the expected 1088.52429",
        screen[1][1]
    );
    assert!(
        (screen[1][2] - 2048.0).abs() < 0.01,
        "cy {} against the expected 2048 — the nudge has no y lane",
        screen[1][2]
    );

    assert!(
        (camera.near() - 49.454_605).abs() < 0.001,
        "near {} against the expected 49.454605",
        camera.near()
    );
    Ok(())
}

fn transition_draw(slot: u8) -> BustupDraw {
    BustupDraw {
        slot,
        offset: [0.0, 0.0, 700.0],
        rotation: [0.0; 3],
        nudge: [if slot == 0 { 160.0 } else { -160.0 }, 0.0, 0.0],
        widescreen: false,
        scissor: Some(if slot == 0 {
            [0, 0, 288, 416]
        } else {
            [288, 0, 576, 416]
        }),
    }
}

#[test]
fn overlapping_portraits_keep_their_own_camera_when_the_other_retires() -> io::Result<()> {
    let mut builds: Vec<_> = [1, 0]
        .into_iter()
        .map(|slot| {
            let mut build = PackageBuild::new(None);
            build.bustup = Some(transition_draw(slot));
            build.bustup_node = Some(anchor_at([f32::from(slot) * 20.0, 10.0, 30.0]));
            build
        })
        .collect();
    let left = bustup_camera(&builds, 0)?.expect("left camera").0;
    let right = bustup_camera(&builds, 1)?.expect("right camera").0;
    assert_ne!(left.screen_matrix()?, right.screen_matrix()?);
    assert_ne!(left.world(), right.world());
    builds.retain(|build| build.bustup.is_some_and(|draw| draw.slot == 1));
    let remaining = bustup_camera(&builds, 1)?.expect("remaining camera").0;
    assert_eq!(remaining.world(), right.world());
    assert_eq!(remaining.screen_matrix()?, right.screen_matrix()?);
    assert!(bustup_camera(&builds, 0)?.is_none());
    Ok(())
}
