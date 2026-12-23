//! The battle tactics window.
//! Requests, subwindow results and pause state are kept independently.
//! Art comes from prepared PAF24; no menu Run performs source I/O.
use super::presentation::{BattlePafWindow, BattlePrimitiveFrame};
use crate::{actors::ActorId, cursor_orbit::CampCursor, pad};
use lycoris_formats::{
    battle_sets::TacticsMetadata,
    paf::{Paf, Primitive},
};
use std::{collections::BTreeMap, io, mem::size_of, sync::Arc};

const MAX_ITEMS: usize = crate::inventory::TOTAL_CAPACITY;
const MAX_TACTICS: usize = 50;

fn native_word(bytes: &[u8], offset: usize, detail: &'static str) -> io::Result<u32> {
    let word = bytes
        .get(offset..)
        .and_then(|bytes| bytes.first_chunk::<4>())
        .ok_or_else(|| invalid(detail))?;
    Ok(u32::from_le_bytes(*word))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TacticsMode {
    Normal,
    Formation,
    Items,
    Tactics,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TacticsSubMode {
    ItemList,
    ItemMarker,
    Recipient,
    TacticsList,
    TacticsMarker,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TacticsPanel {
    Party,
    Comment,
    Formation,
    Items,
    Tactics,
    Characters,
    Announce,
    ItemInfo,
    TacticsInfo,
    Analysis,
    Cursor,
    Ailment,
    HitCounter,
}
impl TacticsPanel {
    fn exit_member(self) -> Option<u16> {
        Some(match self {
            // Each subclass's delete plays its exit animation; Characters
            // shares the tactics-list exit.
            Self::Party => 0x48,
            Self::Formation => 0x18,
            Self::Items => 0x28,
            Self::Tactics | Self::Characters => 0x36,
            Self::Announce => 0x22,
            Self::ItemInfo | Self::TacticsInfo => 0xc2,
            Self::Analysis => 0xda,
            Self::HitCounter => 0xec,
            // Comment and icon deletes stop their handles immediately.
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TacticsCharacterRow {
    pub character: u16,
    pub instance: u16,
    pub actor: Option<ActorId>,
    pub hp: u32,
    pub previous_hp: u32,
    pub hp_max: u32,
    pub ailment: u8,
    pub enabled: bool,
    pub name: [u16; 16],
    pub name_variant: u8,
    /// The party update's face icon passes selector 0, which resolves from
    /// the personal record's face byte. This is that resolved byte; the
    /// seed's personal record already enters the playback digest.
    pub face_variant: u8,
}

impl TacticsCharacterRow {
    fn same_identity(self, other: Self) -> bool {
        self.character == other.character && self.instance == other.instance
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TacticsItemRow {
    pub number: u16,
    pub count: u8,
    pub flags: u8,
    pub use_style: u8,
    pub special_effect: u16,
}

/// Owned current battle facts. Party order is configured slot order, and its
/// identities must come from the battle loading orders.
#[serde_with::serde_as]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TacticsWindowFacts {
    pub quit: bool,
    pub hero: Option<ActorId>,
    pub hero_character: u16,
    pub hero_live: bool,
    pub hero_leader: bool,
    pub can_pause: bool,
    pub can_item: bool,
    pub can_tactics: bool,
    pub order_list: bool,
    pub item_restriction: u8,
    pub formation_restriction: u8,
    pub analysis_result: i32,
    pub active_formation: i32,
    pub learned_formations: [bool; 15],
    pub can_formations: [bool; 15],
    pub shortcuts: [i32; 4],
    #[serde_as(as = "[_; MAX_TACTICS]")]
    pub unlocked_tactics: [bool; MAX_TACTICS],
    #[serde_as(as = "[_; MAX_TACTICS]")]
    pub affordable_tactics: [bool; MAX_TACTICS],
    #[serde_as(as = "[_; MAX_TACTICS]")]
    pub tactics: [Option<TacticsMetadata>; MAX_TACTICS],
    pub party: [Option<TacticsCharacterRow>; 4],
    pub hero_target: Option<TacticsCharacterRow>,
    pub items: Vec<TacticsItemRow>,
    pub last_item: u16,
    pub restricted_item: u32,
    /// The target action's damage chain count, as a signed word.
    pub hit_count: i32,
    /// The hero action's damage-to-target test: its timestamp exactly equals
    /// battle elapsed.
    pub hit_counter_eligible: bool,
}

impl Default for TacticsWindowFacts {
    fn default() -> Self {
        Self {
            quit: false,
            hero: None,
            hero_character: 0,
            hero_live: false,
            hero_leader: false,
            can_pause: false,
            can_item: false,
            can_tactics: false,
            order_list: false,
            item_restriction: 0,
            formation_restriction: 0,
            analysis_result: -1,
            active_formation: 0,
            learned_formations: [false; 15],
            can_formations: [false; 15],
            shortcuts: [-1; 4],
            unlocked_tactics: [false; MAX_TACTICS],
            affordable_tactics: [false; MAX_TACTICS],
            tactics: [None; MAX_TACTICS],
            party: [None; 4],
            hero_target: None,
            items: Vec::new(),
            last_item: 0,
            restricted_item: 0,
            hit_count: 0,
            hit_counter_eligible: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TacticsSound {
    Ok,
    Cancel,
    Warning,
    Cursor,
    Page,
    Open,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TacticsWindowCommand {
    Pause(bool),
    DeleteConversation {
        paused: bool,
    },
    SelectItem(u16),
    Formation {
        leader: ActorId,
        number: i32,
    },
    Item {
        user: ActorId,
        item: TacticsItemRow,
        marker: Option<TacticsCharacterRow>,
    },
    Tactic {
        sender: ActorId,
        number: u8,
        recipient: Option<TacticsCharacterRow>,
        marker: Option<TacticsCharacterRow>,
    },
    Sound(TacticsSound),
}

/// PAF lookup is an immutable prepared-archive operation, not source access.
pub trait TacticsPresentationHost {
    fn paf(&mut self, member: u16) -> io::Result<Arc<Paf>>;
    /// The chosen layout's Kods alias, used as X offset by a wide setup.
    fn paf_offset(&mut self, _member: u16) -> io::Result<i16> {
        Ok(0)
    }
    fn wide(&self) -> bool {
        false
    }
    fn execute(&mut self, command: TacticsWindowCommand) -> io::Result<()>;
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TacticsRow {
    Item(TacticsItemRow),
    Tactic(u8),
    Character(TacticsCharacterRow),
    Team,
}

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TacticsMenuFrame {
    pub panel: TacticsPanel,
    #[serde_as(as = "crate::snapshot::Shared")]
    pub pose: Arc<Paf>,
    pub rows: Vec<TacticsRow>,
    /// Drawn row origin remains unchanged during one-row animation.
    pub first_row: usize,
    /// The incoming row uses the list's authored spare name/quantity objects.
    pub incoming_row: Option<usize>,
    pub selected_row: usize,
    pub cursor_position: Option<[i16; 2]>,
    pub cursor_cost: u8,
    pub hit_count: u8,
    pub party_gauge_widths: [Option<u16>; 6],
    pub character_mode: u8,
    /// The item target row and the colour captured from source object 13.
    pub character_target: Option<(usize, u32)>,
    /// Formation shortcut order; the masks come from the battle overlay.
    pub shortcuts: [i32; 4],
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    pub descriptors: Arc<[u8]>,
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    pub native: Arc<[u8]>,
    pub announce_id: i32,
    pub announce_kind: u8,
    pub selected_item: Option<TacticsItemRow>,
    pub selected_tactic: Option<u8>,
    #[serde_as(as = "BTreeMap<_, crate::snapshot::SharedBytes>")]
    pub text: BTreeMap<u16, Arc<[u8]>>,
    pub can_item: bool,
    pub can_tactics: bool,
    pub restricted_item: u32,
    #[serde_as(as = "[_; MAX_TACTICS]")]
    pub affordable_tactics: [bool; MAX_TACTICS],
    pub learned_formations: [bool; 15],
    pub active_formation: i32,
    pub can_formations: [bool; 15],
    pub prompt_packet: u16,
    pub analysis: Option<AnalysisDataFrame>,
}

impl TacticsMenuFrame {
    /// A character list row's colour. The appended hero target uses init's
    /// captured colour even when it would otherwise be disabled.
    pub fn character_row_colour(&self, slot: usize) -> Option<u32> {
        match self.rows.get(slot)? {
            TacticsRow::Team => (!self.can_tactics).then_some(0x8028_2828),
            TacticsRow::Character(row) => {
                if self.character_mode == 1
                    && let Some((target, colour)) = self.character_target
                    && target == slot
                {
                    return Some(colour);
                }
                let disabled = if self.character_mode == 2 {
                    row.actor.is_some()
                } else {
                    !row.enabled || self.character_mode >= 3 && !self.can_tactics
                };
                disabled.then_some(0x8028_2828)
            }
            _ => None,
        }
    }
    fn rendered_pose(&self, pose: Paf) -> Paf {
        let mut pool = pose.evaluate(0.0, [0; 2]);
        let mut show = |object: usize| {
            if let Some(primitive) = object
                .checked_sub(1)
                .and_then(|index| pool.primitives.get_mut(index))
            {
                set_hidden(primitive, false);
            }
        };
        // Message/number helpers own glyph sprites separately from the raw
        // hidden template. Setting a message or a number shows that helper
        // after a successful update; static_pose still suppresses
        // these templates in the ordinary primitive publication.
        match self.panel {
            TacticsPanel::Items => {
                show(29);
                for index in 0..self.rows.len().saturating_sub(self.first_row).min(8) {
                    show(2 + index);
                    show(20 + index);
                }
                if self.incoming_row.is_some() {
                    show(10);
                    show(28);
                }
            }
            TacticsPanel::Tactics => {
                show(20);
                for index in 0..self.rows.len().saturating_sub(self.first_row).min(8) {
                    show(2 + index);
                }
                if self.incoming_row.is_some() {
                    show(10);
                }
            }
            TacticsPanel::Characters => {
                show(2);
                for index in 0..self.rows.len().min(5) {
                    show(9 + index);
                }
            }
            TacticsPanel::Formation => {
                if let Some(objects) = self.descriptors.get(0xc8..0xd8) {
                    for bytes in objects.as_chunks::<4>().0 {
                        show(u32::from_le_bytes(*bytes) as usize);
                    }
                }
            }
            TacticsPanel::Announce if matches!(self.announce_kind, 1..=3) => show(2),
            TacticsPanel::ItemInfo if self.selected_item.is_some() => show(2),
            TacticsPanel::TacticsInfo if self.selected_tactic.is_some() => show(2),
            TacticsPanel::Analysis => {
                if let Some(analysis) = self.analysis {
                    for object in [2, 4, 5, 7, 8, 9, 10, 11] {
                        show(object);
                    }
                    show(if analysis.hidden_hp { 12 } else { 6 });
                }
            }
            TacticsPanel::HitCounter => {
                for object in [1, 3] {
                    show(object);
                }
                if self.hit_count >= 10 {
                    show(2);
                    show(4);
                }
            }
            _ => {}
        }
        pool.snapshot()
    }
    pub fn retained_bytes(&self) -> usize {
        super::window_frame::pose_bytes(&self.pose)
            + self.rows.capacity() * size_of::<TacticsRow>()
            + self.descriptors.len()
            + self.native.len()
            + self.text.values().map(|bytes| bytes.len()).sum::<usize>()
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for value in [
            self.panel as u32,
            self.first_row as u32,
            self.incoming_row.map_or(u32::MAX, |row| row as u32),
            self.selected_row as u32,
            u32::from(self.character_mode),
            self.character_target
                .map_or(u32::MAX, |(row, _)| row as u32),
            self.character_target.map_or(0, |(_, colour)| colour),
            self.announce_id as u32,
            u32::from(self.announce_kind),
            u32::from(self.can_item),
            u32::from(self.can_tactics),
            self.restricted_item,
            self.active_formation as u32,
            u32::from(self.prompt_packet),
            u32::from(self.cursor_cost),
            u32::from(self.hit_count),
        ] {
            fold(value);
        }
        for width in self.party_gauge_widths {
            fold(width.map_or(u32::MAX, u32::from));
        }
        fold(u32::from(self.cursor_position.is_some()));
        if let Some(position) = self.cursor_position {
            for value in position {
                fold(u32::from(value as u16));
            }
        }
        for value in self.shortcuts {
            fold(value as u32);
        }
        for value in self.affordable_tactics {
            fold(u32::from(value));
        }
        for value in self.learned_formations {
            fold(u32::from(value));
        }
        for value in self.can_formations {
            fold(u32::from(value));
        }
        fold(u32::from(self.analysis.is_some()));
        if let Some(analysis) = self.analysis {
            analysis.fold_digest(fold);
        }
        fold(self.native.len() as u32);
        fold_bytes(&self.native, fold);
        fold(self.descriptors.len() as u32);
        fold_bytes(&self.descriptors, fold);
        fold(self.text.len() as u32);
        for (member, bytes) in &self.text {
            fold(u32::from(*member));
            fold(bytes.len() as u32);
            fold_bytes(bytes, fold);
        }
        fold(self.rows.len() as u32);
        for row in &self.rows {
            fold_row(row, fold);
        }
        fold(u32::from(self.selected_item.is_some()));
        if let Some(item) = self.selected_item {
            fold_item(item, fold);
        }
        fold(self.selected_tactic.map_or(u32::MAX, u32::from));
        super::window_frame::fold_pose(&self.pose, fold);
    }
}

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct MenuWindow {
    panel: TacticsPanel,
    window: BattlePafWindow,
    rows: Vec<TacticsRow>,
    first: usize,
    display_first: usize,
    incoming: Option<usize>,
    scrolling: bool,
    point: usize,
    working: bool,
    result: i32,
    character_mode: u8,
    character_target: Option<(usize, u32)>,
    cursor_line: Option<BattlePafWindow>,
    line_target: Option<usize>,
    arrows: [Option<BattlePafWindow>; 2],
    #[serde_as(as = "Option<(_, crate::snapshot::Shared)>")]
    exit: Option<(u16, Arc<Paf>)>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct ClosingMenuWindow {
    window: MenuWindow,
    frame: TacticsMenuFrame,
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
enum MenuSlot {
    Menu,
    Party,
    Comment,
    Announce,
    Info,
    HitCounter,
}

/// The ailment icon's source U/V and RGB from the bounded 0x84-byte table at
/// offset 0x480 of `native` (the battle overlay's window tables), or `None`
/// for an ailment the table does not list.
pub fn ailment_icon(native: &[u8], ailment: u8) -> io::Result<Option<([u16; 2], u32)>> {
    let offset = 0x3f3140 - 0x3f2cc0;
    let table = native
        .get(offset..offset + 0x84)
        .ok_or_else(|| invalid("ailment icon has no prepared native table"))?;
    for record in table.as_chunks::<12>().0 {
        let id = u32::from_le_bytes([record[0], record[1], record[2], record[3]]);
        if id == u32::MAX {
            break;
        }
        if id == u32::from(ailment) {
            return Ok(Some((
                [
                    u16::from_le_bytes([record[4], record[5]]),
                    u16::from_le_bytes([record[6], record[7]]),
                ],
                u32::from_le_bytes([record[8], record[9], record[10], record[11]]),
            )));
        }
    }
    Ok(None)
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

impl MenuWindow {
    fn new(
        panel: TacticsPanel,
        rows: Vec<TacticsRow>,
        character_mode: u8,
        sync: f32,
        host: &mut impl TacticsPresentationHost,
    ) -> io::Result<Self> {
        let (layout, entry) = match panel {
            TacticsPanel::Party => (0x44, Some(0x46)),
            TacticsPanel::Comment => (0x1a, None),
            TacticsPanel::Formation => (0x14, Some(0x16)),
            TacticsPanel::Items => (0x24, Some(0x26)),
            TacticsPanel::Tactics => (0x32, Some(0x34)),
            TacticsPanel::Characters => (0x3e, Some(0x40)),
            TacticsPanel::Announce => (0x1e, Some(0x20)),
            // The info window plays C0 after attaching its message data. The
            // prepared page already holds that data here.
            TacticsPanel::ItemInfo | TacticsPanel::TacticsInfo => (0xbe, Some(0xc0)),
            TacticsPanel::Analysis => (0xd6, Some(0xd8)),
            TacticsPanel::Cursor => (2, None),
            TacticsPanel::Ailment => (0xfa, Some(0xfc)),
            TacticsPanel::HitCounter => (0xe8, Some(0xea)),
        };
        let source = host.paf(layout)?;
        let offset = [host.paf_offset(layout)?, 0];
        let mut window =
            BattlePafWindow::from_sequence_at_wide(layout, source, sync, offset, host.wide());
        if let Some(entry) = entry {
            // Playing replaces the layout's alias with the selected motion's
            // alias without translating existing sprites.
            // E8 uses -107 in wide mode; EB already authors that displacement
            // in its digit positions and has alias zero.
            window.set_source_offset([host.paf_offset(entry)?, 0]);
            if !window.play(entry, host.paf(entry)?, sync) {
                return Err(invalid("tactics PAF handle pool exhausted"));
            }
        }
        // The cursor-stop window's setup allocates the per-owner line; its
        // init uses PAF 4. Battle lists only bind scrolling to the camp
        // cursor: they create no scroll manager.
        let cursor_line = if matches!(
            panel,
            TacticsPanel::Items | TacticsPanel::Tactics | TacticsPanel::Characters
        ) {
            let source = host.paf(4)?;
            let mut line = BattlePafWindow::from_sequence_at_wide(
                4,
                source,
                sync,
                [host.paf_offset(4)?, 0],
                host.wide(),
            );
            if let Some(primitive) = line.primitive_mut(0) {
                set_hidden(primitive, true);
            }
            Some(line)
        } else {
            None
        };
        Ok(Self {
            panel,
            window,
            rows,
            first: 0,
            display_first: 0,
            incoming: None,
            scrolling: false,
            point: 0,
            working: true,
            result: 0,
            character_mode,
            character_target: None,
            cursor_line,
            line_target: None,
            arrows: std::array::from_fn(|_| None),
            exit: panel
                .exit_member()
                .map(|member| host.paf(member).map(|source| (member, source)))
                .transpose()?,
        })
    }
    fn count(&self) -> usize {
        self.rows
            .len()
            .max(usize::from(self.panel != TacticsPanel::Characters))
    }
    fn visible_count(&self) -> usize {
        if self.panel == TacticsPanel::Characters {
            self.rows.len()
        } else {
            self.count().min(8)
        }
    }
    fn absolute(&self) -> usize {
        self.first + self.point
    }
    fn selected(&self) -> Option<&TacticsRow> {
        self.rows.get(self.absolute())
    }
    fn close(&mut self, result: i32) {
        self.result = result;
        self.working = false;
    }
    fn busy(&self) -> bool {
        !self.window.idle()
    }
    fn cursor_object(&self) -> Option<&Primitive> {
        // Window object ids are one-based.
        let object = if self.panel == TacticsPanel::Characters {
            4 + self.point
        } else {
            11 + self.point
        };
        self.window.primitives().get(object.checked_sub(1)?)
    }
    fn cursor_object_number(&self) -> usize {
        if self.panel == TacticsPanel::Characters {
            4 + self.point
        } else {
            11 + self.point
        }
    }
    fn finish_scroll(
        &mut self,
        sync: f32,
        host: &mut impl TacticsPresentationHost,
    ) -> io::Result<bool> {
        if !self.scrolling || self.busy() {
            return Ok(false);
        }
        // At scroll end: play the settle motion, rebuild cursor points,
        // then update the eight current row objects.
        self.scrolling = false;
        self.display_first = self.first;
        self.incoming = None;
        let member = if self.panel == TacticsPanel::Items {
            0x2a
        } else {
            0x38
        };
        // Playing selects each motion's own alias. These absolute row
        // resets need the layout's wide offset, not the entry's 0.
        self.window.set_source_offset([host.paf_offset(member)?, 0]);
        if !self.window.play(member, host.paf(member)?, sync) {
            return Err(invalid("tactics scroll settle PAF handle pool exhausted"));
        }
        Ok(true)
    }
    fn update_arrows(
        &mut self,
        sync: f32,
        host: &mut impl TacticsPresentationHost,
    ) -> io::Result<()> {
        if self.busy() || !self.working || self.scrolling {
            return Ok(());
        }
        let markers = match self.panel {
            TacticsPanel::Items => [31, 32],   // Arrow objects.
            TacticsPanel::Tactics => [22, 23], // Arrow objects.
            _ => return Ok(()),
        };
        for (slot, member, needed) in [
            (0, 0x5a, self.first != 0),
            (1, 0x5c, self.first + 8 < self.rows.len()),
        ] {
            if !needed {
                self.arrows[slot] = None;
            } else if self.arrows[slot].is_none() {
                let at = self
                    .window
                    .primitives()
                    .get(markers[slot] - 1)
                    .and_then(|primitive| primitive.position)
                    .ok_or_else(|| invalid("tactics scroll-arrow source anchor absent"))?;
                let source = host.paf(member)?;
                self.arrows[slot] = Some(BattlePafWindow::from_sequence_at_wide(
                    member,
                    source,
                    sync,
                    [at[0].wrapping_add(host.paf_offset(member)?), at[1]],
                    host.wide(),
                ));
            }
        }
        Ok(())
    }
    fn update_cursor_line(
        &mut self,
        stable: bool,
        sync: f32,
        host: &mut impl TacticsPresentationHost,
    ) -> io::Result<()> {
        let object = self.cursor_object_number();
        let target = self.cursor_object().copied();
        let Some(window) = self.cursor_line.as_mut() else {
            return Ok(());
        };
        let Some(line) = window.primitive_mut(0) else {
            return Ok(());
        };
        let Some(target) = target.filter(|_| stable && self.working && !self.scrolling) else {
            set_hidden(line, true);
            self.line_target = None;
            return Ok(());
        };
        let changed = self.line_target != Some(object);
        line.position = target.position;
        set_hidden(line, false);
        if changed {
            let size = line
                .size
                .ok_or_else(|| invalid("tactics cursor-line source extent absent"))?;
            if size.contains(&0) {
                return Err(invalid("tactics cursor-line source extent is zero"));
            }
            let target_size = target.size.unwrap_or([0; 2]);
            let scale = target.scale.unwrap_or([1.0; 2]);
            line.scale = Some(std::array::from_fn(|axis| {
                f32::from(target_size[axis]) * scale[axis] / f32::from(size[axis])
            }));
            line.depth = Some(target.depth.unwrap_or(0).wrapping_sub(1));
            self.line_target = Some(object);
            window.stop(8);
            if !window.play(8, host.paf(8)?, sync) {
                return Err(invalid("tactics cursor-line PAF handle pool exhausted"));
            }
        }
        Ok(())
    }
    fn run_primitives(&mut self, sync: f32) {
        self.window.run(sync);
        for window in self
            .cursor_line
            .iter_mut()
            .chain(self.arrows.iter_mut().flatten())
        {
            window.run(sync);
        }
    }
    fn retained_bytes(&self) -> usize {
        self.window.retained_bytes()
            + self.rows.capacity() * size_of::<TacticsRow>()
            + self
                .exit
                .as_ref()
                .map_or(0, |(_, source)| super::window_frame::pose_bytes(source))
            + self
                .cursor_line
                .iter()
                .chain(self.arrows.iter().flatten())
                .map(BattlePafWindow::retained_bytes)
                .sum::<usize>()
    }
    fn move_direction(
        &mut self,
        down: bool,
        edge: bool,
        sync: f32,
        host: &mut impl TacticsPresentationHost,
    ) -> io::Result<bool> {
        let visible = self.visible_count();
        if visible == 0 {
            return Ok(false);
        }
        let previous = (self.first, self.point);
        if down {
            if self.point + 1 < visible {
                self.point += 1;
            } else if self.first + visible < self.count() {
                self.first += 1;
                self.scrolling = true;
                self.incoming = Some(self.first + visible - 1);
                let member = if self.panel == TacticsPanel::Items {
                    0x2c
                } else {
                    0x3a
                };
                self.window.set_source_offset([host.paf_offset(member)?, 0]);
                self.window.play(member, host.paf(member)?, sync);
            } else if self.count() <= 8 {
                self.point = 0;
            } else if edge {
                self.first = 0;
                self.display_first = 0;
                self.incoming = None;
                self.point = 0;
            } else {
                return Ok(false);
            }
        } else if self.point > 0 {
            self.point -= 1;
        } else if self.first > 0 {
            self.first -= 1;
            self.scrolling = true;
            self.incoming = Some(self.first);
            let member = if self.panel == TacticsPanel::Items {
                0x2e
            } else {
                0x3c
            };
            self.window.set_source_offset([host.paf_offset(member)?, 0]);
            self.window.play(member, host.paf(member)?, sync);
        } else if self.count() <= 8 {
            self.point = visible - 1;
        } else if edge {
            self.first = self.count() - visible;
            self.display_first = self.first;
            self.incoming = None;
            self.point = visible - 1;
        } else {
            return Ok(false);
        }
        Ok(previous != (self.first, self.point))
    }

    fn move_page(&mut self, next: bool, edge: bool) -> bool {
        let visible = self.visible_count();
        if visible == 0 {
            return false;
        }
        let previous = (self.first, self.point);
        let last_first = self.count().saturating_sub(8);
        // Page next/previous preserve the cursor row; at the end page,
        // reach its endpoint before allowing a fresh shoulder press to wrap.
        if next {
            if self.first < last_first {
                self.first = (self.first + 8).min(last_first);
            } else if self.point + 1 < visible {
                self.point = visible - 1;
            } else if edge {
                self.first = 0;
                self.point = 0;
            }
        } else if self.first > 0 {
            self.first = self.first.saturating_sub(8);
        } else if self.point > 0 {
            self.point = 0;
        } else if edge {
            self.first = last_first;
            self.point = visible - 1;
        }
        if previous == (self.first, self.point) {
            return false;
        }
        // Paging redraws the whole page immediately, without a spare row or
        // up/down PAF. Long lists then complete through the cursor's scroll
        // end; short lists use the push handler directly and have no scroll
        // owner.
        self.display_first = self.first;
        self.incoming = None;
        self.scrolling = self.count() > 8;
        true
    }
}

/// A battle menu window's FrameIn/FrameOut state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum WindowFrame {
    /// No FrameIn or FrameOut yet.
    #[default]
    Initial,
    /// A FrameIn waits for the window to load and for its sources.
    Waiting,
    In,
    /// Framed out, or restarted.
    Out,
    /// A FrameOut waits for the window to load.
    PendingOut,
}

/// A battle menu window's own start: one Init Run, then Loading Runs until
/// its data is in. The window logic runs only once it has loaded.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum WindowStage {
    Init,
    Loading,
    #[default]
    Loaded,
}

/// The manager's state and mutable PAF cursors are checkpoint-owned. Source
/// descriptor bytes include the camp window data and direction masks.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TacticsWindowManager {
    pub mode: TacticsMode,
    pub sub_mode: Option<TacticsSubMode>,
    pub result: i32,
    pub paused: bool,
    pub shown: bool,
    pub stopped: bool,
    pub framing: bool,
    #[serde(default)]
    pub frame: WindowFrame,
    #[serde(default)]
    pub stage: WindowStage,
    pub selected: i32,
    pub recipient: Option<TacticsCharacterRow>,
    pub marker: Option<TacticsCharacterRow>,
    item_request: bool,
    formation_request: bool,
    shortcuts: [i32; 4],
    direction_masks: [u16; 4],
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    descriptors: Arc<[u8]>,
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    native: Arc<[u8]>,
    menu: Option<MenuWindow>,
    party: Option<MenuWindow>,
    comment: Option<MenuWindow>,
    announce: Option<MenuWindow>,
    info: Option<MenuWindow>,
    closing: Vec<ClosingMenuWindow>,
    last_sync: f32,
    party_ok: [f32; 4],
    party_entry_pending: bool,
    party_selecting: bool,
    party_original_colours: [Option<[u32; 4]>; 4],
    party_icon_pending: [bool; 3],
    party_icons: [Option<MenuWindow>; 3],
    party_gauge_widths: [Option<u16>; 6],
    hit_count: i32,
    hit_counter_eligible: bool,
    hit_counter_count: u8,
    hit_counter: Option<MenuWindow>,
    announce_id: i32,
    announce_kind: u8,
    announce_time: f32,
    formation_time: f32,
    cursor: CampCursor,
    cursor_target: Option<(TacticsPanel, usize)>,
    cursor_window: Option<MenuWindow>,
    cursor_cost: u8,
    #[serde_as(as = "BTreeMap<_, crate::snapshot::SharedBytes>")]
    text: BTreeMap<u16, Arc<[u8]>>,
    can_item: bool,
    can_tactics: bool,
    restricted_item: u32,
    #[serde_as(as = "[_; MAX_TACTICS]")]
    affordable_tactics: [bool; MAX_TACTICS],
    learned_formations: [bool; 15],
    active_formation: i32,
    can_formations: [bool; 15],
    source_party: Vec<TacticsCharacterRow>,
    /// The next item request opens the item list even with orders learned.
    #[serde(default)]
    items_only: bool,
    /// A link chosen outside the quick menu, taken on the next Run.
    #[serde(default)]
    chosen_formation: Option<i32>,
    /// Items used and orders given from the window so far.
    #[serde(default, alias = "items_used")]
    played: u32,
}

impl Default for TacticsWindowManager {
    fn default() -> Self {
        Self {
            mode: TacticsMode::Normal,
            sub_mode: None,
            result: -1,
            paused: false,
            // The base constructor starts show mode at 2, before any FrameIn.
            shown: true,
            stopped: false,
            framing: false,
            frame: WindowFrame::Initial,
            stage: WindowStage::Init,
            selected: -1,
            recipient: None,
            marker: None,
            item_request: false,
            formation_request: false,
            shortcuts: [-1; 4],
            direction_masks: [0; 4],
            descriptors: Arc::from([]),
            native: Arc::from([]),
            menu: None,
            party: None,
            comment: None,
            announce: None,
            info: None,
            closing: Vec::new(),
            last_sync: 1.0,
            party_ok: [0.0; 4],
            party_entry_pending: false,
            party_selecting: false,
            party_original_colours: [None; 4],
            party_icon_pending: [false; 3],
            party_icons: std::array::from_fn(|_| None),
            party_gauge_widths: [None; 6],
            hit_count: 0,
            hit_counter_eligible: false,
            hit_counter_count: 0,
            hit_counter: None,
            announce_id: -1,
            announce_kind: 0,
            announce_time: f32::MAX,
            formation_time: 180.0,
            cursor: CampCursor::default(),
            cursor_target: None,
            cursor_window: None,
            cursor_cost: 0,
            text: BTreeMap::new(),
            can_item: false,
            can_tactics: false,
            restricted_item: 0,
            affordable_tactics: [false; MAX_TACTICS],
            learned_formations: [false; 15],
            active_formation: 0,
            can_formations: [false; 15],
            source_party: Vec::new(),
            items_only: false,
            chosen_formation: None,
            played: 0,
        }
    }
}

impl TacticsWindowManager {
    fn retire(&mut self, slot: MenuSlot) {
        let current = match slot {
            MenuSlot::Menu => &self.menu,
            MenuSlot::Party => &self.party,
            MenuSlot::Comment => &self.comment,
            MenuSlot::Announce => &self.announce,
            MenuSlot::Info => &self.info,
            MenuSlot::HitCounter => &self.hit_counter,
        };
        let Some(current) = current.as_ref() else {
            return;
        };
        let frame = self.window_frame(current);
        let window = match slot {
            MenuSlot::Menu => self.menu.take(),
            MenuSlot::Party => self.party.take(),
            MenuSlot::Comment => self.comment.take(),
            MenuSlot::Announce => self.announce.take(),
            MenuSlot::Info => self.info.take(),
            MenuSlot::HitCounter => self.hit_counter.take(),
        };
        let Some(mut window) = window else {
            return;
        };
        window.cursor_line = None;
        window.arrows = std::array::from_fn(|_| None);
        window.window.stop_all();
        // The exit tests shown, starts the real exit after stopping every old
        // handle, then marks deletion. The window run retains the owner until
        // that exit stops; gameplay pointers are cleared now.
        if self.shown
            && let Some((member, source)) = window.exit.take()
        {
            window.window.play(member, source, self.last_sync);
            self.closing.push(ClosingMenuWindow { window, frame });
        }
    }
    fn retire_menu(&mut self) {
        // Info's Draw state borrows the old list selection, before its pointer
        // is cleared by a sub-mode change or the menu window clear.
        self.retire(MenuSlot::Info);
        self.retire(MenuSlot::Menu);
    }
    pub fn admit_text(&mut self, text: BTreeMap<u16, Arc<[u8]>>) {
        self.text = text;
    }
    pub fn admit_native(&mut self, native: Arc<[u8]>) -> io::Result<()> {
        if native.len() != 0x10a8 {
            return Err(invalid("battle UI data block is not 0x10A8 bytes"));
        }
        self.native = native;
        Ok(())
    }
    pub fn admit_descriptors(&mut self, bytes: Arc<[u8]>) -> io::Result<()> {
        if bytes.len() != 0x118 {
            return Err(invalid("battle window descriptor block is not 0x118 bytes"));
        }
        let mut masks = [0; 4];
        for (i, mask) in masks.iter_mut().enumerate() {
            let offset = 0x108 + i * 4;
            let word = native_word(
                &bytes,
                offset,
                "native direction mask source word is absent",
            )?;
            *mask = u16::try_from(word)
                .map_err(|_| invalid("tactics direction mask exceeds native pad width"))?;
            if mask.count_ones() != 1 || *mask & 0xf0 == 0 {
                return Err(invalid("invalid native formation direction mask"));
            }
        }
        if masks
            .iter()
            .enumerate()
            .any(|(i, mask)| masks[..i].contains(mask))
        {
            return Err(invalid("duplicate formation direction mask"));
        }
        self.direction_masks = masks;
        self.descriptors = bytes;
        Ok(())
    }
    /// Opens the item list as the item request does, without the orders.
    pub fn request_items(&mut self) {
        self.item_request = true;
        self.items_only = true;
    }

    /// Whether an item request waits for the next Run.
    pub fn item_requested(&self) -> bool {
        self.item_request
    }

    /// Items used and orders given from the window so far.
    pub fn played(&self) -> u32 {
        self.played
    }

    /// Takes link `number` on the next Run as a quick-menu pick.
    pub fn choose_formation(&mut self, number: i32) {
        self.chosen_formation = Some(number);
    }

    /// Whether a link chosen outside the quick menu waits for the next Run.
    pub fn formation_chosen(&self) -> bool {
        self.chosen_formation.is_some()
    }

    /// A text member the window was given.
    pub fn text(&self, member: u16) -> Option<Arc<[u8]>> {
        self.text.get(&member).cloned()
    }

    pub fn request(&mut self, message: u32) {
        match message {
            0x3ea => self.item_request = true,
            0x3eb => self.formation_request = true,
            0x3ed => self.retire(MenuSlot::Announce),
            _ => {}
        }
    }
    /// A FrameIn waiting for the window's sources.
    pub fn pending_frame(&self) -> bool {
        self.frame == WindowFrame::Waiting
    }
    /// FrameIn (message 11) opens a closed result at 0. A window already
    /// framed in takes nothing more; otherwise the frame-in waits only for
    /// the battle sources, not for a stopped window.
    pub fn request_frame_in(&mut self) {
        if self.result == -1 {
            self.result = 0;
        }
        self.framing = true;
        if self.frame != WindowFrame::In {
            self.frame = WindowFrame::Waiting;
        }
    }
    /// Frame-in leaves the show mode alone; only Show/Hide change it.
    pub fn frame_in(
        &mut self,
        facts: &TacticsWindowFacts,
        sync: f32,
        host: &mut impl TacticsPresentationHost,
    ) -> io::Result<()> {
        if self.descriptors.len() != 0x118 {
            return Err(invalid("tactics window has no prepared native descriptors"));
        }
        self.result = 0;
        self.last_sync = sync;
        self.framing = true;
        self.frame = WindowFrame::In;
        self.source_party = facts.party.iter().flatten().copied().collect();
        let created_party = self.party.is_none();
        if created_party {
            self.party = Some(MenuWindow::new(
                TacticsPanel::Party,
                facts
                    .party
                    .iter()
                    .flatten()
                    .copied()
                    .filter(|row| row.character != facts.hero_character)
                    .rev()
                    .map(TacticsRow::Character)
                    .collect(),
                0,
                sync,
                host,
            )?);
            let party = self
                .party
                .as_mut()
                .ok_or_else(|| invalid("party window disappeared during update"))?;
            self.party_entry_pending = true;
            self.party_icon_pending = [true; 3];
            self.party_original_colours = [3, 6, 0, 18].map(|index| {
                party
                    .window
                    .primitives()
                    .get(index)
                    .and_then(|primitive| primitive.colours)
            });
            self.party_gauge_widths = [None; 6];
            // Party init unhides only the populated companions. The source
            // layout keeps the sprites' hidden seed.
            for index in 0..party.rows.len() {
                for object in [1, 4, 7, 19] {
                    if let Some(primitive) = party.window.primitive_mut(object - 1 + index) {
                        set_hidden(primitive, false);
                    }
                }
            }
        }
        self.update_party_gauge_widths();
        if created_party {
            // Init explicitly hides the old-HP gauges after Update; HP
            // gauge Update, including during entry, subsequently shows any
            // nonzero value again.
            let party = self
                .party
                .as_mut()
                .ok_or_else(|| invalid("new party window is absent"))?;
            for index in 15..18 {
                if let Some(primitive) = party.window.primitive_mut(index) {
                    set_hidden(primitive, true);
                }
            }
        }
        self.update_hit_counter(facts, sync, host)?;
        Ok(())
    }
    /// Restart (message 10, sent when the camp starts): only the party window
    /// and announce leave. The party's delete removes its three icons and
    /// plays exit 0x48; announce frame-out plays 0x22 and clears its time.
    /// FrameIn (message 11, when the camp ends) recreates the party window.
    /// Restart also drops a FrameIn still waiting for its sources, so no
    /// party window opens during the camp.
    pub fn restart(&mut self) {
        self.party_icons = std::array::from_fn(|_| None);
        self.party_entry_pending = false;
        self.retire(MenuSlot::Party);
        self.retire(MenuSlot::Announce);
        self.announce_time = f32::MAX;
        self.frame = WindowFrame::Out;
    }
    /// FrameOut (message 12). A window already framed out or restarted
    /// takes nothing, and one still loading keeps the FrameOut for its Run;
    /// the return says whether the frame-out ran.
    pub fn frame_out(&mut self) -> bool {
        if self.frame == WindowFrame::Out {
            return false;
        }
        if self.stage != WindowStage::Loaded {
            self.frame = WindowFrame::PendingOut;
            return false;
        }
        self.frame = WindowFrame::Out;
        self.retire_menu();
        self.retire(MenuSlot::Comment);
        self.retire(MenuSlot::Party);
        self.retire(MenuSlot::Announce);
        self.paused = false;
        self.mode = TacticsMode::Normal;
        self.sub_mode = None;
        self.party_icons = std::array::from_fn(|_| None);
        self.party_entry_pending = false;
        self.party_selecting = false;
        self.party_gauge_widths = [None; 6];
        self.retire(MenuSlot::HitCounter);
        self.hit_counter_count = 0;
        self.hit_counter_eligible = false;
        self.hit_count = 0;
        self.cursor_window = None;
        self.cursor = CampCursor::default();
        self.cursor_target = None;
        self.cursor_cost = 0;
        self.result = -1;
        self.framing = false;
        self.item_request = false;
        self.formation_request = false;
        true
    }
    pub fn item_count(&self) -> usize {
        self.menu.as_ref().map_or(0, |menu| menu.rows.len())
    }
    pub fn party_rows(&self) -> Vec<TacticsCharacterRow> {
        self.source_party.clone()
    }
    /// The window run's quit path (any non-BattleLoop state, Camp included)
    /// clears the menu windows every Run: it deletes every child except the
    /// party window, including announce and the hit counter (whose delete
    /// plays exit 0xEC). The counter's latch and previous count are untouched.
    pub fn clear(&mut self, host: &mut impl TacticsPresentationHost) -> io::Result<()> {
        self.set_pause(false, host)?;
        self.retire_menu();
        self.retire(MenuSlot::Comment);
        self.retire(MenuSlot::Announce);
        self.announce_time = f32::MAX;
        self.retire(MenuSlot::HitCounter);
        self.hit_counter_count = 0;
        self.sub_mode = None;
        self.mode = TacticsMode::Normal;
        self.result = 0;
        self.item_request = false;
        self.formation_request = false;
        self.stop_party_selection();
        Ok(())
    }
    fn stop_party_selection(&mut self) {
        if self.party_entry_pending || !self.party_selecting {
            return;
        }
        self.party_selecting = false;
        if let Some(party) = self.party.as_mut() {
            party.window.stop(0xd0);
            for index in 12..15 {
                if let Some(primitive) = party.window.primitive_mut(index) {
                    set_hidden(primitive, true);
                    if let Some(colours) = primitive.colours {
                        primitive.colours = Some([colours[0] & 0x00ff_ffff; 4]);
                    }
                }
            }
        }
    }
    fn play_party_selection(
        &mut self,
        sync: f32,
        host: &mut impl TacticsPresentationHost,
    ) -> io::Result<()> {
        if self.party_selecting {
            return Ok(());
        }
        let Some(party) = self.party.as_mut() else {
            return Ok(());
        };
        if self.recipient.is_some_and(|recipient| {
            !party.rows.iter().any(
                |row| matches!(row, TacticsRow::Character(row) if row.same_identity(recipient)),
            )
        }) {
            return Ok(());
        }
        for (index, row) in party.rows.iter().enumerate() {
            let selected = self.recipient.is_none_or(|recipient| {
                matches!(row, TacticsRow::Character(row) if row.same_identity(recipient))
            });
            if selected {
                set_hidden(
                    party
                        .window
                        .primitive_mut(12 + index)
                        .ok_or_else(|| invalid("party selection lacks authored object"))?,
                    false,
                );
            }
        }
        if !party.window.play(0xd0, host.paf(0xd0)?, sync) {
            return Err(invalid("party selection PAF handle pool exhausted"));
        }
        self.party_selecting = true;
        Ok(())
    }
    fn party_animation_member(&self, offset: usize, index: usize) -> io::Result<u16> {
        let offset = offset + index * 4;
        let word = native_word(
            &self.descriptors,
            offset,
            "party animation has no source descriptor",
        )?;
        u16::try_from(word).map_err(|_| invalid("party animation id exceeds native width"))
    }
    fn update_party(
        &mut self,
        facts: &TacticsWindowFacts,
        sync: f32,
        host: &mut impl TacticsPresentationHost,
    ) -> io::Result<()> {
        let Some(party) = self.party.as_ref() else {
            return Ok(());
        };
        if party.rows.len() > 3 {
            return Err(invalid(
                "native party display has more than three companions",
            ));
        }
        let old_rows = party.rows.clone();
        for (index, old) in old_rows.iter().enumerate() {
            let TacticsRow::Character(old) = old else {
                return Err(invalid("party display contains a non-character row"));
            };
            let row = facts
                .party
                .iter()
                .flatten()
                .copied()
                .find(|row| row.same_identity(*old))
                .unwrap_or(TacticsCharacterRow {
                    actor: None,
                    hp: 0,
                    previous_hp: if old.hp == 0 { old.previous_hp } else { old.hp },
                    enabled: false,
                    ..*old
                });
            if old.ailment != row.ailment || old.actor.is_some() != row.actor.is_some() {
                self.party_icon_pending[index] = true;
            }
            if !self.party_entry_pending {
                let hp_member = self.party_animation_member(0x20, index)?;
                let pinch_member = self.party_animation_member(0x30, index)?;
                let party = self
                    .party
                    .as_mut()
                    .ok_or_else(|| invalid("party window disappeared during update"))?;
                if old.hp != row.hp {
                    party.window.stop(hp_member);
                    if !party.window.play(hp_member, host.paf(hp_member)?, sync) {
                        return Err(invalid("party HP PAF handle pool exhausted"));
                    }
                }
                // These signed words are converted to float before division.
                let pinch =
                    row.hp != 0 && (row.hp as i32 as f32) / (row.hp_max as i32 as f32) < 0.3;
                if pinch {
                    if !party.window.contains(pinch_member)
                        && !party
                            .window
                            .play(pinch_member, host.paf(pinch_member)?, sync)
                    {
                        return Err(invalid("party pinch PAF handle pool exhausted"));
                    }
                } else if party.window.contains(pinch_member) {
                    party.window.stop(pinch_member);
                    // Corner 0's colour, saved at init, is broadcast to all corners.
                    for (colour, object) in self.party_original_colours.iter().zip([
                        3 + index,
                        6 + index,
                        index,
                        18 + index,
                    ]) {
                        if let Some(colour) = colour {
                            party
                                .window
                                .primitive_mut(object)
                                .ok_or_else(|| invalid("party pinch lacks authored object"))?
                                .colours = Some([colour[0]; 4]);
                        }
                    }
                }
            }
            let party = self
                .party
                .as_mut()
                .ok_or_else(|| invalid("party window disappeared during update"))?;
            party.rows[index] = TacticsRow::Character(row);
            set_hidden(
                party
                    .window
                    .primitive_mut(21 + index)
                    .ok_or_else(|| invalid("party absence mark lacks authored object"))?,
                row.actor.is_some(),
            );
        }
        self.update_party_gauge_widths();
        self.update_party_icons(sync, host)
    }
    fn update_party_gauge_widths(&mut self) {
        let Some(party) = self.party.as_mut() else {
            return;
        };
        for (index, row) in party.rows.iter().enumerate().take(3) {
            let TacticsRow::Character(row) = row else {
                continue;
            };
            for (slot, object, value) in [
                (index, 6 + index, row.hp),
                (3 + index, 15 + index, row.previous_hp),
            ] {
                // The gauge captures its first nonzero source width before
                // testing the gauge value, including a zero HP Run.
                if self.party_gauge_widths[slot].is_none_or(|width| width == 0) {
                    self.party_gauge_widths[slot] = party
                        .window
                        .primitives()
                        .get(object)
                        .and_then(|primitive| primitive.size)
                        .map(|size| size[0]);
                }
                if self.party_gauge_widths[slot].is_some_and(|width| width != 0)
                    && let Some(primitive) = party.window.primitive_mut(object)
                {
                    // A nonzero value shows; a zero value hides.
                    set_hidden(primitive, value == 0);
                }
            }
        }
    }
    fn update_hit_counter(
        &mut self,
        facts: &TacticsWindowFacts,
        sync: f32,
        host: &mut impl TacticsPresentationHost,
    ) -> io::Result<()> {
        // The party state update latches a hit until count zero or creation.
        self.hit_counter_eligible |= facts.hit_counter_eligible;
        if facts.hit_count == 0 {
            self.retire(MenuSlot::HitCounter);
            self.hit_counter_count = 0;
            self.hit_counter_eligible = false;
        } else if facts.hit_count > self.hit_count && facts.hit_count >= 2 {
            if let Some(window) = self.hit_counter.as_mut() {
                self.hit_counter_count = facts.hit_count.min(99) as u8;
                window.window.set_source_offset([host.paf_offset(0xee)?, 0]);
                if !window.window.play(0xee, host.paf(0xee)?, sync) {
                    return Err(invalid("hit counter PAF handle pool exhausted"));
                }
            } else if self.hit_counter_eligible {
                self.hit_counter_count = facts.hit_count.min(99) as u8;
                self.hit_counter = Some(MenuWindow::new(
                    TacticsPanel::HitCounter,
                    Vec::new(),
                    0,
                    sync,
                    host,
                )?);
                self.hit_counter_eligible = false;
            }
            if let Some(window) = self.hit_counter.as_mut() {
                for index in [1, 3] {
                    set_hidden(
                        window
                            .window
                            .primitive_mut(index)
                            .ok_or_else(|| invalid("hit counter lacks authored tens object"))?,
                        self.hit_counter_count < 10,
                    );
                }
            }
        }
        self.hit_count = facts.hit_count;
        Ok(())
    }
    fn update_party_icons(
        &mut self,
        sync: f32,
        host: &mut impl TacticsPresentationHost,
    ) -> io::Result<()> {
        let Some(party) = self.party.as_ref() else {
            return Ok(());
        };
        for (index, row) in party.rows.iter().enumerate() {
            let TacticsRow::Character(row) = row else {
                return Err(invalid(
                    "party ailment display contains a non-character row",
                ));
            };
            let row = *row;
            if !self.party_icon_pending[index] {
                continue;
            }
            if matches!(row.ailment, 0 | 10) {
                self.party_icons[index] = None;
                self.party_icon_pending[index] = false;
            } else if !self.party_entry_pending {
                let anchor = party
                    .window
                    .primitives()
                    .get(24 + index)
                    .ok_or_else(|| invalid("party ailment anchor lacks authored object"))?;
                let position = anchor
                    .position
                    .ok_or_else(|| invalid("party ailment anchor has no source position"))?;
                let depth = anchor
                    .depth
                    .ok_or_else(|| invalid("party ailment anchor has no source depth"))?;
                let source = host.paf(0xfa)?;
                let alias = host.paf_offset(0xfa)?;
                let mut window = BattlePafWindow::from_sequence_at_wide(
                    0xfa,
                    source,
                    sync,
                    [position[0].wrapping_add(alias), position[1]],
                    host.wide(),
                );
                window.set_source_offset([alias, 0]);
                for (object, priority) in [(0, depth), (1, depth.wrapping_sub(1))] {
                    window
                        .primitive_mut(object)
                        .ok_or_else(|| invalid("ailment PAF lacks authored object"))?
                        .depth = Some(priority);
                }
                Self::set_ailment_icon(&self.native, &mut window, row.ailment)?;
                if !window.play(0xfc, host.paf(0xfc)?, sync) {
                    return Err(invalid("ailment PAF handle pool exhausted"));
                }
                self.party_icons[index] = Some(MenuWindow {
                    panel: TacticsPanel::Ailment,
                    window,
                    rows: vec![TacticsRow::Character(row)],
                    first: 0,
                    display_first: 0,
                    incoming: None,
                    scrolling: false,
                    point: 0,
                    working: true,
                    result: 0,
                    character_mode: 0,
                    character_target: None,
                    cursor_line: None,
                    line_target: None,
                    arrows: std::array::from_fn(|_| None),
                    exit: None,
                });
                self.party_icon_pending[index] = false;
            }
        }
        Ok(())
    }
    pub(crate) fn set_ailment_icon(
        native: &[u8],
        window: &mut BattlePafWindow,
        ailment: u8,
    ) -> io::Result<()> {
        let icon = ailment_icon(native, ailment)?;
        let primitive = window
            .primitive_mut(1)
            .ok_or_else(|| invalid("ailment PAF lacks icon object"))?;
        set_hidden(primitive, true);
        if let Some((uv, rgb)) = icon {
            primitive.source_uv = Some(uv);
            let alpha = primitive
                .colours
                .map_or(0, |colours| colours[0] & 0xff00_0000);
            primitive.colours = Some([alpha | rgb; 4]);
            set_hidden(primitive, false);
        }
        Ok(())
    }
    fn set_pause(
        &mut self,
        pause: bool,
        host: &mut impl TacticsPresentationHost,
    ) -> io::Result<()> {
        if self.paused != pause {
            host.execute(TacticsWindowCommand::Pause(pause))?;
            self.paused = pause;
            self.result = if pause { 2 } else { 0 };
            if !pause {
                self.show_cursor(false, false)?;
                self.stop_party_selection();
            }
        }
        Ok(())
    }
    fn sound(host: &mut impl TacticsPresentationHost, sound: TacticsSound) -> io::Result<()> {
        host.execute(TacticsWindowCommand::Sound(sound))
    }
    fn open_pause(
        &mut self,
        facts: &TacticsWindowFacts,
        sync: f32,
        host: &mut impl TacticsPresentationHost,
    ) -> io::Result<()> {
        let items_only = std::mem::take(&mut self.items_only);
        if !facts.can_pause {
            return Self::sound(host, TacticsSound::Warning);
        }
        if facts.item_restriction != 0 && (!facts.order_list || items_only) {
            return Ok(());
        }
        self.set_pause(true, host)?;
        host.execute(TacticsWindowCommand::DeleteConversation { paused: true })?;
        self.comment = Some(MenuWindow::new(
            TacticsPanel::Comment,
            Vec::new(),
            0,
            sync,
            host,
        )?);
        self.mode = if facts.order_list && !items_only {
            TacticsMode::Tactics
        } else {
            TacticsMode::Items
        };
        self.sub_mode = None;
        self.retire(MenuSlot::Menu);
        Self::sound(host, TacticsSound::Open)
    }
    fn normal(
        &mut self,
        facts: &TacticsWindowFacts,
        sync: f32,
        host: &mut impl TacticsPresentationHost,
    ) -> io::Result<()> {
        self.result = 0;
        self.retire(MenuSlot::Comment);
        self.sub_mode = None;
        if self.formation_request {
            let learned = facts.learned_formations[1..=10].iter().any(|&value| value);
            if facts.formation_restriction != 3 && facts.analysis_result == -1 && learned {
                self.recipient = None;
                self.marker = None;
                self.selected = -1;
                self.shortcuts = facts.shortcuts;
                self.menu = Some(MenuWindow::new(
                    TacticsPanel::Formation,
                    Vec::new(),
                    0,
                    sync,
                    host,
                )?);
                self.formation_time = 180.0;
                self.mode = TacticsMode::Formation;
                self.result = 1;
                host.execute(TacticsWindowCommand::DeleteConversation { paused: false })?;
                Self::sound(host, TacticsSound::Ok)?;
            }
        } else if self.item_request {
            self.open_pause(facts, sync, host)?;
        } else if let Some(number) = self.chosen_formation.take() {
            self.pick_formation(number, facts, sync, host)?;
        }
        Ok(())
    }
    fn formation(
        &mut self,
        facts: &TacticsWindowFacts,
        pressed: u16,
        sync: f32,
        host: &mut impl TacticsPresentationHost,
    ) -> io::Result<()> {
        self.result = 1;
        if self.formation_time != f32::MAX {
            self.formation_time -= sync;
            if self.formation_time <= 0.0 {
                self.retire(MenuSlot::Menu);
                self.mode = TacticsMode::Normal;
                self.result = 0;
            }
        }
        if self.mode == TacticsMode::Formation
            && let Some(slot) = self
                .direction_masks
                .iter()
                .position(|mask| pressed & mask != 0)
        {
            self.pick_formation(self.shortcuts[slot], facts, sync, host)?;
        }
        // Source processes the item request even when QuickMenu just closed.
        if self.item_request {
            self.open_pause(facts, sync, host)?;
        }
        Ok(())
    }
    fn pick_formation(
        &mut self,
        mut number: i32,
        facts: &TacticsWindowFacts,
        sync: f32,
        host: &mut impl TacticsPresentationHost,
    ) -> io::Result<()> {
        {
            if number == facts.active_formation {
                number = 0;
            }
            if !(0..15).contains(&number) || !facts.can_formations[number as usize] {
                Self::sound(host, TacticsSound::Warning)?;
                self.formation_time = 180.0;
            } else if number != 0 && !facts.learned_formations[number as usize] {
                Self::sound(host, TacticsSound::Warning)?;
                self.retire(MenuSlot::Menu);
                self.mode = TacticsMode::Normal;
                self.result = 0;
            } else if let Some(leader) = facts.hero.filter(|_| facts.hero_live) {
                host.execute(TacticsWindowCommand::Formation { leader, number })?;
                Self::sound(host, TacticsSound::Ok)?;
                self.retire(MenuSlot::Menu);
                self.mode = TacticsMode::Normal;
                self.result = 0;
                if number != 0 {
                    self.retire(MenuSlot::Announce);
                    self.show_announce(number, 3, f32::MAX, sync, host)?;
                }
            }
        }
        Ok(())
    }
    fn show_announce(
        &mut self,
        id: i32,
        kind: u8,
        time: f32,
        sync: f32,
        host: &mut impl TacticsPresentationHost,
    ) -> io::Result<()> {
        self.announce_id = id;
        self.announce_kind = kind;
        self.announce_time = time;
        if self.announce.is_none() {
            self.announce = Some(MenuWindow::new(
                TacticsPanel::Announce,
                Vec::new(),
                0,
                sync,
                host,
            )?);
        }
        Ok(())
    }
    fn change_sub(&mut self, mode: TacticsSubMode) {
        self.retire_menu();
        self.sub_mode = Some(mode);
    }
    fn build_sub(
        &mut self,
        mode: TacticsSubMode,
        facts: &TacticsWindowFacts,
        sync: f32,
        host: &mut impl TacticsPresentationHost,
    ) -> io::Result<()> {
        // The pause-item/pause-tactics modes allocate this window once. Its
        // authored layout is kept when unpausing hides both parts.
        if self.cursor_window.is_none() {
            self.cursor_window = Some(MenuWindow::new(
                TacticsPanel::Cursor,
                Vec::new(),
                0,
                sync,
                host,
            )?);
            self.show_cursor(false, true)?;
        }
        let (panel, rows, character_mode) = match mode {
            TacticsSubMode::ItemList => (
                TacticsPanel::Items,
                facts.items.iter().copied().map(TacticsRow::Item).collect(),
                0,
            ),
            TacticsSubMode::TacticsList => {
                let range = if self.recipient.is_none() {
                    9..=30
                } else {
                    1..=8
                };
                (
                    TacticsPanel::Tactics,
                    range
                        .filter(|&id| facts.unlocked_tactics[id])
                        .map(|id| TacticsRow::Tactic(id as u8))
                        .collect(),
                    0,
                )
            }
            TacticsSubMode::Recipient
            | TacticsSubMode::ItemMarker
            | TacticsSubMode::TacticsMarker => {
                let character_mode = match mode {
                    TacticsSubMode::Recipient => 3,
                    TacticsSubMode::TacticsMarker => 4,
                    _ => {
                        let item = self.selected_item(facts)?;
                        if item.special_effect == 0x7c { 2 } else { 1 }
                    }
                };
                let mut rows: Vec<_> = facts
                    .party
                    .iter()
                    .flatten()
                    .copied()
                    .filter(|row| {
                        character_mode != 3
                            || (facts.hero_leader && row.character != facts.hero_character)
                    })
                    .filter(|row| {
                        character_mode != 4
                            || self.selected != 3
                            || self
                                .recipient
                                .is_none_or(|recipient| !recipient.same_identity(*row))
                    })
                    .map(TacticsRow::Character)
                    .collect();
                if character_mode == 3 {
                    rows.push(TacticsRow::Team);
                } else if character_mode == 1
                    && let Some(target) = facts.hero_target
                {
                    rows.push(TacticsRow::Character(target));
                }
                (TacticsPanel::Characters, rows, character_mode)
            }
        };
        let mut window = MenuWindow::new(panel, rows, character_mode, sync, host)?;
        if character_mode == 1 && facts.hero_target.is_some() {
            // The appended target's row is kept; init captures object
            // 13's colour after layout/entry sampling.
            let colour = window
                .window
                .primitives()
                .get(12)
                .and_then(|primitive| primitive.colours)
                .ok_or_else(|| invalid("character list lacks target colour object13"))?[0];
            window.character_target = Some((window.rows.len() - 1, colour));
        }
        self.info = match mode {
            TacticsSubMode::ItemList => Some(MenuWindow::new(
                TacticsPanel::ItemInfo,
                Vec::new(),
                0,
                sync,
                host,
            )?),
            TacticsSubMode::TacticsList => Some(MenuWindow::new(
                TacticsPanel::TacticsInfo,
                Vec::new(),
                0,
                sync,
                host,
            )?),
            _ => None,
        };
        if mode == TacticsSubMode::Recipient {
            self.recipient = None;
            self.marker = None;
            self.selected = -1;
        }
        if mode == TacticsSubMode::ItemList {
            let index = facts
                .items
                .iter()
                .position(|row| row.number == facts.last_item)
                .unwrap_or(0);
            window.first = index.saturating_sub(7);
            window.display_first = window.first;
            window.point = index - window.first;
            self.retire(MenuSlot::Announce);
        } else if mode == TacticsSubMode::TacticsList {
            self.retire(MenuSlot::Announce);
        } else if mode == TacticsSubMode::ItemMarker {
            let item = self.selected_item(facts)?;
            if matches!(item.use_style, 3 | 5) && facts.hero_target.is_some() && character_mode == 1
            {
                window.point = window.rows.len() - 1;
            }
            self.show_announce(self.selected, 1, f32::MAX, sync, host)?;
        }
        self.menu = Some(window);
        self.show_cursor(mode == TacticsSubMode::TacticsList, true)?;
        Ok(())
    }
    fn show_cursor(&mut self, arrow: bool, box_visible: bool) -> io::Result<()> {
        let Some(cursor) = self.cursor_window.as_mut() else {
            return Ok(());
        };
        // ShowCursor's masks select authored objects 1 (arrow) and 5 (box).
        // Update clears both numeric objects and the cost symbol with arrow.
        for (index, shown) in [
            (0, arrow),
            (1, arrow),
            (2, arrow),
            (3, arrow),
            (4, box_visible),
        ] {
            let primitive = cursor
                .window
                .primitive_mut(index)
                .ok_or_else(|| invalid("native tactics cursor lacks an authored object"))?;
            set_hidden(primitive, !shown);
        }
        Ok(())
    }
    fn update_formation_icons(&mut self) -> io::Result<()> {
        let Some(menu) = self
            .menu
            .as_mut()
            .filter(|menu| menu.panel == TacticsPanel::Formation)
        else {
            return Ok(());
        };
        for slot in 0..4 {
            let id = self.shortcuts[slot];
            let wanted = if id == self.active_formation { 0 } else { id };
            let allowed = usize::try_from(wanted)
                .ok()
                .and_then(|id| self.can_formations.get(id))
                .copied()
                .unwrap_or(false);
            let offset = 0xe8 + slot * 4; // The shortcut object IDs.
            let object = native_word(
                &self.descriptors,
                offset,
                "native formation icon source word is absent",
            )?;
            let primitive = usize::try_from(object)
                .ok()
                .and_then(|object| object.checked_sub(1))
                .and_then(|index| menu.window.primitive_mut(index))
                .ok_or_else(|| invalid("native formation icon object is absent"))?;
            set_hidden(primitive, id == -1 || allowed);
        }
        Ok(())
    }
    fn selected_item(&self, facts: &TacticsWindowFacts) -> io::Result<TacticsItemRow> {
        facts
            .items
            .iter()
            .find(|row| i32::from(row.number) == self.selected)
            .copied()
            .ok_or_else(|| invalid("selected tactics item is absent from native inventory"))
    }
    fn play_selected(
        &mut self,
        item: bool,
        facts: &TacticsWindowFacts,
        sync: f32,
        host: &mut impl TacticsPresentationHost,
    ) -> io::Result<()> {
        self.set_pause(false, host)?;
        if let Some(user) = facts.hero.filter(|_| facts.hero_live) {
            if item {
                host.execute(TacticsWindowCommand::Item {
                    user,
                    item: self.selected_item(facts)?,
                    marker: self.marker,
                })?;
            } else {
                let number = u8::try_from(self.selected)
                    .map_err(|_| invalid("selected tactic id exceeds native width"))?;
                host.execute(TacticsWindowCommand::Tactic {
                    sender: user,
                    number,
                    recipient: self.recipient,
                    marker: self.marker,
                })?;
            }
            self.played = self.played.wrapping_add(1);
        }
        self.show_announce(self.selected, if item { 1 } else { 2 }, 180.0, sync, host)?;
        if !item {
            self.recipient = None;
            self.marker = None;
            self.selected = -1;
        }
        self.retire_menu();
        self.mode = TacticsMode::Normal;
        self.sub_mode = None;
        Ok(())
    }
    fn pause_sub(
        &mut self,
        facts: &TacticsWindowFacts,
        pressed: u16,
        sync: f32,
        host: &mut impl TacticsPresentationHost,
    ) -> io::Result<()> {
        let mode = *self
            .sub_mode
            .get_or_insert(if self.mode == TacticsMode::Items {
                TacticsSubMode::ItemList
            } else {
                TacticsSubMode::Recipient
            });
        if self.menu.is_none() {
            self.build_sub(mode, facts, sync, host)?;
        }
        if pressed & pad::L1 != 0
            && matches!(mode, TacticsSubMode::ItemList | TacticsSubMode::Recipient)
        {
            if mode == TacticsSubMode::Recipient && facts.item_restriction == 0 {
                self.mode = TacticsMode::Items;
                self.change_sub(TacticsSubMode::ItemList);
            } else {
                self.set_pause(false, host)?;
                self.mode = TacticsMode::Normal;
                self.retire_menu();
                self.sub_mode = None;
            }
            self.retire(MenuSlot::Announce);
            Self::sound(host, TacticsSound::Open)?;
            return Ok(());
        }
        let Some(window) = self.menu.as_ref().filter(|window| !window.working) else {
            return Ok(());
        };
        let accepted = window.result == 2;
        match mode {
            TacticsSubMode::ItemList => {
                if accepted {
                    if self.selected_item(facts)?.use_style == 4 {
                        self.play_selected(true, facts, sync, host)?;
                    } else {
                        self.change_sub(TacticsSubMode::ItemMarker);
                    }
                } else if facts.order_list {
                    self.mode = TacticsMode::Tactics;
                    self.change_sub(TacticsSubMode::Recipient);
                    Self::sound(host, TacticsSound::Open)?;
                } else {
                    self.set_pause(false, host)?;
                    self.mode = TacticsMode::Normal;
                    self.sub_mode = None;
                    self.retire_menu();
                    Self::sound(host, TacticsSound::Cancel)?;
                }
            }
            TacticsSubMode::ItemMarker => {
                if accepted {
                    self.play_selected(true, facts, sync, host)?;
                } else {
                    self.change_sub(TacticsSubMode::ItemList);
                    self.retire(MenuSlot::Announce);
                }
            }
            TacticsSubMode::Recipient => {
                if accepted {
                    self.play_party_selection(sync, host)?;
                    self.change_sub(TacticsSubMode::TacticsList);
                } else {
                    self.set_pause(false, host)?;
                    self.mode = TacticsMode::Normal;
                    self.sub_mode = None;
                    self.retire_menu();
                }
            }
            TacticsSubMode::TacticsList => {
                if accepted {
                    let meta = facts
                        .tactics
                        .get(self.selected as usize)
                        .and_then(|meta| *meta)
                        .ok_or_else(|| invalid("selected tactic has no authored APT metadata"))?;
                    self.show_announce(self.selected, 2, f32::MAX, sync, host)?;
                    if matches!(meta.value_12, 1 | 2) {
                        self.change_sub(TacticsSubMode::TacticsMarker);
                    } else {
                        self.play_selected(false, facts, sync, host)?;
                    }
                } else {
                    self.stop_party_selection();
                    self.change_sub(TacticsSubMode::Recipient);
                }
            }
            TacticsSubMode::TacticsMarker => {
                if accepted {
                    self.play_selected(false, facts, sync, host)?;
                } else {
                    self.change_sub(TacticsSubMode::TacticsList);
                }
            }
        }
        Ok(())
    }
    fn window_input(
        &mut self,
        facts: &TacticsWindowFacts,
        pressed: u16,
        repeated: u16,
        sync: f32,
        host: &mut impl TacticsPresentationHost,
    ) -> io::Result<()> {
        let Some(mut menu) = self.menu.take() else {
            return Ok(());
        };
        // The camp cursor advances a moving cursor and skips input, even on
        // the Run that finishes its six-frame movement.
        if menu.panel == TacticsPanel::Formation || self.cursor.moving() {
            self.menu = Some(menu);
            return Ok(());
        }
        if menu.finish_scroll(sync, host)? {
            self.menu = Some(menu);
            return Ok(());
        }
        menu.update_arrows(sync, host)?;
        // The cursor's pad update suppresses directions in a decision Run.
        let directions = if pressed & 0xff0f != 0 {
            0
        } else {
            repeated & 0xf0
        };
        if menu.working && !menu.busy() {
            if pressed & pad::confirm_button() != 0 {
                let row = menu.selected().cloned();
                let allowed = match row {
                    Some(TacticsRow::Item(item)) => {
                        facts.can_item
                            && (facts.restricted_item == 0
                                || facts.restricted_item == u32::from(item.number))
                    }
                    Some(TacticsRow::Tactic(id)) => facts.affordable_tactics[usize::from(id)],
                    Some(TacticsRow::Team) => {
                        facts.can_tactics
                            && facts.unlocked_tactics[9..=30].iter().any(|&value| value)
                    }
                    Some(TacticsRow::Character(row)) => {
                        if menu.character_mode == 2 {
                            row.actor.is_none()
                        } else {
                            row.enabled && (menu.character_mode < 3 || facts.can_tactics)
                        }
                    }
                    None => false,
                };
                if allowed && let Some(row) = row {
                    match row {
                        TacticsRow::Item(item) => {
                            self.selected = i32::from(item.number);
                            host.execute(TacticsWindowCommand::SelectItem(item.number))?;
                        }
                        TacticsRow::Tactic(id) => self.selected = i32::from(id),
                        TacticsRow::Team => self.recipient = None,
                        TacticsRow::Character(row) => {
                            if menu.character_mode == 3 {
                                self.recipient = Some(row)
                            } else {
                                self.marker = Some(row)
                            }
                        }
                    }
                    menu.close(2);
                    Self::sound(host, TacticsSound::Ok)?;
                } else {
                    Self::sound(host, TacticsSound::Warning)?;
                    // The push handler returns after its warning without
                    // stopping work. A bound list (>8 rows) then still pages
                    // from the camp cursor in this Run; a fitting one returned
                    // before its fits guard.
                    let pages = repeated & (pad::L2 | pad::R2);
                    if matches!(menu.panel, TacticsPanel::Items | TacticsPanel::Tactics)
                        && menu.count() > 8
                        && pages != 0
                    {
                        let next = pages & pad::L2 == 0;
                        if menu
                            .move_page(next, pressed & (if next { pad::R2 } else { pad::L2 }) != 0)
                        {
                            Self::sound(host, TacticsSound::Cursor)?;
                        }
                    }
                }
            } else if pressed & pad::cancel_button() != 0 {
                menu.close(1);
                if menu.panel != TacticsPanel::Items {
                    Self::sound(host, TacticsSound::Cancel)?;
                }
            } else {
                // The push handler takes fresh shoulders for short lists.
                // For >8 rows, the camp cursor dispatches repeated shoulders
                // through the bound scroll owner.
                let pages = if matches!(menu.panel, TacticsPanel::Items | TacticsPanel::Tactics) {
                    (if menu.count() > 8 { repeated } else { pressed }) & (pad::L2 | pad::R2)
                } else {
                    0
                };
                let vertical = directions & (pad::UP | pad::DOWN);
                let down = vertical & pad::UP == 0;
                let at_scroll_edge = menu.count() > 8
                    && ((vertical & pad::UP != 0 && menu.point == 0)
                        || (vertical & pad::DOWN != 0 && menu.point + 1 == menu.visible_count()));
                let moved = if pages != 0 && !at_scroll_edge {
                    let next = pages & pad::L2 == 0;
                    menu.move_page(next, pressed & (if next { pad::R2 } else { pad::L2 }) != 0)
                } else if vertical != 0 {
                    menu.move_direction(
                        down,
                        pressed & (if down { pad::DOWN } else { pad::UP }) != 0,
                        sync,
                        host,
                    )?
                } else {
                    false
                };
                if moved {
                    Self::sound(host, TacticsSound::Cursor)?;
                }
            }
        }
        self.menu = Some(menu);
        Ok(())
    }
    pub fn run(
        &mut self,
        facts: &TacticsWindowFacts,
        pressed: u16,
        repeated: u16,
        sync: f32,
        host: &mut impl TacticsPresentationHost,
    ) -> io::Result<()> {
        if !sync.is_finite() || sync < 0.0 || facts.items.len() > MAX_ITEMS {
            return Err(invalid("invalid tactics window Run facts"));
        }
        self.last_sync = sync;
        self.closing.retain(|closing| !closing.window.window.idle());
        if self.stopped {
            return Ok(());
        }
        if !self.framing {
            // The window run dispatches its mode without any FrameIn, so the
            // normal mode publishes result 0 after Start's loading and again
            // on the Run after frame-out stored -1.
            if self.mode == TacticsMode::Normal {
                self.result = 0;
            }
            return Ok(());
        }
        if facts.quit {
            self.clear(host)?;
            return Ok(());
        }
        self.can_item = facts.can_item;
        self.can_tactics = facts.can_tactics;
        self.restricted_item = facts.restricted_item;
        self.affordable_tactics = facts.affordable_tactics;
        self.learned_formations = facts.learned_formations;
        self.active_formation = facts.active_formation;
        self.can_formations = facts.can_formations;
        self.source_party = facts.party.iter().flatten().copied().collect();
        self.update_party(facts, sync, host)?;
        self.update_hit_counter(facts, sync, host)?;
        if self.announce_kind == 3 && facts.active_formation == 0 {
            self.retire(MenuSlot::Announce);
        }
        match self.mode {
            TacticsMode::Normal => self.normal(facts, sync, host)?,
            TacticsMode::Formation => self.formation(facts, pressed, sync, host)?,
            TacticsMode::Items | TacticsMode::Tactics => {
                self.pause_sub(facts, pressed, sync, host)?
            }
        }
        self.item_request = false;
        self.formation_request = false;
        self.window_input(facts, pressed, repeated, sync, host)?;
        self.update_formation_icons()?;
        for (index, timer) in self.party_ok.iter_mut().enumerate() {
            if *timer != f32::MAX {
                if *timer <= 0.0
                    && let Some(party) = self.party.as_mut()
                    && let Some(primitive) = party.window.primitive_mut(9 + index)
                {
                    set_hidden(primitive, true);
                    *timer = f32::MAX;
                }
                *timer -= sync;
            }
        }
        // Child Run checks its entry handle after the manager's update/mode
        // dispatch. Finishing entry triggers Update, not a deferred HP replay.
        if self.party_entry_pending
            && self
                .party
                .as_ref()
                .is_some_and(|party| !party.window.contains(0x46))
        {
            self.party_entry_pending = false;
            self.update_party_gauge_widths();
            self.update_party_icons(sync, host)?;
        }
        if self.announce_time != f32::MAX && self.announce.is_some() {
            self.announce_time -= sync;
            if self.announce_time <= 0.0 {
                self.retire(MenuSlot::Announce);
            }
        }
        let target = self
            .menu
            .as_ref()
            .filter(|menu| menu.working && menu.panel != TacticsPanel::Formation)
            .and_then(|menu| {
                menu.cursor_object()
                    .and_then(|p| {
                        super::super::world::camp_cursor_layout::CursorObject::from_primitive(
                            p, [0; 2],
                        )
                    })
                    .map(|p| ((menu.panel, menu.cursor_object_number()), p.float_target()))
            });
        let scrolling = self.menu.as_ref().is_some_and(|menu| menu.scrolling);
        // A one-row scroll holds the cursor still while its row objects move.
        // Page jumps can instead move it to an endpoint before settling.
        let moving_rows = self
            .menu
            .as_ref()
            .is_some_and(|menu| menu.incoming.is_some());
        let previous = self.cursor_target;
        self.cursor_target = target.map(|(key, _)| key);
        self.cursor.run_scrolling(
            target.map(|((panel, object), point)| (((panel as u32) << 16) | object as u32, point)),
            sync,
            moving_rows,
        );
        if let Some(menu) = self.menu.as_mut() {
            menu.update_cursor_line(
                previous == self.cursor_target && !self.cursor.moving() && !scrolling,
                sync,
                host,
            )?;
        }
        if let Some(TacticsRow::Tactic(id)) = self.menu.as_ref().and_then(MenuWindow::selected) {
            self.cursor_cost = facts.tactics[usize::from(*id)]
                .ok_or_else(|| invalid("selected tactic has no prepared native attack set"))?
                .cost;
        }
        if let Some(position) = self.cursor.draw_position()
            && let Some(cursor) = self.cursor_window.as_mut()
        {
            // The battle cursor's position write puts the same low halfwords
            // in every authored object, then retains the float controller value.
            for index in 0..5 {
                cursor
                    .window
                    .primitive_mut(index)
                    .ok_or_else(|| invalid("native tactics cursor lacks an authored object"))?
                    .position = Some(position);
            }
        }
        Ok(())
    }
    pub fn primitive_frames(&self) -> Vec<BattlePrimitiveFrame> {
        [
            &self.party,
            &self.comment,
            &self.menu,
            &self.announce,
            &self.info,
            &self.cursor_window,
            &self.hit_counter,
        ]
        .into_iter()
        .flatten()
        .chain(self.party_icons.iter().flatten())
        .chain(self.closing.iter().map(|closing| &closing.window))
        .flat_map(|window| {
            std::iter::once(BattlePrimitiveFrame {
                pose: Arc::new(static_pose(window.panel, window.window.pose())),
                visible: self.shown,
                world_anchored: false,
            })
            .chain(
                window
                    .cursor_line
                    .iter()
                    .chain(window.arrows.iter().flatten())
                    .map(|aux| BattlePrimitiveFrame {
                        pose: Arc::new(aux.pose()),
                        visible: self.shown,
                        world_anchored: false,
                    }),
            )
        })
        .collect()
    }
    fn window_frame(&self, window: &MenuWindow) -> TacticsMenuFrame {
        let mut frame = TacticsMenuFrame {
            panel: window.panel,
            pose: Arc::new(window.window.pose()),
            rows: window.rows.clone(),
            first_row: window.display_first,
            incoming_row: window.incoming,
            selected_row: window.absolute(),
            cursor_position: (window.panel != TacticsPanel::Party)
                .then(|| self.cursor.draw_position())
                .flatten(),
            cursor_cost: self.cursor_cost,
            hit_count: self.hit_counter_count,
            party_gauge_widths: self.party_gauge_widths,
            character_mode: window.character_mode,
            character_target: window.character_target,
            shortcuts: self.shortcuts,
            descriptors: self.descriptors.clone(),
            native: self.native.clone(),
            announce_id: self.announce_id,
            announce_kind: self.announce_kind,
            selected_item: self.menu.as_ref().and_then(|menu| match menu.selected() {
                Some(TacticsRow::Item(item)) => Some(*item),
                _ => None,
            }),
            selected_tactic: self.menu.as_ref().and_then(|menu| match menu.selected() {
                Some(TacticsRow::Tactic(id)) => Some(*id),
                _ => None,
            }),
            text: self.text.clone(),
            can_item: self.can_item,
            can_tactics: self.can_tactics,
            restricted_item: self.restricted_item,
            affordable_tactics: self.affordable_tactics,
            learned_formations: self.learned_formations,
            active_formation: self.active_formation,
            can_formations: self.can_formations,
            prompt_packet: match self.sub_mode {
                Some(TacticsSubMode::Recipient) => 5,
                Some(TacticsSubMode::ItemMarker | TacticsSubMode::TacticsMarker) => 6,
                _ => 0,
            },
            analysis: None,
        };
        frame.pose = Arc::new(frame.rendered_pose(window.window.pose()));
        frame
    }
    pub fn menu_frames(&self) -> Vec<TacticsMenuFrame> {
        if !self.shown {
            return Vec::new();
        }
        let mut frames: Vec<_> = [
            &self.party,
            &self.comment,
            &self.menu,
            &self.announce,
            &self.info,
            &self.cursor_window,
            &self.hit_counter,
        ]
        .into_iter()
        .flatten()
        .chain(self.party_icons.iter().flatten())
        .map(|window| self.window_frame(window))
        .collect();
        frames.extend(self.closing.iter().map(|closing| {
            let mut frame = closing.frame.clone();
            frame.pose = Arc::new(frame.rendered_pose(closing.window.window.pose()));
            frame.cursor_position = None;
            frame
        }));
        frames
    }
    /// Primitive animation is a separate global stage, preceding window bodies.
    pub fn run_primitives(&mut self, sync: f32) {
        for window in [
            &mut self.party,
            &mut self.comment,
            &mut self.menu,
            &mut self.announce,
            &mut self.info,
            &mut self.cursor_window,
            &mut self.hit_counter,
        ]
        .into_iter()
        .flatten()
        .chain(self.party_icons.iter_mut().flatten())
        .chain(self.closing.iter_mut().map(|closing| &mut closing.window))
        {
            window.run_primitives(sync);
        }
    }
    pub fn tactics_ok(&mut self, character: u16, instance: u16) {
        if let Some(party)=self.party.as_mut() && let Some(index)=party.rows.iter().position(|row|matches!(row,TacticsRow::Character(row) if row.character==character&&row.instance==instance)) && index<4 {
            self.party_ok[index]=300.0;
            if let Some(primitive)=party.window.primitive_mut(9+index) {set_hidden(primitive, false);}
        }
    }
    pub fn retained_bytes(&self) -> usize {
        self.descriptors.len()
            + self.native.len()
            + self.closing.capacity() * size_of::<ClosingMenuWindow>()
            + self
                .closing
                .iter()
                .map(|closing| closing.window.retained_bytes() + closing.frame.retained_bytes())
                .sum::<usize>()
            + self.source_party.capacity() * size_of::<TacticsCharacterRow>()
            + self.text.values().map(|bytes| bytes.len()).sum::<usize>()
            + [
                &self.party,
                &self.comment,
                &self.menu,
                &self.announce,
                &self.info,
                &self.cursor_window,
                &self.hit_counter,
            ]
            .into_iter()
            .flatten()
            .chain(self.party_icons.iter().flatten())
            .map(MenuWindow::retained_bytes)
            .sum::<usize>()
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for value in [
            self.mode as u32,
            self.sub_mode.map_or(u32::MAX, |mode| mode as u32),
            self.result as u32,
            u32::from(self.paused),
            u32::from(self.shown),
            u32::from(self.stopped),
            u32::from(self.framing),
            self.frame as u32,
            self.stage as u32,
            self.selected as u32,
            u32::from(self.item_request),
            u32::from(self.formation_request),
            u32::from(self.items_only),
            self.chosen_formation
                .map_or(u32::MAX, |number| number as u32),
            self.played,
            self.formation_time.to_bits(),
            self.last_sync.to_bits(),
            self.announce_time.to_bits(),
            self.announce_id as u32,
            u32::from(self.announce_kind),
            u32::from(self.cursor_cost),
            u32::from(self.party_entry_pending),
            u32::from(self.party_selecting),
            self.hit_count as u32,
            u32::from(self.hit_counter_eligible),
            u32::from(self.hit_counter_count),
        ] {
            fold(value);
        }
        fold(self.closing.len() as u32);
        for closing in &self.closing {
            closing.window.window.fold_digest(fold);
            closing.frame.fold_digest(fold);
        }
        fold(u32::from(self.can_item));
        fold(u32::from(self.can_tactics));
        fold(self.restricted_item);
        fold(self.active_formation as u32);
        for value in self.can_formations {
            fold(u32::from(value));
        }
        fold(self.native.len() as u32);
        fold_bytes(&self.native, fold);
        fold(self.source_party.len() as u32);
        for row in &self.source_party {
            fold_character(*row, fold);
        }
        for value in self.affordable_tactics {
            fold(u32::from(value));
        }
        for value in self.learned_formations {
            fold(u32::from(value));
        }
        fold(self.text.len() as u32);
        for (member, bytes) in &self.text {
            fold(u32::from(*member));
            fold(bytes.len() as u32);
            fold_bytes(bytes, fold);
        }
        for value in self.shortcuts {
            fold(value as u32);
        }
        for value in self.direction_masks {
            fold(u32::from(value));
        }
        for row in [self.recipient, self.marker] {
            fold(u32::from(row.is_some()));
            if let Some(row) = row {
                fold_character(row, fold);
            }
        }
        fold(self.descriptors.len() as u32);
        for bytes in self.descriptors.as_chunks::<4>().0 {
            fold(u32::from_le_bytes(*bytes));
        }
        for timer in self.party_ok {
            fold(timer.to_bits());
        }
        for width in self.party_gauge_widths {
            fold(width.map_or(u32::MAX, u32::from));
        }
        for pending in self.party_icon_pending {
            fold(u32::from(pending));
        }
        for colours in self.party_original_colours {
            fold(u32::from(colours.is_some()));
            if let Some(colours) = colours {
                for colour in colours {
                    fold(colour);
                }
            }
        }
        for window in [
            &self.party,
            &self.comment,
            &self.menu,
            &self.announce,
            &self.info,
            &self.cursor_window,
            &self.hit_counter,
        ]
        .iter()
        .copied()
        .chain(self.party_icons.iter())
        {
            fold(u32::from(window.is_some()));
            if let Some(window) = window {
                for value in [
                    window.panel as u32,
                    window.first as u32,
                    window.display_first as u32,
                    window.incoming.map_or(u32::MAX, |row| row as u32),
                    u32::from(window.scrolling),
                    window.point as u32,
                    u32::from(window.working),
                    window.result as u32,
                    u32::from(window.character_mode),
                    window
                        .character_target
                        .map_or(u32::MAX, |(row, _)| row as u32),
                    window.character_target.map_or(0, |(_, colour)| colour),
                ] {
                    fold(value);
                }
                window.window.fold_digest(fold);
                fold(u32::from(window.exit.is_some()));
                if let Some((member, source)) = &window.exit {
                    fold(u32::from(*member));
                    super::window_frame::fold_pose(source, fold);
                }
                fold(window.line_target.map_or(u32::MAX, |object| object as u32));
                for aux in std::iter::once(&window.cursor_line).chain(window.arrows.iter()) {
                    fold(u32::from(aux.is_some()));
                    if let Some(aux) = aux {
                        aux.fold_digest(fold);
                    }
                }
                fold(window.rows.len() as u32);
                for row in &window.rows {
                    match row {
                        TacticsRow::Item(row) => {
                            fold(0);
                            for value in [
                                u32::from(row.number),
                                u32::from(row.count),
                                u32::from(row.flags),
                                u32::from(row.use_style),
                                u32::from(row.special_effect),
                            ] {
                                fold(value);
                            }
                        }
                        TacticsRow::Tactic(id) => {
                            fold(1);
                            fold(u32::from(*id));
                        }
                        TacticsRow::Character(row) => {
                            fold(2);
                            fold_character(*row, fold);
                        }
                        TacticsRow::Team => fold(3),
                    }
                }
            }
        }
        self.cursor.fold_digest(fold);
        fold(u32::from(self.cursor_target.is_some()));
        if let Some((panel, object)) = self.cursor_target {
            fold(panel as u32);
            fold(object as u32);
        }
    }
}

fn fold_character(row: TacticsCharacterRow, fold: &mut impl FnMut(u32)) {
    for value in [
        u32::from(row.character),
        u32::from(row.instance),
        row.hp,
        row.previous_hp,
        row.hp_max,
        u32::from(row.ailment),
        u32::from(row.enabled),
        u32::from(row.name_variant),
    ] {
        fold(value);
    }
    fold(u32::from(row.actor.is_some()));
    if let Some(actor) = row.actor {
        fold(u32::from(actor.index));
        fold(actor.generation);
    }
    for glyph in row.name {
        fold(u32::from(glyph));
    }
}

// The window class descriptors replace these objects with font, number, gauge
// or face helpers. Their authored pool remains in the dynamic frame so those
// helpers still inherit its current position/scale/colour/visibility.
fn set_hidden(primitive: &mut Primitive, hidden: bool) {
    primitive.masked_word =
        (primitive.attribute(0) & !0x8000_0000) | if hidden { 0x8000_0000 } else { 0 };
    primitive.masked_word_written = true;
    primitive.attribute_mask |= 0x8000_0000;
}

fn static_pose(panel: TacticsPanel, pose: Paf) -> Paf {
    let mut pool = pose.evaluate(0.0, [0; 2]);
    for (index, primitive) in pool.primitives.iter_mut().enumerate() {
        let object = index + 1;
        let dynamic = match panel {
            TacticsPanel::Party => matches!(object, 7..=9 | 16..=21),
            TacticsPanel::Formation => matches!(object, 5..=8),
            TacticsPanel::Items => matches!(object, 2..=10 | 20..=29),
            TacticsPanel::Tactics => matches!(object, 2..=10 | 20),
            TacticsPanel::Characters => matches!(object, 2 | 9..=13),
            TacticsPanel::Comment => false,
            TacticsPanel::Announce | TacticsPanel::ItemInfo | TacticsPanel::TacticsInfo => {
                object == 2
            }
            TacticsPanel::Analysis => matches!(object, 2 | 4..=12),
            TacticsPanel::Cursor => matches!(object, 2 | 3),
            TacticsPanel::Ailment => false,
            TacticsPanel::HitCounter => matches!(object, 1..=4),
        };
        if dynamic {
            primitive.masked_word = primitive.attribute(0) | 0x8000_0000;
            primitive.masked_word_written = true;
            primitive.attribute_mask |= 0x8000_0000;
        }
    }
    pool.snapshot()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AnalysisDataFrame {
    pub row: TacticsCharacterRow,
    pub level: u8,
    pub hidden_hp: bool,
    pub defence_element: u8,
    pub special_effects: u16,
}
impl AnalysisDataFrame {
    fn fold_digest(self, fold: &mut impl FnMut(u32)) {
        fold_character(self.row, fold);
        for value in [
            u32::from(self.level),
            u32::from(self.hidden_hp),
            u32::from(self.defence_element),
            u32::from(self.special_effects),
        ] {
            fold(value);
        }
    }
}

/// The battle analysis window manager. Its environment ownership and
/// 60-frame dismissal guard are independent of the tactics manager.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AnalysisWindowManager {
    pub character: u16,
    pub instance: u16,
    pub result: i32,
    pub shown: bool,
    pub stopped: bool,
    pub framing: bool,
    #[serde(default)]
    pub frame: WindowFrame,
    #[serde(default)]
    pub stage: WindowStage,
    pub paused: bool,
    pub dismiss_guard: f32,
    data: Option<MenuWindow>,
    hint: Option<MenuWindow>,
    closing: Vec<ClosingMenuWindow>,
    last_sync: f32,
    facts: Option<AnalysisDataFrame>,
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    native: Arc<[u8]>,
    #[serde_as(as = "BTreeMap<_, crate::snapshot::SharedBytes>")]
    text: BTreeMap<u16, Arc<[u8]>>,
}
impl Default for AnalysisWindowManager {
    fn default() -> Self {
        Self {
            character: 0,
            instance: 0,
            result: -1,
            // Analyze uses the same base show mode as Tactics.
            shown: true,
            stopped: false,
            framing: false,
            frame: WindowFrame::Initial,
            stage: WindowStage::Init,
            paused: false,
            dismiss_guard: 0.0,
            data: None,
            hint: None,
            closing: Vec::new(),
            last_sync: 1.0,
            facts: None,
            native: Arc::from([]),
            text: BTreeMap::new(),
        }
    }
}
impl AnalysisWindowManager {
    fn retire_data(&mut self) {
        let Some(current) = self.data.as_ref() else {
            return;
        };
        let frame = self.window_frame(current);
        if let Some(mut window) = self.data.take() {
            window.window.stop_all();
            if self.shown
                && let Some((member, source)) = window.exit.take()
            {
                window.window.play(member, source, self.last_sync);
                self.closing.push(ClosingMenuWindow { window, frame });
            }
        }
    }
    pub fn set_parameter(&mut self, character: u16, instance: u16) {
        self.character = character;
        self.instance = instance;
    }
    /// A FrameIn waiting for the window's sources.
    pub fn pending_frame(&self) -> bool {
        self.frame == WindowFrame::Waiting
    }
    /// FrameIn (message 11) opens a closed result at 0. A window already
    /// framed in takes nothing more; otherwise the frame-in waits only for
    /// the battle sources, not for a stopped window.
    pub fn request_frame_in(&mut self) {
        if self.result == -1 {
            self.result = 0;
        }
        self.framing = true;
        if self.frame != WindowFrame::In {
            self.frame = WindowFrame::Waiting;
        }
    }
    /// FrameOut (message 12). A window already framed out takes nothing,
    /// and one still loading keeps the FrameOut for its Run; the return says
    /// whether the frame-out ran.
    pub fn frame_out(&mut self) -> bool {
        if self.frame == WindowFrame::Out {
            return false;
        }
        if self.stage != WindowStage::Loaded {
            self.frame = WindowFrame::PendingOut;
            return false;
        }
        self.frame = WindowFrame::Out;
        self.retire_data();
        self.hint = None;
        self.facts = None;
        self.framing = false;
        self.paused = false;
        self.result = -1;
        true
    }
    /// The Loading Run: a live subject gets its pause window before any
    /// FrameIn, and the window has loaded.
    pub fn load(
        &mut self,
        facts: Option<AnalysisDataFrame>,
        sync: f32,
        host: &mut impl TacticsPresentationHost,
    ) -> io::Result<()> {
        self.last_sync = sync;
        if self.hint.is_none()
            && facts.is_some_and(|facts| facts.row.actor.is_some() && facts.row.hp != 0)
        {
            if self.native.len() != 0x10a8 {
                return Err(invalid("Analyze battle UI data not loaded"));
            }
            self.hint = Some(MenuWindow::new(
                TacticsPanel::Comment,
                Vec::new(),
                0,
                sync,
                host,
            )?);
        }
        self.stage = WindowStage::Loaded;
        Ok(())
    }
    pub fn admit(&mut self, native: Arc<[u8]>, text: BTreeMap<u16, Arc<[u8]>>) -> io::Result<()> {
        if native.len() != 0x10a8 {
            return Err(invalid("Analyze has no prepared battle UI data"));
        }
        self.native = native;
        self.text = text;
        Ok(())
    }
    pub fn frame_in(
        &mut self,
        facts: Option<AnalysisDataFrame>,
        sync: f32,
        host: &mut impl TacticsPresentationHost,
    ) -> io::Result<()> {
        self.last_sync = sync;
        // Framed in even when the subject is gone and the windows clear.
        self.frame = WindowFrame::In;
        let Some(facts) = facts.filter(|facts| facts.row.actor.is_some() && facts.row.hp != 0)
        else {
            return self.clear(host);
        };
        if self.native.len() != 0x10a8 {
            return Err(invalid("Analyze battle UI data not loaded"));
        }
        if !self.paused {
            host.execute(TacticsWindowCommand::Pause(true))?;
            self.paused = true;
        }
        if self.hint.is_none() {
            self.hint = Some(MenuWindow::new(
                TacticsPanel::Comment,
                Vec::new(),
                0,
                sync,
                host,
            )?);
        }
        if self.data.is_none() {
            self.data = Some(MenuWindow::new(
                TacticsPanel::Analysis,
                Vec::new(),
                0,
                sync,
                host,
            )?);
            self.facts = Some(facts);
            self.dismiss_guard = 60.0;
        }
        self.framing = true;
        self.result = 0;
        Ok(())
    }
    pub fn clear(&mut self, host: &mut impl TacticsPresentationHost) -> io::Result<()> {
        self.retire_data();
        self.hint = None;
        self.facts = None;
        self.framing = false;
        if self.paused {
            host.execute(TacticsWindowCommand::Pause(false))?;
            self.paused = false;
        }
        self.result = -1;
        Ok(())
    }
    pub fn run(
        &mut self,
        facts: Option<AnalysisDataFrame>,
        pressed: u16,
        sync: f32,
        host: &mut impl TacticsPresentationHost,
    ) -> io::Result<()> {
        if !sync.is_finite() || sync < 0.0 {
            return Err(invalid("invalid Analyze sync"));
        }
        self.last_sync = sync;
        self.closing.retain(|closing| !closing.window.window.idle());
        if self.stopped {
            return Ok(());
        }
        if self.data.is_some() {
            // The prior guard is tested, then decremented. Crossing zero
            // with a new button does not dismiss until a subsequent Run.
            if self.dismiss_guard > 0.0 {
                self.dismiss_guard -= sync;
            } else if pressed & 0xff06 != 0 {
                return self.clear(host);
            }
            if let Some(mut facts) =
                facts.filter(|facts| facts.row.actor.is_some() && facts.row.hp != 0)
            {
                if let Some(previous) = self.facts {
                    facts.row.name_variant = previous.row.name_variant;
                    facts.row.name = previous.row.name;
                }
                self.facts = Some(facts);
            }
        }
        // A manager with no child windows left reports closed; its Run then
        // ends the window process.
        if !self.has_windows() {
            self.result = -1;
        }
        Ok(())
    }
    /// Whether any child window, including one still playing its exit, is
    /// linked.
    pub fn has_windows(&self) -> bool {
        self.data.is_some() || self.hint.is_some() || !self.closing.is_empty()
    }
    pub fn run_primitives(&mut self, sync: f32) {
        for window in [&mut self.data, &mut self.hint]
            .into_iter()
            .flatten()
            .chain(self.closing.iter_mut().map(|closing| &mut closing.window))
        {
            window.window.run(sync);
        }
    }
    pub fn primitive_frames(&self) -> Vec<BattlePrimitiveFrame> {
        [&self.data, &self.hint]
            .into_iter()
            .flatten()
            .chain(self.closing.iter().map(|closing| &closing.window))
            .map(|window| BattlePrimitiveFrame {
                pose: Arc::new(static_pose(window.panel, window.window.pose())),
                visible: self.shown,
                world_anchored: false,
            })
            .collect()
    }
    fn window_frame(&self, window: &MenuWindow) -> TacticsMenuFrame {
        let mut frame = TacticsMenuFrame {
            panel: window.panel,
            pose: Arc::new(window.window.pose()),
            rows: Vec::new(),
            first_row: 0,
            incoming_row: None,
            selected_row: 0,
            cursor_position: None,
            cursor_cost: 0,
            hit_count: 0,
            party_gauge_widths: [None; 6],
            character_mode: 0,
            character_target: None,
            shortcuts: [-1; 4],
            descriptors: Arc::from([]),
            native: self.native.clone(),
            announce_id: -1,
            announce_kind: 0,
            selected_item: None,
            selected_tactic: None,
            text: self.text.clone(),
            can_item: false,
            can_tactics: false,
            restricted_item: 0,
            affordable_tactics: [false; MAX_TACTICS],
            learned_formations: [false; 15],
            active_formation: 0,
            can_formations: [false; 15],
            prompt_packet: 1,
            analysis: self.facts,
        };
        frame.pose = Arc::new(frame.rendered_pose(window.window.pose()));
        frame
    }
    pub fn menu_frames(&self) -> Vec<TacticsMenuFrame> {
        if !self.shown {
            return Vec::new();
        }
        let mut frames: Vec<_> = [&self.data, &self.hint]
            .into_iter()
            .flatten()
            .map(|window| self.window_frame(window))
            .collect();
        frames.extend(self.closing.iter().map(|closing| {
            let mut frame = closing.frame.clone();
            frame.pose = Arc::new(frame.rendered_pose(closing.window.window.pose()));
            frame
        }));
        frames
    }
    pub fn retained_bytes(&self) -> usize {
        self.native.len()
            + self.closing.capacity() * size_of::<ClosingMenuWindow>()
            + self
                .closing
                .iter()
                .map(|closing| closing.window.retained_bytes() + closing.frame.retained_bytes())
                .sum::<usize>()
            + self.text.values().map(|bytes| bytes.len()).sum::<usize>()
            + [&self.data, &self.hint]
                .into_iter()
                .flatten()
                .map(MenuWindow::retained_bytes)
                .sum::<usize>()
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for value in [
            u32::from(self.character),
            u32::from(self.instance),
            self.result as u32,
            u32::from(self.shown),
            u32::from(self.stopped),
            u32::from(self.framing),
            self.frame as u32,
            self.stage as u32,
            u32::from(self.paused),
            self.dismiss_guard.to_bits(),
            self.last_sync.to_bits(),
        ] {
            fold(value);
        }
        fold(self.closing.len() as u32);
        for closing in &self.closing {
            closing.window.window.fold_digest(fold);
            closing.frame.fold_digest(fold);
        }
        fold(u32::from(self.facts.is_some()));
        if let Some(facts) = self.facts {
            facts.fold_digest(fold);
        }
        fold(self.native.len() as u32);
        fold_bytes(&self.native, fold);
        fold(self.text.len() as u32);
        for (member, bytes) in &self.text {
            fold(u32::from(*member));
            fold(bytes.len() as u32);
            fold_bytes(bytes, fold);
        }
        for window in [&self.data, &self.hint] {
            fold(u32::from(window.is_some()));
            if let Some(window) = window {
                window.window.fold_digest(fold);
                fold(u32::from(window.exit.is_some()));
                if let Some((member, source)) = &window.exit {
                    fold(u32::from(*member));
                    super::window_frame::fold_pose(source, fold);
                }
            }
        }
    }
}

fn fold_bytes(bytes: &[u8], fold: &mut impl FnMut(u32)) {
    for chunk in bytes.chunks(4) {
        let mut word = [0; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        fold(u32::from_le_bytes(word));
    }
}
fn fold_item(row: TacticsItemRow, fold: &mut impl FnMut(u32)) {
    for value in [
        u32::from(row.number),
        u32::from(row.count),
        u32::from(row.flags),
        u32::from(row.use_style),
        u32::from(row.special_effect),
    ] {
        fold(value);
    }
}
fn fold_row(row: &TacticsRow, fold: &mut impl FnMut(u32)) {
    match row {
        TacticsRow::Item(row) => {
            fold(0);
            fold_item(*row, fold);
        }
        TacticsRow::Tactic(id) => {
            fold(1);
            fold(u32::from(*id));
        }
        TacticsRow::Character(row) => {
            fold(2);
            fold_character(*row, fold);
        }
        TacticsRow::Team => fold(3),
    }
}

#[cfg(test)]
#[path = "../../tests/unit/combat/tactics_presentation.rs"]
mod tests;
