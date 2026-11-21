use super::{Model, SCALE, Upscaler, half};

/// A small picture with a hard edge, a gradient and noise.
fn picture(width: u32, height: u32) -> Vec<[u8; 3]> {
    let mut state = 0x2468_ace1u32;
    (0..width * height)
        .map(|at| {
            let (x, y) = (at % width, at / width);
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (state >> 28) as u8;
            if x < width / 2 {
                [200 + noise, (y * 20) as u8, 40]
            } else {
                [30, 60 + noise, (x * 25) as u8]
            }
        })
        .collect()
}

#[test]
fn sixteen_bit_floats_convert_exactly() {
    assert_eq!(half(0x0000), 0.0);
    assert_eq!(half(0x3c00), 1.0);
    assert_eq!(half(0xc000), -2.0);
    assert_eq!(half(0x3555), 0.333_251_95);
    assert_eq!(half(0x0001), 2f32.powi(-24));
    assert_eq!(half(0x7c00), f32::INFINITY);
}

#[test]
fn the_built_in_model_parses_and_a_cut_or_padded_file_does_not() -> std::io::Result<()> {
    let model = Model::built_in()?;
    assert_eq!(model.layers.len(), 18);
    assert_eq!((model.layers[0].inputs, model.layers[0].outputs), (3, 64));
    assert_eq!(
        (model.layers[17].inputs, model.layers[17].outputs),
        (64, 48)
    );
    assert!(model.layers[17].slopes.is_none());
    let bytes = super::BUILT_IN;
    assert!(Model::parse(&bytes[..bytes.len() - 4]).is_err());
    let mut padded = bytes.to_vec();
    padded.extend([0; 4]);
    assert!(Model::parse(&padded).is_err());
    Ok(())
}

#[test]
fn a_flat_picture_comes_back_four_times_the_size_and_nearly_flat() -> std::io::Result<()> {
    let model = Model::built_in()?;
    let out = model.run_cpu([6, 5], &[[120, 80, 40]; 30])?;
    assert_eq!(out.len(), 30 * (SCALE * SCALE) as usize);
    // The middle of a flat picture stays its colour; the network only adds
    // detail where there is some.
    let middle = out[(2 * 4 + 2) * 24 + 3 * 4];
    for (lane, flat) in middle.iter().zip([120u8, 80, 40]) {
        assert!(lane.abs_diff(flat) <= 3, "{middle:?}");
    }
    Ok(())
}

#[test]
fn the_device_runs_the_same_arithmetic_as_the_plain_loops() -> std::io::Result<()> {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()));
    let Ok(adapter) = adapter else {
        return Ok(());
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))
        .map_err(std::io::Error::other)?;
    let model = Model::built_in()?;
    let (width, height) = (11, 9);
    let rgb = picture(width, height);
    let expected = model.run_cpu([width, height], &rgb)?;
    let observed = Upscaler::new(&device, &queue, &model).upscale([width, height], &rgb)?;
    assert_eq!(observed.len(), expected.len());
    // The two sum in different orders, so a lane may land one step apart.
    let worst = observed
        .iter()
        .zip(&expected)
        .flat_map(|(a, b)| a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)))
        .max();
    assert!(worst <= Some(1), "worst lane difference {worst:?}");
    Ok(())
}

#[test]
fn a_picture_run_in_many_small_pieces_comes_out_the_same() -> std::io::Result<()> {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()));
    let Ok(adapter) = adapter else {
        return Ok(());
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))
        .map_err(std::io::Error::other)?;
    let upscaler = Upscaler::new(&device, &queue, &Model::built_in()?);
    // Taller than two work groups, so the smallest band splits it in three.
    let rgb = picture(21, 40);
    let whole = upscaler.upscale([21, 40], &rgb)?;
    let pieces = upscaler.upscale_banded([21, 40], &rgb, 1)?;
    assert_eq!(whole, pieces);
    Ok(())
}

#[test]
fn every_sixteen_bit_float_survives_the_round_trip_and_ties_round_to_even() {
    for bits in 0..=u16::MAX {
        if super::half(bits).is_nan() {
            continue;
        }
        assert_eq!(super::to_half(super::half(bits)), bits, "{bits:#06x}");
    }
    // Halfway between 1.0 and its neighbour rounds to the even one, 1.0;
    // just past it rounds up; past the range is infinity.
    assert_eq!(super::to_half(1.0 + 2f32.powi(-11)), 0x3c00);
    assert_eq!(
        super::to_half(1.0 + 2f32.powi(-11) + 2f32.powi(-20)),
        0x3c01
    );
    assert_eq!(super::to_half(1.0e6), 0x7c00);
    assert_eq!(super::to_half(-1.0e-9), 0x8000);
}

#[test]
fn the_device_matches_the_plain_loops_in_sixteen_bit_floats_too() -> std::io::Result<()> {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()));
    let Ok(adapter) = adapter else {
        return Ok(());
    };
    if !adapter.features().contains(wgpu::Features::SHADER_F16) {
        return Ok(());
    }
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: wgpu::Features::SHADER_F16,
        ..Default::default()
    }))
    .map_err(std::io::Error::other)?;
    let model = Model::built_in()?;
    let rgb = picture(11, 9);
    let expected = model.run_cpu([11, 9], &rgb)?;
    let observed = Upscaler::new(&device, &queue, &model).upscale([11, 9], &rgb)?;
    // Sixteen-bit sums drift a little further from the 32-bit reference.
    let worst = observed
        .iter()
        .zip(&expected)
        .flat_map(|(a, b)| a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)))
        .max();
    assert!(worst <= Some(3), "worst lane difference {worst:?}");
    Ok(())
}
