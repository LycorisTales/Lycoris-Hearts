//! Small, deliberately constructed equipment data, independent of any game save.

use lycoris_engine::{inventory::ItemInfo, personal::PersonalData};
use lycoris_formats::item_parameters::ItemParameters;

const ITEM_COUNT: usize = 12;

// Only the fields exercised by equipment behavior are populated. The weapon
// has a scene model, while armor and accessory modeling values intentionally
// fall outside the scene-model range so their list entries have no children.
const fn item_bytes() -> [u8; ITEM_COUNT * 28] {
    let mut bytes = [0; ITEM_COUNT * 28];
    bytes[2 * 28] = 3107u16.to_le_bytes()[0];
    bytes[2 * 28 + 1] = 3107u16.to_le_bytes()[1];
    bytes[2 * 28 + 0x14] = 0x10;
    bytes[2 * 28 + 0x16] = 8;
    bytes[5 * 28] = 9;
    bytes[5 * 28 + 0x14] = 0x20;
    bytes[5 * 28 + 0x16] = 8;
    bytes[7 * 28] = 1;
    bytes[7 * 28 + 0x14] = 0x30;
    bytes[7 * 28 + 0x16] = 8;
    bytes
}

static ITEMS: [u8; ITEM_COUNT * 28] = item_bytes();

pub fn parameters() -> std::io::Result<ItemParameters<'static>> {
    ItemParameters::parse(&ITEMS, ITEM_COUNT)
}

pub fn person() -> PersonalData {
    let mut person = PersonalData::cleared();
    // A recognizable, generated prefix catches unrelated writes during an
    // equipment update without carrying any captured personal data.
    for (offset, byte) in person.prefix_mut().iter_mut().enumerate() {
        *byte = (offset as u8).wrapping_mul(37).wrapping_add(11);
    }
    person.prefix_mut()[0x57] = 17;
    person.set_armor_model(9);
    person.inventory.second[..5].copy_from_slice(&[
        ItemInfo([2, 0, 5, 0x81]),
        ItemInfo([5, 0, 2, 0x41]),
        ItemInfo([7, 0, 1, 0x21]),
        ItemInfo([9, 0, 3, 0x80]),
        ItemInfo([11, 0, 4, 0x40]),
    ]);
    person
}
