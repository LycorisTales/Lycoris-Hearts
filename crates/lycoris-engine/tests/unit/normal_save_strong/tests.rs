use super::*;
use crate::inventory::ItemInfo;
use lycoris_core::GameBuild;
#[test]
fn strong_carryover_retains_only_carried_domains_and_routes_items() -> io::Result<()> {
    let mut fresh = PersistentGameState::blank()?;
    fresh.config.set_startup_script(500, 1);
    fresh.config.set_current_character(1);
    fresh.config.set_party([1, 0, 0, 0, 0]);
    fresh.people.get_mut(1).unwrap().prefix_mut()[0x58] = 1;
    fresh.people.get_mut(1).unwrap().prefix_mut()[0x25] = 1;
    fresh.people.get_mut(1).unwrap().inventory.second[0] = ItemInfo([110, 2, 1, 1]);
    let mut old = PersistentGameState::blank()?;
    for flag in [458, 457, 1800, 4000, 523, 4751, 1700, 1714, 200, 1] {
        old.flags.set(flag, true);
    }
    old.global_values[22] = 77;
    old.global_values[26] = 88;
    old.people.get_mut(1).unwrap().set_money(u32::MAX);
    old.people.get_mut(1).unwrap().prefix_mut()[0x25] = 99;
    old.people.get_mut(42).unwrap().prefix_mut()[0x11] = 0xff;
    old.people.get_mut(1).unwrap().inventory.second[..4].copy_from_slice(&[
        ItemInfo([1, 0, 3, 7]),
        ItemInfo([2, 0, 4, 7]),
        ItemInfo([3, 0, 5, 7]),
        ItemInfo([110, 2, 9, 7]),
    ]);
    old.people.get_mut(260).unwrap().inventory.second[0] = ItemInfo([1, 0, 2, 0]);
    let mut table = vec![0u8; 644 * 28];
    for (id, kind) in [(1, 5), (2, 7), (3, 1), (622, 1)] {
        table[id * 28 + 0x14] = kind << 4;
    }
    let saved = SaveGame {
        build: GameBuild::Usa,
        playtime: 100,
        native_header_crc: Some(0x12345678),
        state: old,
    };
    let got = apply(&fresh, &saved, &table)?;
    assert!(!got.flags.get(458));
    assert!(got.flags.get(457) && got.flags.get(1700) && got.flags.get(4751));
    assert!(!got.flags.get(1714) && !got.flags.get(200) && !got.flags.get(1));
    // The KH2 run-type marker.
    assert!(got.flags.get(7643));
    assert_eq!(
        (
            got.global_values[22],
            got.global_values[26],
            got.global_values[64]
        ),
        (77, 0, 0x12345678)
    );
    let hero = got.people.get(1).unwrap();
    assert_eq!(
        (
            hero.prefix()[0x25],
            hero.money(),
            hero.prefix()[0x59],
            hero.prefix()[0x5a]
        ),
        (1, 0, 1, 1)
    );
    assert_eq!(got.people.get(42).unwrap().prefix()[0x11], 0x18);
    assert_eq!(hero.inventory.search(2, 0).unwrap().1.quantity(), 4);
    assert!(hero.inventory.search(3, 0).is_none());
    assert_eq!(hero.inventory.search(622, 0).unwrap().1.quantity(), 1);
    assert_eq!(
        got.people
            .get(260)
            .unwrap()
            .inventory
            .search(1, 0)
            .unwrap()
            .1
            .quantity(),
        5
    );
    assert_eq!(got.config.startup_script(), Some((500, 1)));
    assert!(saved.state.flags.get(458));
    Ok(())
}
#[test]
fn strong_requires_a_save_header_crc_but_zero_is_valid() -> io::Result<()> {
    let fresh = PersistentGameState::blank()?;
    let mut saved = SaveGame {
        build: GameBuild::Usa,
        playtime: 0,
        native_header_crc: None,
        state: fresh.clone(),
    };
    saved.state.flags.set(458, true);
    assert_eq!(
        apply(&fresh, &saved, &[0; 28]).unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    saved.native_header_crc = Some(0);
    assert_eq!(apply(&fresh, &saved, &[0; 28])?.global_values[64], 0);
    Ok(())
}
