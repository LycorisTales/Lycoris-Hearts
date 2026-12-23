//! Authored PAF5 cursor-stop geometry shared by Run and presentation.
//! Geometry follows each open window's existing authored tracks; cursor
//! coordinates and orbit history belong to `CampCursor`, never the renderer.
use super::game_mode::{CampCursorPoint, CampMenu};
use crate::cursor_orbit::native_cursor_position;
use lycoris_formats::paf::{self, Paf, PafArchive, Primitive};
use std::{collections::BTreeMap, io, sync::Arc};

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CursorObject {
    pub position: [i16; 2],
    pub size: [u16; 2],
    pub scale: [f32; 2],
    pub depth: u16,
}

impl CursorObject {
    pub fn from_primitive(primitive: &Primitive, offset: [i16; 2]) -> Option<Self> {
        let [x, y] = primitive.position?;
        let object = Self {
            position: [x.wrapping_add(offset[0]), y.wrapping_add(offset[1])],
            size: primitive.size?,
            scale: primitive.scale.unwrap_or([1.0; 2]),
            depth: primitive
                .depth
                .and_then(|v| u16::try_from(v).ok())
                .unwrap_or(869),
        };
        (object.scale.into_iter().all(f32::is_finite)
            && native_cursor_position(object.float_target()).is_some())
        .then_some(object)
    }
    /// Keeps the scaled height in float until the final cursor store, where
    /// `cvt.w.s` gives signed halfwords.
    pub fn float_target(&self) -> [f32; 2] {
        [
            f32::from(self.position[0]),
            f32::from(self.position[1]) + f32::from(self.size[1]) * self.scale[1] - 5.0,
        ]
    }
    pub fn target(&self) -> Option<[i16; 2]> {
        native_cursor_position(self.float_target())
    }
}

#[serde_with::serde_as]
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CampCursorLayout {
    #[serde_as(as = "BTreeMap<_, crate::snapshot::Shared>")]
    members: BTreeMap<u16, Arc<Paf>>,
    aliases: Vec<i16>,
    source_digest: [u8; 32],
}

impl CampCursorLayout {
    pub fn load(archive: &PafArchive) -> io::Result<Self> {
        let mut members = BTreeMap::new();
        let ids = [
            20, 22, 24, 26, 28, 30, 32, 34, 36, 38, 40, 70, 71, 72, 82, 84, 104, 105, 106, 107,
            108, 109, 110, 111, 112, 114, 116, 118, 120, 122, 124, 126, 140, 142, 170, 172, 180,
            182, 190, 192, 210, 212, 216, 218, 250, 252, 254, 258, 260, 262, 280, 290, 292, 512,
        ];
        for id in ids.into_iter().chain([
            // 456/458: the camp Use effect's grow/other members.
            86, 88, 92, 94, 128, 129, 134, 135, 136, 256, 456, 458, 370, 374, 376, 378, 380, 556,
            558, 562, 564, 568, 569, 570, 714, 715, 716, 717, 530, 532, 296, 298, 316, 490, 492,
            494, 496, 498, // Kind 6 tactics book window: setup, entry, exit.
            460, 462, 464, // Item warning window: setup 0x2F6, entry/exit 0x2F8.
            758, 760, // Ability window: setup 0x1C2, entry 0x1C4, exit 0x1C6.
            450, 452, 454, // Character tag face swap.
            56, 58, 60, 62, 64,
        ]) {
            if let Some(member) = archive.member(usize::from(id), &paf::Limits::default())? {
                members.insert(id, Arc::new(member));
            }
        }
        let kods = archive.kods()?;
        let aliases = (0..kods.count)
            .map(|id| {
                if kods.has_second_table {
                    kods.raw(id, true).map(|v| v as i16)
                } else {
                    Ok(0)
                }
            })
            .collect::<io::Result<_>>()?;
        Ok(Self {
            members,
            aliases,
            source_digest: cursor_layout_source_digest(
                archive,
                b"lycoris-paf5-camp-cursor-layout-v1\0",
            ),
        })
    }
    pub(crate) fn source_digest(&self) -> &[u8; 32] {
        &self.source_digest
    }
    /// Each checkpoint conservatively charges the complete shared geometry.
    pub(crate) fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + 2 * std::mem::size_of::<usize>()
            + cursor_member_map_bytes::<Arc<Paf>>(self.members.len())
            + self.aliases.capacity() * std::mem::size_of::<i16>()
            + self
                .members
                .values()
                .map(|member| {
                    std::mem::size_of::<Paf>()
                        + 2 * std::mem::size_of::<usize>()
                        + cursor_paf_heap_bytes(member)
                })
                .sum::<usize>()
    }
    fn member(&self, id: u16) -> Option<&Paf> {
        self.members.get(&id).map(Arc::as_ref)
    }
    pub(super) fn use_member(&self, id: u16) -> Option<Arc<Paf>> {
        self.members.get(&id).cloned()
    }
    pub(super) fn use_alias(&self, id: u16, wide: bool) -> i16 {
        self.alias(id, wide)
    }
    fn member_for(&self, id: u16, wide: bool) -> Option<&Paf> {
        if wide && let Some(member) = self.member(id + 1).filter(|p| p.duration != u16::MAX) {
            return Some(member);
        }
        self.member(id)
    }
    fn alias(&self, id: u16, wide: bool) -> i16 {
        if wide {
            self.aliases.get(usize::from(id)).copied().unwrap_or(0)
        } else {
            0
        }
    }
    fn replay(&self, plate: &mut Paf, id: u16, clock: f32) -> Option<()> {
        plate.compose_animation(self.member(id)?, clock);
        Some(())
    }
    fn object(&self, plate: &Paf, index: usize, offset: [i16; 2]) -> Option<CursorObject> {
        CursorObject::from_primitive(plate.evaluate(0.0, [0, 0]).primitives.get(index)?, offset)
    }
    /// These complete source tracks apply the same relative position key to
    /// every live primitive. A clear starts their stored displacement at 0;
    /// the first authored key is at 1, independently of the parent plate.
    fn relative_displacement(&self, id: u16, clock: f32) -> Option<[i16; 2]> {
        let primitives = match id {
            216 | 218 => 10,
            296 | 298 => 25,
            _ => return None,
        };
        if !clock.is_finite() || clock < 0.0 {
            return None;
        }
        let member = self.member(id)?;
        if member.duration != 9 || member.primitive_count != primitives || member.blocks.len() != 8
        {
            return None;
        }
        let mut displacement = Primitive {
            position: Some([0, 0]),
            ..Primitive::default()
        };
        let reached = clock.min(f32::from(member.duration));
        for (index, block) in member.blocks.iter().enumerate() {
            if usize::from(block.timestamp) != index + 1
                || block.record_count != primitives
                || block.records.len() != usize::from(primitives)
            {
                return None;
            }
            let first = block.records.first()?.commands.first()?;
            for (primitive, record) in block.records.iter().enumerate() {
                let command = record.commands.first()?;
                if usize::from(record.primitive) != primitive
                    || record.commands.len() != 1
                    || record.mask != 0x20
                    || command.slot != 2
                    || command.field != paf::Field::Position
                    || command.kind != paf::CommandKind::Relative(2)
                    || command.operand.len() != 4
                    || command.pair_i16().is_none()
                    || command.operand != first.operand
                {
                    return None;
                }
            }
            if f32::from(block.timestamp) <= reached {
                paf::apply_command(&mut displacement, first, [0, 0]);
            }
        }
        displacement.position
    }

    /// Apply source callbacks to open windows, then run each window's
    /// pending-animation queue. Global PAF advancement occurs before this.
    pub fn run_top_rows(&self, menu: &mut CampMenu, sync: f32) -> bool {
        if !menu.active || menu.kind != 3 {
            return true;
        }
        for index in 0..6 {
            if menu.top_row_windows[index].is_none()
                && menu.tag_row_exists(index as u8 + 1) != Some(false)
            {
                let Some(setup) = self.member(20 + index as u16 * 2) else {
                    return false;
                };
                menu.top_row_windows[index] =
                    Some(super::camp_paf_window::CampPafWindow::new(setup));
            }
        }
        let mut admitted = true;
        for request in std::mem::take(&mut menu.top_row_requests) {
            let source = self.members.get(&request.member);
            let window = menu
                .top_row_windows
                .get_mut(usize::from(request.tag.saturating_sub(1)))
                .and_then(Option::as_mut);
            match (source, window) {
                (Some(source), Some(window)) => {
                    admitted &= window.play(request.member, Arc::clone(source), request.wait, sync)
                }
                _ => admitted = false,
            }
        }
        for window in menu.top_row_windows.iter_mut().flatten() {
            window.run_window(sync);
        }
        admitted
    }

    pub fn run_party_cards(&self, menu: &mut CampMenu, count: usize, sync: f32) -> bool {
        use super::camp_paf_window::{CampPafWindow, PartyCardRequest};
        if !menu.active || menu.kind != 3 {
            return true;
        }
        let (Some(setup), Some(entry), Some(exit)) = (
            self.members.get(&252),
            self.members.get(&254),
            self.members.get(&258),
        ) else {
            return false;
        };
        let mut admitted = true;
        if !menu.party_cards_deleted {
            for window in menu.party_card_windows.iter_mut().take(count) {
                if window.is_none() {
                    let Some(mut new) = CampPafWindow::with_setup(252, Arc::clone(setup), sync)
                    else {
                        return false;
                    };
                    admitted &= new.play(254, Arc::clone(entry), true, sync);
                    *window = Some(new);
                }
            }
        }
        for request in std::mem::take(&mut menu.party_card_requests) {
            match request {
                PartyCardRequest::Delete => {
                    menu.party_cards_deleted = true;
                    for window in menu.party_card_windows.iter_mut().flatten() {
                        admitted &= window.play_exit(258, Arc::clone(exit), sync);
                    }
                }
                PartyCardRequest::Focus(slot) | PartyCardRequest::Release(slot) => {
                    let id = if matches!(request, PartyCardRequest::Focus(_)) {
                        260
                    } else {
                        262
                    };
                    match (
                        self.members.get(&id),
                        menu.party_card_windows
                            .get_mut(usize::from(slot))
                            .and_then(Option::as_mut),
                    ) {
                        (Some(source), Some(window)) => {
                            admitted &= window.play(id, Arc::clone(source), true, sync)
                        }
                        _ => admitted = false,
                    }
                }
            }
        }
        for (index, slot) in menu.party_card_windows.iter_mut().enumerate() {
            if let Some(window) = slot {
                window.run_window(sync);
                if menu.party_cards_deleted && window.idle() {
                    *slot = None;
                    // The closed window's text releases are due.
                    menu.text.retire_card(index);
                }
            }
        }
        admitted
    }

    pub fn run_items_parent(&self, menu: &mut CampMenu, wide: bool, sync: f32) -> bool {
        if !menu.active || menu.items.is_none() {
            menu.items_parent = None;
            return true;
        }
        if menu.items_parent.is_none() {
            let member = |id| {
                self.members
                    .get(&(id + u16::from(wide)))
                    .filter(|p| p.duration != u16::MAX)
                    .or_else(|| self.members.get(&id))
                    .cloned()
            };
            let (Some(setup), Some(entry)) = (member(134), member(128)) else {
                return false;
            };
            menu.items_parent = super::camp_items_parent::CampItemsParent::new(setup, entry, sync);
        }
        let Some(parent) = menu.items_parent.as_mut() else {
            return false;
        };
        let usage = menu
            .items_normal_usage
            .filter(|_| menu.items.as_ref().is_some_and(|child| !child.special_bank));
        parent.run_window(usage, sync);
        true
    }

    pub fn party_card_object(&self, menu: &CampMenu, slot: u8, wide: bool) -> Option<CursorObject> {
        let anchor = self
            .member(250)?
            .evaluate(0.0, [self.alias(250, wide), 0])
            .primitives
            .get(usize::from(slot))?
            .position?;
        let window = menu.party_card_windows.get(usize::from(slot))?.as_ref()?;
        self.object(
            window.pose(),
            6,
            [anchor[0].wrapping_add(self.alias(252, wide)), anchor[1]],
        )
    }

    pub fn dictionary_object(&self, slot: usize, clock: f32, wide: bool) -> Option<CursorObject> {
        let mut plate = self.member_for(714, wide)?.clone();
        let entry = self.member_for(716, wide)?;
        plate.compose_animation(entry, clock);
        self.object(&plate, 29 + slot, [self.alias(714, wide), 0])
    }

    pub fn point_object(
        &self,
        menu: &CampMenu,
        point: CampCursorPoint,
        wide: bool,
    ) -> Option<CursorObject> {
        match point {
            CampCursorPoint::TopTag(tag) => {
                let id = 20 + u16::from(tag.checked_sub(1)?) * 2;
                let window = menu.top_row_windows.get(usize::from(tag - 1))?.as_ref()?;
                self.object(window.pose(), 2, [self.alias(id, wide), 0])
            }
            CampCursorPoint::StatusCard(slot) => {
                menu.status_party?;
                self.party_card_object(menu, slot, wide)
            }
            CampCursorPoint::ItemsRow(row) => {
                menu.items.as_ref()?;
                let mut plate = self.member_for(70, wide)?.clone();
                self.replay(&mut plate, 72, menu.items_list_clock())?;
                if let Some((id, clock)) = menu.items_view.list_anim() {
                    if id == 84 {
                        self.replay(&mut plate, 82, f32::MAX)?;
                    }
                    self.replay(&mut plate, id, clock)?;
                }
                self.object(&plate, 29 + usize::from(row), [self.alias(70, wide), 0])
            }
            CampCursorPoint::ItemsTab(tab) => {
                let items = menu.items.as_ref()?;
                let id = 104 + 2 * u16::from(tab);
                let mut plate = self.member_for(id, wide)?.clone();
                self.replay(&mut plate, 112, menu.items_list_clock())?;
                if items.tab.index() == tab {
                    self.replay(&mut plate, 126, f32::MAX)?;
                }
                let view = *menu.items_view.tabs.get(usize::from(tab))?;
                if view.hidden {
                    self.replay(&mut plate, 118, f32::MAX)?;
                }
                if view.caught {
                    self.replay(&mut plate, 120, f32::MAX)?;
                }
                if let Some((id, clock)) = view.anim() {
                    self.replay(&mut plate, id, clock)?;
                }
                self.object(&plate, 1, [self.alias(id, wide), 0])
            }
            CampCursorPoint::ItemsAction(selected) => {
                let action = menu.items_action?;
                let mut plate = self.member(86)?.clone();
                self.replay(&mut plate, 88, action.action_clock())?;
                self.object(
                    &plate,
                    if selected == 2 { 5 } else { 3 },
                    [self.alias(86, wide), 0],
                )
            }
            CampCursorPoint::TopSaveLoad(selected) => {
                let choice = menu.save_load_choice?;
                let mut plate = self.member(86)?.clone();
                self.replay(&mut plate, 88, choice.clock())?;
                let shift = super::game_mode::CAMP_SAVE_LOAD_CHOICE_SHIFT;
                self.object(
                    &plate,
                    if selected == 2 { 5 } else { 3 },
                    [shift[0].wrapping_add(self.alias(86, wide)), shift[1]],
                )
            }
            CampCursorPoint::ItemsCount(step) => {
                let action = menu.items_action?;
                // The selected list quantity object's Y is passed to the count
                // setup. The modal owns input, so its parent row cannot change
                // here.
                let child = menu.items.as_ref()?;
                let visible = child.visible_window(menu.items_rows.as_ref()?.len());
                let row = child.selected_row.checked_sub(visible.start)?;
                let mut list = self.member_for(70, wide)?.clone();
                self.replay(&mut list, 72, f32::MAX)?;
                let row_y = self.object(&list, 11 + row, [0, 0])?.position[1];
                let mut plate = self.member(370)?.clone();
                self.replay(
                    &mut plate,
                    370,
                    if action.count_paf == 370 {
                        action.count_clock()
                    } else {
                        f32::MAX
                    },
                )?;
                if action.count_paf != 370 {
                    self.replay(&mut plate, action.count_paf, action.count_clock())?;
                }
                self.object(
                    &plate,
                    if step == 10 { 4 } else { 3 },
                    [self.alias(370, wide), row_y],
                )
            }
            CampCursorPoint::ItemsAsk(no) => {
                let action = menu.items_action?;
                let mut plate = self.member(136)?.clone();
                self.replay(&mut plate, 92, action.ask_clock())?;
                self.object(
                    &plate,
                    if no == 0 { 5 } else { 7 },
                    [self.alias(136, wide), 0],
                )
            }
            CampCursorPoint::ItemsUseCard(_)
            | CampCursorPoint::ItemsUseAll
            | CampCursorPoint::ItemsUseAsk(_) => menu.items_use.as_ref()?.point_object(point, wide),
            CampCursorPoint::LinkNavi(slot)
            | CampCursorPoint::LinkList(slot)
            | CampCursorPoint::LinkRank(slot) => {
                let link = menu.link.as_ref()?;
                // The link windows register these authored objects.
                let (base, entry, index, clock) = match point {
                    CampCursorPoint::LinkNavi(_) => {
                        (556, 558, 15 + usize::from(slot), link.base_clock())
                    }
                    CampCursorPoint::LinkList(_) => (
                        568,
                        570,
                        if usize::from(slot) < link.list_rows.len() {
                            4 + usize::from(slot)
                        } else {
                            14
                        },
                        link.child_clock(),
                    ),
                    _ => (
                        562,
                        564,
                        if slot < 4 { 21 + usize::from(slot) } else { 25 },
                        link.base_clock(),
                    ),
                };
                let mut plate = self.member(base)?.clone();
                self.replay(&mut plate, entry, clock)?;
                self.object(&plate, index, [self.alias(base, wide), 0])
            }
            _ => self.personal_object(menu, point, wide),
        }
    }

    fn personal_object(
        &self,
        menu: &CampMenu,
        point: CampCursorPoint,
        wide: bool,
    ) -> Option<CursorObject> {
        let child = menu.status_personal?;
        let (base, entry, index, clock) = match point {
            CampCursorPoint::SkillRow(row) => (530, 532, 4 + usize::from(row), child.list?.clock()),
            CampCursorPoint::CommandRow(row) => {
                (290, 292, 14 + usize::from(row), child.entry_clock())
            }
            CampCursorPoint::EquipmentRow(row) => {
                (140, 142, 22 + usize::from(row), child.equipment?.clock())
            }
            CampCursorPoint::TecRow(row) => {
                (180, 182, 15 + usize::from(row), child.tec?.list_clock())
            }
            // The Abilities screen's list is the technique list window.
            CampCursorPoint::AbilityRow(row) => {
                (180, 182, 15 + usize::from(row), child.abilities?.clock())
            }
            CampCursorPoint::ShortcutRow(row) => {
                (180, 182, 15 + usize::from(row), child.customize?.clock())
            }
            CampCursorPoint::Volty(row) => {
                (210, 212, if row == 2 { 8 } else { 6 }, child.entry_clock())
            }
            CampCursorPoint::Personal(focus) => {
                let (base, entry, index) = match focus {
                    1 => (512, 280, 2),
                    2 => (512, 280, 32),
                    3..=6 => (170, 172, 16 + usize::from(focus - 3)),
                    7..=11 => (190, 192, 32 + usize::from(focus - 7)),
                    12 => (290, 292, 1),
                    13 => (210, 212, 1),
                    _ => return None,
                };
                (base, entry, index, child.entry_clock())
            }
            _ => return None,
        };
        let mut plate = self.member(base)?.clone();
        self.replay(&mut plate, entry, clock)?;
        let mut offset = [self.alias(base, wide), 0];
        if matches!(point, CampCursorPoint::CommandRow(_)) {
            let list = child.list?;
            let lift = self.relative_displacement(296, list.clock())?;
            let drop = match list.exit_clock() {
                Some(clock) => self.relative_displacement(298, clock)?,
                None => [0, 0],
            };
            for axis in 0..2 {
                offset[axis] = offset[axis]
                    .wrapping_add(lift[axis])
                    .wrapping_add(drop[axis]);
            }
            if let Some(clock) = list.page_bits {
                self.replay(&mut plate, 316, f32::from_bits(clock))?;
            }
        }
        if !matches!(point, CampCursorPoint::EquipmentRow(_))
            && let Some(volty) = child.volty
        {
            let lift = self.relative_displacement(216, volty.lift_clock())?;
            let drop = match volty.drop_clock() {
                Some(clock) => self.relative_displacement(218, clock)?,
                None => [0, 0],
            };
            for axis in 0..2 {
                offset[axis] = offset[axis]
                    .wrapping_add(lift[axis])
                    .wrapping_add(drop[axis]);
            }
        }
        self.object(&plate, index, offset)
    }
}

pub(super) fn cursor_layout_source_digest(archive: &PafArchive, domain: &[u8]) -> [u8; 32] {
    let mut hash = lycoris_core::digest::Digest::new();
    hash.update(domain);
    hash.update(&archive.id.to_le_bytes());
    hash.update(&archive.span.start.to_le_bytes());
    hash.update(&archive.span.end.to_le_bytes());
    hash.update(&(archive.bytes.len() as u64).to_le_bytes());
    hash.update(&archive.bytes);
    hash.finish()
}

pub(super) fn cursor_member_map_bytes<V>(members: usize) -> usize {
    // Charge a generously padded full BTree node for every member. Sparse
    // nodes and unused key/value slots must not disappear from the budget.
    members.saturating_mul(16 * (std::mem::size_of::<(u16, V)>() + std::mem::size_of::<usize>()))
}

pub(super) fn cursor_paf_heap_bytes(member: &Paf) -> usize {
    member.blocks.capacity() * std::mem::size_of::<paf::FrameBlock>()
        + member
            .blocks
            .iter()
            .map(|block| {
                block.records.capacity() * std::mem::size_of::<paf::Record>()
                    + block
                        .records
                        .iter()
                        .map(|record| {
                            record.commands.capacity() * std::mem::size_of::<paf::Command>()
                                + record
                                    .commands
                                    .iter()
                                    .map(|command| command.operand.capacity())
                                    .sum::<usize>()
                        })
                        .sum::<usize>()
            })
            .sum::<usize>()
}

#[cfg(test)]
#[path = "../../tests/unit/world/camp_cursor_layout/tests.rs"]
mod tests;
