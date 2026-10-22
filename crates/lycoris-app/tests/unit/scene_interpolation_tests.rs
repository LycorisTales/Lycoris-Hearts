//! GPU oracle for the GS's independent colour and texture interpolation.

fn sphere_stq(point: [f32; 3], normal: [f32; 3], eye: [f32; 3]) -> [f32; 3] {
    let unit = |value: [f32; 3]| {
        let length = value.iter().map(|lane| lane * lane).sum::<f32>().sqrt();
        value.map(|lane| lane / length.max(1.0e-12))
    };
    let n = unit(normal);
    let w = unit(std::array::from_fn(|lane| eye[lane] - point[lane]));
    let dot = n.iter().zip(w).map(|(a, b)| a * b).sum::<f32>();
    let r: [f32; 3] = std::array::from_fn(|lane| 2.0 * dot * n[lane] - w[lane]);
    let q = (8.0 * (1.0 - r[1])).max(1.0e-12).sqrt();
    [r[0] + 0.5 * q, r[2] + 0.5 * q, q]
}

fn sphere_uv(point: [f32; 3], normal: [f32; 3], eye: [f32; 3]) -> [f32; 2] {
    let [s, t, q] = sphere_stq(point, normal, eye);
    [s / q, t / q]
}

/// Actual pass-B UVs decoded from `references/ethqueen.p2s`'s retained GIF
/// path-1 ring. Positions/normals are Queen idle 1.25 with the independently
/// solved +42.561-degree root heading; batch offsets name the native source.
#[test]
fn selector_8_matches_retained_ethereal_queen_gif_vertices() {
    let eye = [0.0, -147.629_04, -400.0];
    let samples = [
        // GIF batch 0x14826, record 0, vertex 0.
        (
            [-57.592_59, -212.702_85, -6.330_234_5],
            [0.043_951_51, 0.028_292_911, 0.998_632_9],
            [0.427_017_33, 0.195_898_89],
        ),
        // GIF batch 0x15AE6, record 3, vertex 7.
        (
            [-3.399_091_7, -176.437_44, -38.625_49],
            [0.967_957_2, 0.119_206_436, 0.221_017_03],
            [0.366_880_77, 0.802_211_2],
        ),
        // GIF batch 0x182C6, record 10, vertex 3.
        (
            [42.624_275, -221.132_49, -128.835_43],
            [0.828_181_6, 0.163_623_33, 0.536_043_4],
            [0.255_139_32, 0.592_292_85],
        ),
        // GIF batches 0x1CE66..0x1D1C6, record 20, vertex 5.
        (
            [-5.850_069, -150.821_37, -44.973_9],
            [0.928_754_4, 0.305_225_73, 0.210_362_5],
            [0.375_823_65, 0.806_312_56],
        ),
        // GIF batches 0x247F6..0x24A36, record 35, vertex 2.
        (
            [9.412_601, -141.774_43, -126.305_92],
            [0.970_209_84, 0.130_141_82, 0.204_342_48],
            [0.349_945_04, 0.811_997_7],
        ),
        // GIF batches 0x2C056..0x2C396, record 50, vertex 8.
        (
            [-61.556_076, -112.193_44, -15.534_224],
            [0.027_071_238, -0.089_668_386, 0.995_603_7],
            [0.413_931_94, 0.112_140_12],
        ),
        // GIF batches 0x338D6..0x33B16, record 65, vertex 4.
        (
            [-87.406_525, -205.853_27, 9.722_958],
            [0.310_253_05, 0.167_948_34, 0.935_700_95],
            [0.287_270_37, 0.332_510_38],
        ),
        // GIF batches 0x3B3F6..0x3B606, record 80, vertex 0.
        (
            [-7.766_254_4, -165.861_91, -23.195_696],
            [0.997_437_7, 0.021_255_268, 0.068_308_115],
            [0.460_748, 0.842_318_06],
        ),
    ];
    for (index, (point, normal, native)) in samples.into_iter().enumerate() {
        let got = sphere_uv(point, normal, eye);
        for lane in 0..2 {
            let error = (got[lane] - native[lane]).abs() * 4096.0;
            assert!(
                error <= 5.12,
                "native sample {index} lane {lane}: {error}/4096 exceeds the retained-ring maximum"
            );
        }
    }
}
