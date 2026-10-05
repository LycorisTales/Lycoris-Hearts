use lycoris_assets::transform::{ScaleFlagMode, compose_node};
use lycoris_assets::transform::{pivot_matrix, quaternion_translation_rows};
use lycoris_formats::ssf::TransformChannels;

#[test]
fn bounding_radius_uses_largest_column_length_including_shear() -> std::io::Result<()> {
    use lycoris_assets::transform::bounding_radius_scale;
    let mut world = [
        [1., 3., 0., 100.],
        [0., 4., 0., 200.],
        [0., 0., -2., 300.],
        [0., 0., 0., 1.],
    ];
    assert_eq!(bounding_radius_scale(&world)?, 5.);
    world[0][1] = 0.;
    assert_eq!(bounding_radius_scale(&world)?, 4.);
    world[1][1] = 0.;
    assert_eq!(bounding_radius_scale(&world)?, 2.);
    world[0][0] = f32::MAX;
    assert!(bounding_radius_scale(&world).is_err());
    world[0][0] = f32::NAN;
    assert!(bounding_radius_scale(&world).is_err());
    Ok(())
}

#[test]
fn parent_scale_flags_and_pivot_inheritance_follow_engine_paths() -> std::io::Result<()> {
    let identity = TransformChannels {
        rotation: [0., 0., 0., 1.],
        position: [0.; 3],
        scale: [1.; 3],
    };
    let parent = compose_node(
        TransformChannels {
            scale: [2., 3., 4.],
            ..identity
        },
        TransformChannels {
            position: [100., 200., 300.],
            ..identity
        },
        None,
        0,
        ScaleFlagMode::Authored,
    )?;
    let child = TransformChannels {
        position: [1., 2., 3.],
        scale: [2., 2., 2.],
        ..identity
    };
    let normalized = compose_node(
        child,
        identity,
        Some(&parent.base),
        0,
        ScaleFlagMode::Authored,
    )?;
    assert_eq!(
        normalized.world,
        [
            [2., 0., 0., 2.],
            [0., 2., 0., 6.],
            [0., 0., 2., 12.],
            [0., 0., 0., 1.],
        ]
    );
    let inherited = compose_node(
        child,
        identity,
        Some(&parent.base),
        0,
        ScaleFlagMode::ForceInherit,
    )?;
    assert_eq!(
        inherited.world,
        [
            [4., 0., 0., 2.],
            [0., 6., 0., 6.],
            [0., 0., 8., 12.],
            [0., 0., 0., 1.],
        ]
    );
    for flag in [0x40, 0x80, 0x100] {
        assert_eq!(
            compose_node(
                child,
                identity,
                Some(&parent.base),
                flag,
                ScaleFlagMode::Authored
            )?
            .base,
            inherited.base
        );
    }
    let collapsed = TransformChannels {
        scale: [0.; 3],
        ..identity
    };
    assert_eq!(
        compose_node(
            collapsed,
            identity,
            Some(&parent.base),
            0,
            ScaleFlagMode::Authored
        )?
        .base,
        [
            [0., 0., 0., 0.],
            [0., 0., 0., 0.],
            [0., 0., 0., 0.],
            [0., 0., 0., 1.],
        ]
    );
    assert!(
        compose_node(
            collapsed,
            identity,
            Some(&parent.base),
            0,
            ScaleFlagMode::ForceInherit
        )
        .is_ok()
    );
    Ok(())
}

#[test]
fn the_scale_flag_word_follows_set_standard_parameter() {
    use lycoris_assets::transform::{CONSTRUCTED_OBJECT_FLAGS, INHERIT_SCALE_FLAGS};
    assert_eq!(INHERIT_SCALE_FLAGS, 0x01c0);
    assert_eq!(CONSTRUCTED_OBJECT_FLAGS & INHERIT_SCALE_FLAGS, 0x01c0);
    for authored in [0x0000u16, 0x0001, 0x0200, 0x03ff, 0x03fb, 0x03c0, 0x01ff] {
        assert_eq!(ScaleFlagMode::Authored.effective_flags(authored), authored);
        assert_eq!(
            ScaleFlagMode::ForceInherit.effective_flags(authored),
            authored | 0x01c0
        );
        assert!(ScaleFlagMode::ForceInherit.inherits_parent_scale(authored));
        // Everything outside the mask survives both readings.
        assert_eq!(
            ScaleFlagMode::ForceInherit.effective_flags(authored) & !0x01c0,
            authored & !0x01c0
        );
    }
    for bit in [0x0040u16, 0x0080, 0x0100] {
        assert!(ScaleFlagMode::Authored.inherits_parent_scale(bit));
        assert!(ScaleFlagMode::Authored.inherits_parent_scale(bit | 0x0200));
    }
    assert!(!ScaleFlagMode::Authored.inherits_parent_scale(0x0000));
    assert!(!ScaleFlagMode::Authored.inherits_parent_scale(0x023f));
}

#[test]
fn inheritance_is_decided_per_node_and_only_under_a_parent() -> std::io::Result<()> {
    let identity = TransformChannels {
        rotation: [0., 0., 0., 1.],
        position: [0.; 3],
        scale: [1.; 3],
    };
    let scaled = TransformChannels {
        scale: [2., 3., 4.],
        ..identity
    };
    // A root ignores its own word in either reading: no parent, no test.
    let clear_root = compose_node(scaled, identity, None, 0x0000, ScaleFlagMode::Authored)?;
    let set_root = compose_node(scaled, identity, None, 0x01c0, ScaleFlagMode::Authored)?;
    assert_eq!(clear_root.base, set_root.base);
    assert_eq!(clear_root.world, set_root.world);

    let child = TransformChannels {
        position: [1., 2., 3.],
        scale: [2., 2., 2.],
        ..identity
    };
    // Same parent, same mode, one sibling per path.
    let stripping = compose_node(
        child,
        identity,
        Some(&clear_root.base),
        0x0000,
        ScaleFlagMode::Authored,
    )?;
    let inheriting = compose_node(
        child,
        identity,
        Some(&clear_root.base),
        0x0040,
        ScaleFlagMode::Authored,
    )?;
    assert_eq!(
        stripping.base,
        [
            [2., 0., 0., 2.],
            [0., 2., 0., 6.],
            [0., 0., 2., 12.],
            [0., 0., 0., 1.],
        ]
    );
    assert_eq!(
        inheriting.base,
        [
            [4., 0., 0., 2.],
            [0., 6., 0., 6.],
            [0., 0., 8., 12.],
            [0., 0., 0., 1.],
        ]
    );
    // Translation is composed before the gate, so only the basis differs.
    for row in 0..3 {
        assert_eq!(stripping.base[row][3], inheriting.base[row][3]);
    }
    // And a node whose word already carries a bit is unmoved by the OR: for
    // every shipped map node the two readings are the same matrix.
    assert_eq!(
        compose_node(
            child,
            identity,
            Some(&clear_root.base),
            0x03ff,
            ScaleFlagMode::Authored
        )?
        .world,
        compose_node(
            child,
            identity,
            Some(&clear_root.base),
            0x03ff,
            ScaleFlagMode::ForceInherit
        )?
        .world
    );
    Ok(())
}

#[test]
fn engine_quaternion_signs_and_nonunit_values_are_preserved() {
    assert_eq!(
        quaternion_translation_rows([1., 2., 3., 4.], [7., 8., 9.]),
        [
            [-25., 28., -10., 7.],
            [-20., -19., 20., 8.],
            [22., 4., -9., 9.],
            [0., 0., 0., 1.],
        ]
    );
    // Quaternion [0,0,0,0] also produces identity; the engine does not divide
    // by quaternion length or repair source components.
    assert_eq!(
        quaternion_translation_rows([0.; 4], [0.; 3]),
        [
            [1., 0., 0., 0.],
            [0., 1., 0., 0.],
            [0., 0., 1., 0.],
            [0., 0., 0., 1.],
        ]
    );
}

#[test]
fn pivot_scales_columns_and_keeps_translation() {
    assert_eq!(
        pivot_matrix(TransformChannels {
            rotation: [1., 2., 3., 4.],
            position: [7., 8., 9.],
            scale: [2., 3., 4.],
        }),
        [
            [-50., 84., -40., 7.],
            [-40., -57., 80., 8.],
            [44., 12., -36., 9.],
            [0., 0., 0., 1.],
        ]
    );
    assert_eq!(
        pivot_matrix(TransformChannels {
            rotation: [0., 0., 0., 1.],
            position: [7., 8., 9.],
            scale: [0.; 3],
        }),
        [
            [0., 0., 0., 7.],
            [0., 0., 0., 8.],
            [0., 0., 0., 9.],
            [0., 0., 0., 1.],
        ]
    );
}
#[test]
fn translated_runtime_root_retains_child_offset() -> std::io::Result<()> {
    use lycoris_assets::transform::{ScaleFlagMode, compose_node, translated_root};
    let root = translated_root([10., 20., 30.])?;
    let identity = lycoris_formats::ssf::TransformChannels {
        rotation: [0., 0., 0., 1.],
        position: [0.; 3],
        scale: [1.; 3],
    };
    let child = compose_node(
        lycoris_formats::ssf::TransformChannels {
            position: [1., 2., 3.],
            ..identity
        },
        identity,
        Some(&root.base),
        0,
        ScaleFlagMode::ForceInherit,
    )?;
    assert_eq!(
        [child.world[0][3], child.world[1][3], child.world[2][3]],
        [11., 22., 33.]
    );
    assert_eq!(root.base, root.world);
    assert!(translated_root([f32::NAN, 0., 0.]).is_err());
    assert!(translated_root([0., f32::INFINITY, 0.]).is_err());
    Ok(())
}

#[test]
fn usa_vu106_zero_columns_keep_signed_zero_translation_and_native_scale_order()
-> std::io::Result<()> {
    // USA327E78..88 scales before VU106 at327B60; CPU1CEC50..58 scales
    // again afterward. RSQRT(1,+0) saturates to finite +MAX, so MULq on
    // exact zero preserves its sign, rather than raising a host 0*infinity.
    let identity = TransformChannels {
        rotation: [0., 0., 0., 1.],
        position: [0.; 3],
        scale: [1.; 3],
    };
    let parent = [
        [2., 0., 0., 4.],
        [0., -4., 0., 5.],
        [0., 0., 8., 6.],
        [0., 0., 0., 1.],
    ];
    let collapsed = compose_node(
        TransformChannels {
            position: [1., 2., 3.],
            scale: [0., -0., 0.],
            ..identity
        },
        identity,
        Some(&parent),
        0,
        ScaleFlagMode::Authored,
    )?;
    assert_eq!(
        collapsed.base.map(|row| row.map(f32::to_bits)),
        [
            [0, 0, 0, 0x40c0_0000],
            [0, 0x8000_0000, 0, 0xc040_0000],
            [0, 0, 0, 0x41f0_0000],
            [0, 0, 0, 0x3f80_0000],
        ]
    );
    assert!(collapsed.world.iter().flatten().all(|v| v.is_finite()));
    // A collapsed parent also reaches exact-zero RSQRT with a nonzero
    // local scale. Retain the source translation; do not install identity.
    let child = compose_node(
        TransformChannels {
            position: [7., 8., 9.],
            scale: [-2., 4., -8.],
            ..identity
        },
        identity,
        Some(&collapsed.base),
        0,
        ScaleFlagMode::Authored,
    )?;
    assert_eq!(
        child.base.map(|row| row.map(f32::to_bits)),
        [
            [0, 0, 0, 0x40c0_0000],
            [0, 0, 0, 0xc040_0000],
            [0, 0, 0, 0x41f0_0000],
            [0, 0, 0, 0x3f80_0000],
        ]
    );
    let mirrored = compose_node(
        TransformChannels {
            position: [1., 2., 3.],
            scale: [-2., 4., -8.],
            ..identity
        },
        identity,
        Some(&parent),
        0,
        ScaleFlagMode::Authored,
    )?;
    assert_eq!(
        mirrored.base,
        [
            [2., 0., 0., 6.],
            [0., -4., 0., -3.],
            [0., 0., 8., 30.],
            [0., 0., 0., 1.],
        ]
    );
    Ok(())
}

#[test]
fn normalization_still_refuses_nonzero_underflow_overflow_and_nonfinite_columns() {
    let identity = TransformChannels {
        rotation: [0., 0., 0., 1.],
        position: [0.; 3],
        scale: [1.; 3],
    };
    for x in [
        f32::from_bits(1),
        f32::MIN_POSITIVE,
        1.0e-30,
        1.0e30,
        f32::INFINITY,
        f32::NAN,
    ] {
        let parent = [
            [x, 0., 0., 0.],
            [0., 1., 0., 0.],
            [0., 0., 1., 0.],
            [0., 0., 0., 1.],
        ];
        let error = compose_node(
            identity,
            identity,
            Some(&parent),
            0,
            ScaleFlagMode::Authored,
        )
        .expect_err("only exact zero columns have newly qualified semantics");
        assert_eq!(error.kind(), std::io::ErrorKind::Unsupported);
        assert!(
            error
                .to_string()
                .contains("degenerate VU column normalization")
        );
    }
}
