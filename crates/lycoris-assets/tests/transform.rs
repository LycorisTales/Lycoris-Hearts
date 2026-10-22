use lycoris_assets::transform::{ScaleFlagMode, compose_node};
use lycoris_formats::ssf::TransformChannels;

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
