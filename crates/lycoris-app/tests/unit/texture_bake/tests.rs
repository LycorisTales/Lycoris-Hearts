use super::{Baker, OPAQUE, fill_hidden};
use crate::upscale::{Edge, tiling};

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
