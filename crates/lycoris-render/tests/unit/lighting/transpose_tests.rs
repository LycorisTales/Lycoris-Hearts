use super::*;

/// The transposed Lambert reduction, written out on its own so the tests
/// can hold [`LightState::intensities`] and the block shader's inlined copy
/// of the same three products against each other.
fn column_intensities(
    columns: &[[f32; LIGHT_ROWS]; 3],
    normal: [f32; 3],
) -> io::Result<[f32; LIGHT_ROWS]> {
    finite(normal, "nonfinite vertex normal")?;
    let values: [f32; LIGHT_ROWS] = std::array::from_fn(|light| {
        (columns[0][light] * normal[0] + columns[1][light] * normal[1])
            + columns[2][light] * normal[2]
    });
    finite(values, "nonfinite Lambert intensity")?;
    Ok(values.map(|value| if value > 0.0 { value } else { 0.0 }))
}

/// The block shader hoists three per-vertex refusals to the record and
/// inlines what `shade_vertex`/`shade_vertex_unlit` call. Nothing about the
/// arithmetic moved, and this is the assertion that says so: byte for byte,
/// over a block whose values cross the zero clamp, the 255 ceiling and the
/// truncation boundary, both lit and unlit.
#[test]
fn the_block_shader_is_the_per_vertex_shader() -> io::Result<()> {
    let state = LightState {
        directions: [
            [0.5, -0.25, 0.75],
            [-1.0, 0.0, 0.0],
            [0.125, 0.125, -0.875],
            [0.0, 1.0, 0.0],
        ],
        colours: [
            [0.9, 0.4, 0.1, 0.0],
            [0.2, 0.7, 0.3, 0.0],
            [0.05, 0.05, 0.6, 0.0],
            [1.5, 0.0, 0.25, 0.0],
        ],
        ambient: [0.31, 0.17, 0.43, 0.0],
        base_colour: [1.25, 0.5, 2.75, 0.875],
        rows: 4,
    };
    let normals = [
        [0.0, 0.0, 0.0],
        [-0.0, 1.0, -1.0],
        [0.6875, 0.703_125, 0.0],
        [1.0, -1.0, 1.0],
        [f32::MIN_POSITIVE, 0.5, -0.5],
    ];
    let colours = [
        [0u8, 128, 255, 64],
        [255, 255, 255, 255],
        [1, 2, 3, 4],
        [128, 0, 200, 17],
        [77, 200, 9, 255],
    ];
    let mut block = Vec::new();
    state.shade_block_into(true, &normals, &colours, &mut block)?;
    for (index, (normal, colour)) in normals.iter().zip(&colours).enumerate() {
        assert_eq!(
            block.get(index).copied(),
            Some(state.shade_vertex(*normal, *colour)?),
            "lit vertex {index}"
        );
    }
    state.shade_block_into(false, &[], &colours, &mut block)?;
    for (index, colour) in colours.iter().enumerate() {
        assert_eq!(
            block.get(index).copied(),
            Some(state.shade_vertex_unlit(*colour)?),
            "unlit vertex {index}"
        );
    }
    Ok(())
}

/// The hoisted refusals are the same refusals. A record with one nonfinite
/// normal is refused by name, and so is one whose accumulated colour leaves
/// the finite range.
#[test]
fn the_block_shader_refuses_what_the_per_vertex_shader_refuses() {
    let state = LightState {
        directions: [[1.0, 0.0, 0.0]; 4],
        colours: [[1.0; 4]; 4],
        ambient: [0.0; 4],
        base_colour: [1.0; 4],
        rows: 4,
    };
    let mut out = Vec::new();
    let refusal = state
        .shade_block_into(true, &[[f32::NAN, 0.0, 0.0]], &[[128; 4]], &mut out)
        .map_or_else(|error| error.to_string(), |()| "accepted".to_owned());
    assert_eq!(refusal, "nonfinite vertex normal");
    // Four finite colour rows against a finite but enormous intensity: the
    // accumulation leaves the finite range, which is the lit-colour refusal.
    let refusal = state
        .shade_block_into(true, &[[f32::MAX, 0.0, 0.0]], &[[128; 4]], &mut out)
        .map_or_else(|error| error.to_string(), |()| "accepted".to_owned());
    assert_eq!(refusal, "nonfinite lit vertex colour");
    // A direction whose product with the normal overflows is the earlier
    // refusal, and it is still named first.
    let overflowing = LightState {
        directions: [[f32::MAX, 0.0, 0.0]; 4],
        ..state
    };
    let refusal = overflowing
        .shade_block_into(true, &[[f32::MAX, 0.0, 0.0]], &[[128; 4]], &mut out)
        .map_or_else(|error| error.to_string(), |()| "accepted".to_owned());
    assert_eq!(refusal, "nonfinite Lambert intensity");
}

#[test]
fn column_lanes_preserve_float_bits_at_cancellation_and_zero() -> io::Result<()> {
    let state = LightState {
        directions: [
            [1.0, 1.0, 1.0],
            [1.0, -1.0, f32::EPSILON],
            [-0.0; 3],
            [f32::MIN_POSITIVE; 3],
        ],
        colours: [[0.0; 4]; 4],
        ambient: [0.0; 4],
        base_colour: [1.0; 4],
        rows: 4,
    };
    for normal in [
        [0.0; 3],
        [-0.0; 3],
        [16_777_216.0, -16_777_216.0, 1.0],
        [1.0, 1.0, -1.0],
        [f32::MIN_POSITIVE; 3],
    ] {
        assert_eq!(
            state.intensities(normal)?.map(f32::to_bits),
            column_intensities(&state.direction_columns(), normal)?.map(f32::to_bits)
        );
    }
    Ok(())
}
