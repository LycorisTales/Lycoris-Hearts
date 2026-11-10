use super::World;
use crate::inventory::{ItemInfo, PersonalInventory};
use lycoris_formats::item_parameters::ItemParameters;

/// CGramophoneWindowManager::Decide USA398C50..398CB0: only the last copy
/// (SearchItemInfo entry count byte +2 == 1) of the record whose parameter
/// +0x18 music equals event value 26 stops the BGM.
#[test]
fn gramophone_take_out_stops_only_the_last_copy_of_the_playing_record() {
    let mut bytes = vec![0u8; 28 * 4];
    // Item 3: kind 5 (+0x14 high nibble), record music 7 at +0x18.
    bytes[3 * 28 + 0x14] = 0x50;
    bytes[3 * 28 + 0x18] = 7;
    let table = ItemParameters::parse(&bytes, 4).unwrap();
    let mut holder = PersonalInventory {
        first: [ItemInfo([0; 4]); 10],
        second: [ItemInfo([0; 4]); 100],
    };
    holder.second[0] = ItemInfo([3, 0, 1, 0]);

    assert!(World::gramophone_take_out_stops(&table, &holder, 3, 7).unwrap());
    // Another music playing.
    assert!(!World::gramophone_take_out_stops(&table, &holder, 3, 8).unwrap());
    // Two copies: the count byte is 2.
    holder.second[0] = ItemInfo([3, 0, 2, 0]);
    assert!(!World::gramophone_take_out_stops(&table, &holder, 3, 7).unwrap());
    // Not held at all: SearchItemInfo returns null.
    holder.second[0] = ItemInfo([0; 4]);
    assert!(!World::gramophone_take_out_stops(&table, &holder, 3, 7).unwrap());
}
