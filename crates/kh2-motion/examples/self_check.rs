//! self_check <iso> [motion names...]
//! Plays motions of P_EX100 frame by frame and checks the poses.

use kh2_formats::{Kh2Disc, anb, mdlx, mset};
use kh2_motion::math::{self, IDENTITY, Matrix};
use kh2_motion::{Evaluator, frame_end, frame_start};
use std::path::Path;

fn dist(a: [f32; 4], b: [f32; 4]) -> f32 {
    math::length(math::sub(a, b))
}

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let mut disc = Kh2Disc::open(Path::new(&args[1]))?;
    let skeleton = mdlx::skeleton(&disc.read("obj/P_EX100.mdlx")?)?;
    let entries = mset::entries(&disc.read("obj/P_EX100.mset")?)?;
    let names: Vec<&String> = args[2..].iter().collect();

    let mut bind: Vec<Matrix> = Vec::new();
    for b in &skeleton {
        let mut l = IDENTITY;
        math::rotate_xyz(&mut l, [b.rotation[0], b.rotation[1], b.rotation[2], 0.0]);
        math::scale_rows(&mut l, [b.scale[0], b.scale[1], b.scale[2], 1.0]);
        l[3] = [b.translation[0], b.translation[1], b.translation[2], 1.0];
        let w = if b.parent >= 0 {
            math::mul(&bind[b.parent as usize], &l)
        } else {
            l
        };
        bind.push(w);
    }

    let mut seen = std::collections::HashSet::new();
    let mut total_nan = 0;
    for e in &entries {
        let Some(data) = &e.motion else { continue };
        if !names.is_empty() && !names.contains(&&e.name) {
            continue;
        }
        if !seen.insert(data.as_ptr() as usize) || anb::motion_type(data)? != 0 {
            continue;
        }
        let m = anb::parse(data)?;
        let bones = m.bone_count as usize;
        let total = m.joint_count as usize;
        let mut ev = Evaluator::new(&skeleton, &m)?;
        let flags: Vec<u32> = {
            let mut f = vec![0u32; total];
            for j in &m.joints {
                f[j.id() as usize] = j.raw & !0xffff;
            }
            f
        };
        let mut moves_t = vec![false; total];
        for c in &m.fcurves_forward {
            if c.channel >= 6 {
                moves_t[c.joint as usize] = true;
            }
        }
        for c in &m.fcurves_inverse {
            if c.channel >= 6 {
                moves_t[bones + c.joint as usize] = true;
            }
        }
        for x in &m.expressions {
            if x.channel >= 6 {
                moves_t[x.joint as usize] = true;
            }
        }
        let mut constrained = vec![false; total];
        for c in &m.constraints {
            if matches!(c.kind, 0 | 1 | 5 | 6 | 12) {
                constrained[c.joint as usize] = true;
            }
        }
        let parent = |i: usize| -> i32 {
            if i < bones {
                skeleton[i].parent as i32
            } else {
                m.ik_helpers[i - bones].parent as i32
            }
        };

        let mut lens: Vec<(f32, f32)> = vec![(f32::MAX, f32::MIN); total];
        let mut nan = 0usize;
        let (mut pos_err, mut ik_err, mut ori_err, mut dir_err) = (0f32, 0f32, 0f32, 0f32);
        let (mut n_pos, mut n_ik, mut n_ori, mut n_dir, mut n_ik_far) = (0, 0, 0, 0, 0);
        let mut first_dev = (0f32, 0f32);
        let mut f = frame_start(&m);
        let mut first = true;
        while f <= frame_end(&m) {
            let p = ev.evaluate(f);
            let w = |i: usize| -> &Matrix {
                if i < bones {
                    &p.bones[i]
                } else {
                    &p.helpers[i - bones]
                }
            };
            for i in 0..total {
                if w(i).iter().flatten().any(|v| !v.is_finite()) {
                    nan += 1;
                }
                let pi = parent(i);
                if pi >= 0 {
                    let d = dist(w(i)[3], w(pi as usize)[3]);
                    lens[i].0 = lens[i].0.min(d);
                    lens[i].1 = lens[i].1.max(d);
                }
            }
            if first {
                let mut sum = 0.0;
                for i in 0..bones {
                    let d = dist(p.bones[i][3], bind[i][3]);
                    first_dev.1 = first_dev.1.max(d);
                    sum += d;
                }
                first_dev.0 = sum / bones as f32;
                first = false;
            }
            for (ci, c) in m.constraints.iter().enumerate() {
                if !ev.constraint_active(ci) {
                    continue;
                }
                let j = c.joint as usize;
                let s = c.source as usize;
                let last = m
                    .constraints
                    .iter()
                    .enumerate()
                    .filter(|(k, d)| {
                        ev.constraint_active(*k) && d.joint == c.joint && (2..=5).contains(&d.kind)
                    })
                    .map(|(k, _)| k)
                    .last();
                if last != Some(ci) || flags[j] & 0x23_0000 != 0 {
                    continue;
                }
                match c.kind {
                    2 => {
                        let mut e = 0f32;
                        for r in 0..3 {
                            let mut a = w(j)[r];
                            let mut b = w(s)[r];
                            math::normalize(&mut a);
                            math::normalize(&mut b);
                            e = e.max(dist(a, b));
                        }
                        ori_err = ori_err.max(e);
                        n_ori += 1;
                    }
                    3 => {
                        let mut a = w(j)[0];
                        let mut b = math::sub(w(s)[3], w(j)[3]);
                        math::normalize(&mut a);
                        math::normalize(&mut b);
                        dir_err =
                            dir_err.max(math::dot3(a, b).clamp(-1.0, 1.0).acos().to_degrees());
                        n_dir += 1;
                    }
                    _ => {}
                }
            }
            for jt in &m.joints {
                let idx = jt.id() as usize;
                let fl = jt.raw >> 16 & 3;
                if fl == 0 {
                    continue;
                }
                let tj = idx + if fl == 1 { 1 } else { 2 };
                if let Some((_, c)) = m.constraints.iter().enumerate().find(|(ci, c)| {
                    ev.constraint_active(*ci)
                        && c.joint as usize == tj
                        && matches!(c.kind, 0 | 1 | 5)
                }) {
                    let target = w(c.source as usize)[3];
                    let root = w(idx)[3];
                    let miss = if fl == 1 {
                        let mut a = math::sub(w(tj)[3], root);
                        let mut b = math::sub(target, root);
                        math::normalize(&mut a);
                        math::normalize(&mut b);
                        dist(a, b) * dist(target, root)
                    } else {
                        let reach = dist(root, w(idx + 1)[3]) + dist(w(idx + 1)[3], w(tj)[3]);
                        if dist(root, target) < reach * 0.99 {
                            dist(w(tj)[3], target)
                        } else {
                            n_ik_far += 1;
                            0.0
                        }
                    };
                    ik_err = ik_err.max(miss);
                    n_ik += 1;
                }
            }
            for i in 0..total {
                if flags[i] & 0x27_0000 != 0 {
                    continue;
                }
                let srcs: Vec<usize> = m
                    .constraints
                    .iter()
                    .enumerate()
                    .filter(|(ci, c)| ev.constraint_active(*ci) && c.joint as usize == i)
                    .filter(|(_, c)| c.kind == 0)
                    .map(|(_, c)| c.source as usize)
                    .collect();
                let limited = m
                    .constraints
                    .iter()
                    .any(|c| c.joint as usize == i && c.kind == 12);
                if srcs.is_empty() || limited {
                    continue;
                }
                let target = if srcs.len() >= 2 {
                    math::scale(math::add(w(srcs[0])[3], w(srcs[1])[3]), 0.5)
                } else {
                    w(srcs[0])[3]
                };
                pos_err = pos_err.max(dist(w(i)[3], target));
                n_pos += 1;
            }
            f += 1.0;
        }
        let end = frame_end(&m) - 1.0;
        let fresh = kh2_motion::evaluate(&skeleton, &m, end)?;
        let mut ev2 = Evaluator::new(&skeleton, &m)?;
        let mut g = frame_start(&m);
        while g < end {
            ev2.evaluate(g);
            g += 1.0;
        }
        let played = ev2.evaluate(end);
        let replay_dev = (0..bones)
            .map(|i| dist(fresh.bones[i][3], played.bones[i][3]))
            .fold(0f32, f32::max);
        println!(
            "{} slot {}: fresh vs played at frame {end}: max {replay_dev:.5}",
            e.name, e.slot
        );
        total_nan += nan;
        let unexplained: Vec<usize> = (0..total)
            .filter(|&i| parent(i) >= 0 && lens[i].1 - lens[i].0 > 1e-3)
            .filter(|&i| !moves_t[i] && !constrained[i] && flags[i] & 0x34_0000 == 0)
            .filter(|&i| {
                let mut k = i as i32;
                while k >= 0 {
                    let s = if (k as usize) < bones {
                        skeleton[k as usize].scale
                    } else {
                        let h = m.ik_helpers[k as usize - bones].scale;
                        [h[0], h[1], h[2]]
                    };
                    if s.iter().any(|v| (v - 1.0).abs() > 1e-6) {
                        return false;
                    }
                    k = parent(k as usize);
                }
                true
            })
            .collect();
        let varying = (0..total)
            .filter(|&i| parent(i) >= 0 && lens[i].1 - lens[i].0 > 1e-3)
            .count();
        println!(
            "{} slot {:3}: nan {nan} | len varies {varying} unexplained {:?} | pos {n_pos} max {pos_err:.4} | \
             ik {n_ik} ({n_ik_far} out of reach) max {ik_err:.4} | ori {n_ori} max {ori_err:.5} | dir {n_dir} max {dir_err:.3} deg | \
             frame0 vs bind mean {:.2} max {:.2}",
            e.name, e.slot, unexplained, first_dev.0, first_dev.1
        );
    }
    println!("total nan matrices: {total_nan}");
    Ok(())
}
