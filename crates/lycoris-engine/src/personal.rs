//! Personal-data ownership. Initializing a person clears exactly 0x23C bytes of
//! its personal block; subsequent save/config population is a separate
//! operation.
use crate::inventory::{NATIVE_NORMAL, NATIVE_SPECIAL, PersonalInventory};
use lycoris_core::GameBuild;
use lycoris_formats::save::{PERSONAL_OFFSET, SaveLayout};
use std::{io, sync::OnceLock};

pub const PERSONAL_BYTES: usize = 0x23c;
pub const PERSONAL_COUNT: usize = 305;

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PersonalData {
    #[serde_as(as = "[_; 0x84]")]
    prefix: [u8; 0x84],
    pub inventory: PersonalInventory,
}

impl PersonalData {
    pub fn cleared() -> Self {
        Self {
            prefix: [0; 0x84],
            inventory: PersonalInventory::default(),
        }
    }
    pub fn from_bytes(bytes: &[u8]) -> io::Result<Self> {
        let inventory = PersonalInventory::from_personal_bytes(bytes)?;
        let mut prefix = [0; 0x84];
        prefix.copy_from_slice(&bytes[..0x84]);
        Ok(Self { prefix, inventory })
    }

    /// Expand a native record into the engine's common personal-data layout.
    /// Japanese records have eight name words; all fields after the name move
    /// by sixteen bytes when widened to the common sixteen-word name field.
    pub fn from_native_bytes(bytes: &[u8], build: GameBuild) -> io::Result<Self> {
        let layout = native_layout(build)?;
        if bytes.len() != layout.personal_stride {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "native personal record size mismatch",
            ));
        }
        if build == GameBuild::Japan {
            let mut canonical = [0; PERSONAL_BYTES];
            canonical[..0x3c].copy_from_slice(&bytes[..0x3c]);
            canonical[0x4c..].copy_from_slice(&bytes[0x3c..]);
            Self::from_bytes(&canonical)
        } else {
            Self::from_bytes(bytes)
        }
    }

    /// Write a native record without dropping data that its layout cannot hold.
    pub fn write_native_bytes(&self, build: GameBuild, target: &mut [u8]) -> io::Result<()> {
        let layout = native_layout(build)?;
        if target.len() != layout.personal_stride {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "native personal record size mismatch",
            ));
        }
        let canonical = self.to_bytes();
        if build == GameBuild::Japan {
            if canonical[0x3c..0x4c].iter().any(|&byte| byte != 0) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "personal name exceeds the native save capacity",
                ));
            }
            target[..0x3c].copy_from_slice(&canonical[..0x3c]);
            target[0x3c..].copy_from_slice(&canonical[0x4c..]);
        } else {
            target.copy_from_slice(&canonical);
        }
        Ok(())
    }

    pub fn prefix(&self) -> &[u8; 0x84] {
        &self.prefix
    }

    pub fn prefix_mut(&mut self) -> &mut [u8; 0x84] {
        &mut self.prefix
    }

    pub fn proper_name_words(&self) -> Vec<u16> {
        self.prefix[0x2c..0x4c]
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .take_while(|word| *word != 0)
            .collect()
    }

    pub fn ranking_key(&self) -> u8 {
        self.prefix[0x57]
    }

    pub fn recruited(&self) -> bool {
        self.prefix[0x10] & 0x10 != 0
    }
    pub fn armor_model(&self) -> u8 {
        self.prefix[0x77]
    }
    pub fn set_armor_model(&mut self, value: u8) {
        self.prefix[0x77] = value;
    }

    pub fn money(&self) -> u32 {
        u32::from_le_bytes([
            self.prefix[0x5c],
            self.prefix[0x5d],
            self.prefix[0x5e],
            self.prefix[0x5f],
        ])
    }
    pub fn set_money(&mut self, value: u32) {
        self.prefix[0x5c..0x60].copy_from_slice(&value.to_le_bytes());
    }
    pub fn to_bytes(&self) -> [u8; PERSONAL_BYTES] {
        let mut bytes = [0; PERSONAL_BYTES];
        bytes[..0x84].copy_from_slice(&self.prefix);
        for (record, destination) in self.inventory.first[..NATIVE_SPECIAL]
            .iter()
            .chain(&self.inventory.second[..NATIVE_NORMAL])
            .zip(bytes[0x84..].as_chunks_mut::<4>().0.iter_mut())
        {
            destination.copy_from_slice(&record.0);
        }
        bytes
    }
}

fn native_layout(build: GameBuild) -> io::Result<SaveLayout> {
    SaveLayout::for_build(build)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Invalid game source"))
}

/// All 305 personal blocks, cleared when the person manager initializes.
/// Other person fields, schedule release and save population are not modeled here.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PersonalStore {
    records: Vec<PersonalData>,
    /// SHA-256 of the complete 305-record byte image. Playback publishes the
    /// same personal state on almost every Run; retaining the digest here keeps
    /// that publication from re-encoding and re-hashing 174,460 immutable
    /// bytes every time. Every mutable entry point clears it before returning.
    #[serde(skip)]
    digest: OnceLock<[u8; 32]>,
}

impl PartialEq for PersonalStore {
    fn eq(&self, other: &Self) -> bool {
        self.records == other.records
    }
}

impl Eq for PersonalStore {}

impl PersonalStore {
    /// First personal copy pass on the title screen. Input is the
    /// already-decoded memory-card save image, not a raw card file.
    /// Format/version validation and surrounding restoration are caller duties.
    /// Record0 is untouched; complete span validation precedes mutation.
    pub fn restore_title_personal_copy(&mut self, image: &[u8]) -> io::Result<()> {
        self.restore_title_personal_copy_for_build(image, GameBuild::Usa)
    }

    pub fn restore_title_personal_copy_for_build(
        &mut self,
        image: &[u8],
        build: GameBuild,
    ) -> io::Result<()> {
        let stride = native_layout(build)?.personal_stride;
        let source = image
            .get(PERSONAL_OFFSET + stride..PERSONAL_OFFSET + PERSONAL_COUNT * stride)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "title personal copy span truncated",
                )
            })?;
        self.digest.take();
        for (target, bytes) in self
            .records
            .iter_mut()
            .skip(1)
            .zip(source.chunks_exact(stride))
        {
            *target = PersonalData::from_native_bytes(bytes, build)?;
        }
        Ok(())
    }

    /// Later title pass. Restore only bits 3..4 of personal field 11 from the
    /// saved record; intervening work may have changed other bits.
    pub fn restore_title_personal_mode_bits(&mut self, image: &[u8]) -> io::Result<()> {
        self.restore_title_personal_mode_bits_for_build(image, GameBuild::Usa)
    }

    pub fn restore_title_personal_mode_bits_for_build(
        &mut self,
        image: &[u8],
        build: GameBuild,
    ) -> io::Result<()> {
        let stride = native_layout(build)?.personal_stride;
        let source = image
            .get(PERSONAL_OFFSET + stride..PERSONAL_OFFSET + PERSONAL_COUNT * stride)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "title personal mode span truncated",
                )
            })?;
        self.digest.take();
        for (target, bytes) in self
            .records
            .iter_mut()
            .skip(1)
            .zip(source.chunks_exact(stride))
        {
            target.prefix[0x11] = (target.prefix[0x11] & !0x18) | (bytes[0x11] & 0x18);
        }
        Ok(())
    }
    pub fn cleared() -> io::Result<Self> {
        let mut records = Vec::new();
        records
            .try_reserve_exact(PERSONAL_COUNT)
            .map_err(io::Error::other)?;
        records.resize_with(PERSONAL_COUNT, PersonalData::cleared);
        Ok(Self {
            records,
            digest: OnceLock::new(),
        })
    }

    pub fn from_parameter_bytes(bytes: &[u8], include_zero: bool) -> io::Result<Self> {
        let expected = PERSONAL_COUNT * PERSONAL_BYTES;
        if bytes.len() != expected {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "character parameter table is {} bytes; expected {expected}",
                    bytes.len()
                ),
            ));
        }
        let mut store = Self::cleared()?;
        let first = usize::from(!include_zero);
        for (target, source) in store
            .records
            .iter_mut()
            .skip(first)
            .zip(bytes.as_chunks::<PERSONAL_BYTES>().0.iter().skip(first))
        {
            *target = PersonalData::from_bytes(source)?;
        }
        Ok(store)
    }
    pub fn get(&self, character: u32) -> Option<&PersonalData> {
        self.records.get(character as usize)
    }
    pub fn get_mut(&mut self, character: u32) -> Option<&mut PersonalData> {
        self.digest.take();
        self.records.get_mut(character as usize)
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = &PersonalData> {
        self.records.iter()
    }

    /// Native image digest extended only when expanded inventory slots are used.
    ///
    /// The cache is representation only: equality ignores whether it has been
    /// populated, clones may carry it across checkpoints, and every method that
    /// can expose mutable record state invalidates it first. Signed bytes and
    /// unused bytes enter unchanged through [`PersonalData::to_bytes`].
    pub fn digest(&self) -> &[u8; 32] {
        self.digest.get_or_init(|| {
            let mut hasher = lycoris_core::digest::Digest::new();
            for person in &self.records {
                hasher.update(&person.to_bytes());
            }
            for (id, person) in self.records.iter().enumerate() {
                for (index, item) in person.inventory.extra_slots().enumerate() {
                    if item.0 != [0; 4] {
                        hasher.update(&(id as u16).to_le_bytes());
                        hasher.update(&(index as u16).to_le_bytes());
                        hasher.update(&item.0);
                    }
                }
            }
            hasher.finish()
        })
    }

    pub fn retained_bytes(&self) -> usize {
        self.records.capacity() * std::mem::size_of::<PersonalData>()
    }
}
