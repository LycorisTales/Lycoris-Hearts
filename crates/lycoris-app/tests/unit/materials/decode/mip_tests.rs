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
    use super::{Follows, carry_palette};
    let (small, big) = bent();
    // The live palette turns red green and leaves blue alone.
    let green = [0, 200, 0, 128];
    let live = vec![green, small[1], green, small[3]];
    let carried = carry_palette([8, 8], &big, [2, 2], &small, &live, &Follows::new());
    for (at, (before, after)) in big.iter().zip(&carried).enumerate() {
        // Every red texel of the picture turned green, wherever the outline
        // put it; every blue one stayed.
        let expected = if *before == small[0] { green } else { *before };
        assert_eq!(*after, expected, "texel {at}");
    }
}

#[test]
fn an_unchanged_palette_and_a_mismatched_size_leave_the_picture_alone() {
    use super::{Follows, carry_palette};
    let (small, big) = bent();
    // Neither works out which texel each one follows: nothing is kept.
    let follows = Follows::new();
    assert_eq!(
        carry_palette([8, 8], &big, [2, 2], &small, &small, &follows),
        big
    );
    assert_eq!(
        carry_palette([8, 8], &big, [2, 2], &small, &small[..3], &follows),
        big
    );
    assert!(follows.get().is_none());
    // A change is added, not copied, and stops at the ends of the range.
    let mut detailed = big.clone();
    detailed[0] = [190, 20, 5, 128];
    let brighter = vec![[250, 100, 0, 100], small[1], small[2], small[3]];
    let carried = carry_palette([8, 8], &detailed, [2, 2], &small, &brighter, &follows);
    assert!(follows.get().is_some());
    assert_eq!(carried[0], [240, 120, 5, 100]);
    assert_eq!(carried[1], [250, 100, 0, 100]);
}

/// The carry as one loop over every texel, deciding and applying together:
/// what the split, threaded carry must reproduce exactly.
fn carry_in_one_loop(
    big_dimensions: [u32; 2],
    big: &[[u8; 4]],
    dimensions: [u32; 2],
    default: &[[u8; 4]],
    live: &[[u8; 4]],
) -> Vec<[u8; 4]> {
    let (width, height) = (dimensions[0] as usize, dimensions[1] as usize);
    let scale = (big_dimensions[0] / dimensions[0].max(1)) as usize;
    if default == live
        || scale == 0
        || default.len() != width * height
        || live.len() != default.len()
        || big.len() != default.len() * scale * scale
    {
        return big.to_vec();
    }
    let between = |at: usize, length: usize| {
        let twice = 2 * at as isize + 1 - scale as isize;
        let first = twice.div_euclid(2 * scale as isize);
        let second = twice.rem_euclid(2 * scale as isize) as f32 / (2 * scale) as f32;
        let clamp = |value: isize| value.clamp(0, length as isize - 1) as usize;
        (clamp(first), clamp(first + 1), second)
    };
    let mut out = Vec::with_capacity(big.len());
    for y in 0..height * scale {
        let (y0, y1, down) = between(y, height);
        for x in 0..width * scale {
            let (x0, x1, right) = between(x, width);
            let texel = big[y * width * scale + x];
            let candidates = [
                (y0 * width + x0, (1.0 - right) * (1.0 - down)),
                (y0 * width + x1, right * (1.0 - down)),
                (y1 * width + x0, (1.0 - right) * down),
                (y1 * width + x1, right * down),
            ];
            let weights = candidates.map(|(source, place)| {
                let apart: u32 = texel
                    .iter()
                    .zip(default[source])
                    .map(|(a, b)| u32::from(a.abs_diff(b)))
                    .sum();
                place * (-(apart as f32) / 16.0).exp()
            });
            // Shares out of 255 adding to 255; the largest takes the rest.
            let total: f32 = weights.iter().sum();
            let largest = (0..4)
                .max_by(|a, b| weights[*a].total_cmp(&weights[*b]))
                .unwrap_or(0);
            let mut shares = [0i32; 4];
            if total > f32::MIN_POSITIVE {
                for (share, weight) in shares.iter_mut().zip(weights) {
                    *share = (weight / total * 255.0).round() as i32;
                }
            }
            shares[largest] += 255 - shares.iter().sum::<i32>();
            let mut carried = texel;
            if candidates
                .iter()
                .any(|(source, _)| default[*source] != live[*source])
            {
                for lane in 0..4 {
                    let change: i32 = candidates
                        .iter()
                        .zip(shares)
                        .map(|((source, _), share)| {
                            share
                                * (i32::from(live[*source][lane])
                                    - i32::from(default[*source][lane]))
                        })
                        .sum();
                    let change = (2 * change + change.signum() * 255) / 510;
                    carried[lane] = (i32::from(texel[lane]) + change).clamp(0, 255) as u8;
                }
            }
            out.push(carried);
        }
    }
    out
}

#[test]
fn a_palette_change_on_even_skin_fades_across_one_texel_as_the_gs_draws_it() {
    use super::{Follows, carry_palette};
    // A cheek: one texel of a row of even skin turns red under the live
    // palette. The authored picture has no outline there.
    let skin = [220, 180, 160, 128];
    let red = [240, 100, 100, 128];
    let small = vec![skin; 4];
    let mut live = small.clone();
    live[1] = red;
    let big = vec![skin; 16 * 4];
    let carried = carry_palette([16, 4], &big, [4, 1], &small, &live, &Follows::new());
    // Every row of the picture is the same; read the first.
    let reds: Vec<u8> = carried[..16].iter().map(|texel| texel[0]).collect();
    assert!(carried.chunks(16).all(|row| row == &carried[..16]));
    // Texel 1's own span is fully red at its centre; the change falls off
    // linearly over one original texel on each side, as bilinear sampling
    // of the disc's image does, and is gone two texels away.
    let expected: Vec<u8> = (0..16)
        .map(|at| {
            let position = (at as f32 + 0.5) / 4.0 - 0.5;
            let weight = (1.0 - (position - 1.0).abs()).max(0.0);
            (220.0 + 20.0 * weight).round() as u8
        })
        .collect();
    for (at, (got, want)) in reds.iter().zip(&expected).enumerate() {
        assert!(got.abs_diff(*want) <= 1, "texel {at}: {got} against {want}");
    }
    assert!(reds[0] == 220 && reds[15] == 220, "{reds:?}");
    assert!(reds[3] > 220 && reds[8] > 220 && reds[3] < 240, "{reds:?}");
}

#[test]
fn the_split_carry_gives_the_one_loop_carry_texel_for_texel() {
    use super::{Follows, carry_palette};
    // A fixed pseudo-random stream; few distinct colours, so ties and equal
    // neighbours are common.
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let mut next = move |levels: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        ((state >> 24) % levels) as u8
    };
    // Sizes below and above the point where the carry goes to threads, not
    // square, and at two scales.
    for (dimensions, scale) in [
        ([3u32, 5u32], 4u32),
        ([64, 64], 4),
        ([96, 40], 4),
        ([200, 130], 4),
        ([130, 70], 2),
    ] {
        let count = (dimensions[0] * dimensions[1]) as usize;
        let big_dimensions = dimensions.map(|side| side * scale);
        let big_count = count * (scale * scale) as usize;
        let mut colour = |levels: u64| -> [u8; 4] { std::array::from_fn(|_| next(levels) * 31) };
        let default: Vec<[u8; 4]> = (0..count).map(|_| colour(5)).collect();
        let mut live = Vec::with_capacity(count);
        for texel in &default {
            let keep = colour(3)[0] == 0;
            live.push(if keep { *texel } else { colour(7) });
        }
        let big: Vec<[u8; 4]> = (0..big_count).map(|_| colour(6)).collect();
        let expected = carry_in_one_loop(big_dimensions, &big, dimensions, &default, &live);
        let follows = Follows::new();
        assert_eq!(
            carry_palette(big_dimensions, &big, dimensions, &default, &live, &follows),
            expected,
            "{dimensions:?} x{scale}"
        );
        // The choice of texel is reused across palettes: a second palette
        // over the kept choices matches too.
        assert!(follows.get().is_some());
        let other: Vec<[u8; 4]> = (0..count).map(|_| colour(9)).collect();
        assert_eq!(
            carry_palette(big_dimensions, &big, dimensions, &default, &other, &follows),
            carry_in_one_loop(big_dimensions, &big, dimensions, &default, &other),
            "{dimensions:?} x{scale}, second palette"
        );
    }
}
