//! Checks against the Japanese Final Mix disc; skipped when it is absent.

use std::path::Path;
use std::sync::Arc;

use kh2_effects::model::{MODEL_NO_DEPTH_WRITE, MODEL_REPEAT, MODEL_TWO_SIDED};
use kh2_effects::pdt::{FRAME_ONE, mask_bits};
use kh2_effects::{
    Blend, DrawRequest, FrameSource, Instance, ModelDraw, Pax, TextureRef, Topology, Unported,
    program_name,
};

const ISO: &str = "../../game_iso/kh2fm.iso";

fn load(name: &str) -> Option<Pax> {
    if !Path::new(ISO).exists() {
        eprintln!("{ISO} missing; skipped");
        return None;
    }
    let mut disc = kh2_formats::Kh2Disc::open(Path::new(ISO)).expect("open ISO");
    let bar = disc.read(name).expect("read archive");
    Some(Pax::from_bar(&bar).expect("parse PAX"))
}

fn names(ids: &[u32]) -> Vec<&'static str> {
    ids.iter()
        .map(|&p| program_name(p).unwrap_or("?"))
        .collect()
}

#[test]
fn weapon_effects() {
    let Some(pax) = load("obj/W_EX010.a.fm") else {
        return;
    };
    assert_eq!(pax.elements.len(), 5);
    assert_eq!(pax.elements[4].effect, 4);
    assert_eq!(pax.elements[4].id, 10);
    assert_eq!(pax.elements[4].bone, 2);
    assert_eq!(pax.elements[4].flags, 0x10801);

    let dpx = &pax.dpx;
    // fx0 lives in DPD0; fx1-4 are DPD1's four PDTs.
    assert_eq!(dpx.effects.len(), 5);
    assert_eq!(dpx.dpds.len(), 2);
    for (i, e) in dpx.effects.iter().enumerate().skip(1) {
        assert_eq!((e.number, e.dpd, e.pdt), (i as u32, Some(1), i as u32 - 1));
    }
    let d1 = &dpx.dpds[1];
    assert_eq!(
        (
            d1.pdts.len(),
            d1.textures.len(),
            d1.shapes.len(),
            d1.models.len(),
            d1.vsfs.len()
        ),
        (4, 1, 7, 5, 2)
    );
    let t = &d1.textures[0];
    assert_eq!(
        (t.format, t.width, t.height, t.tex0.raw),
        (0x13, 128, 64, 0x4007_c005_9d30_b000)
    );
    assert_eq!(t.rgba8().len(), 128 * 64 * 4);

    let (dpd, pdt) = dpx.effect_pdt(4).expect("fx4");
    let trail = &dpd.pdts[pdt];
    assert_eq!(
        names(&trail.programs),
        [
            "pppColAccele",
            "pppColMove",
            "pppColor",
            "pppRyjDrawShipolyBone"
        ]
    );
    assert_eq!(mask_bits(&trail.header.use_texture), [0]);
    assert_eq!(mask_bits(&trail.header.use_model), [4]);
    assert_eq!(trail.header.work_size, 576);
    assert!(trail.loops());
    assert_eq!(trail.entries.len(), 1);
    let e = &trail.entries[0];
    assert_eq!(
        (e.start, e.total, e.loop_start, e.loop_end),
        (0, 5 * FRAME_ONE, 0, FRAME_ONE)
    );
    assert_eq!((e.value_bytes, e.prio, e.status), (240, 0, 0x20));
    let items: Vec<_> = e
        .items
        .iter()
        .map(|i| (i.program, i.stride, i.count))
        .collect();
    assert_eq!(items, [(31, 12, 2), (39, 12, 2), (43, 12, 3), (200, 20, 1)]);
    let colour = trail.records(&e.items[2]).expect("Color records");
    assert_eq!(
        colour.iter().map(|r| r.frame).collect::<Vec<_>>(),
        [0, FRAME_ONE, 5 * FRAME_ONE]
    );
    assert_eq!(trail.var(&e.items[2], 0).unwrap(), 16);
    assert_eq!(trail.var(&e.items[3], 1).unwrap(), 32);

    // Child entries of fx1 (start never reached) are spawned only by emitters.
    let (dpd, pdt) = dpx.effect_pdt(1).expect("fx1");
    let child = &dpd.pdts[pdt].entries[1];
    assert_eq!(child.status, 4);
    assert!(child.start >= 0x7000_0000, "{:#x}", child.start);
}

#[test]
fn trail_loops_every_tick() {
    let Some(pax) = load("obj/W_EX010.a.fm") else {
        return;
    };
    let (dpd, pdt) = pax.dpx.effect_pdt(4).expect("fx4");
    let pdt = Arc::new(dpd.pdts[pdt].clone());
    let colour_rec0 = pdt.entries[0].items[2].records;
    let mut fx = Instance::new(pdt);
    for tick in 0..30 {
        fx.calc_tick();
        let ids = fx.part_ids();
        assert_eq!(ids.len(), 1, "tick {tick}");
        let p = fx.part(ids[0]).unwrap();
        // The loop end (frame 1) restarts the part every tick, so the calc
        // pass always runs frame 0 with the first records.
        assert_eq!(p.frame, 0, "tick {tick}");
        assert_eq!(p.records[2], colour_rec0);
        assert_eq!(p.looped, tick > 0);
        assert!(!fx.draw_tick(true), "looping effects never finish");
        let p = fx.part(ids[0]).unwrap();
        assert_eq!(p.frame, FRAME_ONE, "tick {tick}");
        assert!(p.restart);
        // No locus: the trail neither rebuilds nor draws.
        assert!(fx.draws().is_empty());
    }
    assert_eq!(fx.frame, 30 * FRAME_ONE);
    // Colour = the frame-0 record each tick (velocity reset to zero).
    let p = fx.part(fx.part_ids()[0]).unwrap();
    let rec = &fx.pdt().records(&fx.pdt().entries[0].items[2]).unwrap()[0];
    assert_eq!(&p.state[16..24], &rec.data[..8]);
    let un: Vec<Unported> = fx.unported().copied().collect();
    assert!(!un.iter().any(|u| u.program == 200));
    assert!(fx.errors().is_empty(), "{:?}", fx.errors());

    // Once ended, the part dies at its total and the effect finishes.
    fx.end();
    let mut done = false;
    for _ in 0..10 {
        if fx.tick(false) {
            done = true;
            break;
        }
    }
    assert!(done && fx.part_ids().is_empty());
}

#[test]
fn player_effects() {
    let Some(pax) = load("obj/P_EX100.a.fm") else {
        return;
    };
    assert_eq!(pax.elements.len(), 57);
    let dpx = &pax.dpx;
    assert_eq!(dpx.effects.len(), 40);
    assert_eq!(dpx.dpds.len(), 4);
    let counts: Vec<_> = dpx
        .dpds
        .iter()
        .map(|d| {
            (
                d.pdts.len(),
                d.textures.len(),
                d.shapes.len(),
                d.models.len(),
                d.vsfs.len(),
            )
        })
        .collect();
    assert_eq!(
        counts,
        [
            (1, 0, 0, 2, 0),
            (17, 0, 7, 16, 0),
            (2, 0, 1, 1, 2),
            (20, 8, 23, 39, 20)
        ]
    );
    let d3 = &dpx.dpds[3];
    let tex2 = &d3.textures[2];
    assert_eq!((tex2.width, tex2.height, tex2.tex0.tbp), (64, 64, 0x30e0));

    // Every effect runs without panicking; unported programs are listed.
    let mut unported = std::collections::BTreeSet::new();
    for fx in 0..dpx.effects.len() {
        let Some((dpd, pdt)) = dpx.effect_pdt(fx) else {
            continue;
        };
        let mut inst = Instance::from_dpd(dpd, pdt).expect("PDT");
        for _ in 0..120 {
            if inst.tick(true) {
                break;
            }
        }
        assert!(inst.errors().is_empty(), "fx{fx}: {:?}", inst.errors());
        unported.extend(inst.unported().map(|u| (u.program, u.slot)));
    }
    let list: Vec<_> = unported
        .iter()
        .map(|(p, s)| format!("{}:{s:?}", program_name(*p).unwrap_or("?")))
        .collect();
    eprintln!("unported in P_EX100: {}", list.join(", "));
    assert!(
        !unported
            .iter()
            .any(|&(p, _)| p == 40 || p == 87 || p == 113)
    );
}

#[test]
fn every_model_parses() {
    for (name, want) in [("obj/W_EX010.a.fm", 7), ("obj/P_EX100.a.fm", 58)] {
        let Some(pax) = load(name) else {
            return;
        };
        let mut n = 0;
        for d in &pax.dpx.dpds {
            for (i, m) in d.models.iter().enumerate() {
                n += 1;
                // Slot ids follow the list order in these files.
                assert_eq!(m.id as usize, i, "{name}");
                assert!(!m.groups.is_empty(), "{name} model {i}");
                for g in &m.groups {
                    for p in &g.polys {
                        for &v in &p.vertices[..g.corners()] {
                            assert!((v as usize) < m.positions.len(), "{name} model {i}");
                        }
                        if g.lit() {
                            for &v in &p.normals[..g.corners()] {
                                assert!((v as usize) < m.normals.len(), "{name} model {i}");
                            }
                        }
                    }
                }
            }
        }
        assert_eq!(n, want, "{name}");
    }

    let Some(pax) = load("obj/W_EX010.a.fm") else {
        return;
    };
    let m = &pax.dpx.dpds[1].models[4];
    assert_eq!((m.id, m.packet_size, m.flags), (4, 0x4400, 7));
    assert_eq!(
        m.flags,
        MODEL_NO_DEPTH_WRITE | MODEL_TWO_SIDED | MODEL_REPEAT
    );
    assert_eq!(
        (m.segments, m.positions.len(), m.normals.len()),
        (64, 130, 0)
    );
    assert_eq!((m.alpha, m.alpha_fix), (0x48, 0));
    assert_eq!(m.groups.len(), 1);
    let g = &m.groups[0];
    assert_eq!((g.kind, g.polys.len()), (6, 64));
    assert_eq!(g.tex0.raw, 0x4007_c005_9d30_b000);
    assert_eq!(g.tex0.tbp, pax.dpx.dpds[1].textures[0].tex0.tbp);
    assert_eq!(g.polys[0].colours[0], [0x6e, 0x51, 0x4b, 0x80]);
    assert_eq!(g.polys[0].vertices, [0x81, 0x7f, 0, 2]);
    assert_eq!(g.polys[0].uvs[0], [0x1fe0, 0x1fc0]);
}

fn model_draw(fx: &Instance) -> Option<&ModelDraw> {
    fx.draws().iter().find_map(|d| match d {
        DrawRequest::Model(m) => Some(m),
        _ => None,
    })
}

fn close3(a: [f32; 3], b: [f32; 4], tol: f32) -> bool {
    (0..3).all(|i| (a[i] - b[i]).abs() <= tol)
}

/// Vertex alpha after the draw's colour scaling: truncated, at least 1.
fn shaded(a: u8, by: u8) -> u8 {
    (a as f32 * (by as f32 * (1.0 / 128.0))).clamp(1.0, 255.0) as u8
}

#[test]
fn trail_follows_a_swing() {
    let Some(pax) = load("obj/W_EX010.a.fm") else {
        return;
    };
    let (_, pdt) = pax.dpx.effect_pdt(4).expect("fx4");
    let dpd = &pax.dpx.dpds[1];
    let mut fx = Instance::from_dpd(dpd, pdt).expect("fx4 PDT");

    // The weapon sweeps 0.25 rad a tick while its base drifts along x.
    let locus = |t: usize| {
        let a = t as f32 * 0.25;
        let base = [40.0 * t as f32, 100.0, 10.0];
        let tip = [
            base[0] + 120.0 * a.cos(),
            base[1] + 120.0 * a.sin(),
            base[2] + 15.0,
        ];
        (base, tip)
    };
    let samples: Vec<_> = (0..20).map(locus).collect();
    let mut frozen: Option<Vec<[u8; 4]>> = None;
    for (tick, &(base, tip)) in samples.iter().enumerate() {
        fx.set_locus(base, tip);
        assert!(!fx.tick(true));
        assert!(fx.errors().is_empty(), "{:?}", fx.errors());
        let part = fx.part(fx.part_ids()[0]).unwrap();
        // Trail state at variable 1 (offset 32): current sample, count, filling.
        let cur = u32::from_le_bytes(part.state[32..36].try_into().unwrap());
        assert_eq!(cur as usize, (tick + 1) % 8, "tick {tick}");
        assert_eq!(part.state[36], 8);
        assert_eq!(part.state[37], (tick < 7) as u8, "tick {tick}");
        assert_eq!(fx.anchor, Some([base[0], base[1], base[2], 1.0]));
        let colour: [u8; 4] = part.state[24..28].try_into().unwrap();

        let d = model_draw(&fx).expect("one model draw");
        assert_eq!(fx.draws().len(), 1);
        assert_eq!(d.model, 4);
        assert_eq!(d.model_matrix[3], [base[0], base[1], base[2], 1.0]);
        assert_eq!(d.alpha.blend(), Blend::Additive);
        assert_eq!(d.alpha.alpha, 0x48);
        assert!(!d.depth_write && !d.cull && d.repeat);
        assert_eq!(d.groups.len(), 1);
        let g = &d.groups[0];
        assert_eq!(g.topology, Topology::Quads);
        assert_eq!(g.texture, Some(TextureRef::Own(0)));
        assert_eq!(g.tex0.unwrap().raw, 0x4007_c005_9d30_b000);
        assert_eq!(g.vertices.len(), 64 * 4);
        let q = |k: usize, c: usize| &g.vertices[4 * k + c];

        // The strip starts at this frame's base and tip (offsets truncated to
        // whole units) and its quads share edges.
        assert!(close3(
            q(0, 0).position,
            [base[0], base[1], base[2], 1.0],
            0.0
        ));
        assert!(close3(q(0, 1).position, [tip[0], tip[1], tip[2], 1.0], 1.0));
        for k in 0..63 {
            assert_eq!(q(k, 2).position, q(k + 1, 0).position);
            assert_eq!(q(k, 3).position, q(k + 1, 1).position);
        }
        // It ends at the oldest of the eight samples (the first one while
        // the buffer still holds its starting copies).
        let oldest = samples[tick.saturating_sub(7)];
        let ob = [oldest.0[0], oldest.0[1], oldest.0[2], 1.0];
        let ot = [oldest.1[0], oldest.1[1], oldest.1[2], 1.0];
        assert!(close3(q(63, 2).position, ob, 1.0), "tick {tick}");
        assert!(close3(q(63, 3).position, ot, 1.0), "tick {tick}");
        // Colour: white vertices times the effect colour.
        let rgb = colour.map(|c| ((255.0 * (c as f32 / 128.0)).min(255.0)) as u8);
        assert_eq!(q(5, 1).rgba[..3], rgb[..3]);

        let alphas: Vec<[u8; 4]> = (0..64)
            .map(|k| [0, 1, 2, 3].map(|c| q(k, c).rgba[3]))
            .collect();
        if tick == 0 {
            // Every sample is the same point: nothing moves, all transparent
            // (the draw keeps alpha at 1).
            assert!(alphas.iter().all(|a| *a == [1; 4]));
        } else {
            // Alpha falls from the newest edge to the oldest.
            for k in 0..64 {
                assert!(alphas[k][0] == alphas[k][1] && alphas[k][2] == alphas[k][3]);
                assert!(alphas[k][2] <= alphas[k][0]);
                if k > 0 {
                    assert!(alphas[k][0] <= alphas[k - 1][0]);
                }
            }
        }
        if tick == 7 {
            // Eight distinct samples: 64 moving segments, 0x80 down by 2 per
            // segment; columns step 4064 / 64 = 63 across the texture.
            for (k, a) in alphas.iter().enumerate() {
                let hi = shaded(128 - 2 * k as u8, colour[3]);
                let lo = shaded(126 - 2 * k as u8, colour[3]);
                assert_eq!(*a, [hi, hi, lo, lo], "segment {k}");
                let u0 = (16 + 63 * k) as f32 / 4096.0;
                let u1 = (16 + 63 * (k + 1) - 1) as f32 / 4096.0;
                assert_eq!(q(k, 0).uv, [u0, 4080.0 / 4096.0]);
                assert_eq!(q(k, 1).uv, [u0, 16.0 / 4096.0]);
                assert_eq!(q(k, 2).uv, [u1, 4080.0 / 4096.0]);
                assert_eq!(q(k, 3).uv, [u1, 16.0 / 4096.0]);
            }
            frozen = Some(alphas.clone());
        }
        if tick > 7 {
            // Once the buffer has wrapped, the fade and columns stay as they were.
            assert_eq!(Some(&alphas), frozen.as_ref(), "tick {tick}");
        }
    }

    // Without a locus nothing draws; once ended the part dies at its total.
    fx.clear_locus();
    fx.tick(true);
    assert!(fx.draws().is_empty());
    fx.end();
    let mut done = false;
    for _ in 0..10 {
        if fx.tick(true) {
            done = true;
            break;
        }
    }
    assert!(done && fx.part_ids().is_empty());
}

/// Explosion's four effects (A315's casters 44–48 → DPX 31–34) draw their
/// shapes, models, particle bursts (DPX 31, 32, 34) and ribbon (DPX 34)
/// with nothing left unported.
#[test]
fn explosion_effects_draw() {
    let Some(pax) = load("obj/P_EX100.a.fm") else {
        return;
    };
    let mut view = kh2_effects::math::IDENTITY;
    view[3] = [0.0, 0.0, 300.0, 1.0];
    let scene = kh2_effects::Scene {
        view,
        ..Default::default()
    };
    for (caster, fx) in [(44u16, 31usize), (45, 32), (46, 33), (48, 34)] {
        let row = pax.elements.iter().find(|e| e.id == caster).unwrap();
        assert_eq!(usize::from(row.effect), fx);
        let (dpd, pdt) = pax.dpx.effect_pdt(fx).unwrap();
        let mut inst = Instance::from_dpd(dpd, pdt).unwrap();
        inst.set_scene(&scene);
        // Shapes the particle bursts draw.
        let burst_shapes: Vec<usize> = dpd.pdts[pdt]
            .entries
            .iter()
            .flat_map(|e| e.items.iter())
            .filter(|i| i.program == 201)
            .flat_map(|i| dpd.pdts[pdt].records(i).unwrap())
            .map(|r| u32::from_le_bytes(r.data[0..4].try_into().unwrap()) as usize)
            .collect();
        let (mut quads, mut models, mut particles, mut ribbons) = (0, 0, 0, 0);
        for _ in 0..130 {
            inst.tick(true);
            for d in inst.draws() {
                match d {
                    DrawRequest::Shape(s) => {
                        quads += s.quads.len();
                        if burst_shapes.contains(&s.shape) {
                            particles += 1;
                        }
                        for q in &s.quads {
                            assert!(q.vertices.iter().all(|v| v.position[2] > 0.0));
                        }
                    }
                    DrawRequest::Model(m) => {
                        models += 1;
                        assert!(m.view_space);
                        if m.groups.len() == 42 {
                            ribbons += 1;
                        }
                    }
                    DrawRequest::Screen(_) | DrawRequest::Unported { .. } => {}
                }
            }
        }
        assert!(inst.errors().is_empty(), "fx{fx}: {:?}", inst.errors());
        assert!(quads > 0, "fx{fx} drew no sprites");
        let left: Vec<_> = inst
            .unported()
            .map(|u| program_name(u.program).unwrap_or("?"))
            .collect();
        assert!(left.is_empty(), "fx{fx}: {left:?}");
        assert_eq!(particles > 0, fx != 33, "fx{fx}: {particles} particles");
        assert_eq!(ribbons > 0, fx == 34, "fx{fx}: {ribbons} ribbon draws");
        eprintln!("fx{fx}: {quads} sprites, {particles} particles, {models} model draws");
    }
}

/// Every effect the attack casters start runs without errors; the
/// programs still left out are listed.
#[test]
fn attack_effects_run() {
    let Some(pax) = load("obj/P_EX100.a.fm") else {
        return;
    };
    let mut view = kh2_effects::math::IDENTITY;
    view[3] = [0.0, 0.0, 300.0, 1.0];
    let scene = kh2_effects::Scene {
        view,
        ..Default::default()
    };
    let mut left = std::collections::BTreeSet::new();
    for fx in (18..=26).chain(31..=39) {
        let (dpd, pdt) = pax.dpx.effect_pdt(fx).unwrap();
        let mut inst = Instance::from_dpd(dpd, pdt).unwrap();
        inst.set_scene(&scene);
        for _ in 0..130 {
            if inst.tick(true) {
                break;
            }
        }
        assert!(inst.errors().is_empty(), "fx{fx}: {:?}", inst.errors());
        for u in inst.unported() {
            left.insert((fx, program_name(u.program).unwrap_or("?"), u.slot));
        }
    }
    // The weapon's own effects too: the hit sparks (1–3) and the trail (4).
    let weapon = load("obj/W_EX010.a.fm").unwrap();
    for fx in 0..5 {
        let (dpd, pdt) = weapon.dpx.effect_pdt(fx).unwrap();
        let mut inst = Instance::from_dpd(dpd, pdt).unwrap();
        inst.set_scene(&scene);
        for _ in 0..130 {
            if inst.tick(true) {
                break;
            }
        }
        assert!(
            inst.errors().is_empty(),
            "weapon fx{fx}: {:?}",
            inst.errors()
        );
        for u in inst.unported() {
            left.insert((100 + fx, program_name(u.program).unwrap_or("?"), u.slot));
        }
    }
    eprintln!("left: {left:?}");
    assert!(left.is_empty(), "{left:?}");
}

/// Quick Run's effects (casters 110 and 111) ring Jack with octagons over
/// the frame being drawn: opaque at the middle, clear at the rim, whose
/// samples are pushed along the rim's own directions.
#[test]
fn quick_run_effects_draw_octagons() {
    let Some(pax) = load("obj/P_EX100.a.fm") else {
        return;
    };
    let mut view = kh2_effects::math::IDENTITY;
    view[3] = [0.0, 0.0, 300.0, 1.0];
    let scene = kh2_effects::Scene {
        view,
        ..Default::default()
    };
    for id in [110, 111] {
        let row = pax.elements.iter().find(|e| e.id == id).unwrap();
        let (dpd, pdt) = pax.dpx.effect_pdt(usize::from(row.effect)).unwrap();
        let mut inst = Instance::from_dpd(dpd, pdt).unwrap();
        inst.set_scene(&scene);
        let mut octagons = 0;
        for _ in 0..30 {
            if inst.tick(true) {
                break;
            }
            for d in inst.draws() {
                let DrawRequest::Screen(d) = d else {
                    continue;
                };
                octagons += 1;
                assert_eq!(d.source, FrameSource::Drawing);
                assert_eq!(d.model, None);
                assert!(d.depth_test);
                assert_eq!(d.alpha.alpha & 0xff, 0x44);
                assert_eq!(d.triangles.len(), 8);
                for t in &d.triangles {
                    assert_eq!(t[1].rgba[3], 0);
                    assert_eq!(t[0].position, d.triangles[0][0].position);
                    // Each rim corner's sample moves off its centre's by the
                    // same push plus a step along the rim direction.
                    let c = t[0];
                    let shift = [c.position[0] - c.sample[0], c.position[1] - c.sample[1]];
                    let rim = t[1];
                    let d0 = [
                        rim.position[0] - c.position[0],
                        rim.position[1] - c.position[1],
                    ];
                    let along = [
                        rim.sample[0] - rim.position[0] + shift[0],
                        rim.sample[1] - rim.position[1] + shift[1],
                    ];
                    assert!((d0[0] * along[1] - d0[1] * along[0]).abs() < 1e-2);
                }
            }
        }
        assert!(inst.errors().is_empty(), "{:?}", inst.errors());
        assert_eq!(inst.unported().count(), 0);
        assert!(octagons > 0, "caster {id} drew no octagon");
    }
}

#[test]
fn hit_sparks_pick_their_rows() {
    use kh2_effects::hit::{HitRandom, MODE_HIT, spark_mask, spark_row};
    let (Some(weapon), Some(body)) = (load("obj/W_EX010.a.fm"), load("obj/P_EX100.a.fm")) else {
        return;
    };
    let mut random = HitRandom::default();
    let mut pick = |pax: &Pax, category| {
        let mask = spark_mask(category, 0, MODE_HIT, &mut random).unwrap();
        spark_row(&pax.elements, mask).map(|row| (row.id, row.effect, row.flags))
    };
    // Blade hits use the weapon's table, area hits the body's.
    assert_eq!(pick(&weapon, 1), Some((1, 1, 0)));
    assert_eq!(pick(&weapon, 2), Some((2, 2, 0)));
    assert_eq!(pick(&weapon, 3), None);
    assert_eq!(pick(&body, 1), Some((14, 9, 0)));
    assert_eq!(pick(&body, 2), Some((42, 29, 0)));
    assert_eq!(pick(&body, 3), Some((43, 30, 0)));
    let mut view = kh2_effects::math::IDENTITY;
    view[3] = [0.0, 0.0, 300.0, 1.0];
    let scene = kh2_effects::Scene {
        view,
        ..Default::default()
    };
    for (pax, fx) in [
        (&weapon, 1),
        (&weapon, 2),
        (&body, 9),
        (&body, 29),
        (&body, 30),
    ] {
        let (dpd, pdt) = pax.dpx.effect_pdt(fx).unwrap();
        let mut inst = Instance::from_dpd(dpd, pdt).unwrap();
        inst.set_scene(&scene);
        let mut drew = false;
        let mut ended = false;
        for _ in 0..300 {
            drew |= !inst.draws().is_empty();
            if inst.tick(true) {
                ended = true;
                break;
            }
        }
        assert!(inst.errors().is_empty(), "fx{fx}: {:?}", inst.errors());
        assert_eq!(inst.unported().count(), 0, "fx{fx}");
        assert!(drew && ended, "fx{fx}");
    }
}

/// No effect of either table draws a model or sprite with ALPHA 0x88
/// (source only, destination dropped), though both DPDs hold such models.
#[test]
fn no_effect_draws_source_only() {
    let mut view = kh2_effects::math::IDENTITY;
    view[3] = [0.0, 0.0, 300.0, 1.0];
    let scene = kh2_effects::Scene {
        view,
        ..Default::default()
    };
    for name in ["obj/P_EX100.a.fm", "obj/W_EX010.a.fm"] {
        let Some(pax) = load(name) else {
            return;
        };
        let mut held = 0;
        for fx in 0..pax.dpx.effects.len() {
            let Some((dpd, pdt)) = pax.dpx.effect_pdt(fx) else {
                continue;
            };
            held += dpd.models.iter().filter(|m| m.alpha == 0x88).count();
            let mut inst = Instance::from_dpd(dpd, pdt).unwrap();
            inst.set_scene(&scene);
            for _ in 0..300 {
                if inst.tick(true) {
                    break;
                }
                for d in inst.draws() {
                    let source_only = match d {
                        DrawRequest::Model(m) => m.alpha.blend() == Blend::SourceOnly,
                        DrawRequest::Shape(s) => {
                            s.quads.iter().any(|q| q.alpha.blend() == Blend::SourceOnly)
                        }
                        DrawRequest::Screen(s) => s.alpha.blend() == Blend::SourceOnly,
                        DrawRequest::Unported { .. } => false,
                    };
                    assert!(!source_only, "{name} fx{fx} draws ALPHA 0x88");
                }
            }
        }
        assert!(held > 0, "{name}: no ALPHA 0x88 model");
    }
}

/// An effect started from its DPD's shared assets runs as one read
/// straight from the DPD.
#[test]
fn shared_assets_start_the_same_effect() {
    let Some(pax) = load("obj/P_EX100.a.fm") else {
        return;
    };
    let mut view = kh2_effects::math::IDENTITY;
    view[3] = [0.0, 0.0, 300.0, 1.0];
    let scene = kh2_effects::Scene {
        view,
        ..Default::default()
    };
    for fx in [29usize, 34] {
        let (dpd, pdt) = pax.dpx.effect_pdt(fx).unwrap();
        let assets = kh2_effects::DpdAssets::new(dpd);
        let mut a = Instance::from_dpd(dpd, pdt).unwrap();
        let mut b = Instance::from_assets(&assets, pdt).unwrap();
        a.set_scene(&scene);
        b.set_scene(&scene);
        for _ in 0..40 {
            assert_eq!(a.tick(true), b.tick(true));
            assert_eq!(a.draws(), b.draws(), "fx{fx}");
        }
    }
}

/// The spell files the battle table's world-0 magic rows name.
fn spell_files(disc: &mut kh2_formats::Kh2Disc) -> Vec<String> {
    let battle = disc.read("00battle.bin").expect("read battle table");
    let entries = kh2_formats::bar::entries(&battle).expect("battle BAR");
    let magc = entries
        .iter()
        .find(|e| e.name == "magc")
        .expect("magc")
        .data(&battle)
        .expect("magc data");
    let count = u32::from_le_bytes(magc[4..8].try_into().unwrap()) as usize;
    let mut out = Vec::new();
    for i in 0..count {
        let row = &magc[8 + i * 56..8 + (i + 1) * 56];
        if row[2] != 0 {
            continue;
        }
        let name = &row[4..0x24];
        let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
        out.push(String::from_utf8_lossy(&name[..end]).into_owned());
    }
    out
}

/// A barrier's clash (category 2, no spread) picks each Reflect file's
/// element 11: effect 8, no follow, sound 174.
#[test]
fn clash_sparks_pick_their_rows() {
    use kh2_effects::hit::{HitRandom, MODE_CLASH, spark_mask, spark_row};
    if !Path::new(ISO).exists() {
        eprintln!("{ISO} missing; skipped");
        return;
    }
    let mut disc = kh2_formats::Kh2Disc::open(Path::new(ISO)).expect("open ISO");
    for level in 1..=3 {
        let bar = disc
            .read(&format!("magic/REFLECT_{level}.mag"))
            .expect("read spell file");
        let pax = Pax::from_bar(&bar).expect("parse PAX");
        let mask = spark_mask(2, 0, MODE_CLASH, &mut HitRandom::default()).unwrap();
        assert_eq!(mask, 0x2_0000_0010);
        let row = spark_row(&pax.elements, mask).expect("clash row");
        assert_eq!((row.id, row.effect, row.flags, row.sound), (11, 8, 0, 174));
    }
}

/// Every effect the spell files' caster rows start runs for 300 ticks
/// without errors or unported programs. Magnet's sphere samples the frame
/// on display.
#[test]
fn spell_effects_run() {
    if !Path::new(ISO).exists() {
        eprintln!("{ISO} missing; skipped");
        return;
    }
    let mut disc = kh2_formats::Kh2Disc::open(Path::new(ISO)).expect("open ISO");
    let files = spell_files(&mut disc);
    assert_eq!(files.len(), 18, "{files:?}");
    let mut view = kh2_effects::math::IDENTITY;
    view[3] = [0.0, 0.0, 300.0, 1.0];
    let scene = kh2_effects::Scene {
        view,
        ..Default::default()
    };
    let mut left = std::collections::BTreeMap::<_, Vec<&str>>::new();
    let mut screens = Vec::new();
    for file in &files {
        let bar = disc.read(file).expect("read spell file");
        let pax = Pax::from_bar(&bar).expect("parse PAX");
        let effects: std::collections::BTreeSet<usize> =
            pax.elements.iter().map(|e| usize::from(e.effect)).collect();
        for fx in effects {
            let Some((dpd, pdt)) = pax.dpx.effect_pdt(fx) else {
                continue;
            };
            let mut inst = Instance::from_dpd(dpd, pdt).expect("PDT");
            inst.set_scene(&scene);
            for _ in 0..300 {
                if inst.tick(true) {
                    break;
                }
                for d in inst.draws() {
                    if let DrawRequest::Screen(d) = d {
                        screens.push((file.clone(), d.clone()));
                    }
                }
            }
            assert!(
                inst.errors().is_empty(),
                "{file} fx{fx}: {:?}",
                inst.errors()
            );
            for u in inst.unported() {
                let files = left.entry((u.program, u.slot)).or_default();
                if !files.contains(&file.as_str()) {
                    files.push(file);
                }
            }
        }
    }
    for ((id, slot), files) in &left {
        let name = program_name(*id).unwrap_or("?");
        eprintln!("unported {id} {name} {slot:?}: {files:?}");
    }
    assert!(left.is_empty());
    let magnet: std::collections::BTreeSet<&str> =
        screens.iter().map(|(f, _)| f.as_str()).collect();
    assert_eq!(
        magnet.into_iter().collect::<Vec<_>>(),
        [
            "magic/MAGNET_1.mag",
            "magic/MAGNET_2.mag",
            "magic/MAGNET_3.mag"
        ]
    );
    for (_, d) in &screens {
        assert_eq!(d.source, FrameSource::Displayed);
        assert_eq!(d.alpha.blend(), Blend::Normal);
        assert!(d.depth_test);
        assert_eq!(d.depth_bias, -90.0);
        assert!(!d.triangles.is_empty());
    }
}
