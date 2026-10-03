use super::*;

#[test]
fn an_empty_engine_takes_the_reset_sphere() {
    let sphere = engine_sphere(
        [f32::INFINITY; 3],
        [f32::NEG_INFINITY; 3],
        0,
        BoundsInputs::authored(45.254833, 10.0),
    );
    assert_eq!(sphere.center, [0.0; 3]);
    assert_eq!(sphere.radius, EMPTY_RADIUS);
}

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

/// Draw identity includes animated colour, even when the position, quad and record bytes are unchanged.
#[test]
fn one_tick_of_colour_decay_changes_the_draw_digest() {
    let first = draw(vec![element([135.0, 24.0, 0.0, 35.0])]);
    let second = draw(vec![element([135.0 - 127.5 / 60.0, 24.0, 0.0, 35.0])]);
    let before = draw_digest([("pack", std::slice::from_ref(&first))]);
    let after = draw_digest([("pack", std::slice::from_ref(&second))]);
    assert_ne!(before, after);
    // Equal content is equal identity, whatever addresses it lives at.
    let copy = draw(vec![element([135.0, 24.0, 0.0, 35.0])]);
    assert_eq!(before, draw_digest([("pack", std::slice::from_ref(&copy))]));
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
fn native_primitive_shape_and_width_change_retained_draw_identity() {
    let mut base = draw(vec![element([100.0, 120.0, 140.0, 128.0])]);
    base.textured = false;
    base.image = None;
    let digest = |draw: &EngineDraw| draw_digest([("pack", std::slice::from_ref(draw))]);
    let sprite = digest(&base);
    base.shape = ElementShape::Point;
    let point = digest(&base);
    assert_ne!(
        point, sprite,
        "the shader POINT flag must invalidate retained sprite vertices"
    );
    base.shape = ElementShape::BroadLine {
        vertices: 2,
        extend_line: 1.0,
        width: 1.0,
        tail_alpha_step: 64.0,
    };
    let line = digest(&base);
    assert_ne!(line, point);
    base.shape = ElementShape::BroadLine {
        vertices: 2,
        extend_line: 1.0,
        width: 2.0,
        tail_alpha_step: 64.0,
    };
    assert_ne!(
        digest(&base),
        line,
        "width changes expanded BROADLINE corners even when the head and tail remain fixed"
    );
    assert_eq!(digest(&base), digest(&base.clone()));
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
