use super::{Baker, OPAQUE, fill_hidden, keep_soft_alpha};
use crate::upscale::{Edge, SCALE, tiling};

/// The bilinear enlargement of `alpha`, clamped at the ends.
fn enlarged(dimensions: [u32; 2], alpha: &[f32]) -> Vec<f32> {
    let (width, height) = (dimensions[0] as usize, dimensions[1] as usize);
    let scale = SCALE as usize;
    let at = |position: f32, length: usize| {
        let first = position.floor();
        let clamp = |v: f32| (v.max(0.0) as usize).min(length - 1);
        (clamp(first), clamp(first + 1.0), position - first)
    };
    let mut out = Vec::new();
    for y in 0..height * scale {
        let (y0, y1, b) = at((y as f32 + 0.5) / scale as f32 - 0.5, height);
        for x in 0..width * scale {
            let (x0, x1, a) = at((x as f32 + 0.5) / scale as f32 - 0.5, width);
            out.push(
                alpha[y0 * width + x0] * (1.0 - a) * (1.0 - b)
                    + alpha[y0 * width + x1] * a * (1.0 - b)
                    + alpha[y1 * width + x0] * (1.0 - a) * b
                    + alpha[y1 * width + x1] * a * b,
            );
        }
    }
    out
}

#[test]
fn a_gentle_fade_is_enlarged_as_the_disc_has_it_whatever_the_upscaler_drew() {
    // Alpha falling 16 of 240 per column: every step is small.
    let dimensions = [16, 4];
    let alpha: Vec<f32> = (0..64).map(|at| (240 - (at % 16) * 16) as f32).collect();
    let mut big = vec![255.0; 64 * 16];
    keep_soft_alpha(dimensions, &alpha, [Edge::Clamp; 2], &mut big);
    let expected = enlarged(dimensions, &alpha);
    for (at, (got, want)) in big.iter().zip(&expected).enumerate() {
        assert!(
            (got - want).abs() < 0.01,
            "texel {at}: {got} against {want}"
        );
    }
}

#[test]
fn a_hard_step_keeps_the_upscalers_edge_and_a_middling_one_mixes() {
    // Clear on the left, solid on the right, a middling texel far off.
    let dimensions = [8, 8];
    let mut alpha = vec![0.0f32; 64];
    for at in 0..64 {
        if at % 8 >= 4 {
            alpha[at] = 200.0;
        }
    }
    alpha[63] = 100.0;
    let drawn: Vec<f32> = (0..64 * 16).map(|at| (at % 7) as f32 * 30.0).collect();
    let mut big = drawn.clone();
    keep_soft_alpha(dimensions, &alpha, [Edge::Clamp; 2], &mut big);
    // Across the step (columns 3 to 4 of the original, 14 to 17 upscaled)
    // the four texels around each upscaled one span the whole range: kept.
    for y in 0..20 {
        for x in 14..18 {
            let at = y * 32 + x;
            assert_eq!(big[at], drawn[at], "texel ({x}, {y})");
        }
    }
    // Inside either side nothing changes, so the enlargement stands.
    let expected = enlarged(dimensions, &alpha);
    assert!((big[4 * 32 + 2] - expected[4 * 32 + 2]).abs() < 0.01);
    // Between the middling texel and the solid one beside it the step is
    // half the range: half of each.
    let at = 31 * 32 + 27;
    let half = 0.5 * drawn[at] + 0.5 * expected[at];
    assert!((big[at] - half).abs() < 0.01, "{} against {half}", big[at]);
}

#[test]
fn a_soft_layer_bakes_to_the_disc_fade_not_a_sharpened_one() -> std::io::Result<()> {
    let Some(baker) = baker()? else {
        return Ok(());
    };
    // A white disc whose alpha fades out over many texels, as a haze does.
    let (size, centre) = (32usize, 15.5f32);
    let pixels: Vec<[u8; 4]> = (0..size * size)
        .map(|at| {
            let (x, y) = ((at % size) as f32 - centre, (at / size) as f32 - centre);
            let fade = (1.0 - (x * x + y * y).sqrt() / 14.0).clamp(0.0, 1.0);
            [255, 255, 255, (fade * f32::from(OPAQUE)).round() as u8]
        })
        .collect();
    let big = baker.bake([32, 32], &pixels)?;
    let grey: Vec<f32> = pixels.iter().map(|p| f32::from(p[3]) * 2.0).collect();
    let expected = enlarged([32, 32], &grey);
    let worst = big
        .iter()
        .zip(&expected)
        .map(|(texel, want)| (f32::from(texel[3]) * 2.0 - want).abs())
        .fold(0.0, f32::max);
    // Stored alpha is half the grey scale, so one step of it is two.
    assert!(worst <= 2.0, "furthest from the disc's fade: {worst}");
    Ok(())
}

#[test]
fn hidden_texels_take_the_nearest_visible_colour_and_visible_ones_keep_theirs() {
    // One visible red texel in a 5x5 picture of hidden green.
    let mut pixels = vec![[0, 255, 0, 0]; 25];
    pixels[12] = [200, 10, 20, OPAQUE];
    let filled = fill_hidden([5, 5], &pixels);
    assert!(filled.iter().all(|pixel| *pixel == [200, 10, 20]));
    // Two visible colours: each hidden texel lands between them, and the
    // visible ones are untouched.
    let mut pixels = vec![[9, 9, 9, 0]; 9];
    pixels[0] = [100, 0, 0, OPAQUE];
    pixels[8] = [200, 0, 0, 1];
    let filled = fill_hidden([3, 3], &pixels);
    assert_eq!((filled[0], filled[8]), ([100, 0, 0], [200, 0, 0]));
    assert!(filled.iter().all(|pixel| (100..=200).contains(&pixel[0])));
    // Nothing visible: nothing changes.
    assert_eq!(fill_hidden([2, 1], &[[1, 2, 3, 0]; 2]), [[1, 2, 3]; 2]);
}

#[test]
fn a_picture_whose_edges_meet_tiles_and_one_whose_edges_differ_does_not() {
    // A ramp across the columns: the left and right edges are far apart, the
    // top and bottom rows are identical.
    let ramp: Vec<[u8; 3]> = (0..8 * 8).map(|at| [(at % 8 * 30) as u8, 0, 0]).collect();
    assert_eq!(tiling([8, 8], &ramp), [Edge::Clamp, Edge::Wrap]);
    assert_eq!(
        tiling([8, 8], &[[40, 50, 60]; 64]),
        [Edge::Wrap, Edge::Wrap]
    );
    assert_eq!(tiling([2, 2], &[[0, 0, 0]; 4]), [Edge::Clamp, Edge::Clamp]);
}

fn baker() -> std::io::Result<Option<Baker>> {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()));
    let Ok(adapter) = adapter else {
        return Ok(None);
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))
        .map_err(std::io::Error::other)?;
    Baker::new(&device, &queue).map(Some)
}

#[test]
fn a_solid_image_keeps_its_stored_alpha_texel_for_texel() -> std::io::Result<()> {
    let Some(baker) = baker()? else {
        return Ok(());
    };
    // Over-bright alpha above 0x80 is kept exactly, not rescaled.
    let pixels: Vec<[u8; 4]> = (0..6 * 4)
        .map(|at| [at as u8 * 9, 80, 40, if at % 2 == 0 { 0x80 } else { 0xa0 }])
        .collect();
    let big = baker.bake([6, 4], &pixels)?;
    assert_eq!(big.len(), 24 * 16);
    for (at, pixel) in big.iter().enumerate() {
        let source = (at / 24 / 4) * 6 + (at % 24) / 4;
        assert_eq!(pixel[3], pixels[source][3]);
    }
    Ok(())
}

#[test]
fn alpha_above_opaque_survives_in_an_image_with_transparency() -> std::io::Result<()> {
    let Some(baker) = baker()? else {
        return Ok(());
    };
    // A soft image: hidden at the left, over-bright (0xf0) at the right.
    let soft: Vec<[u8; 4]> = (0..16 * 16)
        .map(|at| [90, 120, 60, (at % 16 * 16) as u8])
        .collect();
    let big = baker.bake([16, 16], &soft)?;
    let (left, right) = (big[32 * 64 + 1][3], big[32 * 64 + 62][3]);
    assert!(left < 0x10, "left {left:#x}");
    assert!(right > 0xe0, "right {right:#x}");
    // A cut-out between hidden and over-bright keeps both ends.
    let cut: Vec<[u8; 4]> = (0..16 * 16)
        .map(|at| [90, 120, 60, if at % 16 < 8 { 0 } else { 0xff }])
        .collect();
    let big = baker.bake([16, 16], &cut)?;
    assert_eq!((big[32 * 64 + 4][3], big[32 * 64 + 60][3]), (0, 0xff));
    Ok(())
}

#[test]
fn a_cut_out_stays_hard_edged_and_its_hidden_colour_does_not_leak() -> std::io::Result<()> {
    let Some(baker) = baker()? else {
        return Ok(());
    };
    // A visible green block in the middle of hidden magenta.
    let pixels: Vec<[u8; 4]> = (0..16 * 16)
        .map(|at| {
            let (x, y) = (at % 16, at / 16);
            if (4..12).contains(&x) && (4..12).contains(&y) {
                [40, 200, 60, OPAQUE]
            } else {
                [255, 0, 255, 0]
            }
        })
        .collect();
    let big = baker.bake([16, 16], &pixels)?;
    let at = |x: usize, y: usize| big[y * 64 + x];
    // Deep inside and far outside the block the alpha is at its two ends.
    assert_eq!(at(32, 32)[3], OPAQUE);
    assert_eq!(at(2, 2)[3], 0);
    // Almost every texel is at one end: the edge is a thin line.
    let between = big.iter().filter(|p| p[3] != 0 && p[3] != OPAQUE).count();
    assert!(between * 20 < big.len(), "{between} of {} soft", big.len());
    // No magenta anywhere: the hidden colour was filled with green first.
    assert!(
        big.iter().all(|p| p[0] < 120 && p[2] < 140),
        "magenta leaked"
    );
    Ok(())
}
