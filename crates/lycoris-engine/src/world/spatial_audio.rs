use super::{
    EventAssets, World,
    audio::{AudioRequestKind, SpatialVolume},
};
use crate::{
    commands::DecodedCommand,
    dynamics::{inverse_rotate, transform_point},
    movement::connect::{CaptureTarget, native_name},
};
use std::io;

fn footstep_token(actor: crate::actors::ActorId, lane: u8) -> u64 {
    // Disjoint from script request serials; each stored node has its own
    // identity even when several automatic sounds occur between commands.
    (1u64 << 63)
        | (u64::from(actor.generation) << 12)
        | (u64::from(actor.index) << 2)
        | u64::from(lane)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Source {
    map: u32,
    actor: Option<crate::actors::ActorId>,
    name: [u8; 16],
    /// A null selector means the character's root, unlike a search for "".
    root: bool,
    key: u32,
    volume: SpatialVolume,
    expires: u64,
    /// A Surround page voice (an enhancement): aimed from the camera by
    /// `World::voice_pan`, not by the SE listener's distance curve.
    voice: bool,
}

/// The sound listener's character capture behind listener modes 1..3, and
/// mode 4 with argument 0x40 (character object, map object and camera
/// listeners).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct ListenerCapture {
    target: CaptureTarget,
    /// The node name, copied to 15 bytes; all zero selects the character root.
    name: [u8; 16],
    /// Remaining life as f32 bits: the capture stops refreshing once it is spent.
    life: u32,
    /// Set when argument 0x40 is clear: the life never counts down.
    indefinite: bool,
}

/// The listener pose before any capture: origin, identity posture.
const UNIT_POSE: [u32; 7] = [0, 0, 0, 0, 0, 0, 0x3f80_0000];

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct State {
    // 1/2: character, 3: map object, 4: camera, 5: direct.
    listener: u8,
    direct: [u32; 3],
    offset: u32,
    radius: u32,
    sources: Vec<Option<Source>>,
    capture: Option<ListenerCapture>,
    /// The captured listener position xyz and posture quaternion xyzw (f32
    /// bits) that the sound run hands the sound manager.
    pose: [u32; 7],
}
impl Default for State {
    fn default() -> Self {
        Self {
            // The sound system reset selects the camera listener (-1) before
            // any event script runs, so combat's direct sound-effect calls
            // already have the camera listener.
            listener: 4,
            direct: [0; 3],

            offset: 500f32.to_bits(),
            radius: 1000f32.to_bits(),
            sources: Vec::new(),
            capture: None,
            pose: UNIT_POSE,
        }
    }
}
impl State {
    pub(crate) fn retained_bytes(&self) -> usize {
        self.sources.capacity() * std::mem::size_of::<Option<Source>>()
    }
    pub fn stop(&mut self, key: u32, mask: u32, fade: u32, tick: u64) {
        for source in &mut self.sources {
            if let Some(s) = source.as_mut() {
                if s.key & mask == key {
                    s.expires = tick.saturating_add(u64::from(fade));
                }
            }
        }
    }
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        if self == &Self::default() {
            return;
        }
        word(self.listener as u32);
        for v in self.direct {
            word(v);
        }
        word(self.offset);
        word(self.radius);
        if self.capture.is_some() || self.pose != UNIT_POSE {
            word(0x4c53_544e);
            if let Some(capture) = self.capture {
                word(match capture.target {
                    CaptureTarget::Character { number, variant } => {
                        u32::from(number) | (u32::from(variant) << 16)
                    }
                    CaptureTarget::Map => 0x4d41_5000,
                    CaptureTarget::Camera => 0x4341_4d00,
                });
                for b in capture.name.chunks_exact(4) {
                    word(u32::from_le_bytes(b.try_into().unwrap()));
                }
                word(capture.life);
                word(u32::from(capture.indefinite));
            }
            for v in self.pose {
                word(v);
            }
        }
        word(self.sources.len() as u32);
        for entry in &self.sources {
            let Some(s) = entry else {
                word(0);
                continue;
            };
            word(1);
            word(s.map);
            if let Some(actor) = s.actor {
                word(0x464f_4f54);
                word(u32::from(actor.index));
                word(actor.generation);
            }
            word(s.key);
            if s.root {
                word(0x524f_4f54);
            }
            word(s.expires as u32);
            word((s.expires >> 32) as u32);
            word(s.volume.token as u32);
            word((s.volume.token >> 32) as u32);
            if s.voice {
                word(0x564f_4943);
            }
            word(s.volume.left as u32);
            word(s.volume.right as u32);
            if s.volume.reverb != 0 {
                word(0x5256_4552);
                word(u32::from(s.volume.reverb));
            }
            for b in s.name.chunks_exact(4) {
                word(u32::from_le_bytes(b.try_into().unwrap()));
            }
        }
    }
}

pub fn stereo_volume(
    token: u64,
    mut relative: [f32; 3],
    offset: f32,
    radius: f32,
    speakers: [f32; 4],
) -> io::Result<SpatialVolume> {
    use crate::fall_control::ee;
    const TAU: f32 = f32::from_bits(0x40c9_0fdb);
    // The 3D volume: sub.s of the manager's offset.
    relative[2] = ee::sub(relative[2], offset);
    // The VU0 (x*x + y*y) + z*z, max.s 1.0.
    let distance_squared = ee::max(
        ee::length2([relative[0], relative[1], relative[2], 0.0]),
        1.0,
    );
    // 127 * radius^2 div.s by it, min.s 127, then mul.s by 129.
    let width = ee::div(ee::mul(127.0, ee::mul(radius, radius)), distance_squared);
    let width = if ee::lt(127.0, width) { 127.0 } else { width };
    let width = ee::mul(width, 129.0);
    // Normalize, clear Y, normalize twice more, then atan2f (z, x),
    // add.s 2pi when negative.
    let normalize3 = |v: [f32; 3]| {
        let inverse = ee::rsqrt(1.0, ee::length2([v[0], v[1], v[2], 0.0]));
        v.map(|lane| ee::mul(lane, inverse))
    };
    let mut direction = normalize3(relative);
    direction[1] = 0.0;
    let direction = normalize3(normalize3(direction));
    let mut angle = super::fall_ground::atan2f(direction[2], direction[0]);
    if ee::lt(angle, 0.0) {
        angle = ee::add(angle, TAU);
    }
    // The sound manager's four speaker angles, kept equal to the
    // config's speaker angles.
    let sectors = speakers;
    let outputs = [
        [0x3fc90fdb, 0],
        [0x40490fdb, 0x4028ab2b],
        [0x4028ab2b, 0x4004ec9d],
        [0x4004ec9d, 0x3fc90fdb],
    ];
    let mut theta = 0.0;
    for i in 0..4 {
        let start = sectors[i];
        let end = sectors[(i + 1) % 4];
        // (span, along) as each arm forms them.
        let found = if ee::le(start, end) {
            (!ee::lt(angle, start) && ee::lt(angle, end))
                .then(|| (ee::sub(end, start), ee::sub(angle, start)))
        } else if !ee::lt(angle, start) {
            Some((ee::add(ee::sub(TAU, start), end), ee::sub(angle, start)))
        } else if ee::lt(angle, end) {
            Some((
                ee::add(ee::sub(TAU, start), end),
                ee::sub(ee::add(TAU, angle), start),
            ))
        } else {
            None
        };
        if let Some((span, along)) = found {
            // out0 + (along * (out1 - out0)) / span.
            let pair = outputs[i].map(f32::from_bits);
            theta = ee::add(
                pair[0],
                ee::div(ee::mul(along, ee::sub(pair[1], pair[0])), span),
            );
            break;
        }
    }
    // The precise sincos.
    let [mut left, mut right] = crate::head_look::precious_sincos(theta)?;
    if left < 0.0 && right < f32::from_bits(0x3f34fdf4) {
        left = -left;
        right = -right;
    }
    // mul.s by the width, min.s 16383, max.s -16383, cvt.w.s.
    let pan = |lane: f32| {
        let value = ee::mul(lane, width);
        let value = if ee::lt(16383.0, value) {
            16383.0
        } else {
            value
        };
        let value = if ee::lt(value, -16383.0) {
            -16383.0
        } else {
            value
        };
        ee::cvt_w_s(value) as i16
    };
    Ok(SpatialVolume {
        token,
        left: pan(left),
        right: pan(right),
        reverb: 0,
    })
}
/// The reverb send byte from the signed room-table curve over distance.
pub fn native_reverb_send(mut relative: [f32; 3], offset: f32, curve: [i16; 4]) -> io::Result<u8> {
    use crate::fall_control::ee;
    relative[2] = ee::sub(relative[2], offset);
    if relative.iter().any(|value| !value.is_finite()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "nonfinite bound sound position",
        ));
    }
    // VU0 (x*x + y*y) + z*z, max.s 1.0, sqrt.s.
    let distance = ee::sqrt(ee::max(
        ee::length2([relative[0], relative[1], relative[2], 0.0]),
        1.0,
    ));
    // The curve's low, high, near and far values.
    let [low, high, near, far] = curve.map(f32::from);
    let send = if ee::lt(distance, near) {
        low
    } else if !ee::le(distance, far) {
        high
    } else {
        // low + (high - low) * ((d - near) / (far - near)),
        // div.s first (Fmax for a zero span), then min.s 126 and max.s 1;
        // only this arm is clamped.
        let along = ee::div(ee::sub(distance, near), ee::sub(far, near));
        let send = ee::add(low, ee::mul(ee::sub(high, low), along));
        let send = if ee::lt(126.0, send) { 126.0 } else { send };
        if ee::lt(send, 1.0) { 1.0 } else { send }
    };
    // cvt.w.s, through `sub.s 2^31` and the sign bit at or past 2^31, then
    // the low byte with bit 7 set.
    let word = if ee::le(2_147_483_648.0, send) {
        ee::cvt_w_s(ee::sub(send, 2_147_483_648.0)) as u32 | 0x8000_0000
    } else {
        ee::cvt_w_s(send) as u32
    };
    Ok(word as u8 | 0x80)
}
impl World {
    pub(super) fn position_sound_volume(
        &self,
        source: [f32; 3],
        token: u64,
    ) -> io::Result<Option<SpatialVolume>> {
        let state = &self.audio.spatial;
        let relative = match state.listener {
            4 if state.capture.is_none() => {
                let Some(frame) = self.camera_system.frame.as_ref() else {
                    return Ok(None);
                };
                transform_point(&inverse_rotate(&frame.world), source)
            }
            5 => std::array::from_fn(|i| source[i] - f32::from_bits(state.direct[i])),
            // The last pose the sound run captured.
            1..=4 => {
                let pose = state.pose.map(f32::from_bits);
                let listener = crate::dynamics::quaternion_rows(
                    [pose[3], pose[4], pose[5], pose[6]],
                    [pose[0], pose[1], pose[2]],
                );
                transform_point(&inverse_rotate(&listener), source)
            }
            _ => return Ok(None),
        };
        let speakers = self
            .session_seed
            .as_ref()
            .and_then(|seed| seed.state.config.speaker_angles())
            .unwrap_or(crate::game_state::DEFAULT_SPEAKER_ANGLES);
        let mut volume = stereo_volume(
            token,
            relative,
            f32::from_bits(state.offset),
            f32::from_bits(state.radius),
            speakers,
        )?;
        if let Some(curve) = self
            .audio
            .native_bgm
            .as_ref()
            .and_then(|owner| owner.sound_distance_curve())
        {
            volume.reverb = native_reverb_send(relative, f32::from_bits(state.offset), curve)?;
        }
        Ok(Some(volume))
    }

    fn character_sound_node(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: crate::actors::ActorId,
        name: Option<&[u8; 16]>,
    ) -> io::Result<Option<(usize, usize, crate::dynamics::Matrix)>> {
        if let Some(name) = name {
            return self.actor_node_index(assets, actor, name);
        }
        // The shared attach graph poses under the handler's matrix (slope too).
        let Some(root) = self.actors.get(actor).map(|owner| owner.world_matrix()) else {
            return Ok(None);
        };
        let Some(graph) = self.attach_graph(assets, actor)? else {
            return Ok(None);
        };
        let node = self.attach_graphs[graph]
            .skeleton
            .as_ref()
            .and_then(|skeleton| {
                (0..self.attach_graphs[graph].names.len())
                    .find(|index| skeleton.parent(*index).is_none())
            });
        Ok(node.map(|node| (graph, node, root)))
    }

    fn character_sound_volume(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: crate::actors::ActorId,
        name: Option<&[u8; 16]>,
        token: u64,
    ) -> io::Result<Option<SpatialVolume>> {
        let resolved = self.character_sound_node(assets, actor, name)?;
        let Some((graph, node, root)) = resolved else {
            return Ok(None);
        };
        self.pose_attach_graph(graph, root)?;
        let Some(skeleton) = self.attach_graphs[graph].skeleton.as_mut() else {
            return Ok(None);
        };
        let source = transform_point(&skeleton.render_world(node), [0.; 3]);
        let Some(owner) = self.actors.get(actor) else {
            return Ok(None);
        };
        // Sound effects on a hierarchy object test its hidden hierarchy flags.
        let mut hidden = !owner.render.drawn(owner.data_attached);
        let mut ancestor = Some(node as u32);
        while let Some(node) = ancestor {
            hidden |= owner
                .animation
                .applied
                .object_fields(node as usize)
                .and_then(|fields| fields.visibility_200)
                .is_some_and(|value| value < 0.5);
            ancestor = skeleton.parent(node as usize);
        }
        let Some(mut volume) = self.position_sound_volume(source, token)? else {
            return Ok(None);
        };
        if hidden {
            volume.left = 0;
            volume.right = 0;
            volume.reverb = self
                .audio
                .native_bgm
                .as_ref()
                .and_then(|owner| owner.sound_bound_reverb())
                .unwrap_or(0);
        } else if let Some(owner) = self.audio.native_bgm.as_mut() {
            owner.set_sound_bound_reverb(volume.reverb);
        }
        Ok(Some(volume))
    }

    /// Ground-class SE bound to a foot node, or with `None` to the
    /// character's root (landing, water entry).
    pub(super) fn bind_footstep_sound(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: crate::actors::ActorId,
        node: Option<[u8; 16]>,
        lane: u8,
        key: u32,
    ) -> io::Result<Option<SpatialVolume>> {
        let Some(map) = self.map.data_map() else {
            return Ok(None);
        };
        let root = node.is_none();
        let name = node.unwrap_or([0; 16]);
        let slot = self.audio.spatial.sources.iter().position(|entry| {
            entry.is_some_and(|s| {
                s.actor == Some(actor) && s.root == root && s.name == name && s.key == key
            })
        });
        let token = footstep_token(actor, lane) | (u64::from(root) << 62);
        let Some(volume) = self.character_sound_volume(assets, actor, node.as_ref(), token)? else {
            return Ok(None);
        };
        let source = Source {
            map,
            actor: Some(actor),
            name,
            root,
            key,
            volume,
            expires: u64::MAX,
            voice: false,
        };
        if let Some(index) =
            slot.or_else(|| self.audio.spatial.sources.iter().position(Option::is_none))
        {
            self.audio.spatial.sources[index] = Some(source);
        } else {
            if self.audio.spatial.sources.len() >= crate::native_sound::SE_ADMIN_ROWS {
                return Ok(None);
            }
            self.audio.spatial.sources.push(Some(source));
        }
        Ok(Some(volume))
    }

    /// Event command 0x79. Every operand is read before any state changes; a
    /// short command returns `false` for the caller's diagnosis.
    pub(super) fn spatial_listener_command(
        &mut self,
        command: &DecodedCommand,
        values: Option<&crate::interpreter::ScriptValueAccess<'_>>,
    ) -> io::Result<bool> {
        if command.opcode != 0x79 {
            return Ok(false);
        }
        let argument = command.argument;
        let mode = argument & 7;
        let defaults = values.map(|values| values.character_context().0);
        let mut at = 0usize;
        // Mode 1 resolves the script slot's character number and variant,
        // mode 2 word 0, both through the abstract character number lookup.
        let character = match mode {
            1 => {
                let (number, variant) =
                    defaults.map_or(self.slot_defaults, |d| (d.character, d.variant));
                Some(self.resolve_script_character_in(
                    values,
                    u32::from(number),
                    u32::from(variant),
                )?)
            }
            2 => {
                let Some(&word) = command.operands.first() else {
                    return Ok(false);
                };
                at = 1;
                Some(self.resolve_script_character_in(
                    values,
                    word & 0xffff,
                    (word >> 16) & 0xff,
                )?)
            }
            _ => None,
        };
        // An inline name, or the default object name when the script slot's
        // status bit 7 is set; otherwise none.
        let name = match (argument >> 3) & 3 {
            1 => {
                let Some(words) = command.operands.get(at..at + 4) else {
                    return Ok(false);
                };
                at += 4;
                let mut name = [0u8; 16];
                for (bytes, word) in name.chunks_exact_mut(4).zip(words) {
                    bytes.copy_from_slice(&word.to_le_bytes());
                }
                name
            }
            2 => defaults
                .filter(|d| d.status & 0x80 != 0)
                .map_or([0; 16], |d| d.object_name),
            _ => [0; 16],
        };
        let direct = if mode == 5 {
            let Some(words) = command.operands.get(at..at + 3) else {
                return Ok(false);
            };
            at += 3;
            Some([words[0], words[1], words[2]])
        } else {
            None
        };
        let offset = if argument & 0x20 != 0 {
            let Some(words) = command.operands.get(at..at + 2) else {
                return Ok(false);
            };
            Some((words[0], words[1]))
        } else {
            None
        };
        // Argument 0x40 passes +1.0 (a one-frame capture), otherwise -1.0
        // (life 1.0 with the no-countdown bit).
        let indefinite = argument & 0x40 == 0;
        let target = match (mode, character) {
            (1 | 2, Some((number, variant))) => Some(CaptureTarget::Character {
                number: number as u16,
                variant: variant as u16,
            }),
            (3, _) => Some(CaptureTarget::Map),
            (4, _) if !indefinite => Some(CaptureTarget::Camera),
            _ => None,
        };
        if let Some(target) = target {
            // Until the next Run captures, the manager keeps its last pose.
            let pose = self.listener_pose();
            let state = &mut self.audio.spatial;
            state.pose = pose;
            state.capture = Some(ListenerCapture {
                target,
                name: native_name(name),
                life: 1f32.to_bits(),
                indefinite,
            });
            state.listener = mode;
        } else if mode == 4 {
            // An indefinite camera capture is the live camera listener.
            self.audio.spatial.capture = None;
            self.audio.spatial.listener = 4;
        } else if let Some(direct) = direct {
            self.audio.spatial.capture = None;
            self.audio.spatial.direct = direct;
            self.audio.spatial.listener = 5;
        }
        // Modes 0, 6 and 7 make no listener call but still reach the
        // offset/radius store.
        if let Some((offset, radius)) = offset {
            self.audio.spatial.offset = offset;
            self.audio.spatial.radius = radius;
        }
        Ok(true)
    }

    /// The listener pose the sound manager holds right now.
    fn listener_pose(&self) -> [u32; 7] {
        let state = &self.audio.spatial;
        match state.listener {
            4 if state.capture.is_none() => self
                .camera_system
                .frame
                .as_ref()
                .map_or(state.pose, |frame| matrix_pose(&frame.world)),
            5 => {
                let mut pose = UNIT_POSE;
                pose[..3].copy_from_slice(&state.direct);
                pose
            }
            _ => state.pose,
        }
    }

    /// The listener capture runs every frame and hands its position and posture
    /// to the sound manager.
    pub(crate) fn capture_sound_listener(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<()> {
        let Some(mut capture) = self.audio.spatial.capture else {
            return Ok(());
        };
        // A spent capture keeps the last pose.
        if f32::from_bits(capture.life) <= 0.0 {
            return Ok(());
        }
        let matrix = match capture.target {
            CaptureTarget::Camera => match self.camera_system.frame.as_ref() {
                Some(frame) => Some(frame.world),
                None => return Ok(()),
            },
            target => self
                .movement_connect_target(assets, Some(target), &capture.name)?
                .map(|sample| sample.matrix),
        };
        // A failed capture captures the unit matrix.
        self.audio.spatial.pose = matrix_pose(&matrix.unwrap_or(crate::dynamics::IDENTITY));
        // Only a one-frame capture counts down.
        if !capture.indefinite {
            let sync = self.frame_sync();
            capture.life = (f32::from_bits(capture.life) - sync).to_bits();
        }
        self.audio.spatial.capture = Some(capture);
        Ok(())
    }
    fn background_sound_volume(
        &mut self,
        assets: &mut dyn EventAssets,
        map: u32,
        name: &[u8; 16],
        token: u64,
    ) -> io::Result<Option<SpatialVolume>> {
        let Some(node) = assets.background_node_matrix(
            map,
            name,
            self.map.animation.evaluated_frame(),
            self.map.background_phase()?,
            &self.map.object_animation.frames,
            &mut self.map.background_pose,
        )?
        else {
            return Ok(None);
        };
        let source = transform_point(&node, [0.0; 3]);
        let Some(mut volume) = self.position_sound_volume(source, token)? else {
            return Ok(None);
        };

        if self.map.visibility.display(0) == Some(false)
            || self.background_sound_object_hidden(assets, map, name)?
        {
            volume.left = 0;
            volume.right = 0;
            volume.reverb = self
                .audio
                .native_bgm
                .as_ref()
                .and_then(|owner| owner.sound_bound_reverb())
                .unwrap_or(0);
        } else if let Some(owner) = self.audio.native_bgm.as_mut() {
            owner.set_sound_bound_reverb(volume.reverb);
        }
        Ok(Some(volume))
    }
    /// A bound sound's object hidden by its no-render bit, its LOD bit or its
    /// bit 0x40 (the 0x49 test the sound start and the per-frame update make).
    fn background_sound_object_hidden(
        &self,
        assets: &mut dyn EventAssets,
        map: u32,
        name: &[u8; 16],
    ) -> io::Result<bool> {
        let (tree, slot0) = match self.slot0_tree_for_reading(assets)? {
            Some((tree_map, tree)) if tree_map == map => (Some(tree), true),
            _ => (assets.background_visibility_tree(map)?, false),
        };
        let Some(tree) = tree else {
            return Ok(false);
        };
        let Some(node) = tree.find(name) else {
            return Ok(false);
        };
        if self.lod_member_hidden(map, &tree, node) {
            return Ok(true);
        }
        let object = &tree.objects()[node as usize];
        if self
            .map
            .visibility
            .object_no_render(0, object.name(), object.category, object.node_type)
        {
            return Ok(true);
        }
        let empty = crate::background::ObjectVisibility::default();
        let state = if slot0 {
            &self.map.object_visibility
        } else {
            &empty
        };
        // An ungated object reads only its rate and its last write.
        let inputs = if tree.needs_inputs(node) {
            self.visibility_inputs(assets, map)?
        } else {
            let mut inputs = crate::background::VisibilityInputs::default();
            if let Some(rate) = self.object_rate(map, node) {
                inputs.rates.resize(node as usize + 1, None);
                inputs.rates[node as usize] = Some(rate);
            }
            inputs
        };
        tree.hidden_40(node, false, &inputs, state, map)
    }
    pub(super) fn bind_background_sound(
        &mut self,
        assets: &mut dyn EventAssets,
        command: &DecodedCommand,
        kind: &mut AudioRequestKind,
        values: Option<&crate::interpreter::ScriptValueAccess<'_>>,
    ) -> io::Result<bool> {
        let AudioRequestKind::SePlay {
            packed, spatial, ..
        } = kind
        else {
            return Ok(true);
        };
        if command.argument >> 6 != 2 {
            return Ok(true);
        }
        let native = self
            .audio
            .native_bgm
            .as_ref()
            .is_some_and(|owner| owner.has_native_sound());
        let name = match (command.argument >> 1) & 3 {
            1 => sound_inline_name(command, 3)?,
            2 if native => values
                .and_then(|values| {
                    let defaults = values.character_context().0;
                    (defaults.status & 0x80 != 0).then_some(defaults.object_name)
                })
                .unwrap_or_else(background_root_name),
            _ if native => background_root_name(),
            _ => return Ok(true),
        };
        let Some(map) = self.map.data_map() else {
            return Ok(false);
        };
        let token = self.audio.requests_seen;
        if assets
            .background_node_matrix(
                map,
                &name,
                self.map.animation.evaluated_frame(),
                self.map.background_phase()?,
                &self.map.object_animation.frames,
                &mut self.map.background_pose,
            )?
            .is_none()
        {
            self.note_once_dynamic(format!("session.audio.missing_node:{map}:{name:?}"),"session.audio.missing_node",
                format!("Command75 background source {:?} is absent on map {map}; native search name refuses the play",String::from_utf8_lossy(&name)),Some(0x75));
            return Ok(false);
        }
        if let Some(volume) = self.background_sound_volume(assets, map, &name, token)? {
            *spatial = Some(volume);
            // Reuse the same emitter's binding: all instances share its live position.
            let slot = self
                .audio
                .spatial
                .sources
                .iter()
                .position(|s| {
                    s.is_some_and(|s| {
                        s.actor.is_none() && s.map == map && s.name == name && s.key == *packed
                    })
                })
                .or_else(|| self.audio.spatial.sources.iter().position(Option::is_none));
            if let Some(slot) = slot {
                if let Some(old) = self.audio.spatial.sources[slot] {
                    spatial.as_mut().unwrap().token = old.volume.token;
                }
                self.audio.spatial.sources[slot] = Some(Source {
                    map,
                    actor: None,
                    name,
                    root: false,
                    key: *packed,
                    volume: spatial.unwrap(),
                    expires: u64::MAX,
                    voice: false,
                });
            } else {
                if native && self.audio.spatial.sources.len() >= crate::native_sound::SE_ADMIN_ROWS
                {
                    return Ok(false);
                }
                self.audio.spatial.sources.push(Some(Source {
                    map,
                    actor: None,
                    name,
                    root: false,
                    key: *packed,
                    volume: spatial.unwrap(),
                    expires: u64::MAX,
                    voice: false,
                }));
            }
        } else if native {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "bound sound has no listener pose",
            ));
        }
        Ok(true)
    }
    pub fn update_spatial_audio(&mut self, assets: &mut dyn EventAssets) -> io::Result<()> {
        self.capture_sound_listener(assets)?;
        self.update_spatial_sources(assets)
    }

    pub(crate) fn update_spatial_sources(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<()> {
        for i in 0..self.audio.spatial.sources.len() {
            let Some(source) = self.audio.spatial.sources[i] else {
                continue;
            };
            let native = self
                .audio
                .native_bgm
                .as_ref()
                .filter(|owner| owner.has_native_sound());
            let still_live = native.is_none_or(|owner| owner.has_sound_source(source.volume.token));
            if (!still_live || (native.is_none() && self.tick >= source.expires))
                || self.map.data_map() != Some(source.map)
                || source.actor.is_some_and(|id| self.actors.get(id).is_none())
            {
                self.audio.spatial.sources[i] = None;
                continue;
            }
            let volume = match source.actor {
                Some(actor) if source.voice => {
                    let Some(listener) = self.voice_listener() else {
                        // Left Surround: the line keeps its last direction.
                        self.audio.spatial.sources[i] = None;
                        continue;
                    };
                    self.voice_pan(&listener, actor, source.volume.token)
                }
                Some(actor) => self.character_sound_volume(
                    assets,
                    actor,
                    (!source.root).then_some(&source.name),
                    source.volume.token,
                )?,
                None => self.background_sound_volume(
                    assets,
                    source.map,
                    &source.name,
                    source.volume.token,
                )?,
            };
            if let Some(volume) = volume {
                if volume != source.volume {
                    self.audio.spatial.sources[i].as_mut().unwrap().volume = volume;
                    self.push_audio_request(AudioRequestKind::SeSpatial(volume));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/spatial_audio/tests.rs"]
mod tests;

impl World {
    /// Dolby Surround only, an enhancement: each speaker row's direction from
    /// the camera, for its page voices. The camera itself is the listener (not
    /// the SE listener 500 units ahead), so a speaker in frame is always in
    /// front; distance never lowers the voice, only the direction pans it
    /// between the configured speakers. Other modes keep the centred voices.
    pub(super) fn voice_speaker_pans(&self) -> Vec<Option<SpatialVolume>> {
        let Some(listener) = self.voice_listener() else {
            return Vec::new();
        };
        self.talk
            .speakers
            .iter()
            .map(|entry| {
                let actor = self
                    .actors
                    .find(u32::from(entry.character), u32::from(entry.variant))?;
                self.voice_pan(&listener, actor, 0)
            })
            .collect()
    }

    /// The camera and speaker angles a Surround page voice is aimed with;
    /// `None` outside Surround, where every voice stays centred.
    fn voice_listener(&self) -> Option<(crate::dynamics::Matrix, [f32; 4])> {
        let seed = self.session_seed.as_ref()?;
        if seed.state.config.sound_output() != 2 {
            return None;
        }
        let frame = self.camera_system.frame.as_ref()?;
        let speakers = seed
            .state
            .config
            .speaker_angles()
            .unwrap_or(crate::game_state::DEFAULT_SPEAKER_ANGLES);
        Some((inverse_rotate(&frame.world), speakers))
    }

    fn voice_pan(
        &self,
        (camera, speakers): &(crate::dynamics::Matrix, [f32; 4]),
        actor: crate::actors::ActorId,
        token: u64,
    ) -> Option<SpatialVolume> {
        let position = transform_point(&self.actors.get(actor)?.world_matrix(), [0.0; 3]);
        let relative = transform_point(camera, position);
        stereo_volume(token, relative, 0.0, VOICE_PAN_RADIUS, *speakers).ok()
    }

    /// Surround page voices follow their speaker: each one this frame started
    /// is held as a spatial source that `update_spatial_audio` re-aims every
    /// frame while the line plays (the voice row keeps its token), through
    /// camera cuts and the speaker's own movement. The voice's token names
    /// its speaker row (`audio::voice_pan_token`).
    pub(super) fn bind_voice_pans(&mut self) {
        let native = self
            .audio
            .native_bgm
            .as_ref()
            .is_some_and(|owner| owner.has_native_sound());
        let Some(map) = self.map.data_map().filter(|_| native) else {
            return;
        };
        let started: Vec<(u32, SpatialVolume)> = self
            .audio_requests
            .iter()
            .filter(|record| record.tick == self.tick)
            .filter_map(|record| match record.kind {
                AudioRequestKind::Voice {
                    key,
                    spatial: Some(volume),
                    ..
                } => Some((key, volume)),
                _ => None,
            })
            .collect();
        for (key, volume) in started {
            let Some(row) = super::audio::voice_pan_row(volume.token) else {
                continue;
            };
            let Some(actor) = self.talk.speakers.get(row).and_then(|entry| {
                self.actors
                    .find(u32::from(entry.character), u32::from(entry.variant))
            }) else {
                continue;
            };
            // One voice channel: a new line replaces the last one's source.
            for source in &mut self.audio.spatial.sources {
                if source.is_some_and(|source| source.voice) {
                    *source = None;
                }
            }
            let source = Some(Source {
                map,
                actor: Some(actor),
                name: [0; 16],
                root: true,
                key,
                volume,
                expires: u64::MAX,
                voice: true,
            });
            if let Some(slot) = self.audio.spatial.sources.iter().position(Option::is_none) {
                self.audio.spatial.sources[slot] = source;
            } else if self.audio.spatial.sources.len() < crate::native_sound::SE_ADMIN_ROWS {
                self.audio.spatial.sources.push(source);
            }
        }
    }
}

/// Large enough that `stereo_volume`'s distance curve stays at full width.
const VOICE_PAN_RADIUS: f32 = 1.0e6;

impl World {
    /// Character sources use the actual selected hierarchy, including the null
    /// root path, before resolving a resident bank.
    pub(super) fn bind_character_sound(
        &mut self,
        assets: &mut dyn EventAssets,
        command: &DecodedCommand,
        kind: &mut AudioRequestKind,
        values: Option<&mut crate::interpreter::ScriptValueAccess<'_>>,
    ) -> io::Result<bool> {
        if !self
            .audio
            .native_bgm
            .as_ref()
            .is_some_and(|owner| owner.has_native_sound())
        {
            return self.bind_character_file_sound(command, kind, values);
        }
        let AudioRequestKind::SePlay {
            bank,
            id,
            packed,
            positional,
            spatial,
            ..
        } = kind
        else {
            return Ok(true);
        };
        if command.argument >> 6 != 1 {
            return Ok(true);
        }
        let (defaults, locals) = values
            .as_ref()
            .map(|values| {
                let (defaults, locals) = values.character_context();
                (defaults.clone(), locals.clone())
            })
            .unwrap_or_else(|| {
                (
                    crate::defaults::ScriptDefaults {
                        status: 0,
                        character: self.slot_defaults.0,
                        variant: self.slot_defaults.1,
                        object_name: [0; 16],
                    },
                    crate::event_values::ScriptValues {
                        local: [0; 10],
                        mode: 0,
                    },
                )
            });
        let explicit = command.argument & 1 != 0;
        let raw = if explicit {
            command.word(3)?
        } else {
            u32::from(defaults.character) | (u32::from(defaults.variant) << 16)
        };
        let (number, variant) = crate::abstraction::character(
            raw & 0xffff,
            (raw >> 16) & 255,
            &defaults,
            &locals,
            |number| self.resolve_inventory_character(number),
            |_| {
                Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "bound sound external character owner unavailable",
                ))
            },
        )?;
        // The character-class lookup resolves a surviving 99xx again.
        let Some(actor) = self.find_character(number, variant).filter(|id| {
            self.actors
                .get(*id)
                .is_some_and(|actor| actor.data_attached)
        }) else {
            return Ok(false);
        };
        let name = match (command.argument >> 1) & 3 {
            1 => Some(sound_inline_name(command, 3 + usize::from(explicit))?),
            2 if defaults.status & 0x80 != 0 => Some(defaults.object_name),
            _ => None,
        };
        if self
            .character_sound_node(assets, actor, name.as_ref())?
            .is_none()
        {
            return Ok(false);
        }
        if (*packed >> 28) & 7 == 3 {
            *packed =
                (*packed & 0xf00000ff) | ((((variant & 0x7f) << 13) | (number & 0x1fff)) << 8);
        }
        if matches!(*bank, -2 | -3) {
            *id = id.wrapping_mul(10000).wrapping_add(number);
            *positional = false;
            *spatial = None;
            return Ok(true);
        }
        if *bank == 15 {
            let alias = number.wrapping_add(10000);
            let Some(index) = self
                .audio
                .prepared_battle_banks
                .iter()
                .position(|source| source.is_some_and(|source| source.request.alias == alias))
            else {
                return Ok(false);
            };
            *bank = index as i32 + 1;
        }
        let Some(map) = self.map.data_map() else {
            return Ok(false);
        };
        let existing = self.audio.spatial.sources.iter().position(|source| {
            source.is_some_and(|source| {
                source.actor == Some(actor)
                    && source.root == name.is_none()
                    && source.name == name.unwrap_or([0; 16])
                    && source.key == *packed
            })
        });
        let token = existing
            .and_then(|slot| self.audio.spatial.sources[slot])
            .map_or(self.audio.requests_seen, |source| source.volume.token);
        let volume = self
            .character_sound_volume(assets, actor, name.as_ref(), token)?
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "bound sound has no listener pose",
                )
            })?;
        let slot = existing.or_else(|| self.audio.spatial.sources.iter().position(Option::is_none));
        let source = Some(Source {
            map,
            actor: Some(actor),
            name: name.unwrap_or([0; 16]),
            root: name.is_none(),
            key: *packed,
            volume,
            expires: u64::MAX,
            voice: false,
        });
        if let Some(slot) = slot {
            self.audio.spatial.sources[slot] = source;
        } else if self.audio.spatial.sources.len() < crate::native_sound::SE_ADMIN_ROWS {
            self.audio.spatial.sources.push(source);
        } else {
            return Ok(false);
        }
        *spatial = Some(volume);
        *positional = true;
        Ok(true)
    }

    /// Command 0x75's character-bank branch. File sounds encode the resolved
    /// character in their alias and deliberately lose 3D position.
    pub(super) fn bind_character_file_sound(
        &mut self,
        command: &DecodedCommand,
        kind: &mut AudioRequestKind,
        mut values: Option<&mut crate::interpreter::ScriptValueAccess<'_>>,
    ) -> io::Result<bool> {
        let AudioRequestKind::SePlay {
            bank,
            id,
            packed,
            positional,
            spatial,
            ..
        } = kind
        else {
            return Ok(true);
        };
        if command.argument >> 6 != 1 {
            return Ok(true);
        }
        let mut locals = crate::event_values::ScriptValues {
            local: [0; 10],
            mode: 0,
        };
        if let Some(values) = values.as_mut() {
            for (i, local) in locals.local.iter_mut().enumerate() {
                *local = values.get(1000 + i as i32)?;
            }
        }
        let raw = if command.argument & 1 != 0 {
            command.word(3)?
        } else {
            u32::from(self.slot_defaults.0) | (u32::from(self.slot_defaults.1) << 16)
        };
        let defaults = crate::defaults::ScriptDefaults {
            status: 0,
            character: self.slot_defaults.0,
            variant: self.slot_defaults.1,
            object_name: [0; 16],
        };
        let (number, variant) = crate::abstraction::character(
            raw & 0xffff,
            (raw >> 16) & 255,
            &defaults,
            &locals,
            |n| self.resolve_inventory_character(n),
            |_| {
                Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "file sound external character owner unavailable",
                ))
            },
        )?;

        if !self
            .actors
            .find(number, variant)
            .and_then(|id| self.actors.get(id))
            .is_some_and(|actor| actor.data_attached)
        {
            return Ok(false);
        }
        if !matches!(*bank, -2 | -3) {
            if self.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict {
                let mut fault = crate::accuracy::UnsupportedBehavior::new(
                    "MA02",
                    "resolved resident character positional SE",
                    self.tick,
                );
                fault.opcode = Some(command.opcode);
                fault.offset = Some(command.offset);
                return Err(fault.into_error());
            }
            return Ok(true);
        }
        *id = id.wrapping_mul(10000).wrapping_add(number);
        *positional = false;
        *spatial = None;
        if (*packed >> 28) & 7 == 3 {
            *packed =
                (*packed & 0xf00000ff) | ((((variant & 0x7f) << 13) | (number & 0x1fff)) << 8);
        }
        Ok(true)
    }
}

fn sound_inline_name(command: &DecodedCommand, first: usize) -> io::Result<[u8; 16]> {
    let mut name = [0; 16];
    for (index, bytes) in name.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        bytes.copy_from_slice(&command.word(first + index)?.to_le_bytes());
    }
    Ok(name)
}
fn background_root_name() -> [u8; 16] {
    let mut name = [0; 16];
    name[..4].copy_from_slice(b"Root");
    name
}

/// The capture's pose with no offsets: the matrix translation and its
/// posture quaternion, normalised.
fn matrix_pose(matrix: &crate::dynamics::Matrix) -> [u32; 7] {
    let posture = crate::dynamics::normalize(crate::dynamics::quaternion_from_matrix(matrix));
    [
        matrix[0][3],
        matrix[1][3],
        matrix[2][3],
        posture[0],
        posture[1],
        posture[2],
        posture[3],
    ]
    .map(f32::to_bits)
}

#[cfg(test)]
#[path = "../../tests/unit/world/spatial_audio/character_file_sound_tests.rs"]
mod character_file_sound_tests;
