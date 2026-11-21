//! A thin audio-side adapter over the formats-owned SEQW container reader.
//!
//! The container, the instrument/zone records, the sequence bank and the
//! datacenter sound index all live in [`lycoris_formats::seqw`]; this module
//! adds only what needs the audio crate's own codec — grouping an instrument's
//! stored extent by whole ADPCM blocks — and keeps the `Bank`/`Sample` spelling
//! the ADPCM corpus command and its fixtures already use.
//!
//! Nothing here parses bytes. When the SEQW reader gains a caller that wants
//! zones, sequences or round-trip sections it should use
//! [`lycoris_formats::seqw::Seqw`] directly rather than growing this shim.
use crate::adpcm;
use lycoris_formats::seqw::Seqw;
use std::{io, sync::Arc};

pub use lycoris_formats::seqw::{
    DATACENTER_INDEX, Instrument as Sample, KEEP_SE_DISK, MAP_DISK_BASE, MAP_ID_LIMIT,
    MAP_SEQW_SLOT, MapSlot, SOUND_KINDS, SOUND_SLOT_BIAS, SoundIndex, SoundKind, SoundTable,
    map_bank, map_disk,
};

/// A SEQW container viewed as a set of ADPCM bodies.
#[derive(Debug, Clone)]
pub struct Bank<'a>(Seqw<'a>);

impl<'a> Bank<'a> {
    pub fn parse(data: &'a [u8]) -> io::Result<Self> {
        Ok(Self(Seqw::parse(data)?))
    }
    /// The full container model, for callers that need more than bodies.
    pub fn container(&self) -> &Seqw<'a> {
        &self.0
    }
    pub fn wav_offset(&self) -> usize {
        self.0.wav_offset()
    }
    pub fn adpcm_offset(&self) -> usize {
        self.0.adpcm_offset()
    }
    /// Records the WAV header declares, which a truncated walk may not reach.
    pub fn declared_entries(&self) -> usize {
        self.0.declared_instruments()
    }
    pub fn samples(&self) -> &[Sample] {
        self.0.instruments()
    }
    /// The whole stored ADPCM area, padding included.
    pub fn adpcm_area(&self) -> &'a [u8] {
        self.0.adpcm_area()
    }
    /// One record's stored body. Empty aliases share a range and report zero.
    pub fn body(&self, index: usize) -> io::Result<&'a [u8]> {
        self.0.body(index)
    }
    /// Bodies whose stored extent holds at least one whole ADPCM block.
    pub fn playable_bodies(&self) -> impl Iterator<Item = (usize, &'a [u8])> + '_ {
        (0..self.samples().len()).filter_map(move |index| {
            let body = self.body(index).ok()?;
            (body.len() >= adpcm::BLOCK_BYTES).then_some((index, body))
        })
    }
}

// --- resident SE banks ------------------------------------------------------

#[serde_with::serde_as]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SeBank {
    slot: i32,
    label: String,
    /// The bound body, saved once per allocation in a sound-driver snapshot.
    #[serde_as(as = "lycoris_core::snapshot::SharedBytes")]
    bytes: Arc<Vec<u8>>,
    // The raw body is immutable between admission and vocal replacement.
    // Retain its existing digest rather than rehash it at every source cut.
    bytes_sha256: [u8; 32],
    programs: Vec<BankProgram>,
    adpcm_offset: usize,
    adpcm_end: usize,
    voice_areas: Vec<std::ops::Range<usize>>,
}

/// One instrument record of a loaded bank with its zone chain already walked.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BankProgram {
    /// `WAV` record `+0x02`, the number a `C0` event plus controller `0x20`
    /// selects.
    pub program: u16,
    /// Position in the container's stored record order.
    pub instrument: usize,
    pub zones: Vec<lycoris_formats::seqw::Zone>,
}

impl SeBank {
    /// Take ownership of one container's bytes as bank slot `slot`.
    pub fn load(slot: i32, label: impl Into<String>, bytes: Vec<u8>) -> io::Result<Self> {
        Self::load_shared(slot, label, Arc::new(bytes))
    }
    pub fn load_shared(
        slot: i32,
        label: impl Into<String>,
        bytes: Arc<Vec<u8>>,
    ) -> io::Result<Self> {
        let (programs, adpcm_offset, adpcm_end) = {
            let container = Seqw::parse(&bytes)?;
            let mut programs = Vec::new();
            programs.try_reserve(container.instruments().len())?;
            for record in container.instruments() {
                programs.push(BankProgram {
                    program: record.program,
                    instrument: record.index,
                    zones: container.zones(record.index).unwrap_or_default(),
                });
            }
            let start = container.adpcm_offset();
            (programs, start, start + container.adpcm_bytes())
        };
        Ok(Self {
            slot,
            label: label.into(),
            bytes_sha256: lycoris_formats::sac::work::hash(&bytes),
            bytes,
            programs,
            adpcm_offset,
            adpcm_end,
            voice_areas: Vec::new(),
        })
    }
    pub fn slot(&self) -> i32 {
        self.slot
    }
    pub fn label(&self) -> &str {
        &self.label
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn programs(&self) -> &[BankProgram] {
        &self.programs
    }
    /// Re-parse the container. Sequence records and tracks are decoded through
    /// this, once per sound start, not per note.
    pub fn container(&self) -> io::Result<Seqw<'_>> {
        Seqw::parse(&self.bytes)
    }
    /// Looks up the halfword at record `+0x02`; the first
    /// match in stored order wins, so a duplicated program is unreachable.
    pub fn program(&self, program: u16) -> Option<&BankProgram> {
        self.programs.iter().find(|entry| entry.program == program)
    }

    /// Replace only explicitly classified vocal programs. The active bank's
    /// sequence commands, other instruments and original ADPCM area remain
    /// intact. Remapped alternate zone pointers own a separate bounded area.
    pub fn replace_voice_programs(
        &mut self,
        alternate: &SeBank,
        selected: &[u16],
    ) -> io::Result<usize> {
        let append_at = self.bytes.len();
        let mut replacements = Vec::new();
        for (index, program) in self.programs.iter().enumerate() {
            if !selected.contains(&program.program) {
                continue;
            }
            let other = alternate.program(program.program).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("alternate vocal program{} is missing", program.program),
                )
            })?;
            let mut zones = other.zones.clone();
            for zone in &mut zones {
                if let Some(offset) = zone.sample_offset {
                    if !(alternate.adpcm_offset..alternate.adpcm_end).contains(&offset) {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "alternate vocal zone points outside ADPCM",
                        ));
                    }
                    zone.sample_offset = Some(append_at + offset - alternate.adpcm_offset);
                }
            }
            replacements.push((index, zones));
        }
        if replacements.is_empty() {
            return Ok(0);
        }
        let area = &alternate.bytes[alternate.adpcm_offset..alternate.adpcm_end];
        if append_at.saturating_add(area.len()) > 128 * 1024 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::OutOfMemory,
                "localized bank exceeds byte budget",
            ));
        }
        let bytes = Arc::make_mut(&mut self.bytes);
        bytes.try_reserve(area.len())?;
        bytes.extend_from_slice(area);
        self.voice_areas.push(append_at..self.bytes.len());
        let count = replacements.len();
        for (index, zones) in replacements {
            self.programs[index].zones = zones;
        }
        self.bytes_sha256 = lycoris_formats::sac::work::hash(&self.bytes);
        Ok(count)
    }
    /// A zone's stored block chain: from its sample offset to the end of the
    /// declared ADPCM area. Where the chain stops is the flag byte's business,
    /// which [`crate::adpcm::Span`] reports and the voice decides.
    pub fn zone_body(&self, zone: &lycoris_formats::seqw::Zone) -> Option<&[u8]> {
        let start = zone.sample_offset?;
        if (self.adpcm_offset..self.adpcm_end).contains(&start) {
            return self.bytes.get(start..self.adpcm_end);
        }
        let area = self.voice_areas.iter().find(|area| area.contains(&start))?;
        self.bytes.get(start..area.end)
    }
}

/// Resident SE banks in load order. Program resolution searches every bank, allowing a sequence to
/// use another bank's zones. Replacing a bank preserves its position.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SeBankSet {
    banks: Vec<Option<SeBank>>,
    // Hashed sets save in key order, so one state always encodes the same.
    #[serde(serialize_with = "sorted_map")]
    file_banks: std::collections::HashMap<(i32, u32), usize>,
    #[serde(serialize_with = "sorted_set")]
    retired: std::collections::HashSet<i32>,
    file_programs_home_only: bool,
    resident_selection: std::collections::BTreeMap<i32, usize>,
}

fn sorted_map<S: serde::Serializer>(
    map: &std::collections::HashMap<(i32, u32), usize>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_map(map.iter().collect::<std::collections::BTreeMap<_, _>>())
}

fn sorted_set<S: serde::Serializer>(
    set: &std::collections::HashSet<i32>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(set.iter().collect::<std::collections::BTreeSet<_>>())
}

impl SeBankSet {
    pub fn new() -> Self {
        Self::default()
    }
    /// Dialogue file incarnations retained solely for a tail do not become
    /// program providers for a successor. Ordinary resident-bank search keeps
    /// its existing load order.
    pub(crate) fn isolate_file_programs(&mut self) {
        self.file_programs_home_only = true;
    }
    /// Install a bank, replacing whatever occupied the same slot.
    pub fn insert(&mut self, bank: SeBank) {
        self.retired.remove(&bank.slot);
        match self
            .banks
            .iter()
            .position(|held| held.as_ref().is_some_and(|held| held.slot == bank.slot))
        {
            Some(index) => self.banks[index] = Some(bank),
            None => self.banks.push(Some(bank)),
        }
    }

    pub fn insert_file(&mut self, source_bank: i32, alias: u32, mut bank: SeBank) {
        let key = (source_bank, alias);
        if self.file_banks.contains_key(&key) {
            return;
        }
        let index = self.banks.len();
        // Private identity only; never exposed as the game's pad/script state.
        bank.slot = i32::MIN + i32::try_from(index).expect("bank index fits i32");
        self.banks.push(Some(bank));
        self.file_banks.insert(key, index);
    }
    /// Keep the old body alive for voices while selecting the new resident
    /// pointer for new sequences and cross-bank program lookup.
    pub(crate) fn insert_resident_incarnation(
        &mut self,
        bank: SeBank,
        slots: usize,
        byte_limit: usize,
    ) -> io::Result<usize> {
        if self.retained_bytes().saturating_add(bank.bytes.len()) > byte_limit {
            return Err(io::Error::other(
                "native resident sound banks exceed byte budget",
            ));
        }
        let index = self
            .banks
            .iter()
            .position(Option::is_none)
            .unwrap_or(self.banks.len());
        if index >= slots {
            return Err(io::Error::other(
                "native resident sound bank slots are full",
            ));
        }
        self.retired.remove(&bank.slot);
        self.resident_selection.insert(bank.slot, index);
        if index == self.banks.len() {
            self.banks.push(Some(bank));
        } else {
            self.banks[index] = Some(bank);
        }
        Ok(index)
    }
    pub(crate) fn retained_bytes(&self) -> usize {
        self.retained_bytes_beside_bodies() + self.bodies().map(|body| body.len()).sum::<usize>()
    }
    /// Every held bank body; one allocation can be shared with another set.
    pub(crate) fn bodies(&self) -> impl Iterator<Item = &Arc<Vec<u8>>> {
        self.banks.iter().flatten().map(|bank| &bank.bytes)
    }
    /// [`Self::retained_bytes`] without the bank bodies themselves.
    pub(crate) fn retained_bytes_beside_bodies(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.banks.capacity() * std::mem::size_of::<Option<SeBank>>()
            + self
                .banks
                .iter()
                .flatten()
                .map(|bank| {
                    bank.label.capacity()
                        + bank.programs.capacity() * std::mem::size_of::<BankProgram>()
                        + bank
                            .programs
                            .iter()
                            .map(|program| {
                                program.zones.capacity()
                                    * std::mem::size_of::<lycoris_formats::seqw::Zone>()
                            })
                            .sum::<usize>()
                })
                .sum::<usize>()
            + (self.file_banks.capacity() + self.retired.capacity() + self.resident_selection.len())
                * 48
    }
    pub(crate) fn fold_future(&self, word: &mut dyn FnMut(u32)) {
        crate::voice::fold_usize(word, self.banks.len());
        for bank in &self.banks {
            word(u32::from(bank.is_some()));
            if let Some(bank) = bank {
                word(bank.slot as u32);
                for part in bank.bytes_sha256.as_chunks::<4>().0 {
                    word(u32::from_le_bytes(*part));
                }
                for program in &bank.programs {
                    word(u32::from(program.program));
                    for zone in &program.zones {
                        word(zone.sample_offset.map_or(u32::MAX, |offset| offset as u32));
                    }
                }
            }
        }
        let mut files: Vec<_> = self.file_banks.iter().collect();
        files.sort_by_key(|(key, _)| **key);
        word(files.len() as u32);
        for ((slot, alias), index) in files {
            word(*slot as u32);
            word(*alias);
            crate::voice::fold_usize(word, *index);
        }
        word(self.resident_selection.len() as u32);
        for (slot, index) in &self.resident_selection {
            word(*slot as u32);
            crate::voice::fold_usize(word, *index);
        }
        let mut retired: Vec<_> = self.retired.iter().copied().collect();
        retired.sort_unstable();
        word(retired.len() as u32);
        for slot in retired {
            word(slot as u32);
        }
        word(u32::from(self.file_programs_home_only));
    }
    pub fn file_index(&self, source_bank: i32, alias: u32) -> Option<usize> {
        self.file_banks.get(&(source_bank, alias)).copied()
    }
    /// Install a new file incarnation without replacing a live source. The
    /// caller collects only indexes no driver or mixer still references.
    pub(crate) fn insert_file_incarnation(
        &mut self,
        source_bank: i32,
        alias: u32,
        mut bank: SeBank,
        slots: usize,
        byte_limit: usize,
    ) -> io::Result<usize> {
        let bytes = self
            .banks
            .iter()
            .flatten()
            .map(|held| held.bytes.len())
            .sum::<usize>();
        if bytes.saturating_add(bank.bytes.len()) > byte_limit {
            return Err(io::Error::other(
                "retained voice sources exceed byte budget",
            ));
        }
        let index = self
            .banks
            .iter()
            .position(Option::is_none)
            .unwrap_or(self.banks.len());
        if index >= slots {
            return Err(io::Error::other("retained voice source slots are full"));
        }
        bank.slot = i32::MIN + i32::try_from(index).expect("bounded bank index fits i32");
        self.retired.remove(&bank.slot);
        if index == self.banks.len() {
            self.banks.push(Some(bank));
        } else {
            self.banks[index] = Some(bank);
        }
        self.file_banks.insert((source_bank, alias), index);
        Ok(index)
    }
    pub(crate) fn release_file_index(&mut self, index: usize) {
        if let Some(bank) = self.banks.get_mut(index).and_then(Option::take) {
            self.retired.remove(&bank.slot);
        }
        self.file_banks.retain(|_, held| *held != index);
        self.resident_selection.retain(|_, held| *held != index);
    }
    pub(crate) fn select_file_index(&mut self, bank: i32, alias: u32, index: usize) {
        debug_assert!(self.bank(index).is_some());
        self.file_banks.insert((bank, alias), index);
    }
    pub(crate) fn index_capacity(&self) -> usize {
        self.banks.len()
    }
    pub fn banks(&self) -> impl Iterator<Item = &SeBank> {
        self.banks
            .iter()
            .enumerate()
            .filter_map(|(index, bank)| bank.as_ref().map(|bank| (index, bank)))
            .filter(|(index, bank)| {
                !self.retired.contains(&bank.slot)
                    && self
                        .resident_selection
                        .get(&bank.slot)
                        .is_none_or(|selected| selected == index)
            })
            .map(|(_, bank)| bank)
    }
    /// Remove residency without shifting the indexes held by other live voices.
    pub fn retire(&mut self, slot: i32) {
        self.retired.insert(slot);
    }
    pub fn is_empty(&self) -> bool {
        self.banks().next().is_none()
    }
    /// The bank occupying one slot.
    pub fn slot(&self, slot: i32) -> Option<&SeBank> {
        self.banks().find(|bank| bank.slot == slot)
    }
    pub fn index_of_slot(&self, slot: i32) -> Option<usize> {
        if let Some(index) = self.resident_selection.get(&slot) {
            return (!self.retired.contains(&slot)).then_some(*index);
        }
        self.banks.iter().position(|bank| {
            bank.as_ref()
                .is_some_and(|bank| bank.slot == slot && !self.retired.contains(&slot))
        })
    }
    pub fn bank(&self, index: usize) -> Option<&SeBank> {
        self.banks
            .get(index)
            .and_then(Option::as_ref)
            .filter(|bank| !self.retired.contains(&bank.slot))
    }
    /// Resolve a program across every loaded bank, starting at the sequence's
    /// own bank and then walking the rest in load order. Returns the bank index
    /// and the record.
    pub fn resolve(&self, home: usize, program: u16) -> Option<(usize, &BankProgram)> {
        if let Some(entry) = self.bank(home).and_then(|bank| bank.program(program)) {
            return Some((home, entry));
        }
        self.banks
            .iter()
            .enumerate()
            .filter_map(|(index, bank)| bank.as_ref().map(|bank| (index, bank)))
            .filter(|(index, bank)| *index != home && !self.retired.contains(&bank.slot))
            .filter(|(index, bank)| {
                self.resident_selection
                    .get(&bank.slot)
                    .is_none_or(|selected| selected == index)
            })
            .filter(|(_, bank)| !self.file_programs_home_only || bank.slot >= -3)
            .find_map(|(index, bank)| bank.program(program).map(|entry| (index, entry)))
    }
}

#[cfg(test)]
#[path = "../tests/unit/bank/tests.rs"]
mod tests;
