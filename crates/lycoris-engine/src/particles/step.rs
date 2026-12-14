use super::parameters::Life;
use super::pool::Pool;
use crate::camera_runtime::r5900 as fp;
use lycoris_formats::fisp::{LoopMode, SpriteRecord};

pub const COLOUR_CEILING: f32 = f32::from_bits(0x437f_0000);

pub use crate::timing::SECONDS_PER_FRAME as FRAME_DT;

// Use the same duration at spawn and on subsequent frames. Round the
// product before adding the remainder from the previous frame.
pub(super) fn texture_seconds(record: &SpriteRecord) -> f32 {
    fp::mul(FRAME_DT, record.duration_ticks())
}

/// Why a particle died, in the order the tests are dispatched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DeathCause {
    TextureLoop,

    Age,

    Distance,

    Alpha,
    Plane,
    InvalidParameter,
    Program,
}

/// Runtime life 5 (authored life 4): the updated engine-local position is
/// transformed by the particle object's matrix, then its world Y is compared
/// with the life parameter. The transform uses `vf0.w` (1.0), so the
/// position's age/auxiliary W must not scale the frame's translation.
pub fn plane_death(
    position: super::Vector,
    matrix: &super::Matrix,
    life_param: f32,
) -> Option<DeathCause> {
    let world = super::math::transform([position[0], position[1], position[2], 1.0], matrix);
    (life_param <= world[1]).then_some(DeathCause::Plane)
}

/// How many consecutive steps may leave the frame clock where it was before
/// the walk gives up. The engine's loop runs while the clock is `<= 0` with
/// no bound, so a large frame delta walks every frame it covers. Only a walk
/// that stops adding time (zero-length records, or a clock too negative to
/// change) would spin for ever, so that case alone stops here.
pub fn frame_walk_budget(count: usize) -> usize {
    count * 4 + 4
}

/// One particle's texture pass.
///
/// Returns `true` when the loop counter advanced past the life parameter and
/// life mode 4 therefore kills it. `sequence` is the element's records for the
/// emitter's render pass; an empty sequence steps nothing.
pub fn step_texture(
    pool: &mut Pool,
    slot: usize,
    dt: f32,
    sequence: &[SpriteRecord],
    loop_mode: LoopMode,
    life: Life,
    life_param: f32,
) -> bool {
    let count = sequence.len();
    if count == 0 {
        return false;
    }

    pool.frame_time[slot] = fp::sub(pool.frame_time[slot], dt);
    let budget = frame_walk_budget(count);
    let mut stalled = 0;
    // `c.le.s clock, 0` loops; NaN leaves the walk.
    while pool.frame_time[slot] <= 0.0 {
        let before = pool.frame_time[slot];
        let current = pool.frame[slot];
        let mut index = current + if pool.frame_reversed[slot] { -1 } else { 1 };
        if index >= count as i32 {
            match loop_mode {
                LoopMode::Restart => index = 0,
                LoopMode::PingPong => {
                    pool.frame_reversed[slot] = true;
                    index -= 1;
                }
                LoopMode::Hold => index -= 1,
                LoopMode::Unknown(_) => index = current,
            }
            pool.loop_count[slot] += 1;
        } else if index < 0 {
            pool.frame_reversed[slot] = false;
            index = 0;
            pool.loop_count[slot] += 1;
        }
        let clamped = index.clamp(0, count as i32 - 1);
        pool.frame[slot] = clamped;

        // clock + 0x3C888889 (1/60) * the record's duration (mul.s, add.s).
        let seconds = sequence.get(clamped as usize).map_or(0.0, texture_seconds);
        pool.frame_time[slot] = fp::add(before, seconds);
        if pool.frame_time[slot] > before {
            stalled = 0;
        } else {
            stalled += 1;
            if stalled >= budget {
                break;
            }
        }
    }
    life == Life::TextureLoop && pool.loop_count[slot] > life_param as i32
}

/// One particle's movement pass and its death test.
///
/// `has_colour` follows the element class: only the colour classes carry the
/// colour speed and acceleration, and only they run the colour step.
pub fn step_motion(
    pool: &mut Pool,
    slot: usize,
    dt: f32,
    has_colour: bool,
    life: Life,
    life_param: f32,
) -> Option<DeathCause> {
    for lane in 0..3 {
        pool.rotation[slot][lane] += pool.rotation_speed[slot][lane] * dt;
    }

    pool.previous[slot] = pool.position[slot];

    pool.previous_colour[slot] = pool.colour[slot];

    let velocity = pool.velocity[slot];
    let radial = if let Some(orbit) = &mut pool.orbit[slot] {
        match orbit.advance(dt) {
            Ok(delta) => delta,
            Err(_) => return Some(DeathCause::InvalidParameter),
        }
    } else {
        [0.0; 4]
    };
    for (lane, component) in velocity.iter().take(3).enumerate() {
        pool.position[slot][lane] = (pool.position[slot][lane] + radial[lane]) + component * dt;
        pool.travel[slot][lane] = (pool.travel[slot][lane] + radial[lane]) + component * dt;
        pool.velocity[slot][lane] += pool.acceleration[slot][lane] * dt;
    }
    pool.velocity[slot][3] -= dt;
    pool.travel[slot][3] += dt;
    if has_colour {
        for lane in 0..4 {
            let value = pool.colour[slot][lane] + pool.colour_speed[slot][lane] * dt;
            pool.colour[slot][lane] = value.clamp(0.0, COLOUR_CEILING);
            pool.colour_speed[slot][lane] += pool.colour_accel[slot][lane] * dt;
        }
    }
    match life {
        Life::Age => (pool.travel[slot][3] >= life_param).then_some(DeathCause::Age),

        Life::Distance => {
            let travel = pool.travel[slot];
            let squared = travel[0] * travel[0] + travel[1] * travel[1] + travel[2] * travel[2];
            (squared >= life_param).then_some(DeathCause::Distance)
        }

        Life::Alpha => (pool.colour[slot][3] < 1.0).then_some(DeathCause::Alpha),

        _ => None,
    }
}

#[cfg(test)]
#[path = "../../tests/unit/particles/step/tests.rs"]
mod tests;
