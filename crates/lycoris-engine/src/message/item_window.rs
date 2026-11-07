// ---------------------------------------------------------------- addresses --

pub const CARD_INIT: u32 = 0x003C_9AE0;

pub const CARD_INIT_TEXT_POS: u32 = 0x003C_95E0;

pub const CARD_UPDATE: u32 = 0x003C_99D0;

pub const CARD_WORK: u32 = 0x003C_98C0;

pub const CAMP_WINDOW_SETUP: u32 = 0x0034_E7F0;

pub const CAMP_WINDOW_GET_OBJECT: u32 = 0x0034_DFA0;

pub const CAMP_WINDOW_CREATE_OBJECT: u32 = 0x0034_EFC0;

pub const CAMP_WINDOW_PLAY_PAF_ANIM: u32 = 0x0034_DD40;

pub const SET_ITEM_ICON: u32 = 0x0035_3390;

pub const SET_ITEM_MSG: u32 = 0x0035_1B90;

pub const SET_CAMP_MSG: u32 = 0x0035_14A0;

pub const PLAY_ITEM_GET_SOUND: u32 = 0x003C_1560;

pub const PLAY_ITEM_GET_SOUND_SITE: u32 = 0x003C_158C;

pub const ON_SET_PARAMETER: u32 = 0x003C_CDE0;

pub const GET_ITEM_ICON_TEX_SLOT: u32 = 0x003C_CB10;

pub const CARD_CAMPWINDAT_ADDRESS: u32 = 0x003E_C1E0;

// ------------------------------------------------------------------- layout --

pub const CARD_SETUP_PAF: u16 = 180;

pub const CARD_ENTRY_PAF: u16 = 182;

pub const CARD_CAMPWINDAT: [(u8, u8); 5] = [(1, 2), (2, 2), (3, 5), (5, 4), (6, 4)];

pub const DEFAULT_OBJECT_KIND: u8 = 1;

pub const OBJECT_PLATE: u8 = 2;

pub const OBJECT_NUMBER: u8 = 3;

pub const OBJECT_ICON: u8 = 4;

pub const OBJECT_NAME: u8 = 5;

pub const OBJECT_CAPTION: u8 = 6;

pub const ICON_Y_LIFT: i32 = -4;

pub const CAPTION_PACKET: u16 = 23;

pub const CAPTION_MESSAGE_DATA: u16 = 7;

pub const SE_BANK: i32 = 0;
/// Its id.
pub const SE_ID: u32 = 6;

// --------------------------------------------------------------- the icon --

pub const ITEM_RECORD_STRIDE: usize = 28;

pub const ITEM_ICON_OFFSET: usize = 0x04;

pub const ITEM_KIND_OFFSET: usize = 0x14;

pub const ITEM_GROUP_KIND1_OFFSET: usize = 0x18;

pub const ITEM_GROUP_KIND2_OFFSET: usize = 0x1a;

pub const ICON_TILE: u16 = 32;

pub const ICON_COLUMNS: u16 = 16;

pub const ICON_PALETTE_TABLE: [(u32, u32); 4] = [(1, 1), (2, 2), (3, 3), (4, 4)];

pub const ICON_TCC: u8 = 1;
/// Its TFX.
pub const ICON_TFX: u8 = 0;

#[must_use]
pub fn icon_group(record: &[u8]) -> u8 {
    let kind = record.get(ITEM_KIND_OFFSET).copied().unwrap_or(0) >> 4;
    match kind {
        1 => record.get(ITEM_GROUP_KIND1_OFFSET).copied().unwrap_or(0) & 7,
        2 => (record.get(ITEM_GROUP_KIND2_OFFSET).copied().unwrap_or(0) >> 4) & 7,
        _ => 0,
    }
}

/// `PaletteData`'s lookup: the group's value, or 0 when the table has no row
/// for it.
#[must_use]
pub fn icon_palette(group: u8) -> u8 {
    ICON_PALETTE_TABLE
        .iter()
        .find(|(key, _)| *key == u32::from(group))
        .map_or(0, |(_, value)| u8::try_from(*value).unwrap_or(0))
}

/// The 32x32 window into the icon page tile `icon` names.
#[must_use]
pub fn icon_source_uv(icon: u16) -> [u16; 2] {
    [
        (icon % ICON_COLUMNS) * ICON_TILE,
        (icon / ICON_COLUMNS) * ICON_TILE,
    ]
}

// ------------------------------------------------------------------- the row --

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct RowLayout {
    pub icon_x: i32,
    /// Its sprite y delta, always [`ICON_Y_LIFT`].
    pub icon_dy: i32,

    pub caption_x: i32,

    pub name_x: i32,
    /// The row's total width, `w(6) + w(5) + w(4)`.
    pub row_width: i32,
}

#[must_use]
pub fn row_layout(
    plate_x: i32,
    plate_width: i32,
    icon_w: i32,
    caption_w: i32,
    name_w: i32,
) -> RowLayout {
    row_layout_for_build(
        lycoris_core::GameBuild::Usa,
        plate_x,
        plate_width,
        icon_w,
        caption_w,
        name_w,
    )
}

#[must_use]
pub fn row_layout_for_build(
    build: lycoris_core::GameBuild,
    plate_x: i32,
    plate_width: i32,
    icon_w: i32,
    caption_w: i32,
    name_w: i32,
) -> RowLayout {
    let row_width = caption_w + name_w + icon_w;
    let mut pen = f64::from(plate_width - row_width) / 2.0 + f64::from(plate_x);
    let icon_x = pen as i32;
    pen += f64::from(icon_w);
    let (caption_x, name_x) = if build == lycoris_core::GameBuild::Japan {
        let name_x = pen as i32;
        pen += f64::from(name_w);
        (pen as i32, name_x)
    } else {
        let caption_x = pen as i32;
        pen += f64::from(caption_w);
        (caption_x, pen as i32)
    };
    RowLayout {
        icon_x,
        icon_dy: ICON_Y_LIFT,
        caption_x,
        name_x,
        row_width,
    }
}

// -------------------------------------------------------------- the snapshot --

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ItemGetSnapshot {
    pub item: u16,

    pub count: u8,

    pub visible: bool,
    /// `card+0xD4`, the dwell clock, in frames — bits, so the snapshot is
    /// `PartialEq` without float surprises.
    dwell_bits: u32,

    entry_bits: u32,
}

impl ItemGetSnapshot {
    #[must_use]
    pub fn dwell(&self) -> f32 {
        f32::from_bits(self.dwell_bits)
    }
    #[must_use]
    pub fn entry_clock(&self) -> f32 {
        f32::from_bits(self.entry_bits)
    }
    pub fn set_clocks(&mut self, dwell: f32, entry: f32) {
        self.dwell_bits = dwell.to_bits();
        self.entry_bits = entry.to_bits();
    }
}

#[cfg(test)]
#[path = "../../tests/unit/message/item_window/tests.rs"]
mod tests;
