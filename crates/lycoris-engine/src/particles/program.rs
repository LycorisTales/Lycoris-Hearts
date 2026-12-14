//! Per-slot particle commands. Only the programmable classes have a
//! command cursor. Random offsets use the shared vector register.
use super::{Engine, Vector, math};
use crate::{
    camera_runtime::r5900::{add, mul, sub},
    rng::EngineRandom,
};
use std::io;

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Command {
    pub op: u8,
    pub parameter: Vector,
}

pub(super) fn decode(payload: &[u8]) -> io::Result<Vec<Command>> {
    let count = i16::from_le_bytes([payload[0x240], payload[0x241]]).max(0) as usize;
    if count == 0 {
        return Ok(Vec::new());
    }
    let start = u32::from_le_bytes(payload[0x244..0x248].try_into().unwrap()) as usize;
    let bytes = payload
        .get(start..start.saturating_add(count * 20))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "particle command stream outside payload",
            )
        })?;
    Ok(bytes
        .chunks_exact(20)
        .map(|row| Command {
            op: row[0],
            parameter: std::array::from_fn(|i| {
                f32::from_le_bytes(row[4 + 4 * i..8 + 4 * i].try_into().unwrap())
            }),
        })
        .collect())
}

#[derive(Clone, Copy, Default, Debug, serde::Serialize, serde::Deserialize)]
pub(super) struct Cursor {
    pc: usize,
    wait: u8,
    threshold: f32,
    mode: u8,
    range: Vector,
    frequency: Vector,
    phase: Vector,
    previous: Vector,
    flags: u8,
}

pub(super) enum Action {
    Advance(Vector),
    Emit(u8),
    End,
}

fn sample(rng: &mut EngineRandom, width: f32) -> f32 {
    sub(mul(width, rng.vector_unit()), mul(width, 0.5))
}

impl Cursor {
    fn modulation(&mut self, dt: f32, rng: &mut EngineRandom) -> Vector {
        match self.mode {
            1 => self.range.map(|v| sample(rng, v)),
            2 => std::array::from_fn(|i| {
                let now = mul(self.range[i], math::fast_sincos(self.phase[i])[1]);
                self.phase[i] = add(self.phase[i], mul(dt, self.frequency[i]));
                let delta = sub(now, self.previous[i]);
                self.previous[i] = now;
                delta
            }),
            _ => [0.; 4],
        }
    }
}

pub(super) fn process(
    engine: &mut Engine,
    slot: usize,
    dt: f32,
    rng: &mut EngineRandom,
    ground: &mut dyn FnMut([f32; 3]) -> Option<f32>,
) -> Action {
    let state = &mut engine.cursors[slot];
    let pool = &mut engine.pool;
    let age = pool.travel[slot][3];
    loop {
        if state.wait != 0 {
            let passed = age >= engine.life_param
                || match state.wait {
                    1 => age >= state.threshold,
                    2 => {
                        pool.travel[slot][..3].iter().map(|x| x * x).sum::<f32>() >= state.threshold
                    }
                    3 => pool.colour[slot][3] < 1.,
                    4 => pool.colour[slot][..3].iter().all(|v| *v < 1.),
                    5 => pool.loop_count[slot] > state.threshold as i32,
                    7 | 8 => {
                        let [x, y, z, _] = math::transform(pool.position[slot], &engine.matrix);
                        if state.wait == 7 {
                            ground([x, y, z]).is_some_and(|height| height <= y)
                        } else {
                            y >= state.threshold
                        }
                    }
                    // Contact releases 6 after integration. The application
                    // does not register a callback for 9.
                    _ => false,
                };
            if !passed {
                break;
            }
            state.wait = 0;
        }
        let Some(command) = engine.program.get(state.pc) else {
            return Action::End;
        };
        state.pc += 1;
        let v = command.parameter;
        let op = command.op;
        match op {
            1..=6 | 12 | 13 | 32..=39 => {
                let channel = match op {
                    1..=6 => op - 1,
                    12 | 13 => op - 6,
                    _ => op - 32,
                };
                let target = match channel {
                    0 => &mut pool.velocity[slot],
                    1 => &mut pool.acceleration[slot],
                    2..=5 => {
                        &mut pool.orbit[slot].get_or_insert_default().values
                            [[2, 4, 3, 5][usize::from(channel - 2)]]
                    }
                    6 => &mut pool.colour_speed[slot],
                    _ => &mut pool.colour_accel[slot],
                };
                if op >= 32 {
                    for i in 0..if channel < 6 { 3 } else { 4 } {
                        target[i] = add(target[i], sample(rng, v[i]));
                    }
                } else {
                    *target = v;
                }
            }
            7 => {
                for i in 0..3 {
                    pool.acceleration[slot][i] = mul(pool.velocity[slot][i], v[i]);
                }
            }
            8 | 9 => {
                let orbit = pool.orbit[slot].get_or_insert_default();
                let source = if op == 8 { 2 } else { 3 };
                for i in 0..3 {
                    orbit.values[source + 2][i] = mul(orbit.values[source][i], v[i]);
                }
            }
            10 => state.flags |= 2,
            11 => state.flags &= !2,
            14 => {
                for i in 0..4 {
                    pool.colour_accel[slot][i] = mul(pool.colour_speed[slot][i], v[i]);
                }
            }
            15 => state.mode = 0,
            16 | 17 => {
                state.mode = op - 15;
                state.range = v;
            }
            18 => {
                state.mode = 2;
                state.frequency = v;
                state.phase = [0.; 4];
                state.previous = [0.; 4];
            }
            19 => {
                // Clearing the live bit still falls through the modulation
                // block for this element on this update.
                state.modulation(dt, rng);
                return Action::End;
            }
            20..=28 => {
                state.wait = op - 19;
                state.threshold = v[3];
            }
            29 => {
                if engine.inherit.is_some() {
                    return Action::Emit(v[3] as i32 as u8);
                }
            }
            30 => pool.rotation_speed[slot][0] = v[3],
            31 => pool.rotation_speed[slot][1..3].copy_from_slice(&v[..2]),
            40 => {
                pool.rotation_speed[slot][0] = add(pool.rotation_speed[slot][0], sample(rng, v[3]))
            }
            41 => {
                for i in 0..2 {
                    pool.rotation_speed[slot][i + 1] =
                        add(pool.rotation_speed[slot][i + 1], sample(rng, v[i]));
                }
            }
            _ => {}
        }
    }
    Action::Advance(state.modulation(dt, rng))
}

pub(super) fn contact(engine: &mut Engine, slot: usize) {
    if let Some(state) = engine.cursors.get_mut(slot)
        && state.wait == 6
    {
        state.wait = 0;
    }
}
