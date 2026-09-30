use crate::animation::{Pose, PoseKind, Sample, Scratch, pose_kind, try_sample_channel};
use lycoris_formats::fas::{Animation, Channel, Keys};
use std::io;

// ---------------------------------------------------------------------------
// The packed animation-set id
// ---------------------------------------------------------------------------

pub const ANIM_SLOT_COUNT: usize = 8;

pub const ANIM_KIND_SHIFT: u32 = 10;
/// The entry half of the packed set id.
pub const ANIM_SUB_MASK: u32 = 0x3FF;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnimationKind {
    FieldBasic,
    FieldSub,
    BattleBasic,
    BattleSub,
    Event,
}
impl AnimationKind {
    pub fn from_id(kind: u32) -> Option<Self> {
        Some(match kind {
            1 => Self::FieldBasic,
            2 => Self::FieldSub,
            3 => Self::BattleBasic,
            4 => Self::BattleSub,
            5 => Self::Event,
            _ => return None,
        })
    }
    pub fn id(self) -> u32 {
        match self {
            Self::FieldBasic => 1,
            Self::FieldSub => 2,
            Self::BattleBasic => 3,
            Self::BattleSub => 4,
            Self::Event => 5,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::FieldBasic => "field basic",
            Self::FieldSub => "field sub",
            Self::BattleBasic => "battle basic",
            Self::BattleSub => "battle sub",
            Self::Event => "event",
        }
    }
}

pub fn kind_for_motion_type(motion_type: u32) -> Option<AnimationKind> {
    match motion_type {
        1 => Some(AnimationKind::FieldBasic),
        2 => Some(AnimationKind::BattleBasic),
        3 => Some(AnimationKind::Event),
        _ => None,
    }
}

pub fn animation_member(anim_number: u32) -> u32 {
    anim_number * 2
}

/// The VFS path of one animation, addressed the way the engine does:
/// `<file>#<kind>.<entry>/<member>`.
pub fn animation_path(file_index: u32, anim_id: u32, anim_number: u32) -> String {
    format!(
        "{file_index}#{}.{}/{}",
        anim_id >> ANIM_KIND_SHIFT,
        anim_id & ANIM_SUB_MASK,
        animation_member(anim_number)
    )
}

// ---------------------------------------------------------------------------
// Motion, variant group, real id
// ---------------------------------------------------------------------------

pub const FIELD_GROUP_STRIDE: u32 = 30;

pub const BATTLE_GROUP_STRIDE: u32 = 50;

pub fn group_stride(kind: AnimationKind) -> Option<u32> {
    match kind {
        AnimationKind::FieldBasic | AnimationKind::FieldSub => Some(FIELD_GROUP_STRIDE),
        AnimationKind::BattleBasic | AnimationKind::BattleSub => Some(BATTLE_GROUP_STRIDE),
        AnimationKind::Event => None,
    }
}

/// The motion index a Kods slot belongs to, or `None` for an odd slot: a slot
/// is `index * 2` ([`animation_member`]).
pub fn motion_index(slot: u32) -> Option<u32> {
    if slot.is_multiple_of(2) {
        Some(slot / 2)
    } else {
        None
    }
}

/// Split a Kods slot into `(motion, group)` for its kind.
pub fn split_motion(kind: AnimationKind, slot: u32) -> Option<(u32, u32)> {
    let index = motion_index(slot)?;
    Some(match group_stride(kind) {
        Some(stride) => (index % stride, index / stride),
        None => (index, 0),
    })
}

pub fn motion_real_id(kind: AnimationKind, motion: u32, group: u32) -> u32 {
    match group_stride(kind) {
        Some(stride) => motion + group * stride,
        None => motion,
    }
}

pub const FIELD_MOTION_NAMES: [&str; 12] = [
    "reset",
    "idle",
    "move start",
    "move 1",
    "move 2",
    "move stop 1",
    "move stop 2",
    "fall",
    "kick",
    "baste",
    "talk",
    "fly switch",
];

pub const BATTLE_MOTION_NAMES: [&str; 35] = [
    "reset",
    "idle",
    "move start",
    "move 1",
    "move 2",
    "move stop 1",
    "move stop 2",
    "fall",
    "guard",
    "guard break",
    "back step",
    "volty charge",
    "",
    "magic charge",
    "magic",
    "use item",
    "damage",
    "down loop",
    "get up",
    "ex die",
    "switch",
    "fire jump",
    "",
    "provoke",
    "bend",
    "attack 0",
    "attack 1",
    "attack 2",
    "attack 3",
    "attack 4",
    "attack 5",
    "attack 6",
    "attack 7",
    "attack 8",
    "attack 9",
];

pub const BATTLE_SUB_MOTION_NAMES: [&str; 9] = [
    "reset",
    "volty 1",
    "volty 2",
    "volty 3",
    "volty 4",
    "pose win",
    "pose win2",
    "pose lose",
    "pose start",
];

/// Group names come from the request tables [`ez_motion`] indexes, which tie a
/// name to a `(motion, group)` pair. The field sub and event kinds have no name
/// table of their own and stay numbered.
pub const FIELD_GROUP_NAMES: [&str; 7] = [
    "walk",
    "run",
    "trot",
    "stairs up",
    "stairs down",
    "fly",
    "attack move",
];
/// Battle group 1 carries both `move fire` and `idle tired`, so it is named for
/// both rather than for one.
pub const BATTLE_GROUP_NAMES: [&str; 4] = ["normal", "fire / tired", "confusion", "curse"];

pub fn motion_name(kind: AnimationKind, slot: u32) -> Option<&'static str> {
    let (motion, _group) = split_motion(kind, slot)?;
    let index = usize::try_from(motion).ok()?;
    let name = match kind {
        AnimationKind::FieldBasic => *FIELD_MOTION_NAMES.get(index)?,
        AnimationKind::BattleBasic => *BATTLE_MOTION_NAMES.get(index)?,
        AnimationKind::BattleSub => *BATTLE_SUB_MOTION_NAMES.get(index)?,
        _ => return None,
    };
    if name.is_empty() { None } else { Some(name) }
}

/// The variant group's name — basic files only, because the request tables only
/// ever name motions in a basic file.
pub fn group_name(kind: AnimationKind, slot: u32) -> Option<&'static str> {
    let (_motion, group) = split_motion(kind, slot)?;
    let index = usize::try_from(group).ok()?;
    match kind {
        AnimationKind::FieldBasic => FIELD_GROUP_NAMES.get(index).copied(),
        AnimationKind::BattleBasic => BATTLE_GROUP_NAMES.get(index).copied(),
        _ => None,
    }
}

pub fn describe_motion(kind: AnimationKind, slot: u32, entry: Option<u32>) -> String {
    let where_ = match entry {
        Some(entry) => format!("{} {entry}", kind.label()),
        None => kind.label().to_string(),
    };
    let Some((motion, group)) = split_motion(kind, slot) else {
        return format!("{where_} slot {slot}");
    };
    let name = motion_name(kind, slot).map_or_else(|| format!("motion {motion}"), str::to_string);
    let mut text = format!("{where_}: {name}");
    // Group 0 is the default set; naming it "walk" would be wrong for anything
    // outside the move category, since the table only ties a group to a name
    // through a (motion, group) pair.
    if group != 0 {
        let label = group_name(kind, slot).map_or_else(|| format!("group {group}"), str::to_string);
        text.push_str(&format!(" [{label}]"));
    }
    text
}

// ---------------------------------------------------------------------------
// Ez requests
// ---------------------------------------------------------------------------

pub const EZ_MOTION_FIELD: [(u8, u8); 17] = [
    (0, 0),
    (1, 0),
    (1, 1),
    (2, 0),
    (2, 1),
    (2, 2),
    (4, 0),
    (5, 0),
    (6, 0),
    (2, 3),
    (2, 4),
    (1, 5),
    (2, 5),
    (4, 5),
    (5, 5),
    (6, 5),
    (2, 6),
];

pub const EZ_MOTION_BATTLE: [(u8, u8); 10] = [
    (0, 0),
    (1, 0),
    (2, 0),
    (2, 1),
    (2, 2),
    (2, 3),
    (1, 1),
    (0, 0),
    (0, 0),
    (0, 0),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EzProcessor {
    Field = 1,
    Battle = 3,
}

/// The first request that is not in the field table.
pub const EZ_REQUEST_FIELD_LIMIT: u8 = 0x11;

pub const EZ_REQUEST_MAX: u8 = 0x42;

/// One resolved Ez request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EzMotion {
    pub motion: u8,
    pub group: u8,
    pub processor: EzProcessor,
}

pub fn ez_motion(request: u8) -> Option<EzMotion> {
    if request < EZ_REQUEST_FIELD_LIMIT {
        let (motion, group) = *EZ_MOTION_FIELD.get(usize::from(request))?;
        return Some(EzMotion {
            motion,
            group,
            processor: EzProcessor::Field,
        });
    }
    if request >= EZ_REQUEST_MAX {
        return None;
    }
    let index = if request < 0x1E {
        request
    } else {
        request - 0x1E
    };
    let (motion, group) = *EZ_MOTION_BATTLE.get(usize::from(index))?;
    Some(EzMotion {
        motion,
        group,
        processor: EzProcessor::Battle,
    })
}

// ---------------------------------------------------------------------------
// Clip chains
// ---------------------------------------------------------------------------

/// The travel a track must show before [`MotionChain`] will carry it between
/// clips. **A reading of shipped data, not an engine rule**: a walk moves the
/// root-motion track 70 to 200 units while every other track stays within about
/// four, so the threshold is not delicate — but it is a threshold.
pub const TRAVEL_THRESHOLD: f32 = 10.0;
/// The largest per-node angle, in degrees, at which two poses are called the
/// same. Also a reading of shipped data, not an engine rule.
pub const POSE_MATCH_DEGREES: f32 = 1.0;

/// The angle between two rotations in degrees, ignoring quaternion sign.
pub fn quaternion_angle(a: [f32; 4], b: [f32; 4]) -> f32 {
    let dot = (((a[0] * b[0]) + (a[1] * b[1])) + (a[2] * b[2])) + (a[3] * b[3]);
    dot.abs().min(1.0).acos().to_degrees() * 2.0
}

/// The largest per-track angular difference between two poses, in degrees.
///
/// Rotations only: the root's translation carries the character across the
/// world, so comparing positions would call every locomotion clip mismatched.
/// Both poses must be for packages with the same track order, which is what
/// two clips of one character have.
pub fn pose_distance(a: &Pose, b: &Pose) -> f32 {
    let mut worst = 0.0f32;
    for track in 0..a.tracks().min(b.tracks()) {
        if let (Some(qa), Some(qb)) = (a.rotation(track), b.rotation(track)) {
            worst = worst.max(quaternion_angle(qa, qb));
        }
    }
    worst
}

fn position_channel<'a, 'b>(channel: &'b Channel<'a>) -> Option<&'b Channel<'a>> {
    (pose_kind(channel) == PoseKind::Position).then_some(channel)
}

fn channel_key_travel(channel: &Channel<'_>) -> Option<f32> {
    let Keys::Vector(keys) = &channel.keys else {
        return None;
    };
    let (first, last) = (keys.first()?, keys.last()?);
    if keys.len() < 2 {
        return None;
    }
    let delta: [f32; 3] = std::array::from_fn(|lane| last.value[lane] - first.value[lane]);
    Some((((delta[0] * delta[0]) + (delta[1] * delta[1])) + (delta[2] * delta[2])).sqrt())
}

fn sampled_position(channel: &Channel<'_>, frame: f32, scratch: &mut Scratch) -> Option<[f32; 3]> {
    match try_sample_channel(channel, frame, scratch) {
        Ok(Sample::Vector(value)) => Some(value),
        _ => None,
    }
}

/// Clips played back to back, together forming one complete cycle.
///
/// Locomotion is **not** one looping clip: `move 1` and `move 2` are
/// consecutive motions, each ending where the other begins, and playing one on
/// repeat pops through the hips every cycle. Each clip also restarts its root
/// translation at zero, so a chain that does not carry the finished clips'
/// travel snaps the character back to the start of every step.
#[derive(Debug, Clone, Default)]
pub struct MotionChain {
    lengths: Vec<f32>,
    travel_track: Option<Vec<u8>>,
    carry: Vec<[f32; 3]>,
}
impl MotionChain {
    /// Build the chain over clips the caller has already ordered.
    ///
    /// Ordering is the caller's: it needs a VFS to load siblings and a pose
    /// comparison to close the cycle, and [`pose_distance`] with
    /// [`POSE_MATCH_DEGREES`] is the predicate to use.
    pub fn build(clips: &[Animation<'_>], scratch: &mut Scratch) -> io::Result<Self> {
        let mut chain = Self::default();
        chain
            .lengths
            .try_reserve_exact(clips.len())
            .map_err(io::Error::other)?;
        chain
            .carry
            .try_reserve_exact(clips.len() + 1)
            .map_err(io::Error::other)?;
        for clip in clips {
            chain.lengths.push(clip.duration);
        }
        // The travel track: the one track whose authored key span moves it
        // further than every other, and further than the threshold.
        let mut best: Option<(&[u8], f32)> = None;
        for clip in clips {
            for track in &clip.tracks {
                for channel in track.channels.iter().filter_map(position_channel) {
                    let Some(travel) = channel_key_travel(channel) else {
                        continue;
                    };
                    if best.is_none_or(|(_, previous)| travel > previous) {
                        best = Some((track.name_bytes(), travel));
                    }
                }
            }
        }
        chain.travel_track = match best {
            Some((name, travel)) if travel > TRAVEL_THRESHOLD => {
                let mut owned = Vec::new();
                owned
                    .try_reserve_exact(name.len())
                    .map_err(io::Error::other)?;
                owned.extend_from_slice(name);
                Some(owned)
            }
            _ => None,
        };
        chain.carry.push([0.0; 3]);
        for clip in clips {
            let mut step = [0.0f32; 3];
            if let Some(channel) = chain.travel_channel(clip) {
                let end = sampled_position(channel, clip.duration, scratch);
                let start = sampled_position(channel, 0.0, scratch);
                if let (Some(end), Some(start)) = (end, start) {
                    step = std::array::from_fn(|lane| end[lane] - start[lane]);
                }
            }
            let previous = chain.carry.last().copied().unwrap_or([0.0; 3]);
            chain
                .carry
                .push(std::array::from_fn(|lane| previous[lane] + step[lane]));
        }
        Ok(chain)
    }

    fn travel_channel<'a, 'b>(&self, clip: &'b Animation<'a>) -> Option<&'b Channel<'a>> {
        let name = self.travel_track.as_deref()?;
        let track = clip.tracks.iter().find(|t| t.name_bytes() == name)?;
        track
            .channels
            .iter()
            .filter_map(position_channel)
            .find(|channel| channel.keys.len() >= 2)
    }

    /// The chain's total play length; never zero, so [`MotionChain::locate`]
    /// can take a remainder.
    pub fn play_length(&self) -> f32 {
        let total: f32 = self.lengths.iter().sum();
        if total == 0.0 { 1.0 } else { total }
    }
    pub fn clips(&self) -> usize {
        self.lengths.len()
    }
    pub fn is_chain(&self) -> bool {
        self.lengths.len() > 1
    }
    /// The track carrying travel, by name, or `None` when nothing in the chain
    /// travels far enough to be one.
    pub fn travel_track(&self) -> Option<&[u8]> {
        self.travel_track.as_deref()
    }
    /// How far the root has travelled by the time clip `index` starts.
    pub fn travel_before(&self, index: usize) -> [f32; 3] {
        let last = self.carry.len().saturating_sub(1);
        self.carry.get(index.min(last)).copied().unwrap_or([0.0; 3])
    }
    /// Which clip is playing at `t`, and the frame within it.
    ///
    /// Returns the clip's index, not the clip. A negative `t` addresses clip 0:
    /// a blend's counter starts there, and taking a remainder of a negative
    /// counter would wrap it to the chain's *end*.
    pub fn locate(&self, t: f32) -> (usize, f32) {
        if self.lengths.is_empty() {
            return (0, 0.0);
        }
        if t < 0.0 || !t.is_finite() {
            return (0, t);
        }
        let mut remaining = t % self.play_length();
        let last = self.lengths.len() - 1;
        for (index, span) in self.lengths.iter().copied().enumerate() {
            if remaining < span || index == last {
                return (index, remaining.min(span));
            }
            remaining -= span;
        }
        (0, 0.0)
    }
}
