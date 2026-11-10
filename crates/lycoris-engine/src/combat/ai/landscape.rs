//! USA CbtlLandscape::CalcNearestPoint (0x3CE120 -> 0x3CE180).
use crate::combat::movement::LandscapeLine;
use crate::{fall_control::ee, vu0};
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AiLandscapePoint {
    pub point: [f32; 3],
    pub normal: [f32; 3],
    pub distance: f32,
    pub line_index: usize,
}

/// The line vertex y lane the battle line snapshot does not carry: in
/// CalcNearestPoint it only meets zero lanes (the normal's and the flattened
/// tangent's), so it changes nothing but zero signs. The w lanes come from the
/// snapshot (`LandscapeLine::w`).
const VERTEX_Y: f32 = 0.0;

/// The COP1 four-lane dot CalcNearestPoint forms everywhere (`mula.s`/
/// `madd.s`/`adda.s` or `mul.s`/`add.s`): ((z*z') + ((x*x') + (y*y'))) +
/// (w*w').
fn dot4(a: [f32; 4], b: [f32; 4]) -> f32 {
    ee::add(
        ee::add(
            ee::mul(a[2], b[2]),
            ee::add(ee::mul(a[0], b[0]), ee::mul(a[1], b[1])),
        ),
        ee::mul(a[3], b[3]),
    )
}

/// CalcNearestPoint 3CE180..3CE8C0, on the iterator's lines in order (the
/// attribute exclusions of 3CE230..3CE280). Per line, D = end - start (VU0
/// `vsub`), the inward normal D x (0, 1, 0) (VU0 outer product) scaled by
/// `div.s` 1 / `sqrt.s` of its COP1 square (VU0 `vmulx`), the plane
/// (n, -n.start). A signed distance below 0 (`c.lt.s`) or above the best
/// (`c.le.s`) skips the line. The flattened D (y = 0) is normalised over
/// four lanes into T; the end planes are (T, -T.start) and (-T, -(-T).end)
/// (`vminix`/`vsub` negation). Behind the start plane the candidate is the
/// start with the point's y, behind the end plane the end, each at the
/// four-lane `sqrt.s` distance; otherwise the point minus n * signed (VU0)
/// at the signed distance. A strictly smaller distance (`c.lt.s`) replaces
/// the best (from 0x7F7FFFFF); a result needs the best below 0x7EFFFFFF.
/// A zero-length edge is not skipped: its normal is 0 * +Fmax = 0, so it
/// measures 0 and yields the point itself.
pub fn nearest_landscape_point(
    lines: &[LandscapeLine],
    point: [f32; 3],
) -> io::Result<Option<AiLandscapePoint>> {
    let p = [point[0], point[1], point[2], 1.0];
    let mut best = f32::MAX;
    let mut nearest: Option<AiLandscapePoint> = None;
    for (line_index, line) in lines.iter().enumerate() {
        // 3CE230 skips the remainder of an excluded native group.
        if line
            .attribute
            .is_some_and(|bytes| u16::from_le_bytes(bytes) & 0x8007 != 0)
        {
            continue;
        }
        let start = [line.start[0], VERTEX_Y, line.start[1], line.w[0]];
        let end = [line.end[0], VERTEX_Y, line.end[1], line.w[1]];
        // 3CE294..3CE360: D, D x up, its unit.
        let d: [f32; 4] = std::array::from_fn(|lane| vu0::sub(end[lane], start[lane]));
        let across = [
            vu0::msub(vu0::mul(d[1], 0.0), 1.0, d[2]),
            vu0::msub(vu0::mul(d[2], 0.0), 0.0, d[0]),
            vu0::msub(vu0::mul(d[0], 1.0), 0.0, d[1]),
        ];
        let inverse = ee::div(
            1.0,
            ee::sqrt(ee::add(
                ee::mul(across[2], across[2]),
                ee::add(ee::mul(across[0], across[0]), ee::mul(across[1], across[1])),
            )),
        );
        let normal = across.map(|lane| vu0::mul(lane, inverse));
        // 3CE3A4..3CE43C: plane (n, -n.start) with n's w lane cleared.
        let n4 = [normal[0], normal[1], normal[2], 0.0];
        let plane = [normal[0], normal[1], normal[2], ee::neg(dot4(n4, start))];
        let signed = dot4(plane, p);
        if ee::lt(signed, 0.0) || !ee::le(signed, best) {
            continue;
        }
        // 3CE450..3CE4D8: T = flattened D over its four-lane length.
        let flat = [d[0], 0.0, d[2], d[3]];
        let inverse = ee::div(1.0, ee::sqrt(dot4(flat, flat)));
        let tangent = flat.map(|lane| vu0::mul(lane, inverse));
        // 3CE4F4..3CE650: -T, the start and end planes and the point's sides.
        let reverse = tangent.map(|lane| vu0::sub(0.0, lane));
        let start_plane = [
            tangent[0],
            tangent[1],
            tangent[2],
            ee::neg(dot4(tangent, start)),
        ];
        let end_plane = [
            reverse[0],
            reverse[1],
            reverse[2],
            ee::neg(dot4(reverse, end)),
        ];
        let start_side = dot4(start_plane, p);
        let end_side = dot4(end_plane, p);
        let endpoint = |vertex: [f32; 4]| {
            let candidate = [vertex[0], p[1], vertex[2], vertex[3]];
            let delta: [f32; 4] = std::array::from_fn(|lane| vu0::sub(candidate[lane], p[lane]));
            (candidate, ee::sqrt(dot4(delta, delta)))
        };
        let (candidate, distance) = if ee::lt(start_side, 0.0) {
            // 3CE654..3CE6E4.
            endpoint(start)
        } else if ee::lt(end_side, 0.0) {
            // 3CE6F0..3CE790.
            endpoint(end)
        } else {
            // 3CE7A0..3CE808: point - (n, 0) * signed.
            let candidate: [f32; 4] =
                std::array::from_fn(|lane| vu0::sub(p[lane], vu0::mul(n4[lane], signed)));
            (candidate, signed)
        };
        // 3CE810..3CE880.
        if ee::lt(distance, best) {
            best = distance;
            nearest = Some(AiLandscapePoint {
                point: [candidate[0], candidate[1], candidate[2]],
                normal,
                distance,
                line_index,
            });
        }
    }
    // 3CE8AC..3CE8C0.
    if !ee::lt(best, f32::from_bits(0x7eff_ffff)) {
        return Ok(None);
    }
    Ok(nearest)
}

#[cfg(test)]
#[path = "../../../tests/unit/combat/ai_landscape.rs"]
mod tests;
