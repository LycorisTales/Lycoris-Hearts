use lycoris_assets::animation::Scratch;
use lycoris_assets::motion::{
    AnimationKind, BATTLE_GROUP_STRIDE, EZ_MOTION_BATTLE, EZ_MOTION_FIELD, EzProcessor,
    FIELD_GROUP_STRIDE, MotionChain, TRAVEL_THRESHOLD, animation_member, animation_path,
    describe_motion, ez_motion, group_name, group_stride, kind_for_motion_type, motion_index,
    motion_name, motion_real_id, quaternion_angle, split_motion,
};
use lycoris_formats::fas::{Animation, HFAS_VERSION, Limits, parse};
use std::io;

fn invalid(message: &str) -> io::Error {
    io::Error::other(message.to_string())
}

// ---------------------------------------------------------------------------
// The packed set id and the motion split
// ---------------------------------------------------------------------------

#[test]
fn the_packed_set_id_addresses_a_package_the_way_the_engine_does() {
    assert_eq!(animation_member(2), 4);
    // The worked example animation-blending.md section 10c names: Yevgeni's
    // model 1372, the event set, entry 1, animation index 2 -> `1372#5.1/4`.
    assert_eq!(
        animation_path(1372, (5 << 10) | 1, 2),
        "1372#5.1/4",
        "the gesture clip the 801/3 case study plays"
    );
    assert_eq!(animation_path(1372, (5 << 10) | 1, 1), "1372#5.1/2");
    assert_eq!(AnimationKind::from_id(5), Some(AnimationKind::Event));
    assert_eq!(AnimationKind::from_id(6), None, "kind 6 is not named");

    assert_eq!(kind_for_motion_type(1), Some(AnimationKind::FieldBasic));
    assert_eq!(kind_for_motion_type(2), Some(AnimationKind::BattleBasic));
    assert_eq!(kind_for_motion_type(3), Some(AnimationKind::Event));
    assert_eq!(kind_for_motion_type(0), None, "motion type 0 loads no set");
}

#[test]
fn the_two_processors_strides_are_thirty_and_fifty() {
    assert_eq!(FIELD_GROUP_STRIDE, 30);

    assert_eq!(BATTLE_GROUP_STRIDE, 50);
    assert_eq!(group_stride(AnimationKind::FieldBasic), Some(30));
    assert_eq!(group_stride(AnimationKind::FieldSub), Some(30));
    assert_eq!(group_stride(AnimationKind::BattleBasic), Some(50));
    assert_eq!(group_stride(AnimationKind::BattleSub), Some(50));
    assert_eq!(
        group_stride(AnimationKind::Event),
        None,
        "the event branch at 0x00458EF0 passes the index through"
    );
    // motion 2 (move start) in group 1 (run) is index 32, i.e. Kods slot 64.
    assert_eq!(motion_real_id(AnimationKind::FieldBasic, 2, 1), 32);
    assert_eq!(motion_real_id(AnimationKind::BattleBasic, 2, 3), 152);
    assert_eq!(motion_real_id(AnimationKind::Event, 7, 3), 7);
}

#[test]
fn a_kods_slot_splits_into_a_motion_and_a_variant_group() {
    assert_eq!(motion_index(0), Some(0));
    assert_eq!(motion_index(64), Some(32));
    assert_eq!(motion_index(7), None, "an odd slot is not a motion");
    assert_eq!(split_motion(AnimationKind::FieldBasic, 64), Some((2, 1)));
    assert_eq!(split_motion(AnimationKind::FieldBasic, 6), Some((3, 0)));
    assert_eq!(split_motion(AnimationKind::Event, 64), Some((32, 0)));
    assert_eq!(split_motion(AnimationKind::FieldBasic, 7), None);

    assert_eq!(motion_name(AnimationKind::FieldBasic, 6), Some("move 1"));
    assert_eq!(motion_name(AnimationKind::FieldBasic, 2), Some("idle"));
    assert_eq!(motion_name(AnimationKind::BattleBasic, 28), Some("magic"));
    assert_eq!(
        motion_name(AnimationKind::BattleBasic, 42),
        Some("fire jump")
    );
    assert_eq!(
        motion_name(AnimationKind::BattleBasic, 24),
        None,
        "entry 12 really is an empty string in the image"
    );
    assert_eq!(motion_name(AnimationKind::Event, 6), None);
    assert_eq!(group_name(AnimationKind::FieldBasic, 64), Some("run"));
    assert_eq!(group_name(AnimationKind::FieldSub, 64), None);
    assert_eq!(
        describe_motion(AnimationKind::FieldBasic, 64, Some(1)),
        "field basic 1: move start [run]"
    );
    assert_eq!(
        describe_motion(AnimationKind::FieldBasic, 6, None),
        "field basic: move 1",
        "group 0 is the default set and is not named"
    );
    assert_eq!(
        describe_motion(AnimationKind::Event, 7, None),
        "event slot 7"
    );
}

// ---------------------------------------------------------------------------
// Ez requests
// ---------------------------------------------------------------------------

#[test]
fn get_ez_motion_reads_the_two_overlay_tables() -> io::Result<()> {
    assert_eq!(EZ_MOTION_FIELD.len(), 17);
    assert_eq!(EZ_MOTION_FIELD[0], (0, 0));
    assert_eq!(EZ_MOTION_FIELD[4], (2, 1));
    assert_eq!(EZ_MOTION_FIELD[16], (2, 6));
    let walk = ez_motion(3).ok_or_else(|| invalid("request 3 is in the field table"))?;
    assert_eq!((walk.motion, walk.group), (2, 0));
    assert_eq!(walk.processor, EzProcessor::Field);
    let run = ez_motion(4).ok_or_else(|| invalid("request 4 is in the field table"))?;
    assert_eq!((run.motion, run.group), (2, 1));

    assert_eq!(
        motion_real_id(
            AnimationKind::FieldBasic,
            u32::from(run.motion),
            u32::from(run.group)
        ),
        32
    );

    assert_eq!(EZ_MOTION_BATTLE.len(), 10);
    assert_eq!(ez_motion(0x11), None);
    let wrapped = ez_motion(0x1E).ok_or_else(|| invalid("0x1E selects battle index 0"))?;
    assert_eq!(wrapped.processor, EzProcessor::Battle);
    assert_eq!((wrapped.motion, wrapped.group), EZ_MOTION_BATTLE[0]);
    assert_eq!(
        ez_motion(0x27).map(|row| (row.motion, row.group)),
        Some((0, 0))
    );
    assert_eq!(ez_motion(0x28), None);

    assert_eq!(ez_motion(0x42), None);
    assert_eq!(ez_motion(0xFF), None);
    Ok(())
}

// ---------------------------------------------------------------------------
// Clip chains
// ---------------------------------------------------------------------------

struct ChannelSpec {
    type_id: i16,
    key_count: i16,
    body: Vec<u8>,
}
impl ChannelSpec {
    fn bytes(&self) -> Vec<u8> {
        let mut record = vec![0u8; 0x10];
        record[0] = 1;
        record[1] = 1;
        record[4..6].copy_from_slice(&self.type_id.to_le_bytes());
        record[6..8].copy_from_slice(&self.key_count.to_le_bytes());
        record.extend_from_slice(&self.body);
        while !record.len().is_multiple_of(16) {
            record.push(0);
        }
        let size = record.len() as u32;
        record[8..12].copy_from_slice(&size.to_le_bytes());
        record
    }
}
struct TrackSpec {
    name: &'static str,
    channels: Vec<ChannelSpec>,
}
impl TrackSpec {
    fn bytes(&self) -> Vec<u8> {
        let mut record = vec![0u8; 0x20];
        let name = self.name.as_bytes();
        record[..name.len()].copy_from_slice(name);
        record[0x14..0x16].copy_from_slice(&(self.channels.len() as i16).to_le_bytes());
        for channel in &self.channels {
            record.extend_from_slice(&channel.bytes());
        }
        record
    }
}
fn package(duration: f32, tracks: &[TrackSpec]) -> Vec<u8> {
    let mut body = Vec::new();
    let mut offsets = Vec::new();
    for track in tracks {
        offsets.push((16 + body.len()) as u32);
        body.extend_from_slice(&track.bytes());
    }
    let mut header = vec![0u8; 0x20];
    header[0..4].copy_from_slice(&(offsets.len() as u32).to_le_bytes());
    header[4..8].copy_from_slice(&(offsets.len() as u32).to_le_bytes());
    header[8..12].copy_from_slice(&HFAS_VERSION.to_le_bytes());
    header[12..16].copy_from_slice(&duration.to_le_bytes());
    for offset in &offsets {
        header.extend_from_slice(&offset.to_le_bytes());
    }
    let mut out = Vec::new();
    let mut previous = 0u32;
    for (index, (magic, payload)) in [(*b"FAS\0", body), (*b"HFAS", header)].iter().enumerate() {
        let length = (payload.len() + 16) as u32;
        let next = if index == 1 { 0 } else { length };
        out.extend_from_slice(magic);
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&previous.to_le_bytes());
        out.extend_from_slice(&next.to_le_bytes());
        out.extend_from_slice(payload);
        previous = length;
    }
    out
}
fn decode(bytes: &[u8]) -> io::Result<Animation<'_>> {
    parse(bytes, 64, Limits::default())?.ok_or_else(|| invalid("package carries no HFAS"))
}
fn linear_key(value: [f32; 3], time: f32) -> Vec<u8> {
    [value[0], value[1], value[2], time]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect()
}
/// A clip whose `MoveBox` walks `travel` units along x by the play length and
/// whose `Bip01` sways two units.
///
/// Both channels carry a key past `duration`, which is what 15,248 of the
/// corpus's packages do and what makes the play length readable: under the
/// default repeat nibble the **last** key is never displayed, because the
/// quotient at `t == last` is exactly one whole cycle.
fn walk_clip(length: f32, travel: f32) -> Vec<u8> {
    let mut root = linear_key([0.0; 3], 0.0);
    root.extend_from_slice(&linear_key([travel, 0.0, 0.0], length));
    root.extend_from_slice(&linear_key([travel * 1.2, 0.0, 0.0], length + 10.0));
    let mut hip = linear_key([0.0; 3], 0.0);
    hip.extend_from_slice(&linear_key([2.0, 0.0, 0.0], length));
    hip.extend_from_slice(&linear_key([0.0; 3], length + 10.0));
    package(
        length,
        &[
            TrackSpec {
                name: "MoveBox",
                channels: vec![ChannelSpec {
                    type_id: 1,
                    key_count: 3,
                    body: root,
                }],
            },
            TrackSpec {
                name: "Bip01",
                channels: vec![ChannelSpec {
                    type_id: 1,
                    key_count: 3,
                    body: hip,
                }],
            },
        ],
    )
}

#[test]
fn a_chain_carries_the_finished_clips_travel_forward() -> io::Result<()> {
    let first = walk_clip(30.0, 70.0);
    let second = walk_clip(40.0, 90.0);
    let clips = [decode(&first)?, decode(&second)?];
    let chain = MotionChain::build(&clips, &mut Scratch::new())?;
    // Only the root-motion track may be carried: `Bip01`'s two units is a
    // weight shift that reverses on the next clip, and accumulating it would
    // walk the character sideways for ever. The 10.0-unit threshold is a
    // reading of shipped data, not an engine rule: it sits between `Bip01`'s
    // sway and a walk's travel, which is what makes it undelicate rather than
    // derived.
    assert!(4.0 < TRAVEL_THRESHOLD && TRAVEL_THRESHOLD < 70.0f32.min(chain.play_length()));
    assert_eq!(chain.travel_track(), Some(b"MoveBox".as_slice()));
    assert!(chain.is_chain());
    assert_eq!(chain.clips(), 2);
    assert_eq!(chain.play_length(), 70.0);
    // Each clip restarts its root translation at zero, so the chain must carry.
    assert_eq!(chain.travel_before(0), [0.0; 3]);
    assert_eq!(chain.travel_before(1), [70.0, 0.0, 0.0]);
    assert_eq!(chain.travel_before(2), [160.0, 0.0, 0.0]);
    assert_eq!(
        chain.travel_before(9),
        [160.0, 0.0, 0.0],
        "past the end the carry saturates"
    );
    // locate splits the chain clock into (clip, frame within it).
    assert_eq!(chain.locate(0.0), (0, 0.0));
    assert_eq!(chain.locate(29.0), (0, 29.0));
    assert_eq!(chain.locate(30.0), (1, 0.0));
    assert_eq!(chain.locate(69.0), (1, 39.0));
    assert_eq!(chain.locate(70.0), (0, 0.0), "the cycle wraps");
    // A negative counter addresses clip 0: a blend's counter starts there, and
    // a remainder would wrap it to the chain's end instead.
    assert_eq!(chain.locate(-10.0), (0, -10.0));
    Ok(())
}

#[test]
fn a_clip_that_travels_nothing_has_no_travel_track() -> io::Result<()> {
    let still = walk_clip(30.0, 3.0);
    let clips = [decode(&still)?];
    let chain = MotionChain::build(&clips, &mut Scratch::new())?;
    assert_eq!(
        chain.travel_track(),
        None,
        "3 units is below the threshold, so nothing is carried"
    );
    assert_eq!(chain.travel_before(1), [0.0; 3]);
    assert!(!chain.is_chain());
    Ok(())
}

#[test]
fn the_pose_match_angle_ignores_quaternion_sign() {
    let identity = [0.0f32, 0.0, 0.0, 1.0];
    let negated = [0.0f32, 0.0, 0.0, -1.0];
    assert!(quaternion_angle(identity, negated) < 1e-3);
    let ninety = [
        std::f32::consts::FRAC_1_SQRT_2,
        0.0,
        0.0,
        std::f32::consts::FRAC_1_SQRT_2,
    ];
    let angle = quaternion_angle(identity, ninety);
    assert!((angle - 90.0).abs() < 1e-3, "got {angle}");
}
