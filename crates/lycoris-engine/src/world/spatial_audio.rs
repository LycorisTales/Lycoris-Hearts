use super::{
    EventAssets, World,
    audio::{AudioRequestKind, SpatialVolume},
};
use crate::{
    commands::DecodedCommand,
    dynamics::{inverse_rotate, transform_point},
};
use std::io;

fn footstep_token(actor: crate::actors::ActorId, lane: u8) -> u64 {
    // Disjoint from script request serials; each retained node has its own
    // identity even when several automatic sounds occur between commands.
    (1u64 << 63)
        | (u64::from(actor.generation) << 12)
        | (u64::from(actor.index) << 2)
        | u64::from(lane)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Source {
    map: u32,
    actor: Option<crate::actors::ActorId>,
    name: [u8; 16],
    key: u32,
    volume: SpatialVolume,
    expires: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    // 4: camera; 5: direct. Other listener owners retain their explicit diagnostic.
    listener: u8,
    direct: [u32; 3],
    offset: u32,
    radius: u32,
    sources: Vec<Option<Source>>,
}
impl Default for State {
    fn default() -> Self {
        Self {
            listener: 0,
            direct: [0; 3],

            offset: 500f32.to_bits(),
            radius: 1000f32.to_bits(),
            sources: Vec::new(),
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
            word(s.expires as u32);
            word((s.expires >> 32) as u32);
            word(s.volume.token as u32);
            word((s.volume.token >> 32) as u32);
            word(s.volume.left as u32);
            word(s.volume.right as u32);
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
) -> io::Result<SpatialVolume> {
    relative[2] -= offset;
    let distance_squared = relative.iter().map(|v| v * v).sum::<f32>().max(1.0);
    let width = (127.0 * (radius * radius) / distance_squared).min(127.0) * 129.0;
    let mut angle = relative[2].atan2(relative[0]);
    if angle < 0.0 {
        angle += std::f32::consts::TAU;
    }
    let sectors = [0x3f490fdb, 0x4016cbe4, 0x4075be0b, 0x40b2b8c2].map(f32::from_bits);
    let outputs = [
        [0x3fc90fdb, 0],
        [0x40490fdb, 0x4028ab2b],
        [0x4028ab2b, 0x4004ec9d],
        [0x4004ec9d, 0x3fc90fdb],
    ];
    let mut theta = 0.0;
    for i in 0..4 {
        let start = sectors[i];
        let mut end = sectors[(i + 1) % 4];
        let mut a = angle;
        if end < start {
            end += std::f32::consts::TAU;
            if a < start {
                a += std::f32::consts::TAU;
            }
        }
        if a >= start && a < end {
            let pair = outputs[i].map(f32::from_bits);
            theta = pair[0] + (a - start) * (pair[1] - pair[0]) / (end - start);
            break;
        }
    }
    let [mut left, mut right] = crate::head_look::precious_sincos(theta)?;
    if left < 0.0 && right < f32::from_bits(0x3f34fdf4) {
        left = -left;
        right = -right;
    }
    Ok(SpatialVolume {
        token,
        left: (left * width).clamp(-16383.0, 16383.0) as i16,
        right: (right * width).clamp(-16383.0, 16383.0) as i16,
    })
}
impl World {
    fn position_sound_volume(
        &self,
        source: [f32; 3],
        token: u64,
    ) -> io::Result<Option<SpatialVolume>> {
        let state = &self.audio.spatial;
        let relative = match state.listener {
            4 => {
                let Some(frame) = self.camera_system.frame.as_ref() else {
                    return Ok(None);
                };
                transform_point(&inverse_rotate(&frame.world), source)
            }
            5 => std::array::from_fn(|i| source[i] - f32::from_bits(state.direct[i])),
            _ => return Ok(None),
        };
        stereo_volume(
            token,
            relative,
            f32::from_bits(state.offset),
            f32::from_bits(state.radius),
        )
        .map(Some)
    }

    fn foot_sound_volume(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: crate::actors::ActorId,
        name: &[u8; 16],
        token: u64,
    ) -> io::Result<Option<SpatialVolume>> {
        let Some((graph, node, root)) = self.actor_node_index(assets, actor, name)? else {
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
        // PlaySE(CHierarchicalObject*) tests hidden hierarchy flags (USA130A5C).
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
        }
        Ok(Some(volume))
    }

    pub(super) fn bind_footstep_sound(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: crate::actors::ActorId,
        name: [u8; 16],
        lane: u8,
        key: u32,
    ) -> io::Result<Option<SpatialVolume>> {
        let Some(map) = self.map.data_map() else {
            return Ok(None);
        };
        let slot = self.audio.spatial.sources.iter().position(|entry| {
            entry.is_some_and(|s| s.actor == Some(actor) && s.name == name && s.key == key)
        });
        let token = footstep_token(actor, lane);
        let Some(volume) = self.foot_sound_volume(assets, actor, &name, token)? else {
            return Ok(None);
        };
        let source = Source {
            map,
            actor: Some(actor),
            name,
            key,
            volume,
            expires: u64::MAX,
        };
        if let Some(index) =
            slot.or_else(|| self.audio.spatial.sources.iter().position(Option::is_none))
        {
            self.audio.spatial.sources[index] = Some(source);
        } else {
            self.audio.spatial.sources.push(Some(source));
        }
        Ok(Some(volume))
    }

    pub(super) fn spatial_listener_command(&mut self, command: &DecodedCommand) -> bool {
        if command.opcode != 0x79 {
            return false;
        }
        let mode = command.argument & 7;
        if !matches!(mode, 0 | 4 | 5) {
            self.audio.spatial.listener = 0;
            return false;
        }

        let mut at = if (command.argument >> 3) & 3 == 1 {
            4
        } else {
            0
        };
        if mode == 5 {
            let Some(words) = command.operands.get(at..at + 3) else {
                return false;
            };
            self.audio.spatial.direct.copy_from_slice(words);
            at += 3;
        }
        if command.argument & 0x20 != 0 {
            let Some(words) = command.operands.get(at..at + 2) else {
                return false;
            };
            self.audio.spatial.offset = words[0];
            self.audio.spatial.radius = words[1];
        }
        if mode != 0 {
            self.audio.spatial.listener = mode;
        }
        true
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
            self.map.world_clock.day_frame(),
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
            || self
                .map
                .visibility
                .resolved(0, name)
                .is_some_and(|v| v < 0.5)
        {
            volume.left = 0;
            volume.right = 0;
        }
        Ok(Some(volume))
    }
    pub(super) fn bind_background_sound(
        &mut self,
        assets: &mut dyn EventAssets,
        command: &DecodedCommand,
        kind: &mut AudioRequestKind,
    ) -> io::Result<bool> {
        let AudioRequestKind::SePlay {
            packed, spatial, ..
        } = kind
        else {
            return Ok(true);
        };
        if command.argument >> 6 != 2 || (command.argument >> 1) & 3 != 1 {
            return Ok(true);
        }
        let Some(words) = command.operands.get(3..7) else {
            return Ok(true);
        };
        let mut name = [0u8; 16];
        for (i, w) in words.iter().enumerate() {
            name[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
        }
        let Some(map) = self.map.data_map() else {
            return Ok(false);
        };
        let token = self.audio.requests_seen;
        if assets
            .background_node_matrix(
                map,
                &name,
                self.map.animation.evaluated_frame(),
                self.map.world_clock.day_frame(),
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
                    key: *packed,
                    volume: spatial.unwrap(),
                    expires: u64::MAX,
                });
            } else {
                self.audio.spatial.sources.push(Some(Source {
                    map,
                    actor: None,
                    name,
                    key: *packed,
                    volume: spatial.unwrap(),
                    expires: u64::MAX,
                }));
            }
        }
        Ok(true)
    }
    pub fn update_spatial_audio(&mut self, assets: &mut dyn EventAssets) -> io::Result<()> {
        for i in 0..self.audio.spatial.sources.len() {
            let Some(source) = self.audio.spatial.sources[i] else {
                continue;
            };
            if self.tick >= source.expires
                || self.map.data_map() != Some(source.map)
                || source.actor.is_some_and(|id| self.actors.get(id).is_none())
            {
                self.audio.spatial.sources[i] = None;
                continue;
            }
            let volume = match source.actor {
                Some(actor) => {
                    self.foot_sound_volume(assets, actor, &source.name, source.volume.token)?
                }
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
    /// Command75 character-bank branch2F8070..2F80E4. File sounds encode
    /// the resolved character in their alias and deliberately lose 3D position.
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

#[cfg(test)]
#[path = "../../tests/unit/world/spatial_audio/character_file_sound_tests.rs"]
mod character_file_sound_tests;
