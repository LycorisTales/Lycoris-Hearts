use crate::flags::EventFlags;
use crate::pad::{CIRCLE, CROSS, DOWN, LEFT, RIGHT, SQUARE, UP};
use crate::world::game_mode::CampSound;

const SLOT_FIRST_FLAG: u32 = 1715;
const LIST_FIRST_FLAG: u32 = 1750;
const UNLOCK_FIRST_FLAG: u32 = 1699;

pub const RANK_FLAG_STARTS: [[u16; 4]; 10] = [
    [517, 849, 852, 861],
    [864, 867, 870, 873],
    [876, 879, 882, 885],
    [893, 896, 899, 902],
    [905, 908, 911, 932],
    [935, 938, 941, 944],
    [947, 1537, 1540, 1543],
    [1546, 1549, 1552, 1555],
    [1558, 1561, 1564, 1567],
    [1570, 1573, 1576, 1579],
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LinkStage {
    Navi,
    List,
    /// List child has cleared Working; Navi Work consumes its result next Run.
    ListResult,
    Rank,
    /// Rank child has cleared Working; Navi Work commits next Run.
    RankResult,
    /// Navi has cleared Working; the Link base observes that on the next Run.
    Returning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LinkAction {
    None,
    /// The Navi child has closed. Its parent still needs one Run to return.
    NaviClosed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LinkGap {
    /// Native DInfo text setter accepts only IDs 1..10.
    DetailIdOutOfRange(u8),

    RankIdOutOfRange(u8),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LinkState {
    pub stage: LinkStage,
    /// Navi cursor userdata, four equipped Link slots.
    pub slot: u8,
    /// Four native equipped IDs, mirrored for presentation at Run boundaries.
    pub equipped_ids: [u8; 4],

    pub list_rows: Vec<u8>,
    /// List cursor index; `list_rows.len()` is native userdata 11 (Return).
    pub list_cursor: u8,
    /// Equipped ID captured in list+0xEC at construction, not reread live.
    pub list_equipped_id: u8,
    /// Rank cursor: native userdata 1..party-1 less one (rank rows 1..3),
    /// then 4 for native userdata 5 (confirm).
    pub rank_cursor: u8,

    pub selected_rank: Option<u8>,
    pub candidate_id: u8,
    /// List child result: -1 cancel, zero clear, positive select.
    pub list_result: i16,
    /// Rank child result: 1 cancel, 2 commit.
    pub rank_result: u8,
    /// Native -1 means an unset/invalid rank before edits. The writer maps
    /// it to sentinel seven only when the rank child commits.
    pub ranks: [i8; 4],
    /// Read-only DInfo overlays Navi or List without closing that child.
    pub detail_id: Option<u8>,

    pub rank_view_id: u8,

    pub rank_view_ranks: [i8; 4],
    rank_view_ready: bool,

    rank_refresh_pending: bool,

    pub diagram_id: Option<u8>,
    base_clock_bits: u32,
    child_clock_bits: u32,
    detail_clock_bits: u32,
    diagram_clock_bits: u32,
    /// Closed DInfo windows still playing their exit (CCampDtlCmtWinBase
    /// DeleteThis 31B7E0: PlayExitAnim +0xE4 = PAF 8, set by the constructor
    /// 31B964), newest last. They stay in the window list until it ends and
    /// count for the Square guards 3F8D5C / 3F9924.
    #[serde(default)]
    detail_exits: [Option<(u8, u32)>; 2],
    /// Which DInfo window this is: a count bumped at each open, kept by the
    /// window through its exit, so its text is its own (the Camp text pool).
    #[serde(default)]
    detail_serial: u32,
    #[serde(default)]
    detail_exit_serials: [u32; 2],
}

impl LinkState {
    pub fn new() -> Self {
        Self {
            stage: LinkStage::Navi,
            slot: 0,
            equipped_ids: [0; 4],
            list_rows: Vec::new(),
            list_cursor: 0,
            list_equipped_id: 0,
            rank_cursor: 0,
            selected_rank: None,
            candidate_id: 0,
            list_result: -1,
            rank_result: 0,
            ranks: [-1; 4],
            detail_id: None,
            rank_view_id: 0,
            rank_view_ranks: [-1; 4],
            rank_view_ready: false,
            rank_refresh_pending: false,
            diagram_id: None,
            base_clock_bits: 0.0f32.to_bits(),
            child_clock_bits: 0.0f32.to_bits(),
            detail_clock_bits: 0.0f32.to_bits(),
            diagram_clock_bits: 0.0f32.to_bits(),
            detail_exits: [None; 2],
            detail_serial: 0,
            detail_exit_serials: [0; 2],
        }
    }

    pub fn from_flags(flags: &EventFlags) -> Self {
        let mut state = Self::new();
        state.refresh_equipped(flags);
        state
    }

    pub fn refresh_equipped(&mut self, flags: &EventFlags) {
        for slot in 0..4 {
            self.equipped_ids[slot] = Self::slot_id(flags, slot as u8).unwrap_or(0);
        }
        if !self.rank_view_ready {
            // Navi Init seeds the rank window from the initial slot flags.
            self.show_rank(flags, Self::slot_id(flags, self.slot).unwrap_or(0));
        }
    }

    fn show_rank(&mut self, flags: &EventFlags, id: u8) {
        if self.rank_view_ready && id == self.rank_view_id {
            return;
        }
        self.rank_view_ready = true;
        self.rank_view_id = id;
        // RefreshRankWindow 3F8000 -> RefreshData 3F8100: id 0 leaves -1,
        // ids 11..14 read their rows past the table (see `rank_rows`).
        self.rank_view_ranks = read_ranks(flags, id);
        self.rank_refresh_pending = true;
    }

    /// List userdata 11 (Return) shows the captured equipped ID.
    fn list_hover_id(&self) -> u8 {
        self.list_rows
            .get(usize::from(self.list_cursor))
            .copied()
            .unwrap_or(self.list_equipped_id)
    }

    fn show_navi_slot_rank(&mut self, flags: &EventFlags) {
        self.show_rank(flags, Self::slot_id(flags, self.slot).unwrap_or(0));
    }

    pub fn diagram_clock(&self) -> f32 {
        f32::from_bits(self.diagram_clock_bits)
    }

    pub fn base_clock(&self) -> f32 {
        f32::from_bits(self.base_clock_bits)
    }
    pub fn child_clock(&self) -> f32 {
        f32::from_bits(self.child_clock_bits)
    }
    pub fn detail_clock(&self) -> f32 {
        f32::from_bits(self.detail_clock_bits)
    }
    /// Closed DInfo windows still playing their exit: (id, exit clock),
    /// older first.
    pub fn detail_exits(&self) -> [Option<(u8, f32)>; 2] {
        self.detail_exits
            .map(|exit| exit.map(|(id, bits)| (id, f32::from_bits(bits))))
    }
    /// DInfo windows in the window list (GetSingleID 1, 412D70): the open
    /// one and the exiting ones.
    pub fn detail_windows(&self) -> usize {
        usize::from(self.detail_id.is_some()) + self.detail_exits.iter().flatten().count()
    }
    fn close_detail(&mut self) {
        if let Some(id) = self.detail_id.take() {
            let older_at = self.detail_exits.iter().rposition(Option::is_some);
            let older = older_at.and_then(|at| self.detail_exits[at]);
            let older_serial = older_at.map_or(0, |at| self.detail_exit_serials[at]);
            self.detail_exits = [older, Some((id, 0.0f32.to_bits()))];
            self.detail_exit_serials = [older_serial, self.detail_serial];
        }
    }
    /// The open DInfo window's serial (see `detail_serial`).
    #[must_use]
    pub fn detail_serial(&self) -> u32 {
        self.detail_serial
    }
    /// The exiting DInfo windows' serials, in `detail_exits` order.
    #[must_use]
    pub fn detail_exit_serials(&self) -> [Option<u32>; 2] {
        std::array::from_fn(|at| self.detail_exits[at].map(|_| self.detail_exit_serials[at]))
    }
    fn open_detail(&mut self, id: u8) {
        self.detail_id = Some(id);
        self.detail_serial = self.detail_serial.wrapping_add(1);
    }
    pub fn tick_animation(&mut self, sync: f32) {
        let delta = sync.max(0.0);
        let base_before = self.base_clock();
        let base_reached = base_before + delta;
        self.base_clock_bits = base_reached.min(9.0).to_bits();
        self.child_clock_bits = (self.child_clock() + delta).min(9.0).to_bits();
        if self.diagram_id.is_some() {
            self.diagram_clock_bits = (self.diagram_clock() + delta).min(13.0).to_bits();
        }
        // Rank Run rebuilds only after its Init PAF564 (nine frames) settles;
        // time past that point in the same step belongs to the new diagram.
        if self.rank_refresh_pending && base_reached >= 9.0 {
            self.rank_refresh_pending = false;
            self.diagram_id = (1..=10)
                .contains(&self.rank_view_id)
                .then_some(self.rank_view_id);
            self.diagram_clock_bits = (base_reached - base_before.max(9.0)).min(13.0).to_bits();
        }
        if self.detail_id.is_some() {
            self.detail_clock_bits = (self.detail_clock() + delta).min(13.0).to_bits();
        }
        // The exit PAF 8 runs nine frames, as for every detail window.
        for exit in &mut self.detail_exits {
            if let Some((_, bits)) = exit.as_mut() {
                *bits = (f32::from_bits(*bits) + delta).to_bits();
            }
            if exit.is_some_and(|(_, bits)| f32::from_bits(bits) >= 9.0) {
                *exit = None;
            }
        }
    }

    pub fn slot_id(flags: &EventFlags, slot: u8) -> Option<u8> {
        (slot < 4).then(|| read_bits(flags, SLOT_FIRST_FLAG + u32::from(slot) * 8, 8) as u8)
    }

    pub fn available_ids(flags: &EventFlags) -> Vec<u8> {
        (0..10)
            .map(|slot| read_bits(flags, LIST_FIRST_FLAG + slot * 4, 4) as u8)
            .filter(|&id| id == 0 || (id < 15 && flags.get(UNLOCK_FIRST_FLAG + u32::from(id))))
            .collect()
    }

    /// One CCampCursor::Run (USA31ECA0) over the Link stop windows.
    /// `pressed` is the new-press word (Radi+0x54E) their OnPush reads;
    /// `repeat` is the repeat word (Radi+0x54C) the cursor's own
    /// Up/Down/Left/Right moves read at 31F368..31F55C. `party` is the
    /// provider's vtable+0x20 count (40F3A0) that sizes the Rank points.
    pub fn run_input(
        &mut self,
        pressed: u16,
        repeat: u16,
        party: u8,
        flags: &mut EventFlags,
    ) -> Result<LinkAction, LinkGap> {
        self.refresh_equipped(flags);
        if self.detail_id.is_some() {
            // Navi/List first deletes an active DInfo child; that same
            // press does not select a new list or rank action.
            if pressed != 0 {
                self.close_detail();
            }
            return Ok(LinkAction::None);
        }
        match self.stage {
            LinkStage::Navi => self.run_navi(pressed, repeat, flags),
            LinkStage::List => self.run_list(pressed, repeat, flags),
            LinkStage::Rank => self.run_rank(pressed, repeat, party),
            LinkStage::ListResult | LinkStage::RankResult | LinkStage::Returning => {
                Ok(LinkAction::None)
            }
        }
    }

    /// USA Link OnPush invokes the shared CCampSound callbacks. The cursor
    /// callback is emitted only when the native cursor changes userdata.
    pub fn run_input_with_sound(
        &mut self,
        pressed: u16,
        repeat: u16,
        party: u8,
        flags: &mut EventFlags,
    ) -> Result<(LinkAction, Vec<CampSound>), LinkGap> {
        let stage = self.stage;
        let detail = self.detail_id.is_some();
        let guarded = self.detail_windows() >= 2;
        // A List row (not Return, userdata 11) whose id is 0.
        let zero_row = stage == LinkStage::List
            && self.list_rows.get(usize::from(self.list_cursor)) == Some(&0);
        let cursor = (self.slot, self.list_cursor, self.rank_cursor);
        let action = self.run_input(pressed, repeat, party, flags)?;
        let sound = if detail {
            // CCampLinkNaviWindow/ListWindow::OnPush, USA3F97DC/3F8D58:
            // any press dismisses DInfo; directions/Start alone are silent.
            (pressed & 0xef0f != 0).then_some(CampSound::Ok)
        } else if matches!(stage, LinkStage::Navi | LinkStage::List | LinkStage::Rank) {
            if pressed & CROSS != 0 {
                Some(
                    if stage == LinkStage::List && self.stage == LinkStage::List {
                        CampSound::Warning
                    } else {
                        CampSound::Ok
                    },
                )
            } else if pressed & CIRCLE != 0 {
                Some(CampSound::Cancel)
            } else if pressed & SQUARE != 0 && stage != LinkStage::Rank {
                if guarded {
                    None
                } else if self.detail_id.is_some() {
                    Some(CampSound::Ok)
                } else if zero_row {
                    // DispLinkDInfoWindow(0) warns (3F9284..3F9298), then the
                    // List OnPush plays OK (3F8D88).
                    return Ok((action, vec![CampSound::Warning, CampSound::Ok]));
                } else {
                    Some(CampSound::Warning)
                }
            } else {
                (cursor != (self.slot, self.list_cursor, self.rank_cursor))
                    .then_some(CampSound::Cursor)
            }
        } else {
            None
        };
        Ok((action, sound.into_iter().collect()))
    }

    pub fn advance_parent(&mut self, flags: &mut EventFlags) -> bool {
        match self.stage {
            LinkStage::ListResult => {
                match self.list_result {
                    0 => {
                        write_bits(flags, SLOT_FIRST_FLAG + u32::from(self.slot) * 8, 8, 0);
                        self.stage = LinkStage::Navi;
                        self.show_navi_slot_rank(flags);
                    }
                    id if id > 0 => {
                        self.candidate_id = id as u8;
                        self.ranks = read_ranks(flags, self.candidate_id);

                        self.rank_cursor = 4;
                        self.selected_rank = None;
                        self.stage = LinkStage::Rank;
                        self.child_clock_bits = 0.0f32.to_bits();
                    }
                    _ => {
                        self.stage = LinkStage::Navi;
                        self.show_navi_slot_rank(flags);
                    }
                }
                self.refresh_equipped(flags);
                true
            }
            LinkStage::RankResult => {
                if self.rank_result == 2 {
                    write_bits(
                        flags,
                        SLOT_FIRST_FLAG + u32::from(self.slot) * 8,
                        8,
                        u32::from(self.candidate_id),
                    );
                    write_ranks(flags, self.candidate_id, self.ranks);
                    self.stage = LinkStage::Navi;
                    self.show_navi_slot_rank(flags);
                } else {
                    // Native result 1 recreates the list child and refreshes
                    // the candidate hint after discarding uncommitted swaps.
                    self.ranks = read_ranks(flags, self.candidate_id);
                    self.list_rows = Self::available_ids(flags);
                    // Navi Work passes its chosen candidate as List+0xEC;
                    // it does not recapture the old equipped slot ID.
                    self.list_equipped_id = self.candidate_id;
                    self.list_cursor = initial_list_cursor(&self.list_rows, self.candidate_id);
                    self.stage = LinkStage::List;
                    self.child_clock_bits = 0.0f32.to_bits();
                }
                self.refresh_equipped(flags);
                true
            }
            _ => false,
        }
    }

    fn run_navi(
        &mut self,
        pressed: u16,
        repeat: u16,
        flags: &EventFlags,
    ) -> Result<LinkAction, LinkGap> {
        if pressed & CROSS != 0 {
            self.list_rows = Self::available_ids(flags);
            self.list_equipped_id = Self::slot_id(flags, self.slot).unwrap_or(0);
            self.list_cursor = initial_list_cursor(&self.list_rows, self.list_equipped_id);
            self.stage = LinkStage::List;
            self.child_clock_bits = 0.0f32.to_bits();

            self.show_rank(flags, self.list_hover_id());
        } else if pressed & CIRCLE != 0 {
            self.stage = LinkStage::Returning;
            return Ok(LinkAction::NaviClosed);
        } else if pressed & SQUARE != 0 {
            // 3F98DC..3F9928: two detail windows in the list return silently.
            if self.detail_windows() >= 2 {
                return Ok(LinkAction::None);
            }
            let id = Self::slot_id(flags, self.slot).unwrap_or(0);
            // 3F9974..3F997C: a nonzero slot id goes to DispLinkDInfoWindow
            // 3F9260 with no range test; 0 only warns (3F99A0).
            if id != 0 {
                self.open_detail(id);
                self.detail_clock_bits = 0.0f32.to_bits();
            }
        } else {
            // CCampLinkNaviWindow::SetCursorPoints USA3F9B28..3F9BC0: every
            // other slot links Up to 1, Down to 3, Left to 0 and Right to 2.
            // CCampCursor::Run 31F368..31F55C tests the repeat word in that
            // order and passes over a direction whose link is null, which
            // is the slot the cursor is already on.
            for (direction, slot) in [(UP, 1), (DOWN, 3), (LEFT, 0), (RIGHT, 2)] {
                if repeat & direction != 0 && self.slot != slot {
                    self.slot = slot;
                    break;
                }
            }
            self.show_rank(flags, Self::slot_id(flags, self.slot).unwrap_or(0));
        }
        Ok(LinkAction::None)
    }

    fn run_list(
        &mut self,
        pressed: u16,
        repeat: u16,
        flags: &EventFlags,
    ) -> Result<LinkAction, LinkGap> {
        if pressed & CROSS != 0 {
            let result = self.list_rows.get(usize::from(self.list_cursor)).copied();
            match result {
                // On userdata 11 with captured equipped ID zero, native
                // invokes the denial callback and leaves the list working.
                None if self.list_equipped_id == 0 => {}
                None => {
                    self.list_result = 0;
                    self.stage = LinkStage::ListResult;
                }
                // CCampLinkListWindow::OnPush 3F8C88..3F8C94 returns the
                // row's id (+0xF4[point]) with no range test; Navi Work
                // 3F94D0 opens the Rank window for any positive id.
                Some(id) => {
                    self.list_result = i16::from(id);
                    self.stage = LinkStage::ListResult;
                }
            }
        } else if pressed & CIRCLE != 0 {
            self.list_result = -1;
            self.stage = LinkStage::ListResult;
        } else if pressed & SQUARE != 0 {
            // 3F8D14..3F8D60: two detail windows in the list return silently.
            if self.detail_windows() >= 2 {
                return Ok(LinkAction::None);
            }
            if let Some(&id) = self.list_rows.get(usize::from(self.list_cursor)) {
                // 3F8D78..3F8D84: the row's id goes to DispLinkDInfoWindow
                // 3F9260, which has no range test and creates no window
                // only for 0 (3F9284).
                if id != 0 {
                    self.open_detail(id);
                    self.detail_clock_bits = 0.0f32.to_bits();
                }
            }
        } else {
            // CCampLinkListWindow::SetCursorPoints USA3F8F40..3F8F78 links
            // the rows and Return (userdata 11) into one Up/Down ring, which
            // CCampCursor::Run follows from the repeat word.
            move_vertical_ring(
                &mut self.list_cursor,
                self.list_rows.len() as u8 + 1,
                repeat,
            );
            self.show_rank(flags, self.list_hover_id());
        }
        Ok(LinkAction::None)
    }

    fn run_rank(&mut self, pressed: u16, repeat: u16, party: u8) -> Result<LinkAction, LinkGap> {
        if pressed & CROSS != 0 {
            if let Some(selected) = self.selected_rank.take() {
                // CCampLinkRankWindow::OnPush USA3F8568 calls SwapChrIndex
                // (3F8050) with the selected and the hovered userdata, which
                // are cursor + 1: it exchanges the two ranks[] entries that
                // hold those values and changes nothing when either value
                // has no holder.
                if self.rank_cursor < 4 && selected != self.rank_cursor {
                    let holder = |ranks: &[i8; 4], cursor: u8| {
                        ranks.iter().rposition(|&rank| rank == (cursor + 1) as i8)
                    };
                    let from = holder(&self.ranks, selected);
                    let to = holder(&self.ranks, self.rank_cursor);
                    if let (Some(from), Some(to)) = (from, to) {
                        self.ranks.swap(from, to);
                    }
                }
            } else if self.rank_cursor == 4 {
                self.rank_result = 2;
                self.stage = LinkStage::RankResult;
            } else {
                self.selected_rank = Some(self.rank_cursor);
            }
        } else if pressed & CIRCLE != 0 {
            if self.selected_rank.take().is_none() {
                self.rank_result = 1;
                self.stage = LinkStage::RankResult;
            }
        } else {
            move_rank_cursor(
                &mut self.rank_cursor,
                party,
                self.selected_rank.is_none(),
                repeat,
            );
        }
        Ok(LinkAction::None)
    }

    pub fn retained_bytes(&self) -> usize {
        self.list_rows.capacity() * std::mem::size_of::<u8>()
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(match self.stage {
            LinkStage::Navi => 0,
            LinkStage::List => 1,
            LinkStage::ListResult => 2,
            LinkStage::Rank => 3,
            LinkStage::RankResult => 4,
            LinkStage::Returning => 5,
        });
        fold(u32::from(self.slot));
        for id in self.equipped_ids {
            fold(u32::from(id));
        }
        fold(self.list_rows.len() as u32);
        for id in &self.list_rows {
            fold(u32::from(*id));
        }
        fold(u32::from(self.list_cursor));
        fold(u32::from(self.list_equipped_id));
        fold(u32::from(self.rank_cursor));
        fold(self.selected_rank.map_or(u32::MAX, u32::from));
        fold(u32::from(self.candidate_id));
        fold(self.list_result as i32 as u32);
        fold(u32::from(self.rank_result));
        for rank in self.ranks {
            fold(rank as i32 as u32);
        }
        fold(self.detail_id.map_or(u32::MAX, u32::from));
        fold(u32::from(self.rank_view_id));
        for rank in self.rank_view_ranks {
            fold(rank as i32 as u32);
        }
        fold(u32::from(self.rank_view_ready));
        fold(u32::from(self.rank_refresh_pending));
        fold(self.diagram_id.map_or(u32::MAX, u32::from));
        fold(self.base_clock_bits);
        fold(self.child_clock_bits);
        fold(self.detail_clock_bits);
        fold(self.diagram_clock_bits);
        for exit in self.detail_exits {
            let (id, bits) = exit.map_or((u32::MAX, 0), |(id, bits)| (u32::from(id), bits));
            fold(id);
            fold(bits);
        }
    }
}

impl Default for LinkState {
    fn default() -> Self {
        Self::new()
    }
}

fn initial_list_cursor(rows: &[u8], equipped: u8) -> u8 {
    if equipped == 0 {
        0 // row zero if present, otherwise Return is also index zero
    } else {
        rows.iter()
            .position(|&id| id == equipped)
            .unwrap_or(rows.len()) as u8
    }
}

fn read_bits(flags: &EventFlags, start: u32, count: u32) -> u32 {
    (0..count).fold(0, |value, bit| {
        value | (u32::from(flags.get(start + bit)) << bit)
    })
}

fn write_bits(flags: &mut EventFlags, start: u32, count: u32, value: u32) {
    for bit in 0..count {
        flags.set(start + bit, value & (1 << bit) != 0);
    }
}

/// Rows 11..14 of the Link rank table: CCampLinkRankWindow::RefreshData
/// 3F8160..3F8180 and SetLinkRankData 3F7F68..3F7F84 index the halfword
/// pairs (first flag, flag count) at 0x3726B0 + (id - 1) * 0x10 with no
/// range test. Past the ten Link rows lie the constant words at
/// 0x372750..0x37278F (a jump table); read as pairs they name flags from
/// 0xEF40 on, 0x2A each.
const RANK_FLAG_ROWS_PAST: [[(u16, u16); 4]; 4] = [
    [
        (0xEF40, 0x2A),
        (0xEF88, 0x2A),
        (0xEF88, 0x2A),
        (0xEF88, 0x2A),
    ],
    [
        (0xEFD0, 0x2A),
        (0xEFD0, 0x2A),
        (0xEFD0, 0x2A),
        (0xEFD0, 0x2A),
    ],
    [
        (0xEFD0, 0x2A),
        (0xEFD0, 0x2A),
        (0xEFD0, 0x2A),
        (0xF000, 0x2A),
    ],
    [
        (0xF028, 0x2A),
        (0xF070, 0x2A),
        (0xF0C0, 0x2A),
        (0xF0E0, 0x2A),
    ],
];

/// The (first flag, count) pairs for a Link id; `None` for id 0 (RefreshData
/// 3F814C leaves -1) and for ids from 15 on, whose rows lie in data that is
/// not constant (0x3727E0 on is ~CCharacterFallControl::msc_vFieldJumpMove)
/// and that no List row reaches (its four-bit ids stop at 14).
fn rank_rows(id: u8) -> Option<[(u32, u32); 4]> {
    match id {
        1..=10 => Some(RANK_FLAG_STARTS[usize::from(id - 1)].map(|start| (u32::from(start), 3))),
        11..=14 => Some(
            RANK_FLAG_ROWS_PAST[usize::from(id - 11)]
                .map(|(start, count)| (u32::from(start), u32::from(count))),
        ),
        _ => None,
    }
}

/// CRadiApp::GetConfigEventFlag 276FC0 reads 0 for a flag of 0x2000 or more.
fn config_flag(flags: &EventFlags, flag: u32) -> bool {
    flag < 0x2000 && flags.get(flag)
}

/// RefreshData 3F8190..3F81D8: the count bits OR'ed at shift `i` (sllv uses
/// its low five bits), then a value of 4 or more is -1.
fn read_ranks(flags: &EventFlags, id: u8) -> [i8; 4] {
    let Some(rows) = rank_rows(id) else {
        return [-1; 4];
    };
    rows.map(|(start, count)| {
        let value = (0..count).fold(0u32, |value, bit| {
            value | (u32::from(config_flag(flags, start + bit)) << (bit & 31))
        });
        if value < 4 { value as i8 } else { -1 }
    })
}

/// SetLinkRankData 3F7F40..3F7FC4: a rank outside 0..3 writes 7; each of the
/// count flags takes the next low bit. CRadiApp::SetConfigEventFlag 277000
/// ignores a flag of 0x2000 or more.
fn write_ranks(flags: &mut EventFlags, id: u8, ranks: [i8; 4]) {
    let Some(rows) = rank_rows(id) else {
        return;
    };
    for ((start, count), rank) in rows.into_iter().zip(ranks) {
        let mut value = if (0..4).contains(&rank) {
            rank as u32
        } else {
            7
        };
        for bit in 0..count {
            if start + bit < 0x2000 {
                flags.set(start + bit, value & 1 != 0);
            }
            value >>= 1;
        }
    }
}

fn move_vertical_ring(cursor: &mut u8, count: u8, pressed: u16) {
    if count <= 1 {
        return;
    }
    if pressed & UP != 0 {
        *cursor = (*cursor + count - 1) % count;
    } else if pressed & DOWN != 0 {
        *cursor = (*cursor + 1) % count;
    }
}

/// CCampLinkRankWindow::SetCursorPoints USA3F86B0: the points are userdata
/// 1..party-1 (cursor 0..party-2; camp+0x14 stops at four, 4114AC), then
/// userdata 5 (cursor 4) while no rank is selected (+0xEC < 0). 3F8790..3F87D0
/// links each point Down to the next and that one Up to it; table slot 0
/// stays null, so neither end wraps. CCampCursor::Run 31F368..31F45C follows
/// Up, else Down, from the repeat word.
fn move_rank_cursor(cursor: &mut u8, party: u8, confirm: bool, repeat: u16) {
    let rows = party.saturating_sub(1).min(3);
    let up = if *cursor == 4 {
        rows.checked_sub(1)
    } else {
        cursor.checked_sub(1)
    };
    let down = if *cursor == 4 {
        None
    } else if *cursor + 1 < rows {
        Some(*cursor + 1)
    } else {
        confirm.then_some(4)
    };
    let next = if repeat & UP != 0 && up.is_some() {
        up
    } else if repeat & DOWN != 0 {
        down
    } else {
        None
    };
    if let Some(next) = next {
        *cursor = next;
    }
}

#[cfg(test)]
#[path = "../../tests/unit/message/window_link/tests.rs"]
mod tests;
