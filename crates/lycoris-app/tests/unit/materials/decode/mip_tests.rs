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

#[test]
fn a_cache_file_reads_back_its_picture_and_the_chain_built_from_it() -> std::io::Result<()> {
    use super::{read_cache_file, write_cache_file};
    let pixels = (0..12u8 * 8)
        .map(|at| {
            [
                at,
                at.wrapping_mul(7),
                255 - at,
                if at % 5 == 0 { 0 } else { 128 },
            ]
        })
        .collect::<Vec<_>>();
    let folder = std::env::temp_dir().join(format!("lycoris-cache-test-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    let path = folder.join("picture.ltx");
    write_cache_file(&path, [12, 8], &pixels)?;
    let read = read_cache_file(&path);
    // A file cut short, or with bytes after its last level, is not a chain.
    let whole = std::fs::read(&path)?;
    std::fs::write(&path, &whole[..whole.len() - 1])?;
    let short = read_cache_file(&path);
    let mut long = whole;
    long.push(0);
    std::fs::write(&path, &long)?;
    let padded = read_cache_file(&path);
    std::fs::remove_dir_all(&folder)?;
    assert_eq!(
        read,
        Some(([12, 8], pixels.clone(), box_mip_chain([12, 8], &pixels)?))
    );
    assert_eq!(short, None);
    assert_eq!(padded, None);
    Ok(())
}

/// A 2x2 image, red on the left and blue on the right, and a 4x picture of
/// it whose outline bends: the top rows are red three texels further right.
fn bent() -> (Vec<[u8; 4]>, Vec<[u8; 4]>) {
    let (red, blue) = ([200, 0, 0, 128], [0, 0, 200, 128]);
    let small = vec![red, blue, red, blue];
    let big = (0..8 * 8)
        .map(|at| {
            let (x, y) = (at % 8, at / 8);
            if x < if y < 4 { 6 } else { 3 } {
                red
            } else {
                blue
            }
        })
        .collect();
    (small, big)
}

#[test]
fn a_palette_change_follows_the_upscaled_outline_not_the_texel_grid() {
    use super::carry_palette;
    let (small, big) = bent();
    // The live palette turns red green and leaves blue alone.
    let green = [0, 200, 0, 128];
    let live = vec![green, small[1], green, small[3]];
    let carried = carry_palette([8, 8], &big, [2, 2], &small, &live);
    for (at, (before, after)) in big.iter().zip(&carried).enumerate() {
        // Every red texel of the picture turned green, wherever the outline
        // put it; every blue one stayed.
        let expected = if *before == small[0] { green } else { *before };
        assert_eq!(*after, expected, "texel {at}");
    }
}

#[test]
fn an_unchanged_palette_and_a_mismatched_size_leave_the_picture_alone() {
    use super::carry_palette;
    let (small, big) = bent();
    assert_eq!(carry_palette([8, 8], &big, [2, 2], &small, &small), big);
    assert_eq!(
        carry_palette([8, 8], &big, [2, 2], &small, &small[..3]),
        big
    );
    // A change is added, not copied, and stops at the ends of the range.
    let mut detailed = big.clone();
    detailed[0] = [190, 20, 5, 128];
    let brighter = vec![[250, 100, 0, 100], small[1], small[2], small[3]];
    let carried = carry_palette([8, 8], &detailed, [2, 2], &small, &brighter);
    assert_eq!(carried[0], [240, 120, 5, 100]);
    assert_eq!(carried[1], [250, 100, 0, 100]);
}
