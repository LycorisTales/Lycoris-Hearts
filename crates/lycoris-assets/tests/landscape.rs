use lycoris_assets::landscape::triangle_height;

#[test]
fn terrain_instance_retains_bindings_and_refreshes_only_live_queries() -> std::io::Result<()> {
    use lycoris_assets::landscape::*;
    struct Scene {
        flags: u16,
        reads: usize,
        attaches: usize,
    }
    impl TerrainScene for Scene {
        type ObjectId = usize;
        fn attach(
            &mut self,
            index: usize,
            disabled: bool,
            visibility: f32,
        ) -> std::io::Result<usize> {
            assert_eq!(visibility, if disabled { 0. } else { 1. });
            self.flags = (self.flags & !0x40) | if disabled { 0x40 } else { 0 };
            self.attaches += 1;
            Ok(index)
        }
        fn flags(&self, _: usize) -> std::io::Result<u16> {
            Ok(self.flags)
        }
        fn world_position(&mut self, _: usize) -> std::io::Result<[f32; 3]> {
            self.reads += 1;
            Ok([10., 20., 30.])
        }
    }
    let header = [0u8; 48];
    let landscape = lycoris_formats::rlf::Landscape {
        groups: vec![lycoris_formats::rlf::Group {
            offset: 0,
            flags: 0x8070,
            id: 1,
            header: &header,
            triangles: &[],
            edges: &[],
        }],
        vertices: &[],
        stand_table: None,
        source: &[],
    };
    let mut terrain = TerrainInstance::<usize>::new(&landscape)?;
    let mut scene = Scene {
        flags: 0,
        reads: 0,
        attaches: 0,
    };
    terrain.bind(
        Some(&[SceneObjectName {
            present: true,
            name: Some(b"RLF_Normal01"),
        }]),
        1,
        &mut scene,
    )?;
    assert_eq!(scene.flags, 0x40);
    let request = BackgroundQuery {
        point: [0.; 3],
        top_parent_y: None,
        enabled: true,
        max_triangles_per_group: 0,
    };
    terrain.query(request, &mut scene)?;
    assert_eq!(scene.reads, 0);
    scene.flags = 0;
    // Non-null empty handler retains the old checked object identity.
    terrain.bind(Some(&[]), 0, &mut scene)?;
    terrain.query(request, &mut scene)?;
    assert_eq!(scene.reads, 1);
    assert_eq!(terrain.group_states()[0].origin, [10., 20., 30.]);
    terrain.query(
        BackgroundQuery {
            enabled: false,
            ..request
        },
        &mut scene,
    )?;
    assert_eq!(scene.reads, 1);
    let owned = terrain.into_binding();
    assert!(owned.retained_bytes() > 0);
    let mut terrain = TerrainInstance::from_binding(&landscape, owned)?;
    assert!(terrain.reset_groups(&[]).is_err());
    terrain.query(request, &mut scene)?;
    assert_eq!(
        scene.reads, 2,
        "detached state keeps the checked attachment"
    );
    terrain.bind(None, 0, &mut scene)?;
    terrain.query(request, &mut scene)?;
    assert_eq!(scene.reads, 2);
    assert_eq!(scene.attaches, 1);
    Ok(())
}

#[test]
fn attachment_binding_matches_prefix_first_live_object_and_preserves_misses() -> std::io::Result<()>
{
    use lycoris_assets::landscape::{
        AttachmentUpdate as Update, SceneObjectName as Name, attachment_update,
    };
    let names = [
        Name {
            present: false,
            name: Some(b"RLF_Normal01"),
        },
        Name {
            present: true,
            name: Some(b"RLF_Normal01_suffix"),
        },
        Name {
            present: true,
            name: Some(b"RLF_Normal01"),
        },
    ];
    assert_eq!(
        attachment_update(0x8070, 1, Some(&names), 3)?,
        Update::Attach {
            object_index: 1,
            disabled: true,
            visibility: 0.
        }
    );
    assert_eq!(
        attachment_update(0x70, 1, Some(&names), 3)?,
        Update::Attach {
            object_index: 1,
            disabled: false,
            visibility: 1.
        }
    );
    assert_eq!(
        attachment_update(0x70, 2, Some(&names), 3)?,
        Update::Preserve
    );
    assert_eq!(attachment_update(0x70, 1, None, 0)?, Update::Clear);
    assert!(attachment_update(0x70, 1, Some(&names), 2).is_err());
    assert!(attachment_update(7, 1, Some(&names), 3).is_err());
    let names = [Name {
        present: true,
        name: Some(b"RLF_EventI5"),
    }];
    assert_eq!(
        attachment_update(1, 255, Some(&names), 1)?,
        Update::Attach {
            object_index: 0,
            disabled: false,
            visibility: 1.
        }
    );
    Ok(())
}

#[test]
fn background_disabled_preserves_cache_and_empty_enabled_uses_parent_y() -> std::io::Result<()> {
    use lycoris_assets::landscape::*;
    let landscape = lycoris_formats::rlf::Landscape {
        groups: vec![],
        vertices: &[],
        stand_table: None,
        source: &[],
    };
    let request = BackgroundQuery {
        point: [0., 7., 0.],
        top_parent_y: Some(25.),
        enabled: false,
        max_triangles_per_group: 0,
    };
    let no_refresh =
        |_: usize, _: &mut GroupState| Err(std::io::Error::other("unexpected refresh"));
    let result = query_background(Some(&landscape), &mut [], request, no_refresh)?;
    assert_eq!(result.height, 7.);
    assert!(result.cache_update.is_none());
    let result = query_background(
        None,
        &mut [],
        BackgroundQuery {
            enabled: true,
            ..request
        },
        no_refresh,
    )?;
    assert_eq!(result.height, 7.);
    assert!(result.cache_update.is_none());
    let result = query_background(
        Some(&landscape),
        &mut [],
        BackgroundQuery {
            enabled: true,
            ..request
        },
        no_refresh,
    )?;
    assert_eq!(result.height, 25.);
    assert_eq!(
        result
            .cache_update
            .ok_or_else(|| std::io::Error::other("missing reset"))?
            .hit_flags,
        0
    );
    assert!(
        query_background(
            Some(&landscape),
            &mut [GroupState {
                flags: 0,
                origin: [0.; 3]
            }],
            BackgroundQuery {
                enabled: true,
                ..request
            },
            no_refresh
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn background_selection_preserves_order_thresholds_and_payload_lanes() -> std::io::Result<()> {
    use lycoris_assets::landscape::{BackgroundSelection, GroupHit};
    let hit = |kind, height, payload| GroupHit {
        triangle: 0,
        kind,
        height,
        payload,
        auxiliary_vertex: (kind == 0).then_some([1.; 4]),
    };
    let mut state = BackgroundSelection::new(28.)?;
    assert_eq!(state.query_y, 0.);
    state.consider(0, 0, &hit(0, -251., 1))?;
    assert_eq!(state.height, 28.);
    for height in [-250., -10., 5., 2., 0., 2.] {
        state.consider(3, 0, &hit(0, height, 0xff000005))?;
    }
    assert_eq!(state.height, 2.);
    assert_eq!(state.normal_payload, 0x03000005);
    state.consider(4, 0x10, &hit(1, 78., 0x12345678))?;
    assert_eq!(state.event_payload, 0x12000078);
    state.consider(4, 0x20, &hit(1, -22., 0x0000ab00))?;
    assert_eq!(state.event_payload, 0x1200ab78);
    state.consider(4, 0x70, &hit(1, 79., 0xffffffff))?;
    assert_eq!(state.event_payload, 0x1200ab78);
    state.consider(5, 0, &hit(2, 0., 1))?;
    assert_eq!(state.camera_payload, 0);
    state.consider(5, 0, &hit(2, 10., 2))?;
    state.consider(6, 0, &hit(2, 5., 3))?;
    assert_eq!(state.camera_payload, 0x06000003);
    state.consider(7, 0, &hit(3, 28., 9))?;
    assert_eq!(state.event_payload, 9);
    assert_eq!(state.hit_flags, 15);
    Ok(())
}

#[test]
fn attachment_refresh_preserves_unattached_state_and_reenables_visible_groups()
-> std::io::Result<()> {
    use lycoris_assets::landscape::GroupState;
    let mut state = GroupState {
        flags: 0x70,
        origin: [1., 2., 3.],
    };
    let no_read = || Err(std::io::Error::other("unexpected matrix read"));
    state.refresh_attachment(None, no_read)?;
    assert_eq!(state.flags, 0x70);
    for hidden in [1, 0x40, 0x41] {
        state.refresh_attachment(Some(hidden), no_read)?;
        assert_eq!(state.flags, 0x8070);
        assert_eq!(state.origin, [1., 2., 3.]);
    }
    // Removing attachment does not undo the previously persisted disabled bit.
    state.refresh_attachment(None, no_read)?;
    assert_eq!(state.flags, 0x8070);
    let mut calls = 0;
    state.refresh_attachment(Some(2), || {
        calls += 1;
        Ok([10., -0., 30.])
    })?;
    assert_eq!(calls, 1);
    assert_eq!(state.flags, 0x70);
    assert_eq!(state.origin[1].to_bits(), 0x8000_0000);
    assert_eq!(state.origin[0], 10.);
    state.refresh_attachment(Some(0x40), no_read)?;
    assert_eq!(state.origin[0], 10.);
    Ok(())
}

#[test]
fn group_query_includes_edges_and_uses_first_triangle() -> std::io::Result<()> {
    use lycoris_assets::landscape::{GroupState, query_group};
    let mut header = [0u8; 48];
    header[0x24..0x28].copy_from_slice(&2f32.to_le_bytes());
    header[0x2c..0x30].copy_from_slice(&2f32.to_le_bytes());
    let mut triangles = [0u8; 24];
    for offset in [0, 12] {
        triangles[offset + 2..offset + 4].copy_from_slice(&1u16.to_le_bytes());
        triangles[offset + 4..offset + 6].copy_from_slice(&2u16.to_le_bytes());
        triangles[offset + 8..offset + 12].copy_from_slice(&(offset as u32 + 5).to_le_bytes());
    }
    let vertices: Vec<u8> = [[0f32, 1., 0., 1.], [2., 5., 0., 1.], [0., 7., 2., 1.]]
        .into_iter()
        .flatten()
        .flat_map(f32::to_le_bytes)
        .collect();
    let group = lycoris_formats::rlf::Group {
        offset: 0,
        flags: 0,
        id: 0,
        header: &header,
        triangles: &triangles,
        edges: &[],
    };
    let state = GroupState {
        flags: 0,
        origin: [10., 20., 30.],
    };
    let hit = query_group(&group, &vertices, state, [12., 999., 30.], 2)?
        .ok_or_else(|| std::io::Error::other("missing edge hit"))?;
    assert_eq!(hit.triangle, 0);
    assert_eq!(hit.payload, 5);
    assert_eq!(hit.height, 25.);
    assert!(hit.auxiliary_vertex.is_some());
    assert!(query_group(&group, &vertices, state, [12., 0., 32.], 2)?.is_none());
    let event = query_group(
        &group,
        &vertices,
        GroupState { flags: 1, ..state },
        [10., 0., 30.],
        2,
    )?
    .ok_or_else(|| std::io::Error::other("missing event hit"))?;
    assert_eq!(event.height, 24.);
    assert!(event.auxiliary_vertex.is_none());
    assert!(
        query_group(
            &group,
            &vertices,
            GroupState {
                flags: 0x8000,
                ..state
            },
            [f32::NAN; 3],
            0
        )?
        .is_none()
    );
    assert!(query_group(&group, &vertices, state, [10., 0., 30.], 1).is_err());
    Ok(())
}

#[test]
fn normal_triangle_height_preserves_slope_translation_and_zero_divisor() -> std::io::Result<()> {
    let triangle = [[0., 1., 0.], [2., 5., 0.], [0., 7., 2.]];
    assert_eq!(triangle_height(triangle, [0.5, 0.5])?, 3.5);
    assert_eq!(triangle_height(triangle, [2., 0.])?, 5.);
    let translated = triangle.map(|v| [v[0] + 10., v[1] - 20., v[2] + 30.]);
    assert_eq!(triangle_height(translated, [10.5, 30.5])?, -16.5);
    assert_eq!(
        triangle_height([[0., -0.5, 0.], [1., -0.5, 0.], [0., -0.5, 1.]], [0.2, 0.3])?,
        -0.5
    );
    // Collinear X/Z, with nonzero X normal: denominator becomes one.
    assert_eq!(
        triangle_height([[0., 2., 0.], [0., 3., 0.], [0., 2., 1.]], [3., 0.])?,
        5.
    );
    assert!(triangle_height(triangle, [f32::NAN, 0.]).is_err());
    assert!(triangle_height([[f32::MAX; 3], [-f32::MAX; 3], [0.; 3]], [0.; 2]).is_err());
    Ok(())
}
