//! USA projected-shadow class110 preparation, 216390..216A90.
use super::*;
use lycoris_assets::shadow::{self, Light};
use std::io;

fn point(matrix: &lycoris_assets::skin::MatrixRows, point: [f32; 3]) -> io::Result<[f32; 3]> {
    let source = [point[0], point[1], point[2], 1.0];
    let transformed =
        matrix.map(|row| ((row[0] * source[0] + row[1] * source[1]) + row[2] * source[2]) + row[3]);
    if !transformed.iter().all(|value| value.is_finite()) || transformed[3] == 0.0 {
        return Err(io::Error::other(
            "projected shadow reaches a singular light projection",
        ));
    }
    Ok(std::array::from_fn(|axis| {
        transformed[axis] / transformed[3]
    }))
}

fn projected_plane(
    caster: &crate::scene_pass::RetainedShadow,
    parameters: ProjectedShadowParameters,
    light: Light,
    source: &mut ScenePlaneSource<'_>,
) -> io::Result<[f32; 4]> {
    let loaded = parameters.loaded;
    match loaded.projection_mode {
        0 => Ok(loaded.plane),
        1 => Ok([
            0.0,
            1.0,
            0.0,
            -caster.caster_position[1] + parameters.plane_height_bias,
        ]),
        2 => {
            let ScenePlaneSource::MapTerrain { provider, .. } = source else {
                return Err(io::Error::other(
                    "projected terrain mode requires its native height interface",
                ));
            };
            provider.set_query_root_y(caster.root_local_y);
            let initial = provider.height(caster.caster_position)?;
            let flatten = shadow::flatten_matrix(light, [0.0, -1.0, 0.0, initial])?;
            let mut first = point(&flatten, caster.caster_position)?;
            let mut lower = caster.caster_position;
            lower[1] -= parameters.sample_vertical_offset;
            let mut second = point(&flatten, lower)?;
            let direction = match light {
                Light::Directional(direction) => direction,
                Light::Omni(position) => {
                    let delta: [f32; 3] =
                        std::array::from_fn(|axis| caster.caster_position[axis] - position[axis]);
                    let length =
                        ((delta[0] * delta[0] + delta[1] * delta[1]) + delta[2] * delta[2]).sqrt();
                    if length == 0.0 {
                        return Err(io::Error::other(
                            "projected shadow caster coincides with its light",
                        ));
                    }
                    delta.map(|value| value / length)
                }
            };
            // 216690..21672C chooses a perpendicular third sample, with the
            // explicit vertical-light branch using +X rather than normalizing.
            let mut third = if direction[0].abs() < 1.0e-6 && direction[2].abs() < 1.0e-6 {
                [first[0] + parameters.sample_spacing, 0.0, first[2]]
            } else {
                [
                    first[0] + direction[2] * parameters.sample_spacing,
                    0.0,
                    first[2] - direction[0] * parameters.sample_spacing,
                ]
            };
            first[1] = provider.height(first)? - parameters.plane_height_bias;
            second[1] = provider.height(second)? - parameters.plane_height_bias;
            third[1] = provider.height(third)? - parameters.plane_height_bias;
            let a: [f32; 3] = std::array::from_fn(|axis| second[axis] - first[axis]);
            let b: [f32; 3] = std::array::from_fn(|axis| third[axis] - first[axis]);
            let normal = [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ];
            let length =
                ((normal[0] * normal[0] + normal[1] * normal[1]) + normal[2] * normal[2]).sqrt();
            if length == 0.0 || !length.is_finite() {
                return Err(io::Error::other(
                    "projected terrain samples form a singular plane",
                ));
            }
            let normal = normal.map(|value| value / length);
            let mut plane = [
                normal[0],
                normal[1],
                normal[2],
                -((normal[0] * first[0] + normal[1] * first[1]) + normal[2] * first[2]),
            ];
            if plane[1] < 0.0 {
                plane = plane.map(|value| -value);
            }
            Ok(plane)
        }
        _ => Ok(loaded.plane), // Native switch retains the object's loaded plane.
    }
}

fn colour_rate(
    parameters: ProjectedShadowParameters,
    plane: [f32; 4],
    position: [f32; 3],
    weight: f32,
    shared: f32,
) -> io::Result<Option<f32>> {
    let loaded = parameters.loaded;
    if !loaded.flag_91 && !loaded.height_fade_enabled {
        return Ok(Some(1.0));
    }
    let mut rate = if loaded.flag_91 {
        0.01 * (loaded.colour_scale * (weight * shared))
    } else {
        1.0
    };
    if rate <= 0.0 {
        return Ok(None);
    }
    if loaded.height_fade_enabled {
        let distance =
            plane[3] + ((plane[0] * position[0] + plane[1] * position[1]) + plane[2] * position[2]);
        if distance <= 0.0 || loaded.projection_mode == 1 {
            let length = ((plane[0] * plane[0] + plane[1] * plane[1]) + plane[2] * plane[2]).sqrt();
            let fade = 0.001 * (loaded.height_fade_scale * (-distance / length));
            if fade > 1.0 {
                rate /= fade;
            }
        } else {
            rate = 0.0;
        }
    }
    if !rate.is_finite() {
        return Err(io::Error::other("nonfinite projected shadow color rate"));
    }
    Ok((rate > f32::from_bits(0x3a83_126f)).then_some(rate.min(1.0)))
}

pub(super) fn prepare_projected_shadow(
    caster: &crate::scene_pass::RetainedShadow,
    caster_index: usize,
    lights: &crate::materials::LightBindings,
    global_limit: u8,
    base_rate: f32,
    planes: &mut ScenePlaneSource<'_>,
    plan: &mut SceneShadowPlan,
) -> io::Result<()> {
    let parameters = caster
        .projected_parameters
        .ok_or_else(|| io::Error::other("class110 has no projected source parameters"))?;
    let object = lights.object_state(caster.caster_light_mask, caster.caster_position)?;
    let candidates = lights.shadow_candidates(&object.rows)?;
    let selection = shadow::prepare_lights(
        &candidates,
        caster.shadow_position[1],
        parameters.loaded.max_shadows,
        global_limit,
        base_rate,
    )?;
    if !selection.indices.is_empty() {
        plan.selected += 1;
    }
    for (light_rank, row) in selection.indices.into_iter().enumerate() {
        let selected = object
            .rows
            .get(row)
            .ok_or_else(|| io::Error::other("projected light row outside source LIGHTSTATE"))?;
        let light = lights.shadow_light(selected)?;
        let plane = projected_plane(caster, parameters, light, planes)?;
        let Some(colour_rate) = colour_rate(
            parameters,
            plane,
            caster.shadow_position,
            candidates[row].weight,
            selection.rate,
        )?
        else {
            plan.suppressed += 1;
            continue;
        };
        plan.projected.push(ProjectedShadowDraw {
            force_alpha: parameters.force_alpha,
            caster: caster_index,
            light_index: selected.index,
            light_rank,
            records: caster.records.clone(),
            flatten: shadow::flatten_matrix(light, plane)?,
            colour_rate,
        });
    }
    Ok(())
}
