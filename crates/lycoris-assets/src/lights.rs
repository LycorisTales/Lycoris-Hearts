//! Authored scene-light binding, before targeted matrices or animation.
use lycoris_formats::{chain::Segment, ssf::Tree, tgil::LightRecord};
use std::io;

#[derive(Debug, Clone, Copy)]
pub struct CullingCone {
    pub position: [f32; 3],
    pub direction: [f32; 3],
    pub cosine: f32,
    pub sine: f32,
}

impl CullingCone {
    pub fn from_world(world: &crate::skin::MatrixRows, angle_260_degrees: f32) -> io::Result<Self> {
        let base = BaseParameters::from_world(world)?;
        let [cosine, sine] =
            crate::trig::fast_sincos(angle_260_degrees * f32::from_bits(0x3c8e_fa35))?;
        Ok(Self {
            position: std::array::from_fn(|i| base.position[i]),
            direction: std::array::from_fn(|i| base.direction[i]),
            cosine,
            sine,
        })
    }

    pub fn intersects_sphere(self, center: [f32; 3], radius: f32) -> io::Result<bool> {
        let invalid =
            || io::Error::new(io::ErrorKind::Unsupported, "invalid cone/sphere arithmetic");
        if !self
            .position
            .into_iter()
            .chain(self.direction)
            .chain(center)
            .chain([self.cosine, self.sine, radius])
            .all(f32::is_finite)
            || radius < 0.
        {
            return Err(invalid());
        }
        let delta = std::array::from_fn::<_, 3, _>(|i| center[i] - self.position[i]);
        let squared = delta.map(|v| v * v);
        let distance_squared = (squared[0] + squared[1]) + squared[2];
        let products = std::array::from_fn::<_, 3, _>(|i| delta[i] * self.direction[i]);
        let axial = (products[1] + products[0]) + products[2];
        let radius_squared = radius * radius;
        if ![distance_squared, axial, radius_squared]
            .into_iter()
            .all(f32::is_finite)
        {
            return Err(invalid());
        }
        if distance_squared <= radius_squared {
            return Ok(true);
        }
        let axial_squared = axial * axial;
        let cone_threshold = (self.cosine * self.cosine) * distance_squared;
        if !axial_squared.is_finite() || !cone_threshold.is_finite() {
            return Err(invalid());
        }
        if axial_squared >= cone_threshold && axial >= 0. {
            return Ok(true);
        }
        // VABS before VSQRT is deliberate, including for a scaled world basis.
        let perpendicular = (distance_squared - axial_squared).abs().sqrt();
        let along_side = axial * self.cosine + self.sine * perpendicular;
        let overlap = (along_side * along_side - distance_squared) + radius_squared;
        if !along_side.is_finite() || !overlap.is_finite() {
            return Err(invalid());
        }
        Ok(along_side >= 0. && overlap >= 0.)
    }
}

/// Object-manager inputs after view culling; fields are runtime values, not FSS flags.
#[derive(Debug, Clone, Copy)]
pub struct ConeCullingObject {
    pub flags_6c: u16,
    pub type_6e: u16,
    pub light_mask: u32,
    pub center: [f32; 3],
    pub radius: f32,
}

/// Complete replacement masks in original manager/object order. Callers publish
/// only after successful preparation, so invalid bounds cannot partially update a scene.
#[derive(Debug)]
pub struct ConeMasks {
    pub lights: Vec<u32>,
    pub objects: Vec<u32>,
}

/// Manager traversal using the angles and world caches owned by each light.
pub fn prepare_owned_cone_masks(
    enabled: bool,
    lights: &[PreparedLight],
    objects: &[ConeCullingObject],
    max_entries: usize,
) -> io::Result<ConeMasks> {
    prepare_cone_masks(enabled, lights, objects, max_entries, |index| {
        lights[index].culling_cone()
    })
}

pub fn prepare_cone_masks(
    enabled: bool,
    lights: &[PreparedLight],
    objects: &[ConeCullingObject],
    max_entries: usize,
    mut make_cone: impl FnMut(usize) -> io::Result<CullingCone>,
) -> io::Result<ConeMasks> {
    if lights.len() > max_entries || objects.len() > max_entries {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "cone culling entry budget exceeded",
        ));
    }
    let mut result = ConeMasks {
        lights: Vec::new(),
        objects: Vec::new(),
    };
    result
        .lights
        .try_reserve_exact(lights.len())
        .map_err(io::Error::other)?;
    result
        .objects
        .try_reserve_exact(objects.len())
        .map_err(io::Error::other)?;
    result
        .lights
        .extend(lights.iter().map(|light| light.eligibility.group_mask));
    result
        .objects
        .extend(objects.iter().map(|object| object.light_mask));
    if !enabled {
        return Ok(result);
    }
    let mut bit = 0x100u32;
    for (index, light) in lights.iter().enumerate() {
        if !light.eligibility.active || light.kind != 6 {
            continue;
        }
        // s1 retains the pre-update mask, including any bits assigned last frame.
        let old_group = light.eligibility.group_mask;
        result.lights[index] = (old_group & 0xff) | bit;
        let cone = make_cone(index)?;
        for (object, mask) in objects.iter().zip(&mut result.objects) {
            if object.flags_6c & 0x59 != 0 || (object.type_6e >> 8 != 1 && object.type_6e != 0x400)
            {
                continue;
            }
            *mask &= !bit;
            if old_group & *mask != 0 && cone.intersects_sphere(object.center, object.radius)? {
                *mask |= bit;
            }
        }
        bit = bit.wrapping_shl(1);
        if bit == 0 {
            break;
        }
    }
    Ok(result)
}

/// One manager-list entry after eligibility, cone and distance processing.
#[derive(Debug, Clone, Copy)]
pub struct RowCandidate {
    pub guaranteed: bool,
    pub rate: ObjectLightRate,
    pub ranking_cutoff: f32,
}

/// Select indices into the counted list: active lights, excluding disabled
/// additional-only lights. Object-filtered entries remain None. Reproduces row
/// selection only, not the manager's mutations while preparing each candidate.
pub fn select_rows(
    entries: &[Option<RowCandidate>],
    hemisphere: bool,
    max_lights: usize,
) -> io::Result<Vec<usize>> {
    select_rows_with(
        entries.len(),
        entries.len(),
        hemisphere,
        max_lights,
        |index, _| Ok(entries[index]),
    )
}

fn select_rows_with(
    count: usize,
    ranked_count: usize,
    hemisphere: bool,
    max_lights: usize,
    mut prepare: impl FnMut(usize, bool) -> io::Result<Option<RowCandidate>>,
) -> io::Result<Vec<usize>> {
    if count > max_lights {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "manager light budget exceeded",
        ));
    }
    let capacity = if hemisphere { 3 } else { 4 };
    let ranked = ranked_count > capacity;
    let mut direct = Vec::new();
    direct
        .try_reserve_exact(capacity)
        .map_err(io::Error::other)?;
    let mut scores = [0f32; 4];
    let mut competing = [None; 4];
    for index in 0..count {
        let Some(entry) = prepare(index, ranked)? else {
            continue;
        };
        if entry.guaranteed || !ranked {
            direct.push(index);
            if entry.guaranteed && direct.len() == capacity {
                break;
            }
            continue;
        }
        let score = entry
            .rate
            .ranking
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "missing competing light ranking",
                )
            })?
            .abs();
        if !score.is_finite() || !entry.ranking_cutoff.is_finite() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "nonfinite competing light ranking",
            ));
        }
        if score > scores[capacity - 1]
            && score >= entry.ranking_cutoff
            && let Some(slot) = scores[..capacity].iter().position(|old| *old < score)
        {
            for next in (slot + 1..capacity).rev() {
                scores[next] = scores[next - 1];
                competing[next] = competing[next - 1];
            }
            scores[slot] = score;
            competing[slot] = Some(index);
        }
        // The engine stops traversing when even the last competing score is
        // at least one, including before later guaranteed entries are reached.
        if scores[capacity - 1] >= 1. {
            break;
        }
    }
    if ranked {
        let remaining = capacity - direct.len();
        direct.extend(competing[..remaining].iter().flatten().copied());
    }
    Ok(direct)
}

#[derive(Debug, Clone, Copy)]
pub struct PreparedLight {
    pub base: BaseParameters,
    pub eligibility: ManagerEligibility,
    pub kind: u8,
    pub guaranteed: bool,
    pub intensity: f32,
    pub cone: SpotCoefficients,

    pub culling_angle_degrees: f32,
    pub spot_cutoff: f32,
    pub attenuation: DistanceAttenuation,
    pub shadow_weight_scale: f32,
    pub casts_shadow: bool,
    pub require_above: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct SelectedLight {
    pub index: usize,
    pub rate: f32,
    pub shadow_weight: f32,
}

#[derive(Debug)]
pub struct SelectedShadowLight {
    /// Index in the complete manager list, not the filtered row array.
    pub index: usize,
    pub weight: f32,
    pub projection: crate::shadow::Light,
}

#[derive(Debug)]
pub struct PreparedShadowLights {
    pub lights: Vec<SelectedShadowLight>,
    pub shared_rate: f32,
}

/// Bridge the caster's prepared rows to shadow selection. Shadow-object Y is
/// separate from the caster position used for lighting. Keeps manager identity
/// through both filters; no plane, secondary-object allocation or visibility.
pub fn prepare_shadow_rows(
    lights: &[PreparedLight],
    rows: &[SelectedLight],
    shadow_world_y: f32,
    node_limit: u8,
    global_limit: u8,
    base_rate: f32,
) -> io::Result<PreparedShadowLights> {
    if rows.len() > 4 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "too many prepared shadow rows",
        ));
    }
    let mut candidates = Vec::new();
    candidates
        .try_reserve_exact(rows.len())
        .map_err(io::Error::other)?;
    for row in rows {
        let light = lights.get(row.index).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "shadow row outside manager list",
            )
        })?;
        candidates.push(crate::shadow::CandidateLight {
            casts_shadow: light.casts_shadow,
            require_above: light.require_above,
            world_y: light.base.position[1],
            weight: row.shadow_weight,
        });
    }
    let selection = crate::shadow::prepare_lights(
        &candidates,
        shadow_world_y,
        node_limit,
        global_limit,
        base_rate,
    )?;
    let mut selected = Vec::new();
    selected
        .try_reserve_exact(selection.indices.len())
        .map_err(io::Error::other)?;
    for row_index in selection.indices {
        let row = &rows[row_index];
        let light = &lights[row.index];
        selected.push(SelectedShadowLight {
            index: row.index,
            weight: row.shadow_weight,
            projection: light.base.shadow_light(light.kind)?,
        });
    }
    Ok(PreparedShadowLights {
        lights: selected,
        shared_rate: selection.rate,
    })
}

impl PreparedLight {
    /// Cone from current cached world parameters and retained angle. The owner
    /// must refresh `base` after matrix changes, before view culling.
    pub fn culling_cone(&self) -> io::Result<CullingCone> {
        if !self
            .base
            .position
            .into_iter()
            .chain(self.base.direction)
            .all(f32::is_finite)
        {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "nonfinite culling light basis",
            ));
        }
        let [cosine, sine] =
            crate::trig::fast_sincos(self.culling_angle_degrees * f32::from_bits(0x3c8e_fa35))?;
        Ok(CullingCone {
            position: std::array::from_fn(|i| self.base.position[i]),
            direction: std::array::from_fn(|i| self.base.direction[i]),
            cosine,
            sine,
        })
    }

    pub fn from_loaded_record(record: &LightRecord, base: BaseParameters) -> io::Result<Self> {
        if !record.intensity.is_finite() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "nonfinite light activation",
            ));
        }
        let cutoff = match record.attenuation_kind {
            0 | 1 => record.attenuation_start / record.attenuation_end,
            2 => {
                (record.attenuation_start * record.attenuation_start)
                    / (record.attenuation_end * record.attenuation_end)
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "unknown loaded attenuation kind",
                ));
            }
        };
        // Unconsumed exceptional cutoff is retained; culling validates it.
        Ok(Self {
            base,
            eligibility: ManagerEligibility {
                active: record.intensity.abs() >= f32::from_bits(0x38d1_b717),
                group_mask: record.group_mask,
                additional_only: record.additional_only != 0,
                additional_enabled: record.additional_enabled != 0,
            },
            kind: record.kind,
            guaranteed: record.guaranteed_row != 0,
            intensity: record.intensity,
            cone: SpotCoefficients::from_loaded_record(record),
            culling_angle_degrees: record.inner_angle,
            spot_cutoff: record.spot_cutoff,
            attenuation: DistanceAttenuation {
                start: record.attenuation_start,
                cutoff,
                kind: record.attenuation_kind,
                enabled: record.distance_attenuation != 0,
                cull: record.attenuation_cull != 0,
            },
            shadow_weight_scale: record.shadow_weight_scale,
            casts_shadow: record.casts_shadow != 0,
            require_above: record.require_above != 0,
        })
    }

    fn candidate(
        self,
        object_mask: u32,
        position: [f32; 3],
        ranked: bool,
    ) -> io::Result<Option<RowCandidate>> {
        if !self.eligibility.accepts(object_mask) {
            return Ok(None);
        }
        if self.kind > 2 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "unknown prepared light kind",
            ));
        }
        let cone = if self.kind == 2 {
            let value = self.cone.intensity(self.base, position)?;
            if self.guaranteed {
                if value == 0. {
                    return Ok(None);
                }
            } else {
                if !self.spot_cutoff.is_finite() {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "nonfinite spot cutoff",
                    ));
                }
                if value < self.spot_cutoff {
                    return Ok(None);
                }
            }
            value
        } else {
            1.
        };
        // Disabled guaranteed attenuation never consumes distance data.
        let distance = if self.guaranteed
            && (!self.attenuation.enabled || (self.attenuation.kind == 0 && !self.attenuation.cull))
        {
            AttenuationDistance::Directional(0.)
        } else {
            let delta = std::array::from_fn::<_, 3, _>(|i| self.base.position[i] - position[i]);
            let terms = if self.kind == 0 {
                std::array::from_fn(|i| delta[i] * -self.base.direction[i])
            } else {
                delta.map(|v| v * v)
            };
            let value = terms[2] + (terms[0] + terms[1]);
            if !value.is_finite() {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "nonfinite light distance",
                ));
            }
            if self.kind == 0 {
                AttenuationDistance::Directional(value)
            } else {
                AttenuationDistance::PositionalSquared(value)
            }
        };
        Ok(self
            .attenuation
            .object_rate(self.intensity, cone, distance, self.guaranteed, ranked)?
            .map(|rate| RowCandidate {
                guaranteed: self.guaranteed,
                rate,
                ranking_cutoff: self.spot_cutoff,
            }))
    }
}

/// Prepare rows from a complete manager list, evaluating only entries reached
/// before traversal terminates. Produces immutable per-object LIGHTSTATE rates
/// and weights; mutable manager cache reuse and colour matrices remain separate.
pub fn prepare_object(
    lights: &[PreparedLight],
    object_mask: u32,
    position: [f32; 3],
    hemisphere: bool,
    max_lights: usize,
) -> io::Result<Vec<SelectedLight>> {
    if lights.len() > max_lights {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "manager light budget exceeded",
        ));
    }
    let mut rates = Vec::new();
    rates
        .try_reserve_exact(lights.len())
        .map_err(io::Error::other)?;
    rates.resize(lights.len(), 0.);
    let ranked_count = lights
        .iter()
        .filter(|light| {
            light.eligibility.active
                && (!light.eligibility.additional_only || light.eligibility.additional_enabled)
        })
        .count();
    let indices = select_rows_with(
        lights.len(),
        ranked_count,
        hemisphere,
        max_lights,
        |index, ranked| {
            let candidate = lights[index].candidate(object_mask, position, ranked)?;
            if let Some(candidate) = candidate {
                rates[index] = candidate.rate.rate;
            }
            Ok(candidate)
        },
    )?;
    let mut result = Vec::new();
    result
        .try_reserve_exact(indices.len())
        .map_err(io::Error::other)?;
    for index in indices {
        let rate = rates[index];
        let shadow_weight = rate * lights[index].shadow_weight_scale;
        if !shadow_weight.is_finite() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "nonfinite published shadow weight",
            ));
        }
        result.push(SelectedLight {
            index,
            rate,
            shadow_weight,
        });
    }
    Ok(result)
}

#[derive(Debug, Clone, Copy)]
pub enum AttenuationDistance {
    Directional(f32),
    PositionalSquared(f32),
}

/// Current +0x268/+0x280 and +0x289/+0x28B/+0x28D, after loader or animation.
#[derive(Debug, Clone, Copy)]
pub struct DistanceAttenuation {
    pub start: f32,
    pub cutoff: f32,
    pub kind: u8,
    pub enabled: bool,
    pub cull: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct ObjectLightRate {
    pub rate: f32,
    /// Present for competing rows when the manager needs ranking.
    pub ranking: Option<f32>,
}

impl DistanceAttenuation {
    /// Scalar operations in 0x1F81E8..0x1F8494 and 0x1F8590..0x1F88B4.
    /// Positional kind 0/1 is start / sqrt(start + distance_squared), not
    /// sqrt(start / (start + distance_squared)). Preserve this RSQRT operand.
    pub fn factor(self, distance: AttenuationDistance) -> io::Result<f32> {
        let invalid = || {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "unsupported light attenuation arithmetic",
            )
        };
        if self.kind > 2 || !self.start.is_finite() {
            return Err(invalid());
        }
        let (numerator, denominator, root) = match (self.kind, distance) {
            (0 | 1, AttenuationDistance::Directional(d)) => (self.start, self.start + d, false),
            (2, AttenuationDistance::Directional(d)) => {
                let square = self.start * self.start;
                (square, square + d * d, false)
            }
            (0 | 1, AttenuationDistance::PositionalSquared(d)) => {
                (self.start, self.start + d, true)
            }
            (2, AttenuationDistance::PositionalSquared(d)) => {
                let square = self.start * self.start;
                (square, square + d, false)
            }
            _ => return Err(invalid()),
        };
        if !numerator.is_finite()
            || !denominator.is_finite()
            || denominator == 0.
            || (root && denominator < 0.)
        {
            return Err(invalid());
        }
        let value = numerator
            / if root {
                denominator.sqrt()
            } else {
                denominator
            };
        if !value.is_finite() {
            return Err(invalid());
        }
        Ok(value)
    }

    /// Cone gating happens before this operation. Guaranteed rows bypass all
    /// distance work when disabled. Competing rows still use distance for
    /// culling/ranking even when the published rate is unattenuated.
    pub fn object_rate(
        self,
        intensity: f32,
        cone: f32,
        distance: AttenuationDistance,
        guaranteed: bool,
        needs_ranking: bool,
    ) -> io::Result<Option<ObjectLightRate>> {
        let invalid = || io::Error::new(io::ErrorKind::Unsupported, "nonfinite light rate");
        let base = intensity * cone;
        if !base.is_finite() {
            return Err(invalid());
        }
        if guaranteed && !self.enabled {
            return Ok(Some(ObjectLightRate {
                rate: base,
                ranking: None,
            }));
        }
        let factor = if !guaranteed || self.kind != 0 || self.cull {
            self.factor(distance)?
        } else {
            1.
        };
        if self.cull {
            if !self.cutoff.is_finite() {
                return Err(invalid());
            }
            if factor <= self.cutoff {
                return Ok(None);
            }
        }
        let weighted = factor * base;
        let rate = if self.enabled && self.kind != 0 {
            weighted
        } else {
            base
        };
        let ranking = (!guaranteed && needs_ranking).then_some(weighted);
        if !rate.is_finite() || ranking.is_some_and(|v| !v.is_finite()) {
            return Err(invalid());
        }
        Ok(Some(ObjectLightRate { rate, ranking }))
    }
}

/// Current manager-facing flags, after runtime activation and cone membership.
/// Do not infer `active` from authored intensity or omit runtime mask bits.
#[derive(Debug, Clone, Copy)]
pub struct ManagerEligibility {
    pub active: bool,
    pub group_mask: u32,
    pub additional_only: bool,
    pub additional_enabled: bool,
}

impl ManagerEligibility {
    pub fn accepts(self, object_mask: u32) -> bool {
        self.active
            && self.group_mask & object_mask != 0
            && (!self.additional_only || (object_mask & 1 != 0 && self.additional_enabled))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SpotCoefficients {
    pub outer_cosine_squared: f32,
    pub inverse_cosine_square_span: f32,
}

impl SpotCoefficients {
    pub fn from_loaded_record(record: &LightRecord) -> Self {
        Self {
            outer_cosine_squared: record.authored_cone_coefficients[0],
            inverse_cosine_square_span: record.authored_cone_coefficients[1],
        }
    }

    pub fn from_angles(inner: f32, outer: f32) -> io::Result<Self> {
        let half_degree = f32::from_bits(0x3c0e_fa35);
        let inner_cos = crate::trig::fast_cos(half_degree * inner)?;
        let outer_cos = crate::trig::fast_cos(half_degree * outer)?;
        let outer_cosine_squared = outer_cos * outer_cos;
        let span = inner_cos * inner_cos - outer_cosine_squared;
        let inverse_cosine_square_span = 1. / span;
        if !inverse_cosine_square_span.is_finite() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "singular spot coefficient span",
            ));
        }
        Ok(Self {
            outer_cosine_squared,
            inverse_cosine_square_span,
        })
    }

    pub fn intensity(self, cache: BaseParameters, object_position: [f32; 3]) -> io::Result<f32> {
        let invalid = || {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "nonfinite or singular spot intensity",
            )
        };
        let delta = std::array::from_fn::<_, 3, _>(|i| object_position[i] - cache.position[i]);
        if !delta
            .into_iter()
            .chain(cache.direction[..3].iter().copied())
            .all(f32::is_finite)
        {
            return Err(invalid());
        }
        let square = delta.map(|v| v * v);
        let length_square = square[2] + (square[0] + square[1]);
        if !length_square.is_finite() || length_square <= 0. {
            return Err(invalid());
        }
        let inverse = 1. / length_square.sqrt();
        let products =
            std::array::from_fn::<_, 3, _>(|i| (delta[i] * inverse) * cache.direction[i]);
        let dot = products[2] + (products[0] + products[1]);
        if !dot.is_finite() {
            return Err(invalid());
        }
        if dot <= 0. {
            return Ok(0.);
        }
        let shifted = dot * dot - self.outer_cosine_squared;
        let value = self.inverse_cosine_square_span * shifted;
        if ![
            self.outer_cosine_squared,
            self.inverse_cosine_square_span,
            shifted,
            value,
        ]
        .into_iter()
        .all(f32::is_finite)
        {
            return Err(invalid());
        }
        Ok(value.clamp(0., 1.))
    }
}

/// Static authored evaluation, including forward target references. This is not
/// the engine's animated dirty-object scheduler. Cyclic constraints require
/// runtime state and are explicitly unsupported here.
#[track_caller]
pub fn evaluate_tree(
    tree: &Tree<'_>,
    segments: &[Segment<'_>],
    runtime_root: crate::transform::NodeMatrices,
    mode: crate::transform::ScaleFlagMode,
    max_nodes: usize,
) -> io::Result<Vec<Option<crate::transform::NodeMatrices>>> {
    evaluate_tree_with(tree, segments, runtime_root, mode, max_nodes, |_, local| {
        (local, None)
    })
}

#[track_caller]
pub fn evaluate_tree_with<F>(
    tree: &Tree<'_>,
    segments: &[Segment<'_>],
    runtime_root: crate::transform::NodeMatrices,
    mode: crate::transform::ScaleFlagMode,
    max_nodes: usize,
    mut local_for_node: F,
) -> io::Result<Vec<Option<crate::transform::NodeMatrices>>>
where
    F: FnMut(
        usize,
        lycoris_formats::ssf::TransformChannels,
    ) -> (lycoris_formats::ssf::TransformChannels, Option<f32>),
{
    let evaluation_caller = std::panic::Location::caller();
    let invalid = |message| io::Error::new(io::ErrorKind::InvalidData, message);
    if tree.nodes.len() > max_nodes {
        return Err(invalid("light hierarchy node budget exceeded"));
    }
    let hierarchy = tree.hierarchy()?;
    let lights = bind(tree, segments, max_nodes)?;
    let cameras = crate::camera::bind(tree, segments, max_nodes)?;
    let count = tree.nodes.len();
    let mut bindings = Vec::new();
    bindings
        .try_reserve_exact(count)
        .map_err(io::Error::other)?;
    bindings.resize(count, None);
    for light in &lights {
        bindings[light.node_index] = Some(light);
    }
    let mut camera_bindings = Vec::new();
    camera_bindings
        .try_reserve_exact(count)
        .map_err(io::Error::other)?;
    camera_bindings.resize(count, None);
    for camera in &cameras {
        camera_bindings[camera.node_index] = Some(camera);
    }
    let mut result = Vec::new();
    result.try_reserve_exact(count).map_err(io::Error::other)?;
    result.resize(count, None::<crate::transform::NodeMatrices>);
    let mut state = Vec::new();
    state.try_reserve_exact(count).map_err(io::Error::other)?;
    state.resize(count, 0u8);
    let mut stack = Vec::new();
    stack.try_reserve_exact(count).map_err(io::Error::other)?;
    for start in 0..count {
        if state[start] == 2 {
            continue;
        }
        state[start] = 1;
        stack.push((start, 0usize));
        while let Some((index, next)) = stack.last_mut() {
            let index = *index;
            let node = &tree.nodes[index];

            let supported = (matches!(node.category(), 0 | 2)
                && matches!(node.node_type(), 1 | 2 | 3 | 6 | 9 | 18 | 19))
                || crate::transform::composes_hierarchy_matrix(node.category(), node.node_type());
            if supported && *next < 2 {
                let dependency = if *next == 0 {
                    hierarchy.parents[index]
                } else {
                    bindings[index]
                        .and_then(|light| light.target_node)
                        .or_else(|| camera_bindings[index].and_then(|camera| camera.target_node))
                };
                *next += 1;
                if let Some(dependency) = dependency {
                    match state[dependency] {
                        0 => {
                            state[dependency] = 1;
                            stack.push((dependency, 0));
                        }
                        1 => {
                            return Err(io::Error::new(
                                io::ErrorKind::Unsupported,
                                format!("cyclic light dependency {index} -> {dependency}"),
                            ));
                        }
                        _ => {}
                    }
                }
                continue;
            }
            if node.category() == 3 {
                result[index] = Some(runtime_root);
            } else if supported {
                let required = |dependency: usize| {
                    result[dependency].ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::Unsupported,
                            format!("node {index} has unresolved dependency {dependency}"),
                        )
                    })
                };
                let parent_base = hierarchy.parents[index]
                    .map(|p| required(p).map(|m| m.base))
                    .transpose()?;
                let loaded_local =
                    crate::transform::created_transform(node.node_type(), node.local_transform()?);
                let (posed_local, posed_roll) = local_for_node(index, loaded_local);
                let target = bindings[index]
                    .and_then(|light| light.target_node.map(|target| (light.target_roll, target)))
                    .or_else(|| {
                        camera_bindings[index].and_then(|camera| {
                            camera
                                .target_node
                                .map(|target| (camera.target_roll, target))
                        })
                    })
                    .map(|(roll, target)| {
                        let world = required(target)?.world;
                        Ok::<_, io::Error>((
                            [world[0][3], world[1][3], world[2][3]],
                            posed_roll
                                .or(roll)
                                .ok_or_else(|| invalid("missing light target roll"))?,
                        ))
                    })
                    .transpose()?;
                let mut transform = TransformState {
                    local: posed_local,
                    pivot: crate::transform::created_transform(
                        node.node_type(),
                        node.pivot_transform()?,
                    ),
                    parent_base,
                    authored_flags: node.authored_render_flags()?,
                    scale_mode: mode,
                };
                if camera_bindings[index].is_some() {
                    transform.local.rotation =
                        crate::camera::loaded_rotation(transform.local.rotation)?;
                }
                let node_context = |error: io::Error| {
                    io::Error::new(
                        error.kind(),
                        format!(
                            "{error}; light_tree_caller={evaluation_caller}; node={index} node_offset={:#x} category={} type={} name={:?} parent={:?}; loaded_local={loaded_local:?} loaded_scale_bits={:08x?}; posed_local={posed_local:?} posed_scale_bits={:08x?}; posed_roll={posed_roll:?}",
                            node.offset,
                            node.category(),
                            node.node_type(),
                            node.name.map(String::from_utf8_lossy),
                            hierarchy.parents[index],
                            loaded_local.scale.map(f32::to_bits),
                            posed_local.scale.map(f32::to_bits),
                        ),
                    )
                };
                result[index] = Some(if bindings[index].is_some() {
                    transform.prepare(target).map_err(&node_context)?
                } else {
                    let mut matrices = crate::transform::compose_node(
                        transform.local,
                        transform.pivot,
                        parent_base.as_ref(),
                        transform.authored_flags,
                        mode,
                    )
                    .map_err(node_context)?;
                    if camera_bindings[index].is_some()
                        && let Some((position, roll)) = target
                    {
                        crate::camera::apply_target_world(&mut matrices, position, roll)?;
                    }
                    matrices
                });
            }
            state[index] = 2;
            stack.pop();
        }
    }
    Ok(result)
}

#[derive(Debug, Clone, Copy)]
pub struct TransformState {
    pub local: lycoris_formats::ssf::TransformChannels,
    pub pivot: lycoris_formats::ssf::TransformChannels,
    pub parent_base: Option<crate::skin::MatrixRows>,
    pub authored_flags: u16,
    pub scale_mode: crate::transform::ScaleFlagMode,
}

impl TransformState {
    pub fn prepare(
        &mut self,
        target: Option<([f32; 3], f32)>,
    ) -> io::Result<crate::transform::NodeMatrices> {
        let compose = |local| {
            crate::transform::compose_node(
                local,
                self.pivot,
                self.parent_base.as_ref(),
                self.authored_flags,
                self.scale_mode,
            )
        };
        let first = compose(self.local)?;
        if let Some((position, roll)) = target {
            let mut local = self.local;
            let origin = [first.world[0][3], first.world[1][3], first.world[2][3]];
            local.rotation = target_quaternion(origin, position, roll)?;
            let rebuilt = compose(local)?;
            BaseParameters::from_world(&rebuilt.world)?;
            self.local = local;
            Ok(rebuilt)
        } else {
            BaseParameters::from_world(&first.world)?;
            Ok(first)
        }
    }
}

pub fn euler_y_quaternion(angles: [f32; 3]) -> io::Result<[f32; 4]> {
    fn normalize(q: [f32; 4]) -> io::Result<[f32; 4]> {
        let square = ((q[0] * q[0] + q[1] * q[1]) + q[2] * q[2]) + q[3] * q[3];
        if !square.is_finite() || square <= 0. {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "singular light quaternion normalization",
            ));
        }
        let inverse = 1. / square.sqrt();
        Ok(q.map(|value| value * inverse))
    }
    let mut axes = [[0.; 4]; 3];
    for (index, angle) in angles.into_iter().enumerate() {
        let [cosine, sine] = crate::trig::precious_sincos(angle * 0.5)?;
        let mut quaternion = [0. * sine, 0. * sine, 0. * sine, cosine];
        quaternion[index] = sine;
        axes[index] = normalize(quaternion)?;
    }
    let multiply = |a: [f32; 4], b: [f32; 4]| {
        [
            (a[1] * b[2] + (a[3] * b[0] + b[3] * a[0])) - a[2] * b[1],
            (a[2] * b[0] + (a[3] * b[1] + b[3] * a[1])) - a[0] * b[2],
            (a[0] * b[1] + (a[3] * b[2] + b[3] * a[2])) - a[1] * b[0],
            ((a[3] * b[3] - a[0] * b[0]) - a[1] * b[1]) - a[2] * b[2],
        ]
    };
    normalize(multiply(multiply(axes[1], axes[0]), axes[2]))
}

pub fn target_quaternion(position: [f32; 3], target: [f32; 3], roll: f32) -> io::Result<[f32; 4]> {
    let angles = target_angles(position, target, roll)?;
    euler_y_quaternion([angles[0], angles[1], angles[2]])
}

pub fn target_angles(position: [f32; 3], target: [f32; 3], roll: f32) -> io::Result<[f32; 4]> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "nonfinite light target-angle arithmetic",
        )
    };
    if !position
        .into_iter()
        .chain(target)
        .chain([roll])
        .all(f32::is_finite)
    {
        return Err(invalid());
    }
    let dx = target[0] - position[0];
    let dy = target[1] - position[1];
    let dz = target[2] - position[2];
    let x_square = dx * dx;
    let y_square = dy * dy;
    if ![dx, dy, dz, x_square, y_square]
        .into_iter()
        .all(f32::is_finite)
    {
        return Err(invalid());
    }
    let (pitch, yaw) = if x_square == 0. && y_square == 0. {
        (
            f32::from_bits(if dz < 0. { 0x3fc9_0fdb } else { 0xbfc9_0fdb }),
            0.,
        )
    } else {
        let sum = x_square + y_square;
        if !sum.is_finite() {
            return Err(invalid());
        }
        ((-dz).atan2(sum.sqrt()), dx.atan2(dy))
    };
    Ok([pitch, roll, yaw, 1.])
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BaseParameters {
    pub position: [f32; 4],
    pub direction: [f32; 4],
}

impl BaseParameters {
    pub fn from_world(world: &crate::skin::MatrixRows) -> io::Result<Self> {
        let position = [world[0][3], world[1][3], world[2][3], 1.];
        let direction = [world[0][1], world[1][1], world[2][1], 1.];
        if !position.into_iter().chain(direction).all(f32::is_finite) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "nonfinite cached light parameters",
            ));
        }
        Ok(Self {
            position,
            direction,
        })
    }

    /// Directional shadow projection uses cached +Y; the manager's negated
    /// directional lighting vector is a different consumer. Spot uses position.
    pub fn shadow_light(self, kind: u8) -> io::Result<crate::shadow::Light> {
        match kind {
            0 => Ok(crate::shadow::Light::Directional([
                self.direction[0],
                self.direction[1],
                self.direction[2],
            ])),
            1 | 2 => Ok(crate::shadow::Light::Omni(self.position)),
            _ => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "unknown authored light kind",
            )),
        }
    }
}

#[derive(Debug)]
pub struct BoundLight<'a> {
    pub node_index: usize,
    pub segment_index: usize,
    pub target_node: Option<usize>,
    pub target_roll: Option<f32>,
    pub name: Option<&'a [u8]>,
    pub record: LightRecord,
}

/// Preserve FSS order and identities; a shared TGIL record can bind many nodes.
pub fn bind<'a>(
    tree: &Tree<'a>,
    segments: &[Segment<'_>],
    max_lights: usize,
) -> io::Result<Vec<BoundLight<'a>>> {
    let invalid = |message| io::Error::new(io::ErrorKind::InvalidData, message);
    let mut result = Vec::new();
    for (node_index, node) in tree.nodes.iter().enumerate() {
        if !matches!(node.category(), 0 | 2) || node.node_type() != 2 {
            continue;
        }
        if result.len() >= max_lights {
            return Err(invalid("scene light budget exceeded"));
        }
        let segment_index = node
            .referenced_segment(segments)?
            .ok_or_else(|| invalid("light node references missing segment"))?;
        let segment = &segments[segment_index];
        if segment.magic != *b"TGIL" {
            return Err(invalid("light node references non-TGIL segment"));
        }
        let payload = segment
            .data
            .get(16..)
            .ok_or_else(|| invalid("truncated light segment header"))?;
        let record = lycoris_formats::tgil::parse(payload)?;
        let target_node = if record.target_node == 0 {
            None
        } else {
            let index = record.target_node as usize;
            if index >= tree.nodes.len() {
                return Err(invalid("light target outside FSS tree"));
            }
            Some(index)
        };
        let target_roll = if target_node.is_some() {
            Some(node.floats::<1>(0x24)?[0])
        } else {
            None
        };
        result.try_reserve(1).map_err(io::Error::other)?;
        result.push(BoundLight {
            node_index,
            segment_index,
            target_node,
            target_roll,
            name: node.name,
            record,
        });
    }
    Ok(result)
}
