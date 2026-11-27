use crate::{
    actors::{ACTOR_SLOTS, ActorId, ActorStore},
    complement::{
        ATTACH_SUB_ANIMATION_INDEX, ATTACH_SUB_ANIMATION_KIND, ATTACH_SUB_ANIMATION_SLOT,
        AnimationRequest, ClipFacts, EZ_LASTING_DEFAULT_BLEND, ParkError, SubAnimationData,
        SubParkError, SwitchArm, TickState, behaviour, ez_blend_frames, pending_blend_flags,
        running_flags, transition_row,
    },
    movement::published_root_delta,
};
use lycoris_core::DiskIndex;
use std::io;

mod clone_sampling;
mod collision_sampling;
mod complement_capture;
mod modifier_sampling;
mod object_capture;
mod scale_sampling;
mod texture_modifier_sampling;
pub use complement_capture::CapturedEntryStamp;
pub use object_capture::ObjectFieldLayout;

// ---------------------------------------------------------------------------
// Clip addressing
// ---------------------------------------------------------------------------

/// `(kind << 10) | entry` is the packed animation-set id the play table uses.
pub const ANIM_KIND_SHIFT: u32 = 10;
/// The entry half of a packed set id.
pub const ANIM_ENTRY_MASK: u32 = 0x3FF;

pub const FIELD_GROUP_STRIDE: u32 = 30;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct ClipAddress {
    pub disk: DiskIndex,
    /// The packed animation-set id the actor's slot holds.
    pub set: u32,

    pub index: u32,

    pub slot: u8,
}

impl ClipAddress {
    /// The datacenter region: `set >> 10`.
    pub fn kind(self) -> u32 {
        self.set >> ANIM_KIND_SHIFT
    }
    /// The region entry: `set & 0x3FF`.
    pub fn entry(self) -> u32 {
        self.set & ANIM_ENTRY_MASK
    }
    /// Kods member `index * 2`, the even member holding the
    /// uncompressed FAS package. The odd member is the matching EVD.
    pub fn member(self) -> u32 {
        self.index.saturating_mul(2)
    }
}

impl std::fmt::Display for ClipAddress {
    /// The VFS address form, so a diagnostic names something a reader can open
    /// with `lycoris fas-sample --address`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}#{}.{}/{}",
            self.disk.0,
            self.kind(),
            self.entry(),
            self.member()
        )
    }
}

/// Whether looking up `member` in a Kods source answers -1: no Kods magic, a
/// member at or past the count, or the width's sentinel (for a word or a
/// halfword table). Widths 2 and 3 answer the table pointer itself and an
/// absolute table its raw entry, so neither is -1. A buffer cut short before
/// the word asked for has no answer here; a lookup would read past the set, so
/// that is not called absent.
pub(crate) fn kods_member_absent(source: &[u8], member: u32) -> bool {
    let read = |offset: usize, width: usize| {
        source.get(offset..offset + width).map(|bytes| {
            bytes
                .iter()
                .rev()
                .fold(0u32, |word, &byte| (word << 8) | u32::from(byte))
        })
    };
    match read(0, 4) {
        Some(magic) if magic != u32::from_le_bytes(*b"Kods") => return true,
        Some(_) => {}
        None => return false,
    }
    let Some(control) = read(4, 4) else {
        return false;
    };
    if member >= control & 0xffff {
        return true;
    }
    let member = member as usize;
    match (control >> 20) & 3 {
        0 => read(8 + member * 4, 4) == Some(u32::MAX),
        1 => read(8 + member * 2, 2) == Some(0xffff),
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// The Ez arm's resolution
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum EzProcessor {
    /// Requests below `0x11`, through the 17-entry field table.
    Field,
    /// `0x11`..`0x41`, through the battle table with 30 subtracted from `0x1E`.
    Battle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EzResolution {
    pub processor: EzProcessor,
    /// The motion the request names, before the transition sub-table.
    pub motion: u8,

    pub group: u8,
    /// `motion + group * stride`, the animation index the clip is addressed by.
    pub index: u32,
    /// The packed set id the motion belongs to.
    pub set: u32,
    /// Which of the actor's eight animation-set slots holds `set`, so the
    /// parked block addresses the same package a direct request would.
    pub slot: u8,
}

// ---------------------------------------------------------------------------
// Pose storage
// ---------------------------------------------------------------------------

pub const TRACK_NAME_BYTES: usize = 16;

pub fn root_quaternion_yaw(rotation: [f32; 4]) -> f32 {
    2.0 * (-rotation[1]).atan2(rotation[3])
}

pub fn root_rotation_differ(previous: [f32; 4], current: [f32; 4]) -> [f32; 4] {
    let squared = (previous[2] * previous[2]
        + (previous[0] * previous[0] + previous[1] * previous[1]))
        + previous[3] * previous[3];
    let reciprocal = 1.0 / squared;
    let inverse = [
        -previous[0] * reciprocal,
        -previous[1] * reciprocal,
        -previous[2] * reciprocal,
        previous[3] * reciprocal,
    ];
    crate::dynamics::quaternion_multiply(inverse, current)
}

pub fn is_motion_proxy_track(
    track: usize,
    position_track: Option<usize>,
    rotation_track: Option<usize>,
) -> bool {
    position_track == Some(track) || rotation_track == Some(track)
}

pub fn counter_rotate_root_delta(step: [f32; 3], yaw: f32) -> [f32; 3] {
    let (sin, cos) = yaw.sin_cos();
    [
        step[0] * cos - step[2] * sin,
        step[1],
        step[0] * sin + step[2] * cos,
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TrackPose {
    pub position: Option<[f32; 3]>,
    /// The node's local rotation quaternion, sign as stored.
    pub rotation: Option<[f32; 4]>,

    pub scale: Option<[f32; 3]>,

    pub scale_axis: [Option<f32>; 3],

    pub position_axis: [Option<f32>; 3],

    pub rotation_axis: [Option<f32>; 3],

    pub visibility: Option<f32>,

    pub colour_rate: [f32; 4],
    pub colour_rate_written: bool,
    /// Sampled colour-rate lanes: RGB vector handlers write bits 0..2,
    /// alpha scalar handlers bit 3. Overlay replaces only those components.
    pub colour_rate_lanes: u8,

    pub emit_rate: Option<f32>,

    pub emit_random: Option<f32>,

    pub uv_shift: [Option<f32>; 4],

    pub rgba: [Option<f32>; 4],

    pub dynamics_blend: Option<f32>,

    pub collision_friction: Option<f32>,

    pub light_intensity: Option<f32>,

    pub light_colour: [Option<f32>; 3],
    /// SAF ids 16..18 replace the bound object's target roll.
    pub target_roll: Option<f32>,

    pub uv_modifier: [Option<f32>; 2],

    pub link_parent_name: Option<[u8; 16]>,
}

impl Default for TrackPose {
    fn default() -> Self {
        Self {
            position: None,
            rotation: None,
            scale: None,
            scale_axis: [None; 3],
            position_axis: [None; 3],
            rotation_axis: [None; 3],
            visibility: None,
            colour_rate: [1.0; 4],
            colour_rate_written: false,
            colour_rate_lanes: 0,
            emit_rate: None,
            emit_random: None,
            uv_shift: [None; 4],
            rgba: [None; 4],
            dynamics_blend: None,
            collision_friction: None,
            light_intensity: None,
            light_colour: [None; 3],
            target_roll: None,
            uv_modifier: [None; 2],
            link_parent_name: None,
        }
    }
}

pub const TRACK_POSE_LANES: usize =
    3 + 4 + 3 + 3 + 3 + 1 + 4 + 1 + 1 + 1 + 4 + 1 + 4 + 1 + 3 + 2 + 3 + 1 + 1;

impl TrackPose {
    /// Every lane as `Option<f32>`, in declaration order.
    ///
    /// A digest that hashed only the written lanes could call "absent" and
    /// "sampled to exactly zero" the same state; this keeps them apart, and it
    /// keeps the per-axis lanes in their own slots rather than folded into the
    /// whole position (defect D007).
    pub fn lanes(self) -> [Option<f32>; TRACK_POSE_LANES] {
        let split3 = |value: Option<[f32; 3]>| match value {
            Some(value) => [Some(value[0]), Some(value[1]), Some(value[2])],
            None => [None; 3],
        };
        let position = split3(self.position);
        let scale = split3(self.scale);
        let rotation = match self.rotation {
            Some(value) => [
                Some(value[0]),
                Some(value[1]),
                Some(value[2]),
                Some(value[3]),
            ],
            None => [None; 4],
        };
        [
            position[0],
            position[1],
            position[2],
            rotation[0],
            rotation[1],
            rotation[2],
            rotation[3],
            scale[0],
            scale[1],
            scale[2],
            self.position_axis[0],
            self.position_axis[1],
            self.position_axis[2],
            self.rotation_axis[0],
            self.rotation_axis[1],
            self.rotation_axis[2],
            self.visibility,
            Some(self.colour_rate[0]),
            Some(self.colour_rate[1]),
            Some(self.colour_rate[2]),
            Some(self.colour_rate[3]),
            self.colour_rate_written.then_some(1.0),
            self.emit_rate,
            self.emit_random,
            self.uv_shift[0],
            self.uv_shift[1],
            self.uv_shift[2],
            self.uv_shift[3],
            self.dynamics_blend,
            self.rgba[0],
            self.rgba[1],
            self.rgba[2],
            self.rgba[3],
            self.light_intensity,
            self.light_colour[0],
            self.light_colour[1],
            self.light_colour[2],
            self.uv_modifier[0],
            self.uv_modifier[1],
            self.scale_axis[0],
            self.scale_axis[1],
            self.scale_axis[2],
            self.collision_friction,
            self.target_roll,
        ]
    }

    /// True when the sampler wrote anything at all into this row.
    pub fn is_driven(self) -> bool {
        self.position.is_some()
            || self.rotation.is_some()
            || self.scale.is_some()
            || self.scale_axis.iter().any(Option::is_some)
            || self.position_axis.iter().any(Option::is_some)
            || self.rotation_axis.iter().any(Option::is_some)
            || self.visibility.is_some()
            || self.colour_rate_written
            || self.emit_rate.is_some()
            || self.emit_random.is_some()
            || self.uv_shift.iter().any(Option::is_some)
            || self.rgba.iter().any(Option::is_some)
            || self.dynamics_blend.is_some()
            || self.collision_friction.is_some()
            || self.light_intensity.is_some()
            || self.light_colour.iter().any(Option::is_some)
            || self.target_roll.is_some()
            || self.uv_modifier.iter().any(Option::is_some)
            || self.link_parent_name.is_some()
    }
}

/// What one [`ActorPose::overlay`] pass did — the second controller's reach
/// into the rows the first one filled.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Overlay {
    /// Source tracks the second controller actually drove.
    pub driven_tracks: usize,
    /// Source tracks that found a destination row.
    pub tracks: usize,
    /// Lanes written into destination rows.
    pub lanes: usize,
    /// Source tracks whose sixteen-byte name could not be published. The
    /// growing pose bridge normally makes this zero; it remains part of the
    /// report so a future model-qualified binding refusal cannot be silent.
    pub unbound_tracks: usize,
    /// Whole-position or whole-rotation channels refused because the
    /// destination row is the main clip's MoveBox proxy.
    pub root_tracks: usize,
    /// Colour-rate rows touched, with only their sampled lanes replaced.
    pub colour_rate_quads: usize,
}

/// One actor's reusable pose store, one contiguous row per track.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ActorPose {
    names: Vec<[u8; TRACK_NAME_BYTES]>,
    tracks: Vec<TrackPose>,

    particle_writes: Vec<TrackParticleWrite>,

    morph_writes: Vec<TrackMorphWrite>,

    modifier_writes: Vec<ModifierWrite>,
    /// Ordered F0..F3 RTA volume field stores, keyed by controller entry.
    collision_writes: Vec<crate::animation_precreate::collision::CollisionWrite>,

    object_writes: Vec<ObjectWrite>,
    /// Per-channel colour writes, consumed before main/sub overlay.
    colour_writes: Vec<crate::animation_colour::ColourWrite>,
    frame: f32,
    blend: f32,
    refusals: usize,
    blended: usize,
    unbound: usize,
    cuts: usize,
    /// Increments only after a provider successfully sampled this pose. A
    /// stopped controller leaves the rows intact but does not advance it.
    sample_serial: u64,

    controller_nonnegative_applied: bool,
    /// The clip these rows were sampled from; `None` before any sample.
    clip: Option<ClipAddress>,
}

impl ActorPose {
    /// Size the buffers for a package once. A later call with the same count
    /// keeps the allocation and only clears.
    pub fn prepare(&mut self, tracks: usize) -> io::Result<()> {
        if self.tracks.len() != tracks {
            self.tracks
                .try_reserve_exact(tracks.saturating_sub(self.tracks.len()))
                .map_err(io::Error::other)?;
            self.names
                .try_reserve_exact(tracks.saturating_sub(self.names.len()))
                .map_err(io::Error::other)?;
            self.tracks.resize(tracks, TrackPose::default());
            self.names.resize(tracks, [0u8; TRACK_NAME_BYTES]);
        }
        self.clear();
        Ok(())
    }

    /// Retain the exact main-controller result before sub overlay. Reserve
    /// every buffer before copying; subsequent same-sized samples reuse storage.
    fn copy_sample_from(&mut self, source: &Self) -> io::Result<()> {
        self.names
            .try_reserve(source.names.len().saturating_sub(self.names.len()))
            .map_err(io::Error::other)?;
        self.tracks
            .try_reserve(source.tracks.len().saturating_sub(self.tracks.len()))
            .map_err(io::Error::other)?;
        self.particle_writes
            .try_reserve(
                source
                    .particle_writes
                    .len()
                    .saturating_sub(self.particle_writes.len()),
            )
            .map_err(io::Error::other)?;
        self.morph_writes
            .try_reserve(
                source
                    .morph_writes
                    .len()
                    .saturating_sub(self.morph_writes.len()),
            )
            .map_err(io::Error::other)?;
        self.modifier_writes
            .try_reserve(
                source
                    .modifier_writes
                    .len()
                    .saturating_sub(self.modifier_writes.len()),
            )
            .map_err(io::Error::other)?;
        self.collision_writes
            .try_reserve(
                source
                    .collision_writes
                    .len()
                    .saturating_sub(self.collision_writes.len()),
            )
            .map_err(io::Error::other)?;
        self.object_writes
            .try_reserve(
                source
                    .object_writes
                    .len()
                    .saturating_sub(self.object_writes.len()),
            )
            .map_err(io::Error::other)?;
        self.colour_writes
            .try_reserve(
                source
                    .colour_writes
                    .len()
                    .saturating_sub(self.colour_writes.len()),
            )
            .map_err(io::Error::other)?;
        self.names.clone_from(&source.names);
        self.tracks.clone_from(&source.tracks);
        self.particle_writes.clone_from(&source.particle_writes);
        self.morph_writes.clone_from(&source.morph_writes);
        self.modifier_writes.clone_from(&source.modifier_writes);
        self.collision_writes.clone_from(&source.collision_writes);
        self.object_writes.clone_from(&source.object_writes);
        self.colour_writes.clone_from(&source.colour_writes);
        self.frame = source.frame;
        self.blend = source.blend;
        self.refusals = source.refusals;
        self.blended = source.blended;
        self.unbound = source.unbound;
        self.cuts = source.cuts;
        self.sample_serial = source.sample_serial;
        self.controller_nonnegative_applied = source.controller_nonnegative_applied;
        self.clip = source.clip;
        Ok(())
    }

    /// Exact retained sample identity, including ordered sidecar writes.
    pub(crate) fn fold_sample_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.clip.is_some()));
        if let Some(clip) = self.clip {
            for word in [
                u32::from(clip.disk.0),
                clip.set,
                clip.index,
                u32::from(clip.slot),
            ] {
                fold(word);
            }
        }
        fold(self.frame.to_bits());
        fold(self.blend.to_bits());
        for count in [self.refusals, self.blended, self.unbound, self.cuts] {
            fold(count as u32);
            fold((count as u64 >> 32) as u32);
        }
        fold(self.sample_serial as u32);
        fold((self.sample_serial >> 32) as u32);
        fold(u32::from(self.controller_nonnegative_applied));
        fold(self.names.len() as u32);
        for name in &self.names {
            for byte in name {
                fold(u32::from(*byte));
            }
        }
        fold(self.tracks.len() as u32);
        for row in &self.tracks {
            for lane in row.lanes() {
                fold(u32::from(lane.is_some()));
                if let Some(value) = lane {
                    fold(value.to_bits());
                }
            }
            fold(u32::from(row.colour_rate_lanes));
            if let Some(name) = row.link_parent_name {
                fold(26);
                for byte in name {
                    fold(u32::from(byte));
                }
            }
        }
        fold(self.particle_writes.len() as u32);
        for write in &self.particle_writes {
            fold(write.track as u32);
            fold(write.channel as u32);
            match write.write {
                crate::world::map_particles::ParticleWrite::Scalar { id, value } => {
                    fold(0);
                    fold(id as i32 as u32);
                    fold(value.to_bits());
                }
                crate::world::map_particles::ParticleWrite::Vector { id, value } => {
                    fold(1);
                    fold(id as i32 as u32);
                    for lane in value {
                        fold(lane.to_bits());
                    }
                }
            }
        }
        fold(self.colour_writes.len() as u32);
        for write in &self.colour_writes {
            fold(write.track as u32);
            fold(write.channel as u32);
            fold(u32::from(write.lanes));
            for lane in write.value {
                fold(lane.to_bits());
            }
        }
        fold(self.morph_writes.len() as u32);
        for write in &self.morph_writes {
            fold(write.track as u32);
            fold(write.channel as u32);
            fold(write.target_id);
            fold(write.weight.to_bits());
        }
        fold(self.modifier_writes.len() as u32);
        for write in &self.modifier_writes {
            fold(write.track as u32);
            fold(write.channel as u32);
            fold(write.type_id as i32 as u32);
            match write.value {
                ModifierWriteValue::Scalar(value) => {
                    fold(0);
                    fold(value.to_bits());
                }
                ModifierWriteValue::Vector(value) => {
                    fold(1);
                    for lane in value {
                        fold(lane.to_bits());
                    }
                }
            }
        }
        fold(self.collision_writes.len() as u32);
        for write in &self.collision_writes {
            fold(write.track as u32);
            fold(write.channel as u32);
            match write.value {
                crate::animation_precreate::collision::CollisionWriteValue::Scalar(value) => {
                    fold(0);
                    fold(value.to_bits());
                }
                crate::animation_precreate::collision::CollisionWriteValue::Vector(value) => {
                    fold(1);
                    for lane in value {
                        fold(lane.to_bits());
                    }
                }
                crate::animation_precreate::collision::CollisionWriteValue::Quaternion(value) => {
                    fold(2);
                    for lane in value {
                        fold(lane.to_bits());
                    }
                }
            }
        }
        fold(self.object_writes.len() as u32);
        for write in &self.object_writes {
            fold(write.track as u32);
            fold(write.channel as u32);
            fold(write.type_id as i32 as u32);
            fold(write.value.to_bits());
        }
    }

    /// Reset every row without releasing a byte.
    pub fn clear(&mut self) {
        self.tracks.fill(TrackPose::default());
        self.particle_writes.clear();
        self.morph_writes.clear();
        self.modifier_writes.clear();
        self.collision_writes.clear();
        self.object_writes.clear();
        self.colour_writes.clear();
        self.frame = 0.0;
        self.blend = 0.0;
        self.refusals = 0;
        self.blended = 0;
        self.unbound = 0;
        self.cuts = 0;
    }

    pub fn len(&self) -> usize {
        self.tracks.len()
    }
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }
    pub fn rows(&self) -> &[TrackPose] {
        &self.tracks
    }
    pub fn row(&self, track: usize) -> Option<TrackPose> {
        self.tracks.get(track).copied()
    }
    /// The mutable row a provider writes one track's sample into.
    pub fn row_mut(&mut self, track: usize) -> Option<&mut TrackPose> {
        self.tracks.get_mut(track)
    }
    pub fn push_particle_write(&mut self, write: TrackParticleWrite) -> io::Result<()> {
        self.particle_writes
            .try_reserve(1)
            .map_err(io::Error::other)?;
        self.particle_writes.push(write);
        Ok(())
    }
    pub fn particle_writes(&self) -> &[TrackParticleWrite] {
        &self.particle_writes
    }
    pub fn push_morph_write(&mut self, write: TrackMorphWrite) -> io::Result<()> {
        self.morph_writes.try_reserve(1).map_err(io::Error::other)?;
        self.morph_writes.push(write);
        Ok(())
    }
    pub fn push_colour_write(
        &mut self,
        write: crate::animation_colour::ColourWrite,
    ) -> io::Result<()> {
        self.colour_writes
            .try_reserve(1)
            .map_err(io::Error::other)?;
        self.colour_writes.push(write);
        Ok(())
    }
    pub fn colour_writes(&self) -> &[crate::animation_colour::ColourWrite] {
        &self.colour_writes
    }
    pub fn morph_writes(&self) -> &[TrackMorphWrite] {
        &self.morph_writes
    }
    pub fn push_modifier_write(&mut self, write: ModifierWrite) -> io::Result<()> {
        self.modifier_writes
            .try_reserve(1)
            .map_err(io::Error::other)?;
        self.modifier_writes.push(write);
        Ok(())
    }
    pub fn modifier_writes(&self) -> &[ModifierWrite] {
        &self.modifier_writes
    }
    pub fn push_object_write(&mut self, write: ObjectWrite) -> io::Result<()> {
        self.object_writes
            .try_reserve(1)
            .map_err(io::Error::other)?;
        self.object_writes.push(write);
        Ok(())
    }
    pub fn push_collision_write(
        &mut self,
        write: crate::animation_precreate::collision::CollisionWrite,
    ) -> io::Result<()> {
        self.collision_writes
            .try_reserve(1)
            .map_err(io::Error::other)?;
        self.collision_writes.push(write);
        Ok(())
    }
    pub fn collision_writes(&self) -> &[crate::animation_precreate::collision::CollisionWrite] {
        &self.collision_writes
    }
    pub fn object_writes(&self) -> &[ObjectWrite] {
        &self.object_writes
    }
    /// The track's NUL-trimmed name, as the FAS record stores it.
    pub fn name(&self, track: usize) -> Option<&[u8]> {
        let raw = self.names.get(track)?;
        let end = raw.iter().position(|byte| *byte == 0).unwrap_or(raw.len());
        raw.get(..end)
    }
    /// The raw sixteen bytes, for publication.
    pub fn raw_name(&self, track: usize) -> [u8; TRACK_NAME_BYTES] {
        self.names
            .get(track)
            .copied()
            .unwrap_or([0; TRACK_NAME_BYTES])
    }

    pub fn set_name(&mut self, track: usize, name: &[u8]) {
        if let Some(slot) = self.names.get_mut(track) {
            *slot = [0; TRACK_NAME_BYTES];
            for (target, byte) in slot.iter_mut().zip(name.iter().take(TRACK_NAME_BYTES)) {
                *target = *byte;
            }
        }
    }
    pub fn frame(&self) -> f32 {
        self.frame
    }
    pub fn blend(&self) -> f32 {
        self.blend
    }
    pub fn clip(&self) -> Option<ClipAddress> {
        self.clip
    }
    pub fn sample_serial(&self) -> u64 {
        self.sample_serial
    }
    /// Whether this controller has completed its first non-negative apply.
    pub fn controller_nonnegative_applied(&self) -> bool {
        self.controller_nonnegative_applied
    }
    /// Destroy/recreate the controller-local apply-once state.
    pub fn reset_controller_apply_state(&mut self) {
        self.clear();
        self.controller_nonnegative_applied = false;
    }

    pub fn mark_controller_nonnegative_applied(&mut self) {
        self.controller_nonnegative_applied = true;
    }
    /// Channels the sampler refused: a named engine behaviour this implementation
    /// does not reproduce, never a parse failure.
    pub fn refusals(&self) -> usize {
        self.refusals
    }
    /// Channels whose value came from the complement segment.
    pub fn blended_channels(&self) -> usize {
        self.blended
    }

    pub fn unbound_channels(&self) -> usize {
        self.unbound
    }
    /// Channels inside the complement region whose class has no settled
    /// complement evaluation and so kept their ordinary sampled value.
    pub fn cut_channels(&self) -> usize {
        self.cuts
    }
    /// Record what one sample did. Called by the driver, from the provider's
    /// [`PoseOutcome`].
    pub fn record(&mut self, clip: ClipAddress, frame: f32, blend: f32, outcome: PoseOutcome) {
        self.sample_serial = self.sample_serial.saturating_add(1);
        self.clip = Some(clip);
        self.frame = frame;
        self.blend = blend;
        self.refusals = outcome.refusals;
        self.blended = outcome.blended;
        self.unbound = outcome.unbound;
        self.cuts = outcome.cuts;
    }

    pub fn write_uv_shift_pair(&mut self, name: &[u8], pair: [f32; 2]) -> usize {
        let mut written = 0usize;
        for track in 0..self.tracks.len() {
            if self.name(track) != Some(name) {
                continue;
            }
            if let Some(row) = self.tracks.get_mut(track) {
                row.uv_shift[0] = Some(pair[0]);
                row.uv_shift[1] = Some(pair[1]);
                written += 1;
            }
        }
        written
    }

    pub fn overlay(
        &mut self,
        source: &ActorPose,
        root: (Option<usize>, Option<usize>),
    ) -> io::Result<Overlay> {
        let mut outcome = Overlay::default();
        for track in 0..source.len() {
            let Some(row) = source.row(track) else {
                continue;
            };
            if !row.is_driven() {
                continue;
            }
            outcome.driven_tracks += 1;
            let name = source.raw_name(track);
            let occurrence = (0..track)
                .filter(|earlier| source.raw_name(*earlier) == name)
                .count();
            let target = (0..self.tracks.len())
                .filter(|candidate| self.raw_name(*candidate) == name)
                .nth(occurrence);
            let target = match target {
                Some(target) => target,
                None => self.append_named_occurrence(name, occurrence)?,
            };
            let Some(destination) = self.tracks.get_mut(target) else {
                outcome.unbound_tracks += 1;
                continue;
            };
            outcome.tracks += 1;
            let mut lanes = 0usize;
            if let Some(value) = row.position {
                if Some(target) == root.0 {
                    outcome.root_tracks += 1;
                } else {
                    destination.position = Some(value);
                    lanes += 1;
                }
            }
            if let Some(value) = row.rotation {
                if Some(target) == root.1 {
                    outcome.root_tracks += 1;
                } else {
                    destination.rotation = Some(value);
                    lanes += 1;
                }
            }
            if let Some(name) = row.link_parent_name {
                destination.link_parent_name = Some(name);
                lanes += 1;
            }
            if let Some(value) = row.scale {
                destination.scale = Some(value);
                destination.scale_axis = [None; 3];
                lanes += 1;
            }
            for axis in 0..3 {
                if let Some(value) = row.scale_axis[axis] {
                    destination.scale_axis[axis] = Some(value);
                    lanes += 1;
                }
            }
            for axis in 0..3 {
                if let Some(value) = row.position_axis.get(axis).copied().flatten()
                    && let Some(slot) = destination.position_axis.get_mut(axis)
                {
                    *slot = Some(value);
                    lanes += 1;
                }
                if let Some(value) = row.rotation_axis.get(axis).copied().flatten()
                    && let Some(slot) = destination.rotation_axis.get_mut(axis)
                {
                    *slot = Some(value);
                    lanes += 1;
                }
            }
            if let Some(value) = row.visibility {
                destination.visibility = Some(value);
                lanes += 1;
            }
            if row.colour_rate_written {
                // Value ids 37..39 copy RGB while keeping the fourth lane; ids
                // 42..44 write only that lane. Both controllers target the same
                // node, so only the sampled lanes replace its value. A zero
                // mask is the older whole-quad provider contract.
                let mask = if row.colour_rate_lanes == 0 {
                    0x0f
                } else {
                    row.colour_rate_lanes & 0x0f
                };
                let prior = if destination.colour_rate_written && destination.colour_rate_lanes == 0
                {
                    0x0f
                } else {
                    destination.colour_rate_lanes
                };
                for lane in 0..4 {
                    if mask & (1 << lane) != 0 {
                        destination.colour_rate[lane] = row.colour_rate[lane];
                        lanes += 1;
                    }
                }
                destination.colour_rate_lanes = prior | mask;
                destination.colour_rate_written = true;
                outcome.colour_rate_quads += 1;
            }
            if let Some(value) = row.emit_rate {
                destination.emit_rate = Some(value);
                lanes += 1;
            }
            if let Some(value) = row.emit_random {
                destination.emit_random = Some(value);
                lanes += 1;
            }
            for slot in 0..4 {
                if let Some(value) = row.uv_shift.get(slot).copied().flatten()
                    && let Some(target) = destination.uv_shift.get_mut(slot)
                {
                    *target = Some(value);
                    lanes += 1;
                }
                if let Some(value) = row.rgba.get(slot).copied().flatten()
                    && let Some(target) = destination.rgba.get_mut(slot)
                {
                    *target = Some(value);
                    lanes += 1;
                }
            }
            if let Some(value) = row.target_roll {
                destination.target_roll = Some(value);
                lanes += 1;
            }
            if let Some(value) = row.light_intensity {
                destination.light_intensity = Some(value);
                lanes += 1;
            }
            for slot in 0..3 {
                if let Some(value) = row.light_colour.get(slot).copied().flatten()
                    && let Some(target) = destination.light_colour.get_mut(slot)
                {
                    *target = Some(value);
                    lanes += 1;
                }
            }
            for slot in 0..2 {
                if let Some(value) = row.uv_modifier.get(slot).copied().flatten()
                    && let Some(target) = destination.uv_modifier.get_mut(slot)
                {
                    *target = Some(value);
                    lanes += 1;
                }
            }
            if let Some(value) = row.dynamics_blend {
                destination.dynamics_blend = Some(value);
                lanes += 1;
            }
            if let Some(value) = row.collision_friction {
                destination.collision_friction = Some(value);
                lanes += 1;
            }
            outcome.lanes += lanes;
        }
        for write in source.particle_writes() {
            let name = source.raw_name(write.track);
            let occurrence = (0..write.track)
                .filter(|earlier| source.raw_name(*earlier) == name)
                .count();
            let track = (0..self.tracks.len())
                .filter(|candidate| self.raw_name(*candidate) == name)
                .nth(occurrence);
            let track = match track {
                Some(track) => track,
                None => self.append_named_occurrence(name, occurrence)?,
            };
            self.particle_writes
                .try_reserve(1)
                .map_err(io::Error::other)?;
            self.particle_writes.push(TrackParticleWrite {
                track,
                channel: write.channel,
                write: write.write,
            });
            outcome.lanes += 1;
        }
        for write in source.morph_writes() {
            let name = source.raw_name(write.track);
            let occurrence = (0..write.track)
                .filter(|earlier| source.raw_name(*earlier) == name)
                .count();
            let track = (0..self.tracks.len())
                .filter(|candidate| self.raw_name(*candidate) == name)
                .nth(occurrence);
            let track = match track {
                Some(track) => track,
                None => self.append_named_occurrence(name, occurrence)?,
            };
            self.morph_writes.try_reserve(1).map_err(io::Error::other)?;
            self.morph_writes.push(TrackMorphWrite {
                track,
                channel: write.channel,
                target_id: write.target_id,
                weight: write.weight,
            });
            outcome.lanes += 1;
        }
        if !source.particle_writes().is_empty() || !source.morph_writes().is_empty() {
            // A successfully sampled sub controller runs after the main
            // controller and can be the only particle writer on this Run.
            // Advance the aggregate serial so actor emitters consume it even
            // when the primary controller was held.
            self.sample_serial = self.sample_serial.saturating_add(1);
        }
        Ok(outcome)
    }

    fn append_named_occurrence(
        &mut self,
        name: [u8; TRACK_NAME_BYTES],
        occurrence: usize,
    ) -> io::Result<usize> {
        let present = (0..self.tracks.len())
            .filter(|candidate| self.raw_name(*candidate) == name)
            .count();
        let missing = occurrence.saturating_add(1).saturating_sub(present);
        self.tracks.try_reserve(missing).map_err(io::Error::other)?;
        self.names.try_reserve(missing).map_err(io::Error::other)?;
        for _ in 0..missing {
            self.names.push(name);
            self.tracks.push(TrackPose::default());
        }
        (0..self.tracks.len())
            .filter(|candidate| self.raw_name(*candidate) == name)
            .nth(occurrence)
            .ok_or_else(|| io::Error::other("failed to append sub-animation publication row"))
    }

    /// Tracks the sampler drove this frame.
    pub fn driven(&self) -> usize {
        self.tracks.iter().filter(|row| row.is_driven()).count()
    }
    /// Heap bytes this store keeps hold of, on top of `size_of::<ActorPose>()`.
    ///
    /// **Capacity, not length.** [`ActorPose::prepare`] reserves once per
    /// package and [`ActorPose::clear`] never releases a byte — that is the
    /// whole point of the reusable store — so a `len()`-based figure would
    /// under-report a pose that shrank to a smaller package and keep the
    /// budget blind to memory the actor is still holding.
    pub fn retained_bytes(&self) -> usize {
        self.tracks.capacity() * std::mem::size_of::<TrackPose>()
            + self.names.capacity() * TRACK_NAME_BYTES
            + self.particle_writes.capacity() * std::mem::size_of::<TrackParticleWrite>()
            + self.morph_writes.capacity() * std::mem::size_of::<TrackMorphWrite>()
            + self.modifier_writes.capacity() * std::mem::size_of::<ModifierWrite>()
            + self.collision_writes.capacity()
                * std::mem::size_of::<crate::animation_precreate::collision::CollisionWrite>()
            + self.object_writes.capacity() * std::mem::size_of::<ObjectWrite>()
            + self.colour_writes.capacity()
                * std::mem::size_of::<crate::animation_colour::ColourWrite>()
    }
}

/// One particle-targeted controller result in original control-list order.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TrackParticleWrite {
    pub track: usize,
    pub channel: usize,
    pub write: crate::world::map_particles::ParticleWrite,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TrackMorphWrite {
    pub track: usize,
    pub channel: usize,
    pub target_id: u32,
    pub weight: f32,
}

/// One sampled modifier channel before owner resolution.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ModifierWrite {
    pub track: usize,
    pub channel: usize,
    pub type_id: i16,
    pub value: ModifierWriteValue,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ModifierWriteValue {
    Scalar(f32),
    Vector([f32; 3]),
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ObjectWrite {
    pub track: usize,
    pub channel: usize,
    pub type_id: i16,
    pub value: f32,
}

// ---------------------------------------------------------------------------
// The complement snapshot
// ---------------------------------------------------------------------------

/// One track's live local transform at the instant of a switch — the engine
/// side of `lycoris_assets::complement::ComplementPoint`.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StampedTransform {
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    /// True once some applied pose has written this track. A track no clip has
    /// touched keeps the authored transform.
    pub stamped: bool,
}

impl Default for StampedTransform {
    fn default() -> Self {
        Self {
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            stamped: false,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PoseSnapshot {
    names: Vec<[u8; TRACK_NAME_BYTES]>,
    /// The live character root replaces its category3 FSS record. Its PRS
    /// starts at the object constructor's identity, not the authored block.
    runtime_root: Option<usize>,

    link_candidates: Vec<Vec<[u8; TRACK_NAME_BYTES]>>,
    entries: Vec<StampedTransform>,
    object_fields: Vec<object_capture::ObjectFieldValues>,
    capture_bindings: Option<Vec<Vec<Option<usize>>>>,
    capture_stamps: Option<Vec<Vec<Option<CapturedEntryStamp>>>>,
}

impl PoseSnapshot {
    pub fn prepare(&mut self, tracks: usize) -> io::Result<()> {
        if self.entries.len() != tracks {
            self.runtime_root = None;
            self.capture_bindings = None;
            self.capture_stamps = None;
            self.entries
                .try_reserve_exact(tracks.saturating_sub(self.entries.len()))
                .map_err(io::Error::other)?;
            self.entries.resize(tracks, StampedTransform::default());
            self.link_candidates.resize_with(tracks, Vec::new);
            self.object_fields
                .resize(tracks, object_capture::ObjectFieldValues::default());
        }
        Ok(())
    }

    pub fn prepare_nodes(
        &mut self,
        names: &[[u8; TRACK_NAME_BYTES]],
        authored: &[crate::dynamics::NodeChannels],
    ) -> io::Result<()> {
        if names.len() != authored.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "node-name/authored-transform count mismatch",
            ));
        }
        if self.names == names {
            return Ok(());
        }
        self.names
            .try_reserve_exact(names.len().saturating_sub(self.names.len()))
            .map_err(io::Error::other)?;
        self.entries
            .try_reserve_exact(names.len().saturating_sub(self.entries.len()))
            .map_err(io::Error::other)?;
        self.object_fields
            .try_reserve_exact(names.len().saturating_sub(self.object_fields.len()))
            .map_err(io::Error::other)?;
        self.capture_bindings = None;
        self.capture_stamps = None;
        self.names.clear();
        self.names.extend_from_slice(names);
        self.runtime_root = authored.iter().position(|node| node.runtime_root);
        self.link_candidates.clear();
        self.link_candidates.resize_with(names.len(), Vec::new);
        self.entries.clear();
        self.entries.extend(authored.iter().map(|node| {
            if node.runtime_root {
                StampedTransform::default()
            } else {
                StampedTransform {
                    position: node.position,
                    rotation: node.rotation,
                    scale: node.scale,
                    stamped: false,
                }
            }
        }));
        self.object_fields.clear();
        self.object_fields
            .resize(names.len(), object_capture::ObjectFieldValues::default());
        Ok(())
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    pub fn point(&self, track: usize) -> Option<StampedTransform> {
        self.entries.get(track).copied()
    }
    pub fn raw_name(&self, node: usize) -> Option<[u8; TRACK_NAME_BYTES]> {
        self.names.get(node).copied()
    }
    pub fn link_candidates(
        &self,
    ) -> impl Iterator<Item = (usize, [u8; TRACK_NAME_BYTES], &[[u8; TRACK_NAME_BYTES]])> {
        self.names
            .iter()
            .copied()
            .zip(self.link_candidates.iter().map(Vec::as_slice))
            .enumerate()
            .filter_map(|(index, (name, candidates))| {
                (!candidates.is_empty()).then_some((index, name, candidates))
            })
    }
    pub fn node_named(&self, name: &[u8]) -> Option<usize> {
        self.names.iter().position(|candidate| {
            let end = candidate
                .iter()
                .position(|byte| *byte == 0)
                .unwrap_or(candidate.len());
            candidate.get(..end) == Some(name)
        })
    }
    pub fn is_node_keyed(&self) -> bool {
        !self.names.is_empty()
    }

    pub fn invalidate_nodes(&mut self) {
        self.runtime_root = None;
        self.capture_bindings = None;
        self.capture_stamps = None;
        self.names.clear();
        self.link_candidates.clear();
        self.entries.clear();
        self.object_fields.clear();
    }
    /// Forget every stamp; the stored transforms stay, because a track an
    /// earlier clip drove keeps that value.
    pub fn clear_stamps(&mut self) {
        for entry in &mut self.entries {
            entry.stamped = false;
        }
    }
    /// Freeze `applied` into this snapshot without allocating.
    pub fn copy_from(&mut self, applied: &PoseSnapshot) -> io::Result<()> {
        if applied.names != self.names
            || applied.runtime_root != self.runtime_root
            || applied.entries.len() != self.entries.len()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "complement snapshot was prepared for a different track count",
            ));
        }
        self.capture_bindings = None;
        if let Some(rows) = &mut self.capture_stamps {
            for row in rows {
                row.fill(None);
            }
        }
        self.entries.copy_from_slice(&applied.entries);
        self.link_candidates.clone_from(&applied.link_candidates);
        self.object_fields.copy_from_slice(&applied.object_fields);
        Ok(())
    }
    pub fn capture_bindings(&self) -> Option<&[Vec<Option<usize>>]> {
        self.capture_bindings.as_deref()
    }

    pub(super) fn skip_capture_entry(&mut self, track: usize, channel: usize) -> io::Result<()> {
        let cell = self
            .capture_bindings
            .as_mut()
            .and_then(|rows| rows.get_mut(track))
            .and_then(|row| row.get_mut(channel))
            .ok_or_else(|| io::Error::other("modifier capture entry outside bindings"))?;
        *cell = None;
        Ok(())
    }
    pub fn set_capture_bindings(
        &mut self,
        state: &crate::animation_colour::ModelColourState,
        targets: &[Option<usize>],
    ) -> io::Result<()> {
        if !self.matches_model(state) {
            return Err(io::Error::other(
                "complement model/snapshot identity mismatch",
            ));
        }
        let tracks = state
            .main_tracks
            .as_ref()
            .ok_or_else(|| io::Error::other("missing complement tracks"))?;
        let entries = state
            .main_entries
            .as_ref()
            .ok_or_else(|| io::Error::other("missing complement entries"))?;
        if entries.len() != targets.len() {
            return Err(io::Error::other("complement entry/target count mismatch"));
        }
        let mut rows: Vec<Vec<Option<usize>>> = tracks
            .iter()
            .map(|track| vec![None; track.channels.len()])
            .collect();
        for (entry, target) in entries.iter().zip(targets) {
            if target.is_some_and(|node| node >= self.entries.len()) {
                return Err(io::Error::other("complement target outside snapshot"));
            }
            *rows
                .get_mut(entry.track)
                .and_then(|row| row.get_mut(entry.channel))
                .ok_or_else(|| io::Error::other("complement entry outside metadata"))? = *target;
        }
        self.prepare_capture_stamp_rows(tracks)?;
        self.capture_bindings = Some(rows);
        Ok(())
    }
    fn matches_model(&self, state: &crate::animation_colour::ModelColourState) -> bool {
        self.names.len() == state.layout.nodes.len()
            && self
                .names
                .iter()
                .zip(&state.layout.nodes)
                .all(|(name, node)| *name == node.name)
    }
    /// Persistent hierarchy values affect later per-axis writes independently
    /// of the most recent controller sample (notably on clone destinations).
    pub(crate) fn fold_state_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.runtime_root.map_or(u32::MAX, |node| node as u32));
        fold(self.names.len() as u32);
        for name in &self.names {
            for byte in name {
                fold(u32::from(*byte));
            }
        }
        fold(self.entries.len() as u32);
        for entry in &self.entries {
            for value in entry
                .position
                .into_iter()
                .chain(entry.rotation)
                .chain(entry.scale)
            {
                fold(value.to_bits());
            }
            fold(u32::from(entry.stamped));
        }
        if self
            .link_candidates
            .iter()
            .any(|candidates| !candidates.is_empty())
        {
            fold(26);
            for candidates in &self.link_candidates {
                fold(candidates.len() as u32);
                for name in candidates {
                    for byte in name {
                        fold(u32::from(*byte));
                    }
                }
            }
        }
        self.fold_capture_digest(fold);
    }
    pub(crate) fn fold_capture_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.capture_bindings.is_some()));
        if let Some(rows) = &self.capture_bindings {
            fold(rows.len() as u32);
            for row in rows {
                fold(row.len() as u32);
                for node in row {
                    fold(node.map_or(u32::MAX, |node| node as u32));
                }
            }
        }
        self.fold_capture_stamp_digest(fold);
        self.fold_object_digest(fold);
    }

    pub fn apply_pose(&mut self, pose: &ActorPose) {
        self.apply_pose_except(pose, None, None);
    }

    pub fn apply_pose_except(
        &mut self,
        pose: &ActorPose,
        root_position_track: Option<usize>,
        root_rotation_track: Option<usize>,
    ) {
        self.apply_pose_bound(pose, root_position_track, root_rotation_track, None);
    }
    pub fn apply_pose_bound(
        &mut self,
        pose: &ActorPose,
        root_position_track: Option<usize>,
        root_rotation_track: Option<usize>,
        targets: Option<&[Option<usize>]>,
    ) {
        for track in 0..pose.len() {
            if Some(track) == root_position_track || Some(track) == root_rotation_track {
                continue;
            }
            let name = pose.raw_name(track);
            let node = if let Some(targets) = targets {
                let Some(node) = targets.get(track).copied().flatten() else {
                    continue;
                };
                node
            } else if self.names.is_empty() {
                track
            } else if let Some(node) = self.names.iter().position(|candidate| *candidate == name) {
                node
            } else {
                continue;
            };
            let Some(entry) = self.entries.get_mut(node) else {
                continue;
            };
            let Some(row) = pose.row(track) else {
                continue;
            };
            if let Some(parent_name) = row.link_parent_name {
                if let Some(candidates) = self.link_candidates.get_mut(node) {
                    if let Some(prior) = candidates.iter().position(|name| *name == parent_name) {
                        candidates.remove(prior);
                    }
                    candidates.push(parent_name);
                }
            }
            let mut touched = false;
            if let Some(value) = row.position {
                entry.position = value;
                touched = true;
            }
            for (lane, value) in row.position_axis.iter().enumerate() {
                if let (Some(value), Some(slot)) = (value, entry.position.get_mut(lane)) {
                    *slot = *value;
                    touched = true;
                }
            }
            if let Some(value) = row.rotation {
                entry.rotation = value;
                touched = true;
            }
            if let Some(value) = row.scale {
                entry.scale = value;
                touched = true;
            }
            for (lane, value) in row.scale_axis.iter().enumerate() {
                if let Some(value) = value {
                    entry.scale[lane] = *value;
                    touched = true;
                }
            }
            entry.stamped |= touched;
        }
    }

    pub fn apply_dynamics_node(
        &mut self,
        node: u32,
        position: [f32; 3],
        rotation: [f32; 4],
    ) -> bool {
        let Ok(node) = usize::try_from(node) else {
            return false;
        };
        let Some(entry) = self.entries.get_mut(node) else {
            return false;
        };
        entry.position = position;
        entry.rotation = rotation;
        entry.stamped = true;
        true
    }
    /// Heap bytes this snapshot keeps hold of, capacity-based for the same
    /// reason [`ActorPose::retained_bytes`] is: `prepare` reserves and nothing
    /// ever shrinks the buffer.
    pub fn retained_bytes(&self) -> usize {
        self.capture_bindings.as_ref().map_or(0, |rows| {
            rows.capacity() * std::mem::size_of::<Vec<Option<usize>>>()
                + rows
                    .iter()
                    .map(|row| row.capacity() * std::mem::size_of::<Option<usize>>())
                    .sum::<usize>()
        }) + self.entries.capacity() * std::mem::size_of::<StampedTransform>()
            + self.names.capacity() * TRACK_NAME_BYTES
            + self.link_candidates.capacity() * std::mem::size_of::<Vec<[u8; TRACK_NAME_BYTES]>>()
            + self
                .link_candidates
                .iter()
                .map(|names| names.capacity() * TRACK_NAME_BYTES)
                .sum::<usize>()
            + self.capture_stamps_retained_bytes()
            + self.object_fields.capacity()
                * std::mem::size_of::<object_capture::ObjectFieldValues>()
    }
}

// ---------------------------------------------------------------------------
// What the provider is asked
// ---------------------------------------------------------------------------

/// One sample request, as [`crate::world::EventAssets::sample_pose`] receives it.
#[derive(Debug, Clone, Copy)]
pub struct PoseRequest<'a> {
    pub clip: ClipAddress,
    /// Active modelling entry, needed to qualify material-channel attachment.
    pub model_selector: Option<u8>,

    pub frame: f32,
    /// `|T|`. Zero selects `sample_into`; positive selects
    /// `sample_complement_into` with `snapshot`.
    pub blend: f32,

    pub snapshot: Option<&'a PoseSnapshot>,

    pub include_script_only: bool,

    pub second_controller: bool,

    pub root_only_entries: Option<&'a [(usize, usize)]>,
    /// Live retained hierarchy and exact controller targets for type26 frame fixup.
    pub link_context: Option<(
        &'a PoseSnapshot,
        &'a crate::animation_colour::ModelColourState,
        DiskIndex,
    )>,
}

/// A source-qualified sampled SAF channel whose live actor publication
/// currently loses a write. The provider reports the actual sampled
/// track; the animation driver applies the session's strict/preview policy.
#[serde_with::serde_as]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PoseChannelGap {
    #[serde_as(as = "crate::snapshot::StaticStr")]
    pub finding: crate::snapshot::StaticName,
    pub channel: i16,
    pub track: usize,
}

/// What one sample did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PoseOutcome {
    pub unsupported_channel: Option<PoseChannelGap>,
    pub tracks: usize,
    pub refusals: usize,
    pub blended: usize,
    pub unbound: usize,
    pub cuts: usize,
    /// Cuts caused by confirmed missing complement branches.
    pub confirmed_cuts: usize,
}

// ---------------------------------------------------------------------------
// Stage order
// ---------------------------------------------------------------------------

/// The stages one Run's character work executes, in engine order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AnimationStage {
    AllAnimationProcess,

    Move,

    Rotate,

    HeadLookStep,
    /// `NodeOverrides::apply_head_look`, before hierarchy evaluation.
    HeadLookApply,

    Collision,

    Differ,
    /// The dynamics hook, `crates/lycoris-engine/src/dynamics.rs`.
    Dynamics,
    /// The particle hook, `crates/lycoris-engine/src/particles.rs`.
    ///
    /// Emitters run at task level 6 and engines at 7, so **all** emitters
    /// precede **all** engines and both sit outside the character walk; the
    /// stage is last here because that is where a character-driven emitter
    /// would read its bones.
    Particles,
}

pub const ENGINE_STAGES: [AnimationStage; 9] = [
    AnimationStage::AllAnimationProcess,
    AnimationStage::Move,
    AnimationStage::Rotate,
    AnimationStage::HeadLookStep,
    AnimationStage::HeadLookApply,
    AnimationStage::Collision,
    AnimationStage::Differ,
    AnimationStage::Dynamics,
    AnimationStage::Particles,
];

// ---------------------------------------------------------------------------
// Diagnostics
// ---------------------------------------------------------------------------

/// Everything the animation stage refuses to invent, typed rather than
/// stringly. Plan section 1: "never invent behavior to make an event appear
/// complete."
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AnimationDiagnostic {
    SlotUnset {
        actor: ActorId,
        slot: u8,
        index: u32,
    },
    /// The actor carries no character file, so no entity package addresses it.
    NoCharacterFile {
        actor: ActorId,
    },
    /// The provider resolved no [`ClipFacts`] for the address, so the switch is
    /// not taken and the block stays parked.
    ClipUnresolved {
        actor: ActorId,
        address: ClipAddress,
    },
    /// The provider resolved facts but no pose, so the counter advances and no
    /// node state is published.
    PoseUnavailable {
        actor: ActorId,
        address: ClipAddress,
    },

    ParkRefused {
        actor: ActorId,
        reason: ParkError,
    },

    EzUnresolved {
        actor: ActorId,
        request: u8,
        group: u8,

        kinds: Vec<u32>,
    },
    /// The `(now motion, requested motion)` pair falls outside the twelve
    /// transition sub-tables read out of the overlay, so the blend length comes
    /// from the default transition length alone.
    EzTransitionRowUnknown {
        now: u8,
        requested: u8,
    },
    /// The clip's root proxy could not be identified: no track carries a whole
    /// position channel, or the package's root convention is not transcribed.
    RootProxyUnidentified {
        address: ClipAddress,
    },

    RootYawUntranscribed,
    /// A sub-manager with no producer ported into this session.
    StageNotDriven(AnimationStage),

    HeadLookCaptureUnavailable {
        actor: ActorId,
    },

    NoMotionSubstituted {
        actor: ActorId,
        was: ClipAddress,
        now: ClipAddress,
    },

    ClipRefusedAbsent {
        actor: ActorId,
        address: ClipAddress,
    },

    LoopResetSampleUntaken,

    SubAnimationRefused {
        actor: ActorId,
        reason: SubParkError,
    },
    /// The provider sampled no pose for the running sub clip, so the second
    /// controller's lanes are missing from this Run's published rows.
    SubPoseUnavailable {
        actor: ActorId,
        address: ClipAddress,
    },

    SubTrackUnpublished {
        actor: ActorId,
        address: ClipAddress,
        tracks: usize,
    },
    /// A sub animation is running on an actor whose main clip published no
    /// pose at all, so there are no rows to lay it over.
    SubPoseUnrouted {
        actor: ActorId,
        address: ClipAddress,
    },

    SubComplementUnsampled {
        actor: ActorId,
        address: ClipAddress,
    },

    SubWrapExhausted {
        actor: ActorId,
        address: ClipAddress,
    },

    PrecreatedSubUnowned {
        actor: ActorId,
        address: ClipAddress,
    },
    ColourWriteUnowned {
        actor: ActorId,
        address: ClipAddress,
        #[serde_as(as = "crate::snapshot::StaticStr")]
        reason: crate::snapshot::StaticName,
    },
    SubColourRateQuadReplaced {
        actor: ActorId,
        address: ClipAddress,
    },

    SubRootTrackRefused {
        actor: ActorId,
        address: ClipAddress,
    },
    ControllerUnbound {
        actor: ActorId,
        address: ClipAddress,
    },
}

impl AnimationDiagnostic {
    /// The stable code a report groups on.
    pub fn code(&self) -> &'static str {
        match self {
            Self::SlotUnset { .. } => "session.animation.slot_unset",
            Self::NoCharacterFile { .. } => "session.animation.no_character_file",
            Self::ClipUnresolved { .. } => "session.animation.clip_unresolved",
            Self::PoseUnavailable { .. } => "session.animation.pose_unavailable",
            Self::ParkRefused { .. } => "session.animation.park_refused",
            Self::EzUnresolved { .. } => "session.animation.ez_unresolved",
            Self::EzTransitionRowUnknown { .. } => "session.animation.ez_transition_unknown",
            Self::RootProxyUnidentified { .. } => "session.animation.root_proxy_unidentified",
            Self::RootYawUntranscribed => "session.animation.root_yaw_untranscribed",
            Self::StageNotDriven(_) => "session.animation.stage_not_driven",
            Self::HeadLookCaptureUnavailable { .. } => "session.animation.head_look_capture",
            Self::NoMotionSubstituted { .. } => "session.animation.no_motion_substituted",
            Self::ClipRefusedAbsent { .. } => "session.animation.clip_refused_absent",
            Self::LoopResetSampleUntaken => "session.animation.loop_reset_sample_untaken",
            Self::SubAnimationRefused { .. } => "session.animation.sub_animation_refused",
            Self::SubPoseUnavailable { .. } => "session.animation.sub_pose_unavailable",
            Self::SubTrackUnpublished { .. } => "session.animation.sub_track_unpublished",
            Self::SubPoseUnrouted { .. } => "session.animation.sub_pose_unrouted",
            Self::SubComplementUnsampled { .. } => "session.animation.sub_complement_unsampled",
            Self::SubWrapExhausted { .. } => "session.animation.sub_wrap_exhausted",
            Self::PrecreatedSubUnowned { .. } => "session.animation.precreated_sub_unowned",
            Self::ColourWriteUnowned { .. } => "session.animation.colour_write_unowned",
            Self::SubColourRateQuadReplaced { .. } => "session.animation.sub_colour_rate_quad",
            Self::SubRootTrackRefused { .. } => "session.animation.sub_root_track_refused",
            Self::ControllerUnbound { .. } => "session.animation.controller_unbound",
        }
    }

    /// The identity a repeat is folded on.
    ///
    /// A 300-tick run reaches the same limitation on the same actor sixty times
    /// a second; reporting each would bury the findings and blow the diagnostic
    /// bound. The key is the code plus the *specific* thing it names — the
    /// actor slot and the clip, not merely the code — so "actor 3's clip
    /// 1207#1.1/2 did not resolve" and "actor 9's did not" stay separate
    /// findings while neither repeats. `WorldStats` keeps the exact per-request
    /// counts.
    pub fn key(&self) -> (&'static str, u64) {
        let pack = |actor: ActorId, extra: u32| (u64::from(actor.index) << 32) | u64::from(extra);
        let code = self.code();
        let detail = match self {
            Self::SlotUnset { actor, slot, .. } => pack(*actor, u32::from(*slot)),
            Self::NoCharacterFile { actor } => pack(*actor, 0),
            Self::ClipUnresolved { actor, address } | Self::PoseUnavailable { actor, address } => {
                pack(*actor, address.index)
            }
            Self::ParkRefused { actor, reason } => pack(*actor, *reason as u32),
            Self::EzUnresolved { actor, request, .. } => pack(*actor, u32::from(*request)),
            Self::EzTransitionRowUnknown { now, requested } => {
                (u64::from(*now) << 8) | u64::from(*requested)
            }
            Self::RootProxyUnidentified { address } => u64::from(address.index),
            Self::HeadLookCaptureUnavailable { actor } => pack(*actor, 0),
            Self::RootYawUntranscribed | Self::StageNotDriven(_) | Self::LoopResetSampleUntaken => {
                0
            }
            Self::NoMotionSubstituted { actor, was, .. } => pack(*actor, was.index),
            Self::ClipRefusedAbsent { actor, address } => pack(*actor, address.index),
            Self::SubAnimationRefused { actor, reason } => pack(*actor, *reason as u32),
            Self::SubPoseUnavailable { actor, address }
            | Self::SubTrackUnpublished { actor, address, .. }
            | Self::SubPoseUnrouted { actor, address }
            | Self::SubComplementUnsampled { actor, address }
            | Self::SubWrapExhausted { actor, address }
            | Self::PrecreatedSubUnowned { actor, address }
            | Self::ColourWriteUnowned { actor, address, .. }
            | Self::SubColourRateQuadReplaced { actor, address }
            | Self::SubRootTrackRefused { actor, address }
            | Self::ControllerUnbound { actor, address } => pack(*actor, address.index),
        };
        (code, detail)
    }

    pub fn message(&self) -> String {
        match self {
            Self::SlotUnset { actor, slot, index } => format!(
                "animation-set slot {slot} (animation number {index}) on actor slot {} holds no set: nothing in this session loaded one (opcode 0x20 flags bit {} in this event or an earlier one, the hero's field load, or a person's map entry), so the clip has no address. The game refuses the same request: a null set has no clip address, so nothing plays there either. A session started cold in the middle of an event chain lacks the sets its predecessor loaded; the event's own debug block reloads them",
                actor.index,
                u32::from(*slot) + 2
            ),
            Self::NoCharacterFile { actor } => format!(
                "actor slot {} carries no character file (entity file lookup accepted no band), so no entity package addresses its animations",
                actor.index
            ),
            Self::ClipUnresolved { actor, address } => format!(
                "the asset provider resolved no ClipFacts for {address} (actor slot {}); change animation sub needs the play length, the root channel types and the root velocity, so the block stays parked and no switch is taken",
                actor.index
            ),
            Self::PoseUnavailable { actor, address } => format!(
                "the asset provider sampled no pose for {address} (actor slot {}); the counter \
                 still advances and no node state is published for this actor",
                actor.index
            ),
            Self::ParkRefused { actor, reason } => format!(
                "set animation refused the block for actor slot {}: {reason}. The game's set animation fails the same {} and drops the request too",
                actor.index,
                match reason {
                    ParkError::SlotOutOfRange => "slot check",
                    ParkError::ZeroIndex => "index check",
                    ParkError::Duplicate => "duplicate check",
                    ParkError::RingFull => "ring capacity check",
                }
            ),
            Self::EzUnresolved {
                actor,
                request,
                group,
                kinds,
            } => format!(
                "the Ez arm resolved no clip for request {request:#04x} group {group} on actor slot {}, which holds animation sets of kind(s) {kinds:?}: either the Ez motion table has no row (requests of 0x42 and up have none) or no held set is of the row's kind (animation id >> 10 must be 1 for field or 3 for battle), so no slot can be made active. This session drops the request. The game zeroes the active slot and still records it, and runs it only when slot 0's set is kind 1 or 3: kind 5, the event set a cutscene's opcode 0x20 loads, has no processor and no Ez motion table. In-battle scripts (disk 187) expect the battle's kind 3 set, and a session started cold lacks the sets a predecessor event loaded",
                actor.index
            ),
            Self::EzTransitionRowUnknown { now, requested } => format!(
                "the field transition sub-table has no row for now-motion {now} requested {requested}; only twelve sub-tables are known, so the blend length comes from the default transition length alone"
            ),
            Self::RootProxyUnidentified { address } => format!(
                "no track of {address} carries a whole position channel, so the root proxy the \
                 differ reads is unidentified and no proxy delta is folded into [ch+0x10]"
            ),
            Self::RootYawUntranscribed => "animation proc main counter-rotates the proxy delta by the clip's own root yaw before folding it; the extraction runs through to euler, which is not transcribed here, so the proxy delta is folded un-rotated and the blend trapezoid is exact"
                .to_owned(),
            Self::StageNotDriven(stage) => match stage {
                AnimationStage::Move => "chara move manager has no producer in this session: opcode 0x28/0x29/0x2A are decoded and reported, so no character move is running and movement::character move::run is not called"
                    .to_owned(),
                AnimationStage::Rotate => "chr rotate manager runs in the World's rotate stage (world/stages.rs), not in this standalone driver, so no posture is rotated here"
                    .to_owned(),
                AnimationStage::Collision => "chr collision manager needs a movement::GroundQuery over the displayed map's landscape, which this headless session does not load; the floor follow is not run"
                    .to_owned(),
                AnimationStage::Dynamics => "the dynamics stage has a producer, and this world drove none: no live actor resolved a rig, so no package reaching this session carries an FSS node whose type byte is 0x17 with NDNC tables behind it"
                    .to_owned(),
                AnimationStage::Particles => "the particle emitter and engine stages have a producer, and this world drove none: no opcode 0x38 named an emitter that resolved, and no opcode of the 0x60-0x6F effect family is established as reaching one"
                    .to_owned(),
                other => format!("{other:?} has no producer in this session"),
            },
            Self::LoopResetSampleUntaken => "animation proc main's loop arm stores the start frame, calls change frame sub — which clears the proxy deltas and samples that reset frame — then adds the overshoot and sets the previous counter to the same start frame. The proxy is re-latched here, so no backward cycle is published, but the reset-frame endpoint sample is not taken: the lap tick publishes zero instead of root(start + overshoot) - root(start), one frame of travel a lap"
                .to_owned(),
            Self::NoMotionSubstituted { actor, was, now } => format!(
                "check no motion move replaced the absent move motion {was} with {now} on actor slot {}: init's presence byte has no member for the requested motion, and the authored move-1 clip of the same variant group stands in, as the source does with blend flags 1 over four frames",
                actor.index
            ),
            Self::ClipRefusedAbsent { actor, address } => format!(
                "set animation refuses {address} on actor slot {}: slot {}'s set holds no Kods member {}, so the game's set animation and set sub animation fail before the request reaches the ring; nothing plays there either. This session refuses a direct request the same way, before its ring and direct-count writes; a processor block, or one queued while its set was still loading, is dropped when its switch comes up rather than retried on every later Run",
                actor.index,
                address.slot,
                address.index * 2
            ),
            Self::HeadLookCaptureUnavailable { actor } => format!(
                "a head-look request stands on actor slot {}, and character capture is not transcribed: no LOOK world position, resolved target point or root yaw exists, so HeadLook::step is not run and the published pose keeps every per-axis position lane (defect D007)",
                actor.index
            ),
            Self::SubAnimationRefused { actor, reason } => format!(
                "set sub animation refused the second controller on actor slot {}: {reason}",
                actor.index
            ),
            Self::SubPoseUnavailable { actor, address } => format!(
                "the asset provider sampled no pose for the sub animation {address} on actor \
                 slot {}; its counter still advances and none of the second controller's lanes \
                 reach this Run's published rows",
                actor.index
            ),
            Self::SubTrackUnpublished {
                actor,
                address,
                tracks,
            } => format!(
                "{tracks} track(s) of the sub animation {address} on actor slot {} name no track of the main clip's pose. create controllers binds both controllers to nodes of the same scene asset handler, but this session publishes one row per **main-clip track**, so those lanes reach no published row",
                actor.index
            ),
            Self::SubPoseUnrouted { actor, address } => format!(
                "the sub animation {address} is running on actor slot {} whose main controller published no pose, so there are no rows for animation proc main's second set values to land on; the counter advances and nothing is drawn",
                actor.index
            ),
            Self::SubComplementUnsampled { actor, address } => format!(
                "the sub animation {address} on actor slot {} is inside its own complement region (counter < 0). Starting a sub animation stamps the auto complement on the **main** controller, so the second controller holds no complement points and is evaluated at the negative counter with no snapshot, as an unstamped list is",
                actor.index
            ),
            Self::SubWrapExhausted { actor, address } => format!(
                "the sub animation {address} on actor slot {} did not settle in animation proc main's wrap loop within crate::complement::SUB_WRAP_LIMIT laps, which means its end frame is not above its start frame; the counter is clamped at the end frame rather than spun",
                actor.index
            ),
            Self::PrecreatedSubUnowned { actor, address } => format!(
                "actor slot {} cached sub animation {address} requires qualified controller deletion/reuse; transition unapplied", actor.index),
            Self::ColourWriteUnowned { actor, address, reason } => format!(
                "actor slot {} clip {address} colour write refused: {reason}", actor.index),
            Self::SubColourRateQuadReplaced { actor, address } => format!(
                "the sub animation {address} on actor slot {} drives the renderer's colour-rate quad (ids 37..39 / 42..44). The engine's four lanes are written independently and this session's row carries one written flag for the quad, so the second controller replaces all four lanes rather than the ones it sampled",
                actor.index
            ),
            Self::SubRootTrackRefused { actor, address } => format!(
                "the sub animation {address} on actor slot {} carries a whole-position or whole-rotation channel on the main clip's MoveBox track. Only the main controller's MoveBox entries are retargeted to the private differential object (attach controller), so the second controller's value is an ordinary node write that this session's root row cannot carry; it is refused, not folded into the root proxy",
                actor.index
            ),
            Self::ControllerUnbound { actor, address } => format!(
                "the running clip {address} on actor slot {} was bound to a model that a reload replaced while it played, so its controller drives none of the new model's nodes and nothing is published for it until the next switch binds a new controller; the game's stale controller writes into the freed model instead",
                actor.index
            ),
        }
    }
}

// ---------------------------------------------------------------------------
// Per-actor state
// ---------------------------------------------------------------------------

/// How many distinct clip indices one actor's report retains. A longer run
/// keeps its counters exact and stops growing the list.
pub const MAX_RECORDED_CLIPS: usize = 32;

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MotionSpeedState {
    pub fall: f32,
    pub restore: f32,
    pub applied: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FieldStopTransition {
    pub plan: crate::complement::FieldMotionPlan,
    pub request_flags: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BattlePendingTransition {
    pub plan: crate::animation_request_scheduler::BattleMotionPlan,
    pub request_flags: u8,
}

/// The animation state one actor carries between Runs.
///
/// It lives on [`crate::actors::Actor`] rather than in a side table, so
/// [`crate::checkpoint::WorldState::capture`]'s clone of the [`ActorStore`]
/// carries the ring, the cursors *and* the complement snapshots — which is what
/// makes a seek into the middle of a blend reproduce the digest uninterrupted
/// play published there.
#[serde_with::serde_as]
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ActorAnimation {
    /// Animation halt bits, independent of Character's global halt.
    pub halt_flags_90: u8,
    /// Renderer constructor globals captured at actual model admission,
    /// before any attach callback can change them or colour facts arrive.
    pub renderer_constructors: Option<crate::animation_colour::RendererConstructors>,
    /// Exact set bytes captured at the load edge, independent of cache mode.
    #[serde_as(as = "[Option<crate::snapshot::SharedBytes>; 8]")]
    pub(crate) loaded_sources: [Option<std::sync::Arc<[u8]>>; 8],
    /// Mode 1 bare rows or mode 2 constructed controllers and their lifetime.
    pub(crate) precreated_sources: [Option<crate::animation_precreate::PrecreatedSourceTable>; 8],
    /// Per-slot motion attribute: `None` is a null attribute (as constructed);
    /// `Some` is the bit last computed, whether the set data attached then
    /// answers index 7. Neither detach nor a pending load clears it; only a
    /// kind 1/3 attach rewrites it.
    pub(crate) motion_attributes: [Option<bool>; 8],
    /// Shared live renderer colour values written by SAF and AutoRate.
    pub colours: Option<crate::animation_colour::ModelColourState>,
    /// Exact selected-model IDOM modifier fields applied by SAF controllers.
    pub modifiers: crate::animation_precreate::modifiers::ModifierRuntimeState,
    /// Selected-model SPF texture animation objects, retained across switches.
    pub texture_modifiers: crate::animation_texture_modifier::TextureModifierRuntimeState,
    /// Selected RTA volume fields written through collision-target SAF entries.
    pub collision_fields: crate::animation_precreate::collision::CollisionRuntimeState,
    /// Actor-owned script data and frame marker cursor, included in checkpoints.
    pub script: crate::animation_script::AnimationScript,
    pub script_reset: u64,
    /// Supported field lasting request, consumed before animation each Run.
    pub field_lasting: Option<FieldLasting>,
    /// Immediate field request, preferred to lasting for one update.
    pub field_immediate: Option<(u8, FieldLasting)>,
    /// Deferred field request retained across negative blend frames.
    pub field_deferred: Option<(u8, FieldLasting)>,
    /// The start step's selected flag-4 stop, released by this Main's finish.
    pub field_pending_stop: Option<FieldStopTransition>,
    /// Field processor countdown byte, consumed by the no-motion check before
    /// inhibit.
    pub field_switch_countdown: u8,
    /// Battle processor countdown byte and saved transition. This is
    /// independent of the field processor and survives its finish callback.
    pub battle_switch_countdown: u8,
    pub battle_pending_transition: Option<BattlePendingTransition>,

    pub motion_active_slot: u8,

    pub motion_processor: Option<EzProcessor>,

    pub direct_motion_count: u32,

    pub motion_status: u8,

    pub(crate) publication_flags_91: crate::animation_publication::PublicationFlags91,
    pub motion_speed: MotionSpeedState,
    /// This tick's sampled pose.
    pub pose: ActorPose,
    /// Last successful main-controller sample, before sub overlay. Independent
    /// clone application must still qualify controller mode and apply-once
    /// state before reusing it. Stopped controllers may leave these rows;
    /// sample presence alone never establishes a live controller.
    pub main_pose: ActorPose,
    /// Source controller generations installed on this clone. None forces
    /// first construction; model invalidation/clone creation clears it.
    pub(crate) clone_controller_serials: Option<(u64, u64)>,
    /// The animation's clone source, independent of the character's own.
    /// Detaching animation clears these while the character may remain a clone.
    pub(crate) clone_source: Option<ActorId>,
    pub(crate) clone_next: Option<ActorId>,

    pub applied: PoseSnapshot,
    /// The copy frozen at the last switch that stamped one.
    pub complement: PoseSnapshot,
    /// Which clip the buffers above were sized for.
    pub prepared: Option<ClipAddress>,
    /// The clip currently running, addressed.
    pub clip: Option<ClipAddress>,

    pub root_delta: [f32; 3],

    pub root_delta_world_space: bool,
    /// Fall's differ uses the live rigid handler frame.
    /// The consumer receives its current frame after Rotate, rather than
    /// freezing the producer's world vector or using a previous posture.
    pub root_delta_native_frame: bool,

    reflected_posture: crate::placement::Posture,
    /// The root track's position last tick, for the proxy delta.
    root_previous: Option<[f32; 3]>,

    root_rotation_previous: Option<[f32; 4]>,

    root_rotation_delta: Option<[f32; 4]>,

    raw_proxy_position_delta: [f32; 3],

    raw_proxy_rotation_delta: [f32; 4],
    /// Stored differential-object position, independent of first-write latches.
    stored_proxy_position: Option<[f32; 3]>,
    stored_proxy_posture: Option<[f32; 4]>,

    root_switch_delta: Option<[f32; 3]>,
    /// Raw Main stack rotation retained through transitions.
    root_switch_rotation: Option<[f32; 4]>,
    /// The track index the root proxy was found at.
    root_track: Option<usize>,
    /// The track carrying MoveBox's slot-1 rotation controller. It may differ
    /// from the position track when the FAS has duplicate named rows.
    root_rotation_track: Option<usize>,
    /// Switches actually taken.
    pub switches: u64,
    /// Switches whose `T` was non-zero, so a complement point was stamped.
    pub blends: u64,
    /// Distinct clips played, in first-play order, bounded. Full addresses, so
    /// a report names the package member rather than a bare index.
    pub clips_played: Vec<ClipAddress>,

    pub head_look_requested: bool,

    pub sub: crate::complement::SubAnimation,
    /// Where the running sub clip lives, addressed the way [`ActorPose::clip`]
    /// addresses the main one.
    pub sub_clip: Option<ClipAddress>,

    pub sub_frame: f32,
    /// The second controller's own sampled rows, laid over [`ActorAnimation::pose`]
    /// by [`ActorPose::overlay`] every Run. Its own store, because the two
    /// clips have different track lists.
    pub sub_pose: ActorPose,
    /// What the last overlay reached.
    pub sub_overlay: Overlay,

    pub(crate) sub_attached_for: Option<Option<u8>>,
    /// The polygon object's UV-shift lanes keep their last written value
    /// after the writing controller stops; keyed by track name/occurrence.
    pub(crate) retained_uv_shift: Vec<([u8; TRACK_NAME_BYTES], usize, [Option<f32>; 4])>,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FieldLasting {
    pub resolution: EzResolution,
    pub request: crate::complement::EzRequest,
    pub pending_blend: Option<f32>,
}

impl ActorAnimation {
    /// A model is attached but the running main controller is bound to none
    /// of its nodes, as when the model was replaced under a running clip.
    pub(crate) fn main_controller_unbound(&self) -> bool {
        self.colours
            .as_ref()
            .is_some_and(|model| model.main_tracks.is_none() || model.main_entries.is_none())
    }

    /// Transform with the same retained object posture used by final differ
    /// reflection. Field collision queries and final application must agree.
    pub(crate) fn world_root_delta(&self) -> [f32; 3] {
        if self.root_delta_world_space {
            self.root_delta
        } else {
            crate::movement::rotate_local_step(
                self.root_delta,
                self.reflected_posture.pitch,
                self.reflected_posture.yaw,
            )
        }
    }

    pub(crate) fn world_root_delta_in_frame(&self, frame: &crate::dynamics::Matrix) -> [f32; 3] {
        if self.root_delta_native_frame && !self.root_delta_world_space {
            crate::dynamics::transform_direction(frame, self.root_delta)
        } else {
            self.world_root_delta()
        }
    }

    pub(crate) fn root_track(&self) -> Option<usize> {
        self.root_track
    }

    pub(crate) fn is_motion_proxy_track(&self, track: usize) -> bool {
        if let Some(entries) = self
            .colours
            .as_ref()
            .and_then(|model| model.main_entries.as_ref())
        {
            return entries.iter().any(|entry| {
                entry.track == track
                    && entry.target == crate::animation_colour::ControllerTarget::Differential
                    && entry.interface == crate::animation_colour::ControllerInterface::Present
            });
        }
        // Legacy providers without controller metadata expose only the
        // canonical root identities discovered in ClipFacts.
        is_motion_proxy_track(track, self.root_track, self.root_rotation_track)
    }

    pub(crate) fn clear_motion_proxy(&mut self) {
        self.root_previous = None;
        self.root_rotation_previous = None;
        self.root_rotation_delta = None;
        self.root_switch_delta = None;
        self.root_switch_rotation = None;
        self.root_delta = [0.0; 3];
        self.root_delta_world_space = false;
        self.root_delta_native_frame = false;
    }

    fn begin_ordinary_switch(&mut self, root_switch: Option<[f32; 3]>) {
        self.root_rotation_delta = None;
        self.root_delta = [0.0; 3];
        self.root_previous = None;
        self.root_rotation_previous = None;
        self.root_switch_delta = root_switch;
    }

    fn advance_motion_proxy_position(&mut self, now: [f32; 3]) -> [f32; 3] {
        if let Some(previous) = self.root_previous.replace(now) {
            self.raw_proxy_position_delta = std::array::from_fn(|lane| now[lane] - previous[lane]);
        }
        self.stored_proxy_position = Some(now);
        self.raw_proxy_position_delta
    }

    fn advance_motion_proxy_rotation(&mut self, now: [f32; 4]) -> [f32; 4] {
        if let Some(previous) = self.root_rotation_previous.replace(now) {
            self.raw_proxy_rotation_delta = root_rotation_differ(previous, now);
        }
        self.stored_proxy_posture = Some(now);
        self.raw_proxy_rotation_delta
    }
    fn apply_outgoing_raw(&mut self, outgoing: Option<OutgoingRoot>) {
        if let Some(outgoing) = outgoing {
            self.raw_proxy_position_delta = outgoing.raw_position_delta;
            self.raw_proxy_rotation_delta = outgoing.raw_rotation_delta;
            if let Some(position) = outgoing.position {
                self.stored_proxy_position = Some(position);
            }
            if let Some(posture) = outgoing.posture {
                self.stored_proxy_posture = Some(posture);
            }
        }
    }
    pub(crate) fn reset_raw_proxy_constructor(&mut self) {
        self.raw_proxy_position_delta = [0.0; 3];
        self.raw_proxy_rotation_delta = [0.0; 4];
        self.stored_proxy_position = None;
        self.stored_proxy_posture = None;
    }
    pub(crate) fn stored_proxy_values(&self) -> (Option<[f32; 3]>, Option<[f32; 4]>) {
        (self.stored_proxy_position, self.stored_proxy_posture)
    }
    /// The tick's published differential becomes the stored one: a clip
    /// without a root rotation channel keeps the identity, so its endpoint
    /// fold leaves the posture alone.
    fn retain_published_differential(&mut self, position: [f32; 3]) {
        let rotation = self.root_rotation_delta.unwrap_or([0.0, 0.0, 0.0, 1.0]);
        self.raw_proxy_rotation_delta = crate::vu0::micro_normalize4(rotation);
        self.raw_proxy_position_delta = position;
    }
    pub(crate) fn raw_proxy_differential(&self) -> ([f32; 3], [f32; 4]) {
        (self.raw_proxy_position_delta, self.raw_proxy_rotation_delta)
    }
    pub(crate) fn root_rotation_state(&self) -> [Option<[f32; 4]>; 3] {
        [
            self.root_rotation_previous,
            self.root_rotation_delta,
            self.root_switch_rotation,
        ]
    }

    pub(crate) fn take_root_rotation_delta(&mut self) -> Option<[f32; 4]> {
        self.root_rotation_delta.take()
    }

    /// Note one clip as played, bounded.
    fn record_clip(&mut self, address: ClipAddress) {
        if self.clips_played.contains(&address) || self.clips_played.len() >= MAX_RECORDED_CLIPS {
            return;
        }
        self.clips_played.push(address);
    }
    /// Every heap buffer this actor's animation state owns, on top of
    /// `size_of::<ActorAnimation>()`: the sampled pose, **both** complement
    /// snapshots — the applied state and the copy frozen at the last switch —
    /// and the bounded clip log.
    ///
    /// The checkpoint budget needs all of this:
    /// [`crate::checkpoint::WorldState`] costs an actor at `size_of::<Actor>()`
    /// and the pose rows live behind three `Vec`s. On `757/2` that is the
    /// difference between ~57 KiB and ~0.5 MiB per checkpoint.
    pub fn retained_bytes(&self) -> usize {
        self.pose.retained_bytes()
            + self
                .loaded_sources
                .iter()
                .flatten()
                .map(|bytes| bytes.len())
                .sum::<usize>()
            + self
                .precreated_sources
                .iter()
                .flatten()
                .map(|table| table.retained_bytes())
                .sum::<usize>()
            + self.main_pose.retained_bytes()
            + self
                .colours
                .as_ref()
                .map_or(0, |state| state.retained_bytes())
            + self.modifiers.retained_bytes()
            + self.texture_modifiers.retained_bytes()
            + self.collision_fields.retained_bytes()
            + self.script.retained_bytes()
            + self.sub_pose.retained_bytes()
            + self.applied.retained_bytes()
            + self.complement.retained_bytes()
            + self.clips_played.capacity() * std::mem::size_of::<ClipAddress>()
    }
}

impl AnimationDriver {
    /// Switching a motion group writes only the logical immediate row and
    /// retains motion_active_slot. drive_field_lasting resolves that live slot
    /// at the later main consumer; no clip/counter is installed here.
    pub fn queue_motion_group(
        &mut self,
        actors: &mut ActorStore,
        id: ActorId,
        request: crate::fall_control::MotionGroupRequest,
    ) -> io::Result<bool> {
        let Some(actor) = actors.get_mut(id) else {
            return Ok(false);
        };
        Self::queue_motion_group_actor(actor, request)
    }

    pub(crate) fn queue_motion_group_actor(
        actor: &mut crate::actors::Actor,
        request: crate::fall_control::MotionGroupRequest,
    ) -> io::Result<bool> {
        let mut immediate = actor.animation.field_immediate;
        let admitted = Self::admit_motion_group_row(
            &mut immediate,
            actor.animation.motion_active_slot,
            &actor.animation_sets,
            request,
        )?;
        actor.animation.field_immediate = immediate;
        Ok(admitted)
    }

    /// The immediate row a motion-group switch admits, from the actor's
    /// active slot and animation sets. A refusal leaves the row untouched.
    pub(crate) fn admit_motion_group_row(
        immediate: &mut Option<(u8, FieldLasting)>,
        active_slot: u8,
        sets: &[Option<u32>],
        request: crate::fall_control::MotionGroupRequest,
    ) -> io::Result<bool> {
        if immediate
            .as_ref()
            .is_some_and(|(old, _)| request.priority < *old)
        {
            return Ok(false);
        }
        let resolution = crate::animation_request_scheduler::active_resolution(
            active_slot,
            sets,
            request.motion,
            request.group,
        )
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "native motion-group immediate row has no qualified active processor",
            )
        })?;
        let row = FieldLasting {
            resolution,
            request: crate::complement::EzRequest {
                request: request.motion,
                flags: request.flags,
                pending_blend: None,
                play_speed: request.speed,
            },
            pending_blend: None,
        };
        Ok(crate::animation_request_scheduler::admit_immediate(
            immediate,
            request.priority,
            row,
        ))
    }
}

// ---------------------------------------------------------------------------
// The driver
// ---------------------------------------------------------------------------

/// Bounds the animation stage puts on its own reporting memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AnimationLimits {
    /// Diagnostics retained before the stage starts counting drops.
    pub diagnostics: usize,
    /// Track rows published per actor per tick. A package with more tracks
    /// still animates in full; the publication is truncated and the count says
    /// by how much.
    pub published_tracks: usize,
}

impl Default for AnimationLimits {
    fn default() -> Self {
        Self {
            diagnostics: 4_096,
            published_tracks: 512,
        }
    }
}

/// Counters a report prints.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AnimationStats {
    pub parked: u64,

    pub switches: u64,
    /// Switches that stamped a complement point (`T != 0`).
    pub complement_blends: u64,
    /// Ticks a pose was sampled through the complement path.
    pub blended_ticks: u64,
    /// Poses sampled.
    pub poses_sampled: u64,
    /// Switches refused because no `ClipFacts` resolved.
    pub clips_unresolved: u64,

    pub clips_substituted: u64,
    /// Clips whose facts resolved.
    pub clips_resolved: u64,

    pub root_proxy_clamped: u64,

    pub move_end_differ_edits: u64,
    /// Ez requests resolved through the play table.
    pub ez_resolved: u64,
    /// Ez requests the play table did not answer.
    pub ez_unresolved: u64,
    /// Clips that reached their end frame with nothing parked.
    pub clips_finished: u64,
    /// Laps a repeating clip took.
    pub loops: u64,
    /// Ticks a differ actually moved an actor.
    pub differ_applications: u64,

    pub sub_arms: u64,

    pub sub_arms_refused_by_gate: u64,

    pub sub_stops: u64,
    /// Sub poses sampled.
    pub sub_poses_sampled: u64,

    pub sub_loops: u64,
    /// Rows the second controller won this session.
    pub sub_tracks_overlaid: u64,
    /// Lanes the second controller won this session.
    pub sub_lanes_overlaid: u64,
}

/// The animation stage of one Run.
///
/// It holds no per-actor state: that lives on the actor, so a checkpoint
/// carries it. What lives here is the stage's own reporting — counters, the
/// bounded diagnostic channel and the "reported once" set — which
/// [`crate::checkpoint`] deliberately does **not** restore, for the same reason
/// world diagnostics are not restored: they are the record of what a run did,
/// not simulation state, and a silent replay must not re-emit them.
#[serde_with::serde_as]
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AnimationDriver {
    /// Refilled by World at each Run; no checkpoint state lives here.
    pub accuracy: crate::accuracy::AccuracyPolicy,
    pub accuracy_tick: u64,
    limits: AnimationLimits,
    stats: AnimationStats,
    diagnostics: Vec<AnimationDiagnostic>,
    dropped: u64,
    /// Every [`AnimationDiagnostic::key`] already reported, so a limitation is
    /// stated once per thing it names rather than once per Run.
    #[serde_as(as = "Vec<(crate::snapshot::StaticStr, _)>")]
    reported_once: Vec<(crate::snapshot::StaticName, u64)>,

    root_endpoint: ActorPose,
    /// Scratch for the clamped root-proxy sample once the counter has passed
    /// the running block's end frame.
    root_clamped: ActorPose,
}

impl AnimationDriver {
    pub fn new(limits: AnimationLimits) -> Self {
        Self {
            limits,
            ..Self::default()
        }
    }

    pub(crate) fn set_play_speed(
        &mut self,
        actors: &mut ActorStore,
        id: ActorId,
        speed: f32,
    ) -> bool {
        let Some(actor) = actors.get_mut(id) else {
            return false;
        };
        actor.anim.set_play_speed(speed);
        if let Some(lasting) = actor.animation.field_lasting.as_mut() {
            lasting.request.play_speed = 0.0;
        }
        true
    }

    /// Fall override, one-update restore, then the selected request with flag
    /// 0x40. A zero selected value leaves the main speed unchanged. The virtual
    /// setter clears lasting speed even when an immediate request supplied it.
    fn apply_main_speed(&mut self, actors: &mut ActorStore, id: ActorId) {
        let Some(actor) = actors.get(id) else {
            return;
        };
        let state = actor.animation.motion_speed;
        let selected = actor
            .animation
            .field_immediate
            .map(|(_, request)| request)
            .or(actor.animation.field_lasting);
        let mut speed = if state.fall != 0.0 {
            state.fall
        } else {
            state.restore
        };
        if speed == 0.0 {
            speed = selected
                .filter(|request| request.request.flags & 0x40 != 0)
                .map_or(0.0, |request| request.request.play_speed);
        }
        if speed != 0.0 {
            self.set_play_speed(actors, id, speed);
            if let Some(actor) = actors.get_mut(id) {
                actor.animation.motion_speed.applied = true;
            }
        }
    }

    pub fn limits(&self) -> AnimationLimits {
        self.limits
    }
    pub fn stats(&self) -> AnimationStats {
        self.stats
    }
    pub fn diagnostics(&self) -> &[AnimationDiagnostic] {
        &self.diagnostics
    }
    pub fn dropped(&self) -> u64 {
        self.dropped
    }
    pub fn take_diagnostics(&mut self) -> Vec<AnimationDiagnostic> {
        std::mem::take(&mut self.diagnostics)
    }

    pub fn note(&mut self, diagnostic: AnimationDiagnostic) {
        let key = diagnostic.key();
        if self.reported_once.contains(&key) {
            return;
        }
        if self.diagnostics.len() >= self.limits.diagnostics {
            self.dropped = self.dropped.saturating_add(1);
            return;
        }
        self.reported_once.push(key);
        self.diagnostics.push(diagnostic);
    }

    /// Report a stage that has no producer, once per stage.
    pub fn note_stage(&mut self, stage: AnimationStage) {
        let ordinal = match stage {
            AnimationStage::Move => 1,
            AnimationStage::Rotate => 2,
            AnimationStage::Collision => 3,
            AnimationStage::Dynamics => 4,
            AnimationStage::Particles => 5,
            _ => return,
        };
        let key = ("session.animation.stage_not_driven", ordinal);
        if self.reported_once.contains(&key) {
            return;
        }
        if self.diagnostics.len() >= self.limits.diagnostics {
            self.dropped = self.dropped.saturating_add(1);
            return;
        }
        self.reported_once.push(key);
        self.diagnostics
            .push(AnimationDiagnostic::StageNotDriven(stage));
    }

    /// Direct motion switch. A request the animation setter refuses changes
    /// nothing past the lasting-request clear: the setter returns before the
    /// request fields are written, and the refusal precedes every ring write.
    pub(crate) fn park_direct(
        &mut self,
        actors: &mut ActorStore,
        id: ActorId,
        request: AnimationRequest,
    ) -> bool {
        let Some(actor) = actors.get_mut(id) else {
            return false;
        };
        // The lasting request is cleared before the setter can refuse.
        actor.animation.field_lasting = None;
        let was_empty = actor.anim.running().is_none() && actor.anim.next_parked().is_none();
        if self.direct_clip_refused(actors, id, request) || !self.park(actors, id, request) {
            return false;
        }
        if let Some(actor) = actors.get_mut(id) {
            let count = &mut actor.animation.direct_motion_count;
            if request.replaces() {
                *count = 0;
            } else if *count == 0 && !was_empty {
                *count = 1;
            }
            *count = count.wrapping_add(1);
            actor.animation.motion_status = 2;
            // A direct switch bypasses the processor. No held next survives
            // across clips (only the motion-switch handoff touches it, clearing
            // it); each starting pass re-plans from the running clip, so a stop
            // held for the replaced clip is void.
            actor.animation.battle_pending_transition = None;
        }
        true
    }

    /// The animation setter checks the set for the clip before its dedupe, its
    /// replace-clear and its ring-full check, and returns -1 when that check
    /// fails. The check fails for slot 8, a null set pointer or a set without
    /// Kods member `index * 2`. A slot whose set is still loading has no bytes
    /// here yet: its block parks and the switch decides
    /// ([`Self::take_switch_prepared`]).
    fn direct_clip_refused(
        &mut self,
        actors: &ActorStore,
        id: ActorId,
        request: AnimationRequest,
    ) -> bool {
        let Some(actor) = actors.get(id) else {
            return false;
        };
        // A clone, a slot byte of 9 or more and a zero index are refused before
        // the set check; park reports those with their own reason.
        if actor.animation.clone_source.is_some()
            || request.slot >= crate::complement::MAX_SLOT
            || request.index == 0
        {
            return false;
        }
        // Only the low 24 bits are checked, and zero is refused.
        let index = request.index & 0x00FF_FFFF;
        let slot = usize::from(request.slot);
        if index == 0 || slot >= crate::actors::ANIMATION_SLOTS {
            return true;
        }
        let Some(set) = actor.animation_slot(request.slot) else {
            // An actor without a character file is a gap in this session's
            // entity lookup, not a game state: nothing loads its sets
            // here, so its block parks as before (take_switch_prepared drops
            // an empty slot's block only for an actor with a file, too).
            if actor.file.is_none() {
                return false;
            }
            self.note(AnimationDiagnostic::SlotUnset {
                actor: id,
                slot: request.slot,
                index: request.index,
            });
            return true;
        };
        let Some(source) = actor
            .animation
            .loaded_sources
            .get(slot)
            .and_then(Option::as_ref)
            .or_else(|| {
                actor
                    .animation
                    .precreated_sources
                    .get(slot)
                    .and_then(Option::as_ref)
                    .map(|table| table.source())
            })
        else {
            return false;
        };
        if !kods_member_absent(source, index * 2) {
            return false;
        }
        if let Some(file) = actor.file {
            self.note(AnimationDiagnostic::ClipRefusedAbsent {
                actor: id,
                address: ClipAddress {
                    disk: file.disk,
                    set,
                    index: request.index,
                    slot: request.slot,
                },
            });
        }
        true
    }

    pub fn park(
        &mut self,
        actors: &mut ActorStore,
        id: ActorId,
        request: AnimationRequest,
    ) -> bool {
        let Some(actor) = actors.get_mut(id) else {
            return false;
        };
        // An animation object with a source is refused.
        if actor.animation.clone_source.is_some() {
            return false;
        }
        match actor.anim.set_animation(request) {
            Ok(_) => {
                self.stats.parked = self.stats.parked.saturating_add(1);
                true
            }
            Err(reason) => {
                self.note(AnimationDiagnostic::ParkRefused { actor: id, reason });
                false
            }
        }
    }

    pub fn set_sub_animation(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
        data: SubAnimationData,
    ) -> io::Result<bool> {
        let Some(actor) = actors.get(id) else {
            return Ok(false);
        };

        if !actor.anim.data_attached() || data.index == 0 {
            return Ok(false);
        }
        // Sub-animations have the same clone refusal.
        if actor.animation.clone_source.is_some() {
            return Ok(false);
        }
        let Some(file) = actor.file else {
            self.note(AnimationDiagnostic::NoCharacterFile { actor: id });
            return Ok(false);
        };
        let Some(set) = actor.animation_slot(data.slot) else {
            self.note(AnimationDiagnostic::SlotUnset {
                actor: id,
                slot: data.slot,
                index: data.index,
            });
            return Ok(false);
        };
        let address = ClipAddress {
            disk: file.disk,
            set,
            index: data.index,
            slot: data.slot,
        };
        if let Some(table) = actor
            .animation
            .precreated_sources
            .get(usize::from(data.slot))
            .and_then(Option::as_ref)
        {
            if table.source_offset(data.index as usize).is_none() {
                return Ok(false);
            }
            if actors
                .get(id)
                .is_some_and(|actor| actor.animation.sub.running().is_some())
            {
                self.stop_sub_animation(actors, id);
            }
            Self::prepare_colour_model(actors, assets, id)?;
            match Self::acquire_cached_sub(actors, assets, id, address)? {
                Some(crate::animation_precreate::RowAcquisition::Missing) => return Ok(false),
                Some(crate::animation_precreate::RowAcquisition::Dangling) => {
                    return Err(crate::accuracy::UnsupportedBehavior::new(
                        "AM05",
                        format!(
                            "actor slot {} cached secondary row {address} is a deleted object",
                            id.index
                        ),
                        self.accuracy_tick,
                    )
                    .into_error());
                }
                _ => {}
            }
        }

        let Some(resolved) = actors
            .get(id)
            .map(|actor| actor.animation.controller_source(address))
            .unwrap_or_default()
            .facts(assets, address, 0.0, false)?
        else {
            self.note(AnimationDiagnostic::ClipRefusedAbsent { actor: id, address });
            return Ok(false);
        };
        Self::prepare_colour_model(actors, assets, id)?;
        let Some(actor) = actors.get_mut(id) else {
            return Ok(false);
        };
        let attached = actor.anim.data_attached();
        match actor
            .animation
            .sub
            .set(data, resolved.clip.length, attached)
        {
            Ok(_) => {
                actor.animation.sub_clip = Some(address);
                actor.animation.sub_pose.reset_controller_apply_state();
                self.stats.sub_arms = self.stats.sub_arms.saturating_add(1);
                Self::bind_colour_controller(actors, assets, id, address, true)?;
                self.rebuild_clone_controllers(actors, id)?;
                Ok(true)
            }
            Err(reason) => {
                self.note(AnimationDiagnostic::SubAnimationRefused { actor: id, reason });
                Ok(false)
            }
        }
    }

    pub fn stop_sub_animation(&mut self, actors: &mut ActorStore, id: ActorId) -> bool {
        let Some(actor) = actors.get_mut(id) else {
            return false;
        };

        if actor.animation.clone_source.is_some() {
            return false;
        }
        let running = actor.animation.sub.running().is_some();
        if let Some(block) = actor.animation.sub.running()
            && let Some(table) = actor
                .animation
                .precreated_sources
                .get_mut(usize::from(block.slot))
                .and_then(Option::as_mut)
            && table.delete_cached_sub(block.index as usize).is_err()
        {
            return false;
        }
        actor.animation.sub.stop();
        actor.animation.clear_controller_lifetime(true);
        Self::stop_clone_controllers(actors, id, true);
        if running {
            self.stats.sub_stops = self.stats.sub_stops.saturating_add(1);
        }
        running
    }

    pub fn ez_blend(
        &mut self,
        now_motion: Option<u8>,
        requested_motion: u8,
        request_flags: u8,
        pending: Option<f32>,
    ) -> f32 {
        let row = now_motion.and_then(|now| {
            let row = transition_row(now, requested_motion);
            if row.is_none() {
                self.note(AnimationDiagnostic::EzTransitionRowUnknown {
                    now,
                    requested: requested_motion,
                });
            }
            row
        });
        let pending_bits = pending.and_then(pending_blend_flags);
        let (flags, frames) = match (row, pending_bits) {
            (Some(row), Some((bits, pending_frames))) => {
                (row.blend_flags | bits, row.blend_frames.max(pending_frames))
            }
            (Some(row), None) => (row.blend_flags, row.blend_frames),
            (None, Some((bits, pending_frames))) => (bits, pending_frames),
            (None, None) => return EZ_LASTING_DEFAULT_BLEND,
        };
        ez_blend_frames(request_flags, flags, frames)
    }

    /// One Run's character work, walking [`ENGINE_STAGES`] by index.
    ///
    /// `sync` is the sync count for this Run — the same value every timer and
    /// animation counter steps by.
    pub fn run(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        sync: f32,
    ) -> io::Result<()> {
        for stage in ENGINE_STAGES {
            match stage {
                AnimationStage::AllAnimationProcess => {
                    self.all_animation_process(actors, assets, sync)?;
                }
                AnimationStage::Move | AnimationStage::Rotate | AnimationStage::Collision => {
                    self.note_stage(stage);
                }
                AnimationStage::HeadLookStep => self.head_look_step(actors),
                AnimationStage::HeadLookApply => {
                    // `HeadLookOutput` carries rotations only and
                    // `NodeOverrides::apply_head_look` cannot reach a per-axis
                    // position lane. With no solve to
                    // apply there is nothing to write, and the published pose's
                    // lanes are the sampler's, untouched.
                }
                AnimationStage::Differ => self.reflect_differ(actors),
                AnimationStage::Dynamics | AnimationStage::Particles => self.note_stage(stage),
            }
        }
        Ok(())
    }

    pub fn all_animation_process(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        sync: f32,
    ) -> io::Result<()> {
        for index in 0..ACTOR_SLOTS {
            let Some(id) = actors.id_at_index(index) else {
                continue;
            };
            self.actor_tick(actors, assets, id, sync)?;
        }
        Ok(())
    }

    /// Resolve one parked or running block to a clip address.
    fn address_of(
        &mut self,
        actors: &ActorStore,
        id: ActorId,
        request: AnimationRequest,
    ) -> Option<ClipAddress> {
        let actor = actors.get(id)?;
        let Some(file) = actor.file else {
            self.note(AnimationDiagnostic::NoCharacterFile { actor: id });
            return None;
        };
        let Some(set) = actor.animation_slot(request.slot) else {
            self.note(AnimationDiagnostic::SlotUnset {
                actor: id,
                slot: request.slot,
                index: request.index,
            });
            return None;
        };
        Some(ClipAddress {
            disk: file.disk,
            set,
            index: request.index,
            slot: request.slot,
        })
    }

    fn manager_animation_admitted(actor: &crate::actors::Actor) -> bool {
        actor.data_attached
            && !actor.render.no_render
            && actor.halt_mask == 0
            && actor.animation.halt_flags_90 == 0
    }

    pub(crate) fn main_admitted(actor: &crate::actors::Actor, sync: f32) -> bool {
        Self::manager_animation_admitted(actor)
            && actor.anim.data_attached()
            && actor.animation.clone_source.is_none()
            && sync != 0.0
    }

    pub(crate) fn implicit_main_stop_needed(actor: &crate::actors::Actor) -> bool {
        Self::manager_animation_admitted(actor)
            && actor.anim.data_attached()
            && actor.animation.clone_source.is_none()
            && actor.animation.field_immediate.is_none()
            && actor.animation.field_lasting.is_none()
            && actor.animation.direct_motion_count == 0
            && (actor
                .anim
                .running()
                .is_some_and(|request| request.index & 0x00ff_ffff != 0)
                || actor.anim.next_parked().is_some())
    }

    fn stop_main_without_interpreter(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
    ) -> io::Result<()> {
        let Some(actor) = actors.get(id) else {
            return Ok(());
        };
        if !Self::implicit_main_stop_needed(actor) {
            return Ok(());
        }
        if actor.anim.flags() & running_flags::SCRIPT_ACTIVE == 0
            && actor
                .anim
                .running()
                .is_some_and(|request| request.behaviour & 0x20 == 0)
            && let Some(address) = actor.animation.clip
            && actor
                .animation
                .controller_source(address)
                .script(assets, address)?
                .is_some()
        {
            return Err(crate::accuracy::UnsupportedBehavior::new(
                "AM05",
                "implicit animation stop requires the private-script interpreter",
                self.accuracy_tick,
            )
            .into_error());
        }
        self.stop_animation(actors, id);
        Ok(())
    }

    pub(crate) fn actor_tick(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
        sync: f32,
    ) -> io::Result<()> {
        self.stop_main_without_interpreter(actors, assets, id)?;
        if !self.begin_actor_tick(actors, assets, id, sync)? {
            return Ok(());
        }
        let changed = actors
            .get(id)
            .is_some_and(|actor| actor.anim.frame_pending());
        if changed {
            // The controller-only adapter has no private interpreter. Refuse
            // an attached private program instead of silently skipping its seek.
            if let Some(actor) = actors.get(id)
                && actor
                    .anim
                    .running()
                    .is_some_and(|block| block.behaviour & 0x20 == 0)
                && let Some(address) = actor.animation.clip
                && actor
                    .animation
                    .controller_source(address)
                    .script(assets, address)?
                    .is_some()
            {
                return Err(crate::accuracy::UnsupportedBehavior::new(
                    "AM04",
                    "frame seek requires the animation private-script interpreter",
                    self.accuracy_tick,
                )
                .into_error());
            }
            self.change_frame_root(actors, assets, id)?;
        }
        self.finish_actor_tick(actors, assets, id, sync, changed)?;
        let Some(actor) = actors.get(id) else {
            return Ok(());
        };
        if actor.anim.flags() & running_flags::FINISHED == 0 {
            Self::clear_main_requests(actors, id);
            return Ok(());
        }
        if actor.anim.frame_pending() {
            return Err(crate::accuracy::UnsupportedBehavior::new(
                "AM04",
                "finish with callback frame request requires native main-loop ordering",
                self.accuracy_tick,
            )
            .into_error());
        }
        if actor
            .anim
            .running()
            .is_some_and(|block| block.behaviour & 0x20 == 0)
            && let Some(address) = actor.animation.clip
            && actor
                .animation
                .controller_source(address)
                .script(assets, address)?
                .is_some()
        {
            return Err(crate::accuracy::UnsupportedBehavior::new(
                "AM04",
                "animation finish cleanup requires the private-script interpreter",
                self.accuracy_tick,
            )
            .into_error());
        }
        self.stop_animation(actors, id);
        Self::clear_main_requests(actors, id);
        Ok(())
    }

    /// The derived update returns from the base update before these one-update
    /// stores, then clears the represented requests.
    pub(crate) fn clear_main_requests(actors: &mut ActorStore, id: ActorId) {
        if let Some(actor) = actors.get_mut(id) {
            actor.animation.motion_status = if actor.animation.direct_motion_count != 0 {
                2
            } else if actor.animation.field_immediate.is_some()
                || actor.animation.field_lasting.is_some()
            {
                1
            } else {
                0
            };
            actor.animation.field_immediate = None;
            actor.animation.field_pending_stop = None;
            if let Some(lasting) = actor.animation.field_lasting.as_mut() {
                lasting.request.flags &= !1;
            }
            actor.animation.motion_speed.restore = 0.0;
            actor.animation.motion_speed.applied = false;
        }
    }

    pub(crate) fn change_frame_root(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
    ) -> io::Result<()> {
        let Some(actor) = actors.get_mut(id) else {
            return Ok(());
        };
        actor.anim.consume_frame_request();
        let frame = actor.anim.counter();
        self.reset_root_at(actors, assets, id, frame)
    }

    fn reset_root_at(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
        frame: f32,
    ) -> io::Result<()> {
        let Some(actor) = actors.get_mut(id) else {
            return Ok(());
        };
        actor.animation.clear_motion_proxy();
        actor.anim.set_root_delta([0.0; 3]);
        let Some(address) = actor.animation.clip else {
            return Ok(());
        };
        if actor.animation.main_controller_unbound() {
            return Ok(());
        }

        let entries = crate::animation_publication::root_only_entries(
            actor.animation.colours.as_ref().ok_or_else(|| {
                crate::accuracy::UnsupportedBehavior::new(
                    "AM05",
                    "frame reset requires resolved controller targets",
                    self.accuracy_tick,
                )
                .into_error()
            })?,
            actor.animation.main_pose.controller_nonnegative_applied(),
        )
        .map_err(|error| {
            crate::accuracy::UnsupportedBehavior::new(
                "AM05",
                format!("frame reset controller entry metadata: {error:?}"),
                self.accuracy_tick,
            )
            .into_error()
        })?;
        self.root_clamped.prepare(actor.animation.pose.len())?;
        let sampled = actor.animation.controller_source(address).sample(
            assets,
            PoseRequest {
                clip: address,
                model_selector: actor.modelling_selector,
                frame,
                blend: 0.0,
                snapshot: None,
                include_script_only: true,
                second_controller: false,
                root_only_entries: Some(&entries),
                link_context: actor
                    .animation
                    .colours
                    .as_ref()
                    .map(|model| (&actor.animation.applied, model, address.disk)),
            },
            &mut self.root_clamped,
        )?;
        if sampled.is_none() {
            return Err(crate::accuracy::UnsupportedBehavior::new(
                "AM04",
                "frame reset root sample is unavailable",
                self.accuracy_tick,
            )
            .into_error());
        }
        let (sampled_position, sampled_rotation) =
            crate::animation_publication::final_root_proxy_values(&self.root_clamped, &entries);
        if let Some(position) = sampled_position {
            actor.animation.root_previous = Some(position);
            actor.animation.stored_proxy_position = Some(position);
        }
        if let Some(posture) = sampled_rotation {
            actor.animation.root_rotation_previous = Some(posture);
            actor.animation.stored_proxy_posture = Some(posture);
        }
        if frame >= 0.0 {
            actor
                .animation
                .main_pose
                .mark_controller_nonnegative_applied();
            actor.animation.pose.mark_controller_nonnegative_applied();
        }
        Ok(())
    }

    fn zero_cross_motion_proxy(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
    ) -> io::Result<()> {
        let Some(actor) = actors.get_mut(id) else {
            return Ok(());
        };
        if !actor.anim.crossed_zero() {
            return Ok(());
        }
        let counter = actor.anim.counter();
        let switch_delta = actor.animation.root_switch_delta;
        let switch_rotation = actor.animation.root_switch_rotation;
        actor.animation.raw_proxy_position_delta = [0.0; 3];
        actor.animation.raw_proxy_rotation_delta = [0.0, 0.0, 0.0, 1.0];
        if counter == 0.0 {
            actor.animation.root_previous = None;
            actor.animation.root_rotation_previous = None;
            actor.animation.root_rotation_delta = None;
            actor.animation.root_delta = [0.0; 3];
            actor.anim.set_root_delta([0.0; 3]);
            return Ok(());
        }

        let result = self.reset_root_at(actors, assets, id, 0.0);
        if let Some(actor) = actors.get_mut(id) {
            actor.animation.root_switch_delta = switch_delta;
            actor.animation.root_switch_rotation = switch_rotation;
            if result.is_ok() {
                actor.animation.main_pose.controller_nonnegative_applied = false;
                actor.animation.pose.controller_nonnegative_applied = false;
            }
        }
        result
    }
    pub(crate) fn begin_actor_tick(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
        sync: f32,
    ) -> io::Result<bool> {
        let Some(actor) = actors.get_mut(id) else {
            return Ok(false);
        };
        if !Self::manager_animation_admitted(actor) {
            if actor.animation.halt_flags_90 != 0 {
                actor.animation.clear_motion_proxy();
                actor.anim.set_root_delta([0.0; 3]);
            }
            return Ok(false);
        }
        if !actor.anim.data_attached() || actor.animation.clone_source.is_some() {
            actor.animation.clear_motion_proxy();
            actor.anim.set_root_delta([0.0; 3]);
            return Ok(false);
        }
        self.apply_main_speed(actors, id);
        self.drive_field_lasting(actors, assets, id, false)?;
        if sync == 0.0 {
            // Derived return still updates status and clears one-Run requests
            // after base Main returns immediately at zero sync.
            Self::clear_main_requests(actors, id);
            return Ok(false);
        }
        // Source-less compatibility only. Shared actors ran the
        // slot7 tail synchronously before attachment callbacks.
        self.attach_sub_animation(actors, assets, id)?;
        Ok(true)
    }

    pub(crate) fn finish_actor_tick(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
        sync: f32,
        frame_changed: bool,
    ) -> io::Result<()> {
        let Some(was_finished) = self.advance_actor_clock(actors, id, sync, frame_changed) else {
            return Ok(());
        };
        let mut accumulated = [0.0f32; 3];
        let mut rotation = None;
        for _ in 0..1024 {
            let prepared = self.prepare_actor_markers(actors, assets, id)?;
            let seek = self.resolve_actor_transition_prepared(
                actors,
                assets,
                id,
                sync,
                was_finished,
                prepared,
            )?;
            if !seek.is_some_and(|seek| seek.reenter) {
                Self::restore_main_translation(actors, id, accumulated, rotation);
                return self.publish_actor_tick(
                    actors,
                    assets,
                    id,
                    sync,
                    prepared.map(|phase| phase.endpoint),
                );
            }
            // The main loop's back edge retains stack translation and
            // complement contributions, but never advances the main clock a
            // second time.
            let Some(actor) = actors.get_mut(id) else {
                return Ok(());
            };
            if let Some(address) = actor.animation.clip {
                if actor
                    .anim
                    .running()
                    .is_some_and(|request| request.behaviour & 0x20 == 0)
                    && actor
                        .animation
                        .controller_source(address)
                        .script(assets, address)?
                        .is_some()
                {
                    return Err(crate::accuracy::UnsupportedBehavior::new(
                        "AM04",
                        "animation main re-entry requires the private-script interpreter",
                        self.accuracy_tick,
                    )
                    .into_error());
                }
            }
            Self::accumulate_main_translation(actors, id, &mut accumulated, &mut rotation);
        }
        Err(crate::accuracy::UnsupportedBehavior::new(
            "AM05",
            "animation main re-entry budget exhausted before publication",
            self.accuracy_tick,
        )
        .into_error())
    }

    /// Stack translation survives every main-loop back edge. Keep the addition
    /// order shared by controller-only and interpreter-aware main execution.
    pub(crate) fn accumulate_main_translation(
        actors: &mut ActorStore,
        id: ActorId,
        accumulated: &mut [f32; 3],
        rotation: &mut Option<[f32; 4]>,
    ) {
        let Some(actor) = actors.get_mut(id) else {
            return;
        };
        *rotation = fold_rotation(*rotation, actor.animation.root_switch_rotation.take());
        let endpoint = actor.animation.root_switch_delta.take().unwrap_or([0.0; 3]);
        let blend = actor.anim.blend_root_delta();
        for lane in 0..3 {
            accumulated[lane] = (accumulated[lane] + endpoint[lane]) + blend[lane];
        }
    }

    pub(crate) fn restore_main_translation(
        actors: &mut ActorStore,
        id: ActorId,
        accumulated: [f32; 3],
        rotation: Option<[f32; 4]>,
    ) {
        if let Some(actor) = actors.get_mut(id) {
            actor.animation.root_switch_rotation =
                fold_rotation(rotation, actor.animation.root_switch_rotation);
            let last = actor.animation.root_switch_delta.unwrap_or([0.0; 3]);
            actor.animation.root_switch_delta =
                Some(std::array::from_fn(|lane| accumulated[lane] + last[lane]));
        }
    }

    /// Admitted main clock prefix, before private callbacks or publication.
    pub(crate) fn advance_actor_clock(
        &mut self,
        actors: &mut ActorStore,
        id: ActorId,
        sync: f32,
        frame_changed: bool,
    ) -> Option<bool> {
        let actor = actors.get_mut(id)?;
        let was_finished = actor.anim.flags() & running_flags::FINISHED != 0;
        actor
            .anim
            .advance_clock(if frame_changed { 0.0 } else { sync });
        Some(was_finished)
    }

    /// Prepare the outgoing sample before ordinary private callbacks. The main
    /// pass's evaluated endpoint can differ from the live counter/overshoot.
    pub(crate) fn prepare_actor_markers(
        &mut self,
        actors: &ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
    ) -> io::Result<Option<MainMarkerPhase>> {
        let Some(actor) = actors.get(id) else {
            return Ok(None);
        };
        let state = actor.anim.transition_state();
        let counter = actor.anim.counter();
        let previous = actor.anim.previous_counter();
        let end = actor.anim.end_frame().unwrap_or(counter);
        let (endpoint, arm) = match state {
            TickState::Looped | TickState::Finished => (end, Some(SwitchArm::NaturalSuccession)),
            TickState::Switch(SwitchArm::NaturalSuccession) => {
                (end, Some(SwitchArm::NaturalSuccession))
            }
            TickState::Switch(SwitchArm::ForcedReplace) => {
                (counter.min(end), Some(SwitchArm::ForcedReplace))
            }
            _ => (counter, None),
        };
        let outgoing = match arm {
            Some(arm) => self.outgoing_root_completion(actors, assets, id, arm)?,
            None => None,
        };
        let endpoint_position = outgoing.and_then(|root| root.position);
        let overshoot = if matches!(state, TickState::Looped | TickState::Finished) {
            counter - end
        } else {
            0.0
        };
        let reenter = matches!(
            state,
            TickState::Looped
                | TickState::Finished
                | TickState::Switch(SwitchArm::ForcedReplace | SwitchArm::NaturalSuccession)
        );
        Ok(Some(MainMarkerPhase {
            previous,
            endpoint,
            outgoing,
            endpoint_position,
            state,
            overshoot,
            reenter,
            finish_invoked: false,
        }))
    }

    pub(crate) fn marker_frame_seek_root(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
        phase: &mut MainMarkerPhase,
    ) -> io::Result<()> {
        let outgoing = if phase.state == TickState::Playing {
            self.outgoing_root_at(actors, assets, id, phase.endpoint)?
        } else {
            phase.outgoing
        };
        phase.outgoing = outgoing;
        if let Some(actor) = actors.get_mut(id) {
            actor.animation.apply_outgoing_raw(outgoing);
        }
        self.change_frame_root(actors, assets, id)?;
        if let Some(actor) = actors.get_mut(id) {
            actor.animation.root_switch_delta = outgoing.and_then(|root| root.translation);
            actor.animation.root_switch_rotation = outgoing.and_then(|root| root.rotation);
        }
        Ok(())
    }

    pub(crate) fn prepare_main_finish(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
        phase: &mut MainMarkerPhase,
    ) -> io::Result<bool> {
        let invokes = matches!(
            phase.state,
            TickState::Finished
                | TickState::Switch(SwitchArm::ForcedReplace | SwitchArm::NaturalSuccession)
        );
        if !invokes {
            return Ok(false);
        }
        self.invoke_main_finish(actors, assets, id)?;
        phase.finish_invoked = true;
        Ok(!phase.is_queued_arm2()
            && actors
                .get(id)
                .is_some_and(|actor| actor.anim.frame_pending()))
    }

    /// Resolve the current ring/frame and controller transition without posing
    /// main/sub/clone outputs. Callbacks must finish before this commit phase.
    pub(crate) fn resolve_actor_transition_prepared(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
        sync: f32,
        was_finished: bool,
        prepared: Option<MainMarkerPhase>,
    ) -> io::Result<Option<TransitionSeek>> {
        let Some(phase) = self.prepare_actor_transition(actors, assets, id, prepared)? else {
            return Ok(None);
        };
        self.commit_actor_transition(actors, assets, id, sync, was_finished, phase)
    }

    /// Finish callback and ring selection precede the private stop script in
    /// the main pass. The interpreter-aware World bridges that cleanup before
    /// committing the incoming controller, with the outgoing sample retained.
    pub(crate) fn prepare_actor_transition(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
        prepared: Option<MainMarkerPhase>,
    ) -> io::Result<Option<MainTransitionPhase>> {
        let Some(actor) = actors.get_mut(id) else {
            return Ok(None);
        };
        let serials = (actor.animation.switches, actor.animation.script_reset);
        // The tick state and overshoot were chosen before markers and the
        // virtual callback. A caller that processes a cancelling frame seek
        // bypasses this commit.
        let provisional =
            prepared.map_or_else(|| actor.anim.transition_state(), |phase| phase.state);
        let overshoot = prepared.map_or_else(
            || {
                if matches!(
                    provisional,
                    TickState::Looped
                        | TickState::Finished
                        | TickState::Switch(SwitchArm::NaturalSuccession)
                ) {
                    actor
                        .anim
                        .end_frame()
                        .map_or(0.0, |end| actor.anim.counter() - end)
                } else {
                    0.0
                }
            },
            |phase| phase.overshoot,
        );
        let reenter = prepared.map_or(
            matches!(
                provisional,
                TickState::Looped
                    | TickState::Finished
                    | TickState::Switch(SwitchArm::ForcedReplace | SwitchArm::NaturalSuccession)
            ),
            |phase| phase.reenter,
        );
        let finish_callback = matches!(
            provisional,
            TickState::Finished
                | TickState::Switch(SwitchArm::ForcedReplace | SwitchArm::NaturalSuccession)
        );
        if finish_callback && !prepared.is_some_and(|phase| phase.finish_invoked) {
            self.invoke_main_finish(actors, assets, id)?;
        }
        // The ring is reread AFTER the virtual callback. The tick state selects
        // that callback independently of the loop state and the queue's
        // replacement eligibility.
        let Some(actor) = actors.get_mut(id) else {
            return Ok(None);
        };
        let queued = actor.anim.next_parked();
        let decision = if provisional == TickState::Switch(SwitchArm::NothingRunning) {
            provisional
        } else if !reenter && !queued.is_some_and(|request| request.replaces()) {
            if provisional == TickState::Idle {
                TickState::Idle
            } else {
                TickState::Playing
            }
        } else if queued.is_some() && finish_callback {
            TickState::Switch(
                if provisional == TickState::Switch(SwitchArm::ForcedReplace) {
                    SwitchArm::ForcedReplace
                } else {
                    SwitchArm::NaturalSuccession
                },
            )
        } else if actor
            .anim
            .remaining_repeats()
            .is_some_and(|remaining| remaining != 0)
        {
            TickState::Looped
        } else {
            TickState::Finished
        };
        Ok(Some(MainTransitionPhase {
            serials,
            provisional,
            overshoot,
            reenter,
            decision,
            prepared,
        }))
    }

    pub(crate) fn commit_actor_transition(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
        sync: f32,
        was_finished: bool,
        phase: MainTransitionPhase,
    ) -> io::Result<Option<TransitionSeek>> {
        let MainTransitionPhase {
            serials,
            provisional,
            overshoot,
            reenter,
            decision,
            prepared,
        } = phase;
        let Some(actor) = actors.get_mut(id) else {
            return Ok(None);
        };
        let state = actor.anim.commit_boundary(decision, overshoot);
        match state {
            TickState::Finished => {
                if !was_finished {
                    self.stats.clips_finished = self.stats.clips_finished.saturating_add(1);
                }
                if provisional != TickState::Playing {
                    // The endpoint is sampled and folded before callbacks, then
                    // full-list publication applies the live counter to that
                    // endpoint baseline. A cancelled seek already owns its reset.
                    let (outgoing, position) = if let Some(phase) = prepared {
                        (phase.outgoing, phase.endpoint_position)
                    } else {
                        let outgoing = self.outgoing_root_completion(
                            actors,
                            assets,
                            id,
                            SwitchArm::NaturalSuccession,
                        )?;
                        let position = outgoing.and_then(|root| root.position);
                        (outgoing, position)
                    };
                    if let Some(actor) = actors.get_mut(id) {
                        actor.animation.apply_outgoing_raw(outgoing);
                        if let Some(position) = position {
                            actor.animation.root_previous = Some(position);
                        }
                        if let Some(posture) = outgoing.and_then(|root| root.posture) {
                            actor.animation.root_rotation_previous = Some(posture);
                        }
                        actor.animation.root_switch_delta =
                            outgoing.and_then(|root| root.translation);
                        actor.animation.root_switch_rotation =
                            outgoing.and_then(|root| root.rotation);
                    }
                }
            }
            TickState::Looped => {
                let outgoing = match prepared {
                    Some(phase) => phase.outgoing,
                    None => self.outgoing_root_completion(
                        actors,
                        assets,
                        id,
                        SwitchArm::NaturalSuccession,
                    )?,
                };
                let start = actors
                    .get(id)
                    .and_then(|actor| actor.anim.running())
                    .map_or(0.0, |request| request.start_frame);

                if let Some(actor) = actors.get_mut(id) {
                    actor.anim.consume_frame_request();

                    actor.animation.apply_outgoing_raw(outgoing);
                }
                self.reset_root_at(actors, assets, id, start)?;
                if let Some(actor) = actors.get_mut(id) {
                    actor.animation.root_switch_delta = outgoing.and_then(|root| root.translation);
                    actor.animation.root_switch_rotation = outgoing.and_then(|root| root.rotation);
                    actor.animation.script_reset = actor.animation.script_reset.wrapping_add(1);
                }
                self.stats.loops = self.stats.loops.saturating_add(1);
            }
            _ => {}
        }
        // 2. A parked block takes over.
        if let TickState::Switch(arm) = state {
            self.take_switch_prepared(
                actors,
                assets,
                id,
                arm,
                sync,
                prepared.map(|phase| phase.outgoing),
            )?;
        }
        Ok(actors.get(id).and_then(|actor| {
            if serials == (actor.animation.switches, actor.animation.script_reset) {
                return None;
            }
            let request = actor.anim.running()?;
            let frame = if state == TickState::Looped || actor.anim.blend() == 0.0 {
                request.start_frame
            } else {
                -actor.anim.blend()
            };
            Some(TransitionSeek {
                frame,
                overshoot,
                reenter,
            })
        }))
    }

    pub(crate) fn invoke_main_finish(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
    ) -> io::Result<()> {
        let Some(actor) = actors.get_mut(id) else {
            return Ok(());
        };
        let replacing = actor
            .anim
            .next_parked()
            .is_some_and(|request| request.replaces());
        if !actor
            .anim
            .remaining_repeats()
            .is_some_and(|remaining| matches!(remaining, -1 | 0) || replacing)
            || actor.animation.motion_status == 0
        {
            return Ok(());
        }
        if actor.animation.motion_status == 2 && !replacing {
            actor.animation.direct_motion_count =
                actor.animation.direct_motion_count.wrapping_sub(1);
        }
        if actor.anim.next_parked().is_some() || actor.animation.direct_motion_count != 0 {
            return Ok(());
        }

        let direct_finished = actors
            .get(id)
            .is_some_and(|actor| actor.animation.motion_status == 2);
        if let Some(actor) = actors.get_mut(id) {
            if direct_finished {
                let next = match actor.animation.field_immediate.as_mut() {
                    Some((_, request)) => Some(request),
                    None => actor.animation.field_lasting.as_mut(),
                };
                if let Some(next) = next {
                    next.request.flags |= 1;
                }
            }
        }

        if !direct_finished
            && actors
                .get(id)
                .is_some_and(|actor| actor.animation.motion_processor == Some(EzProcessor::Battle))
        {
            let Some(actor) = actors.get(id) else {
                return Ok(());
            };
            let Some(running) = actor.anim.running() else {
                return Ok(());
            };
            let now = (running.index % 50) as u8;
            let now_group = (running.index / 50) as u8;
            let Some(file) = actor.file else {
                return Ok(());
            };
            let slot = actor.animation.motion_active_slot;
            let Some(set) = actor
                .animation_sets
                .get(usize::from(slot))
                .copied()
                .flatten()
            else {
                return Ok(());
            };
            let pending = actor.animation.battle_pending_transition;
            let Some(mut plan) = pending.map(|row| row.plan).or_else(|| {
                crate::animation_request_scheduler::battle_motion_plan(
                    now, now_group, 0, 0, 0, true,
                )
            }) else {
                return Ok(());
            };
            let request_flags = pending.map_or(running.behaviour as u8, |row| row.request_flags);
            let Some(presence) = assets.field_motion_presence(file.disk, set, now_group)? else {
                self.note_ez_unresolved(id, now, now_group, vec![3]);
                return Ok(());
            };
            let Some(next_presence) = assets.field_motion_presence(file.disk, set, plan.group)?
            else {
                self.note_ez_unresolved(id, now, plan.group, vec![3]);
                return Ok(());
            };
            let actor = actors
                .get_mut(id)
                .ok_or_else(|| io::Error::other("battle motion finish actor is no longer live"))?;
            let countdown = &mut actor.animation.battle_switch_countdown;
            if pending.is_some() {
                // Finishing a motion clears flag 4 and checks the saved stop;
                // the following animation set checks it again.
                plan.row.blend_flags &= !4;
                plan = crate::animation_request_scheduler::battle_check_no_motion(
                    plan,
                    now_group,
                    presence,
                    next_presence,
                    request_flags,
                    countdown,
                )
                .0;
            }
            plan = crate::animation_request_scheduler::battle_check_no_motion(
                plan,
                now_group,
                presence,
                next_presence,
                request_flags,
                countdown,
            )
            .0;
            let actor = actors
                .get(id)
                .ok_or_else(|| io::Error::other("battle motion finish actor is no longer live"))?;
            let block = AnimationRequest {
                index: u32::from(plan.row.start_motion) + u32::from(plan.group) * 50,
                slot,
                behaviour: u16::from(request_flags) | behaviour::REPLACE,
                repeats: plan.repeats,
                play_speed: actor.anim.play_speed(),
                blend: ez_blend_frames(request_flags, plan.row.blend_flags, plan.row.blend_frames),
                ..AnimationRequest::default()
            };
            self.park(actors, id, block);
            actors
                .get_mut(id)
                .ok_or_else(|| io::Error::other("parked battle motion actor is no longer live"))?
                .animation
                .battle_pending_transition = None;
            return Ok(());
        }
        if !direct_finished
            && let Some(actor) = actors.get_mut(id)
            && actor.anim.running().is_some_and(|running| {
                actor.animation.field_lasting.is_some()
                    && matches!(running.index % FIELD_GROUP_STRIDE, 8 | 9)
            })
            && let Some(lasting) = actor.animation.field_lasting.as_mut()
        {
            lasting.resolution.motion = 1;
            lasting.resolution.index = u32::from(lasting.resolution.group) * FIELD_GROUP_STRIDE + 1;
        }
        if !direct_finished
            && actors
                .get(id)
                .is_some_and(|actor| actor.animation.motion_processor == Some(EzProcessor::Field))
        {
            let Some(actor) = actors.get(id) else {
                return Ok(());
            };
            let Some(running) = actor.anim.running() else {
                return Ok(());
            };
            let Some(file) = actor.file else {
                return Ok(());
            };

            let active_slot = actor.animation.motion_active_slot;
            let Some(set) = actor
                .animation_sets
                .get(usize::from(active_slot))
                .copied()
                .flatten()
            else {
                return Ok(());
            };
            let now = (running.index % FIELD_GROUP_STRIDE) as u8;
            let now_group = (running.index / FIELD_GROUP_STRIDE) as u8;
            let pending = actor.animation.field_pending_stop;
            let (plan, request_flags) = if let Some(pending) = pending {
                let Some(presence) = assets.field_motion_presence(file.disk, set, now_group)?
                else {
                    self.note_ez_unresolved(id, now, now_group, vec![1]);
                    return Ok(());
                };
                (
                    crate::complement::field_stop_finished_plan(pending.plan, now_group, presence),
                    u16::from(pending.request_flags),
                )
            } else {
                let Some(successor) = crate::complement::field_finished_plan(now, now_group, 0)
                else {
                    return Ok(());
                };
                let Some(presence) =
                    assets.field_motion_presence(file.disk, set, successor.group)?
                else {
                    self.note_ez_unresolved(id, now, successor.group, vec![1]);
                    return Ok(());
                };
                let Some(plan) = crate::complement::field_finished_plan(now, now_group, presence)
                else {
                    return Ok(());
                };
                // Finishing hands over with no request: the setter's flags are
                // the next request's flags with bit 0 set, last written by the
                // starting pass from this update's selected request (taken
                // before the main pass), not the finished clip's own behaviour.
                let current = actor
                    .animation
                    .field_immediate
                    .map(|(_, state)| state)
                    .or(actor.animation.field_lasting)
                    .map(|state| u16::from(state.request.flags));
                (plan, current.unwrap_or(running.behaviour))
            };
            let block = AnimationRequest {
                index: u32::from(plan.row.start_motion)
                    + u32::from(plan.group) * FIELD_GROUP_STRIDE,
                slot: active_slot,
                behaviour: request_flags | behaviour::REPLACE,
                repeats: if matches!(plan.row.start_motion, 1 | 10) || request_flags & 0x80 != 0 {
                    -1
                } else {
                    0
                },
                play_speed: actor.anim.play_speed(),
                blend: ez_blend_frames(
                    request_flags as u8,
                    plan.row.blend_flags,
                    plan.row.blend_frames,
                ),
                ..AnimationRequest::default()
            };
            actors.get_mut(id).unwrap().animation.field_pending_stop = None;
            self.park(actors, id, block);
            return Ok(());
        }
        if direct_finished {
            self.drive_field_lasting(actors, assets, id, false)?;
        }
        Ok(())
    }

    /// Publish main pose/root, then secondary pose, then clone outputs. The
    /// main finish cleanup belongs after this phase, preserving final motion.
    pub(crate) fn publish_actor_tick(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
        sync: f32,
        saved_f23: Option<f32>,
    ) -> io::Result<()> {
        // 3. Sample the pose the rest of the tick reads.
        self.zero_cross_motion_proxy(actors, assets, id)?;
        let action = self.sample(actors, assets, id, saved_f23)?;

        self.publish_root_delta(actors, id, action);

        self.sub_animation_tick(actors, assets, id, sync)?;
        Self::retain_uv_shift(actors, id);

        if sync != 0.0 {
            self.animation_proc_clone(actors, assets, id)?;
        }
        Ok(())
    }

    /// A two-frame sub-animation picks the link cut-in's name row and stops;
    /// the object's lanes still hold it, so unwritten lanes reuse the last write.
    fn retain_uv_shift(actors: &mut ActorStore, id: ActorId) {
        let Some(actor) = actors.get_mut(id) else {
            return;
        };
        let ActorAnimation {
            pose,
            retained_uv_shift,
            ..
        } = &mut actor.animation;
        let written = (0..pose.len()).any(|track| {
            pose.row(track)
                .is_some_and(|row| row.uv_shift.iter().any(Option::is_some))
        });
        if !written && retained_uv_shift.is_empty() {
            return;
        }
        for track in 0..pose.len() {
            let name = pose.raw_name(track);
            let occurrence = (0..track)
                .filter(|earlier| pose.raw_name(*earlier) == name)
                .count();
            let Some(row) = pose.row_mut(track) else {
                continue;
            };
            let entry = retained_uv_shift
                .iter()
                .position(|(held, count, _)| *held == name && *count == occurrence);
            let lanes = match entry {
                Some(index) => &mut retained_uv_shift[index].2,
                None if row.uv_shift.iter().any(Option::is_some) => {
                    retained_uv_shift.push((name, occurrence, [None; 4]));
                    &mut retained_uv_shift.last_mut().unwrap().2
                }
                None => continue,
            };
            for (held, value) in lanes.iter_mut().zip(row.uv_shift.iter_mut()) {
                match value {
                    Some(value) => *held = Some(*value),
                    None => *value = *held,
                }
            }
        }
    }

    pub(crate) fn attach_shared_model_sub_animation(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
        slot_attached: bool,
    ) -> io::Result<()> {
        let Some(actor) = actors.get_mut(id) else {
            return Ok(());
        };
        actor.animation.sub_attached_for = Some(actor.modelling_selector);
        if !slot_attached {
            return Ok(());
        }

        if actor
            .animation_slot(7)
            .is_none_or(|set| (set as u16) >> 10 != 6)
        {
            return Ok(());
        }
        let source = actor.animation.loaded_sources[7]
            .as_ref()
            .ok_or_else(|| io::Error::other("shared slot7 attachment has no retained source"))?;
        let table = lycoris_formats::kods::Kods::parse(source, 0)?;
        if table.count <= 2 || table.internal_address(2)?.is_none() {
            return Ok(());
        }
        self.set_sub_animation(actors, assets, id, SubAnimationData::attach_data_block())?;
        Ok(())
    }

    /// Qualified source-less provider compatibility. Shared actors run the
    /// attachment tail synchronously and never enter this path.
    fn attach_sub_animation(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
    ) -> io::Result<()> {
        let Some(actor) = actors.get(id) else {
            return Ok(());
        };

        if actor.shared_model_load.is_some() {
            return Ok(());
        }
        let selector = actor.modelling_selector;
        let file = actor.file;
        if !actor.data_attached || file.is_none() {
            let stop = actor.animation.sub_attached_for.is_some()
                && actor
                    .animation
                    .sub
                    .running()
                    .is_some_and(|block| block.slot == ATTACH_SUB_ANIMATION_SLOT);
            if let Some(actor) = actors.get_mut(id) {
                actor.animation.sub_attached_for = None;
            }
            if stop {
                self.stop_sub_animation(actors, id);
            }
            return Ok(());
        }
        if actor.animation.sub_attached_for == Some(selector) {
            return Ok(());
        }
        let (Some(file), Some(selector)) = (file, selector) else {
            if let Some(actor) = actors.get_mut(id) {
                actor.animation.sub_attached_for = Some(selector);
            }
            return Ok(());
        };
        let set = (ATTACH_SUB_ANIMATION_KIND << ANIM_KIND_SHIFT) | u32::from(selector);
        let address = ClipAddress {
            disk: file.disk,
            set,
            index: ATTACH_SUB_ANIMATION_INDEX,
            slot: ATTACH_SUB_ANIMATION_SLOT,
        };
        if let Some(actor) = actors.get_mut(id) {
            actor.animation.sub_attached_for = Some(Some(selector));
        }
        let resolved = assets.clip_facts_at(address, 0.0, false)?;
        let set_present = resolved.is_some()
            || assets
                .animation_set_present(file.disk, set)?
                .unwrap_or(false);
        let source = if set_present {
            assets.animation_set_source(file.disk, set)?
        } else {
            None
        };

        if set_present
            && actors
                .get(id)
                .is_some_and(|actor| actor.animation_slot(ATTACH_SUB_ANIMATION_SLOT).is_some())
        {
            self.stop_animation_slots(actors, id, 1 << ATTACH_SUB_ANIMATION_SLOT);
        }
        let Some(actor) = actors.get_mut(id) else {
            return Ok(());
        };

        if set_present {
            actor.set_animation_slot(ATTACH_SUB_ANIMATION_SLOT, set);
            actor.animation.loaded_sources[usize::from(ATTACH_SUB_ANIMATION_SLOT)] = source;
        }
        let Some(resolved) = resolved else {
            self.stats.sub_arms_refused_by_gate =
                self.stats.sub_arms_refused_by_gate.saturating_add(1);
            return Ok(());
        };
        let attached = actor.anim.data_attached();
        match actor.animation.sub.set(
            SubAnimationData::attach_data_block(),
            resolved.clip.length,
            attached,
        ) {
            Ok(_) => {
                actor.animation.sub_clip = Some(address);
                actor.animation.sub_pose.reset_controller_apply_state();
                self.stats.sub_arms = self.stats.sub_arms.saturating_add(1);
                Self::prepare_colour_model(actors, assets, id)?;
                Self::bind_colour_controller(actors, assets, id, address, true)?;
                self.rebuild_clone_controllers(actors, id)?;
            }
            Err(reason) => {
                actor.animation.sub_clip = None;
                self.note(AnimationDiagnostic::SubAnimationRefused { actor: id, reason });
            }
        }
        Ok(())
    }

    fn sub_animation_tick(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
        sync: f32,
    ) -> io::Result<()> {
        let Some(actor) = actors.get_mut(id) else {
            return Ok(());
        };
        let Some(block) = actor.animation.sub.running() else {
            actor.animation.sub_clip = None;
            actor.animation.sub_frame = 0.0;
            actor.animation.sub_overlay = Overlay::default();
            actor.animation.sub_pose.reset_controller_apply_state();
            return Ok(());
        };
        let Some(advance) = actor.animation.sub.advance(sync) else {
            return Ok(());
        };
        actor.animation.sub_frame = advance.sample_frame;
        if advance.looped {
            self.stats.sub_loops = self.stats.sub_loops.saturating_add(1);
        }
        if advance.stopped {
            self.stats.sub_stops = self.stats.sub_stops.saturating_add(1);
        }
        let Some(file) = actor.file else {
            return Ok(());
        };
        let Some(set) = actor.animation_slot(block.slot) else {
            self.note(AnimationDiagnostic::SlotUnset {
                actor: id,
                slot: block.slot,
                index: block.index,
            });
            return Ok(());
        };
        let address = ClipAddress {
            disk: file.disk,
            set,
            index: block.index,
            slot: block.slot,
        };
        actor.animation.sub_clip = Some(address);
        if advance.wrap_exhausted {
            self.note(AnimationDiagnostic::SubWrapExhausted { actor: id, address });
        }
        if advance.sample_frame < 0.0 {
            self.note(AnimationDiagnostic::SubComplementUnsampled { actor: id, address });
        }
        let root = (
            actor.animation.root_track,
            actor.animation.root_rotation_track,
        );
        let source = actor.animation.controller_source(address);
        let ActorAnimation {
            pose,
            sub_pose,
            sub_overlay,
            applied,
            colours,
            modifiers,
            texture_modifiers,
            collision_fields,
            ..
        } = &mut actor.animation;
        let request = PoseRequest {
            clip: address,
            model_selector: actor.modelling_selector,
            frame: advance.sample_frame,

            blend: 0.0,
            snapshot: None,
            include_script_only: false,
            second_controller: true,
            root_only_entries: None,
            link_context: colours
                .as_ref()
                .map(|model| (&*applied, model, address.disk)),
        };
        let Some(sampled) = source.sample(assets, request, sub_pose)? else {
            *sub_overlay = Overlay::default();
            self.note(AnimationDiagnostic::SubPoseUnavailable { actor: id, address });
            return Ok(());
        };
        if self.accuracy == crate::accuracy::AccuracyPolicy::Strict {
            if let Some(gap) = sampled.unsupported_channel {
                return Err(crate::accuracy::UnsupportedBehavior::new(
                    gap.finding,
                    format!("actor slot {} sub clip {} sampled SAF channel {} on track {} without a native publication consumer",
                        id.index, address.index, gap.channel, gap.track),
                    self.accuracy_tick,
                ).into_error());
            }
        }
        // A partial write needs the attached model's persistent renderer
        // owner. With that owner, apply_colour_sample checks the ordered
        // channel sidecar and writes only the authored lanes before overlay.
        if self.accuracy == crate::accuracy::AccuracyPolicy::Strict
            && colours.is_none()
            && (0..sub_pose.len()).any(|track| {
                sub_pose
                    .row(track)
                    .is_some_and(|row| row.colour_rate_lanes != 0 && row.colour_rate_lanes != 0x0f)
            })
        {
            return Err(crate::accuracy::UnsupportedBehavior::new(
                "AM11",
                format!(
                    "actor slot {} partial sub-animation colour write without model owner in clip {}",
                    id.index, address.index
                ),
                self.accuracy_tick,
            )
            .into_error());
        }
        self.apply_colour_sample(colours, sub_pose, true, id, address)?;
        Self::apply_modifier_sample(modifiers, sub_pose, true)?;
        Self::apply_texture_modifier_sample(texture_modifiers, sub_pose, true)?;
        Self::apply_collision_sample(collision_fields, sub_pose, true)?;
        if let Some(state) = colours.as_ref() {
            applied.apply_object_writes(sub_pose, state, true)?;
        }
        if let Some(state) = colours.as_ref() {
            if !applied.matches_model(state) {
                return Err(io::Error::other("sub pose model/binding identity mismatch"));
            }
            let targets = state
                .sub_targets
                .as_deref()
                .ok_or_else(|| io::Error::other("sub application targets unavailable"))?;
            applied.apply_pose_bound(sub_pose, None, None, Some(targets));
        }
        sub_pose.record(address, advance.sample_frame, 0.0, sampled);
        if advance.sample_frame.partial_cmp(&0.0) != Some(std::cmp::Ordering::Less) {
            sub_pose.mark_controller_nonnegative_applied();
        }
        self.stats.sub_poses_sampled = self.stats.sub_poses_sampled.saturating_add(1);
        let main_running = actor.anim.running().is_some();
        let outcome = pose.overlay(sub_pose, root)?;
        if !main_running {
            // With no primary controller, the sub controller is still attached
            // to the model's handler and is the sampled pose for publication.
            // The metadata gate must therefore name this clip rather than
            // suppressing the rows solely because no main SAF ran.
            pose.record(address, advance.sample_frame, 0.0, sampled);
        }
        *sub_overlay = outcome;
        self.stats.sub_tracks_overlaid = self
            .stats
            .sub_tracks_overlaid
            .saturating_add(outcome.tracks as u64);
        self.stats.sub_lanes_overlaid = self
            .stats
            .sub_lanes_overlaid
            .saturating_add(outcome.lanes as u64);
        if outcome.unbound_tracks != 0 {
            self.note(AnimationDiagnostic::SubTrackUnpublished {
                actor: id,
                address,
                tracks: outcome.unbound_tracks,
            });
        }
        if outcome.root_tracks != 0 {
            self.note(AnimationDiagnostic::SubRootTrackRefused { actor: id, address });
        }
        if advance.stopped {
            self.stop_sub_animation(actors, id);
        }
        Ok(())
    }

    /// The seven logical field requests and their twelve physical motions.
    /// Other processors continue through World's explicitly named policy.
    fn drive_field_lasting(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
        finished: bool,
    ) -> io::Result<bool> {
        let Some(actor) = actors.get_mut(id) else {
            return Ok(false);
        };
        actor.animation.field_pending_stop = None;
        let selected = crate::animation_request_scheduler::get_next(
            &mut actor.animation.field_immediate,
            actor.animation.field_lasting,
            &mut actor.animation.field_deferred,
            actor.anim.counter(),
            |row| row.request.flags,
        );
        let Some(selected) = selected else {
            return Ok(false);
        };
        let immediate =
            selected.source == crate::animation_request_scheduler::RequestSource::Immediate;
        let lasting = selected.request;
        let request = lasting.request;
        // Deferred replay precedes the protected-direct gate.
        if actor.animation.direct_motion_count != 0 && !selected.clear_direct_count {
            return Ok(false);
        }

        if selected.clear_direct_count {
            actor.animation.direct_motion_count = 0;
        }
        let resolution = crate::animation_request_scheduler::active_resolution(
            actor.animation.motion_active_slot,
            &actor.animation_sets,
            lasting.resolution.motion,
            lasting.resolution.group,
        );
        actor.animation.motion_processor = resolution.map(|row| row.processor);
        let Some(resolution) = resolution else {
            return Ok(false);
        };
        let file = actor.file;
        let running = actor.anim.running();
        let stride = if resolution.processor == EzProcessor::Battle {
            50
        } else {
            30
        };
        // The starting pass takes the current motion from the running clip
        // whatever its slot; the motion-switch handoff keeps it only when both
        // its real index and slot match the next request.
        let same_slot = running.is_some_and(|block| block.slot == resolution.slot);
        let (now, now_group) = running
            .map(|block| ((block.index % stride) as u8, (block.index / stride) as u8))
            .unwrap_or((0, 0));
        let Some(file) = file else {
            return Ok(false);
        };
        if resolution.processor == EzProcessor::Battle {
            // The starting pass runs for the selected request every update and
            // rebuilds the next motion from it. A stop held by an earlier
            // request (flag 4) is not kept: only a finished motion plays the
            // next motion the latest update left held.
            let plan = crate::animation_request_scheduler::battle_motion_plan(
                now,
                now_group,
                resolution.motion,
                resolution.group,
                request.flags,
                finished,
            );
            if let Some(actor) = actors.get_mut(id) {
                if immediate {
                    if let Some((_, state)) = actor.animation.field_immediate.as_mut() {
                        state.pending_blend = None;
                    }
                } else if let Some(state) = actor.animation.field_lasting.as_mut() {
                    state.pending_blend = None;
                }
            }
            let Some(mut plan) = plan else {
                if let Some(actor) = actors.get_mut(id) {
                    actor.animation.battle_pending_transition = None;
                }
                return Ok(false);
            };
            if request.flags & 1 != 0 {
                plan.row.blend_flags |= 8;
            }
            if !finished
                && let Some((bits, frames)) = lasting.pending_blend.and_then(pending_blend_flags)
            {
                plan.row.blend_flags |= bits;
                plan.row.blend_frames = frames;
            }
            let Some(presence) =
                assets.field_motion_presence(file.disk, resolution.set, now_group)?
            else {
                self.note_ez_unresolved(id, request.request, now_group, vec![3]);
                return Ok(false);
            };
            let Some(next_presence) =
                assets.field_motion_presence(file.disk, resolution.set, plan.group)?
            else {
                self.note_ez_unresolved(id, request.request, plan.group, vec![3]);
                return Ok(false);
            };
            let actor = actors
                .get_mut(id)
                .ok_or_else(|| io::Error::other("battle motion request actor is no longer live"))?;
            let (plan, hold) = crate::animation_request_scheduler::battle_check_no_motion(
                plan,
                now_group,
                presence,
                next_presence,
                request.flags,
                &mut actor.animation.battle_switch_countdown,
            );
            actor.animation.battle_pending_transition = hold.then_some(BattlePendingTransition {
                plan,
                request_flags: request.flags,
            });
            if hold
                || (!finished
                    && same_slot
                    && plan.row.start_motion == now
                    && plan.group == now_group
                    && plan.row.blend_flags & 8 == 0)
            {
                return Ok(false);
            }
            let actor = actors.get(id).unwrap();
            let block = AnimationRequest {
                index: u32::from(plan.row.start_motion) + u32::from(plan.group) * 50,
                slot: resolution.slot,
                behaviour: u16::from(request.flags) | behaviour::REPLACE,
                repeats: plan.repeats,
                play_speed: if actor.animation.motion_speed.applied || request.play_speed == 0.0 {
                    actor.anim.play_speed()
                } else {
                    request.play_speed
                },
                blend: ez_blend_frames(request.flags, plan.row.blend_flags, plan.row.blend_frames),
                ..AnimationRequest::default()
            };
            return Ok(self.park(actors, id, block));
        }
        let Some(presence) = assets.field_motion_presence(file.disk, resolution.set, now_group)?
        else {
            self.note_ez_unresolved(id, request.request, now_group, vec![1]);
            return Ok(false);
        };
        let next_presence = if now_group == resolution.group {
            presence
        } else {
            let Some(value) =
                assets.field_motion_presence(file.disk, resolution.set, resolution.group)?
            else {
                self.note_ez_unresolved(id, request.request, resolution.group, vec![1]);
                return Ok(false);
            };
            value
        };
        let plan = crate::complement::field_locomotion_plan_pending(
            now,
            now_group,
            resolution.motion,
            resolution.group,
            request.flags,
            presence,
            next_presence,
            finished,
            same_slot,
            lasting.pending_blend.and_then(pending_blend_flags),
        );
        // Building the next motion permits the crossing between walking group
        // families 3/4 for one check. A missing start owns two checks.
        let missing_start = now == 1
            && resolution.motion == 2
            && request.flags & 1 == 0
            && presence & 0xf0 == 0
            && plan.is_some_and(|row| row.row.start_motion == 3);
        let hold_stop = if let Some(actor) = actors.get_mut(id) {
            if !finished
                && (2..=6).contains(&now)
                && resolution.motion == 2
                && matches!(now_group, 3 | 4) != matches!(resolution.group, 3 | 4)
            {
                actor.animation.field_switch_countdown = 1;
            }
            if missing_start {
                actor.animation.field_switch_countdown = 2;
            }
            let stop = plan.is_some_and(|row| matches!(row.row.start_motion, 5 | 6));
            let requested_stop = (now_group == 5) == (resolution.group == 5)
                && crate::complement::transition_row(
                    if request.flags & 1 != 0 { 0 } else { now },
                    resolution.motion,
                )
                .is_some_and(|row| matches!(row.start_motion, 5 | 6));
            // No/single stop returns before the countdown check.
            if requested_stop && (presence >> 2) & 3 <= 1 {
                false
            } else if actor.animation.field_switch_countdown != 0 {
                actor.animation.field_switch_countdown -= 1;
                false
            } else {
                stop && plan.is_some_and(|row| row.row.blend_flags & 4 != 0)
            }
        } else {
            false
        };
        if let Some(actor) = actors.get_mut(id) {
            if immediate {
                if let Some((_, state)) = actor.animation.field_immediate.as_mut() {
                    state.pending_blend = None;
                }
            } else if let Some(state) = actor.animation.field_lasting.as_mut() {
                state.pending_blend = None;
            }
        }
        // The pending blend is already in the row; the no-motion check replaced
        // it only where it rewrote the row (a missing start or stop).
        let Some(plan) = plan else {
            return Ok(false);
        };
        let blend_flags = plan.row.blend_flags;
        let blend_frames = plan.row.blend_frames;
        if hold_stop {
            // The move-stop no-motion check inhibits the setter until the
            // finish pass clears flag 4. Preserve this selected row; a lasting
            // idle alone must not override the ordinary successor.
            actors.get_mut(id).unwrap().animation.field_pending_stop = Some(FieldStopTransition {
                plan,
                request_flags: request.flags,
            });
            return Ok(false);
        }
        let block = AnimationRequest {
            index: u32::from(plan.row.start_motion) + u32::from(plan.group) * 30,
            slot: resolution.slot,
            behaviour: u16::from(request.flags) | behaviour::REPLACE,

            repeats: if matches!(plan.row.start_motion, 1 | 10) || request.flags & 0x80 != 0 {
                -1
            } else {
                0
            },

            play_speed: if actors.get(id).unwrap().animation.motion_speed.applied
                || request.play_speed == 0.0
            {
                actors.get(id).unwrap().anim.play_speed()
            } else {
                request.play_speed
            },
            blend: ez_blend_frames(request.flags, blend_flags, blend_frames),
            ..AnimationRequest::default()
        };
        Ok(self.park(actors, id, block))
    }

    pub fn move_end_differ_bits(&mut self, actors: &mut ActorStore, id: ActorId) {
        let Some(actor) = actors.get_mut(id) else {
            return;
        };
        if actor.anim.move_end_differ_bits() {
            self.stats.move_end_differ_edits = self.stats.move_end_differ_edits.saturating_add(1);
        }
    }

    pub fn field_move_arrival(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
    ) -> io::Result<bool> {
        let Some(actor) = actors.get_mut(id) else {
            return Ok(false);
        };
        let Some(lasting) = actor.animation.field_lasting.as_mut() else {
            return Ok(false);
        };
        lasting.resolution.motion = 1;
        lasting.resolution.group = 0;
        lasting.request.flags &= !2;
        self.drive_field_lasting(actors, assets, id, false)
    }

    pub fn field_move_pause(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
        flags: u8,
    ) -> io::Result<bool> {
        let Some(actor) = actors.get_mut(id) else {
            return Ok(false);
        };
        let Some(lasting) = actor.animation.field_lasting.as_mut() else {
            return Ok(false);
        };
        lasting.resolution.motion = 1;
        lasting.resolution.group = 0;
        lasting.request.flags = flags;
        lasting.request.play_speed = 1.0;
        self.drive_field_lasting(actors, assets, id, false)
    }

    /// The processor's no-motion move for a parked block whose clip resolved
    /// nothing. A direct request only reaches it when it was queued while its
    /// set was still loading: with the set's bytes on hand,
    /// [`Self::direct_clip_refused`] already refused it at park.
    fn no_motion_move(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
        address: ClipAddress,
        old_counter: f32,
        had_controller: bool,
    ) -> io::Result<Option<(ClipAddress, ResolvedClip)>> {
        let kind = address.set >> ANIM_KIND_SHIFT;
        let motion = address.index % FIELD_GROUP_STRIDE;
        let group = address.index / FIELD_GROUP_STRIDE;
        let substitute = kind == 1 && matches!(motion, 2 | 4) && u8::try_from(group).is_ok();
        if substitute
            && let Some(file) = actors.get(id).and_then(|actor| actor.file)
            && let Ok(group_byte) = u8::try_from(group)
            && let Some(presence) =
                assets.field_motion_presence(file.disk, address.set, group_byte)?
            && ((motion == 2 && presence & 0x10 == 0) || (motion == 4 && presence & 3 == 2))
        {
            let now = ClipAddress {
                index: 3 + group * FIELD_GROUP_STRIDE,
                ..address
            };
            if let Some(facts) = actors
                .get(id)
                .map(|actor| actor.animation.controller_source(now))
                .unwrap_or_default()
                .facts(assets, now, old_counter, had_controller)?
            {
                let replacement_blend = (motion == 2).then_some(4.0);
                if let Some(actor) = actors.get_mut(id) {
                    let blend = replacement_blend
                        .or_else(|| actor.anim.next_parked().map(|block| block.blend))
                        .unwrap_or(0.0);
                    actor.anim.retarget_parked(now.index, blend);
                }
                self.stats.clips_substituted = self.stats.clips_substituted.saturating_add(1);
                self.note(AnimationDiagnostic::NoMotionSubstituted {
                    actor: id,
                    was: address,
                    now,
                });
                return Ok(Some((now, facts)));
            }
        }
        self.stats.clips_unresolved = self.stats.clips_unresolved.saturating_add(1);
        self.note(AnimationDiagnostic::ClipRefusedAbsent { actor: id, address });
        if let Some(actor) = actors.get_mut(id) {
            actor.anim.refuse_parked();
        }
        Ok(None)
    }

    fn take_switch_prepared(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
        arm: SwitchArm,
        sync: f32,
        prepared: Option<Option<OutgoingRoot>>,
    ) -> io::Result<()> {
        let Some(parked) = actors.get(id).and_then(|actor| actor.anim.next_parked()) else {
            return Ok(());
        };
        if actors.get(id).is_some_and(|actor| {
            actor.animation.clip.is_some() && actor.animation.script.requires_stop_interpreter()
        }) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "animation switch requires the outgoing private-script interpreter",
            ));
        }
        let root_switch = match prepared {
            Some(outgoing) => outgoing,
            None => self.outgoing_root_completion(actors, assets, id, arm)?,
        };
        if let Some(actor) = actors.get_mut(id) {
            actor.animation.apply_outgoing_raw(root_switch);
        }
        let Some(address) = self.address_of(actors, id, parked) else {
            // An empty animation slot is a completed failed lookup, not an
            // asynchronous load: the controller lookup returns null and the
            // change consumes that queued request. Retrying it forever holds
            // character waits (including Life) even when the outgoing animation
            // is an otherwise settled loop.
            if let Some(actor) = actors.get_mut(id)
                && actor.file.is_some()
                && actor.animation_slot(parked.slot).is_none()
            {
                actor.anim.refuse_parked();
                self.stats.clips_unresolved = self.stats.clips_unresolved.saturating_add(1);
            }
            return Ok(());
        };

        let (old_counter, had_controller) = match actors.get(id) {
            Some(actor) => (actor.anim.counter(), actor.anim.running().is_some()),
            None => return Ok(()),
        };
        let resolved = actors
            .get(id)
            .map(|actor| actor.animation.controller_source(address))
            .unwrap_or_default()
            .facts(assets, address, old_counter, had_controller)?;
        let (address, facts) = match resolved {
            Some(facts) => (address, facts),
            None => match self.no_motion_move(
                actors,
                assets,
                id,
                address,
                old_counter,
                had_controller,
            )? {
                Some(pair) => pair,
                None => return Ok(()),
            },
        };
        self.stats.clips_resolved = self.stats.clips_resolved.saturating_add(1);
        Self::prepare_colour_model(actors, assets, id)?;
        let same_controller = actors.get(id).is_some_and(|actor| {
            actor.anim.running().is_some() && actor.animation.clip == Some(address)
        });
        if !same_controller {
            let released = Self::release_outgoing_main(actors, id)?;
            match Self::acquire_cached_main(actors, assets, id, address)? {
                Some(crate::animation_precreate::RowAcquisition::Missing) => {
                    if let Some(actor) = actors.get_mut(id) {
                        actor.anim.refuse_parked();
                        // The outgoing clip runs on with its controller
                        // released, so it writes nothing until the next switch.
                        if released {
                            Self::clear_cached_main_bindings(&mut actor.animation)?;
                        }
                    }
                    self.note(AnimationDiagnostic::ClipRefusedAbsent { actor: id, address });
                    return Ok(());
                }
                Some(crate::animation_precreate::RowAcquisition::Dangling) => {
                    return Err(crate::accuracy::UnsupportedBehavior::new(
                        "AM05",
                        format!(
                            "actor slot {} cached row {address} points at a deleted controller",
                            id.index
                        ),
                        self.accuracy_tick,
                    )
                    .into_error());
                }
                _ => {}
            }
        }

        let model = actors
            .get(id)
            .and_then(|actor| Some((actor.file?.disk, actor.modelling_selector)));
        if let Some((disk, selector)) = model
            && let Some(tree) = assets.actor_node_tree(disk, selector)?
            && let Some(actor) = actors.get_mut(id)
        {
            actor.animation.applied.prepare_nodes(&tree.0, &tree.1)?;
            actor.animation.complement.prepare_nodes(&tree.0, &tree.1)?;
        }
        let Some(actor) = actors.get_mut(id) else {
            return Ok(());
        };

        let reuse_controller =
            actor.anim.running().is_some() && actor.animation.clip == Some(address);
        let overshoot = if arm == SwitchArm::NaturalSuccession {
            actor
                .anim
                .end_frame()
                .map_or(0.0, |end| actor.anim.counter() - end)
        } else {
            0.0
        };
        let outcome = actor.anim.switch(arm, &facts.clip, sync)?;
        actor.animation.root_track = facts.root_track;
        actor.animation.root_rotation_track = facts.root_rotation_track;
        actor.animation.clip = Some(address);
        if !reuse_controller {
            actor.animation.pose.controller_nonnegative_applied = false;
            actor.animation.main_pose.controller_nonnegative_applied = false;
        }
        actor.animation.record_clip(address);
        actor.animation.switches = actor.animation.switches.saturating_add(1);

        actor
            .animation
            .begin_ordinary_switch(root_switch.and_then(|root| root.translation));
        self.stats.switches = self.stats.switches.saturating_add(1);
        if outcome.stamp_complement {
            let ActorAnimation {
                applied,
                complement,
                ..
            } = &mut actor.animation;
            complement.copy_from(applied)?;
            actor.animation.blends = actor.animation.blends.saturating_add(1);
            self.stats.complement_blends = self.stats.complement_blends.saturating_add(1);
        }
        self.prepare_storage(actors, id, address, facts.tracks)?;
        if !reuse_controller {
            Self::bind_colour_controller(actors, assets, id, address, false)?;
        }
        if outcome.stamp_complement {
            let result = if let Some(actor) = actors.get_mut(id) {
                if let Some(state) = actor
                    .animation
                    .colours
                    .as_mut()
                    .filter(|state| state.main_tracks.is_some() && state.main_entries.is_some())
                {
                    match state.complement_targets(false) {
                        Ok(targets) => {
                            actor
                                .animation
                                .complement
                                .set_capture_bindings(state, &targets)?;
                            actor
                                .animation
                                .complement
                                .freeze_renderer_stamps(state, &targets)?;
                            actor
                                .animation
                                .complement
                                .freeze_object_stamps(state, &targets)?;
                            Self::freeze_modifier_stamps(
                                &actor.animation.modifiers,
                                state,
                                &mut actor.animation.complement,
                                false,
                            )?;
                            Self::freeze_texture_modifier_stamps(
                                &actor.animation.texture_modifiers,
                                state,
                                &mut actor.animation.complement,
                                &targets,
                                false,
                            )?;
                            Self::freeze_collision_stamps(
                                &actor.animation.collision_fields,
                                state,
                                &mut actor.animation.complement,
                                false,
                            )?;
                            Some(Ok(()))
                        }
                        Err(reason) => Some(Err(reason)),
                    }
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(Err(reason)) = result {
                if self.accuracy == crate::accuracy::AccuracyPolicy::Strict {
                    return Err(crate::accuracy::UnsupportedBehavior::new(
                        "AM11",
                        format!("actor slot {} clip {address}: {reason}", id.index),
                        self.accuracy_tick,
                    )
                    .into_error());
                }
                self.note(AnimationDiagnostic::ColourWriteUnowned {
                    actor: id,
                    address,
                    reason,
                });
            }
        }

        if let Some(actor) = actors.get_mut(id) {
            actor.anim.consume_frame_request();
        }
        self.reset_root_at(actors, assets, id, outcome.counter - overshoot)?;
        if let Some(actor) = actors.get_mut(id) {
            actor.animation.pose.controller_nonnegative_applied = false;
            actor.animation.main_pose.controller_nonnegative_applied = false;
            actor.animation.root_switch_delta = root_switch.and_then(|root| root.translation);
            actor.animation.root_switch_rotation = root_switch.and_then(|root| root.rotation);
            actor
                .animation
                .publication_flags_91
                .clear_root_only_on_switch();
        }
        self.rebuild_clone_controllers(actors, id)?;
        Ok(())
    }

    /// Switching to another clip first releases the running one's controller:
    /// a cached mode 1 row goes back to bare and a mode 2 row is kept. An
    /// uncached controller is replaced by the next bind. Returns whether a
    /// running controller was released.
    fn release_outgoing_main(actors: &mut ActorStore, id: ActorId) -> io::Result<bool> {
        let Some(actor) = actors.get_mut(id) else {
            return Ok(false);
        };
        let Some(block) = actor.anim.running() else {
            return Ok(false);
        };
        let Some(table) = actor
            .animation
            .precreated_sources
            .get_mut(usize::from(block.slot))
            .and_then(Option::as_mut)
        else {
            return Ok(true);
        };
        if table.mode() != 1 {
            return Ok(false);
        }
        // A row a stopped sub already freed holds nothing live to empty.
        let index = block.index as usize;
        if table
            .row_state(index)
            .is_some_and(|state| state != crate::animation_precreate::PrecreatedRowState::Deleted)
        {
            table.stop_main(index)?;
        }
        Ok(true)
    }

    fn outgoing_root_completion(
        &mut self,
        actors: &ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
        arm: SwitchArm,
    ) -> io::Result<Option<OutgoingRoot>> {
        if arm == SwitchArm::NothingRunning {
            return Ok(None);
        }
        let Some(actor) = actors.get(id) else {
            return Ok(None);
        };
        let Some(end) = actor.anim.end_frame() else {
            return Ok(None);
        };
        let frame = if arm == SwitchArm::ForcedReplace {
            actor.anim.counter().min(end)
        } else {
            end
        };
        self.outgoing_root_at(actors, assets, id, frame)
    }

    fn outgoing_root_at(
        &mut self,
        actors: &ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
        frame: f32,
    ) -> io::Result<Option<OutgoingRoot>> {
        let Some(actor) = actors.get(id) else {
            return Ok(None);
        };
        let Some(address) = actor.animation.clip else {
            return Ok(None);
        };
        let Some(request) = actor.anim.running() else {
            return Ok(None);
        };
        if actor.animation.main_controller_unbound() {
            return Ok(None);
        }
        if actor.animation.root_track.is_none() && actor.animation.root_rotation_track.is_none() {
            return Ok(None);
        }
        self.root_endpoint.prepare(actor.animation.pose.len())?;
        self.root_endpoint.controller_nonnegative_applied =
            actor.animation.main_pose.controller_nonnegative_applied();
        // Single- and multi-value sampling share one evaluation path, so the
        // switch sample of a clip still in its complement reads the ramp the
        // auto-complement stamped. The proxy baseline advanced along that ramp,
        // and an unblended endpoint would fold the snapshot-to-key0 span.
        let blending = frame < 0.0 && actor.anim.blend() > 0.0;
        let sampled = actor.animation.controller_source(address).sample(
            assets,
            PoseRequest {
                clip: address,
                model_selector: actor.modelling_selector,
                frame,
                blend: if blending { actor.anim.blend() } else { 0.0 },
                snapshot: blending.then_some(&actor.animation.complement),
                include_script_only: false,
                second_controller: false,
                root_only_entries: None,
                link_context: actor
                    .animation
                    .colours
                    .as_ref()
                    .map(|model| (&actor.animation.applied, model, address.disk)),
            },
            &mut self.root_endpoint,
        )?;
        if sampled.is_none() {
            return Ok(None);
        }
        let values = actor.animation.colours.as_ref().and_then(|model| {
            crate::animation_publication::final_full_list_proxy_values(&self.root_endpoint, model)
        });
        let (sampled_position, sampled_posture) = values.unwrap_or_else(|| {
            (
                actor
                    .animation
                    .root_track
                    .and_then(|track| self.root_endpoint.row(track))
                    .and_then(|row| row.position),
                actor
                    .animation
                    .root_rotation_track
                    .and_then(|track| self.root_endpoint.row(track))
                    .and_then(|row| row.rotation),
            )
        });

        let raw_position_delta = sampled_position.zip(actor.animation.root_previous).map_or(
            actor.animation.raw_proxy_position_delta,
            |(now, previous)| std::array::from_fn(|lane| now[lane] - previous[lane]),
        );
        let raw_rotation_delta = sampled_posture
            .zip(actor.animation.root_rotation_previous)
            .map_or(
                actor.animation.raw_proxy_rotation_delta,
                |(now, previous)| root_rotation_differ(previous, now),
            );
        let position = sampled_position;
        let posture = sampled_posture;
        let object_posture = sampled_posture
            .or(actor.animation.stored_proxy_posture)
            .unwrap_or([0.0, 0.0, 0.0, 1.0]);
        let translation = (request.behaviour & behaviour::POSITION_DIFFER != 0).then(|| {
            counter_rotate_root_delta(raw_position_delta, root_quaternion_yaw(object_posture))
        });
        let rotation =
            (request.behaviour & behaviour::ROTATION_DIFFER != 0).then_some(raw_rotation_delta);
        Ok(Some(OutgoingRoot {
            translation,
            rotation,
            position,
            posture,
            raw_position_delta,
            raw_rotation_delta,
        }))
    }

    /// Size one actor's pose and both snapshots for a package, once.
    fn prepare_storage(
        &mut self,
        actors: &mut ActorStore,
        id: ActorId,
        address: ClipAddress,
        tracks: usize,
    ) -> io::Result<()> {
        let Some(actor) = actors.get_mut(id) else {
            return Ok(());
        };
        if actor.animation.pose.len() == tracks && actor.animation.applied.len() == tracks {
            actor.animation.prepared = Some(address);
            return Ok(());
        }
        actor.animation.pose.prepare(tracks)?;
        if actor.animation.applied.is_empty() {
            actor.animation.applied.prepare(tracks)?;
            actor.animation.complement.prepare(tracks)?;
        }
        actor.animation.prepared = Some(address);
        Ok(())
    }

    /// Sample the running clip into the actor's own pose store.
    fn sample(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
        saved_f23: Option<f32>,
    ) -> io::Result<crate::animation_publication::PublicationAction> {
        use crate::animation_publication::PublicationAction;
        let Some(actor) = actors.get(id) else {
            return Ok(PublicationAction::Skip);
        };
        if actor.anim.running().is_none() {
            return Ok(PublicationAction::Skip);
        }
        let Some(address) = actor.animation.clip else {
            return Ok(PublicationAction::Skip);
        };
        // A controller built for a model since replaced drives none of the new
        // model's nodes until the next switch binds a new one.
        if actor.animation.main_controller_unbound() {
            self.note(AnimationDiagnostic::ControllerUnbound { actor: id, address });
            return Ok(PublicationAction::Skip);
        }
        let frame = actor.anim.counter();
        let action = actor
            .animation
            .publication_flags_91
            .action(frame, saved_f23.unwrap_or(frame));
        if matches!(action, PublicationAction::RootOnly { .. }) && saved_f23.is_none() {
            return Err(crate::accuracy::UnsupportedBehavior::new(
                "AM05",
                "root-only publication requires Main's pre-marker f23",
                self.accuracy_tick,
            )
            .into_error());
        }
        if action == PublicationAction::Skip {
            let actor = actors.get_mut(id).expect("actor still exists");
            if actor.animation.main_pose.clip().is_some() {
                actor
                    .animation
                    .pose
                    .copy_sample_from(&actor.animation.main_pose)?;
            }
            return Ok(action);
        }
        if let PublicationAction::RootOnly { frame } = action {
            self.sample_root_only(actors, assets, id, address, frame)?;
            return Ok(action);
        }
        // `sample_complement_into` refuses a zero blend: `T == 0` is the hard
        // cut, which is `sample_into` at the block's start frame. And the
        // complement region ends when the counter climbs past a channel's first
        // key, which the sampler tests per channel — here the gate is only
        // "is the counter still negative".
        let blending = actor.anim.blending() && actor.anim.blend() > 0.0;
        let blend = if blending { actor.anim.blend() } else { 0.0 };
        let root_position_track = actor.animation.root_track;
        let root_rotation_track = actor.animation.root_rotation_track;
        // By default (halt bit 2 clear) the main pass evaluates the full
        // controller list at the live counter. Endpoint travel was folded
        // separately before the marker/finish phase; it must not replace this
        // final root sample.
        let Some(actor) = actors.get_mut(id) else {
            return Ok(action);
        };
        let source = actor.animation.controller_source(address);
        let ActorAnimation {
            pose,
            main_pose,
            applied,
            complement,
            colours,
            modifiers,
            texture_modifiers,
            collision_fields,
            ..
        } = &mut actor.animation;
        let request = PoseRequest {
            clip: address,
            model_selector: actor.modelling_selector,
            frame,
            blend,
            snapshot: blending.then_some(&*complement),
            include_script_only: false,
            second_controller: false,
            root_only_entries: None,
            link_context: colours
                .as_ref()
                .map(|model| (&*applied, model, address.disk)),
        };
        let Some(outcome) = source.sample(assets, request, pose)? else {
            self.note(AnimationDiagnostic::PoseUnavailable { actor: id, address });
            return Ok(action);
        };
        if self.accuracy == crate::accuracy::AccuracyPolicy::Strict {
            if let Some(gap) = outcome.unsupported_channel {
                return Err(crate::accuracy::UnsupportedBehavior::new(
                    gap.finding,
                    format!("actor slot {} clip {} sampled SAF channel {} on track {} without a native publication consumer",
                        id.index, address.index, gap.channel, gap.track),
                    self.accuracy_tick,
                ).into_error());
            }
        }
        if self.accuracy == crate::accuracy::AccuracyPolicy::Strict && outcome.confirmed_cuts != 0 {
            return Err(crate::accuracy::UnsupportedBehavior::new(
                "AM10",
                format!(
                    "actor slot {} clip {} has {} unsupported complement channel(s)",
                    id.index, address.index, outcome.confirmed_cuts
                ),
                self.accuracy_tick,
            )
            .into_error());
        }

        if let Some(state) = colours.as_ref()
            && let Some(values) =
                crate::animation_publication::final_full_list_proxy_values(pose, state)
        {
            crate::animation_publication::write_proxy_values(
                pose,
                values,
                root_position_track,
                root_rotation_track,
            );
        }
        self.apply_colour_sample(colours, pose, false, id, address)?;
        Self::apply_modifier_sample(modifiers, pose, false)?;
        Self::apply_texture_modifier_sample(texture_modifiers, pose, false)?;
        Self::apply_collision_sample(collision_fields, pose, false)?;
        if let Some(state) = colours.as_ref() {
            applied.apply_object_writes(pose, state, false)?;
        }
        pose.record(address, frame, blend, outcome);

        if frame >= 0.0 {
            pose.mark_controller_nonnegative_applied();
        }
        main_pose.copy_sample_from(pose)?;
        if let Some(state) = colours.as_ref() {
            if !applied.matches_model(state) {
                return Err(io::Error::other(
                    "applied pose model/binding identity mismatch",
                ));
            }
            let targets = state
                .main_targets
                .as_deref()
                .ok_or_else(|| io::Error::other("main application targets unavailable"))?;
            applied.apply_pose_bound(
                pose,
                root_position_track,
                root_rotation_track,
                Some(targets),
            );
        } else {
            applied.apply_pose_except(pose, root_position_track, root_rotation_track);
        }
        self.stats.poses_sampled = self.stats.poses_sampled.saturating_add(1);
        if blending {
            self.stats.blended_ticks = self.stats.blended_ticks.saturating_add(1);
        }
        Ok(action)
    }

    fn sample_root_only(
        &mut self,
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
        address: ClipAddress,
        frame: f32,
    ) -> io::Result<()> {
        let Some(actor) = actors.get_mut(id) else {
            return Ok(());
        };
        let entries = crate::animation_publication::root_only_entries(
            actor.animation.colours.as_ref().ok_or_else(|| {
                crate::accuracy::UnsupportedBehavior::new(
                    "AM05",
                    "root-only publication requires resolved controller targets",
                    self.accuracy_tick,
                )
                .into_error()
            })?,
            actor.animation.main_pose.controller_nonnegative_applied(),
        )
        .map_err(|error| {
            crate::accuracy::UnsupportedBehavior::new(
                "AM05",
                format!("root-only controller entry metadata: {error:?}"),
                self.accuracy_tick,
            )
            .into_error()
        })?;
        let root_position_track = actor.animation.root_track;
        let root_rotation_track = actor.animation.root_rotation_track;
        let source = actor.animation.controller_source(address);
        self.root_clamped.prepare(actor.animation.pose.len())?;
        let outcome = source.sample(
            assets,
            PoseRequest {
                clip: address,
                model_selector: actor.modelling_selector,
                frame,
                blend: 0.0,
                snapshot: None,
                include_script_only: true,
                second_controller: false,
                root_only_entries: Some(&entries),
                link_context: actor
                    .animation
                    .colours
                    .as_ref()
                    .map(|model| (&actor.animation.applied, model, address.disk)),
            },
            &mut self.root_clamped,
        )?;
        let Some(outcome) = outcome else {
            self.note(AnimationDiagnostic::PoseUnavailable { actor: id, address });
            return Ok(());
        };
        if self.accuracy == crate::accuracy::AccuracyPolicy::Strict {
            if let Some(gap) = outcome.unsupported_channel {
                return Err(crate::accuracy::UnsupportedBehavior::new(
                    gap.finding,
                    format!(
                        "root-only actor slot {} clip {} channel {} track {}",
                        id.index, address.index, gap.channel, gap.track
                    ),
                    self.accuracy_tick,
                )
                .into_error());
            }
        }
        let ActorAnimation {
            pose, main_pose, ..
        } = &mut actor.animation;
        if main_pose.clip().is_some() {
            pose.copy_sample_from(main_pose)?;
        }
        crate::animation_publication::merge_root_only_proxy(
            pose,
            &self.root_clamped,
            &entries,
            root_position_track,
            root_rotation_track,
        );
        pose.record(address, frame, 0.0, outcome);

        if frame >= 0.0 {
            pose.mark_controller_nonnegative_applied();
        }
        main_pose.copy_sample_from(pose)?;
        self.stats.poses_sampled = self.stats.poses_sampled.saturating_add(1);
        Ok(())
    }

    fn publish_root_delta(
        &mut self,
        actors: &mut ActorStore,
        id: ActorId,
        action: crate::animation_publication::PublicationAction,
    ) {
        let Some(actor) = actors.get_mut(id) else {
            return;
        };
        let Some(request) = actor.anim.running() else {
            actor.animation.root_delta = [0.0; 3];
            actor.animation.root_delta_world_space = false;
            actor.animation.root_rotation_delta = None;
            actor.anim.set_root_delta([0.0; 3]);
            return;
        };

        let complementing = actor.anim.counter() < 0.0;

        actor.animation.root_rotation_delta = actor.animation.root_switch_rotation.take();
        if action == crate::animation_publication::PublicationAction::Skip {
            let switch = actor.animation.root_switch_delta.take().unwrap_or([0.0; 3]);
            let delta = published_root_delta(switch, actor.anim.blend_root_delta());
            actor.animation.root_delta = delta;
            actor.animation.root_delta_world_space = false;
            actor.anim.set_root_delta(delta);
            actor.animation.retain_published_differential(delta);
            return;
        }
        let proxy_position = actor
            .animation
            .root_track
            .and_then(|track| actor.animation.pose.row(track))
            .and_then(|row| row.position);
        let proxy_rotation = actor
            .animation
            .root_rotation_track
            .and_then(|track| actor.animation.pose.row(track))
            .and_then(|row| row.rotation);
        if let Some(now) = proxy_rotation {
            actor.animation.advance_motion_proxy_rotation(now);
        }
        if !complementing
            && request.behaviour & behaviour::ROTATION_DIFFER != 0
            && actor.anim.flags() & running_flags::ROOT_ROTATION_GATE == 0
        {
            actor.animation.root_rotation_delta = fold_rotation(
                actor.animation.root_rotation_delta,
                Some(actor.animation.raw_proxy_rotation_delta),
            );
        }

        if let Some(now) = proxy_position {
            actor.animation.advance_motion_proxy_position(now);
        }
        let differs = request.behaviour & behaviour::POSITION_DIFFER != 0
            && actor.anim.flags() & running_flags::ROOT_POSITION_TYPE_ZERO == 0;
        let rotation = proxy_rotation.or(actor.animation.stored_proxy_posture);
        let proxy = (differs && !complementing).then(|| {
            counter_rotate_root_delta(
                actor.animation.raw_proxy_position_delta,
                rotation.map_or(0.0, root_quaternion_yaw),
            )
        });
        let switch_delta = actor.animation.root_switch_delta.take();
        let blend_term = actor.anim.blend_root_delta();

        let step = {
            let proxy = proxy.unwrap_or([0.0; 3]);
            let switch = switch_delta.unwrap_or([0.0; 3]);
            std::array::from_fn(|lane| proxy[lane] + switch[lane])
        };
        let delta = published_root_delta(step, blend_term);
        actor.animation.root_delta = delta;
        actor.animation.root_delta_world_space = false;
        actor.anim.set_root_delta(delta);
        actor.animation.retain_published_differential(delta);
    }

    pub fn head_look_step(&mut self, actors: &mut ActorStore) {
        let pending: Vec<ActorId> = actors
            .iter()
            .filter(|actor| actor.animation.head_look_requested)
            .map(|actor| actor.id)
            .collect();
        for id in pending {
            self.note(AnimationDiagnostic::HeadLookCaptureUnavailable { actor: id });
        }
    }

    pub fn reflect_differ(&mut self, actors: &mut ActorStore) {
        for id in actors.manager_run_order() {
            if actors
                .get(id)
                .is_some_and(|actor| actor.halt_mask == 0 && !actor.render.no_render)
            {
                self.reflect_actor_differ(actors, id);
            }
        }
    }
    pub(crate) fn reflect_actor_differ(&mut self, actors: &mut ActorStore, id: ActorId) {
        let Some(actor) = actors.get_mut(id) else {
            return;
        };
        // Only the live handler and differ bit are checked; the surrounding
        // manager captured visibility/halt admission.
        let applies = actor.render.differential_motion && actor.data_attached;
        let delta = actor.animation.root_delta;
        if applies && delta != [0.0; 3] {
            // Accumulates the original 3D delta length, before any matrix
            // transform. At 100000 it resets, not wraps.
            let distance = crate::movement::length3(delta);
            if distance != 0.0 {
                let total = actor.walking_distance + distance;
                actor.walking_distance = if total < 100_000.0 { total } else { 0.0 };
            }

            // Transformed through the handler's matrix (slope too).
            let world = actor
                .animation
                .world_root_delta_in_frame(&actor.world_matrix());
            actor.add_local_position(world);
            self.stats.differ_applications = self.stats.differ_applications.saturating_add(1);
        }
        if applies {
            actor.animation.reflected_posture = actor.placement.posture;
        }
        // Reflecting the differ consumes the character translation differ even
        // when the handler/differ application gate refused it. CharacterAnim's
        // separate root_delta remains the next blend's input.
        actor.animation.root_delta = [0.0; 3];
        actor.animation.root_delta_world_space = false;
        actor.animation.root_delta_native_frame = false;
    }

    /// Record the root proxy track a provider identified for a clip.
    ///
    /// The engine reads the root motion out of the root proxy object; which FAS
    /// track drives it is a property of the package, so the provider — which is
    /// the only side that has parsed the package — names it.
    pub fn set_root_track(&mut self, actors: &mut ActorStore, id: ActorId, track: Option<usize>) {
        if let Some(actor) = actors.get_mut(id) {
            actor.animation.root_track = track;
        }
    }

    /// Count one Ez request the play table answered, or did not.
    pub fn record_ez(&mut self, resolved: bool) {
        if resolved {
            self.stats.ez_resolved = self.stats.ez_resolved.saturating_add(1);
        } else {
            self.stats.ez_unresolved = self.stats.ez_unresolved.saturating_add(1);
        }
    }

    /// Report an Ez request the provider did not resolve, with the kinds of
    /// animation set the actor actually holds.
    pub fn note_ez_unresolved(&mut self, actor: ActorId, request: u8, group: u8, kinds: Vec<u32>) {
        self.note(AnimationDiagnostic::EzUnresolved {
            actor,
            request,
            group,
            kinds,
        });
    }
}

// ---------------------------------------------------------------------------
// What the provider answers for a switch
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ResolvedClip {
    pub clip: ClipFacts,
    /// The package's track count, so [`ActorPose`] is sized once.
    pub tracks: usize,
    /// The track the root proxy's position channel lives on, when the provider
    /// identified one.
    pub root_track: Option<usize>,
    /// The track the root proxy's rotation channel lives on.
    pub root_rotation_track: Option<usize>,
    /// The package's largest key time, for a report that wants to say why a
    /// clip ends when it does. `duration` is the play length and keys routinely
    /// run past it.
    pub last_key_frame: f32,
}

#[cfg(test)]
#[path = "../tests/unit/animation_driver/scale_lane_tests.rs"]
mod scale_lane_tests;
#[cfg(test)]
#[path = "../tests/unit/animation_driver/tests.rs"]
mod tests;

impl AnimationDriver {
    /// Install immutable model identities and constructor values once per
    /// model lifetime. Missing metadata stays unowned; no fallback targets.
    pub(crate) fn prepare_colour_model(
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
    ) -> io::Result<()> {
        let Some(actor) = actors.get(id) else {
            return Ok(());
        };
        if actor.animation.colours.is_some() || !actor.data_attached {
            return Ok(());
        }
        let Some(file) = actor.file else {
            return Ok(());
        };
        let Some(layout) = assets.actor_colour_layout(file.disk, actor.modelling_selector)? else {
            return Ok(());
        };
        let selector = actor.modelling_selector;
        let renderer_constructors = actor.animation.renderer_constructors;
        if let Some(tree) = assets.actor_node_tree(file.disk, selector)? {
            if let Some(actor) = actors.get_mut(id) {
                actor.animation.applied.prepare_nodes(&tree.0, &tree.1)?;
                actor.animation.complement.prepare_nodes(&tree.0, &tree.1)?;
            }
        }
        let mut state = crate::animation_colour::ModelColourState::new(layout)?;
        if let Some(birth) = renderer_constructors {
            state.initialize_renderer_constructors(birth);
            // A character's SSF tree is created with persistence off.
            state.set_persistence_all(false);
        }
        if state.layout.nodes.iter().any(|node| {
            matches!(
                node.destination,
                crate::animation_colour::ColourDestination::ParticleEngine(_)
            )
        }) {
            if let Some(pack) = assets.actor_particle_pack(file.disk, selector)? {
                state
                    .bind_particle_tree(&pack.tree)
                    .map_err(io::Error::other)?;
            }
        }
        if let Some(object_layout) = assets.actor_object_field_layout(file.disk, selector)?
            && let Some(actor) = actors.get_mut(id)
        {
            actor
                .animation
                .applied
                .seed_object_fields(&object_layout, &state)?;
            actor
                .animation
                .complement
                .seed_object_fields(&object_layout, &state)?;
        }
        if let Some(actor) = actors.get_mut(id) {
            actor.animation.colours = Some(state);
        }
        Self::prepare_modifier_model(actors, assets, id)?;
        Self::prepare_collision_model(actors, assets, id)?;
        if let Some(layout) = assets.actor_texture_modifier_layout(file.disk, selector)? {
            Self::install_texture_modifier_layout(actors, id, (*layout).clone())?;
        }
        Ok(())
    }
}

impl AnimationDriver {
    fn bind_colour_controller(
        actors: &mut ActorStore,
        assets: &mut dyn crate::world::EventAssets,
        id: ActorId,
        address: ClipAddress,
        sub: bool,
    ) -> io::Result<()> {
        if !actors
            .get(id)
            .is_some_and(|actor| actor.animation.colours.is_some())
        {
            return Ok(());
        }
        if !sub
            && let Some(actor) = actors.get_mut(id)
            && Self::install_cached_main_bindings(&mut actor.animation, address)?
        {
            return Ok(());
        }
        if sub
            && let Some(actor) = actors.get_mut(id)
            && Self::install_cached_sub_bindings(&mut actor.animation, address)?
        {
            return Ok(());
        }
        let source = actors.get(id).unwrap().animation.controller_source(address);
        let tracks = source.bindings(assets, address)?;
        let flags = if tracks.is_some() {
            source.flags(assets, address)?
        } else {
            None
        };
        if let Some(tracks) = tracks {
            Self::bind_normal_controller(actors, id, &tracks, flags, sub)?;
        } else {
            if let Some(state) = actors
                .get_mut(id)
                .and_then(|actor| actor.animation.colours.as_mut())
            {
                if sub {
                    state.sub_flags = flags;
                    state.sub_targets = None;
                    state.sub_tracks = None;
                    state.sub_entries = None;
                } else {
                    state.main_flags = flags;
                    state.main_targets = None;
                    state.main_tracks = None;
                    state.main_entries = None;
                }
            }
            if let Some(actor) = actors.get_mut(id) {
                Self::bind_modifier_controller(&mut actor.animation, sub)?;
                Self::bind_texture_modifier_controller(&mut actor.animation, sub)?;
                Self::bind_collision_controller(&mut actor.animation, sub)?;
            }
        }
        Ok(())
    }
}

impl AnimationDriver {
    fn apply_colour_sample(
        &mut self,
        state: &mut Option<crate::animation_colour::ModelColourState>,
        pose: &ActorPose,
        sub: bool,
        id: ActorId,
        address: ClipAddress,
    ) -> io::Result<()> {
        // Providers without a model owner retain their existing strict guard.
        let Some(state) = state else {
            return Ok(());
        };
        if let Err(reason) = state.apply_sample(pose, sub) {
            if self.accuracy == crate::accuracy::AccuracyPolicy::Strict {
                return Err(crate::accuracy::UnsupportedBehavior::new(
                    "AM11",
                    format!(
                        "actor slot {} clip {address} colour write: {reason}",
                        id.index
                    ),
                    self.accuracy_tick,
                )
                .into_error());
            }
            self.note(AnimationDiagnostic::ColourWriteUnowned {
                actor: id,
                address,
                reason,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/unit/animation_driver/field_finished_successor_tests.rs"]
mod field_finished_successor_tests;

#[cfg(test)]
#[path = "../tests/unit/animation_driver/main_sample_retention_tests.rs"]
mod main_sample_retention_tests;

#[cfg(test)]
#[path = "../tests/unit/animation_driver/same_controller_reuse_tests.rs"]
mod same_controller_reuse_tests;

#[cfg(test)]
#[path = "../tests/unit/animation_driver/retained_consumer_tests.rs"]
mod retained_consumer_tests;

#[cfg(test)]
#[path = "../tests/unit/animation_driver/live_speed_tests.rs"]
mod live_speed_tests;

#[cfg(test)]
#[path = "../tests/unit/animation_driver/differ_control_tests.rs"]
mod differ_control_tests;

/// Outgoing sample retained before callbacks can mutate controller identity.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
struct OutgoingRoot {
    translation: Option<[f32; 3]>,
    rotation: Option<[f32; 4]>,
    position: Option<[f32; 3]>,
    posture: Option<[f32; 4]>,
    raw_position_delta: [f32; 3],
    raw_rotation_delta: [f32; 4],
}

fn fold_rotation(left: Option<[f32; 4]>, right: Option<[f32; 4]>) -> Option<[f32; 4]> {
    match (left, right) {
        (Some(left), Some(right)) => Some(crate::dynamics::quaternion_multiply(left, right)),
        (left, right) => left.or(right),
    }
}

/// Marker bounds and outgoing motion retained across callbacks.
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
pub(crate) struct MainMarkerPhase {
    pub previous: f32,
    pub endpoint: f32,
    outgoing: Option<OutgoingRoot>,
    endpoint_position: Option<[f32; 3]>,
    state: TickState,
    overshoot: f32,
    reenter: bool,
    finish_invoked: bool,
}
impl MainMarkerPhase {
    pub(crate) fn cancel_for_marker_frame_seek(&mut self) {
        self.state = TickState::Playing;
        self.reenter = false;
    }
    /// A marker callback changes only the tick state; the saved frame values
    /// survive it. Rereading the ring can also supply a finish-created
    /// successor.
    pub(crate) fn reread_marker_ring(&mut self, anim: &crate::complement::CharacterAnim) {
        if anim.flags() & crate::complement::running_flags::RING_CLEARED != 0 {
            self.state = TickState::Switch(SwitchArm::ForcedReplace);
        } else if self.state == TickState::Finished && anim.next_parked().is_some() {
            self.state = TickState::Switch(SwitchArm::NaturalSuccession);
        }
    }
    pub(crate) fn is_queued_arm2(self) -> bool {
        self.state == TickState::Switch(SwitchArm::ForcedReplace)
    }
    pub(crate) fn permits_marker_frame_seek(self) -> bool {
        matches!(
            self.state,
            TickState::Playing | TickState::Looped | TickState::Finished
        )
    }
}

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
pub(crate) struct MainTransitionPhase {
    serials: (u64, u64),
    provisional: TickState,
    overshoot: f32,
    reenter: bool,
    decision: TickState,
    prepared: Option<MainMarkerPhase>,
}
impl MainTransitionPhase {
    pub(crate) fn switches_controller(self) -> bool {
        matches!(self.decision, TickState::Switch(_))
    }
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct TransitionSeek {
    pub frame: f32,
    pub overshoot: f32,
    pub reenter: bool,
}

#[cfg(test)]
#[path = "../tests/unit/animation_driver/prepared_main_commit_tests.rs"]
mod prepared_main_commit_tests;

#[cfg(test)]
#[path = "../tests/unit/animation_driver/direct_clip_gate_tests.rs"]
mod direct_clip_gate_tests;

#[cfg(test)]
#[path = "../tests/unit/animation_driver/rotation_accumulation_tests.rs"]
mod rotation_accumulation_tests;

#[cfg(test)]
#[path = "../tests/unit/animation_driver/implicit_main_stop_tests.rs"]
mod implicit_main_stop_tests;

#[cfg(test)]
#[path = "../tests/unit/animation_driver/main_speed_tests.rs"]
mod main_speed_tests;
#[cfg(test)]
#[path = "../tests/unit/animation_driver/publication_mode_tests.rs"]
mod publication_mode_tests;

#[cfg(test)]
#[path = "../tests/unit/animation_driver/shared_attach_sub_tail_tests.rs"]
mod shared_attach_sub_tail_tests;

#[cfg(test)]
#[path = "../tests/unit/animation_driver/helpers.rs"]
mod test_helpers;
