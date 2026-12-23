//! The Ether: an item that restores a share of Jack's MP, or shortens his MP
//! Charge while it runs.
//!
//! Its item record names [`EFFECT_ID`] with the share in percent as its
//! parameter. The effect reaches Jack's MP only; anyone else it is used on
//! gains nothing.
use super::kh2_magic::Mp;
use std::{collections::BTreeMap, io};

/// The effect number (group 9) an Ether's record names.
pub const EFFECT: u16 = 0x83;
pub const EFFECT_ID: u16 = 0x9000 | EFFECT;

/// Jack's person number.
pub const JACK: u32 = 1;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// The `ether_*` keys of the mod's table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ether {
    /// The Ether's item row.
    pub item: u16,
    /// The item whose battle set (how the item is used) the Ether borrows.
    /// Every shop that sells it sells the Ether too, listed after it.
    pub template: u16,
}

impl Ether {
    pub fn from_settings(settings: &BTreeMap<String, i64>) -> io::Result<Option<Self>> {
        let word = |key: &str| -> io::Result<Option<u16>> {
            settings
                .get(key)
                .map(|&value| {
                    u16::try_from(value)
                        .map_err(|_| invalid(format!("kh2-combo `{key}` out of range")))
                })
                .transpose()
        };
        match (word("ether_item")?, word("ether_template")?) {
            (Some(item), Some(template)) if item != template => Ok(Some(Self { item, template })),
            (None, None) => Ok(None),
            _ => Err(invalid(
                "kh2-combo needs both `ether_item` and `ether_template`, and they must differ",
            )),
        }
    }
}

/// The MP `share` restores of `max`: `share` hundredths of a percent,
/// rounded up.
pub fn restored(max: i32, share: u32) -> i32 {
    let amount = (i64::from(max.max(0)) * i64::from(share) + 9999) / 10000;
    amount.min(i64::from(i32::MAX)) as i32
}

/// Whether an Ether does anything for MP `mp`: it is refused while MP is
/// full and MP Charge is not running (`None` is full MP).
pub fn usable(mp: Option<Mp>) -> bool {
    mp.is_some_and(|mp| mp.charging() || mp.mp < mp.max)
}

/// `mp` after an Ether of `share` (hundredths of a percent of max MP), with
/// MP Charge shortened by `charge_per_mp` units per MP when it runs.
pub fn apply(mut mp: Mp, share: u32, charge_per_mp: f32) -> Mp {
    mp.gain_by(restored(mp.max, share), charge_per_mp);
    mp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_ether_fills_mp_and_cuts_the_charge_by_twelve_per_mp() {
        let mut mp = Mp::full(120);
        mp.mp = 7;
        assert_eq!(apply(mp, 100 * 100, 12.0).mp, 120);
        mp.mp = 0;
        mp.charge = 3000.0;
        mp.charge_total = 3000.0;
        let after = apply(mp, 100 * 100, 12.0);
        assert_eq!(after.mp, 0);
        assert_eq!(after.charge, 3000.0 - 120.0 * 12.0);
        // Item Boost's half again.
        assert_eq!(restored(100, 100 * 150), 150);
        assert_eq!(restored(130, 3333), 44);
    }

    #[test]
    fn refused_at_full_mp_outside_the_charge() {
        assert!(!usable(None));
        assert!(!usable(Some(Mp::full(100))));
        let mut mp = Mp::full(100);
        mp.mp = 99;
        assert!(usable(Some(mp)));
        mp.mp = 0;
        mp.charge_total = 10.0;
        mp.charge = 10.0;
        assert!(usable(Some(mp)));
    }

    #[test]
    fn both_keys_or_neither() {
        let mut settings = BTreeMap::new();
        assert_eq!(Ether::from_settings(&settings).unwrap(), None);
        settings.insert("ether_item".to_owned(), 974);
        assert!(Ether::from_settings(&settings).is_err());
        settings.insert("ether_template".to_owned(), 823);
        assert_eq!(
            Ether::from_settings(&settings).unwrap(),
            Some(Ether {
                item: 974,
                template: 823
            })
        );
    }
}
