//! Mod feature `kh2-combo`'s weapon trail: the tick windows each motion shows
//! it in, where its two points sit on Jack's blade, and the effect it plays.
//!
//! The effect's two points are `bone · (length · ratio, 0, 0, 1)` for the
//! caster row's two ratios. On Jack the bone is the weapon's attach node with
//! the blade along its −Y, and the length puts the far point on the blade's
//! end, so the near point keeps the effect's own base-to-tip proportion.
use crate::tail_effects::TailTexture;
use std::collections::BTreeMap;
use std::io;
use std::sync::Arc;

pub use kh2_effects;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// Thousandths in the table.
fn milli(value: i64) -> f32 {
    value as f32 / 1000.0
}

/// The trail's data: `m<i>_trail<k>_start`/`_end` windows (and `roll_`,
/// `guard_` and `success_` ones for the defensive moves), `trail_effect`,
/// `trail_ratio_a`/`_b` (thousandths) and `trail_blade<model>` (each weapon
/// model's blade end along −Y, thousandths).
#[derive(Debug, Clone, PartialEq)]
pub struct Trail {
    /// Per motion (index into the combo's motions): `start <= tick < end`.
    pub windows: Vec<Vec<(u16, u16)>>,
    /// Per defensive move (roll, guard, block), the same.
    pub defense: [Vec<(u16, u16)>; 3],
    /// The PAX caster row's DPX effect.
    pub effect_id: u16,
    pub ratio_a: f32,
    pub ratio_b: f32,
    /// Blade end distance from the grip, by weapon model.
    pub blades: BTreeMap<u16, f32>,
    /// The effect program, once the host has given its bytes.
    pub effect: Option<Effect>,
    /// Each Keyblade's own trail caster (`keyblade<item>_trail_effect`,
    /// `_trail_ratio_a`/`_b`), by item.
    pub keyblades: BTreeMap<u16, KeybladeTrail>,
}

/// A Keyblade's own trail caster row and effect.
#[derive(Debug, Clone, PartialEq)]
pub struct KeybladeTrail {
    pub effect_id: u16,
    pub ratio_a: f32,
    pub ratio_b: f32,
    pub effect: Option<Effect>,
}

/// The trail one weapon draws: its effect and its two points' ratios.
#[derive(Debug, Clone, Copy)]
pub struct TrailUse<'a> {
    pub effect: Option<&'a Effect>,
    pub ratio_a: f32,
    pub ratio_b: f32,
}

impl TrailUse<'_> {
    /// The trail's two points on a blade ending `tip` from the grip, as
    /// distances along the blade.
    pub fn points(&self, tip: f32) -> [f32; 2] {
        let length = tip / self.ratio_b.abs();
        [length * self.ratio_a.abs(), length * self.ratio_b.abs()]
    }
}

impl Trail {
    /// `None` when the table has no trail (`trail_effect` absent).
    pub fn from_settings(
        settings: &BTreeMap<String, i64>,
        motions: usize,
    ) -> io::Result<Option<Self>> {
        let Some(&effect) = settings.get("trail_effect") else {
            return Ok(None);
        };
        let get = |key: &str| {
            settings
                .get(key)
                .copied()
                .ok_or_else(|| invalid(format!("kh2-combo is missing `{key}`")))
        };
        let small = |value: i64, key: &str| {
            u16::try_from(value).map_err(|_| invalid(format!("kh2-combo `{key}` out of range")))
        };
        let list = |prefix: &str| -> io::Result<Vec<(u16, u16)>> {
            let mut list = Vec::new();
            for k in 0.. {
                let key = |name: &str| format!("{prefix}_trail{k}_{name}");
                let Some(&start) = settings.get(&key("start")) else {
                    break;
                };
                let end = get(&key("end"))?;
                list.push((small(start, "trail start")?, small(end, "trail end")?));
            }
            Ok(list)
        };
        let windows = (0..motions)
            .map(|index| list(&format!("m{index}")))
            .collect::<io::Result<_>>()?;
        let defense = [list("roll")?, list("guard")?, list("success")?];
        let ratio_a = milli(get("trail_ratio_a")?);
        let ratio_b = milli(get("trail_ratio_b")?);
        if ratio_b == 0.0 {
            return Err(invalid("kh2-combo `trail_ratio_b` must not be zero"));
        }
        let blades = settings
            .iter()
            .filter_map(|(key, &value)| {
                let model = key.strip_prefix("trail_blade")?.parse::<u16>().ok()?;
                Some((model, milli(value)))
            })
            .collect();
        let mut keyblades = BTreeMap::new();
        for (key, &value) in settings {
            let Some(item) = key
                .strip_prefix("keyblade")
                .and_then(|rest| rest.strip_suffix("_trail_effect"))
                .and_then(|item| item.parse::<u16>().ok())
            else {
                continue;
            };
            let ratio = |name: &str| get(&format!("keyblade{item}_trail_ratio_{name}")).map(milli);
            let ratio_b = ratio("b")?;
            if ratio_b == 0.0 {
                return Err(invalid(format!(
                    "kh2-combo `keyblade{item}_trail_ratio_b` must not be zero"
                )));
            }
            keyblades.insert(
                item,
                KeybladeTrail {
                    effect_id: small(value, key)?,
                    ratio_a: ratio("a")?,
                    ratio_b,
                    effect: None,
                },
            );
        }
        Ok(Some(Self {
            windows,
            defense,
            effect_id: small(effect, "trail_effect")?,
            ratio_a,
            ratio_b,
            blades,
            effect: None,
            keyblades,
        }))
    }

    /// Reads the effect programs from the mod's effect file: the default
    /// weapon's, and each Keyblade's from its own weapon table. A Keyblade
    /// whose table is not in the file keeps no effect of its own.
    pub fn attach_effects(&mut self, file: &[u8]) -> io::Result<()> {
        self.effect = Some(Effect::parse(file, self.effect_id)?);
        for (&item, keyblade) in self.keyblades.iter_mut() {
            let tag = kh2_effects::bundle::keyblade_pax(item);
            if let Some(pax) = kh2_effects::bundle::part(file, tag) {
                keyblade.effect = Some(Effect::parse(pax, keyblade.effect_id)?);
            }
        }
        Ok(())
    }

    /// The trail Keyblade `item` draws: its own caster where it has one,
    /// else the default weapon's.
    pub fn for_keyblade(&self, item: Option<u16>) -> TrailUse<'_> {
        match item.and_then(|item| self.keyblades.get(&item)) {
            Some(own) if own.effect.is_some() => TrailUse {
                effect: own.effect.as_ref(),
                ratio_a: own.ratio_a,
                ratio_b: own.ratio_b,
            },
            _ => TrailUse {
                effect: self.effect.as_ref(),
                ratio_a: self.ratio_a,
                ratio_b: self.ratio_b,
            },
        }
    }

    /// Whether motion `motion` shows the trail at `tick`.
    pub fn open(&self, motion: usize, tick: u16) -> bool {
        self.windows
            .get(motion)
            .is_some_and(|list| inside(list, tick))
    }

    /// Whether defensive move `defend` (1 roll, 2 guard, 3 block) shows the
    /// trail at `tick`.
    pub fn defense_open(&self, defend: u8, tick: u16) -> bool {
        usize::from(defend)
            .checked_sub(1)
            .and_then(|index| self.defense.get(index))
            .is_some_and(|list| inside(list, tick))
    }

    /// The trail's two points on a blade ending `tip` from the grip, as
    /// distances along the blade.
    pub fn points(&self, tip: f32) -> [f32; 2] {
        let length = tip / self.ratio_b.abs();
        [length * self.ratio_a.abs(), length * self.ratio_b.abs()]
    }
}

fn inside(list: &[(u16, u16)], tick: u16) -> bool {
    list.iter().any(|&(start, end)| start <= tick && tick < end)
}

/// The trail the combo data carries.
pub fn of(data: &super::kh2_combo::Data) -> Option<&Trail> {
    data.trail.as_ref()
}

/// The same, to attach the effect to.
pub fn of_mut(data: &mut super::kh2_combo::Data) -> Option<&mut Trail> {
    data.trail.as_mut()
}

/// The effect's DPD with its PDT, and its textures ready to draw.
#[derive(Clone)]
pub struct Effect {
    assets: Arc<kh2_effects::DpdAssets>,
    pdt: usize,
    /// The DPD's own textures, GS-scale RGBA.
    textures: Vec<Arc<TailTexture>>,
}

impl PartialEq for Effect {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.assets, &other.assets) && self.pdt == other.pdt
    }
}

impl std::fmt::Debug for Effect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Effect")
            .field("pdt", &self.pdt)
            .field("textures", &self.textures.len())
            .finish_non_exhaustive()
    }
}

impl Effect {
    /// From a PAX (the effect table of an `.a.fm` archive), or the pack's
    /// effect file holding it: DPX effect `id`.
    pub fn parse(pax: &[u8], id: u16) -> io::Result<Self> {
        let pax = kh2_effects::bundle::part(pax, kh2_effects::bundle::WEAPON_PAX).unwrap_or(pax);
        let pax = kh2_effects::Pax::parse(pax).map_err(|error| invalid(error.to_string()))?;
        let (dpd, pdt) = pax
            .dpx
            .effect_pdt(usize::from(id))
            .ok_or_else(|| invalid(format!("trail: no DPX effect {id}")))?;
        let textures = dpd.textures.iter().map(texture).collect();
        Ok(Self {
            assets: Arc::new(kh2_effects::DpdAssets::new(dpd)),
            pdt,
            textures,
        })
    }

    /// A fresh instance of the effect.
    pub fn start(&self) -> Option<kh2_effects::Instance> {
        kh2_effects::Instance::from_assets(&self.assets, self.pdt)
    }

    /// The DPD's own texture `index`.
    pub fn texture(&self, index: usize) -> Option<&Arc<TailTexture>> {
        self.textures.get(index)
    }
}

/// A DPD texture as GS-scale RGBA rows (alpha 0x80 opaque).
fn texture(texture: &kh2_effects::Texture) -> Arc<TailTexture> {
    let mut bytes = Vec::with_capacity(texture.indices.len() * 4);
    for &index in &texture.indices {
        let colour = texture
            .palette
            .get(texture.palette_slot(index))
            .copied()
            .unwrap_or([0; 4]);
        bytes.extend_from_slice(&colour);
    }
    let content_digest = lycoris_core::digest::Digest::digest_hex(&bytes);
    Arc::new(TailTexture {
        bytes: bytes.into(),
        content_digest,
        fis_offset: 0,
        csa: 0,
        width: u32::from(texture.width),
        height: u32::from(texture.height),
        raw_rgba: true,
        clamp: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(pairs: &[(&str, i64)]) -> BTreeMap<String, i64> {
        pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    #[test]
    fn reads_windows_and_places_points() -> io::Result<()> {
        let settings = table(&[
            ("trail_effect", 4),
            ("trail_ratio_a", -650),
            ("trail_ratio_b", -3700),
            ("trail_blade3001", 100_550),
            ("m0_trail0_start", 13),
            ("m0_trail0_end", 23),
            ("m1_trail0_start", 2),
            ("m1_trail0_end", 5),
            ("m1_trail1_start", 9),
            ("m1_trail1_end", 12),
            ("guard_trail0_start", 8),
            ("guard_trail0_end", 37),
        ]);
        let trail = Trail::from_settings(&settings, 3)?.ok_or_else(|| invalid("no trail"))?;
        assert_eq!(
            trail.windows,
            [vec![(13, 23)], vec![(2, 5), (9, 12)], vec![]]
        );
        assert!(!trail.open(0, 12) && trail.open(0, 13) && trail.open(0, 22));
        assert!(!trail.open(0, 23) && trail.open(1, 10) && !trail.open(2, 0));
        assert!(trail.defense_open(2, 8) && !trail.defense_open(2, 37));
        assert!(!trail.defense_open(3, 8) && !trail.defense_open(0, 8));
        let [base, tip] = trail.points(trail.blades[&3001]);
        assert!((tip - 100.55).abs() < 1e-3);
        assert!((base - 100.55 * 0.65 / 3.7).abs() < 1e-3);
        assert!(Trail::from_settings(&table(&[]), 3)?.is_none());
        Ok(())
    }

    #[test]
    fn reads_each_keyblades_own_caster() -> io::Result<()> {
        let mut settings = table(&[
            ("trail_effect", 4),
            ("trail_ratio_a", -650),
            ("trail_ratio_b", -3700),
            ("keyblade34_trail_effect", 3),
            ("keyblade34_trail_ratio_a", -500),
            ("keyblade34_trail_ratio_b", -4000),
        ]);
        let trail = Trail::from_settings(&settings, 1)?.ok_or_else(|| invalid("no trail"))?;
        let own = &trail.keyblades[&34];
        assert_eq!((own.effect_id, own.ratio_a, own.ratio_b), (3, -0.5, -4.0));
        assert_eq!(trail.keyblades.len(), 1);
        // Without its effect program a Keyblade draws the default trail.
        let used = trail.for_keyblade(Some(34));
        assert!(used.effect.is_none());
        assert_eq!((used.ratio_a, used.ratio_b), (-0.65, -3.7));
        assert_eq!(used.points(37.0), trail.points(37.0));
        settings.insert("keyblade34_trail_ratio_b".into(), 0);
        assert!(Trail::from_settings(&settings, 1).is_err());
        Ok(())
    }
}
