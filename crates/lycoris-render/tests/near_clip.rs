//! Near-plane policy and index compaction. Tests compare exact index lists with a scalar reference,
//! exercise boundaries, restore unclipped indices and reject malformed inputs.

use lycoris_render::near_clip::{
    AUTO_NEAR_DIVISOR, CLIP_HALF_WIDTH, ClipOutput, ClipPolicy, ClipRecord, ClipScratch, Guard,
    LEGACY_GUARD_ABS, LEGACY_GUARD_REL, RecordDiagnostic, auto_near_plane, band_coefficient,
    clip_and_compact, clip_records, compact_indices, ordered_row_dot, vertex_survives, view_depth,
};
use std::io;

/// Row 2 of `view * model` for a camera looking down -z: `view_depth` returns
/// the vertex's own z. Rows 0/1 pass x and y through unchanged.
const IDENTITY_ROWS: [[f32; 4]; 3] = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., -1., 0.]];

fn legacy(near_z: f32) -> ClipPolicy {
    ClipPolicy::LegacyNearGuard {
        near_z,
        guard: Guard::LEGACY,
    }
}

fn engine(near_z: f32, screen_scales: Option<[f32; 2]>) -> ClipPolicy {
    ClipPolicy::EngineFrustum {
        near_z,
        screen_scales,
        guard: None,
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
    let bands = match *policy {
        ClipPolicy::LegacyNearGuard { .. } => None,
        ClipPolicy::EngineFrustum { screen_scales, .. } => {
            screen_scales.map(|s| s.map(band_coefficient))
        }
    };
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
// Constants
// ---------------------------------------------------------------------------

#[test]
fn pinned_constants_match_their_cited_sources() {
    // model_viewer._NEAR_GUARD_REL / _NEAR_GUARD_ABS.
    assert_eq!(LEGACY_GUARD_REL, 8.0 * f32::EPSILON);
    assert_eq!(LEGACY_GUARD_REL.to_bits(), 0x3580_0000);
    assert_eq!(LEGACY_GUARD_ABS, 1e-4_f32);
    assert_eq!(Guard::LEGACY.rel, LEGACY_GUARD_REL);
    assert_eq!(Guard::LEGACY.abs, LEGACY_GUARD_ABS);

    assert_eq!(CLIP_HALF_WIDTH, 2045.0);
    assert_eq!(band_coefficient(CLIP_HALF_WIDTH), 1.0);
    assert_eq!(band_coefficient(4090.0), 2.0);

    assert_eq!(AUTO_NEAR_DIVISOR, 16.0);
    assert_eq!(auto_near_plane(1535.9991) * 16.0, 1535.9991_f32);
    // Two camera poses with distinct near-plane behavior.
    assert!((auto_near_plane(1535.9991) - 95.99995).abs() < 5e-5);
    assert!((auto_near_plane(703.4172) - 43.96358).abs() < 5e-5);
}

#[test]
fn depth_is_row_two_negated_in_the_reference_association() {
    let row = [2., 3., 5., 7.];
    let p = [11., 13., 17.];
    // (((11*2 + 13*3) + 17*5) + 7) = 153, negated.
    assert_eq!(ordered_row_dot(&row, &p), 153.0);
    assert_eq!(view_depth(&row, &p), -153.0);
    // The association is the reference's, not a left fold through one
    // accumulator and not a fused multiply-add.
    assert_eq!(
        ordered_row_dot(&row, &p),
        ((p[0] * row[0] + p[1] * row[1]) + p[2] * row[2]) + row[3]
    );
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
    let result = run(&legacy(near), &at, &indices, &records)?;
    assert_eq!(result.kept(&records[0], 0), &indices[..]);

    let inside = [[0., 0., near.next_down()], [1., 0., 200.], [0., 1., 300.]];
    let result = run(&legacy(near), &inside, &indices, &records)?;
    assert_eq!(result.kept(&records[0], 0), &[] as &[u32]);
    assert_eq!(result.diagnostics[0].rejected_triangles, 1);
    // The pristine copy of the range survives under the compacted head.
    assert_eq!(result.output, indices);
    Ok(())
}

#[test]
fn the_guard_band_is_eight_ulps_relative_plus_one_ten_thousandth() -> io::Result<()> {
    let near = 100.0_f32;
    let records = one_record(1, 0);
    // Half-width of the band at |z| ~ 100: 8*eps*100 + 1e-4 = 1.9537e-4.
    let half = LEGACY_GUARD_REL * 100.0 + LEGACY_GUARD_ABS;
    assert!((half - 1.9537e-4).abs() < 1e-8, "{half}");
    let cases = [
        // (z, visible, risky)
        (100.0_f32, true, true), // exactly on the plane
        (100.0001, true, true),  // just inside the band, beyond the plane
        (99.9999, false, true),  // just inside the band, nearer than the plane
        (100.0005, true, false), // just outside the band, beyond the plane
        (99.9, false, false),    // outside the band, nearer than the plane
    ];
    for (z, visible, risky) in cases {
        let positions = [[0., 0., z]];
        let result = run(&legacy(near), &positions, &[], &records)?;
        assert_eq!(result.diagnostics[0].risky, risky, "risky at z={z}");
        let survived = vertex_survives(&legacy(near), &IDENTITY_ROWS, &positions[0]);
        assert_eq!(survived, visible, "visible at z={z}");
    }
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
    let result = run(&legacy(near), &positions, &indices, &records)?;
    assert_eq!(result.kept(&records[0], 0), &[0, 1, 2]);
    assert_eq!(result.diagnostics[0].rejected_triangles, 3);
    assert_eq!(result.diagnostics[0].kept_indices, 3);
    Ok(())
}

#[test]
fn every_vertex_behind_the_eye_leaves_an_empty_record() -> io::Result<()> {
    let records = one_record(3, 3);
    let positions = [[0., 0., -5.], [1., 0., -5.], [0., 1., -5.]];
    let result = run(&legacy(1.0), &positions, &[0, 1, 2], &records)?;
    assert_eq!(result.diagnostics[0].kept_indices, 0);
    assert_eq!(result.diagnostics[0].rejected_triangles, 1);
    Ok(())
}

#[test]
fn whole_triangle_rejection_reproduces_the_legacy_zero_three_zero_three_counts() -> io::Result<()> {
    // test_render_uploads.py::test_packed_near_ranges_...: four one-triangle
    // items alternating z = -5 and z = 5, near = 1, counts [0, 3, 0, 3].
    let mut positions = Vec::new();
    let mut indices = Vec::new();
    let mut records = Vec::new();
    for item in 0..4usize {
        let z = if item % 2 == 0 { -5. } else { 5. };
        for corner in 0..3usize {
            positions.push([corner as f32, 0., z]);
            indices.push((item * 3 + corner) as u32);
        }
        records.push(ClipRecord {
            vertex_base: item * 3,
            vertex_count: 3,
            index_base: item * 3,
            index_count: 3,
            skip: false,
            rows: IDENTITY_ROWS,
        });
    }
    let result = run(&legacy(1.0), &positions, &indices, &records)?;
    let counts: Vec<usize> = result.diagnostics.iter().map(|d| d.kept_indices).collect();
    assert_eq!(counts, vec![0, 3, 0, 3]);
    for at in [1usize, 3] {
        assert_eq!(
            result.kept(&records[at], at),
            &indices[at * 3..at * 3 + 3],
            "record {at} keeps its own indices, unmoved"
        );
    }
    Ok(())
}

#[test]
fn a_skipped_record_passes_through_untouched_and_is_never_risky() -> io::Result<()> {
    // The orbit-camera path: clipping off restores the pristine index list.
    let mut records = one_record(3, 3);
    records[0].skip = true;
    let indices = [2u32, 0, 1];
    let positions = [[0., 0., -100.], [1., 0., -100.], [0., 1., -100.]];
    let result = run(&legacy(1.0), &positions, &indices, &records)?;
    assert_eq!(result.output, indices);
    assert_eq!(
        result.diagnostics[0],
        RecordDiagnostic {
            kept_indices: 3,
            rejected_triangles: 0,
            risky: false,
        }
    );
    Ok(())
}

#[test]
fn an_empty_scene_clips_and_compacts_without_error() -> io::Result<()> {
    // test_render_uploads.py::test_empty_scene_between_stop_and_restart_...
    let result = run(&legacy(1.0), &[], &[], &[])?;
    assert!(result.output.is_empty());
    assert!(result.diagnostics.is_empty());
    let mut scratch = ClipScratch::new();
    let kept = clip_and_compact(
        &legacy(1.0),
        &[],
        &[],
        &[],
        &mut scratch,
        ClipOutput {
            indices: &mut [],
            diagnostics: &mut [],
            starts: &mut [],
        },
    )?;
    assert_eq!(kept, 0);
    // A record with no triangles is also legal and yields nothing.
    let records = one_record(0, 0);
    assert_eq!(
        run(&legacy(1.0), &[], &[], &records)?.diagnostics[0].kept_indices,
        0
    );
    Ok(())
}

#[test]
fn the_record_minimum_depth_is_the_exact_boundary_of_the_near_test() -> io::Result<()> {
    // test_packed_draw.py::test_near_boundaries_match_reference_matvec.
    let records = one_record(3, 3);
    let indices = [0u32, 1, 2];
    let rows = records[0].rows;
    let positions = [[0.25, -3.5, 137.5], [-9.0, 2.0, 96.125], [4.0, 4.0, 512.0]];
    let boundary = positions
        .iter()
        .map(|p| view_depth(&rows[2], p))
        .fold(f32::INFINITY, f32::min);
    assert_eq!(boundary, 96.125);

    let result = run(&legacy(boundary), &positions, &indices, &records)?;
    assert_eq!(result.kept(&records[0], 0), &indices[..]);
    let result = run(&legacy(boundary.next_up()), &positions, &indices, &records)?;
    assert_eq!(result.diagnostics[0].kept_indices, 0);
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

#[test]
fn the_two_policies_differ_exactly_by_the_side_bands() -> io::Result<()> {
    // The full clip volume rejects all 85 triangles; the near plane alone rejects only 27.
    let records = one_record(3, 3);
    let indices = [0u32, 1, 2];
    // Well beyond the near plane, well outside the x band.
    let positions = [[500., 0., 10.], [0., 0., 20.], [0., 0., 30.]];
    let scales = Some([CLIP_HALF_WIDTH, CLIP_HALF_WIDTH]);
    assert_eq!(
        run(&legacy(1.0), &positions, &indices, &records)?.diagnostics[0].kept_indices,
        3,
        "LegacyNearGuard tests the near half-space only"
    );
    assert_eq!(
        run(&engine(1.0, scales), &positions, &indices, &records)?.diagnostics[0].kept_indices,
        0,
        "EngineFrustum rejects on the side band as VU1 does"
    );
    // With the bands switched off the two policies agree everywhere.
    assert_eq!(
        run(&engine(1.0, None), &positions, &indices, &records)?.output,
        run(&legacy(1.0), &positions, &indices, &records)?.output
    );
    assert_eq!(legacy(1.0).label(), "LegacyNearGuard");
    assert_eq!(engine(1.0, None).label(), "EngineFrustum");
    Ok(())
}

#[test]
fn a_band_edge_vertex_raises_risky_when_the_engine_policy_carries_a_guard() -> io::Result<()> {
    let policy = ClipPolicy::EngineFrustum {
        near_z: 1.0,
        screen_scales: Some([CLIP_HALF_WIDTH, CLIP_HALF_WIDTH]),
        guard: Some(Guard::LEGACY),
    };
    let records = one_record(1, 0);
    // Exactly on the x band edge at z = 100.
    let on_edge = [[100., 0., 100.]];
    assert!(run(&policy, &on_edge, &[], &records)?.diagnostics[0].risky);
    // Well clear of every boundary.
    let clear = [[1., 0., 100.]];
    assert!(!run(&policy, &clear, &[], &records)?.diagnostics[0].risky);
    // No guard, no tripwire, same visibility.
    let unguarded = engine(1.0, Some([CLIP_HALF_WIDTH, CLIP_HALF_WIDTH]));
    assert!(!run(&unguarded, &on_edge, &[], &records)?.diagnostics[0].risky);
    assert_eq!(
        vertex_survives(&policy, &IDENTITY_ROWS, &on_edge[0]),
        vertex_survives(&unguarded, &IDENTITY_ROWS, &on_edge[0])
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Cross-record references and error paths
// ---------------------------------------------------------------------------

#[test]
fn a_triangle_may_reference_another_records_vertices() -> io::Result<()> {
    // lycoris_near completes the per-vertex pass over every record before it
    // tests any triangle, so a cross-record index reads that record's result.
    let positions = [
        [0., 0., 200.],
        [1., 0., 200.],
        [0., 1., 200.],
        [0., 0., 10.], // second record, rejected by its own near plane
    ];
    let indices = [0u32, 1, 2, 0, 1, 3];
    let records = [
        ClipRecord {
            vertex_base: 0,
            vertex_count: 3,
            index_base: 0,
            index_count: 6,
            skip: false,
            rows: IDENTITY_ROWS,
        },
        ClipRecord {
            vertex_base: 3,
            vertex_count: 1,
            index_base: 6,
            index_count: 0,
            skip: false,
            rows: IDENTITY_ROWS,
        },
    ];
    let result = run(&legacy(100.0), &positions, &indices, &records)?;
    assert_eq!(result.kept(&records[0], 0), &[0, 1, 2]);
    Ok(())
}

#[test]
fn malformed_layouts_are_reported_rather_than_silently_clipping_nothing() {
    let positions = [[0., 0., 200.], [1., 0., 200.], [0., 1., 200.]];
    let indices = [0u32, 1, 2];
    let good = one_record(3, 3);
    let policy = legacy(1.0);

    let mut bad = good;
    bad[0].index_count = 2;
    assert!(
        run(&policy, &positions, &indices, &bad).is_err(),
        "not whole triangles"
    );

    let mut bad = good;
    bad[0].vertex_count = 4;
    assert!(
        run(&policy, &positions, &indices, &bad).is_err(),
        "leaves the vertex buffer"
    );

    let mut bad = good;
    bad[0].index_base = 1;
    assert!(
        run(&policy, &positions, &indices, &bad).is_err(),
        "leaves the index buffer"
    );

    // An index outside the vertex buffer: lycoris_near's own failure.
    assert!(
        run(&policy, &positions, &[0, 1, 3], &good).is_err(),
        "index outside the vertex buffer"
    );

    // Overlapping or descending record ranges cannot be compacted.
    let overlapping = [
        ClipRecord {
            index_base: 0,
            index_count: 3,
            vertex_base: 0,
            vertex_count: 3,
            skip: false,
            rows: IDENTITY_ROWS,
        },
        ClipRecord {
            index_base: 1,
            index_count: 0,
            vertex_base: 0,
            vertex_count: 0,
            skip: false,
            rows: IDENTITY_ROWS,
        },
    ];
    assert!(run(&policy, &positions, &indices, &overlapping).is_err());

    // Nonfinite policy parameters and rows.
    assert!(run(&legacy(f32::NAN), &positions, &indices, &good).is_err());
    let mut bad = good;
    bad[0].rows[2][0] = f32::INFINITY;
    assert!(run(&policy, &positions, &indices, &bad).is_err());
    // Rows 0/1 are not read by the legacy policy, so they are not validated.
    let mut unread = good;
    unread[0].rows[0][0] = f32::NAN;
    assert!(run(&policy, &positions, &indices, &unread).is_ok());
    assert!(
        run(
            &engine(1.0, Some([CLIP_HALF_WIDTH, CLIP_HALF_WIDTH])),
            &positions,
            &indices,
            &unread
        )
        .is_err(),
        "the engine policy does read rows 0/1"
    );
}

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
            risky: true,
        };
        1
    ];
    assert!(
        clip_records(
            &legacy(1.0),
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
fn compaction_removes_holes_without_reordering_a_surviving_primitive() -> io::Result<()> {
    let mut indices: Vec<u32> = (0..18).collect();
    let bases = [0usize, 6, 12];
    let counts = [3usize, 0, 6];
    let mut starts = [0usize; 3];
    compact_indices(&bases, &counts, 18, &mut indices, &mut starts)?;
    assert_eq!(starts, [0, 3, 3]);
    assert_eq!(&indices[0..3], &[0, 1, 2]);
    assert_eq!(&indices[3..9], &[12, 13, 14, 15, 16, 17]);
    Ok(())
}

#[test]
fn compaction_accepts_gaps_between_record_ranges() -> io::Result<()> {
    // The end of one record's slot need not be the start of the next; the gap
    // is exactly what compaction removes.
    let mut indices: Vec<u32> = (0..20).collect();
    let bases = [0usize, 10];
    let counts = [3usize, 3];
    let mut starts = [0usize; 2];
    compact_indices(&bases, &counts, 20, &mut indices, &mut starts)?;
    assert_eq!(starts, [0, 3]);
    assert_eq!(&indices[0..6], &[0, 1, 2, 10, 11, 12]);
    Ok(())
}

#[test]
fn compaction_validates_before_it_moves_anything() {
    let pristine: Vec<u32> = (0..12).collect();
    let cases: [(&[usize], &[usize], usize); 4] = [
        (&[0, 6], &[9, 3], 12), // a run leaves its slot
        (&[0, 6], &[4, 3], 12), // not a whole number of triangles
        (&[6, 0], &[3, 3], 12), // descending bases
        (&[0, 6], &[3, 3], 13), // capacity beyond the buffer
    ];
    for (bases, counts, capacity) in cases {
        let mut indices = pristine.clone();
        let mut starts = vec![0usize; bases.len()];
        assert!(
            compact_indices(bases, counts, capacity, &mut indices, &mut starts).is_err(),
            "{bases:?} {counts:?} {capacity}"
        );
        assert_eq!(indices, pristine, "no partial compaction");
    }
    let mut indices = pristine.clone();
    assert!(compact_indices(&[0], &[3, 3], 12, &mut indices, &mut [0, 0]).is_err());
}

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
            rows: IDENTITY_ROWS,
        },
        ClipRecord {
            vertex_base: 3,
            vertex_count: 3,
            index_base: 3,
            index_count: 3,
            skip: false,
            rows: IDENTITY_ROWS,
        },
    ];
    let mut scratch = ClipScratch::new();
    let mut output = vec![0u32; indices.len()];
    let mut diagnostics = vec![RecordDiagnostic::default(); records.len()];
    let mut starts = [0usize; 2];
    let kept = clip_and_compact(
        &legacy(1.0),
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
            rows: [
                [rng.unit(), rng.unit(), rng.unit(), rng.unit()],
                [rng.unit(), rng.unit(), rng.unit(), rng.unit()],
                [rng.unit(), rng.unit(), -1.0 - rng.unit().abs(), rng.unit()],
            ],
        });
    }
    scene
}

fn policies() -> [ClipPolicy; 4] {
    [
        legacy(1.0),
        legacy(0.0),
        engine(1.0, None),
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

#[test]
fn clipping_an_already_clipped_record_changes_nothing() -> io::Result<()> {
    let mut rng = XorShift32(0x1de5_0f0e);
    for _ in 0..400 {
        let Scene {
            positions,
            indices,
            records,
        } = scene(&mut rng);
        for policy in policies() {
            let first = run(&policy, &positions, &indices, &records)?;
            let shrunk: Vec<ClipRecord> = records
                .iter()
                .enumerate()
                .map(|(at, record)| ClipRecord {
                    index_count: first.diagnostics[at].kept_indices,
                    ..*record
                })
                .collect();
            let second = run(&policy, &positions, &first.output, &shrunk)?;
            for (at, record) in shrunk.iter().enumerate() {
                assert_eq!(
                    second.diagnostics[at].kept_indices,
                    record.index_count,
                    "{} record {at} rejected a survivor on the second pass",
                    policy.label()
                );
                assert_eq!(second.kept(record, at), first.kept(&records[at], at));
                assert_eq!(second.diagnostics[at].rejected_triangles, 0);
                assert_eq!(second.diagnostics[at].risky, first.diagnostics[at].risky);
            }
        }
    }
    Ok(())
}

#[test]
fn compaction_preserves_the_concatenated_survivor_order() -> io::Result<()> {
    let mut rng = XorShift32(0x00c0_ffee);
    for _ in 0..400 {
        let Scene {
            positions,
            indices,
            records,
        } = scene(&mut rng);
        for policy in policies() {
            let loose = run(&policy, &positions, &indices, &records)?;
            let expected: Vec<u32> = records
                .iter()
                .enumerate()
                .flat_map(|(at, record)| loose.kept(record, at).to_vec())
                .collect();

            let mut scratch = ClipScratch::new();
            let mut output = vec![0u32; indices.len()];
            let mut diagnostics = vec![RecordDiagnostic::default(); records.len()];
            let mut starts = vec![0usize; records.len()];
            let kept = clip_and_compact(
                &policy,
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
            assert_eq!(kept, expected.len());
            assert_eq!(&output[..kept], expected.as_slice(), "{}", policy.label());
            let mut at_index = 0usize;
            for (at, start) in starts.iter().enumerate() {
                assert_eq!(*start, at_index, "record {at} run start");
                let count = diagnostics[at].kept_indices;
                assert_eq!(
                    &output[*start..*start + count],
                    loose.kept(&records[at], at),
                    "record {at} moved but did not reorder"
                );
                at_index += count;
            }
        }
    }
    Ok(())
}
