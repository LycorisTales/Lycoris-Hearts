use super::*;
use lycoris_engine::{animation_colour::ColourObjectId, lens_flare::FlareStreak};
use lycoris_formats::lens_flare::{Element, LensFlare};
use std::sync::Arc;

/// A pinhole on +z: GS x = 2048 + 256 x / z, z_gs = 1e6 / z.
fn camera() -> FlareCamera {
    FlareCamera {
        projection: [
            [256.0, 0.0, 2048.0, 0.0],
            [0.0, 256.0, 2048.0, 0.0],
            [0.0, 0.0, 0.0, 1.0e6],
            [0.0, 0.0, 1.0, 0.0],
        ],
        position: [0.0; 3],
        axis: [0.0, 0.0, 500.0],
        window: [1728.0, 1824.0, 2368.0, 2272.0],
        canvas: [1728.0, 1824.0, 2368.0, 2272.0],
        scale_278: 512.0,
        roll: 0.0,
        screen: [640, 448],
    }
}

fn presentation(
    elements: Vec<Element>,
    wash: bool,
    streaks: Vec<Option<FlareLayout>>,
) -> LensFlarePresentation {
    LensFlarePresentation {
        id: ColourObjectId {
            tree_offset: 0,
            node: 1,
        },
        definition: Arc::new(LensFlare {
            colour: 0x00FF_FFFF,
            intensity: 1.0,
            flag_23c: false,
            screen_wash: wash,
            elements,
        }),
        streaks: streaks.into(),
        coverage: None,
    }
}

fn light(position: [f32; 3]) -> FlareLight {
    FlareLight {
        position,
        colour: 0x00FF_FFFF,
        intensity: 1.0,
    }
}

fn circle_element() -> Element {
    Element {
        position: 0.0,
        alpha: 0.5,
        shape: Shape::Circle {
            colours: [0x00FF_FFFF, 0x0080_8080, 0x0040_4040, 0x0020_2020],
            radius: 10.0,
            inner_width: 5.0,
            outer_width: 5.0,
        },
    }
}

#[test]
fn colour_helpers_use_the_reciprocal_multiply_and_unsigned_conversions() {
    assert_eq!(modulate(0x00FF_FFFF, 0x00FF_FFFF), 0x00FF_FFFF);
    assert_eq!(modulate(0x0000_0080, 0x0000_0080), 0x40);
    assert_eq!(modulate(0x0001_0203, 0x0000_0000), 0);
    assert_eq!(light_colour([1.0, 0.5, 0.0]), 0x0000_7FFF);
    // Two hundred percent spills into the next lane, as the ORs do.
    assert_eq!(light_colour([2.0, 0.0, 0.0]), 0x1FE);
}

#[test]
fn a_centred_circle_ghost_is_a_fan_and_two_strips_at_full_intensity() -> io::Result<()> {
    let flare = presentation(vec![circle_element()], false, vec![None]);
    // 1/1024 is exact, so the projection lands on whole pixels.
    let frame = prepare(&camera(), light([0.0, 0.0, 1024.0]), &flare, Some(1.0))?;
    assert_eq!(
        frame.query,
        Some(CoverageQuery {
            x: 320,
            y: 224,
            z: 976
        })
    );
    // S = 1, so n = trunc(0.2 * 15) + 9 = 12: 11 fan triangles, 22 per strip.
    assert_eq!(frame.triangles.len(), 11 * 5);
    let centre = frame.triangles[0][0];
    assert_eq!((centre.x, centre.y), (2048 * 16, 2048 * 16));
    // Normalize3 rounds toward zero, so cos^4 sits just under one and
    // 128 * I * 0.5 truncates to 63.
    assert_eq!(centre.rgba, 0x3FFF_FFFF);
    // The first rim vertex sits at the roll angle, ten pixels right.
    let rim = frame.triangles[0][1];
    assert_eq!((rim.x, rim.y), (2058 * 16, 2048 * 16));
    assert_eq!(rim.rgba, 0x3F80_8080);
    // The outer strip ends at alpha zero.
    assert_eq!(frame.triangles.last().unwrap()[2].rgba >> 24, 0);
    Ok(())
}

#[test]
fn behind_the_camera_writes_no_query_and_coverage_scales_to_nothing() -> io::Result<()> {
    let flare = presentation(vec![circle_element()], false, vec![None]);
    let behind = prepare(&camera(), light([0.0, 0.0, -10.0]), &flare, Some(1.0))?;
    assert_eq!(behind, FlareFrame::default());
    let covered = prepare(&camera(), light([0.0, 0.0, 1000.0]), &flare, Some(0.0))?;
    assert!(covered.query.is_some());
    assert!(covered.triangles.is_empty());
    Ok(())
}

#[test]
fn the_edge_fade_removes_a_light_250_pixels_outside() -> io::Result<()> {
    let flare = presentation(vec![circle_element()], false, vec![None]);
    // x = 2048 + 256 * 2.2 = 2611.2, 243.2 px right of the window.
    let near = prepare(&camera(), light([2.2, 0.0, 1.0]), &flare, None)?;
    assert!(near.query.is_none());
    let far = prepare(&camera(), light([2.3, 0.0, 1.0]), &flare, None)?;
    assert!(far.triangles.is_empty());
    Ok(())
}

#[test]
fn the_screen_wash_covers_the_screen_in_64_pixel_sprites() -> io::Result<()> {
    let flare = presentation(Vec::new(), true, Vec::new());
    let frame = prepare(&camera(), light([0.0, 0.0, 1024.0]), &flare, Some(1.0))?;
    assert_eq!(frame.triangles.len(), 20);
    let first = frame.triangles[0];
    assert_eq!((first[0].x, first[0].y), (1728 * 16, 1824 * 16));
    assert_eq!((first[2].x, first[2].y), (1728 * 16, 2272 * 16));
    // cos^16 just under one: (cos^16 - 0.5) * coverage truncates to 63.
    assert_eq!(first[0].rgba, 0x3FFF_FFFF);
    let last = frame.triangles[19];
    assert_eq!(last[1].x, 2368 * 16);
    Ok(())
}

#[test]
fn a_fit_canvas_fades_and_washes_at_its_own_edge_with_retail_sized_elements() -> io::Result<()> {
    let flare = presentation(vec![circle_element()], false, vec![None]);
    // 1000 GS pixels wide about 2048; the retail window stays 1728..2368.
    let wide = FlareCamera {
        canvas: [1548.0, 1824.0, 2548.0, 2272.0],
        ..camera()
    };
    // x = 2048 + 256 * 1.5 = 2432: 64 px right of the window, a fade larger
    // than its cos^4 (about 0.09), but inside the canvas.
    let side = light([1536.0, 0.0, 1024.0]);
    assert!(prepare(&camera(), side, &flare, None)?.triangles.is_empty());
    let frame = prepare(&wide, side, &flare, Some(1.0))?;
    assert_eq!(
        frame.query.map(|query| (query.x, query.y)),
        Some((884, 224))
    );
    // The rim is still ten GS pixels out.
    let rim = frame.triangles[0][1];
    assert_eq!((rim.x, rim.y), (2442 * 16, 2048 * 16));
    // The wash covers the canvas in whole 64-pixel strips.
    assert_eq!(wash_screen(wide.window, wide.canvas), [1024, 448]);
    assert_eq!(wash_screen(wide.window, wide.window), [640, 448]);
    Ok(())
}

#[test]
fn streak_loops_stop_at_the_tags_streak_count() -> io::Result<()> {
    let shape = FlareShape {
        centre: 0x00FF_FFFF,
        edge: 0x0080_8080,
        streaks: 2,
        rays: 2,
        length: [20.0, 20.0],
        width: [2.0, 2.0],
        length_jitter: 0.0,
        width_jitter: 0.0,
        step: 0.1,
    };
    let streak = FlareStreak {
        angle: 0.0,
        lengths: [20.0; 8],
        widths: [2.0; 8],
    };
    let layout = FlareLayout {
        streaks: vec![
            streak,
            FlareStreak {
                angle: 1.5,
                ..streak
            },
        ],
        extent: 20.0,
    };
    let element = Element {
        position: 0.0,
        alpha: 1.0,
        shape: Shape::Flare(shape),
    };
    let flare = presentation(vec![element], false, vec![Some(layout)]);
    let frame = prepare(&camera(), light([0.0, 0.0, 1024.0]), &flare, None)?;
    // NLOOP 2: the first streak's two rays, two triangles each.
    assert_eq!(frame.triangles.len(), 4);
    let [centre, first, second] = frame.triangles[0];
    assert_eq!(centre.rgba, 0x7FFF_FFFF);
    assert_eq!(first.rgba, 0x7F80_8080);
    assert_eq!(second.rgba, 0x7F80_8080);
    let tip = frame.triangles[1][2];
    assert_eq!(tip.rgba, 0x0080_8080);
    // Size S * (0.5 + 0.5 I) = 1: the tip is 20 px out at half a step.
    let expected = add(2048.0, mul(20.0, sincos(0.05)?[0]));
    assert_eq!(tip.x, coordinate(expected));
    // The second ray's first side point is the first ray's second.
    assert_eq!(frame.triangles[2][1], second);
    Ok(())
}

#[test]
fn the_investigator_counts_the_previous_readback_after_its_first_run() {
    let mut investigator = CoverageInvestigator::default();
    investigator.query = CoverageQuery {
        x: 4,
        y: 100,
        z: 50,
    };
    assert_eq!(investigator.window(), [0, 92]);
    let mut buffer = [100u32; 256];
    buffer[..64].fill(10);
    investigator.run(Some(&buffer));
    assert_eq!(investigator.coverage, 0.0);
    investigator.run(Some(&buffer));
    assert_eq!(investigator.coverage, 0.25);
}
