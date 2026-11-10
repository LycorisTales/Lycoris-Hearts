//! Native movement requests (USA 0x3A9E60..0x3AA140).
//! These plugins choose Action.DoMove input. The existing character animation,
//! CharacterMove and FloorFollow owners apply root motion and collision.
use super::{
    character::fold_actor,
    control::{finite3, libm_turn_y, valid_sync},
};
use crate::actors::{ACTOR_SLOTS, ActorId};
use crate::{fall_control::ee, vu0};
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
                    // State_Run_MoveToDirection 3A89E4..3A8B44: the libm turn
                    // of +0x50 times (0, 0, 1, 0), `vmulx` by +0x78, `vadd`
                    // the own position.
                    let ahead = libm_turn_y([0.0, 0.0, 1.0], yaw);
                    destination = Some(std::array::from_fn(|axis| {
                        vu0::add(
                            vu0::mul(ahead[axis], self.avert_distance),
                            facts.position[axis],
                        )
                    }));
                }
                MovementRequest::Point { point, .. } => {
                    // State_Run_MoveToPoint 3A8C80..3A8D24: point - own on
                    // (x, z, 1), `c.lt.s` against +0x74 squared.
                    if ee::lt(
                        planar_square(planar_delta(point, facts.position)),
                        ee::mul(self.suitable_distance, self.suitable_distance),
                    ) {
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
                            let near = if physical {
                                // Area_Near 3A9918..3A99C4: VU0 `vsub` of the
                                // (x, z, 1) points, COP1 squares and `sqrt.s`:
                                // |aux - target point| (f7) - |aux - own point|,
                                // `c.lt.s` against +0x54.
                                let gap = ee::sub(
                                    ee::sqrt(planar_square(planar_delta(
                                        points.intersection,
                                        points.target_point,
                                    ))),
                                    ee::sqrt(planar_square(planar_delta(
                                        points.intersection,
                                        points.own_point,
                                    ))),
                                );
                                ee::lt(gap, attack.stop_range)
                            } else {
                                // Area_Far 3A95C4..3A961C: own - point, the
                                // squared length against +0x54 squared (no root).
                                ee::lt(
                                    planar_square(planar_delta(
                                        facts.position,
                                        points.target_point,
                                    )),
                                    ee::mul(attack.stop_range, attack.stop_range),
                                )
                            };
                            if near || query.special_stop(facts.owner, target)? {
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
                        } else if ee::lt(
                            // State_Run_MoveToChara 3A9110..3A91D0: target -
                            // own on (x, z, 1), against +0x74 squared.
                            planar_square(planar_delta(target_facts.position, facts.position)),
                            ee::mul(self.suitable_distance, self.suitable_distance),
                        ) {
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
                        libm_turn_y(steering.direction, angle)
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
            // MoveFly::AdjustHeight 3A7BD0: `sub.s` ground - +0x80; mode 2
            // sets Y; otherwise `sub.s` target - y, and mode 0 limits it to
            // `mul.s` +0x84 * gfSyncCount (`abs.s`, `c.lt.s`, `neg.s`).
            let floor = query.floor_height(facts.owner, facts.position)?;
            let desired_y = ee::sub(floor, self.flying_height);
            if self.height_mode == 2 {
                out.set_position = Some([facts.position[0], desired_y, facts.position[2]]);
            } else {
                let difference = ee::sub(desired_y, facts.position[1]);
                let step = ee::mul(self.height_speed, facts.sync);
                out.position_delta[1] = if self.height_mode != 0 || ee::lt(difference.abs(), step) {
                    difference
                } else if ee::lt(desired_y, facts.position[1]) {
                    ee::neg(step)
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
    // ActionStandard::DoMove 39AC14..39AC30: `mula.s` z*z, `madd.s` + x*x,
    // `c.le.s` 0 returns, `sqrt.s`; 39ACE8..39AD04 raises it to 0x3F333333.
    let square = ee::add(
        ee::mul(direction[2], direction[2]),
        ee::mul(direction[0], direction[0]),
    );
    if ee::le(square, 0.0) {
        return None;
    }
    let magnitude = ee::sqrt(square);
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
    // vt+0x188 is DoForward 39AD50 -> CBtlCharaMotionController::SetMove
    // 392D00: a non-zero bonus scales the rate by `div.s`(cvt.s.w(bonus +
    // 100), 100) and `mul.s` (392E50..392E70); a zero bonus leaves it.
    let mut rate = ee::max(magnitude, f32::from_bits(0x3f33_3333));
    if bonus != 0 {
        rate = ee::mul(rate, ee::div(ee::cvt_s_w(i32::from(bonus) + 100), 100.0));
    }
    Some(MoveMotion { variant, rate })
}

/// NotObstacleDirection 3AC0A0..3AC304, row 2 (+0x2B0) of the basis it hands
/// to _Landscape and _Character: the handler quaternion q (+0x30) applied as
/// conj(q) * (0, 0, w, 0) * q, where w is the model position's (+0x20) w
/// lane. conj is VU0 `vsub.xyz` from vf0 (the second product's q is
/// 0 - (0 - q.xyz)); each product is the inlined VU0 quaternion multiply.
#[must_use]
pub fn model_forward(quaternion: [f32; 4], position_w: f32) -> [f32; 3] {
    let conjugate = [
        vu0::sub(0.0, quaternion[0]),
        vu0::sub(0.0, quaternion[1]),
        vu0::sub(0.0, quaternion[2]),
        quaternion[3],
    ];
    let again = [
        vu0::sub(0.0, conjugate[0]),
        vu0::sub(0.0, conjugate[1]),
        vu0::sub(0.0, conjugate[2]),
        conjugate[3],
    ];
    let turned = vu0_quaternion_multiply(conjugate, [0.0, 0.0, position_w, 0.0]);
    let forward = vu0_quaternion_multiply(turned, again);
    [forward[0], forward[1], forward[2]]
}

/// 3AC124..3AC148: `vmul` a*b; xyz: `vopmula` (a.y b.z, a.z b.x, a.x b.y),
/// `vmaddaw` a * b.w, `vmaddaw` b * a.w, `vopmsub` minus (b.y a.z, b.z a.x,
/// b.x a.y); w: ((a.w b.w - a.z b.z) - a.y b.y) - a.x b.x through vf0.w = 1.
fn vu0_quaternion_multiply(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let products: [f32; 4] = std::array::from_fn(|lane| vu0::mul(a[lane], b[lane]));
    let lane = |i: usize, j: usize, k: usize| {
        let acc = vu0::mul(a[j], b[k]);
        let acc = vu0::madd(acc, a[i], b[3]);
        let acc = vu0::madd(acc, b[i], a[3]);
        vu0::msub(acc, b[j], a[k])
    };
    let w = vu0::mul(1.0, products[3]);
    let w = vu0::msub(w, 1.0, products[2]);
    let w = vu0::msub(w, 1.0, products[1]);
    [
        lane(0, 1, 2),
        lane(1, 2, 0),
        lane(2, 0, 1),
        vu0::msub(w, 1.0, products[0]),
    ]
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
    /// The iterator vertices' w lanes (RLF vertex word 3 + offset w 0,
    /// CLandscapeLineIterator::Next 1B66A0..1B66F8), start then end.
    #[serde(default)]
    pub w: [f32; 2],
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

/// USA CbtlLandscape::FindCrossLine2D 0x3CDAF0 on the (x, z, 1) points of
/// `from` (P) and `to` (Q): a zero `sqrt.s` length of P - Q (VU0 `vsub`, COP1
/// squares, `c.le.s 0`) finds nothing; the path line is the VU0 outer
/// product P x Q. Per line (attribute exclusions as the iterator loop
/// 3CDCB0..3CDCFC), the end sides `adda.s`/`madd.s` must multiply to <= 0,
/// the line S x E is dotted with P and Q through the VU0 matrix rows (a, b)
/// and `a * b` must be <= 0; every such line counts. The nearest one is the
/// largest `div.s` b / (b - a) above the running best (from 0xFF7FFFFF) with
/// a non-zero `(b - a)^2`; its point is the VU0 from * rev - to * (a / (b - a)).
/// A zero `b - a` still counts (it divides to +/-Fmax) and is never kept.
pub fn find_cross_line_2d(
    from: [f32; 3],
    to: [f32; 3],
    lines: &[LandscapeLine],
) -> io::Result<Option<LandscapeCross>> {
    Ok(cross_line_2d(from, to, lines)?.1)
}

/// FindCrossLine2D's return value (the crossing count, which the steering
/// callers test on its own: 3AB6E0, 3ABE0C, 3AB308) and its outputs.
fn cross_line_2d(
    from: [f32; 3],
    to: [f32; 3],
    lines: &[LandscapeLine],
) -> io::Result<(u32, Option<LandscapeCross>)> {
    validate_lines(lines)?;
    let p = [from[0], from[2], 1.0];
    let q = [to[0], to[2], 1.0];
    // 3CDB6C..3CDBC4.
    if ee::le(ee::sqrt(planar_square(homogeneous_delta(p, q))), 0.0) {
        return Ok((0, None));
    }
    // 3CDBE4..3CDBF4.
    let path = outer(p, q);
    let mut best = -f32::MAX;
    let mut nearest: Option<(f32, f32, LandscapeLine)> = None;
    let mut count = 0u32;
    for line in lines {
        if excluded_line(line) {
            continue;
        }
        let start = [line.start[0], line.start[1], 1.0];
        let end = [line.end[0], line.end[1], 1.0];
        // 3CDD64..3CDD8C.
        if !ee::le(ee::mul(side_cop1(path, start), side_cop1(path, end)), 0.0) {
            continue;
        }
        // 3CDD9C..3CDE54.
        let boundary = outer(start, end);
        let a = side_vu0(boundary, p);
        let b = side_vu0(boundary, q);
        if !ee::le(ee::mul(a, b), 0.0) {
            continue;
        }
        // 3CDE58..3CDF40.
        let divisor = ee::sub(b, a);
        let reverse = ee::div(b, divisor);
        if !ee::le(reverse, best) && !ee::le(ee::mul(divisor, divisor), 0.0) {
            best = reverse;
            nearest = Some((reverse, ee::div(a, divisor), *line));
        }
        count += 1;
    }
    Ok((
        count,
        nearest.map(|(reverse, forward, line)| LandscapeCross {
            count,
            line,
            point: std::array::from_fn(|axis| {
                vu0::sub(vu0::mul(from[axis], reverse), vu0::mul(to[axis], forward))
            }),
        }),
    ))
}

/// USA Move::SpecialStop 0x3AA500: the collision class with flag 8, exactly
/// one FindCrossLine2D crossing from the owner to the target, the (x, z, 1)
/// cross - owner square (`c.le.s`) within (`add.s` 10 + radius)^2, then the
/// unit of that delta and of the line normal (S x E with its third lane
/// cleared), each `div.s` 1 / `sqrt.s` and VU0 `vmulx`, and
/// `neg.s`(dot) not below 0x3F333333 (`c.lt.s`).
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
    let Some(cross) = find_cross_line_2d(from, to, lines)? else {
        return Ok(false);
    };
    if cross.count != 1 {
        return Ok(false);
    }
    // 3AA680..3AA72C.
    let delta = planar_delta(cross.point, from);
    let radius = ee::add(10.0, collision.radius);
    if !ee::le(planar_square(delta), ee::mul(radius, radius)) {
        return Ok(false);
    }
    // 3AA750..3AA8E8.
    let direction = planar_unit(delta);
    let line = outer(
        [cross.line.start[0], cross.line.start[1], 1.0],
        [cross.line.end[0], cross.line.end[1], 1.0],
    );
    let normal = planar_unit([line[0], line[1], 0.0]);
    let dot = ee::add(
        ee::mul(normal[2], direction[2]),
        ee::add(
            ee::mul(normal[0], direction[0]),
            ee::mul(normal[1], direction[1]),
        ),
    );
    Ok(!ee::lt(ee::neg(dot), f32::from_bits(0x3f33_3333)))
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

/// USA CBtlCharaPluginMove::NotObstacleDirection 0x3ABED0: the landscape
/// pass (NotObstacleDirection_Landscape 3AB650) on flags & 2, then the
/// character pass (the inlined Character body 3AAAF0) on flags & 1, then
/// 3AC430..3AC4E4: VU0 `vsub` next - position over four lanes (next's w is 0
/// after a landscape detour, else 1; the model position's w is taken as 1),
/// `div.s` 1 / `sqrt.s`(w*w + (z*z + (x*x + y*y))), VU0 `vmulx`, then VU0
/// `vmulx` by the magnitude (+0x5C). `forward` is the model's rotated axis
/// (3AC0A0..3AC304), prepared by its owner.
pub fn obstacle_direction(
    query: SteeringQuery,
    forward: [f32; 3],
    radius: f32,
    team: u8,
    characters: &[SteeringCharacter],
    lines: &[LandscapeLine],
) -> io::Result<Steering> {
    if characters.len() > ACTOR_SLOTS {
        return Err(invalid("invalid battle obstacle geometry"));
    }
    validate_lines(lines)?;
    let mut next = [query.destination[0], query.destination[2]];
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
            query, next, point_w, forward, radius, team, characters, lines,
        )?;
        next = point;
        point_w = w;
        if changed {
            detours |= 1;
        }
    }
    let delta = [
        vu0::sub(next[0], query.position[0]),
        vu0::sub(query.destination[1], query.position[1]),
        vu0::sub(next[1], query.position[2]),
        vu0::sub(point_w, 1.0),
    ];
    let square = ee::add(
        ee::mul(delta[3], delta[3]),
        ee::add(
            ee::mul(delta[2], delta[2]),
            ee::add(ee::mul(delta[0], delta[0]), ee::mul(delta[1], delta[1])),
        ),
    );
    let inverse = ee::div(1.0, ee::sqrt(square));
    let direction = [0, 1, 2].map(|lane| vu0::mul(vu0::mul(delta[lane], inverse), query.magnitude));
    Ok(Steering {
        direction,
        detour_count: detours,
    })
}

/// VU0 `vmulx` of every lane.
fn scale_vu0(v: [f32; 3], scale: f32) -> [f32; 3] {
    v.map(|lane| vu0::mul(lane, scale))
}
/// VU0 `vadd.xyzw`, `a + b`.
fn add_vu0(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        vu0::add(a[0], b[0]),
        vu0::add(a[1], b[1]),
        vu0::add(a[2], b[2]),
    ]
}
/// The `mul.s`, `mula`/`adda.s` x + y, `madd.s` + z dot: ((x*x') + (y*y')) +
/// (z*z').
fn madd_dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    ee::add(
        ee::add(ee::mul(a[0], b[0]), ee::mul(a[1], b[1])),
        ee::mul(a[2], b[2]),
    )
}
/// `div.s` 1 / `sqrt.s`(x*x + y*y) of the first two lanes, VU0 `vmulx` of all.
fn line_unit(v: [f32; 3]) -> [f32; 3] {
    let inverse = ee::div(
        1.0,
        ee::sqrt(ee::add(ee::mul(v[0], v[0]), ee::mul(v[1], v[1]))),
    );
    scale_vu0(v, inverse)
}
/// `c.lt.s` 0 -> 0, not `c.le.s` 1 -> 1.
fn clamp_unit(value: f32) -> f32 {
    let value = if ee::lt(value, 0.0) { 0.0 } else { value };
    if ee::le(value, 1.0) { value } else { 1.0 }
}

/// NotObstacleDirection_Landscape 3AB650 on the (x, z, 1) points P (own) and
/// Q (destination). Under two crossings (3AB6E0) the destination stays. Else:
/// the forward axis (x, z, 0) unit by `adda.s`/`madd.s` and `sqrt.s`; D = Q - P
/// and its `sqrt.s` length L; the crossed line's S x E normal (lane 3
/// cleared) unit; the line delta E - S projected on the forward unit
/// (COP1 dot, `vmulx`) and unit, times L; candidate = (normal * (0.5 *
/// look-ahead) + that) + cross point (VU0 `vadd`); weight `add.s` 2 +
/// `mul.s` -2 * (`div.s` |cross - P| / look-ahead), clamped to [0, 1];
/// blended = candidate * w + Q * (1 - w); next = unit(blended - P) * L + P.
/// Weight below 0x3F666666 keeps next (w lane 0); else the 100-unit probe
/// along unit(next - P) through FindCrossLine2D: any crossing keeps the
/// destination.
fn landscape_detour(
    from: [f32; 3],
    to: [f32; 3],
    forward: [f32; 3],
    look_ahead: f32,
    lines: &[LandscapeLine],
) -> io::Result<([f32; 2], bool, f32)> {
    let q2 = [to[0], to[2]];
    let (count, cross) = cross_line_2d(from, to, lines)?;
    if count < 2 {
        return Ok((q2, false, 1.0));
    }
    // Retail reads its cross outputs even when no crossing was kept (every
    // divisor zero); that stack is not initialised there. Not reached with a
    // kept crossing missing here: the destination stays.
    let Some(cross) = cross else {
        return Ok((q2, false, 1.0));
    };
    // 3AB6EC..3AB74C.
    let flat = [forward[0], forward[2], 0.0];
    let forward_unit = scale_vu0(flat, ee::div(1.0, ee::sqrt(madd_dot(flat, flat))));
    // 3AB750..3AB814.
    let p = [from[0], from[2], 1.0];
    let q = [to[0], to[2], 1.0];
    let d = homogeneous_delta(q, p);
    let length = ee::sqrt(planar_square(d));
    // 3AB818..3AB930.
    let start = [cross.line.start[0], cross.line.start[1], 1.0];
    let end = [cross.line.end[0], cross.line.end[1], 1.0];
    let line_delta = homogeneous_delta(end, start);
    let normal = outer(start, end);
    let normal = planar_unit([normal[0], normal[1], 0.0]);
    let c = [cross.point[0], cross.point[2], 1.0];
    // 3AB96C..3ABAD4.
    let projected = scale_vu0(line_delta, side_cop1(line_delta, forward_unit));
    let along = scale_vu0(planar_unit(projected), length);
    let offset = scale_vu0(normal, ee::mul(0.5, look_ahead));
    let candidate = add_vu0(add_vu0(offset, along), c);
    // 3ABAE8..3ABB90.
    let reach = ee::sqrt(planar_square(homogeneous_delta(c, p)));
    let weight = clamp_unit(ee::add(2.0, ee::mul(-2.0, ee::div(reach, look_ahead))));
    // 3ABB90..3ABCC4.
    let blended = add_vu0(
        scale_vu0(candidate, weight),
        scale_vu0(q, ee::sub(1.0, weight)),
    );
    let direction = planar_unit(homogeneous_delta(blended, p));
    let next = add_vu0(scale_vu0(direction, length), p);
    if ee::lt(weight, f32::from_bits(0x3f66_6666)) {
        return Ok(([next[0], next[1]], true, 0.0));
    }
    // 3ABCE8..3ABE0C.
    let probe = planar_unit(homogeneous_delta(next, p));
    let probe = add_vu0(scale_vu0(probe, 100.0), p);
    let (crossings, _) = cross_line_2d(from, [probe[0], to[1], probe[1]], lines)?;
    if crossings != 0 {
        return Ok((q2, true, 1.0));
    }
    Ok(([next[0], next[1]], true, 0.0))
}

/// The inlined NotObstacleDirection_Character (3AAAF0..3AB64C) on the (x, z,
/// 1) points P (own) and Q (the landscape result). D = Q - P, L = `sqrt.s`
/// |D|, D unit; the path line P x Q unit over x, y; the ahead plane (D unit,
/// -(D unit . P)). The searcher (other team on flags & 8, no effect, not the
/// owner, not the excluded target, no sucker, VU0 distance below min(L,
/// look-ahead) by `c.lt.s`) is walked in slot order: each member's unit
/// offset is summed, members behind the ahead plane skip, members whose
/// path-line side squared is within (other + own radius)^2 count and keep the
/// strictly least offset . unit. The side vector (path unit, lane 3 = 1)
/// times -(that . sum) is unit and times L; weight `add.s` 2 + (`div.s` -2 /
/// look-ahead) * least, clamped; changed = side * w + D * (1 - w), unit, times
/// L plus P. A crossing of the 100-unit probe keeps Q; weight below
/// 0x3F666666 or under two counted members takes changed; else
/// NotObstacleDirection_CharacterSub1 3AA930 on the searcher cut to 100 picks
/// the forward axis instead.
#[expect(
    clippy::too_many_arguments,
    reason = "Preserves native detour geometry and source crowd/landscape inputs"
)]
fn character_detour(
    query: SteeringQuery,
    next: [f32; 2],
    point_w: f32,
    forward: [f32; 3],
    radius: f32,
    team: u8,
    characters: &[SteeringCharacter],
    lines: &[LandscapeLine],
) -> io::Result<([f32; 2], bool, f32)> {
    // 3AAB78..3AAD1C.
    let p = [query.position[0], query.position[2], 1.0];
    let q = [next[0], next[1], 1.0];
    let d = homogeneous_delta(q, p);
    let length = ee::sqrt(planar_square(d));
    let d_unit = scale_vu0(d, ee::div(1.0, length));
    let path = line_unit(outer(p, q));
    let ahead = [d_unit[0], d_unit[1], ee::neg(side_cop1(d_unit, p))];
    let search = if ee::lt(length, query.look_ahead) {
        length
    } else {
        query.look_ahead
    };
    let eligible = |character: &SteeringCharacter| {
        character.actor != query.owner
            && Some(character.actor) != query.exclude_target
            && !character.effect
            && !character.sucking
            && (query.flags & 8 == 0 || team == 15 || character.team != team)
    };
    // SieveByDistance(d, false) 3B65F0/3B7170: VU0 squared length with Y
    // cleared against `mul.s` d * d, `c.lt.s`.
    let in_distance = |character: &SteeringCharacter, distance: f32| {
        let dx = vu0::sub(character.position[0], query.position[0]);
        let dz = vu0::sub(character.position[2], query.position[2]);
        ee::lt(vu0::length2([dx, 0.0, dz]), ee::mul(distance, distance))
    };
    // 3AAD8C..3AAFE4.
    let mut best = f32::MAX;
    let mut counted = 0u32;
    let mut hit = false;
    let mut sum = [0.0; 3];
    for character in characters
        .iter()
        .filter(|c| eligible(c) && in_distance(c, search))
    {
        let member = [character.position[0], character.position[2], 1.0];
        let offset = homogeneous_delta(member, p);
        let unit = planar_unit(offset);
        sum = add_vu0(sum, unit);
        if ee::lt(side_cop1(ahead, member), 0.0) {
            continue;
        }
        let side = madd_dot(path, member);
        let combined = ee::add(character.radius, radius);
        if !ee::le(ee::mul(side, side), ee::mul(combined, combined)) {
            continue;
        }
        hit = true;
        let distance = madd_dot(offset, unit);
        counted += 1;
        if ee::lt(distance, best) {
            best = distance;
        }
    }
    if !hit {
        return Ok((next, false, point_w));
    }
    // 3AAFF4..3AB25C.
    let lateral = [path[0], path[1], 1.0];
    let lateral = scale_vu0(lateral, ee::neg(side_cop1(lateral, sum)));
    let lateral = scale_vu0(planar_unit(lateral), length);
    let weight = clamp_unit(ee::add(2.0, ee::mul(ee::div(-2.0, query.look_ahead), best)));
    let changed = add_vu0(
        scale_vu0(lateral, weight),
        scale_vu0(d, ee::sub(1.0, weight)),
    );
    let changed = planar_unit(changed);
    let moved = add_vu0(scale_vu0(changed, length), p);
    // 3AB26C..3AB308.
    let probe = add_vu0(scale_vu0(changed, 100.0), p);
    let (crossings, _) = cross_line_2d(
        query.position,
        [probe[0], query.destination[1], probe[1]],
        lines,
    )?;
    if crossings != 0 {
        return Ok((next, true, point_w));
    }
    if ee::lt(weight, f32::from_bits(0x3f66_6666)) || counted < 2 {
        return Ok(([moved[0], moved[1]], true, 1.0));
    }
    // 3AB364..3AB464.
    let ahead = [changed[0], changed[1], ee::neg(side_cop1(changed, p))];
    let across = line_unit(outer(p, probe));
    let crowded = characters
        .iter()
        .filter(|c| eligible(c) && in_distance(c, search) && in_distance(c, 100.0))
        .any(|character| {
            // NotObstacleDirection_CharacterSub1 3AA9F8..3AAA8C.
            let member = [character.position[0], character.position[2], 1.0];
            if ee::lt(madd_dot(ahead, member), 0.0) {
                return false;
            }
            let side = madd_dot(across, member);
            let combined = ee::add(character.radius, radius);
            ee::le(ee::mul(side, side), ee::mul(combined, combined))
        });
    if crowded {
        // 3AB470..3AB530.
        let along = planar_unit([forward[0], forward[2], 0.0]);
        let point = add_vu0(scale_vu0(along, length), p);
        return Ok(([point[0], point[1]], true, 1.0));
    }
    Ok(([moved[0], moved[1]], true, 1.0))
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

/// USA CbtlLandscape::IsCanWalk2D 0x3CD580: prepared GetHeight status, then
/// per authored line (attribute exclusions as FindCrossLine2D) the line
/// S x E (VU0 outer product of the (x, z, 1) points) scaled by `div.s`
/// 1 / `sqrt.s`(x*x + y*y) (VU0 `vmulx`, all lanes), its distance to the
/// (x, z, 1) position squared against (`add.s` 2 + radius)^2 (`c.le.s`),
/// then blocked when the perpendicular through the position (normal with
/// lane 3 cleared, x position) splits S and E (`c.le.s` product 0) or either
/// endpoint square is below the radius square (`c.lt.s`). A zero-length
/// line has a zero normal: distance 0, both sides 0, so it blocks.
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
    // 3CD6A0..3CD6F8.
    if ee::le(collision.radius, 0.0) {
        return Ok(true);
    }
    let radius = ee::add(2.0, collision.radius);
    let radius_square = ee::mul(radius, radius);
    let p = [position[0], position[2], 1.0];
    for line in lines {
        if excluded_line(line) {
            continue;
        }
        let start = [line.start[0], line.start[1], 1.0];
        let end = [line.end[0], line.end[1], 1.0];
        // 3CD7C0..3CD880.
        let boundary = outer(start, end);
        let inverse = ee::div(
            1.0,
            ee::sqrt(ee::add(
                ee::mul(boundary[0], boundary[0]),
                ee::mul(boundary[1], boundary[1]),
            )),
        );
        let normal = boundary.map(|lane| vu0::mul(lane, inverse));
        let distance = side_cop1(normal, p);
        if !ee::le(ee::mul(distance, distance), radius_square) {
            continue;
        }
        // 3CD888..3CD958.
        let across = outer([normal[0], normal[1], 0.0], p);
        if ee::le(
            ee::mul(side_cop1(across, start), side_cop1(across, end)),
            0.0,
        ) {
            return Ok(false);
        }
        // 3CD960..3CDA3C.
        if ee::lt(planar_square(homogeneous_delta(p, start)), radius_square)
            || ee::lt(planar_square(homogeneous_delta(p, end)), radius_square)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// VU0 `vopmula.xyz ACC, a, b` then `vopmsub.xyz d, b, a`: a x b.
fn outer(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        vu0::msub(vu0::mul(a[1], b[2]), b[1], a[2]),
        vu0::msub(vu0::mul(a[2], b[0]), b[2], a[0]),
        vu0::msub(vu0::mul(a[0], b[1]), b[0], a[1]),
    ]
}
/// A COP1 plane dot as the landscape code forms it: (z*z') + ((x*x') +
/// (y*y')) (`mul.s` each, `add.s` x + y, then z + that).
fn side_cop1(plane: [f32; 3], point: [f32; 3]) -> f32 {
    ee::add(
        ee::mul(plane[2], point[2]),
        ee::add(ee::mul(plane[0], point[0]), ee::mul(plane[1], point[1])),
    )
}
/// FindCrossLine2D's VU0 matrix product lane (3CDE10..3CDE28): rows P/Q
/// x, y, 1 and a zeroed fourth row: `vmulax`, `vmadday`, `vmaddaz`, `vmaddw`.
fn side_vu0(plane: [f32; 3], point: [f32; 3]) -> f32 {
    let acc = vu0::madd(vu0::mul(point[0], plane[0]), point[1], plane[1]);
    vu0::madd(vu0::madd(acc, point[2], plane[2]), 0.0, 0.0)
}
/// VU0 `vsub.xyzw` of two (x, z, 1) points.
fn homogeneous_delta(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        vu0::sub(a[0], b[0]),
        vu0::sub(a[1], b[1]),
        vu0::sub(a[2], b[2]),
    ]
}
/// `div.s` 1 / `sqrt.s`([`planar_square`]), then VU0 `vmulx` of every lane.
fn planar_unit(v: [f32; 3]) -> [f32; 3] {
    let inverse = ee::div(1.0, ee::sqrt(planar_square(v)));
    v.map(|lane| vu0::mul(lane, inverse))
}

/// The Move states' (x, z, 1) points (x and z loaded with `lwc1`, the third
/// lane 1.0 from 0x3F2160..), subtracted with VU0 `vsub.xyzw`: `a - b`.
fn planar_delta(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        vu0::sub(a[0], b[0]),
        vu0::sub(a[2], b[2]),
        vu0::sub(1.0, 1.0),
    ]
}
/// Their COP1 square: `mul.s` y*y, x*x, z*z, `add.s` x*x + y*y, then
/// `add.s` z*z + that (3A9954..3A9964).
fn planar_square(delta: [f32; 3]) -> f32 {
    ee::add(
        ee::mul(delta[2], delta[2]),
        ee::add(ee::mul(delta[0], delta[0]), ee::mul(delta[1], delta[1])),
    )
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
