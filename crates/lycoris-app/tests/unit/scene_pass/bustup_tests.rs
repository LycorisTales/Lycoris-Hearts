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
    let camera = bustup_game_camera(&draw, &anchor_at([0.0, -81.590_675, 0.0]))?;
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

/// Eugene lies on a bench on map 641 (`references/Eugene_Bustup.p2s`). The
/// lying clip turns the clone's `BustupBase`, and the slot-0 camera follows
/// it through the hierarchical object parented to that node (USA 002EEB64).
/// Anchor `0x01342A40+0x90` and camera `0x006DF360+0x90` are console words.
#[test]
fn the_bustup_camera_turns_with_a_rotated_anchor() -> io::Result<()> {
    let rows = |words: [[u32; 4]; 3]| -> lycoris_assets::skin::MatrixRows {
        [
            words[0].map(f32::from_bits),
            words[1].map(f32::from_bits),
            words[2].map(f32::from_bits),
            [0.0, 0.0, 0.0, 1.0],
        ]
    };
    let anchor = rows([
        [0x3E84_83F1, 0xBED1_01EF, 0xBF60_1BEB, 0x4120_0003],
        [0x0000_0000, 0x3F68_03C8, 0xBED8_616B, 0xC248_0000],
        [0x3F77_46E8, 0x3DE0_037C, 0x3E70_3310, 0x41C8_0000],
    ]);
    let console = rows([
        [0xBE84_83F1, 0xBED1_01EF, 0x3F60_1BEB, 0xC36F_4B1E],
        [0x0000_0000, 0x3F68_03C8, 0x3ED8_616B, 0xC38A_B01B],
        [0xBF77_46E8, 0x3DE0_037C, 0xBE70_3310, 0x42B7_9894],
    ]);
    let draw = BustupDraw {
        slot: 0,
        // Eugene's `RCAD+0x18`, pose 0.
        offset: [-64.0, 97.0, 330.0],
        rotation: [0.0; 3],
        nudge: [192.0, 0.0, 0.0],
        widescreen: true,
        scissor: None,
    };
    let camera = bustup_game_camera(&draw, &anchor)?;
    for (row, (ours, theirs)) in camera.world().iter().zip(&console).enumerate() {
        for (column, (ours, theirs)) in ours.iter().zip(theirs).enumerate() {
            assert!(
                (ours - theirs).abs() < 1e-3,
                "camera world [{row}][{column}] {ours} against the console's {theirs}"
            );
        }
    }
    assert!((camera.screen_matrix()?[0][2] - 1856.0).abs() < 0.01);
    Ok(())
}

/// Variant bit 6 (`+0x10` bit 4): SetCameraPosition hands the offset record's
/// rotation to the hierarchical object's SetPosture (USA 002EEB8C), so the
/// camera swings around it at offset.z; slot 1 negates the yaw (002EEB04..14).
#[test]
fn the_offset_record_rotation_swings_the_bustup_camera() -> io::Result<()> {
    let draw = |slot: u8, rotation: [f32; 3]| BustupDraw {
        slot,
        offset: [-70.0, 81.0, 319.0],
        rotation,
        nudge: [0.0; 3],
        widescreen: true,
        scissor: None,
    };
    let anchor = anchor_at([0.0; 3]);
    let level = *bustup_game_camera(&draw(0, [0.0; 3]), &anchor)?.world();
    assert_eq!(
        level,
        [
            [-1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, -81.0],
            [0.0, 0.0, -1.0, 319.0],
            [0.0, 0.0, 0.0, 1.0],
        ],
        "a zero record leaves the camera exactly where it was"
    );
    let yaw = 0.3f32;
    for (slot, sense) in [(0u8, 1.0f32), (1, -1.0)] {
        let world = *bustup_game_camera(&draw(slot, [0.0, yaw, 0.0]), &anchor)?.world();
        let forward = [sense * yaw.sin(), 0.0, yaw.cos()];
        let expected = [319.0 * forward[0], -81.0, 319.0 * forward[2]];
        for lane in 0..3 {
            assert!(
                (world[lane][3] - expected[lane]).abs() < 1e-2,
                "slot {slot} camera position lane {lane}: {} against {}",
                world[lane][3],
                expected[lane]
            );
            assert!(
                (world[lane][2] + forward[lane]).abs() < 1e-4,
                "slot {slot} still looks back at the hierarchical object"
            );
        }
    }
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
    let camera = bustup_game_camera(&draw, &anchor_at([0.0; 3]))?;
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
        &anchor_at([0.0; 3]),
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
        &anchor_at([0.0; 3]),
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
        &anchor_at([0.0; 3]),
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

#[test]
#[ignore = "requires GPU and LYCORIS_GAME_PATH; verifies overlapping portrait cameras"]
fn overlapping_portrait_pixels_match_isolated_slots() -> Result<(), Box<dyn std::error::Error>> {
    use crate::geometry_view::{CaptureTarget, FrameRequest, GeometryView};
    use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
    let path = std::env::var_os("LYCORIS_GAME_PATH").ok_or("LYCORIS_GAME_PATH is required")?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut files = lycoris_formats::vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let bytes = files.read(&"1207#0.1/1~0".parse()?)?;
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    for target in [
        CaptureTarget::console_draw_target(),
        CaptureTarget::default(),
    ] {
        let render = |slots: &[u8]| -> Result<Vec<u8>, Box<dyn std::error::Error>> {
            let packages: Vec<_> = slots
                .iter()
                .map(|&slot| ScenePackage {
                    model_camera_binding: None,
                    renderer_constructor_flags_59d: None,
                    filter_capture_mode: None,
                    prepared_materials: None,
                    label: "portrait camera fixture".into(),
                    bytes: &bytes,
                    position: [0.0; 3],
                    model_index: u32::from(slot) + 1,
                    receiver: false,
                    focus: true,
                    hidden_nodes: &[],
                    palette_morph: palette_morph::LiveParameters::default(),
                    node_palette_morphs: &[],
                    texture_modifiers: &[],
                    static_texture_comparison: false,
                    colour_rate: [1.0; 4],
                    bustup: Some(transition_draw(slot)),
                })
                .collect();
            let live: Vec<_> = slots.iter().map(|_| None).collect();
            let mut prepared = PreparedSceneContent::default();
            prepared.prepare(&packages, &live, None)?;
            let view = GeometryView::new_with_scene_content(
                &device,
                &queue,
                &packages,
                &live,
                target,
                SceneOptions::default(),
                None,
                Some(&prepared),
            )?;
            let identity = [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ];
            view.render_frame(
                &device,
                &queue,
                &FrameRequest {
                    projected: &[],
                    clip: identity,
                    view: identity,
                    viewport: None,
                    background: wgpu::Color::BLACK,
                    shadows: &[],
                    camera: None,
                    focus: None,
                    shadow_clip: None,
                },
            )?;
            Ok(view.read_pixels(&device, &queue)?)
        };
        let left = render(&[0])?;
        let right = render(&[1])?;
        for (name, pixels) in [("left", &left), ("right", &right)] {
            assert!(
                pixels
                    .chunks_exact(4)
                    .filter(|pixel| pixel[..3] != [0, 0, 0])
                    .count()
                    > 100,
                "{name} portrait must produce visible pixels"
            );
        }
        let expected: Vec<_> = left
            .chunks_exact(4)
            .zip(right.chunks_exact(4))
            .flat_map(|(left, right)| {
                assert!(
                    left[..3] == [0, 0, 0] || right[..3] == [0, 0, 0],
                    "slot scissors must be disjoint"
                );
                if left[..3] != [0, 0, 0] { left } else { right }
                    .iter()
                    .copied()
            })
            .collect();
        for slots in [&[0, 1][..], &[1, 0][..]] {
            let overlap = render(slots)?;
            assert!(
                overlap == expected,
                "{}x portrait order {slots:?}: first changed byte {:?}",
                target.sample_count,
                overlap.iter().zip(&expected).position(|(a, b)| a != b)
            );
        }
    }
    Ok(())
}
