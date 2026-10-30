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
