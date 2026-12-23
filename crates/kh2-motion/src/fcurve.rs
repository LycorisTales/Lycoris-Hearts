//! `getTimeIndex` and `calcFcurveValue`.

use kh2_formats::anb::{FCurve, InterpolatedMotion};

/// Bracketing indices of `x` in the sorted key time table; equal indices on an exact hit.
pub fn time_index(times: &[f32], x: f32) -> (i32, i32) {
    let n = times.len() as i32;
    if n == 0 {
        return (-1, 0);
    }
    if times[n as usize - 1] <= x {
        return (n - 1, n);
    }
    if x <= times[0] {
        return (-1, 0);
    }
    let (mut lo, mut hi) = (0, n - 1);
    while hi - lo > 1 {
        let m = (lo + hi) / 2;
        let v = times[m as usize];
        if x < v {
            hi = m;
        } else if v < x {
            lo = m;
        } else {
            return (m, m);
        }
    }
    (lo, hi)
}

fn hermite(t: f32, t0: f32, p0: f32, m0: f32, t1: f32, p1: f32, m1: f32) -> f32 {
    let inv = 1.0 / (t1 - t0);
    let t = t - t0;
    let t2 = t * t;
    let t3 = t2 * t;
    let inv2 = inv * inv;
    let c = t2 * inv;
    let b = t3 * inv2;
    let a = t2 * 3.0 * inv2;
    let d = (b + b) * inv;
    p0 * (d - a + 1.0) + p1 * (a - d) + m0 * (b - (c + c) + t) + m1 * (b - c)
}

/// One curve at time `t`; `lo`/`hi` come from `time_index(t)`.
pub fn value(m: &InterpolatedMotion, k: &FCurve, mut lo: i32, mut hi: i32, mut t: f32) -> f32 {
    if k.key_count == 0 {
        return 0.0;
    }
    let keys = &m.keys;
    let times = &m.key_times;
    let val = |i: u16| m.key_values.get(i as usize).copied().unwrap_or(0.0);
    let tan = |i: u16| m.key_tangents.get(i as usize).copied().unwrap_or(0.0);
    let start = k.key_start as usize;
    let end = start + k.key_count as usize - 1;
    let (Some(&kf), Some(&kl)) = (keys.get(start), keys.get(end)) else {
        return 0.0;
    };
    let mut first = start;
    let mut last = end;
    let mut time = t;
    let i0 = kf.time as i32;
    if !(i0 < hi) {
        match k.pre {
            0 => return val(kf.value),
            1 => return val(kf.value) - (times[i0 as usize] - t) * tan(kf.tangent_in),
            2 => {
                let a = times[i0 as usize];
                let d = times[kl.time as usize] - a;
                if t < a && d > 0.0 {
                    while t < a {
                        t += d;
                    }
                    time = t;
                }
            }
            _ => return 0.0,
        }
        (lo, hi) = time_index(times, time);
    } else {
        let i1 = kl.time as i32;
        if !(lo < i1) {
            match k.post {
                0 => return val(kl.value),
                1 => return val(kl.value) + (t - times[i1 as usize]) * tan(kl.tangent_out),
                2 => {
                    let a = times[i0 as usize];
                    let b = times[i1 as usize];
                    let d = b - a;
                    if b < t && d > 0.0 {
                        while b < t {
                            t -= d;
                        }
                        time = t;
                    }
                }
                _ => return 0.0,
            }
            (lo, hi) = time_index(times, time);
        }
    }
    let (mut a, mut b) = (start, end);
    while b - a >= 2 {
        let mid = (a + b) / 2;
        let km = keys[mid];
        let ti = km.time as i32;
        if times[ti as usize] == time {
            return val(km.value);
        }
        if ti < lo {
            a = mid;
            first = mid;
        } else if hi < ti {
            b = mid;
            last = mid;
        } else if ti == lo {
            first = mid;
            last = mid + 1;
            break;
        } else if ti == hi {
            last = mid;
            first = mid - 1;
            break;
        } else {
            break;
        }
    }
    let kf = keys[first];
    let kl = keys[last];
    if kf.kind == 0 {
        return val(kf.value);
    }
    let t0 = times[kf.time as usize];
    let p0 = val(kf.value);
    let m0 = tan(kf.tangent_out);
    let t1 = times[kl.time as usize];
    let p1 = val(kl.value);
    let m1 = tan(kl.tangent_in);
    match kf.kind {
        1 => p0 + (p1 - p0) * (time - t0) / (t1 - t0),
        2 => hermite(time, t0, p0, m0, t1, p1, m1),
        _ => 0.0,
    }
}
