//! The Camp windows' `CCampMsgObject` text on the shared text pool
//! (`gpCTMessage`): which windows the port keeps, each class's `Update` in
//! its `GetMsgID` / setter order, and the message files they read.

use super::super::camp_personal::CampPersonalPresentation;
use super::super::game_mode::{CampWindowDesired, CampWindowKey};
use super::super::{EventAssets, World};
use crate::message::text_pool::{CampMsgOp, CampTextSource};
use std::io;

/// `CRadiCampBasic::GetCampMsg` USA4144C0 answers `this + 0x2C`, the Camp
/// message (`CCampMsg`), message data 5.
pub const CAMP_MESSAGE: CampTextSource = CampTextSource::MessageData(5);

/// `CRadiCampBasic::GetSkillNameMsg` USA4145F0: the Camp OtherData
/// (`this + 0x84`) RMF member 5.
pub const SKILL_NAMES: CampTextSource = CampTextSource::OtherData {
    container: 1,
    member: 5,
};

/// `CRadiCampBasic::GetTacticsNameMsg` USA414550: the Camp OtherData RMF
/// member 3.
pub const TACTICS_NAMES: CampTextSource = CampTextSource::OtherData {
    container: 1,
    member: 3,
};

/// `CRadiCampBasic::GetLinkNameMsg` USA414690: the Camp OtherData RMF
/// member 7.
pub const LINK_NAMES: CampTextSource = CampTextSource::OtherData {
    container: 1,
    member: 7,
};

/// `CRadiCampBasic::GetLinkDetailInfoMsg` USA4146E0: member 8.
pub const LINK_DETAILS: CampTextSource = CampTextSource::OtherData {
    container: 1,
    member: 8,
};

/// `SetLinkNameMsg` USA3234F0 / `SetLinkDInfoMsg` 323440: id 1..10 ->
/// SetRmfMsg with packet id - 1 (323514..323554), else ClearMsg.
fn link_message(ops: &mut Vec<CampMsgOp>, object: u8, index: u8, source: CampTextSource, link: u8) {
    if (1..=10).contains(&link) {
        ops.push(packet(object, index, source, u16::from(link - 1)));
    } else {
        ops.push(id(index));
        ops.push(CampMsgOp::Clear { object });
    }
}

/// `CRadiCampBasic::GetSkillSimpleInfoMsg` USA414640: member 6.
pub const SKILL_INFO: CampTextSource = CampTextSource::OtherData {
    container: 1,
    member: 6,
};

/// `CRadiCampBasic::GetItemMsg` 4144B0 (`+0x30`, the `CCampItemMsg`): the
/// item descriptions the app reads (OtherData 3 member 3).
pub const ITEM_DESCRIPTIONS: CampTextSource = CampTextSource::OtherData {
    container: 3,
    member: 3,
};

/// `CRadiCampBasic::GetItemDInfoMsg` USA414730: member 10.
pub const ITEM_DETAILS: CampTextSource = CampTextSource::OtherData {
    container: 1,
    member: 10,
};

/// `CRadiCampBasic::GetTacticsDetaileMsg` USA4145A0: member 4.
pub const TACTICS_DETAILS: CampTextSource = CampTextSource::OtherData {
    container: 1,
    member: 4,
};

/// `SetItemMsg` USA324340 (item, type): item 0 -> ClearMsg (324370);
/// type 0 -> SetItemMsg2 (the name, 324380); type 1 -> GetItemMsg
/// (3243A8), else GetItemDInfoMsg (3243C8), then SetRmfMsg with packet
/// `item` (3243E0..3243F8).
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

/// `CCampItemDtlCmtWin::Update` 409610 / `CCampEquipItemDtlCmtWin::Update`
/// 400970: object 3 GetMsgID(0) SetItemMsg(item, 0); object 5 GetMsgID(1)
/// SetItemMsg(item, 2).
fn detail_ops(item: u16) -> Vec<CampMsgOp> {
    let mut ops = Vec::new();
    item_message(&mut ops, 3, 0, item, 0);
    item_message(&mut ops, 5, 1, item, 2);
    ops
}

/// `CCampCtrlInfoWindow`'s packet: `OnIdleStart` USA40F6AC..40F6B8 stores
/// 0x1B at `+0xD4`.
pub const CTRL_INFO_PACKET: u16 = 0x1B;

/// `SetQueerName` USA323E60's table `MsgData` 3732D0: (ailment, Camp packet)
/// pairs up to -1.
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

/// `SetCampMsg` USA323C50: `SetRmfMsg(GetCampMsg(), id, packet, colour)`.
fn camp(object: u8, index: u8, number: u16) -> CampMsgOp {
    packet(object, index, CAMP_MESSAGE, number)
}

/// `SetSkillNameMsg` USA323650: skill 1..0x27 -> SetRmfMsg with packet
/// skill - 1 (323688..3236B4), else ClearMsg (3236C8). The id is taken
/// before the call either way.
fn skill_name(ops: &mut Vec<CampMsgOp>, object: u8, index: u8, skill: u8) {
    if (1..0x28).contains(&skill) {
        ops.push(packet(object, index, SKILL_NAMES, u16::from(skill - 1)));
    } else {
        ops.push(id(index));
        ops.push(CampMsgOp::Clear { object });
    }
}

/// `SetQueerName` USA323E60: ailment 0 -> ClearMsg (323E8C -> 323F20); an
/// ailment in the table -> SetRmfMsg with its Camp packet (323EBC..323EF8);
/// any other leaves the object as it was.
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

/// `SetCharaName` USA3238D0 for a character of 1..0x130: the personal
/// record's name (record + 0x2C, at most 16 words).
fn chara_name(object: u8, index: u8, words: Option<Vec<u16>>) -> CampMsgOp {
    CampMsgOp::Words {
        object,
        index,
        words,
        limit: 16,
    }
}

/// The technique message `CRadiCampBasic::GetTecMsg` USA4144D0 answers for
/// the Personal page's member (its technique data, `SetupTecData` 31BC90).
fn technique_source(facts: &CampPersonalPresentation) -> CampTextSource {
    CampTextSource::Technique {
        character: facts.character,
        style: facts.attacks.style,
        weapon: facts.attacks.weapon_class,
    }
}

/// `SetTecMsg` USA323CE0 (id, technique, type): technique < 0xC ->
/// SetRmfMsg(GetTecMsg, id, type + 2 * technique) (323D18..323D54); else
/// ClearMsg (323D68). The caller's GetMsgID runs first either way.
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

/// `CCampTecSimpleInfoWindow::Update` USA3FCA40: `+0xD0` -1 -> object 3
/// ClearMsg, no GetMsgID (3FCA64 -> 3FCB08); else object 3 GetMsgID(0)
/// SetTecMsg(+0xD0, 1) (3FCA7C..3FCA9C) and ChangeLinesPitch(0x1C) (no
/// text); `+0xD4` set -> GetMsgID(1) ChangeQuestions on object 3 (3FCAC4..
/// 3FCAF4).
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

/// `SetTacticsNameMsg` USA326FC0: tactic 0 -> ClearMsg, else the tactics
/// name message's packet `tactic` (326FF0..327024).
fn tactics_name(ops: &mut Vec<CampMsgOp>, object: u8, index: u8, tactic: u8) {
    if tactic == 0 {
        ops.push(id(index));
        ops.push(CampMsgOp::Clear { object });
    } else {
        ops.push(packet(object, index, TACTICS_NAMES, u16::from(tactic)));
    }
}

/// `CCampSkillListWindow::DrawListItem` USA3FAB20 (object, stars, skill):
/// the skill's rank (config flags 0x708 + 3 * (skill - 1), three bits, for
/// skill 1..0x27, 3FAB58..3FABA8; else 0); no skill or rank 0 -> ClearMsg,
/// no GetMsgID (3FABD0..3FABE4); else GetMsgID(1) SetSkillNameMsg(skill)
/// (3FAC70..3FACA0). The port's list holds the ranks read when it opened.
fn skill_list_item(ops: &mut Vec<CampMsgOp>, object: u8, skill: u8, rank: u8) {
    if skill == 0 || skill >= 0x28 || rank == 0 {
        ops.push(CampMsgOp::Clear { object });
    } else {
        skill_name(ops, object, 1, skill);
    }
}

/// `CCampTecWindow::Update` USA3FDBF0: object 4 GetMsgID(0) SetCampMsg 0x11
/// (3FDC24..3FDC5C); then per slot 0..4 (`+0xF1 + row`, 15 empty):
/// - the current character (`+0xE4` == Radi+0x830, 3FDC60..3FDC70): an
///   empty slot -> object 0xD + row ClearMsg (3FE030..3FE048); else object
///   0xD + row GetMsgID(1) SetTecMsg(slot, 0) (3FE3F4..3FE42C), pending or
///   not (`+0xF6 + row` only picks the colour);
/// - another member: an empty slot, or one whose cost (`+0x138` record
///   byte `+0xA + slot`, 0xFF without a record or for slot 12 on,
///   3FDD78..3FDDA8) is 0xFF -> ClearMsg (3FDDCC..3FDDE4); else GetMsgID(1)
///   SetTecMsg(slot, 0) (3FDE98..3FDECC).
///
/// The slots are the edit's working ids while the list is open (AddTec /
/// SubTec / DecideTec write `+0xF1` and run Update), else the member's
/// admitted slots. Without technique data RefreshData 3FCCE0..3FCD00
/// returns before writing `+0xE4` or the slots (the ctor's zeros): the port
/// takes the other-member branch, whose null record clears every row.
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

/// `CCampVoltyWindow::Update` USA4011A0: object 3 GetMsgID(2) SetCampMsg
/// 0x12 (4011C0..4011F4); not working (`+0xD8`: Init SetWorking(0) 401750
/// before its Update; OnPush Cross SetWorking(1) 400B1C, Circle
/// SetWorking(0) 400D00 with no Update) -> nothing more (4011FC). Working:
/// another member -> object 5 GetMsgID(0) SetTecMsg(0xA, 0), object 8
/// ClearMsg (401270..4013BC); the current character -> object 5 GetMsgID(0)
/// SetTecMsg(0xB, 0), object 8 GetMsgID(0) SetTecMsg(0xA, 0) (4013D0..
/// 401478), and unless the technique data's selector (+4, 1..4) has config
/// flag 0x20A + selector, object 8 GetMsgID(1) ChangeQuestions (4014DC..
/// 401664).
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

    /// The Personal page's section windows (`CCampPersonalStatusBase::
    /// CreatePersonalWindow` USA403FA0 adds, after the status window, the
    /// `CCampEquipSelectWindow` 4040D0, the `CCampTecWindow` 404140, the
    /// `CCampOrderListWindow` for the current character with config flag
    /// 0x13F 4041D0..4042C4, and the `CCampVoltyWindow` when the member's
    /// technique data byte +0x14 is not 0xFF 4042C8..4043A4), then the
    /// nested windows the sections open. A section another one switched
    /// away from plays its exit (`SwitchWindow` 403850 DeleteThis) and is
    /// gone after it; the target runs its Update again (vt+0x1C, 403898..
    /// 403960), which the subject's top bit stands for.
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
            // CCampEquipSelectWindow::Update 4006F0: object 4 GetMsgID(0)
            // SetCampMsg 0xF; rows 0..3 object 5 + row GetMsgID(1)
            // SetItemNameAndIcon(item +0xEC + 4 * row) (40075C..4007A0),
            // whose SetItemMsg(item, 0) clears for item 0 (324370).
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
            // CCampOrderListWindow::Update 3FBCB0: object 4 GetMsgID(0)
            // SetCampMsg 0x29; not working (`+0xD8`, Init SetWorking(0)
            // 3FBE98; OnPush close 3FB670) -> nothing more (3FBD08). Else
            // object 5 GetMsgID(0) SetCampMsg 0x2A for page `+0x18C` set,
            // 0x2B for page 0; rows 0..7: below the count `+0xEC` object
            // 6 + row GetMsgID(1) SetTacticsNameMsg(+0x100[row + top]),
            // else ClearMsg (3FBD98..3FBE20). During a scroll the rows keep
            // the old top and DrawScrlItem 3FBC10 makes object 0xE
            // (GetMsgID(1)) for the incoming row; OnScrollEnd 31D040 runs
            // Update with the new top.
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
            // CCampSkillListWindow::Update 3FADF0: objects 4 and 0x44
            // GetMsgID(0) SetCampMsg 0x22 / 0x23; rows 0..7 DrawListItem
            // (object 0xE + row, the skill at row + top below the count, else
            // 0) (3FAE88..3FAEC8); a scroll's incoming row is DrawScrlItem
            // 3FAAF0: DrawListItem(object 0x16, the skill at the index).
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
            // CCampEquipListWindow::Update 3FF380: object 3 GetMsgID(0)
            // SetCampMsg 0xE; rows 0..7 below the count: DrawItem 3FF490
            // (object 5 + row GetMsgID(1) SetItemNameAndIcon(the row's
            // item)); past it object 5 + row GetMsgID(1) SetItemNameAndIcon
            // (item 0) -> ClearMsg (3FF410..3FF458). A scroll's incoming row
            // is DrawScrlItem 3FF350: DrawItem(object 0xD, the index).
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
            // CCampTecListWindow::Update 3FC3B0: object 3 GetMsgID(2)
            // SetCampMsg 0x10; rows 0..9 (both branches, 3FC460 / 3FC5B0):
            // object 5 + row GetMsgID(0) SetTecMsg(row, 0); a row not yet
            // learned (hero skill table +0x134, level +0x108, 3FC4A4..3FC4F0)
            // -> GetMsgID(1) ChangeQuestions; object 0xF GetMsgID(2)
            // SetCampMsg 0x28 (3FC808..3FC888).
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
            // The list's Init adds its simple info after its own Update
            // (3FC930 / 3FC968..3FC9BC); SwitchMsg 3FBFD0 passes `+0xD4` 0.
            let info = tec.info_technique(available);
            windows.push(plain(
                CampWindowKey::TecInfo,
                info.map_or(u32::MAX, u32::from),
                tec_simple_info_ops(source, info, false),
            ));
        }
        if let Some(volty) = personal.volty {
            // CCampVoltyWindow::OnPush 400B00..400CA8 adds the info with
            // `+0xD0` 0xB for the current character, else 0xA; OnCursorMoveStart
            // 400DD0: row 1 -> SwitchMsg(0xB / 0xA, false) (400E10..400EA8);
            // row 2 -> SwitchMsg(0xA, not second row) (400EB8..401048).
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

    /// The Items page's windows (`CCampItemBack`, its list, its simple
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
        // CCampItemBack::Update 408A20: the list (`+0xE4`) on the normal bank
        // (`+0x2D5` clear) and the current character's record -> object 1
        // GetMsgID(0) SetCampMsg 0x14 (408AD4..408B00); no record -> nothing
        // (408ACC); else object 1 ClearMsg (408B88..408BA0).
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
        // CCampItemListWindow::Update 407140: object 0x31 GetMsgID(0)
        // SetCampMsg 0x2D on the special bank, else 0x2C; rows 0..7 DrawItem
        // 4072B0 (object 3 + row GetMsgID(0) SetItemNameAndIcon(the entry's
        // item), a row past the count with item 0 -> ClearMsg).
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
        // CCampItemSimpleInfoWindow::Update 409510: `+0xD4` clear -> object
        // 3 GetMsgID(0) SetItemMsg(+0xD0, 1) (409534..409564); set -> object
        // 3 GetMsgID(1) SetCampMsg(+0xD0) (409598..4095C8). Writers: a tab
        // under the cursor (CCampItemBack::MoveTabCursorPoint 408DD8..408E18,
        // packets 0x1C..0x1F from 41A920, `+0xD4` 1); the list's row
        // (SetSelectItemIndex 4070F0 -> SwitchSInfo 408790: item 0 -> object
        // 3 ClearMsg without an Update, 4087B0; else SwitchMsg(item, 0)).
        let info = if menu.items_focus == Some(CampItemsFocus::Tabs) {
            vec![camp(3, 1, 0x1C + u16::from(child.tab.index()))]
        } else {
            let item = rows.get(child.selected_row).map_or(0, |row| row.item);
            if item == 0 {
                // No Update: the ids the last one took stay held.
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
        // CCampItemActWindow::Update 408040: object 3 GetMsgID(0) SetCampMsg
        // 0x17 for item kind (`+0xFC` +8) 4, else 0x15; object 5 GetMsgID(0)
        // SetCampMsg 0x16 (408118..408148).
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

    /// The personal record's name words, ailment and skill bytes of
    /// `character` (`gpCharaManager+0x54` record + 0xC, as the Camp windows
    /// read it after `GetAbstractionCharacterNumber`), or `None` without a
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
    /// them, each with its class's `Update`.
    pub(crate) fn camp_text_windows(&self) -> Vec<CampWindowDesired> {
        let menu = &self.game_mode.menu;
        let mut windows = Vec::new();
        let party = self
            .session_seed
            .as_ref()
            .map(|seed| seed.state.config.party());
        // CCampPartyStatus_Base::Init USA40C1B8..40C2A0 adds the cards in
        // slot order; each Init (40DE90) ends in Update (40DF5C).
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
        // CCampCtrlInfoWindow::Init 40EC60 -> Update 40EBD0: object 4,
        // GetMsgID(0) (40EC14), SetRmfMsg(GetCampMsg, id, +0xD4) (40EC38).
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
        // CCampBookViewWindow::Update 3F77E0: object 4 GetMsgID(0),
        // SetRmfMsg(the book's message +0xE8, id, page +0xD8) (3F77FC..
        // 3F782C). The window exists once the book's Loading set it up.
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

    /// `CCampCharaStatusWindow::Update` USA40D810's text (the Top card and,
    /// through `CCampItemCharaStatusWindow::Update` 40D380's base call, the
    /// Use page's cards): a character of 0x132 or more, or no record, makes
    /// nothing (40D834..40D8B4); object 10 GetMsgID(0) + SetCharaName
    /// (40D900/40D920); object 14 GetMsgID(1) + SetSkillNameMsg
    /// (40D93C/40D958).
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
    /// `CCampLinkWindowBase::Init` 3FA110 -> CreateLinkWindows 3F9F20 adds
    /// the Navi, whose Init 3F9D90 runs its Update (3F9E08) before adding
    /// the Rank window (3F9ECC); the List and DInfo come later.
    fn link_text(
        &self,
        link: &crate::message::window_link::LinkState,
        windows: &mut Vec<CampWindowDesired>,
    ) {
        use super::super::game_mode::CampPage;
        use crate::message::window_link::LinkStage;
        let menu = &self.game_mode.menu;
        if !menu.active
            || menu.settings_child_active()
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
        // CCampLinkNaviWindow::Update 3F9BF0: object 3 GetMsgID(1)
        // SetCampMsg 0x24; per slot 0..3 the slot's id (config flags
        // 0x6B3 + 8 * slot): nonzero -> object 0xC + slot GetMsgID(0)
        // SetLinkNameMsg; zero -> GetMsgID(1) SetCampMsg 0x27.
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
        // CCampLinkRankWindow::Update 3F8810: object 3 GetMsgID(1)
        // SetLinkNameMsg(+0xE8); per party member 0..3 with an id: member
        // nonzero -> object rank + 5 GetMsgID(0) SetCharaName, else
        // ClearMsg; with no id object i + 5 ClearMsg; object 0x19
        // GetMsgID(2) SetCampMsg 0x28.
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
        // CCampLinkListWindow::Update 3F8FB0: object 4 GetMsgID(1)
        // SetCampMsg 0x25; object 0x1A GetMsgID(1) SetCampMsg 0x26 (colour
        // 0x80282828 when +0xEC is 0); rows 0..9: within the count object
        // 0x10 + row GetMsgID(0) SetLinkNameMsg(row id), else ClearMsg.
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
        // CCampLinkDInfoWindow::Update 3F7CC0: object 3 GetMsgID(0)
        // SetLinkNameMsg(+0xE8); object 5 GetMsgID(1) SetLinkDInfoMsg.
        // Its GetSingleID is 1 (412D70): opened while an older DInfo still
        // plays its exit, Setup makes it wait (bit 3) until that one goes.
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

    /// `CCampItemEnemyStatusWindow::Update` USA40CC20: with `+0x140` (all
    /// enemies) object 4 GetMsgID(2) SetCampMsg 0x13 (40CD08..40CD38);
    /// else object 4 GetMsgID(0) SetCharaName(enemy, -1, variant)
    /// (40CCC0..40CCF4), whose enemy branch (3239B0..323A3C) scans the data
    /// centre's character parameters (`GetCharaParameterData(1)`, 0x6C-byte
    /// rows) from row `enemy - 0x3E8` to the first zero key `+0x26`, for
    /// key `enemy` and `(+0x10 >> 5) & 0xF == variant`, with no retry; the
    /// name is the row's `+0x2C` words.
    fn enemy_status_ops(&self, all: bool, enemy: u32, variant: u8) -> Vec<CampMsgOp> {
        if all {
            return vec![camp(4, 2, 0x13)];
        }
        vec![chara_name(4, 0, self.enemy_name(enemy, variant))]
    }

    fn enemy_name(&self, enemy: u32, variant: u8) -> Option<Vec<u16>> {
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
        // CCampChrSInfoWindow::Update 402EB0: by kind `+0xD4` (jump table
        // 41AF00): 2 skill -> object 2 GetMsgID(0) SetSkillSInfoMsg (1..0x27
        // -> member 6 packet id - 1, 3235C4..323600); 3..6 equipment ->
        // SetItemMsg(item, 1); 7..11 technique -> SetTecMsg(id, 1) (id <
        // 0xC -> packet 1 + 2 * id, 323D18..323D54); else ClearMsg.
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
        // CCampEquipItemDtlCmtWin (single id 1): a new detail opened while
        // an older one plays its exit waits (Setup 3214BC..321578).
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
            // CCampSkillSimpleInfoWindow::Update 3FB0B0: `+0xD0` -1 ->
            // object 3 ClearMsg (3FB0D4 -> 3FB138, no GetMsgID); else object
            // 3 GetMsgID(0) SetSkillSInfoMsg(+0xD0) (3FB0DC..3FB104).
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
            // CCampOrderDtlCmtWin::Update 3FBF10 (single id 1): object 3
            // GetMsgID(0) SetTacticsNameMsg(+0xE8); object 5 GetMsgID(1)
            // GetTacticsDetaileMsg(+0xE8) (tactic 0 -> ClearMsg, else member
            // 4's packet `tactic`, 327070). The port keeps one tactic for
            // the open and the exiting details, as its drawing does.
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
            // CCampEquipSimpleInfoWindow::Update 3FF840: object 3 GetMsgID(0)
            // SetItemMsg(+0xD0, 1) (3FF85C..3FF888): the row's item.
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

    /// The Items page's `CCampItemDtlCmtWin`s.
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

    /// `CRadiMapDispBase::DrawMapName` USA4163F0 on object 2: no map
    /// (`+0xFA` 0) -> ClearMsg (416408..416420); a point name (`+0x104` set,
    /// `+0xE8` clear) -> GetMsgID(1) SetMapPointNameMsg(map) (416518..
    /// 416544: map 1..0xBB7 -> SetRmfMsg on the region's point names with
    /// packet map % 1000, else ClearMsg, 3233B4..323400); else the field
    /// map's own name RMF attached to the talk's slot 1 (AttachData 416484)
    /// -> GetMsgID(0) SetRmfMsg packet 0 (4164D0..4164FC). AttachData fails
    /// (2EC878..2EC884) while the talk runs from slot 1 (`CTalk+0xB5` == 1):
    /// DrawMapName returns with the old message kept (416490).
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
                    // SetMapPointNameMsg 3233CC..3233D8: `divu map, 0x3E8`,
                    // `mfhi`: the packet is map % 1000 (the region files hold
                    // packets 0..count for maps n000..n000 + count - 1).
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
                // AttachData 416484 failing returns before anything changes
                // (416490): with the map's name RMF not loaded the window
                // keeps what it had.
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
                    // A new window whose first DrawMapName failed: no text.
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

    /// The Use page's windows (`CCampItemPartyStatus` and its children).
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
            // Enemy targets are `CCampItemEnemyStatusWindow`s.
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
        // CCampChrAbilityWindow::Update 40C720: without a life it returns
        // before its messages; else objects 2..5 under GetMsgID(1) take Camp
        // packets 0..3 (40C868..40C944).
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
        // CCampOrderGetWindow::Update 40DFB0: object 3 GetMsgID(0) +
        // SetTacticsNameMsg(+0xE0) (40DFE4..40E000: tactic 0 -> ClearMsg,
        // else the tactics message's packet `tactic`, 326FF0..327024);
        // object 4 GetMsgID(1) + SetCampMsg(0x20) (40E01C..40E038).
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
        // CCampItemWarningWindow::Update 4093B0: object 3 GetMsgID(0) +
        // SetCampMsg(+0xD0) (4093DC..4093F8).
        if let Some((message, _)) = child.warning.as_ref() {
            windows.push(plain(
                CampWindowKey::UseWarning,
                u32::from(*message),
                vec![camp(3, 0, *message)],
            ));
        }
        if let Some(subject) = child.warning_exit.as_ref().map(|_| 0) {
            // The exit keeps the window (and the message it moved with);
            // DeleteThis runs no Update. `subject` 0 and no steps for a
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
        // CCampItemLastAskWindow::Update 4085A0: objects 4, 5, 7 under
        // GetMsgID(0) take Camp packets 0x18, 0x19, 0x1A.
        if child.ask.is_some() {
            windows.push(plain(
                CampWindowKey::UseLastAsk,
                0,
                vec![camp(4, 0, 0x18), camp(5, 0, 0x19), camp(7, 0, 0x1A)],
            ));
        }
    }

    /// `CCampPersonalStatus::Update` USA401F90.
    fn personal_status_text(&self, character: u16) -> CampWindowDesired {
        // Six Camp labels under GetMsgID(0) (401FC0..402104).
        let mut ops = vec![
            camp(0x0B, 0, 4),
            camp(0x0F, 0, 0),
            camp(0x10, 0, 1),
            camp(0x11, 0, 2),
            camp(0x12, 0, 3),
            camp(0x19, 0, 0x21),
        ];
        let record = self.camp_record(character);
        // Object 2: GetMsgID(1), SetCharaName(character) (402304..402324).
        ops.push(chara_name(
            2,
            1,
            record.as_ref().map(|(words, _, _)| words.clone()),
        ));
        // The record's bytes; the console reads them through the record
        // pointer whatever it is, the port only with a record.
        let (ailment, skill) = record.map_or((0, 0), |(_, ailment, skill)| (ailment, skill));
        // Object 5: GetMsgID(2), SetQueerName(record + 0x54) (402340..40235C).
        queer_name(&mut ops, 5, 2, ailment);
        // Object 0x1A: GetMsgID(3), SetSkillNameMsg(record + 0x58)
        // (402378..402394).
        skill_name(&mut ops, 0x1A, 3, skill);
        CampWindowDesired {
            key: CampWindowKey::PersonalStatus,
            subject: u32::from(character),
            ops,
            waiting: false,
        }
    }

    /// The text step (see `CampText::apply`). The Camp task runs after
    /// `CRadiSceneAfter` (the previous frame's RefreshCache, 2C4F20) and
    /// before the next; the application mode runs before the message phase
    /// here, so the pool is used directly.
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
        // A detail closing keeps its window (and text) through its exit.
        let menu = &self.game_mode.menu;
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
        // DeleteThis plays the exit; the window and its text live on.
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

    /// `DrawMapName`'s field branch, when it runs (a field name the window
    /// does not hold yet) and AttachData succeeded: with a talk running
    /// (`CTalk+0xB5` != -1, 416498..4164AC) `CTalk::RmfExit` 2EBE20 ends it
    /// before SetRmfMsg (4164B4). RmfExit's StopTypeSe(2, 6) (2EBEC4) goes
    /// out as the time change's detached path sends it (clock.rs Step4).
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

    /// Load the message files the live Camp windows read, between Runs: the
    /// console's `CCampWindowManager::CheckAndLoadMsgData` has them loaded
    /// before the windows run. A file the provider cannot give stays not
    /// loaded, and `RmfStartSimple` answers -1 for it.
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
        // ChangeQuestions' SJIS question mark (string 3515A0, 0x8148) as the
        // font converts it (ConvetStringFromSJIS 2B9C30).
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
        // The Camp's own message file and its OtherData members are loaded
        // by state_Loading (USA410F34) before any window exists; ask for them
        // as soon as the Camp is up, not when a window first names them.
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
