//! The six spell scripts from the Japanese Final Mix disc against a
//! recording host; skipped when the disc is absent.

mod common;

use common::{CASTER, ENEMY, Event, Mock};
use kh2_magic::Machine;
use std::path::Path;

const ISO: &str = "../../game_iso/kh2fm.iso";
const FILES: [&str; 6] = ["FIRE", "BLIZZARD", "THUNDER", "CURE", "MAGNET", "REFLECT"];

fn member<'a>(bar: &'a [u8], pick: impl Fn(&kh2_formats::bar::BarEntry) -> bool) -> &'a [u8] {
    kh2_formats::bar::entries(bar)
        .unwrap()
        .into_iter()
        .find(|e| pick(e))
        .unwrap()
        .data(bar)
        .unwrap()
}

fn load() -> Option<Machine> {
    load_with(|script| script)
}

/// The machine over the disc's scripts, each passed through `adjust`.
fn load_with(adjust: impl Fn(Vec<u8>) -> Vec<u8>) -> Option<Machine> {
    if !Path::new(ISO).exists() {
        eprintln!("{ISO} missing; skipped");
        return None;
    }
    let mut disc = kh2_formats::Kh2Disc::open(Path::new(ISO)).unwrap();
    let mut scripts: Vec<Vec<u8>> = Vec::new();
    for name in FILES {
        let file = disc.read(&format!("magic/{name}_1.mag")).unwrap();
        scripts.push(adjust(member(&file, |e| e.kind == 3).to_vec()));
    }
    let system = disc.read("03system.bin").unwrap();
    let pref = member(&system, |e| e.name == "pref");
    let tiers = member(pref, |e| e.name == "magi").to_vec();
    let refs: [Option<&[u8]>; 6] = std::array::from_fn(|i| Some(scripts[i].as_slice()));
    Some(Machine::new(&refs, &tiers).unwrap())
}

/// Casts `element` at `variant`, fires it after `fire` frames and runs
/// until every script ends (at most `frames`). Returns the host.
fn cast(m: &mut Machine, mut host: Mock, element: usize, variant: i32, fire: u32) -> Mock {
    let id = m
        .cast(element, CASTER, 0x100 + element as u32, variant)
        .unwrap();
    for frame in 0..400 {
        if frame == fire {
            assert!(m.fire(id), "cast ended before its spell");
        }
        assert_eq!(
            m.run(&mut host),
            0,
            "a script faulted at {:x?}: {:#?}",
            m.last_fault,
            host.log
        );
        host.tick();
        if frame > fire && m.list.is_empty() {
            return host;
        }
    }
    panic!("the spell never ended: {:#?}", host.log);
}

fn starts(host: &Mock) -> Vec<(u32, u32, Option<u32>)> {
    host.events()
        .filter_map(|(f, e)| match e {
            Event::EffectStart { row, owner, .. } => Some((*f, *row, *owner)),
            _ => None,
        })
        .collect()
}

fn attacks(host: &Mock) -> Vec<(u32, u32, i32)> {
    host.events()
        .filter_map(|(f, e)| match e {
            Event::AttackNew { row, sub, .. } => Some((*f, *row, *sub)),
            _ => None,
        })
        .collect()
}

fn radii(host: &Mock) -> Vec<(f32, f32)> {
    host.events()
        .filter_map(|(_, e)| match e {
            Event::AttackRadius { across, height, .. } => Some((*across, *height)),
            _ => None,
        })
        .collect()
}

fn frees(host: &Mock) -> Vec<u32> {
    host.events()
        .filter_map(|(f, e)| matches!(e, Event::AttackFree(_)).then_some(*f))
        .collect()
}

#[test]
fn fire_rings_follow_the_caster_for_44_units() {
    let Some(mut m) = load() else { return };
    let host = cast(&mut m, Mock::new(), 0, 0, 5);
    // The cast glow (row 0) at once; the hand flash (row 1) and the ring
    // (row 2) when the spell fires.
    assert_eq!(
        starts(&host),
        [
            (0, 0, Some(CASTER)),
            (5, 1, Some(CASTER)),
            (5, 2, Some(CASTER))
        ]
    );
    assert_eq!(attacks(&host), [(6, 502, 0)]);
    assert_eq!(radii(&host), [(200.0, 80.0)]);
    let moves = host
        .events()
        .filter(|(_, e)| matches!(e, Event::AttackPos { .. }))
        .count();
    assert_eq!(moves, 22, "44 units at 2 a frame");
    assert_eq!(frees(&host), [28]);
}

#[test]
fn fira_and_firaga_widen_the_ring() {
    let Some(mut m) = load() else { return };
    for (variant, radius) in [(2, (220.0, 130.0)), (4, (240.0, 180.0))] {
        let host = cast(&mut m, Mock::new(), 0, variant, 5);
        assert_eq!(radii(&host), [radius]);
        assert_eq!(attacks(&host)[0].2, variant);
    }
}

#[test]
fn air_fire_takes_the_air_rows() {
    let Some(mut m) = load() else { return };
    let mut host = Mock::new();
    host.air = true;
    let host = cast(&mut m, host, 0, 0, 5);
    assert_eq!(starts(&host)[2].1, 5);
}

#[test]
fn an_interrupted_cast_fires_nothing() {
    let Some(mut m) = load() else { return };
    let mut host = Mock::new();
    let id = m.cast(0, CASTER, 0x100, 0).unwrap();
    m.run(&mut host);
    host.motion = 0;
    m.run(&mut host);
    assert!(!m.running(id));
    assert!(attacks(&host).is_empty());
}

#[test]
fn blizzard_fires_one_shard_and_pushes_the_caster_back() {
    let Some(mut m) = load() else { return };
    let host = cast(&mut m, Mock::new(), 1, 0, 3);
    let pushes: Vec<_> = host
        .events()
        .filter_map(|(_, e)| match e {
            Event::Hitback { power, dir } => Some((*power, *dir)),
            _ => None,
        })
        .collect();
    assert_eq!(pushes.len(), 1);
    assert_eq!(pushes[0].0, 50.0);
    assert!(pushes[0].1[2] < -0.99, "backward: {:?}", pushes[0].1);
    assert_eq!(
        attacks(&host).iter().map(|a| a.1).collect::<Vec<_>>(),
        [248]
    );
    assert_eq!(radii(&host), [(80.0, 80.0)]);
    // The shard flies straight ahead at 40 a unit.
    let zs: Vec<f32> = host
        .events()
        .filter_map(|(_, e)| match e {
            Event::AttackPos { pos, .. } => Some(pos[2]),
            _ => None,
        })
        .collect();
    // Placed where it starts, then moved after each frame.
    assert_eq!(zs[0], zs[1]);
    assert!(zs.len() > 4, "{zs:?}");
    for w in zs[1..].windows(2) {
        assert_eq!(w[1] - w[0], 80.0, "{zs:?}");
    }
    let fades = host
        .events()
        .filter(|(_, e)| matches!(e, Event::EffectFade { time, .. } if *time == 12.0))
        .count();
    assert_eq!(fades, 1);
}

#[test]
fn thunder_drops_one_bolt_on_the_target() {
    let Some(mut m) = load() else { return };
    let mut host = Mock::new();
    host.target = Some(ENEMY);
    let host = cast(&mut m, host, 2, 0, 3);
    let made = attacks(&host);
    assert_eq!(made.len(), 1, "{made:?}");
    assert!(matches!(made[0].1, 250 | 251));
    let dups: Vec<_> = host
        .events()
        .filter_map(|(f, e)| match e {
            Event::AttackDup { row, .. } => Some((*f, *row)),
            _ => None,
        })
        .collect();
    assert_eq!(dups.len(), 1);
    assert_eq!(dups[0].1, 249);
    // The bolt waits 6 units after its effect starts; both last 10.
    let bolt = starts(&host)
        .into_iter()
        .find(|s| s.2.is_none())
        .expect("the bolt effect");
    assert_eq!(made[0].0, bolt.0 + 3);
    assert_eq!(radii(&host)[0], (170.0, 170.0));
    assert!(radii(&host).contains(&(30.0, 340.0)));
    let gone = frees(&host);
    assert_eq!(gone, [made[0].0 + 5, made[0].0 + 5]);
}

#[test]
fn cure_heals_the_caster() {
    let Some(mut m) = load() else { return };
    let host = cast(&mut m, Mock::new(), 3, 0, 3);
    let strikes: Vec<_> = host
        .events()
        .filter_map(|(_, e)| match e {
            Event::Strike { target, .. } => Some(*target),
            _ => None,
        })
        .collect();
    assert_eq!(strikes, [CASTER]);
    assert_eq!(
        attacks(&host).iter().map(|a| a.1).collect::<Vec<_>>(),
        [708]
    );
}

fn cure_strikes(m: &mut Machine) -> Vec<u32> {
    let mut host = Mock::new();
    host.party = vec![10, 11, 12];
    let host = cast(m, host, 3, 0, 3);
    let mut strikes: Vec<_> = host
        .events()
        .filter_map(|(_, e)| match e {
            Event::Strike { target, .. } => Some(*target),
            _ => None,
        })
        .collect();
    strikes.sort_unstable();
    strikes
}

#[test]
fn cure_heals_three_members_of_a_party_of_four() {
    let Some(mut m) = load() else { return };
    assert_eq!(cure_strikes(&mut m), [CASTER, 10, 11]);
}

#[test]
fn a_widened_cure_heals_every_member_of_a_party_of_four() {
    let widen = |script: Vec<u8>| kh2_magic::widen_party_loop(&script, 4).unwrap_or(script);
    let Some(mut m) = load_with(widen) else {
        return;
    };
    assert_eq!(cure_strikes(&mut m), [CASTER, 10, 11, 12]);
}

#[test]
fn only_cure_has_a_party_loop() {
    if !Path::new(ISO).exists() {
        return;
    }
    let mut disc = kh2_formats::Kh2Disc::open(Path::new(ISO)).unwrap();
    for name in FILES {
        let file = disc.read(&format!("magic/{name}_1.mag")).unwrap();
        let script = member(&file, |e| e.kind == 3);
        assert_eq!(
            kh2_magic::widen_party_loop(script, 4).is_some(),
            name == "CURE",
            "{name}"
        );
    }
}

#[test]
fn leaf_bracer_guards_a_self_cure() {
    let Some(mut m) = load() else { return };
    let mut host = Mock::new();
    host.abilities = vec![114];
    let host = cast(&mut m, host, 3, 0, 3);
    assert!(
        host.events()
            .any(|(_, e)| matches!(e, Event::Star(t) if *t == 60.0))
    );
    assert!(attacks(&host).iter().any(|a| a.1 == 1247));
}

#[test]
fn magnet_holds_its_sphere_then_shrinks() {
    let Some(mut m) = load() else { return };
    let host = cast(&mut m, Mock::new(), 4, 0, 3);
    assert_eq!(
        attacks(&host).iter().map(|a| a.1).collect::<Vec<_>>(),
        [658]
    );
    assert_eq!(radii(&host), [(250.0, 250.0)]);
    let made = attacks(&host)[0].0;
    // 16 units of wait, 16 of growth and 135 of hold, at 2 a frame.
    let freed = frees(&host)[0];
    assert!(
        (freed - made).abs_diff((16 + 16 + 135) / 2) <= 1,
        "{made} -> {freed}"
    );
    assert!(
        host.events()
            .any(|(_, e)| matches!(e, Event::EffectScale { .. }))
    );
}

#[test]
fn reflect_counters_by_blocked_hits() {
    let Some(mut m) = load() else { return };
    for (blocked, counter, row) in [(1, 574, 4), (5, 576, 5), (10, 578, 6)] {
        let mut host = Mock::new();
        host.motion = 71;
        // The barrier row lasts 40 units.
        host.effect_life.insert(0, 40);
        host.clashes.insert(101 + 1, blocked);
        let host = cast(&mut m, host, 5, 0, 1);
        let made: Vec<u32> = attacks(&host).iter().map(|a| a.1).collect();
        assert_eq!(made[0], 573, "{made:?}");
        assert!(made.contains(&counter), "{blocked}: {made:?}");
        assert!(
            starts(&host).iter().any(|s| s.1 == row),
            "{blocked}: {:?}",
            starts(&host)
        );
    }
}
