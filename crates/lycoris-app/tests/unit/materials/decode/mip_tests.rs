use super::{box_mip_chain, box_texel, mip_level_count};

#[test]
fn a_full_chain_halves_to_one_texel() {
    let levels = box_mip_chain([8, 4], &[[10, 20, 30, 128]; 32]).unwrap_or_else(|_| Vec::new());
    let sizes: Vec<(u32, u32)> = levels.iter().map(|l| (l.width, l.height)).collect();
    assert_eq!(sizes, vec![(4, 2), (2, 1), (1, 1)]);
    assert_eq!(mip_level_count([8, 4]), 4);
    for level in &levels {
        assert!(level.pixels.iter().all(|texel| *texel == [10, 20, 30, 128]));
    }
}

#[test]
fn a_one_texel_image_has_no_generated_level() {
    assert!(box_mip_chain([1, 1], &[[1, 2, 3, 4]]).is_ok_and(|levels| levels.is_empty()));
    assert_eq!(mip_level_count([1, 1]), 1);
}

#[test]
fn a_transparent_neighbour_does_not_darken_an_opaque_texel() {
    // Three transparent black texels beside one opaque white one: an
    // unweighted average would write (64,64,64) and darken the cutout edge.
    let block = [
        [255, 255, 255, 128],
        [0, 0, 0, 0],
        [0, 0, 0, 0],
        [0, 0, 0, 0],
    ];
    assert_eq!(box_texel(&block), [255, 255, 255, 32]);
}

#[test]
fn a_fully_transparent_block_keeps_its_colour_for_additive_sources() {
    let block = [
        [200, 100, 50, 0],
        [200, 100, 50, 0],
        [200, 100, 50, 0],
        [200, 100, 50, 0],
    ];
    assert_eq!(box_texel(&block), [200, 100, 50, 0]);
}

#[test]
fn the_chain_averages_a_checkerboard_to_its_mean() {
    let pixels = vec![
        [0, 0, 0, 128],
        [255, 255, 255, 128],
        [255, 255, 255, 128],
        [0, 0, 0, 128],
    ];
    let levels = box_mip_chain([2, 2], &pixels).unwrap_or_else(|_| Vec::new());
    assert_eq!(levels.len(), 1);
    assert_eq!(levels[0].pixels, vec![[128, 128, 128, 128]]);
}

#[test]
fn a_size_that_disagrees_with_its_pixels_is_refused() {
    assert!(box_mip_chain([4, 4], &[[0; 4]; 3]).is_err());
}
