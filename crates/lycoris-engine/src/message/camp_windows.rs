use super::layout::Dimensions;

// ---------------------------------------------------------------------------
// §1 addresses
// ---------------------------------------------------------------------------

pub const SETUP: (u32, u32) = (0x0034_E7F0, 0x0032_1020);

pub const CREATE_OBJECT: (u32, u32) = (0x0034_EFC0, 0x0032_1700);

pub const PLAY_PAF_ANIM: (u32, u32) = (0x0034_DD40, 0x0032_05D0);

pub const REVISE_PAF_ID: (u32, u32) = (0x0034_E5D0, 0x0032_0E60);

pub const CHECK_ANIM_MOVING: (u32, u32) = (0x0034_DAD0, 0x0032_0360);

pub const SET_RMF_MSG: (u32, u32) = (0x0035_1C90, 0x0032_4440);

pub const REFLECT_SPRITE_STATE: (u32, u32) = (0x0035_2840, 0x0032_4FF0);

pub const SET_CAMP_MSG: (u32, u32) = (0x0035_14A0, 0x0032_3C50);

pub const CHANGE_LINES_PITCH: (u32, u32) = (0x0035_1EB0, 0x0032_4660);

pub const SET_CHARA_NAME: (u32, u32) = (0x0035_10E0, 0x0032_38D0);

pub const SET_NUMBER: (u32, u32) = (0x0035_0490, 0x0032_2C80);

pub const GET_NUM_TEX_INFO: (u32, u32) = (0x003C_1F00, 0x0038_D370);

pub const CAMP_STYLE_GET_CLUT_NUM: (u32, u32) = (0x003C_2410, 0x0038_D880);

pub const WARP_GET_CLUT_NUM: (u32, u32) = (0x003D_9100, 0x003A_4090);

// ---------------------------------------------------------------------------
// §2 the camp text style
// ---------------------------------------------------------------------------

pub const CAMP_TEXT_COLOUR: u32 = 0x8080_8080;

pub const CAMP_TEXT_SHADOW: u32 = 0;

pub const CAMP_TEXT_FONT_PAGE: u8 = 1;

pub const GLYPH_BOX_UNIT: f32 = 4096.0;

pub const CAMP_STYLE_CLUT_NUM: u8 = 1;

pub const WARP_CLUT_NUM: u8 = 0;

#[must_use]
pub const fn clut_bank(get_clut_num: u8) -> usize {
    get_clut_num as usize + 1
}

#[must_use]
pub fn glyph_box(scale: [f32; 2]) -> Dimensions {
    let axis = |value: f32| -> u16 {
        let scaled = GLYPH_BOX_UNIT * value;
        if !scaled.is_finite() || scaled <= 0.0 {
            return 0;
        }
        // `cvt.w.s` then `sh`: truncate, keep the low sixteen bits.
        (scaled as i64 as u32 & 0xFFFF) as u16
    };
    Dimensions {
        width: axis(scale[0]),
        height: axis(scale[1]),
    }
}

pub const MSG_ALIGN_OFFSET_X: i32 = 0;

#[must_use]
pub fn first_glyph_sprite(page: &super::layout::LaidPage) -> Option<[i32; 2]> {
    page.lines
        .iter()
        .flat_map(|line| line.glyphs.iter())
        .filter(|placed| placed.kind == super::layout::DrawKind::Glyph)
        .min_by_key(|placed| placed.draw_index)
        .map(|placed| {
            [
                placed.x,
                placed.y - super::layout::glyph_box(placed.dimensions)[1],
            ]
        })
}

#[must_use]
pub fn reflect_sprite_shift(
    page: &super::layout::LaidPage,
    parent: [i32; 2],
    align_x: i32,
) -> [i32; 2] {
    match first_glyph_sprite(page) {
        None => [parent[0] + align_x, parent[1]],
        Some([x, y]) => [parent[0] + align_x - x, parent[1] - y],
    }
}

#[must_use]
pub fn change_center_shift(page: &super::layout::LaidPage, align_x: i32, object_width: f32) -> i32 {
    object_slack(page, align_x, object_width).map_or(0, |slack| slack >> 1)
}

/// ChangeRight324BB0: ChangeCenter's measurement without the halving.
#[must_use]
pub fn change_right_shift(page: &super::layout::LaidPage, align_x: i32, object_width: f32) -> i32 {
    object_slack(page, align_x, object_width).unwrap_or(0)
}

fn object_slack(page: &super::layout::LaidPage, align_x: i32, object_width: f32) -> Option<i32> {
    let [first_x, _] = first_glyph_sprite(page)?;
    let last = page
        .lines
        .iter()
        .flat_map(|line| line.glyphs.iter())
        .filter(|glyph| glyph.kind == super::layout::DrawKind::Glyph)
        .max_by_key(|glyph| glyph.x)?;
    let right = align_x + (last.x - first_x) + super::layout::glyph_box(last.dimensions)[0];
    Some(object_width as i32 - right)
}

pub fn change_lines_pitch(page: &mut super::layout::LaidPage, pitch: i32) {
    let mut sprites = page
        .lines
        .iter()
        .flat_map(|line| line.glyphs.iter())
        .filter(|glyph| glyph.kind == super::layout::DrawKind::Glyph)
        .map(|glyph| {
            let height = super::layout::glyph_box(glyph.dimensions)[1];
            (glyph.draw_index, glyph.y - height, height)
        })
        .collect::<Vec<_>>();
    sprites.sort_unstable_by_key(|sprite| sprite.0);
    if sprites.len() < 2 {
        return;
    }

    let mut source_max = sprites[0].1;
    let mut output_top = source_max;
    let mut targets = Vec::with_capacity(sprites.len());
    targets.push((sprites[0].0, sprites[0].1 + sprites[0].2));
    for (draw_index, source_top, height) in sprites.into_iter().skip(1) {
        if source_top > source_max {
            source_max = source_top;
            output_top = output_top.saturating_add(pitch);
        }
        targets.push((draw_index, output_top.saturating_add(height)));
    }

    for line in &mut page.lines {
        let delta = line
            .glyphs
            .iter()
            .find(|glyph| glyph.kind == super::layout::DrawKind::Glyph)
            .and_then(|glyph| {
                targets
                    .iter()
                    .find(|target| target.0 == glyph.draw_index)
                    .map(|target| target.1 - glyph.y)
            })
            .unwrap_or(0);
        line.y = line.y.saturating_add(delta);
        for glyph in &mut line.glyphs {
            if glyph.kind == super::layout::DrawKind::Glyph {
                if let Some(target) = targets.iter().find(|target| target.0 == glyph.draw_index) {
                    glyph.y = target.1;
                }
            } else {
                glyph.y = glyph.y.saturating_add(delta);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// §3 the cards
// ---------------------------------------------------------------------------

pub const DEFAULT_OBJECT_KIND: u8 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CampContent {
    Plate,

    CampPacket(u16),

    CampPacketWithLinePitch { packet: u16, pitch: u16 },

    CampPacketFromCard,

    CharaName,

    ItemName,

    ItemIcon,

    Number { digits: u8 },

    NumberCleared,

    PartyInfoNumber { field: u8, digits: u8 },
    PartyInfoName,
    PartyInfoSkill,
    PartyInfoPortrait,
    PartyInfoGauge,

    PartyRowName { row: u8 },

    PartySelectRowName { row: u8 },

    PartySelectCurrentName,

    Hidden,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampObject {
    pub object: u8,

    pub kind: u8,
    pub content: CampContent,
}

/// How a card places its runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CampRow {
    ItemRow,

    Centering { runs: u8 },

    Authored,
}

/// The sound one card issues.
#[serde_with::serde_as]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampSe {
    pub bank: i32,
    pub id: u32,
    #[serde_as(as = "crate::snapshot::StaticStr")]
    pub name: crate::snapshot::StaticName,
}

/// One card, fully described. Static table row, never session state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CampCardArt {
    /// The window process id the card belongs to.
    pub window: u32,
    /// The card's C++ class.
    pub class: &'static str,

    pub variant: u8,
    /// `Setup`'s PAF member.
    pub setup_paf: u16,

    pub entry_paf: u16,

    pub exit_paf: u16,
    /// Its `(object, kind)` pairs, terminator dropped.
    pub campwindat_pairs: &'static [(u8, u8)],
    /// The objects the card's `Update` touches.
    pub objects: &'static [CampObject],

    pub plate: u8,
    pub row: CampRow,
    /// The sound the card's own `Init` (or its manager's arm) plays.
    pub se: Option<CampSe>,
}

pub const CENTERING_GAP: i32 = 8;

pub const CAMP_MESSAGE_DATA: u16 = 7;

const ITEM_OBJECTS: &[CampObject] = &[
    CampObject {
        object: 1,
        kind: 2,
        content: CampContent::Plate,
    },
    CampObject {
        object: 2,
        kind: 2,
        content: CampContent::Plate,
    },
    CampObject {
        object: 3,
        kind: 5,
        content: CampContent::NumberCleared,
    },
    CampObject {
        object: 4,
        kind: DEFAULT_OBJECT_KIND,
        content: CampContent::ItemIcon,
    },
    CampObject {
        object: 5,
        kind: 4,
        content: CampContent::ItemName,
    },
    CampObject {
        object: 6,
        kind: 4,
        content: CampContent::CampPacket(super::item_window::CAPTION_PACKET),
    },
];

const FRIEND_OBJECTS: &[CampObject] = &[
    CampObject {
        object: 1,
        kind: 2,
        content: CampContent::Plate,
    },
    CampObject {
        object: 2,
        kind: 2,
        content: CampContent::Plate,
    },
    CampObject {
        object: 3,
        kind: 4,
        content: CampContent::CharaName,
    },
    CampObject {
        object: 4,
        kind: 4,
        content: CampContent::CampPacket(FRIEND_CAPTION_PACKET),
    },
];

pub const FRIEND_CAPTION_PACKET: u16 = 62;

const MONEY_OBJECTS: &[CampObject] = &[
    CampObject {
        object: 1,
        kind: 2,
        content: CampContent::Plate,
    },
    CampObject {
        object: 2,
        kind: 2,
        content: CampContent::Plate,
    },
    CampObject {
        object: 3,
        kind: 5,
        content: CampContent::Number {
            digits: MONEY_DIGITS,
        },
    },
    // PAF 170 primitive four is the authored dagol currency mark.
    CampObject {
        object: 4,
        kind: 1,
        content: CampContent::Plate,
    },
];

pub const MONEY_DIGITS: u8 = 8;

const CHR_IN_OUT_PAIRS: &[(u8, u8)] = &[(1, 2), (2, 2), (3, 4), (4, 4)];

const CHR_SELECT_PROMPT_OBJECTS: &[CampObject] = &[
    CampObject {
        object: 1,
        kind: 2,
        content: CampContent::Plate,
    },
    CampObject {
        object: 2,
        kind: 2,
        content: CampContent::Plate,
    },
    CampObject {
        object: 3,
        kind: 4,
        content: CampContent::CampPacket(CHR_SELECT_PROMPT_PACKET),
    },
    CampObject {
        object: 4,
        kind: 4,
        content: CampContent::Hidden,
    },
];

const CHR_OUT_OBJECTS: &[CampObject] = &[
    CampObject {
        object: 1,
        kind: 2,
        content: CampContent::Plate,
    },
    CampObject {
        object: 2,
        kind: 2,
        content: CampContent::Plate,
    },
    CampObject {
        object: 3,
        kind: 4,
        content: CampContent::CharaName,
    },
    CampObject {
        object: 4,
        kind: 4,
        content: CampContent::CampPacket(CHR_OUT_PACKET),
    },
];

const CHR_IN_OBJECTS: &[CampObject] = &[
    CampObject {
        object: 1,
        kind: 2,
        content: CampContent::Plate,
    },
    CampObject {
        object: 2,
        kind: 2,
        content: CampContent::Plate,
    },
    CampObject {
        object: 3,
        kind: 4,
        content: CampContent::CharaName,
    },
    CampObject {
        object: 4,
        kind: 4,
        content: CampContent::CampPacket(CHR_IN_PACKET),
    },
];

const CHR_BREAKUP_OBJECTS: &[CampObject] = &[
    CampObject {
        object: 1,
        kind: 2,
        content: CampContent::Plate,
    },
    CampObject {
        object: 2,
        kind: 2,
        content: CampContent::Plate,
    },
    CampObject {
        object: 3,
        kind: 4,
        content: CampContent::CampPacketFromCard,
    },
    CampObject {
        object: 4,
        kind: 4,
        content: CampContent::Hidden,
    },
];

pub const CHR_SELECT_PROMPT_PACKET: u16 = 44;
/// Variant 1's.
pub const CHR_OUT_PACKET: u16 = 45;
/// Variant 2's.
pub const CHR_IN_PACKET: u16 = 46;

pub const CHR_BREAKUP_PACKET: u16 = 71;

const PARTY_LIST_OBJECTS: &[CampObject] = &[
    CampObject {
        object: 1,
        kind: 2,
        content: CampContent::Plate,
    },
    CampObject {
        object: 2,
        kind: 2,
        content: CampContent::Plate,
    },
    CampObject {
        object: 4,
        kind: 4,
        content: CampContent::CampPacket(PARTY_LIST_HEADER_PACKET),
    },
    CampObject {
        object: 5,
        kind: 4,
        content: CampContent::PartyRowName { row: 0 },
    },
    CampObject {
        object: 6,
        kind: 4,
        content: CampContent::PartyRowName { row: 1 },
    },
    CampObject {
        object: 7,
        kind: 4,
        content: CampContent::PartyRowName { row: 2 },
    },
    CampObject {
        object: 8,
        kind: 4,
        content: CampContent::PartyRowName { row: 3 },
    },
    CampObject {
        object: 13,
        kind: 4,
        content: CampContent::Hidden,
    },
];

const PARTY_EDITOR_NOW_OBJECTS: &[CampObject] = &[
    CampObject {
        object: 1,
        kind: 2,
        content: CampContent::Plate,
    },
    CampObject {
        object: 2,
        kind: 2,
        content: CampContent::Plate,
    },
    CampObject {
        object: 4,
        kind: 4,
        content: CampContent::CampPacket(PARTY_LIST_HEADER_PACKET),
    },
    CampObject {
        object: 5,
        kind: 4,
        content: CampContent::PartyRowName { row: 0 },
    },
    CampObject {
        object: 6,
        kind: 4,
        content: CampContent::PartyRowName { row: 1 },
    },
    CampObject {
        object: 7,
        kind: 4,
        content: CampContent::PartyRowName { row: 2 },
    },
    CampObject {
        object: 8,
        kind: 4,
        content: CampContent::PartyRowName { row: 3 },
    },
    // Window 13 keeps the authored End row; window 20 hides it.
    CampObject {
        object: 13,
        kind: 4,
        content: CampContent::CampPacket(PARTY_LIST_EXIT_PACKET),
    },
    CampObject {
        object: 3,
        kind: 1,
        content: CampContent::Plate,
    },
    CampObject {
        object: 9,
        kind: 1,
        content: CampContent::Plate,
    },
    CampObject {
        object: 10,
        kind: 1,
        content: CampContent::Plate,
    },
    CampObject {
        object: 11,
        kind: 1,
        content: CampContent::Plate,
    },
    CampObject {
        object: 12,
        kind: 1,
        content: CampContent::Plate,
    },
];

const PARTY_INFO_OBJECTS: &[CampObject] = &[
    CampObject {
        object: 1,
        kind: 2,
        content: CampContent::Plate,
    },
    CampObject {
        object: 2,
        kind: 1,
        content: CampContent::Plate,
    },
    CampObject {
        object: 3,
        kind: 132,
        content: CampContent::PartyInfoName,
    },
    CampObject {
        object: 4,
        kind: 1,
        content: CampContent::Plate,
    },
    CampObject {
        object: 5,
        kind: 129,
        content: CampContent::PartyInfoPortrait,
    },
    CampObject {
        object: 6,
        kind: 1,
        content: CampContent::Plate,
    },
    CampObject {
        object: 7,
        kind: 133,
        content: CampContent::PartyInfoNumber {
            field: 7,
            digits: 2,
        },
    },
    CampObject {
        object: 8,
        kind: 1,
        content: CampContent::Plate,
    },
    CampObject {
        object: 9,
        kind: 7,
        content: CampContent::PartyInfoGauge,
    },
    CampObject {
        object: 10,
        kind: 133,
        content: CampContent::PartyInfoNumber {
            field: 10,
            digits: 4,
        },
    },
    CampObject {
        object: 11,
        kind: 132,
        content: CampContent::PartyInfoSkill,
    },
    CampObject {
        object: 12,
        kind: 1,
        content: CampContent::Plate,
    },
    CampObject {
        object: 13,
        kind: 1,
        content: CampContent::Plate,
    },
    CampObject {
        object: 14,
        kind: 1,
        content: CampContent::Plate,
    },
    CampObject {
        object: 15,
        kind: 1,
        content: CampContent::Plate,
    },
    CampObject {
        object: 16,
        kind: 1,
        content: CampContent::Plate,
    },
    CampObject {
        object: 17,
        kind: 1,
        content: CampContent::Plate,
    },
    CampObject {
        object: 18,
        kind: 133,
        content: CampContent::PartyInfoNumber {
            field: 18,
            digits: 7,
        },
    },
    CampObject {
        object: 19,
        kind: 1,

        content: CampContent::Hidden,
    },
    CampObject {
        object: 20,
        kind: 4,
        content: CampContent::CampPacket(17),
    },
    CampObject {
        object: 21,
        kind: 4,
        content: CampContent::CampPacket(18),
    },
    CampObject {
        object: 22,
        kind: 4,
        content: CampContent::CampPacket(19),
    },
    CampObject {
        object: 23,
        kind: 4,
        content: CampContent::CampPacket(20),
    },
    CampObject {
        object: 24,
        kind: 133,
        content: CampContent::PartyInfoNumber {
            field: 24,
            digits: 3,
        },
    },
    CampObject {
        object: 25,
        kind: 133,
        content: CampContent::PartyInfoNumber {
            field: 25,
            digits: 3,
        },
    },
    CampObject {
        object: 26,
        kind: 133,
        content: CampContent::PartyInfoNumber {
            field: 26,
            digits: 3,
        },
    },
    CampObject {
        object: 27,
        kind: 133,
        content: CampContent::PartyInfoNumber {
            field: 27,
            digits: 3,
        },
    },
    CampObject {
        object: 28,
        kind: 1,
        content: CampContent::Plate,
    },
];

/// CPartyChrParamWindow's CAMPWINDAT (USA3B54E0, copied by Init 39E3DC).
const PARTY_INFO_PAIRS: &[(u8, u8)] = &[
    (1, 2),
    (3, 0x84),
    (5, 0x81),
    (7, 0x85),
    (9, 7),
    (10, 0x85),
    (11, 0x84),
    (18, 0x85),
    (20, 4),
    (21, 4),
    (22, 4),
    (23, 4),
    (24, 0x85),
    (25, 0x85),
    (26, 0x85),
    (27, 0x85),
];

const PARTY_CONFIRM_OBJECTS: &[CampObject] = &[
    CampObject {
        object: 1,
        kind: 2,
        content: CampContent::Plate,
    },
    CampObject {
        object: 2,
        kind: 2,
        content: CampContent::Plate,
    },
    CampObject {
        object: 3,
        kind: 1,
        content: CampContent::Plate,
    },
    CampObject {
        object: 4,
        kind: 4,

        content: CampContent::CampPacketWithLinePitch {
            packet: 55,
            pitch: 28,
        },
    },
    CampObject {
        object: 5,
        kind: 4,
        content: CampContent::CampPacket(29),
    },
    CampObject {
        object: 6,
        kind: 4,
        content: CampContent::CampPacket(30),
    },
];

/// Window 20's `CPartyDropAskWindow`: its `+0xE8` is the manager's
/// `IsChrInOutWindow` (vtable +0x1B8, stored at creation USA39EAE8 /
/// 39EBF8 / 39ED1C), which `CEventChrInOutWindowManager` answers 1
/// (3A2BD0) and `CPartySelectWindowManager` 0 (39ED80); Update 39D8A0 picks
/// Camp packet 0x1C for a set `+0xE8`, 0x37 otherwise.
const PARTY_CONFIRM_CHR_IN_OUT_OBJECTS: &[CampObject] = &[
    CampObject {
        object: 1,
        kind: 2,
        content: CampContent::Plate,
    },
    CampObject {
        object: 2,
        kind: 2,
        content: CampContent::Plate,
    },
    CampObject {
        object: 3,
        kind: 1,
        content: CampContent::Plate,
    },
    CampObject {
        object: 4,
        kind: 4,

        content: CampContent::CampPacketWithLinePitch {
            packet: 28,
            pitch: 28,
        },
    },
    CampObject {
        object: 5,
        kind: 4,
        content: CampContent::CampPacket(29),
    },
    CampObject {
        object: 6,
        kind: 4,
        content: CampContent::CampPacket(30),
    },
];

pub const PARTY_LIST_HEADER_PACKET: u16 = 31;
/// Its exit label's, drawn only on the camp menu's own id-13 window.
pub const PARTY_LIST_EXIT_PACKET: u16 = 57;

pub const PARTY_LIST_ROWS: u8 = 4;
/// The first row object; row `i` is `PARTY_LIST_FIRST_ROW + i`.
pub const PARTY_LIST_FIRST_ROW: u8 = 5;

pub const PARTY_LIST_FIRST_ROW_PLATE: u8 = 9;

pub const PARTY_LIST_LOCKED_COLOUR: u32 = 0x8028_2828;

pub const PARTY_SELECT_ROWS: usize = 10;
/// The first candidate-name object; row i is object 3 + i.
pub const PARTY_SELECT_FIRST_ROW: u8 = 3;

pub const PARTY_SELECT_FIRST_TARGET: u8 = 14;

pub const CAMP_CURSOR_PAF: u16 = 4;

pub const PARTY_SELECT_HEADER_PACKET: u16 = 27;

const PARTY_SELECT_OBJECTS: &[CampObject] = &[
    CampObject {
        object: 1,
        kind: 2,
        content: CampContent::Plate,
    },
    CampObject {
        object: 2,
        kind: 2,
        content: CampContent::Plate,
    },
    CampObject {
        object: 25,
        kind: 1,
        content: CampContent::Plate,
    },
    CampObject {
        object: 26,
        kind: 4,
        content: CampContent::CampPacket(PARTY_SELECT_HEADER_PACKET),
    },
    CampObject {
        object: 3,
        kind: 4,
        content: CampContent::PartySelectRowName { row: 0 },
    },
    CampObject {
        object: 4,
        kind: 4,
        content: CampContent::PartySelectRowName { row: 1 },
    },
    CampObject {
        object: 5,
        kind: 4,
        content: CampContent::PartySelectRowName { row: 2 },
    },
    CampObject {
        object: 6,
        kind: 4,
        content: CampContent::PartySelectRowName { row: 3 },
    },
    CampObject {
        object: 7,
        kind: 4,
        content: CampContent::PartySelectRowName { row: 4 },
    },
    CampObject {
        object: 8,
        kind: 4,
        content: CampContent::PartySelectRowName { row: 5 },
    },
    CampObject {
        object: 9,
        kind: 4,
        content: CampContent::PartySelectRowName { row: 6 },
    },
    CampObject {
        object: 10,
        kind: 4,
        content: CampContent::PartySelectRowName { row: 7 },
    },
    CampObject {
        object: 11,
        kind: 4,
        content: CampContent::PartySelectRowName { row: 8 },
    },
    CampObject {
        object: 12,
        kind: 4,
        content: CampContent::PartySelectRowName { row: 9 },
    },
    CampObject {
        object: 13,
        kind: 4,
        content: CampContent::PartySelectCurrentName,
    },
];

/// Every camp card, one row each.
pub const CAMP_CARDS: &[CampCardArt] = &[
    CampCardArt {
        window: 24,
        class: "ev item get card",
        variant: 0,
        setup_paf: 180,
        entry_paf: 182,
        exit_paf: 184,
        campwindat_pairs: &[(1, 2), (2, 2), (3, 5), (5, 4), (6, 4)],
        objects: ITEM_OBJECTS,
        plate: 2,
        row: CampRow::ItemRow,
        se: Some(CampSe {
            bank: 0,
            id: 6,
            name: "play item get sound",
        }),
    },
    CampCardArt {
        window: 23,
        class: "frend get card",
        variant: 0,
        setup_paf: 420,
        entry_paf: 422,
        exit_paf: 424,
        campwindat_pairs: CHR_IN_OUT_PAIRS,
        objects: FRIEND_OBJECTS,
        plate: 2,
        row: CampRow::Centering { runs: 2 },
        se: Some(CampSe {
            bank: 0,
            id: 11,
            name: "play frend get sound",
        }),
    },
    CampCardArt {
        window: 2,
        class: "money card",
        variant: 0,
        setup_paf: 170,
        entry_paf: 172,
        exit_paf: 174,
        campwindat_pairs: &[(1, 2), (2, 2), (3, 5)],
        objects: MONEY_OBJECTS,
        plate: 2,
        row: CampRow::Authored,

        se: None,
    },
    CampCardArt {
        window: 20,
        class: "event chr in out cmt",
        variant: 0,
        setup_paf: 370,
        entry_paf: 372,
        exit_paf: 374,
        campwindat_pairs: CHR_IN_OUT_PAIRS,
        objects: CHR_SELECT_PROMPT_OBJECTS,
        plate: 2,
        row: CampRow::Centering { runs: 1 },
        se: None,
    },
    CampCardArt {
        window: 20,
        class: "event chr in out cmt",
        variant: 1,
        setup_paf: 376,
        entry_paf: 378,
        exit_paf: 380,
        campwindat_pairs: CHR_IN_OUT_PAIRS,
        objects: CHR_OUT_OBJECTS,
        plate: 2,
        row: CampRow::Centering { runs: 2 },
        se: Some(CampSe {
            bank: 0,
            id: 10,
            name: "play chara out sound",
        }),
    },
    CampCardArt {
        window: 20,
        class: "event chr in out cmt",
        variant: 2,
        setup_paf: 376,
        entry_paf: 378,
        exit_paf: 380,
        campwindat_pairs: CHR_IN_OUT_PAIRS,
        objects: CHR_IN_OBJECTS,
        plate: 2,
        row: CampRow::Centering { runs: 2 },
        se: Some(CampSe {
            bank: 0,
            id: 9,
            name: "play chara in sound",
        }),
    },
    CampCardArt {
        window: 20,
        class: "event chr in out cmt",
        variant: 3,
        setup_paf: 376,
        entry_paf: 378,
        exit_paf: 380,
        campwindat_pairs: CHR_IN_OUT_PAIRS,
        objects: CHR_BREAKUP_OBJECTS,
        plate: 2,
        row: CampRow::Centering { runs: 1 },
        se: Some(CampSe {
            bank: 0,
            id: 10,
            name: "play chara out sound",
        }),
    },
    CampCardArt {
        window: 13,
        class: "party select list",
        variant: PARTY_LIST_VARIANT,
        setup_paf: 210,
        entry_paf: 212,
        exit_paf: 14,
        campwindat_pairs: &[
            (1, 2),
            (2, 2),
            (26, 4),
            (3, 4),
            (4, 4),
            (5, 4),
            (6, 4),
            (7, 4),
            (8, 4),
            (9, 4),
            (10, 4),
            (11, 4),
            (12, 4),
            (13, 4),
        ],
        objects: PARTY_SELECT_OBJECTS,
        plate: 2,
        row: CampRow::Authored,
        se: Some(CampSe {
            bank: 0,
            id: 15,
            name: "play win move sound",
        }),
    },
    CampCardArt {
        window: 13,
        class: "party chr param window",
        variant: PARTY_SELECT_INFO_VARIANT,
        setup_paf: 254,
        entry_paf: 256,
        exit_paf: 258,
        campwindat_pairs: PARTY_INFO_PAIRS,
        objects: PARTY_INFO_OBJECTS,
        plate: 1,
        row: CampRow::Authored,
        se: None,
    },
    CampCardArt {
        window: 13,
        class: "party drop ask window",
        variant: PARTY_SELECT_CONFIRM_VARIANT,
        setup_paf: 260,
        entry_paf: 262,
        exit_paf: 264,
        campwindat_pairs: &[(1, 2), (2, 2), (4, 4), (5, 4), (6, 4)],
        objects: PARTY_CONFIRM_OBJECTS,
        plate: 2,
        row: CampRow::Authored,
        se: None,
    },
    CampCardArt {
        window: 20,
        class: "party drop ask window",
        variant: PARTY_SELECT_CONFIRM_VARIANT,
        setup_paf: 260,
        entry_paf: 262,
        exit_paf: 264,
        campwindat_pairs: &[(1, 2), (2, 2), (4, 4), (5, 4), (6, 4)],
        objects: PARTY_CONFIRM_CHR_IN_OUT_OBJECTS,
        plate: 2,
        row: CampRow::Authored,
        se: None,
    },
    // CEventChrInOutWindowManager::winFrameIn's select arm (USA3A0300..3A052C)
    // builds two CPartyChrParamWindow: the member under the list cursor
    // (+0xF8 = 0, Init 39E410: setup 0xFE, entry 0x100; DeleteThis 39DAE8:
    // exit 0x102) and the joiner (+0xF8 = 1: 0x17E, 0x180, 0x182). Both lay
    // out from the CAMPWINDAT at 3B54E0 and fill in Update 39DB10.
    CampCardArt {
        window: 20,
        class: "party chr param window",
        variant: CHR_SELECT_MEMBER_INFO_VARIANT,
        setup_paf: 254,
        entry_paf: 256,
        exit_paf: 258,
        campwindat_pairs: PARTY_INFO_PAIRS,
        objects: PARTY_INFO_OBJECTS,
        plate: 1,
        row: CampRow::Authored,
        se: None,
    },
    CampCardArt {
        window: 20,
        class: "party chr param window",
        variant: CHR_SELECT_JOINER_INFO_VARIANT,
        setup_paf: 382,
        entry_paf: 384,
        exit_paf: 386,
        campwindat_pairs: PARTY_INFO_PAIRS,
        objects: PARTY_INFO_OBJECTS,
        plate: 1,
        row: CampRow::Authored,
        se: None,
    },
    // Its CPartyArrow with +0xD1 = 1 (3A0444..3A0450): Init 39E6B8 sets up
    // PAF 0x192 from an empty CAMPWINDAT (39E5FC..39E620, every primitive is
    // the PAF's own) and plays 0x194; DeleteThis 39E590 only stops it and
    // hides the window (no exit member for this arrow).
    CampCardArt {
        window: 20,
        class: "party arrow",
        variant: CHR_SELECT_ARROW_VARIANT,
        setup_paf: 402,
        entry_paf: 404,
        exit_paf: 404,
        campwindat_pairs: &[],
        objects: &[],
        plate: 1,
        row: CampRow::Authored,
        se: None,
    },
    CampCardArt {
        window: 13,
        class: "party now list window",
        variant: PARTY_SELECT_CURRENT_PARTY_VARIANT,
        setup_paf: 228,
        entry_paf: 230,
        exit_paf: 232,
        campwindat_pairs: &[
            (1, 2),
            (2, 2),
            (4, 4),
            (5, 4),
            (6, 4),
            (7, 4),
            (8, 4),
            (13, 4),
        ],
        objects: PARTY_EDITOR_NOW_OBJECTS,
        plate: 2,
        row: CampRow::Authored,
        se: Some(CampSe {
            bank: 0,
            id: 15,
            name: "play win move sound",
        }),
    },
    CampCardArt {
        window: 20,
        class: "party now list window",
        variant: PARTY_LIST_VARIANT,
        setup_paf: 228,
        entry_paf: 230,
        exit_paf: 232,
        campwindat_pairs: &[
            (1, 2),
            (2, 2),
            (4, 4),
            (5, 4),
            (6, 4),
            (7, 4),
            (8, 4),
            (13, 4),
        ],
        objects: PARTY_LIST_OBJECTS,
        plate: 2,
        row: CampRow::Authored,
        se: Some(CampSe {
            bank: 0,
            id: 15,
            name: "play win move sound",
        }),
    },
];

pub const PARTY_LIST_VARIANT: u8 = 8;

pub const PARTY_SELECT_FRIENDS_VARIANT: u8 = 8;
pub const PARTY_SELECT_CURRENT_PARTY_VARIANT: u8 = 9;
pub const PARTY_SELECT_INFO_VARIANT: u8 = 10;
pub const PARTY_SELECT_CONFIRM_VARIANT: u8 = 11;
/// Window 20's select arm: the member's CPartyChrParamWindow (+0xF8 = 0).
pub const CHR_SELECT_MEMBER_INFO_VARIANT: u8 = PARTY_SELECT_INFO_VARIANT;
/// Window 20's select arm: the joiner's CPartyChrParamWindow (+0xF8 = 1).
pub const CHR_SELECT_JOINER_INFO_VARIANT: u8 = 12;
/// Window 20's select arm: its CPartyArrow (+0xD1 = 1).
pub const CHR_SELECT_ARROW_VARIANT: u8 = 13;
/// The select arm's prompt, CEventChrInOutCmt(0, 0) (USA3A0470..3A04BC).
pub const CHR_SELECT_PROMPT_VARIANT: u8 = 0;
/// `CPartySelectSortTypeWindow`: Init USA39D140 sets up PAF 0x184 from the
/// CAMPWINDAT at 3B5570 (one pair, object 1 kind 4) and plays 0x186;
/// DeleteThis 39D040 plays 0x188.
pub const PARTY_SORT_TYPE_PAFS: [u16; 3] = [0x184, 0x186, 0x188];
/// The CAMPWINDAT at USA3B5570 (word 0x401, then the terminator).
pub const PARTY_SORT_TYPE_PAIRS: &[(u8, u8)] = &[(1, 4)];
/// `CPartySelectSortTypeWindow::Update` USA39D0B0: object 1 GetMsgID(0)
/// SetCampMsg(`+0xD8` + 0x2F), then ChangeCenter (vt+0x78).
pub const PARTY_SORT_TYPE_FIRST_PACKET: u16 = 0x2F;
/// Its Run (39CF58..39CFD4) puts `CCampDispChangeIcon` `i` (`+0xD8` = i) at
/// object `2 + i`'s sprite position; CPartySelectWindowManager::
/// GetDispChgIconInfo 3A0E10 gives the pairs (setup, loop): (0x18A, 0x18E)
/// and (0x18C, 0x190) (CCampDispChangeIcon::Init 319790).
pub const PARTY_SORT_TYPE_ICONS: [(u8, u16, u16); 2] = [(2, 0x18A, 0x18E), (3, 0x18C, 0x190)];

/// The live sort-type window as the overlay draws it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PartySortTypeSnapshot {
    /// `+0xD8`, the manager's sort mode `+0x1168` (0..7).
    pub sort_mode: u8,
    clock_bits: u32,
    /// Playing its exit 0x188.
    pub exiting: bool,
    icon_clock_bits: Option<u32>,
}

impl PartySortTypeSnapshot {
    #[must_use]
    pub fn new(sort_mode: u8, clock: f32, exiting: bool, icon_clock: Option<f32>) -> Self {
        Self {
            sort_mode,
            clock_bits: clock.to_bits(),
            exiting,
            icon_clock_bits: icon_clock.map(f32::to_bits),
        }
    }

    /// The window's entry (or exit, while exiting) clock.
    #[must_use]
    pub fn clock(&self) -> f32 {
        f32::from_bits(self.clock_bits)
    }

    /// Frames since its change icons were created; `None` while deleted.
    #[must_use]
    pub fn icon_clock(&self) -> Option<f32> {
        self.icon_clock_bits.map(f32::from_bits)
    }

    /// The Camp packet object 1 shows.
    #[must_use]
    pub fn packet(&self) -> u16 {
        PARTY_SORT_TYPE_FIRST_PACKET + u16::from(self.sort_mode)
    }
}

/// How many card variants a camp-style window can hold durations for.
pub const CAMP_CARD_VARIANTS: usize = 14;

/// One of the four coordinated cards owned by window 13.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PartyPanel {
    CurrentParty,
    Friends,
    Info,
    Confirm,
}

/// The native party selector cursor currently accepting input.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PartyFocus {
    #[default]
    CurrentParty,
    Friends,
    Confirm,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PartyCharacterInfo {
    pub character: u16,
    pub level: u8,
    pub experience_left: i32,
    pub hp: u32,
    pub max_hp: u32,
    pub strength: u32,
    pub defense: u32,
    pub evasion: u32,
    pub luck: u32,
    pub skill: u16,
    pub skill_rank: u8,
    /// Any of the skill's three config flags at 1800 + 3 * (skill - 1).
    pub skill_known: bool,
    /// CPartyChrParamWindow::Update39E01C passes selector 0 to SetFaceIcon,
    /// which resolves personal+0x77 at 32596C; derived from the seed record.
    pub face_variant: u8,
}

/// One roster entry, including the two comparison keys that are not drawn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PartyRosterEntry {
    pub info: PartyCharacterInfo,
    /// `(personal+0x55 << 16) | personal+0x57`, sorted ascending in mode 6.
    pub race_sort: u32,

    pub name_sort: u16,
}

/// The live personal names [`SET_CHARA_NAME`] copies: sixteen glyph words at
/// `personal+0x2C` of the person manager's record, for characters 1..0x130
/// only (USA32391C/323924), never the disc's initial roster. The party,
/// friend, join/leave and dictionary windows call it from their own
/// Update/DrawItem, so the world republishes the table before every window
/// Run; an unchanged table keeps its allocation.
#[serde_with::serde_as]
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PersonalNames(#[serde_as(as = "crate::snapshot::Shared")] std::sync::Arc<[[u16; 16]]>);

impl PersonalNames {
    #[must_use]
    pub fn new(names: Vec<[u16; 16]>) -> Self {
        Self(names.into())
    }

    /// The words up to the first zero (USA323A60's count), or `None` when no
    /// live personal record backs this character.
    #[must_use]
    pub fn words(&self, character: u16) -> Option<&[u16]> {
        if !(1..0x131).contains(&character) {
            return None;
        }
        let name = self.0.get(usize::from(character))?;
        let len = name.iter().position(|word| *word == 0).unwrap_or(16);
        Some(&name[..len])
    }
}

/// One live camp card, as the overlay consumes it.
///
/// Every field is the console's own — the card's `+0xD0`/`+0xD4`, the
/// window's `+0x3C`, the manager's `+0x1138`/`+0x115C` party table and
/// `card+0xD8`'s rolled money. The drawer resolves them against
/// [`CampCardArt`] and the disc; nothing here is invented.
#[serde_with::serde_as]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampCardState {
    pub window: u32,
    pub variant: u8,
    #[serde_as(as = "crate::snapshot::StaticStr")]
    pub class: crate::snapshot::StaticName,
    pub visible: bool,

    pub exiting: bool,
    clock_bits: u32,

    pub item: u16,
    /// Its `+0x06`.
    pub count: u8,
    /// The friend or party character.
    pub character: u16,

    pub money: i64,
    /// `[manager+0x1138 + 8i]`.
    pub party: [u16; PARTY_SLOTS],
    /// `[manager+0x115C]`.
    pub party_len: u8,
    /// The cursor's row on the party list.
    pub cursor_row: u8,

    pub selector_candidates: [u16; PARTY_SELECT_ROWS],
    /// Number of populated entries in selector_candidates.
    pub selector_candidate_len: u8,

    pub selected_party: [u16; PARTY_SLOTS],

    pub party_removable: [bool; PARTY_SLOTS],
    /// Which of window 13's four coordinated cards this snapshot represents.
    pub party_panel: Option<PartyPanel>,
    /// Which cursor currently owns pad input.
    pub party_focus: PartyFocus,
    /// Current-party point: slots 0..3, then End at 4.
    pub party_cursor: u8,
    /// Absolute friends-list index, including Remove at zero.
    pub friend_cursor: u16,
    /// Absolute index of the first visible friends-list row.
    pub friend_first: u16,
    /// `manager+0x1168`, cycled modulo eight by L1/R1.
    pub sort_mode: u8,
    /// Confirmation point: Yes at zero, No at one.
    pub confirm_cursor: u8,

    pub current_character: u16,
    /// Transient list-focus turn: +1 toward Current Party (PAF 242), -1
    /// toward List of Friends (PAF 240), zero before either transition.
    pub party_focus_turn: i8,
    party_focus_turn_clock_bits: u32,
    /// Transient sort-button press: -1 for L1 (PAF 398), +1 for R1
    /// (PAF 400), zero before either input.
    pub party_sort_press: i8,
    party_sort_press_clock_bits: u32,
    /// Cursor line PAF 362 clock, reset whenever focus or target changes.
    party_cursor_clock_bits: u32,
    /// Live payload for the selected character; blank on Remove and End.
    pub info: Option<PartyCharacterInfo>,

    pub breakup_packet: u16,
    /// The card draws its portrait from the manager's `CCharaFaceIcon`
    /// sheet (`CCampObject::SetFaceIcon` 325830 from
    /// `CPartyChrParamWindow::Update` 39E01C), so [`Self::face`] says which
    /// face it shows.
    #[serde(default)]
    pub face_from_sheet: bool,
    /// The `(character, selector)` whose texels and colours the card's face
    /// sprite shows this Run; `None` while it shows no whole face.
    #[serde(default)]
    pub face: Option<(u16, u8)>,
}

impl CampCardState {
    #[must_use]
    pub fn clock(&self) -> f32 {
        f32::from_bits(self.clock_bits)
    }

    /// The live four-slot party.
    #[must_use]
    pub fn party(&self) -> &[u16] {
        &self.party[..usize::from(self.party_len).min(self.party.len())]
    }

    /// Frames since the last Current Party/List of Friends focus turn.
    #[must_use]
    pub fn party_focus_turn_clock(&self) -> f32 {
        f32::from_bits(self.party_focus_turn_clock_bits)
    }

    /// Frames since the last L1/R1 sort-button press.
    #[must_use]
    pub fn party_sort_press_clock(&self) -> f32 {
        f32::from_bits(self.party_sort_press_clock_bits)
    }

    /// Frames since the active cursor last changed focus or target.
    #[must_use]
    pub fn party_cursor_clock(&self) -> f32 {
        f32::from_bits(self.party_cursor_clock_bits)
    }

    pub(crate) fn set_party_transients(
        &mut self,
        focus_turn: i8,
        focus_clock: f32,
        sort_press: i8,
        sort_clock: f32,
    ) {
        self.party_focus_turn = focus_turn;
        self.party_focus_turn_clock_bits = focus_clock.to_bits();
        self.party_sort_press = sort_press;
        self.party_sort_press_clock_bits = sort_clock.to_bits();
    }

    pub(crate) fn set_party_cursor_clock(&mut self, clock: f32) {
        self.party_cursor_clock_bits = clock.to_bits();
    }
}

// The constructor is spelled out so `clock` can stay private bits and the
// whole state remain `Eq`.
impl CampCardState {
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn new(
        window: u32,
        variant: u8,
        class: &'static str,
        visible: bool,
        clock: f32,
        item: u16,
        count: u8,
        character: u16,
        money: i64,
        party: [u16; PARTY_SLOTS],
        party_len: u8,
        cursor_row: u8,
    ) -> Self {
        Self {
            window,
            variant,
            class,
            visible,
            exiting: false,
            clock_bits: clock.to_bits(),
            item,
            count,
            character,
            money,
            party,
            party_len,
            cursor_row,
            selector_candidates: [0; PARTY_SELECT_ROWS],
            selector_candidate_len: 0,
            selected_party: [0; PARTY_SLOTS],
            party_removable: [false; PARTY_SLOTS],
            party_panel: None,
            party_focus: PartyFocus::CurrentParty,
            party_cursor: 0,
            friend_cursor: 0,
            friend_first: 0,
            sort_mode: 0,
            confirm_cursor: 0,
            current_character: 0,
            party_focus_turn: 0,
            party_focus_turn_clock_bits: 0,
            party_sort_press: 0,
            party_sort_press_clock_bits: 0,
            party_cursor_clock_bits: 0,
            info: None,
            breakup_packet: CHR_BREAKUP_PACKET,
            face_from_sheet: false,
            face: None,
        }
    }
}

/// The card a window id and variant name.
#[must_use]
pub fn card(window: u32, variant: u8) -> Option<&'static CampCardArt> {
    CAMP_CARDS
        .iter()
        .find(|row| row.window == window && row.variant == variant)
}

#[must_use]
pub const fn revise_paf_id(id: u16, widescreen: bool, wide_member_exists: bool) -> u16 {
    if widescreen && wide_member_exists {
        id + 1
    } else {
        id
    }
}

// ---------------------------------------------------------------------------
// §4 the row laws
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CenteringRow {
    /// The first run's sprite x — the name on the two-run cards, the whole
    /// caption on the one-run cards.
    pub first_x: i32,
    /// The second run's, when there is one.
    pub second_x: Option<i32>,
    /// `w(first) + w(second)`, the width the plate is centred against.
    pub row_width: i32,
}

#[must_use]
pub fn centering_row(
    plate_x: i32,
    plate_width: i32,
    first: i32,
    second: Option<i32>,
) -> CenteringRow {
    let row_width = first + second.unwrap_or(0);
    // One `cvt.w.s` only: the engine truncates the halved difference and then
    // adds the plate's own integer x.
    let half = ((plate_width - row_width) as f32 / 2.0) as i32;
    let mut pen = half + plate_x;
    let first_x = pen;

    pen += first;
    let second_x = second.map(|_| {
        pen += CENTERING_GAP;
        pen
    });
    CenteringRow {
        first_x,
        second_x,
        row_width,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NumberTexInfo {
    pub slot: u16,
    /// `+0x02`, the U base.
    pub u_base: u16,
    /// `+0x04`, the V of the digit row.
    pub v: u16,
    /// `+0x0A`, one digit's width — and the U stride.
    pub width: u16,
    /// `+0x0C`, its height.
    pub height: u16,

    pub page: u16,

    pub clut: u8,
}

pub const NUMBER_TEX_INFO: NumberTexInfo = NumberTexInfo {
    slot: 14,
    u_base: 0,
    v: 224,
    width: 20,
    height: 31,
    page: 36,
    clut: 7,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NumberDigit {
    /// The digit's own value.
    pub value: u8,

    pub x: i32,

    pub u: u16,

    pub v: u16,

    pub hidden: bool,
}

#[must_use]
pub fn number_digits(value: i64, digits: u8, scale_x: f32) -> Vec<NumberDigit> {
    let mut out = Vec::new();
    if value < 0 || digits == 0 {
        return out;
    }
    let pitch = (f32::from(NUMBER_TEX_INFO.width) * scale_x) as i32;
    let mut remaining = value;
    let ones = usize::from(digits) - 1;
    for index in (0..usize::from(digits)).rev() {
        let digit = u8::try_from(remaining % 10).unwrap_or(0);
        remaining /= 10;
        // A leading zero: this digit and everything left of it are zero. The
        // ones column is never hidden, so a value of exactly 0 shows one `0`.
        let leading = digit == 0 && remaining == 0 && index != ones;
        out.push(NumberDigit {
            value: digit,
            x: pitch * i32::try_from(index).unwrap_or(0),
            u: NUMBER_TEX_INFO.u_base + u16::from(digit) * NUMBER_TEX_INFO.width,
            v: NUMBER_TEX_INFO.v,
            hidden: leading,
        });
    }
    out.reverse();
    out
}

#[must_use]
pub fn number_fraction(value: i64, maximum: i64, digits: u8, scale_y: f32) -> Vec<NumberDigit> {
    if value < 0 || digits == 0 {
        return Vec::new();
    }
    let pitch = (f32::from(NUMBER_TEX_INFO.width) * scale_y) as i32;
    let mut out = number_digits(value, digits, scale_y);
    out.push(NumberDigit {
        value: 10,
        x: pitch * i32::from(digits),
        u: 200,
        v: 224,
        hidden: false,
    });
    out.extend(
        number_digits(maximum, digits, scale_y)
            .into_iter()
            .map(|mut digit| {
                digit.x += pitch * (i32::from(digits) + 1);
                digit
            }),
    );
    out
}

// ---------------------------------------------------------------------------
// §6 the party-list gate
// ---------------------------------------------------------------------------

pub const PARTY_SLOTS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ChrInOutArm {
    PartyBreakup,

    OutChrDisp,

    InChrDisp,

    Select,

    Abort,
}

impl ChrInOutArm {
    /// The card variant the arm creates, when it creates one.
    #[must_use]
    pub const fn card_variant(self) -> Option<u8> {
        match self {
            Self::PartyBreakup => Some(3),
            Self::OutChrDisp => Some(1),
            Self::InChrDisp => Some(2),
            Self::Select => Some(0),
            Self::Abort => None,
        }
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::PartyBreakup => "party-breakup",
            Self::OutChrDisp => "leaving-character",
            Self::InChrDisp => "joining-character",
            Self::Select => "select",
            Self::Abort => "abort",
        }
    }
}

#[must_use]
pub fn chr_in_out_arm(breakup: bool, leaving: bool, character: u16, party: &[u16]) -> ChrInOutArm {
    if breakup {
        return ChrInOutArm::PartyBreakup;
    }
    if leaving {
        if party.contains(&character) {
            ChrInOutArm::OutChrDisp
        } else {
            ChrInOutArm::Abort
        }
    } else if party.contains(&character) {
        ChrInOutArm::Abort
    } else if party.len() < PARTY_SLOTS {
        ChrInOutArm::InChrDisp
    } else {
        ChrInOutArm::Select
    }
}

#[must_use]
pub fn party_list(words: &[u16]) -> Vec<u16> {
    words
        .iter()
        .take(PARTY_SLOTS)
        .copied()
        .take_while(|member| *member != 0)
        .collect()
}

// ---------------------------------------------------------------------------
// §7 the money roll
// ---------------------------------------------------------------------------

/// The money counter is a discrete native 30 Hz Work operation, rather than
/// a time-scaled PAF animation. Playback publishes 60 Hz fields. Retain the
/// half-step so shop and standalone cards share the console counter cadence.
/// The console reference money_keepse.mp4 advances 71 times over 142 fields.
pub fn money_roll_due(phase: &mut u8) -> bool {
    *phase ^= 1;
    *phase == 0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MoneyStep {
    /// The value the card now shows (`card+0xD8`).
    pub shown: i64,
    /// The sound that step plays, if any.
    pub se: Option<CampSe>,
}

pub const MONEY_COUNT_UP_SE: CampSe = CampSe {
    bank: 0,
    id: 15,
    name: "play money count up sound",
};

pub const MONEY_COUNT_DOWN_SE: CampSe = CampSe {
    bank: 0,
    id: 17,
    name: "play money count down sound",
};

#[must_use]
pub fn money_step(shown: i64, target: i64) -> MoneyStep {
    if shown == target {
        return MoneyStep { shown, se: None };
    }
    let delta = target - shown;
    let tenth = delta.abs() / 10;
    let mut step: i64 = 1;
    while step < tenth {
        step = step.saturating_mul(10);
    }
    if delta > 0 {
        MoneyStep {
            shown: (shown + step).min(target),
            se: Some(MONEY_COUNT_UP_SE),
        }
    } else {
        MoneyStep {
            shown: (shown - step).max(0),
            se: Some(MONEY_COUNT_DOWN_SE),
        }
    }
}

pub mod money_status {

    pub const ENTERING: i32 = 0;

    pub const SETTLED_ANIMATION: i32 = 3;

    pub const ROLLING: i32 = 2;

    pub const DONE: i32 = 1;
}

pub const MONEY_PAD_HALFWORD: (u32, u32) = (0x003B_2A52, 0x0037_FD9E);

#[cfg(test)]
#[path = "../../tests/unit/message/camp_windows/tests.rs"]
mod tests;
