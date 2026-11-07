use crate::camera_runtime::PosePair;

pub const RAIL_TRANSITION_DEFAULT_FRAMES: f32 = 60.0;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RailTransition {
    outgoing: PosePair,
    outgoing_fov: f32,
    incoming_fov: f32,
    elapsed: f32,
    duration: f32,
}

/// The values one call to RailTransition::run writes this Run.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RailTransitionSample {
    pub pose: PosePair,
    pub fov: f32,

    pub finished: bool,
}

impl RailTransition {
    #[must_use]
    pub fn start(
        outgoing: PosePair,
        outgoing_fov: f32,
        incoming_fov: f32,
        duration: f32,
    ) -> Option<Self> {
        if duration == 0.0 {
            return None;
        }
        Some(Self {
            outgoing,
            outgoing_fov,
            incoming_fov,
            elapsed: 0.0,
            duration: if duration < 0.0 {
                RAIL_TRANSITION_DEFAULT_FRAMES
            } else {
                duration
            },
        })
    }

    #[must_use]
    pub fn elapsed(&self) -> f32 {
        self.elapsed
    }

    #[must_use]
    pub fn duration(&self) -> f32 {
        self.duration
    }

    /// Exact future-state lanes, including signed zero and presence in the
    /// enclosing rail owner. Never fold pointer or diagnostic identities.
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        for value in self
            .outgoing
            .camera
            .into_iter()
            .chain(self.outgoing.target)
            .chain([
                self.outgoing_fov,
                self.incoming_fov,
                self.elapsed,
                self.duration,
            ])
        {
            word(value.to_bits());
        }
    }

    #[must_use]
    pub fn run(&mut self, incoming: PosePair, sync_count: f32) -> RailTransitionSample {
        let phase = (self.elapsed / self.duration).clamp(0.0, 1.0);
        let blend = smoothstep(phase);
        let pose = PosePair {
            camera: lerp3(self.outgoing.camera, incoming.camera, blend),
            target: lerp3(self.outgoing.target, incoming.target, blend),
        };
        let fov_blend = smoothstep(blend);
        let fov = self.outgoing_fov + (self.incoming_fov - self.outgoing_fov) * fov_blend;
        self.elapsed += sync_count;
        RailTransitionSample {
            pose,
            fov,
            finished: self.duration <= self.elapsed,
        }
    }
}

fn smoothstep(value: f32) -> f32 {
    value * value * (3.0 - 2.0 * value)
}

fn lerp3(from: [f32; 3], to: [f32; 3], coefficient: f32) -> [f32; 3] {
    std::array::from_fn(|lane| from[lane] + (to[lane] - from[lane]) * coefficient)
}

pub const RAIL_CAMERA_LIMIT: usize = 0x32;

pub const RAIL_CLOSED_EPSILON: f32 = f32::from_bits(0x3C23_D70A);

pub const RAIL_SPAN_EPSILON: f32 = f32::from_bits(0x3DA3_D70A);

pub const RAIL_GAP_EPSILON: f32 = f32::from_bits(0x3ECC_CCCD);

pub const RAIL_SUBDIVISIONS: usize = 9;

pub const RAIL_SLOTS: usize = RAIL_SUBDIVISIONS + 1;

pub const RAIL_DISTANCE_SEED: f32 = f32::from_bits(0x7F7F_FFFF);

pub const RAIL_MAX_ROUNDS: u32 = 64;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RailControlPoint {
    pub position: [f32; 3],
    pub frame: f32,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RailCameraFacts {
    pub index: u8,
    /// `[rail+0x28]`, `[rail+0x30]`: the control points of the **target**
    /// node's position channel, in key order.
    pub points: Vec<RailControlPoint>,

    pub target_rest: [f32; 3],

    pub camera_rest: [f32; 3],

    pub camera_animated: bool,
    /// `[rail+0x24] != 0`: the target node has a SAF controller.
    pub target_animated: bool,
}

impl RailCameraFacts {
    #[must_use]
    pub fn closed(&self) -> bool {
        let (Some(first), Some(last)) = (self.points.first(), self.points.last()) else {
            return false;
        };
        (0..3).all(|lane| (first.position[lane] - last.position[lane]).abs() < RAIL_CLOSED_EPSILON)
    }

    #[must_use]
    pub fn degenerate(&self) -> bool {
        self.points.len() < 2
    }
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct RailTable {
    pub cameras: Vec<RailCameraFacts>,
}

impl RailTable {
    #[must_use]
    pub fn armable(&self) -> bool {
        !self.cameras.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RailSolve {
    /// Index into [`RailTable::cameras`] of `[this+0x10]`, the winning rail.
    pub camera: usize,

    pub index: u8,

    pub frame: f32,
    /// `[this+0x08]`, the winning distance.
    pub distance: f32,
    /// Refinement rounds the winning camera used.
    pub rounds: u32,
    /// [`RAIL_MAX_ROUNDS`] was reached: the answer is the last bracket's, not a
    /// converged one.
    pub rounds_exhausted: bool,
}

#[must_use]
pub fn rail_distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    let d: [f32; 3] = std::array::from_fn(|lane| a[lane] - b[lane]);
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
}

#[must_use]
pub fn get_near_cp(points: &[RailControlPoint], player: [f32; 3]) -> usize {
    let mut best = RAIL_DISTANCE_SEED;
    let mut index = 0usize;
    for (slot, point) in points.iter().enumerate() {
        let distance = rail_distance(point.position, player);
        if distance < best {
            best = distance;
            index = slot;
        }
    }
    index
}

#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct RailSlot {
    position: [f32; 3],
    frame: f32,
    distance: f32,
}

/// One camera's answer out of the refinement loop.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RailCameraSolve {
    pub frame: f32,
    pub distance: f32,
    pub rounds: u32,
    pub rounds_exhausted: bool,
}

pub fn solve_camera<F>(
    facts: &RailCameraFacts,
    player: [f32; 3],
    mut sample: F,
) -> Option<RailCameraSolve>
where
    F: FnMut(f32) -> Option<[f32; 3]>,
{
    if facts.degenerate() {
        return Some(RailCameraSolve {
            frame: 0.0,
            distance: rail_distance(facts.target_rest, player),
            rounds: 0,
            rounds_exhausted: false,
        });
    }
    let points = &facts.points;
    let count = points.len();
    let last = count - 1;
    let near = get_near_cp(points, player);

    let seam = facts.closed() && (near == 0 || near == last);
    let near = if seam && near == last { 0 } else { near };
    let mut low = if near == 0 {
        if seam { points[count - 2] } else { points[0] }
    } else {
        points[near - 1]
    };
    let mut high = if near == last {
        points[near]
    } else {
        points[near + 1]
    };
    let last_frame = points[last].frame;

    let mut slots = [RailSlot::default(); RAIL_SLOTS];
    let mut rounds = 0u32;
    loop {
        let span = if low.frame < high.frame {
            high.frame - low.frame
        } else {
            high.frame + (last_frame - low.frame)
        };
        slots[0] = RailSlot {
            position: low.position,
            frame: low.frame,
            distance: 0.0,
        };
        for (step, slot) in slots.iter_mut().enumerate().take(RAIL_SUBDIVISIONS).skip(1) {
            let mut frame = low.frame + span * (step as f32) / (RAIL_SUBDIVISIONS as f32);
            if last_frame <= frame {
                frame -= last_frame;
            }
            let position = sample(frame)?;
            *slot = RailSlot {
                position,
                frame,
                distance: 0.0,
            };
        }
        slots[RAIL_SLOTS - 1] = RailSlot {
            position: high.position,
            frame: high.frame,
            distance: 0.0,
        };

        for slot in slots.iter_mut() {
            slot.distance = rail_distance(slot.position, player);
        }
        let mut best = 0usize;
        for (index, slot) in slots.iter().enumerate() {
            if slot.distance < slots[best].distance {
                best = index;
            }
        }
        let winner = slots[best];

        let next_low = slots[best.saturating_sub(1)];
        let next_high = slots[if best == RAIL_SLOTS - 1 {
            best
        } else {
            best + 1
        }];
        low = RailControlPoint {
            position: next_low.position,
            frame: next_low.frame,
        };
        high = RailControlPoint {
            position: next_high.position,
            frame: next_high.frame,
        };
        rounds += 1;

        let converged = span < RAIL_SPAN_EPSILON
            && rail_distance(low.position, high.position) < RAIL_GAP_EPSILON;
        if converged || rounds >= RAIL_MAX_ROUNDS {
            return Some(RailCameraSolve {
                frame: winner.frame,
                distance: winner.distance,
                rounds,
                rounds_exhausted: !converged,
            });
        }
    }
}

pub fn calcu_frame<F>(
    table: &RailTable,
    player: [f32; 3],
    forced: Option<usize>,
    mut sample: F,
) -> Option<RailSolve>
where
    F: FnMut(usize, f32) -> Option<[f32; 3]>,
{
    let mut best: Option<RailSolve> = None;
    let mut best_distance = RAIL_DISTANCE_SEED;
    let limit = table.cameras.len().min(RAIL_CAMERA_LIMIT);
    let slots: Vec<usize> = match forced {
        Some(index) if index < limit => vec![index],
        Some(_) => Vec::new(),
        None => (0..limit).collect(),
    };
    for slot in slots {
        let facts = &table.cameras[slot];
        let Some(answer) = solve_camera(facts, player, |frame| sample(slot, frame)) else {
            continue;
        };

        if answer.distance < best_distance {
            best_distance = answer.distance;
            best = Some(RailSolve {
                camera: slot,
                index: facts.index,
                frame: answer.frame,
                distance: answer.distance,
                rounds: answer.rounds,
                rounds_exhausted: answer.rounds_exhausted,
            });
        }
    }
    best
}

#[must_use]
pub fn rail_pose(facts: &RailCameraFacts, animated: Option<PosePair>) -> PosePair {
    let sampled = animated.unwrap_or(PosePair {
        camera: facts.camera_rest,
        target: facts.target_rest,
    });
    PosePair {
        camera: if facts.camera_animated {
            sampled.camera
        } else {
            facts.camera_rest
        },
        target: if facts.target_animated {
            sampled.target
        } else {
            facts.target_rest
        },
    }
}
