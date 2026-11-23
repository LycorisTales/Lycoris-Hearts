use super::camp_cursor_layout::{
    CursorObject, cursor_layout_source_digest, cursor_member_map_bytes, cursor_paf_heap_bytes,
};
use crate::cursor_orbit::{CARD_CURSOR_DELETE_PAF, CARD_CURSOR_SETUP_PAF};
use crate::message::{camp_windows as law, window::WindowProcessState};
use lycoris_formats::paf::{self, Paf, PafArchive};
use std::{collections::BTreeMap, io};

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CardCursorLayout {
    members: BTreeMap<u16, Paf>,
    aliases: Vec<i16>,
    source_digest: [u8; 32],
}

impl CardCursorLayout {
    pub fn load(archive: &PafArchive) -> io::Result<Self> {
        let mut ids = vec![
            10, 12, 14, 22, 42, 44, 46, 48, 50, 52, 70, 72, 74, 94, 96, 98, 106, 110, 112, 116,
            240, 242, 270, 272, 274, 276, 278, 280, 288, 290, 292, 294, 296, 298, 320, 322, 324,
            326, 328, 330, 410, 412, 414, 430, 432, 434, 436, 438, 440, 442, 444, 446, 448, 450,
            452, 454, 474, 476, 478,
        ];
        for art in law::CAMP_CARDS {
            ids.extend([art.setup_paf, art.entry_paf, art.exit_paf]);
        }
        ids.extend([CARD_CURSOR_SETUP_PAF, CARD_CURSOR_DELETE_PAF]);
        let mut members = BTreeMap::new();
        for id in ids.into_iter().flat_map(|id| [id, id + 1]) {
            if members.contains_key(&id) {
                continue;
            }
            if let Some(paf) = archive.member(usize::from(id), &paf::Limits::default())? {
                members.insert(id, paf);
            }
        }
        let kods = archive.kods()?;
        let aliases = (0..kods.count)
            .map(|id| {
                if kods.has_second_table {
                    kods.raw(id, true).map(|value| value as i16)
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
                b"lycoris-paf8-card-cursor-layout-v1\0",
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
            + cursor_member_map_bytes::<Paf>(self.members.len())
            + self.aliases.capacity() * std::mem::size_of::<i16>()
            + self
                .members
                .values()
                .map(cursor_paf_heap_bytes)
                .sum::<usize>()
    }
    fn revise(&self, id: u16, wide: bool) -> u16 {
        if wide
            && self
                .members
                .get(&(id + 1))
                .is_some_and(|p| p.duration != u16::MAX)
        {
            id + 1
        } else {
            id
        }
    }
    /// How long one of the cursor's own hand PAFs runs; `None` when the
    /// archive has no such member.
    #[must_use]
    pub fn hand_duration(&self, id: u16, wide: bool) -> Option<u16> {
        self.members
            .get(&self.revise(id, wide))
            .map(|paf| paf.duration)
    }
    /// Whether a frame-out has deleted the item list and its exit still
    /// plays.
    #[must_use]
    pub fn item_list_exiting(
        &self,
        window: &crate::message::item_select_window::ItemSelectWindow,
        wide: bool,
    ) -> bool {
        use crate::message::item_select_window::{ItemSelectKind, ItemSelectPhase};
        window.phase == ItemSelectPhase::Exiting
            && !window.list_deleted()
            && self.alive(
                if window.kind() == ItemSelectKind::Shop {
                    74
                } else {
                    14
                },
                window.phase_clock(),
                wide,
            )
    }
    /// Whether a window playing exit `id` at `clock` still lives: it is
    /// destroyed once its exit stops moving.
    fn alive(&self, id: u16, clock: f32, wide: bool) -> bool {
        self.hand_duration(id, wide)
            .is_some_and(|frames| clock < f32::from(frames))
    }
    fn get(&self, id: u16) -> io::Result<&Paf> {
        self.members.get(&id).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                format!("PAF8 cursor member {id} unavailable"),
            )
        })
    }
    fn replay(&self, plate: &mut Paf, id: u16, clock: f32) -> io::Result<()> {
        plate.compose_animation(self.get(id)?, clock);
        Ok(())
    }
    fn plate(&self, base: u16, entry: u16, clock: f32, wide: bool) -> io::Result<Paf> {
        let mut plate = self.get(self.revise(base, wide))?.clone();
        self.replay(&mut plate, self.revise(entry, wide), clock)?;
        Ok(plate)
    }
    fn object(
        &self,
        plate: &Paf,
        base: u16,
        index: usize,
        wide: bool,
        anchor: Option<[i16; 2]>,
    ) -> io::Result<CursorObject> {
        let offset = anchor.unwrap_or_else(|| {
            [
                if wide {
                    self.aliases
                        .get(usize::from(self.revise(base, wide)))
                        .copied()
                        .unwrap_or(0)
                } else {
                    0
                },
                0,
            ]
        });
        plate
            .evaluate(0., [0, 0])
            .primitives
            .get(index)
            .and_then(|primitive| CursorObject::from_primitive(primitive, offset))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!(
                        "PAF8 cursor object {} in setup {base} has no qualified rectangle",
                        index + 1
                    ),
                )
            })
    }
    fn target(
        &self,
        base: u16,
        entry: u16,
        clock: f32,
        index: usize,
        key: u32,
        wide: bool,
    ) -> io::Result<Option<(u32, [f32; 2])>> {
        let plate = self.plate(base, entry, clock, wide)?;
        Ok(Some((
            key,
            self.object(&plate, base, index, wide, None)?.float_target(),
        )))
    }
    pub fn supports(state: &WindowProcessState) -> bool {
        matches!(
            state,
            WindowProcessState::ItemSelect(_)
                | WindowProcessState::Mission(_)
                | WindowProcessState::Training(_)
        ) || matches!(state, WindowProcessState::CampStyle(w)
                if w.program.is_some_and(|p| matches!(p.window, 13 | 20 | 24)))
    }
    pub fn stop(
        &self,
        state: &WindowProcessState,
        wide: bool,
    ) -> io::Result<Option<(u32, [f32; 2])>> {
        match state {
            WindowProcessState::ItemSelect(window) => {
                use crate::message::item_select_window::{
                    ItemSelectFocus as Focus, ItemSelectKind, ItemSelectPhase as Phase,
                };
                let state = window.publish();
                let exiting = state.phase == Phase::Exiting;
                if state.detail.is_some()
                    || !(exiting || matches!(state.phase, Phase::Entering | Phase::Active))
                {
                    return Ok(None);
                }
                let shop = state.kind == ItemSelectKind::Shop;
                let base = if shop {
                    if state.subtype == 9 { 106 } else { 70 }
                } else if matches!(state.subtype, 1 | 3 | 5) {
                    22
                } else {
                    10
                };
                let entry = if shop { 72 } else { 12 };
                let exit = if shop { 74 } else { 14 };
                // The list keeps its point through its own exit, until it is
                // destroyed; a deleted list's entry stops where it stood.
                let list_pose = match state.list_exit() {
                    Some((exit_clock, entry_pose)) => Some((entry_pose, Some(exit_clock))),
                    None if state.list_deleted => None,
                    None if exiting => Some((state.exit_entry(), Some(state.phase_clock()))),
                    None if state.phase == Phase::Entering => Some((state.phase_clock(), None)),
                    None => Some((f32::MAX, None)),
                };
                // A modal deleted by the frame-out keeps its point while its
                // exit plays from where its entry stood.
                let modal = |base: u16, exit: u16| -> io::Result<Option<Paf>> {
                    if exiting && !self.alive(exit, state.phase_clock(), wide) {
                        return Ok(None);
                    }
                    let mut plate = self.plate(base, base + 2, state.focus_clock(), wide)?;
                    if exiting {
                        self.replay(&mut plate, self.revise(exit, wide), state.phase_clock())?;
                    }
                    Ok(Some(plate))
                };
                match state.focus {
                    // The shop and present lists register objects 21..28.
                    Focus::List if !state.rows.is_empty() => {
                        let Some((entry_clock, exit_clock)) = list_pose else {
                            return Ok(None);
                        };
                        if exit_clock.is_some_and(|clock| !self.alive(exit, clock, wide)) {
                            return Ok(None);
                        }
                        let mut plate = self.plate(base, entry, entry_clock, wide)?;
                        if let Some(clock) = exit_clock {
                            self.replay(&mut plate, self.revise(exit, wide), clock)?;
                        }
                        Ok(Some((
                            state.cursor as u32,
                            self.object(
                                &plate,
                                base,
                                20 + state.cursor.saturating_sub(state.first).min(7),
                                wide,
                                None,
                            )?
                            .float_target(),
                        )))
                    }
                    // The price-row anchor is copied when quantity opens.
                    Focus::Quantity => {
                        let list = self.plate(base, entry, f32::MAX, wide)?;
                        let anchor = self
                            .object(
                                &list,
                                base,
                                29 + state.cursor.saturating_sub(state.first).min(7),
                                wide,
                                None,
                            )?
                            .position;
                        let Some(count) = modal(110, 116)? else {
                            return Ok(None);
                        };
                        Ok(Some((
                            0x10000,
                            self.object(&count, 110, 3, wide, Some(anchor))?
                                .float_target(),
                        )))
                    }
                    // Objects 7/8, same manager as the list.
                    Focus::Confirm | Focus::Equip | Focus::Leave => {
                        let base = if state.focus == Focus::Equip {
                            410
                        } else if state.focus == Focus::Leave {
                            48
                        } else if shop {
                            94
                        } else {
                            42
                        };
                        let Some(plate) = modal(base, base + 4)? else {
                            return Ok(None);
                        };
                        Ok(Some((
                            (u32::from(base) << 16) | u32::from(!state.confirm_yes),
                            self.object(
                                &plate,
                                base,
                                if state.confirm_yes { 6 } else { 7 },
                                wide,
                                None,
                            )?
                            .float_target(),
                        )))
                    }
                    _ => Ok(None),
                }
            }
            WindowProcessState::Mission(window) => {
                use crate::message::mission_window::{
                    MissionFocus as Focus, MissionPhase as Phase,
                };
                let Some(state) = window.snapshot() else {
                    return Ok(None);
                };
                let exiting = state.phase == Phase::Exiting;
                if state.phase != Phase::Active && !exiting {
                    return Ok(None);
                }
                if state.focus == Focus::List && !state.rows.is_empty() {
                    // Deleted, the list keeps its point while its exit plays.
                    if exiting && !self.alive(274, state.clock(), wide) {
                        return Ok(None);
                    }
                    let entry = if exiting {
                        state.exit_entry()
                    } else {
                        f32::MAX
                    };
                    let mut plate = self.plate(270, 272, entry, wide)?;
                    let row = if let Some(first) = state.scroll_from {
                        plate = self.get(self.revise(276, wide))?.clone();
                        self.replay(
                            &mut plate,
                            self.revise(if state.first > first { 278 } else { 280 }, wide),
                            state.scroll_clock(),
                        )?;
                        if state.first > first { 9 } else { 0 }
                    } else {
                        state.cursor.saturating_sub(state.first)
                    };
                    if exiting {
                        self.replay(&mut plate, self.revise(274, wide), state.clock())?;
                    }
                    return Ok(Some((
                        state.cursor as u32,
                        self.object(&plate, 270, 13 + row, wide, None)?
                            .float_target(),
                    )));
                }
                // The cursor heads for Yes/No as the ask window slides in,
                // and keeps it while a frame-out's exit plays.
                if matches!(state.focus, Focus::TakeAsk | Focus::EndAsk) {
                    let base = if state.focus == Focus::TakeAsk {
                        288
                    } else {
                        294
                    };
                    if exiting && !self.alive(base + 4, state.clock(), wide) {
                        return Ok(None);
                    }
                    let entry = if exiting {
                        state.exit_entry()
                    } else {
                        state.focus_clock()
                    };
                    let mut plate = self.plate(base, base + 2, entry, wide)?;
                    if exiting {
                        self.replay(&mut plate, self.revise(base + 4, wide), state.clock())?;
                    }
                    return Ok(Some((
                        (u32::from(base) << 16) | u32::from(!state.yes),
                        self.object(&plate, base, if state.yes { 6 } else { 7 }, wide, None)?
                            .float_target(),
                    )));
                }
                Ok(None)
            }
            WindowProcessState::Training(window) => {
                use crate::message::training_window::TrainingPhase;
                let state = window.snapshot();
                let exiting = state.phase == TrainingPhase::Exiting;
                if state.phase != TrainingPhase::Active && !exiting {
                    return Ok(None);
                }
                // Deleted, the list keeps its point while its exit plays.
                if exiting && !self.alive(324, state.phase_clock(), wide) {
                    return Ok(None);
                }
                let entry = if exiting {
                    state.exit_entry()
                } else {
                    f32::MAX
                };
                let mut plate = self.plate(320, 322, entry, wide)?;
                let row = if let Some(first) = state.scroll_from {
                    plate = self.get(self.revise(326, wide))?.clone();
                    self.replay(
                        &mut plate,
                        self.revise(if state.first > first { 328 } else { 330 }, wide),
                        state.scroll_clock(),
                    )?;
                    if state.first > first { 9 } else { 0 }
                } else {
                    state.cursor.saturating_sub(state.first)
                };
                if exiting {
                    self.replay(&mut plate, self.revise(324, wide), state.phase_clock())?;
                }
                Ok(Some((
                    state.cursor as u32,
                    self.object(&plate, 320, 40 + row, wide, None)?
                        .float_target(),
                )))
            }
            WindowProcessState::CampStyle(window) => {
                if let Some(state) = &window.event_item_replacement {
                    use crate::message::event_item_replace::Phase;
                    // The lists keep the cursor's point on the End stop while
                    // their exits play; once they are destroyed it has none.
                    if state.finished {
                        return Ok(None);
                    }
                    return match state.phase {
                        Phase::Incoming | Phase::Owned => {
                            let incoming = state.phase == Phase::Incoming;
                            let (base, tracks) = state.list_pafs(incoming);
                            let mut plate = self.get(self.revise(base, wide))?.clone();
                            for (id, clock) in tracks.into_iter().flatten() {
                                self.replay(&mut plate, self.revise(id, wide), clock)?;
                            }
                            let (index, key) = if incoming {
                                (
                                    if state.incoming_cursor == state.incoming_len {
                                        15
                                    } else {
                                        10 + usize::from(state.incoming_cursor)
                                    },
                                    0x10000 | u32::from(state.incoming_cursor),
                                )
                            } else {
                                (
                                    20 + usize::from(
                                        state.owned_cursor.saturating_sub(state.owned_first),
                                    ),
                                    0x20000 | u32::from(state.owned_cursor),
                                )
                            };
                            Ok(Some((
                                key,
                                self.object(
                                    &plate,
                                    if incoming { 446 } else { 430 },
                                    index,
                                    wide,
                                    None,
                                )?
                                .float_target(),
                            )))
                        }
                        // The cursor heads for the ask's point as it slides in.
                        Phase::ConfirmLeave => self.target(
                            474,
                            476,
                            state.confirm_clock(),
                            if state.leave_yes { 6 } else { 7 },
                            0x30000 | u32::from(!state.leave_yes),
                            wide,
                        ),
                    };
                }
                // All party panels share one owner. A deleted panel keeps
                // the point while its exit plays; once it is gone the cursor
                // has no point.
                for card in window
                    .camp_cards()
                    .into_iter()
                    .flatten()
                    .filter(|c| c.visible && !c.cursor_only)
                {
                    let index = match (card.party_panel, card.party_focus) {
                        (Some(law::PartyPanel::CurrentParty), law::PartyFocus::CurrentParty) => {
                            Some(if card.party_cursor < 4 {
                                8 + usize::from(card.party_cursor)
                            } else {
                                13
                            })
                        }
                        (Some(law::PartyPanel::Friends), law::PartyFocus::Friends) => {
                            Some(usize::from(law::PARTY_SELECT_FIRST_TARGET + card.cursor_row) - 1)
                        }
                        (Some(law::PartyPanel::Confirm), law::PartyFocus::Confirm) => {
                            Some(6 + usize::from(card.confirm_cursor))
                        }
                        _ => None,
                    };
                    if let Some(index) = index
                        && let Some(art) = law::card(card.window, card.variant)
                    {
                        let key = (u32::from(art.setup_paf) << 16)
                            | if card.party_focus == law::PartyFocus::Friends {
                                u32::from(card.friend_cursor)
                            } else {
                                index as u32
                            };
                        if card.exiting {
                            let mut plate =
                                self.plate(art.setup_paf, art.entry_paf, card.entry_clock(), wide)?;
                            self.replay(&mut plate, self.revise(art.exit_paf, wide), card.clock())?;
                            return Ok(Some((
                                key,
                                self.object(&plate, art.setup_paf, index, wide, None)?
                                    .float_target(),
                            )));
                        }
                        return self.target(
                            art.setup_paf,
                            art.entry_paf,
                            card.clock(),
                            index,
                            key,
                            wide,
                        );
                    }
                }
                Ok(None)
            }
            _ => Ok(None),
        }
    }
}
