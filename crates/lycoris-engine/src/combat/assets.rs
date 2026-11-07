//! Immutable combat inputs admitted at the session preparation boundary.
//!
//! The engine does not read the disc. The production asset provider fills this
//! snapshot from the native parameter, technique and character AI archives.
//! Every mutable combat cursor belongs to World and is checkpointed there.

use lycoris_formats::apc::{ApcFile, ApcGroup};
use std::{collections::BTreeMap, io, sync::Arc};

#[serde_with::serde_as]
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BattleSourceTables {
    pub source_revision: String,
    /// Content digest of the admitted tables and their native addressing.
    pub content_digest: [u8; 32],
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    pub person_parameters: Arc<[u8]>,
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    pub enemy_parameters: Arc<[u8]>,
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    pub item_parameters: Arc<[u8]>,
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    pub experience_growth: Arc<[u8]>,
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    pub item_attacks: Arc<[u8]>,
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    pub tactics: Arc<[u8]>,
    #[serde_as(as = "crate::snapshot::Shared")]
    pub skill_effects: Arc<[[u32; 6]]>,
    pub hero_weapon_thresholds: [[u16; 11]; 4],
    /// Resident step0_00 USA 0x372680: four rows of five u16 flag bases.
    pub hero_combo_presets: [[u16; 5]; 4],
    /// Resident stOrder 0x372630, excluding the terminating character-zero row.
    pub permanent_character_orders: Vec<[u16; 4]>,
    /// ActionStandard::Attach addresses USA3F3410 with the RCAD four-bit
    /// weight selector. Rows11..15 retain its actual adjacent-data reads.
    pub fall_coefficients: [[u32; 2]; 16],
    /// USA step1_02 3F2E08..3F2F20: native battle window object descriptors.
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    pub battle_window_descriptors: Arc<[u8]>,
    /// USA step1_02 3F2CC0..3F3D68: battle UI literals and pointer tables.
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    pub battle_window_native: Arc<[u8]>,
    /// USA disc31 step2_01 401480..401680: Results descriptors and state PMFs.
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    pub results_window_native: Arc<[u8]>,
    /// Decoded native OtherData4 member2, the Results skill-name RMF container.
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    pub results_skill_names: Arc<[u8]>,
    /// USA step1_02 3F1CB0: MakePutEffect's seven immutable descriptors.
    pub put_effect_descriptors: [[u32; 4]; 7],
    /// Original OtherData2 members used by battle menus and descriptions.
    #[serde_as(as = "BTreeMap<_, crate::snapshot::SharedBytes>")]
    pub battle_window_text: BTreeMap<u16, Arc<[u8]>>,
    /// Original disc-183 Kods slot numbering, including holes and aliases.
    #[serde_as(as = "Vec<Option<crate::snapshot::Shared>>")]
    pub attacks: Vec<Option<Arc<ApcFile>>>,
}

impl BattleSourceTables {
    pub fn attack(&self, slot: u16, keys: [u8; 3]) -> Option<&ApcGroup> {
        self.attacks.get(usize::from(slot))?.as_ref()?.select(keys)
    }

    pub fn person(&self, character: u16) -> io::Result<&[u8]> {
        let start = usize::from(character)
            .checked_mul(crate::personal::PERSONAL_BYTES)
            .ok_or_else(|| io::Error::other("battle person extent overflow"))?;
        self.person_parameters
            .get(start..start + crate::personal::PERSONAL_BYTES)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "battle person outside source table",
                )
            })
    }

    /// USA ParamStandard::Initialize scans from id-1000, stopping at a zero
    /// key, and retries variant zero only after the requested variant misses.
    pub fn enemy(&self, character: u16, variant: u8) -> io::Result<&[u8; 0x6c]> {
        let start = character.checked_sub(1000).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "battle enemy id below 1000")
        })?;
        let records = self.enemy_parameters.as_chunks::<0x6c>().0;
        let scan = |wanted| {
            records
                .iter()
                .skip(usize::from(start))
                .take_while(|row| u16::from_le_bytes([row[0x26], row[0x27]]) != 0)
                .find(|row| {
                    u16::from_le_bytes([row[0x26], row[0x27]]) == character
                        && ((u16::from_le_bytes([row[0x10], row[0x11]]) >> 5) & 15)
                            == u16::from(wanted)
                })
        };
        scan(variant).or_else(|| scan(0)).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("battle enemy {character} variant {variant} absent from source"),
            )
        })
    }

    pub fn retained_bytes(&self) -> usize {
        // Parsed technique allocations are shared by aliased slots. Count each
        // Arc target once without making pointer identity part of game state.
        let mut members = BTreeMap::new();
        for member in self.attacks.iter().flatten() {
            members.entry(Arc::as_ptr(member)).or_insert(member);
        }
        self.source_revision.capacity()
            + self.person_parameters.len()
            + self.enemy_parameters.len()
            + self.item_parameters.len()
            + self.experience_growth.len()
            + self.item_attacks.len()
            + self.tactics.len()
            + self.battle_window_descriptors.len()
            + self.battle_window_native.len()
            + self.results_window_native.len()
            + self.results_skill_names.len()
            + self
                .battle_window_text
                .values()
                .map(|text| text.len())
                .sum::<usize>()
            + std::mem::size_of_val(self.skill_effects.as_ref())
            + self.permanent_character_orders.capacity() * std::mem::size_of::<[u16; 4]>()
            + self.attacks.capacity() * std::mem::size_of::<Option<Arc<ApcFile>>>()
            + members
                .values()
                .map(|file| file.retained_bytes())
                .sum::<usize>()
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for word in self.content_digest.as_chunks::<4>().0 {
            fold(u32::from_le_bytes(*word));
        }
        fold(self.battle_window_descriptors.len() as u32);
        for bytes in self.battle_window_descriptors.chunks(4) {
            let mut word = [0; 4];
            word[..bytes.len()].copy_from_slice(bytes);
            fold(u32::from_le_bytes(word));
        }
        fold(self.battle_window_native.len() as u32);
        for bytes in self.battle_window_native.chunks(4) {
            let mut word = [0; 4];
            word[..bytes.len()].copy_from_slice(bytes);
            fold(u32::from_le_bytes(word));
        }
        for bytes in [&self.results_window_native, &self.results_skill_names] {
            fold(bytes.len() as u32);
            for chunk in bytes.chunks(4) {
                let mut word = [0; 4];
                word[..chunk.len()].copy_from_slice(chunk);
                fold(u32::from_le_bytes(word));
            }
        }
        for descriptor in self.put_effect_descriptors {
            for value in descriptor {
                fold(value);
            }
        }
        fold(self.battle_window_text.len() as u32);
        for (member, bytes) in &self.battle_window_text {
            fold(u32::from(*member));
            fold(bytes.len() as u32);
            for chunk in bytes.chunks(4) {
                let mut word = [0; 4];
                word[..chunk.len()].copy_from_slice(chunk);
                fold(u32::from_le_bytes(word));
            }
        }
    }
}
