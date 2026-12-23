use crate::{
    game_state::{ConfigState, PersistentGameState},
    normal_save::SaveGame,
};
use lycoris_formats::item_parameters::ItemParameters;
use std::io;

pub fn apply(
    fresh: &PersistentGameState,
    saved: &SaveGame,
    item_bytes: &[u8],
) -> io::Result<PersistentGameState> {
    if !saved.state.flags.get(458) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Invalid save data",
        ));
    }
    let crc = saved
        .native_header_crc
        .ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, "Invalid save data"))?;
    let table = ItemParameters::parse(item_bytes, item_bytes.len() / 28)?;
    let source = &saved.state;
    let mut state = fresh.clone();
    // Common settings before the mode6 branch; Step0 mode1 subsequently
    // supplies target00:01 and500/1, so retain those source initializer fields.
    let mut config = state.config.bytes().to_vec();
    let old = source.config.bytes();
    config[0] = old[0];
    config[2] = (config[2] & !1) | (old[2] & 1);
    config[3] = (config[3] & !0xf0) | (old[3] & 0x10) | 0xc0;
    config[4..8].copy_from_slice(&old[4..8]);
    config[8..16].fill(0); // Clear the shared tail, including time selector bit 29.
    config[0x84a..0x84c].copy_from_slice(&old[0x84a..0x84c]);
    config[0x854..0x864].copy_from_slice(&old[0x854..0x864]);
    state.config = ConfigState::from_bytes(&config)?;
    for range in [
        1800..1917,
        4000..4312,
        1700..1714,
        523..527,
        4751..4752,
        454..458,
    ] {
        for flag in range {
            state.flags.set(flag, source.flags.get(flag));
        }
    }
    state.flags.set(458, false); // loaded clear bit is deliberately dropped
    for flag in 1..98 {
        state.flags.set(flag, false);
    }
    state.global_values[22..26].copy_from_slice(&source.global_values[22..26]);
    state.global_values[64] = crc; // native header+74 -> config+510
    for number in 1..305 {
        let old = source
            .people
            .get(number)
            .ok_or_else(|| io::Error::other("saved person absent"))?
            .prefix()[0x11];
        let target = state
            .people
            .get_mut(number)
            .ok_or_else(|| io::Error::other("fresh person absent"))?
            .prefix_mut();
        target[0x11] = (target[0x11] & !0x18) | (old & 0x18);
    }

    for number in [260, 1] {
        let inventory = &source.people.get(number).unwrap().inventory;
        for entry in inventory.entries() {
            let item = u32::from(entry.item());
            let kind = table.record(item)?.kind();
            let destination = if kind == 5 {
                Some(260)
            } else if number == 1 && (kind == 7 || matches!(item, 622 | 643)) {
                Some(1)
            } else {
                None
            };
            if let Some(destination) = destination {
                let inventory = &mut state.people.get_mut(destination).unwrap().inventory;
                if number == 1 && kind != 5 && kind != 7 && inventory.search(item, 0).is_some() {
                    continue;
                }
                inventory.set_possession_item(&table, item, i32::from(entry.quantity()))?;
            }
        }
    }
    let money = source.people.get(1).unwrap().money() as i32;
    let hero = state.people.get_mut(1).unwrap();
    hero.set_money(money.clamp(0, 99_999_999) as u32);
    let skill = hero.prefix()[0x58];
    let bits = |first: u32, count: u32| -> u8 {
        (0..count).fold(0, |value, bit| {
            value | (u8::from(state.flags.get(first + bit)) << bit)
        })
    };
    let (count, level) = if (1..40).contains(&skill) {
        (
            bits(4000 + (u32::from(skill) - 1) * 8, 8).min(160),
            bits(1800 + (u32::from(skill) - 1) * 3, 3).min(5),
        )
    } else {
        (0, 0)
    };
    let hero = state.people.get_mut(1).unwrap().prefix_mut();
    hero[0x5a] = count;
    hero[0x59] = level;
    // Mod feature `kh2-combo`: the run-type marker. 800/2 has run by now and
    // cannot tell a New Game from this run; the marker gives Jack Critical's
    // kit and AP (docs/story-integration/11, sections 3.2 and 5.4). No
    // retail script reads or writes it.
    state
        .flags
        .set(crate::combat::kh2_progress::STRONG_FROM_START, true);
    state.update_script_domains(&state.flags.clone(), state.global_values);
    Ok(state)
}

#[cfg(test)]
#[path = "../tests/unit/normal_save_strong/tests.rs"]
mod tests;
