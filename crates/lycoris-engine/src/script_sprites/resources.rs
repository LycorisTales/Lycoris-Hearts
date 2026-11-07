//! EVD resource and sequence ownership.
use super::*;
use crate::world::EventAssets;

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct LoadedTexture {
    pub identity: u32,
    #[serde_as(as = "crate::snapshot::Shared")]
    pub image: Arc<paf::TexturePageImage>,
}
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct Playback {
    order: u64,
    slot: usize,
    #[serde_as(as = "crate::snapshot::Shared")]
    archive: Arc<paf::PafArchive>,
    member: u16,
    #[serde_as(as = "crate::snapshot::Shared")]
    paf: Arc<paf::Paf>,
    group: usize,
    first: usize,
    base: u8,
    offset: [i16; 2],
    clock: f32,
    next: Option<usize>,
    backwards: bool,
    finished: bool,
}
impl State {
    pub fn prepared_paf(&self, slot: u32) -> Option<Arc<paf::PafArchive>> {
        self.pafs.get(slot as usize)?.clone()
    }
    pub fn prepared_texture(&self, slot: u32) -> Option<Arc<paf::TexturePageImage>> {
        self.textures
            .get(slot as usize)?
            .as_ref()
            .map(|texture| texture.image.clone())
    }
    pub fn prepared_texture_identity(&self, slot: u32) -> Option<u32> {
        self.textures
            .get(slot as usize)?
            .as_ref()
            .map(|texture| texture.identity)
    }
    /// Source preparation publishes decoded textures before Run. Native slot
    /// replacement and release still happen only for the requested slot.
    pub fn admit_prepared_texture(
        &mut self,
        slot: usize,
        index: u8,
        id: i16,
        image: Arc<paf::TexturePageImage>,
    ) -> io::Result<()> {
        let target = self
            .textures
            .get_mut(slot)
            .ok_or_else(|| invalid("texture slot out of range"))?;
        *target = Some(LoadedTexture {
            identity: (u32::from(index) << 16) | u32::from(id as u16),
            image,
        });
        self.dirty = true;
        Ok(())
    }

    pub fn admit_prepared_paf(
        &mut self,
        slot: usize,
        archive: Arc<paf::PafArchive>,
    ) -> io::Result<()> {
        let target = self
            .pafs
            .get_mut(slot)
            .ok_or_else(|| invalid("PAF slot out of range"))?;
        self.sequences.retain(|sequence| sequence.slot != slot);
        *target = Some(archive);
        self.dirty = true;
        Ok(())
    }

    pub fn prepare_system_texture(&mut self, assets: &mut dyn EventAssets) -> io::Result<()> {
        if !self.system_texture_initialized {
            if let Some(image) = assets.script_texture(0, 0)? {
                self.textures[0] = Some(LoadedTexture {
                    identity: 0xffff_0000,
                    image,
                });
            }
            self.system_texture_initialized = true;
        }
        Ok(())
    }

    /// Resident common UI page1 (raw disc190), separate from indexed
    /// texture packs. Battle cursor art references this absolute slot.
    pub fn prepare_common_ui_texture(&mut self, assets: &mut dyn EventAssets) -> io::Result<()> {
        if self.textures[1].is_none()
            && let Some(image) = assets.script_texture(1, 0)?
        {
            self.admit_prepared_texture(1, 1, 0, image)?;
        }
        Ok(())
    }

    pub fn release_resource(&mut self, opcode: u8, slot: usize) -> io::Result<()> {
        match opcode {
            0x60 => {
                *self
                    .textures
                    .get_mut(slot)
                    .ok_or_else(|| invalid("texture release slot out of range"))? = None
            }
            0x61 => {
                *self
                    .pafs
                    .get_mut(slot)
                    .ok_or_else(|| invalid("PAF release slot out of range"))? = None;
                self.sequences.retain(|sequence| sequence.slot != slot);
            }
            _ => return Err(invalid("invalid sprite resource release opcode")),
        }
        self.dirty = true;
        Ok(())
    }

    pub fn command_with_assets(
        &mut self,
        command: &DecodedCommand,
        assets: &mut dyn EventAssets,
    ) -> io::Result<CommandResult> {
        if !self.system_texture_initialized {
            if let Some(image) = assets.script_texture(0, 0)? {
                self.textures[0] = Some(LoadedTexture {
                    identity: 0xffff_0000,
                    image,
                });
            }
            self.system_texture_initialized = true;
        }
        let slot = usize::from(command.argument & 31);
        match command.opcode {
            0x60 => {
                let word = command.word(0)?;
                let id = word as u16 as i16;
                let index = (word >> 16) as u8;
                // LoadTextureFile: id 0 detaches; failed host/disc loads leave the old slot.
                if id == 0 {
                    self.textures[slot] = None;
                } else if let Some(image) = assets.script_texture(index, id)? {
                    self.textures[slot] = Some(LoadedTexture {
                        identity: (u32::from(index) << 16) | u32::from(id as u16),
                        image,
                    });
                }
            }
            0x61 => {
                let id = command.word(0)? as u16 as i16;
                if id == 0 {
                    self.sequences.retain(|sequence| sequence.slot != slot);
                    self.pafs[slot] = None;
                } else if let Some(archive) = assets.script_paf(id)? {
                    self.sequences.retain(|sequence| sequence.slot != slot);
                    self.pafs[slot] = Some(archive);
                }
            }
            0x64 => {
                let group = usize::from(command.argument & 3);
                let slot = usize::from((command.argument >> 2) & 31);
                let word = command.word(0)?;
                let member = word as u16;
                let first = (word >> 16) as usize;
                let offset = if command.argument & 0x80 != 0 {
                    command.word(1)? as u16 as i16
                } else {
                    0
                };
                if let Some(archive) = self.pafs[slot].clone() {
                    if let Some(paf) =
                        archive.member(usize::from(member), &paf::Limits::default())?
                    {
                        if first + usize::from(paf.primitive_count) < SLOTS_PER_GROUP {
                            // USA Command_64 2D8178/2D8214: group 3's helper is
                            // sprite (0,0)'s 0x50 size word and its sprites start
                            // at 150, past the 0x5940-byte CRadiScript
                            // (sprite_index); PlayPafSequence would drive them.
                            if group >= GROUP_COUNT {
                                return Err(unsupported(
                                    "opcode 0x64 group 3 plays a PAF sequence on sprites in heap memory past the 0x5940-byte CRadiScript",
                                ));
                            }
                            let backwards = paf.attribute & 0x2000 != 0;

                            self.sequences.push(Playback {
                                order: self.next_order,
                                slot,
                                archive,
                                member,
                                paf: Arc::new(paf),
                                group,
                                first,
                                base: self.helper_pages[group],
                                offset: [offset; 2],
                                clock: 0.0,
                                next: Some(0),
                                backwards,
                                finished: false,
                            });
                            self.next_order = self.next_order.wrapping_add(1);
                        }
                    }
                }
            }
            0x65 => {
                let slot = usize::from((command.argument >> 2) & 31);
                let member = command.word(0)? as u16;

                let target = self.pafs[slot].as_ref().and_then(|archive| {
                    if member == 0 {
                        return None;
                    }
                    archive
                        .kods()
                        .ok()?
                        .internal_address(usize::from(member))
                        .ok()
                        .flatten()
                        .map(|_| archive.clone())
                });
                self.sequences.retain(|s| {
                    target
                        .as_ref()
                        .is_some_and(|a| !Arc::ptr_eq(a, &s.archive) || s.member != member)
                });
            }
            0x69 => {
                // USA Command_69 2D79D0: helper[arg&7]+0xC = arg>>3. Helper
                // 5 is sprite (0,0)'s GS packet pointer (2D79E4).
                let index = usize::from(command.argument & 7);
                if index == 5 {
                    self.store_packet_descriptors(command.argument >> 3)?;
                } else {
                    self.helper_pages[helper(index)?] = command.argument >> 3;
                }
            }
            _ => {
                let result = self.command(command)?;
                return Ok(result);
            }
        }
        self.dirty = true;
        Ok(CommandResult {
            executed: true,
            diagnostics: Vec::new(),
        })
    }
    pub(super) fn run_animations(&mut self, sync: f32) -> io::Result<()> {
        let mut sequences = std::mem::take(&mut self.sequences);
        let mut moves = std::mem::take(&mut self.moves);
        let (mut si, mut mi, mut sw, mut mw) = (0, 0, 0, 0);
        while si < sequences.len() || mi < moves.len() {
            if si < sequences.len() && (mi == moves.len() || sequences[si].order < moves[mi].order)
            {
                if self.run_sequence(&mut sequences[si], sync) {
                    sequences.swap(sw, si);
                    sw += 1;
                }
                si += 1;
            } else {
                let mut movement = moves[mi];
                self.apply_move(&movement);
                if movement.advance(sync) {
                    moves[mw] = movement;
                    mw += 1;
                }
                mi += 1;
            }
        }
        sequences.truncate(sw);
        moves.truncate(mw);
        self.sequences = sequences;
        self.moves = moves;
        Ok(())
    }
    fn run_sequence(&mut self, sequence: &mut Playback, sync: f32) -> bool {
        self.apply_sequence_blocks(sequence);
        if sequence.finished {
            return false;
        }
        let duration = f32::from(sequence.paf.duration);
        let step = if sequence.backwards { -sync } else { sync };
        let next = sequence.clock + step;
        if next < duration && next > 0.0 {
            sequence.clock = next;
            return true;
        }
        match paf::LoopMode::from_flags((sequence.paf.attribute >> 8) as u8) {
            paf::LoopMode::Stop => {
                sequence.clock = if sequence.backwards { 0.0 } else { duration };
                sequence.finished = true;
                // The final boundary is sampled by the next Run before deletion.
            }
            paf::LoopMode::Hold => sequence.clock = next,
            mode => {
                let reverse = sequence.backwards;
                sequence.clock = if reverse { 0.0 } else { duration };
                if mode == paf::LoopMode::PingPong {
                    sequence.backwards = !reverse;
                }
                self.apply_sequence_blocks(sequence);
                sequence.clock = if mode == paf::LoopMode::Restart {
                    let remainder = if duration > 0.0 {
                        next.abs() % duration
                    } else {
                        0.0
                    };
                    if reverse {
                        duration - remainder
                    } else {
                        remainder
                    }
                } else if reverse {
                    -next
                } else {
                    duration - (next - duration)
                };
                sequence.next = if sequence.backwards {
                    sequence.paf.blocks.len().checked_sub(1)
                } else {
                    Some(0)
                };
            }
        }

        true
    }
    pub(super) fn resource_bytes(&self) -> usize {
        self.sequences.capacity() * std::mem::size_of::<Playback>()
            + self
                .textures
                .iter()
                .flatten()
                .map(|t| t.image.bytes().len())
                .sum::<usize>()
            + self
                .pafs
                .iter()
                .flatten()
                .map(|p| p.bytes.len())
                .sum::<usize>()
    }
    fn apply_sequence_blocks(&mut self, sequence: &mut Playback) {
        while let Some(index) = sequence.next {
            let Some(block) = sequence.paf.blocks.get(index) else {
                sequence.next = None;
                break;
            };
            let time = f32::from(block.timestamp);
            if (!sequence.backwards && sequence.clock < time)
                || (sequence.backwards && sequence.clock > time)
            {
                break;
            }
            for record in &block.records {
                let slot = sequence.first + usize::from(record.primitive);
                if slot >= SLOTS_PER_GROUP {
                    continue;
                }
                let sprite = &mut self.sprites[sequence.group][slot];
                let mut value = sprite.primitive();
                for command in &record.commands {
                    paf::apply_command(&mut value, command, sequence.offset);
                    if command.field == paf::Field::TexturePage {
                        if let Some(raw) = value.texture_page {
                            let binding = paf::TexturePage::from_word(raw);
                            let helper = binding.texture_slot(
                                u16::from(sequence.base),
                                u16::from(self.helper_pages[sequence.group]),
                            ) as u8;
                            self.helper_pages[sequence.group] = helper;
                            sprite.texture_slot = helper;
                            sprite.texture_page = Some(TexturePage {
                                raw,
                                page: binding.selector as u8,
                                pixel_storage_mode: binding.psm.map_or(-1, i16::from),
                                binding,
                            });
                        }
                    }
                }
                sprite.apply_primitive(value);
            }
            sequence.next = if sequence.backwards {
                index.checked_sub(1)
            } else if index + 1 < sequence.paf.blocks.len() {
                Some(index + 1)
            } else {
                None
            };
        }
    }
    pub(super) fn fold_resources(&self, word: &mut impl FnMut(u32)) {
        for page in self.helper_pages {
            word(u32::from(page));
        }
        for texture in &self.textures {
            word(texture.as_ref().map_or(0, |t| t.identity));
        }
        for archive in &self.pafs {
            word(archive.as_ref().map_or(0, |a| a.id));
        }
        word(self.sequences.len() as u32);
        for s in &self.sequences {
            for v in [
                s.order as u32,
                (s.order >> 32) as u32,
                s.slot as u32,
                s.archive.id,
                u32::from(s.member),
                s.group as u32,
                s.first as u32,
                u32::from(s.base),
                s.clock.to_bits(),
                s.next.map_or(u32::MAX, |v| v as u32),
                u32::from(s.backwards),
                u32::from(s.finished),
                s.offset[0] as u32,
                s.offset[1] as u32,
            ] {
                word(v);
            }
        }
    }
}
impl Sprite {
    fn primitive(self) -> paf::Primitive {
        paf::Primitive {
            masked_word: self.attribute,
            masked_word_written: true,
            attribute_mask: u32::MAX,
            depth: Some(self.depth),
            position: Some(self.position),
            source_uv: Some(self.source_uv),
            origin: Some(self.origin),
            size: Some(self.size),
            scale: Some(self.scale),
            colours: Some(self.corners),
            texture_page: None,
            angle: Some(self.rotation),
            byte_pair: Some(self.alpha),
            bit_pair: None,
        }
    }
    fn apply_primitive(&mut self, p: paf::Primitive) {
        self.attribute = p.masked_word;
        self.depth = p.depth.unwrap_or(self.depth);
        self.position = p.position.unwrap_or(self.position);
        self.source_uv = p.source_uv.unwrap_or(self.source_uv);
        self.origin = p.origin.unwrap_or(self.origin);
        self.size = p.size.unwrap_or(self.size);
        self.scale = p.scale.unwrap_or(self.scale);
        self.corners = p.colours.unwrap_or(self.corners);
        self.rotation = p.angle.unwrap_or(self.rotation);
        self.alpha = p.byte_pair.unwrap_or(self.alpha);
        if let Some(bits) = p.bit_pair {
            self.texture_param = (self.texture_param & !3) | bits[0] | (bits[1] << 1);
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/script_sprites/resources/tests.rs"]
mod tests;
