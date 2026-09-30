use lycoris_engine::particles::math::fast_sincos;

/// Expand four authored FISP record corners in VU program 9's strip order.
///
/// `rotation` is packet quadword 2's floating-point `xyz`: texture rotation,
/// texture scale X and texture scale Y. The last two names describe the
/// emitter setters which produced the lanes; program 9 deliberately reuses
/// them in the less usual equation documented above.
#[must_use]
pub fn quad_corners(centre: [f32; 3], rotation: [f32; 3], record: [[f32; 2]; 4]) -> [[f32; 3]; 4] {
    let [theta, scale_x, scale_y] = rotation;
    // `fast_sincos` is the same range reduction and degree-nine polynomial
    // that program 9 spells out around its ESIN operations. It is still host
    // f32 arithmetic rather than a claim of bit-exact VU pipeline execution;
    // using the pair for theta does preserve the VU's explicit
    // `sin(PI/2 - theta)` construction instead of substituting a separately
    // evaluated host cosine.
    let [cos_theta, sin_theta] = fast_sincos(theta);
    let sin_scale_x = fast_sincos(scale_x)[1];
    let sin_scale_y = fast_sincos(scale_y)[1];
    let raw_cos = cos_theta * scale_y;
    let raw_sin = sin_theta * scale_y;
    let raw_negative_sin = -raw_sin;
    std::array::from_fn(|corner| {
        let [x, y] = record[corner];
        // Preserve slots 0x175..0x18C's order. VU first overwrites the
        // corner's y/z lanes, then runs the two multiply-adds from a zero ACC,
        // and adds the centre last. Factoring these into precomputed axes
        // changes f32 rounding for large world translations.
        let transformed_y = sin_scale_y * y;
        let transformed_z = sin_scale_x * y;
        [
            (raw_cos * x + raw_sin * transformed_y) + centre[0],
            (raw_negative_sin * x + raw_cos * transformed_y) + centre[1],
            transformed_z + centre[2],
        ]
    })
}

#[cfg(test)]
#[path = "../tests/unit/particle_sprite3d/tests.rs"]
mod tests;
