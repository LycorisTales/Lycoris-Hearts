use std::io;

fn authored() -> Vec<u8> {
    let mut data = vec![0; 0x50];
    data[1] = 4;
    data[2] = 5;
    for offset in [
        0x24, 0x28, 0x2c, 0x30, 0x34, 0x38, 0x3c, 0x40, 0x44, 0x48, 0x4c,
    ] {
        data[offset..offset + 4].copy_from_slice(&1f32.to_le_bytes());
    }
    data
}

#[test]
fn prepare_001d38bc_uses_distinct_ring_and_colour_denominators() -> io::Result<()> {
    let filter = lycoris_render::wave_filter::WaveFilter::parse(&authored())?;
    let mesh = filter.mesh()?;
    //1D38BC radial step1/(4-1);1D3B34 colour/phase fraction1/4.
    //1D4F4C adds step on allfour passes, preserving last radius4/3.
    assert_eq!(mesh.triangles.len(), 4 * 4 * 2);
    for vertex in &mesh.vertices {
        assert_eq!(vertex.source, vertex.destination);
    }
    let maximum = mesh.vertices.iter().map(|v| v.source[0]).fold(0., f32::max);
    assert!((maximum - 4. / 3.).abs() < 0.00001);
    Ok(())
}

fn projection_context(mode: u8) -> lycoris_render::wave_filter::ProjectionContext {
    lycoris_render::wave_filter::ProjectionContext {
        aa_size: [576., 416.],
        depth_bounds: [0., 100.],
        texture_scale: [1.; 2],
        capture_mode: mode,
    }
}

#[test]
fn perspective_003554a8_zero_and_negative_w_are_not_positive_w_clipped() -> io::Result<()> {
    use lycoris_render::wave_filter::project_vertex;
    let context = projection_context(1);
    let zero = project_vertex([0.; 4], [0.; 4], &context)?;
    assert!(!zero.rejected);
    assert_eq!(zero.destination_gs, [0.; 3]);
    let negative = project_vertex(
        [-2048., -2048., -50., -1.],
        [-2048., -2048., -50., -1.],
        &context,
    )?;
    assert!(!negative.rejected);
    assert_eq!(negative.destination_gs, [2048., 2048., 50.]);
    let overflow = project_vertex([0.; 4], [1., 1., 1., 0.], &context)?;
    assert!(overflow.rejected);
    assert!(overflow.destination_gs.iter().all(|v| v.is_finite()));
    Ok(())
}

fn camera_projection(
    point: [f32; 4],
    placement: lycoris_render::view::ScreenPlacement,
) -> io::Result<[f32; 4]> {
    let mut state = lycoris_assets::camera::CameraProjectionState::background_defaults(576, 416);
    state.flag_3dd = 0;
    state.viewport_290[2] = 100.;
    state.viewport_2a0[2] = 10000.;
    let camera = lycoris_render::view::GameCamera::new(
        &state,
        placement,
        &lycoris_assets::transform::translated_root([0.; 3])?.world,
    )?;
    let matrix = camera.screen_matrix()?;
    Ok(std::array::from_fn(|row| {
        ((matrix[row][0] * point[0] + matrix[row][1] * point[1]) + matrix[row][2] * point[2])
            + matrix[row][3] * point[3]
    }))
}

#[test]
fn addfilter_001d6a20_rejects_whole_near_crossing_strip_triangle() -> io::Result<()> {
    use lycoris_render::wave_filter::{project_vertex, triangle_visible};
    let placement = lycoris_render::view::ScreenPlacement::default();
    let context = lycoris_render::wave_filter::ProjectionContext {
        depth_bounds: [placement.depth_3cc, placement.depth_3d0],
        ..projection_context(0)
    };
    let near = camera_projection([0., 0., 99., 1.], placement)?;
    let inside = camera_projection([1., 1., 101., 1.], placement)?;
    let good = project_vertex(inside, inside, &context)?;
    let bad = project_vertex(near, near, &context)?;
    assert!(!good.rejected);
    assert!(bad.rejected);
    let mesh = lycoris_render::wave_filter::WaveFilter::parse(&authored())?.mesh()?;
    let mut vertices = vec![good; mesh.vertices.len()];
    vertices[mesh.adc_vertices[0][1] as usize] = bad;
    assert!(!triangle_visible(&mesh, 0, &vertices)?);
    assert!(triangle_visible(
        &mesh,
        mesh.triangles.len() - 1,
        &vertices
    )?);
    Ok(())
}

#[test]
fn addfilter_001d67c8_uses_fixed_2048_uv_origin_without_half_texel() -> io::Result<()> {
    use lycoris_render::wave_filter::project_vertex;
    let placement = lycoris_render::view::ScreenPlacement {
        centre_284: 2100.,
        shake_3f0: 4.,
        ..Default::default()
    };
    let context = lycoris_render::wave_filter::ProjectionContext {
        depth_bounds: [placement.depth_3cc, placement.depth_3d0],
        ..projection_context(0)
    };
    let point = camera_projection([0., 0., 200., 1.], placement)?;
    let projected = project_vertex(point, point, &context)?;
    assert_eq!(projected.source_gs[0], 2096.);
    assert_eq!(projected.uv[0], (48. + 288.) / 576.);
    assert_eq!(projected.uv[1], 0.5);
    assert!(!projected.rejected);
    Ok(())
}

#[test]
fn addfilter_001d6a34_fan_adc_tracks_three_kicks_not_permanent_center() -> io::Result<()> {
    use lycoris_render::wave_filter::{project_vertex, triangle_visible};
    let mut payload = authored();
    payload[0x24..0x28].copy_from_slice(&0f32.to_le_bytes());
    let mesh = lycoris_render::wave_filter::WaveFilter::parse(&payload)?.mesh()?;
    let point = [2048., 2048., 50., 1.];
    let good = project_vertex(point, point, &projection_context(0))?;
    let mut vertices = vec![good; mesh.vertices.len()];
    let center = mesh.triangles[0][0] as usize;
    vertices[center].rejected = true;
    assert!(!triangle_visible(&mesh, 0, &vertices)?);
    assert!(triangle_visible(&mesh, 1, &vertices)?);
    assert_eq!(mesh.triangles[1][0] as usize, center);
    Ok(())
}
