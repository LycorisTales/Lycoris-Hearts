//! Posed authored RTA hit geometry and the shortest-distance point query.
//! Preparation captures live SAF volume words and both hierarchy matrices.
//! Queries thereafter own their inputs and perform no source reads.
use super::{EventAssets, World};
use crate::{
    actors::{ACTOR_SLOTS, ActorId},
    animation_precreate::collision::CollisionNode,
    combat::collision::HitGeometry,
    dynamics::{HierarchyCopy, Matrix, Skeleton},
    placement::{Attachment, Posture},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
};

const NODE_BUDGET: usize = 65_536;
const VOLUME_BUDGET: usize = 65_536;
const ITERATOR_DEPTH: usize = 32;
const WALK_BUDGET: usize = 1_048_576;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PosedCollisionNode {
    pub source: CollisionNode,
    /// The hierarchy matrix before its pivot, used by the intersection tests.
    pub matrix: Option<Matrix>,
    /// The pivoted hierarchy matrix, used by the volume iterator and shortest-point helper.
    pub volume_matrix: Option<Matrix>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ActorHitGeometry {
    pub actor: ActorId,
    pub position: [f32; 3],
    pub attribute: Option<u32>,
    pub attack_angle: f32,
    pub collision_present: bool,
    pub character_bone_parent: bool,
    pub handler_present: bool,
    pub nodes: Vec<PosedCollisionNode>,
    pub volumes: Vec<[u32; 8]>,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ShortestCollisionPoint {
    pub point: [f32; 3],
    /// The auxiliary reference point, written only when a volume is selected.
    pub reference: Option<[f32; 3]>,
}

/// Every value an unattached handler's hit root is made from: its world
/// matrix inputs and the stored runtime-root scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HitRootKey {
    world: [u32; 10],
    scale: Option<[u32; 3]>,
}

#[derive(Debug, Clone, Copy)]
struct HitNodeMemo {
    name: [u8; 16],
    matrix: Option<Matrix>,
    volume_matrix: Option<Matrix>,
}

/// One actor's last posed hit hierarchy. The root is reused only for the same
/// root inputs, the node matrices only for the same names over a posed graph
/// whose hierarchy is bit-identical to the one they were read from.
#[derive(Debug, Clone)]
pub(crate) struct HitPoseMemo {
    actor: ActorId,
    root_key: Option<HitRootKey>,
    root: Matrix,
    names: Vec<[u8; crate::animation_driver::TRACK_NAME_BYTES]>,
    hierarchy: HierarchyCopy,
    nodes: Vec<HitNodeMemo>,
}

impl HitPoseMemo {
    fn reusable(&self, graph: &super::AttachNodeGraph, layout: &[CollisionNode]) -> bool {
        self.nodes.len() == layout.len()
            && self
                .nodes
                .iter()
                .zip(layout)
                .all(|(memo, node)| memo.name == node.name)
            && self.names == graph.names
            && graph
                .skeleton
                .as_deref()
                .is_some_and(|skeleton| skeleton.same_hierarchy(&self.hierarchy))
    }
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BattleHitGeometry {
    actors: BTreeMap<ActorId, ActorHitGeometry>,
}

impl BattleHitGeometry {
    pub fn from_actors(actors: impl IntoIterator<Item = ActorHitGeometry>) -> io::Result<Self> {
        let mut result = Self::default();
        let mut nodes = 0usize;
        let mut volumes = 0usize;
        for actor in actors {
            if result.actors.len() >= ACTOR_SLOTS {
                return Err(invalid("battle geometry actor budget exceeded"));
            }
            nodes = nodes
                .checked_add(actor.nodes.len())
                .ok_or_else(|| invalid("battle geometry node count overflow"))?;
            volumes = volumes
                .checked_add(actor.volumes.len())
                .ok_or_else(|| invalid("battle geometry volume count overflow"))?;
            if nodes > NODE_BUDGET || volumes > VOLUME_BUDGET {
                return Err(invalid("battle geometry aggregate budget exceeded"));
            }
            actor.validate()?;
            if result.actors.insert(actor.actor, actor).is_some() {
                return Err(invalid("duplicate actor in battle geometry snapshot"));
            }
        }
        let largest = result
            .actors
            .values()
            .map(ActorHitGeometry::intersection_cost)
            .max()
            .unwrap_or(0);
        if largest.saturating_mul(largest) > WALK_BUDGET {
            return Err(invalid("battle geometry collision pair budget exceeded"));
        }
        Ok(result)
    }

    pub fn actor(&self, actor: ActorId) -> Option<&ActorHitGeometry> {
        self.actors.get(&actor)
    }

    pub fn attack_centre(&self, actor: ActorId, channel: u8) -> Option<[f32; 3]> {
        let actor = self.actor(actor)?;
        if !actor.handler_present {
            return None;
        }
        let mut found = None;
        actor.walk_volumes(None, |node, volume| {
            if node.source.broad_channel == channel {
                if let Some(matrix) = node.volume_matrix {
                    found = Some(xyz(transform(&matrix, volume.centre())));
                }
                return false;
            }
            true
        });
        found
    }

    pub fn shortest(&self, actor: ActorId, query: [f32; 3], mask: u32) -> ShortestCollisionPoint {
        self.actor(actor).map_or(
            ShortestCollisionPoint {
                point: [0.0; 3],
                reference: None,
            },
            |actor| actor.shortest(query, mask),
        )
    }

    /// The first of `shapes` that touches one of `victim`'s hurt volumes: a
    /// sphere volume stands as a sphere, a box as its point nearest the
    /// shape's centre. Answers that shape's centre.
    pub fn kh2_touch(
        &self,
        victim: ActorId,
        shapes: &[crate::combat::kh2_combo::Placed],
    ) -> Option<[f32; 3]> {
        self.kh2_touch_on(victim, shapes, 0x20)
            .map(|(centre, _)| centre)
    }

    /// The first of `shapes` that touches one of `attacker`'s live attack
    /// volumes (the channels its attack attribute opens; `use_y` as its
    /// collision tests). Answers that shape's centre and the touched
    /// volume's centre.
    pub fn kh2_attack_touch(
        &self,
        attacker: ActorId,
        use_y: bool,
        shapes: &[crate::combat::kh2_combo::Placed],
    ) -> Option<([f32; 3], [f32; 3])> {
        let actor = self.actor(attacker)?;
        let mask = active_channels(0x0c, actor.attribute, !use_y);
        if mask == 0 {
            return None;
        }
        self.kh2_touch_on(attacker, shapes, mask)
    }

    /// [`Self::kh2_touch`] against `actor`'s volumes on channels `mask`;
    /// also answers the touched volume's centre.
    fn kh2_touch_on(
        &self,
        actor: ActorId,
        shapes: &[crate::combat::kh2_combo::Placed],
        mask: u32,
    ) -> Option<([f32; 3], [f32; 3])> {
        use crate::combat::kh2_combo::{Placed, touches};
        let actor = self.actor(actor)?;
        if !actor.handler_present {
            return None;
        }
        let mut found = None;
        actor.walk_volumes(Some(mask), |node, volume| {
            if volume.disabled() || u32::from(node.source.volume_channel) & mask == 0 {
                return true;
            }
            let (Some(matrix), Some(volume_matrix)) = (node.matrix, node.volume_matrix) else {
                return true;
            };
            let centre = xyz(transform(&matrix, volume.centre()));
            for shape in shapes {
                let target = if volume.kind() == 1 {
                    Placed::sphere(
                        centre,
                        crate::vu0::mul(volume.radius(), matrix_scale(&volume_matrix)),
                    )
                } else {
                    Placed::sphere(nearest_in_box(shape.centre, volume, &matrix), 0.0)
                };
                if touches(&target, shape) {
                    found = Some((shape.centre, centre));
                    return false;
                }
            }
            true
        });
        found
    }

    pub fn retained_bytes(&self) -> usize {
        self.actors
            .values()
            .map(|actor| {
                std::mem::size_of::<ActorHitGeometry>()
                    + actor.nodes.capacity() * std::mem::size_of::<PosedCollisionNode>()
                    + actor.volumes.capacity() * std::mem::size_of::<[u32; 8]>()
            })
            .sum()
    }

    #[expect(
        clippy::neg_cmp_op_on_partial_ord,
        reason = "Native SieveByCollisionUseY accepts the unordered result of its less-than test."
    )]
    fn intersection(
        &self,
        source: ActorId,
        victim: ActorId,
        use_y: bool,
        source_mask: u32,
        victim_mask: u32,
    ) -> bool {
        let (Some(source), Some(victim)) = (self.actor(source), self.actor(victim)) else {
            return false;
        };
        if !source.handler_present
            || !victim.handler_present
            || source.nodes.is_empty()
            || victim.nodes.is_empty()
        {
            return false;
        }
        let source_mask = active_channels(source_mask, source.attribute, !use_y);
        let victim_mask = active_channels(victim_mask, victim.attribute, !use_y);
        let Some((first, second)) = intersect_nodes(source, victim, source_mask, victim_mask)
        else {
            return false;
        };
        if !use_y {
            return true;
        }
        // The Y sieve uses the FIRST intersected hierarchy pair. It compares
        // source model Z with the node-origin direction projected XZ.
        let (Some(first), Some(second)) = (
            source.nodes[first].volume_matrix,
            victim.nodes[second].volume_matrix,
        ) else {
            return false;
        };
        let forward = normalize4([first[0][2], 0.0, first[2][2], 0.0]);
        let direction = normalize4([
            second[0][3] - first[0][3],
            0.0,
            second[2][3] - first[2][3],
            0.0,
        ]);
        let cosine = dot4(forward, direction);
        // EE division saturates when an XZ length is zero; the corresponding
        // normalized vector remains zero. No arbitrary facing is inserted.
        !(cosine < (source.attack_angle * 0.5).cos())
    }
}

impl HitGeometry for BattleHitGeometry {
    fn overlaps(
        &mut self,
        source: ActorId,
        victim: ActorId,
        use_y: bool,
        attack_mask: u32,
        hurt_mask: u32,
    ) -> bool {
        self.intersection(source, victim, use_y, attack_mask, hurt_mask)
    }
    fn shortest_point(&mut self, victim: ActorId, centre: [f32; 3], hurt_mask: u32) -> [f32; 3] {
        self.shortest(victim, centre, hurt_mask).point
    }
}

impl ActorHitGeometry {
    fn validate(&self) -> io::Result<()> {
        if self.nodes.len() > NODE_BUDGET || self.volumes.len() > VOLUME_BUDGET {
            return Err(invalid("battle geometry actor resource budget exceeded"));
        }
        if !self.position.iter().all(|v| v.is_finite()) || !self.attack_angle.is_finite() {
            return Err(invalid("non-finite battle geometry actor facts"));
        }
        let mut structural_cost = self.nodes.len();
        for node in &self.nodes {
            if !node
                .source
                .sphere_words
                .map(f32::from_bits)
                .iter()
                .all(|v| v.is_finite())
            {
                return Err(invalid("non-finite RTA local sphere"));
            }
            for matrix in [node.matrix, node.volume_matrix].into_iter().flatten() {
                if !matrix.iter().flatten().all(|v| v.is_finite()) {
                    return Err(invalid("non-finite posed RTA matrix"));
                }
            }
            if let Some(child) = node.source.child_index {
                structural_cost = structural_cost.saturating_add(self.child_list(child)?.len());
            }
            if node.source.volume_index < -1 {
                return Err(invalid("RTA negative volume index"));
            }
            if node.source.volume_index >= 0 {
                structural_cost = structural_cost.saturating_add(volume_count(
                    self.volume_list(node.source.volume_index as usize)?,
                ));
            }
            if structural_cost > WALK_BUDGET {
                return Err(invalid("RTA structural reference budget exceeded"));
            }
        }
        for volume in &self.volumes {
            for index in [0, 1, 2, 4, 5, 6, 7] {
                if !f32::from_bits(volume[index]).is_finite() {
                    return Err(invalid("non-finite live RTA volume"));
                }
            }
        }
        if self.nodes.is_empty() {
            return Ok(());
        }
        // The iterator keeps 32 ancestors. A cycle cannot masquerade as a
        // long child walk; aliases without a cycle remain valid.
        let mut stack = vec![(0usize, Vec::<usize>::new())];
        let mut visits = 0usize;
        while let Some((index, mut ancestors)) = stack.pop() {
            visits += 1;
            if visits > WALK_BUDGET {
                return Err(invalid("RTA hierarchy walk budget exceeded"));
            }
            if ancestors.contains(&index) {
                return Err(invalid("cyclic RTA child hierarchy"));
            }
            if ancestors.len() > ITERATOR_DEPTH {
                return Err(invalid("RTA iterator ancestor budget exceeded"));
            }
            if self.nodes[index].source.volume_index >= 0 {
                visits +=
                    volume_count(self.volume_list(self.nodes[index].source.volume_index as usize)?);
                if visits > WALK_BUDGET {
                    return Err(invalid("RTA volume walk budget exceeded"));
                }
            }
            ancestors.push(index);
            if let Some(child) = self.nodes[index].source.child_index {
                for index in self.child_list(child)?.into_iter().rev() {
                    stack.push((index, ancestors.clone()));
                }
            }
        }
        Ok(())
    }

    /// One immutable node pair is evaluated at most once. Include its authored
    /// volume references so repeated lists cannot hide unbounded narrow work.
    fn intersection_cost(&self) -> usize {
        self.nodes.iter().fold(self.nodes.len(), |cost, node| {
            cost.saturating_add(if node.source.volume_index < 0 {
                0
            } else {
                self.volume_list(node.source.volume_index as usize)
                    .map_or(0, volume_count)
            })
        })
    }

    fn child_list(&self, start: usize) -> io::Result<Vec<usize>> {
        let mut children = Vec::new();
        for index in start..self.nodes.len() {
            children.push(index);
            if self.nodes[index].source.last_sibling {
                return Ok(children);
            }
        }
        Err(invalid("RTA child list lacks a bounded last sibling"))
    }

    fn volume_list(&self, start: usize) -> io::Result<std::ops::RangeInclusive<usize>> {
        for index in start..self.volumes.len() {
            if self.volumes[index][3] as u8 & 0x20 != 0 {
                return Ok(start..=index);
            }
        }
        Err(invalid("RTA volume list lacks a bounded final record"))
    }

    /// The volume iterator visits a node's volume list before children. A
    /// rejected +8 at the FIRST volume skips the current list; iterator state 3
    /// still walks children. Disabled volumes remain visible to this iterator
    /// (the shortest-point query does not test tag bit 4).
    fn walk_volumes(
        &self,
        mask: Option<u32>,
        mut visit: impl FnMut(&PosedCollisionNode, Volume) -> bool,
    ) {
        if self.nodes.is_empty() {
            return;
        }
        let mut stack = vec![0usize];
        let mut budget = WALK_BUDGET;
        while let Some(index) = stack.pop() {
            if budget == 0 {
                break;
            }
            budget -= 1;
            let node = &self.nodes[index];
            if node.source.volume_index >= 0
                && mask.is_none_or(|mask| mask & u32::from(node.source.broad_channel) != 0)
                && let Ok(range) = self.volume_list(node.source.volume_index as usize)
            {
                for index in range {
                    if !visit(node, Volume(self.volumes[index])) {
                        return;
                    }
                }
            }
            if let Some(child) = node.source.child_index
                && let Ok(children) = self.child_list(child)
            {
                stack.extend(children.into_iter().rev());
            }
        }
    }

    fn shortest(&self, query: [f32; 3], mask: u32) -> ShortestCollisionPoint {
        let mut result = ShortestCollisionPoint {
            point: self.position,
            reference: None,
        };
        if !self.handler_present {
            return result;
        }
        let query = homogeneous(query);
        let mut best = dot4(
            sub4(query, homogeneous(self.position)),
            sub4(query, homogeneous(self.position)),
        );
        let mut first = true;
        self.walk_volumes(Some(mask), |node, volume| {
            let Some(matrix) = node.volume_matrix else {
                return true;
            };
            let centre = transform(&matrix, volume.centre());
            let point = if volume.kind() == 1 {
                add4(
                    centre,
                    scale4(normalize4(sub4(query, centre)), volume.radius()),
                )
            } else {
                shortest_box(query, centre, volume, &matrix)
            };
            let delta = sub4(query, point);
            let distance = dot4(delta, delta);
            if first || distance < best {
                first = false;
                best = distance;
                result = ShortestCollisionPoint {
                    point: xyz(point),
                    reference: Some(xyz(centre)),
                };
            }
            true
        });
        result
    }
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
struct Volume([u32; 8]);

fn volume_count(range: std::ops::RangeInclusive<usize>) -> usize {
    range.end() - range.start() + 1
}
impl Volume {
    fn kind(self) -> u8 {
        self.0[3] as u8 & 0xf
    }
    fn disabled(self) -> bool {
        self.0[3] as u8 & 0x10 != 0
    }
    fn centre(self) -> [f32; 4] {
        [
            f32::from_bits(self.0[4]),
            f32::from_bits(self.0[5]),
            f32::from_bits(self.0[6]),
            1.0,
        ]
    }
    fn extent(self) -> [f32; 3] {
        [self.0[0], self.0[1], self.0[2]].map(f32::from_bits)
    }
    fn radius(self) -> f32 {
        f32::from_bits(self.0[7])
    }
}

fn active_channels(mut mask: u32, attribute: Option<u32>, sphere_channel: bool) -> u32 {
    if let Some(attribute) = attribute {
        if attribute & 0x0040_0000 == 0 {
            mask &= !4;
        }
        if attribute & 0x0080_0000 == 0 {
            mask &= !8;
        }
        if sphere_channel && attribute & 0x0001_0000 == 0 {
            mask &= !0x20;
        }
    }
    mask
}

fn intersect_nodes(
    source: &ActorHitGeometry,
    victim: &ActorHitGeometry,
    source_mask: u32,
    victim_mask: u32,
) -> Option<(usize, usize)> {
    // Iterative equivalent of the ordered recursion. The both-child case
    // visits (source, destination children) before (source children, destination).
    let mut stack = vec![(0usize, 0usize)];
    let mut visited = BTreeSet::new();
    while let Some((s, d)) = stack.pop() {
        // Alias paths can revisit a failed immutable pair. Skipping a pair
        // already examined preserves first-hit ordering and bounds work by
        // the constructor's node-pair budget without truncating valid walks.
        if !visited.insert((s, d)) {
            continue;
        }
        let (first, second) = (&source.nodes[s], &victim.nodes[d]);
        if u32::from(first.source.volume_channel) & source_mask == 0
            || u32::from(second.source.volume_channel) & victim_mask == 0
        {
            continue;
        }
        let (Some(sm), Some(dm), Some(sv), Some(dv)) = (
            first.matrix,
            second.matrix,
            first.volume_matrix,
            second.volume_matrix,
        ) else {
            continue;
        };
        let (ss, ds) = (matrix_scale(&sv), matrix_scale(&dv));
        let sb = first.source.sphere_words.map(f32::from_bits);
        let db = second.source.sphere_words.map(f32::from_bits);
        let centre_s = xyz(transform(&sm, homogeneous([sb[0], sb[1], sb[2]])));
        let centre_d = xyz(transform(&dm, homogeneous([db[0], db[1], db[2]])));
        // Radius * node scale (`vmulx.w` / `vmuly.w`).
        if !sphere_intersects(
            centre_s,
            crate::vu0::mul(sb[3], ss),
            centre_d,
            crate::vu0::mul(db[3], ds),
        ) {
            continue;
        }
        if first.source.volume_index >= 0 && second.source.volume_index >= 0 {
            // The walk returns immediately when either node's volume-channel
            // gate fails here, including that pair's descendants.
            if u32::from(first.source.broad_channel) & source_mask == 0
                || u32::from(second.source.broad_channel) & victim_mask == 0
            {
                continue;
            }
            if let (Ok(sl), Ok(dl)) = (
                source.volume_list(first.source.volume_index as usize),
                victim.volume_list(second.source.volume_index as usize),
            ) {
                for si in sl {
                    for di in dl.clone() {
                        if volume_intersects(
                            Volume(source.volumes[si]),
                            Volume(victim.volumes[di]),
                            &sm,
                            &dm,
                            ss,
                            ds,
                        ) {
                            return Some((s, d));
                        }
                    }
                }
            }
        }
        if let Some(child) = first.source.child_index
            && let Ok(children) = source.child_list(child)
        {
            stack.extend(children.into_iter().rev().map(|child| (child, d)));
        }
        if let Some(child) = second.source.child_index
            && let Ok(children) = victim.child_list(child)
        {
            stack.extend(children.into_iter().rev().map(|child| (s, child)));
        }
    }
    None
}

fn volume_intersects(
    source: Volume,
    victim: Volume,
    sm: &Matrix,
    dm: &Matrix,
    ss: f32,
    ds: f32,
) -> bool {
    if source.disabled() || victim.disabled() {
        return false;
    }
    let sc = xyz(transform(sm, source.centre()));
    let dc = xyz(transform(dm, victim.centre()));
    match (source.kind(), victim.kind()) {
        (1, 1) => sphere_intersects(
            sc,
            crate::vu0::mul(source.radius(), ss),
            dc,
            crate::vu0::mul(victim.radius(), ds),
        ),
        (0, 0) => boxes_intersect(
            sc,
            source.extent().map(|v| crate::vu0::mul(v, ss)),
            sm,
            dc,
            victim.extent().map(|v| crate::vu0::mul(v, ds)),
            dm,
        ),
        (0, 1) => box_sphere(source, sm, ss, victim, dm, ds),
        (1, 0) => box_sphere(victim, dm, ds, source, sm, ss),
        _ => false,
    }
}

/// Sphere against sphere on VU0: d = `vsub.xyz` of the world centres, r =
/// `vadd.w` of the scaled radii, then ((1 dx2 + 1 dy2) - 1 r2) + 1 dz2
/// (`vmulax.x`, `vmadday.x`, `vmsubaw.x`, `vmaddz.x`) `c.le.s` 0.
fn sphere_intersects(a: [f32; 3], ar: f32, b: [f32; 3], br: f32) -> bool {
    use crate::vu0;
    let d = vu0::sub3(a, b).map(|lane| vu0::mul(lane, lane));
    let r = vu0::add(ar, br);
    let r2 = vu0::mul(r, r);
    let value = vu0::madd(
        vu0::msub(vu0::madd(vu0::mul(1.0, d[0]), 1.0, d[1]), 1.0, r2),
        1.0,
        d[2],
    );
    crate::fall_control::ee::le(value, 0.0)
}

fn box_sphere(
    box_volume: Volume,
    bm: &Matrix,
    bs: f32,
    sphere: Volume,
    sm: &Matrix,
    ss: f32,
) -> bool {
    // Sphere against box. VU0: the sphere centre through its matrix (w 1)
    // and then through the box inverse (`vmaddw.xyz` by 1); radius * scale
    // (`vmulx.w`), squared (`vmul.w`), times VSQRT of the largest inverse
    // row square sum (`vmula`/`vmadda`/`vmadd`, `vmaxy.x`, `vmaxz.x`);
    // extent * scale (`vmulx.xyz`), hi/lo = centre +/- extent. COP1 per
    // axis: `c.lt.s` c < lo adds `mul.s` (c - lo)^2, else not `c.le.s`
    // c <= hi adds (c - hi)^2 (`add.s`); `c.le.s` against r2 * Q.
    use crate::{fall_control::ee, vu0};
    let inverse = native_inverse(bm);
    let centre = xyz(transform(&inverse, transform(sm, sphere.centre())));
    let local = xyz(box_volume.centre());
    let extent = box_volume.extent().map(|v| vu0::mul(v, bs));
    let high: [f32; 3] = std::array::from_fn(|axis| vu0::add(local[axis], extent[axis]));
    let low: [f32; 3] = std::array::from_fn(|axis| vu0::sub(local[axis], extent[axis]));
    let mut distance = 0.0f32;
    for axis in 0..3 {
        if ee::lt(centre[axis], low[axis]) {
            let delta = ee::sub(centre[axis], low[axis]);
            distance = ee::add(distance, ee::mul(delta, delta));
        } else if !ee::le(centre[axis], high[axis]) {
            let delta = ee::sub(centre[axis], high[axis]);
            distance = ee::add(distance, ee::mul(delta, delta));
        }
    }
    let radius = vu0::mul(sphere.radius(), ss);
    let bound = vu0::mul(vu0::mul(radius, radius), inverse_row_scale(&inverse));
    ee::le(distance, bound)
}

/// Box against box, all VU0. The axes are the memory rows (this matrix's
/// columns); extents times the node scales (`vmulx`/`vmuly`); delta =
/// `vsub.xyz` B - A centre. R[i][j] and the projections t are lane products
/// summed (x + y) + z (`vmul`, `vmulax`/`vmadday`/`vmaddz` by 1). Face bounds
/// ((e0|R0| + e1|R1|) + e_own) + e2|R2| `c.le.s`; each cross axis
/// |R[i1][j] t[i2] - R[i2][j] t[i1]| against (A pair) + (B pair) by `vadd`.
/// Quirk kept as is: for A0 x B0 the B pair's second term is eB2 * |R[1][1]|
/// (`vmaddz.y vf28, vf22, vf25`), not |R[0][1]|.
fn boxes_intersect(
    sc: [f32; 3],
    se: [f32; 3],
    sm: &Matrix,
    dc: [f32; 3],
    de: [f32; 3],
    dm: &Matrix,
) -> bool {
    use crate::{fall_control::ee, vu0};
    let sa: [[f32; 3]; 3] = std::array::from_fn(|axis| [sm[0][axis], sm[1][axis], sm[2][axis]]);
    let da: [[f32; 3]; 3] = std::array::from_fn(|axis| [dm[0][axis], dm[1][axis], dm[2][axis]]);
    let lanes = |a: [f32; 3], b: [f32; 3]| {
        vu0::madd(
            vu0::madd(
                vu0::mul(1.0, vu0::mul(a[0], b[0])),
                1.0,
                vu0::mul(a[1], b[1]),
            ),
            1.0,
            vu0::mul(a[2], b[2]),
        )
    };
    let delta = vu0::sub3(dc, sc);
    let r: [[f32; 3]; 3] = std::array::from_fn(|i| std::array::from_fn(|j| lanes(sa[i], da[j])));
    let a = r.map(|row| row.map(f32::abs));
    let t = sa.map(|axis| lanes(axis, delta));
    let within = |distance: f32, bound: f32| ee::le(distance, bound);
    for i in 0..3 {
        let p: [f32; 3] = std::array::from_fn(|j| vu0::mul(de[j], a[i][j]));
        let bound = vu0::madd(vu0::add(vu0::add(p[0], p[1]), se[i]), 1.0, p[2]);
        if !within(t[i].abs(), bound) {
            return false;
        }
    }
    for j in 0..3 {
        let bound = vu0::madd(
            vu0::madd(
                vu0::madd(vu0::mul(a[0][j], se[0]), a[1][j], se[1]),
                1.0,
                de[j],
            ),
            a[2][j],
            se[2],
        );
        if !within(lanes(da[j], delta).abs(), bound) {
            return false;
        }
    }
    for i in 0..3 {
        for j in 0..3 {
            let (i1, i2, j1, j2) = ((i + 1) % 3, (i + 2) % 3, (j + 1) % 3, (j + 2) % 3);
            let distance = vu0::msub(vu0::mul(r[i1][j], t[i2]), r[i2][j], t[i1]).abs();
            let side_a = vu0::madd(vu0::mul(a[i2][j], se[i1]), a[i1][j], se[i2]);
            let quirk = if i == 0 && j == 0 { a[1][1] } else { a[i][j1] };
            let side_b = vu0::madd(vu0::mul(de[j1], a[i][j2]), quirk, de[j2]);
            if !within(distance, vu0::add(side_a, side_b)) {
                return false;
            }
        }
    }
    true
}

/// The point of box `volume` (in `matrix`'s frame) nearest `query`, or
/// `query` itself inside it.
fn nearest_in_box(query: [f32; 3], volume: Volume, matrix: &Matrix) -> [f32; 3] {
    let local = xyz(transform(&native_inverse(matrix), homogeneous(query)));
    let centre = volume.centre();
    let extent = volume.extent();
    let clamped: [f32; 3] = std::array::from_fn(|axis| {
        local[axis].clamp(centre[axis] - extent[axis], centre[axis] + extent[axis])
    });
    xyz(transform(matrix, homogeneous(clamped)))
}

#[expect(
    clippy::neg_cmp_op_on_partial_ord,
    reason = "Native plane-ray candidate selection replaces the current value on an unordered comparison."
)]
fn shortest_box(query: [f32; 4], centre: [f32; 4], volume: Volume, matrix: &Matrix) -> [f32; 4] {
    // The scale supplies the radius in every lane for any non-box kind; the
    // box path is taken for every kind other than sphere (1).
    let extent = if volume.kind() == 0 {
        volume.extent()
    } else {
        [volume.radius(); 3]
    };
    let local = volume.centre();
    let mut selected = [f32::NAN; 4];
    let mut best = f32::MAX;
    // Face order: +X,-X,+Z,-Z,+Y,-Y.
    for (axis, sign) in [
        (0, 1.0),
        (0, -1.0),
        (2, 1.0),
        (2, -1.0),
        (1, 1.0),
        (1, -1.0),
    ] {
        let mut face = local;
        face[axis] += extent[axis] * sign;
        let face = transform(matrix, face);
        let normal = sub4(centre, face);
        let plane = [normal[0], normal[1], normal[2], -dot4(normal, face)];
        if dot4(normal, sub4(centre, query)) < 0.0 {
            continue;
        }
        let at_query = dot4(plane, query);
        let at_centre = dot4(plane, centre);
        let mut candidate = sub4(scale4(query, at_centre), scale4(centre, at_query));
        let w = candidate[3];
        candidate = scale4(
            sub4(scale4(candidate, centre[3]), scale4(centre, w)),
            ee_div(1.0, ee_mul(centre[3], w)),
        );
        let distance = dot4(candidate, candidate);
        // Compare the distance from the box centre to the plane-ray
        // intersection, then divide the kept candidate by its w.
        if !(best <= distance) {
            best = distance;
            selected = sub4(scale4(query, at_centre), scale4(centre, at_query));
        }
    }
    scale4(selected, ee_div(1.0, selected[3]))
}

/// The box inverse's row scale: a row-vector matrix in memory whose rows are
/// this matrix's columns; lane j of `vmula.xyz`/`vmadda.xyz`/`vmadd.xyz` is
/// the square sum of row j; `vmaxy.x`, `vmaxz.x`, VSQRT.
fn inverse_row_scale(matrix: &Matrix) -> f32 {
    use crate::vu0;
    let square = |row: usize| {
        vu0::madd(
            vu0::madd(
                vu0::mul(matrix[row][0], matrix[row][0]),
                matrix[row][1],
                matrix[row][1],
            ),
            matrix[row][2],
            matrix[row][2],
        )
    };
    vu0::sqrt(vu0::max(vu0::max(square(0), square(1)), square(2)))
}

/// The node scale of a node-against-node test: VU0 column lengths of the
/// pivoted matrix (lane sums of the rows `mula`/`madda`/`madd`, SQRT per
/// lane), then `max.s` of x, y, z. A truncating root is monotone, so this
/// equals the root of the largest square, computed that way here.
fn matrix_scale(matrix: &Matrix) -> f32 {
    use crate::vu0;
    let square = |column: usize| {
        vu0::madd(
            vu0::madd(
                vu0::mul(matrix[0][column], matrix[0][column]),
                matrix[1][column],
                matrix[1][column],
            ),
            matrix[2][column],
            matrix[2][column],
        )
    };
    vu0::sqrt(vu0::max(vu0::max(square(0), square(1)), square(2)))
}

/// The low-error matrix inverse, keeping the column permutation and the
/// scaled pivot scores instead of substituting a cofactor inverse.
#[expect(
    clippy::neg_cmp_op_on_partial_ord,
    reason = "Native inverse pivot selection preserves the unordered less-or-equal branch."
)]
pub(crate) fn native_inverse(matrix: &Matrix) -> Matrix {
    hierarchical_inverse(matrix, matrix)
}

/// The hierarchy inverse with its two sources apart: the orthonormal test
/// reads `lengths`, the inverse is of `matrix`. They differ where a caller
/// refreshed the matrix from the unpivoted one (the connect dynamics run).
pub(crate) fn hierarchical_inverse(lengths: &Matrix, matrix: &Matrix) -> Matrix {
    use crate::{fall_control::ee, vu0};
    let raw = crate::particles::math::transpose(matrix);
    // VU0 column lengths (`vu0::micro_column_lengths`), `vsubw` 1, `vabs`,
    // `c.lt.s` 0x358637BD per lane; all three take the transposed rotation
    // inverse (`vu0::inverse_rotate`).
    if vu0::micro_column_lengths(lengths)
        .into_iter()
        .all(|length| ee::lt(vu0::sub(length, 1.0).abs(), f32::from_bits(0x3586_37bd)))
    {
        return vu0::inverse_rotate(matrix);
    }
    // vf28 = 0 (`vmulx`), `vabs` rows, `vmax` lane by lane; then row r of the
    // absolute values times VDIV 1 / vf28 lane r (the row's own index, not
    // the column's).
    let column_max: [f32; 4] = std::array::from_fn(|column| {
        raw.iter()
            .fold(0.0, |max, row| vu0::max(row[column].abs(), max))
    });
    let scores: Matrix = std::array::from_fn(|row| {
        let reciprocal = vu0::div(1.0, column_max[row]);
        std::array::from_fn(|column| vu0::mul(raw[row][column].abs(), reciprocal))
    });
    let (ee_mul, ee_sub, ee_div) = (ee::mul, ee::sub, ee::div);
    let mut work = raw;
    let mut permutation = [0usize, 1, 2, 3];
    for row in 0..4 {
        let mut best = -1.0;
        let mut pivot = row;
        for column in row..4 {
            if !(scores[row][permutation[column]] <= best) {
                best = scores[row][permutation[column]];
                pivot = column;
            }
        }
        permutation.swap(row, pivot);
        let pivot = permutation[row];
        let reciprocal = ee_div(1.0, work[row][pivot]);
        for &column in permutation.iter().skip(row + 1) {
            work[row][column] = ee_mul(work[row][column], reciprocal);
            let factor = work[row][column];
            for target in work.iter_mut().skip(row + 1) {
                target[column] = ee_sub(target[column], ee_mul(factor, target[pivot]));
            }
        }
    }
    let mut result = [[0.0; 4]; 4];
    for (identity, output) in result.iter_mut().enumerate() {
        for row in 0..4 {
            let mut value = if permutation[row] == identity {
                1.0
            } else {
                0.0
            };
            for previous in 0..row {
                value = ee_sub(
                    value,
                    ee_mul(work[previous][permutation[row]], output[previous]),
                );
            }
            output[row] = value;
        }
        for row in (0..4).rev() {
            let mut value = output[row];
            for next in row + 1..4 {
                value = ee_sub(value, ee_mul(work[next][permutation[row]], output[next]));
            }
            output[row] = ee_div(value, work[row][permutation[row]]);
        }
    }
    crate::particles::math::transpose(&result)
}

fn homogeneous(point: [f32; 3]) -> [f32; 4] {
    [point[0], point[1], point[2], 1.0]
}
fn xyz(point: [f32; 4]) -> [f32; 3] {
    [point[0], point[1], point[2]]
}
/// The `vmulax`/`vmadday`/`vmaddaz`/`vmaddw` transform of a row-vector
/// matrix in memory (this matrix transposed): lane r = ((m[r][0] x +
/// m[r][1] y) + m[r][2] z) + m[r][3] w on VU0.
fn transform(matrix: &Matrix, point: [f32; 4]) -> [f32; 4] {
    use crate::vu0;
    matrix.map(|row| {
        vu0::madd(
            vu0::madd(
                vu0::madd(vu0::mul(row[0], point[0]), row[1], point[1]),
                row[2],
                point[2],
            ),
            row[3],
            point[3],
        )
    })
}
fn sub4(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    std::array::from_fn(|i| ee_sub(a[i], b[i]))
}
fn add4(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    std::array::from_fn(|i| ee_add(a[i], b[i]))
}
fn scale4(a: [f32; 4], scale: f32) -> [f32; 4] {
    a.map(|v| ee_mul(v, scale))
}
fn dot4(a: [f32; 4], b: [f32; 4]) -> f32 {
    ee_add(
        ee_add(
            ee_add(ee_mul(a[0], b[0]), ee_mul(a[1], b[1])),
            ee_mul(a[2], b[2]),
        ),
        ee_mul(a[3], b[3]),
    )
}
fn normalize4(a: [f32; 4]) -> [f32; 4] {
    scale4(a, ee_div(1.0, crate::fall_control::ee::sqrt(dot4(a, a))))
}

// This f32 code represents EE/VU finite saturation with IEEE's finite maximum.
// It does not emulate the EE's extra exponent-255 range or instruction rounding.
// Signed zero/denormal division must still saturate, including 0/0: otherwise
// parallel box faces generate IEEE NaNs that overwrite the selected face.
// Primary reference: PCSX2 pcsx2/FPU.cpp checkDivideByZero/checkOverflow.
// https://github.com/PCSX2/pcsx2/blob/master/pcsx2/FPU.cpp
fn ee_bound(value: f32) -> f32 {
    if value.is_infinite() {
        f32::MAX.copysign(value)
    } else if value.is_subnormal() {
        0.0f32.copysign(value)
    } else {
        value
    }
}
fn ee_add(a: f32, b: f32) -> f32 {
    ee_bound(ee_bound(a) + ee_bound(b))
}
fn ee_sub(a: f32, b: f32) -> f32 {
    ee_bound(ee_bound(a) - ee_bound(b))
}
fn ee_mul(a: f32, b: f32) -> f32 {
    ee_bound(ee_bound(a) * ee_bound(b))
}
fn ee_div(a: f32, b: f32) -> f32 {
    if b.to_bits() & 0x7f80_0000 == 0 {
        f32::from_bits((a.to_bits() ^ b.to_bits()) & 0x8000_0000 | f32::MAX.to_bits())
    } else {
        ee_bound(ee_bound(a) / b)
    }
}

impl World {
    /// Writes the collision plugin angle even for nonpositive reach. Positive
    /// reach resizes only attack-channel sphere lists in the live RTA.
    pub(crate) fn battle_set_collision_size(
        &mut self,
        _assets: &mut dyn EventAssets,
        actor: ActorId,
        radius: f32,
        angle: f32,
    ) -> io::Result<()> {
        self.battle_set_collision_area(actor, radius, angle)
    }

    /// The prepared RTA owner is already loaded. Movement's begin callback
    /// invokes the same collision setter without another source read.
    pub(crate) fn battle_set_collision_area(
        &mut self,
        actor: ActorId,
        radius: f32,
        angle: f32,
    ) -> io::Result<()> {
        if !radius.is_finite() || !angle.is_finite() {
            return Err(invalid("non-finite native collision size"));
        }
        self.battle
            .character_mut(actor)
            .ok_or_else(|| invalid("collision-size battle actor is absent"))?
            .collision
            .attack_angle = angle;
        let actor = self
            .actors
            .get_mut(actor)
            .ok_or_else(|| invalid("collision-size field actor is stale"))?;
        set_collision_size(&mut actor.animation.collision_fields, radius)
    }

    /// Changes the first attack-channel RTA volume in object order. Only shape
    /// 0's XYZ extents are rewritten; the first qualifying object ends the
    /// search even for another shape.
    pub(crate) fn battle_resize_shockwave_rta(
        &mut self,
        _assets: &mut dyn EventAssets,
        actor: ActorId,
        radius: f32,
    ) -> io::Result<f32> {
        let actor = self
            .actors
            .get_mut(actor)
            .ok_or_else(|| invalid("shockwave RTA actor is stale"))?;
        resize_shockwave_rta(&mut actor.animation.collision_fields, radius)
    }
    /// The formation navigator samples the authored MoveBox node's pivoted
    /// hierarchy matrix, using the actor's currently applied motion.
    pub fn battle_move_box_matrix(
        &mut self,
        assets: &mut dyn EventAssets,
        leader: ActorId,
    ) -> io::Result<[[f32; 4]; 4]> {
        let mut name = [0; crate::animation_driver::TRACK_NAME_BYTES];
        name[..7].copy_from_slice(b"MoveBox");
        let world = self
            .actor_node_matrix(assets, leader, &name)?
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "formation leader has no prepared MoveBox hierarchy node",
                )
            })?;
        // FormationGeometry reads row-major matrices (axes in rows 0..2,
        // translation in row 3); render_world keeps translation in column 3.
        Ok(std::array::from_fn(|row| {
            std::array::from_fn(|column| world[column][row])
        }))
    }

    /// Snapshots prepared live collision fields. The existing node-tree cache
    /// supplies authored topology; runtime never opens an asset source here.
    pub fn battle_prepare_hit_geometry(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<BattleHitGeometry> {
        let ids: Vec<_> = self.actors.iter().map(|actor| actor.id).collect();
        let mut actors = Vec::new();
        actors
            .try_reserve_exact(ids.len())
            .map_err(io::Error::other)?;
        for actor in ids {
            actors.push(self.battle_geometry_actor(assets, actor, None)?);
        }
        let geometry = BattleHitGeometry::from_actors(actors)?;
        for character in &mut self.battle.characters {
            character.collision.node_four = geometry.attack_centre(character.actor, 4);
            character.collision.node_eight = geometry.attack_centre(character.actor, 8);
        }
        Ok(geometry)
    }

    pub fn battle_shortest_point(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        point: [f32; 3],
        mask: u32,
    ) -> io::Result<([f32; 3], [f32; 3])> {
        let geometry = self.battle_geometry_actor(assets, actor, None)?;
        geometry.validate()?;
        let answer = geometry.shortest(point, mask);
        // The two-coordinate convenience API carries the actor origin when
        // the auxiliary point was untouched. `shortest` keeps None.
        Ok((answer.point, answer.reference.unwrap_or(geometry.position)))
    }

    pub fn battle_can_arrange(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        point: [f32; 3],
        yaw: f32,
    ) -> io::Result<bool> {
        self.battle_can_arrange_with_attribute(assets, actor, point, yaw, None)
    }

    pub fn battle_can_arrange_with_attribute(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        point: [f32; 3],
        yaw: f32,
        attribute: Option<u32>,
    ) -> io::Result<bool> {
        let Some(entry) = self.actors.get(actor) else {
            return Ok(true);
        };
        let posture = Posture {
            yaw,
            ..entry.placement.posture
        };
        self.battle_can_arrange_posture(assets, actor, point, posture, attribute)
    }

    pub fn battle_can_arrange_posture(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        point: [f32; 3],
        posture: Posture,
        attribute: Option<u32>,
    ) -> io::Result<bool> {
        let Some(entry) = self.actors.get(actor) else {
            return Ok(true);
        };
        let selected_attribute =
            attribute.or_else(|| entry.collision_present.then_some(entry.floor.attribute));
        if !entry.collision_present
            || matches!(entry.attachment, Some(Attachment::CharacterBone { .. }))
            || selected_attribute.is_some_and(|attribute| attribute & 1 == 0)
        {
            return Ok(true);
        }
        let mut source = self.battle_geometry_actor(assets, actor, Some((point, posture)))?;
        if attribute.is_some() {
            source.attribute = attribute;
        }
        if !source.collision_present
            || source.character_bone_parent
            || source.attribute.is_some_and(|attribute| attribute & 1 == 0)
        {
            return Ok(true);
        }
        source.validate()?;
        let ids: Vec<_> = self
            .actors
            .iter()
            .map(|actor| actor.id)
            .filter(|id| *id != actor)
            .collect();
        for id in ids {
            let entry = self
                .actors
                .get(id)
                .ok_or_else(|| io::Error::other("required battle actor disappeared"))?;
            if !entry.collision_present
                || matches!(entry.attachment, Some(Attachment::CharacterBone { .. }))
                || entry.floor.attribute & 1 == 0
            {
                continue;
            }
            let victim = self.battle_geometry_actor(assets, id, None)?;
            if !victim.collision_present
                || victim.character_bone_parent
                || victim.attribute.is_some_and(|attribute| attribute & 1 == 0)
            {
                continue;
            }
            victim.validate()?;
            if source
                .intersection_cost()
                .saturating_mul(victim.intersection_cost())
                > WALK_BUDGET
            {
                return Err(invalid("arrangement collision pair budget exceeded"));
            }
            if source.handler_present
                && victim.handler_present
                && !source.nodes.is_empty()
                && !victim.nodes.is_empty()
                && intersect_nodes(&source, &victim, 0x20, 0x20).is_some()
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn battle_geometry_actor(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        root_override: Option<([f32; 3], Posture)>,
    ) -> io::Result<ActorHitGeometry> {
        let actor = self.actors.get(id).ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "battle geometry actor is stale")
        })?;
        let state = &actor.animation.collision_fields;
        let handler_present = state.layout().handler_present;
        let layout = if handler_present {
            state.layout().nodes.clone()
        } else {
            Vec::new()
        };
        let volumes = state.volumes().to_vec();
        let placement = actor.placement;
        let character_bone_parent =
            matches!(actor.attachment, Some(Attachment::CharacterBone { .. }));
        let attribute = actor.collision_present.then_some(actor.floor.attribute);
        let collision_present = actor.collision_present;
        // An unattached handler's root is its own world matrix, made from
        // these values alone.
        let root_key = (root_override.is_none()
            && actor.data_attached
            && actor.attachment.is_none())
        .then(|| HitRootKey {
            world: actor.world_matrix_key(),
            scale: actor
                .animation
                .applied
                .runtime_root_scale()
                .map(|scale| scale.map(f32::to_bits)),
        });
        let remakes_handler = !actor.display_manager_runs();
        let attack_angle = self
            .battle
            .character(id)
            .map_or(0.0, |character| character.collision.attack_angle);
        let mut result = ActorHitGeometry {
            actor: id,
            position: root_override.map_or(placement.position.as_array(), |(point, _)| point),
            attribute,
            attack_angle,
            collision_present,
            character_bone_parent,
            handler_present,
            nodes: Vec::new(),
            volumes,
        };
        if !handler_present {
            return Ok(result);
        }
        let slot = usize::from(id.index);
        let remembered_root = root_key.and_then(|key| {
            self.hit_pose_memo
                .get(slot)?
                .as_ref()
                .filter(|memo| memo.actor == id && memo.root_key == Some(key))
                .map(|memo| memo.root)
        });
        let root = if let Some(root) = remembered_root {
            // The matrix update makes this same root and remakes the handler
            // no manager runs with it.
            if remakes_handler && let Some(entry) = self.actors.get_mut(id) {
                entry.handler_made = Some(root);
            }
            root
        } else {
            // The intersection refreshes dirty object matrices, including
            // attached ancestors. `placement` can still be the preceding fold.
            self.position_character_matrix(
                assets,
                id,
                crate::commands::actor_semantics::NodeName::None,
                &mut Vec::new(),
            )?
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "authored RTA has no current model world matrix",
                )
            })?
        };
        if root_override.is_none() {
            result.position = [root[0][3], root[1][3], root[2][3]];
        }
        let Some(graph) = self.attach_graph(assets, id)? else {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "authored RTA has no prepared posed model hierarchy",
            ));
        };
        // Force a fresh root/model read, like the shortest-point utility's
        // matrix reset, even if an earlier query posed this Run.
        self.attach_graphs[graph].posed_this_run = false;
        self.pose_attach_graph(graph, root)?;
        if root_override.is_none()
            && let Some(memo) = self.hit_pose_memo.get_mut(slot).and_then(Option::as_mut)
            && memo.actor == id
            && memo.reusable(&self.attach_graphs[graph], &layout)
        {
            // The same names over the same posed hierarchy read the same
            // matrices.
            result
                .nodes
                .try_reserve_exact(layout.len())
                .map_err(io::Error::other)?;
            for (node, posed) in layout.iter().zip(&memo.nodes) {
                result.nodes.push(PosedCollisionNode {
                    source: *node,
                    matrix: posed.matrix,
                    volume_matrix: posed.volume_matrix,
                });
            }
            memo.root_key = root_key;
            memo.root = root;
            return Ok(result);
        }
        let posed_graph = &mut self.attach_graphs[graph];
        let Some(posed) = posed_graph.skeleton.as_deref_mut() else {
            return Err(invalid("prepared RTA hierarchy disappeared"));
        };
        if let Some((point, posture)) = root_override {
            // A placement test poses a copy, so the graph keeps the actor's
            // own pose for later readers.
            let mut moved = Skeleton::clone(posed);
            moved.begin_input(crate::dynamics::root_matrix(
                [posture.pitch, posture.yaw, posture.roll],
                point,
            ));
            read_hit_nodes(&layout, &posed_graph.names, &mut moved, &mut result.nodes)?;
            return Ok(result);
        }
        // The actor's own pose is read in place, as the other node readers do.
        read_hit_nodes(&layout, &posed_graph.names, posed, &mut result.nodes)?;
        if self.hit_pose_memo.len() <= slot {
            self.hit_pose_memo.resize_with(slot + 1, || None);
        }
        let memo = self.hit_pose_memo[slot].get_or_insert_with(|| HitPoseMemo {
            actor: id,
            root_key,
            root,
            names: Vec::new(),
            hierarchy: HierarchyCopy::default(),
            nodes: Vec::new(),
        });
        // The slot's previous buffers are reused.
        memo.actor = id;
        memo.root_key = root_key;
        memo.root = root;
        memo.names.clone_from(&posed_graph.names);
        posed.copy_hierarchy(&mut memo.hierarchy);
        memo.nodes.clear();
        memo.nodes
            .extend(result.nodes.iter().map(|node| HitNodeMemo {
                name: node.source.name,
                matrix: node.matrix,
                volume_matrix: node.volume_matrix,
            }));
        Ok(result)
    }
}

/// Read each collision node's hierarchy matrices from a posed graph.
fn read_hit_nodes(
    layout: &[CollisionNode],
    names: &[[u8; crate::animation_driver::TRACK_NAME_BYTES]],
    skeleton: &mut Skeleton,
    nodes: &mut Vec<PosedCollisionNode>,
) -> io::Result<()> {
    nodes
        .try_reserve_exact(layout.len())
        .map_err(io::Error::other)?;
    for node in layout {
        let index = names
            .iter()
            .position(|name| *name == node.name && name[0] != 0);
        nodes.push(PosedCollisionNode {
            source: *node,
            matrix: index.map(|index| skeleton.world(index)),
            volume_matrix: index.map(|index| skeleton.render_world(index)),
        });
    }
    Ok(())
}

fn resize_shockwave_rta(
    state: &mut crate::animation_precreate::collision::CollisionRuntimeState,
    requested: f32,
) -> io::Result<f32> {
    if !requested.is_finite() {
        return Err(invalid("non-finite shockwave radius"));
    }
    let index = state
        .layout()
        .nodes
        .iter()
        .find(|node| node.volume_index != -1 && node.broad_channel & 0x0c != 0)
        .map(|node| node.volume_index);
    let Some(index) = index else {
        return Ok(requested);
    };
    let index =
        usize::try_from(index).map_err(|_| invalid("shockwave RTA volume index is negative"))?;
    let volume = state
        .volume_mut(index)
        .ok_or_else(|| invalid("shockwave RTA volume exceeds live array"))?;
    if volume[3] as u8 & 15 != 0 {
        return Ok(requested);
    }
    let old = [volume[0], volume[1], volume[2]].map(f32::from_bits);
    if old.iter().any(|value| !value.is_finite()) {
        return Err(invalid("shockwave RTA extent is not finite"));
    }
    let diameter = ee_bound(2.0 * old[0]);
    let radius = if requested < diameter {
        requested
    } else {
        diameter
    };
    let new_x = ee_bound(0.5 * radius);
    let scale = ee_div(new_x, old[0]);
    volume[0] = new_x.to_bits();
    volume[1] = ee_bound(old[1] * scale).to_bits();
    volume[2] = ee_bound(old[2] * scale).to_bits();
    Ok(radius)
}

fn set_collision_size(
    state: &mut crate::animation_precreate::collision::CollisionRuntimeState,
    radius: f32,
) -> io::Result<()> {
    if !radius.is_finite() {
        return Err(invalid("non-finite collision radius"));
    }
    if radius <= 0.0 || !state.layout().handler_present || state.layout().nodes.is_empty() {
        return Ok(());
    }
    let nodes = &state.layout().nodes;
    if nodes.len() > NODE_BUDGET || state.volumes().len() > VOLUME_BUDGET {
        return Err(invalid("collision-size RTA budget exceeded"));
    }
    let mut spheres = Vec::new();
    let mut stack = vec![(0usize, Vec::<usize>::new())];
    let mut visits = 0usize;
    while let Some((index, mut parents)) = stack.pop() {
        visits += 1;
        let node = nodes
            .get(index)
            .ok_or_else(|| invalid("collision-size RTA node is absent"))?;
        if visits > WALK_BUDGET || parents.len() > ITERATOR_DEPTH || parents.contains(&index) {
            return Err(invalid(
                "collision-size native iterator budget/cycle exceeded",
            ));
        }
        if node.volume_index != -1 && node.broad_channel & 0x0c != 0 {
            let start = usize::try_from(node.volume_index)
                .map_err(|_| invalid("collision-size RTA volume index is negative"))?;
            let mut found_end = false;
            for volume in start..state.volumes().len() {
                visits += 1;
                if visits > WALK_BUDGET {
                    return Err(invalid("collision-size volume walk budget exceeded"));
                }
                let tag = state.volumes()[volume][3] as u8;
                if tag & 15 == 1 {
                    // Disabled volumes are still returned by this iterator.
                    spheres.push((index, volume));
                }
                if tag & 0x20 != 0 {
                    found_end = true;
                    break;
                }
            }
            if !found_end {
                return Err(invalid(
                    "collision-size RTA volume list has no final record",
                ));
            }
        }
        if let Some(child) = node.child_index {
            let end = (child..nodes.len())
                .find(|index| nodes[*index].last_sibling)
                .ok_or_else(|| invalid("collision-size RTA child list has no final sibling"))?;
            parents.push(index);
            for child in (child..=end).rev() {
                stack.push((child, parents.clone()));
            }
        }
    }
    let sphere = [0, 0, 0, ee_bound(1000.0 + radius).to_bits()];
    for (node, volume) in spheres {
        let words = state
            .volume_mut(volume)
            .ok_or_else(|| invalid("collision-size selected volume disappeared"))?;
        words[..3].fill(radius.to_bits());
        words[7] = radius.to_bits(); // retain authored centre XYZ and the tag
        state
            .node_mut(node)
            .ok_or_else(|| invalid("collision-size selected node disappeared"))?
            .sphere_words = sphere;
        // The RTA payload root is 0x30 bytes; tree +0x40 is root node +0x10.
        state
            .node_mut(0)
            .ok_or_else(|| invalid("collision-size root node disappeared"))?
            .sphere_words = sphere;
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/unit/world/battle_geometry.rs"]
mod tests;
