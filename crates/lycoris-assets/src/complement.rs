use crate::animation::{
    Pose, PoseKind, Refusal, Sample, SampleError, Scratch, fast_slerp, pose_kind, rotation_blend,
    squad_slerp, try_sample_channel,
};
use lycoris_formats::fas::{
    Animation, COMP_ROT_SCALE, Channel, ControllerClass, Keys, LOW_COMP_ROT_SCALE, QuaternionKey,
    SquadKey, VectorKey,
};
use std::io;

pub const COMP_ROT_QUANTISE_SCALE: f32 = 32768.0;

pub const LOW_COMP_ROT_QUANTISE_SCALE: f32 = f32::from_bits(0x4aff_fffe);

pub fn stamps_complement(type_id: i16) -> bool {
    !matches!(type_id,
        25..=29 | 36 | 48..=61 | 73..=75 | 79..=188 | 324..=335)
}

// ---------------------------------------------------------------------------
// The stamped point
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ComplementPoint {
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
}

/// A stamped value frozen from one native controller entry's target or
/// modifier at the switch. The target identity is resolved by the caller.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EntryStamp {
    Scalar(f32),
    Vector([f32; 3]),
}

/// Every node's stamped transform, in one contiguous reusable store.
///
/// Two of these live in a character: the *applied* state, refreshed from each
/// tick's pose, and the *complement* copy frozen at the switch. Neither
/// allocates after [`Snapshot::prepare`].
#[derive(Debug, Default, Clone)]
pub struct Snapshot {
    nodes: usize,
    positions: Vec<[f32; 3]>,
    rotations: Vec<[f32; 4]>,
    scales: Vec<[f32; 3]>,
    stamped: Vec<bool>,

    channel_stamps: Option<Vec<Vec<Option<EntryStamp>>>>,
}
impl Snapshot {
    /// Size for a tree of `nodes` nodes, once.
    pub fn prepare(nodes: usize) -> io::Result<Self> {
        let mut snapshot = Self {
            nodes,
            ..Self::default()
        };
        fn fill<T: Clone>(target: &mut Vec<T>, value: T, count: usize) -> io::Result<()> {
            target.try_reserve_exact(count).map_err(io::Error::other)?;
            target.resize(count, value);
            Ok(())
        }
        fill(&mut snapshot.positions, [0.0; 3], nodes)?;
        fill(&mut snapshot.rotations, [0.0, 0.0, 0.0, 1.0], nodes)?;
        fill(&mut snapshot.scales, [1.0; 3], nodes)?;
        fill(&mut snapshot.stamped, false, nodes)?;
        Ok(snapshot)
    }
    /// Size per-entry value stamps for a parsed controller list. These
    /// belong to the incoming controller, unlike the persistent node poses.
    pub fn prepare_channel_stamps(&mut self, animation: &Animation<'_>) -> io::Result<()> {
        let same = self.channel_stamps.as_ref().is_some_and(|rows| {
            rows.len() == animation.tracks.len()
                && rows
                    .iter()
                    .zip(&animation.tracks)
                    .all(|(row, track)| row.len() == track.channels.len())
        });
        if same {
            self.clear_channel_stamps();
            return Ok(());
        }
        let mut rows = Vec::new();
        rows.try_reserve_exact(animation.tracks.len())
            .map_err(io::Error::other)?;
        for track in &animation.tracks {
            let mut row = Vec::new();
            row.try_reserve_exact(track.channels.len())
                .map_err(io::Error::other)?;
            row.resize(track.channels.len(), None);
            rows.push(row);
        }
        self.channel_stamps = Some(rows);
        Ok(())
    }
    /// Drop previous entry stamps before publishing the next frozen capture.
    pub fn clear_channel_stamps(&mut self) {
        if let Some(rows) = &mut self.channel_stamps {
            for row in rows {
                row.fill(None);
            }
        }
    }
    /// Install a value read from the entry's actual native target or modifier.
    pub fn set_channel_stamp(
        &mut self,
        track: usize,
        channel: usize,
        value: EntryStamp,
    ) -> io::Result<()> {
        let slot = self
            .channel_stamps
            .as_mut()
            .and_then(|rows| rows.get_mut(track))
            .and_then(|row| row.get_mut(channel))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "complement entry outside prepared layout",
                )
            })?;
        *slot = Some(value);
        Ok(())
    }
    pub fn channel_stamp(&self, track: usize, channel: usize) -> Option<EntryStamp> {
        self.channel_stamps
            .as_ref()?
            .get(track)?
            .get(channel)
            .copied()
            .flatten()
    }
    pub fn nodes(&self) -> usize {
        self.nodes
    }
    pub fn prepare_in_place(&mut self, nodes: usize) -> io::Result<()> {
        if self.nodes == nodes {
            return Ok(());
        }
        fn resize<T: Clone>(target: &mut Vec<T>, value: T, count: usize) -> io::Result<()> {
            target
                .try_reserve_exact(count.saturating_sub(target.len()))
                .map_err(io::Error::other)?;
            target.resize(count, value);
            Ok(())
        }
        resize(&mut self.positions, [0.0; 3], nodes)?;
        resize(&mut self.rotations, [0.0, 0.0, 0.0, 1.0], nodes)?;
        resize(&mut self.scales, [1.0; 3], nodes)?;
        resize(&mut self.stamped, false, nodes)?;
        self.nodes = nodes;
        Ok(())
    }
    /// Forget every stamp. The stored transforms stay, because a node an
    /// earlier clip drove keeps that value on the console.
    pub fn clear_stamps(&mut self) {
        self.stamped.fill(false);
    }
    /// Seed a node's authored transform, so a node no clip has touched still
    /// answers with what `obj+0x20/+0x30/+0x40` hold.
    pub fn seed(&mut self, node: usize, point: ComplementPoint) {
        self.write(node, point, false);
    }
    /// Record a node's live transform, the way an applied pose writes it.
    pub fn stamp(&mut self, node: usize, point: ComplementPoint) {
        self.write(node, point, true);
    }
    fn write(&mut self, node: usize, point: ComplementPoint, stamped: bool) {
        if let (Some(p), Some(r), Some(s), Some(flag)) = (
            self.positions.get_mut(node),
            self.rotations.get_mut(node),
            self.scales.get_mut(node),
            self.stamped.get_mut(node),
        ) {
            *p = point.position;
            *r = point.rotation;
            *s = point.scale;
            *flag = stamped;
        }
    }
    pub fn point(&self, node: usize) -> Option<ComplementPoint> {
        Some(ComplementPoint {
            position: *self.positions.get(node)?,
            rotation: *self.rotations.get(node)?,
            scale: *self.scales.get(node)?,
        })
    }
    /// True when some pose has written this node since [`Snapshot::prepare`].
    pub fn is_stamped(&self, node: usize) -> bool {
        self.stamped.get(node).copied().unwrap_or(false)
    }

    pub fn copy_from(&mut self, applied: &Snapshot) -> io::Result<()> {
        if applied.nodes != self.nodes {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "complement snapshot was prepared for a different node count",
            ));
        }
        self.positions.copy_from_slice(&applied.positions);
        self.rotations.copy_from_slice(&applied.rotations);
        self.scales.copy_from_slice(&applied.scales);
        self.stamped.copy_from_slice(&applied.stamped);
        self.clear_channel_stamps();
        Ok(())
    }

    pub fn apply_pose(&mut self, binding: &Binding, pose: &Pose) {
        for track in 0..pose.tracks() {
            let Some(node) = binding.node(track) else {
                continue;
            };
            let (Some(p), Some(r), Some(s), Some(flag)) = (
                self.positions.get_mut(node),
                self.rotations.get_mut(node),
                self.scales.get_mut(node),
                self.stamped.get_mut(node),
            ) else {
                continue;
            };
            let mut touched = false;
            if let Some(value) = pose.position(track) {
                *p = value;
                touched = true;
            }
            for (lane, value) in pose.position_axis(track).iter().enumerate() {
                if let (Some(value), Some(slot)) = (value, p.get_mut(lane)) {
                    *slot = *value;
                    touched = true;
                }
            }
            if let Some(value) = pose.rotation(track) {
                *r = value;
                touched = true;
            }
            if let Some(value) = pose.scale(track) {
                *s = value;
                touched = true;
            }
            *flag |= touched;
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct Binding {
    nodes: Vec<Option<u32>>,
    channel_nodes: Option<Vec<Vec<Option<usize>>>>,
}
impl Binding {
    pub fn rebind_names(&mut self, track_names: &[&[u8]], node_names: &[&[u8]]) -> io::Result<()> {
        self.channel_nodes = None;
        self.nodes.clear();
        self.nodes
            .try_reserve(track_names.len())
            .map_err(io::Error::other)?;
        for name in track_names {
            self.nodes.push(
                node_names
                    .iter()
                    .position(|candidate| *candidate == *name)
                    .and_then(|index| u32::try_from(index).ok()),
            );
        }
        Ok(())
    }
    pub fn rebind_with(
        &mut self,
        tracks: usize,
        mut resolve: impl FnMut(usize) -> Option<usize>,
    ) -> io::Result<()> {
        self.channel_nodes = None;
        self.nodes.clear();
        self.nodes
            .try_reserve(tracks.saturating_sub(self.nodes.capacity()))
            .map_err(io::Error::other)?;
        for track in 0..tracks {
            self.nodes
                .push(resolve(track).and_then(|node| u32::try_from(node).ok()));
        }
        Ok(())
    }
    pub fn rebind_identity(&mut self, tracks: usize) -> io::Result<()> {
        self.rebind_with(tracks, Some)
    }

    pub fn by_name(animation: &Animation<'_>, node_names: &[&[u8]]) -> io::Result<Self> {
        let mut nodes = Vec::new();
        nodes
            .try_reserve_exact(animation.tracks.len())
            .map_err(io::Error::other)?;
        for track in &animation.tracks {
            let name = track.name_bytes();
            let found = node_names
                .iter()
                .position(|candidate| *candidate == name)
                .and_then(|index| u32::try_from(index).ok());
            nodes.push(found);
        }
        Ok(Self {
            nodes,
            channel_nodes: None,
        })
    }
    /// Bind every track to itself: the identity used when the caller keeps its
    /// snapshot per track rather than per node.
    pub fn identity(tracks: usize) -> io::Result<Self> {
        let mut nodes = Vec::new();
        nodes.try_reserve_exact(tracks).map_err(io::Error::other)?;
        for index in 0..tracks {
            nodes.push(u32::try_from(index).ok());
        }
        Ok(Self {
            nodes,
            channel_nodes: None,
        })
    }

    pub fn rebind_channels(&mut self, channels: &[Vec<Option<usize>>]) -> io::Result<()> {
        self.nodes.clear();
        self.nodes
            .try_reserve(channels.len())
            .map_err(io::Error::other)?;
        self.nodes.resize(channels.len(), None);
        let rows = self.channel_nodes.get_or_insert_with(Vec::new);
        rows.try_reserve(channels.len().saturating_sub(rows.len()))
            .map_err(io::Error::other)?;
        rows.resize_with(channels.len(), Vec::new);
        for (row, source) in rows.iter_mut().zip(channels) {
            row.clear();
            row.try_reserve(source.len()).map_err(io::Error::other)?;
            row.extend_from_slice(source);
        }
        Ok(())
    }
    pub fn channel_node(&self, track: usize, channel: usize) -> Option<usize> {
        match &self.channel_nodes {
            Some(rows) => rows.get(track)?.get(channel).copied().flatten(),
            None => self.node(track),
        }
    }
    pub fn tracks(&self) -> usize {
        self.nodes.len()
    }
    pub fn node(&self, track: usize) -> Option<usize> {
        self.nodes.get(track).copied().flatten().map(|n| n as usize)
    }
}

// ---------------------------------------------------------------------------
// The compressed-rotation quantisation
// ---------------------------------------------------------------------------

pub fn comp_rot_quantise(quaternion: [f32; 4]) -> [i16; 3] {
    let negate = quaternion[3] < 0.0;
    let mut out = [0i16; 3];
    for (lane, slot) in out.iter_mut().enumerate() {
        let scaled = COMP_ROT_QUANTISE_SCALE * quaternion[lane];
        // `cvt.w.s` truncates; a non-finite or out-of-range value would saturate
        // on the EE, and the clamp below reaches the same two endpoints.
        let mut integer = if scaled.is_finite() {
            scaled as i64
        } else if scaled > 0.0 {
            i64::from(i32::MAX)
        } else {
            i64::from(i32::MIN)
        };
        if negate {
            integer = -integer;
        }
        *slot = integer.clamp(-32768, 32767) as i16;
    }
    out
}

/// The 15-bit key back to a unit quaternion: `w = +sqrt(1 - x² - y² - z²)`.
/// The same spelling `CompRotKey::quaternion` uses for a file key, so the
/// snapshot and the key it blends toward are dequantised identically.
pub fn comp_rot_dequantise(components: [i16; 3]) -> [f32; 4] {
    let x = f32::from(components[0]) * COMP_ROT_SCALE;
    let y = f32::from(components[1]) * COMP_ROT_SCALE;
    let z = f32::from(components[2]) * COMP_ROT_SCALE;
    [x, y, z, (1.0 - x * x - y * y - z * z).max(0.0).sqrt()]
}

pub fn comp_rot_complement_time(blend: f32) -> f32 {
    let negated = -blend;
    let truncated = if negated.is_finite() {
        negated as i64
    } else {
        0
    };
    f32::from(((truncated as i32) & 0xFFFF) as u16 as i16)
}

pub fn low_comp_rot_quantise(quaternion: [f32; 4]) -> [i32; 3] {
    let negate = quaternion[3] < 0.0;
    std::array::from_fn(|lane| {
        let scaled = LOW_COMP_ROT_QUANTISE_SCALE * quaternion[lane];
        let mut integer = if scaled.is_finite() {
            scaled as i64
        } else if scaled > 0.0 {
            i64::from(i32::MAX)
        } else {
            i64::from(i32::MIN)
        };
        if negate {
            integer = -integer;
        }
        integer.clamp(-8_388_608, 8_388_607) as i32
    })
}

/// Decode the setter's 24-bit snapshot with the same lane scale and positive
/// square-root reconstruction as a source LowCompRotKey.
pub fn low_comp_rot_dequantise(components: [i32; 3]) -> [f32; 4] {
    let x = components[0] as f32 * LOW_COMP_ROT_SCALE;
    let y = components[1] as f32 * LOW_COMP_ROT_SCALE;
    let z = components[2] as f32 * LOW_COMP_ROT_SCALE;
    [x, y, z, (1.0 - x * x - y * y - z * z).max(0.0).sqrt()]
}

pub fn low_comp_rot_complement_time(blend: f32) -> f32 {
    let truncated = if blend.is_finite() {
        (-blend) as i32
    } else {
        0
    };
    ((truncated << 8) >> 8) as f32
}

// ---------------------------------------------------------------------------
// The weight curve
// ---------------------------------------------------------------------------

/// How a class divides the complement segment when its two times coincide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpanRule {
    UnitWhenZero,

    ZeroWhenZero,

    Raw,
}

fn span_rule(class: ControllerClass) -> SpanRule {
    match class {
        ControllerClass::VectorHermite | ControllerClass::FloatHermite => SpanRule::UnitWhenZero,
        ControllerClass::VectorLinear | ControllerClass::FloatLinear => SpanRule::ZeroWhenZero,
        _ => SpanRule::Raw,
    }
}

fn parameter(t: f32, t0: f32, t1: f32, rule: SpanRule) -> f32 {
    let span = t1 - t0;
    match rule {
        SpanRule::UnitWhenZero => (t - t0) / if span == 0.0 { 1.0 } else { span },
        SpanRule::ZeroWhenZero => {
            if span == 0.0 {
                0.0
            } else {
                (t - t0) / span
            }
        }
        SpanRule::Raw => (t - t0) / span,
    }
}

/// The segment parameter between the complement point at `-T` and key 0, with
/// the class's own zero-span rule and the compressed class's truncated time.
///
/// There is **no clamp**: the engine has none, so a counter below `-T`
/// extrapolates exactly as the console would.
pub fn complement_parameter(class: ControllerClass, t: f32, blend: f32, key0_time: f32) -> f32 {
    let t0 = match class {
        ControllerClass::CompRot => comp_rot_complement_time(blend),
        ControllerClass::LowCompRot => low_comp_rot_complement_time(blend),
        _ => -blend,
    };
    parameter(t, t0, key0_time, span_rule(class))
}

fn hermite_from_snapshot(p0: f32, p1: f32, m1: f32, s: f32) -> f32 {
    let two_s = 2.0 * s;
    let minus_one = s - 1.0;
    let h00 = (minus_one * minus_one) * (1.0 + two_s);
    let h01 = (s * s) * (3.0 - two_s);
    let h11 = minus_one * (s * s);

    ((h00 * p0) + (h01 * p1)) + (h11 * m1)
}

// ---------------------------------------------------------------------------
// Per-class complement evaluation
// ---------------------------------------------------------------------------

fn first_vector(keys: &[VectorKey]) -> Result<&VectorKey, Refusal> {
    keys.first().ok_or(Refusal::NoKeys)
}
fn first_quaternion(keys: &[QuaternionKey]) -> Result<&QuaternionKey, Refusal> {
    keys.first().ok_or(Refusal::NoKeys)
}
fn first_squad(keys: &[SquadKey]) -> Result<&SquadKey, Refusal> {
    keys.first().ok_or(Refusal::NoKeys)
}

pub fn complement_position(
    channel: &Channel<'_>,
    t: f32,
    blend: f32,
    snapshot: [f32; 3],
) -> Result<[f32; 3], Refusal> {
    let Keys::Vector(keys) = &channel.keys else {
        return Err(Refusal::NonNumeric);
    };
    let key = first_vector(keys)?;
    match channel.class {
        Some(ControllerClass::VectorHermite) => {
            let Some(tangent) = key.tangent_in else {
                return Err(Refusal::ComplementTangent);
            };
            let s = complement_parameter(ControllerClass::VectorHermite, t, blend, key.time);
            Ok(std::array::from_fn(|lane| {
                hermite_from_snapshot(snapshot[lane], key.value[lane], tangent[lane], s)
            }))
        }
        Some(ControllerClass::VectorLinear) => {
            let s = complement_parameter(ControllerClass::VectorLinear, t, blend, key.time);
            Ok(std::array::from_fn(|lane| {
                snapshot[lane] + s * (key.value[lane] - snapshot[lane])
            }))
        }
        _ => Err(Refusal::NonNumeric),
    }
}

pub fn complement_scalar(
    channel: &Channel<'_>,
    t: f32,
    blend: f32,
    snapshot: f32,
) -> Result<f32, Refusal> {
    let Keys::Float(keys) = &channel.keys else {
        return Err(Refusal::NonNumeric);
    };
    let key = keys.first().ok_or(Refusal::NoKeys)?;
    match channel.class {
        Some(ControllerClass::FloatHermite) => {
            let Some(tangent) = key.tangent_in else {
                return Err(Refusal::ComplementTangent);
            };
            let s = complement_parameter(ControllerClass::FloatHermite, t, blend, key.time);
            Ok(hermite_from_snapshot(snapshot, key.value, tangent, s))
        }
        Some(ControllerClass::FloatLinear) => {
            let s = complement_parameter(ControllerClass::FloatLinear, t, blend, key.time);
            Ok(snapshot + s * (key.value - snapshot))
        }
        _ => Err(Refusal::NonNumeric),
    }
}

pub fn complement_rotation(
    channel: &Channel<'_>,
    t: f32,
    blend: f32,
    snapshot: [f32; 4],
) -> Result<[f32; 4], Refusal> {
    match (&channel.keys, channel.class) {
        (Keys::Quaternion(keys), Some(ControllerClass::QuaternionHermite)) => {
            let key = first_quaternion(keys)?;
            let s = complement_parameter(ControllerClass::QuaternionHermite, t, blend, key.time);
            Ok(fast_slerp(
                snapshot,
                key.value,
                rotation_blend(s, 0.0, key.tangent_in),
            ))
        }
        (Keys::Quaternion(keys), Some(ControllerClass::QuaternionLinear)) => {
            let key = first_quaternion(keys)?;
            let s = complement_parameter(ControllerClass::QuaternionLinear, t, blend, key.time);
            Ok(fast_slerp(snapshot, key.value, s))
        }
        (Keys::Squad(keys), Some(ControllerClass::Squad)) => {
            let key = first_squad(keys)?;
            let s = complement_parameter(ControllerClass::Squad, t, blend, key.time);

            let tangent = squad_slerp([0.0; 4], key.auxiliary, s);
            if tangent.iter().all(|lane| *lane == 0.0) {
                return Err(Refusal::ComplementSquadZeroTangent);
            }
            let inner = squad_slerp(snapshot, key.value, s);
            Ok(squad_slerp(inner, tangent, (2.0 * (1.0 - s)) * s))
        }
        (Keys::CompRot(keys), _) => {
            let key = keys.first().ok_or(Refusal::NoKeys)?;
            let s = complement_parameter(ControllerClass::CompRot, t, blend, key.time_frames());
            Ok(fast_slerp(
                comp_rot_dequantise(comp_rot_quantise(snapshot)),
                key.quaternion(),
                s,
            ))
        }
        (Keys::LowCompRot(keys), _) => {
            let key = keys.first().ok_or(Refusal::NoKeys)?;
            let s = complement_parameter(ControllerClass::LowCompRot, t, blend, key.time_frames());
            Ok(fast_slerp(
                low_comp_rot_dequantise(low_comp_rot_quantise(snapshot)),
                key.quaternion(),
                s,
            ))
        }
        _ => Err(Refusal::NonNumeric),
    }
}

pub fn first_key_time(channel: &Channel<'_>) -> Option<f32> {
    match &channel.keys {
        Keys::Vector(k) => k.first().map(|key| key.time),
        Keys::Float(k) => k.first().map(|key| key.time),
        Keys::Quaternion(k) => k.first().map(|key| key.time),
        Keys::Squad(k) => k.first().map(|key| key.time),
        Keys::CompRot(k) => k.first().map(|key| key.time_frames()),
        Keys::LowCompRot(k) => k.first().map(|key| key.time_frames()),
        Keys::Named(k) => k.first().map(|key| key.time),
        Keys::LookAt(_) => Some(0.0),
        Keys::Undecoded => None,
    }
}

/// True when the frame is inside the complement segment, i.e. below the
/// channel's first key.
///
/// The test is `t < firstKey.time`, **not** `t < 0`: a channel whose first key
/// sits after frame 0 keeps blending past the zero crossing, which is what
/// 1,665 channels of the character corpus do.
pub fn in_complement_region(channel: &Channel<'_>, frame: f32) -> bool {
    first_key_time(channel).is_some_and(|time| frame < time)
}

pub fn to_max_euler(quaternion: [f32; 4]) -> Result<[f32; 3], Refusal> {
    let square = ((quaternion[0] * quaternion[0] + quaternion[1] * quaternion[1])
        + quaternion[2] * quaternion[2])
        + quaternion[3] * quaternion[3];
    if !square.is_finite() || square <= 0.0 {
        return Err(Refusal::ComplementEulerStamp);
    }
    let inverse = 1.0 / square.sqrt();
    let [x, y, z, w] = quaternion.map(|value| value * inverse);
    let xx = x * x;
    let yy = y * y;
    let zz = z * z;
    let ww = w * w;
    let xy = 2.0 * x * y;
    let wz = 2.0 * w * z;
    let xz = 2.0 * x * z;
    let wy = 2.0 * w * y;
    let yz = 2.0 * y * z;
    let wx = 2.0 * w * x;
    let m00 = ((ww + xx) - yy) - zz;
    let m01 = xy + wz;
    let m02 = xz - wy;
    let m11 = ((yy + ww) - xx) - zz;
    let m21 = yz - wx;
    let angle_z = -m01.clamp(-1.0, 1.0).asin();
    let cosine =
        crate::trig::precious_sincos(angle_z).map_err(|_| Refusal::ComplementEulerStamp)?[0];
    if cosine == 0.0 {
        return Ok([0.0, 0.0, angle_z]);
    }
    let mut angle_x = -(m11 / cosine).clamp(-1.0, 1.0).acos();
    if -cosine * m21 < 0.0 {
        angle_x = -angle_x;
    }
    let mut angle_y = (m00 / cosine).clamp(-1.0, 1.0).acos();
    if cosine * m02 > 0.0 {
        angle_y = -angle_y;
    }
    Ok([angle_x, angle_y, angle_z])
}

/// Sample one channel with the complement point armed.
///
/// Below the first key this is the complement segment; at or above it the
/// ordinary sampler runs, because the complement point is simply never
/// consulted again once `t >= firstKey.time`.
pub fn sample_channel_complement<'a>(
    channel: &'a Channel<'_>,
    frame: f32,
    blend: f32,
    point: &ComplementPoint,
    scratch: &mut Scratch,
) -> Result<Sample<'a>, SampleError> {
    sample_channel_complement_with_stamp(channel, frame, blend, point, None, scratch)
}

/// The native entry's non-transform source is supplied only after the
/// caller has captured it from that exact target/modifier.
pub fn sample_channel_complement_with_stamp<'a>(
    channel: &'a Channel<'_>,
    frame: f32,
    blend: f32,
    point: &ComplementPoint,
    entry_stamp: Option<EntryStamp>,
    scratch: &mut Scratch,
) -> Result<Sample<'a>, SampleError> {
    if !in_complement_region(channel, frame) {
        return try_sample_channel(channel, frame, scratch);
    }
    if !stamps_complement(channel.type_id) {
        // The jump table's loop-continue row: no complement point was written,
        // so the channel keeps whatever its own out-of-range nibble does.
        return try_sample_channel(channel, frame, scratch);
    }
    Ok(match pose_kind(channel) {
        PoseKind::Position => {
            Sample::Vector(complement_position(channel, frame, blend, point.position)?)
        }
        PoseKind::Scale => Sample::Vector(complement_position(channel, frame, blend, point.scale)?),
        PoseKind::Rotation => {
            Sample::Quaternion(complement_rotation(channel, frame, blend, point.rotation)?)
        }
        PoseKind::PositionAxis(lane) if usize::from(lane) < 3 => {
            let base = point
                .position
                .get(usize::from(lane))
                .copied()
                .unwrap_or(0.0);
            Sample::Scalar(complement_scalar(channel, frame, blend, base)?)
        }
        PoseKind::Scalar
            if matches!(channel.type_id, 14 | 15) && usize::from(channel.axis & 0xf) < 3 =>
        {
            let base = point.scale[usize::from(channel.axis & 0xf)];
            Sample::Scalar(complement_scalar(channel, frame, blend, base)?)
        }
        PoseKind::RotationAxis(lane) if usize::from(lane) < 3 => {
            let value = to_max_euler(point.rotation)?[usize::from(lane)];
            Sample::Scalar(complement_scalar(channel, frame, blend, value)?)
        }
        _ if (189..=323).contains(&channel.type_id)
            && channel.type_id != 309
            && matches!(channel.keys, Keys::Float(_)) =>
        {
            let Keys::Float(keys) = &channel.keys else {
                unreachable!()
            };
            let base = keys.first().ok_or(Refusal::NoKeys)?.value;
            Sample::Scalar(complement_scalar(channel, frame, blend, base)?)
        }
        _ if (189..=323).contains(&channel.type_id)
            && channel.type_id != 309
            && matches!(channel.keys, Keys::Vector(_)) =>
        {
            let Keys::Vector(keys) = &channel.keys else {
                unreachable!()
            };
            let base = keys.first().ok_or(Refusal::NoKeys)?.value;
            Sample::Vector(complement_position(channel, frame, blend, base)?)
        }
        _ if matches!(channel.keys, Keys::Float(_)) => {
            let Some(EntryStamp::Scalar(base)) = entry_stamp else {
                return Err(Refusal::ComplementFloatStamp.into());
            };
            Sample::Scalar(complement_scalar(channel, frame, blend, base)?)
        }
        _ if matches!(channel.keys, Keys::Vector(_)) => {
            let Some(EntryStamp::Vector(base)) = entry_stamp else {
                return Err(Refusal::ComplementFloatStamp.into());
            };
            Sample::Vector(complement_position(channel, frame, blend, base)?)
        }
        _ => return Err(Refusal::ComplementFloatStamp.into()),
    })
}

// ---------------------------------------------------------------------------
// The pose-level entry
// ---------------------------------------------------------------------------

/// One channel that could not be blended and so kept its ordinary sampled
/// value: a per-channel hard cut, recorded rather than silent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CutChannel {
    pub track: usize,
    pub channel: usize,
    pub type_id: i16,
    pub reason: Refusal,
}

/// What [`sample_complement_into`] did, in reusable storage.
#[derive(Debug, Default)]
pub struct ComplementReport {
    blended: usize,
    unbound: usize,
    cuts: Vec<CutChannel>,
}
impl ComplementReport {
    pub fn prepare(animation: &Animation<'_>) -> io::Result<Self> {
        let mut report = Self::default();
        report
            .cuts
            .try_reserve_exact(animation.channel_count())
            .map_err(io::Error::other)?;
        Ok(report)
    }
    pub fn clear(&mut self) {
        self.blended = 0;
        self.unbound = 0;
        self.cuts.clear();
    }
    /// Channels whose pose value came from the complement segment.
    pub fn blended(&self) -> usize {
        self.blended
    }

    pub fn unbound(&self) -> usize {
        self.unbound
    }
    pub fn cuts(&self) -> &[CutChannel] {
        &self.cuts
    }
}

/// What to do with a channel inside the complement region whose class has no
/// settled complement evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnknownPolicy {
    /// Keep the ordinary sampled value and record a [`CutChannel`]. Nothing is
    /// invented and nothing is dropped silently.
    Cut,
    /// Fail the whole pose. For a caller that would rather not draw at all than
    /// draw one channel cut.
    Refuse,
}

#[allow(clippy::too_many_arguments)]
pub fn sample_complement_into(
    animation: &Animation<'_>,
    frame: f32,
    blend: f32,
    snapshot: &Snapshot,
    binding: &Binding,
    policy: UnknownPolicy,
    include_script_only: bool,
    pose: &mut Pose,
    scratch: &mut Scratch,
    report: &mut ComplementReport,
) -> io::Result<()> {
    sample_complement_into_with_frames(
        animation,
        frame,
        blend,
        snapshot,
        binding,
        policy,
        include_script_only,
        pose,
        scratch,
        report,
        None,
    )
}

/// Native caller-selected per-entry frames, including parent-link fixup.
#[allow(clippy::too_many_arguments)]
pub fn sample_complement_into_with_frames(
    animation: &Animation<'_>,
    frame: f32,
    blend: f32,
    snapshot: &Snapshot,
    binding: &Binding,
    policy: UnknownPolicy,
    include_script_only: bool,
    pose: &mut Pose,
    scratch: &mut Scratch,
    report: &mut ComplementReport,
    entry_frames: Option<&[Vec<Option<f32>>]>,
) -> io::Result<()> {
    sample_complement_into_with_controller_state(
        animation,
        frame,
        blend,
        snapshot,
        binding,
        policy,
        include_script_only,
        pose,
        scratch,
        report,
        entry_frames,
        false,
    )
}

/// USA2201C8..2201D4 skips flagged entries after this controller's first
/// nonnegative application. This applies equally to ordinary and complement
/// stores; skipping an entry leaves the destination's retained value intact.
#[allow(clippy::too_many_arguments)]
pub fn sample_complement_into_with_controller_state(
    animation: &Animation<'_>,
    frame: f32,
    blend: f32,
    snapshot: &Snapshot,
    binding: &Binding,
    policy: UnknownPolicy,
    include_script_only: bool,
    pose: &mut Pose,
    scratch: &mut Scratch,
    report: &mut ComplementReport,
    entry_frames: Option<&[Vec<Option<f32>>]>,
    controller_nonnegative_applied: bool,
) -> io::Result<()> {
    if entry_frames.is_some_and(|rows| {
        rows.len() != animation.tracks.len()
            || rows
                .iter()
                .zip(&animation.tracks)
                .any(|(row, track)| row.len() != track.channels.len())
    }) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "complement frame decisions do not match the controller entries",
        ));
    }
    if blend.is_nan() || blend <= 0.0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a complement blend needs a positive length; T == 0 is the hard cut, \
             which is sample_into at the block's start frame",
        ));
    }
    if binding.tracks() != animation.tracks.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "binding was built for a different package",
        ));
    }
    if let Some(rows) = &binding.channel_nodes
        && rows
            .iter()
            .zip(&animation.tracks)
            .any(|(row, track)| row.len() != track.channels.len())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "complement channel binding count mismatch",
        ));
    }
    if snapshot.channel_stamps.as_ref().is_some_and(|rows| {
        rows.len() != animation.tracks.len()
            || rows
                .iter()
                .zip(&animation.tracks)
                .any(|(row, track)| row.len() != track.channels.len())
    }) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "complement entry stamp layout mismatch",
        ));
    }
    report.clear();
    let selected_frame = |track: usize, channel: usize| {
        if controller_nonnegative_applied
            && animation.tracks[track].channels[channel].per_object_flag != 0
        {
            None
        } else {
            entry_frames.map_or(Some(frame), |rows| rows[track][channel])
        }
    };
    crate::animation::sample_into_with_entry_frames(
        animation,
        include_script_only,
        pose,
        scratch,
        selected_frame,
    )?;
    for (track_index, track) in animation.tracks.iter().enumerate() {
        if track.script_only() && !include_script_only {
            continue;
        }
        for (channel_index, channel) in track.channels.iter().enumerate() {
            let Some(frame) = selected_frame(track_index, channel_index) else {
                continue;
            };
            if !in_complement_region(channel, frame) || !stamps_complement(channel.type_id) {
                continue;
            }
            let Some(point) = binding
                .channel_node(track_index, channel_index)
                .and_then(|node| snapshot.point(node))
            else {
                report.unbound += 1;
                continue;
            };
            let sample = match sample_channel_complement_with_stamp(
                channel,
                frame,
                blend,
                &point,
                snapshot.channel_stamp(track_index, channel_index),
                scratch,
            ) {
                Ok(sample) => sample,
                Err(SampleError::Storage) => return Err(SampleError::Storage.into()),
                Err(SampleError::Refused(reason)) => {
                    if policy == UnknownPolicy::Refuse {
                        return Err(reason.into());
                    }
                    report.cuts.push(CutChannel {
                        track: track_index,
                        channel: channel_index,
                        type_id: channel.type_id,
                        reason,
                    });
                    continue;
                }
            };
            if pose.replace_with_complement(track_index, channel_index, channel, sample) {
                report.blended += 1;
            }
        }
    }
    Ok(())
}
