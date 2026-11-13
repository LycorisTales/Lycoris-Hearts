//! Decoded item parameter table (kind5), indexed 28-byte records.
use std::io;

pub struct ItemParameters<'a> {
    bytes: &'a [u8],
}
#[derive(Clone, Copy)]
pub struct ItemParameter<'a> {
    bytes: &'a [u8; 28],
}

impl<'a> ItemParameters<'a> {
    pub fn parse(bytes: &'a [u8], record_limit: usize) -> io::Result<Self> {
        let records = bytes.len() / 28;
        if records == 0 || records > record_limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "item parameter table holds {records} record(s) in {} bytes; the budget is \
                     {record_limit}",
                    bytes.len()
                ),
            ));
        }
        let bytes = bytes.get(..records * 28).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "item parameter table truncated")
        })?;
        Ok(Self { bytes })
    }
    pub fn record(&self, item: u32) -> io::Result<ItemParameter<'a>> {
        let start = usize::try_from(item)
            .ok()
            .and_then(|item| item.checked_mul(28));
        let bytes = start
            .and_then(|start| {
                start
                    .checked_add(28)
                    .and_then(|end| self.bytes.get(start..end))
            })
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("item parameter {item} outside table"),
                )
            })?;
        Ok(ItemParameter { bytes })
    }
}

impl ItemParameter<'_> {
    pub fn bytes(&self) -> &[u8; 28] {
        self.bytes
    }
    pub fn modeling_value(&self) -> u16 {
        u16::from_le_bytes([self.bytes[0], self.bytes[1]])
    }
    pub fn kind(&self) -> u8 {
        self.bytes[0x14] >> 4
    }
    pub fn equippable(&self) -> bool {
        self.bytes[0x16] & 8 != 0
    }
    pub fn special_effect(&self) -> u16 {
        u16::from_le_bytes([self.bytes[6], self.bytes[7]])
    }
    pub fn effect_parameter(&self) -> u32 {
        u32::from_le_bytes([self.bytes[8], self.bytes[9], self.bytes[10], self.bytes[11]])
    }

    pub fn record_music(&self) -> u16 {
        u16::from_le_bytes([self.bytes[0x18], self.bytes[0x19]])
    }
}

/// The disc file holding the item parameter table (parameter kind 5).
pub const ITEM_PARAMETER_DISK: u32 = crate::catalog::PARAMETER_BASE + 5;
/// Bytes per item record.
pub const RECORD_BYTES: usize = 28;

/// A named field of an item record, as the readers above decode it: byte
/// offset, width in bytes, and for a bit field its shift and bit count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemField {
    pub name: &'static str,
    pub offset: usize,
    pub width: usize,
    /// `(shift, bits)` inside the stored value, for a field narrower than it.
    pub bits: Option<(u32, u32)>,
}

/// The fields a mod can name (`[[patch]] field = ...`).
pub const ITEM_FIELDS: [ItemField; 6] = [
    ItemField {
        name: "model",
        offset: 0x00,
        width: 2,
        bits: None,
    },
    ItemField {
        name: "special_effect",
        offset: 0x06,
        width: 2,
        bits: None,
    },
    ItemField {
        name: "effect_parameter",
        offset: 0x08,
        width: 4,
        bits: None,
    },
    ItemField {
        name: "kind",
        offset: 0x14,
        width: 1,
        bits: Some((4, 4)),
    },
    ItemField {
        name: "equippable",
        offset: 0x16,
        width: 1,
        bits: Some((3, 1)),
    },
    ItemField {
        name: "record_music",
        offset: 0x18,
        width: 2,
        bits: None,
    },
];

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

/// Write `value` into `width` little-endian bytes at `at` of item `record`
/// in the decoded `table`; with `bits`, only those bits of the stored value
/// change. Refuses a record outside the table, an offset past the record, and
/// a value the field cannot hold.
pub fn write_field(
    table: &mut [u8],
    record: u32,
    at: usize,
    width: usize,
    bits: Option<(u32, u32)>,
    value: u32,
) -> io::Result<()> {
    if !matches!(width, 1 | 2 | 4) || at.checked_add(width).is_none_or(|end| end > RECORD_BYTES) {
        return Err(invalid(format!(
            "bytes {at}..{} are not inside a {RECORD_BYTES}-byte item record",
            at + width
        )));
    }
    let start = usize::try_from(record)
        .ok()
        .and_then(|record| record.checked_mul(RECORD_BYTES))
        .filter(|start| start + RECORD_BYTES <= table.len())
        .ok_or_else(|| {
            invalid(format!(
                "item {record} is outside the table ({} items)",
                table.len() / RECORD_BYTES
            ))
        })?;
    let slot = &mut table[start + at..start + at + width];
    let mut stored = 0u32;
    for (index, byte) in slot.iter().enumerate() {
        stored |= u32::from(*byte) << (8 * index);
    }
    let limit = |bits: u32| {
        if bits >= 32 {
            u32::MAX
        } else {
            (1u32 << bits) - 1
        }
    };
    let updated = match bits {
        None => {
            if value > limit(8 * width as u32) {
                return Err(invalid(format!("{value} does not fit {width} byte(s)")));
            }
            value
        }
        Some((shift, count)) => {
            let mask = limit(count);
            if value > mask {
                return Err(invalid(format!("{value} does not fit {count} bit(s)")));
            }
            (stored & !(mask << shift)) | (value << shift)
        }
    };
    for (index, byte) in slot.iter_mut().enumerate() {
        *byte = (updated >> (8 * index)) as u8;
    }
    Ok(())
}

/// Set the named field of item `record`: one of [`ITEM_FIELDS`] or of
/// [`RECORD_FIELDS`] (whatever the item's kind; `value` is the stored
/// number).
pub fn set_field(table: &mut [u8], record: u32, field: &str, value: u32) -> io::Result<()> {
    let known = ITEM_FIELDS
        .iter()
        .copied()
        .chain(RECORD_FIELDS.iter().map(|known| known.field))
        .find(|known| known.name == field);
    let Some(field) = known else {
        let mut names: Vec<&str> = ITEM_FIELDS.iter().map(|known| known.name).collect();
        for known in &RECORD_FIELDS {
            if !names.contains(&known.field.name) {
                names.push(known.field.name);
            }
        }
        return Err(invalid(format!(
            "`{field}` is not an item field; the named fields are {}",
            names.join(", ")
        )));
    };
    write_field(table, record, field.offset, field.width, field.bits, value)
}

impl ItemField {
    /// The bits the field takes inside its stored value (`width` bytes).
    pub fn stored_mask(&self) -> u32 {
        let ones = |bits: u32| {
            if bits >= 32 {
                u32::MAX
            } else {
                (1u32 << bits) - 1
            }
        };
        match self.bits {
            None => ones(8 * self.width as u32),
            Some((shift, count)) => ones(count) << shift,
        }
    }
    /// The largest value the field holds.
    pub fn limit(&self) -> u32 {
        match self.bits {
            None => self.stored_mask(),
            Some((shift, _)) => self.stored_mask() >> shift,
        }
    }
    /// The field's value in `record`, one record's bytes (bytes past its end
    /// read as zero).
    pub fn read(&self, record: &[u8]) -> u32 {
        let mut stored = 0u32;
        for (index, byte) in record
            .iter()
            .skip(self.offset)
            .take(self.width.min(4))
            .enumerate()
        {
            stored |= u32::from(*byte) << (8 * index);
        }
        match self.bits {
            None => stored,
            Some((shift, _)) => (stored & self.stored_mask()) >> shift,
        }
    }
    /// Write `value` into one record's bytes (see [`write_field`]).
    pub fn write(&self, record: &mut [u8; RECORD_BYTES], value: u32) -> io::Result<()> {
        write_field(
            &mut record[..],
            0,
            self.offset,
            self.width,
            self.bits,
            value,
        )
    }
}

/// What an item's last word (`+0x18`) holds, which follows the item's kind
/// (`+0x14 >> 4`). The meanings come from the port's readers
/// (`lycoris-engine` `combat/parameters.rs`, `camp_item_use.rs`,
/// `item_select_data.rs`) and the ReMiX analysis
/// (`docs/remix/brief/params.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WordLayout {
    /// Kind 1: attack element, technique capacity, weapon class, attack,
    /// reach and the attach bone's second digit.
    Weapon,
    /// Kind 2: ailment evasion, defence element and defence.
    Armour,
    /// Kind 3: ailment evasion.
    Accessory,
    /// Kind 5: the music track.
    Record,
    /// Kind 6: the tactic the book teaches (byte `+0x18`).
    TacticsBook,
    /// Every other kind: the word as one number.
    Plain,
}

impl WordLayout {
    /// The layout for item kind `kind`.
    pub const fn of_kind(kind: u8) -> Self {
        match kind {
            1 => Self::Weapon,
            2 => Self::Armour,
            3 => Self::Accessory,
            5 => Self::Record,
            6 => Self::TacticsBook,
            _ => Self::Plain,
        }
    }
    /// The items the layout is for, for messages.
    pub const fn describe(self) -> &'static str {
        match self {
            Self::Weapon => "weapons (kind 1)",
            Self::Armour => "armour (kind 2)",
            Self::Accessory => "accessories (kind 3)",
            Self::Record => "records (kind 5)",
            Self::TacticsBook => "tactics books (kind 6)",
            Self::Plain => "items of kinds 0, 4 and 7 to 15",
        }
    }
}

/// How a field's value is written as text (`items.toml`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldStyle {
    /// A whole number.
    Number,
    /// A whole number, written in hex when it is not zero (special-effect
    /// ids such as `0x5008`).
    Hex,
    /// A whole number, written in hex when it is above 0xFFFF (words that
    /// may hold a float or bit fields).
    Word,
    /// `true` or `false` (one bit).
    Flag,
    /// An element name of [`ELEMENTS`], or a number past them.
    Element,
    /// A reach name of [`REACHES`], or a number past them.
    Reach,
    /// Evasion per ailment of [`AILMENTS`], two bits each, as a percentage of
    /// [`EVASION_PERCENTS`].
    Evasion,
}

/// A field of the item record as text names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordField {
    pub field: ItemField,
    /// The layouts of the last word the field belongs to; empty for a field
    /// every item has.
    pub layouts: &'static [WordLayout],
    pub style: FieldStyle,
}

impl RecordField {
    /// Whether an item whose last word follows `layout` has this field.
    pub fn applies_to(&self, layout: WordLayout) -> bool {
        self.layouts.is_empty() || self.layouts.contains(&layout)
    }
}

const EVERY: &[WordLayout] = &[];
const WEAPON: &[WordLayout] = &[WordLayout::Weapon];
const ARMOUR: &[WordLayout] = &[WordLayout::Armour];
const WORN: &[WordLayout] = &[WordLayout::Armour, WordLayout::Accessory];
const RECORD: &[WordLayout] = &[WordLayout::Record];
const BOOK: &[WordLayout] = &[WordLayout::TacticsBook];
const PLAIN: &[WordLayout] = &[WordLayout::Plain];

const fn record_field(
    name: &'static str,
    offset: usize,
    width: usize,
    bits: Option<(u32, u32)>,
    layouts: &'static [WordLayout],
    style: FieldStyle,
) -> RecordField {
    RecordField {
        field: ItemField {
            name,
            offset,
            width,
            bits,
        },
        layouts,
        style,
    }
}

/// Every named field of the 28-byte item record, in record order. Inside one
/// layout no two fields share a bit. Bits no field names (the low nibble of
/// `+0x14`, bits 1 and 5 to 7 of `+0x16`, `+0x17`, and the parts of the last
/// word a layout leaves out) have no known meaning; text keeps them as raw
/// bytes ([`uncovered`]).
///
/// - `picture` is the item's picture (`191@N`), `icon` its icon tile.
/// - `special_effect` is the special-effect id (0 for none) and
///   `effect_parameter` its value word.
/// - `+0x15`: `special_bank` (the special inventory bank), `field_use` and
///   `battle_use`, `use_mode` (1 is the grow family), `consumed`,
///   `discardable`.
/// - `+0x16`: `sellable` (the shop's sell list), `giftable` (the present
///   list), `equippable`, `individual` (not stacked).
/// - Weapons: `class` is the weapon class (1 one-handed swords, 2 two-handed
///   swords, 3 axes, 4 spears, 5 to 8 other characters' weapons) and with
///   `attach` names the attach bone (`class * 10 + attach`); `reach` adds
///   -20, 0 or +20 to the approach range.
pub const RECORD_FIELDS: [RecordField; 30] = [
    record_field("model", 0x00, 2, None, EVERY, FieldStyle::Number),
    record_field("picture", 0x02, 2, None, EVERY, FieldStyle::Number),
    record_field("icon", 0x04, 2, None, EVERY, FieldStyle::Number),
    record_field("special_effect", 0x06, 2, None, EVERY, FieldStyle::Hex),
    record_field("effect_parameter", 0x08, 4, None, EVERY, FieldStyle::Word),
    record_field("buy", 0x0c, 4, None, EVERY, FieldStyle::Number),
    record_field("sell", 0x10, 4, None, EVERY, FieldStyle::Number),
    record_field("kind", 0x14, 1, Some((4, 4)), EVERY, FieldStyle::Number),
    record_field(
        "special_bank",
        0x15,
        1,
        Some((0, 1)),
        EVERY,
        FieldStyle::Flag,
    ),
    record_field("field_use", 0x15, 1, Some((1, 1)), EVERY, FieldStyle::Flag),
    record_field("battle_use", 0x15, 1, Some((2, 1)), EVERY, FieldStyle::Flag),
    record_field("use_mode", 0x15, 1, Some((3, 3)), EVERY, FieldStyle::Number),
    record_field("consumed", 0x15, 1, Some((6, 1)), EVERY, FieldStyle::Flag),
    record_field(
        "discardable",
        0x15,
        1,
        Some((7, 1)),
        EVERY,
        FieldStyle::Flag,
    ),
    record_field("sellable", 0x16, 1, Some((0, 1)), EVERY, FieldStyle::Flag),
    record_field("giftable", 0x16, 1, Some((2, 1)), EVERY, FieldStyle::Flag),
    record_field("equippable", 0x16, 1, Some((3, 1)), EVERY, FieldStyle::Flag),
    record_field("individual", 0x16, 1, Some((4, 1)), EVERY, FieldStyle::Flag),
    record_field(
        "element",
        0x18,
        4,
        Some((0, 3)),
        WEAPON,
        FieldStyle::Element,
    ),
    record_field(
        "capacity",
        0x18,
        4,
        Some((3, 4)),
        WEAPON,
        FieldStyle::Number,
    ),
    record_field("class", 0x18, 4, Some((7, 4)), WEAPON, FieldStyle::Number),
    record_field("attack", 0x18, 4, Some((11, 8)), WEAPON, FieldStyle::Number),
    record_field("reach", 0x18, 4, Some((19, 2)), WEAPON, FieldStyle::Reach),
    record_field("attach", 0x18, 4, Some((30, 2)), WEAPON, FieldStyle::Number),
    record_field("evasion", 0x18, 4, Some((0, 20)), WORN, FieldStyle::Evasion),
    record_field(
        "defence_element",
        0x18,
        4,
        Some((20, 3)),
        ARMOUR,
        FieldStyle::Element,
    ),
    record_field(
        "defence",
        0x18,
        4,
        Some((23, 8)),
        ARMOUR,
        FieldStyle::Number,
    ),
    record_field("music", 0x18, 2, None, RECORD, FieldStyle::Number),
    record_field("tactic", 0x18, 1, None, BOOK, FieldStyle::Number),
    record_field("value", 0x18, 4, None, PLAIN, FieldStyle::Word),
];

/// Element names by number: a weapon's attack element and an armour's
/// defence element (the analysis window's strings, USA `0x3F3CC8`).
pub const ELEMENTS: [&str; 5] = ["none", "earth", "water", "fire", "wind"];
/// Reach names by number: -20, 0 and +20 on the approach range (3 is 0
/// too).
pub const REACHES: [&str; 3] = ["short", "normal", "long"];
/// The ailments evasion names, in bit order (ailments 1 to 10, two bits
/// each from bit 0).
pub const AILMENTS: [&str; 10] = [
    "paralyze", "confuse", "freeze", "blaze", "petrify", "poison", "bind", "blind", "curse",
    "death",
];
/// The evasion percentage each two-bit value gives.
pub const EVASION_PERCENTS: [u32; 4] = [0, 25, 50, 100];

/// The known item kinds by name, for comments.
pub fn kind_name(kind: u8) -> Option<&'static str> {
    Some(match kind {
        1 => "weapon",
        2 => "armour",
        3 => "accessory",
        4 => "book",
        5 => "record",
        6 => "tactics book",
        7 => "consumable",
        _ => return None,
    })
}

/// The kind of one record's bytes.
pub fn record_kind(record: &[u8]) -> u8 {
    record.get(0x14).map_or(0, |byte| byte >> 4)
}

/// The fields an item whose last word follows `layout` has, in record order.
pub fn record_fields(layout: WordLayout) -> impl Iterator<Item = &'static RecordField> {
    let fields: &'static [RecordField] = &RECORD_FIELDS;
    fields.iter().filter(move |field| field.applies_to(layout))
}

/// The bits of `record` that no field of its layout names (its kind picks
/// the layout), everything else zero.
pub fn uncovered(record: &[u8; RECORD_BYTES]) -> [u8; RECORD_BYTES] {
    let layout = WordLayout::of_kind(record_kind(record));
    let mut covered = [0u8; RECORD_BYTES];
    for field in record_fields(layout) {
        let mask = field.field.stored_mask();
        for index in 0..field.field.width {
            if let Some(byte) = covered.get_mut(field.field.offset + index) {
                *byte |= (mask >> (8 * index)) as u8;
            }
        }
    }
    let mut out = *record;
    for (byte, covered) in out.iter_mut().zip(covered) {
        *byte &= !covered;
    }
    out
}
