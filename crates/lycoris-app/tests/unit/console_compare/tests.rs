use super::*;
use lycoris_assets::camera::{CameraFogCullingFields, CameraProjectionState};
use lycoris_render::view::ScreenPlacement;

fn reference_root() -> io::Result<Option<PathBuf>> {
    let Some(root) = std::env::var_os("LYCORIS_APP_REFERENCES") else {
        eprintln!("skipped: set LYCORIS_APP_REFERENCES to run capture comparisons");
        return Ok(None);
    };
    let root = PathBuf::from(root);
    if !root.is_dir() {
        return Err(other(
            "LYCORIS_APP_REFERENCES must name a fixture directory",
        ));
    }
    Ok(Some(root))
}

#[test]
fn the_retail_savestate_message_box() -> io::Result<()> {
    use lycoris_engine::message::window::{
        BOX_DECORATION_SIZE, BOX_EMBLEM_SIZE, BOX_UNDERLINE_SIZE, BoxTextBlock,
        box_underline_scale, message_box_layout,
    };
    let Some(root) = reference_root()? else {
        return Ok(());
    };
    let memory = root.join("message-box/eeMemory.bin");
    let Some(box_window) = message_box_window(&memory, MESSAGE_BOX_RUN_USA)? else {
        unreachable!("this savestate was captured with the box on screen");
    };
    println!("console message window: {box_window:?}");
    assert_eq!(box_window.stage, 3, "stage 3 is the input stage");
    assert_eq!(
        box_window.timeout, 0.0,
        " = 0 disables the auto-close, so the console waits for a button"
    );

    assert_eq!(box_window.parameter, [1, 3, 2, 1]);
    assert_eq!(box_window.rows, 2);
    assert_eq!(box_window.emblem, BOX_EMBLEM_SIZE);
    assert_eq!(box_window.decoration, BOX_DECORATION_SIZE);
    assert_eq!(box_window.underline, BOX_UNDERLINE_SIZE);
    // The blocks the savestate's own laid sprites measure: 154 main glyph
    // records on seven lines from plane x = -180, and 9 option records on
    // two from x = 18.
    let layout = message_box_layout(
        BoxTextBlock {
            width: 424,
            lines: 7,
            first_line_height: 45,
        },
        BoxTextBlock {
            width: 72,
            lines: 2,
            first_line_height: 45,
        },
        box_window.parameter[1],
        box_window.parameter[0] != 0,
        box_window.emblem,
        box_window.decoration,
        box_window.parameter[3],
    );
    assert_eq!(
        layout.frame, box_window.frame,
        "the port's rectangle against the console's"
    );
    assert_eq!(layout.emblem_u_shift as u32, box_window.emblem_u0);
    assert!(
        (box_underline_scale(layout.option_text_width) - box_window.underline_scale_x).abs() < 1e-6,
        "the underline is stretched to the option text: port {} against console {}",
        box_underline_scale(layout.option_text_width),
        box_window.underline_scale_x
    );
    Ok(())
}

#[test]
fn the_console_reading_answers_get_palette_morph_value() {
    let morph = |index: u32, value: f32| ConsolePaletteMorph {
        address: 0x0096_2F00,
        index,
        value,
        slot: 1,
        base_entries: 32,
        morph_entries: 9,
        first_for_slot: true,
    };
    let record = ConsoleAutoRate {
        slot: 2,
        character: 3,
        record: 0x0098_FF80,
        handler: 0x008E_6AF0,
        character_object: 0x0069_1AD0,
        running: 0,
        objects: vec![ConsolePolygonObject {
            node: 28,
            address: 0x0096_24E0,
            morphs: vec![morph(1, 1.0), morph(2, 0.0)],
        }],
    };
    assert_eq!(record.value(1), Some(1.0));
    assert_eq!(record.value(2), Some(0.0));
    assert_eq!(record.value(3), None);
    assert!(record.summary().contains("index 1 value 1.000000"));
}

/// A camera whose window is the console's own 576x416 GS target.
fn console_camera() -> ConsoleCamera {
    ConsoleCamera {
        stem: "test".to_owned(),
        map: 6,
        projection: CameraProjectionState {
            fog: CameraFogCullingFields::from_constructor(),
            ratio_27c: 1.031_746,
            viewport_290: [1760.0, 1840.0, 60.0, 1.0],
            viewport_2a0: [2336.0, 2256.0, 16_770_000.0, 1.0],
            scale_254: 0.5,
            scale_258: 1.0,
            angle_260: 0.582_913_6,
            field_274: 0.5,
            flag_3dd: 1,
        },
        placement: ScreenPlacement::default(),
        world: [
            [1., 0., 0., 0.],
            [0., 1., 0., 0.],
            [0., 0., 1., 0.],
            [0., 0., 0., 1.],
        ],
        stored_scale_x: 960.000_06,
    }
}

fn state(display: [u32; 2], interlaced: bool) -> ConsoleState {
    ConsoleState {
        stem: "test".to_owned(),
        camera: console_camera(),
        map_file_number: 212,

        display_option: DisplayOptionState {
            config_byte: 0x01,
            mode: view::DisplayMode::FourThree,
            primitive_group: 0,
            overlay_scale: 1.0,
            camera_aspect: 576.0 / 416.0,
            expected_aspect: 576.0 / 416.0,
        },
        world_clock_ticks: 8_538_780,
        // `1 - Map6`'s live block: counter 0 only, bit 28 set and bit 30
        // clear — the console was holding this event's clock still.
        world_clock_state: lycoris_engine::world::clock::WorldClock {
            counters: [8_538_780, 0],
            selected: 0,
            running: [false, false],
            enabled: true,
            saved: None,
        },
        day_frame: 8_538_780.0 % f64::from(DAY_TICKS) / DAY_FRAME_DIVISOR,

        map_animation_frame: Some(1049.0),
        map_object_play_records: Vec::new(),
        display,
        interlaced,
        draw_target: [576, 416],
        xyoffset: [1760.0, 1840.0],
        scissor: [0, 575, 0, 415],
        frame_fbp: if interlaced { 187 } else { 257 },
    }
}

fn antialias_rect(display: [u32; 2], progressive: bool) -> [u32; 2] {
    let divisor = if progressive { 2.0 } else { 1.0 };
    let width = (display[0] as f32 * ANTIALIAS_SCALE_X) as u32;
    let height = ((display[1] as f32 * ANTIALIAS_SCALE_Y) / divisor) as u32;
    [(width + 63) & !63, (height + 31) & !31]
}

#[test]
fn the_draw_target_is_what_makeantialiasrect_derives_in_both_display_modes() {
    // 640x224 interlaced and 640x448 progressive both give 576x416: the
    // draw target does not change with the display mode, which is why one
    // Rust render size serves every savestate.
    assert_eq!(antialias_rect([640, 224], false), [576, 416]);
    assert_eq!(antialias_rect([640, 448], true), [576, 416]);
    assert_eq!(
        antialias_rect([640, 224], false),
        [
            crate::geometry_view::CONSOLE_DRAW_TARGET.0,
            crate::geometry_view::CONSOLE_DRAW_TARGET.1
        ]
    );
    // 224 * 1.85 is 414.4, which truncates to 414 and rounds up to 416 —
    // not 448 and not 208, so the copy is a real resample either way.
    assert_eq!((224.0f32 * ANTIALIAS_SCALE_Y) as u32, 414);
}

#[test]
fn the_camera_window_is_the_gs_xyoffset_and_scissor() -> io::Result<()> {
    // The whole comparison depends on the Rust draw target being the GS
    // one. `XYOFFSET` is the window minimum in whole pixels — the savestate
    // holds 28160/29440 in sixteenths, which is (1760, 1840) — and
    // `SCISSOR` is the span less one.
    let camera = console_camera();
    let resolved = GameCamera::new(&camera.projection, camera.placement, &camera.world)?;
    assert_eq!(resolved.gs_offset(), [1760.0, 1840.0]);
    assert_eq!(resolved.gs_offset()[0] * 16.0, 28160.0);
    assert_eq!(resolved.gs_offset()[1] * 16.0, 29440.0);
    assert_eq!(resolved.gs_scissor()?, [0, 575, 0, 415]);
    assert_eq!(resolved.framebuffer_size(), [576.0, 416.0]);
    let target = CaptureTarget::console_draw_target();
    assert_eq!([target.width, target.height], [576, 416]);
    assert_eq!(target.sample_count, 1);
    target.validate()?;
    assert!(target.is_console_draw_target());
    // The gate configuration is still the only other one accepted.
    assert!(CaptureTarget::default().validate().is_ok());
    assert!(
        CaptureTarget {
            width: 576,
            height: 416,
            sample_count: 4
        }
        .validate()
        .is_err()
    );
    Ok(())
}

#[test]
fn the_blit_geometry_is_the_whole_target_over_the_whole_display_buffer() -> io::Result<()> {
    // 576x416 -> 640x224 interlaced and 640x448 progressive, both whole
    // rectangles, bilinear, with the GS's integer-coordinate sprite rule as
    // a -0.5 * scale offset from the pixel centre.
    let interlaced = blit_geometry(&state([640, 224], true), CopyField::Zero);
    interlaced.check()?;
    assert_eq!(interlaced.source, [0, 0, 576, 416]);
    assert_eq!(interlaced.destination, [0, 0, 640, 224]);
    assert_eq!(interlaced.filter, BlitFilter::Bilinear);
    assert_eq!(interlaced.scale(), [0.9, 416.0 / 224.0]);
    assert!((f64::from(interlaced.sample_offset[0]) + 0.45).abs() < 1e-6);
    assert!((f64::from(interlaced.sample_offset[1]) + 0.5 * 416.0 / 224.0).abs() < 1e-6);

    let progressive = blit_geometry(&state([640, 448], false), CopyField::Zero);
    progressive.check()?;
    assert_eq!(progressive.destination, [0, 0, 640, 448]);
    assert_eq!(progressive.scale(), [0.9, 416.0 / 448.0]);
    assert!((f64::from(progressive.sample_offset[1]) + 0.5 * 416.0 / 448.0).abs() < 1e-6);

    // Field 1 shifts V by the packet's own offset and nothing else.
    let field_one = blit_geometry(&state([640, 224], true), CopyField::One);
    assert_eq!(field_one.sample_offset[0], interlaced.sample_offset[0]);
    assert!(
        (field_one.sample_offset[1] - interlaced.sample_offset[1] - FIELD_ONE_V_OFFSET_INTERLACED)
            .abs()
            < 1e-6
    );
    assert_eq!(CopyField::Zero.v_offset(true), 0.0);
    assert_eq!(
        CopyField::One.v_offset(false),
        FIELD_ONE_V_OFFSET_PROGRESSIVE
    );
    Ok(())
}

#[test]
fn the_blit_maps_the_draw_target_onto_the_whole_display_buffer() -> io::Result<()> {
    // A synthetic draw target: a vertical wedge, so the vertical mapping is
    // readable off the result. Row y of the display buffer samples source
    // row y * 416 / height, so the top and bottom rows come from the top
    // and bottom of the draw target and nothing is left unwritten.
    let mut draw = Rgba8::filled(576, 416, [0, 0, 0, 255])?;
    for y in 0..416u32 {
        let value = u8::try_from(y * 255 / 415).unwrap_or(255);
        for x in 0..576 {
            draw.set_pixel(x, y, [value, value, value, 255])?;
        }
    }
    for (display, interlaced) in [([640u32, 224u32], true), ([640, 448], false)] {
        let geometry = blit_geometry(&state(display, interlaced), CopyField::Zero);
        let output = console::blit(&draw, &geometry, [7, 7, 7, 255])?;
        assert_eq!((output.width(), output.height()), (display[0], display[1]));
        assert_eq!(output.pixel(0, 0), Some([0, 0, 0, 255]));
        let bottom = output
            .pixel(display[0] - 1, display[1] - 1)
            .ok_or_else(|| io::Error::other("no bottom pixel"))?;
        assert!(bottom[0] > 245, "bottom row read {bottom:?}");
        // The wedge is monotone in every column, which a mapping that
        // dropped or duplicated the source span would break.
        for y in 1..display[1] {
            let (Some(above), Some(here)) = (output.pixel(320, y - 1), output.pixel(320, y)) else {
                return Err(io::Error::other("missing pixel"));
            };
            assert!(here[0] >= above[0], "row {y} went backwards");
        }
    }
    Ok(())
}

fn fade_in_state() -> ColourFadeState {
    ColourFadeState {
        object: 0x0070_2990,
        helper: 0x01db_5e40,
        flags: 0,
        elapsed: 40.0,
        total: 120.0,
        start: 0x8000_0000,
        end: 0x0000_0000,
        max_delay: 0.0,
        delays: [0.0; 4],
        rect: [-320, -240, 640, 480],
        half_alpha: false,
    }
}

#[test]
fn the_live_colour_fade_interpolates_as_the_engine_does() -> io::Result<()> {
    let state = fade_in_state();
    let corners = state.corners()?;
    assert_eq!(corners, [0x5500_0000; 4]);
    assert_eq!((128.0f32 * (1.0 - 40.0 / 120.0)) as u32, 85);

    let item = overlay::fade_quad(corners, 0);
    assert!(item.flat());
    assert_eq!(item.priority, overlay::priority::COLOUR_FADE);
    assert_eq!(item.blend, lycoris_render::blend::BlendMode::Alpha);
    // The half-alpha form is the same fade with the top alpha bit shifted
    // down; it is off in every savestate here.
    let halved = ColourFadeState {
        half_alpha: true,
        ..state
    }
    .corners()?;
    assert_eq!(halved, [0x2a00_0000; 4]);
    // A degenerate window is refused rather than divided by.
    assert!(
        ColourFadeState {
            total: 0.0,
            ..fade_in_state()
        }
        .corners()
        .is_err()
    );
    Ok(())
}

#[test]
fn the_fade_covers_the_console_draw_target_and_blends_by_the_integer_rule() -> io::Result<()> {
    let target = CaptureTarget::console_draw_target();
    let placement = overlay::Placement::draw_target([target.width, target.height])?;
    assert_eq!(placement.plane.x, 0);
    assert_eq!(placement.plane.y, 0);
    assert_eq!(placement.plane.width, 576);
    assert_eq!(placement.plane.height, 416);
    let item = overlay::fade_quad(fade_in_state().corners()?, 0);
    let rect = item.pixels(&placement);
    assert_eq!(
        [rect.x0, rect.y0, rect.x1, rect.y1],
        [0.0, 0.0, 576.0, 416.0]
    );

    // The GS blend `ALPHA_2 = 0x44` is `Cv = (Cs - Cd) * As >> 7 + Cd` with
    // `Cs = 0` and `As = 85`, i.e. `Cd - (Cd * 85 >> 7)`. Checked on the
    // four corners and the centre, against integer arithmetic written out
    // here rather than taken from the same helper.
    let expect = |cd: i32| -> u8 {
        let value = (((0 - cd) * 85) >> 7) + cd;
        value.clamp(0, 255) as u8
    };
    for (x, y) in [(0u32, 0u32), (575, 0), (0, 415), (575, 415), (288, 208)] {
        for level in [0u8, 1, 17, 128, 200, 255] {
            let destination = [level, level / 2, 255 - level];
            let composited = overlay::composite_pixel(
                std::slice::from_ref(&item),
                &placement,
                [x, y],
                destination,
                |_, _| None,
            )?;
            let wanted = [
                expect(i32::from(destination[0])),
                expect(i32::from(destination[1])),
                expect(i32::from(destination[2])),
            ];
            assert_eq!(composited, wanted, "pixel ({x}, {y}) over {destination:?}");
        }
    }
    // 85/128 of the destination is removed, so a fade this far in is dark:
    // white comes out at 85, not at 170. The `>> 7` is arithmetic, so the
    // negative product floors and the result is one below 255 * 43/128.
    assert_eq!(expect(255), 85);
    assert_eq!(255 * 43 / 128, 85);
    Ok(())
}

/// The corner word of the synthetic second quad: `R | G<<8 | B<<16 | A<<24`,
/// so `R = 0x80`, `G = 0x40`, `B = 0x20`, `As = 0x60`.
const PROBE_QUAD: u32 = 0x6020_4080;

#[test]
fn the_cpu_composite_is_the_integer_oracle_on_a_synthetic_frame() -> io::Result<()> {
    // A small draw target with a varied destination, two flat untextured
    // items, and the expected value written out here in the GS's own
    // arithmetic rather than taken from the helper under test.
    let canvas = [32u32, 24u32];
    let placement = overlay::Placement::draw_target(canvas)?;
    let mut raster = Rgba8::filled(canvas[0], canvas[1], [0, 0, 0, 255])?;
    for y in 0..canvas[1] {
        for x in 0..canvas[0] {
            raster.set_pixel(
                x,
                y,
                [
                    ((x * 7 + y * 3) % 256) as u8,
                    ((x * 11 + 5) % 256) as u8,
                    (255 - (y * 9) % 256) as u8,
                    // A non-opaque alpha, so "RGB only" is a claim the
                    // assertion can fail on.
                    ((x + y) % 256) as u8,
                ],
            )?;
        }
    }
    let mut items = vec![
        overlay::fade_quad(fade_in_state().corners()?, 0),
        overlay::plane_quad(
            overlay::PlaneRect {
                x: -160,
                y: -120,
                width: 320,
                height: 240,
            },
            [PROBE_QUAD; 4],
            None,
            overlay::priority::PAUSE_DIM,
            1,
        ),
    ];
    overlay::submission_order(&mut items);

    assert_eq!(cpu_composite_tail(&items, &[]), 0);
    let composited = composite_on_cpu(&raster, &items, &placement, &[])?;

    // `plane_edge` puts the half-plane quad on exact pixel edges at this
    // canvas: x 160 * 16 * 576/640 / 16 * 32/576 = 8..24, y 120 * 16 *
    // 416/480 / 16 * 24/416 = 6..18. Stated here so the coverage below is
    // an independent expectation, not the same call.
    let rect = items
        .get(1)
        .ok_or_else(|| io::Error::other("no probe quad"))?
        .pixels(&placement);
    assert_eq!([rect.x0, rect.y0, rect.x1, rect.y1], [8.0, 6.0, 24.0, 18.0]);

    let blend = |cs: i32, cd: i32, alpha: i32| -> u8 {
        ((((cs - cd) * alpha) >> 7) + cd).clamp(0, 255) as u8
    };
    let fade_rgb = [0i32; 3];
    let quad_rgb = [0x80i32, 0x40, 0x20];
    for y in 0..canvas[1] {
        for x in 0..canvas[0] {
            let source = raster
                .pixel(x, y)
                .ok_or_else(|| io::Error::other("no source pixel"))?;
            let inside = (8..24).contains(&x) && (6..18).contains(&y);
            let mut expected = [0u8; 3];
            for (channel, slot) in expected.iter_mut().enumerate() {
                let destination = i32::from(source[channel]);
                let faded = blend(fade_rgb[channel], destination, 0x55);
                *slot = if inside {
                    blend(quad_rgb[channel], i32::from(faded), 0x60)
                } else {
                    faded
                };
            }

            assert_eq!(
                composited.pixel(x, y),
                Some([expected[0], expected[1], expected[2], source[3]]),
                "cpu composite at ({x}, {y})"
            );
            // And the oracle itself agrees, so the two are one rule.
            let oracle = overlay::composite_pixel(
                &items,
                &placement,
                [x, y],
                [source[0], source[1], source[2]],
                |_, _| None,
            )?;
            assert_eq!(oracle, expected, "oracle at ({x}, {y})");
        }
    }
    Ok(())
}

#[test]
fn the_cpu_split_is_a_suffix_and_needs_an_uploaded_atlas() -> io::Result<()> {
    let key = overlay::TextureKey { id: 1, revision: 0 };
    // A textured glyph at priority 50 is emitted *before* the fade at 10,
    // so the tail can only grow past it once its atlas is present.
    let glyph = overlay::glyph_quad(
        overlay::PlaneRect {
            x: -16,
            y: -16,
            width: 32,
            height: 32,
        },
        0x8080_8080,
        overlay::TextureRef {
            key,
            uv: [0.0, 0.0, 1.0, 1.0],
        },
        2,
    );
    let mut items = vec![
        overlay::fade_quad(fade_in_state().corners()?, 0),
        glyph.clone(),
    ];
    overlay::submission_order(&mut items);
    assert_eq!(items.first().map(|item| item.kind), Some(glyph.kind));

    assert_eq!(cpu_composite_tail(&items, &[]), 1);
    let atlas = overlay::OverlayImage {
        key,
        dimensions: [2, 2],
        pixels: vec![[255, 255, 255, 128]; 4].into(),
        sdf: None,
    };
    // With it, the whole list is the tail: both items are flat, so nothing
    // is reordered and the GS integer rule covers the glyph as well.
    assert_eq!(cpu_composite_tail(&items, std::slice::from_ref(&atlas)), 0);

    let gouraud = overlay::fade_quad([0x5500_0000, 0x5500_0001, 0x5500_0000, 0x5500_0000], 3);
    assert!(!gouraud.flat());
    assert_eq!(cpu_composite_tail(std::slice::from_ref(&gouraud), &[]), 1);

    let placement = overlay::Placement::draw_target([32, 24])?;
    let raster = Rgba8::filled(32, 24, [9, 10, 13, 255])?;
    assert!(composite_on_cpu(&raster, std::slice::from_ref(&glyph), &placement, &[]).is_err());
    // Given the atlas, it composites: a white texel at MODULATE 128 with
    // Cf = 0x80 is Cs = 128 and As = 128, so Cv = Cs exactly.
    let drawn = composite_on_cpu(
        &raster,
        std::slice::from_ref(&glyph),
        &placement,
        std::slice::from_ref(&atlas),
    )?;
    assert_eq!(drawn.pixel(16, 12), Some([255, 255, 255, 255]));
    // An empty list is the identity, so a frame with no flat item is
    // returned byte for byte.
    let untouched = composite_on_cpu(&raster, &[], &placement, &[])?;
    assert_eq!(untouched.pixels(), raster.pixels());
    Ok(())
}

#[test]
fn the_letterbox_is_a_named_viewer_policy_and_is_off_by_default() {
    use lycoris_render::view::{DisplayMode, ViewerPolicy};
    // The console comparison never letterboxes: the copy primitive writes
    // all 448 rows in both display modes, and the default policy is that.
    assert_eq!(ViewerPolicy::default(), ViewerPolicy::Anamorphic);
    for mode in [DisplayMode::FourThree, DisplayMode::SixteenNine] {
        assert_eq!(ViewerPolicy::default().display_buffer_rows(mode), [0, 448]);
    }
    assert_eq!(
        ViewerPolicy::Letterbox.display_buffer_rows(DisplayMode::SixteenNine),
        [56, 336]
    );
    // And the blit this module builds is the whole target over the whole
    // buffer at either display height, with no row band anywhere.
    for (display, interlaced) in [([640u32, 224u32], true), ([640, 448], false)] {
        let geometry = blit_geometry(&state(display, interlaced), CopyField::Zero);
        assert_eq!(geometry.source, [0, 0, 576, 416]);
        assert_eq!(geometry.destination, [0, 0, display[0], display[1]]);
    }
}

#[test]
fn the_screen_adjust_is_the_identity_at_the_savestates_own_configuration() {
    let scale = i32::from((256i32 - 0x80) as u8);
    let adjust = ScreenAdjustState {
        channels: [0x80; 3],
        gain: 0x80,
        products: [0x80u8; 3].map(|channel| ((scale * i32::from(channel)) >> 7) & 0xff),
    };
    assert_eq!(adjust.products, [128; 3]);
    assert_eq!(adjust.active(), 0);
    // A darkened channel would draw one, which the report then names.
    let darker = ScreenAdjustState {
        channels: [0x40, 0x80, 0x80],
        gain: 0x80,
        products: [0x40i32, 0x80, 0x80].map(|channel| ((scale * channel) >> 7) & 0xff),
    };
    assert_eq!(darker.products, [64, 128, 128]);
    assert_eq!(darker.active(), 1);
}

// --------------------------------------------------- the display option

#[test]
fn every_savestate_reports_its_own_display_option() -> io::Result<()> {
    let Some(root) = reference_root()? else {
        return Ok(());
    };
    let mut checked = 0;
    let mut wide = 0;
    for (stem, expected_mode) in [
        ("4x3", view::DisplayMode::FourThree),
        ("16x9", view::DisplayMode::SixteenNine),
    ] {
        let directory = root.join("display-options").join(stem);
        let memory = directory.join("eeMemory.bin");
        let aspect = read_camera_aspect(&directory.join("camera.json"))?;
        let option = display_option(&memory, aspect, stem)?;
        assert_eq!(option.mode, expected_mode, "{stem}");
        assert_eq!(
            option.config_byte,
            if expected_mode == view::DisplayMode::SixteenNine {
                0x03
            } else {
                0x01
            },
            "{stem} configuration byte"
        );
        assert_eq!(
            option.overlay_scale.to_bits(),
            option.mode.overlay_horizontal_scale().to_bits(),
            "{stem} overlay horizontal scale"
        );
        if option.mode == view::DisplayMode::SixteenNine {
            wide += 1;
            assert_eq!(option.overlay_scale.to_bits(), 0x3f3f_d9a1, "{stem}");
        } else {
            assert_eq!(option.overlay_scale.to_bits(), 1.0_f32.to_bits(), "{stem}");
        }
        checked += 1;
    }
    assert_eq!(checked, 2, "both display modes must be checked");
    assert_eq!(wide, 1, "exactly one savestate has the option set");
    println!("{checked} savestate(s) checked, {wide} in 16:9");
    Ok(())
}

fn read_camera_aspect(path: &Path) -> io::Result<f32> {
    let text = std::fs::read_to_string(path)?;
    let _: serde_json::Value = serde_json::from_str(&text).map_err(other)?;
    map_view::json_number(&text, "aspect_27c")
        .map(|value| value as f32)
        .filter(|value| value.is_finite() && *value > 0.0)
        .ok_or_else(|| other(format!("{} lacks a valid aspect_27c", path.display())))
}

#[test]
fn a_camera_that_disagrees_with_the_option_is_refused() -> io::Result<()> {
    let Some(root) = reference_root()? else {
        return Ok(());
    };
    let memory = root.join("display-options/4x3/eeMemory.bin");
    // The 4:3 state's own aspect is accepted, 2 ulp of chop and all.
    let good = display_option(&memory, f32::from_bits(0x3f84_1040), "4x3")?;
    assert_eq!(good.mode, view::DisplayMode::FourThree);
    // The 16:9 aspect on a 4:3 configuration byte is not.
    match display_option(&memory, f32::from_bits(0x3fb0_15a9), "4x3") {
        Ok(option) => Err(other(format!(
            "a 16:9 aspect under a 4:3 option must be refused, not accepted as {option:?}"
        ))),
        Err(error) => {
            assert!(
                error
                    .to_string()
                    .contains("console_display_option_mismatch"),
                "{error}"
            );
            Ok(())
        }
    }
}

#[test]
fn the_widescreen_squeeze_reaches_the_message_items_only() {
    let fade = overlay::fade_quad([0x8040_2010; 4], 0);
    assert_eq!(fade.space, overlay::Space::Plane);
    let rect = fade.rect;
    assert_eq!(
        view::overlay_wide_plane_rect(view::DisplayMode::FourThree, rect),
        rect
    );
    let squeezed = view::overlay_wide_plane_rect(view::DisplayMode::SixteenNine, rect);
    assert_ne!(squeezed, rect);
    assert_eq!(squeezed[1], rect[1]);
    assert_eq!(squeezed[3], rect[3]);
    // The fade is the item the comparison never squeezes: this module only
    // rewrites `message.items`.
    assert_eq!(
        squeezed[2],
        rect[2] * f64::from(view::OVERLAY_WIDE_HORIZONTAL_SCALE)
    );
}
