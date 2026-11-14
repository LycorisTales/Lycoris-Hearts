use super::{box_mip_chain, box_texel, mip_chain_fits};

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
fn a_size_that_disagrees_with_its_pixels_is_refused() {
    assert!(box_mip_chain([4, 4], &[[0; 4]; 3]).is_err());
}

#[test]
fn a_built_chain_fits_its_own_image_and_no_other() -> std::io::Result<()> {
    let pixels = vec![[10, 20, 30, 128]; 6 * 3];
    let chain = box_mip_chain([6, 3], &pixels)?;
    assert!(mip_chain_fits([6, 3], &chain));
    assert!(!mip_chain_fits([6, 4], &chain));
    assert!(!mip_chain_fits([6, 3], &chain[..chain.len() - 1]));
    assert!(mip_chain_fits([1, 1], &[]));
    Ok(())
}
