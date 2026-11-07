use std::{io, sync::Arc};

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Object {
    pub name: [u8; 16],
    pub eligible: bool,
    pub children: Vec<usize>,
    pub sections: Vec<(f32, f32)>,
}
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Pack {
    pub map: u32,
    pub duration: f32,
    pub objects: Vec<Object>,
}
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Entry {
    pub node: usize,
    pub flags: u16,
    pub loops: u16,
    pub frame: f32,
    pub start: f32,
    pub end: f32,
    pub speed: f32,
    pub sync_character: Option<(u32, u32)>,
}
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Frame {
    pub node: usize,
    pub name: [u8; 16],
    pub frame: f32,
    pub written_this_run: bool,
}
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct State {
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub pack: Option<Arc<Pack>>,
    #[serde_as(as = "[_; 63]")]
    pub entries: [Option<Entry>; 63],
    pub frames: Vec<Frame>,
}
impl Default for State {
    fn default() -> Self {
        Self {
            pack: None,
            entries: [None; 63],
            frames: Vec::new(),
        }
    }
}

fn ee(value: f64) -> f32 {
    let rounded = value as f32;
    if rounded.is_finite() && f64::from(rounded.abs()) > value.abs() {
        f32::from_bits(rounded.to_bits() - 1)
    } else {
        rounded
    }
}
fn name_len(name: &[u8]) -> usize {
    name.iter()
        .position(|b| *b == 0)
        .unwrap_or(name.len())
        .min(16)
}

impl State {
    /// DetachData0x0028AD80 clears the whole table and the detached objects.
    pub fn clear(&mut self) {
        *self = Self::default();
    }
    pub fn attach(&mut self, pack: Arc<Pack>) {
        if self.pack.as_ref().is_none_or(|old| old.map != pack.map) {
            self.clear();
        }
        self.pack = Some(pack);
    }

    pub fn play(
        &mut self,
        name: &[u8],
        flags: u16,
        start: f32,
        end: f32,
        speed: f32,
        loops: u16,
    ) -> io::Result<()> {
        self.play_with_character(name, flags, start, end, speed, loops, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn play_with_character(
        &mut self,
        name: &[u8],
        flags: u16,
        start: f32,
        end: f32,
        speed: f32,
        loops: u16,
        character: Option<(u32, u32)>,
    ) -> io::Result<()> {
        if flags & 0x8000 != 0 && character.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "background update: live character-synchronized map speed is not published",
            ));
        }
        let pack = self
            .pack
            .clone()
            .ok_or_else(|| io::Error::other("map object animation metadata missing"))?;
        let n = name_len(name);
        for node in 0..pack.objects.len() {
            if pack.objects[node].eligible && pack.objects[node].name[..n] == name[..n] {
                self.play_node(&pack, node, flags, start, end, speed, loops, character)?;
            }
        }
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    fn play_node(
        &mut self,
        pack: &Pack,
        node: usize,
        flags: u16,
        start: f32,
        end: f32,
        speed: f32,
        loops: u16,
        character: Option<(u32, u32)>,
    ) -> io::Result<()> {
        let object = &pack.objects[node];
        let (mut begin, mut finish) = (start, end);

        if flags & 0x10 != 0 {
            if object.sections.is_empty() {
                // USA PlayAnimation_sub1 0x002784E8..0x00278598 returns0
                // before allocating or recursing without a kind10 controller.
                // Its caller continues the remaining children (0x002786F8).
                return Ok(());
            }
            begin = 0.0;
            finish = pack.duration;
            for &(time, label) in &object.sections {
                if label == start {
                    begin = time;
                }
                if label == end {
                    finish = time;
                }
            }
        } else if end == 0.0 {
            finish = object
                .sections
                .iter()
                .find(|(time, _)| *time > start)
                .map_or(pack.duration, |(time, _)| *time);
        }
        let valid = begin <= finish;

        let existing = self
            .entries
            .iter()
            .rposition(|row| row.is_some_and(|row| row.node == node));
        let slot = if !valid {
            None
        } else {
            match existing {
                Some(_) if flags & 8 == 0 => None,
                Some(index) => Some(index),
                None => self.entries.iter().rposition(Option::is_none),
            }
        };
        if let Some(slot) = slot {
            self.entries[slot] = Some(Entry {
                node,
                flags,
                loops,
                frame: ee(f64::from(begin) - f64::from(speed)),
                start: begin,
                end: finish,
                speed,
                sync_character: character,
            });
        } else if valid && existing.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "PlayAnimation_sub2 0x0028DC40: all63 map play slots occupied",
            ));
        }

        if flags & 2 != 0 {
            for &child in &object.children {
                if pack.objects[child].eligible {
                    let (cf, cs, ce) = if flags & 4 != 0 {
                        (flags & !0x10, begin, finish)
                    } else {
                        (flags, start, end)
                    };
                    self.play_node(pack, child, cf, cs, ce, speed, loops, character)?;
                }
            }
        }
        Ok(())
    }
    fn targets(&self, name: &[u8], children: bool) -> Vec<usize> {
        let Some(pack) = &self.pack else {
            return Vec::new();
        };
        let n = name_len(name);
        let Some(node) = pack
            .objects
            .iter()
            .position(|obj| name_len(&obj.name) == n && obj.name[..n] == name[..n])
        else {
            return Vec::new();
        };
        let mut nodes = vec![node];
        let mut i = 0;
        while children && i < nodes.len() {
            let node = nodes[i];
            nodes.extend(&pack.objects[node].children);
            i += 1;
        }
        nodes
    }
    /// StopAnimation_sub0x0028D83C: flag1 finishes current lap, otherwise
    /// frees immediately. It never resets the object's last applied channels.
    pub fn stop(&mut self, name: &[u8], flags: u16) {
        for node in self.targets(name, flags & 2 != 0) {
            if let Some(slot) = self
                .entries
                .iter()
                .position(|e| e.is_some_and(|e| e.node == node))
            {
                if flags & 1 != 0 {
                    if let Some(entry) = &mut self.entries[slot] {
                        entry.loops = 0;
                    }
                } else {
                    self.entries[slot] = None;
                }
            }
        }
    }
    /// SetAnimationSpeed_sub0x0028DA2C..3C clears character-sync bit8000
    /// and replaces speed. The named overload resolves one exact object.
    pub fn set_speed(&mut self, name: &[u8], flags: u16, speed: f32) {
        for node in self.targets(name, flags & 2 != 0) {
            if let Some(entry) = self.entries.iter_mut().flatten().find(|e| e.node == node) {
                entry.flags &= 0x7fff;
                entry.speed = speed;
                entry.sync_character = None;
            }
        }
    }

    pub fn run(&mut self, sync: f32, enabled: bool) {
        self.run_with_character_rate(sync, enabled, |_, _| None);
    }

    pub fn run_with_character_rate(
        &mut self,
        sync: f32,
        enabled: bool,
        mut rate: impl FnMut(u32, u32) -> Option<f32>,
    ) {
        if !enabled {
            return;
        }
        for frame in &mut self.frames {
            frame.written_this_run = false;
        }
        let Some(pack) = &self.pack else {
            return;
        };
        for slot in &mut self.entries {
            let Some(mut entry) = *slot else {
                continue;
            };
            let speed = entry
                .sync_character
                .map_or(entry.speed, |(number, variant)| {
                    rate(number, variant).unwrap_or(1.0)
                });
            let mut frame =
                ee(f64::from(entry.frame) + f64::from(ee(f64::from(sync) * f64::from(speed))));
            let before_end = frame < entry.end;
            let done = !before_end && entry.loops == 0;
            if !before_end {
                if done {
                    frame = entry.end;
                } else {
                    let span = ee(f64::from(entry.end) - f64::from(entry.start));
                    frame = ee(f64::from(entry.start)
                        + f64::from(ee(f64::from(frame) - f64::from(entry.end)) % span));
                    if entry.loops != u16::MAX {
                        entry.loops -= 1;
                    }
                }
            }
            let value = Frame {
                node: entry.node,
                name: pack.objects[entry.node].name,
                frame,
                written_this_run: true,
            };
            if let Some(old) = self.frames.iter_mut().find(|old| old.node == entry.node) {
                *old = value;
            } else {
                self.frames.push(value);
            }
            entry.frame = frame;
            *slot = if done { None } else { Some(entry) };
        }
    }
    pub fn digest_words(&self, mut word: impl FnMut(u32)) {
        word(self.pack.as_ref().map_or(u32::MAX, |pack| pack.map));
        for (slot, entry) in self.entries.iter().enumerate() {
            if let Some(e) = entry {
                word(slot as u32);
                word(e.node as u32);
                word(u32::from(e.flags));
                if let Some((number, variant)) = e.sync_character {
                    word(number);
                    word(variant);
                }
                word(u32::from(e.loops));
                for v in [e.frame, e.start, e.end, e.speed] {
                    word(v.to_bits());
                }
            }
        }
        word(u32::MAX);
        for f in &self.frames {
            word(f.node as u32);
            word(f.frame.to_bits());
            word(u32::from(f.written_this_run));
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/map_object_animation/tests.rs"]
mod tests;
