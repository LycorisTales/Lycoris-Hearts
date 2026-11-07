//! Native movement requests (USA 0x3A9E60..0x3AA140).
//! These plugins choose Action.DoMove input. The existing character animation,
//! CharacterMove and FloorFollow owners apply root motion and collision.
use super::{
    character::fold_actor,
    control::{finite3, rotate_y, valid_sync},
};
use crate::actors::{ACTOR_SLOTS, ActorId};
use std::io;

/// Matches the prepared field landscape edge budget, applied to the combined
/// iterator snapshot before allocating its line array.
pub const MAX_BATTLE_LINES: usize = 1_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MovementKind {
    Ground,
    Flying,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[repr(i8)]
pub enum MovementResult {
    Moving = -1,
    Arrived = 0,
    TargetLost = 1,
    /// Native result2: the target holds a victim (IsSucking).
    TargetHeld = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AttackApproach {
    /// Decoded APC_SET_HEAD +4, not the individual attack's reach.
    pub stop_range: f32,
    pub class: u8,
    pub reach: f32,
    pub angle: f32,
    pub weapon_extent: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AttackArea {
    pub range: f32,
    pub angle: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum MovementRequest {
    Direction {
        mode: i32,
        magnitude: f32,
        yaw: f32,
        flags: u32,
    },
    Point {
        point: [f32; 3],
        mode: i32,
        magnitude: f32,
        angle_offset: f32,
        flags: u32,
    },
    Character {
        target: ActorId,
        mode: i32,
        magnitude: f32,
        angle_offset: f32,
        flags: u32,
    },
    Attack {
        target: ActorId,
        mode: i32,
        magnitude: f32,
        flags: u32,
        attack: AttackApproach,
    },
}
impl MovementRequest {
    fn target(self) -> Option<ActorId> {
        match self {
            Self::Character { target, .. } | Self::Attack { target, .. } => Some(target),
            _ => None,
        }
    }
    fn parameters(self) -> (i32, f32, f32, u32) {
        match self {
            Self::Direction {
                mode,
                magnitude,
                yaw,
                flags,
            } => (mode, magnitude, yaw, flags),
            Self::Point {
                mode,
                magnitude,
                angle_offset,
                flags,
                ..
            }
            | Self::Character {
                mode,
                magnitude,
                angle_offset,
                flags,
                ..
            } => (mode, magnitude, angle_offset, flags),
            Self::Attack {
                mode,
                magnitude,
                flags,
                ..
            } => (mode, magnitude, 0.0, flags),
        }
    }
    fn validate(self) -> io::Result<()> {
        let (_, magnitude, angle, _) = self.parameters();
        if !magnitude.is_finite()
            || !angle.is_finite()
            || self
                .target()
                .is_some_and(|id| usize::from(id.index) >= ACTOR_SLOTS)
        {
            return Err(invalid("invalid battle movement request"));
        }
        match self {
            Self::Point { point, .. } if !finite3(point) => {
                Err(invalid("non-finite battle movement point"))
            }
            Self::Attack { attack, .. }
                if ![attack.stop_range, attack.reach, attack.angle]
                    .into_iter()
                    .all(f32::is_finite) =>
            {
                Err(invalid("non-finite battle attack approach"))
            }
            _ => Ok(()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MovementTarget {
    pub position: [f32; 3],
    /// Native command transmitter is attached (state1 or2).
    pub attached: bool,
    /// Attack approaches query Command_IsLive before collision geometry.
    pub live: bool,
    /// Native IsSucking: this target holds a victim (Action+78 is non-null).
    pub holding_target: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SteeringQuery {
    pub owner: ActorId,
    pub position: [f32; 3],
    pub destination: [f32; 3],
    pub flags: u32,
    pub look_ahead: f32,
    pub magnitude: f32,
    /// Physical approaches exclude the intended target during avoidance.
    pub exclude_target: Option<ActorId>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Steering {
    pub direction: [f32; 3],
    pub detour_count: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ApproachGeometry {
    /// Target Command_CalcNearPoint(self position, flags0x20).
    pub target_point: [f32; 3],
    /// Physical-only: self Command_CalcNearPoint(target point, flags4).
    pub own_point: [f32; 3],
    /// Physical-only auxiliary point from that same collision query.
    pub intersection: [f32; 3],
}

/// Geometry is a prepared map/body query, shared with the field movement owner.
/// Approaches must use collision closest points; substituting unverified body
/// spheres here would change authored attack ranges and SpecialStop behavior.
pub trait MovementQuery {
    fn target(&self, target: ActorId) -> Option<MovementTarget>;
    fn steer(&self, request: SteeringQuery) -> io::Result<Steering>;
    fn approach(
        &self,
        owner: ActorId,
        target: ActorId,
        physical: bool,
    ) -> io::Result<ApproachGeometry>;
    fn special_stop(&self, owner: ActorId, target: ActorId) -> io::Result<bool>;
    fn floor_height(&self, owner: ActorId, position: [f32; 3]) -> io::Result<f32>;
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MovementFacts {
    pub owner: ActorId,
    pub position: [f32; 3],
    pub public_status: u8,
    /// Native IsSucking on the owner, rather than the owner being a victim.
    pub holding_target: bool,
    pub sync: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MovementFrame {
    pub desired_move: Option<[f32; 3]>,
    /// Native flying AdjustHeight adds to the pending character-local differ.
    /// Move/Fall and Collision still process it before ReflectCharaDiffer.
    pub position_delta: [f32; 3],
    pub set_position: Option<[f32; 3]>,
    pub result: MovementResult,
    pub detour_count: u32,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MovementState {
    /// Native Move+1C, set by Freeze and read independently of the request.
    pub frozen: bool,
    pub kind: MovementKind,
    pub request: Option<MovementRequest>,
    pub result: MovementResult,
    pub detour_count: u32,
    pub suitable_distance: f32,
    pub avert_distance: f32,
    pub flying_speed: f32,
    pub flying_height: f32,
    pub height_speed: f32,
    /// USA Fly +0x88: 0 gradual,1 immediate delta,2 SetCharacterPosition.
    pub height_mode: u8,
}
impl Default for MovementState {
    fn default() -> Self {
        Self::new(MovementKind::Ground)
    }
}
impl MovementState {
    pub fn new(kind: MovementKind) -> Self {
        Self {
            frozen: false,
            kind,
            request: None,
            result: MovementResult::Moving,
            detour_count: 0,
            suitable_distance: 0.0,
            avert_distance: if kind == MovementKind::Ground {
                500.0
            } else {
                350.0
            },
            flying_speed: 10.0,
            flying_height: if kind == MovementKind::Flying {
                200.0
            } else {
                0.0
            },
            height_speed: 10.0,
            height_mode: 0,
        }
    }
    pub fn is_moving(&self) -> bool {
        self.request.is_some()
    }
    pub fn is_flying(&self) -> bool {
        self.kind == MovementKind::Flying
    }

    /// The physical begin-state collision-area write occurs synchronously with
    /// accepting the request. Class!=0 does not alter that area.
    /// Self-target requests are refused before clearing the previous request.
    pub fn start(
        &mut self,
        owner: ActorId,
        request: MovementRequest,
        weapon_extent: f32,
    ) -> io::Result<Option<AttackArea>> {
        request.validate()?;
        if usize::from(owner.index) >= ACTOR_SLOTS || !weapon_extent.is_finite() {
            return Err(invalid("invalid movement owner/weapon extent"));
        }
        if request.target() == Some(owner) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "battle movement target is self",
            ));
        }
        let area = if let MovementRequest::Attack { attack, .. } = request {
            if attack.class == 0 {
                let range = attack.reach
                    + if attack.weapon_extent {
                        weapon_extent
                    } else {
                        0.0
                    };
                if !range.is_finite() {
                    return Err(invalid("attack approach range overflow"));
                }
                Some(AttackArea {
                    range: range.max(0.0),
                    angle: attack.angle,
                })
            } else {
                None
            }
        } else {
            None
        };
        self.request = Some(request);
        Ok(area)
    }
    /// MoveStop retains the last result. Run states write their terminal result
    /// after stopping, so an explicit AI StopMove does not fabricate arrival.
    pub fn stop(&mut self) {
        self.request = None;
    }
    pub fn set_suitable_distance(&mut self, value: f32) -> io::Result<()> {
        finite(value)?;
        self.suitable_distance = value;
        Ok(())
    }
    pub fn set_avert_distance(&mut self, value: f32) -> io::Result<()> {
        finite(value)?;
        self.avert_distance = value;
        Ok(())
    }
    pub fn set_flying_speed(&mut self, value: f32) -> io::Result<()> {
        finite(value)?;
        self.flying_speed = value;
        Ok(())
    }
    pub fn set_flying_height(&mut self, height: f32, speed: f32) -> io::Result<()> {
        finite(height)?;
        finite(speed)?;
        self.flying_height = height;
        self.height_speed = speed;
        self.height_mode = 0;
        Ok(())
    }

    pub fn process(
        &mut self,
        facts: MovementFacts,
        query: &impl MovementQuery,
    ) -> io::Result<MovementFrame> {
        valid_sync(facts.sync)?;
        if usize::from(facts.owner.index) >= ACTOR_SLOTS
            || !finite3(facts.position)
            || ![
                self.suitable_distance,
                self.avert_distance,
                self.flying_speed,
                self.flying_height,
                self.height_speed,
            ]
            .into_iter()
            .all(f32::is_finite)
        {
            return Err(invalid("invalid battle movement state/facts"));
        }
        self.detour_count = 0; // Process resets the per-frame avoidance output.
        let mut desired_move = None;
        if let Some(request) = self.request {
            request.validate()?;
            let (_, magnitude, angle, flags) = request.parameters();
            let mut finish = None;
            let mut destination = None;
            let mut exclude_target = None;
            match request {
                MovementRequest::Direction { yaw, .. } => {
                    let (sin, cos) = yaw.sin_cos();
                    destination = Some([
                        facts.position[0] + self.avert_distance * sin,
                        facts.position[1],
                        facts.position[2] + self.avert_distance * cos,
                    ]);
                }
                MovementRequest::Point { point, .. } => {
                    if horizontal_square(facts.position, point)
                        < self.suitable_distance * self.suitable_distance
                    {
                        finish = Some(MovementResult::Arrived);
                    } else {
                        destination = Some([point[0], facts.position[1], point[2]]);
                    }
                }
                MovementRequest::Character { target, .. }
                | MovementRequest::Attack { target, .. } => match query.target(target) {
                    None
                    | Some(MovementTarget {
                        attached: false, ..
                    }) => finish = Some(MovementResult::TargetLost),
                    Some(MovementTarget { live: false, .. })
                        if matches!(request, MovementRequest::Attack { .. }) =>
                    {
                        // USA3A94B0/3A9778: attack approaches require IsLive;
                        // ordinary MoveToChara only requires attachment.
                        finish = Some(MovementResult::TargetLost);
                    }
                    Some(MovementTarget {
                        holding_target: true,
                        ..
                    }) => finish = Some(MovementResult::TargetHeld),
                    Some(target_facts) => {
                        if !finite3(target_facts.position) {
                            return Err(invalid("invalid movement target position"));
                        }
                        if let MovementRequest::Attack { attack, .. } = request {
                            let physical = attack.class == 0;
                            let points = query.approach(facts.owner, target, physical)?;
                            if !finite3(points.target_point)
                                || (physical
                                    && (!finite3(points.own_point)
                                        || !finite3(points.intersection)))
                            {
                                return Err(invalid("invalid attack approach geometry"));
                            }
                            let gap = if physical {
                                // USA3A9968 retains |aux-target| in f7;3A99BC
                                // computes |aux-own| in f1, then3A99C0 is f7-f1.
                                horizontal_square(points.intersection, points.target_point).sqrt()
                                    - horizontal_square(points.intersection, points.own_point)
                                        .sqrt()
                            } else {
                                horizontal_square(facts.position, points.target_point).sqrt()
                            };
                            if !gap.is_finite() {
                                return Err(invalid("attack approach distance overflow"));
                            }
                            if gap < attack.stop_range || query.special_stop(facts.owner, target)? {
                                finish = Some(MovementResult::Arrived);
                            } else {
                                destination = Some([
                                    points.target_point[0],
                                    facts.position[1],
                                    points.target_point[2],
                                ]);
                                if physical {
                                    exclude_target = Some(target);
                                }
                            }
                        } else if horizontal_square(facts.position, target_facts.position)
                            < self.suitable_distance * self.suitable_distance
                        {
                            finish = Some(MovementResult::Arrived);
                        } else {
                            destination = Some([
                                target_facts.position[0],
                                facts.position[1],
                                target_facts.position[2],
                            ]);
                            exclude_target = Some(target);
                        }
                    }
                },
            }
            if let Some(result) = finish {
                self.stop();
                self.result = result;
            } else if let Some(destination) = destination {
                if !finite3(destination) {
                    return Err(invalid("battle steering destination overflow"));
                }
                let steering = query.steer(SteeringQuery {
                    owner: facts.owner,
                    position: facts.position,
                    destination,
                    flags,
                    look_ahead: self.avert_distance,
                    magnitude,
                    exclude_target,
                })?;
                if !finite3(steering.direction) {
                    return Err(invalid("invalid battle steering direction"));
                }
                // Direction's angle creates its destination; it is not an
                // additional orbit angle. Attack approaches have angle0.
                desired_move = Some(
                    if matches!(
                        request,
                        MovementRequest::Point { .. } | MovementRequest::Character { .. }
                    ) {
                        rotate_y(steering.direction, angle)
                    } else {
                        steering.direction
                    },
                );
                self.detour_count = steering.detour_count;
                self.result = MovementResult::Moving;
            }
        }
        let mut out = MovementFrame {
            desired_move,
            position_delta: [0.0; 3],
            set_position: None,
            result: self.result,
            detour_count: self.detour_count,
        };
        if self.kind == MovementKind::Flying
            && (1..=4).contains(&facts.public_status)
            && !facts.holding_target
        {
            // USA3A7F30..84 gates only on status and IsSucking. Move+1C
            // selects landscape follow earlier in Process, not AdjustHeight.
            let floor = query.floor_height(facts.owner, facts.position)?;
            finite(floor)?;
            let desired_y = floor - self.flying_height;
            finite(desired_y)?;
            if self.height_mode == 2 {
                out.set_position = Some([facts.position[0], desired_y, facts.position[2]]);
            } else {
                let difference = desired_y - facts.position[1];
                let step = self.height_speed * facts.sync;
                finite(difference)?;
                finite(step)?;
                out.position_delta[1] = if self.height_mode != 0 || difference.abs() < step {
                    difference
                } else if desired_y < facts.position[1] {
                    -step
                } else {
                    step
                };
            }
        }
        Ok(out)
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.frozen));
        fold(u32::from(self.kind == MovementKind::Flying));
        fold(self.result as i8 as u32);
        fold(self.detour_count);
        for v in [
            self.suitable_distance,
            self.avert_distance,
            self.flying_speed,
            self.flying_height,
            self.height_speed,
        ] {
            fold(v.to_bits());
        }
        fold(u32::from(self.height_mode));
        fold(u32::from(self.request.is_some()));
        if let Some(request) = self.request {
            let (mode, magnitude, angle, flags) = request.parameters();
            fold(mode as u32);
            fold(magnitude.to_bits());
            fold(angle.to_bits());
            fold(flags);
            fold_actor(request.target(), fold);
            match request {
                MovementRequest::Direction { .. } => fold(0),
                MovementRequest::Point { point, .. } => {
                    fold(1);
                    for v in point {
                        fold(v.to_bits());
                    }
                }
                MovementRequest::Character { .. } => fold(2),
                MovementRequest::Attack { attack, .. } => {
                    fold(3);
                    fold(u32::from(attack.class));
                    fold(u32::from(attack.weapon_extent));
                    for v in [attack.stop_range, attack.reach, attack.angle] {
                        fold(v.to_bits());
                    }
                }
            }
        }
    }
}

/// Match Action.DoMove's magnitude/variant/rate preparation without inventing a
/// velocity. The action owner still tests IsCanInterrupt and motion presence.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MoveMotion {
    pub variant: u8,
    pub rate: f32,
}
pub fn movement_motion(
    direction: [f32; 3],
    ailment: u8,
    available_variants: [u8; 4],
    hero: bool,
    speed_bonus: i16,
) -> Option<MoveMotion> {
    let magnitude = (direction[0] * direction[0] + direction[2] * direction[2]).sqrt();
    if magnitude == 0.0 || !magnitude.is_finite() {
        return None;
    }
    let mut variant = match ailment {
        9 => 3,
        2 => 2,
        4 => 1,
        _ => 0,
    };
    if available_variants[usize::from(variant)] & 3 == 0 {
        variant = 0;
    }
    let bonus = if hero && speed_bonus == 0 {
        20
    } else {
        speed_bonus.min(50)
    };
    Some(MoveMotion {
        variant,
        rate: magnitude.max(f32::from_bits(0x3f33_3333)) * (100.0 + f32::from(bonus)) / 100.0,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WalkCollision {
    pub flags: u32,
    pub radius: f32,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct WalkFloorFacts {
    pub bad_height: bool,
    pub flags: u32,
}
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LandscapeLine {
    pub start: [f32; 2],
    pub end: [f32; 2],
    pub attribute: Option<[u8; 2]>,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LandscapeCross {
    /// The native function counts every accepted crossing, including crossings
    /// farther than the selected line. SpecialStop requires exactly one.
    pub count: u32,
    pub line: LandscapeLine,
    pub point: [f32; 3],
}

/// USA CbtlLandscape::FindCrossLine2D0x3CDAF0. Endpoint contacts are accepted,
/// parallel/collinear lines are skipped, and ties keep the first source line.
pub fn find_cross_line_2d(
    from: [f32; 3],
    to: [f32; 3],
    lines: &[LandscapeLine],
) -> io::Result<Option<LandscapeCross>> {
    validate_lines(lines)?;
    if !finite3(from) || !finite3(to) {
        return Err(invalid("invalid battle line query"));
    }
    let p = [from[0], from[2]];
    let q = [to[0], to[2]];
    if distance2(p, q) == 0.0 {
        return Ok(None);
    }
    let path = plane(p, q);
    let mut nearest: Option<(f32, f32, LandscapeLine)> = None;
    let mut count = 0u32;
    for line in lines {
        if excluded_line(line) {
            continue;
        }
        if dot_plane(path, line.start) * dot_plane(path, line.end) > 0.0 {
            continue;
        }
        let boundary = plane(line.start, line.end);
        let a = dot_plane(boundary, p);
        let b = dot_plane(boundary, q);
        if a * b > 0.0 {
            continue;
        }
        let divisor = b - a;
        if divisor * divisor <= 0.0 {
            continue;
        }
        let reverse_fraction = b / divisor;
        finite(reverse_fraction)?;
        count += 1;
        if nearest.is_none_or(|(old, _, _)| reverse_fraction > old) {
            nearest = Some((reverse_fraction, a / divisor, *line));
        }
    }
    Ok(nearest.map(|(reverse, forward, line)| LandscapeCross {
        count,
        line,
        point: std::array::from_fn(|axis| reverse * from[axis] - forward * to[axis]),
    }))
}

/// USA Move::SpecialStop0x3AA500, using the existing Collision attribute/radius.
pub fn special_stop_2d(
    from: [f32; 3],
    to: [f32; 3],
    collision: Option<WalkCollision>,
    lines: &[LandscapeLine],
) -> io::Result<bool> {
    let Some(collision) = collision else {
        return Ok(false);
    };
    if collision.flags & 8 == 0 {
        return Ok(false);
    }
    finite(collision.radius)?;
    let Some(cross) = find_cross_line_2d(from, to, lines)? else {
        return Ok(false);
    };
    if cross.count != 1 {
        return Ok(false);
    }
    let delta = [cross.point[0] - from[0], cross.point[2] - from[2]];
    let square = dot2(delta, delta);
    let radius = collision.radius + 10.0;
    if square > radius * radius {
        return Ok(false);
    }
    let direction = unit2(delta)?;
    let normal = unit2([
        cross.line.start[1] - cross.line.end[1],
        cross.line.end[0] - cross.line.start[0],
    ])?;
    Ok(-dot2(normal, direction) >= f32::from_bits(0x3f33_3333))
}

/// Exact source walk-circle facts used only by native obstacle steering.
/// Attack overlap continues to use the live RTA volumes, independently.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SteeringCharacter {
    pub actor: ActorId,
    pub position: [f32; 3],
    pub radius: f32,
    pub team: u8,
    pub effect: bool,
    pub sucking: bool,
}

/// USA NotObstacleDirection0x3ABED0: landscape pass followed by character pass.
/// `forward` is the model's transformed forward axis, prepared by its owner.
pub fn obstacle_direction(
    query: SteeringQuery,
    forward: [f32; 3],
    radius: f32,
    team: u8,
    characters: &[SteeringCharacter],
    lines: &[LandscapeLine],
) -> io::Result<Steering> {
    if !finite3(query.position)
        || !finite3(query.destination)
        || !finite3(forward)
        || !radius.is_finite()
        || !query.look_ahead.is_finite()
        || !query.magnitude.is_finite()
        || characters.len() > ACTOR_SLOTS
    {
        return Err(invalid("invalid battle obstacle geometry"));
    }
    validate_lines(lines)?;
    for character in characters {
        if !finite3(character.position)
            || !character.radius.is_finite()
            || usize::from(character.actor.index) >= ACTOR_SLOTS
        {
            return Err(invalid("invalid battle steering character"));
        }
    }
    let p = [query.position[0], query.position[2]];
    let destination = [query.destination[0], query.destination[2]];
    let mut next = destination;
    let mut point_w = 1.0;
    let mut detours = 0;
    if query.flags & 2 != 0 {
        let (point, changed, w) = landscape_detour(
            query.position,
            query.destination,
            forward,
            query.look_ahead,
            lines,
        )?;
        next = point;
        point_w = w;
        if changed {
            detours |= 2;
        }
    }
    if query.flags & 1 != 0 {
        let (point, changed, w) = character_detour(
            query, p, next, point_w, forward, radius, team, characters, lines,
        )?;
        next = point;
        point_w = w;
        if changed {
            detours |= 1;
        }
    }
    let delta = [
        next[0] - p[0],
        query.destination[1] - query.position[1],
        next[1] - p[1],
    ];
    // Landscape3ABE6C can publish W=0; character detours restore W=1.
    // Dispatcher3AC480..3AC4A0 retains that lane in its four-lane norm.
    let w = point_w - 1.0;
    let square = (delta[0] * delta[0] + delta[1] * delta[1]) + delta[2] * delta[2] + w * w;
    finite(square)?;
    if square == 0.0 {
        return Ok(Steering {
            direction: [0.0; 3],
            detour_count: detours,
        });
    }
    let factor = query.magnitude / square.sqrt();
    let direction = delta.map(|v| v * factor);
    if !finite3(direction) {
        return Err(invalid("invalid battle obstacle direction"));
    }
    Ok(Steering {
        direction,
        detour_count: detours,
    })
}

fn landscape_detour(
    from: [f32; 3],
    to: [f32; 3],
    forward: [f32; 3],
    look_ahead: f32,
    lines: &[LandscapeLine],
) -> io::Result<([f32; 2], bool, f32)> {
    let p = [from[0], from[2]];
    let q = [to[0], to[2]];
    let Some(cross) = find_cross_line_2d(from, to, lines)? else {
        return Ok((q, false, 1.0));
    };
    if cross.count < 2 {
        return Ok((q, false, 1.0));
    }
    let delta = sub2(q, p);
    let length = dot2(delta, delta).sqrt();
    let forward = unit2([forward[0], forward[2]])?;
    let normal = unit2([
        cross.line.start[1] - cross.line.end[1],
        cross.line.end[0] - cross.line.start[0],
    ])?;
    let tangent = sub2(cross.line.end, cross.line.start);
    // 3AB998 projects the model forward axis onto the line delta at sp+380;
    // 3ABA80 applies half the look-ahead to the normal at sp+360.
    let along_line = unit2(scale2(tangent, dot2(tangent, forward)))?;
    let candidate = add2(
        [cross.point[0], cross.point[2]],
        add2(scale2(along_line, length), scale2(normal, 0.5 * look_ahead)),
    );
    let weight = (2.0 - 2.0 * distance2(p, [cross.point[0], cross.point[2]]).sqrt() / look_ahead)
        .clamp(0.0, 1.0);
    finite(weight)?;
    let blended = add2(scale2(q, 1.0 - weight), scale2(candidate, weight));
    let changed_direction = unit2(sub2(blended, p))?;
    let next = add2(p, scale2(changed_direction, length));
    if weight >= f32::from_bits(0x3f66_6666) && short_line_crosses(from, changed_direction, lines)?
    {
        return Ok((q, true, 1.0));
    }
    Ok((next, true, 0.0))
}

#[expect(
    clippy::too_many_arguments,
    reason = "Preserves native detour geometry and source crowd/landscape inputs"
)]
fn character_detour(
    query: SteeringQuery,
    p: [f32; 2],
    q: [f32; 2],
    point_w: f32,
    forward: [f32; 3],
    radius: f32,
    team: u8,
    characters: &[SteeringCharacter],
    lines: &[LandscapeLine],
) -> io::Result<([f32; 2], bool, f32)> {
    let delta = sub2(q, p);
    let length = dot2(delta, delta).sqrt();
    if length == 0.0 {
        return Ok((q, false, point_w));
    }
    let direction = unit2(delta)?;
    let perpendicular = [-direction[1], direction[0]];
    let search_distance = length.min(query.look_ahead);
    let eligible = |character: &SteeringCharacter| {
        character.actor != query.owner
            && Some(character.actor) != query.exclude_target
            && !character.effect
            && !character.sucking
            && (query.flags & 8 == 0 || team == 15 || character.team != team)
    };
    let in_distance = |character: &SteeringCharacter, distance: f32| {
        // SieveByDistance(...,false) clears both Y lanes and uses a strict
        // squared comparison (USA3B7224..7298).
        let dx = character.position[0] - query.position[0];
        let dz = character.position[2] - query.position[2];
        dx * dx + dz * dz < distance * distance
    };
    let mut sum = [0.0; 2];
    let mut minimum = f32::MAX;
    let mut count = 0u32;
    for character in characters
        .iter()
        .filter(|c| eligible(c) && in_distance(c, search_distance))
    {
        let offset = sub2([character.position[0], character.position[2]], p);
        let unit = unit2(offset)?;
        sum = add2(sum, unit);
        if dot2(direction, offset) < 0.0 {
            continue;
        }
        let distance = dot2(perpendicular, offset);
        let combined = character.radius + radius;
        if distance * distance <= combined * combined {
            count += 1;
            minimum = minimum.min(dot2(unit, offset));
        }
    }
    if count == 0 {
        return Ok((q, false, point_w));
    }
    // 3AB01C writes the plane's third lane to1 before scaling it; the
    // Normalize3 at3AB078..B0BC includes that lane, even though the final
    // output later takes only X/Z. Collapsing this to unit2 changes turns
    // and the length of the short landscape probe.
    let side_scale = -dot2(perpendicular, sum);
    let side = unit3([
        perpendicular[0] * side_scale,
        perpendicular[1] * side_scale,
        side_scale,
    ])?
    .map(|value| value * length);
    let weight = (2.0 - 2.0 * minimum / query.look_ahead).clamp(0.0, 1.0);
    finite(weight)?;
    let changed = unit3([
        delta[0] * (1.0 - weight) + side[0] * weight,
        delta[1] * (1.0 - weight) + side[1] * weight,
        side[2] * weight,
    ])?;
    let changed_direction = [changed[0], changed[1]];
    if short_line_crosses(query.position, changed_direction, lines)? {
        return Ok((q, true, point_w));
    }
    if weight >= f32::from_bits(0x3f66_6666) && count >= 2 {
        // 3AB364..3AB42C forms both half-planes from the retained homogeneous
        // direction and probe. The third lane is not a world-space height.
        let ahead = [
            changed[0],
            changed[1],
            -(dot2(changed_direction, p) + changed[2]),
        ];
        let probe = [
            p[0] + 100.0 * changed[0],
            p[1] + 100.0 * changed[1],
            1.0 + 100.0 * changed[2],
        ];
        let across = [
            p[1] * probe[2] - probe[1],
            probe[0] - p[0] * probe[2],
            p[0] * probe[1] - p[1] * probe[0],
        ];
        let norm = (across[0] * across[0] + across[1] * across[1]).sqrt();
        finite(norm)?;
        let across = if norm == 0.0 {
            [0.0; 3]
        } else {
            across.map(|value| value / norm)
        };
        let crowded = characters
            .iter()
            // SieveByDistance3AB448 further filters the SAME searcher;
            // 3B71B0..72DC cannot reintroduce a row from outside the first
            // min(goal distance, look-ahead) query.
            .filter(|c| eligible(c) && in_distance(c, search_distance) && in_distance(c, 100.0))
            .any(|character| {
                let at = [character.position[0], character.position[2]];
                let side = dot_plane(across, at);
                let combined = radius + character.radius;
                dot_plane(ahead, at) >= 0.0 && side * side <= combined * combined
            });
        if crowded {
            return Ok((
                add2(p, scale2(unit2([forward[0], forward[2]])?, length)),
                true,
                1.0,
            ));
        }
    }
    Ok((add2(p, scale2(changed_direction, length)), true, 1.0))
}

fn short_line_crosses(
    from: [f32; 3],
    direction: [f32; 2],
    lines: &[LandscapeLine],
) -> io::Result<bool> {
    Ok(find_cross_line_2d(
        from,
        [
            from[0] + 100.0 * direction[0],
            from[1],
            from[2] + 100.0 * direction[1],
        ],
        lines,
    )?
    .is_some())
}
fn validate_lines(lines: &[LandscapeLine]) -> io::Result<()> {
    if lines.len() > MAX_BATTLE_LINES
        || lines
            .iter()
            .any(|line| !line.start.into_iter().chain(line.end).all(f32::is_finite))
    {
        return Err(invalid("invalid battle landscape line snapshot"));
    }
    Ok(())
}
fn excluded_line(line: &LandscapeLine) -> bool {
    line.attribute
        .is_some_and(|a| a[1] & 0x80 != 0 || a[0] & 7 != 0)
}
fn plane(a: [f32; 2], b: [f32; 2]) -> [f32; 3] {
    [a[1] - b[1], b[0] - a[0], a[0] * b[1] - a[1] * b[0]]
}
fn dot_plane(plane: [f32; 3], p: [f32; 2]) -> f32 {
    plane[0] * p[0] + plane[1] * p[1] + plane[2]
}
fn dot2(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}
fn distance2(a: [f32; 2], b: [f32; 2]) -> f32 {
    let delta = sub2(a, b);
    dot2(delta, delta)
}
fn add2(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] + b[0], a[1] + b[1]]
}
fn sub2(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] - b[0], a[1] - b[1]]
}
fn scale2(a: [f32; 2], value: f32) -> [f32; 2] {
    a.map(|v| v * value)
}
#[track_caller]
fn unit2(a: [f32; 2]) -> io::Result<[f32; 2]> {
    let length = dot2(a, a).sqrt();
    if !length.is_finite() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "invalid battle steering direction: unit2 input={a:?} length={length:?} caller={}",
                std::panic::Location::caller(),
            ),
        ));
    }
    // Retail divides1 by the length then scales the vector with VU. The EE
    // divide overflow saturates: a zero vector remains zero, and must not be
    // replaced with an invented side when an obstacle is directly ahead.
    if length == 0.0 {
        return Ok(a);
    }
    Ok(a.map(|v| v / length))
}

#[track_caller]
fn unit3(a: [f32; 3]) -> io::Result<[f32; 3]> {
    let length = (dot2([a[0], a[1]], [a[0], a[1]]) + a[2] * a[2]).sqrt();
    if !length.is_finite() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "invalid battle steering direction: unit3 input={a:?} length={length:?} caller={}",
                std::panic::Location::caller(),
            ),
        ));
    }
    if length == 0.0 {
        return Ok(a);
    }
    Ok(a.map(|value| value / length))
}

/// USA IsCanWalk2D (0x3CD580): prepared GetHeight status and authored landscape
/// lines, with the native line attribute exclusions and strict endpoint test.
pub fn can_walk_2d(
    position: [f32; 3],
    collision: Option<WalkCollision>,
    floor: WalkFloorFacts,
    lines: &[LandscapeLine],
) -> io::Result<bool> {
    let Some(collision) = collision else {
        return Ok(true);
    };
    if floor.bad_height {
        return Ok(false);
    }
    if collision.flags & 4 == 0 {
        return Ok(true);
    }
    if floor.flags & 0x80 != 0 {
        return Ok(false);
    }
    if collision.radius <= 0.0 {
        return Ok(true);
    }
    if !finite3(position) || !collision.radius.is_finite() {
        return Err(invalid("invalid battle walkability query"));
    }
    let radius = collision.radius + 2.0;
    let radius_square = radius * radius;
    finite(radius_square)?;
    let p = [position[0], position[2]];
    for line in lines {
        if line
            .attribute
            .is_some_and(|a| a[1] & 0x80 != 0 || a[0] & 7 != 0)
        {
            continue;
        }
        if !line.start.into_iter().chain(line.end).all(f32::is_finite) {
            return Err(invalid("non-finite battle landscape line"));
        }
        let ab = [line.end[0] - line.start[0], line.end[1] - line.start[1]];
        let ap = [p[0] - line.start[0], p[1] - line.start[1]];
        let square = ab[0] * ab[0] + ab[1] * ab[1];
        finite(square)?;
        if square == 0.0 {
            continue;
        } // Native's zero normal yields no successful distance comparison.
        let perpendicular = (ap[0] * ab[1] - ap[1] * ab[0]) / square.sqrt();
        if perpendicular * perpendicular > radius_square {
            continue;
        }
        let projection = ap[0] * ab[0] + ap[1] * ab[1];
        let endpoint_a = ap[0] * ap[0] + ap[1] * ap[1];
        let bp = [p[0] - line.end[0], p[1] - line.end[1]];
        let endpoint_b = bp[0] * bp[0] + bp[1] * bp[1];
        if (projection >= 0.0 && projection <= square)
            || endpoint_a < radius_square
            || endpoint_b < radius_square
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn horizontal_square(a: [f32; 3], b: [f32; 3]) -> f32 {
    let x = a[0] - b[0];
    let z = a[2] - b[2];
    x * x + z * z
}
fn finite(value: f32) -> io::Result<()> {
    if value.is_finite() {
        Ok(())
    } else {
        Err(invalid("non-finite battle movement scalar"))
    }
}
fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
#[path = "../../tests/unit/combat/movement.rs"]
mod tests;
