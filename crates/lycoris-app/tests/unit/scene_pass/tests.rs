use super::*;

#[test]
fn retained_node_visibility_is_scoped_to_its_model_and_tree() {
    let visibility = NodeVisibility {
        model: 0,
        hidden: vec![(0, 4), (1, 7)],
    };
    assert!(!visibility.includes(0, Some((0, 4))));
    assert!(!visibility.includes(0, Some((1, 7))));
    assert!(visibility.includes(0, Some((1, 4))));
    assert!(visibility.includes(1, Some((0, 4))));
    assert!(
        visibility.includes(0, None),
        "particles retain their own visibility"
    );
}

#[test]
#[ignore = "requires USA source; retained fountain mesh visibility versus rebuilt packages"]
fn retained_fountain_visibility_matches_rebuilt_geometry() -> io::Result<()> {
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs,
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| other("LYCORIS_GAME_PATH is required"))?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut vfs = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let bytes = vfs.read(&"610/3~0".parse()?)?;
    let packages = [package(0, &bytes)];
    let mut retained = PreparedSceneContent::default();
    retained.prepare(&packages, &[], None)?;
    let original = assemble(&retained.builds, &packages, &retained.particles)?;
    assert!(!original.items.is_empty());
    assert!(original.items.iter().all(|item| item.node.is_some()));
    let nodes: std::collections::BTreeSet<_> =
        original.items.iter().filter_map(|item| item.node).collect();
    for hidden in [
        nodes.iter().copied().step_by(2).collect::<Vec<_>>(),
        nodes.into_iter().collect(),
        Vec::new(),
    ] {
        let visibility = NodeVisibility { model: 0, hidden };
        let mut filtered_packages = [package(0, &bytes)];
        filtered_packages[0].hidden_nodes = &visibility.hidden;
        let mut rebuilt = PreparedSceneContent::default();
        rebuilt.prepare(&filtered_packages, &[], None)?;
        let reference = assemble(&rebuilt.builds, &filtered_packages, &rebuilt.particles)?;
        let selected: Vec<_> = original
            .items
            .iter()
            .zip(&original.list.items)
            .filter(|(item, paint)| visibility.includes(paint.model_index, item.node))
            .collect();
        assert_eq!(selected.len(), reference.items.len());
        for ((item, paint), (expected, expected_paint)) in selected
            .iter()
            .zip(reference.items.iter().zip(&reference.list.items))
        {
            assert_eq!(item.node, expected.node);
            assert_eq!(item.key, expected.key);
            assert_eq!(
                (paint.node_index, paint.record_index),
                (expected_paint.node_index, expected_paint.record_index)
            );
            let vertices = |item: &SceneItem, positions: &[[f32; 3]]| {
                item.triangles
                    .iter()
                    .flat_map(|triangle| {
                        triangle
                            .iter()
                            .map(|index| positions[*index as usize].map(f32::to_bits))
                    })
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                vertices(item, &original.positions),
                vertices(expected, &reference.positions)
            );
        }
        retained.prepare(&packages, &[], None)?;
        assert_eq!(
            retained.stats.rewritten, 0,
            "visibility does not rewrite vertices"
        );
    }
    Ok(())
}

fn persistence_pose(flags: Option<u8>) -> io::Result<lycoris_render::pose::ScenePose> {
    use lycoris_engine::{
        actors::ActorId,
        animation_colour::ColourObjectId,
        session::{ActorPosePresentation, PosePage, PublishedObjectColour},
    };
    let data = [0; 0x90];
    let mut name = [0; 16];
    name[..4].copy_from_slice(b"mesh");
    let tree = lycoris_formats::ssf::Tree {
        flags: 0,
        nodes: (0..3)
            .map(|offset| lycoris_formats::ssf::Node {
                offset,
                data: &data,
                name: Some(&name),
            })
            .collect(),
        commands: Vec::new(),
    };
    let publication = ActorPosePresentation {
        actor: ActorId {
            index: 0,
            generation: 1,
        },
        clip: None,
        frame: 0.0,
        blend: 0.0,
        refusals: 0,
        blended_channels: 0,
        unbound_channels: 0,
        cut_channels: 0,
        tracks: PosePage::shared(Vec::new()),
        billboards: Vec::new(),
        object_colours: Some(vec![PublishedObjectColour {
            object: ColourObjectId {
                tree_offset: 0x200,
                node: 1,
            },
            name,
            value: [0.5, 0.25, 0.75, 1.0],
            value_written: true,
            persistence_flags_59d: flags,
        }]),
        link_parents: Vec::new(),
        target_rolls: Vec::new(),
        dynamics: Vec::new(),
        truncated: 0,
    };
    lycoris_render::pose::ScenePose::from_published(
        &tree,
        0x200,
        &lycoris_render::published::PublishedActor::from_pose(&publication),
    )
    .map(|(pose, _)| pose)
}

#[test]
fn persistence_flags_use_attached_tree_local_node_and_rebuild_fba_flags() -> io::Result<()> {
    use lycoris_assets::assembly::AttachmentSource;
    use lycoris_formats::chain::Segment;
    let pose = persistence_pose(Some(0))?;
    let disabled_pose = persistence_pose(Some(2))?;
    let segments = [
        Segment {
            magic: *b"FSS\0",
            offset: 0x100,
            previous_size: 0,
            next_delta: 0,
            data: &[],
        },
        Segment {
            magic: *b"FPS\0",
            offset: 0x180,
            previous_size: 0,
            next_delta: 0,
            data: &[],
        },
        Segment {
            magic: *b"FSS\0",
            offset: 0x200,
            previous_size: 0,
            next_delta: 0,
            data: &[],
        },
    ];
    let root = lycoris_assets::transform::translated_root([0.0; 3])?;
    let live = LivePlacement {
        root,
        pose: &pose,
        page: 4,
        colour_page: 5,
        node_colour_rates: &[],
        shadow_colour_rate: [1.0; 4],
    };
    let selected = attachment_pose_node(
        Some(&live),
        Some(AttachmentSource {
            tree_segment: 2,
            node: 1,
        }),
        &segments,
    );
    assert_eq!(selected, Some(1));
    assert_eq!(object_persistence_flags(Some(&live), selected), Some(0));
    assert_eq!(
        attachment_pose_node(
            Some(&live),
            Some(AttachmentSource {
                tree_segment: 0,
                node: 1
            }),
            &segments
        ),
        None
    );
    assert_eq!(
        attachment_pose_node(
            Some(&live),
            Some(AttachmentSource {
                tree_segment: 1,
                node: 1
            }),
            &segments
        ),
        None
    );
    assert_eq!(object_persistence_flags(Some(&live), None), None);
    assert_eq!(framebuffer_alpha_flag(None), FLAG_FRAMEBUFFER_ALPHA);
    assert_eq!(framebuffer_alpha_flag(Some(0)), 0);
    assert_eq!(framebuffer_alpha_flag(Some(1)), 0);
    assert_eq!(framebuffer_alpha_flag(Some(2)), FLAG_FRAMEBUFFER_ALPHA);
    assert_eq!(framebuffer_alpha_flag(Some(3)), FLAG_FRAMEBUFFER_ALPHA);
    assert_eq!(framebuffer_alpha_flag(Some(4)), 0);
    assert_eq!(framebuffer_alpha_flag(Some(0x09)), 0);
    assert_eq!(framebuffer_alpha_flag(Some(0x0b)), FLAG_FRAMEBUFFER_ALPHA);
    let scene = package(0, &[]);
    let base = content_key_with_alpha(&scene, Some(&live), 0, 0, false);
    let capped = content_key_with_alpha(&scene, Some(&live), 0, 0, true);
    let disabled = LivePlacement {
        pose: &disabled_pose,
        ..live
    };
    let disabled = content_key_with_alpha(&scene, Some(&disabled), 0, 0, true);
    assert_ne!(base, capped);
    assert_ne!(capped, disabled);
    assert!(base.same_geometry(&capped));
    assert!(!capped.same_geometry(&disabled));
    assert_ne!(pose.paint_identity(), disabled_pose.paint_identity());
    Ok(())
}

#[test]
fn lighting_composes_renderer_rates_and_extra_alpha_once() -> io::Result<()> {
    let mut pose = persistence_pose(Some(0))?;
    pose.multiply_alpha(3, 0.5)?;
    let root = lycoris_assets::transform::translated_root([0.0; 3])?;
    let live = LivePlacement {
        root,
        pose: &pose,
        page: 0,
        colour_page: 0,
        node_colour_rates: &[],
        shadow_colour_rate: [1.0; 4],
    };
    assert_eq!(
        lighting_colour_rate(Some(&live), Some(7), Some(1), [0.5, 2.0, 0.25, 0.5]),
        [0.25, 0.5, 0.1875, 0.25]
    );
    let mut poses = lycoris_render::published::PublishedPoses::default();
    let index = poses.push_stored()?;
    poses.apply_node_alphas(index, 3, &[(1, 0.5)])?;
    let pose = poses
        .get(index)
        .ok_or_else(|| other("extra-alpha pose missing"))?;
    assert!(pose.node(1).extra_alpha_applied);
    let actor = LivePlacement {
        root,
        pose,
        page: 0,
        colour_page: 0,
        node_colour_rates: &[],
        shadow_colour_rate: [1.0; 4],
    };
    assert_eq!(
        lighting_colour_rate(Some(&actor), Some(7), Some(1), [1.0, 1.0, 1.0, 0.5]),
        [1.0, 1.0, 1.0, 0.5]
    );
    Ok(())
}

#[test]
fn a_global_alpha_cap_change_invalidates_the_picture_content_word() {
    let mut packet = crate::playback::FramePacket::default();
    let initial = packet.content_word();
    packet.global_visual.persistence = Some(
        lycoris_engine::world::global_visual::persistence::PersistenceState::ordinary_main_loop(),
    );
    assert_ne!(packet.content_word(), initial);
    packet
        .global_visual
        .persistence
        .as_mut()
        .unwrap()
        .alpha_cap_enabled = false;
    assert_eq!(packet.content_word(), initial);
}

#[test]
fn static_map_constructor_flags_cover_every_tree_and_invalidate_retained_plans() -> io::Result<()> {
    use lycoris_formats::chain::Segment;
    fn tree(nodes: &[(u8, u8, u32)]) -> Vec<u8> {
        let mut data = vec![0; 16];
        for word in [2, 0, nodes.len() as u32, 3] {
            data.extend_from_slice(&word.to_le_bytes());
        }
        for &(category, kind, flags) in nodes {
            let mut node = [0u8; 0x90];
            node[..2].copy_from_slice(&0x90u16.to_le_bytes());
            node[14] = category;
            node[15] = kind;
            node[0x1c..0x20].copy_from_slice(&flags.to_le_bytes());
            data.extend_from_slice(&node);
        }
        data.extend_from_slice(&1u32.to_le_bytes());
        data
    }
    let first = tree(&[(0, 1, 0), (0, 1, 0x80), (0, 1, 0x4000)]);
    let second = tree(&[(2, 8, 0x4080), (0, 1, 0x4000), (0, 0x20, 0)]);
    let segments = [
        Segment {
            magic: *b"FSS\0",
            offset: 0x100,
            previous_size: 0,
            next_delta: 0,
            data: &first,
        },
        Segment {
            magic: *b"FPS\0",
            offset: 0x500,
            previous_size: 0,
            next_delta: 0,
            data: &[],
        },
        Segment {
            magic: *b"FSS\0",
            offset: 0x700,
            previous_size: 0,
            next_delta: 0,
            data: &second,
        },
    ];
    // No sampled pose exists for either tree. Ordinary maps still force FBA
    // on, projected shadows force it off, and volumes keep their birth bit.
    let off = map_constructor_persistence_flags(Some(0x09), &segments)?;
    assert_eq!(
        off,
        BTreeMap::from([
            ((0, 0), 0x0b),
            ((0, 1), 0x09),
            ((0, 2), 0x09),
            ((2, 0), 0x0b),
            ((2, 1), 0x09),
        ])
    );
    let on = map_constructor_persistence_flags(Some(0x0b), &segments)?;
    assert_eq!(on.get(&(0, 1)), Some(&0x09));
    assert_eq!(on.get(&(0, 2)), Some(&0x0b));
    assert_eq!(on.get(&(2, 1)), Some(&0x0b));
    assert!(map_constructor_persistence_flags(None, &segments)?.is_empty());
    let mut map = package(0, &[]);
    map.renderer_constructor_flags_59d = Some(0x09);
    let born_off = content_key(&map, None, 0, 0);
    map.renderer_constructor_flags_59d = Some(0x0b);
    let born_on = content_key(&map, None, 0, 0);
    assert!(born_off.same_slot(&born_on));
    assert!(!born_off.same_geometry(&born_on));
    assert_ne!(born_off, born_on);
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH; validates native renderer alpha in retained full and colour-only builds"]
fn native_polygon_alpha_cap_matches_full_and_retained_colour_rewrites() -> io::Result<()> {
    use lycoris_engine::{
        actors::ActorId,
        animation_colour::ColourObjectId,
        session::{ActorPosePresentation, PosePage, PublishedObjectColour},
    };
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        ssf, vfs,
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| other("LYCORIS_GAME_PATH is required for polygon alpha verification"))?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut files = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let bytes = files.read(&"1207#0.1/1~0".parse().map_err(other)?)?;
    let segments = chain::segments(&bytes, 65536)?;
    let segment = segments
        .iter()
        .find(|segment| segment.magic == *b"FSS\0")
        .ok_or_else(|| other("Jack's source FSS is missing"))?;
    let tree = ssf::parse(segment, 65536, 65536)?;
    let pose = |flags: u8| -> io::Result<lycoris_render::pose::ScenePose> {
        let mut colours = Vec::new();
        for (node, source) in tree.nodes.iter().enumerate() {
            if !matches!(source.category(), 0 | 2) || source.node_type() != 1 {
                continue;
            }
            let mut name = [0; 16];
            if let Some(source) = source.name {
                let count = source.len().min(name.len());
                name[..count].copy_from_slice(&source[..count]);
            }
            colours.push(PublishedObjectColour {
                object: ColourObjectId {
                    tree_offset: segment.offset,
                    node,
                },
                name,
                value: [1.0; 4],
                value_written: true,
                persistence_flags_59d: Some(flags),
            });
        }
        if colours.is_empty() {
            return Err(other("Jack has no native renderer nodes"));
        }
        let publication = ActorPosePresentation {
            actor: ActorId {
                index: 0,
                generation: 1,
            },
            clip: None,
            frame: 0.0,
            blend: 0.0,
            refusals: 0,
            blended_channels: 0,
            unbound_channels: 0,
            cut_channels: 0,
            tracks: PosePage::shared(Vec::new()),
            billboards: Vec::new(),
            object_colours: Some(colours),
            link_parents: Vec::new(),
            target_rolls: Vec::new(),
            dynamics: Vec::new(),
            truncated: 0,
        };
        lycoris_render::pose::ScenePose::from_published(
            &tree,
            segment.offset,
            &lycoris_render::published::PublishedActor::from_pose(&publication),
        )
        .map(|(pose, _)| pose)
    };
    let uncapped_pose = pose(2)?;
    let capped_pose = pose(0)?;
    let packages = [package(1, &bytes)];
    let root = lycoris_assets::transform::translated_root([0.0; 3])?;
    let live = |pose| {
        [Some(LivePlacement {
            root,
            pose,
            page: 1,
            colour_page: 1,
            node_colour_rates: &[],
            shadow_colour_rate: [1.0; 4],
        })]
    };
    let mut lights = materials::LightBindings::empty("native polygon alpha".to_owned());
    lights.ambient = [1.0; 4];
    let options = SceneOptions {
        polygon_alpha_cap_enabled: true,
        ..Default::default()
    };
    let mut retained = PreparedSceneContent::default();
    retained.prepare_picture(
        &packages,
        &live(&uncapped_pose),
        Some(&lights),
        None,
        options,
        None,
    )?;
    let initial = retained.builds[0].vertex_bytes.clone();
    retained.prepare_picture(
        &packages,
        &live(&capped_pose),
        Some(&lights),
        None,
        options,
        None,
    )?;
    assert_eq!(
        retained.stats.shaded_only, 0,
        "+59D changes both lighting alpha and the stored framebuffer-alpha flag"
    );
    assert_eq!(retained.stats.replanned, 1);
    let mut fresh = PreparedSceneContent::default();
    fresh.prepare_picture(
        &packages,
        &live(&capped_pose),
        Some(&lights),
        None,
        options,
        None,
    )?;
    assert_eq!(
        retained.builds[0].vertex_bytes,
        fresh.builds[0].vertex_bytes
    );
    let mut changed = 0;
    for (before, after) in initial.as_chunks::<VERTEX_STRIDE_BYTES>().0.iter().zip(
        retained.builds[0]
            .vertex_bytes
            .as_chunks::<VERTEX_STRIDE_BYTES>()
            .0,
    ) {
        assert_eq!(
            &before[..23],
            &after[..23],
            "position, UV and RGB do not change"
        );
        let before_flags = u32::from_le_bytes(before[24..28].try_into().unwrap());
        let after_flags = u32::from_le_bytes(after[24..28].try_into().unwrap());
        assert_eq!(
            before_flags & !FLAG_FRAMEBUFFER_ALPHA,
            after_flags & !FLAG_FRAMEBUFFER_ALPHA
        );
        assert_eq!(&before[28..], &after[28..], "normals do not change");
        changed += usize::from(before[23] != after[23]);
        assert!(after[23] <= before[23]);
    }
    assert!(changed > 0, "actual native vertex alpha receives the cap");
    let capped = retained.builds[0].vertex_bytes.clone();
    let no_global_cap = SceneOptions {
        polygon_alpha_cap_enabled: false,
        ..options
    };
    retained.prepare_picture(
        &packages,
        &live(&capped_pose),
        Some(&lights),
        None,
        no_global_cap,
        None,
    )?;
    assert_eq!(
        retained.stats.shaded_only, 1,
        "global37F130 alone changes only LIGHTSTATE colour"
    );
    let mut fresh_uncapped = PreparedSceneContent::default();
    fresh_uncapped.prepare_picture(
        &packages,
        &live(&capped_pose),
        Some(&lights),
        None,
        no_global_cap,
        None,
    )?;
    assert_eq!(
        retained.builds[0].vertex_bytes,
        fresh_uncapped.builds[0].vertex_bytes
    );
    retained.prepare_picture(
        &packages,
        &live(&capped_pose),
        Some(&lights),
        None,
        options,
        None,
    )?;
    assert_eq!(retained.stats.shaded_only, 1);
    assert_eq!(retained.builds[0].vertex_bytes, capped);
    retained.prepare_picture(
        &packages,
        &live(&uncapped_pose),
        Some(&lights),
        None,
        options,
        None,
    )?;
    assert_eq!(
        retained.builds[0].vertex_bytes, initial,
        "clearing the flag restores source alpha"
    );
    Ok(())
}

#[path = "particle_relayout_tests.rs"]
mod particle_relayout_tests;

#[test]
fn strict_ribbon_guard_selects_only_activated_missing_states() {
    let line = |vertices| particle_draw::ElementShape::Line {
        vertices,
        extend_line: 1.0,
        width: 1.0,
        tail_alpha_step: 0.0,
    };
    assert_eq!(unsupported_ribbon(line(3), false), None);
    assert_eq!(unsupported_ribbon(line(2), true), None);
    assert_eq!(unsupported_ribbon(line(3), true), Some(3));
    assert_eq!(
        unsupported_ribbon(particle_draw::ElementShape::Sprite, true),
        None
    );
}
use lycoris_render::paint::TextureBinding;

fn bounds(x0: f64, x1: f64) -> PixelBounds {
    PixelBounds {
        minimum: [x0, 0.0],
        maximum: [x1, 2.0],
    }
}

#[test]
fn nvidia_dx12_msaa_boundary_capability_is_narrow() {
    assert!(uses_nvidia_dx12_msaa_boundary(
        wgpu::Backend::Dx12,
        0x10DE,
        4
    ));
    assert!(!uses_nvidia_dx12_msaa_boundary(
        wgpu::Backend::Vulkan,
        0x10DE,
        4
    ));
    assert!(!uses_nvidia_dx12_msaa_boundary(
        wgpu::Backend::Dx12,
        0x1002,
        4
    ));
    assert!(!uses_nvidia_dx12_msaa_boundary(
        wgpu::Backend::Dx12,
        0x10DE,
        1
    ));
}

#[test]
fn same_pass_records_keeps_one_record_draw() {
    let automatic = dx12_pass_policy(None, true);
    assert_eq!(
        automatic,
        Dx12PassPolicy {
            one_public_pass: true,
            split_additive_draws: true,
        }
    );

    let same_pass = dx12_pass_policy(Some(std::ffi::OsStr::new("same-pass")), false);
    assert_eq!(
        same_pass,
        Dx12PassPolicy {
            one_public_pass: true,
            split_additive_draws: true,
        }
    );

    let records = dx12_pass_policy(Some(std::ffi::OsStr::new("records")), true);
    assert_eq!(
        records,
        Dx12PassPolicy {
            one_public_pass: false,
            split_additive_draws: false,
        }
    );

    let same_pass_records = dx12_pass_policy(Some(std::ffi::OsStr::new("SaMe-PaSs-ReCoRdS")), true);
    assert_eq!(
        same_pass_records,
        Dx12PassPolicy {
            one_public_pass: true,
            split_additive_draws: false,
        }
    );

    assert_eq!(
        dx12_pass_policy(None, false),
        Dx12PassPolicy {
            one_public_pass: false,
            split_additive_draws: false,
        }
    );
}

#[test]
fn disjoint_triangle_groups_preserve_order_and_isolate_uncertainty() -> io::Result<()> {
    let (ranges, stats) = group_disjoint_triangles(0, 15, |triangle| match triangle {
        0 => Some(bounds(0.0, 2.0)),
        3 => Some(bounds(4.0, 6.0)),
        6 => Some(bounds(1.0, 3.0)),
        9 => None,
        12 => Some(bounds(8.0, 10.0)),
        _ => None,
    })?;
    assert_eq!(ranges, [0..6, 6..9, 9..12, 12..15]);
    assert_eq!(
        stats,
        DisjointPassStats {
            source_triangles: 5,
            uncertain_triangles: 1,
            offscreen_triangles: 0,
            saved_passes: 1,
            max_group: 2,
        }
    );
    Ok(())
}

#[test]
fn disjoint_triangle_groups_have_a_hard_size_bound() -> io::Result<()> {
    let count = (MAX_DISJOINT_TRIANGLES_PER_PASS as u32 + 1) * 3;
    let (ranges, stats) = group_disjoint_triangles(0, count, |triangle| {
        let x = f64::from(triangle) * 4.0;
        Some(bounds(x, x + 2.0))
    })?;
    assert_eq!(ranges, [0..192, 192..195]);
    assert_eq!(stats.max_group, MAX_DISJOINT_TRIANGLES_PER_PASS);
    assert_eq!(stats.saved_passes, 63);
    Ok(())
}

#[test]
fn projected_bounds_expand_to_fragment_quads_and_refuse_bad_w() {
    let frame = PassViewport {
        target: [128, 128],
        viewport: [0, 0, 128, 128],
    };
    let identity = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let positions = [
        [-0.9, -0.9, 0.0],
        [-0.8, -0.9, 0.0],
        [-0.9, -0.8, 0.0],
        [0.8, 0.8, 0.0],
        [0.9, 0.8, 0.0],
        [0.8, 0.9, 0.0],
    ];
    let Some(left) = triangle_pixel_bounds(&[0, 1, 2], &positions, &identity, frame) else {
        panic!("finite positive w");
    };
    let Some(right) = triangle_pixel_bounds(&[3, 4, 5], &positions, &identity, frame) else {
        panic!("finite positive w");
    };
    assert!(!left.overlaps(right));

    let zero_w = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0; 4],
    ];
    assert!(
        triangle_pixel_bounds(&[0, 1, 2], &positions, &zero_w, frame)
            .unwrap()
            .is_empty()
    );
    assert!(triangle_pixel_bounds(&[0, 1, 2], &[[0.0; 3]; 3], &zero_w, frame).is_none());
}

#[test]
fn alpha_triangle_partition_keeps_absolute_indices_and_intervening_records() -> io::Result<()> {
    let draws = [
        (0usize, 0u32, 3u32),
        (1, 3, 9),
        (0, 12, 6),
        (1, 18, 3),
        (2, 21, 3),
        (1, 24, 0),
        (1, 24, 6),
    ];
    let original = draws;
    let blends = [BlendMode::Opaque, BlendMode::Alpha, BlendMode::Add];
    let ranges = isolate_pass_ranges(&draws, 1..7, |_, (item, _, count)| {
        Ok(if count != 0 && blends[item] == BlendMode::Alpha {
            PassIsolation::Triangles
        } else {
            PassIsolation::Ordinary
        })
    })?;
    assert_eq!(
        ranges,
        [
            ScenePassRange {
                submissions: 1..2,
                indices: Some(3..6),
            },
            ScenePassRange {
                submissions: 1..2,
                indices: Some(6..9),
            },
            ScenePassRange {
                submissions: 1..2,
                indices: Some(9..12),
            },
            ScenePassRange::from(2..3),
            ScenePassRange {
                submissions: 3..4,
                indices: Some(18..21),
            },
            ScenePassRange::from(4..6),
            ScenePassRange {
                submissions: 6..7,
                indices: Some(24..27),
            },
            ScenePassRange {
                submissions: 6..7,
                indices: Some(27..30),
            },
        ],
        "overlapping Alpha triangles can refresh the destination without moving other records"
    );
    assert_eq!(
        draws, original,
        "shadow and filter insertion coordinates stay canonical"
    );
    Ok(())
}

#[test]
fn feedback_triangle_partition_preserves_empty_spans_and_refuses_partial_indices() -> io::Result<()>
{
    assert_eq!(
        isolate_pass_ranges(&[], 0..0, |_, _| Ok(PassIsolation::Triangles))?,
        [ScenePassRange::from(0..0)],
        "an empty span still owns its clear or resolve"
    );
    assert!(
        isolate_pass_ranges(&[(0, 7, 4)], 0..1, |_, _| Ok(PassIsolation::Triangles)).is_err(),
        "an Alpha record cannot expose a partial triangle"
    );
    assert!(
        isolate_pass_ranges(&[(0, u32::MAX - 1, 3)], 0..1, |_, _| {
            Ok(PassIsolation::Triangles)
        })
        .is_err(),
        "feedback index ranges cannot wrap"
    );
    Ok(())
}

#[test]
fn actor_particle_rate_multiplies_the_engine_light_rate_once() {
    assert_eq!(
        combined_particle_colour_rate([0.5, 0.25, 1.0, 0.5], Some([0.8, 0.4, 0.2, 1.0])),
        Some([0.4, 0.1, 0.2, 0.5])
    );
    assert_eq!(combined_particle_colour_rate([1.0; 4], None), None);
    assert_eq!(
        combined_particle_colour_rate([1.0, 1.0, 1.0, 0.0], None),
        Some([1.0, 1.0, 1.0, 0.0])
    );
}

fn item() -> DrawItem {
    DrawItem {
        name: None,
        model_index: 0,
        node_index: 0,
        record_index: 0,
        render_pass: 0,
        clone_passes: 0,
        bucket: 0,
        blend: BlendMode::Opaque,
        texture: Some(TextureBinding {
            reference: [1, 0],
            local_entry: Some(0),
        }),
        triangles: 1,
        inherits_state: false,
        textured: true,
        two_sided: false,
        zmsk: Some(false),
        lit: false,
        second_pass: false,
        sphere_map: false,
        shadow: false,
        screen_locked: false,
        colour_sum: 0.0,
        sphere: None,
        forced_sort_depth: None,
    }
}

#[test]
fn camera_scroll_material_keys_separate_draw_instances_from_ordinary_nodes() -> io::Result<()> {
    let mut draw = item();
    draw.node_index = 42;
    let record = lycoris_formats::texture_order::ScrollRecord {
        index: 0,
        offset: 0,
        slot: 0,
        window: [0, 0, 64, 64],
        far: [0, 0],
        mode: 2,
        id: 0,
        rate_bits: 1.0f32.to_bits(),
    };
    let camera = lycoris_render::map_material::AnimatedBinding {
        texture: None,
        scrolls: vec![lycoris_assets::material_animation::ScrollAnimation::new(
            record, 1,
        )],
    };
    assert_eq!(animated_material_owner_key(&draw, 0, None)?, 42);
    assert_eq!(
        animated_material_owner_key(&draw, 0, Some(&camera))?,
        0x8000_0000
    );
    assert_eq!(
        animated_material_owner_key(&draw, 1, Some(&camera))?,
        0x8000_0001
    );
    Ok(())
}

#[test]
fn zmsk_decides_depth_writing_and_an_unknown_one_writes() {
    let mut source = item();
    assert!(PipelineKey::from_item(&source, BackfacePolicy::default()).depth_write);
    source.zmsk = Some(true);
    assert!(!PipelineKey::from_item(&source, BackfacePolicy::default()).depth_write);
    // An inheriting record cannot answer; the archive says so and this
    // treats it as ZMSK = 0, which SceneStats::unknown_zmsk counts.
    source.zmsk = None;
    assert!(PipelineKey::from_item(&source, BackfacePolicy::default()).depth_write);
}

#[test]
fn two_sidedness_and_the_policy_together_decide_culling() {
    let mut source = item();
    assert_eq!(
        PipelineKey::from_item(&source, BackfacePolicy::CullBackFaces).cull,
        Cull::Back
    );
    assert_eq!(
        PipelineKey::from_item(&source, BackfacePolicy::DrawBothFaces).cull,
        Cull::None
    );
    source.two_sided = true;
    for policy in [BackfacePolicy::CullBackFaces, BackfacePolicy::DrawBothFaces] {
        assert_eq!(PipelineKey::from_item(&source, policy).cull, Cull::None);
    }
}

#[test]
fn named_blends_select_integer_feedback_or_hardware_contributions() {
    let expected = [
        (BlendMode::Opaque, None),
        (BlendMode::Alpha, None),
        (
            BlendMode::Add,
            Some((
                wgpu::BlendFactor::One,
                wgpu::BlendFactor::One,
                wgpu::BlendOperation::Add,
            )),
        ),
        (
            BlendMode::Subtract,
            Some((
                wgpu::BlendFactor::One,
                wgpu::BlendFactor::One,
                wgpu::BlendOperation::ReverseSubtract,
            )),
        ),
    ];
    for (mode, wanted) in expected {
        let mut source = item();
        source.blend = mode;
        let key = PipelineKey::from_item(&source, BackfacePolicy::default());
        assert_eq!(
            key.fragment_entry(),
            if mode == BlendMode::Alpha {
                "fs_feedback"
            } else {
                "fs_main"
            },
            "{mode:?}"
        );
        match (key.blend_state(), wanted) {
            (None, None) => {}
            (Some(state), Some((src, dst, operation))) => {
                assert_eq!(state.color.src_factor, src, "{mode:?}");
                assert_eq!(state.color.dst_factor, dst, "{mode:?}");
                assert_eq!(state.color.operation, operation, "{mode:?}");
                // The GS ALPHA register blends RGB only.
                assert_eq!(state.alpha.src_factor, wgpu::BlendFactor::One);
                assert_eq!(state.alpha.dst_factor, wgpu::BlendFactor::Zero);
            }
            (state, wanted) => panic!("{mode:?}: {state:?} is not {wanted:?}"),
        }
    }
}

#[test]
fn only_add_and_subtract_premultiply_and_only_a_textured_record_samples() {
    assert_eq!(FLAG_GS_ADD_TRUNCATE, 32, "the WGSL Add flag is bit 5");
    assert_eq!(FLAG_GS_SUBTRACT_CEIL, 64, "the WGSL Subtract flag is bit 6");
    let mut source = item();
    source.textured = false;
    let key = PipelineKey::from_item(&source, BackfacePolicy::default());
    let flags = key.shader_flags(AlphaTestPolicy::DominantGreaterZero);
    assert_eq!(flags & FLAG_TEXTURED, 0);
    assert_eq!(flags & FLAG_PREMULTIPLY, 0, "opaque writes Cs as it stands");
    assert_eq!(flags & FLAG_ALPHA_TEST, FLAG_ALPHA_TEST);
    source.textured = true;
    source.blend = BlendMode::Subtract;
    let key = PipelineKey::from_item(&source, BackfacePolicy::default());
    let flags = key.shader_flags(AlphaTestPolicy::Off);
    assert_eq!(flags & FLAG_TEXTURED, FLAG_TEXTURED);
    assert_eq!(flags & FLAG_PREMULTIPLY, FLAG_PREMULTIPLY);
    assert_eq!(flags & FLAG_GS_ADD_TRUNCATE, 0);
    assert_eq!(flags & FLAG_GS_SUBTRACT_CEIL, FLAG_GS_SUBTRACT_CEIL);
    assert_eq!(flags & FLAG_ALPHA_TEST, 0);
    source.blend = BlendMode::Add;
    let add_flags = PipelineKey::from_item(&source, BackfacePolicy::default())
        .shader_flags(AlphaTestPolicy::Off);
    assert_eq!(add_flags & FLAG_GS_ADD_TRUNCATE, FLAG_GS_ADD_TRUNCATE);
    assert_eq!(add_flags & FLAG_PREMULTIPLY, FLAG_PREMULTIPLY);
    assert_eq!(add_flags & FLAG_GS_SUBTRACT_CEIL, 0);
    source.blend = BlendMode::Alpha;
    let alpha_flags = PipelineKey::from_item(&source, BackfacePolicy::default())
        .shader_flags(AlphaTestPolicy::Off);
    assert_eq!(alpha_flags & FLAG_GS_ADD_TRUNCATE, 0);
    assert_eq!(alpha_flags & FLAG_GS_SUBTRACT_CEIL, 0);
    assert_eq!(
        alpha_flags & FLAG_PREMULTIPLY,
        0,
        "Alpha multiplies its signed difference"
    );
    assert_eq!(
        submission_shader_flags(key, AlphaTestPolicy::Off, true) & FLAG_SPHERE_MAP,
        FLAG_SPHERE_MAP
    );
    assert_eq!(
        submission_shader_flags(key, AlphaTestPolicy::Off, false) & FLAG_SPHERE_MAP,
        0
    );
}

#[test]
fn additive_source_is_truncated_before_destination_addition() {
    let (source_byte, alpha_byte, destination_byte) = (255u32, 1u32, 13u32);
    let gs = ((source_byte * alpha_byte) >> 7) + destination_byte;
    let deferred_round =
        (source_byte as f32 * alpha_byte as f32 / 128.0 + destination_byte as f32).round() as u32;
    assert_eq!(gs, 14);
    assert_eq!(deferred_round, 15);
}

#[test]
fn the_key_distinguishes_exactly_the_four_pipeline_inputs() {
    use std::collections::BTreeSet;
    let mut keys = BTreeSet::new();
    for blend in BlendMode::ALL {
        for depth_write in [false, true] {
            for cull in [Cull::None, Cull::Back] {
                for textured in [false, true] {
                    keys.insert(PipelineKey {
                        blend,
                        depth_write,
                        cull,
                        textured,
                    });
                }
            }
        }
    }
    assert_eq!(keys.len(), 4 * 2 * 2 * 2);
    // Two items agreeing on all four share one pipeline.
    let first = PipelineKey::from_item(&item(), BackfacePolicy::default());
    let mut other = item();
    other.node_index = 7;
    other.record_index = 3;
    assert_eq!(
        first,
        PipelineKey::from_item(&other, BackfacePolicy::default())
    );
}

#[test]
fn the_near_plane_is_the_inspection_volumes_own() {
    // clip.z = 0.5 * (view_row2 . p) + 0.5 >= 0 is view_row2 . p >= -1.
    assert_eq!(NEAR_Z, -1.0);
    let policy = clip_policy(None);
    assert_eq!(policy.near_z(), NEAR_Z);
    match policy {
        ClipPolicy::EngineFrustum { screen_scales, .. } => assert_eq!(
            screen_scales, None,
            "an orthographic transform has no sx to pass"
        ),
        other => panic!("{other:?}"),
    }
}

#[test]
fn inspection_orbit_direction_changes_the_sphere_map_eye() -> io::Result<()> {
    let center = [10.0, 20.0, 30.0];
    let along_x = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.5, 0.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let along_y = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.25, 0.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    assert_eq!(inspection_eye(center, &along_x)?, [-1990.0, 20.0, 30.0]);
    assert_eq!(inspection_eye(center, &along_y)?, [10.0, -3980.0, 30.0]);
    Ok(())
}

#[test]
fn a_game_camera_supplies_the_near_plane_the_side_bands_and_the_eye() -> io::Result<()> {
    use lycoris_assets::camera::CameraProjectionState;
    use lycoris_render::{
        near_clip::{self, vertex_survives},
        view::{self, DisplayMode, GameCamera, ScreenPlacement},
    };
    let mut state = CameraProjectionState::background_defaults(640, 448);
    view::apply_system_zoom(&mut state, DisplayMode::FourThree, 1.0)?;
    // Columns X = right, Y = down, Z = forward, translation in column 3.
    let world = [
        [1., 0., 0., 10.],
        [0., 1., 0., 20.],
        [0., 0., 1., 30.],
        [0., 0., 0., 1.],
    ];
    let camera = GameCamera::new(&state, ScreenPlacement::default(), &world)?;
    let [scale_x, scale_y] = camera.screen_scales();
    let policy = clip_policy(Some(&camera));
    // `+0x3DD` is set for a background camera, so `+0x298` is `sx / 16`.
    assert_ne!(state.flag_3dd, 0);
    assert_eq!(policy.near_z(), near_clip::auto_near_plane(scale_x));
    assert_eq!(policy.near_z(), camera.near());
    assert_eq!(scale_y, state.ratio_27c * scale_x);
    match policy {
        ClipPolicy::EngineFrustum {
            screen_scales,
            guard,
            ..
        } => {
            assert_eq!(screen_scales, Some([scale_x, scale_y]));
            assert!(guard.is_none(), "`risky` is viewer-side, not engine");
        }
        other => panic!("{other:?}"),
    }

    assert_eq!(camera_eye(&camera), [10., 20., 30.]);

    // Both policies are scored against the same rows, so the only
    // difference measured is the policy itself.
    let identity = [
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ];
    let rows = camera.clip_rows(&identity);
    let inspection = clip_policy(None);
    let band = near_clip::band_coefficient(scale_x);
    let depth = 100.0f32;
    // |x_view * 2sx/4090| <= z_view, about the window centre.
    let inside = [10.0 + depth / band * 0.5, 20.0, 30.0 + depth];
    let outside = [10.0 + depth / band * 2.0, 20.0, 30.0 + depth];
    assert!(vertex_survives(&policy, &rows, &inside));
    assert!(!vertex_survives(&policy, &rows, &outside));
    assert!(
        vertex_survives(&inspection, &rows, &outside),
        "the near-only reading has no side bands to reject it"
    );
    // And the near plane itself: closer than `+0x298` is rejected.
    let near = [10.0, 20.0, 30.0 + policy.near_z() * 0.5];
    assert!(!vertex_survives(&policy, &rows, &near));
    assert!(
        vertex_survives(&inspection, &rows, &near),
        "the inspection volume's own near plane is -1 in view units"
    );
    Ok(())
}

/// A map is one package: every submission carries `model_index` 0 and the
/// whole package is the receiver, so the resolve point is the end of
/// bucket 0 — the console paints the map's opaque objects, resolves the
/// volumes, then paints everything the transparency buckets hold.
#[test]
fn a_map_paint_list_resolves_at_the_end_of_bucket_zero() -> io::Result<()> {
    let mut list = PaintList::default();
    for (bucket, node) in [(0u8, 0u32), (0, 1), (0, 2), (1, 3), (2, 4), (2, 5)] {
        let mut source = item();
        source.bucket = bucket;
        source.node_index = node;
        source.textured = false;
        source.texture = None;
        list.items.push(source);
    }
    let order = list.paint_order([0.0; 3], DepthPolicy::default())?;
    let receivers = [0u32];
    let resolve_at = list.shadow_resolve_index(&order, &receivers);
    assert_eq!(resolve_at, Some(3));
    let before = SceneSpan::BeforeResolve.range(order.len(), resolve_at);
    let after = SceneSpan::AfterResolve.range(order.len(), resolve_at);
    assert_eq!(before, 0..3);
    assert_eq!(after, 3..6);
    assert_eq!(before.end, after.start, "the spans partition the order");
    for position in before {
        assert_eq!(list.items[order[position]].bucket, 0);
    }
    for position in after {
        assert_ne!(list.items[order[position]].bucket, 0);
    }
    // A map whose terrain bound to nothing is no receiver at all, and then
    // there is no insertion point rather than an invented one.
    assert_eq!(list.shadow_resolve_index(&order, &[]), None);
    Ok(())
}

/// The counter pass has no viewport, so a letterboxed frame folds the
/// viewport transform into the volumes' clip rows. It is the identity when
/// nothing is letterboxed, and it maps NDC exactly as `set_viewport` does.
#[test]
fn the_letterbox_clip_is_the_viewport_transform_and_nothing_else() -> io::Result<()> {
    let clip = [
        [2., 0., 0., 3.],
        [0., 5., 0., 7.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ];
    assert_eq!(letterbox_clip(&clip, None, [1280, 720])?, clip);
    assert_eq!(
        letterbox_clip(&clip, Some([0, 0, 1280, 720]), [1280, 720])?,
        clip
    );
    // 4:3 inside 1280x720 leaves two exact 160-pixel bars.
    let viewport = lycoris_render::view::letterbox_viewport(1280, 720, 4.0 / 3.0)?;
    assert_eq!(viewport, [160, 0, 960, 720]);
    let folded = letterbox_clip(&clip, Some(viewport), [1280, 720])?;
    // x scales by 960/1280 and the bars are exact, so no shift is added.
    assert_eq!(folded[0], [1.5, 0., 0., 2.25]);
    // y fills the target, so row 1 and every other row is untouched.
    assert_eq!(folded[1], clip[1]);
    assert_eq!(folded[2], clip[2]);
    assert_eq!(folded[3], clip[3]);
    // The composition reproduces `set_viewport`: an NDC x of +1 lands on
    // the viewport's right edge, which is 1120 of 1280 pixels.
    let pixel = |ndc: f32, scale: f32, shift: f32| (ndc * scale + shift) * 0.5 * 1280.0 + 640.0;
    assert_eq!(pixel(1.0, 0.75, 0.0), 1120.0);
    assert_eq!(pixel(-1.0, 0.75, 0.0), 160.0);
    Ok(())
}

/// A map placed at model index 0 and a character at 1: the resolve lands
/// between them, every receiver submission is in the first span and every
/// caster submission in the second, and the two spans partition the order.
#[test]
fn the_colour_pass_splits_where_the_console_inserts_the_volume() -> io::Result<()> {
    let mut list = PaintList::default();
    for (model, node) in [(0u32, 0u32), (0, 1), (1, 0), (1, 1)] {
        let mut source = item();
        source.model_index = model;
        source.node_index = node;
        source.textured = false;
        source.texture = None;
        list.items.push(source);
    }
    let order = list.paint_order([0.0; 3], DepthPolicy::default())?;
    let resolve_at = list.shadow_resolve_index(&order, &[0]);
    // Bucket 0 is unsorted, so the order is the object array's own: the two
    // receiver objects, then the two caster objects.
    assert_eq!(resolve_at, Some(2));
    let before = SceneSpan::BeforeResolve.range(order.len(), resolve_at);
    let after = SceneSpan::AfterResolve.range(order.len(), resolve_at);
    assert_eq!(before, 0..2);
    assert_eq!(after, 2..4);
    assert_eq!(before.end, after.start, "the spans partition the order");
    assert_eq!(SceneSpan::All.range(order.len(), resolve_at), 0..4);
    for (span, model) in [(before, 0u32), (after, 1)] {
        for position in span {
            let index = order[position];
            assert_eq!(list.items[index].model_index, model);
        }
    }
    // No receiver: no insertion point, so `All` and `BeforeResolve` agree
    // and nothing is left unpainted.
    let none = list.shadow_resolve_index(&order, &[]);
    assert_eq!(none, None);
    assert_eq!(SceneSpan::BeforeResolve.range(4, none), 0..4);
    assert!(SceneSpan::AfterResolve.range(4, none).is_empty());
    // A resolve point past the end still yields a valid partition.
    assert_eq!(SceneSpan::BeforeResolve.range(4, Some(9)), 0..4);
    assert!(SceneSpan::AfterResolve.range(4, Some(9)).is_empty());
    Ok(())
}

/// The entry script's hide list removes exactly the items of the nodes it
/// names, in the tree it names them in, and nothing else.
///
/// Synthetic: a two-tree package where both trees carry a node 4, plus one
/// item `join_items` could not attribute to a tree. `map_scene` resolves
/// hides per placement, so the tree ordinal is part of the key; keying on
/// the node index alone would take tree 1's node 4 with tree 0's.
#[test]
fn the_entry_scripts_hide_list_drops_only_the_nodes_it_names() {
    let identities = [
        (Some(0usize), 2u32),
        (Some(0), 4),
        (Some(0), 4),
        (Some(0), 5),
        (Some(1), 4),
        (Some(1), 7),
        (None, 4),
    ];
    let mask = hidden_item_mask(&identities, &[(0, 4), (1, 7)]);
    assert_eq!(mask, [false, true, true, false, false, true, false]);
    assert_eq!(mask.iter().filter(|hidden| **hidden).count(), 3);
    // Both records of tree 0's node 4 go, which is what `map_scene` does
    // when it retains `!hide.contains(&item.node_index)`.
    assert!(mask[1] && mask[2]);
    // An unattributed item is never dropped on a bare node index.
    assert!(!mask[6]);
    // The `ScriptVisibility::Ignore` configuration: no hide, no change.
    assert_eq!(hidden_item_mask(&identities, &[]), [false; 7]);
}

// -----------------------------------------------------------------------
// Content rewrites: what a tick writes, what it skips, and what it grows
// -----------------------------------------------------------------------

/// A package with a stated shape and no device, for the bookkeeping the
/// rewrite does before it touches a buffer.
fn build(index: u32, vertices: usize, items: usize, shadows: usize) -> PackageBuild {
    let mut build = PackageBuild::new(Some(materials::PackageId::synthetic(index)));
    build.plan = Some(PackagePlan {
        model_camera_binding: None,
        paint: u64::from(index),
        renderer_constructor_flags_59d: None,
        constructor_persistence: BTreeMap::new(),
        morph: palette_morph::LiveParameters::default(),
        morph_record_digest: 0,
        texture_record_digest: 0,
        static_texture_comparison: false,
        items: (0..items).map(|_| item()).collect(),
        sources: (0..items).map(|record| (0, record)).collect(),
        submissions: (0..items)
            .map(|_| PlannedSubmission {
                segment_index: 0,
                mesh: None,
                material: 0,
                tex1_1: Ok(None),
                multipass_target: None,
                animation: None,
                key: PipelineKey::from_item(&item(), BackfacePolicy::default()),
                flags: 0,
                tint: None,
            })
            .collect(),
        tints: Vec::new(),
        hidden_at_spawn: 0,
        hidden_by_script_items: 0,
        hidden_by_script_nodes: 0,
        empty: false,
    });
    let per_item = vertices.div_ceil(items.max(1));
    for slot in 0..items {
        let base = slot * per_item;
        let count = per_item.min(vertices.saturating_sub(base));
        build.items.push(SceneItem {
            node: None,
            key: PipelineKey::from_item(&item(), BackfacePolicy::default()),
            material: 0,
            tex1_1: Ok(None),
            sphere_map: false,
            multipass_target: None,
            shadow: false,
            vertex_base: base,
            vertex_count: count,
            triangles: vec![[0, 1, 2]],
            bustup: None,
        });
    }
    for vertex in 0..vertices {
        build.positions.push([vertex as f32, index as f32, 0.0]);
        build
            .vertex_bytes
            .extend_from_slice(&[0u8; VERTEX_STRIDE as usize]);
    }
    for _ in 0..shadows {
        build.shadows.push(RetainedShadow {
            framebuffer_alpha_msb: true,
            native: lycoris_engine::animation_shadow::ShadowObject {
                tree_offset: 0,
                node: 0,
                primary: 0,
                class: lycoris_engine::animation_shadow::ShadowClass::Volume,
            },
            model_index: index as u32,
            registration: 0,
            sorted_at_map_attach: false,
            records: Vec::new(),
            projected_parameters: None,
            attachment: None,
            mesh_segment: 0,
            flags: 0,
            parameters: None,
            vertices: vec![[0.0; 3]; 3],
            shadow_position: [0.0; 3],
            caster_position: [0.0; 3],
            caster_light_mask: 0,
            probe_y_offset: 0.0,
            root_local_y: 0.0,
            programmable_colour_rate: [1.0; 4],
        });
        build.sphere_centers.push([0.0; 3]);
    }
    build.stats.items = items;
    build.stats.triangles = items;
    build.bounds = Some(([0.0; 3], [1.0, 1.0, 1.0]));
    build
}

fn package<'a>(model_index: u32, bytes: &'a [u8]) -> ScenePackage<'a> {
    ScenePackage {
        model_camera_binding: None,
        renderer_constructor_flags_59d: None,
        filter_capture_mode: None,
        prepared_materials: None,
        label: format!("package {model_index}"),
        bytes,
        position: [0.0; 3],
        model_index,
        receiver: model_index == 0,
        focus: model_index != 0,
        hidden_nodes: &[],
        palette_morph: palette_morph::LiveParameters::default(),
        node_palette_morphs: &[],
        texture_modifiers: &[],
        static_texture_comparison: false,
        colour_rate: [1.0; 4],
        bustup: None,
    }
}

fn placement(page: u64, x: f32) -> lycoris_assets::transform::NodeMatrices {
    let _ = page;
    let mut rows = [[0.0f32; 4]; 4];
    for (index, row) in rows.iter_mut().enumerate() {
        row[index] = 1.0;
    }
    rows[0][3] = x;
    lycoris_assets::transform::NodeMatrices {
        base: rows,
        world: rows,
    }
}

/// The whole skip rule, stated as one test: a placement writes nothing when
/// its published pose page and its composed root are both unchanged, and
/// writes when either moves. The page half is pointer identity, which is
/// pose identity because the session republishes an unchanged page by `Arc`.
#[test]
fn a_placement_writes_nothing_when_its_page_and_its_root_are_unchanged() {
    let bytes = [0u8; 8];
    let scene = package(1, &bytes);
    let stored = lycoris_render::pose::ScenePose::stored();
    let at = |page: u64, x: f32| LivePlacement {
        root: placement(page, x),
        pose: &stored,
        page,
        colour_page: 0,
        node_colour_rates: &[],
        shadow_colour_rate: [1.0; 4],
    };

    let base = content_key(&scene, Some(&at(0x1000, 4.0)), 0, 0);
    assert_eq!(
        base,
        content_key(&scene, Some(&at(0x1000, 4.0)), 0, 0),
        "the same page at the same place is the same content"
    );
    assert_ne!(
        base,
        content_key(&scene, Some(&at(0x2000, 4.0)), 0, 0),
        "a re-posed actor republished a different page"
    );
    assert_ne!(
        base,
        content_key(&scene, Some(&at(0x1000, 4.25)), 0, 0),
        "a moved actor composed a different root"
    );
    // A signed zero is a different placement, the same rule
    // `TickSnapshot::digest` states.
    assert_ne!(
        content_key(&scene, Some(&at(0x1000, 0.0)), 0, 0),
        content_key(&scene, Some(&at(0x1000, -0.0)), 0, 0)
    );
    // A package with no live placement — the map — is one constant key, so
    // it is never rewritten inside a layout generation.
    assert_eq!(
        content_key(&scene, None, 0, 0),
        content_key(&scene, None, 0, 0)
    );
    assert_ne!(content_key(&scene, None, 0, 0), base);
}

#[test]
fn finite_fog_boundary_reaches_the_emitted_vertex_flag_and_camera_key() -> io::Result<()> {
    let projection = lycoris_assets::camera::CameraProjectionState::background_defaults(640, 448);
    let root = placement(0, 0.0).world;
    let camera = GameCamera::new(
        &projection,
        lycoris_render::view::ScreenPlacement::default(),
        &root,
    )?;
    let prepared = camera.projection_state().prepare_frustum(camera.world())?;
    let culling = lycoris_assets::camera::PreparedFogCulling::from_threshold(Some(1_500.0))?;
    let at_boundary = lycoris_render::paint::BoundingSphere {
        center: [0.0, 0.0, 1_490.0],
        radius: 10.0,
    };
    let before_boundary = lycoris_render::paint::BoundingSphere {
        center: [0.0, 0.0, 1_489.5],
        ..at_boundary
    };
    let at = finite_object_fogged(&culling, &prepared, at_boundary, &root)?;
    let before = finite_object_fogged(&culling, &prepared, before_boundary, &root)?;
    assert!(
        at,
        "native comparison includes threshold == center_z + radius"
    );
    assert!(!before);
    assert_eq!(
        resolved_vertex_flags(FLAG_TEXTURED, at) & FLAG_FOGGED,
        FLAG_FOGGED
    );
    assert_eq!(
        resolved_vertex_flags(FLAG_TEXTURED, before) & FLAG_FOGGED,
        0
    );

    let fog = SceneFog {
        enabled: true,
        a: -195.0,
        b: 675_000.0,
        colour: [30, 51, 46],
        always: false,
        threshold: Some(1_500.0),
    };
    let still_key = fog_content_key(Some(fog), Some(&camera));
    let moved_root = placement(0, 1.0).world;
    let moved_camera = GameCamera::new(
        &projection,
        lycoris_render::view::ScreenPlacement::default(),
        &moved_root,
    )?;
    assert_ne!(still_key, fog_content_key(Some(fog), Some(&moved_camera)));
    assert_ne!(still_key, fog_content_key(Some(fog), None));
    Ok(())
}

/// The licence a colour-lane rewrite runs under, stated as one test.
///
/// `same_geometry` must be true exactly when the positions, UVs, flag
/// words, paint list and shadow corners of the retained build are the ones
/// this picture draws — that is, for a moved light rate or a moved colour
/// half of the pose, and for nothing else. If it were ever true across a
/// moved geometry lane, [`shade_only_content`] would leave last picture's
/// geometry on the GPU.
#[test]
fn only_the_colour_lanes_license_a_colour_lane_rewrite() {
    let bytes = [0u8; 8];
    let scene = package(1, &bytes);
    let stored = lycoris_render::pose::ScenePose::stored();
    let at = |page: u64, colour_page: u64, x: f32| LivePlacement {
        root: placement(page, x),
        pose: &stored,
        page,
        colour_page,
        node_colour_rates: &[],
        shadow_colour_rate: [1.0; 4],
    };

    let base = content_key(&scene, Some(&at(0x1000, 7, 4.0)), 11, 0);
    let lit = content_key(&scene, Some(&at(0x1000, 7, 4.0)), 12, 0);
    let tinted = content_key(&scene, Some(&at(0x1000, 8, 4.0)), 11, 0);
    let posed = content_key(&scene, Some(&at(0x2000, 7, 4.0)), 11, 0);
    let moved = content_key(&scene, Some(&at(0x1000, 7, 4.25)), 11, 0);

    for (label, other) in [
        ("a moved light rate", lit),
        ("a moved modifier quad", tinted),
    ] {
        assert_ne!(base, other, "{label} is a content change");
        assert!(
            base.same_geometry(&other),
            "{label} moves no vertex, so the colour lane alone may be rewritten"
        );
    }
    for (label, other) in [
        ("a moved pose geometry half", posed),
        ("a moved root", moved),
    ] {
        assert!(
            !base.same_geometry(&other),
            "{label} moves vertices and must be written whole"
        );
    }
    // Two keys that agree entirely write nothing at all, which is the case
    // the rewrite loop takes before this one is ever asked.
    assert!(base.same_geometry(&base));
    assert_eq!(base, content_key(&scene, Some(&at(0x1000, 7, 4.0)), 11, 0));
    let named = [lycoris_engine::session::NodeColourRatePresentation {
        node: 2,
        value: [0.5, 0.25, 1.0, 0.75],
    }];
    let named_placement = LivePlacement {
        node_colour_rates: &named,
        ..at(0x1000, 7, 4.0)
    };
    assert_eq!(
        object_colour_rate(Some(&named_placement), Some(2), [1.0; 4]),
        named[0].value
    );
    assert_eq!(
        object_colour_rate(Some(&named_placement), Some(1), [1.0; 4]),
        [1.0; 4]
    );
    let changed = content_key(&scene, Some(&named_placement), 11, 0);
    assert_ne!(base, changed);
    assert!(base.same_geometry(&changed));
}

#[test]
fn retained_palette_value_wins_over_direct_pose_fallback_at_same_record() {
    let mut rows = vec![palette_morph::RecordLiveValue::new(0x104, 0.75)];
    append_direct_palette_records(
        &mut rows,
        [
            palette_morph::RecordLiveValue::new(0x104, 0.25),
            palette_morph::RecordLiveValue::new(0x124, 0.5),
        ],
    );
    assert_eq!(
        rows,
        vec![
            palette_morph::RecordLiveValue::new(0x104, 0.75),
            palette_morph::RecordLiveValue::new(0x124, 0.5),
        ]
    );
}

#[test]
fn exact_palette_record_replans_material_and_filters_other_meshes() {
    use lycoris_engine::animation_colour::ColourObjectId;
    let bytes = [0u8; 8];
    let mut scene = package(1, &bytes);
    let mesh = ColourObjectId {
        tree_offset: 16,
        node: 2,
    };
    let other = ColourObjectId {
        tree_offset: 16,
        node: 3,
    };
    let rows = [
        lycoris_engine::session::NodePaletteMorphPresentation {
            mesh,
            segment_offset: 128,
            record_offset: 0x104,
            slot: 5,
            id: 7,
            variant: 0,
            value: 0.25,
        },
        lycoris_engine::session::NodePaletteMorphPresentation {
            mesh: other,
            segment_offset: 128,
            record_offset: 0x104,
            slot: 5,
            id: 7,
            variant: 0,
            value: 0.75,
        },
    ];
    let base = content_key(&scene, None, 0, 0);
    scene.node_palette_morphs = &rows;
    let changed = content_key(&scene, None, 0, 0);
    assert_ne!(base, changed);
    assert!(!base.same_geometry(&changed));
    assert_eq!(
        mesh_palette_records(&rows, Some(mesh), 128),
        vec![palette_morph::RecordLiveValue::new(0x104, 0.25)]
    );
    assert!(mesh_palette_records(&rows, Some(mesh), 256).is_empty());
    assert_eq!(
        mesh_palette_records(&rows, Some(other), 128),
        vec![palette_morph::RecordLiveValue::new(0x104, 0.75)]
    );
}

#[test]
fn retained_texture_records_filter_exact_mesh_and_replan_material() {
    use lycoris_engine::animation_colour::ColourObjectId;
    use lycoris_engine::animation_texture_modifier::TextureModifierValue;
    use lycoris_engine::session::NodeTextureModifierPresentation;
    let bytes = [0u8; 8];
    let mut scene = package(1, &bytes);
    let mesh = ColourObjectId {
        tree_offset: 16,
        node: 2,
    };
    let other = ColourObjectId {
        tree_offset: 16,
        node: 3,
    };
    let row = |mesh, record_offset, value| NodeTextureModifierPresentation {
        mesh,
        segment_offset: 128,
        record_offset,
        slot: 5,
        id: 7,
        name: [0; 2],
        initial: match value {
            TextureModifierValue::Scroll { .. } => {
                TextureModifierValue::Scroll { counters: [0; 2] }
            }
            TextureModifierValue::Order { .. } => TextureModifierValue::Order { frame: 0 },
            _ => value,
        },
        value,
    };
    let rows = [
        row(
            mesh,
            0x84,
            TextureModifierValue::Scroll { counters: [3, -4] },
        ),
        row(mesh, 0xb4, TextureModifierValue::Order { frame: 2 }),
        row(mesh, 0xe4, TextureModifierValue::Order { frame: 0 }),
        row(
            other,
            0x84,
            TextureModifierValue::Scroll { counters: [9, 9] },
        ),
        row(
            mesh,
            0,
            TextureModifierValue::UvShift {
                lanes: [0.25f32.to_bits(), 0.5f32.to_bits()],
            },
        ),
    ];
    let base = content_key(&scene, None, 0, 0);
    scene.texture_modifiers = &rows;
    let changed = content_key(&scene, None, 0, 0);
    assert_ne!(base, changed);
    assert!(!base.same_geometry(&changed));
    use lycoris_render::map_material::{LiveTextureRecord, LiveTextureValue};
    assert_eq!(
        mesh_texture_records(&rows, Some(mesh), 128),
        vec![
            LiveTextureRecord {
                offset: 0x84,
                value: LiveTextureValue::Scroll([3, -4])
            },
            LiveTextureRecord {
                offset: 0xb4,
                value: LiveTextureValue::Order(2)
            },
            LiveTextureRecord {
                offset: 0xe4,
                value: LiveTextureValue::Order(0)
            },
        ]
    );
    assert!(mesh_texture_records(&rows, Some(mesh), 256).is_empty());
    assert_eq!(
        mesh_texture_records(&rows, Some(other), 128),
        vec![LiveTextureRecord {
            offset: 0x84,
            value: LiveTextureValue::Scroll([9, 9])
        },]
    );
    let authored = row(
        mesh,
        0xe4,
        TextureModifierValue::Scroll { counters: [0, 0] },
    );
    assert!(mesh_texture_records(&[authored], Some(mesh), 128).is_empty());
    assert_eq!(texture_record_digest(&[authored]), 0);
    let reset = [
        row(mesh, 0xb4, TextureModifierValue::Order { frame: 0 }),
        row(mesh, 0xe4, TextureModifierValue::Order { frame: 0 }),
    ];
    assert!(mesh_texture_records(&reset, Some(mesh), 128).is_empty());
    assert_eq!(texture_record_digest(&reset), 0);
    scene.static_texture_comparison = true;
    let authored_comparison = content_key(&scene, None, 0, 0);
    assert_ne!(changed, authored_comparison);
    assert!(!changed.same_geometry(&authored_comparison));
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH; verifies map166 wall fade in retained vertex buffers"]
fn map166_wall_fade_reaches_retained_colours_without_rebuilding_geometry() -> io::Result<()> {
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        ssf, vfs,
    };
    let path =
        std::env::var_os("LYCORIS_GAME_PATH").ok_or_else(|| other("LYCORIS_GAME_PATH required"))?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut files = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let bytes = files.read(&"532/3~0".parse()?)?;
    let segments = chain::segments(&bytes, 65536)?;
    let segment = segments
        .iter()
        .find(|s| s.magic == *b"FSS\0")
        .ok_or_else(|| other("map166 FSS absent"))?;
    let tree = ssf::parse(segment, 65536, 65536)?;
    let packages = [package(0, &bytes)];
    let mut retained = PreparedSceneContent::default();
    let mut previous = None;
    for alpha in [0.0, 0.25, 0.5, 0.75, 1.0, 0.5, 0.0] {
        let mut pose = lycoris_render::pose::ScenePose::stored();
        pose.multiply_node_alphas(
            tree.nodes.len(),
            &(0..tree.nodes.len())
                .map(|i| (i, alpha))
                .collect::<Vec<_>>(),
        )?;
        let parts = lycoris_render::map_pose::pose_digest_parts(&pose);
        let live = [Some(LivePlacement {
            root: lycoris_assets::transform::translated_root([0.0; 3])?,
            pose: &pose,
            page: parts.geometry,
            colour_page: parts.colour,
            node_colour_rates: &[],
            shadow_colour_rate: [1.0; 4],
        })];
        retained.prepare(&packages, &live, None)?;
        let mut fresh = PreparedSceneContent::default();
        fresh.prepare(&packages, &live, None)?;
        let vertices = &retained.builds[0].vertex_bytes;
        assert!(!vertices.is_empty());
        assert_eq!(
            vertices, &fresh.builds[0].vertex_bytes,
            "retained fade alpha={alpha}"
        );
        let sum: u64 = vertices
            .chunks_exact(VERTEX_STRIDE_BYTES)
            .map(|v| u64::from(v[COLOUR_LANE_OFFSET + 3]))
            .sum();
        if let Some((old_alpha, old_sum)) = previous {
            if alpha > old_alpha {
                assert!(sum > old_sum, "fade alpha must reach the vertices");
            }
            if alpha < old_alpha {
                assert!(sum < old_sum, "fade back out must reach the vertices");
            }
            if alpha < 1.0 && old_alpha < 1.0 {
                assert_eq!(
                    retained.stats.shaded_only, 1,
                    "fade should keep the geometry cache"
                );
            }
        }
        previous = Some((alpha, sum));
    }
    Ok(())
}

/// The reusable worker path versus a fresh preparation at every sampled
/// pose. Game data is supplied explicitly; an absent fixture is a failure
/// when this opt-in test is run, never a passing skipped comparison.
#[test]
#[ignore = "requires read-only map6 game assets and GPU; LYCORIS_PARTICLE_PROBE=1 enables buffer readback"]
fn floor_morph_reaches_retained_worker_and_gpu_vertex_buffers()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::geometry_view::{CaptureTarget, GeometryView};
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs,
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH").ok_or("game path missing")?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut files = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let scene = files.read(&"212/3~0".parse()?)?;
    let saf = files.read(&"212/4~0".parse()?)?;
    let poses = [283.0, 343.0, 283.0]
        .into_iter()
        .map(|frame| {
            lycoris_render::map_pose::sample_map_pose(
                &scene,
                Some(&saf),
                65536,
                Default::default(),
                34.29516,
                Some(frame),
            )?
            .ok_or_else(|| other("map pose missing"))
        })
        .collect::<io::Result<Vec<_>>>()?;
    let floor = poses[0]
        .rows
        .iter()
        .find(|row| row.name == "kasann02")
        .and_then(|row| row.node)
        .ok_or("floor node missing")?;
    let packages = [package(0, &scene)];
    let root = lycoris_assets::transform::translated_root([0.0; 3])?;
    let live = |index: usize| {
        [Some(LivePlacement {
            root,
            pose: &poses[index].pose,
            page: lycoris_render::map_pose::pose_digest(&poses[index].pose),
            colour_page: 0,
            node_colour_rates: &[],
            shadow_colour_rate: [1.0; 4],
        })]
    };
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let mut prepared = PreparedSceneContent::default();
    prepared.prepare(&packages, &live(0), None)?;
    let mut view = GeometryView::new_with_scene_content(
        &device,
        &queue,
        &packages,
        &live(0),
        CaptureTarget::console_draw_target(),
        SceneOptions::default(),
        None,
        Some(&prepared),
    )?;
    let mut frames = Vec::new();
    for step in 0..3 {
        if step > 0 {
            prepared.prepare(&packages, &live(step), None)?;
            view.rewrite_scene_content(
                &device,
                &queue,
                &packages,
                &live(step),
                None,
                Some(&prepared),
            )?;
        }
        let built = prepared.builds.first().ok_or("worker package missing")?;
        let plan = built.plan.as_ref().ok_or("worker plan missing")?;
        let index = plan
            .items
            .iter()
            .position(|item| item.node_index as usize == floor)
            .ok_or("floor draw missing")?;
        let item = built.items.get(index).ok_or("floor item missing")?;
        let begin = item.vertex_base * VERTEX_STRIDE as usize;
        let length = item.vertex_count * VERTEX_STRIDE as usize;
        let expected = &built.vertex_bytes[begin..begin + length];
        let gpu = view.scene();
        assert!(
            gpu.vertices.usage().contains(wgpu::BufferUsages::COPY_SRC),
            "set LYCORIS_PARTICLE_PROBE=1"
        );
        let base = gpu
            .offsets
            .first()
            .ok_or("map GPU offset missing")?
            .vertex_base as u64
            * VERTEX_STRIDE
            + begin as u64;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("floor morph vertex receipt"),
            size: length as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(&gpu.vertices, base, &readback, 0, length as u64);
        queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        device.poll(wgpu::PollType::wait_indefinitely())?;
        receiver.recv()??;
        let bytes = readback.slice(..).get_mapped_range()?;
        assert_eq!(
            &*bytes, expected,
            "GPU upload equals retained worker output at step{step}"
        );
        let positions: Vec<_> = bytes
            .as_chunks::<VERTEX_STRIDE_BYTES>()
            .0
            .iter()
            .map(|vertex| vertex[..12].to_vec())
            .collect();
        frames.push(positions);
        drop(bytes);
        readback.unmap();
    }

    let moved = frames[0]
        .iter()
        .zip(&frames[1])
        .filter(|(a, b)| a != b)
        .count();
    println!(
        "floor GPU vertices {} changed {moved}; replay exact",
        frames[0].len()
    );
    assert_eq!(frames[0].len(), 16);
    assert_eq!(moved, 12);
    assert_eq!(frames[0], frames[2]);
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH; run explicitly for worker geometry verification"]
fn worker_geometry_matches_fresh_geometry_over_rotating_picture_sets() -> io::Result<()> {
    use lycoris_formats::{
        fas,
        source::{DEFAULT_READ_LIMIT, open_source},
        ssf, vfs,
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| other("LYCORIS_GAME_PATH is required for geometry verification"))?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut vfs = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let bytes = vfs.read(&"1207#0.1/1~0".parse()?)?;
    let animation_bytes = vfs.read(&"1207#1.1/2".parse()?)?;
    let light_bytes = vfs.read(&"212/3~0".parse()?)?;
    let lights = materials::LightBindings::from_packages("212/3~0", &[&light_bytes])?
        .ok_or_else(|| other("map 6 must provide light bindings"))?;
    let segments = chain::segments(&bytes, 65536)?;
    let tree_segment = segments
        .iter()
        .find(|segment| segment.magic == *b"FSS\0")
        .ok_or_else(|| other("Jack must provide an FSS hierarchy"))?;
    let tree = ssf::parse(tree_segment, 65536, 65536)?;
    let animation = fas::parse(&animation_bytes, 4096, fas::Limits::default())?
        .ok_or_else(|| other("Jack's animation must provide HFAS"))?;
    let packages = [package(1, &bytes)];
    let mut slots: [PreparedSceneContent; 3] = std::array::from_fn(|_| Default::default());
    let mut first_vertices = Vec::new();
    let mut moved = false;
    for step in 0..24u16 {
        let pose = lycoris_render::pose::ScenePose::sample(
            &tree,
            tree_segment.offset,
            &animation,
            f32::from(step) * 1.5,
            false,
        )?;
        let live = [Some(LivePlacement {
            root: lycoris_assets::transform::translated_root([f32::from(step) * 0.25, 1.5, -0.75])?,
            pose: &pose,
            page: u64::from(step) + 1,
            colour_page: 0,
            node_colour_rates: &[],
            shadow_colour_rate: [1.0; 4],
        })];
        let mut fresh = PackageBuild::new(None);
        let mut context = ContentContext::new(SceneOptions::default(), Some(&lights));
        prepare_package_content(
            None,
            &packages[0],
            live[0].as_ref(),
            &mut context,
            &mut Vec::new(),
            &mut fresh,
        )?;
        let slot = &mut slots[usize::from(step) % 3];
        slot.prepare(&packages, &live, Some(&lights))?;
        let built = slot
            .builds
            .first()
            .ok_or_else(|| other("worker lost package"))?;
        assert!(!built.vertex_bytes.is_empty());
        assert_eq!(
            built.vertex_bytes, fresh.vertex_bytes,
            "vertex bytes at step {step}"
        );
        assert_eq!(built.stats, fresh.stats, "record counts at step {step}");
        assert_eq!(built.items.len(), fresh.items.len());
        for (actual, expected) in built.items.iter().zip(&fresh.items) {
            assert_eq!(actual.triangles, expected.triangles);
            assert_eq!(actual.key, expected.key);
        }
        assert_eq!(built.shadows.len(), fresh.shadows.len());
        for (actual, expected) in built.shadows.iter().zip(&fresh.shadows) {
            let bits = |shadow: &RetainedShadow| {
                shadow
                    .vertices
                    .iter()
                    .flatten()
                    .chain(&shadow.shadow_position)
                    .chain(&shadow.caster_position)
                    .chain(&shadow.programmable_colour_rate)
                    .map(|value| value.to_bits())
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                bits(actual),
                bits(expected),
                "shadow corners at step {step}"
            );
        }
        if step == 0 {
            first_vertices.clone_from(&built.vertex_bytes);
        }
        moved |= first_vertices != built.vertex_bytes;
        slot.prepare(&packages, &live, Some(&lights))?;
        assert_eq!(
            slot.stats.rewritten, 0,
            "unchanged picture performs no CPU rewrite"
        );
    }
    assert!(moved, "the test exercised changing geometry");
    assert!(slots.iter().all(|slot| slot.builds[0].unpack.hits() > 0));
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH; checks native package visibility transitions"]
fn all_hidden_package_is_empty_and_reappears_without_stale_geometry() -> io::Result<()> {
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        ssf, vfs,
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| other("LYCORIS_GAME_PATH is required"))?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut vfs = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let bytes = vfs.read(&"1207#0.1/1~0".parse()?)?;
    let segments = chain::segments(&bytes, 65536)?;
    let mut hidden = Vec::new();
    for (ordinal, segment) in segments
        .iter()
        .filter(|segment| segment.magic == *b"FSS\0")
        .enumerate()
    {
        let tree = ssf::parse(segment, 65536, 65536)?;
        hidden.extend((0..tree.nodes.len()).map(|node| (ordinal, node as u32)));
    }
    let pose = lycoris_render::pose::ScenePose::stored();
    let live = [Some(LivePlacement {
        root: lycoris_assets::transform::translated_root([0.0; 3])?,
        pose: &pose,
        page: 1,
        colour_page: 0,
        node_colour_rates: &[],
        shadow_colour_rate: [1.0; 4],
    })];
    let mut packages = [package(1, &bytes)];
    let mut prepared = PreparedSceneContent::default();
    prepared.prepare(&packages, &live, None)?;
    let original = assemble(&prepared.builds, &packages, &prepared.particles)?;
    assert!(!original.items.is_empty());
    assert!(!original.vertex_bytes.is_empty());

    packages[0].hidden_nodes = &hidden;
    prepared.prepare(&packages, &live, None)?;
    assert!(prepared.valid);
    assert!(
        prepared.builds[0]
            .plan
            .as_ref()
            .is_some_and(|plan| plan.empty)
    );
    assert!(prepared.builds[0].stats.hidden_by_script_items > 0);
    let invisible = assemble(&prepared.builds, &packages, &prepared.particles)?;
    assert!(invisible.positions.is_empty());
    assert!(invisible.vertex_bytes.is_empty());
    assert!(invisible.items.is_empty());
    assert!(invisible.shadows.is_empty());
    assert_eq!(invisible.index_capacity, 0);
    prepared.prepare(&packages, &live, None)?;
    assert_eq!(
        prepared.stats.rewritten, 0,
        "an unchanged hidden picture remains valid"
    );

    packages[0].hidden_nodes = &[];
    prepared.prepare(&packages, &live, None)?;
    let restored = assemble(&prepared.builds, &packages, &prepared.particles)?;
    assert_eq!(restored.vertex_bytes, original.vertex_bytes);
    assert_eq!(restored.items.len(), original.items.len());
    assert_eq!(restored.index_capacity, original.index_capacity);
    Ok(())
}

#[test]
fn failed_worker_preparation_cannot_be_submitted_as_valid_content() {
    let bytes = [0xff; 32];
    let mut prepared = PreparedSceneContent::default();
    assert!(prepared.prepare(&[package(1, &bytes)], &[], None).is_err());
    assert!(!prepared.valid);
    prepared.invalidate();
    assert!(prepared.builds.is_empty());
    assert!(prepared.keys.is_empty());
}

/// Everything a rewrite may **not** change: the slot's package, its hides,
/// its paint ordinal and its role. Those minted the material identity, the
/// paint order and the buffer offsets, so a composition that moved one is a
/// scene replacement and `rewrite_content` refuses it rather than resolving
/// one package's references against another's decoded images.
#[test]
fn a_slot_that_changed_package_is_not_rewritable() {
    let first = [0u8; 8];
    let second = [0u8; 8];
    let stored = lycoris_render::pose::ScenePose::stored();
    let live = LivePlacement {
        root: placement(0, 0.0),
        pose: &stored,
        page: 7,
        colour_page: 0,
        node_colour_rates: &[],
        shadow_colour_rate: [1.0; 4],
    };
    let key = content_key(&package(1, &first), Some(&live), 0, 0);
    assert!(key.same_slot(&content_key(&package(1, &first), Some(&live), 0, 0)));
    assert!(
        !key.same_slot(&content_key(&package(1, &second), Some(&live), 0, 0)),
        "another package's bytes are another slot"
    );
    assert!(
        !key.same_slot(&content_key(&package(2, &first), Some(&live), 0, 0)),
        "another paint ordinal is another slot"
    );
    assert!(
        !key.same_slot(&content_key(&package(1, &first), None, 0, 0)),
        "a package that stopped being a live placement is another slot"
    );
    // A move is exactly what a rewrite is for, so it stays the same slot.
    let moved = LivePlacement {
        root: placement(0, 9.0),
        pose: &stored,
        page: 8,
        colour_page: 0,
        node_colour_rates: &[],
        shadow_colour_rate: [1.0; 4],
    };
    assert!(key.same_slot(&content_key(&package(1, &first), Some(&moved), 0, 0)));
    assert_ne!(key, content_key(&package(1, &first), Some(&moved), 0, 0));
}

/// Assembly records where each package landed, and a splice writes back
/// over exactly that range. The item splice is skipped when the plan was
/// reused, because then only the vertices the submissions index moved.
#[test]
fn a_rewritten_package_is_spliced_over_the_range_it_already_occupies() -> io::Result<()> {
    let bytes = [0u8; 8];
    let packages = [package(0, &bytes), package(1, &bytes), package(2, &bytes)];
    let builds = vec![build(0, 6, 2, 1), build(1, 4, 1, 0), build(2, 8, 2, 2)];
    let assembled = assemble(&builds, &packages, &ParticleBuild::default())?;
    assert_eq!(
        assembled
            .offsets
            .iter()
            .map(|offset| (offset.vertex_base, offset.item_base, offset.shadow_base))
            .collect::<Vec<_>>(),
        vec![(0, 0, 0), (6, 2, 1), (10, 3, 1)],
        "each package is concatenated after the one before it"
    );
    assert_eq!(assembled.positions.len(), 18);
    assert_eq!(assembled.vertex_bytes.len(), 18 * VERTEX_STRIDE as usize);
    assert_eq!(assembled.items.len(), 5);
    assert_eq!(assembled.list.items.len(), 5);
    assert_eq!(assembled.shadows.len(), 3);
    assert_eq!(assembled.stats.items, 5);
    assert_eq!(assembled.receivers, vec![0], "only package 0 is a receiver");
    // Every item's triangles were rebased by its package's own start.
    assert_eq!(assembled.items[2].vertex_base, 6);
    assert_eq!(assembled.items[2].triangles, vec![[6, 7, 8]]);
    assert_eq!(assembled.items[3].triangles, vec![[10, 11, 12]]);

    let mut positions = assembled.positions.clone();
    let mut items = assembled.items.clone();
    let mut list = PaintList {
        items: assembled.list.items.clone(),
    };
    let mut shadows = assembled.shadows.clone();
    let mut centers = assembled.sphere_centers.clone();
    let mut replacement = build(9, 4, 1, 0);
    replacement.positions = vec![[42.0, 0.0, 0.0]; 4];
    splice_package(
        &replacement,
        assembled.offsets[1],
        false,
        SceneBuffers {
            positions: &mut positions,
            items: &mut items,
            list: &mut list,
            shadows: &mut shadows,
            centers: &mut centers,
        },
    )?;
    assert_eq!(
        positions[6..10],
        [[42.0, 0.0, 0.0]; 4],
        "the moved package's vertices were written in place"
    );
    assert_eq!(
        positions[..6],
        assembled.positions[..6],
        "the packages either side of it are untouched"
    );
    assert_eq!(positions[10..], assembled.positions[10..]);
    assert_eq!(
        items[2].triangles,
        vec![[6, 7, 8]],
        "a reused plan keeps its submissions and their triangles"
    );
    Ok(())
}

/// A splice may never write past the range the package holds: that would
/// draw one placement's vertices through another's indices.
#[test]
fn a_splice_refuses_a_package_whose_shape_moved() -> io::Result<()> {
    let bytes = [0u8; 8];
    let packages = [package(0, &bytes), package(1, &bytes)];
    let builds = vec![build(0, 4, 1, 0), build(1, 4, 1, 0)];
    let assembled = assemble(&builds, &packages, &ParticleBuild::default())?;
    let mut positions = assembled.positions.clone();
    let mut items = assembled.items.clone();
    let mut list = PaintList {
        items: assembled.list.items.clone(),
    };
    let mut shadows = assembled.shadows.clone();
    let mut centers = assembled.sphere_centers.clone();
    let grown = build(1, 9, 1, 0);
    let refusal = splice_package(
        &grown,
        assembled.offsets[1],
        false,
        SceneBuffers {
            positions: &mut positions,
            items: &mut items,
            list: &mut list,
            shadows: &mut shadows,
            centers: &mut centers,
        },
    );
    assert!(
        refusal.is_err(),
        "a package that grew cannot keep its offsets; the scene is re-laid out instead"
    );
    Ok(())
}

/// The per-picture line a report quotes is a count of what reached the GPU.
#[test]
fn a_rewrite_reports_what_it_skipped_and_what_it_wrote() {
    let rewrite = ContentRewrite {
        placements: 9,
        unchanged: 7,
        rewritten: 2,
        replanned: 1,
        shaded_only: 1,
        shade_refused: 0,
        colour_bytes: 4_096,
        grown: 0,
        relaid_out: false,
        vertex_bytes: 150_528,
        items: 247,
        diagnostics: 0,
        unpack_hits: 34,
        unpack_misses: 0,
        unpack_bytes: 2_097_152,
        particle_engines: 0,
        particle_quads: 0,
        particles_rewritten: false,
    };
    assert_eq!(
        rewrite.unchanged + rewrite.rewritten,
        rewrite.placements,
        "every placement is either skipped or written"
    );
    let summary = rewrite.summary();
    assert!(summary.contains("7 unchanged"), "{summary}");
    assert!(
        summary.contains("2 rewritten (1 re-planned, 1 colour-lane only, 0 colour-lane"),
        "{summary}"
    );
    assert!(summary.contains("colour-lane refused)"), "{summary}");
    assert!(
        summary.contains("150528 vertex byte(s) (4096 colour byte(s))"),
        "the colour-lane share of what was written is reported, not inferred: {summary}"
    );
    assert!(!summary.contains("re-laid out"), "{summary}");
    assert!(
        summary.contains("unpack 34 hit / 0 miss, 2097152 retained byte(s)"),
        "the retained unpack is reported per picture, not inferred: {summary}"
    );
    let grown = ContentRewrite {
        grown: 1,
        relaid_out: true,
        ..rewrite
    };
    assert!(grown.summary().contains("1 buffer(s) grown"));
    assert!(grown.summary().contains("scene re-laid out"));
}

/// The scene's figures are the sum of its packages'; the two that are not
/// per-package are set by the pass and never accumulated.
#[test]
fn scene_statistics_are_the_sum_of_their_packages() {
    let mut total = SceneStats::default();
    total.accumulate(&SceneStats {
        items: 3,
        triangles: 30,
        shadow_items: 1,
        distinct_pipelines: 99,
        rejected_triangles: 99,
        ..SceneStats::default()
    });
    total.accumulate(&SceneStats {
        items: 4,
        triangles: 40,
        empty_packages: 1,
        ..SceneStats::default()
    });
    assert_eq!(total.items, 7);
    assert_eq!(total.triangles, 70);
    assert_eq!(total.shadow_items, 1);
    assert_eq!(total.empty_packages, 1);
    assert_eq!(
        (total.distinct_pipelines, total.rejected_triangles),
        (0, 0),
        "the pipeline count and the rejection count belong to the pass, not a package"
    );
}

/// The inspection orbit fits the focus packages; with none it fits the
/// whole scene, which is what a rewrite has to reproduce every time the
/// bounds move.
#[test]
fn the_fitted_view_follows_the_focus_packages() -> io::Result<()> {
    let bytes = [0u8; 8];
    let packages = [package(0, &bytes), package(1, &bytes)];
    let mut builds = vec![build(0, 4, 1, 0), build(1, 4, 1, 0)];
    builds[0].bounds = Some(([-100.0; 3], [100.0; 3]));
    builds[1].bounds = Some(([-1.0; 3], [1.0; 3]));
    let (scene, focus, receiver) = package_boxes(&builds, &packages);
    assert_eq!(scene, Some(([-100.0; 3], [100.0; 3])));
    assert_eq!(focus, Some(([-1.0; 3], [1.0; 3])), "package 1 is the focus");
    assert_eq!(
        receiver,
        Some(([-100.0; 3], [100.0; 3])),
        "package 0 is the receiver"
    );
    let (center, extent) = fitted_view(focus)?;
    assert_eq!(center, [0.0; 3]);
    assert!((extent - 2.0).abs() < 1e-6, "{extent}");
    assert!(
        fitted_view(None).is_err(),
        "a scene with no bounds is refused, never fitted to an invented box"
    );
    Ok(())
}

#[test]
fn model_camera_binding_changes_scene_slot_and_preserves_bustup_context() {
    use lycoris_engine::session::ModelCameraBinding;
    let bytes = [0; 8];
    let mut ordinary = package(1, &bytes);
    let unbound = content_key(&ordinary, None, 0, 0);
    ordinary.model_camera_binding = Some(ModelCameraBinding::Attached);
    let attached = content_key(&ordinary, None, 0, 0);
    assert!(!unbound.same_slot(&attached));
    ordinary.model_camera_binding = Some(ModelCameraBinding::Inherited);
    let clone = content_key(&ordinary, None, 0, 0);
    assert!(!attached.same_slot(&clone));
    ordinary.bustup = Some(BustupDraw {
        slot: 1,
        offset: [0.0, 0.0, 700.0],
        rotation: [0.0; 3],
        nudge: [0.0; 3],
        widescreen: false,
        scissor: None,
    });
    let portrait = content_key(&ordinary, None, 0, 0);
    assert_eq!(
        portrait.model_camera_binding,
        Some(ModelCameraBinding::Inherited)
    );
    assert_eq!(portrait.bustup, Some(1));
    assert!(!clone.same_geometry(&portrait));
}

#[test]
#[ignore = "requires GPU and original USA LYCORIS_GAME_PATH"]
fn original_countdown_marked_model_keeps_ordinary_subcamera_when_main_camera_moves()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::geometry_view::{CaptureTarget, FrameRequest, GeometryView};
    use lycoris_engine::session::ModelCameraBinding;
    use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
    use lycoris_render::view::ordinary_sub_camera;
    let path = std::env::var_os("LYCORIS_GAME_PATH").ok_or("LYCORIS_GAME_PATH is required")?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut files = lycoris_formats::vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    // Original MODEL1 for native character4174, not synthetic digits/art.
    let bytes = files.read(&"2300#0.1/1~0".parse()?)?;
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let base = ordinary_sub_camera([576, 416])?;
    let mut moved_world = *base.world();
    moved_world[0][3] = 10_000.0;
    let moved = GameCamera::new(base.projection_state(), Default::default(), &moved_world)?;
    let render = |binding, main: &GameCamera| -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let mut object = package(1, &bytes);
        object.model_camera_binding = binding;
        let packages = [object];
        let mut prepared = PreparedSceneContent::default();
        prepared.prepare(&packages, &[None], None)?;
        let items = &prepared.builds[0]
            .plan
            .as_ref()
            .ok_or("countdown plan missing")?
            .items;
        assert!(!items.is_empty());
        assert!(
            items
                .iter()
                .all(|item| item.screen_locked == binding.is_some())
        );
        if binding == Some(ModelCameraBinding::Attached) {
            assert!(
                items
                    .iter()
                    .all(|item| item.bucket == lycoris_render::bucket::SCREEN_LOCKED)
            );
        }
        let view = GeometryView::new_with_scene_content(
            &device,
            &queue,
            &packages,
            &[None],
            CaptureTarget::console_draw_target(),
            SceneOptions {
                sub_camera_dimensions: Some([576, 416]),
                ..Default::default()
            },
            None,
            Some(&prepared),
        )?;
        view.render_frame(
            &device,
            &queue,
            &FrameRequest {
                projected: &[],
                clip: main.wgpu_clip()?,
                view: *main.view(),
                viewport: None,
                background: wgpu::Color::BLACK,
                shadows: &[],
                camera: Some(main),
                focus: None,
                shadow_clip: None,
            },
        )?;
        Ok(view.read_pixels(&device, &queue)?)
    };
    let first = render(Some(ModelCameraBinding::Attached), &base)?;
    assert!(first.chunks_exact(4).any(|pixel| pixel[..3] != [0, 0, 0]));
    assert_eq!(render(Some(ModelCameraBinding::Attached), &moved)?, first);
    assert_eq!(render(Some(ModelCameraBinding::Inherited), &moved)?, first);
    let unbound = render(None, &moved)?;
    assert!(unbound.chunks_exact(4).all(|pixel| pixel[..3] == [0, 0, 0]));
    Ok(())
}

/// Exercise both upload writers with one lit record, the unlit LIGHTSTATE
/// shader, a Lambert record missing a normal, and a node with no LIGHTSTATE.
/// No asset, device, or alternate shader implementation is involved.
#[test]
fn renderer_rates_reach_full_and_retained_vertices_once() -> io::Result<()> {
    use lycoris_assets::assembly::{AttachmentSource, Instance};
    use lycoris_formats::{
        chain::Segment,
        fps::Geometry,
        model::{Mesh, Prepared},
    };
    let mut fss = vec![0; 16];
    for word in [2u32, 0, 2, 3] {
        fss.extend_from_slice(&word.to_le_bytes());
    }
    for kind in [1u8, 0x20] {
        let mut node = [0u8; 0x90];
        node[..2].copy_from_slice(&0x90u16.to_le_bytes());
        node[4..8].copy_from_slice(&(-1i32).to_le_bytes());
        node[15] = kind;
        for offset in [0x30, 0x44, 0x48, 0x4c, 0x60, 0x74, 0x78, 0x7c] {
            node[offset..offset + 4].copy_from_slice(&1.0f32.to_le_bytes());
        }
        fss.extend_from_slice(&node);
    }
    fss.extend_from_slice(&1u32.to_le_bytes());
    let segments = [Segment {
        magic: *b"FSS\0",
        offset: 0x200,
        previous_size: 0,
        next_delta: 0,
        data: &fss,
    }];
    let instances: Vec<_> = [3, 0, 2, 0]
        .into_iter()
        .enumerate()
        .map(|(record, normals)| Instance {
            attachment: Some(AttachmentSource {
                tree_segment: 0,
                node: usize::from(record == 3),
            }),
            // Geometry has already been unpacked for this writer fixture. There
            // is no source FPS carrying a UV-shift/Fresnel operation.
            segment_index: 1,
            shadow_flags: 0,
            shadow_parameters: None,
            prepared: Prepared {
                meshes: vec![Mesh {
                    geometry: Geometry {
                        record_offset: 0,
                        positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
                        triangles: vec![[0, 1, 2]],
                        colours: Some(vec![[128, 64, 96, 128]; 3]),
                        normals: Some(vec![[0.0, 1.0, 0.0]; normals]),
                        uvs: None,
                    },
                    material: None,
                }],
                materials: Vec::new(),
                outgoing: Default::default(),
            },
        })
        .collect();
    let mut plan = build(0, 0, 4, 0).plan.take().unwrap();
    plan.sources = (0..4).map(|instance| (instance, 0)).collect();
    for (index, item) in plan.items.iter_mut().enumerate() {
        item.lit = matches!(index, 0 | 2);
        item.blend = BlendMode::Alpha;
        item.node_index = u32::from(index == 3);
    }
    for (submission, item) in plan.submissions.iter_mut().zip(&plan.items) {
        submission.key = PipelineKey::from_item(item, BackfacePolicy::default());
        submission.flags = submission
            .key
            .shader_flags(AlphaTestPolicy::DominantGreaterZero);
    }
    let discarded = |build: &PackageBuild| {
        let state = ClipState {
            index_base: 19,
            output: build
                .items
                .iter()
                .flat_map(|item| item.triangles.iter().flatten().copied())
                .collect(),
            ..Default::default()
        };
        (0..build.items.len())
            .map(|item| {
                alpha_test_discards_triangle(
                    std::slice::from_ref(build),
                    &[PackageOffsets::default()],
                    build.items.len(),
                    &build.items,
                    &state,
                    item,
                    19 + item as u32 * 3,
                )
            })
            .collect::<Vec<_>>()
    };
    // A real parsed RGBA selection makes loss of the modifier observable.
    let mut idom = vec![0; 16 + 0x24];
    idom[16..18].copy_from_slice(&1u16.to_le_bytes());
    idom[18..20].copy_from_slice(&1u16.to_le_bytes());
    idom[20..24].copy_from_slice(&0x24u32.to_le_bytes());
    for (channel, rate) in [0.5f32, 1.0, 1.0, 1.0].into_iter().enumerate() {
        idom[24 + channel * 4..28 + channel * 4].copy_from_slice(&rate.to_le_bytes());
    }
    let tint = lycoris_formats::physique::parse_rgba(
        &Segment {
            magic: *b"IDOM",
            offset: 0,
            previous_size: 0,
            next_delta: 0,
            data: &idom,
        },
        Default::default(),
    )?;
    plan.tints.push(materials::RgbaTint {
        mesh_segment: 1,
        owner_tree_offset: 0x200,
        owner_node: 2,
        initial: tint.initial,
        selection: tint.selection,
    });
    for submission in &mut plan.submissions {
        submission.tint = Some(0);
    }
    let package = package(0, &[]);
    let root = lycoris_assets::transform::translated_root([0.0; 3])?;
    let mut bindings = materials::LightBindings::empty("renderer ownership fixture".to_owned());
    bindings.ambient = [1.0; 4];
    for lights in [Some(&bindings), None] {
        let mut retained: Option<PackageBuild> = None;
        for rate in [0.0, 0.25, 0.5, 1.0, 0.25, 0.0] {
            let mut pose = lycoris_render::pose::ScenePose::stored();
            pose.set_node_colour_rate(0x200, 2, 0, [rate; 4])?;
            pose.set_node_colour_rate(0x200, 2, 1, [rate; 4])?;
            let live = LivePlacement {
                root,
                pose: &pose,
                page: 1,
                colour_page: rate.to_bits() as u64,
                node_colour_rates: &[],
                shadow_colour_rate: [1.0; 4],
            };
            let mut fresh = PackageBuild::new(None);
            fresh.shade.lit_scene = lights.is_some();
            let mut context = ContentContext::new(SceneOptions::default(), lights);
            write_posed_content(
                &PosedStage {
                    plan: &plan,
                    instances: &instances,
                    segments: &segments,
                    package: &package,
                    placement: Some(&live),
                    root,
                    scale_flags: lycoris_assets::transform::ScaleFlagMode::ForceInherit,
                    package_fogged: false,
                    replanned: true,
                },
                &mut context,
                &mut Vec::new(),
                &mut fresh,
            )?;
            assert_eq!(
                fresh.shade.shaded,
                if lights.is_some() {
                    vec![true, true, false, false]
                } else {
                    vec![false; 4]
                }
            );
            let expected = [64u8, 64, 96, 128].map(|byte| (f32::from(byte) * rate) as u8);
            for vertex in fresh.vertex_bytes.chunks_exact(VERTEX_STRIDE_BYTES) {
                assert_eq!(
                    &vertex[COLOUR_LANE_OFFSET..COLOUR_LANE_OFFSET + 4],
                    &expected,
                    "full write: lights={} rate={rate}",
                    lights.is_some()
                );
            }
            assert_eq!(
                discarded(&fresh),
                vec![rate == 0.0; 4],
                "fresh shader bytes"
            );
            fresh.shade.complete = true;
            fresh.plan = Some(plan.clone());
            if let Some(prior) = retained.as_mut() {
                let before = prior.vertex_bytes.clone();
                shade_only_content(Some(&live), &context, package.colour_rate, prior)?;
                assert_eq!(
                    discarded(prior),
                    vec![rate == 0.0; 4],
                    "colour-only rewrite must requalify zero/nonzero alpha"
                );
                assert_eq!(
                    prior.vertex_bytes,
                    fresh.vertex_bytes,
                    "retained write: lights={} rate={rate}",
                    lights.is_some()
                );
                for (old, new) in before
                    .chunks_exact(VERTEX_STRIDE_BYTES)
                    .zip(prior.vertex_bytes.chunks_exact(VERTEX_STRIDE_BYTES))
                {
                    assert_eq!(&old[..COLOUR_LANE_OFFSET], &new[..COLOUR_LANE_OFFSET]);
                    assert_eq!(
                        &old[COLOUR_LANE_OFFSET + 4..],
                        &new[COLOUR_LANE_OFFSET + 4..]
                    );
                }
                assert_eq!(
                    prior.shade.stored,
                    vec![[128, 64, 96, 128]; 12],
                    "raw colours survive zero fade"
                );
            } else {
                retained = Some(fresh);
            }
        }
    }
    Ok(())
}

#[test]
fn geometry_free_filter_packages_still_require_a_scene_draw() -> io::Result<()> {
    use crate::wave_filter_pass::{PreparedBlockFilter, PreparedFilter};
    let mut prepared = PreparedSceneContent::default();
    prepared.prepare(&[], &[], None)?;
    assert!(!prepared.has_non_geometry_draws());
    let wave = lycoris_render::wave_filter::WaveFilter {
        angular_samples: 4,
        radial_samples: 4,
        depth_always: true,
        blend_index: 0,
        angles: [0.0; 3],
        amplitudes: [0.0; 3],
        inner_radius: 0.0,
        outer_radius: 1.0,
        inner_colour: [128; 4],
        outer_colour: [128; 4],
        texture_scale: [1.0; 2],
    };
    let mut package = build(0, 0, 0, 0);
    package.wave_filters.push(PreparedFilter {
        mesh: wave.mesh()?,
        instance: lycoris_render::wave_filter::Instance {
            tree_offset: 0,
            node: 0,
            world: placement(0, 0.0).world,
            filter: wave,
        },
    });
    prepared.builds.push(package);
    assert!(
        prepared.has_non_geometry_draws(),
        "LFVW without ordinary mesh items"
    );
    prepared.builds[0].wave_filters.clear();
    let block = lycoris_render::block_filter::BlockFilter {
        columns: 4,
        rows: 4,
        depth_always: true,
        blend_index: 0,
        first_wave: [0.0; 3],
        second_wave: [0.0; 3],
        half_extent: [1.0; 2],
        colour: [128; 4],
        texture_scale: [1.0; 2],
    };
    prepared.builds[0].block_filters.push(PreparedBlockFilter {
        mesh: block.mesh()?,
        instance: lycoris_render::block_filter::Instance {
            tree_offset: 0,
            node: 0,
            world: placement(0, 0.0).world,
            filter: block,
        },
    });
    assert!(
        prepared.has_non_geometry_draws(),
        "LFLB without ordinary mesh items"
    );
    prepared.builds[0].block_filters.clear();
    assert!(
        !prepared.has_non_geometry_draws(),
        "filter package retired its draws"
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA LYCORIS_GAME_PATH; same-frame actor RGBA cache transitions"]
fn actor_rgba_only_changes_refresh_retained_content_at_the_same_frame() -> io::Result<()> {
    use lycoris_assets::animation::{Pose, Sample, Scratch, sample_into_with_entry_frames};
    use lycoris_engine::{animation_driver::ClipAddress, world::EventAssets};
    use lycoris_formats::{
        fas::{self, Animation, Channel, ControllerClass, HFAS_VERSION, Keys, Track},
        kods::Kods,
    };
    use lycoris_render::pose::ScenePose;

    let path =
        std::env::var_os("LYCORIS_GAME_PATH").ok_or_else(|| other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, build, _) =
        lycoris_session_assets::SourceAssets::open(std::path::Path::new(&path))?;
    assert_eq!(build, lycoris_core::GameBuild::Usa);
    let bytes = assets
        .selected_model_chain_for_probe(lycoris_core::DiskIndex(2301), Some(1))?
        .ok_or_else(|| other("4175 model1 absent"))?
        .to_vec();
    assert_eq!(
        lycoris_core::sha256::Sha256::digest_hex(&bytes),
        "8528056e54b2c262136343e67240af7a5e8244ca9594cc8fc3241c6b56694af2"
    );
    let segments = chain::segments(&bytes, 65_536)?;
    let segment = segments
        .iter()
        .find(|segment| segment.magic == *b"FSS\0")
        .ok_or_else(|| other("4175 FSS absent"))?;
    let tree = lycoris_formats::ssf::parse(segment, 65_536, 65_536)?;
    let mut packages = [package(0, &bytes)];
    // Event8001/10 attaches this ordinary, non-clone model. The real worker
    // uses its authored SSF+8C camera bit and attached-model screen bucket.
    packages[0].model_camera_binding = Some(lycoris_engine::session::ModelCameraBinding::Attached);
    let root = lycoris_assets::transform::translated_root([0.0; 3])?;
    let glyphs = [7usize, 9, 11, 13, 15, 17, 19, 21];
    let source_set = assets
        .animation_set_source(lycoris_core::DiskIndex(2301), 0x1401)?
        .ok_or_else(|| other("4175 slot2 source set absent"))?;
    let address = ClipAddress {
        disk: lycoris_core::DiskIndex(2301),
        set: 0x1401,
        index: 16,
        slot: 2,
    };
    let offset = Kods::parse(&source_set, 0)?
        .internal_address(address.member() as usize)?
        .ok_or_else(|| other("4175 motion16 member absent"))?;
    let source_animation = fas::parse(&source_set[offset..], 65_536, fas::Limits::default())?
        .ok_or_else(|| other("4175 motion16 FAS absent"))?;
    let source_frame = source_animation
        .tracks
        .iter()
        .find(|track| track.name_bytes().starts_with(b"logo_"))
        .and_then(|track| track.channels.iter().find(|channel| channel.type_id == 73))
        .and_then(|channel| match &channel.keys {
            Keys::Float(keys) => keys.first().map(|key| key.time),
            _ => None,
        })
        .ok_or_else(|| other("motion16 authored alpha entry absent"))?;
    // The archive starts every glyph hidden. Keep motion16's real rotation
    // and visibility channels at its authored entry; only the six RGBA test
    // inputs vary. The separate source component test covers motion15's
    // retained local transforms and the later apply-once publication.
    // Public already-sampled APIs bind all lanes to the actual glyph names.
    let tracks = glyphs
        .into_iter()
        .map(|mesh| {
            let name = tree.nodes[mesh]
                .name
                .ok_or_else(|| other("glyph name absent"))?;
            assert_eq!(tree.nodes[mesh].floats::<1>(0x20)?, [0.0]);
            let mesh_segment = tree.nodes[mesh]
                .referenced_segment(&segments)?
                .expect("source glyph FPS");
            let stored = lycoris_formats::model::prepare(
                &segments[mesh_segment],
                lycoris_formats::fps::POSITION_DIVISOR,
                lycoris_formats::fps::Record::polygon_vif_profile(),
                lycoris_render::scene::BuildOptions::default().limits,
            )?;
            assert_eq!(stored.meshes.len(), 1);
            assert_eq!(stored.meshes[0].geometry.positions.len(), 4);
            assert_eq!(stored.meshes[0].geometry.triangles.len(), 2);
            assert_eq!(
                stored.meshes[0]
                    .geometry
                    .colours
                    .as_ref()
                    .expect("source glyph colour packet")
                    .as_slice(),
                &[[128, 128, 128, 53]; 4]
            );
            let source = source_animation
                .tracks
                .iter()
                // Both source records own the same fixed-width 16-byte name.
                .find(|track| track.name.as_ref() == name)
                .ok_or_else(|| other("motion16 glyph track absent"))?;
            assert_eq!(
                source
                    .channels
                    .iter()
                    .map(|channel| channel.type_id)
                    .collect::<Vec<_>>(),
                [5, 23, 73]
            );
            let Keys::Float(visibility) = &source.channels[1].keys else {
                panic!("motion16 visibility Float keys");
            };
            assert_eq!(visibility.len(), 2);
            assert!(visibility.iter().all(|key| key.value == 1.0));
            assert_eq!(visibility[0].time, source_frame);
            let mut channels = [(68, 0), (73, 0), (71, 0), (71, 1), (71, 2), (71, 3)]
                .into_iter()
                .map(|(type_id, axis)| Channel {
                    offset: 0,
                    raw_out_of_range: [0; 2],
                    axis,
                    slot: 0,
                    type_id,
                    key_count: 0,
                    size: 16,
                    per_object_flag: 0,
                    parameter_kind: 0,
                    unknown_0e: [0; 2],
                    class: ControllerClass::for_type(type_id),
                    parameter: Vec::new().into(),
                    keys: Keys::Undecoded,
                    spare: Vec::new().into(),
                    data: Vec::new().into(),
                })
                .collect::<Vec<_>>();
            channels.extend(source.channels[..2].iter().cloned());
            Ok(Track {
                offset: 0,
                name: name.to_vec().into(),
                flags: 0,
                channel_count: channels.len() as i16,
                unknown_16: 0,
                name_hash: lycoris_render::pose::name_hash(name),
                unknown_1c: 0,
                channels,
            })
        })
        .collect::<io::Result<Vec<_>>>()?;
    let animation = Animation {
        header_offset: 0,
        track_count: tracks.len() as u32,
        controller_count: tracks.iter().map(|track| track.channels.len() as u32).sum(),
        version: HFAS_VERSION,
        duration: source_animation.duration,
        flags: [0; 2],
        header_unknown: [0; 14],
        track_offsets: vec![0; tracks.len()],
        tracks,
    };
    let mut retained = PreparedSceneContent::default();
    let mut previous: Option<Vec<u8>> = None;
    let mut first_paint = None;
    // All pictures have the same model, placement and animation frame. These
    // are modifier multipliers, independent of the renderer colour-rate gate.
    // Exercise absolute RGB/alpha, all partial lanes and a retained full quad.
    let cases = [
        (None, None, [None; 4]),
        (None, Some(1.0), [None; 4]),
        (Some([0.25, 0.5, 0.75]), Some(1.0), [None; 4]),
        (
            Some([0.25, 0.5, 0.75]),
            Some(1.0),
            [Some(0.75), None, None, None],
        ),
        (
            Some([0.25, 0.5, 0.75]),
            Some(1.0),
            [Some(0.75), Some(0.25), None, None],
        ),
        (
            Some([0.25, 0.5, 0.75]),
            Some(1.0),
            [Some(0.75), Some(0.25), Some(0.5), None],
        ),
        (
            Some([0.25, 0.5, 0.75]),
            Some(1.0),
            [Some(0.75), Some(0.25), Some(0.5), Some(0.5)],
        ),
        (None, None, [Some(1.0); 4]),
        (None, None, [None; 4]),
    ];
    // Source vertices are RGB128/alpha53. Native modifier application
    // multiplies then truncates, so an alpha multiplier0.5 produces byte26.
    let expected_colours = [
        [128, 128, 128, 0],
        [128, 128, 128, 53],
        [32, 64, 96, 53],
        [96, 64, 96, 53],
        [96, 32, 96, 53],
        [96, 32, 64, 53],
        [96, 32, 64, 26],
        [128, 128, 128, 53],
        [128, 128, 128, 0],
    ];
    let mut scratch = Scratch::new();
    scratch.prepare(&animation)?;
    for (step, (rgb, alpha, components)) in cases.into_iter().enumerate() {
        let mut sampled = Pose::prepare(&animation)?;
        sample_into_with_entry_frames(
            &animation,
            false,
            &mut sampled,
            &mut scratch,
            |_, channel| (channel >= 6).then_some(source_frame),
        )?;
        assert!(sampled.refusals().is_empty());
        for (track, source) in animation.tracks.iter().enumerate() {
            let samples = [rgb.map(Sample::Vector), alpha.map(Sample::Scalar)]
                .into_iter()
                .chain(components.map(|lane| lane.map(Sample::Scalar)));
            for (channel, sample) in samples.enumerate() {
                if let Some(sample) = sample {
                    assert!(sampled.write_sample(
                        track,
                        channel,
                        &source.channels[channel],
                        sample
                    ));
                }
            }
        }
        let pose = ScenePose::apply_actor(
            &tree,
            segment.offset,
            &animation,
            source_frame,
            &sampled,
            false,
        )?;
        for (track, mesh) in glyphs.into_iter().enumerate() {
            assert_eq!(pose.bindings()[track].node, Some(mesh));
            let node = pose.node(mesh);
            assert_eq!(node.visibility, Some(1.0));
            assert!(node.rotation.is_some());
            assert_eq!(node.rgba_colour, rgb);
            assert_eq!(node.rgba_alpha, alpha);
            assert_eq!(node.rgba_components, components);
        }
        let (paint, page) = crate::picture_worker::actor_pose_words_for_test(&pose, &segments)?;
        assert_eq!(pose.frame(), source_frame);
        assert_eq!(
            *first_paint.get_or_insert(paint),
            paint,
            "RGBA must keep the paint plan"
        );
        let live = [Some(LivePlacement {
            root,
            pose: &pose,
            page,
            colour_page: 0, // Actual actor composition contract.
            node_colour_rates: &[],
            shadow_colour_rate: [1.0; 4],
        })];
        retained.prepare(&packages, &live, None)?;
        let mut fresh = PreparedSceneContent::default();
        fresh.prepare(&packages, &live, None)?;
        let built = &retained.builds[0];
        let plan = built.plan.as_ref().expect("source glyph paint plan");
        assert_eq!(plan.items.len(), glyphs.len());
        assert_eq!(built.items.len(), glyphs.len());
        for mesh in glyphs {
            let matches = plan
                .items
                .iter()
                .enumerate()
                .filter(|(_, item)| item.node_index == mesh as u32)
                .collect::<Vec<_>>();
            assert_eq!(matches.len(), 1, "glyph {mesh} at step{step}");
            let (index, item) = matches[0];
            assert!(item.screen_locked);
            assert_eq!(item.bucket, 12);
            assert_eq!(item.triangles, 2);
            assert_eq!(built.items[index].vertex_count, 4);
            assert_eq!(built.items[index].triangles.len(), 2);
        }
        let vertices = built.vertex_bytes.clone();
        assert_eq!(vertices.len(), glyphs.len() * 4 * VERTEX_STRIDE_BYTES);
        for vertex in vertices.chunks_exact(VERTEX_STRIDE_BYTES) {
            assert_eq!(
                &vertex[COLOUR_LANE_OFFSET..COLOUR_LANE_OFFSET + COLOUR_LANE_BYTES],
                &expected_colours[step],
                "actual glyph RGBA bytes at step{step}"
            );
        }
        assert_eq!(
            vertices, fresh.builds[0].vertex_bytes,
            "stale RGBA at step{step}"
        );
        if let Some(previous) = previous {
            assert_ne!(
                vertices, previous,
                "transition must change rendered colour at step{step}"
            );
            assert_eq!(retained.stats.unchanged, 0);
            assert_eq!(retained.stats.rewritten, 1);
            assert_eq!(retained.stats.replanned, 0);
            for (before, after) in previous
                .chunks_exact(VERTEX_STRIDE_BYTES)
                .zip(vertices.chunks_exact(VERTEX_STRIDE_BYTES))
            {
                assert_eq!(&before[..COLOUR_LANE_OFFSET], &after[..COLOUR_LANE_OFFSET]);
                assert_eq!(
                    &before[COLOUR_LANE_OFFSET + COLOUR_LANE_BYTES..],
                    &after[COLOUR_LANE_OFFSET + COLOUR_LANE_BYTES..]
                );
            }
        }
        previous = Some(vertices);
        // Repeating the same input still reaches the real unchanged-content gate.
        retained.prepare(&packages, &live, None)?;
        assert_eq!(retained.stats.unchanged, 1);
        assert_eq!(retained.stats.rewritten, 0);
    }
    Ok(())
}

// Map 249: Lhana02..07 draw WLD_Lhana01's FPS as attachment instances. Their
// own RGBA tracks run on the free background counter, but they own no RGBA
// modifier, so retail never binds them; the shared modifier holds
// WLD_Lhana01's day-frame value and the bulbs stay in the day colour.
#[test]
fn an_attachment_instance_reads_the_rgba_modifier_from_its_owner() -> io::Result<()> {
    use lycoris_render::pose::{NodePose, ScenePose};
    let instance = NodePose {
        rgba_colour: Some([1.0, 1.0, 1.0]),
        rgba_alpha: Some(1.0),
        rgba_components: [Some(0.5), None, None, None],
        colour_rate: [0.25, 0.5, 0.75, 1.0],
        colour_rate_written: true,
        ..NodePose::default()
    };
    let owner = NodePose {
        rgba_colour: Some([0.8, 0.75, 0.7]),
        ..NodePose::default()
    };
    let merged = with_modifier_lanes(instance, Some(owner));
    assert_eq!(merged.rgba_colour, Some([0.8, 0.75, 0.7]));
    assert_eq!(merged.rgba_alpha, None);
    assert_eq!(merged.rgba_components, [None; 4]);
    // The object colour rate (+0x560) is the instance's own, not a modifier lane.
    assert_eq!(merged.colour_rate, [0.25, 0.5, 0.75, 1.0]);
    assert!(merged.colour_rate_written);

    // An owner the sampled pose never animates contributes no lane, so the
    // instance's own track does not reach the modifier either.
    let pose = ScenePose::stored();
    let live = LivePlacement {
        root: lycoris_assets::transform::translated_root([0.0; 3])?,
        pose: &pose,
        page: 1,
        colour_page: 0,
        node_colour_rates: &[],
        shadow_colour_rate: [1.0; 4],
    };
    let mut idom = vec![0; 16 + 0x24];
    idom[16..18].copy_from_slice(&1u16.to_le_bytes());
    idom[18..20].copy_from_slice(&1u16.to_le_bytes());
    idom[20..24].copy_from_slice(&0x24u32.to_le_bytes());
    let modifier = lycoris_formats::physique::parse_rgba(
        &lycoris_formats::chain::Segment {
            magic: *b"IDOM",
            offset: 0,
            previous_size: 0,
            next_delta: 0,
            data: &idom,
        },
        Default::default(),
    )?;
    let tint = materials::RgbaTint {
        mesh_segment: 19,
        owner_tree_offset: 0x40,
        owner_node: 22,
        initial: modifier.initial,
        selection: modifier.selection,
    };
    let resolved = modifier_owner_pose(Some(&live), Some(instance), Some(&tint))
        .ok_or_else(|| io::Error::other("instance pose dropped"))?;
    assert_eq!(resolved.rgba_colour, None);
    assert_eq!(resolved.rgba_components, [None; 4]);
    assert_eq!(resolved.colour_rate, instance.colour_rate);
    // A mesh without a modifier keeps its pose untouched.
    assert_eq!(
        modifier_owner_pose(Some(&live), Some(instance), None).map(|pose| pose.rgba_colour),
        Some(instance.rgba_colour)
    );
    Ok(())
}
