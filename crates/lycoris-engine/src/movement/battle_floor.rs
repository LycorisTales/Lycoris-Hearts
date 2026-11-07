//! USA resident CharacterRun_Battle2 (29FDA0), distinct from Field 2A24F0.
//! Contact uses live root X/Z circles, and LandscapeInfo probes Y-200. The
//! character's grounded bit selects the final raw height comparison; airborne
//! motion still publishes terrain for Fall without being snapped to it.
use super::{Diagnostics, FOLLOW_OFF_HEIGHT, FloorFollow, FloorInput, FloorOutcome};
use crate::combat::movement::LandscapeLine;
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FloorSnapshot {
    pub position: [f32; 3],
    pub payload: [u32; 12],
    pub height: f32,
}

impl Default for FloorSnapshot {
    fn default() -> Self {
        Self {
            position: [0.0; 3],
            payload: [0; 12],
            height: 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BattleFloorState {
    /// Collision+10..3F; its first three words also have the public Field views.
    pub payload: [u32; 12],
    /// Collision+70/+80/+B0 and +C0/+D0/+100 respectively.
    pub accepted: FloorSnapshot,
    pub walkable: FloorSnapshot,
    /// Character+0C bit8 and Collision+68 bits3/4.
    pub contact: bool,
    pub boundary_corrected: bool,
    pub no_hit_back: bool,
}

impl BattleFloorState {
    pub fn fold_digest(&self, fold: &mut dyn FnMut(u32)) {
        fold(0xbaf1_0001);
        for word in self.payload {
            fold(word);
        }
        for snapshot in [self.accepted, self.walkable] {
            for lane in snapshot.position {
                fold(lane.to_bits());
            }
            for word in snapshot.payload {
                fold(word);
            }
            fold(snapshot.height.to_bits());
        }
        fold(self.contact.into());
        fold(self.boundary_corrected.into());
        fold(self.no_hit_back.into());
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BattleHeight {
    pub height: f32,
    pub accepted: bool,
    pub payload: [u32; 12],
}

impl BattleHeight {
    pub const MISS: Self = Self {
        height: FOLLOW_OFF_HEIGHT,
        accepted: false,
        payload: [0; 12],
    };
    fn walkable(self) -> bool {
        self.accepted && self.payload[0] & 0x80 == 0
    }
}

pub trait BattleGroundQuery {
    fn battle_height(&mut self, point: [f32; 3]) -> io::Result<BattleHeight>;
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BattleBody {
    pub slot: usize,
    pub position: [f32; 3],
    /// Collision+104 (prepared RTA movement-volume radius), not the RCAD walk box.
    pub radius: f32,
    pub eligible: bool,
    pub team: Option<u8>,
    pub teammate_collision_disabled: bool,
}

impl BattleBody {
    fn accepts(self, other: Self) -> bool {
        if self.slot == other.slot || !other.eligible {
            return false;
        }
        match (self.team, other.team) {
            (Some(team), Some(other_team)) => {
                !(team == other_team
                    && team != 0xf
                    && (self.teammate_collision_disabled || other.teammate_collision_disabled))
            }
            _ => true,
        }
    }
}

fn contacts(body: BattleBody, point: [f32; 3], bodies: &[BattleBody]) -> Option<usize> {
    bodies.iter().find_map(|other| {
        if !body.accepts(*other) {
            return None;
        }
        let dx = point[0] - other.position[0];
        let dz = point[2] - other.position[2];
        let radius = body.radius + other.radius;
        (dx * dx + dz * dz < radius * radius).then_some(other.slot)
    })
}

/// CCalcAvrNormal 2A7790 sums raw directions, retaining the largest depth.
fn average_normal(
    body: BattleBody,
    point: [f32; 3],
    bodies: &[BattleBody],
) -> Option<([f32; 2], f32, usize)> {
    let mut sum = [0.0; 2];
    let mut depth = 0.0f32;
    let mut hit = None;
    for other in bodies {
        if !body.accepts(*other) {
            continue;
        }
        let dx = point[0] - other.position[0];
        let dz = point[2] - other.position[2];
        let square = dx * dx + dz * dz;
        let radius = body.radius + other.radius;
        if square < radius * radius {
            sum[0] += dx;
            sum[1] += dz;
            depth = depth.max(radius - square.sqrt());
            hit.get_or_insert(other.slot);
        }
    }
    hit.map(|hit| (unit(sum), depth, hit))
}

fn unit(vector: [f32; 2]) -> [f32; 2] {
    let length = (vector[0] * vector[0] + vector[1] * vector[1]).sqrt();
    // EE division saturates for a zero norm; zero components remain zero.
    // Use that bounded portable result, preserving symmetric contact ties.
    if length == 0.0 {
        [0.0; 2]
    } else {
        [vector[0] / length, vector[1] / length]
    }
}

fn plane(a: [f32; 2], b: [f32; 2]) -> [f32; 3] {
    [a[1] - b[1], b[0] - a[0], a[0] * b[1] - a[1] * b[0]]
}
fn dot(plane: [f32; 3], point: [f32; 2]) -> f32 {
    (plane[0] * point[0] + plane[1] * point[1]) + plane[2]
}
fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    let dx = a[0] - b[0];
    let dz = a[1] - b[1];
    dx * dx + dz * dz
}
fn xz(point: [f32; 3]) -> [f32; 2] {
    [point[0], point[2]]
}

/// NoSlip::Sub1 2A62B0 and Slip::Sub1 2A6C30 share this directed-edge test.
fn blocking_plane(
    line: &LandscapeLine,
    from: [f32; 2],
    to: [f32; 2],
    radius: f32,
) -> Option<[f32; 3]> {
    if line
        .attribute
        .is_some_and(|a| a[1] & 0x80 != 0 || a[0] & 7 != 0)
    {
        return None;
    }
    let raw = plane(line.start, line.end);
    let length = (raw[0] * raw[0] + raw[1] * raw[1]).sqrt();
    let edge = if length == 0.0 {
        [0.0; 3]
    } else {
        raw.map(|lane| lane / length)
    };
    if dot(edge, from) <= 0.0 {
        return None;
    }
    let path = plane(from, to);
    let span = dot(path, line.start) * dot(path, line.end);
    let stationary = distance(from, to) < f32::from_bits(0x3c23_d70a);
    let side = dot(edge, to);
    if side <= 0.0 && span <= 0.0 && !stationary {
        return Some(edge);
    }
    if side - radius > 0.0 {
        return None;
    }
    if stationary {
        // First vector is a direction, i.e. homogeneous component zero.
        let tangent = [edge[1], -edge[0], edge[0] * to[1] - edge[1] * to[0]];
        if dot(tangent, line.start) * dot(tangent, line.end) <= 0.0 {
            return Some(edge);
        }
    } else if span < 0.0 {
        return Some(edge);
    }
    let square = radius * radius;
    (distance(to, line.start) < square || distance(to, line.end) < square).then_some(edge)
}

fn blocked(lines: &[LandscapeLine], from: [f32; 3], to: [f32; 3], radius: f32) -> bool {
    lines
        .iter()
        .any(|line| blocking_plane(line, xz(from), xz(to), radius).is_some())
}

fn slip_once(lines: &[LandscapeLine], from: [f32; 3], to: &mut [f32; 3], radius: f32) -> bool {
    let mut best: Option<(bool, f32, [f32; 2])> = None;
    let point = xz(*to);
    for line in lines {
        let Some(edge) = blocking_plane(line, xz(from), point, radius) else {
            continue;
        };
        let correction = (1.0 + radius) - dot(edge, point);
        let candidate = [
            point[0] + edge[0] * correction,
            point[1] + edge[1] * correction,
        ];
        let tangent = [
            edge[1],
            -edge[0],
            edge[0] * candidate[1] - edge[1] * candidate[0],
        ];
        let preferred = dot(tangent, line.start) * dot(tangent, line.end) <= 0.0;
        let error = distance(xz(from), candidate);
        if best.is_none_or(|(prior_preferred, prior_error, _)| {
            if preferred == prior_preferred {
                error < prior_error
            } else {
                preferred
            }
        }) {
            best = Some((preferred, error, candidate));
        }
    }
    if let Some((_, _, point)) = best {
        to[0] = point[0];
        to[2] = point[1];
        true
    } else {
        false
    }
}

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
struct Correction {
    status: i8,
    point: [f32; 3],
    info: BattleHeight,
}

fn landscape_info<Q: BattleGroundQuery + ?Sized>(
    query: &mut Q,
    point: [f32; 3],
) -> io::Result<BattleHeight> {
    // CLandscapeInfo::Init 2A7DC0 adds resident32E010 [0,-200,0,0].
    let info = query.battle_height([point[0], point[1] - 200.0, point[2]])?;
    Ok(if info.accepted {
        info
    } else {
        BattleHeight::MISS
    })
}

fn no_slip<Q: BattleGroundQuery + ?Sized>(
    query: &mut Q,
    lines: &[LandscapeLine],
    radius: f32,
    from: [f32; 3],
    to: [f32; 3],
    through: bool,
) -> io::Result<Correction> {
    if through {
        return Ok(Correction {
            status: 0,
            point: to,
            info: landscape_info(query, to)?,
        });
    }
    let destination_blocked = blocked(lines, from, to, radius);
    let mut info = BattleHeight::MISS;
    let status = if destination_blocked {
        if blocked(lines, from, from, radius) {
            -1
        } else {
            info = landscape_info(query, from)?;
            if info.walkable() { 1 } else { -1 }
        }
    } else {
        info = landscape_info(query, to)?;
        if info.walkable() {
            0
        } else if blocked(lines, from, from, radius) {
            -1
        } else {
            info = landscape_info(query, from)?;
            if info.walkable() { 2 } else { -1 }
        }
    };
    let point = if matches!(status, 1 | 2) {
        [from[0], to[1], from[2]]
    } else {
        to
    };
    // Native does not initialize local LandscapeInfo when both points are
    // blocked. Portable undefined-scratch policy: rejected zero payload.
    Ok(Correction {
        status,
        point,
        info,
    })
}

fn slip<Q: BattleGroundQuery + ?Sized>(
    query: &mut Q,
    lines: &[LandscapeLine],
    radius: f32,
    from: [f32; 3],
    to: [f32; 3],
) -> io::Result<Correction> {
    let mut point = to;
    let mut corrected = false;
    let mut clear = false;
    for _ in 0..3 {
        if slip_once(lines, from, &mut point, radius) {
            corrected = true;
        } else {
            clear = true;
            break;
        }
    }
    if clear {
        let info = landscape_info(query, point)?;
        if info.walkable() {
            return Ok(Correction {
                status: i8::from(corrected),
                point,
                info,
            });
        }
    }
    let info = landscape_info(query, from)?;
    Ok(Correction {
        status: if info.walkable() { 2 } else { -1 },
        point: if info.walkable() {
            [from[0], to[1], from[2]]
        } else {
            to
        },
        info,
    })
}

/// Source choices are supplied as factual live body/attachment/rushing state.
#[expect(
    clippy::too_many_arguments,
    reason = "Native ground, body, crowd, and landscape facts remain independent"
)]
pub fn character_run_battle<Q: BattleGroundQuery + ?Sized>(
    follow: &mut FloorFollow,
    input: &FloorInput,
    body: BattleBody,
    bodies: &[BattleBody],
    attached: bool,
    rushing: bool,
    lines: &[LandscapeLine],
    query: &mut Q,
) -> io::Result<FloorOutcome> {
    let current = input.world_position;
    let mut candidate = std::array::from_fn(|lane| current[lane] + input.differ[lane]);
    let mut contact = None;
    if body.eligible {
        let no_push = follow.battle.no_hit_back && {
            let dx = candidate[0] - current[0];
            let dy = candidate[1] - current[1];
            let dz = candidate[2] - current[2];
            // Battle2 2A0338..2A034C groups X/Y before adding Z. The strict
            // threshold can distinguish this from an X/Z-first sum.
            dz * dz + (dx * dx + dy * dy) < f32::from_bits(0x3a83_126f)
        };
        if no_push {
            contact = contacts(body, candidate, bodies);
        } else if follow.attribute & 0x100 != 0 {
            for iteration in 0..3 {
                let Some((normal, depth, hit)) = average_normal(body, candidate, bodies) else {
                    break;
                };
                contact.get_or_insert(hit);
                if iteration == 0 {
                    candidate[0] += normal[0] * (1.0 + depth);
                    candidate[2] += normal[1] * (1.0 + depth);
                } else {
                    let dot = normal[0] * (candidate[0] - current[0])
                        + normal[1] * (candidate[2] - current[2])
                        - 2.0 * iteration as f32;
                    if dot < 0.0 {
                        candidate[0] -= normal[0] * dot;
                        candidate[2] -= normal[1] * dot;
                    }
                }
            }
        } else {
            contact = contacts(body, candidate, bodies);
            if contact.is_some() {
                candidate[0] = current[0];
                candidate[2] = current[2];
            }
        }
    }
    let mut accepted = false;
    let mut walkable = false;
    let mut reverted = false;
    let mut boundary_corrected = false;
    let mut height = FOLLOW_OFF_HEIGHT;
    let mut payload = follow.battle.payload;
    if follow.landscape_follow {
        let through = attached || follow.attribute & 4 == 0;
        let sliding = !through && !rushing && follow.attribute & 0x100 != 0;
        let correction = if sliding {
            slip(query, lines, body.radius, current, candidate)?
        } else {
            no_slip(query, lines, body.radius, current, candidate, through)?
        };
        accepted = correction.info.accepted;
        walkable = correction.info.walkable();
        reverted = matches!(correction.status, -1 | 2) || (!sliding && correction.status == 1);
        boundary_corrected = if through {
            false
        } else if sliding {
            matches!(correction.status, 1 | 2)
        } else {
            matches!(correction.status, -1 | 1)
        };
        if correction.status == -1 {
            let prior = if through {
                follow.battle.accepted
            } else {
                follow.battle.walkable
            };
            candidate = prior.position;
            height = prior.height;
            payload = prior.payload;
        } else {
            candidate = correction.point;
            height = correction.info.height;
            payload = correction.info.payload;
        }
        if accepted {
            let limit = if follow.attribute & 2 == 0 {
                -f32::MAX
            } else if follow.unlimited_once {
                f32::MAX
            } else {
                follow.climb_limit
            };
            follow.unlimited_once = false;
            // USA2A0E34..44 compares the raw difference, with no sync division.
            if height - candidate[1] < limit {
                candidate[1] = height;
            }
        }
    }
    follow.last_height = height;
    follow.battle.payload = payload;
    follow.land_normal = payload[0];
    follow.group = (payload[0] >> 24) as u8;
    follow.land_event = payload[1];
    follow.land_camera = payload[2];
    follow.battle.contact = contact.is_some();
    follow.battle.boundary_corrected = boundary_corrected;
    let snapshot = FloorSnapshot {
        position: candidate,
        height,
        payload,
    };
    if accepted && !reverted {
        follow.battle.accepted = snapshot;
    }
    if walkable && !reverted {
        follow.battle.walkable = snapshot;
    }
    Ok(FloorOutcome {
        character_contacts: [contact, None],
        differ: std::array::from_fn(|lane| candidate[lane] - current[lane]),
        world_position: candidate,
        hit: accepted,
        land_event: payload[1],
        land_camera: payload[2],
        diagnostics: Diagnostics::default(),
    })
}

#[cfg(test)]
#[path = "../../tests/unit/movement/battle_floor.rs"]
mod tests;
