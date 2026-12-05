//! The Camp windows' text on the shared text pool: which windows the port
//! keeps, each window's text update in its message-id / setter order, and the
//! message files they read.

use super::super::camp_personal::CampPersonalPresentation;
use super::super::game_mode::{CampWindowDesired, CampWindowKey};
use super::super::{EventAssets, World};
use crate::message::text_pool::{CampMsgOp, CampTextSource};
use std::io;

/// The Camp message, message data 5.
pub const CAMP_MESSAGE: CampTextSource = CampTextSource::MessageData(5);

/// Skill names: the Camp OtherData RMF member 5.
pub const SKILL_NAMES: CampTextSource = CampTextSource::OtherData {
    container: 1,
    member: 5,
};

/// Tactics names: the Camp OtherData RMF member 3.
pub const TACTICS_NAMES: CampTextSource = CampTextSource::OtherData {
    container: 1,
    member: 3,
};

/// Link names: the Camp OtherData RMF member 7.
pub const LINK_NAMES: CampTextSource = CampTextSource::OtherData {
    container: 1,
    member: 7,
};

/// Link details: member 8.
pub const LINK_DETAILS: CampTextSource = CampTextSource::OtherData {
    container: 1,
    member: 8,
};

/// Link names and details: id 1..10 shows packet id - 1, anything else clears.
fn link_message(ops: &mut Vec<CampMsgOp>, object: u8, index: u8, source: CampTextSource, link: u8) {
    if (1..=10).contains(&link) {
        ops.push(packet(object, index, source, u16::from(link - 1)));
    } else {
        ops.push(id(index));
        ops.push(CampMsgOp::Clear { object });
    }
}

/// Skill simple info: member 6.
pub const SKILL_INFO: CampTextSource = CampTextSource::OtherData {
    container: 1,
    member: 6,
};

/// The item descriptions the app reads (OtherData 3 member 3).
pub const ITEM_DESCRIPTIONS: CampTextSource = CampTextSource::OtherData {
    container: 3,
    member: 3,
};

/// Item details: member 10.
pub const ITEM_DETAILS: CampTextSource = CampTextSource::OtherData {
    container: 1,
    member: 10,
};

/// Tactics details: member 4.
pub const TACTICS_DETAILS: CampTextSource = CampTextSource::OtherData {
    container: 1,
    member: 4,
};

/// An item's text (item, type): item 0 clears; type 0 shows the name, type 1
/// the description, any other type the details, each as packet `item`.
fn item_message(ops: &mut Vec<CampMsgOp>, object: u8, index: u8, item: u16, kind: u8) {
    if item == 0 {
        ops.push(id(index));
        ops.push(CampMsgOp::Clear { object });
        return;
    }
    match kind {
        0 => ops.push(CampMsgOp::ItemName {
            object,
            index,
            item,
        }),
        1 => ops.push(packet(object, index, ITEM_DESCRIPTIONS, item)),
        _ => ops.push(packet(object, index, ITEM_DETAILS, item)),
    }
}

/// The item detail windows (also for equipment): object 3 shows the item name
/// under id 0, object 5 the details under id 1.
fn detail_ops(item: u16) -> Vec<CampMsgOp> {
    let mut ops = Vec::new();
    item_message(&mut ops, 3, 0, item, 0);
    item_message(&mut ops, 5, 1, item, 2);
    ops
}

/// The control-info window's Camp packet.
pub const CTRL_INFO_PACKET: u16 = 0x1B;

/// The ailment-name table: (ailment, Camp packet) pairs up to -1.
pub const QUEER_NAME_PACKETS: [(u8, u16); 9] = [
    (1, 9),
    (2, 8),
    (3, 7),
    (4, 6),
    (5, 5),
    (6, 11),
    (7, 13),
    (8, 10),
    (9, 12),
];

fn id(index: u8) -> CampMsgOp {
    CampMsgOp::Id { index }
}

fn packet(object: u8, index: u8, source: CampTextSource, packet: u16) -> CampMsgOp {
    CampMsgOp::Packet {
        object,
        index,
        source,
        packet,
    }
}

/// A Camp message packet on `object` under text id `index`.
fn camp(object: u8, index: u8, number: u16) -> CampMsgOp {
    packet(object, index, CAMP_MESSAGE, number)
}

/// Skill 1..0x27 shows packet skill - 1, else clears. The id is taken before
/// the call either way.
fn skill_name(ops: &mut Vec<CampMsgOp>, object: u8, index: u8, skill: u8) {
    if (1..0x28).contains(&skill) {
        ops.push(packet(object, index, SKILL_NAMES, u16::from(skill - 1)));
    } else {
        ops.push(id(index));
        ops.push(CampMsgOp::Clear { object });
    }
}

/// Ailment 0 clears; an ailment in the table shows its Camp packet; any other
/// leaves the object as it was.
fn queer_name(ops: &mut Vec<CampMsgOp>, object: u8, index: u8, ailment: u8) {
    if ailment == 0 {
        ops.push(id(index));
        ops.push(CampMsgOp::Clear { object });
        return;
    }
    match QUEER_NAME_PACKETS.iter().find(|(key, _)| *key == ailment) {
        Some((_, number)) => ops.push(camp(object, index, *number)),
        None => ops.push(id(index)),
    }
}

/// A character name for a character of 1..0x130: the personal record's name (at
/// most 16 words).
fn chara_name(object: u8, index: u8, words: Option<Vec<u16>>) -> CampMsgOp {
    CampMsgOp::Words {
        object,
        index,
        words,
        limit: 16,
    }
}

/// The technique message for the Personal page's member (its technique data).
fn technique_source(facts: &CampPersonalPresentation) -> CampTextSource {
    CampTextSource::Technique {
        character: facts.character,
        style: facts.attacks.style,
        weapon: facts.attacks.weapon_class,
    }
}

/// (id, technique, type): technique < 0xC shows technique packet type + 2 *
/// technique; else clears. The caller's id is taken first either way.
fn tec_message(
    ops: &mut Vec<CampMsgOp>,
    object: u8,
    index: u8,
    source: CampTextSource,
    technique: u8,
    kind: u16,
) {
    if technique < 0xC {
        ops.push(packet(
            object,
            index,
            source,
            kind + 2 * u16::from(technique),
        ));
    } else {
        ops.push(id(index));
        ops.push(CampMsgOp::Clear { object });
    }
}

/// Technique simple info: technique -1 clears object 3 without taking an id;
/// else object 3 shows the technique's info under id 0 with line pitch 0x1C (no
/// text); a set question flag shows question marks on object 3 under id 1.
fn tec_simple_info_ops(
    source: CampTextSource,
    technique: Option<u8>,
    questions: bool,
) -> Vec<CampMsgOp> {
    let mut ops = Vec::new();
    let Some(technique) = technique else {
        ops.push(CampMsgOp::Clear { object: 3 });
        return ops;
    };
    tec_message(&mut ops, 3, 0, source, technique, 1);
    if questions {
        ops.push(CampMsgOp::Questions {
            object: 3,
            index: 1,
        });
    }
    ops
}

/// Tactic 0 clears, else the tactics name message's packet `tactic`.
fn tactics_name(ops: &mut Vec<CampMsgOp>, object: u8, index: u8, tactic: u8) {
    if tactic == 0 {
        ops.push(id(index));
        ops.push(CampMsgOp::Clear { object });
    } else {
        ops.push(packet(object, index, TACTICS_NAMES, u16::from(tactic)));
    }
}

/// A skill list row (object, stars, skill): the skill's rank (config flags
/// 0x708 + 3 * (skill - 1), three bits, for skill 1..0x27; else 0); no skill or
/// rank 0 clears without taking an id; else the skill name under id 1. The
/// port's list holds the ranks read when it opened.
fn skill_list_item(ops: &mut Vec<CampMsgOp>, object: u8, skill: u8, rank: u8) {
    if skill == 0 || skill >= 0x28 || rank == 0 {
        ops.push(CampMsgOp::Clear { object });
    } else {
        skill_name(ops, object, 1, skill);
    }
}

/// The technique window: object 4 shows Camp packet 0x11 under id 0; then per slot 0..4 (15 empty):
/// - the current character: an empty slot clears object 0xD + row; else object 0xD + row shows the
///   slot's technique under id 1, pending or not (pending only picks the colour);
/// - another member: an empty slot, or one whose cost (the record's per-slot cost byte, 0xFF
///   without a record or for slot 12 on) is 0xFF, clears; else the slot's technique under id 1.
///
/// The slots are the edit's working ids while the list is open, else the member's admitted slots.
/// Without technique data the window keeps its zeroed slots and current character: the port takes
/// the other-member branch, whose null record clears every row.
fn tec_window_ops(
    facts: Option<&CampPersonalPresentation>,
    tec: Option<&super::super::game_mode::PersonalTec>,
) -> Vec<CampMsgOp> {
    let mut ops = vec![camp(4, 0, 0x11)];
    let rows = facts.and_then(|facts| {
        let costs = facts.technique_costs?;
        let slots = match tec {
            Some(tec) => tec.edit.working,
            None => facts.technique_rows().ok().flatten()?,
        };
        Some((slots, costs, facts.current_hero, technique_source(facts)))
    });
    for row in 0..5u8 {
        let object = 0x0D + row;
        let Some((slots, costs, current, source)) = rows else {
            ops.push(CampMsgOp::Clear { object });
            continue;
        };
        let slot = slots[usize::from(row)];
        let cost = costs.get(usize::from(slot)).copied().unwrap_or(0xFF);
        if slot == 15 || (!current && cost == 0xFF) {
            ops.push(CampMsgOp::Clear { object });
        } else {
            tec_message(&mut ops, object, 1, source, slot, 0);
        }
    }
    ops
}

/// The volty window: object 3 shows Camp packet 0x12 under id 2; not working,
/// nothing more. Working: another member shows technique 0xA on object 5 and
/// clears object 8; the current character shows technique 0xB on object 5 and
/// 0xA on object 8 (both id 0), and unless config flag 0x20A + the technique
/// data's selector (1..4) is set, question marks on object 8 under id 1.
fn volty_ops(facts: &CampPersonalPresentation, working: bool) -> Vec<CampMsgOp> {
    let mut ops = vec![camp(3, 2, 0x12)];
    if !working {
        return ops;
    }
    let source = technique_source(facts);
    if facts.current_hero {
        tec_message(&mut ops, 5, 0, source, 0x0B, 0);
        tec_message(&mut ops, 8, 0, source, 0x0A, 0);
        if facts.volty_second_row != Some(true) {
            ops.push(CampMsgOp::Questions {
                object: 8,
                index: 1,
            });
        }
    } else {
        tec_message(&mut ops, 5, 0, source, 0x0A, 0);
        ops.push(CampMsgOp::Clear { object: 8 });
    }
    ops
}

impl World {
    /// The Personal page's presentation facts for `character` (the
    /// published ones when they match, else made now).
    fn camp_text_facts(&self, character: u16) -> Option<CampPersonalPresentation> {
        self.game_mode
            .menu
            .personal_facts
            .filter(|facts| facts.character == character)
            .or_else(|| self.camp_personal_presentation().ok().flatten())
    }

    /// The Personal page's section windows: after the status window, the
    /// equipment selection, the technique window, the order list (for the
    /// current character with config flag 0x13F) and the volty window (when the
    /// member's technique data byte 0x14 is not 0xFF), then the nested windows
    /// the sections open. A section another one switched away from plays its
    /// exit and is gone after it; the target runs its update again, which the
    /// subject's top bit stands for.
    fn personal_section_text(
        &self,
        personal: &super::super::game_mode::StatusPersonalChild,
        windows: &mut Vec<CampWindowDesired>,
    ) {
        use super::super::game_mode::{PERSONAL_ANIM_FRAMES, PersonalSection};
        let facts = self.camp_text_facts(personal.character);
        let live = |section| {
            personal
                .section_exit_clock(section)
                .is_none_or(|clock| clock < PERSONAL_ANIM_FRAMES)
        };
        let target = |section| u32::from(personal.switch_target == Some(section)) << 31;
        let plain = |key, subject, ops| CampWindowDesired {
            key,
            subject,
            ops,
            waiting: false,
        };
        if live(PersonalSection::Equipment) {
            // Equipment selection: object 4 shows Camp packet 0xF under id 0;
            // rows 0..3 show the equipped item's name and icon on object 5 +
            // row under id 1, cleared for item 0.
            let mut ops = vec![camp(4, 0, 0x0F)];
            for row in 0..4u8 {
                let item = facts.map_or(0, |facts| facts.equipment[usize::from(row)].unwrap_or(0));
                item_message(&mut ops, 5 + row, 1, item, 0);
            }
            windows.push(plain(
                CampWindowKey::EquipSelect,
                target(PersonalSection::Equipment),
                ops,
            ));
        }
        if live(PersonalSection::Tec) {
            windows.push(plain(
                CampWindowKey::TecWindow,
                target(PersonalSection::Tec),
                tec_window_ops(facts.as_ref(), personal.tec.as_ref()),
            ));
        }
        if facts.is_some_and(|facts| facts.commands_available) && live(PersonalSection::Commands) {
            // Order list: object 4 shows Camp packet 0x29 under id 0; not
            // working, nothing more. Else object 5 shows packet 0x2A on the
            // second page, 0x2B on the first (id 0); rows 0..7 below the count
            // show the tactic name on object 6 + row under id 1, else clear.
            // During a scroll the rows keep the old top and object 0xE (id 1)
            // holds the incoming row; the scroll's end updates with the new
            // top.
            let mut ops = vec![camp(4, 0, 0x29)];
            if let Some(list) = personal
                .list
                .filter(|list| !list.skills && list.exit_bits.is_none())
            {
                ops.push(camp(5, 0, if list.page != 0 { 0x2A } else { 0x2B }));
                let top = list.scroll.map_or(list.top, |(old, _, _)| old);
                for row in 0..8u8 {
                    if row < list.count {
                        let tactic = list
                            .ids
                            .get(usize::from(top) + usize::from(row))
                            .copied()
                            .unwrap_or(0);
                        tactics_name(&mut ops, 6 + row, 1, tactic);
                    } else {
                        ops.push(CampMsgOp::Clear { object: 6 + row });
                    }
                }
                if let Some((_, down, _)) = list.scroll {
                    let index = if down { list.top + 7 } else { list.top };
                    if index < list.count {
                        tactics_name(&mut ops, 0x0E, 1, list.ids[usize::from(index)]);
                    } else {
                        ops.push(CampMsgOp::Clear { object: 0x0E });
                    }
                }
            }
            windows.push(plain(
                CampWindowKey::OrderList,
                target(PersonalSection::Commands),
                ops,
            ));
        }
        if let Some(facts) = facts.filter(|facts| facts.volty_available() == Some(true))
            && live(PersonalSection::Volty)
        {
            windows.push(plain(
                CampWindowKey::Volty,
                target(PersonalSection::Volty),
                volty_ops(&facts, personal.volty.is_some()),
            ));
        }
        let Some(facts) = facts else {
            return;
        };
        let source = technique_source(&facts);
        if let Some(list) = personal.list.filter(|list| list.skills) {
            // Skill list: objects 4 and 0x44 show Camp packets 0x22 / 0x23
            // under id 0; rows 0..7 are list rows (object 0xE + row, the skill
            // at row + top below the count, else 0); a scroll's incoming row is
            // object 0x16 with the skill at the index.
            let mut ops = vec![camp(4, 0, 0x22), camp(0x44, 0, 0x23)];
            let top = list.scroll.map_or(list.top, |(old, _, _)| old);
            for row in 0..8u8 {
                let index = usize::from(top) + usize::from(row);
                let (skill, rank) = if index < usize::from(list.count) {
                    (list.ids[index], list.ranks[index])
                } else {
                    (0, 0)
                };
                skill_list_item(&mut ops, 0x0E + row, skill, rank);
            }
            if let Some((_, down, _)) = list.scroll {
                let index = usize::from(if down { list.top + 7 } else { list.top });
                skill_list_item(
                    &mut ops,
                    0x16,
                    list.ids.get(index).copied().unwrap_or(0),
                    list.ranks.get(index).copied().unwrap_or(0),
                );
            }
            windows.push(plain(CampWindowKey::SkillList, 0, ops));
        }
        if let Some(list) = personal.equipment.as_ref() {
            // Equipment list: object 3 shows Camp packet 0xE under id 0; rows
            // 0..7 below the count show the row's item name and icon on object
            // 5 + row under id 1; past it item 0 clears. A scroll's incoming
            // row is object 0xD with the item at the index.
            let mut ops = vec![camp(3, 0, 0x0E)];
            let top = list.scroll.map_or(list.top, |(old, _, _)| old);
            for row in 0..8u8 {
                let index = usize::from(top) + usize::from(row);
                let item = if index < usize::from(list.count) {
                    list.rows[index].item
                } else {
                    0
                };
                item_message(&mut ops, 5 + row, 1, item, 0);
            }
            if let Some((_, down, _)) = list.scroll {
                let index = usize::from(if down { list.top + 7 } else { list.top });
                let item = list.rows.get(index).map_or(0, |row| row.item);
                item_message(&mut ops, 0x0D, 1, item, 0);
            }
            windows.push(plain(CampWindowKey::EquipList, 0, ops));
        }
        if let Some(tec) = personal.tec.as_ref() {
            let available = |row: u8| {
                facts.technique_requirements.is_some_and(|requirements| {
                    super::super::camp_personal::TecEdit::available(
                        &requirements,
                        facts.weapon_level,
                        row,
                    )
                })
            };
            // Technique list: object 3 shows Camp packet 0x10 under id 2; rows
            // 0..9 show the technique on object 5 + row under id 0; a row not
            // yet learned (from the hero skill table and level) shows question
            // marks under id 1; object 0xF shows Camp packet 0x28 under id 2.
            let mut ops = vec![camp(3, 2, 0x10)];
            for row in 0..10u8 {
                tec_message(&mut ops, 5 + row, 0, source, row, 0);
                if !available(row) {
                    ops.push(CampMsgOp::Questions {
                        object: 5 + row,
                        index: 1,
                    });
                }
            }
            ops.push(camp(0x0F, 2, 0x28));
            windows.push(plain(CampWindowKey::TecList, 0, ops));
            // The list's init adds its simple info after its own update;
            // switching passes no question flag.
            let info = tec.info_technique(available);
            windows.push(plain(
                CampWindowKey::TecInfo,
                info.map_or(u32::MAX, u32::from),
                tec_simple_info_ops(source, info, false),
            ));
        }
        if let Some(volty) = personal.volty {
            // The volty window's push adds the info with technique 0xB for the
            // current character, else 0xA; moving the cursor to row 1 switches
            // to 0xB / 0xA without the flag, to row 2 to 0xA with the flag set
            // unless on the second row.
            let second = facts.volty_second_row == Some(true);
            let (technique, questions) = if volty.row == 2 {
                (0x0A, !second)
            } else if facts.current_hero {
                (0x0B, false)
            } else {
                (0x0A, false)
            };
            windows.push(plain(
                CampWindowKey::VoltyInfo,
                u32::from(technique) | (u32::from(questions) << 8),
                tec_simple_info_ops(source, Some(technique), questions),
            ));
        }
    }

    /// The Items page's windows (the item back window, its list, its simple
    /// info and the action window).
    fn items_page_text(&self, windows: &mut Vec<CampWindowDesired>) {
        use super::super::game_mode::{CampItemsFocus, CampPage};
        let menu = &self.game_mode.menu;
        let Some(child) = menu
            .items
            .as_ref()
            .filter(|_| menu.active && menu.page == CampPage::Items)
        else {
            return;
        };
        let plain = |key, ops| CampWindowDesired {
            key,
            subject: 0,
            ops,
            waiting: false,
        };
        let special = child.special_bank;
        // Item back window: with the list on the normal bank and a
        // current-character record, object 1 shows Camp packet 0x14 under id 0;
        // with no record, nothing; else object 1 clears.
        let back = if special {
            vec![CampMsgOp::Clear { object: 1 }]
        } else {
            let current = self
                .session_seed
                .as_ref()
                .map_or(0, |seed| seed.state.config.current_character());
            if self.camp_record(current).is_some() {
                vec![camp(1, 0, 0x14)]
            } else {
                Vec::new()
            }
        };
        windows.push(plain(CampWindowKey::ItemBack, back));
        // Item list: object 0x31 shows Camp packet 0x2D on the special bank,
        // else 0x2C (id 0); rows 0..7 show the entry's item name and icon on
        // object 3 + row under id 0, and a row past the count with item 0
        // clears.
        let rows = menu.items_rows.as_deref().unwrap_or(&[]);
        let window = child.visible_window(rows.len());
        let mut list = vec![camp(0x31, 0, if special { 0x2D } else { 0x2C })];
        for row in 0..8u8 {
            let item = rows
                .get(window.start + usize::from(row))
                .map_or(0, |row| row.item);
            list.push(CampMsgOp::ItemName {
                object: 3 + row,
                index: 0,
                item,
            });
        }
        windows.push(plain(CampWindowKey::ItemList, list));
        // Item simple info: without the Camp flag object 3 shows the item's
        // description under id 0; with it, the Camp packet under id 1. Writers:
        // a tab under the cursor (packets 0x1C..0x1F, flag set); the list's row
        // (item 0 clears object 3 without an update; else it switches to the
        // item).
        let info = if menu.items_focus == Some(CampItemsFocus::Tabs) {
            vec![camp(3, 1, 0x1C + u16::from(child.tab.index()))]
        } else {
            let item = rows.get(child.selected_row).map_or(0, |row| row.item);
            if item == 0 {
                // No update: the ids the last one took stay held.
                let mut ops: Vec<CampMsgOp> = menu
                    .text
                    .window(CampWindowKey::ItemSimpleInfo)
                    .map(|state| {
                        state
                            .ops
                            .iter()
                            .filter_map(|op| match op {
                                CampMsgOp::Packet { index, .. } => Some(id(*index)),
                                CampMsgOp::Id { index } => Some(id(*index)),
                                _ => None,
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                ops.push(CampMsgOp::Clear { object: 3 });
                ops
            } else {
                let mut ops = Vec::new();
                item_message(&mut ops, 3, 0, item, 1);
                ops
            }
        };
        windows.push(plain(CampWindowKey::ItemSimpleInfo, info));
        // Item action: object 3 shows Camp packet 0x17 for item kind 4, else
        // 0x15 (id 0); object 5 shows packet 0x16 under id 0.
        if let Some(action) = menu.items_action.as_ref().filter(|_| {
            matches!(
                menu.items_focus,
                Some(
                    CampItemsFocus::Action
                        | CampItemsFocus::Count
                        | CampItemsFocus::LastAsk
                        | CampItemsFocus::AskResult
                        | CampItemsFocus::CountResult
                        | CampItemsFocus::ActionResult
                        | CampItemsFocus::Use
                )
            )
        }) {
            windows.push(plain(
                CampWindowKey::ItemAct,
                vec![
                    camp(3, 0, if action.facts.kind == 4 { 0x17 } else { 0x15 }),
                    camp(5, 0, 0x16),
                ],
            ));
        }
    }

    /// The personal record's name words, ailment and skill bytes of `character`
    /// (after the abstract character number is resolved), or `None` without a
    /// record.
    fn camp_record(&self, character: u16) -> Option<(Vec<u16>, u8, u8)> {
        if character == 0 || character >= 0x131 {
            return None;
        }
        let seed = self.session_seed.as_ref()?;
        let person = seed.state.people.get(u32::from(character))?;
        let bytes = person.prefix();
        let words = (0..16)
            .map(|index| u16::from_le_bytes([bytes[0x2C + index * 2], bytes[0x2D + index * 2]]))
            .collect();
        Some((words, bytes[0x54], bytes[0x58]))
    }

    /// The Camp windows the port keeps live, in the order the manager added
    /// them, each with its window's text update.
    pub(crate) fn camp_text_windows(&self) -> Vec<CampWindowDesired> {
        let menu = &self.game_mode.menu;
        let mut windows = Vec::new();
        let party = self
            .session_seed
            .as_ref()
            .map(|seed| seed.state.config.party());
        // The party status cards are added in slot order; each card's init ends
        // in its update.
        for (slot, window) in menu.party_card_windows.iter().enumerate() {
            if window.is_none() {
                continue;
            }
            let character = party.map_or(0, |party| party[slot]);
            let ops = self.card_ops(character);
            windows.push(CampWindowDesired {
                key: CampWindowKey::Card(slot as u8),
                subject: u32::from(character),
                ops,
                waiting: false,
            });
        }
        // Control info: object 4 shows the control-info packet under id 0.
        let guide = vec![camp(4, 0, CTRL_INFO_PACKET)];
        if menu.ctrl_info.is_some() {
            windows.push(CampWindowDesired {
                key: CampWindowKey::CtrlInfo,
                subject: 0,
                ops: guide.clone(),
                waiting: false,
            });
        }
        if menu.ctrl_info_exit.is_some() {
            windows.push(CampWindowDesired {
                key: CampWindowKey::CtrlInfoExit,
                subject: 0,
                ops: guide,
                waiting: false,
            });
        }
        if let Some(personal) = menu.status_personal {
            windows.push(self.personal_status_text(personal.character));
            self.personal_section_text(&personal, &mut windows);
            self.personal_child_text(&personal, &mut windows);
        }
        self.items_closing_text(&mut windows);
        self.items_page_text(&mut windows);
        self.items_detail_text(&mut windows);
        if let Some(child) = menu.items_use.as_ref() {
            self.item_use_text(child, &mut windows);
        }
        if let Some(link) = menu.link.as_ref() {
            self.link_text(link, &mut windows);
        }
        if let Some(map) = menu.map.as_ref().filter(|_| menu.active && menu.kind == 4) {
            windows.push(self.map_name_text(map));
        }
        // Book view: object 4 shows the book's message at the current page
        // under id 0. The window exists once the book's loading set it up.
        if let Some(book) = menu.items_book.filter(|book| book.window_shown()) {
            windows.push(CampWindowDesired {
                key: CampWindowKey::BookView,
                subject: (u32::from(book.index) << 16) | u32::from(book.page),
                ops: vec![packet(
                    4,
                    0,
                    CampTextSource::MessageData(book.message()),
                    book.page,
                )],
                waiting: false,
            });
        }
        windows
    }

    /// The character status card's text (the Top card and, through the item
    /// status card's base call, the Use page's cards): a character of 0x132 or
    /// more, or no record, makes nothing; object 10 shows the name under id 0,
    /// object 14 the skill name under id 1.
    fn card_ops(&self, character: u16) -> Vec<CampMsgOp> {
        let mut ops = Vec::new();
        if let Some((words, _, skill)) = self.camp_record(character) {
            ops.push(chara_name(10, 0, Some(words)));
            skill_name(&mut ops, 14, 1, skill);
        }
        ops
    }

    /// The Link page's windows. They live while the port draws the Link
    /// page (the page, or the Top cursor on its tag once it exists):
    /// the link base creates the Navi, whose init runs its update before adding
    /// the Rank window; the List and DInfo come later.
    fn link_text(
        &self,
        link: &crate::message::window_link::LinkState,
        windows: &mut Vec<CampWindowDesired>,
    ) {
        use super::super::game_mode::CampPage;
        use crate::message::window_link::LinkStage;
        let menu = &self.game_mode.menu;
        if !menu.active
            || menu.child_owns_screen()
            || !(menu.page == CampPage::Link || (menu.page == CampPage::Top && menu.selection == 3))
        {
            return;
        }
        let plain = |key, subject, ops| CampWindowDesired {
            key,
            subject,
            ops,
            waiting: false,
        };
        // Link navi: object 3 shows Camp packet 0x24 under id 1; per slot 0..3
        // the slot's id (config flags 0x6B3 + 8 * slot): nonzero shows the link
        // name on object 0xC + slot under id 0; zero shows Camp packet 0x27
        // under id 1.
        let mut ops = vec![camp(3, 1, 0x24)];
        for (slot, link_id) in link.equipped_ids.into_iter().enumerate() {
            let object = 0x0C + slot as u8;
            if link_id != 0 {
                link_message(&mut ops, object, 0, LINK_NAMES, link_id);
            } else {
                ops.push(camp(object, 1, 0x27));
            }
        }
        windows.push(plain(CampWindowKey::LinkNavi, 0, ops));
        // Link rank: object 3 shows the link name under id 1; per party member
        // 0..3 with an id, a nonzero member shows the name on object rank + 5
        // under id 0, else clears; with no id object i + 5 clears; object 0x19
        // shows Camp packet 0x28 under id 2.
        let ranking = matches!(link.stage, LinkStage::Rank | LinkStage::RankResult);
        let (view_id, ranks) = if ranking {
            (link.candidate_id, link.ranks)
        } else {
            (link.rank_view_id, link.rank_view_ranks)
        };
        let party = self
            .session_seed
            .as_ref()
            .map_or([0; 5], |seed| seed.state.config.party());
        let mut ops = Vec::new();
        link_message(&mut ops, 3, 1, LINK_NAMES, view_id);
        for (member, rank) in ranks.into_iter().enumerate() {
            if view_id == 0 {
                ops.push(CampMsgOp::Clear {
                    object: member as u8 + 5,
                });
                continue;
            }
            let object = (i32::from(rank) + 5) as u8;
            let character = party[member];
            if character != 0 {
                ops.push(chara_name(
                    object,
                    0,
                    self.camp_record(character).map(|(words, _, _)| words),
                ));
            } else {
                ops.push(CampMsgOp::Clear { object });
            }
        }
        ops.push(camp(0x19, 2, 0x28));
        windows.push(plain(CampWindowKey::LinkRank, u32::from(view_id), ops));
        // Link list: object 4 shows Camp packet 0x25 under id 1; object 0x1A
        // shows packet 0x26 under id 1 (colour 0x80282828 when the equipped id
        // is 0); rows 0..9 within the count show the link name on object 0x10 +
        // row under id 0, else clear.
        if matches!(link.stage, LinkStage::List | LinkStage::ListResult) {
            let mut ops = vec![camp(4, 1, 0x25), camp(0x1A, 1, 0x26)];
            for row in 0..10u8 {
                match link.list_rows.get(usize::from(row)) {
                    Some(&link_id) => link_message(&mut ops, 0x10 + row, 0, LINK_NAMES, link_id),
                    None => ops.push(CampMsgOp::Clear { object: 0x10 + row }),
                }
            }
            windows.push(plain(CampWindowKey::LinkList, 0, ops));
        }
        // Link detail: object 3 shows the link name under id 0, object 5 the
        // link details under id 1. It is a single-instance window: opened while
        // an older one still plays its exit, it waits (bit 3) until that one
        // goes.
        let dinfo = |link_id: u8| {
            let mut ops = Vec::new();
            link_message(&mut ops, 3, 0, LINK_NAMES, link_id);
            link_message(&mut ops, 5, 1, LINK_DETAILS, link_id);
            ops
        };
        let exits = link.detail_exits();
        let serials = link.detail_exit_serials();
        for (exit, serial) in exits.into_iter().zip(serials) {
            if let (Some((link_id, _)), Some(serial)) = (exit, serial) {
                windows.push(plain(
                    CampWindowKey::LinkDInfoExit(serial),
                    u32::from(link_id),
                    dinfo(link_id),
                ));
            }
        }
        if let Some(link_id) = link.detail_id {
            windows.push(CampWindowDesired {
                key: CampWindowKey::LinkDInfo(link.detail_serial()),
                subject: u32::from(link_id),
                ops: dinfo(link_id),
                waiting: exits.iter().any(Option::is_some),
            });
        }
    }

    /// Enemy status: for all enemies object 4 shows Camp packet 0x13 under id
    /// 2; else object 4 shows the enemy's name under id 0, found by scanning
    /// the character parameters (0x6C-byte rows) from row `enemy - 0x3E8` to
    /// the first zero key `+0x26`, for key `enemy` and `(+0x10 >> 5) & 0xF ==
    /// variant`, with no retry; the name is the row's `+0x2C` words.
    fn enemy_status_ops(&self, all: bool, enemy: u32, variant: u8) -> Vec<CampMsgOp> {
        if all {
            return vec![camp(4, 2, 0x13)];
        }
        vec![chara_name(4, 0, self.enemy_name(enemy, variant))]
    }

    /// A person (an id below 0x131) is named from their record, a monster
    /// from its enemy parameters.
    fn enemy_name(&self, enemy: u32, variant: u8) -> Option<Vec<u16>> {
        if let Ok(person) = u16::try_from(enemy)
            && person < 0x131
        {
            return self.camp_record(person).map(|(words, _, _)| words);
        }
        if !(0x3E9..0x499).contains(&enemy) {
            return None;
        }
        let tables = self.battle.tables.as_ref()?;
        let rows = tables.enemy_parameters.as_chunks::<0x6C>().0;
        let key = enemy as u16;
        let row = rows
            .iter()
            .skip(usize::try_from(enemy - 0x3E8).ok()?)
            .take_while(|row| u16::from_le_bytes([row[0x26], row[0x27]]) != 0)
            .find(|row| {
                u16::from_le_bytes([row[0x26], row[0x27]]) == key
                    && ((u16::from_le_bytes([row[0x10], row[0x11]]) >> 5) & 0xF)
                        == u16::from(variant & 0x1F)
            })?;
        Some(
            (0..16)
                .map(|index| u16::from_le_bytes([row[0x2C + index * 2], row[0x2D + index * 2]]))
                .collect(),
        )
    }

    /// The Personal page's description window and item details.
    fn personal_child_text(
        &self,
        personal: &super::super::game_mode::StatusPersonalChild,
        windows: &mut Vec<CampWindowDesired>,
    ) {
        use super::super::camp_personal_info::PersonalInfoMessage;
        let plain = |key, subject, ops| CampWindowDesired {
            key,
            subject,
            ops,
            waiting: false,
        };
        // Character simple info, by kind: 2 skill shows the skill info on
        // object 2 under id 0 (1..0x27: member 6 packet id - 1); 3..6
        // equipment, the item description; 7..11 technique, its info (id < 0xC:
        // packet 1 + 2 * id); else clears.
        let info_ops = |message: PersonalInfoMessage| {
            let mut ops = Vec::new();
            match message {
                PersonalInfoMessage::Skill(skill) => {
                    if (1..0x28).contains(&skill) {
                        ops.push(packet(2, 0, SKILL_INFO, skill - 1));
                    } else {
                        ops.push(id(0));
                        ops.push(CampMsgOp::Clear { object: 2 });
                    }
                }
                PersonalInfoMessage::Equipment(item) => item_message(&mut ops, 2, 0, item, 1),
                PersonalInfoMessage::Technique {
                    character,
                    style,
                    weapon,
                    id: tec,
                } => {
                    if tec < 0xC {
                        ops.push(packet(
                            2,
                            0,
                            CampTextSource::Technique {
                                character,
                                style,
                                weapon,
                            },
                            1 + 2 * u16::from(tec),
                        ));
                    } else {
                        ops.push(id(0));
                        ops.push(CampMsgOp::Clear { object: 2 });
                    }
                }
            }
            ops
        };
        if let Some(window) = personal.info.departing {
            windows.push(plain(
                CampWindowKey::ChrSInfoExit,
                0,
                info_ops(window.message),
            ));
        }
        if let Some(window) = personal.info.active {
            windows.push(plain(CampWindowKey::ChrSInfo, 0, info_ops(window.message)));
        }
        // Equipment detail is single-instance: a new detail opened while an
        // older one plays its exit waits.
        if let Some(detail) = personal.info.closing {
            windows.push(plain(
                CampWindowKey::PersonalDetailClosing,
                u32::from(detail.item),
                detail_ops(detail.item),
            ));
        }
        if let Some(detail) = personal.info.detail {
            windows.push(CampWindowDesired {
                key: CampWindowKey::PersonalDetail,
                subject: u32::from(detail.item),
                ops: detail_ops(detail.item),
                waiting: personal.info.closing.is_some() && detail.exit_clock().is_none(),
            });
        }
        if let Some(list) = personal.list.filter(|list| list.skills) {
            // Skill simple info: skill -1 clears object 3 without an id; else
            // object 3 shows the skill info under id 0.
            let mut ops = Vec::new();
            let skill = list.id();
            match skill {
                Some(skill) if (1..0x28).contains(&skill) => {
                    ops.push(packet(3, 0, SKILL_INFO, u16::from(skill - 1)));
                }
                Some(_) => {
                    ops.push(id(0));
                    ops.push(CampMsgOp::Clear { object: 3 });
                }
                None => ops.push(CampMsgOp::Clear { object: 3 }),
            }
            windows.push(plain(
                CampWindowKey::SkillSimpleInfo,
                skill.map_or(u32::MAX, u32::from),
                ops,
            ));
        }
        if let Some(list) = personal.list.filter(|list| !list.skills)
            && let Some(tactic) = list.id()
        {
            // Order detail (single instance): object 3 shows the tactic name
            // under id 0, object 5 the tactic details under id 1 (tactic 0
            // clears, else member 4's packet `tactic`). The port keeps one
            // tactic for the open and the exiting details, as its drawing does.
            let ops = || {
                let mut ops = Vec::new();
                if tactic == 0 {
                    ops.extend([id(0), CampMsgOp::Clear { object: 3 }]);
                    ops.extend([id(1), CampMsgOp::Clear { object: 5 }]);
                } else {
                    ops.push(packet(3, 0, TACTICS_NAMES, u16::from(tactic)));
                    ops.push(packet(5, 1, TACTICS_DETAILS, u16::from(tactic)));
                }
                ops
            };
            for (bits, serial) in [
                (list.detail_exit_older_bits, list.detail_serials[2]),
                (list.detail_exit_bits, list.detail_serials[1]),
            ] {
                if bits.is_some() {
                    windows.push(plain(
                        CampWindowKey::OrderDetailExit(serial),
                        u32::from(tactic),
                        ops(),
                    ));
                }
            }
            if list.detail_bits.is_some() {
                windows.push(CampWindowDesired {
                    key: CampWindowKey::OrderDetail(list.detail_serials[0]),
                    subject: u32::from(tactic),
                    ops: ops(),
                    waiting: list.detail_exit_bits.is_some()
                        || list.detail_exit_older_bits.is_some(),
                });
            }
        }
        if let Some(list) = personal.equipment.as_ref() {
            // Equipment simple info: object 3 shows the row's item description
            // under id 0.
            let mut ops = Vec::new();
            let item = list.selected().map_or(0, |row| row.item);
            item_message(&mut ops, 3, 0, item, 1);
            windows.push(plain(CampWindowKey::EquipSimpleInfo, u32::from(item), ops));
            let [open, exit, older] = list.detail_items;
            for (serial, bits, item) in [
                (list.detail_serials[2], list.detail_exit_older_bits, older),
                (list.detail_serials[1], list.detail_exit_bits, exit),
            ] {
                if bits.is_some() {
                    windows.push(plain(
                        CampWindowKey::EquipDetailExit(serial),
                        u32::from(item),
                        detail_ops(item),
                    ));
                }
            }
            if list.detail_bits.is_some() {
                windows.push(CampWindowDesired {
                    key: CampWindowKey::EquipDetail(list.detail_serials[0]),
                    subject: u32::from(open),
                    ops: detail_ops(open),
                    waiting: list.detail_exit_bits.is_some()
                        || list.detail_exit_older_bits.is_some(),
                });
            }
        }
    }

    /// A deleted Items page's back window, list and simple info keep their
    /// text, unchanged, until each one's exit ends.
    fn items_closing_text(&self, windows: &mut Vec<CampWindowDesired>) {
        let menu = &self.game_mode.menu;
        let Some(closing) = menu.items_closing.as_ref().filter(|_| menu.active) else {
            return;
        };
        for (live, from, to) in [
            (
                closing.back_live(),
                CampWindowKey::ItemBack,
                CampWindowKey::ItemBackExit,
            ),
            (
                closing.list_live(),
                CampWindowKey::ItemList,
                CampWindowKey::ItemListExit,
            ),
            (
                closing.info_live(),
                CampWindowKey::ItemSimpleInfo,
                CampWindowKey::ItemSimpleInfoExit,
            ),
        ] {
            if !live {
                continue;
            }
            if let Some(state) = menu.text.window(to).or_else(|| menu.text.window(from)) {
                windows.push(CampWindowDesired {
                    key: to,
                    subject: state.subject,
                    ops: state.ops.clone(),
                    waiting: false,
                });
            }
        }
    }

    /// The Items page's item detail windows.
    fn items_detail_text(&self, windows: &mut Vec<CampWindowDesired>) {
        let menu = &self.game_mode.menu;
        let exits = menu.items_view.detail_exits();
        let serials = menu.items_view.detail_exit_serials();
        for (exit, serial) in exits.into_iter().zip(serials) {
            if let (Some((item, _)), Some(serial)) = (exit, serial) {
                windows.push(CampWindowDesired {
                    key: CampWindowKey::ItemDetailExit(serial),
                    subject: u32::from(item),
                    ops: detail_ops(item),
                    waiting: false,
                });
            }
        }
        if let Some(detail) = menu.items_detail.as_ref() {
            windows.push(CampWindowDesired {
                key: CampWindowKey::ItemDetail(detail.serial),
                subject: u32::from(detail.item),
                ops: detail_ops(detail.item),
                waiting: exits.iter().any(Option::is_some),
            });
        }
    }

    /// The map name on object 2: no map clears; a point name shows the map's
    /// point name under id 1 (map 1..0xBB7: packet map % 1000 of the region's
    /// point names, else clears); else the field map's own name RMF attached to
    /// the talk's slot 1 shows packet 0 under id 0. Attaching fails while the
    /// talk runs from slot 1, and the window then keeps the old message.
    fn map_name_text(&self, map: &super::super::game_mode::MapCamp) -> CampWindowDesired {
        use super::super::game_mode::MapName;
        let mut ops = Vec::new();
        let subject = match map.name() {
            None => {
                ops.push(CampMsgOp::Clear { object: 2 });
                0
            }
            Some(MapName::Point(point)) => {
                if (1..0xBB8).contains(&point) {
                    // `divu map, 0x3E8`, `mfhi`: the packet is map % 1000 (the
                    // region files hold packets 0..count for maps n000..n000 +
                    // count - 1).
                    ops.push(packet(
                        2,
                        1,
                        CampTextSource::MapPointNames(map.region.unwrap_or(0)),
                        crate::message::warp::name_packet(point),
                    ));
                } else {
                    ops.push(id(1));
                    ops.push(CampMsgOp::Clear { object: 2 });
                }
                u32::from(point)
            }
            Some(MapName::Field(field)) => {
                // A failed attach returns before anything changes: with the
                // map's name RMF not loaded the window keeps what it had.
                let source = CampTextSource::MapNames(field);
                let attach_fails = !self.game_mode.menu.text.sources.files.contains_key(&source)
                    || self.talk.file_slot() == 1;
                if attach_fails
                    && let Some(state) = self.game_mode.menu.text.window(CampWindowKey::MapName)
                {
                    return CampWindowDesired {
                        key: CampWindowKey::MapName,
                        subject: state.subject,
                        ops: state.ops.clone(),
                        waiting: false,
                    };
                }
                if self.talk.file_slot() == 1 {
                    // A new window whose first map-name draw failed: no text.
                    return CampWindowDesired {
                        key: CampWindowKey::MapName,
                        subject: 0,
                        ops,
                        waiting: false,
                    };
                }
                ops.push(packet(2, 0, source, 0));
                0x8000_0000 | field
            }
        };
        CampWindowDesired {
            key: CampWindowKey::MapName,
            subject,
            ops,
            waiting: false,
        }
    }

    /// The Use page's windows (the item party status and its children).
    fn item_use_text(
        &self,
        child: &super::super::camp_item_use::CampItemUse,
        windows: &mut Vec<CampWindowDesired>,
    ) {
        let plain = |key, subject, ops| CampWindowDesired {
            key,
            subject,
            ops,
            waiting: false,
        };
        for (index, card) in child.cards.iter().enumerate() {
            // Enemy targets are enemy status windows.
            if let Some(target) = child
                .battle_targets
                .get(index)
                .filter(|target| target.enemy)
            {
                windows.push(plain(
                    CampWindowKey::UseEnemy(index as u8),
                    target.character,
                    self.enemy_status_ops(child.all, target.character, target.model_variant),
                ));
                continue;
            }
            let Ok(character) = u16::try_from(card.character) else {
                continue;
            };
            if character >= 0x131 {
                continue;
            }
            windows.push(plain(
                CampWindowKey::UseCard(index as u8),
                card.character,
                self.card_ops(character),
            ));
        }
        // Ability: without a life it returns before its messages; else objects
        // 2..5 take Camp packets 0..3 under id 1.
        let ability_ops = |ability: &super::super::camp_item_use::CampUseAbility| {
            if ability.numbers.is_none() {
                Vec::new()
            } else {
                (0..4u8)
                    .map(|row| camp(2 + row, 1, u16::from(row)))
                    .collect()
            }
        };
        if let Some(ability) = child.ability.as_ref() {
            windows.push(plain(
                CampWindowKey::UseAbility(ability.serial),
                ability.character,
                ability_ops(ability),
            ));
        }
        for ability in &child.ability_exits {
            windows.push(plain(
                CampWindowKey::UseAbilityExit(ability.serial),
                ability.character,
                ability_ops(ability),
            ));
        }
        // Order get: object 3 shows the tactic name under id 0 (tactic 0
        // clears); object 4 shows Camp packet 0x20 under id 1.
        if child.order_get.is_some() {
            let tactic = child.selection.book_tactic().unwrap_or(0);
            let mut ops = Vec::new();
            if tactic == 0 {
                ops.push(id(0));
                ops.push(CampMsgOp::Clear { object: 3 });
            } else {
                ops.push(packet(3, 0, TACTICS_NAMES, u16::from(tactic)));
            }
            ops.push(camp(4, 1, 0x20));
            windows.push(plain(CampWindowKey::UseOrderGet, u32::from(tactic), ops));
        }
        // Item warning: object 3 shows the warning's Camp packet under id 0.
        if let Some((message, _)) = child.warning.as_ref() {
            windows.push(plain(
                CampWindowKey::UseWarning,
                u32::from(*message),
                vec![camp(3, 0, *message)],
            ));
        }
        if let Some(subject) = child.warning_exit.as_ref().map(|_| 0) {
            // The exit keeps the window (and the message it moved with);
            // deleting runs no update. `subject` 0 and no steps for a
            // window that never had a message here (a restored state).
            let kept = self
                .game_mode
                .menu
                .text
                .window(CampWindowKey::UseWarningExit)
                .map(|state| (state.subject, state.ops.clone()));
            let moved = self
                .game_mode
                .menu
                .text
                .window(CampWindowKey::UseWarning)
                .filter(|_| child.warning.is_none())
                .map(|state| (state.subject, state.ops.clone()));
            let (subject, ops) = moved.or(kept).unwrap_or((subject, Vec::new()));
            windows.push(plain(CampWindowKey::UseWarningExit, subject, ops));
        }
        // Item last ask: objects 4, 5, 7 take Camp packets 0x18, 0x19, 0x1A
        // under id 0.
        if child.ask.is_some() {
            windows.push(plain(
                CampWindowKey::UseLastAsk,
                0,
                vec![camp(4, 0, 0x18), camp(5, 0, 0x19), camp(7, 0, 0x1A)],
            ));
        }
    }

    /// The personal status window's text.
    fn personal_status_text(&self, character: u16) -> CampWindowDesired {
        // Six Camp labels under id 0.
        let mut ops = vec![
            camp(0x0B, 0, 4),
            camp(0x0F, 0, 0),
            camp(0x10, 0, 1),
            camp(0x11, 0, 2),
            camp(0x12, 0, 3),
            camp(0x19, 0, 0x21),
        ];
        let record = self.camp_record(character);
        // Object 2: the character name under id 1.
        ops.push(chara_name(
            2,
            1,
            record.as_ref().map(|(words, _, _)| words.clone()),
        ));
        // The record's bytes; the port reads them only with a record.
        let (ailment, skill) = record.map_or((0, 0), |(_, ailment, skill)| (ailment, skill));
        // Object 5: the ailment name under id 2.
        queer_name(&mut ops, 5, 2, ailment);
        // Object 0x1A: the skill name under id 3.
        skill_name(&mut ops, 0x1A, 3, skill);
        CampWindowDesired {
            key: CampWindowKey::PersonalStatus,
            subject: u32::from(character),
            ops,
            waiting: false,
        }
    }

    /// The text step (see `CampText::apply`). The Camp task runs after the
    /// scene's post pass (the previous frame's cache refresh) and before the
    /// next; the application mode runs before the message phase here, so the
    /// pool is used directly.
    pub(crate) fn run_camp_text(&mut self) {
        let desired = self.camp_text_windows();
        self.map_name_talk_exit(&desired);
        let pool = &mut self.talk.runtime.text_pool;
        let mut moves = vec![
            (CampWindowKey::CtrlInfo, CampWindowKey::CtrlInfoExit),
            (CampWindowKey::UseWarning, CampWindowKey::UseWarningExit),
            (CampWindowKey::ChrSInfo, CampWindowKey::ChrSInfoExit),
            (
                CampWindowKey::PersonalDetail,
                CampWindowKey::PersonalDetailClosing,
            ),
        ];
        let menu = &self.game_mode.menu;
        // A deleted Items page's windows keep their text through their exits;
        // a new Items page's windows keep their own.
        if menu.items_closing.is_some() && menu.items.is_none() {
            moves.extend([
                (CampWindowKey::ItemBack, CampWindowKey::ItemBackExit),
                (CampWindowKey::ItemList, CampWindowKey::ItemListExit),
                (
                    CampWindowKey::ItemSimpleInfo,
                    CampWindowKey::ItemSimpleInfoExit,
                ),
            ]);
        }
        // A detail closing keeps its window (and text) through its exit.
        for serial in menu.items_view.detail_exit_serials().into_iter().flatten() {
            moves.push((
                CampWindowKey::ItemDetail(serial),
                CampWindowKey::ItemDetailExit(serial),
            ));
        }
        if let Some(personal) = menu.status_personal {
            if let Some(list) = personal.equipment.as_ref() {
                for serial in [list.detail_serials[1], list.detail_serials[2]] {
                    moves.push((
                        CampWindowKey::EquipDetail(serial),
                        CampWindowKey::EquipDetailExit(serial),
                    ));
                }
            }
            if let Some(list) = personal.list {
                for serial in [list.detail_serials[1], list.detail_serials[2]] {
                    moves.push((
                        CampWindowKey::OrderDetail(serial),
                        CampWindowKey::OrderDetailExit(serial),
                    ));
                }
            }
        }
        // The delete request plays the exit; the window and its text live on.
        if let Some(child) = self.game_mode.menu.items_use.as_ref() {
            for exit in &child.ability_exits {
                moves.push((
                    CampWindowKey::UseAbility(exit.serial),
                    CampWindowKey::UseAbilityExit(exit.serial),
                ));
            }
        }
        if let Some(link) = self.game_mode.menu.link.as_ref() {
            for serial in link.detail_exit_serials().into_iter().flatten() {
                moves.push((
                    CampWindowKey::LinkDInfo(serial),
                    CampWindowKey::LinkDInfoExit(serial),
                ));
            }
        }
        self.game_mode.menu.text.apply(&desired, &moves, pool);
    }

    /// The map-name field branch, when it runs (a field name the window does
    /// not hold yet) and the attach succeeded: a running talk is ended before
    /// the message is set. The talk exit's sound stop goes out as the time
    /// change's detached path sends it (clock.rs step 4).
    fn map_name_talk_exit(&mut self, desired: &[CampWindowDesired]) {
        let Some(want) = desired
            .iter()
            .find(|want| want.key == CampWindowKey::MapName)
        else {
            return;
        };
        if want.subject & 0x8000_0000 == 0 || want.ops.is_empty() {
            return;
        }
        let held = self
            .game_mode
            .menu
            .text
            .window(CampWindowKey::MapName)
            .is_some_and(|state| state.subject == want.subject && state.ops == want.ops);
        let slot = self.talk.file_slot();
        if held || slot == -1 || slot == 1 {
            return;
        }
        if self.audio.voice.playing() {
            self.audio.voices_cut = self.audio.voices_cut.saturating_add(1);
        }
        self.audio.voice.alias = None;
        self.audio.voice_secondary.alias = None;
        self.talk
            .runtime
            .rmf_exit(&mut crate::message::talk::NoVoiceSink);
        self.push_audio_request(super::super::audio::stop_type_se(2, 6));
        let mut talk_events = Vec::new();
        self.talk.runtime.take_events(&mut talk_events);
        for event in &talk_events {
            self.route_message_event(event);
        }
        self.talk.snapshot = self.talk.runtime.snapshot(self.tick);
    }

    /// Load the message files the live Camp windows read, between updates, so
    /// they are loaded before the windows run. A file the provider cannot give
    /// stays not loaded, and starting it answers -1.
    pub(crate) fn prepare_camp_text_sources(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<()> {
        if !self.game_mode.menu.active {
            return Ok(());
        }
        let mut wanted = std::collections::BTreeSet::new();
        for window in self.camp_text_windows() {
            for op in window.ops {
                if let CampMsgOp::Packet { source, .. } = op {
                    wanted.insert(source);
                }
            }
        }
        // The question mark (Shift-JIS 0x8148) as the font converts it.
        let question = self
            .talk
            .font()
            .and_then(|font| font.glyph_for_shift_jis(0x4881));
        self.game_mode.menu.text.sources.question = question;
        let mut items = std::collections::BTreeSet::new();
        for window in self.camp_text_windows() {
            for op in window.ops {
                if let CampMsgOp::ItemName { item, .. } = op {
                    items.insert(item);
                }
            }
        }
        for item in items {
            if self
                .game_mode
                .menu
                .text
                .sources
                .item_names
                .contains_key(&item)
            {
                continue;
            }
            if self
                .game_mode
                .menu
                .text
                .sources
                .item_attempted
                .contains(&item)
            {
                continue;
            }
            if let Some(words) = assets.camp_item_name_words(item)? {
                self.game_mode
                    .menu
                    .text
                    .sources
                    .item_names
                    .insert(item, words);
            } else {
                self.game_mode.menu.text.sources.item_attempted.insert(item);
            }
        }
        // The Camp's own message file and its OtherData members are loaded by
        // the Camp's loading state before any window exists; ask for them as
        // soon as the Camp is up, not when a window first names them.
        wanted.insert(CampTextSource::MessageData(5));
        for member in 3..=10 {
            wanted.insert(CampTextSource::OtherData {
                container: 1,
                member,
            });
        }
        for source in wanted {
            let sources = &mut self.game_mode.menu.text.sources;
            if sources.files.contains_key(&source) || sources.attempted.contains(&source) {
                continue;
            }
            if let Some(packets) = assets.camp_message_packets(source)? {
                let sources = &mut self.game_mode.menu.text.sources;
                if matches!(source, CampTextSource::Technique { .. }) {
                    sources.last_technique = Some(source);
                }
                sources.files.insert(source, packets);
            } else {
                self.game_mode.menu.text.sources.attempted.insert(source);
            }
        }
        self.game_mode.menu.text.sources.prepared = true;
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/application_runtime/camp_text_tests.rs"]
mod tests;
