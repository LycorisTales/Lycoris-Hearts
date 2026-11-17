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
fn selector_28_matches_retained_ethereal_queen_gif_vertices() {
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

/// `rows` transposed, applied to `v`: the VU's column combination of quads.
fn transposed(rows: [[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|lane| (0..3).map(|row| rows[row][lane] * v[row]).sum())
}

/// Second-pass selector 22 as VU1 runs it, from `references/quasar.p2s`'s VU1
/// data memory: quad 72 is the eye's direction from the object's origin, in
/// the object's frame, and quads 73-75 carry the reflection to the world. The
/// vertex stage's object-eye form, one direction for every vertex from the
/// object's origin to the eye, gives the same coordinates.
#[test]
fn selector_22_matches_quasar_vu1_object_eye_quads() {
    let unit = |value: [f32; 3]| {
        let length = value.iter().map(|lane| lane * lane).sum::<f32>().sqrt();
        value.map(|lane| lane / length)
    };
    let dot = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f32>();
    // Quads 9-11: the object's rows, translation in w.
    let object = [
        [-9.974_466e-7, 0.173_648_12, 0.984_807_4, -48.447_273],
        [5.215_406_8e-8, 0.984_807_9, -0.173_648_03, -46.285_336],
        [-1.0, -1.192_093_2e-7, -1.013_278_5e-6, 0.000_128_165_28],
    ];
    // Quads 48-50: the view's rows, translation in w.
    let view = [
        [0.999_999_94, 0.0, 0.0, 0.0],
        [0.0, 0.999_999_9, 0.0, 139.999_97],
        [0.0, 0.0, 0.999_999_94, 759.999_94],
    ];
    let quad_72 = [0.990_502_7, -0.109_317_66, 0.083_391_66];
    let quads_73_75 = [
        [-9.974_47e-7, 5.215_406_8e-8, -1.0],
        [0.173_648_2, 0.984_807_9, -1.192_093_2e-7],
        [0.984_807_8, -0.173_648_03, -1.013_278_5e-6],
    ];
    let rotation = object.map(|row| [row[0], row[1], row[2]]);
    let origin = object.map(|row| row[3]);
    let view_rotation = view.map(|row| [row[0], row[1], row[2]]);
    let eye = transposed(view_rotation, view.map(|row| -row[3]));
    let offset: [f32; 3] = std::array::from_fn(|lane| eye[lane] - origin[lane]);
    let local = transposed(rotation, offset);
    for (lane, (got, native)) in unit(local).into_iter().zip(quad_72).enumerate() {
        assert!((got - native).abs() < 1.0e-6, "quad 72 lane {lane}");
    }
    for normal in [
        [0.0, 0.0, 1.0],
        [0.6, 0.8, 0.0],
        [-0.3, 0.4, 0.866],
        [0.1, -0.95, 0.2],
    ] {
        let normal = unit(normal);
        let along = dot(normal, quad_72);
        let r: [f32; 3] = std::array::from_fn(|lane| 2.0 * along * normal[lane] - quad_72[lane]);
        let v = transposed(quads_73_75, r);
        let q = (8.0 - 8.0 * v[1]).sqrt();
        let native = [(v[0] + 0.5 * q) / q, (v[2] + 0.5 * q) / q];
        let world: [f32; 3] = std::array::from_fn(|lane| dot(rotation[lane], normal));
        let got = sphere_uv(origin, world, eye);
        for (lane, (got, native)) in got.into_iter().zip(native).enumerate() {
            let error = (got - native).abs() * 4096.0;
            assert!(
                error <= 0.05,
                "normal {normal:?} lane {lane}: {error}/4096 from the VU's"
            );
        }
    }
}
