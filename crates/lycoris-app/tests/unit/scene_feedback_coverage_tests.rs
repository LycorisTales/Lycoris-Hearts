//! Coverage independence is geometric; neither an actor nor an alpha value
//! can admit a primitive to a shared framebuffer snapshot.
use super::*;

const IDENTITY: [[f32; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];
const FRAME: PassViewport = PassViewport {
    target: [128, 128],
    viewport: [8, 8, 112, 112],
};

fn coverage(points: [[f32; 3]; 3]) -> TriangleCoverage {
    triangle_coverage(&[0, 1, 2], &points, &IDENTITY, FRAME).expect("finite triangle")
}

fn rectangle() -> (TriangleCoverage, TriangleCoverage) {
    (
        coverage([[-0.5, -0.5, 0.5], [0.5, -0.5, 0.5], [-0.5, 0.5, 0.5]]),
        coverage([[0.5, -0.5, 0.5], [0.5, 0.5, 0.5], [-0.5, 0.5, 0.5]]),
    )
}

#[test]
fn feedback_layers_preserve_all_dependencies_across_windows_and_unknowns() -> io::Result<()> {
    let footprints: Vec<Option<u8>> = (0..193)
        .map(|i| {
            if i == 70 {
                None
            } else {
                Some(((i * 37 + i / 7) % 16) as u8)
            }
        })
        .collect();
    let (layers, stats) = layer_disjoint_footprints(
        0,
        3 * footprints.len() as u32,
        |i| footprints[(i / 3) as usize],
        |bits| bits == 0,
        |a, b| a & b != 0,
    )?;
    let mut assigned = vec![None; footprints.len()];
    for (layer, ranges) in layers.iter().enumerate() {
        for index in ranges.iter().flat_map(|range| range.clone().step_by(3)) {
            assert!(assigned[(index / 3) as usize].replace(layer).is_none());
        }
    }
    for (i, &left) in footprints.iter().enumerate() {
        assert_eq!(assigned[i].is_none(), left == Some(0));
        for j in i + 1..footprints.len() {
            let right = footprints[j];
            if left == Some(0) || right == Some(0) {
                continue;
            }
            if left.zip(right).is_none_or(|(a, b)| a & b != 0) {
                assert!(
                    assigned[i].unwrap() < assigned[j].unwrap(),
                    "dependency {i} -> {j}"
                );
            }
        }
    }
    assert_eq!(stats.uncertain_triangles, 1);
    assert!(layer_disjoint_footprints(0, 2, |_| Some(1), |_| false, |_, _| false).is_err());
    assert!(
        layer_disjoint_footprints(u32::MAX - 1, 3, |_| Some(1), |_| false, |_, _| false).is_err()
    );
    Ok(())
}

#[test]
fn shared_edge_proof_refuses_near_matches_degeneracy_and_clipping() {
    let (left, _) = rectangle();
    let almost = coverage([
        [0.5 + f32::EPSILON, -0.5, 0.5],
        [0.5, 0.5, 0.5],
        [-0.5, 0.5, 0.5],
    ]);
    assert!(
        left.overlaps(almost),
        "both endpoints must be bit-identical"
    );
    let collapsed = coverage([[0.5, -0.5, 0.5], [0.0, 0.0, 0.5], [-0.5, 0.5, 0.5]]);
    assert!(
        left.overlaps(collapsed),
        "raster guard includes degenerate tip"
    );
    // Past the viewport's side, inside the guard band, a corner keeps its
    // position and the shared edge still separates the two.
    let beside = coverage([[0.5, -0.5, 0.5], [1.1, 0.5, 0.5], [-0.5, 0.5, 0.5]]);
    assert!(beside.corners.is_some());
    assert!(
        !left.overlaps(beside),
        "a corner past the viewport's side keeps the shared-edge proof"
    );
    for clipped in [
        [[0.5, -0.5, 0.5], [200.0, 0.5, 0.5], [-0.5, 0.5, 0.5]],
        [[0.5, -0.5, 0.5], [0.5, 0.5, 0.0], [-0.5, 0.5, 0.5]],
        [[0.5, -0.5, 0.5], [0.5, 0.5, 1.0], [-0.5, 0.5, 0.5]],
    ] {
        let clipped = coverage(clipped);
        assert!(clipped.corners.is_none());
        assert!(
            left.overlaps(clipped),
            "clip plane retains the bounds-only fallback"
        );
    }
}

#[test]
fn homogeneous_clip_planes_prove_empty_coverage_without_dividing_by_w() {
    let points = [[-0.5, -0.5, 0.5], [0.5, -0.5, 0.5], [-0.5, 0.5, 0.5]];
    for (axis, translation) in [
        (0, -3.0),
        (0, 3.0),
        (1, -3.0),
        (1, 3.0),
        (2, -3.0),
        (2, 3.0),
        (3, -1.0),
    ] {
        let mut clip = IDENTITY;
        clip[axis][3] = translation;
        assert!(
            triangle_coverage(&[0, 1, 2], &points, &clip, FRAME)
                .unwrap()
                .is_empty()
        );
    }
    let mut mixed = IDENTITY;
    mixed[3] = [1.0, 0.0, 0.0, 0.0];
    assert!(
        triangle_coverage(&[0, 1, 2], &points, &mixed, FRAME).is_none(),
        "a crossing needs the conservative fallback"
    );
    assert!(!coverage(points).is_empty());
    let invalid = [[f32::NAN, 0.0, 0.5]; 3];
    assert!(triangle_coverage(&[0, 1, 2], &invalid, &IDENTITY, FRAME).is_none());
}

fn boxed_coverage(minimum: [f64; 2], maximum: [f64; 2]) -> TriangleCoverage {
    TriangleCoverage {
        bounds: PixelBounds { minimum, maximum },
        corners: None,
        projection_rows: IDENTITY.map(|row| row.map(f32::to_bits)),
        projection_viewport: FRAME.viewport,
        source_rows: [[0; 4]; 4],
    }
}

#[test]
fn feedback_tiles_grow_with_the_target_so_screen_wide_triangles_share_a_layer() -> io::Result<()> {
    assert_eq!(feedback_tile_pixels([1280, 720]), 64.0);
    assert_eq!(feedback_tile_pixels([1920, 1080]), 128.0);
    assert_eq!(feedback_tile_pixels([3840, 2160]), 256.0);
    // The upper and lower halves of a 2160-line picture do not overlap: one
    // layer, where 64-pixel tiles would give each its own layer.
    let halves = [
        boxed_coverage([0.0, 0.0], [3840.0, 1080.0]),
        boxed_coverage([0.0, 1080.0], [3840.0, 2160.0]),
    ];
    let tile = feedback_tile_pixels([3840, 2160]);
    let (layers, _) =
        layer_spatial_feedback_footprints(0, 6, tile, |i| Some(halves[(i / 3) as usize]))?;
    assert_eq!(layers.len(), 1);
    let (layers, _) = layer_spatial_feedback_footprints(0, 6, FEEDBACK_TILE_PIXELS, |i| {
        Some(halves[(i / 3) as usize])
    })?;
    assert_eq!(layers.len(), 2);
    Ok(())
}

fn assert_spatial_dependencies(footprints: &[Option<TriangleCoverage>]) -> io::Result<()> {
    let (layers, _) = layer_spatial_feedback_footprints(
        12,
        3 * footprints.len() as u32,
        FEEDBACK_TILE_PIXELS,
        |i| footprints[((i - 12) / 3) as usize],
    )?;
    let mut assigned = vec![None; footprints.len()];
    for (layer, ranges) in layers.iter().enumerate() {
        for index in ranges.iter().flat_map(|range| range.clone().step_by(3)) {
            let index = ((index - 12) / 3) as usize;
            assert!(
                assigned[index].replace(layer).is_none(),
                "duplicate {index}"
            );
        }
    }
    for (i, &left) in footprints.iter().enumerate() {
        assert_eq!(
            assigned[i].is_none(),
            left.is_some_and(TriangleCoverage::is_empty)
        );
        for (j, &right) in footprints.iter().enumerate().skip(i + 1) {
            if left.is_some_and(TriangleCoverage::is_empty)
                || right.is_some_and(TriangleCoverage::is_empty)
            {
                continue;
            }
            if left.zip(right).is_none_or(|(a, b)| a.overlaps(b)) {
                assert!(
                    assigned[i].unwrap() < assigned[j].unwrap(),
                    "dependency {i} -> {j}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn spatial_feedback_matches_all_pair_dependencies_on_adversarial_rectangles() -> io::Result<()> {
    let mut state = 0x419a_0195u32;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state
    };
    let footprints: Vec<_> = (0..1025)
        .map(|i| {
            let x = f64::from(next() % 1280);
            let y = f64::from(next() % 720);
            let width = f64::from(next() % 258);
            let height = f64::from(next() % 130);
            if i % 193 == 0 {
                None
            } else {
                Some(boxed_coverage([x, y], [x + width, y + height]))
            }
        })
        .collect();
    assert_spatial_dependencies(&footprints)
}

#[test]
fn shared_world_endpoints_under_different_cameras_cannot_prove_a_shared_raster_edge() {
    let a = [-0.5, 0.0, 0.5];
    let b = [0.5, 0.0, 0.5];
    let left = triangle_coverage(&[0, 1, 2], &[a, b, [-0.5, -0.5, 0.5]], &IDENTITY, FRAME).unwrap();
    let mut shifted = IDENTITY;
    shifted[1][3] = -0.25;
    let right = triangle_coverage(&[0, 1, 2], &[a, b, [-0.5, 0.5, 0.5]], &shifted, FRAME).unwrap();
    assert!(left.bounds.overlaps(right.bounds));
    assert!(!left.has_disjoint_shared_edge(right));
    assert!(!left.has_separating_edge(right));
    assert!(left.overlaps(right));
    let mut changed_viewport = FRAME;
    changed_viewport.viewport[1] += 14;
    let right_viewport = triangle_coverage(
        &[0, 1, 2],
        &[a, b, [-0.5, 0.5, 0.5]],
        &IDENTITY,
        changed_viewport,
    )
    .unwrap();
    assert!(!left.has_disjoint_shared_edge(right_viewport));
    assert!(left.overlaps(right_viewport));
}

/// An independent copy of the coverage computation that evaluates every
/// interval again for each corner: the oracle the shared intervals must match
/// bit for bit.
fn reference_triangle_pixel_bounds(
    triangle: &[u32],
    positions: &[[f32; 3]],
    clip_rows: &[[f32; 4]; 4],
    frame: PassViewport,
) -> Option<PixelBounds> {
    if triangle.len() != 3 {
        return None;
    }
    let mut clips = [[(0.0, 0.0); 4]; 3];
    for (clip, &index) in clips.iter_mut().zip(triangle) {
        let point = positions.get(index as usize)?;
        for (value, row) in clip.iter_mut().zip(clip_rows) {
            *value = clip_interval(row, point)?;
        }
    }
    reference_clip_triangle_pixel_bounds(&clips, frame)
}

fn reference_clip_triangle_pixel_bounds(
    clips: &[[(f64, f64); 4]; 3],
    frame: PassViewport,
) -> Option<PixelBounds> {
    if frame.viewport[2] == 0 || frame.viewport[3] == 0 {
        return None;
    }
    let mut outside = [true; 6];
    for &[x, y, z, w] in clips {
        for (outside, rejected) in outside.iter_mut().zip([
            x.1 < -w.1,
            x.0 > w.1,
            y.1 < -w.1,
            y.0 > w.1,
            z.1 < 0.0,
            z.0 > w.1,
        ]) {
            *outside &= rejected;
        }
    }
    if outside.into_iter().any(|outside| outside) {
        return Some(PixelBounds {
            minimum: [0.0; 2],
            maximum: [0.0; 2],
        });
    }
    let mut ndc_minimum = [f64::INFINITY; 2];
    let mut ndc_maximum = [f64::NEG_INFINITY; 2];
    for clip in clips {
        for axis in 0..2 {
            let coordinate = quotient_interval(clip[axis], clip[3])?;
            ndc_minimum[axis] = ndc_minimum[axis].min(coordinate.0);
            ndc_maximum[axis] = ndc_maximum[axis].max(coordinate.1);
        }
    }
    let viewport = frame.viewport.map(f64::from);
    let x = [
        (ndc_minimum[0] * 0.5 + 0.5) * viewport[2] + viewport[0],
        (ndc_maximum[0] * 0.5 + 0.5) * viewport[2] + viewport[0],
    ];
    let y = [
        (-ndc_maximum[1] * 0.5 + 0.5) * viewport[3] + viewport[1],
        (-ndc_minimum[1] * 0.5 + 0.5) * viewport[3] + viewport[1],
    ];
    let mut minimum = [0.0; 2];
    let mut maximum = [0.0; 2];
    for (axis, bounds) in [x, y].into_iter().enumerate() {
        let target = f64::from(frame.target[axis]);
        minimum[axis] = (((bounds[0].floor() - 1.0) / 2.0).floor() * 2.0).clamp(0.0, target);
        maximum[axis] = (((bounds[1].ceil() + 1.0) / 2.0).ceil() * 2.0).clamp(0.0, target);
    }
    minimum
        .iter()
        .chain(&maximum)
        .all(|value| value.is_finite())
        .then_some(PixelBounds { minimum, maximum })
}

fn reference_triangle_coverage(
    triangle: &[u32],
    positions: &[[f32; 3]],
    clip_rows: &[[f32; 4]; 4],
    frame: PassViewport,
) -> Option<TriangleCoverage> {
    let bounds = reference_triangle_pixel_bounds(triangle, positions, clip_rows, frame)?;
    let corners = (|| {
        let empty = RasterCorner {
            world_bits: [0; 3],
            screen: [(0.0, 0.0); 2],
        };
        let mut corners = [empty; 3];
        for (corner, &index) in corners.iter_mut().zip(triangle) {
            let point = positions.get(index as usize)?;
            let w = clip_interval(&clip_rows[3], point)?;
            let z = quotient_interval(clip_interval(&clip_rows[2], point)?, w)?;
            if z.0 <= 0.0 || z.1 >= 1.0 {
                return None;
            }
            corner.world_bits = point.map(f32::to_bits);
            for axis in 0..2 {
                let ndc = quotient_interval(clip_interval(&clip_rows[axis], point)?, w)?;
                let (low, high) = if axis == 0 { ndc } else { (-ndc.1, -ndc.0) };
                let origin = f64::from(frame.viewport[axis]);
                let extent = f64::from(frame.viewport[axis + 2]);
                let screen = (
                    (low * 0.5 + 0.5) * extent + origin - 1.0,
                    (high * 0.5 + 0.5) * extent + origin + 1.0,
                );
                if screen.0 < origin - GUARD_BAND_PIXELS
                    || screen.1 > origin + extent + GUARD_BAND_PIXELS
                {
                    return None;
                }
                corner.screen[axis] = screen;
            }
        }
        Some(corners)
    })();
    Some(TriangleCoverage {
        bounds,
        corners,
        projection_rows: clip_rows.map(|row| row.map(f32::to_bits)),
        projection_viewport: frame.viewport,
        source_rows: [[0; 4]; 4],
    })
}

const PERSPECTIVE: [[f32; 4]; 4] = [
    [1.2, 0.0, 0.0, 0.0],
    [0.0, 1.6, 0.0, 0.0],
    [0.0, 0.0, 1.01, -0.101],
    [0.0, 0.0, 1.0, 0.0],
];
const SHIFTED: [[f32; 4]; 4] = [
    [0.5, 0.1, 0.0, 0.25],
    [-0.1, 0.75, 0.0, -0.3],
    [0.0, 0.0, 0.5, 0.5],
    [0.0, 0.0, 0.0, 1.0],
];
const FRAMES: [PassViewport; 3] = [
    FRAME,
    PassViewport {
        target: [1280, 720],
        viewport: [0, 0, 1280, 720],
    },
    PassViewport {
        target: [64, 64],
        viewport: [0, 0, 0, 64],
    },
];

/// Clustered pseudo-random triangles under three cameras, many inside,
/// across or wholly beyond a clip plane, then hand-picked edge cases under
/// every camera.
fn sample_triangles() -> Vec<([[f32; 4]; 4], [[f32; 3]; 3])> {
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let mut unit = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((state >> 40) as f32) / (1u32 << 24) as f32
    };
    let cameras: [([[f32; 4]; 4], [[f32; 2]; 3], f32); 3] = [
        (IDENTITY, [[-2.5, 2.5], [-2.5, 2.5], [-0.5, 1.5]], 0.3),
        (PERSPECTIVE, [[-9.0, 9.0], [-9.0, 9.0], [-2.0, 12.0]], 1.5),
        (SHIFTED, [[-3.0, 3.0], [-3.0, 3.0], [-2.0, 2.0]], 0.5),
    ];
    let mut samples = Vec::new();
    for (rows, ranges, spread) in cameras {
        for _ in 0..1400 {
            let centre = ranges.map(|[low, high]| low + unit() * (high - low));
            let points: [[f32; 3]; 3] = std::array::from_fn(|_| {
                std::array::from_fn(|axis| centre[axis] + (unit() * 2.0 - 1.0) * spread)
            });
            samples.push((rows, points));
        }
    }
    let infinity = f32::INFINITY;
    let edges: [[[f32; 3]; 3]; 12] = [
        // Wholly beyond x = w under the identity camera.
        [[2.0, 0.0, 0.5], [3.0, 0.5, 0.5], [2.5, -0.5, 0.5]],
        // A corner on or behind the perspective camera's eye plane.
        [[0.0, 0.0, 5.0], [1.0, 0.0, 5.0], [0.0, 1.0, -1.0]],
        [[0.0, 0.0, 5.0], [1.0, 0.0, 5.0], [0.0, 1.0, 0.0]],
        // Depth on both sides of 0 and 1.
        [[0.0, 0.0, -0.5], [0.5, 0.0, 0.5], [0.0, 0.5, 1.5]],
        // A corner past the guard band.
        [[0.0, 0.0, 0.5], [200.0, 0.0, 0.5], [0.0, 0.5, 0.5]],
        [[0.0, 0.0, 0.5], [-90.0, 0.0, 0.5], [0.0, 0.5, 0.5]],
        [[f32::NAN, 0.0, 0.5], [0.5, 0.0, 0.5], [0.0, 0.5, 0.5]],
        [[infinity, 0.0, 0.5], [0.5, 0.0, 0.5], [0.0, 0.5, 0.5]],
        [[0.0, -infinity, 0.5], [0.5, 0.0, 0.5], [0.0, 0.5, 0.5]],
        [[f32::MAX, 0.0, 0.5], [0.5, 0.0, 0.5], [0.0, 0.5, 0.5]],
        // Degenerate.
        [[0.25, 0.25, 0.5]; 3],
        [[0.0, 0.0, 0.5], [0.25, 0.25, 0.5], [0.5, 0.5, 0.5]],
    ];
    for rows in [IDENTITY, PERSPECTIVE, SHIFTED] {
        samples.extend(edges.iter().map(|&points| (rows, points)));
    }
    samples
}

fn interval_bits(interval: (f64, f64)) -> [u64; 2] {
    [interval.0.to_bits(), interval.1.to_bits()]
}

fn bounds_bits(bounds: PixelBounds) -> [u64; 4] {
    [
        bounds.minimum[0].to_bits(),
        bounds.minimum[1].to_bits(),
        bounds.maximum[0].to_bits(),
        bounds.maximum[1].to_bits(),
    ]
}

fn corner_bits(corners: [RasterCorner; 3]) -> [([u32; 3], [[u64; 2]; 2]); 3] {
    corners.map(|corner| (corner.world_bits, corner.screen.map(interval_bits)))
}

fn assert_same_coverage(
    shared: Option<TriangleCoverage>,
    reference: Option<TriangleCoverage>,
    what: &str,
) {
    assert_eq!(shared.is_some(), reference.is_some(), "{what}");
    let (Some(shared), Some(reference)) = (shared, reference) else {
        return;
    };
    assert_eq!(
        bounds_bits(shared.bounds),
        bounds_bits(reference.bounds),
        "{what}"
    );
    assert_eq!(
        shared.corners.map(corner_bits),
        reference.corners.map(corner_bits),
        "{what}"
    );
    assert_eq!(shared.projection_rows, reference.projection_rows, "{what}");
    assert_eq!(
        shared.projection_viewport, reference.projection_viewport,
        "{what}"
    );
    assert_eq!(shared.source_rows, reference.source_rows, "{what}");
}

fn wholly_outside(clips: &TriangleClips) -> bool {
    (0..6).any(|plane| {
        clips.iter().all(|&[x, y, z, w]| match plane {
            0 => x.1 < -w.1,
            1 => x.0 > w.1,
            2 => y.1 < -w.1,
            3 => y.0 > w.1,
            4 => z.1 < 0.0,
            _ => z.0 > w.1,
        })
    })
}

#[test]
fn shared_intervals_leave_every_coverage_field_unchanged() {
    // Corners kept, corners kept beyond a clip plane, corners refused, no
    // coverage at all.
    let mut seen = [0usize; 4];
    for (case, (rows, points)) in sample_triangles().into_iter().enumerate() {
        for (slot, frame) in FRAMES.into_iter().enumerate() {
            let what = format!("triangle {case}, frame {slot}");
            let shared = triangle_coverage(&[0, 1, 2], &points, &rows, frame);
            let reference = reference_triangle_coverage(&[0, 1, 2], &points, &rows, frame);
            assert_same_coverage(shared, reference, &what);
            assert_eq!(
                triangle_pixel_bounds(&[0, 1, 2], &points, &rows, frame).map(bounds_bits),
                reference.map(|coverage| bounds_bits(coverage.bounds)),
                "{what}"
            );
            let kind = match shared {
                Some(coverage) if coverage.corners.is_some() && coverage.is_empty() => 1,
                Some(coverage) if coverage.corners.is_some() => 0,
                Some(_) => 2,
                None => 3,
            };
            seen[kind] += 1;
        }
    }
    assert!(seen.iter().all(|&count| count > 0), "{seen:?}");
    // Indices out of range, too few, too many, and picks from a longer list.
    let points = [
        [-0.5, -0.5, 0.5],
        [0.5, -0.5, 0.5],
        [-0.5, 0.5, 0.5],
        [0.25, 0.75, 0.25],
    ];
    let triangles: [&[u32]; 6] = [
        &[0, 1, 7],
        &[0, 1],
        &[0, 1, 2, 0],
        &[],
        &[3, 0, 2],
        &[2, 3, 1],
    ];
    for triangle in triangles {
        for frame in FRAMES {
            assert_same_coverage(
                triangle_coverage(triangle, &points, &IDENTITY, frame),
                reference_triangle_coverage(triangle, &points, &IDENTITY, frame),
                &format!("indices {triangle:?}"),
            );
        }
    }
    assert!(triangle_coverage(&[0, 1], &points, &IDENTITY, FRAME).is_none());
    assert!(triangle_coverage(&[3, 0, 2], &points, &IDENTITY, FRAME).is_some());
}

#[test]
fn bounds_with_ndc_return_the_quotients_the_corners_need() {
    let mut divided = [0usize; 2];
    for (rows, points) in sample_triangles() {
        let Some(clips) = triangle_clips(&[0, 1, 2], &points, &rows) else {
            assert!(reference_triangle_pixel_bounds(&[0, 1, 2], &points, &rows, FRAME).is_none());
            continue;
        };
        for frame in FRAMES {
            let shared = clip_triangle_pixel_bounds_ndc(&clips, frame);
            let reference = reference_clip_triangle_pixel_bounds(&clips, frame).map(bounds_bits);
            assert_eq!(shared.map(|(bounds, _)| bounds_bits(bounds)), reference);
            assert_eq!(
                clip_triangle_pixel_bounds(&clips, frame).map(bounds_bits),
                reference
            );
            let Some((_, ndc)) = shared else {
                continue;
            };
            assert_eq!(ndc.is_none(), wholly_outside(&clips));
            let Some(ndc) = ndc else {
                divided[0] += 1;
                continue;
            };
            divided[1] += 1;
            for (corner, clip) in ndc.iter().zip(&clips) {
                for axis in 0..2 {
                    let quotient = quotient_interval(clip[axis], clip[3]).expect("divided");
                    assert_eq!(interval_bits(corner[axis]), interval_bits(quotient));
                }
            }
        }
    }
    assert!(divided.iter().all(|&count| count > 0), "{divided:?}");
}

#[test]
fn culled_bounds_match_the_culled_coverage() {
    let fronts = [wgpu::FrontFace::Ccw, wgpu::FrontFace::Cw];
    for (rows, points) in sample_triangles() {
        for frame in FRAMES {
            let reference = reference_triangle_coverage(&[0, 1, 2], &points, &rows, frame);
            for cull in [Cull::None, Cull::Back] {
                for front in fronts {
                    let culled = reference.map(|coverage| coverage.with_cull(cull, front).bounds);
                    assert_eq!(
                        culled_triangle_bounds(&[0, 1, 2], &points, &rows, frame, cull, front)
                            .map(bounds_bits),
                        culled.map(bounds_bits),
                        "{points:?} {cull:?} {front:?}"
                    );
                }
            }
        }
    }
    // Screen Y points down, so this winding faces away under a Ccw front
    // and towards the camera under a Cw one.
    let away = [[-0.5, -0.5, 0.5], [-0.5, 0.5, 0.5], [0.5, -0.5, 0.5]];
    let empty = |cull, front| {
        culled_triangle_bounds(&[0, 1, 2], &away, &IDENTITY, FRAME, cull, front)
            .expect("finite triangle")
            .is_empty()
    };
    assert!(empty(Cull::Back, wgpu::FrontFace::Ccw));
    assert!(!empty(Cull::None, wgpu::FrontFace::Ccw));
    assert!(!empty(Cull::Back, wgpu::FrontFace::Cw));
}

fn particle_stream(points: [[f32; 3]; 3], flags: [u32; 3]) -> Vec<u8> {
    let mut stream = vec![0u8; 3 * VERTEX_STRIDE_BYTES];
    for ((vertex, point), flag) in stream
        .chunks_exact_mut(VERTEX_STRIDE_BYTES)
        .zip(points)
        .zip(flags)
    {
        for (axis, value) in point.iter().enumerate() {
            vertex[axis * 4..axis * 4 + 4].copy_from_slice(&value.to_le_bytes());
        }
        vertex[24..28].copy_from_slice(&flag.to_le_bytes());
    }
    stream
}

#[test]
fn particle_corners_read_the_uploaded_stream() {
    let points = [[-0.5, -0.5, 0.5], [0.5, -0.5, 0.25], [-0.5, 0.5, 0.75]];
    let stream = particle_stream(points, [FLAG_TEXTURED, 0, FLAG_FOGGED]);
    let base = 5;
    let triangle = [5, 6, 7];
    assert_eq!(
        particle_triangle_positions(&triangle, &stream, base),
        Some(points)
    );
    assert_eq!(
        particle_triangle_positions(&[7, 5, 6], &stream, base),
        Some([points[2], points[0], points[1]])
    );
    for flag in [FLAG_PARTICLE_POINT, FLAG_PARTICLE_LINE] {
        let flagged = particle_stream(points, [0, flag, 0]);
        assert_eq!(particle_triangle_positions(&triangle, &flagged, base), None);
    }
    assert_eq!(particle_triangle_positions(&[4, 6, 7], &stream, base), None);
    let short = &stream[..stream.len() - 1];
    assert_eq!(particle_triangle_positions(&triangle, short, base), None);
    assert_eq!(particle_triangle_positions(&[5, 6], &stream, base), None);
    for frame in FRAMES {
        assert_same_coverage(
            particle_triangle_coverage(&triangle, &stream, base, &IDENTITY, frame),
            triangle_coverage(&[0, 1, 2], &points, &IDENTITY, frame),
            "particle",
        );
    }
}

#[test]
fn destination_capture_bands_cover_guarded_triangle_and_clipped_scissor() {
    let frame = PassViewport {
        target: [1024, 1024],
        viewport: [0, 0, 1024, 1024],
    };
    let points = [[-1., 1., 0.5], [1., 1., 0.5], [-1., -1., 0.5]];
    let triangle = triangle_coverage(&[0, 1, 2], &points, &IDENTITY, frame).unwrap();
    let mut boxes = Vec::new();
    triangle.capture_bands([8, 12, 1000, 998], &mut boxes);
    let rects = scene_feedback::covering_rects(boxes);
    let area: u32 = rects.iter().map(|r| r[2] * r[3]).sum();
    assert!(area < 800_000);
    for y in 12..998 {
        for x in [8, (1025 - y).min(999)] {
            assert!(
                rects
                    .iter()
                    .any(|&[a, b, w, h]| x >= a && x < a + w && y >= b && y < b + h)
            );
        }
    }
    let mut boxes = Vec::new();
    boxed_coverage([0., 0.], [1024., 1024.]).capture_bands([8, 12, 1000, 998], &mut boxes);
    assert_eq!(boxes, [[8, 12, 1000, 998]]);
}
