//! The traps the spell scripts call: vector maths, effects, characters,
//! targets, attacks and threads.

use crate::host::Host;
use crate::vm::{self, Memory, Process, Traps};
use crate::{Magic, World};
use kh2_effects::math::vu0_sin_cos;

pub(crate) struct Context<'a> {
    pub world: &'a mut World,
    pub host: &'a mut dyn Host,
    pub started: &'a mut Vec<Magic>,
}

/// Bytes of a target slot: +0 the character's stand-in, +4 its part,
/// +8 a stand-in for a non-character, +12 the kind.
const TARGET_BYTES: u32 = 20;

/// Argument count and whether the result is pushed, per trap.
fn shape(table: u16, entry: u16) -> Option<(usize, bool)> {
    Some(match (table, entry) {
        (0, 3) => (0, true),
        (0, 4 | 5 | 13 | 36) => (2, true),
        (0, 6) => (1, true),
        (0, 38 | 39 | 41) => (2, false),
        (0, 44 | 48 | 51) => (1, false),
        (0, 45 | 46 | 52) => (3, false),
        (0, 47 | 49 | 50 | 53) => (1, true),
        (0, 100) => (0, false),
        (1, 15 | 57 | 60 | 88 | 93 | 94 | 120 | 131 | 140 | 147 | 201) => (1, true),
        (1, 83) => (3, true),
        (1, 91) => (2, false),
        (1, 130 | 343) => (2, true),
        (1, 132) => (1, false),
        (1, 138) => (4, true),
        (1, 139) => (5, true),
        (1, 141) => (3, true),
        (1, 146) => (3, false),
        (1, 187 | 188) => (0, false),
        (2, 10 | 17) => (4, matches!(entry, 10)),
        (2, 11) => (3, false),
        (2, 12 | 30) => (2, false),
        (2, 13 | 94) => (1, false),
        (2, 14 | 23 | 29 | 39 | 66) => (1, true),
        (2, 20 | 21 | 31) => (2, true),
        (10, 31) => (1, true),
        _ => return None,
    })
}

fn f(v: u32) -> f32 {
    f32::from_bits(v)
}

/// The angle wrapped into (−π, π].
fn fix_radian(a: f32) -> f32 {
    use std::f32::consts::PI;
    if a > 0.0 {
        (a + PI) % (2.0 * PI) - PI
    } else {
        PI - (PI - a) % (2.0 * PI)
    }
}

/// `v` scaled to unit length on x, y, z (w kept); a zero vector stays zero.
fn normalize3(v: [f32; 4]) -> [f32; 4] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let q = if len == 0.0 { 0.0 } else { 1.0 / len };
    [v[0] * q, v[1] * q, v[2] * q, v[3]]
}

/// `dir` turned toward `toward` by at most `step` radians (a full 3D turn),
/// unit length, `w` kept.
pub(crate) fn turn_toward(dir: [f32; 4], toward: [f32; 4], step: f32) -> [f32; 4] {
    let a = normalize3(dir);
    let b = normalize3(toward);
    let d = a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let angle = if d >= 1.0 {
        0.0
    } else if d <= -1.0 {
        std::f32::consts::PI
    } else {
        d.acos()
    };
    let angle = angle.clamp(-step, step);
    let axis = normalize3([
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
        0.0,
    ]);
    let (s, c) = angle.sin_cos();
    let k = 1.0 - c;
    let [x, y, z, _] = axis;
    let m = [
        [x * x * k + c, x * y * k + z * s, x * z * k - y * s],
        [x * y * k - z * s, y * y * k + c, y * z * k + x * s],
        [x * z * k + y * s, y * z * k - x * s, z * z * k + c],
    ];
    let mut out = [0.0; 4];
    for (i, o) in out.iter_mut().enumerate().take(3) {
        *o = m[0][i] * a[0] + m[1][i] * a[1] + m[2][i] * a[2];
    }
    out[3] = dir[3];
    out
}

/// `v` turned about y by `angle` (x' = c·x + s·z, z' = −s·x + c·z).
pub(crate) fn rot_y(v: [f32; 4], angle: f32) -> [f32; 4] {
    let (s, c) = vu0_sin_cos(fix_radian(angle));
    [c * v[0] + s * v[2], v[1], -s * v[0] + c * v[2], v[3]]
}

/// The angles that turn an effect to face along `d`.
fn vector_to_angle(d: [f32; 4]) -> [f32; 3] {
    kh2_effects::hit::vector_to_angle([d[0], d[1], d[2]])
}

impl Context<'_> {
    fn obj(&self, at: u32) -> Option<u32> {
        self.world.obj_at(at)
    }

    /// The character behind a reference (its +4 names the stand-in).
    fn by_ref(&self, memory: &Memory, reference: u32) -> Option<u32> {
        self.obj(memory.word(reference.checked_add(4)?)?)
    }

    fn object(&mut self, memory: &mut Memory, obj: u32) -> u32 {
        std::mem::swap(memory, &mut self.world.memory);
        let at = self.world.object(obj);
        std::mem::swap(memory, &mut self.world.memory);
        at
    }

    fn put(&self, memory: &mut Memory, at: u32, v: [f32; 4]) -> Option<u32> {
        memory.set_vec4(at, v)?;
        Some(at)
    }

    /// Whether a target slot names something that still exists.
    fn target_exists(&self, memory: &Memory, slot: u32) -> Option<bool> {
        if memory.word(slot + 8)? != 0 {
            return Some(true);
        }
        Some(
            self.obj(memory.word(slot)?)
                .is_some_and(|obj| self.host.obj_exists(obj)),
        )
    }

    /// The point a target slot aims at.
    fn target_point(&self, memory: &Memory, slot: u32) -> Option<[f32; 4]> {
        if memory.word(slot + 8)? != 0 {
            // Non-character targets are never set by the spells.
            return None;
        }
        let point = match self.obj(memory.word(slot)?) {
            Some(obj) if self.host.obj_exists(obj) => self.host.obj_centre(obj),
            _ => [0.0; 4],
        };
        Some([point[0], point[1], point[2], 1.0])
    }

    /// `obj`'s own target slot, brought up to date.
    fn target_slot(&mut self, memory: &mut Memory, obj: u32) -> Option<u32> {
        let at = self.object(memory, obj);
        let slot = match self.world.target_slots.get(&at) {
            Some(&slot) => slot,
            None => {
                let slot = memory_alloc(self, memory, TARGET_BYTES);
                memory.set_word(slot + 12, u32::MAX)?;
                self.world.target_slots.insert(at, slot);
                slot
            }
        };
        let target = self.host.obj_target(obj);
        let target_at = match target {
            Some(t) => self.object(memory, t),
            None => 0,
        };
        memory.set_word(slot, target_at)?;
        memory.set_word(slot + 4, 0)?;
        memory.set_word(slot + 8, 0)?;
        if target.is_none()
            && self.host.obj_flag(obj, 0x10)
            && memory.word(slot + 12)? as i32 != 3
            && let Some(player) = self.host.party(0)
        {
            let player = self.object(memory, player);
            memory.set_word(slot, player)?;
            memory.set_word(slot + 12, 2)?;
        }
        Some(slot)
    }

    fn trap(
        &mut self,
        memory: &mut Memory,
        process: &Process,
        table: u16,
        entry: u16,
        v: &mut [u32; 16],
    ) -> Option<()> {
        let dt = self.host.dt();
        let s = &self.world.statics;
        let (add, sub, scale, rot, effect_pos, object) =
            (s.add, s.sub, s.scale, s.rot_y, s.effect_pos, s.object);
        match (table, entry) {
            (0, 3) => v[0] = dt.to_bits(),
            (0, 4) => {
                let (a, b) = (memory.vec4(v[0])?, memory.vec4(v[1])?);
                v[0] = self.put(memory, add, std::array::from_fn(|i| a[i] + b[i]))?;
            }
            (0, 5) => {
                let (a, b) = (memory.vec4(v[0])?, memory.vec4(v[1])?);
                v[0] = self.put(memory, sub, std::array::from_fn(|i| a[i] - b[i]))?;
            }
            (0, 6) => {
                let a = memory.vec4(v[0])?;
                v[0] = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt().to_bits();
            }
            (0, 13) => {
                let a = memory.vec4(v[0])?;
                v[0] = self.put(memory, rot, rot_y(a, f(v[1])))?;
            }
            (0, 36) => {
                let a = memory.vec4(v[0])?;
                v[0] = self.put(memory, scale, a.map(|x| x * f(v[1])))?;
            }
            (0, 38) => {
                let p = memory.vec4(v[1])?;
                self.host.effect_set_pos(v[0], p);
            }
            (0, 39) => {
                let p = memory.vec4(v[1])?;
                self.host.effect_set_scale(v[0], p);
            }
            (0, 41) => {
                let d = memory.vec4(v[1])?;
                self.host.effect_set_angle(v[0], vector_to_angle(d));
            }
            (0, 44) => self.host.effect_loop_end(v[0]),
            (0, 45) => {
                let pos = memory.vec4(v[0])?;
                let dir = normalize3(memory.vec4(v[1])?);
                let k = f(v[2]);
                let moved = std::array::from_fn(|i| pos[i] + dir[i] * k * dt);
                memory.set_vec4(v[0], moved)?;
            }
            (0, 46) => {
                let a = memory.vec4(v[0])?;
                let b = memory.vec4(v[1])?;
                memory.set_vec4(v[0], turn_toward(a, b, f(v[2]) * dt))?;
            }
            (0, 47) => v[0] = memory_alloc(self, memory, v[0]),
            (0, 48) => {
                memory.free(v[0]);
            }
            (0, 49) => v[0] = u32::from(self.host.effect_is_alive(v[0])),
            (0, 50) => v[0] = u32::from(self.host.effect_is_active(v[0])),
            (0, 51) => self.host.effect_kill(v[0]),
            (0, 52) => self.host.effect_fadeout(v[0], f(v[1]), v[2] != 0),
            (0, 53) => {
                let p = self.host.effect_pos(v[0]).unwrap_or([0.0; 4]);
                v[0] = self.put(memory, effect_pos, p)?;
            }
            (0, 100) => {
                if self.world.tally < 999 {
                    self.world.tally += 1;
                }
            }
            (1, 15) => {
                let obj = self.obj(v[0])?;
                v[0] = self.host.obj_motion(obj) as u32;
            }
            (1, 57) => {
                let obj = self.by_ref(memory, v[0])?;
                v[0] = u32::from(self.host.obj_air_action(obj));
            }
            (1, 60) => {
                let obj = self.by_ref(memory, v[0])?;
                v[0] = u32::from(self.host.obj_is_air(obj));
            }
            (1, 83) => {
                let obj = self.by_ref(memory, v[0])?;
                let m = self.host.obj_bone(obj, v[1]);
                let p = memory.vec4(v[2])?;
                let out = std::array::from_fn(|c| (0..4).map(|r| m[r][c] * p[r]).sum());
                v[0] = self.put(memory, object, out)?;
            }
            (1, 88) => {
                let obj = self.by_ref(memory, v[0])?;
                let mut p = self.host.obj_centre(obj);
                p[3] = 1.0;
                v[0] = self.put(memory, object, p)?;
            }
            (1, 91) => {
                let obj = self.by_ref(memory, v[0])?;
                self.host.star(obj, f(v[1]));
            }
            (1, 93) => {
                v[0] = match self.host.party(v[0] as i32) {
                    Some(obj) => self.object(memory, obj),
                    None => 0,
                };
            }
            (1, 94) => {
                v[0] =
                    u32::from(v[0] != 0 && self.obj(v[0]).is_some_and(|o| self.host.obj_exists(o)));
            }
            (1, 120) => {
                let p = self.target_point(memory, v[0])?;
                v[0] = self.put(memory, object, p)?;
            }
            (1, 130) => {
                v[0] = if v[0] == 0 || v[1] == 0 {
                    0
                } else {
                    memory.word(v[0] + 4)?.wrapping_sub(memory.word(v[1] + 4)?)
                };
            }
            (1, 131) => {
                let copy = memory_alloc(self, memory, TARGET_BYTES);
                memory.copy(copy, v[0], TARGET_BYTES)?;
                v[0] = copy;
            }
            (1, 132) => memory.free(v[0]),
            (1, 138) => v[0] = self.host.effect_start(v[0], v[1], None),
            (1, 139) => {
                let owner = self.by_ref(memory, v[2]);
                v[0] = self.host.effect_start(v[0], v[1], owner);
            }
            (1, 140) => v[0] = u32::from(self.target_exists(memory, v[0])?),
            (1, 141) => {
                let pos = memory.vec4(v[0])?;
                let (found, at) = match self.host.ground(pos, f(v[2])) {
                    Some(p) => (1, p),
                    None => (0, pos),
                };
                memory.set_vec4(v[1], at)?;
                v[0] = found;
            }
            (1, 146) => {
                let obj = self.by_ref(memory, v[0])?;
                let dir = memory.vec4(v[1])?;
                self.host.hitback(obj, dir, f(v[2]));
            }
            (1, 147) => {
                let obj = self.by_ref(memory, v[0])?;
                let p = self.host.obj_pos(obj);
                v[0] = self.put(memory, object, p)?;
            }
            (1, 187) => self.world.flags |= 8,
            (1, 188) => self.world.flags &= !8,
            (1, 201) => {
                let obj = self.by_ref(memory, v[0])?;
                let d = self.host.obj_dir(obj);
                v[0] = self.put(memory, object, d)?;
            }
            (1, 343) => {
                let obj = self.by_ref(memory, v[0])?;
                v[0] = u32::from(self.host.ability(obj, v[1]));
            }
            (2, 10) => {
                let owner = self.by_ref(memory, v[0])?;
                v[0] = self.host.attack_new(owner, v[1], v[2] as i32, v[3] as i32);
            }
            (2, 11) => {
                if self.host.attack_exists(v[0]) {
                    let h = f(v[2]);
                    let a = f(v[1]);
                    self.host
                        .attack_set_radius(v[0], a, if h > 0.0 { h } else { a });
                }
            }
            (2, 12) => {
                let p = memory.vec4(v[1])?;
                self.host.attack_set_pos(v[0], p);
            }
            (2, 13) => self.host.attack_free(v[0]),
            (2, 14) => {
                v[0] = u32::from(self.host.attack_flags(v[0]) & (2 | 8 | 0x10 | 0x200) != 0);
            }
            (2, 17) => {
                let target = self.by_ref(memory, v[1])?;
                self.host
                    .attack_strike(v[0], target, v[2] as i32, v[3] as i32);
            }
            (2, 20) => {
                let mut thread =
                    Process::new(memory, process.info, Some(process.work), process.obj)?;
                thread.flags |= vm::THREAD;
                thread.stream_init(memory, v[0], &[v[1]])?;
                if process.work != 0 {
                    *self.world.work_refs.entry(process.work).or_insert(0) += 1;
                }
                let id = self.world.next_id;
                self.world.next_id = self.world.next_id.wrapping_add(1).max(1);
                self.started.push(Magic {
                    id,
                    process: thread,
                    caster: None,
                });
                v[0] = id;
            }
            (2, 21) => {
                let key = v[0];
                v[0] = match self.world.shared.iter().find(|(k, _)| *k == key) {
                    Some(&(_, at)) => {
                        memory.write(at, &[1])?;
                        at
                    }
                    None => {
                        let at = memory_alloc(self, memory, v[1] + 1);
                        self.world.shared.push((key, at));
                        at
                    }
                };
            }
            (2, 23) => {
                let obj = self.by_ref(memory, v[0])?;
                v[0] = self.target_slot(memory, obj)?;
            }
            (2, 29) => v[0] = u32::from(self.host.attack_flags(v[0]) & (8 | 0x10) != 0),
            (2, 30) => self.host.attack_set_pax(v[0], v[1]),
            (2, 31) => v[0] = self.host.attack_dup(v[0], v[1]),
            (2, 39) => v[0] = u32::from(self.host.attack_flags(v[0]) & 0x200 != 0),
            (2, 66) => v[0] = self.host.attack_clashes(v[0]) & 0xff,
            (2, 94) => self.host.attack_set_system_pax(v[0]),
            (10, 31) => {
                let obj = self.obj(v[0])?;
                v[0] = u32::from(self.host.obj_flag(obj, 0x40_0000));
            }
            _ => return None,
        }
        Some(())
    }
}

fn memory_alloc(_cx: &Context<'_>, memory: &mut Memory, len: u32) -> u32 {
    memory.alloc(len)
}

impl Traps for Context<'_> {
    fn shape(&self, table: u16, entry: u16) -> Option<(usize, bool)> {
        shape(table, entry)
    }

    fn call(
        &mut self,
        memory: &mut Memory,
        process: &Process,
        table: u16,
        entry: u16,
        args: &mut [u32; 16],
    ) -> bool {
        self.trap(memory, process, table, entry, args).is_some()
    }
}
