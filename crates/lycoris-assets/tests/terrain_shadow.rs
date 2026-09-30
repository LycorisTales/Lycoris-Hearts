use lycoris_assets::{landscape::*, lights::*, shadow::*, terrain_shadow::*};

#[test]
fn authored_probe_reads_shadow_segment_and_respects_suppressed_attachment() -> std::io::Result<()> {
    let mut node = [0u8; 0xc0];
    node[15] = 1;
    node[0x1c] = 0x80;
    node[8..12].copy_from_slice(&123u32.to_le_bytes());
    let mut bytes = [0u8; 0x2c];
    bytes[0x28..0x2c].copy_from_slice(&17.5f32.to_le_bytes());
    bytes[0x20..0x24].copy_from_slice(&12.5f32.to_le_bytes());
    let segments = [lycoris_formats::chain::Segment {
        magic: *b"FPS\0",
        offset: 123,
        previous_size: 0,
        next_delta: 0,
        data: &bytes,
    }];
    let read = |data: &[u8], segments: &[lycoris_formats::chain::Segment<'_>]| {
        authored_probe_y_offset(
            &lycoris_formats::ssf::Node {
                offset: 0,
                data,
                name: None,
            },
            segments,
        )
    };
    assert_eq!(read(&node, &segments)?, 17.5);
    let center = |data: &[u8], segments: &[lycoris_formats::chain::Segment<'_>]| {
        authored_bounding_center(
            &lycoris_formats::ssf::Node {
                offset: 0,
                data,
                name: None,
            },
            segments,
        )
    };
    assert_eq!(center(&node, &segments)?, Some([0., 12.5, 0.]));
    assert!(center(&node, &[]).is_err());
    assert!(read(&node, &[]).is_err());
    node[0x18] = 1;
    assert_eq!(center(&node, &[])?, None);
    assert_eq!(read(&node, &[])?.to_bits(), 0);
    Ok(())
}

#[test]
fn selected_projection_uses_shadow_context_and_selected_weight() -> std::io::Result<()> {
    struct Scene {
        contexts: std::cell::RefCell<Vec<usize>>,
    }
    impl TerrainScene for Scene {
        type ObjectId = usize;
        fn attach(&mut self, _: usize, _: bool, _: f32) -> std::io::Result<usize> {
            Err(std::io::Error::other("unexpected attach"))
        }
        fn flags(&self, _: usize) -> std::io::Result<u16> {
            Ok(0)
        }
        fn world_position(&mut self, id: usize) -> std::io::Result<[f32; 3]> {
            match id {
                0 => Ok([1., 10., 3.]),
                1 => Ok([4., 20., 6.]),
                _ => Err(std::io::Error::other("bad id")),
            }
        }
        fn top_parent_y(&self, id: usize) -> std::io::Result<f32> {
            self.contexts.borrow_mut().push(id);
            Ok(if id == 1 { 30. } else { 10. })
        }
    }
    let landscape = lycoris_formats::rlf::Landscape {
        groups: vec![],
        vertices: &[],
        stand_table: None,
        source: &[],
    };
    let mut terrain = TerrainInstance::new(&landscape)?;
    let mut scene = Scene {
        contexts: Default::default(),
    };
    let mut cache = None;
    let mut provider = TerrainHeightProvider {
        terrain: &mut terrain,
        scene: &mut scene,
        query_object: Some(0),
        enabled: true,
        max_triangles_per_group: 1,
        cache: &mut cache,
    };
    let selection = PreparedShadowLights {
        lights: vec![SelectedShadowLight {
            index: 42,
            weight: 0.8,
            projection: Light::Directional([0., 1., 0.]),
        }],
        shared_rate: 0.5,
    };
    let parameters = lycoris_formats::ssf::VolumeShadowParameters {
        caster_node: 0,
        flag_91: true,
        height_fade_enabled: false,
        max_shadows: 1,
        projection_mode: 2,
        parameter_98: 1.,
        plane: [0.; 4],
        colour_scale: 1.,
        height_fade_scale: 1.,
        colour_rgb: [0; 3],
    };
    let runtime = PlaneRuntime {
        caster_position: [f32::NAN; 3],
        flat_direction_threshold: 0.2,
        probe_y_offset: 0.,
        flat_bias: 1.,
        sideways_distance: SidewaysDistance {
            object_850: 1.,
            object_78: 1.,
            camera_278: 1.,
        },
    };
    let objects = ShadowSceneObjects {
        caster: 0,
        shadow: 1,
    };
    let prepared =
        provider.prepare_selected_shadow(&parameters, [0.; 4], &selection, 0, objects, runtime)?;
    assert_eq!(prepared.manager_light_index, 42);
    assert_eq!(prepared.prepared.plane, [0., -1., 0., 31.]);
    // Engine 0x2432AC applies the authored percentage scale (0.01).
    assert_eq!(prepared.prepared.colour_rate, ColourRateUpdate::Set(0.004));
    assert_eq!(provider.query_object, Some(0));
    assert_eq!(*provider.scene.contexts.borrow(), [1, 1]);
    assert!(
        provider
            .prepare_selected_shadow(&parameters, [0.; 4], &selection, 1, objects, runtime)
            .is_err()
    );
    assert!(
        provider
            .prepare_selected_shadow(
                &parameters,
                [0.; 4],
                &selection,
                0,
                objects,
                PlaneRuntime {
                    flat_bias: f32::NAN,
                    ..runtime
                }
            )
            .is_err()
    );
    assert_eq!(provider.query_object, Some(0));
    Ok(())
}
