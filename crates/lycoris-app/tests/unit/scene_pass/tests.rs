use super::*;

#[test]
fn a_background_tint_multiplies_the_fog_colour_in_128ths() {
    let fog = SceneFog {
        enabled: true,
        a: 1.0,
        b: 2.0,
        colour: [200, 100, 255],
        always: false,
        threshold: None,
    };
    assert_eq!(fog.tinted([128; 3]), fog);
    let tinted = fog.tinted([128, 96, 64]);
    assert_eq!(tinted.colour, [200, 75, 127]);
    assert_eq!((tinted.a, tinted.b, tinted.enabled), (1.0, 2.0, true));
}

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

/// A colour-lane rewrite gives a kept shadow the rate the full write
/// gives it, so a shadow node faded to zero stays hidden.
#[test]
fn a_colour_lane_rewrite_keeps_a_faded_shadow_faded() -> io::Result<()> {
    let root = lycoris_assets::transform::translated_root([0.0; 3])?;
    let mut poses = lycoris_render::published::PublishedPoses::default();
    let index = poses.push_stored()?;
    poses.apply_node_alphas(index, 3, &[(0, 1.0), (1, 1.0), (2, 0.0)])?;
    let pose = poses
        .get(index)
        .ok_or_else(|| other("the faded pose is missing"))?;
    let live = LivePlacement {
        root,
        pose,
        page: 0,
        colour_page: 0,
        node_colour_rates: &[],
        shadow_colour_rate: [1.0; 4],
    };
    let full = shadow_programmable_rate(Some(&live), Some(2), Some(2), [1.0; 4]);
    assert_eq!(full, [1.0, 1.0, 1.0, 0.0]);
    let mut retained = build(0, 3, 1, 1);
    retained.colours = vec![Vec::new()];
    retained.shade.complete = true;
    retained.shade.shaded = vec![false];
    retained.shade.pose_nodes = vec![Some(2)];
    retained.shade.instances = vec![0];
    retained.shade.stored = vec![[128; 4]; 3];
    retained.shade.normals = vec![[0.0; 3]; 3];
    retained.shadows[0].records = vec![0];
    retained.shadows[0].ordinal = Some(2);
    let context = ContentContext::new(SceneOptions::default(), None);
    shade_only_content(Some(&live), &context, [1.0; 4], &mut retained)?;
    assert_eq!(
        retained.shadows[0].programmable_colour_rate, full,
        "a colour-lane rewrite gives the shadow the rate a full write does"
    );
    assert!(retained.shadows[0].framebuffer_alpha_msb);
    shade_only_content(None, &context, [0.25; 4], &mut retained)?;
    assert_eq!(retained.shadows[0].programmable_colour_rate, [0.25; 4]);
    Ok(())
}

/// Each programmable slot multiplies a shadow's rate once, and a named object
/// rate replaces the actor rate for that object.
#[test]
fn a_shadow_takes_each_programmable_slot_once() -> io::Result<()> {
    let root = lycoris_assets::transform::translated_root([0.0; 3])?;
    let mut poses = lycoris_render::published::PublishedPoses::default();
    let faded = poses.push_stored()?;
    poses.apply_alpha(faded, 3, 0.5)?;
    let named = poses.push_stored()?;
    poses.apply_node_alphas(named, 3, &[(0, 0.5), (1, 0.5), (2, 1.0)])?;
    let faded = poses
        .get(faded)
        .ok_or_else(|| other("the faded pose is missing"))?;
    let named = poses
        .get(named)
        .ok_or_else(|| other("the named pose is missing"))?;
    let live = LivePlacement {
        root,
        pose: faded,
        page: 0,
        colour_page: 0,
        node_colour_rates: &[],
        shadow_colour_rate: [1.0, 1.0, 1.0, 0.5],
    };
    assert_eq!(
        shadow_programmable_rate(Some(&live), None, Some(2), [1.0; 4]),
        [1.0, 1.0, 1.0, 0.5],
        "the actor's alpha is already in the posed node"
    );
    let mut sampled = lycoris_render::pose::ScenePose::stored();
    sampled.set_node_colour_rate(0x200, 3, 2, [1.0, 1.0, 1.0, 0.25])?;
    let slot0 = LivePlacement {
        pose: &sampled,
        ..live
    };
    assert_eq!(
        shadow_programmable_rate(Some(&slot0), None, Some(2), [1.0; 4]),
        [1.0, 1.0, 1.0, 0.125],
        "a sampled slot-0 rate and the actor's slots multiply once each"
    );
    let stored = lycoris_render::pose::ScenePose::stored();
    let unposed = LivePlacement {
        pose: &stored,
        ..live
    };
    assert_eq!(
        shadow_programmable_rate(Some(&unposed), None, Some(2), [1.0; 4]),
        [1.0, 1.0, 1.0, 0.5]
    );
    let rows = [lycoris_engine::session::NodeColourRatePresentation {
        node: 2,
        value: [1.0; 4],
    }];
    let restored = LivePlacement {
        pose: named,
        node_colour_rates: &rows,
        ..live
    };
    assert_eq!(
        shadow_programmable_rate(Some(&restored), Some(2), Some(2), [1.0; 4]),
        [1.0; 4],
        "a named object rate replaces the actor rate for its shadow"
    );
    assert_eq!(
        shadow_programmable_rate(Some(&restored), Some(0), Some(0), [1.0; 4]),
        [1.0, 1.0, 1.0, 0.5]
    );
    assert_eq!(
        shadow_programmable_rate(None, Some(2), Some(2), [0.25; 4]),
        [0.25; 4]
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

use lycoris_render::paint::TextureBinding;

fn bounds(x0: f64, x1: f64) -> PixelBounds {
    PixelBounds {
        minimum: [x0, 0.0],
        maximum: [x1, 2.0],
    }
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
        scissoring: false,
        second_pass: false,
        uv_source: UvSource::Stored,
        shadow: false,
        screen_locked: false,
        colour_sum: 0.0,
        sphere: None,
        forced_sort_depth: None,
        transparent_tail: false,
    }
}

#[test]
fn named_blends_select_integer_feedback_or_hardware_contributions() {
    let expected = [
        (BlendMode::Opaque, None),
        // Alpha blends in hardware, the second source carrying the
        // coefficient; the exact equation is LYCORIS_EXACT_ALPHA=1.
        (
            BlendMode::Alpha,
            Some((
                wgpu::BlendFactor::One,
                wgpu::BlendFactor::OneMinusSrc1Alpha,
                wgpu::BlendOperation::Add,
            )),
        ),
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
                "fs_hardware_alpha"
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

/// A map placed at model index 0 and a character at 1: the resolve lands
/// between them, every receiver submission is in the first span and every
/// caster submission in the second, and the two spans partition the order.
#[test]
fn the_colour_pass_splits_where_the_volume_is_inserted() -> io::Result<()> {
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
        bustup_slot: None,
        items: (0..items).map(|_| item()).collect(),
        sources: (0..items).map(|record| (0, record)).collect(),
        submissions: (0..items)
            .map(|_| PlannedSubmission {
                segment_index: 0,
                mesh: None,
                material: 0,
                address: crate::materials::AddressMode::Repeat,
                tex1_1: Ok(None),
                multipass_target: None,
                animation: None,
                palette: Vec::new(),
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
            ordinal: None,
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

/// The licence a colour-lane rewrite runs under, stated as one test.
///
/// `same_geometry` must be true exactly when the positions, UVs, flag
/// words, paint list and shadow corners of the kept build are the ones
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

/// A package that cannot be prepared is left out of the picture instead of
/// refusing it, which reads as a black screen: the content stays valid, the
/// package carries the empty plan of one that assembles to nothing, and the
/// diagnostics name it.
#[test]
fn an_unpreparable_package_is_left_out_of_a_valid_picture() {
    let bytes = [0xff; 32];
    let mut prepared = PreparedSceneContent::default();
    assert!(prepared.prepare(&[package(1, &bytes)], &[], None).is_ok());
    assert!(prepared.valid);
    assert_eq!(prepared.builds.len(), prepared.keys.len());
    assert!(
        prepared.builds[0]
            .plan
            .as_ref()
            .is_some_and(|plan| plan.empty && plan.items.is_empty())
    );
    assert!(
        prepared
            .diagnostics
            .iter()
            .any(|line| line.starts_with("picture.package-left-out"))
    );
    prepared.invalidate();
    assert!(prepared.builds.is_empty());
    assert!(prepared.keys.is_empty());
    // Bad bytes are not unported behaviour: nothing goes to the accuracy
    // report for them.
    assert!(prepared.unsupported.is_empty());
}

/// Unported engine behaviour leaves out what raised it, like any other
/// preparation error, and is kept for the accuracy report; the rest of the
/// picture still draws.
#[test]
fn unported_behaviour_is_left_out_and_kept_for_the_accuracy_report() {
    let fault = lycoris_engine::accuracy::UnsupportedBehavior::new("RP01", "picture draw", 4);
    let mut prepared = PreparedSceneContent::default();
    prepared.note_left_out("actor", "it", &fault.clone().into_error());
    prepared.note_left_out("particles", "them", &std::io::Error::other("bad table"));
    assert_eq!(prepared.unsupported, [fault]);
    assert_eq!(prepared.diagnostics.len(), 2);
    assert!(
        prepared
            .diagnostics
            .iter()
            .all(|line| line.starts_with("picture.package-left-out: "))
    );
    // The next picture reports only its own.
    assert!(prepared.prepare(&[], &[], None).is_ok());
    assert!(prepared.valid);
    assert!(prepared.unsupported.is_empty());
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

/// A cold slot without a live pose continues from the previous picture's
/// build of the same package, found at another index, and is taken whole
/// with its island answers dropped. Left-out builds, builds over the budget
/// and an unfinished seed are never continued from.
#[test]
fn a_cold_slot_continues_from_the_previous_picture() -> io::Result<()> {
    let bytes = [0u8; 8];
    let other = [0u8; 8];
    let scene = package(1, &bytes);
    let key = content_key(&scene, None, 0, 0);
    let mut seed = PreparedSceneContent {
        builds: vec![build(2, 6, 2, 1), build(1, 6, 2, 1)],
        keys: vec![content_key(&package(2, &other), None, 0, 0), key],
        valid: true,
        ..Default::default()
    };
    seed.builds[1]
        .uv_islands
        .push(Some(uv_islands::Islands::of(&[])));
    assert_eq!(seed.seed_source(0, &key, usize::MAX), Some(1));
    assert_eq!(
        seed.seed_source(0, &key, 5),
        None,
        "six vertices do not fit"
    );

    let mut cold = PreparedSceneContent::default();
    cold.prepare_picture(
        std::slice::from_ref(&scene),
        &[],
        None,
        None,
        SceneOptions::default(),
        None,
        Some(&seed),
    )?;
    assert!(cold.valid);
    assert_eq!(cold.seeded_packages(), 1);
    assert_eq!(cold.stats.unchanged, 1, "an equal key is taken whole");
    assert_eq!(cold.keys, vec![key]);
    assert_eq!(cold.builds[0].vertex_bytes, seed.builds[1].vertex_bytes);
    assert_eq!(cold.builds[0].positions, seed.builds[1].positions);
    assert_eq!(cold.builds[0].paint().len(), 2);
    assert!(cold.builds[0].uv_islands.is_empty());

    if let Some(plan) = seed.builds[1].plan.as_mut() {
        plan.empty = true;
    }
    assert_eq!(seed.seed_source(0, &key, usize::MAX), None, "left out");
    if let Some(plan) = seed.builds[1].plan.as_mut() {
        plan.empty = false;
    }
    seed.valid = false;
    assert_eq!(seed.seed_source(0, &key, usize::MAX), None, "unfinished");
    Ok(())
}

/// A continued slot with a live pose is written whole even when its key is
/// unchanged: its island answers and portrait camera follow this picture's
/// pose, not the pose the previous picture's build first saw.
#[test]
fn a_continued_live_slot_is_written_whole() -> io::Result<()> {
    let bytes = [0u8; 8];
    let scene = package(1, &bytes);
    let stored = lycoris_render::pose::ScenePose::stored();
    let live = [Some(LivePlacement {
        root: placement(0x1000, 4.0),
        pose: &stored,
        page: 0x1000,
        colour_page: 0,
        node_colour_rates: &[],
        shadow_colour_rate: [1.0; 4],
    })];
    let key = content_key(&scene, live[0].as_ref(), 0, 0);
    let seed = PreparedSceneContent {
        builds: vec![build(1, 6, 2, 1)],
        keys: vec![key],
        valid: true,
        ..Default::default()
    };
    let mut cold = PreparedSceneContent::default();
    cold.prepare_picture(
        std::slice::from_ref(&scene),
        &live,
        None,
        None,
        SceneOptions::default(),
        None,
        Some(&seed),
    )?;
    assert_eq!(cold.seeded_packages(), 1);
    assert_eq!(cold.stats.unchanged, 0, "a live slot is never taken whole");
    assert_eq!(cold.keys, vec![key]);
    assert!(
        cold.builds[0].vertex_bytes.is_empty(),
        "the slot was written from its own package bytes, not taken from the seed"
    );
    Ok(())
}

/// Assembly records where each package landed, and a splice writes back
/// over exactly that range. The item splice is skipped when the plan was
/// reused, because then only the vertices the submissions index moved.
#[test]
fn a_rewritten_package_is_spliced_over_the_range_it_already_occupies() -> io::Result<()> {
    let bytes = [0u8; 8];
    let packages = [package(0, &bytes), package(1, &bytes), package(2, &bytes)];
    let builds = vec![build(0, 6, 2, 1), build(1, 4, 1, 0), build(2, 8, 2, 2)];
    let assembled = assemble(
        &builds,
        &packages,
        &ParticleBuild::default(),
        &ProjectorBuild::default(),
    )?;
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
    assert_eq!(assembled.vertex_len, 18 * VERTEX_STRIDE as usize);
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

fn uploaded_bytes(
    builds: &[PackageBuild],
    projectors: &ProjectorBuild,
    particles: &ParticleBuild,
) -> Vec<u8> {
    scene_vertex_sources(builds, projectors, particles)
        .flatten()
        .copied()
        .collect()
}

/// The uploaded vertex bytes run packages, projector passes, then particles,
/// each block at the vertex base assembly gave it. No disc carries projector
/// data, so this is the only check of where the projector bytes land.
#[test]
fn scene_vertex_sources_follow_the_assembly_order() -> io::Result<()> {
    let bytes = [0u8; 8];
    let packages = [package(0, &bytes), package(1, &bytes), package(2, &bytes)];
    let mut builds = vec![build(0, 6, 2, 1), build(1, 4, 1, 0), build(2, 8, 2, 2)];
    for (fill, build) in (1u8..).zip(&mut builds) {
        build.vertex_bytes.fill(fill);
    }
    let stride = VERTEX_STRIDE_BYTES;
    let submission = builds[0].items[0].clone();
    let projectors = ProjectorBuild {
        positions: vec![[0.0; 3]; 3],
        vertex_bytes: vec![0xa0; 3 * stride],
        items: vec![submission.clone()],
        paint: vec![item()],
        ..ProjectorBuild::default()
    };
    let particles = ParticleBuild {
        positions: vec![[0.0; 3]; 4],
        vertex_bytes: vec![0xb0; 4 * stride],
        items: vec![submission],
        paint: vec![item()],
        ..ParticleBuild::default()
    };
    let assembled = assemble(&builds, &packages, &particles, &projectors)?;
    let uploaded = uploaded_bytes(&builds, &projectors, &particles);
    let mut expected = Vec::new();
    for build in &builds {
        expected.extend_from_slice(&build.vertex_bytes);
    }
    expected.extend_from_slice(&projectors.vertex_bytes);
    expected.extend_from_slice(&particles.vertex_bytes);
    assert_eq!(uploaded, expected);
    assert_eq!(assembled.vertex_len, expected.len());
    assert_eq!(assembled.positions.len() * stride, expected.len());
    for (offset, build) in assembled.offsets.iter().zip(&builds) {
        let start = offset.vertex_base * stride;
        let end = start + build.vertex_bytes.len();
        assert_eq!(uploaded[start..end], build.vertex_bytes[..]);
    }
    let projector_start = 18 * stride;
    let particle_start = assembled.particle_offset.vertex_base * stride;
    assert_eq!(
        particle_start,
        projector_start + projectors.vertex_bytes.len()
    );
    assert_eq!(
        uploaded[projector_start..particle_start],
        projectors.vertex_bytes[..]
    );
    assert_eq!(uploaded[particle_start..], particles.vertex_bytes[..]);

    // A block with bytes but no submissions appends nothing.
    let idle_projectors = ProjectorBuild {
        vertex_bytes: vec![0xa0; stride],
        ..ProjectorBuild::default()
    };
    let idle_particles = ParticleBuild {
        vertex_bytes: vec![0xb0; stride],
        ..ParticleBuild::default()
    };
    let assembled = assemble(&builds, &packages, &idle_particles, &idle_projectors)?;
    let uploaded = uploaded_bytes(&builds, &idle_projectors, &idle_particles);
    assert_eq!(uploaded, expected[..projector_start]);
    assert_eq!(assembled.vertex_len, projector_start);
    assert_eq!(assembled.particle_offset.vertex_base, 18);
    Ok(())
}

/// The default adapter's device, or `None` on a machine without one.
fn upload_device() -> io::Result<Option<(wgpu::Device, wgpu::Queue)>> {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()));
    let Ok(adapter) = adapter else {
        return Ok(None);
    };
    pollster::block_on(adapter.request_device(&Default::default()))
        .map(Some)
        .map_err(io::Error::other)
}

fn read_vertices(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    buffer: &wgpu::Buffer,
    length: u64,
) -> io::Result<Vec<u8>> {
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("scene vertex readback"),
        size: length,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_buffer_to_buffer(buffer, 0, &readback, 0, length);
    queue.submit([encoder.finish()]);
    let (sender, receiver) = std::sync::mpsc::channel();
    readback
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(other)?;
    receiver.recv().map_err(other)?.map_err(other)?;
    let mapped = readback.slice(..).get_mapped_range().map_err(other)?;
    let bytes = mapped.to_vec();
    drop(mapped);
    readback.unmap();
    Ok(bytes)
}

/// The scene's vertex buffer receives every source's bytes in order, an
/// empty one included, and an empty scene leaves the buffer as it was.
#[test]
fn a_scene_vertex_upload_writes_the_assembled_bytes() -> io::Result<()> {
    let Some((device, queue)) = upload_device()? else {
        return Ok(());
    };
    let stride = VERTEX_STRIDE_BYTES;
    let sources: [Vec<u8>; 4] = [
        (0..2 * stride).map(|byte| byte as u8).collect(),
        Vec::new(),
        vec![0xa5; stride],
        (0..3 * stride).map(|byte| (byte * 7) as u8).collect(),
    ];
    let expected = sources.concat();
    let length = expected.len() as u64;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("scene vertices"),
        size: length,
        usage: wgpu::BufferUsages::VERTEX
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let written = write_scene_vertices(&queue, &buffer, sources.iter().map(Vec::as_slice))?;
    assert_eq!(written, expected.len());
    assert_eq!(read_vertices(&device, &queue, &buffer, length)?, expected);
    let nothing: [&[u8]; 2] = [&[], &[]];
    let written = write_scene_vertices(&queue, &buffer, nothing.into_iter())?;
    assert_eq!(written, 0);
    assert_eq!(read_vertices(&device, &queue, &buffer, length)?, expected);
    Ok(())
}

/// A splice may never write past the range the package holds: that would
/// draw one placement's vertices through another's indices.
#[test]
fn a_splice_refuses_a_package_whose_shape_moved() -> io::Result<()> {
    let bytes = [0u8; 8];
    let packages = [package(0, &bytes), package(1, &bytes)];
    let builds = vec![build(0, 4, 1, 0), build(1, 4, 1, 0)];
    let assembled = assemble(
        &builds,
        &packages,
        &ParticleBuild::default(),
        &ProjectorBuild::default(),
    )?;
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

fn destination_alpha_node(category: u8, node_type: u8, attributes: u32) -> [u8; 0x90] {
    let mut data = [0; 0x90];
    data[14] = category;
    data[15] = node_type;
    data[0x1c..0x20].copy_from_slice(&attributes.to_le_bytes());
    data
}

#[test]
fn node_flag_0x400_reaches_only_mesh_draws() {
    // An SSF node's +0x1C bit 0x400 counts for type 1 and type 8 nodes
    // only. Map 512's `shadow04` is the one shipped mesh node; seven
    // type-10 particle nodes carry 0x404.
    let cases = [
        ((0, 1, 0x400), true),
        ((2, 1, 0x400), true),
        ((0, 8, 0x400), true),
        ((0, 1, 0x4400), true),
        ((0, 1, 0), false),
        ((0, 1, 0x200), false),
        ((0, 10, 0x404), false),
        ((3, 1, 0x400), false),
    ];
    for ((category, node_type, attributes), wanted) in cases {
        let data = destination_alpha_node(category, node_type, attributes);
        let node = lycoris_formats::ssf::Node {
            offset: 0,
            data: &data,
            name: None,
        };
        assert_eq!(
            node_destination_alpha_test(Some(&node)),
            wanted,
            "category {category} type {node_type} attributes {attributes:#x}"
        );
    }
    assert!(
        !node_destination_alpha_test(None),
        "a standalone FPS has no node"
    );
}

#[test]
fn destination_alpha_keys_select_a_snapshot_reading_entry_and_keep_their_blend() {
    for blend in BlendMode::ALL {
        let mut source = item();
        source.blend = blend;
        // The exact path: a DATE record always takes it.
        let plain = PipelineKey {
            hardware_alpha: false,
            ..PipelineKey::from_item(&source, BackfacePolicy::default())
        };
        assert!(!plain.destination_alpha, "paint items never carry DATE");
        let tested = PipelineKey {
            destination_alpha: true,
            depth_always: false,
            ..plain
        };
        assert_ne!(plain, tested, "{blend:?}: DATE is its own pipeline");
        assert_eq!(
            tested.fragment_entry(),
            if matches!(blend, BlendMode::Alpha | BlendMode::DestinationAdd) {
                "fs_feedback"
            } else {
                "fs_destination_alpha"
            },
            "{blend:?}"
        );
        assert_eq!(
            plain.fragment_entry() == "fs_feedback",
            matches!(blend, BlendMode::Alpha | BlendMode::DestinationAdd)
        );
        assert_eq!(
            format!("{:?}", tested.blend_state()),
            format!("{:?}", plain.blend_state()),
            "{blend:?}: RGB blending is unchanged"
        );
        let flags = tested.shader_flags(AlphaTestPolicy::DominantGreaterZero);
        assert_eq!(
            flags & !FLAG_DESTINATION_ALPHA_TEST,
            plain.shader_flags(AlphaTestPolicy::DominantGreaterZero),
            "{blend:?}"
        );
        assert_ne!(flags & FLAG_DESTINATION_ALPHA_TEST, 0, "{blend:?}");
        assert_eq!(
            plain.shader_flags(AlphaTestPolicy::DominantGreaterZero) & FLAG_DESTINATION_ALPHA_TEST,
            0,
            "{blend:?}: no other draw tests the destination alpha"
        );
    }
    assert!(
        pipeline_keys().all(|key| !key.destination_alpha),
        "the prewarmed set is unchanged"
    );
}

#[test]
fn dual_source_alpha_shader_validates_at_every_sample_count() {
    use egui_wgpu::wgpu::naga;
    for samples in [1, 2, 4, 8] {
        let source = dual_alpha_shader_source(samples);
        let module = naga::front::wgsl::parse_str(&source)
            .unwrap_or_else(|error| panic!("{}", error.emit_to_string(&source)));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap_or_else(|error| panic!("{samples}x: {error:?}"));
        assert!(
            module
                .entry_points
                .iter()
                .any(|entry| entry.name == "fs_dual_alpha"),
            "{samples}x"
        );
    }
}

#[test]
fn scene_shader_validates_with_the_destination_alpha_entry_at_every_sample_count() {
    use egui_wgpu::wgpu::naga;
    for samples in [1, 2, 4, 8] {
        let source = scene_shader_source(samples);
        let module = naga::front::wgsl::parse_str(&source)
            .unwrap_or_else(|error| panic!("{}", error.emit_to_string(&source)));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap_or_else(|error| panic!("{samples}x: {error:?}"));
        let per_sample = |name: &str| {
            let entry = module
                .entry_points
                .iter()
                .find(|entry| entry.name == name)
                .unwrap_or_else(|| panic!("{samples}x: no {name}"));
            assert_eq!(entry.stage, naga::ShaderStage::Fragment, "{name}");
            entry.function.arguments.iter().any(|argument| {
                matches!(
                    argument.binding,
                    Some(naga::Binding::BuiltIn(naga::BuiltIn::SampleIndex))
                )
            })
        };
        // The DATE entry reads its own sample of the snapshot, as fs_feedback
        // does; fs_main stays a pixel-rate entry at every sample count.
        assert_eq!(
            per_sample("fs_destination_alpha"),
            samples > 1,
            "{samples}x"
        );
        assert_eq!(per_sample("fs_feedback"), samples > 1, "{samples}x");
        assert!(!per_sample("fs_main"), "{samples}x");
    }
    // The derived shaders still find their anchors in the scene source.
    let scene = include_str!("../../../src/scene_pass.wgsl");
    for samples in [1, 4] {
        ordered_alpha::gpu::collector_source(scene, samples)
            .unwrap_or_else(|error| panic!("{samples}x collector: {error}"));
        projected::projected_source(&scene_shader_source(samples), "projected_shadow.rows")
            .unwrap_or_else(|error| panic!("{samples}x projected: {error}"));
    }
}

/// One projected triangle's vertices at `corners` (clip XY, z 0), untextured
/// unless `flags` says otherwise.
fn projected_test_vertices(corners: [[f32; 2]; 3], colour: [u8; 4], flags: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    for [x, y] in corners {
        for value in [x, y, 0.0, 0.0, 0.0] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.extend_from_slice(&colour);
        bytes.extend_from_slice(&flags.to_le_bytes());
        bytes.extend_from_slice(&[0; VERTEX_STRIDE_BYTES - 28]);
    }
    bytes
}

#[test]
fn forced_alpha_projected_records_test_destination_alpha() -> io::Result<()> {
    let corners = [[-1.0, -1.0], [1.0, -1.0], [-1.0, 1.0]];
    let source = FLAG_TEXTURED | FLAG_FRAMEBUFFER_ALPHA;
    let flags = |bytes: &[u8]| -> Vec<u32> {
        bytes
            .chunks_exact(VERTEX_STRIDE_BYTES)
            .map(|vertex| u32::from_le_bytes(vertex[24..28].try_into().unwrap()))
            .collect()
    };
    // Node +0x90: Alpha at any rate and DATE on every vertex, which the
    // ordered engine's replay tests.
    for rate in [1.0, 0.5] {
        let mut bytes = projected_test_vertices(corners, [19, 51, 43, 35], source);
        assert_eq!(
            projected::projected_record_blend(rate, true, &mut bytes),
            BlendMode::Alpha
        );
        assert_eq!(flags(&bytes), [source | FLAG_DESTINATION_ALPHA_TEST; 3]);
        assert_eq!(
            projected::projected_known_flags(&[0, 1, 2], 0, &bytes),
            Some(true)
        );
    }
    // Without it the rate alone picks the blend, and the bytes are unchanged.
    for (rate, blend) in [(0.5, BlendMode::Alpha), (1.0, BlendMode::Opaque)] {
        let original = projected_test_vertices(corners, [19, 51, 43, 35], source);
        let mut bytes = original.clone();
        assert_eq!(
            projected::projected_record_blend(rate, false, &mut bytes),
            blend
        );
        assert_eq!(bytes, original);
        assert_eq!(
            projected::projected_known_flags(&[0, 1, 2], 0, &bytes),
            Some(false)
        );
    }
    // The projected shader clears FBA and keeps the DATE bit.
    let shader = projected::projected_shader_source(1)?;
    let line = shader
        .lines()
        .find(|line| line.contains("output.flags = flags & ~("))
        .ok_or_else(|| other("projected flag line missing"))?;
    assert!(line.contains("FLAG_FRAMEBUFFER_ALPHA"), "{line}");
    assert!(!line.contains("FLAG_DESTINATION_ALPHA_TEST"), "{line}");
    Ok(())
}

/// Draws each of `layers` (one triangle's vertices each) as the layered
/// projected path draws a layer: capture the destination, then draw through
/// the projected shader's Alpha pipeline under identity flatten rows. The
/// 64x64 target starts as `ground` everywhere.
fn draw_projected_layers(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    ground: [u8; 4],
    layers: &[Vec<u8>],
) -> io::Result<Vec<[u8; 4]>> {
    const SIZE: u32 = 64;
    let materials = MaterialLibrary::new(device, queue, 1 << 16)?;
    let uniform_layout = |label: &'static str| {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(label),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        })
    };
    let uniform_bind = |layout: &wgpu::BindGroupLayout, words: &[f32]| {
        let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("projected layer uniform"),
            contents: &bytes,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("projected layer uniform"),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        })
    };
    // Identity clip and view rows with z mid-volume; fog, eye and far plane zero.
    let mut camera = [0.0f32; CAMERA_UNIFORM_BYTES as usize / 4];
    for word in [0, 5, 15, 16, 21, 26, 31] {
        camera[word] = 1.0;
    }
    camera[11] = 0.5;
    // Identity flatten rows, then the colour rate.
    let mut transform = [0.0f32; 20];
    for word in [0, 5, 10, 15, 16] {
        transform[word] = 1.0;
    }
    let camera_layout = uniform_layout("projected layer camera");
    let transform_layout = uniform_layout("projected layer transform");
    let camera_bind = uniform_bind(&camera_layout, &camera[..]);
    let transform_bind = uniform_bind(&transform_layout, &transform[..]);
    let feedback_layout = scene_feedback::layout(device, 1);
    let snapshot = GsBlendSnapshot::new(device, &feedback_layout, [SIZE; 2], 1)?;
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("projected layer"),
        bind_group_layouts: &[
            Some(&camera_layout),
            Some(materials.layout()),
            Some(&feedback_layout),
            Some(&transform_layout),
        ],
        ..Default::default()
    });
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("projected layer"),
        source: wgpu::ShaderSource::Wgsl(projected::projected_shader_source(1)?.into()),
    });
    let key = PipelineKey {
        blend: BlendMode::Alpha,
        depth_write: false,
        cull: Cull::None,
        textured: false,
        destination_alpha: false,
        hardware_alpha: false,
        depth_always: false,
        alpha_masked: false,
    };
    let pipeline = build_pipeline(device, &layout, &shader, key, 1);
    let texture = |label: &'static str, format: wgpu::TextureFormat, usage: wgpu::TextureUsages| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: SIZE,
                height: SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    };
    let target = texture(
        "projected layer target",
        COLOUR_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
    );
    let depth = texture(
        "projected layer depth",
        DEPTH_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    queue.write_texture(
        target.as_image_copy(),
        &ground.repeat((SIZE * SIZE) as usize),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(SIZE * 4),
            rows_per_image: None,
        },
        target.size(),
    );
    let view = target.create_view(&Default::default());
    let depth_view = depth.create_view(&Default::default());
    let source = snapshot.source_bind(device, &view)?;
    let neutral = materials
        .bind(0)
        .ok_or_else(|| other("neutral material missing"))?;
    let buffers: Vec<_> = layers
        .iter()
        .map(|vertices| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("projected layer vertices"),
                contents: vertices,
                usage: wgpu::BufferUsages::VERTEX,
            })
        })
        .collect();
    let mut encoder = device.create_command_encoder(&Default::default());
    for buffer in &buffers {
        snapshot.capture(&mut encoder, &source, None)?;
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("projected layer"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &camera_bind, &[]);
        pass.set_bind_group(1, neutral, &[]);
        pass.set_bind_group(2, snapshot.feedback_bind(), &[]);
        pass.set_bind_group(3, &transform_bind, &[]);
        pass.set_vertex_buffer(0, buffer.slice(..));
        pass.draw(0..3, 0..1);
    }
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("projected layer readback"),
        size: u64::from(SIZE) * u64::from(SIZE) * 4,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(SIZE * 4),
                rows_per_image: None,
            },
        },
        target.size(),
    );
    queue.submit([encoder.finish()]);
    let (sender, receiver) = std::sync::mpsc::channel();
    readback
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(other)?;
    receiver.recv().map_err(other)?.map_err(other)?;
    let mapped = readback.slice(..).get_mapped_range().map_err(other)?;
    let pixels = mapped.as_chunks::<4>().0.to_vec();
    drop(mapped);
    readback.unmap();
    Ok(pixels)
}

/// A projected shadow mesh is a closed hull, so every shadowed pixel lies
/// under two or more flattened layers. Under node `+0x90` the first layer
/// writes its own alpha (FBA cleared, below 128) and DATE drops the later
/// ones: one blend per pixel, in the first layer's colour.
#[test]
fn a_forced_alpha_projected_shadow_blends_each_pixel_once() -> io::Result<()> {
    let Some((device, queue)) = upload_device()? else {
        return Ok(());
    };
    // Map 313's sand under the tree's SHADOW_00 colour at alpha 35.
    let sand = [172, 153, 103];
    let shadow = [19, 51, 43, 35];
    let once = [130, 125, 86, 35];
    let twice = [99, 104, 74, 35];
    // The whole target, then its lower-left half over it.
    let hull = [
        [[-1.0, -1.0], [3.0, -1.0], [-1.0, 3.0]],
        [[-1.0, -1.0], [1.0, -1.0], [-1.0, 1.0]],
    ];
    let layers = |force_alpha: bool, renderer_alpha: f32| -> Vec<Vec<u8>> {
        hull.iter()
            .map(|&corners| {
                let mut bytes = projected_test_vertices(corners, shadow, FLAG_FRAMEBUFFER_ALPHA);
                assert_eq!(
                    projected::projected_record_blend(renderer_alpha, force_alpha, &mut bytes),
                    BlendMode::Alpha
                );
                bytes
            })
            .collect()
    };
    // The bottom-left pixel lies under both layers, the top-right one under
    // the first only.
    let probe = |pixels: &[[u8; 4]]| (pixels[64 * 63], pixels[63]);
    let ground = [sand[0], sand[1], sand[2], 128];
    let forced = draw_projected_layers(&device, &queue, ground, &layers(true, 1.0))?;
    assert_eq!(probe(&forced), (once, once), "node +0x90");
    let plain = draw_projected_layers(&device, &queue, ground, &layers(false, 0.5))?;
    assert_eq!(probe(&plain), (twice, once), "no destination-alpha test");
    // A destination byte below 128 takes no DATE triangle at all.
    let marked = [sand[0], sand[1], sand[2], 127];
    let held = draw_projected_layers(&device, &queue, marked, &layers(true, 1.0))?;
    assert!(held.iter().all(|&pixel| pixel == marked), "DATE over 127");
    Ok(())
}

#[test]
fn span_clears_load_into_the_first_pass_unless_a_capture_or_dx12_msaa_needs_their_own() {
    for (backend, samples, separate) in [
        (wgpu::Backend::Metal, 1, false),
        (wgpu::Backend::Metal, 4, false),
        (wgpu::Backend::Vulkan, 4, false),
        (wgpu::Backend::Dx12, 1, false),
        (wgpu::Backend::Dx12, 4, true),
    ] {
        assert_eq!(
            keeps_separate_clear_pass(backend, samples),
            separate,
            "{backend:?} {samples}x"
        );
        assert_eq!(clear_in_first_group(false, separate), !separate);
        // A first snapshot capture must read the cleared target.
        assert!(!clear_in_first_group(true, separate));
    }
}

#[test]
fn waiting_draws_need_footprints_apart_from_the_alpha_layers() {
    let at = |x: f64, y: f64| PixelBounds {
        minimum: [x, y],
        maximum: [x + 4.0, y + 4.0],
    };
    let empty = PixelBounds {
        minimum: [8.0, 8.0],
        maximum: [8.0, 9.0],
    };
    assert!(!bounds_meet(&[at(0.0, 0.0)], &[at(4.0, 0.0)]));
    assert!(bounds_meet(&[at(0.0, 0.0)], &[at(3.0, 3.0)]));
    assert!(!bounds_meet(&[empty], &[PixelBounds::EVERYWHERE]));
    assert!(bounds_meet(&[at(100.0, 9.0)], &[PixelBounds::EVERYWHERE]));
    let mut waiting = Waiting::default();
    waiting.units.push((2..3).into());
    waiting.alpha.push(at(0.0, 0.0));
    let mut result = Vec::new();
    waiting.flush(&mut result);
    assert_eq!(result.len(), 1);
    assert!(waiting.units.is_empty() && waiting.alpha.is_empty());
    waiting.flush(&mut result);
    assert_eq!(result.len(), 1);
}

#[test]
fn destination_add_keeps_feedback_for_unknown_or_over_range_coefficients() {
    let mut source = item();
    source.blend = BlendMode::DestinationAdd;
    let key = PipelineKey {
        hardware_alpha: true,
        ..PipelineKey::from_item(&source, BackfacePolicy::default())
    };
    assert!(!key.needs_alpha_feedback(Some(128)));
    assert!(key.needs_alpha_feedback(Some(129)));
    assert!(key.needs_alpha_feedback(None));
    let tested = PipelineKey {
        destination_alpha: true,
        ..key
    };
    assert!(tested.exact_alpha());
    assert_eq!(tested.variant().blend, BlendMode::Alpha);
    assert!(tested.blend_state().is_none());
}

#[test]
fn feedback_modes_share_variants_but_keep_their_own_vertex_equation() {
    let keys: Vec<_> = pipeline_keys().collect();
    assert_eq!(keys.len(), if fast_alpha() { 48 } else { 40 });
    for key in keys
        .iter()
        .filter(|key| key.blend == BlendMode::DestinationAdd)
    {
        assert!(!key.exact_alpha());
        assert_eq!(key.variant(), *key);
        assert_eq!(key.fragment_entry(), "fs_main");
        let state = key.blend_state().unwrap();
        assert_eq!(state.color.src_factor, wgpu::BlendFactor::Dst);
        assert_eq!(state.color.dst_factor, wgpu::BlendFactor::One);
        assert_eq!(state.alpha, wgpu::BlendComponent::REPLACE);
    }
    for alpha in keys.iter().copied().filter(|k| k.exact_alpha()) {
        for destination_alpha in [false, true] {
            let plain = PipelineKey {
                destination_alpha,
                ..alpha
            };
            let add = PipelineKey {
                blend: BlendMode::DestinationAdd,
                ..plain
            };
            assert_eq!(add.variant(), plain);
            assert_eq!(
                add.shader_flags(AlphaTestPolicy::Off) ^ plain.shader_flags(AlphaTestPolicy::Off),
                FLAG_DESTINATION_ADD
            );
        }
    }
}
