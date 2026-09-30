use std::io;

#[test]
#[ignore = "requires local source data"]
fn create_tree_00251598_wave_filter_census() -> io::Result<()> {
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let source = lycoris_formats::source::open_source(
        std::path::Path::new(&path),
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    for map in [634, 635, 636, 638, 639, 645, 646, 648, 986] {
        let archive = lycoris_assets::map_archive::PreparedMapArchive::load(
            source.as_ref(),
            map,
            128 * 1024 * 1024,
        )?
        .ok_or_else(|| io::Error::other("map missing"))?;
        let scene = archive
            .decode_attachment(3, 32 * 1024 * 1024)?
            .ok_or_else(|| io::Error::other("scene missing"))?;
        let segments = lycoris_formats::chain::segments(&scene, 65536)?;
        let fss = segments
            .iter()
            .find(|s| s.magic == *b"FSS\0")
            .ok_or_else(|| io::Error::other("FSS missing"))?;
        let tree = lycoris_formats::ssf::parse(fss, 65536, 65536)?;
        println!(
            "map{map} capture_mode={}",
            lycoris_render::wave_filter::capture_mode(&tree)?
        );
        let animation = archive
            .decode_attachment(4, 32 * 1024 * 1024)?
            .ok_or_else(|| io::Error::other("SAF absent"))?;
        let mut posed = Vec::new();
        for counter in [300., 360.] {
            let pose = lycoris_render::map_pose::sample_map_pose(
                &scene,
                Some(&animation),
                65536,
                Default::default(),
                34.29516,
                Some(counter),
            )?
            .ok_or_else(|| io::Error::other("map pose absent"))?;
            let filters = lycoris_render::wave_filter::instances(&scene, &pose)?;
            let generic = lycoris_render::wave_filter::instances_posed(
                &scene,
                &pose.pose,
                lycoris_assets::transform::translated_root([0.; 3])?,
            )?;
            assert_eq!(
                filters, generic,
                "generic and MapPose matrix paths diverged onmap{map}"
            );
            assert!(!filters.is_empty());
            assert!(
                filters
                    .iter()
                    .all(|f| f.world.iter().flatten().all(|x| x.is_finite()))
            );
            posed.push(filters);
        }
        assert_ne!(
            posed[0], posed[1],
            "map{map} wave filters failed to move across60ticks"
        );
        let first = posed[0]
            .iter()
            .map(|i| i.filter.mesh())
            .collect::<io::Result<Vec<_>>>()?;
        let second = posed[1]
            .iter()
            .map(|i| i.filter.mesh())
            .collect::<io::Result<Vec<_>>>()?;
        assert_ne!(
            first, second,
            "map{map} stores changed without a drawn mesh destination"
        );
        for node in &tree.nodes {
            if node.node_type() != 18 {
                continue;
            }
            let segment = node
                .referenced_segment(&segments)?
                .and_then(|i| segments.get(i))
                .ok_or_else(|| io::Error::other("filter segment missing"))?;
            println!(
                "map{map} name={:?} node={:02x?} segment={:02x?}",
                node.name, node.data, segment.data
            );
            let filter = lycoris_render::wave_filter::WaveFilter::parse(segment.payload())?;
            let mesh = filter.mesh()?;
            assert!(!mesh.triangles.is_empty());
            assert!(
                mesh.vertices.iter().all(|v| v
                    .source
                    .iter()
                    .chain(&v.destination)
                    .all(|x| x.is_finite()))
            );
            println!(
                "parsed={filter:?} vertices={} triangles={}",
                mesh.vertices.len(),
                mesh.triangles.len()
            );
        }
    }
    // Console states cover maps1/6/312/490/754; event501 also visits500/501.
    // CreateTree0x00251598 only instantiates type18, never event identifiers.
    for map in [1, 6, 312, 490, 754, 500, 501] {
        let archive = lycoris_assets::map_archive::PreparedMapArchive::load(
            source.as_ref(),
            map,
            128 * 1024 * 1024,
        )?
        .ok_or_else(|| io::Error::other(format!("regressionmap{map} absent")))?;
        let scene = archive
            .decode_attachment(3, 32 * 1024 * 1024)?
            .ok_or_else(|| io::Error::other("regression scene absent"))?;
        let filters = lycoris_render::wave_filter::instances_posed(
            &scene,
            &lycoris_render::pose::ScenePose::stored(),
            lycoris_assets::transform::translated_root([0.; 3])?,
        )?;
        assert!(
            filters.is_empty(),
            "regressionmap{map} unexpectedly contains a wavefilter"
        );
        println!("regressionmap{map} wave_filter_instances=0");
    }
    Ok(())
}

#[test]
fn create_tree_00253800_last_capture_mode_and_low_byte() -> io::Result<()> {
    use lycoris_formats::ssf::{Command, Tree};
    let mut tree = Tree {
        flags: 0,
        nodes: vec![],
        commands: vec![],
    };
    assert_eq!(lycoris_render::wave_filter::capture_mode(&tree)?, 1);
    let first = 2u32.to_le_bytes();
    let last = 0x100u32.to_le_bytes();
    tree.commands.push(Command {
        opcode: 7,
        offset: 0,
        payload: &first,
    });
    tree.commands.push(Command {
        opcode: 7,
        offset: 8,
        payload: &last,
    });
    assert_eq!(lycoris_render::wave_filter::capture_mode(&tree)?, 0);
    Ok(())
}

#[test]
fn create_tree_00251860_requires_both_positive_texture_scales() -> io::Result<()> {
    let mut payload = authored();
    payload[0x48..0x4c].copy_from_slice(&0.25f32.to_le_bytes());
    payload[0x4c..0x50].copy_from_slice(&0f32.to_le_bytes());
    let first = lycoris_render::wave_filter::WaveFilter::parse(&payload)?;
    assert_eq!(first.texture_scale, [1.; 2]);
    payload[0x4c..0x50].copy_from_slice(&0.5f32.to_le_bytes());
    let second = lycoris_render::wave_filter::WaveFilter::parse(&payload)?;
    assert_eq!(second.texture_scale, [0.25, 0.5]);
    Ok(())
}

#[test]
fn create_tree_00251778_and_00251808_use_actual_vtable_destinations() -> io::Result<()> {
    let mut payload = authored();
    for (offset, value) in [(8, 1f32), (12, 2.), (16, 3.), (20, 90.), (24, 4.), (28, 5.)] {
        payload[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    let filter = lycoris_render::wave_filter::WaveFilter::parse(&payload)?;
    assert_eq!(filter.amplitudes, [1., 2., std::f32::consts::PI * 6.]);
    assert_eq!(filter.angles, [90. * f32::from_bits(0x3c8e_fa35), 4., 5.]);
    Ok(())
}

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
fn setangles_001d5320_setamps_001d52e0_and_setvalue_0023a4e8() -> io::Result<()> {
    use lycoris_render::wave_filter::{Control, WaveFilter};
    let mut filter = WaveFilter::parse(&authored())?;
    filter.apply(Control {
        angles: Some([180., 2., 3.]),
        amplitudes: Some([4., 5., 0.25]),
        inner_alpha: Some(0.5),
    })?;
    assert_eq!(filter.angles, [180. * f32::from_bits(0x3c8e_fa35), 2., 3.]);
    assert_eq!(filter.amplitudes, [4., 5., std::f32::consts::PI * 0.5]);
    assert_eq!(filter.inner_colour, [128, 128, 128, 64]);
    assert_eq!(filter.outer_colour, [128; 4]);
    Ok(())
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
fn addfilter_001d69c0_fixed_bounds_differ_from_visible_viewport() -> io::Result<()> {
    use lycoris_render::wave_filter::project_vertex;
    let context = projection_context(0);
    let source = [2048., 2048., 50., 1.];
    // Outside the visible1760..2336window, still inside GS0..4095.9375.
    assert!(!project_vertex(source, [1000., 1000., 50., 1.], &context)?.rejected);
    // FTOI4 truncation occurs BEFORE bounds: small negative fractions become0.
    assert!(!project_vertex(source, [-0.01, 0., 0., 1.], &context)?.rejected);
    assert!(project_vertex(source, [-0.063, 0., 0., 1.], &context)?.rejected);
    assert!(!project_vertex(source, [4095.9375, 0., 100., 1.], &context)?.rejected);
    assert!(project_vertex(source, [4096., 0., 100., 1.], &context)?.rejected);
    assert!(project_vertex(source, [2048., 2048., 100.0625, 1.], &context)?.rejected);
    Ok(())
}

#[test]
fn addfilter_001d6984_mode_zero_source_gate_is_upper_only() -> io::Result<()> {
    use lycoris_render::wave_filter::project_vertex;
    let target = [2048., 2048., 50., 1.];
    let context = projection_context(0);
    assert!(!project_vertex([-200., -500., 50., 1.], target, &context)?.rejected);
    assert!(!project_vertex([2336., 2256., 50., 1.], target, &context)?.rejected);
    assert!(project_vertex([2336.125, 2256., 50., 1.], target, &context)?.rejected);
    assert!(project_vertex([2336., 2256.125, 50., 1.], target, &context)?.rejected);
    assert!(
        !project_vertex(
            [2336.125, 2256.125, 50., 1.],
            target,
            &projection_context(1)
        )?
        .rejected
    );
    Ok(())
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
