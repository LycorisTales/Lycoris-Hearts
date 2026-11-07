use crate::{chain, fisp, item_parameters::ItemParameters};
use lycoris_core::{DiskIndex, GameBuild};
use serde::Serialize;
use std::{collections::BTreeSet, io};

pub const MAP_ID_LIMIT: u32 = 1000;

pub const MAP_BASE: u32 = 206;

pub const PARAMETER_BASE: u32 = 18;

pub const PARAMETER_KINDS: u32 = 8;

pub const DATA_INDEX: u32 = 5;

pub const PACKING_BASE: u32 = 2425;

/// What a disk file is, as the loader that addresses it says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, serde::Deserialize)]
pub enum Category {
    Map,
    Character,
    Weapon,
    Effect,
    Object,
    Other,
}

impl Category {
    pub const ALL: [Self; 6] = [
        Self::Map,
        Self::Character,
        Self::Weapon,
        Self::Effect,
        Self::Object,
        Self::Other,
    ];
    /// The name the browser tab and the report use.
    pub fn label(self) -> &'static str {
        match self {
            Self::Map => "Maps",
            Self::Character => "Characters",
            Self::Weapon => "Weapons",
            Self::Effect => "Effects",
            Self::Object => "Objects",
            Self::Other => "Other",
        }
    }
    /// The singular form, for one row's inspector.
    pub fn singular(self) -> &'static str {
        match self {
            Self::Map => "Map",
            Self::Character => "Character",
            Self::Weapon => "Weapon",
            Self::Effect => "Effect",
            Self::Object => "Object",
            Self::Other => "Other",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Band {
    /// Group index, the value the loader keeps in `v0` to pick a packing file.
    pub group: usize,
    pub category: Category,
    /// Lowest and highest in-game entity id the group accepts.
    pub first_id: u32,
    pub last_id: u32,
    /// The id the group subtracts before indexing (`s2`).
    pub bias: u32,
    /// The file number the group adds (`s3`).
    pub base: u32,
    pub evidence: &'static str,
}

impl Band {
    pub fn first_disk(&self) -> u32 {
        self.base + self.first_id - self.bias
    }
    pub fn last_disk(&self) -> u32 {
        self.base + self.last_id - self.bias
    }
    pub fn contains_disk(&self, disk: u32) -> bool {
        (self.first_disk()..=self.last_disk()).contains(&disk)
    }

    pub fn entity_of(&self, disk: u32) -> Option<u32> {
        self.contains_disk(disk)
            .then(|| self.bias + disk - self.base)
    }
}

/// The five groups shared by every supported build. Each row describes its category assignment.
const BANDS: [Band; 5] = [
    Band {
        group: 0,
        category: Category::Character,
        first_id: 1,
        last_id: 304,
        bias: 0,
        base: 1206,
        evidence: "entity file lookup group 0 (debug 002C2260 bound 305, 002C2270 base 1206; retail 002A9C00/002A9C10): disk = 1206 + id. Character: the group the script character-abstraction gate bounds at id < 305 (set equiped item by index debug 002ADC64), and every one of its packages carries the CharaAttrData face data the engine gates a face on (debug 002C8AA0 / 002C8AE0).",
    },
    Band {
        group: 1,
        category: Category::Character,
        first_id: 1001,
        last_id: 1176,
        bias: 1000,
        base: 1511,
        evidence: "entity file lookup group 1 (debug 002C2278/002C2280 bounds 1001/1177, 002C228C bias -1000, 002C2294 base 1511): disk = 1511 + (id - 1000). Character: the second group whose packages carry CharaAttrData face data (151 of 222 on USA, none in any other group but two group-2 conflicts); no equipment or effect path reaches it.",
    },
    Band {
        group: 2,
        category: Category::Object,
        first_id: 2001,
        last_id: 2250,
        bias: 2000,
        base: 1688,
        evidence: "entity file lookup group 2 (debug 002C2298/002C22A0 bounds 2001/2251, 002C22AC bias -2000, 002C22B4 base 1688): disk = 1688 + (id - 2000). Object: the only group no dedicated subsystem addresses. Its packages carry no face data (275 of 277 on USA), the equipment gate rejects its ids, and most carry no emitter; they reach the scene through the generic create character path a script supplies an id to (command 20, debug 002F2C20). The two face-bearing exceptions are reported as conflicts.",
    },
    Band {
        group: 3,
        category: Category::Weapon,
        first_id: 3001,
        last_id: 3186,
        bias: 3000,
        base: 1939,
        evidence: "entity file lookup group 3 (debug 002C22B8/002C22C0 bounds 3001/3187, 002C22CC bias -3000, 002C22D4 base 1939): disk = 1939 + (id - 3000). Weapon: set character number (debug 002AEEE0, retail 00297BC0) stores an equipment element's model number and requests its data only when 3001 <= number < 3187 (debug 002AEF04/002AEF10, retail 00297BE4/00297BF0), so exactly this group is the equipment band; the shipped item table (disk 23) populates 173 of its 186 packages.",
    },
    Band {
        group: 4,
        category: Category::Effect,
        first_id: 4001,
        last_id: 4299,
        bias: 4000,
        base: 2126,
        evidence: "entity file lookup group 4 (debug 002C22D8/002C22E0 bounds 4001/4300, 002C22EC bias -4000, 002C22F4 base 2126): disk = 2126 + (id - 4000). Effect: the group setup ground effect character creates from (debug 002AB61C/002AB650, retail 0029441C/00294450, hard-coded entity 4014), carrying 241 of the corpus's emitter packages and 645 of its LCTP emitters, and no face data at all.",
    },
];

pub fn bands(build: GameBuild) -> &'static [Band; 5] {
    match build {
        GameBuild::Usa | GameBuild::Japan | GameBuild::Debug | GameBuild::Unknown => &BANDS,
    }
}

/// What [`classify`] concluded about one disk file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Classification {
    pub category: Category,
    /// The number the loader uses inside this category: the map id, or the
    /// group-relative entity index (`id - bias`) the packing file is keyed by.
    /// `None` when no loader formula addresses this file.
    pub id_in_category: Option<u32>,
    pub evidence: &'static str,
}

/// Which loader formula reaches `disk`, or [`Category::Other`] when none does.
///
/// This never guesses: an unaddressed file number is `Other` with the reason.
pub fn classify(disk: DiskIndex, build: GameBuild) -> Classification {
    let disk = disk.0;
    if (MAP_BASE..MAP_BASE + MAP_ID_LIMIT).contains(&disk) {
        return Classification {
            category: Category::Map,
            id_in_category: Some(disk - MAP_BASE),
            evidence: "get map file number (debug 002C1340, retail 002A9000): map ids below 1000 only (002C1344), disk = map + 206 (002C1368).",
        };
    }
    for band in bands(build) {
        if let Some(entity) = band.entity_of(disk) {
            return Classification {
                category: band.category,
                id_in_category: Some(entity - band.bias),
                evidence: band.evidence,
            };
        }
    }
    if disk == DATA_INDEX {
        return Classification {
            category: Category::Other,
            id_in_category: None,
            evidence: "load data index (debug 002C28D0) reads disk 5 as the datacenter index; it addresses packages, it is not one.",
        };
    }
    if (PARAMETER_BASE..PARAMETER_BASE + PARAMETER_KINDS).contains(&disk) {
        return Classification {
            category: Category::Other,
            id_in_category: Some(disk - PARAMETER_BASE),
            evidence: "load chara parameter data (debug 002C2B20, retail 002AA490): parameter kind = disk - 18, kinds 0..7 only. Kind 5 is the item table.",
        };
    }
    if bands(build).iter().any(|band| band.base == disk) {
        return Classification {
            category: Category::Other,
            id_in_category: None,
            evidence: "A entity file lookup group base, not a file: the loader adds the base to a non-zero group-relative index, and neither shipped disc has this file number.",
        };
    }
    if disk > PACKING_BASE {
        return Classification {
            category: Category::Other,
            id_in_category: Some(disk - PACKING_BASE),
            evidence: "load packing file (debug 002C26C0): packing number = disk - 2425. A packing file holds many members and is not a model package; its members are not addressed by a file number.",
        };
    }
    Classification {
        category: Category::Other,
        id_in_category: None,
        evidence: "No loader formula in the inspected overlays addresses this file number.",
    }
}

pub const CHARA_ATTR_MAGIC: [u8; 4] = *b"RCAD";

pub const CHARA_ATTR_FLAGS: usize = 0x09;

pub const CHARA_ATTR_EYE_FLAGS: usize = 0x0a;

pub const CHRFM_OFFSET_FIELD: usize = 0x14;
/// Bytes the fields this module reads require to exist.
pub const CHARA_ATTR_MINIMUM: usize = CHRFM_OFFSET_FIELD + 4;

pub const CHRFM_COUNT_FIELD: usize = 0x04;

/// The CharaAttrData header, when a decompressed block is one.
///
/// Every entity package on both discs carries this block, so its presence
/// proves nothing on its own. [`CharaAttrData::is_face`] is the character test:
/// it is the same gate the engine applies before it builds a face at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CharaAttrData {
    pub bytes: usize,

    pub face_morph: bool,

    pub attach_flag: bool,
    /// `+0x0A` bit 0: the package has eye control data.
    pub eye_control: bool,
    /// `Some` only when `face_morph` is set and the table is inside the block.
    pub chrfm: Option<Chrfm>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Chrfm {
    pub offset: usize,
    pub blink_interval_base: u16,
    pub blink_interval_range: u16,
    pub expressions: u16,
}

impl CharaAttrData {
    pub fn is_face(&self) -> bool {
        self.chrfm.is_some() || self.eye_control
    }
}

pub fn chara_attr_data(block: &[u8]) -> Option<CharaAttrData> {
    if block.len() < CHARA_ATTR_MINIMUM || block.get(..4)? != CHARA_ATTR_MAGIC {
        return None;
    }
    let flags = *block.get(CHARA_ATTR_FLAGS)?;
    let face_morph = flags & 0x80 != 0;
    let chrfm = face_morph
        .then(|| {
            let offset = usize::try_from(u32::from_le_bytes([
                *block.get(CHRFM_OFFSET_FIELD)?,
                *block.get(CHRFM_OFFSET_FIELD + 1)?,
                *block.get(CHRFM_OFFSET_FIELD + 2)?,
                *block.get(CHRFM_OFFSET_FIELD + 3)?,
            ]))
            .ok()?;
            let table = block.get(offset..offset.checked_add(CHRFM_COUNT_FIELD + 2)?)?;
            Some(Chrfm {
                offset,
                blink_interval_base: u16::from_le_bytes([*table.first()?, *table.get(1)?]),
                blink_interval_range: u16::from_le_bytes([*table.get(2)?, *table.get(3)?]),
                expressions: u16::from_le_bytes([*table.get(4)?, *table.get(5)?]),
            })
        })
        .flatten();
    Some(CharaAttrData {
        bytes: block.len(),
        face_morph,
        attach_flag: flags & 0x20 != 0,
        eye_control: *block.get(CHARA_ATTR_EYE_FLAGS)? & 1 != 0,
        chrfm,
    })
}

pub fn particle_emitters(package: &[u8], segment_limit: usize) -> io::Result<usize> {
    Ok(chain::segments(package, segment_limit)?
        .iter()
        .filter(|segment| segment.magic == fisp::EMITTER_MAGIC)
        .count())
}

pub const SECOND_MODEL_FIELD: usize = 0x02;

pub const EQUIPMENT_MODEL_FIRST: u32 = 3001;
pub const EQUIPMENT_MODEL_LIMIT: u32 = 3187;

/// The entity ids the shipped item-parameter table names as equipment models,
/// after `SetModelingNumber`'s own range gate.
///
/// Both element slots of every record are read, as the engine does; zero means
/// "no model" in its own test, and anything outside
/// [`EQUIPMENT_MODEL_FIRST`]`..`[`EQUIPMENT_MODEL_LIMIT`] never reaches a load.
/// Reading stops at the first record outside the table.
pub fn equipment_model_ids(table: &ItemParameters<'_>, record_limit: u32) -> BTreeSet<u32> {
    let mut ids = BTreeSet::new();
    for item in 0..record_limit {
        let Ok(record) = table.record(item) else {
            break;
        };
        let bytes = record.bytes();
        for slot in 0..2usize {
            let offset = slot * SECOND_MODEL_FIELD;
            let value = u32::from(u16::from_le_bytes([bytes[offset], bytes[offset + 1]]));
            if (EQUIPMENT_MODEL_FIRST..EQUIPMENT_MODEL_LIMIT).contains(&value) {
                ids.insert(value);
            }
        }
    }
    ids
}

/// Facts a package's own bytes carry, gathered by the caller that can read it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct PackageFacts {
    /// The CharaAttrData block at `<disk>#0.<slot>/0~0`, when there is one.
    pub chara_attr_data: Option<CharaAttrData>,
    /// `LCTP` segments in the model chain at `<disk>#0.<slot>/1~0`.
    pub particle_emitters: usize,
    /// The shipped item table names this entity as an equipment model.
    pub named_by_item_table: bool,
}

/// What a package's own bytes prove, independently of its file number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum StructuralProof {
    FaceData,
    /// The shipped item table names this entity as an equipment model.
    EquipmentModel,
    /// At least one `LCTP` particle emitter.
    ParticleEmitter,
}

/// How much a proof settles. Only an [`Strength::Exclusive`] proof can make a
/// row a conflict; a corroborating one can appear on more than one category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Strength {
    Exclusive,
    Corroborating,
}

impl StructuralProof {
    pub fn proves(self) -> Category {
        match self {
            Self::FaceData => Category::Character,
            Self::EquipmentModel => Category::Weapon,
            Self::ParticleEmitter => Category::Effect,
        }
    }
    pub fn strength(self) -> Strength {
        match self {
            Self::FaceData => Strength::Exclusive,
            // Group 3 is already settled by SetModelingNumber's own range gate,
            // and a character or a weapon may carry an emitter of its own, so
            // neither of these settles a category on its own.
            Self::EquipmentModel | Self::ParticleEmitter => Strength::Corroborating,
        }
    }
    pub fn evidence(self) -> &'static str {
        match self {
            Self::FaceData => {
                "Kods slot 0 of the modelling entry decompresses to a RCAD CharaAttrData block (develop chara modeling data debug 002C4980, set chara attr data ptr debug 002981FC) whose +0x09 bit 7 CHRFM table (debug 002C8AA0) or +0x0A bit 0 eye control (debug 002C8AE0) is present. Every entity package carries the block; only a character carries the face data inside it."
            }
            Self::EquipmentModel => {
                "The shipped item-parameter table (disk 23) names this entity at record +0x00 or +0x02 and set modeling number (debug 002AEEE0) accepts it."
            }
            Self::ParticleEmitter => {
                "The model chain carries LCTP particle emitters, the only input to create particles (debug 00248490)."
            }
        }
    }
}

/// One structural finding about a package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Confirmation {
    pub proof: StructuralProof,
    pub proves: Category,
    pub strength: Strength,
    /// The proof agrees with the file number's category.
    pub agrees: bool,
    pub evidence: &'static str,
}

impl Confirmation {
    /// An exclusive proof that disagrees with the formula. Reported as such;
    /// the row is never silently moved to another category.
    pub fn is_conflict(&self) -> bool {
        !self.agrees && self.strength == Strength::Exclusive
    }
}

/// Compare what the package proves against what its file number says.
pub fn confirm(classification: &Classification, facts: &PackageFacts) -> Vec<Confirmation> {
    let mut found = Vec::new();
    let mut push = |proof: StructuralProof| {
        found.push(Confirmation {
            proof,
            proves: proof.proves(),
            strength: proof.strength(),
            agrees: proof.proves() == classification.category,
            evidence: proof.evidence(),
        });
    };
    if facts
        .chara_attr_data
        .is_some_and(|attributes| attributes.is_face())
    {
        push(StructuralProof::FaceData);
    }
    if facts.named_by_item_table {
        push(StructuralProof::EquipmentModel);
    }
    if facts.particle_emitters != 0 {
        push(StructuralProof::ParticleEmitter);
    }
    found
}

#[cfg(test)]
#[path = "../tests/unit/catalog/tests.rs"]
mod tests;
