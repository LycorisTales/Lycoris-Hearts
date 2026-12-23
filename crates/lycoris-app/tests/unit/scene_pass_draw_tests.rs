//! Independent command-trace and GPU fixture inputs for ordered draw runs.
use super::*;

#[test]
fn isolated_ranges_keep_absolute_order_and_retain_empty_spans() {
    assert_eq!(
        isolate_ranges(4..10, |index| [5, 7, 8].contains(&index)),
        [4..5, 5..6, 6..7, 7..8, 8..9, 9..10]
    );
    let ordinary = isolate_ranges(11..14, |_| false);
    assert_eq!(ordinary.len(), 1);
    assert_eq!(ordinary[0], 11..14);
    let empty = isolate_ranges(6..6, |_| false);
    assert_eq!(empty.len(), 1);
    assert_eq!(empty[0], 6..6);
}

fn key() -> PipelineKey {
    PipelineKey {
        blend: BlendMode::Alpha,
        depth_write: false,
        cull: Cull::None,
        textured: true,
        destination_alpha: false,
        hardware_alpha: false,
        depth_always: false,
        alpha_masked: false,
    }
}

fn run(start: u32, count: u32) -> SceneDrawRun {
    SceneDrawRun {
        key: key(),
        material: SceneMaterial(1),
        start,
        end: start + count,
    }
}

fn collect_runs(input: &[Option<SceneDrawRun>]) -> Vec<SceneDrawRun> {
    let mut pending = SceneDrawRuns::default();
    let mut out = Vec::new();
    for &next in input.iter().chain(std::iter::once(&None)) {
        if let Some(run) = pending.push(next) {
            out.push(run);
        }
    }
    out
}

fn expanded(runs: &[SceneDrawRun]) -> Vec<(PipelineKey, SceneMaterial, u32)> {
    runs.iter()
        .flat_map(|run| (run.start..run.end).map(|index| (run.key, run.material, index)))
        .collect()
}

#[test]
fn runs_preserve_command_trace_and_stop_at_each_boundary() {
    let base = run(0, 3);
    let material = SceneDrawRun {
        material: SceneMaterial(2),
        ..run(12, 3)
    };
    let pipeline = SceneDrawRun {
        key: PipelineKey {
            depth_write: true,
            ..key()
        },
        ..run(15, 3)
    };
    let input = [
        Some(base),
        Some(run(3, 3)),
        None,
        Some(run(6, 3)),
        None,
        Some(run(9, 3)),
        Some(material),
        Some(pipeline),
        Some(run(21, 3)),
    ];
    let original: Vec<_> = input.iter().flatten().copied().collect();
    let combined = collect_runs(&input);
    assert_eq!(expanded(&combined), expanded(&original));
    assert_eq!(combined.len(), original.len() - 1);
    assert_eq!(combined[0].end, 6);
    // None explicitly represents zero-count, shadow-item and span boundaries;
    // all must split otherwise mergeable, contiguous submissions.
    for boundary in ["zero", "shadow", "span"] {
        assert_eq!(
            collect_runs(&[Some(base), None, Some(run(3, 3))]).len(),
            2,
            "{boundary}"
        );
    }
    assert_eq!(
        collect_runs(&[Some(base), Some(run(6, 3))]).len(),
        2,
        "hole"
    );
    assert_eq!(
        collect_runs(&[Some(run(0, 2)), Some(run(2, 4))]).len(),
        2,
        "partial triangles"
    );
    assert_eq!(
        collect_runs(&[Some(run(u32::MAX - 6, 3)), Some(run(u32::MAX - 3, 3))]).len(),
        1
    );
    let reversed = SceneDrawRun {
        start: 6,
        end: 3,
        ..base
    };
    assert!(!run(3, 3).can_extend(reversed));
}

use lycoris_render::paint::BoundingSphere;
use lycoris_render::particle_draw::{DrawElement, EngineDraw, ParticleImage};

fn particle_element(centre: [f32; 3]) -> DrawElement {
    DrawElement {
        centre,
        // `None` is the one-vertex element every renderer but
        // `ElementShape::Line` draws.
        tail: None,
        // No rotation, unit scale: the corners come out at +/-1 on the basis.
        rotation: [0.0, 1.0, 1.0],
        // Over-bright red and a fractional lane: the GS byte is the VU's own
        // `ftoi0`, so 300 clamps to 255 and 9.75 truncates to 9.
        colour: [300.0, 136.0, 9.75, 128.0],
        tail_colour: None,
        // The record's RGBA is the identity here, so `colour` is the element's
        // own and `apply_colour_rate` with no rate leaves it untouched.
        element_colour: [300.0, 136.0, 9.75, 128.0],
        tail_element_colour: None,
        record_rgba: [1.0, 1.0, 1.0, 1.0],
        corners: [[-1.0, -1.0], [1.0, -1.0], [-1.0, 1.0], [1.0, 1.0]],
        uvs: [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]],
    }
}

fn engine_draw(node_index: u32, centres: &[[f32; 3]]) -> EngineDraw {
    EngineDraw {
        label: format!("fixture node {node_index}"),
        model_index: 0,
        node_index,
        render_pass: 0,
        clone_passes: 0,
        screen_locked: false,
        bucket: lycoris_render::sprites::PARTICLE_BUCKET,
        blend: BlendMode::Add,
        zmsk: None,
        textured: true,
        // Foreign in-flight field worked around (not this task's file): this
        // fixture is the camera-facing quad `vu1_spriteparticle_renderer`
        // builds.
        shape: lycoris_render::particle_draw::ElementShape::Sprite,
        image: Some(ParticleImage {
            fis_offset: 743_552,
            csa: 0,
        }),
        sphere: BoundingSphere {
            center: centres.first().copied().unwrap_or([0.0; 3]),
            radius: 10.0,
        },
        sphere_complete: false,
        elements: centres.iter().copied().map(particle_element).collect(),
        // An unlit fixture engine: `colour_rate` returns `None` for it, so
        // these cases measure the draw and not the light manager.
        lit: false,
        light_rate: 0.0,
        position: [0.0; 3],
        light_mask: 0,
        programmable_colour_rate: [1.0; 4],
        colour_rate: None,
    }
}

fn source_pack(digest: &str) -> std::sync::Arc<lycoris_engine::world::MapParticlePack> {
    std::sync::Arc::new(lycoris_engine::world::MapParticlePack {
        camera_hierarchy: None,
        map: 0,
        source_address: format!("test/{digest}"),
        content_digest: digest.to_owned(),
        package: std::sync::Arc::from(Vec::new()),
        animation: None,
        names: Vec::new(),
        visibility_nodes: Vec::new(),
        tree: Vec::new(),
        materials: Vec::new(),
        diagnostics: Vec::new(),
    })
}

fn particles(draws: Vec<EngineDraw>) -> SceneParticles {
    SceneParticles {
        tick: 0,
        page: Some(std::sync::Arc::new(Vec::new())),
        sources: vec![crate::scene_pass::ParticleSourceDraws {
            pack: source_pack("one"),
            draws,
            persistence_flags_59d: None,
        }],
        tails: Vec::new(),
        notes: Vec::new(),
    }
}

fn particles_from(sources: Vec<(&str, Vec<EngineDraw>)>) -> SceneParticles {
    SceneParticles {
        tick: 0,
        page: Some(std::sync::Arc::new(Vec::new())),
        sources: sources
            .into_iter()
            .map(|(digest, draws)| crate::scene_pass::ParticleSourceDraws {
                pack: source_pack(digest),
                draws,
                persistence_flags_59d: None,
            })
            .collect(),
        tails: Vec::new(),
        notes: Vec::new(),
    }
}

#[test]
fn two_owners_engines_both_submit_and_each_names_its_own_source() -> io::Result<()> {
    let mut build = ParticleBuild::default();
    build_particle_content(
        &particles_from(vec![
            ("map-6", vec![engine_draw(37, &[[0.0, 0.0, 30.0]])]),
            (
                "actor-2127",
                vec![
                    engine_draw(8, &[]),
                    engine_draw(10, &[[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]]),
                ],
            ),
        ]),
        SceneOptions::default(),
        None,
        &mut Vec::new(),
        &mut build,
    )?;

    assert_eq!(build.engines, 3);
    assert_eq!(build.items.len(), 2);
    assert_eq!(build.quads, 3);
    // Each submission names its own owner, in publication order.
    assert_eq!(build.item_sources, vec![0, 1]);
    assert_eq!(
        build.digests,
        vec!["map-6".to_owned(), "actor-2127".to_owned()]
    );
    assert_eq!(build.paint[0].node_index, 37);
    assert_eq!(build.paint[1].node_index, 10);
    // The key names every pinned source, so an actor tree appearing or retiring
    // invalidates the images even at an unchanged sprite-page address.
    let key = build.key.clone();
    let mut second = ParticleBuild::default();
    build_particle_content(
        &particles_from(vec![("map-6", vec![engine_draw(37, &[[0.0, 0.0, 30.0]])])]),
        SceneOptions::default(),
        None,
        &mut Vec::new(),
        &mut second,
    )?;
    assert_ne!(key, second.key);
    // And the tail is one flat vertex space whichever owner contributed it.
    assert_eq!(build.positions.len(), 12);
    assert_eq!(build.items[1].vertex_base, 4);
    Ok(())
}

/// The element bytes or a blend index pick the camera's ZMSK pair (particle
/// renderer first chunk): an Add engine whose bytes are all clear writes
/// depth, and only an unresolved reading falls back to the blended rule.
#[test]
fn particle_depth_writes_follow_the_engine_reading_not_the_equation() -> io::Result<()> {
    let zmsk_for = |zmsk: Option<bool>| -> io::Result<Option<bool>> {
        let mut draw = engine_draw(37, &[[0.0, 0.0, 30.0]]);
        draw.zmsk = zmsk;
        let mut build = ParticleBuild::default();
        build_particle_content(
            &particles(vec![draw]),
            SceneOptions::default(),
            None,
            &mut Vec::new(),
            &mut build,
        )?;
        Ok(build.paint[0].zmsk)
    };
    assert_eq!(zmsk_for(Some(false))?, Some(false));
    assert_eq!(zmsk_for(Some(true))?, Some(true));
    assert_eq!(zmsk_for(None)?, Some(true));
    Ok(())
}

/// Renderer 1 submits a LINE segment whose vertices carry the other end and
/// their side; renderer 5 a capture-sampling quad carrying `uv_scale * (Sx,
/// Sy)` in its normal lanes.
#[test]
fn line_and_filter_particles_carry_their_shader_lanes() -> io::Result<()> {
    let mut line = engine_draw(37, &[]);
    line.shape = lycoris_render::particle_draw::ElementShape::LineStrip;
    line.textured = false;
    line.image = None;
    let mut segment = particle_element([1.0, 2.0, 3.0]);
    segment.tail = Some([4.0, 5.0, 6.0]);
    line.elements = vec![segment];
    let mut filter = engine_draw(38, &[[0.0, 0.0, 30.0]]);
    filter.shape = lycoris_render::particle_draw::ElementShape::FilterSprite {
        uv_scale: 0.5,
        uv_offset: [0.25, -0.125],
    };
    filter.image = None;
    filter.elements[0].rotation = [0.0, 2.0, 3.0];
    let mut build = ParticleBuild::default();
    build_particle_content(
        &particles(vec![line, filter]),
        SceneOptions::default(),
        None,
        &mut Vec::new(),
        &mut build,
    )?;
    assert_ne!(build.flags[0] & FLAG_PARTICLE_LINE, 0);
    assert_eq!(build.flags[0] & FLAG_PARTICLE_POINT, 0);
    assert_eq!(
        build.flags[1] & (FLAG_PARTICLE_FILTER | FLAG_SCREEN_CAPTURE),
        FLAG_PARTICLE_FILTER | FLAG_SCREEN_CAPTURE
    );
    let mut bytes = Vec::new();
    let frame = ParticleFrame {
        capture_mode: 0,
        ..ParticleFrame::default()
    };
    expand_particle_corners(
        &build,
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        None,
        frame,
        &mut bytes,
    )?;
    fn lane_of(bytes: &[u8], vertex: usize, offset: usize) -> f32 {
        let at = vertex * VERTEX_STRIDE_BYTES + offset;
        f32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
    }
    {
        let lane = |vertex: usize, offset: usize| lane_of(&bytes, vertex, offset);
        // Vertex 0 sits on the head and names the tail; vertex 2 the reverse.
        assert_eq!([lane(0, 28), lane(0, 32), lane(0, 36)], [4.0, 5.0, 6.0]);
        assert_eq!([lane(2, 28), lane(2, 32), lane(2, 36)], [1.0, 2.0, 3.0]);
        assert_eq!(
            [lane(0, 12), lane(1, 12), lane(2, 12), lane(3, 12)],
            [1.0, -1.0, -1.0, 1.0]
        );
        // The filter quad's four vertices all carry (0.5 * 2, 0.5 * 3), and in
        // capture mode 0 the offset at 1024 GS pixels per UV unit.
        for vertex in 4..8 {
            assert_eq!([lane(vertex, 28), lane(vertex, 32)], [1.0, 1.5]);
            assert_eq!([lane(vertex, 12), lane(vertex, 16)], [256.0, -128.0]);
        }
    }
    // Any other mode keeps the 576 x 416 screen as one UV unit.
    let frame = ParticleFrame {
        capture_mode: 1,
        ..ParticleFrame::default()
    };
    expand_particle_corners(
        &build,
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        None,
        frame,
        &mut bytes,
    )?;
    assert_eq!(
        [lane_of(&bytes, 4, 12), lane_of(&bytes, 4, 16)],
        [144.0, -52.0]
    );
    Ok(())
}

/// After the CLIPw test, a segment with either end outside the clip box is
/// stored with ADC, so its host quad keeps no width; one with both ends inside
/// is widened as usual.
#[test]
fn a_line_segment_with_an_end_outside_the_clip_box_is_left_out() -> io::Result<()> {
    // View = world with z forward; the clip box is |x|, |y| <= z and the depth
    // lane z_c = 2z - 10 within [-z, z] (near 3.33, far 10).
    let clip = ParticleClip::from_rows(
        [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ],
        [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 2.0, -10.0],
            [0.0, 0.0, 1.0, 0.0],
        ],
    );
    assert!(clip.inside([1.0, -1.0, 5.0]));
    assert!(!clip.inside([6.0, 0.0, 5.0]));
    assert!(!clip.inside([0.0, 0.0, 2.0]));
    assert!(!clip.inside([0.0, 0.0, -5.0]));
    let line = |tail: [f32; 3]| {
        let mut draw = engine_draw(37, &[]);
        draw.shape = lycoris_render::particle_draw::ElementShape::LineStrip;
        draw.textured = false;
        draw.image = None;
        let mut segment = particle_element([0.0, 0.0, 5.0]);
        segment.tail = Some(tail);
        draw.elements = vec![segment];
        draw
    };
    let sides = |tail: [f32; 3]| -> io::Result<[f32; 4]> {
        let mut build = ParticleBuild::default();
        build_particle_content(
            &particles(vec![line(tail)]),
            SceneOptions::default(),
            None,
            &mut Vec::new(),
            &mut build,
        )?;
        let frame = ParticleFrame {
            clip: Some(clip),
            ..ParticleFrame::default()
        };
        let mut bytes = Vec::new();
        expand_particle_corners(
            &build,
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            None,
            frame,
            &mut bytes,
        )?;
        Ok(std::array::from_fn(|vertex| {
            let at = vertex * VERTEX_STRIDE_BYTES + 12;
            f32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        }))
    };
    assert_eq!(sides([2.0, 1.0, 6.0])?, [1.0, -1.0, -1.0, 1.0]);
    assert_eq!(sides([9.0, 0.0, 6.0])?, [0.0; 4]);
    Ok(())
}

#[test]
fn particle_alpha_bounds_follow_both_endpoints_before_camera_expansion() -> io::Result<()> {
    let mut draw = engine_draw(37, &[[0.0, 0.0, 30.0]]);
    draw.elements[0].colour[3] = 64.0;
    draw.elements[0].tail_colour = Some([0.0, 0.0, 0.0, 193.0]);
    let mut build = ParticleBuild::default();
    build_particle_content(
        &particles(vec![draw]),
        SceneOptions::default(),
        None,
        &mut Vec::new(),
        &mut build,
    )?;
    let mut copy = ParticleBuild::default();
    copy.clone_from_source(&build);
    assert_eq!(copy.alpha_peaks, [193]);
    copy.clear();
    assert!(copy.alpha_peaks.is_empty());
    Ok(())
}

#[test]
fn particle_engines_take_fba_from_the_renderer_constructor() -> io::Result<()> {
    // Map 68/819's engines carry persistence flags 0x0E: bit 1 makes FBA_1 = 1,
    // so particles never enter the persistence filter's alpha-LESS-128 capture.
    let flags_for = |persistence: Option<u8>| -> io::Result<u32> {
        let mut scene = particles(vec![engine_draw(37, &[[0.0, 0.0, 30.0]])]);
        scene.sources[0].persistence_flags_59d = persistence;
        let mut build = ParticleBuild::default();
        build_particle_content(
            &scene,
            SceneOptions::default(),
            None,
            &mut Vec::new(),
            &mut build,
        )?;
        Ok(build.flags[0])
    };
    assert_ne!(flags_for(Some(0x0e))? & FLAG_FRAMEBUFFER_ALPHA, 0);
    assert_eq!(flags_for(Some(0x0c))? & FLAG_FRAMEBUFFER_ALPHA, 0);
    Ok(())
}

#[test]
fn particle_and_mesh_objects_interleave_in_one_paint_order() -> io::Result<()> {
    let mut build = ParticleBuild::default();
    build_particle_content(
        &particles(vec![
            engine_draw(37, &[[0.0, 0.0, 30.0]]),
            engine_draw(39, &[[0.0, 0.0, 10.0]]),
        ]),
        SceneOptions::default(),
        None,
        &mut Vec::new(),
        &mut build,
    )?;
    let mesh = |bucket: u8, node: u32, depth: f32| DrawItem {
        name: None,
        model_index: 0,
        node_index: node,
        record_index: 0,
        render_pass: 0,
        clone_passes: 0,
        bucket,
        blend: BlendMode::Alpha,
        texture: None,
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
        sphere: Some(BoundingSphere {
            center: [0.0, 0.0, depth],
            radius: 0.0,
        }),
        forced_sort_depth: None,
        transparent_tail: false,
    };
    let mut list = PaintList {
        // An opaque object, then two bucket-5 meshes at 20 and 40 units.
        items: vec![mesh(0, 1, 5.0), mesh(5, 2, 20.0), mesh(5, 3, 40.0)],
    };
    let mut positions = Vec::new();
    let mut items = Vec::new();
    let mut stats = SceneStats::default();
    append_particles(
        &build,
        PackageOffsets::default(),
        &mut positions,
        &mut items,
        &mut list,
        &mut stats,
    )?;
    let order = list.paint_order([0.0; 3], DepthPolicy::default())?;
    let names: Vec<_> = order
        .iter()
        .map(|&index| {
            let item = &list.items[index];
            (item.bucket, item.node_index)
        })
        .collect();

    assert_eq!(names, vec![(0, 1), (5, 3), (5, 2), (5, 37), (5, 39)]);
    assert_eq!(stats.particle_engines, 2);
    assert_eq!(stats.particle_quads, 2);
    Ok(())
}

/// The uploaded particle content is keyed on **what is drawn**, not on the
/// address of the page it was read out of.
///
/// An address answers "is this the
/// page I prepared from", which is not the question a consumer deciding
/// whether to rewrite is asking, and it cannot be compared by a consumer that
/// has not already decided to rewrite. Equal rows are one key however many
/// pages they lived in; a colour that advanced by one tick of its authored
/// speed is another.
#[test]
fn the_particle_content_key_is_the_drawn_rows_and_not_the_page_address() -> io::Result<()> {
    let rows = || particles(vec![engine_draw(37, &[[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]])]);
    let mut first = ParticleBuild::default();
    let mut second = ParticleBuild::default();
    let (one, two) = (rows(), rows());
    // Two distinct pages, both alive, with identical contents.
    match (one.page.as_ref(), two.page.as_ref()) {
        (Some(first), Some(second)) => assert!(!std::sync::Arc::ptr_eq(first, second)),
        _ => panic!("the fixture publishes a page for both"),
    }
    build_particle_content(
        &one,
        SceneOptions::default(),
        None,
        &mut Vec::new(),
        &mut first,
    )?;
    build_particle_content(
        &two,
        SceneOptions::default(),
        None,
        &mut Vec::new(),
        &mut second,
    )?;
    assert_eq!(first.key, second.key);
    assert_eq!(first.digest, second.digest);
    assert_eq!(one.digest(), two.digest());

    // One tick of the authored colour speed on one element: the same quads,
    // the same positions, the same records, a different picture.
    let mut moved = rows();
    if let Some(element) = moved
        .sources
        .first_mut()
        .and_then(|source| source.draws.first_mut())
        .and_then(|draw| draw.elements.first_mut())
    {
        element.colour[1] -= 357.0 / 60.0;
    }
    let mut third = ParticleBuild::default();
    build_particle_content(
        &moved,
        SceneOptions::default(),
        None,
        &mut Vec::new(),
        &mut third,
    )?;
    assert_ne!(first.key, third.key);
    assert_ne!(first.digest, third.digest);

    // So does a position, a scale, a record's UVs and a live count.
    for mutate in [
        (|element: &mut DrawElement| element.centre[0] += 0.25) as fn(&mut _),
        |element| element.rotation[1] += 0.02,
        |element| element.uvs[3] = [0.5, 1.0],
    ] {
        let mut changed = rows();
        if let Some(element) = changed
            .sources
            .first_mut()
            .and_then(|source| source.draws.first_mut())
            .and_then(|draw| draw.elements.first_mut())
        {
            mutate(element);
        }
        let mut build = ParticleBuild::default();
        build_particle_content(
            &changed,
            SceneOptions::default(),
            None,
            &mut Vec::new(),
            &mut build,
        )?;
        assert_ne!(first.key, build.key);
    }
    let mut died = rows();
    if let Some(draw) = died
        .sources
        .first_mut()
        .and_then(|source| source.draws.first_mut())
    {
        draw.elements.pop();
    }
    let mut build = ParticleBuild::default();
    build_particle_content(
        &died,
        SceneOptions::default(),
        None,
        &mut Vec::new(),
        &mut build,
    )?;
    assert_ne!(first.key, build.key);

    // A different owner is a different picture even at equal rows.
    let mut owner = ParticleBuild::default();
    build_particle_content(
        &particles_from(vec![(
            "another",
            vec![engine_draw(37, &[[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]])],
        )]),
        SceneOptions::default(),
        None,
        &mut Vec::new(),
        &mut owner,
    )?;
    assert_ne!(first.key, owner.key);
    Ok(())
}
