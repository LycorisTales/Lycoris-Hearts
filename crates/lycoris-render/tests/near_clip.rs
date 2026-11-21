//! Near-plane policy and index compaction. Tests compare exact index lists with a scalar reference,
//! exercise boundaries, restore unclipped indices and reject malformed inputs.

use lycoris_render::near_clip::{
    CLIP_HALF_WIDTH, ClipOutput, ClipPolicy, ClipRecord, ClipScratch, RecordDiagnostic,
    band_coefficient, clip_and_compact, clip_records,
};
use std::io;

/// Row 2 of `view * model` for a camera looking down -z: `view_depth` returns
/// the vertex's own z. Rows 0/1 pass x and y through unchanged.
const IDENTITY_ROWS: [[f32; 4]; 3] = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., -1., 0.]];

fn engine(near_z: f32, screen_scales: Option<[f32; 2]>) -> ClipPolicy {
    ClipPolicy::EngineFrustum {
        near_z,
        screen_scales,
        scissor_depth: None,
    }
}

/// One record covering the whole buffer, tested with [`IDENTITY_ROWS`].
fn one_record(vertices: usize, indices: usize) -> [ClipRecord; 1] {
    [ClipRecord {
        vertex_base: 0,
        vertex_count: vertices,
        index_base: 0,
        index_count: indices,
        skip: false,
        scissoring: false,
        rows: IDENTITY_ROWS,
    }]
}

struct Run {
    output: Vec<u32>,
    diagnostics: Vec<RecordDiagnostic>,
}

impl Run {
    fn kept(&self, record: &ClipRecord, at: usize) -> &[u32] {
        let start = record.index_base;
        &self.output[start..start + self.diagnostics[at].kept_indices]
    }
}

fn run(
    policy: &ClipPolicy,
    positions: &[[f32; 3]],
    indices: &[u32],
    records: &[ClipRecord],
) -> io::Result<Run> {
    let mut scratch = ClipScratch::new();
    let mut output = vec![0u32; indices.len()];
    let mut diagnostics = vec![RecordDiagnostic::default(); records.len()];
    clip_records(
        policy,
        positions,
        indices,
        records,
        &mut scratch,
        &mut output,
        &mut diagnostics,
    )?;
    Ok(Run {
        output,
        diagnostics,
    })
}

/// Independent scalar reference: the triangles that survive, in input order,
/// written out per record without the two-pass structure `clip_records` uses.
/// Bit-exact by construction — the arithmetic association is
/// `kernels.c::lycoris_near`'s and nothing here rounds differently.
fn reference(
    policy: &ClipPolicy,
    positions: &[[f32; 3]],
    indices: &[u32],
    records: &[ClipRecord],
) -> Vec<Vec<u32>> {
    let near_z = policy.near_z();
    let ClipPolicy::EngineFrustum { screen_scales, .. } = *policy;
    let bands = screen_scales.map(|s| s.map(band_coefficient));
    let mut visible = vec![false; positions.len()];
    for record in records {
        for v in record.vertex_base..record.vertex_base + record.vertex_count {
            if record.skip {
                visible[v] = true;
                continue;
            }
            let p = positions[v];
            let z = -(((p[0] * record.rows[2][0] + p[1] * record.rows[2][1])
                + p[2] * record.rows[2][2])
                + record.rows[2][3]);
            let mut ok = z >= near_z;
            if let Some([kx, ky]) = bands {
                for (row, k) in [(record.rows[0], kx), (record.rows[1], ky)] {
                    let coord = ((p[0] * row[0] + p[1] * row[1]) + p[2] * row[2]) + row[3];
                    ok &= (coord * k).abs() <= z;
                }
            }
            visible[v] = ok;
        }
    }
    records
        .iter()
        .map(|record| {
            let span = &indices[record.index_base..record.index_base + record.index_count];
            span.as_chunks::<3>()
                .0
                .iter()
                .filter(|t| record.skip || t.iter().all(|&i| visible[i as usize]))
                .flatten()
                .copied()
                .collect()
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Hand-computed near-plane cases
// ---------------------------------------------------------------------------

#[test]
fn a_vertex_exactly_at_the_near_plane_survives_and_one_ulp_nearer_does_not() -> io::Result<()> {
    let near = 100.0_f32;
    let records = one_record(3, 3);
    let indices = [0u32, 1, 2];

    let at = [[0., 0., near], [1., 0., 200.], [0., 1., 300.]];
    let result = run(&engine(near, None), &at, &indices, &records)?;
    assert_eq!(result.kept(&records[0], 0), &indices[..]);

    let inside = [[0., 0., near.next_down()], [1., 0., 200.], [0., 1., 300.]];
    let result = run(&engine(near, None), &inside, &indices, &records)?;
    assert_eq!(result.kept(&records[0], 0), &[] as &[u32]);
    assert_eq!(result.diagnostics[0].rejected_triangles, 1);
    // The pristine copy of the range survives under the compacted head.
    assert_eq!(result.output, indices);
    Ok(())
}

#[test]
fn one_vertex_nearer_than_the_plane_kills_the_whole_triangle() -> io::Result<()> {
    // All 47 triangles are rejected when any vertex fails the volume test.
    let near = 100.0_f32;
    let records = one_record(6, 12);
    let indices = [0u32, 1, 2, 0, 1, 3, 0, 3, 4, 3, 4, 5];
    let positions = [
        [0., 0., 200.],
        [1., 0., 300.],
        [2., 0., 400.],
        [3., 0., 50.], // one vertex inside
        [4., 0., 40.], // two inside
        [5., 0., 30.], // three inside
    ];
    let result = run(&engine(near, None), &positions, &indices, &records)?;
    assert_eq!(result.kept(&records[0], 0), &[0, 1, 2]);
    assert_eq!(result.diagnostics[0].rejected_triangles, 3);
    assert_eq!(result.diagnostics[0].kept_indices, 3);
    Ok(())
}

#[test]
fn the_side_bands_accept_0_999_and_reject_1_001_on_x_and_on_y() -> io::Result<()> {
    // TestClipVolumeConstants, restated. sx = sy = 2045 makes k exactly 1, so
    // the band is |coord| <= z.
    let scales = Some([CLIP_HALF_WIDTH, CLIP_HALF_WIDTH]);
    let records = one_record(3, 3);
    let indices = [0u32, 1, 2];
    let depth = 10.0_f32;
    for axis in 0..2usize {
        for (factor, kept) in [(0.999_f32, 3usize), (1.001, 0)] {
            let mut edge = [0., 0., depth];
            edge[axis] = depth * factor;
            let positions = [edge, [0., 0., depth], [0., 0., depth]];
            let result = run(&engine(1.0, scales), &positions, &indices, &records)?;
            assert_eq!(
                result.diagnostics[0].kept_indices, kept,
                "axis {axis} at {factor} of the band"
            );
            // Without screen scales the band is not applied at all.
            let open = run(&engine(1.0, None), &positions, &indices, &records)?;
            assert_eq!(open.diagnostics[0].kept_indices, 3);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Scissoring records
// ---------------------------------------------------------------------------

/// One triangle per row, each corner's z its view depth under
/// [`IDENTITY_ROWS`]: a band failure inside a scissor depth of 10, the same
/// beyond it and on its edge, a corner behind the eye with the rest beyond
/// it, a triangle wholly nearer than a near plane of 1, a corner behind the
/// eye with the rest inside, and a wholly visible triangle.
const SCISSOR_CASES: [[[f32; 3]; 3]; 7] = [
    [[6., 0., 5.], [0., 0., 5.], [0., 1., 5.]],
    [[21., 0., 20.], [0., 0., 20.], [0., 1., 20.]],
    [[11., 0., 10.], [0., 0., 10.], [0., 1., 10.]],
    [[0., 0., -5.], [0., 0., 20.], [1., 0., 20.]],
    [[0., 0., 0.5], [0.1, 0., 0.5], [0., 0.1, 0.5]],
    [[0., 0., -5.], [0., 0., 5.], [1., 0., 5.]],
    [[1., 0., 5.], [0., 0., 5.], [0., 1., 5.]],
];

#[test]
fn scissoring_rescues_only_triangles_with_a_corner_inside_the_scissor_depth() -> io::Result<()> {
    let corners = SCISSOR_CASES.len() * 3;
    let positions: Vec<[f32; 3]> = SCISSOR_CASES.iter().flatten().copied().collect();
    let once: Vec<u32> = (0..corners as u32).collect();
    let indices = [once.as_slice(), once.as_slice()].concat();
    let record = |index_base: usize, scissoring: bool| ClipRecord {
        vertex_base: 0,
        vertex_count: corners,
        index_base,
        index_count: corners,
        skip: false,
        scissoring,
        rows: IDENTITY_ROWS,
    };
    let records = [record(0, true), record(corners, false)];
    // sx = sy = 2045 makes the band |coord| <= z.
    let policy = |scissor_depth| ClipPolicy::EngineFrustum {
        near_z: 1.0,
        screen_scales: Some([CLIP_HALF_WIDTH, CLIP_HALF_WIDTH]),
        scissor_depth,
    };
    let triangle = |case: u32| [3 * case, 3 * case + 1, 3 * case + 2];

    let result = run(&policy(Some(10.0)), &positions, &indices, &records)?;
    assert_eq!(
        result.kept(&records[0], 0),
        [triangle(0), triangle(5), triangle(6)].concat()
    );
    assert_eq!(result.diagnostics[0].rejected_triangles, 4);
    // A plain record still drops every failing triangle whole.
    assert_eq!(result.kept(&records[1], 1), triangle(6));
    assert_eq!(result.diagnostics[1].rejected_triangles, 6);

    // Without a scissor depth the scissoring record does too.
    let result = run(&policy(None), &positions, &indices, &records)?;
    assert_eq!(result.kept(&records[0], 0), triangle(6));
    assert_eq!(result.kept(&records[1], 1), triangle(6));

    assert!(run(&policy(Some(f32::NAN)), &positions, &indices, &records).is_err());
    Ok(())
}

// ---------------------------------------------------------------------------
// Cross-record references and error paths
// ---------------------------------------------------------------------------

#[test]
fn a_rejected_layout_writes_nothing() {
    let positions = [[0., 0., 200.], [1., 0., 200.], [0., 1., 200.]];
    let mut records = one_record(3, 3);
    records[0].index_count = 6; // leaves the index buffer
    let mut scratch = ClipScratch::new();
    let mut output = vec![0xdead_beef_u32; 3];
    let mut diagnostics = vec![
        RecordDiagnostic {
            kept_indices: 7,
            rejected_triangles: 7,
        };
        1
    ];
    assert!(
        clip_records(
            &engine(1.0, None),
            &positions,
            &[0, 1, 2],
            &records,
            &mut scratch,
            &mut output,
            &mut diagnostics,
        )
        .is_err()
    );
    assert_eq!(output, vec![0xdead_beef_u32; 3]);
    assert_eq!(diagnostics[0].kept_indices, 7);
}

// ---------------------------------------------------------------------------
// Index compaction
// ---------------------------------------------------------------------------

#[test]
fn clip_and_compact_produces_one_contiguous_run_per_record() -> io::Result<()> {
    // Two records, the first fully rejected, the second fully kept.
    let positions = [
        [0., 0., -5.],
        [1., 0., -5.],
        [0., 1., -5.],
        [0., 0., 50.],
        [1., 0., 50.],
        [0., 1., 50.],
    ];
    let indices = [0u32, 1, 2, 3, 4, 5];
    let records = [
        ClipRecord {
            vertex_base: 0,
            vertex_count: 3,
            index_base: 0,
            index_count: 3,
            skip: false,
            scissoring: false,
            rows: IDENTITY_ROWS,
        },
        ClipRecord {
            vertex_base: 3,
            vertex_count: 3,
            index_base: 3,
            index_count: 3,
            skip: false,
            scissoring: false,
            rows: IDENTITY_ROWS,
        },
    ];
    let mut scratch = ClipScratch::new();
    let mut output = vec![0u32; indices.len()];
    let mut diagnostics = vec![RecordDiagnostic::default(); records.len()];
    let mut starts = [0usize; 2];
    let kept = clip_and_compact(
        &engine(1.0, None),
        &positions,
        &indices,
        &records,
        &mut scratch,
        ClipOutput {
            indices: &mut output,
            diagnostics: &mut diagnostics,
            starts: &mut starts,
        },
    )?;
    assert_eq!(kept, 3);
    assert_eq!(starts, [0, 0]);
    assert_eq!(&output[0..3], &[3, 4, 5]);
    assert_eq!(diagnostics[0].kept_indices, 0);
    assert_eq!(diagnostics[1].kept_indices, 3);
    Ok(())
}

// ---------------------------------------------------------------------------
// Property tests over a seeded xorshift corpus
// ---------------------------------------------------------------------------

/// Marsaglia xorshift32. Seeded and deterministic; no dependency.
struct XorShift32(u32);

impl XorShift32 {
    fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }

    /// Uniform in `[-1, 1)` with 24 bits of mantissa.
    fn unit(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 / 8_388_608.0 - 1.0
    }

    fn below(&mut self, bound: u32) -> u32 {
        self.next_u32() % bound
    }
}

struct Scene {
    positions: Vec<[f32; 3]>,
    indices: Vec<u32>,
    records: Vec<ClipRecord>,
}

fn scene(rng: &mut XorShift32) -> Scene {
    let mut scene = Scene {
        positions: Vec::new(),
        indices: Vec::new(),
        records: Vec::new(),
    };
    for _ in 0..1 + rng.below(6) {
        let vertex_base = scene.positions.len();
        let vertex_count = 3 + rng.below(9) as usize;
        for _ in 0..vertex_count {
            // Depths straddle a near plane of 1.0 and the bands at |x| <= z.
            scene
                .positions
                .push([rng.unit() * 4., rng.unit() * 4., rng.unit() * 6. + 2.]);
        }
        let index_base = scene.indices.len();
        let triangles = rng.below(7) as usize;
        for _ in 0..triangles {
            for _ in 0..3 {
                scene
                    .indices
                    .push((vertex_base + rng.below(vertex_count as u32) as usize) as u32);
            }
        }
        // Occasional gap in the index buffer, which compaction must remove.
        if rng.below(4) == 0 {
            scene.indices.extend([0u32; 3]);
        }
        scene.records.push(ClipRecord {
            vertex_base,
            vertex_count,
            index_base,
            index_count: triangles * 3,
            skip: rng.below(8) == 0,
            scissoring: false,
            rows: [
                [rng.unit(), rng.unit(), rng.unit(), rng.unit()],
                [rng.unit(), rng.unit(), rng.unit(), rng.unit()],
                [rng.unit(), rng.unit(), -1.0 - rng.unit().abs(), rng.unit()],
            ],
        });
    }
    scene
}

fn policies() -> [ClipPolicy; 3] {
    [
        engine(1.0, None),
        engine(0.0, None),
        engine(1.0, Some([CLIP_HALF_WIDTH, 0.5 * CLIP_HALF_WIDTH])),
    ]
}

#[test]
fn survivors_keep_their_input_order_and_are_a_subsequence_of_the_input() -> io::Result<()> {
    let mut rng = XorShift32(0x5eed_1a7a);
    let mut checked = 0usize;
    for _ in 0..400 {
        let Scene {
            positions,
            indices,
            records,
        } = scene(&mut rng);
        for policy in policies() {
            let result = run(&policy, &positions, &indices, &records)?;
            let expected = reference(&policy, &positions, &indices, &records);
            for (at, record) in records.iter().enumerate() {
                let kept = result.kept(record, at);
                // Bit-exact against the scalar reference, as u32 words.
                assert_eq!(
                    kept,
                    expected[at].as_slice(),
                    "{} record {at}",
                    policy.label()
                );
                // A subsequence of the record's own input triangles, in order.
                let span = &indices[record.index_base..record.index_base + record.index_count];
                let mut source = span.as_chunks::<3>().0.iter();
                for triangle in kept.as_chunks::<3>().0 {
                    assert!(
                        source.any(|candidate| candidate == triangle),
                        "{} record {at} reordered or invented a primitive",
                        policy.label()
                    );
                }
                assert!(kept.len() <= record.index_count);
                assert_eq!(
                    result.diagnostics[at].rejected_triangles,
                    (record.index_count - kept.len()) / 3
                );
                // The tail of the record's slot keeps its pristine copy.
                let tail = record.index_base + kept.len()..record.index_base + record.index_count;
                assert_eq!(result.output[tail.clone()], indices[tail]);
                checked += 1;
            }
        }
    }
    assert!(checked > 3000, "corpus too small: {checked}");
    Ok(())
}
