use super::*;

fn element(colour: [f32; 4]) -> DrawElement {
    DrawElement {
        centre: [1.0, 2.0, 3.0],
        tail: None,
        rotation: [0.25, 1.0, 1.0],
        colour,
        tail_colour: None,
        element_colour: colour,
        tail_element_colour: None,
        record_rgba: [1.0; 4],
        corners: [[-32.0, -32.0], [32.0, -32.0], [-32.0, 32.0], [32.0, 32.0]],
        uvs: [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]],
    }
}

fn draw(elements: Vec<DrawElement>) -> EngineDraw {
    EngineDraw {
        label: "212/3~0 node 37".to_owned(),
        model_index: 0,
        node_index: 37,
        render_pass: 0,
        clone_passes: 0,
        screen_locked: false,
        bucket: 5,
        blend: BlendMode::Add,
        textured: true,
        shape: ElementShape::Sprite,
        image: Some(ParticleImage {
            fis_offset: 743552,
            csa: 0,
        }),
        sphere: BoundingSphere {
            center: [1.0, 2.0, 3.0],
            radius: 62.5,
        },
        sphere_complete: false,
        elements,
        lit: false,
        light_rate: 0.0,
        position: [0.0; 3],
        light_mask: 0,
        programmable_colour_rate: [1.0; 4],
        colour_rate: None,
    }
}

/// Every other lane a vertex carries moves it too.
#[test]
fn the_draw_digest_covers_position_quad_records_and_the_owner() {
    let base = draw(vec![element([1.0, 2.0, 3.0, 4.0])]);
    let digest = |draw: &EngineDraw| draw_digest([("pack", std::slice::from_ref(draw))]);
    let mut moved = base.clone();
    if let Some(first) = moved.elements.first_mut() {
        first.centre[1] += 0.5;
    }
    assert_ne!(digest(&base), digest(&moved));
    let mut scaled = base.clone();
    if let Some(first) = scaled.elements.first_mut() {
        first.rotation[2] -= 0.02;
    }
    assert_ne!(digest(&base), digest(&scaled));
    let mut record = base.clone();
    if let Some(first) = record.elements.first_mut() {
        first.uvs[3] = [0.5, 1.0];
    }
    assert_ne!(digest(&base), digest(&record));
    let mut born = base.clone();
    born.elements.push(element([1.0, 2.0, 3.0, 4.0]));
    assert_ne!(digest(&base), digest(&born));
    assert_ne!(
        digest(&base),
        draw_digest([("other pack", std::slice::from_ref(&base))])
    );
}

#[test]
fn the_bounds_branch_is_centre_extent_plus_aa0_floored_at_aa8() {
    // One point: the extent is zero, so the radius is |splat(0 + 10)| + AA0
    // = sqrt(3) * 10 + AA0, above AA8.
    let inputs = BoundsInputs::authored(45.254833, 10.0);
    let sphere = engine_sphere([1.0, 2.0, 3.0], [1.0, 2.0, 3.0], 1, inputs);
    assert_eq!(sphere.center, [1.0, 2.0, 3.0]);
    let expected = (300.0f32).sqrt() + 45.254833;
    assert!((sphere.radius - expected).abs() < 1e-4, "{}", sphere.radius);
    // AA8 is a floor, not a term: a tiny AA0 leaves it standing.
    let floored = engine_sphere([0.0; 3], [0.0; 3], 1, BoundsInputs::authored(0.0, 1000.0));
    assert_eq!(floored.radius, 1000.0);
}

fn transparency(layer: u8, transparent: bool) -> TransparencyInputs {
    TransparencyInputs {
        renderer: 3,
        transparent,
        layer,
        ..TransparencyInputs::default()
    }
}

/// `CParticleEngine::IsTransparent`, USA 202260..202328, arm by arm.
#[test]
fn is_transparent_takes_its_overrides_before_the_layer() {
    // 2022CC..202320: the layer switch, reached only through a set +0xAEE.
    assert_eq!(transparent_bucket(transparency(0, true)), 1);
    assert_eq!(transparent_bucket(transparency(1, true)), 5);
    assert_eq!(transparent_bucket(transparency(2, true)), 2);
    assert_eq!(transparent_bucket(transparency(3, true)), 3);
    // A layer past 3 falls out of the switch with the default still stored.
    assert_eq!(transparent_bucket(transparency(4, true)), 0);
    // 2022C0: a clear +0xAEE keeps the default whatever the layer is.
    for layer in 0..=4 {
        assert_eq!(transparent_bucket(transparency(layer, false)), 0);
    }
    // 202260..20226C: the default is 2 once +0x210 is set.
    let extended = TransparencyInputs {
        extend_transparent: true,
        ..transparency(1, false)
    };
    assert_eq!(transparent_bucket(extended), 2);
    assert_eq!(
        transparent_bucket(TransparencyInputs {
            layer: 7,
            transparent: true,
            ..extended
        }),
        2
    );
    // 2022A8: the filter renderer, ahead of the +0xAEE gate.
    let filter = TransparencyInputs {
        renderer: 5,
        ..transparency(1, false)
    };
    assert_eq!(transparent_bucket(filter), 8);
    // 202290: +0x6C bit 0x1000, ahead of the renderer.
    let forced = TransparencyInputs {
        forced_transparent: true,
        ..filter
    };
    assert_eq!(transparent_bucket(forced), 7);
    // 202270: +0x59D bit 4, ahead of everything but the default store.
    let runtime = TransparencyInputs {
        runtime_layer: true,
        ..forced
    };
    assert_eq!(transparent_bucket(runtime), 10);
}

/// `SetAttribute` USA 2004A8..200500: what reaches engine `+0xAEE`.
#[test]
fn the_transparent_gate_is_the_pass_bytes_or_the_blend_index() {
    let flagged = ElementTransparency {
        any_pass: true,
        any_of_four: true,
    };
    let clear = ElementTransparency {
        any_pass: false,
        any_of_four: false,
    };
    // An element with a non-zero pass byte stores 1, whatever the index.
    assert_eq!(transparent_gate(Some(flagged), 0), Some(true));
    // An element with none stores nothing; the byte is not the package's.
    assert_eq!(transparent_gate(Some(clear), 0), None);
    assert_eq!(transparent_gate(Some(clear), 2), None);
    // No element: the blend index itself is stored.
    assert_eq!(transparent_gate(None, 0), Some(false));
    assert_eq!(transparent_gate(None, 1), Some(true));
}

/// The particle renderers' first chunk: `ZBUF_1` is VU 0x42 (ZMSK 1) when
/// `VU 0x0F.y | VU 0x61.w` is non-zero, VU 0x41 (ZMSK 0) otherwise.
#[test]
fn particle_depth_writes_follow_the_packet_flag_or_the_blend_index() {
    let clear = ElementTransparency {
        any_pass: false,
        any_of_four: false,
    };
    // A byte past the pass count still counts: PrepareForRendering loads all
    // four of +0x0C..+0x0F.
    let fourth_only = ElementTransparency {
        any_pass: false,
        any_of_four: true,
    };
    assert!(!depth_write_masked(Some(clear), false, 0));
    assert!(depth_write_masked(Some(fourth_only), false, 0));
    assert!(depth_write_masked(Some(clear), false, 1));
    // With an element attached +0x210 is not what packet +0x104 holds.
    assert!(!depth_write_masked(Some(clear), true, 0));
    // No element: packet +0x104 is +0x210, and VU 0x61.w the blend index.
    assert!(!depth_write_masked(None, false, 0));
    assert!(depth_write_masked(None, true, 0));
    assert!(depth_write_masked(None, false, 3));
}
