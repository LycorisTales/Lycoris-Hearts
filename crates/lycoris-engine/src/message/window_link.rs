use crate::flags::EventFlags;
use crate::pad::{DOWN, LEFT, RIGHT, SQUARE, UP, cancel_button, confirm_button};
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
    /// The detail-info text setter accepts only IDs 1..10.
    DetailIdOutOfRange(u8),

    RankIdOutOfRange(u8),
}

/// The navi's working PAFs: 616 when the List opens over it, 614 when focus
/// comes back to it.
pub const NAVI_IDLE_PAF: u16 = 616;
pub const NAVI_WORKING_PAF: u16 = 614;
/// The rank window's working PAFs: 618 when it takes the cursor, 620 when it
/// gives it up (also once at its init, queued behind its entry).
pub const RANK_WORKING_PAF: u16 = 618;
pub const RANK_IDLE_PAF: u16 = 620;
/// The exits each window plays when deleted.
pub const NAVI_EXIT_PAF: u16 = 560;
pub const RANK_EXIT_PAF: u16 = 566;
pub const LIST_EXIT_PAF: u16 = 572;
pub const DIAGRAM_EXIT_PAF: u16 = 576;
/// Entry and exit length of the navi, rank, list and detail windows.
const WINDOW_ANIM_FRAMES: f32 = 9.0;
/// Entry and exit length of a diagram window.
const DIAGRAM_ANIM_FRAMES: f32 = 4.0;
/// Every working PAF is one frame long.
const WORK_PAF_FRAMES: f32 = 1.0;
/// A rank row's select PAF (row userdata 1..3 give 600, 602, 604) slides that
/// row's name object left; its deselect PAF (608, 610, 612) slides it back.
pub const RANK_ROW_SELECT_PAF: u16 = 598;
pub const RANK_ROW_DESELECT_PAF: u16 = 606;
/// Every rank row PAF is seven frames long.
const ROW_PAF_FRAMES: f32 = 7.0;

/// A rank row PAF in the rank window's play queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LinkRowPaf {
    pub paf: u16,
    /// Frames since the request, held at the end of the animation.
    clock_bits: u32,
    /// Frames from the request until it starts.
    wait_bits: u32,
}

impl LinkRowPaf {
    fn clock(&self) -> f32 {
        f32::from_bits(self.clock_bits)
    }
    fn wait(&self) -> f32 {
        f32::from_bits(self.wait_bits)
    }
    fn started(&self) -> bool {
        self.clock() >= self.wait()
    }
    fn busy(&self) -> f32 {
        (self.wait() + ROW_PAF_FRAMES - self.clock()).max(0.0)
    }
    fn done(&self) -> bool {
        self.busy() <= 0.0
    }
    fn tick(&mut self, delta: f32) -> f32 {
        let end = self.wait() + ROW_PAF_FRAMES;
        let reached = self.clock().min(end) + delta;
        self.clock_bits = reached.min(end).to_bits();
        reached - end
    }
}

/// A deleted rank diagram still playing its exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LinkDiagramExit {
    pub id: u8,
    /// Frames since the deletion.
    clock_bits: u32,
    /// Where its entry stood when it was deleted.
    entry_bits: u32,
}

impl LinkDiagramExit {
    #[must_use]
    pub fn clock(&self) -> f32 {
        f32::from_bits(self.clock_bits)
    }
    #[must_use]
    pub fn entry(&self) -> f32 {
        f32::from_bits(self.entry_bits)
    }
}

/// A working PAF a Link window played. It is queued: it starts only once the
/// window's earlier animations have ended, and until then the one before it
/// stays shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LinkWorkPaf {
    pub paf: u16,
    /// The working PAF shown while this one waits.
    pub previous: Option<u16>,
    /// Frames since the request, held at the end of the animation.
    clock_bits: u32,
    /// Frames from the request until it starts.
    wait_bits: u32,
}

impl LinkWorkPaf {
    fn clock(&self) -> f32 {
        f32::from_bits(self.clock_bits)
    }
    fn wait(&self) -> f32 {
        f32::from_bits(self.wait_bits)
    }
    /// The working PAF the window shows now.
    #[must_use]
    pub fn shown(&self) -> Option<u16> {
        if self.clock() >= self.wait() {
            Some(self.paf)
        } else {
            self.previous
        }
    }
    /// Frames until it has played out.
    fn busy(&self) -> f32 {
        (self.wait() + WORK_PAF_FRAMES - self.clock()).max(0.0)
    }
    /// Advance one step; returns how long it has been idle within the step
    /// (negative while it still waits or moves).
    fn tick(&mut self, delta: f32) -> f32 {
        let end = self.wait() + WORK_PAF_FRAMES;
        let reached = self.clock().min(end) + delta;
        self.clock_bits = reached.min(end).to_bits();
        reached - end
    }
    fn queue(slot: &mut Option<Self>, paf: u16, entry_left: f32) {
        let (previous, wait) = match slot {
            Some(work) => (work.shown(), work.busy().max(entry_left)),
            None => (None, entry_left),
        };
        *slot = Some(Self {
            paf,
            previous,
            clock_bits: 0.0f32.to_bits(),
            wait_bits: wait.to_bits(),
        });
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LinkState {
    pub stage: LinkStage,
    /// Navi cursor userdata, four equipped Link slots.
    pub slot: u8,
    /// Four equipped IDs, mirrored for presentation at Run boundaries.
    pub equipped_ids: [u8; 4],

    pub list_rows: Vec<u8>,
    /// List cursor index; `list_rows.len()` is userdata 11 (Return).
    pub list_cursor: u8,
    /// Equipped ID captured by the list at construction, not reread live.
    pub list_equipped_id: u8,
    /// Rank cursor: userdata 1..party-1 less one (rank rows 1..3),
    /// then 4 for userdata 5 (confirm).
    pub rank_cursor: u8,

    pub selected_rank: Option<u8>,
    pub candidate_id: u8,
    /// List child result: -1 cancel, zero clear, positive select.
    pub list_result: i16,
    /// Rank child result: 1 cancel, 2 commit.
    pub rank_result: u8,
    /// A -1 means an unset/invalid rank before edits. The writer maps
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
    /// Closed detail-info windows still playing their exit animation (PAF 8),
    /// newest last. They stay in the window list until it ends and count for
    /// the Square guards.
    #[serde(default)]
    detail_exits: [Option<(u8, u32)>; 2],
    /// Which DInfo window this is: a count bumped at each open, kept by the
    /// window through its exit, so its text is its own (the Camp text pool).
    #[serde(default)]
    detail_serial: u32,
    #[serde(default)]
    detail_exit_serials: [u32; 2],
    /// The exiting detail windows' diagrams (exit clock), in `detail_exits`
    /// order; none when the detail closed before it made one.
    #[serde(default)]
    detail_diagram_exits: [Option<u32>; 2],
    /// The navi's last working PAF.
    #[serde(default)]
    navi_work: Option<LinkWorkPaf>,
    /// The rank window's last working PAF.
    #[serde(default)]
    rank_work: Option<LinkWorkPaf>,
    /// The rank rows' select and deselect PAFs in play order. They share the
    /// rank window's queue with its working PAFs; a played-out deselect and
    /// its select cancel and leave.
    #[serde(default)]
    rank_rows: Vec<LinkRowPaf>,
    /// A deleted List still playing its exit (clock).
    #[serde(default)]
    list_exit: Option<u32>,
    /// Deleted rank diagrams still playing their exits, oldest first. The
    /// rank window can replace its diagram once per Run, so a refresh within
    /// an exit's four frames adds another.
    #[serde(default)]
    diagram_exits: Vec<LinkDiagramExit>,
    /// Where each exiting window's entry stood when it was deleted: an exit
    /// plays on from that pose. List, then the detail windows and their
    /// diagrams in `detail_exits` order.
    #[serde(default)]
    list_exit_entry: u32,
    #[serde(default)]
    detail_exit_entries: [u32; 2],
    #[serde(default)]
    detail_diagram_exit_entries: [u32; 2],
    /// The windows have been deleted and play their exits (clock); the plate
    /// goes at once.
    #[serde(default)]
    closing_bits: Option<u32>,
}

/// The rank window's init gives up working, queued behind its nine-frame entry.
fn rank_init_work() -> Option<LinkWorkPaf> {
    let mut work = None;
    LinkWorkPaf::queue(&mut work, RANK_IDLE_PAF, WINDOW_ANIM_FRAMES);
    work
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
            detail_diagram_exits: [None; 2],
            navi_work: None,
            rank_work: rank_init_work(),
            rank_rows: Vec::new(),
            list_exit: None,
            diagram_exits: Vec::new(),
            list_exit_entry: 0,
            detail_exit_entries: [0; 2],
            detail_diagram_exit_entries: [0; 2],
            closing_bits: None,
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
        // Refreshing the rank window: id 0 leaves -1, ids 11..14 read their
        // rows past the table (see `rank_rows`).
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
    /// Detail-info windows in the window list: the open one and the exiting
    /// ones.
    pub fn detail_windows(&self) -> usize {
        usize::from(self.detail_id.is_some()) + self.detail_exits.iter().flatten().count()
    }
    fn close_detail(&mut self) {
        if let Some(id) = self.detail_id.take() {
            let older_at = self.detail_exits.iter().rposition(Option::is_some);
            let older = older_at.and_then(|at| self.detail_exits[at]);
            let older_serial = older_at.map_or(0, |at| self.detail_exit_serials[at]);
            let older_diagram = older_at.and_then(|at| self.detail_diagram_exits[at]);
            let older_entry = older_at.map_or(0, |at| self.detail_exit_entries[at]);
            let older_diagram_entry = older_at.map_or(0, |at| self.detail_diagram_exit_entries[at]);
            // The detail deletes its diagram, which plays its own exit, once
            // its entry had settled and made one.
            let diagram = ((1..=10).contains(&id) && self.detail_clock() >= WINDOW_ANIM_FRAMES)
                .then_some(0.0f32.to_bits());
            self.detail_exits = [older, Some((id, 0.0f32.to_bits()))];
            self.detail_exit_serials = [older_serial, self.detail_serial];
            self.detail_diagram_exits = [older_diagram, diagram];
            self.detail_exit_entries = [older_entry, self.detail_clock_bits];
            self.detail_diagram_exit_entries = [
                older_diagram_entry,
                (self.detail_clock() - WINDOW_ANIM_FRAMES)
                    .max(0.0)
                    .to_bits(),
            ];
        }
    }
    /// The exiting detail windows' diagram exit clocks, in `detail_exits`
    /// order, while they play.
    #[must_use]
    pub fn detail_diagram_exits(&self) -> [Option<f32>; 2] {
        self.detail_diagram_exits.map(|exit| {
            exit.map(f32::from_bits)
                .filter(|&clock| clock < DIAGRAM_ANIM_FRAMES)
        })
    }
    /// The working PAF the navi shows.
    #[must_use]
    pub fn navi_working_paf(&self) -> Option<u16> {
        self.navi_work.and_then(|work| work.shown())
    }
    /// The working PAF the rank window shows.
    #[must_use]
    pub fn rank_working_paf(&self) -> Option<u16> {
        self.rank_work.and_then(|work| work.shown())
    }
    /// The rank row PAFs that have started, in play order, with their clocks.
    #[must_use]
    pub fn rank_row_pafs(&self) -> Vec<(u16, f32)> {
        self.rank_rows
            .iter()
            .filter(|row| row.started())
            .map(|row| (row.paf, row.clock() - row.wait()))
            .collect()
    }
    /// A deleted List's exit clock while it plays.
    #[must_use]
    pub fn list_exit_clock(&self) -> Option<f32> {
        self.list_exit.map(f32::from_bits)
    }
    /// Deleted rank diagrams while their exits play, oldest first.
    #[must_use]
    pub fn diagram_exits(&self) -> &[LinkDiagramExit] {
        &self.diagram_exits
    }
    /// Where the deleted List's entry stood.
    #[must_use]
    pub fn list_exit_entry(&self) -> f32 {
        f32::from_bits(self.list_exit_entry)
    }
    /// Where each exiting detail window's entry, and its diagram's, stood.
    #[must_use]
    pub fn detail_exit_entries(&self) -> [(f32, f32); 2] {
        std::array::from_fn(|at| {
            (
                f32::from_bits(self.detail_exit_entries[at]),
                f32::from_bits(self.detail_diagram_exit_entries[at]),
            )
        })
    }
    /// The windows' exit clock once they have been deleted.
    #[must_use]
    pub fn closing_clock(&self) -> Option<f32> {
        self.closing_bits.map(f32::from_bits)
    }
    #[must_use]
    pub fn closing(&self) -> bool {
        self.closing_bits.is_some()
    }
    /// Deleted and every exit has played out: nothing of the Link page is left.
    #[must_use]
    pub fn closed(&self) -> bool {
        self.closing_clock()
            .is_some_and(|clock| clock >= WINDOW_ANIM_FRAMES)
            && self.list_exit.is_none()
            && self.diagram_exits.is_empty()
            && self.detail_windows() == 0
    }
    /// Deleting the Link page: the plate goes at once; the navi, rank, an open
    /// List, the rank's diagram and an open detail (with its diagram) each
    /// play their exit.
    pub fn delete_windows(&mut self) {
        if self.closing() {
            return;
        }
        self.closing_bits = Some(0.0f32.to_bits());
        if matches!(self.stage, LinkStage::List | LinkStage::ListResult) {
            self.start_list_exit();
        }
        if let Some(id) = self.diagram_id.take() {
            self.push_diagram_exit(id, 0.0);
        }
        self.rank_refresh_pending = false;
        // The exit stops every animation and empties the queue: a working PAF
        // still waiting never plays.
        for slot in [&mut self.navi_work, &mut self.rank_work] {
            if let Some(work) = *slot
                && work.shown() != Some(work.paf)
            {
                *slot = work.previous.map(|paf| LinkWorkPaf {
                    paf,
                    previous: None,
                    clock_bits: 0.0f32.to_bits(),
                    wait_bits: 0.0f32.to_bits(),
                });
            }
        }
        // Row PAFs that have started stop where they are.
        self.rank_rows.retain(LinkRowPaf::started);
        self.close_detail();
    }
    fn push_diagram_exit(&mut self, id: u8, clock: f32) {
        self.diagram_exits.push(LinkDiagramExit {
            id,
            clock_bits: clock.to_bits(),
            entry_bits: self.diagram_clock_bits,
        });
    }
    fn start_list_exit(&mut self) {
        self.list_exit = Some(0.0f32.to_bits());
        self.list_exit_entry = self.child_clock_bits;
    }
    /// Frames until the navi and rank windows' entry ends.
    fn entry_left(&self) -> f32 {
        (WINDOW_ANIM_FRAMES - self.base_clock()).max(0.0)
    }
    fn play_navi_work(&mut self, paf: u16) {
        let entry_left = self.entry_left();
        LinkWorkPaf::queue(&mut self.navi_work, paf, entry_left);
    }
    /// Frames until the rank row PAFs played so far have ended.
    fn rank_rows_busy(&self) -> f32 {
        self.rank_rows.last().map_or(0.0, LinkRowPaf::busy)
    }
    fn play_rank_work(&mut self, paf: u16) {
        let entry_left = self.entry_left().max(self.rank_rows_busy());
        LinkWorkPaf::queue(&mut self.rank_work, paf, entry_left);
    }
    /// Queues a rank row PAF; `row` is the cursor index (userdata less one).
    fn play_rank_row(&mut self, base: u16, row: u8) {
        let wait = self
            .entry_left()
            .max(self.rank_rows_busy())
            .max(self.rank_work.map_or(0.0, |work| work.busy()));
        self.rank_rows.push(LinkRowPaf {
            paf: base + 2 * (u16::from(row) + 1),
            clock_bits: 0.0f32.to_bits(),
            wait_bits: wait.to_bits(),
        });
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
        // Deleted, the windows' entries stop where they are.
        if !self.closing() {
            self.base_clock_bits = base_reached.min(9.0).to_bits();
            self.child_clock_bits = (self.child_clock() + delta).min(9.0).to_bits();
            if self.diagram_id.is_some() {
                self.diagram_clock_bits = (self.diagram_clock() + delta).min(13.0).to_bits();
            }
        }
        if let Some(work) = self.navi_work.as_mut() {
            work.tick(delta);
        }
        let rank_work_idle = self
            .rank_work
            .as_mut()
            .map_or(f32::INFINITY, |work| work.tick(delta));
        // Deleted, the rank's row PAFs stay stopped where they were.
        let mut rank_rows_idle = f32::INFINITY;
        if !self.closing() {
            // The last row PAF ends last.
            for row in &mut self.rank_rows {
                rank_rows_idle = row.tick(delta);
            }
        }
        // A played-out deselect cancels the select of its row before it.
        while let Some(at) = self
            .rank_rows
            .iter()
            .position(|row| row.done() && row.paf >= RANK_ROW_DESELECT_PAF)
        {
            let select =
                self.rank_rows.remove(at).paf - (RANK_ROW_DESELECT_PAF - RANK_ROW_SELECT_PAF);
            if let Some(pair) = self.rank_rows[..at]
                .iter()
                .rposition(|row| row.paf == select)
            {
                self.rank_rows.remove(pair);
            }
        }
        let rank_work_idle = rank_work_idle.min(rank_rows_idle);
        if let Some(bits) = self.list_exit.as_mut() {
            *bits = (f32::from_bits(*bits) + delta).to_bits();
        }
        if self
            .list_exit
            .is_some_and(|bits| f32::from_bits(bits) >= WINDOW_ANIM_FRAMES)
        {
            self.list_exit = None;
        }
        if let Some(clock) = self.closing_bits.as_mut() {
            *clock = (f32::from_bits(*clock) + delta)
                .min(WINDOW_ANIM_FRAMES)
                .to_bits();
        }
        // Each deleted diagram plays its own exit until it ends.
        for exit in &mut self.diagram_exits {
            exit.clock_bits = (exit.clock() + delta).to_bits();
        }
        self.diagram_exits
            .retain(|exit| exit.clock() < DIAGRAM_ANIM_FRAMES);
        // Rank Run rebuilds only once nothing moves and its queue is empty:
        // its Init PAF564 (nine frames) and any working PAF queued behind it
        // have played out. Time past that point in the same step belongs to
        // the new diagram; the old one plays its exit from the same point.
        let idle = (base_reached - 9.0).min(rank_work_idle).min(delta);
        if self.rank_refresh_pending && !self.closing() && idle >= 0.0 {
            self.rank_refresh_pending = false;
            if let Some(old) = self.diagram_id
                && idle < DIAGRAM_ANIM_FRAMES
            {
                self.push_diagram_exit(old, idle);
            }
            self.diagram_id = (1..=10)
                .contains(&self.rank_view_id)
                .then_some(self.rank_view_id);
            self.diagram_clock_bits = idle.min(13.0).to_bits();
        }
        if self.detail_id.is_some() {
            self.detail_clock_bits = (self.detail_clock() + delta).min(13.0).to_bits();
        }
        // The exit PAF 8 runs nine frames, as for every detail window.
        for (exit, diagram) in self
            .detail_exits
            .iter_mut()
            .zip(&mut self.detail_diagram_exits)
        {
            if let Some((_, bits)) = exit.as_mut() {
                *bits = (f32::from_bits(*bits) + delta).to_bits();
            }
            if let Some(bits) = diagram.as_mut() {
                *bits = (f32::from_bits(*bits) + delta)
                    .min(DIAGRAM_ANIM_FRAMES)
                    .to_bits();
            }
            if exit.is_some_and(|(_, bits)| f32::from_bits(bits) >= 9.0) {
                *exit = None;
                *diagram = None;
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

    /// One camp-cursor update over the Link stop windows. `pressed` is the
    /// new-press word their push handlers read; `repeat` is the repeat word the
    /// cursor's own Up/Down/Left/Right moves read. `party` is the provider's
    /// party count that sizes the Rank points.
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

    /// The Link push handlers invoke the shared camp sound callbacks. The
    /// cursor callback is emitted only when the cursor changes userdata.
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
            // The navi and list push handlers: any press dismisses the detail
            // window; directions/Start alone are silent.
            (pressed & 0xef0f != 0).then_some(CampSound::Ok)
        } else if matches!(stage, LinkStage::Navi | LinkStage::List | LinkStage::Rank) {
            if pressed & confirm_button() != 0 {
                Some(
                    if stage == LinkStage::List && self.stage == LinkStage::List {
                        CampSound::Warning
                    } else {
                        CampSound::Ok
                    },
                )
            } else if pressed & cancel_button() != 0 {
                Some(CampSound::Cancel)
            } else if pressed & SQUARE != 0 && stage != LinkStage::Rank {
                if guarded {
                    None
                } else if self.detail_id.is_some() {
                    Some(CampSound::Ok)
                } else if zero_row {
                    // Showing the detail window for 0 warns, then the list's
                    // push plays OK.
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
                // The navi deletes the List whatever it returned.
                self.start_list_exit();
                match self.list_result {
                    0 => {
                        write_bits(flags, SLOT_FIRST_FLAG + u32::from(self.slot) * 8, 8, 0);
                        self.stage = LinkStage::Navi;
                        self.play_navi_work(NAVI_WORKING_PAF);
                        self.show_navi_slot_rank(flags);
                    }
                    id if id > 0 => {
                        self.candidate_id = id as u8;
                        self.ranks = read_ranks(flags, self.candidate_id);

                        self.rank_cursor = 4;
                        self.selected_rank = None;
                        self.stage = LinkStage::Rank;
                        self.play_rank_work(RANK_WORKING_PAF);
                        self.child_clock_bits = 0.0f32.to_bits();
                    }
                    _ => {
                        self.stage = LinkStage::Navi;
                        self.play_navi_work(NAVI_WORKING_PAF);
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
                    self.play_navi_work(NAVI_WORKING_PAF);
                    self.show_navi_slot_rank(flags);
                } else {
                    // Result 1 recreates the list child and refreshes
                    // the candidate hint after discarding uncommitted swaps.
                    self.ranks = read_ranks(flags, self.candidate_id);
                    self.list_rows = Self::available_ids(flags);
                    // The navi passes its chosen candidate as the list's
                    // equipped id; it does not recapture the old equipped slot
                    // ID.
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
        if pressed & confirm_button() != 0 {
            self.list_rows = Self::available_ids(flags);
            self.list_equipped_id = Self::slot_id(flags, self.slot).unwrap_or(0);
            self.list_cursor = initial_list_cursor(&self.list_rows, self.list_equipped_id);
            self.stage = LinkStage::List;
            self.child_clock_bits = 0.0f32.to_bits();
            self.play_navi_work(NAVI_IDLE_PAF);

            self.show_rank(flags, self.list_hover_id());
        } else if pressed & cancel_button() != 0 {
            self.stage = LinkStage::Returning;
            return Ok(LinkAction::NaviClosed);
        } else if pressed & SQUARE != 0 {
            // Two detail windows in the list return silently.
            if self.detail_windows() >= 2 {
                return Ok(LinkAction::None);
            }
            let id = Self::slot_id(flags, self.slot).unwrap_or(0);
            // A nonzero slot id opens the detail window with no range test; 0
            // only warns.
            if id != 0 {
                self.open_detail(id);
                self.detail_clock_bits = 0.0f32.to_bits();
            }
        } else {
            // Every other slot links Up to 1, Down to 3, Left to 0 and Right to
            // 2. The cursor tests the repeat word in that order and passes over
            // a direction whose link is null, which is the slot the cursor is
            // already on.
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
        if pressed & confirm_button() != 0 {
            let result = self.list_rows.get(usize::from(self.list_cursor)).copied();
            match result {
                // On userdata 11 with captured equipped ID zero, the window
                // invokes the denial callback and leaves the list working.
                None if self.list_equipped_id == 0 => {}
                None => {
                    self.list_result = 0;
                    self.stage = LinkStage::ListResult;
                }
                // The list's push returns the row's id with no range test; the
                // navi opens the Rank window for any positive id.
                Some(id) => {
                    self.list_result = i16::from(id);
                    self.stage = LinkStage::ListResult;
                }
            }
        } else if pressed & cancel_button() != 0 {
            self.list_result = -1;
            self.stage = LinkStage::ListResult;
        } else if pressed & SQUARE != 0 {
            // Two detail windows in the list return silently.
            if self.detail_windows() >= 2 {
                return Ok(LinkAction::None);
            }
            if let Some(&id) = self.list_rows.get(usize::from(self.list_cursor)) {
                // The row's id goes to the detail window, which has no range
                // test and creates no window only for 0.
                if id != 0 {
                    self.open_detail(id);
                    self.detail_clock_bits = 0.0f32.to_bits();
                }
            }
        } else {
            // The rows and Return (userdata 11) link into one Up/Down ring,
            // which the cursor follows from the repeat word.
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
        if pressed & confirm_button() != 0 {
            if let Some(selected) = self.selected_rank.take() {
                // The selected row slides back, whichever row was hovered.
                self.play_rank_row(RANK_ROW_DESELECT_PAF, selected);
                // The rank window's push swaps the selected and the hovered
                // userdata, which are cursor + 1: it exchanges the two ranks[]
                // entries that hold those values and changes nothing when
                // either value has no holder.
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
                self.play_rank_work(RANK_IDLE_PAF);
            } else {
                self.selected_rank = Some(self.rank_cursor);
                self.play_rank_row(RANK_ROW_SELECT_PAF, self.rank_cursor);
            }
        } else if pressed & cancel_button() != 0 {
            if let Some(selected) = self.selected_rank.take() {
                self.play_rank_row(RANK_ROW_DESELECT_PAF, selected);
            } else {
                self.rank_result = 1;
                self.stage = LinkStage::RankResult;
                self.play_rank_work(RANK_IDLE_PAF);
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
            + self.rank_rows.capacity() * std::mem::size_of::<LinkRowPaf>()
            + self.diagram_exits.capacity() * std::mem::size_of::<LinkDiagramExit>()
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
        for exit in self.detail_diagram_exits {
            fold(exit.unwrap_or(u32::MAX));
        }
        for work in [self.navi_work, self.rank_work] {
            match work {
                Some(work) => {
                    fold(u32::from(work.paf));
                    fold(work.previous.map_or(u32::MAX, u32::from));
                    fold(work.clock_bits);
                    fold(work.wait_bits);
                }
                None => fold(u32::MAX),
            }
        }
        fold(self.rank_rows.len() as u32);
        for row in &self.rank_rows {
            fold(u32::from(row.paf));
            fold(row.clock_bits);
            fold(row.wait_bits);
        }
        fold(self.list_exit.unwrap_or(u32::MAX));
        fold(self.diagram_exits.len() as u32);
        for exit in &self.diagram_exits {
            fold(u32::from(exit.id));
            fold(exit.clock_bits);
            fold(exit.entry_bits);
        }
        fold(self.list_exit_entry);
        for bits in self.detail_exit_entries {
            fold(bits);
        }
        for bits in self.detail_diagram_exit_entries {
            fold(bits);
        }
        fold(self.closing_bits.unwrap_or(u32::MAX));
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

/// Rows 11..14 of the Link rank table: the rank lookups index the halfword
/// pairs (first flag, flag count) at `(id - 1) * 0x10` into the table with no
/// range test. Past the ten Link rows lie constant words (a jump table); read
/// as pairs they name flags from 0xEF40 on, 0x2A each.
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

/// The (first flag, count) pairs for a Link id; `None` for id 0 (left -1) and
/// for ids from 15 on, whose rows lie in data that is not constant and that no
/// List row reaches (its four-bit ids stop at 14).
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

/// A config event flag of 0x2000 or more reads 0.
fn config_flag(flags: &EventFlags, flag: u32) -> bool {
    flag < 0x2000 && flags.get(flag)
}

/// The count bits OR'ed at shift `i` (the shift uses its low five bits), then a
/// value of 4 or more is -1.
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

/// A rank outside 0..3 writes 7; each of the count flags takes the next low
/// bit. Setting a config event flag of 0x2000 or more is ignored.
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

/// The rank cursor's points are userdata 1..party-1 (cursor 0..party-2; the
/// party stops at four), then userdata 5 (cursor 4) while no rank is selected.
/// Each point links Down to the next and that one Up to it; table slot 0 stays
/// null, so neither end wraps. The cursor follows Up, else Down, from the
/// repeat word.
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
