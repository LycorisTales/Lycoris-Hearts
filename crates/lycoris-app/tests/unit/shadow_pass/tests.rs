use super::*;

#[test]
fn each_shadow_caster_keeps_its_own_programmable_alpha() {
    let identity = lycoris_assets::shadow::ProgrammableColourRate::IDENTITY;
    let faded = caster_programmable_rate(identity, [1.0, 1.0, 1.0, 0.0]);
    let opaque = caster_programmable_rate(identity, [1.0; 4]);
    assert_eq!(faded.slots[0][3], 0.0);
    assert_eq!(opaque.slots[0][3], 1.0);
}
use lycoris_assets::shadow::{HeightProvider, Light};
use std::io;

/// The ping-pong routing, at both accepted sample counts.
///
/// A batch reads the slot the previous one wrote, so no batch may write the
/// slot it reads; and at one sample the last batch has to write the target
/// the caller reads back, because a single-sample attachment carries no
/// resolve. Both are what makes the same pass run at 4x and at 1x.
#[test]
fn the_last_single_sample_batch_writes_the_resolved_target() {
    // Multisampled: strict alternation, every batch in a slot.
    assert_eq!(batch_output(0, 1, 4), Some(1));
    assert_eq!(batch_output(0, 3, 4), Some(1));
    assert_eq!(batch_output(1, 3, 4), Some(0));
    assert_eq!(batch_output(2, 3, 4), Some(1));
    // One sample: the same alternation until the last, which resolves.
    assert_eq!(batch_output(0, 1, 1), None);
    assert_eq!(batch_output(0, 3, 1), Some(1));
    assert_eq!(batch_output(1, 3, 1), Some(0));
    assert_eq!(batch_output(2, 3, 1), None);
    // Whatever the count, a batch never writes the slot it reads, which is
    // `index % 2`.
    for samples in [1, 4] {
        for count in 1..8 {
            for index in 0..count {
                if let Some(slot) = batch_output(index, count, samples) {
                    assert_ne!(slot, index % 2, "batch {index} of {count} at {samples}x");
                }
            }
        }
    }
}

/// The carry rule: only the first batch, and a batch writing the resolved
/// single-sample target, copy the whole target.
#[test]
fn only_the_first_batch_and_the_resolved_target_copy_everything() {
    let previous = Some([10, 20, 30, 40]);
    // Batch zero's output slot holds nothing from this frame.
    assert_eq!(carry_rect(0, Some(1), previous), None);
    assert_eq!(carry_rect(0, None, previous), None);
    // A later batch carries only what the previous batch's resolve wrote.
    assert_eq!(carry_rect(1, Some(0), previous), previous);
    assert_eq!(carry_rect(7, Some(1), previous), previous);
    // An unknown previous rectangle is not a small one.
    assert_eq!(carry_rect(3, Some(1), None), None);
    // The one-sample last batch writes a texture outside the ping-pong
    // pair, which is correct nowhere, so it copies everything.
    assert_eq!(carry_rect(4, None, previous), None);
}

/// The carry rectangle is clipped to the target, never extrapolated past it.
#[test]
fn the_carry_rectangle_is_clipped_to_the_target() {
    let target = [0, 0, 1280, 720];
    assert_eq!(clip_rect([0, 0, 1280, 720], target), [0, 0, 1280, 720]);
    assert_eq!(
        clip_rect([1200, 700, 400, 400], target),
        [1200, 700, 80, 20]
    );
    assert_eq!(clip_rect([2000, 900, 10, 10], target), [1280, 720, 0, 0]);
    assert_eq!(clip_rect([100, 100, 0, 50], target), [100, 100, 0, 50]);
}

/// The union a batch resolves over, taken from the rectangles themselves.
#[test]
fn the_resolve_union_covers_every_counted_volume() {
    assert_eq!(
        union_rect([Some([10, 10, 5, 5]), Some([100, 40, 20, 20])], 1280, 720),
        [10, 10, 110, 50]
    );
    // A volume with no rectangle keeps the whole target.
    assert_eq!(
        union_rect([Some([10, 10, 5, 5]), None], 1280, 720),
        [0, 0, 1280, 720]
    );
    // An empty rectangle is never drawn and contributes nothing.
    assert_eq!(
        union_rect([Some([10, 10, 5, 5]), Some([4, 4, 0, 9])], 1280, 720),
        [10, 10, 5, 5]
    );
    assert_eq!(union_rect([], 1280, 720), [0, 0, 0, 0]);
}

/// A one-dimensional model of the ping-pong pair, run both ways.
///
/// `carry` is the pass as it now encodes it: batch zero copies the whole
/// row, every later batch copies only the previous batch's resolve span.
/// `!carry` is the whole-target copy the pass used to do. The two must agree
/// on the finished row **and** on the slot the caller keeps drawing into,
/// for every sequence of spans, because that agreement is the whole claim
/// that the smaller copy changes no picture.
fn simulate(spans: &[(usize, usize, u8)], width: usize, carry: bool) -> (Vec<u8>, Vec<u8>) {
    // Slot zero holds the scene colour; slot one holds last frame's, which
    // batch zero's whole-row copy is what makes irrelevant.
    let mut slots = [
        (0..width).map(|x| (x * 7 % 251) as u8).collect::<Vec<u8>>(),
        vec![0xAA; width],
    ];
    let mut previous: Option<(usize, usize)> = None;
    for (index, (start, end, colour)) in spans.iter().copied().enumerate() {
        let (source, output) = (index % 2, (index + 1) % 2);
        let copy = if !carry || index == 0 {
            Some((0, width))
        } else {
            previous
        };
        if let Some((from, to)) = copy {
            let carried: Vec<u8> = slots[source][from..to].to_vec();
            slots[output][from..to].copy_from_slice(&carried);
        }
        // Any function of the source pixel and the batch colour; the claim
        // is about which pixels are written, not about the blend.
        let resolved: Vec<u8> = slots[source][start..end]
            .iter()
            .map(|value| value.wrapping_sub(colour))
            .collect();
        slots[output][start..end].copy_from_slice(&resolved);
        previous = Some((start, end));
    }
    let finished = spans.len() % 2;
    (slots[finished].clone(), slots[1 - finished].clone())
}

#[test]
fn the_carried_copy_draws_the_same_row_as_a_whole_target_copy() {
    let width = 24;
    let mut cases: Vec<Vec<(usize, usize, u8)>> = vec![
        vec![],
        vec![(0, 24, 3)],
        vec![(2, 6, 3), (5, 9, 3), (20, 24, 7)],
        // Empty spans: a batch that resolved nothing carries nothing.
        vec![(4, 4, 1), (0, 24, 2), (7, 7, 3), (1, 5, 4)],
        vec![(0, 24, 1), (0, 24, 2), (0, 24, 3), (0, 24, 4)],
    ];
    // A deterministic sweep, so the claim is not resting on five sequences.
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    for length in 1..12usize {
        let mut spans = Vec::new();
        for _ in 0..length {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            let a = (state >> 33) as usize % (width + 1);
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            let b = (state >> 33) as usize % (width + 1);
            spans.push((a.min(b), a.max(b), (state >> 17) as u8));
        }
        cases.push(spans);
    }
    for spans in &cases {
        assert_eq!(
            simulate(spans, width, true),
            simulate(spans, width, false),
            "spans {spans:?}"
        );
    }
}

/// The measurement switch parses only the values it documents, and an
/// ablation never claims to be drawing the finished picture.
#[test]
fn the_probe_names_the_values_it_accepts() {
    for (text, expected) in [
        ("full", Ablation::Full),
        ("NONE", Ablation::Nothing),
        ("copy", Ablation::CopyOnly),
        ("counter", Ablation::Counter),
        ("no-copy", Ablation::NoCopy),
    ] {
        assert_eq!(Ablation::parse(text), Some(expected));
        assert_eq!(Ablation::parse(expected.name()), Some(expected));
    }
    assert_eq!(Ablation::parse("legacy"), None);
    assert_eq!(Ablation::parse(""), None);
    // The default is the pass, with neither legacy half selected.
    let default = Probe::default();
    assert!(!default.legacy_copy && !default.legacy_keys);
    assert!(!default.legacy_bounds && !default.legacy_depth && !default.legacy_empty);
    assert_eq!(default.ablation, Ablation::Full);
    assert_eq!(
        default.name(),
        "carried-copy+per-draw-keys+near-clipped-bounds+strict-depth+dropped-empty+full"
    );
    // The two halves are independent, and `legacy` is both.
    let copy_only = default.with_token("legacy-copy");
    assert_eq!(
        copy_only.map(|p| (p.legacy_copy, p.legacy_keys)),
        Some((true, false))
    );
    let keys_only = default.with_token("legacy-keys");
    assert_eq!(
        keys_only.map(|p| (p.legacy_copy, p.legacy_keys)),
        Some((false, true))
    );
    let both = default.with_token("LEGACY");
    assert_eq!(
        both.map(|p| (p.legacy_copy, p.legacy_keys)),
        Some((true, true))
    );
    assert_eq!(
        default
            .with_token(" full ")
            .map(|p| (p.legacy_copy, p.legacy_keys)),
        Some((false, false))
    );
    assert_eq!(default.with_token("copy"), None);
    // An empty variable is an unset one, not a typo to complain about.
    assert_eq!(
        default
            .with_token("")
            .map(|p| (p.legacy_copy, p.legacy_keys)),
        Some((false, false))
    );
    // Only an ablation stops drawing a finished picture; a legacy half
    // draws the earlier one, which is a comparison, not a reduction.
    for legacy_copy in [false, true] {
        for legacy_keys in [false, true] {
            let base = Probe {
                legacy_copy,
                legacy_keys,
                legacy_bounds: false,
                legacy_depth: false,
                legacy_empty: false,
                ablation: Ablation::Full,
            };
            assert!(base.draws_the_picture());
            for ablation in [
                Ablation::Nothing,
                Ablation::CopyOnly,
                Ablation::Counter,
                Ablation::NoCopy,
            ] {
                assert!(!Probe { ablation, ..base }.draws_the_picture());
            }
        }
    }
    assert_eq!(
        Probe {
            legacy_copy: true,
            legacy_keys: true,
            legacy_bounds: true,
            legacy_depth: true,
            legacy_empty: true,
            ablation: Ablation::Counter
        }
        .name(),
        "legacy-copy+legacy-keys+legacy-bounds+legacy-depth+legacy-empty+counter"
    );
    // Only `legacy-depth` draws a different finished picture.
    assert!(
        Probe {
            legacy_copy: true,
            legacy_keys: true,
            legacy_bounds: true,
            legacy_depth: false,
            legacy_empty: true,
            ablation: Ablation::Full
        }
        .draws_the_current_picture()
    );
    assert!(
        !Probe {
            legacy_depth: true,
            ..Probe::default()
        }
        .draws_the_current_picture()
    );
    // `legacy` still selects every half, and the new one is named.
    assert_eq!(
        default.with_token("legacy").map(|p| p.legacy_bounds),
        Some(true)
    );
    assert_eq!(
        default.with_token("legacy-bounds").map(|p| (
            p.legacy_copy,
            p.legacy_keys,
            p.legacy_bounds
        )),
        Some((false, false, true))
    );
    assert_eq!(
        default.with_token("legacy-depth").map(|p| p.legacy_depth),
        Some(true)
    );
    assert_eq!(
        default.with_token("legacy").map(|p| p.legacy_depth),
        Some(true)
    );
    assert_eq!(
        default.with_token("legacy-empty").map(|p| p.legacy_empty),
        Some(true)
    );
}

/// A fresh binding cache holds nothing and names no views, so the first
/// frame mints and every later one with the same views reuses.
#[test]
fn the_binding_cache_starts_empty() {
    let cache = SceneBindCache::default();
    assert!(cache.entries.is_empty());
    assert!(cache.views.is_none());
}

fn candidate(rect: Option<[u32; 4]>, alpha: u8) -> BatchCandidate {
    BatchCandidate {
        rect,
        rgb: [19, 51, 43],
        alpha,
    }
}

/// Disjoint volumes of one colour share a batch; overlapping ones never do,
/// whatever their colour, because one stencil would darken the overlap once
/// where two batches darken it twice.
#[test]
fn only_disjoint_same_colour_volumes_share_a_batch() {
    let disjoint = [
        candidate(Some([0, 0, 10, 10]), 64),
        candidate(Some([20, 0, 10, 10]), 64),
        candidate(Some([0, 20, 10, 10]), 64),
    ];
    assert_eq!(group_volumes(&disjoint).ok(), Some(vec![vec![0, 1, 2]]));
    // Touching edges are disjoint: the right edge is exclusive.
    assert!(volumes_are_disjoint(
        Some([0, 0, 10, 10]),
        Some([10, 0, 10, 10])
    ));
    // One overlapping pixel is enough to separate them.
    let overlapping = [
        candidate(Some([0, 0, 10, 10]), 64),
        candidate(Some([9, 9, 10, 10]), 64),
    ];
    assert_eq!(
        group_volumes(&overlapping).ok(),
        Some(vec![vec![0], vec![1]])
    );
    // Same rectangle, different alpha: never merged, and never reordered
    // past each other either, because the two resolves do not commute.
    let mixed = [
        candidate(Some([0, 0, 10, 10]), 64),
        candidate(Some([0, 0, 10, 10]), 32),
        candidate(Some([40, 40, 4, 4]), 64),
    ];
    let groups = group_volumes(&mixed).ok().unwrap_or_default();
    assert_eq!(groups.len(), 2, "{groups:?}");
    assert!(
        groups[0].contains(&0) && groups[1].contains(&1),
        "{groups:?}"
    );
    // A volume with no rectangle covers everything and meets everything.
    let unbounded = [candidate(None, 64), candidate(Some([0, 0, 1, 1]), 64)];
    assert_eq!(group_volumes(&unbounded).ok(), Some(vec![vec![0], vec![1]]));
    // An empty rectangle is never drawn, so it meets nothing.
    let empty = [candidate(Some([5, 5, 0, 4]), 64), candidate(None, 64)];
    assert_eq!(group_volumes(&empty).ok(), Some(vec![vec![0, 1]]));
}

/// A volume the counter pass would skip leaves its batch, and a batch with
/// nothing left in it is not encoded at all.
#[test]
fn empty_volumes_and_the_batches_they_alone_filled_are_dropped() {
    let candidates = [
        candidate(Some([0, 0, 10, 10]), 64),  // 0: drawn
        candidate(Some([5, 5, 0, 4]), 64),    // 1: zero width
        candidate(Some([20, 0, 4, 0]), 64),   // 2: zero height
        candidate(None, 64),                  // 3: whole target, kept
        candidate(Some([40, 40, 4, 4]), 128), // 4: drawn, other colour
    ];
    let groups = vec![vec![0, 1], vec![1, 2], vec![3], vec![2], vec![4]];
    assert_eq!(
        drop_empty_volumes(groups, &candidates),
        vec![vec![0], vec![3], vec![4]],
        "only the drawn members survive, and the batches left with none go"
    );
    // Nothing to draw at all is no batch at all, so no render pass, no
    // stencil clear, no carry copy and no resolve are encoded.
    assert!(
        drop_empty_volumes(vec![vec![1], vec![2]], &candidates).is_empty(),
        "a frame whose every volume is off screen encodes no batch"
    );
    // A volume with no rectangle keeps the whole target and is never
    // dropped: being wrong in that direction would lose coverage.
    assert_eq!(
        drop_empty_volumes(vec![vec![3]], &candidates),
        vec![vec![3]]
    );
}

#[derive(Default)]
struct RecordingTerrain {
    queries: Vec<[f32; 3]>,
    roots: Vec<f32>,
    heights: Vec<f32>,
}

impl HeightProvider for RecordingTerrain {
    fn height(&mut self, point: [f32; 3]) -> io::Result<f32> {
        self.queries.push(point);
        self.heights
            .get(self.queries.len() - 1)
            .copied()
            .ok_or_else(|| io::Error::other("unexpected height query"))
    }
}

impl SceneHeightInterface for RecordingTerrain {
    fn set_query_root_y(&mut self, y: f32) {
        self.roots.push(y);
    }
}

fn parameters(projection_mode: u8) -> lycoris_formats::ssf::VolumeShadowParameters {
    lycoris_formats::ssf::VolumeShadowParameters {
        caster_node: 91,
        flag_91: true,
        height_fade_enabled: false,
        max_shadows: 3,
        projection_mode,
        parameter_98: 0.0,
        plane: [0.0, 1.0, 0.0, 0.0],
        colour_scale: 100.0,
        height_fade_scale: 50.0,
        colour_rgb: [19, 51, 43],
    }
}

fn caster(probe_y_offset: f32, root_local_y: f32) -> crate::scene_pass::RetainedShadow {
    crate::scene_pass::RetainedShadow {
        framebuffer_alpha_msb: true,
        native: lycoris_engine::animation_shadow::ShadowObject {
            tree_offset: 0,
            node: 0,
            primary: 0,
            class: lycoris_engine::animation_shadow::ShadowClass::Volume,
        },
        model_index: 1,
        registration: 1,
        sorted_at_map_attach: false,
        records: Vec::new(),
        projected_parameters: None,
        attachment: None,
        mesh_segment: 0,
        flags: 0x80,
        parameters: Some(parameters(2)),
        vertices: Vec::new(),
        shadow_position: [0.0; 3],
        caster_position: [4.0, 30.0, -8.0],
        caster_light_mask: 1,
        probe_y_offset,
        root_local_y,
        programmable_colour_rate: [1.0; 4],
    }
}

#[test]
fn the_terrain_source_makes_both_ground_queries() -> io::Result<()> {
    let mut terrain = RecordingTerrain {
        heights: vec![6.0, 9.0],
        ..RecordingTerrain::default()
    };
    let caster = caster(2.0, -3.0);
    let parameters = parameters(2);
    let plane = {
        let mut source = ScenePlaneSource::MapTerrain {
            provider: &mut terrain,
            sideways: None,
        };
        assert_eq!(source.name(), "map-terrain");
        source
            .plane(0, Light::Directional([0.0, 1.0, 0.0]), &caster, &parameters)?
            .ok_or_else(|| io::Error::other("terrain source produced no plane"))?
    };
    assert_eq!(terrain.roots, vec![-3.0]);
    assert_eq!(terrain.queries.len(), 2);
    // First query: the caster position with the mesh probe offset removed.
    assert_eq!(terrain.queries[0], [4.0, 28.0, -8.0]);
    // Second: that point flattened onto the first query's ground plane. A
    // straight-down light projects it to the plane's own height.
    assert_eq!(terrain.queries[1][1], 6.0);
    // `max(9, 6) + flat_bias(10)`, on the engine's [0, -1, 0, h] form.
    assert_eq!(plane, [0.0, -1.0, 0.0, 19.0]);
    Ok(())
}

/// Authored mode zero keeps the current plane and asks the terrain nothing,
/// exactly as `prepare_plane` returns before reading any other input.
#[test]
fn mode_zero_keeps_the_authored_plane_without_a_query() -> io::Result<()> {
    let mut terrain = RecordingTerrain::default();
    let caster = caster(0.0, 0.0);
    let parameters = parameters(0);
    {
        let mut source = ScenePlaneSource::MapTerrain {
            provider: &mut terrain,
            sideways: None,
        };
        assert_eq!(
            source.plane(0, Light::Directional([0.0, 1.0, 0.0]), &caster, &parameters)?,
            Some([0.0, 1.0, 0.0, 0.0])
        );
    }
    assert!(terrain.queries.is_empty());
    Ok(())
}

#[test]
fn the_sideways_branch_is_refused_rather_than_invented() {
    let mut terrain = RecordingTerrain::default();
    let caster = caster(0.0, 0.0);
    let parameters = parameters(2);
    let mut source = ScenePlaneSource::MapTerrain {
        provider: &mut terrain,
        sideways: None,
    };
    let result = source.plane(0, Light::Directional([1.0, 0.0, 0.0]), &caster, &parameters);
    assert!(result.is_err());
}

/// The regression source answers from the preview's own prepared planes and
/// reports a miss instead of substituting one.
#[test]
fn the_volume_preview_source_answers_by_manager_light_index() -> io::Result<()> {
    let planes = [
        (0usize, [0.0, -1.0, 0.0, 10.00005]),
        (1, [0.0, -1.0, 0.0, 4.0]),
    ];
    let caster = caster(0.0, 0.0);
    let parameters = parameters(2);
    let mut source = ScenePlaneSource::VolumePreview(&planes);
    assert_eq!(source.name(), "volume-preview");
    assert_eq!(
        source.plane(1, Light::Directional([0.0, 1.0, 0.0]), &caster, &parameters)?,
        Some([0.0, -1.0, 0.0, 4.0])
    );
    assert_eq!(
        source.plane(7, Light::Directional([0.0, 1.0, 0.0]), &caster, &parameters)?,
        None
    );
    Ok(())
}

#[test]
fn map_six_terrain_heights_are_unchanged_by_the_per_package_rule() -> io::Result<()> {
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs::{Address, Vfs},
    };
    use lycoris_render::map_scene::ScaleFlagPolicy;
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH").map(std::path::PathBuf::from) else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    if !path.exists() {
        println!("skipped: LYCORIS_GAME_PATH {} is absent", path.display());
        return Ok(());
    }
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let limit = DEFAULT_READ_LIMIT as usize;
    let mut vfs = Vfs::new(source.as_ref(), limit);
    let read = |vfs: &mut Vfs<'_>, address: &str| -> io::Result<Vec<u8>> {
        let parsed: Address = address
            .parse()
            .map_err(|_| io::Error::other("bad VFS address"))?;
        vfs.read(&parsed)
    };
    let map = read(&mut vfs, "212/3~0")?;
    let terrain = read(&mut vfs, "212/5~0")?;
    let segments = lycoris_formats::chain::segments(&map, 65536)?;
    assert_eq!(
        crate::materials::package_scale_flag_mode(&segments, ScaleFlagPolicy::Archive)?,
        lycoris_assets::transform::ScaleFlagMode::Authored,
        "map 6 sets scene asset handler+0x9E"
    );
    let landscape = lycoris_formats::rlf::parse(&terrain, 255, 1_000_000)?;
    let probes = [
        [0.0, 0.0, 0.0],
        [4.0, 30.0, -8.0],
        [4.0, 28.0, -8.0],
        [-120.0, 40.0, 60.0],
        [200.0, 0.0, -200.0],
    ];
    let sample = |policy| -> io::Result<(usize, usize, Vec<f32>)> {
        let mut bound =
            MapTerrain::bind_with_policy(&segments, &landscape, 65536, 1_000_000, policy)?;
        bound.set_query_root_y(0.0);
        let mut heights = Vec::new();
        for probe in probes {
            heights.push(bound.height(probe)?);
        }
        Ok((bound.attached, bound.groups, heights))
    };
    let archive = sample(ScaleFlagPolicy::Archive)?;
    let forced = sample(ScaleFlagPolicy::ForceInherit)?;
    println!(
        "map 6 terrain: {} of {} groups attached, heights {:?}",
        archive.0, archive.1, archive.2
    );
    assert_eq!(
        (archive.0, archive.1),
        (forced.0, forced.1),
        "the same RLF2 groups must attach under both readings"
    );
    // Bit for bit, not within a tolerance: no map node moves, so no
    // triangle the group walk reduces over moves either.
    assert_eq!(
        archive.2, forced.2,
        "map 6 terrain heights differ between scale-flag readings"
    );
    Ok(())
}
