//! The vibration player's game-side logic; host output goes to a separately selected device.
//! Checked finite f32 inputs, decoded immutable attachments, pad port zero.
use lycoris_core::digest::Digest;
use std::{io, sync::Arc};

const VIB_MAGIC: u32 = 0x0042_4956;
const ONE: u32 = 1.0f32.to_bits();
const MAX_RECORDS_PER_RUN: usize = 65_536;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MotorPair {
    pub small: bool,
    pub large: u8,
}

/// Which kind of sequence is driving the motors, for hosts that shape their
/// output by it. It never changes what the motors are asked to do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MotorSource {
    #[default]
    None,
    /// A character's action sequence: attacks, hits, landings.
    Character,
    /// The map's own sequence: quakes and rumbling scenery.
    Background,
    /// An event script's sequence.
    Script,
    /// A fixed-length direct buzz.
    Direct,
}

/// The motor source and where it sits across the screen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MotorFeel {
    pub source: MotorSource,
    /// -127 fully left ..= 127 fully right; 0 centred or unknown.
    pub balance: i8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MotorWrite {
    pub port: u8,
    pub pair: MotorPair,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum VibState {
    #[default]
    Stopped,
    Playing,
    Paused,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct VibDescriptor {
    pub kind: u32,
    pub identity: u16,
    pub variant: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum VibStorage {
    Attached,
    Direct,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VibAddress {
    pub storage: VibStorage,
    pub offset: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum VibRetention {
    Borrowed,
    DecodedOwned,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum VibSourceOwner {
    Character {
        character: u16,
        kind: u8,
        list: u16,
        incarnation: u64,
    },
    Background {
        map: u32,
        serial: u64,
    },
    ScriptArchive {
        script: u16,
        incarnation: u64,
    },
    Global {
        sector: u32,
        bytes: u32,
    },
}

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VibAssetKey {
    pub owner: VibSourceOwner,
    #[serde_as(as = "crate::snapshot::Shared")]
    pub address: Arc<str>,
    pub member: u32,
}

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VibAttachment {
    pub key: VibAssetKey,
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    pub bytes: Arc<[u8]>,
    pub digest: [u8; 32],
    pub retention: VibRetention,
}

impl VibAttachment {
    pub fn new(key: VibAssetKey, bytes: Arc<[u8]>, retention: VibRetention) -> Self {
        let mut hash = Digest::new();
        hash.update(&bytes);
        Self {
            key,
            bytes,
            digest: hash.finish(),
            retention,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum QualifiedVibSource {
    Absent,
    Ready(VibAttachment),
    Unsupported(String),
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct VibrationPlayer {
    pub initialized: bool,
    pub load_flags: u8,
    pub port: u8,
    pub state: VibState,
    pub section: Option<VibAddress>,
    pub cursor: Option<VibAddress>,
    pub clock: f32,
    pub rate: f32,
    pub loop_count: i32,
    pub marker: u32,
    pub direct_words: [u32; 3],
    pub last_word: u32,
    pub descriptor: VibDescriptor,
    pub attachment: Option<VibAttachment>,
}

impl Default for VibrationPlayer {
    fn default() -> Self {
        Self {
            initialized: true,
            load_flags: 0,
            port: 0,
            state: VibState::Stopped,
            section: None,
            cursor: None,
            clock: 0.0,
            rate: f32::from_bits(ONE),
            loop_count: -1,
            marker: 0,
            direct_words: [0; 3],
            last_word: 0,
            descriptor: VibDescriptor::default(),
            attachment: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PadVibrationState {
    pub enabled: bool,
    pub requested: MotorPair,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct VibrationRuntime {
    pub player: VibrationPlayer,
    pub pad0: PadVibrationState,
}

impl VibrationRuntime {
    /// Startup initializes the player; this does not enable the config option.
    pub fn initialize(&mut self) {
        if self.player.initialized {
            return;
        }
        self.player.initialized = true;
        self.player.port = 0;
        self.player.state = VibState::Stopped;
        self.player.load_flags = 0;
        self.player.attachment = None;
        self.player.section = None;
        self.player.cursor = None;
        self.player.rate = 1.0;
        self.player.last_word = 0;
        // Initialize does not rewrite clock/loop/marker/direct storage or descriptor.
    }

    pub fn holds_trigger8(&self) -> bool {
        self.player.state != VibState::Stopped
    }
    pub fn requested_pair(&self) -> MotorPair {
        self.pad0.requested
    }
    /// What kind of sequence the player is running, if any.
    pub fn source(&self) -> MotorSource {
        if self.player.state == VibState::Stopped {
            return MotorSource::None;
        }
        match self.player.cursor.map(|cursor| cursor.storage) {
            Some(VibStorage::Direct) => MotorSource::Direct,
            Some(VibStorage::Attached) => {
                match self.player.attachment.as_ref().map(|a| &a.key.owner) {
                    Some(VibSourceOwner::Character { .. }) => MotorSource::Character,
                    Some(VibSourceOwner::Background { .. }) => MotorSource::Background,
                    Some(VibSourceOwner::ScriptArchive { .. } | VibSourceOwner::Global { .. }) => {
                        MotorSource::Script
                    }
                    None => MotorSource::None,
                }
            }
            None => MotorSource::None,
        }
    }

    fn write_word(&mut self, word: u32, writes: &mut Vec<MotorWrite>) -> io::Result<()> {
        if self.player.port != 0 {
            return Err(gap("vibration pad port is not 0"));
        }
        let pair = if self.pad0.enabled {
            MotorPair {
                small: word & 0x100 != 0,
                large: word as u8,
            }
        } else {
            MotorPair::default()
        };
        self.pad0.requested = pair;
        writes.push(MotorWrite { port: 0, pair });
        Ok(())
    }

    pub fn set_option(&mut self, enabled: bool) -> Vec<MotorWrite> {
        self.pad0.enabled = enabled;
        let mut writes = Vec::new();
        if !enabled {
            self.pad0.requested = MotorPair::default();
            writes.push(MotorWrite {
                port: 0,
                pair: self.pad0.requested,
            });
        }
        writes
    }

    /// Confirmation occurs only when a previously disabled in-game option enables.
    pub fn set_config_option(&mut self, enabled: bool, confirmation: bool) -> Vec<MotorWrite> {
        let was_enabled = self.pad0.enabled;
        let writes = self.set_option(enabled);
        if enabled && !was_enabled && confirmation {
            self.direct_play(10, 192, 0);
        }
        writes
    }

    /// Direct play: retain rate, selected section, attachment and raw descriptor.
    pub fn direct_play(&mut self, duration: u16, large: u8, small_flag: u8) {
        // An uninitialized player ignores the request.
        if !self.player.initialized {
            return;
        }
        self.player.direct_words = [
            (u32::from(small_flag & 1) << 8) | u32::from(large),
            (u32::from(duration) << 16) | 0x8000_0000,
            0,
        ];
        self.player.cursor = Some(VibAddress {
            storage: VibStorage::Direct,
            offset: 0,
        });
        self.player.port = 0;
        self.player.clock = 0.0;
        self.player.loop_count = -1;
        self.player.marker = 0;
        self.player.state = VibState::Playing;
        self.player.last_word = 0;
    }

    /// Stop: the stopped descriptor, cache, rate and clock remain owned.
    pub fn stop(&mut self) -> io::Result<Vec<MotorWrite>> {
        self.player.section = None;
        self.player.cursor = None;
        self.player.marker = 0;
        self.player.state = VibState::Stopped;
        let mut writes = Vec::new();
        self.write_word(0, &mut writes)?;
        Ok(writes)
    }

    pub fn pause(&mut self, paused: bool) -> io::Result<Vec<MotorWrite>> {
        if self.player.state == VibState::Stopped {
            return Ok(Vec::new());
        }
        self.player.state = if paused {
            VibState::Paused
        } else {
            VibState::Playing
        };
        let mut writes = Vec::new();
        self.write_word(if paused { 0 } else { self.player.last_word }, &mut writes)?;
        Ok(writes)
    }

    pub fn release_file(&mut self) -> io::Result<Vec<MotorWrite>> {
        let writes = self.stop()?;
        self.player.attachment = None;
        Ok(writes)
    }

    pub fn attach_qualified(&mut self, attachment: VibAttachment) -> io::Result<Vec<MotorWrite>> {
        let writes = self.release_file()?;
        self.player.load_flags = (self.player.load_flags & !3)
            | match attachment.retention {
                VibRetention::Borrowed => 0,
                VibRetention::DecodedOwned => 1,
            };
        self.player.attachment = Some(attachment);
        Ok(writes)
    }

    fn read(&self, address: VibAddress) -> io::Result<u32> {
        if address.offset & 3 != 0 {
            return Err(gap("unaligned native VIB cursor"));
        }
        match address.storage {
            VibStorage::Direct => self
                .player
                .direct_words
                .get(address.offset as usize / 4)
                .copied()
                .ok_or_else(|| gap("VIB direct cursor past its three words")),
            VibStorage::Attached => {
                let bytes = &self
                    .player
                    .attachment
                    .as_ref()
                    .ok_or_else(|| gap("VIB cursor without attached data"))?
                    .bytes;
                let begin = address.offset as usize;
                let end = begin
                    .checked_add(4)
                    .ok_or_else(|| gap("native VIB cursor overflow"))?;
                let word = bytes
                    .get(begin..end)
                    .ok_or_else(|| gap("VIB cursor past attached data"))?;
                Ok(u32::from_le_bytes(
                    word.try_into().map_err(|_| gap("native VIB word width"))?,
                ))
            }
        }
    }

    fn plus(address: VibAddress, amount: u32) -> io::Result<VibAddress> {
        Ok(VibAddress {
            offset: address
                .offset
                .checked_add(amount)
                .ok_or_else(|| gap("native VIB relative link/cursor overflow"))?,
            ..address
        })
    }

    /// The game's selection is visible while walking; low-level refusal can change section.
    pub fn play_sequence(&mut self, section: u16) -> io::Result<bool> {
        if !self.player.initialized || self.player.attachment.is_none() {
            return Ok(false);
        }
        self.player.section = Some(VibAddress {
            storage: VibStorage::Attached,
            offset: 0,
        });
        for _ in 0..section {
            let current = self
                .player
                .section
                .ok_or_else(|| gap("native VIB section is absent"))?;
            let link = self.read(Self::plus(current, 12)?)?;
            self.player.section = Some(Self::plus(current, link)?);
        }
        let selected = self
            .player
            .section
            .ok_or_else(|| gap("native VIB selected section is absent"))?;
        if self.read(selected)? != VIB_MAGIC {
            return Ok(false);
        }
        self.player.cursor = Some(Self::plus(selected, 16)?);
        self.player.port = 0;
        self.player.clock = 0.0;
        self.player.loop_count = -1;
        self.player.marker = 0;
        self.player.state = VibState::Playing;
        self.player.last_word = 0;
        Ok(true)
    }

    /// The source was already resolved through the actual kept data.
    pub fn command81(
        &mut self,
        descriptor: VibDescriptor,
        section_word: u16,
        source: QualifiedVibSource,
    ) -> io::Result<Vec<MotorWrite>> {
        if !(1..=4).contains(&descriptor.kind) {
            return Ok(Vec::new());
        }
        let attachment = match source {
            QualifiedVibSource::Absent => return Ok(Vec::new()),
            QualifiedVibSource::Unsupported(reason) => return Err(gap(&reason)),
            QualifiedVibSource::Ready(attachment) => attachment,
        };
        let writes = self.attach_qualified(attachment)?;
        self.player.descriptor = descriptor;
        // The descriptor publishes before the unchecked sequence play.
        let _ = self.play_sequence(section_word.saturating_sub(1))?;
        Ok(writes)
    }

    pub fn stop_character_descriptor(
        &mut self,
        character: u16,
        variant: u16,
    ) -> io::Result<Vec<MotorWrite>> {
        if self.player.descriptor
            == (VibDescriptor {
                kind: 1,
                identity: character,
                variant,
            })
        {
            self.stop()
        } else {
            Ok(Vec::new())
        }
    }

    pub fn stop_source_kind(&mut self, kind: u32) -> io::Result<Vec<MotorWrite>> {
        if self.player.descriptor.kind == kind {
            self.stop()
        } else {
            Ok(Vec::new())
        }
    }

    /// Runs on a copy: failure publishes no partial motor or cursor state.
    pub fn run(&mut self, sync: f32) -> io::Result<Vec<MotorWrite>> {
        let mut candidate = self.clone();
        let writes = candidate.run_inner(sync, MAX_RECORDS_PER_RUN)?;
        *self = candidate;
        Ok(writes)
    }

    fn run_inner(&mut self, sync: f32, mut fuel: usize) -> io::Result<Vec<MotorWrite>> {
        let mut writes = Vec::new();
        if !self.player.initialized
            || self.player.cursor.is_none()
            || self.player.state != VibState::Playing
        {
            return Ok(writes);
        }
        loop {
            spend(&mut fuel)?;
            let address = self
                .player
                .cursor
                .ok_or_else(|| gap("native playing VIB cursor is absent"))?;
            let word = self.read(address)?;
            let clock = qualified_unsigned_clock(self.player.clock)?;
            let threshold = (word >> 16) & 0x7fff;
            if clock < threshold {
                let increment = self.player.rate * sync;
                let next = self.player.clock + increment;
                if !sync.is_finite() || !increment.is_finite() || !next.is_finite() {
                    return Err(gap("VIB clock not finite"));
                }
                qualified_unsigned_clock(next)?;
                self.player.clock = next;
                return Ok(writes);
            }
            self.player.last_word = word;
            self.write_word(word, &mut writes)?;
            self.player.cursor = Some(Self::plus(address, 4)?);
            if word & 0x8000_0000 == 0 {
                continue;
            }
            loop {
                spend(&mut fuel)?;
                let address = self
                    .player
                    .cursor
                    .ok_or_else(|| gap("native VIB control cursor is absent"))?;
                let control = self.read(address)?;
                self.player.cursor = Some(Self::plus(address, 4)?);
                let payload = control & 0x0fff_ffff;
                match (control >> 28) & 7 {
                    0 => {
                        if payload == 0 {
                            writes.extend(self.stop()?);
                            return Ok(writes);
                        }
                        if self.player.loop_count < 0 {
                            self.player.loop_count = payload as i32;
                        }
                        if self.player.loop_count == 0 {
                            writes.extend(self.stop()?);
                            return Ok(writes);
                        }
                        let section = self
                            .player
                            .section
                            .ok_or_else(|| gap("native loop has no selected section"))?;
                        self.player.cursor = Some(Self::plus(section, 16)?);
                        self.player.clock = 0.0;
                        self.player.rate = 1.0;
                        self.player.marker = 0;
                        if self.player.loop_count != 0x0fff_ffff {
                            self.player.loop_count -= 1;
                        }
                        break;
                    }
                    1 => self.player.rate = payload as f32 / 4096.0,
                    2 => self.player.marker = payload,
                    _ => {}
                }
                if control & 0x8000_0000 != 0 {
                    break;
                }
            }
        }
    }

    pub fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.player.attachment.as_ref().map_or(0, |attachment| {
                attachment.bytes.len() + attachment.key.address.len()
            })
    }

    /// Only kept game-state fields; host identity/errors/requests are excluded.
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        word(0x5649_4231);
        let p = &self.player;
        for value in [
            p.initialized as u32,
            u32::from(p.load_flags),
            u32::from(p.port),
            match p.state {
                VibState::Stopped => 0,
                VibState::Playing => 1,
                VibState::Paused => 2,
            },
            p.clock.to_bits(),
            p.rate.to_bits(),
            p.loop_count as u32,
            p.marker,
        ] {
            word(value);
        }
        for address in [p.section, p.cursor] {
            match address {
                None => word(0),
                Some(address) => {
                    word(match address.storage {
                        VibStorage::Attached => 1,
                        VibStorage::Direct => 2,
                    });
                    word(address.offset);
                }
            }
        }
        for value in p.direct_words {
            word(value);
        }
        for value in [
            p.last_word,
            p.descriptor.kind,
            u32::from(p.descriptor.identity),
            u32::from(p.descriptor.variant),
            self.pad0.enabled as u32,
            self.pad0.requested.small as u32,
            u32::from(self.pad0.requested.large),
        ] {
            word(value);
        }
        match &p.attachment {
            None => word(0),
            Some(a) => {
                word(1);
                word(match a.retention {
                    VibRetention::Borrowed => 0,
                    VibRetention::DecodedOwned => 1,
                });
                match a.key.owner {
                    VibSourceOwner::Character {
                        character,
                        kind,
                        list,
                        incarnation,
                    } => {
                        word(1);
                        word(u32::from(character));
                        word(u32::from(kind));
                        word(u32::from(list));
                        fold_u64(incarnation, word);
                    }
                    VibSourceOwner::Background { map, serial } => {
                        word(2);
                        word(map);
                        fold_u64(serial, word);
                    }
                    VibSourceOwner::Global { sector, bytes } => {
                        word(4);
                        word(sector);
                        word(bytes);
                    }
                    VibSourceOwner::ScriptArchive {
                        script,
                        incarnation,
                    } => {
                        word(3);
                        word(u32::from(script));
                        fold_u64(incarnation, word);
                    }
                }
                word(a.key.member);
                word(a.key.address.len() as u32);
                for byte in a.key.address.bytes() {
                    word(u32::from(byte));
                }
                for chunk in a.digest.chunks_exact(4) {
                    word(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
                }
            }
        }
    }
}

fn qualified_unsigned_clock(value: f32) -> io::Result<u32> {
    // The game's unsigned conversion has an additional large-value path.
    // That path is not implemented; accept only finite nonnegative signed-range clocks.
    if value.is_finite() && (0.0..2_147_483_648.0).contains(&value) {
        Ok(value as u32)
    } else {
        Err(gap("VIB clock outside 0..2^31"))
    }
}
fn spend(fuel: &mut usize) -> io::Result<()> {
    *fuel = fuel
        .checked_sub(1)
        .ok_or_else(|| gap("VIB step budget exhausted"))?;
    Ok(())
}
fn fold_u64(value: u64, word: &mut dyn FnMut(u32)) {
    word(value as u32);
    word((value >> 32) as u32);
}
fn gap(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, reason)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attached(records: &[u32]) -> VibAttachment {
        // Constructed ownership setup, not an actual positive command 0x81 caller.
        let mut bytes = Vec::new();
        for word in [VIB_MAGIC, 0, 0, 0]
            .into_iter()
            .chain(records.iter().copied())
        {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        VibAttachment::new(
            VibAssetKey {
                owner: VibSourceOwner::Character {
                    character: 264,
                    kind: 7,
                    list: 1,
                    incarnation: 1,
                },
                address: "constructed-qualified-member3".into(),
                member: 3,
            },
            bytes.into(),
            VibRetention::Borrowed,
        )
    }

    #[test]
    fn source_names_the_running_sequence_kind() -> io::Result<()> {
        let mut runtime = VibrationRuntime::default();
        assert_eq!(runtime.source(), MotorSource::None);
        runtime.direct_play(10, 200, 0);
        assert_eq!(runtime.source(), MotorSource::Direct);
        runtime.stop()?;
        assert_eq!(runtime.source(), MotorSource::None);
        runtime.attach_qualified(attached(&[]))?;
        runtime.player.cursor = Some(VibAddress {
            storage: VibStorage::Attached,
            offset: 16,
        });
        runtime.player.state = VibState::Playing;
        assert_eq!(runtime.source(), MotorSource::Character);
        Ok(())
    }

    #[test]
    fn failed_loop_admission_is_transactional_and_checkpoint_has_same_future() -> io::Result<()> {
        let mut v = VibrationRuntime::default();
        v.command81(
            VibDescriptor {
                kind: 1,
                identity: 264,
                variant: 0,
            },
            0,
            QualifiedVibSource::Ready(attached(&[0x8000_00ff, 0x0fff_ffff])),
        )?;
        let before = v.clone();
        assert!(v.run(1.0).is_err());
        assert_eq!(v, before);
        let mut restored = before.clone();
        restored.player.attachment = Some(attached(&[0x800a_00ff, 0]));
        restored.player.cursor = Some(VibAddress {
            storage: VibStorage::Attached,
            offset: 16,
        });
        let mut uninterrupted = restored.clone();
        for _ in 0..4 {
            assert_eq!(restored.run(0.75)?, uninterrupted.run(0.75)?);
        }
        let checkpoint = restored.clone();
        for _ in 0..12 {
            uninterrupted.run(0.75)?;
        }
        let mut replay = checkpoint;
        for _ in 0..12 {
            replay.run(0.75)?;
        }
        assert_eq!(replay, uninterrupted);
        Ok(())
    }
}
