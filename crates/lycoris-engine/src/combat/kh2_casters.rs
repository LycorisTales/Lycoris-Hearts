//! Mod feature `kh2-combo`'s attack effects: the casters Sora's motions
//! start (`m<i>_caster<k>_tick` and `_id`), the caster rows and effects of
//! his effect table, and the shared textures they sample.
//!
//! A caster row names a bone of Sora's; Jack's matching node stands in
//! ([`attach`]). KH2's world runs along the same axes as Jack's (x right,
//! y down, z forward); its units map onto Jack's by the retarget scale.
use super::kh2_trail::kh2_effects::{
    self, Dpd, DpdAssets, Image, Instance, Pax, PaxElement, Tex0, Texture, TexturePool, bundle,
};
use std::collections::BTreeMap;
use std::io;
use std::sync::Arc;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// Sora's height over Jack's: KH2 units per Jack unit is its inverse.
pub const SCALE: f32 = 81.590675 / 88.49;

/// What a caster row's bone stands for on Jack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attach {
    /// The character's own place and facing.
    Root,
    /// The weapon's tip, with the weapon's axes.
    WeaponTip,
    /// A skeleton node, by name; its axes stand in for the bone's.
    Node(&'static str),
    /// A body point (bone 0x4001 or 0x4009) on the character's place.
    Point(u32),
}

/// Jack's stand-in for Sora's bone `bone`, the node the retarget drives
/// from that bone's joint. `None` for bones with no stand-in.
pub fn attach(bone: i16) -> Option<Attach> {
    Some(match bone {
        0x4000 => Attach::Root,
        0x4001 | 0x4009 => Attach::Point(bone as u32),
        0x4003 => Attach::WeaponTip,
        0..=3 => Attach::Node("Bip01 Pelvis"),
        66 | 67 => Attach::Node("Bip01 Spine1"),
        78 => Attach::Node("Bip01 L UpperArm"),
        170 => Attach::Node("Bip01 R UpperArm"),
        85 | 86 => Attach::Node("Bip01 L Hand"),
        177 | 178 => Attach::Node("Bip01 R Hand"),
        10 | 11 => Attach::Node("Bip01 L Thigh"),
        39 | 40 => Attach::Node("Bip01 R Thigh"),
        12 => Attach::Node("Bip01 L Calf"),
        41 => Attach::Node("Bip01 R Calf"),
        13..=15 => Attach::Node("Bip01 L Foot"),
        42..=44 => Attach::Node("Bip01 R Foot"),
        18 => Attach::Node("Bip01 L Toe0"),
        47 => Attach::Node("Bip01 R Toe0"),
        _ => return None,
    })
}

/// The caster Quick Run starts at `level` (1 to 4): none at the first.
pub fn quick_run_caster(level: u8) -> Option<u16> {
    (level >= 2).then(|| 0x6c + u16::from(level))
}

/// The caster triggers and, once the host gives the effect file, the effects.
#[derive(Debug, Clone, PartialEq)]
pub struct Casters {
    /// Per motion (index into the combo's motions): `(tick, caster id)`.
    pub frames: Vec<Vec<(u16, u16)>>,
    pub effects: Option<CasterEffects>,
}

impl Casters {
    /// `None` when no motion starts a caster.
    pub fn from_settings(
        settings: &BTreeMap<String, i64>,
        motions: usize,
    ) -> io::Result<Option<Self>> {
        let small = |value: i64, key: &str| {
            u16::try_from(value).map_err(|_| invalid(format!("kh2-combo `{key}` out of range")))
        };
        let mut frames = Vec::with_capacity(motions);
        for m in 0..motions {
            let mut list = Vec::new();
            for k in 0.. {
                let tick = format!("m{m}_caster{k}_tick");
                let Some(&value) = settings.get(&tick) else {
                    break;
                };
                let id = format!("m{m}_caster{k}_id");
                let caster = settings
                    .get(&id)
                    .copied()
                    .ok_or_else(|| invalid(format!("kh2-combo is missing `{id}`")))?;
                list.push((small(value, &tick)?, small(caster, &id)?));
            }
            frames.push(list);
        }
        let sparks = settings
            .keys()
            .any(|key| key.starts_with('m') && key.contains("_hit") && key.ends_with("_spark"));
        if frames.iter().all(Vec::is_empty) && !sparks {
            return Ok(None);
        }
        Ok(Some(Self {
            frames,
            effects: None,
        }))
    }

    /// Caster ids motion `motion` starts at `tick`.
    pub fn starting(&self, motion: usize, tick: u16) -> impl Iterator<Item = u16> + '_ {
        self.frames
            .get(motion)
            .into_iter()
            .flatten()
            .filter(move |&&(t, _)| t == tick)
            .map(|&(_, id)| id)
    }

    /// Whether motion `motion` starts any caster.
    pub fn any(&self, motion: usize) -> bool {
        self.frames.get(motion).is_some_and(|list| !list.is_empty())
    }
}

/// Which effect table a row comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Table {
    /// Sora's own.
    Body,
    /// The rows his own lacks, from another of his tables.
    Form,
    /// The weapon's.
    Weapon,
    /// A spell's, by element and level.
    Spell(u8, u8),
}

/// One spell tier's effect table and its DPDs, read once.
struct SpellTable {
    pax: Pax,
    assets: Vec<DpdAssets>,
}

/// One weapon's effect table and its DPDs, read once.
struct WeaponTable {
    /// The Keyblade item it belongs to; `None` for the default weapon's.
    item: Option<u16>,
    pax: Arc<Pax>,
    assets: Vec<DpdAssets>,
    /// Its first DPD's number among every weapon table's DPDs, so a DPD
    /// number names one table's DPD whichever weapon is equipped.
    first_dpd: usize,
}

/// Sora's and the weapons' effect tables and the shared textures; the
/// weapon table is the equipped Keyblade's own, else the default weapon's.
#[derive(Clone)]
pub struct CasterEffects {
    pax: Arc<Pax>,
    common: Arc<Vec<Texture>>,
    /// Sora's DPDs read once, so an effect starts by copying models only.
    body: Arc<Vec<DpdAssets>>,
    /// The rows his own table lacks and their DPDs, when the file has them.
    form: Option<Arc<(Pax, Vec<DpdAssets>)>>,
    /// The default weapon's table first, then each Keyblade's own.
    weapons: Arc<Vec<WeaponTable>>,
    selected: usize,
    /// The spells' tables by element and level.
    spells: Arc<BTreeMap<(u8, u8), SpellTable>>,
}

impl PartialEq for CasterEffects {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.pax, &other.pax)
            && Arc::ptr_eq(&self.weapons, &other.weapons)
            && self.selected == other.selected
    }
}

impl std::fmt::Debug for CasterEffects {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CasterEffects")
            .field("rows", &self.pax.elements.len())
            .field("weapon_tables", &self.weapons.len())
            .field("weapon", &self.weapons[self.selected].item)
            .field("common_textures", &self.common.len())
            .finish_non_exhaustive()
    }
}

impl CasterEffects {
    /// From the mod's effect file (the pack's bundle): Sora's table, the
    /// default weapon's, the shared textures, and each Keyblade's own
    /// weapon table where the file has one.
    pub fn parse(file: &[u8]) -> io::Result<Self> {
        let pax = bundle::part(file, bundle::PLAYER_PAX)
            .ok_or_else(|| invalid("the effect file has no player effect table"))?;
        let weapon = bundle::part(file, bundle::WEAPON_PAX)
            .ok_or_else(|| invalid("the effect file has no weapon effect table"))?;
        let common = bundle::part(file, bundle::TEXCOMMON)
            .ok_or_else(|| invalid("the effect file has no shared textures"))?;
        let parse = |bytes: &[u8]| Pax::parse(bytes).map_err(|error| invalid(error.to_string()));
        let pax = parse(pax)?;
        let common = Dpd::parse(common).map_err(|error| invalid(error.to_string()))?;
        let form = bundle::part(file, bundle::PLAYER_FORM_PAX)
            .map(|bytes| -> io::Result<_> {
                let pax = parse(bytes)?;
                let assets = pax.dpx.dpds.iter().map(DpdAssets::new).collect();
                Ok(Arc::new((pax, assets)))
            })
            .transpose()?;
        let mut tables = vec![(None, parse(weapon)?)];
        let mut spells = BTreeMap::new();
        for (tag, bytes) in bundle::parts(file) {
            if (bundle::SPELL_PAX..bundle::SPELL_TIERS).contains(&tag) {
                let index = tag - bundle::SPELL_PAX;
                let pax = parse(bytes)?;
                let assets = pax.dpx.dpds.iter().map(DpdAssets::new).collect();
                spells.insert(
                    ((index / 4) as u8, (index % 4) as u8),
                    SpellTable { pax, assets },
                );
                continue;
            }
            if let Some(item) = tag
                .checked_sub(bundle::KEYBLADE_PAX)
                .and_then(|item| u16::try_from(item).ok())
            {
                tables.push((Some(item), parse(bytes)?));
            }
        }
        let mut first_dpd = 0;
        let weapons = tables
            .into_iter()
            .map(|(item, pax)| {
                let assets: Vec<DpdAssets> = pax.dpx.dpds.iter().map(DpdAssets::new).collect();
                let table = WeaponTable {
                    item,
                    pax: Arc::new(pax),
                    first_dpd,
                    assets,
                };
                first_dpd += table.assets.len();
                table
            })
            .collect();
        let body = pax.dpx.dpds.iter().map(DpdAssets::new).collect();
        Ok(Self {
            pax: Arc::new(pax),
            common: Arc::new(common.textures),
            body: Arc::new(body),
            form,
            weapons: Arc::new(weapons),
            selected: 0,
            spells: Arc::new(spells),
        })
    }

    /// The same tables with Keyblade `item`'s weapon table in use: its own
    /// when the file has one, else the default weapon's.
    pub fn with_keyblade(&self, item: Option<u16>) -> Self {
        let selected = item
            .and_then(|item| {
                self.weapons
                    .iter()
                    .position(|table| table.item == Some(item))
            })
            .unwrap_or(0);
        Self {
            selected,
            ..self.clone()
        }
    }

    /// The Keyblade whose own weapon table is in use; `None` for the
    /// default weapon's.
    pub fn keyblade(&self) -> Option<u16> {
        self.weapons[self.selected].item
    }

    fn table(&self, table: Table) -> Option<&Pax> {
        match table {
            Table::Body => Some(&self.pax),
            Table::Form => self.form.as_ref().map(|form| &form.0),
            Table::Weapon => Some(&self.weapons[self.selected].pax),
            Table::Spell(element, level) => self.spells.get(&(element, level)).map(|s| &s.pax),
        }
    }

    /// Whether the file carries the spell table of `element` at `level`.
    pub fn has_spell(&self, element: u8, level: u8) -> bool {
        self.spells.contains_key(&(element, level))
    }

    /// The caster row with id `caster` of the player's table, else of the
    /// rows his own lacks.
    pub fn row(&self, caster: u16) -> Option<&PaxElement> {
        self.caster(caster).map(|(_, row)| row)
    }

    /// [`Self::row`] with the table it comes from.
    pub fn caster(&self, caster: u16) -> Option<(Table, &PaxElement)> {
        [Table::Body, Table::Form].into_iter().find_map(|table| {
            let row = self.rows(table).iter().find(|e| e.id == caster)?;
            Some((table, row))
        })
    }

    /// The rows of a table.
    pub fn rows(&self, table: Table) -> &[PaxElement] {
        self.table(table).map_or(&[], |pax| &pax.elements)
    }

    /// A fresh instance of a table's DPX effect `effect` and the number of
    /// the DPD it lives in.
    pub fn start(&self, table: Table, effect: u16) -> Option<(Instance, usize)> {
        let dpx = &self.table(table)?.dpx;
        let e = dpx.effects.get(usize::from(effect))?;
        let dpd = e.dpd?;
        let (assets, first) = match table {
            Table::Body => (self.body.as_slice(), 0),
            Table::Form => (self.form.as_ref()?.1.as_slice(), 0),
            Table::Weapon => {
                let weapon = &self.weapons[self.selected];
                (weapon.assets.as_slice(), weapon.first_dpd)
            }
            Table::Spell(element, level) => {
                (self.spells.get(&(element, level))?.assets.as_slice(), 0)
            }
        };
        let instance = Instance::from_assets(assets.get(dpd)?, e.pdt as usize)?;
        Some((instance, first + dpd))
    }

    /// The image a TEX0 of a table's DPD number `dpd` samples.
    pub fn image(&self, table: Table, dpd: usize, tex0: &Tex0) -> Option<Image> {
        let own = match table {
            Table::Body => &self.pax.dpx.dpds.get(dpd)?.textures,
            Table::Form => &self.form.as_ref()?.0.dpx.dpds.get(dpd)?.textures,
            Table::Weapon => {
                let weapon = self.weapons.iter().find(|weapon| {
                    (weapon.first_dpd..weapon.first_dpd + weapon.assets.len()).contains(&dpd)
                })?;
                &weapon.pax.dpx.dpds.get(dpd - weapon.first_dpd)?.textures
            }
            Table::Spell(element, level) => {
                &self
                    .spells
                    .get(&(element, level))?
                    .pax
                    .dpx
                    .dpds
                    .get(dpd)?
                    .textures
            }
        };
        TexturePool {
            common: &self.common,
            own,
        }
        .image(tex0)
    }
}

/// The casters the combo data carries.
pub fn of(data: &super::kh2_combo::Data) -> Option<&Casters> {
    data.casters.as_ref()
}

/// The same, to attach the effects to.
pub fn of_mut(data: &mut super::kh2_combo::Data) -> Option<&mut Casters> {
    data.casters.as_mut()
}

pub use kh2_effects::caster;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_caster_frames() -> io::Result<()> {
        let settings: BTreeMap<String, i64> = [
            ("m1_caster0_tick", 18),
            ("m1_caster0_id", 35),
            ("m1_caster1_tick", 18),
            ("m1_caster1_id", 36),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), *v))
        .collect();
        let c = Casters::from_settings(&settings, 2)?.ok_or_else(|| invalid("none"))?;
        assert_eq!(c.frames, [vec![], vec![(18, 35), (18, 36)]]);
        assert_eq!(c.starting(1, 18).collect::<Vec<_>>(), [35, 36]);
        assert!(c.any(1) && !c.any(0));
        assert!(Casters::from_settings(&BTreeMap::new(), 2)?.is_none());
        assert_eq!(attach(0x4003), Some(Attach::WeaponTip));
        assert_eq!(attach(67), Some(Attach::Node("Bip01 Spine1")));
        Ok(())
    }
}
