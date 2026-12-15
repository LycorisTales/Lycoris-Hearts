/// The field camp-style windows' text-pool bookkeeping.
#[path = "field_text.rs"]
pub mod field_text;
#[path = "save_load_runtime.rs"]
mod save_load_runtime;
pub use save_load_runtime::{SaveLoadHostRequest, SaveLoadHostRequestKind, SaveLoadRuntime};

use super::window::{
    self, MessageBoxWindow, NameDispWindow, OpaqueWindow, WINDOW_RESULT_ABSENT, WindowInput,
    WindowParam, WindowProcess, WindowProcessState, WindowSe, message,
};
use super::{
    clock_window, field_item_get, friend_dictionary_window, item_select_window, lottery_window,
    mission_window, training_window, window_camp,
};

pub const INPUT_QUEUE_LIMIT: usize = 32;

/// How many `(tick, window, from, to)` stage changes are stored before the rest
/// are only counted.
pub const TRANSITION_LIMIT: usize = 128;

/// How many distinct refusals are named before the rest are only counted.
pub const REFUSAL_LIMIT: usize = 32;

/// One window the game data asked for that is not simulated.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WindowRefusal {
    pub window: u32,
    pub message: i32,
    /// The class name, when the id has one.
    #[serde_as(as = "Option<crate::snapshot::StaticStr>")]
    pub class: Option<crate::snapshot::StaticName>,
    pub reason: RefusalReason,
    pub first_tick: u64,
    pub count: u64,
}

/// Why a window was not created or not simulated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RefusalReason {
    NoSuchProcess,

    OverlayUnavailable,

    OwnedElsewhere,
    /// The class's `Run` is named and not simulated; the manager's lifecycle
    /// still applies.
    RunNotSimulated,
}

impl RefusalReason {
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::NoSuchProcess => "session.window.no_such_process",
            Self::OverlayUnavailable => "session.window.overlay_unavailable",
            Self::OwnedElsewhere => "session.window.owned_elsewhere",
            Self::RunNotSimulated => "session.window.run_not_simulated",
        }
    }
}

/// One `(tick, window, from, to)` stage change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WindowTransition {
    pub tick: u64,
    pub window: u32,
    pub from: u32,
    pub to: u32,
}

/// One store a window made to the stick-as-dpad byte, which lets the pad read OR the left
/// stick's directions into the held word. The byte is the world's; the stores wait here in
/// order until [`WindowRuntime::settle_stick_as_dpad`] applies them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum StickDpadWrite {
    /// Frame in (or the memory card's start) copies the byte into its manager
    /// and, when `set`, writes 1.
    Save {
        window: u32,
        opened_tick: u64,
        set: bool,
    },
    /// Frame out (or the memory card's clear) writes the manager's copy back.
    Restore { window: u32, opened_tick: u64 },
    /// A plain store: the message box's run and the talk's selection waits.
    Store(u8),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct WindowRuntime {
    processes: Vec<WindowProcess>,
    card_cursors: Vec<super::window::WindowCursor>,
    save_load_pad: (u16, u16),
    /// The Run's single pad/repeat sample, still readable by window bodies that read the words
    /// themselves after generic windows consume the queued delivery.
    delivered_save_load_pad: (u16, u16),
    /// The Run's held pad word, for window bodies that read it directly. Set
    /// before each Run and consumed by it.
    #[serde(skip)]
    held_pad: u16,
    /// Stick-as-dpad stores the windows made and the world has not applied
    /// yet, oldest first.
    stick_dpad_writes: Vec<StickDpadWrite>,
    /// `(window, opened tick)` of each manager between the store that saved
    /// the stick-as-dpad byte and the one that writes it back.
    stick_dpad_holders: Vec<(u32, u64)>,
    /// `(window, opened tick, saved byte)`: the manager's copy, once its save
    /// has been applied.
    stick_dpad_saved: Vec<(u32, u64, u8)>,
    /// Text pool releases the message box windows made on deletion that the
    /// world has not applied to the shared text pool yet, oldest first.
    text_ops: Vec<super::text_pool::TextPoolOp>,
    pub(crate) name_packets: [Option<window::NamePacket>; 3],
    /// Code overlay numbers 0..=5 that are loaded, one bit each. Resident (0)
    /// is always available; the application task owner changes the other
    /// bits at load/release.
    running_overlays: u8,

    pub result: i32,
    inputs: Vec<WindowInput>,
    pub inputs_dropped: u64,
    pub inputs_consumed: u64,
    pub opened: u64,
    pub closed: u64,
    /// Every sound effect the live windows asked for this session, as
    /// `(tick, window, request)`, bounded by the same limit as the
    /// transitions.
    pub sounds: Vec<(u64, u32, WindowSe)>,
    pub sounds_dropped: u64,
    /// Undelivered sound effect callbacks, independent of the bounded diagnostic history.
    /// The world drains these after every window Run, preserving callback order.
    pending_sounds: Vec<(u64, u32, WindowSe)>,
    pub transitions: Vec<WindowTransition>,
    pub transitions_dropped: u64,
    refusals: Vec<WindowRefusal>,
    pub refusals_dropped: u64,
    /// Set once an auto-confirm has been supplied, so a report can say the run
    /// completed on the policy rather than on a player.
    pub auto_confirms: u64,

    pub session_party: [u16; 5],
    /// Config party-word flag bit 1 for the selector's four editable records.
    pub session_party_protected: [bool; super::camp_windows::PARTY_SLOTS],

    pub session_money: i64,
    /// Current-character possession rows for window 7 manager filters.
    pub session_item_rows: Vec<item_select_window::ItemSelectRow>,
    pub session_item_money: Option<i64>,

    pub session_dictionary_rows: Vec<friend_dictionary_window::DictionaryRow>,
    session_personal_names: super::camp_windows::PersonalNames,
    /// The person manager's live face selectors, indexed by character.
    session_face_selectors: Vec<u8>,
    /// The displayed map.
    pub session_map: u32,

    pub session_widescreen: bool,
    /// Character ids the party selector lists through their personal-data bit.
    pub session_recruited: Vec<u16>,

    pub session_party_roster: Vec<super::camp_windows::PartyRosterEntry>,
    /// Info rows for current-party members off the friends list.
    pub session_party_members: Vec<super::camp_windows::PartyRosterEntry>,

    pub session_current_character: u16,
    pub session_training_weapon: u8,
    pub session_training_states: [u8; training_window::LESSONS],
    pub session_training_packets: std::collections::BTreeMap<u16, super::MessageAsset>,

    pub session_warp_name: Option<super::layout::LaidPage>,
    pub session_warp_region: Option<super::warp::WarpRegion>,
    pub session_warp_base: Option<crate::world::game_mode::MapCamp>,
    pub session_warp_icons: super::warp::WarpIcons,
    /// [`super::warp::world_map_covers`] from the session's config flags.
    pub session_warp_covers: u16,
    pub session_warp_selected: Vec<u16>,
    pub session_warp_cursor_ids: Vec<u16>,
    /// `(x, y, radius)` of each selected point, parallel to the selection.
    pub session_warp_geometry: Vec<[i16; 3]>,
    pub session_warp_names: Vec<Option<super::layout::LaidPage>>,
    pub session_warp_name_points: Vec<super::warp::WarpNamePoint>,
    pub session_warp_location: u32,
    pub session_warp_blocked: bool,
    pub session_warp_fade: bool,
    pub session_lottery_lucky: bool,
    pub session_clock_ticks: i32,
    pub session_clock_can_frame: bool,
    pub session_clock_invalidated: bool,
    pub lottery_effects: Vec<lottery_window::LotteryEffects>,
    /// Set by the first [`Self::talk_name_command`]: the talk's name
    /// commands reach window 6 through this manager.
    #[serde(default)]
    pub talk_name_routed: bool,
    /// A warp window (18) with a manager was deleted and the world has not
    /// yet set its warp-ended flag.
    #[serde(default)]
    warp_manager_ended: bool,
    /// Each field window manager's message id bitmap and its windows'
    /// message ids and slots (`field_text`).
    #[serde(default)]
    pub field_text: field_text::FieldText,
}

fn release_plate(ops: &mut Vec<super::text_pool::TextPoolOp>, slot: i32, id: u8) {
    use super::text_pool::TextPoolOp;
    if slot > 0 {
        ops.push(TextPoolOp::Clear(slot));
    }
    if id != 0 {
        ops.push(TextPoolOp::ClearById(i32::from(id)));
        ops.push(TextPoolOp::ClearTextCache(i32::from(id)));
    }
}

impl WindowRuntime {
    pub fn set_overlay_running(&mut self, overlay: window::Overlay, running: bool) {
        let bit = 1_u8 << overlay.argument();
        if overlay == window::Overlay::Resident {
            return;
        }
        if running {
            self.running_overlays |= bit;
        } else {
            self.running_overlays &= !bit;
        }
    }

    #[must_use]
    pub fn overlay_running(&self, overlay: window::Overlay) -> bool {
        overlay == window::Overlay::Resident
            || self.running_overlays & (1_u8 << overlay.argument()) != 0
    }

    #[must_use]
    pub fn needs_camp_paf_metadata(&self) -> bool {
        self.processes.iter().any(|process| match &process.state {
            WindowProcessState::CampStyle(window) => {
                window
                    .program
                    .is_some_and(|row| row.paf_id == window_camp::CAMP_PAF_ID)
                    && window.active_paf_duration().is_none()
            }
            WindowProcessState::ItemSelect(window) => !window.paf_checked,
            _ => false,
        })
    }

    /// Supply source-authored PAF durations to the simulation owner, not the
    /// overlay renderer. Every card variant is decoded once and checkpointed
    /// inside its window, including party chooser child variants.
    pub fn install_camp_paf_archive(
        &mut self,
        archive: &lycoris_formats::paf::PafArchive,
    ) -> std::io::Result<()> {
        for process in &mut self.processes {
            if let WindowProcessState::CampStyle(window) = &mut process.state {
                if window
                    .program
                    .is_some_and(|row| row.paf_id == window_camp::CAMP_PAF_ID)
                {
                    window.install_paf_archive(archive, self.session_widescreen)?;
                }
            }
            if let WindowProcessState::ItemSelect(window) = &mut process.state {
                window.install_paf_archive(archive, self.session_widescreen)?;
            }
        }
        Ok(())
    }

    pub fn set_mission_session(&mut self, rows: &[mission_window::MissionRow], current: u32) {
        for process in &mut self.processes {
            if let WindowProcessState::Mission(window) = &mut process.state {
                window.set_session(rows, current);
            }
        }
    }
    pub fn take_mission_change(&mut self) -> Option<u32> {
        self.processes.iter_mut().find_map(|p| match &mut p.state {
            WindowProcessState::Mission(w) => w.take_mission_change(),
            _ => None,
        })
    }
    pub fn event_item_window_mut(&mut self) -> Option<&mut super::window_camp::CampStyleWindow> {
        self.processes.iter_mut().find_map(|p| match &mut p.state {
            WindowProcessState::CampStyle(w) if w.program.is_some_and(|r| r.window == 24) => {
                Some(w.as_mut())
            }
            _ => None,
        })
    }
    pub fn take_item_get_grant(&mut self) -> Option<field_item_get::Grant> {
        self.processes.iter_mut().find_map(|p| match &mut p.state {
            WindowProcessState::FieldItemGet(w) => w.take_grant(),
            _ => None,
        })
    }
    pub fn resolve_item_get_grant(&mut self, granted: bool) {
        for p in &mut self.processes {
            if let WindowProcessState::FieldItemGet(w) = &mut p.state {
                w.resolve_grant(granted);
            }
        }
    }
    pub fn take_item_get_failure_talk(&mut self) -> bool {
        self.processes.iter_mut().any(|p| match &mut p.state {
            WindowProcessState::FieldItemGet(w) => w.take_failure_talk(),
            _ => false,
        })
    }
    pub fn finish_item_get_failure_talk(&mut self) {
        for p in &mut self.processes {
            if let WindowProcessState::FieldItemGet(w) = &mut p.state {
                w.failure_talk_finished();
            }
        }
    }
    pub fn item_get_waiting_for_failure_talk(&self) -> bool {
        self.processes.iter().any(|p| matches!(&p.state, WindowProcessState::FieldItemGet(w) if w.phase == field_item_get::ItemGetPhase::FailureTalk))
    }

    #[must_use]
    pub fn processes(&self) -> &[WindowProcess] {
        &self.processes
    }

    #[must_use]
    pub fn refusals(&self) -> &[WindowRefusal] {
        &self.refusals
    }

    /// The live ids, which is what `MessageState::open_windows` carries.
    #[must_use]
    pub fn open_ids(&self) -> Vec<u32> {
        self.processes.iter().map(|process| process.id).collect()
    }

    #[must_use]
    pub fn get(&self, id: u32) -> Option<&WindowProcess> {
        self.processes.iter().find(|process| process.id == id)
    }

    /// Whether any live window is in the stage that reads the pad.
    #[must_use]
    pub fn accepting_input(&self) -> bool {
        self.processes
            .iter()
            .any(super::window::WindowProcess::accepting_input)
    }

    /// The live window that reads the pad, if any.
    #[must_use]
    pub fn input_window(&self) -> Option<&WindowProcess> {
        self.processes
            .iter()
            .find(|process| process.accepting_input())
    }

    /// What a Run publishes.
    #[must_use]
    pub fn publish(&self) -> super::window::WindowsSnapshot {
        super::window::WindowsSnapshot {
            card_cursors: self.card_cursors.clone(),
            save_load: self
                .processes
                .iter()
                .find_map(|process| match &process.state {
                    WindowProcessState::SaveLoad(window) => Some(window.clone()),
                    _ => None,
                }),
            event_item_replacement: self.processes.iter().find_map(|process| {
                match &process.state {
                    WindowProcessState::CampStyle(window) => window.event_item_replacement,
                    _ => None,
                }
            }),
            mission: self
                .processes
                .iter()
                .find_map(|process| match &process.state {
                    WindowProcessState::Mission(window) => window.snapshot(),
                    _ => None,
                }),
            field_item_get: self
                .processes
                .iter()
                .find_map(|process| match &process.state {
                    WindowProcessState::FieldItemGet(window) => window.snapshot(),
                    _ => None,
                }),
            open: self.open_ids(),
            result: self.result,
            message_box: self
                .processes
                .iter()
                .find_map(|process| match &process.state {
                    WindowProcessState::MessageBox(window) => Some(window.publish()),
                    _ => None,
                }),
            message_box_local_tiles: self
                .processes
                .iter()
                .find(|process| matches!(&process.state, WindowProcessState::MessageBox(_)))
                .and_then(|process| process.local_tiles.clone()),
            message_box_text: self
                .processes
                .iter()
                .find(|process| matches!(&process.state, WindowProcessState::MessageBox(_)))
                .map(|process| process.text.clone())
                .unwrap_or_default(),
            item_select: self
                .processes
                .iter()
                .find_map(|process| match &process.state {
                    WindowProcessState::ItemSelect(window) if window.has_drawable() => {
                        Some(window.publish())
                    }
                    _ => None,
                }),
            friend_dictionary: self
                .processes
                .iter()
                .find_map(|process| match &process.state {
                    WindowProcessState::FriendDictionary(window) if window.has_drawable() => {
                        Some(window.publish())
                    }
                    _ => None,
                }),
            lottery: self
                .processes
                .iter()
                .find_map(|process| match &process.state {
                    WindowProcessState::Lottery(window) if window.has_drawable() => {
                        Some(window.publish())
                    }
                    _ => None,
                }),
            training: self
                .processes
                .iter()
                .find_map(|process| match &process.state {
                    WindowProcessState::Training(window) if window.has_drawable() => {
                        Some(window.publish())
                    }
                    _ => None,
                }),
            training_packets: self.session_training_packets.clone(),
            clock: self
                .processes
                .iter()
                .find_map(|process| match &process.state {
                    WindowProcessState::Clock(window) => Some(window.snapshot()),
                    _ => None,
                }),
            accepting_input: self.accepting_input(),
            item_get: self
                .processes
                .iter()
                .find_map(|process| match &process.state {
                    WindowProcessState::CampStyle(window) => window.item_get(),
                    _ => None,
                }),
            camp_cards: self
                .processes
                .iter()
                .flat_map(|process| match &process.state {
                    WindowProcessState::CampStyle(window) => window.camp_cards(),
                    _ => [None; 6],
                })
                .flatten()
                .collect(),
            personal_names: self.session_personal_names.clone(),
            warp: self.processes.iter().find_map(|process| {
                let WindowProcessState::CampStyle(window) = &process.state else {
                    return None;
                };
                if process.id != 18 || window.frame != window_camp::camp_state::ON {
                    return None;
                }
                let region = window.warp_region?;
                let source = self.session_warp_region.as_ref()?;
                let points = window
                    .warp_points()?
                    .iter()
                    .filter_map(|id| source.points.iter().find(|point| point.id == *id).cloned())
                    .collect();
                Some(super::warp::WarpSnapshot {
                    base: window.warp_base,
                    region,
                    points,
                    selected_index: window.warp_cursor,
                    name: window
                        .warp_name_map
                        .and_then(|map| source.points.iter().position(|point| point.map == map))
                        .and_then(|index| self.session_warp_names.get(index))
                        .cloned()
                        .flatten(),
                    name_map: window.warp_name_map,
                    location_code: window.warp_location_code,
                    cursor: window.warp_cursor_draw_position().map(|position| {
                        position.map(|value| value.round_ties_even() as i32 as i16)
                    }),
                    cursor_orbit: window
                        .warp_base
                        .as_ref()
                        .map_or(window.warp_orbit.orbit, |base| base.cursor_orbit.orbit),
                    covers: self.session_warp_covers,
                    origin_point: window.warp_point,
                    navigable_mask: window
                        .warp_navigable
                        .iter()
                        .enumerate()
                        .fold(0, |mask, (index, enabled)| {
                            mask | (u32::from(*enabled) << index)
                        }),
                    animation_clock_bits: window.warp_animation_clock_bits,
                    icons: window.warp_icons,
                })
            }),
            map_name: self
                .processes
                .iter()
                .find_map(|process| match &process.state {
                    WindowProcessState::MapName(window) => window.snapshot(),
                    _ => None,
                }),
            name_disp: self
                .processes
                .iter()
                .find_map(|process| match &process.state {
                    WindowProcessState::NameDisp(window) => window.snapshot(),
                    _ => None,
                }),
            name_disp_routed: self.talk_name_routed,
            name_packets: self.name_packets.clone(),
            map_name_dropped: self
                .processes
                .iter()
                .find_map(|p| match &p.state {
                    WindowProcessState::MapName(window) => Some(window.dropped_glyphs),
                    _ => None,
                })
                .unwrap_or(0),
            field_text: self.field_text.snapshot(),
            party_sort_type: self
                .processes
                .iter()
                .find_map(|process| match &process.state {
                    WindowProcessState::CampStyle(window) => window.party_sort_type(),
                    _ => None,
                }),
        }
    }

    /// The field windows' wanted text this Run, per live process in list
    /// order.
    fn field_text_desired(&self) -> Vec<(u32, u64, Vec<field_text::FieldWindowDesired>)> {
        self.processes
            .iter()
            .map(|process| {
                let held = self.field_text.managers.iter().find(|manager| {
                    manager.window == process.id && manager.opened_tick == process.opened_tick
                });
                (
                    process.id,
                    process.opened_tick,
                    field_text::desired(
                        process,
                        &self.session_personal_names,
                        held,
                        &self.field_text.sources,
                        &self.field_text.digits,
                    ),
                )
            })
            .collect()
    }

    /// The message files and item names the live field windows read that
    /// are not loaded yet (and were not refused before).
    #[must_use]
    pub fn field_text_wanted(
        &self,
    ) -> (
        std::collections::BTreeSet<super::text_pool::CampTextSource>,
        std::collections::BTreeSet<u16>,
    ) {
        let mut sources = std::collections::BTreeSet::new();
        let mut items = std::collections::BTreeSet::new();
        for (_, _, windows) in self.field_text_desired() {
            field_text::wanted(&windows, &mut sources, &mut items);
        }
        sources.retain(|source| {
            !self.field_text.sources.files.contains_key(source)
                && !self.field_text.missing.contains(source)
                && *source != super::text_pool::CampTextSource::TrainingEvent
        });
        items.retain(|item| {
            !self.field_text.sources.item_names.contains_key(item)
                && !self.field_text.missing_items.contains(item)
        });
        (sources, items)
    }

    /// The field windows' text step, after the window list ran and before
    /// the frame's text cache refresh: released managers and windows give
    /// their ids and slots back, and new or changed windows run their update.
    pub fn apply_field_text(&mut self, pool: &mut super::text_pool::TextPool) {
        let packets = std::mem::take(&mut self.session_training_packets);
        self.field_text.set_training_packets(&packets);
        self.session_training_packets = packets;
        let desired = self.field_text_desired();
        self.field_text.apply(&desired, pool);
    }

    /// Set live display option bit 1 for windows whose layout reads it.
    pub fn set_display_mode(&mut self, widescreen: bool) {
        self.session_widescreen = widescreen;
        for process in &mut self.processes {
            match &mut process.state {
                WindowProcessState::MapName(window) => window.widescreen = widescreen,
                // The message box reads the live bit at its build stage, so a
                // box not yet built takes the new value.
                WindowProcessState::MessageBox(window) => window.widescreen = widescreen,
                _ => {}
            }
        }
    }

    /// Set an id-only selector candidate table, for fixtures without live
    /// personal data.
    pub fn set_party_roster(&mut self, recruited: &[u16], current_character: u16) {
        self.session_recruited.clear();
        self.session_recruited.extend_from_slice(recruited);
        self.session_party_roster.clear();
        self.session_party_members.clear();
        self.session_current_character = current_character;
        for process in &mut self.processes {
            if let WindowProcessState::CampStyle(window) = &mut process.state {
                window.set_party_roster(recruited, current_character);
            }
        }
    }

    /// Set the live selector roster, including the exact values its info card
    /// draws and all eight sort modes compare. `members` are the info rows of
    /// current-party members the friends list does not hold.
    pub fn set_party_roster_entries(
        &mut self,
        entries: &[super::camp_windows::PartyRosterEntry],
        members: &[super::camp_windows::PartyRosterEntry],
        current_character: u16,
    ) {
        self.session_recruited.clear();
        self.session_recruited
            .extend(entries.iter().map(|entry| entry.info.character));
        self.session_party_roster.clear();
        self.session_party_roster.extend_from_slice(entries);
        self.session_party_members.clear();
        self.session_party_members.extend_from_slice(members);
        self.session_current_character = current_character;
        for process in &mut self.processes {
            if let WindowProcessState::CampStyle(window) = &mut process.state {
                window.set_party_roster_entries(entries, members, current_character);
            }
        }
    }

    pub fn set_party_protection(&mut self, protected: [bool; super::camp_windows::PARTY_SLOTS]) {
        self.session_party_protected = protected;
        for process in &mut self.processes {
            if let WindowProcessState::CampStyle(window) = &mut process.state {
                window.set_party_protection(protected);
            }
        }
    }

    pub fn resolve_event_party(&mut self) {
        for process in &mut self.processes {
            if process.id == 20 {
                if let WindowProcessState::CampStyle(window) = &mut process.state {
                    window.resolve_event_party();
                }
            }
        }
    }

    /// Take the one party mutation published by a completed selector.
    pub fn take_party_change(&mut self) -> Option<[u16; 5]> {
        self.processes
            .iter_mut()
            .find_map(|process| match &mut process.state {
                WindowProcessState::CampStyle(window) => window.take_party_change(),
                _ => None,
            })
    }
    /// The shop customer's character parameter facts (R1 panel).
    pub fn set_shop_param_facts(&mut self, facts: Option<item_select_window::ShopParamFacts>) {
        for process in &mut self.processes {
            if let WindowProcessState::ItemSelect(window) = &mut process.state {
                window.set_param_facts(facts.clone());
            }
        }
    }
    /// The current character's bag count for the shop's count window.
    pub fn set_shop_carried_count(&mut self, count: Option<u32>) {
        for process in &mut self.processes {
            if let WindowProcessState::ItemSelect(window) = &mut process.state {
                window.set_carried_count(count);
            }
        }
    }
    /// Supply current-character possession rows for all id-7 manager families.
    pub fn set_item_select_rows(&mut self, rows: &[item_select_window::ItemSelectRow], money: i64) {
        self.session_item_money = Some(money);
        self.session_item_rows.clear();
        self.session_item_rows.extend_from_slice(rows);
        for process in &mut self.processes {
            if let WindowProcessState::ItemSelect(window) = &mut process.state {
                window.set_session(rows, money);
            }
        }
    }

    pub fn set_friend_dictionary_rows(&mut self, rows: &[friend_dictionary_window::DictionaryRow]) {
        self.session_dictionary_rows.clear();
        self.session_dictionary_rows.extend_from_slice(rows);
    }

    /// The person manager's live names, refreshed before every window Run.
    pub fn set_personal_names(&mut self, names: super::camp_windows::PersonalNames) {
        if self.session_personal_names != names {
            self.session_personal_names = names;
        }
    }

    /// The person manager's live face selectors, refreshed before every
    /// window Run.
    pub fn set_face_selectors(&mut self, selectors: &[u8]) {
        if self.session_face_selectors != selectors {
            self.session_face_selectors.clear();
            self.session_face_selectors.extend_from_slice(selectors);
            for process in &mut self.processes {
                if let WindowProcessState::CampStyle(window) = &mut process.state {
                    window.set_face_selectors(selectors);
                }
            }
        }
    }

    pub fn take_friend_dictionary_fade_in(&mut self) -> bool {
        self.processes
            .iter_mut()
            .any(|process| match &mut process.state {
                WindowProcessState::FriendDictionary(window) => {
                    std::mem::take(&mut window.pending_fade_in)
                }
                _ => false,
            })
    }

    pub fn take_friend_dictionary_reflections(&mut self) -> Vec<(u16, u8)> {
        self.processes
            .iter_mut()
            .find_map(|process| match &mut process.state {
                WindowProcessState::FriendDictionary(window) => Some(window.take_reflections()),
                _ => None,
            })
            .unwrap_or_default()
    }

    pub fn set_training_packets(
        &mut self,
        packets: std::collections::BTreeMap<u16, super::MessageAsset>,
    ) {
        self.session_training_packets = packets;
    }
    /// Supply the training menu's weapon group and paired progress flags.
    pub fn set_training_session(&mut self, weapon: u8, states: [u8; training_window::LESSONS]) {
        self.session_training_weapon = weapon;
        self.session_training_states = states;
        for process in &mut self.processes {
            if let WindowProcessState::Training(window) = &mut process.state {
                window.set_session(weapon, states);
            }
        }
    }

    /// Supply field state read by the lottery and always-resident clock managers.
    pub fn set_field_window_session(
        &mut self,
        lottery_lucky: bool,
        clock_ticks: i32,
        clock_can_frame: bool,
        clock_invalidated: bool,
    ) {
        self.session_lottery_lucky = lottery_lucky;
        self.session_clock_ticks = clock_ticks;
        self.session_clock_can_frame = clock_can_frame;
        self.session_clock_invalidated = clock_invalidated;
    }

    pub fn take_lottery_effects(&mut self) -> Vec<lottery_window::LotteryEffects> {
        std::mem::take(&mut self.lottery_effects)
    }
    /// The active id-7 parameter, used to prepare its source rows.
    #[must_use]
    pub fn item_select_request(&self) -> Option<(u8, u8, [u16; 2])> {
        self.processes
            .iter()
            .find_map(|process| match &process.state {
                WindowProcessState::ItemSelect(window) => {
                    Some((window.subtype, window.variant, window.characters))
                }
                _ => None,
            })
    }

    /// Take one completed item-select effect for the world to apply.
    pub fn take_item_select_action(&mut self) -> Option<item_select_window::ItemSelectAction> {
        self.processes
            .iter_mut()
            .find_map(|process| match &mut process.state {
                WindowProcessState::ItemSelect(window) => window.take_action(),
                _ => None,
            })
    }

    pub fn shop_equipment_pending(&self) -> bool {
        self.processes.iter().any(|process| {
            matches!(&process.state, WindowProcessState::ItemSelect(window) if window.equipment_pending)
        })
    }

    pub fn finish_shop_equipment(&mut self) {
        for process in &mut self.processes {
            if let WindowProcessState::ItemSelect(window) = &mut process.state {
                window.equipment_pending = false;
            }
        }
    }

    /// The live party and money that camp classes read from game state.
    /// The world refreshes both before every window Run.
    pub fn set_session(&mut self, party: &[u16], money: i64, map: u32) {
        for process in &mut self.processes {
            match &mut process.state {
                WindowProcessState::CampStyle(window) => window.set_session(party, money),
                WindowProcessState::ItemSelect(window) => {
                    window.set_session(
                        &self.session_item_rows,
                        self.session_item_money.unwrap_or(money),
                    );
                }

                WindowProcessState::MapName(window) => window.live_map = map,
                _ => {}
            }
        }
        self.session_map = map;
        self.session_party = [0; 5];
        for (slot, member) in self.session_party.iter_mut().zip(party.iter()) {
            *slot = *member;
        }
        self.session_money = money;
    }

    pub fn set_warp_name(&mut self, page: Option<super::layout::LaidPage>) {
        for process in &mut self.processes {
            if process.id == 18 {
                process.text = page.clone().into_iter().collect();
            }
        }
        self.session_warp_name = page;
    }

    pub fn set_warp_region(
        &mut self,
        region: Option<super::warp::WarpRegion>,
        selected: Vec<u16>,
        names: Vec<Option<super::layout::LaidPage>>,
    ) {
        self.session_warp_geometry = selected
            .iter()
            .map(|id| {
                region
                    .as_ref()
                    .and_then(|region| region.points.iter().find(|point| point.id == *id))
                    .map_or([0; 3], |point| [point.x, point.y, point.radius as i16])
            })
            .collect();
        self.session_warp_region = region;
        self.session_warp_selected = selected;
        self.session_warp_cursor_ids.clear();
        self.session_warp_names = names;
        for process in &mut self.processes {
            if process.id == 18 {
                if let WindowProcessState::CampStyle(window) = &mut process.state {
                    window.set_warp_selected(&self.session_warp_selected);
                    window.set_warp_geometry(&self.session_warp_geometry);
                    window.set_warp_navigable(&self.session_warp_cursor_ids);
                }
            }
        }
    }

    /// The town/castle display base built from the region data; a live
    /// window 18 adopts it at its frame-in.
    pub fn set_warp_base_seed(&mut self, base: Option<crate::world::game_mode::MapCamp>) {
        self.session_warp_base = base;
        for process in &mut self.processes {
            if process.id == 18
                && let WindowProcessState::CampStyle(window) = &mut process.state
            {
                window.warp_base_seed = base;
            }
        }
    }

    /// The world display's base and goal icons built from the region data;
    /// a live window 18 adopts them at its frame-in.
    pub fn set_warp_icons_seed(&mut self, icons: super::warp::WarpIcons) {
        self.session_warp_icons = icons;
        for process in &mut self.processes {
            if process.id == 18
                && let WindowProcessState::CampStyle(window) = &mut process.state
            {
                window.warp_icons_seed = icons;
            }
        }
    }

    pub fn set_warp_cursor_ids(&mut self, ids: Vec<u16>) {
        self.session_warp_cursor_ids = ids;
        for process in &mut self.processes {
            if process.id == 18 {
                if let WindowProcessState::CampStyle(window) = &mut process.state {
                    window.set_warp_navigable(&self.session_warp_cursor_ids);
                }
            }
        }
    }

    pub fn set_warp_input(&mut self, axis: [i16; 2], analog: bool) {
        for process in &mut self.processes {
            if process.id == 18
                && let WindowProcessState::CampStyle(window) = &mut process.state
            {
                window.warp_axis = axis;
                window.warp_analog = analog;
            }
        }
    }

    pub fn set_warp_covers(&mut self, covers: u16) {
        self.session_warp_covers = covers;
    }

    pub fn refresh_warp_name_points(&mut self, flag: impl Fn(u32) -> bool) {
        let Some(source) = self.session_warp_region.as_ref() else {
            return;
        };
        for process in &mut self.processes {
            if process.id != 18 {
                continue;
            }
            let WindowProcessState::CampStyle(window) = &mut process.state else {
                continue;
            };
            let current_map = window
                .warp_base
                .as_ref()
                .map_or(window.warp_location_code as u16, |base| base.current_map);
            let floor = window.warp_base.as_ref().map_or_else(
                || {
                    source
                        .points
                        .iter()
                        .find(|point| point.map == current_map)
                        .map_or(0, |point| point.floor)
                },
                |base| base.floor,
            );
            self.session_warp_name_points.clear();
            for point in &source.points {
                if !matches!(point.kind, 2 | 3) {
                    continue;
                }
                let admitted = match window.warp_region {
                    Some(1) => {
                        point.map == current_map
                            || point.kind == 3
                            || (point.cover < 0x25 && flag(1500 + u32::from(point.cover)))
                    }
                    Some(2) => point.floor == floor,
                    _ => true,
                };
                if !admitted {
                    continue;
                }
                let map = u32::from(point.map);
                let unvisited = match point.map {
                    1..=0xDD => flag(6999 + map),
                    0x3E9..=0x475 => flag(3791 + map),
                    0x7D1..=0x885 => flag(5219 + map),
                    _ => false,
                };
                self.session_warp_name_points
                    .push(super::warp::WarpNamePoint {
                        map: point.map,
                        position: [point.x, point.y],
                        radius: point.radius,
                        kind: point.kind,
                        unvisited,
                    });
            }
        }
    }

    pub fn set_warp_session(&mut self, location_code: u32, blocked: bool, fade: bool) {
        self.session_warp_location = location_code;
        self.session_warp_blocked = blocked;
        self.session_warp_fade = fade;
        for process in &mut self.processes {
            if process.id == 18
                && let WindowProcessState::CampStyle(window) = &mut process.state
            {
                window.set_warp_session(location_code, blocked, fade);
            }
        }
    }

    pub fn set_message_box_local_tiles(
        &mut self,
        tiles: Option<std::sync::Arc<lycoris_formats::font::TilePage>>,
    ) {
        if let Some(process) = self
            .processes
            .iter_mut()
            .find(|process| matches!(&process.state, WindowProcessState::MessageBox(_)))
        {
            process.local_tiles = tiles;
        }
    }

    /// Whether the live message box has yet to make its two messages (its
    /// first build stage does), and if so whether it is the choice box whose
    /// options make the second.
    #[must_use]
    pub fn message_box_text_due(&self) -> Option<bool> {
        self.processes
            .iter()
            .find_map(|process| match &process.state {
                WindowProcessState::MessageBox(window)
                    if !window.text_owned
                        && !window.text_refused
                        && window.stage <= super::window::box_stage::BUILD =>
                {
                    Some(window.kind == super::window::box_kind::CHOICE)
                }
                _ => None,
            })
    }

    /// The message box's text start found no text slot: its next build-stage
    /// Run answers 1.
    pub fn refuse_message_box_text(&mut self) -> bool {
        let Some(process) = self
            .processes
            .iter_mut()
            .find(|process| matches!(&process.state, WindowProcessState::MessageBox(_)))
        else {
            return false;
        };
        if let WindowProcessState::MessageBox(window) = &mut process.state {
            window.text_refused = true;
        }
        process.text.clear();
        true
    }

    /// The text-pool releases the windows made since the last call, oldest
    /// first, for the world to apply to the shared pool.
    pub fn take_text_ops(&mut self) -> Vec<super::text_pool::TextPoolOp> {
        std::mem::take(&mut self.text_ops)
    }

    /// The two speaker plates and the map title share the pool. Consume each plate's
    /// pending clear releases, then the plates whose display asked for their
    /// text `(record, parameter, id)`.
    pub fn take_name_plate_text(
        &mut self,
    ) -> (
        Vec<super::text_pool::TextPoolOp>,
        Vec<(usize, super::window::NameDispParam, u8)>,
    ) {
        let mut releases = Vec::new();
        let mut requests = Vec::new();
        for process in &mut self.processes {
            if let WindowProcessState::MapName(window) = &mut process.state {
                let id = window_camp::name_plate::TEXT_MESSAGE_ID;
                if let Some(slot) = window.text_release.take() {
                    self.name_packets[window::MAP_PLATE] = None;
                    release_plate(&mut releases, slot, id);
                }
                if std::mem::take(&mut window.text_wanted) {
                    requests.push((window::MAP_PLATE, window.drawn_parameter(), id));
                }
                continue;
            }
            let WindowProcessState::NameDisp(window) = &mut process.state else {
                continue;
            };
            for (record, plate) in window.plates.iter_mut().enumerate() {
                if let Some((slot, id)) = plate.text_release.take() {
                    self.name_packets[record] = None;
                    release_plate(&mut releases, slot, id);
                }
                if std::mem::take(&mut plate.text_wanted) {
                    requests.push((record, plate.text, plate.text_id));
                }
            }
        }
        (releases, requests)
    }

    /// The pool's answer for one window-6 plate: its slot and the glyphs
    /// with no cell; `cleared` when setting the text ended in a clear, which
    /// hides the plate and releases what it took. Answers the releases that
    /// the clear makes at once.
    pub fn set_name_plate_text(
        &mut self,
        record: usize,
        slot: i32,
        dropped: u32,
        cleared: bool,
    ) -> Vec<super::text_pool::TextPoolOp> {
        let mut releases = Vec::new();
        for process in &mut self.processes {
            if record == window::MAP_PLATE
                && let WindowProcessState::MapName(window) = &mut process.state
            {
                window.text_slot = slot.max(0);
                window.dropped_glyphs = dropped;
                if cleared {
                    window.clear_plate();
                    self.name_packets[record] = None;
                    release_plate(
                        &mut releases,
                        window.text_release.take().unwrap_or(0),
                        window_camp::name_plate::TEXT_MESSAGE_ID,
                    );
                }
                break;
            }
            let WindowProcessState::NameDisp(window) = &mut process.state else {
                continue;
            };
            let Some(plate) = window.plates.get_mut(record) else {
                continue;
            };
            plate.text_slot = slot.max(0);
            plate.dropped_glyphs = dropped;
            if cleared {
                plate.clear_text();
                if let Some((slot, id)) = plate.text_release.take() {
                    self.name_packets[record] = None;
                    release_plate(&mut releases, slot, id);
                }
            }
        }
        releases
    }

    pub fn attach_message_box_text(
        &mut self,
        main: super::layout::LaidPage,
        options: super::layout::LaidPage,
        main_block: window::BoxTextBlock,
        option_block: window::BoxTextBlock,
        metrics: window::BoxTextMetrics,
    ) -> bool {
        let Some(process) = self
            .processes
            .iter_mut()
            .find(|process| matches!(&process.state, WindowProcessState::MessageBox(_)))
        else {
            return false;
        };
        if let WindowProcessState::MessageBox(window) = &mut process.state {
            window.attach_text_with_metrics(main_block, option_block, metrics);
        }
        process.text = vec![main, options];
        true
    }

    #[must_use]
    pub fn warp_digest_active(&self) -> bool {
        self.session_warp_name.is_some()
            || self.session_warp_region.is_some()
            || self.get(18).is_some()
    }

    /// Fold every replay-visible part of the attached warp label and cursor.
    pub fn fold_warp_digest(&self, mut word: impl FnMut(u32)) {
        word(self.session_warp_location);
        word(u32::from(self.session_warp_blocked));
        word(u32::from(self.session_warp_fade));
        word(u32::from(self.session_warp_name.is_some()));
        if let Some(page) = &self.session_warp_name {
            word(page.extent[0] as u32);
            word(page.extent[1] as u32);
            word(page.drawn as u32);
            word(page.lines.len() as u32);
            for line in &page.lines {
                word(line.x as u32);
                word(line.y as u32);
                word(line.glyphs.len() as u32);
                for glyph in &line.glyphs {
                    word(u32::from(glyph.word));
                    word(glyph.x as u32);
                    word(glyph.y as u32);
                    word(glyph.advance as u32);
                }
            }
        }
        word(u32::from(self.session_warp_region.is_some()));
        if let Some(region) = &self.session_warp_region {
            word(region.points.len() as u32);
            for point in &region.points {
                word(u32::from(point.id));
                word(u32::from(point.map));
                word(point.x as u32);
                word(point.y as u32);
                word(u32::from(point.radius));
                word(u32::from(point.kind));
            }
            word(region.name_rmf.len() as u32);
            for chunk in region.name_rmf.chunks(4) {
                let mut bytes = [0u8; 4];
                bytes[..chunk.len()].copy_from_slice(chunk);
                word(u32::from_le_bytes(bytes));
            }
        }
        word(self.session_warp_selected.len() as u32);
        for id in &self.session_warp_selected {
            word(u32::from(*id));
        }
        word(self.session_warp_cursor_ids.len() as u32);
        for id in &self.session_warp_cursor_ids {
            word(u32::from(*id));
        }
        word(self.session_warp_names.len() as u32);
        for page in &self.session_warp_names {
            word(u32::from(page.is_some()));
            if let Some(page) = page {
                word(page.extent[0] as u32);
                word(page.extent[1] as u32);
                word(page.drawn as u32);
                word(page.lines.len() as u32);
                for line in &page.lines {
                    word(line.x as u32);
                    word(line.y as u32);
                    word(line.glyphs.len() as u32);
                    for glyph in &line.glyphs {
                        word(u32::from(glyph.word));
                        word(glyph.x as u32);
                        word(glyph.y as u32);
                        word(glyph.advance as u32);
                    }
                }
            }
        }
        if let Some(process) = self.get(18)
            && let WindowProcessState::CampStyle(window) = &process.state
        {
            word(1);
            word(u32::from(window.warp_point));
            word(window.warp_location_code);
            word(window.warp_region.map_or(0, |region| u32::from(region) + 1));
            word(u32::from(window.warp_cursor));
            word(u32::from(window.warp_target));
            word(window.warp_move_remaining_bits);
            word(window.warp_animation_clock_bits);
            word(window.warp_name_map.map_or(0, |map| u32::from(map) + 1));
            word(self.session_warp_name_points.len() as u32);
            for point in &self.session_warp_name_points {
                word(u32::from(point.map));
                for axis in point.position {
                    word(axis as u16 as u32);
                }
                word(u32::from(point.radius));
                word(u32::from(point.kind));
                word(u32::from(point.unvisited));
            }
            window.warp_orbit.fold_digest(&mut word);
            word(u32::from(window.warp_base.is_some()));
            if let Some(base) = &window.warp_base {
                base.fold_digest(&mut word);
            }
            window.warp_icons.fold_digest(&mut word);
            match window.warp_cursor_position() {
                Some([x, y]) => {
                    word(1);
                    word(x.to_bits());
                    word(y.to_bits());
                }
                None => word(0),
            }
            if let Some([x, y]) = window.warp_cursor_draw_position() {
                word(x.to_bits());
                word(y.to_bits());
            }
            word(window.warp_table_index as u32);
            word(u32::from(window.warp_ring_active));
            for [x, y, radius] in window.warp_geometry {
                word(x as u32);
                word(y as u32);
                word(radius as u32);
            }
            word(u32::from(window.warp_selected_len));
            for id in window.warp_points().unwrap_or_default() {
                word(u32::from(*id));
            }
            for admitted in window.warp_navigable {
                word(u32::from(admitted));
            }
            word(u32::from(window.warp_blocked));
            word(u32::from(window.warp_fade_working));
            word(window.result as u32);
            word(window.manager_elements as u32);
            word(u32::from(window.manager_retiring));
        } else {
            word(0);
        }
    }

    pub fn save_load_digest_active(&self) -> bool {
        self.processes
            .iter()
            .any(|p| matches!(p.state, WindowProcessState::SaveLoad(_)))
    }
    /// Include this with the normal manager digest; requests must survive seek exactly.
    pub fn fold_save_load_digest(&self, mut word: impl FnMut(u32)) {
        word(u32::from(self.save_load_pad.0));
        word(u32::from(self.save_load_pad.1));
        let current = self
            .processes
            .iter()
            .find_map(|process| match &process.state {
                WindowProcessState::SaveLoad(window) => Some(window),
                _ => None,
            });
        word(u32::from(current.is_some()));
        if let Some(window) = current {
            window.fold_digest(word);
        }
    }
    /// Actual session pad pulses; repeat must not become a fresh press.
    pub fn set_save_load_pad(&mut self, pressed: u16, repeated: u16) {
        self.save_load_pad = (pressed, repeated);
    }
    /// The Run's held pad word.
    pub fn set_held_pad(&mut self, held: u16) {
        self.held_pad = held;
    }

    /// Apply the queued stick-as-dpad stores to `byte`, oldest first. The
    /// world calls it before the pad read and before any of its own managers
    /// reads or writes the byte, so every store lands in the order it was
    /// made.
    pub fn settle_stick_as_dpad(&mut self, byte: &mut u8) {
        for write in std::mem::take(&mut self.stick_dpad_writes) {
            match write {
                StickDpadWrite::Save {
                    window,
                    opened_tick,
                    set,
                } => {
                    self.stick_dpad_saved
                        .retain(|saved| (saved.0, saved.1) != (window, opened_tick));
                    self.stick_dpad_saved.push((window, opened_tick, *byte));
                    if set {
                        *byte = 1;
                    }
                }
                StickDpadWrite::Restore {
                    window,
                    opened_tick,
                } => {
                    if let Some(at) = self
                        .stick_dpad_saved
                        .iter()
                        .position(|saved| (saved.0, saved.1) == (window, opened_tick))
                    {
                        *byte = self.stick_dpad_saved.remove(at).2;
                    }
                }
                StickDpadWrite::Store(value) => *byte = value,
            }
        }
        // A manager destroyed without its frame out wrote nothing back.
        let holders = &self.stick_dpad_holders;
        self.stick_dpad_saved
            .retain(|saved| holders.contains(&(saved.0, saved.1)));
    }

    /// Plain stick-as-dpad stores made outside the windows this Run (the talk
    /// selection callbacks), queued behind the stores already waiting.
    pub fn push_stick_dpad_stores(&mut self, stores: Vec<u8>) {
        self.stick_dpad_writes
            .extend(stores.into_iter().map(StickDpadWrite::Store));
    }

    /// Whether any stick-as-dpad store is still waiting for the world.
    #[must_use]
    pub fn stick_dpad_pending(&self) -> bool {
        !self.stick_dpad_writes.is_empty()
    }

    /// Whether a warp window's end ran since the last call (it sets the
    /// world's warp-ended flag, status bit 5).
    pub fn take_warp_manager_ended(&mut self) -> bool {
        std::mem::take(&mut self.warp_manager_ended)
    }

    pub fn fold_pad_digest(&self, mut word: impl FnMut(u32)) {
        for value in [
            self.save_load_pad.0,
            self.save_load_pad.1,
            self.delivered_save_load_pad.0,
            self.delivered_save_load_pad.1,
        ] {
            word(u32::from(value));
        }
    }

    /// The single repeat sample shared by window bodies that read it this Run.
    pub fn current_save_load_pad(&self) -> (u16, u16) {
        self.delivered_save_load_pad
    }
    /// The Run's (new-press, repeat) words before the window Run takes them,
    /// for the owners that read them earlier in the Run: the talk and its
    /// selection callbacks.
    #[must_use]
    pub fn run_pad_words(&self) -> (u16, u16) {
        self.save_load_pad
    }
    /// Actual physical shoulders, not semantic viewer input. Party sort uses
    /// 0x400/0x800. The mission, training, item-select/shop and event-item
    /// lists test no L1 (and the shop's R1 parameter switch is not
    /// simulated); they page L2/R2 from the raw (new-press, repeat) words, so
    /// no shoulder becomes a semantic input for them and a confirm in the same
    /// Run still arrives.
    pub(crate) fn shoulder_input(&self, pressed: u16) -> Option<WindowInput> {
        let list = self.processes.iter().any(|process| match &process.state {
            WindowProcessState::Mission(_)
            | WindowProcessState::Training(_)
            | WindowProcessState::ItemSelect(_) => true,
            WindowProcessState::CampStyle(window) => window.event_item_replacement.is_some(),
            _ => false,
        });
        if list {
            return None;
        }
        let (previous, next) = (window::pad::PREVIOUS_TAB, window::pad::NEXT_TAB);
        if pressed & previous != 0 {
            Some(WindowInput::PreviousTab)
        } else if pressed & next != 0 {
            Some(WindowInput::NextTab)
        } else {
            None
        }
    }
    pub fn save_load_snapshot(&self) -> Option<SaveLoadRuntime> {
        self.processes.iter().find_map(|p| match &p.state {
            WindowProcessState::SaveLoad(window) => Some(window.clone()),
            _ => None,
        })
    }
    pub(crate) fn set_save_load_caller_ready(&mut self, ready: bool) -> std::io::Result<()> {
        self.save_load_mut()?.caller_ready = ready;
        Ok(())
    }
    pub fn message_box_cursor_state(&self) -> Option<&MessageBoxWindow> {
        self.processes
            .iter()
            .find_map(|process| match &process.state {
                WindowProcessState::MessageBox(window) => Some(window),
                _ => None,
            })
    }

    pub fn dictionary_cursor_state(&self) -> Option<&crate::cursor_orbit::CampCursor> {
        self.processes
            .iter()
            .find_map(|process| match &process.state {
                WindowProcessState::FriendDictionary(window) => Some(&window.native_cursor),
                _ => None,
            })
    }

    pub fn card_cursors(&self) -> &[super::window::WindowCursor] {
        &self.card_cursors
    }

    pub fn needs_card_cursor_layout(&self) -> bool {
        self.processes.iter().any(|process| {
            crate::world::card_cursor_layout::CardCursorLayout::supports(&process.state)
        })
    }

    pub fn run_card_cursors(
        &mut self,
        layout: &crate::world::card_cursor_layout::CardCursorLayout,
        sync: f32,
    ) -> Vec<(u32, std::io::Error)> {
        // One owner survives the manager's child panel changes.
        // A reopened manager has a fresh identity and an empty orbit.
        self.card_cursors.retain(|owner| {
            self.processes.iter().any(|process| {
                process.id == owner.window && process.opened_tick == owner.opened_tick
            })
        });
        let mut failures = Vec::new();
        for process in &self.processes {
            if !crate::world::card_cursor_layout::CardCursorLayout::supports(&process.state) {
                continue;
            }
            let index = self
                .card_cursors
                .iter()
                .position(|owner| owner.window == process.id)
                .unwrap_or_else(|| {
                    self.card_cursors.push(super::window::WindowCursor {
                        window: process.id,
                        opened_tick: process.opened_tick,
                        ..Default::default()
                    });
                    self.card_cursors.len() - 1
                });
            let wide = self.session_widescreen;
            run_card_cursor_calls(
                &mut self.card_cursors[index].cursor,
                card_cursor_calls(&process.state),
                sync,
                |id| layout.hand_duration(id, wide),
            );
            let held_row = match &process.state {
                // The held underline is the list's: it stays through the
                // list's exit until the list is destroyed.
                WindowProcessState::ItemSelect(window)
                    if (matches!(
                        window.phase,
                        item_select_window::ItemSelectPhase::Entering
                            | item_select_window::ItemSelectPhase::Active
                    ) || (window.phase == item_select_window::ItemSelectPhase::Exiting
                        && window.list_alive_in_exit()))
                        && matches!(
                            window.focus,
                            item_select_window::ItemSelectFocus::Quantity
                                | item_select_window::ItemSelectFocus::Confirm
                        )
                        && !window.rows.is_empty() =>
                {
                    Some(
                        window
                            .cursor
                            .saturating_sub(window.first)
                            .min(item_select_window::VISIBLE_ROWS - 1),
                    )
                }
                WindowProcessState::CampStyle(window) => window
                    .event_item_replacement
                    .as_ref()
                    .filter(|state| {
                        state.phase == super::event_item_replace::Phase::Owned && !state.exiting
                    })
                    .map(|state| usize::from(state.incoming_cursor)),
                _ => None,
            };
            self.card_cursors[index].hold_list_line(held_row, sync);
            let scrolling = match &process.state {
                WindowProcessState::Mission(window) => window.cursor_scroll_held(),
                WindowProcessState::Training(window) => window.cursor_scroll_held(),
                WindowProcessState::ItemSelect(window) => window.cursor_scroll_held(),
                WindowProcessState::CampStyle(window) => window
                    .event_item_replacement
                    .as_ref()
                    .is_some_and(|s| s.scroll_from.is_some()),
                _ => false,
            };
            match layout.stop(&process.state, self.session_widescreen, sync) {
                Ok(stop) => {
                    let owner = &mut self.card_cursors[index];
                    owner.cursor.run_scrolling(stop, sync, scrolling);
                    let cleared =
                        layout.point_cleared(&process.state, self.session_widescreen, sync);
                    let alone = owner.cursor.hand.taken().made != 0
                        && owner.cursor.position().is_some()
                        && (stop.is_none() || cleared)
                        && card_cursor_points_gone(&process.state, &owner.cursor);
                    owner.cursor.hand.set_alone(alone);
                    // With no current point the cursor reads no words at
                    // all; with one, its position decides the next Run's
                    // confirm. The position only changes while the cursor
                    // moves, and a moving cursor reads no words, so the value
                    // left here is the one the next Run's read sees.
                    owner.offscreen = stop.is_some()
                        && super::list_navigation::camp_cursor_offscreen(
                            owner.cursor.position(),
                            self.session_widescreen,
                        );
                }
                Err(error) => failures.push((process.id, error)),
            }
        }
        failures
    }

    pub fn run_native_cursors(
        &mut self,
        layout: &crate::world::camp_cursor_layout::CampCursorLayout,
        sync: f32,
    ) -> bool {
        let mut complete = true;
        for process in &mut self.processes {
            if let WindowProcessState::FriendDictionary(window) = &mut process.state {
                complete &= window.run_native_cursor(layout, self.session_widescreen, sync);
            }
        }
        complete
    }
    pub fn save_load_request(&self) -> Option<SaveLoadHostRequest> {
        self.processes
            .iter()
            .find_map(|process| match &process.state {
                WindowProcessState::SaveLoad(window) => window.pending,
                _ => None,
            })
    }
    pub(crate) fn take_save_load_bgm_requests(
        &mut self,
        playing: Option<i32>,
    ) -> Vec<crate::world::AudioRequestKind> {
        match self.save_load_mut() {
            Ok(window) => window.take_field_bgm_requests(playing),
            Err(_) => Vec::new(),
        }
    }
    fn save_load_mut(&mut self) -> std::io::Result<&mut SaveLoadRuntime> {
        self.processes
            .iter_mut()
            .find_map(|process| match &mut process.state {
                WindowProcessState::SaveLoad(window) => Some(window),
                _ => None,
            })
            .ok_or_else(|| std::io::Error::other("memory-card window19 is not open"))
    }
    /// Host supplies actual PAF transition completion; there is no timer substitute.
    pub fn set_save_load_animation_settled(
        &mut self,
        sequence: u64,
        settled: bool,
    ) -> std::io::Result<()> {
        self.save_load_mut()?.complete_animation(sequence, settled)
    }
    pub fn complete_save_load_catalog_with_completed(
        &mut self,
        sequence: u64,
        result: Result<[super::save_load_window::SlotKind; 99], String>,
        completed: [bool; 99],
        opening: Option<u8>,
    ) -> std::io::Result<()> {
        self.save_load_mut()?
            .complete_catalog_with_completed(sequence, result, completed, opening)
    }
    /// Note the header checksum of the save the open window is writing.
    pub(crate) fn note_save_load_encoded_crc(&mut self, crc: u32) {
        if let Ok(window) = self.save_load_mut() {
            window.note_encoded_header_crc(crc);
        }
    }
    /// The header checksum of a save the open window has just written.
    pub(crate) fn take_save_load_saved_crc(&mut self) -> Option<u32> {
        self.save_load_mut()
            .ok()
            .and_then(SaveLoadRuntime::take_saved_header_crc)
    }
    pub fn complete_save_load_catalog(
        &mut self,
        sequence: u64,
        result: Result<[super::save_load_window::SlotKind; 99], String>,
    ) -> std::io::Result<()> {
        self.save_load_mut()?.complete_catalog(sequence, result)
    }
    pub fn complete_save_load_io(
        &mut self,
        sequence: u64,
        result: Result<(), String>,
    ) -> std::io::Result<()> {
        self.save_load_mut()?.complete_io(sequence, result)
    }
    /// Called only after the requested close fade has completed.
    pub fn complete_save_load_close(&mut self, sequence: u64) -> std::io::Result<()> {
        self.save_load_mut()?.complete_close(sequence)
    }

    /// The heap this runtime owns, for the checkpoint budget.
    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        self.processes.capacity() * std::mem::size_of::<WindowProcess>()
            + self
                .processes
                .iter()
                .filter(|process| matches!(&process.state, WindowProcessState::CampStyle(_)))
                .count()
                * std::mem::size_of::<window_camp::CampStyleWindow>()
            + self
                .processes
                .iter()
                .filter_map(|process| match &process.state {
                    WindowProcessState::SaveLoad(window) => Some(window.retained_bytes()),
                    _ => None,
                })
                .sum::<usize>()
            + self.inputs.capacity() * std::mem::size_of::<WindowInput>()
            + self.sounds.capacity() * std::mem::size_of::<(u64, u32, WindowSe)>()
            + self.pending_sounds.capacity() * std::mem::size_of::<(u64, u32, WindowSe)>()
            + self.transitions.capacity() * std::mem::size_of::<WindowTransition>()
            + self.refusals.capacity() * std::mem::size_of::<WindowRefusal>()
            + self.session_recruited.capacity() * std::mem::size_of::<u16>()
            + self.session_item_rows.capacity()
                * std::mem::size_of::<item_select_window::ItemSelectRow>()
            + self.session_dictionary_rows.capacity()
                * std::mem::size_of::<friend_dictionary_window::DictionaryRow>()
            + self.session_warp_region.as_ref().map_or(0, |region| {
                region.points.capacity() * std::mem::size_of::<super::warp::WarpPoint>()
                    + region.name_rmf.len()
            })
            + self.session_warp_selected.capacity() * std::mem::size_of::<u16>()
            + self.session_warp_cursor_ids.capacity() * std::mem::size_of::<u16>()
            + self.session_warp_geometry.capacity() * std::mem::size_of::<[i16; 3]>()
            + self.session_warp_names.capacity()
                * std::mem::size_of::<Option<super::layout::LaidPage>>()
            + self.session_warp_name_points.capacity()
                * std::mem::size_of::<super::warp::WarpNamePoint>()
            + self.session_warp_name.as_ref().map_or(0, |page| {
                page.lines.capacity() * std::mem::size_of::<super::layout::Line>()
                    + page
                        .lines
                        .iter()
                        .map(|line| {
                            line.glyphs.capacity()
                                * std::mem::size_of::<super::layout::PlacedGlyph>()
                        })
                        .sum::<usize>()
            })
            + (self.session_party_roster.capacity() + self.session_party_members.capacity())
                * std::mem::size_of::<super::camp_windows::PartyRosterEntry>()
            + self.session_face_selectors.capacity()
    }

    /// Queue one session input. The game reads the pad once a field, so the
    /// queue exists only because a viewer's key press and a Run are not the
    /// same clock, and it is bounded.
    pub fn push_input(&mut self, input: WindowInput) {
        if self.inputs.len() >= INPUT_QUEUE_LIMIT {
            self.inputs_dropped = self.inputs_dropped.saturating_add(1);
            self.inputs.remove(0);
        }
        self.inputs.push(input);
    }

    #[must_use]
    pub fn queued_inputs(&self) -> usize {
        self.inputs.len()
    }

    pub fn take_input(&mut self) -> Option<WindowInput> {
        if self.inputs.is_empty() {
            return None;
        }
        self.inputs_consumed = self.inputs_consumed.saturating_add(1);
        Some(self.inputs.remove(0))
    }

    pub fn send(
        &mut self,
        tick: u64,
        id: u32,
        message_number: i32,
        param: Option<&WindowParam>,
    ) -> bool {
        let live = self.processes.iter().position(|process| process.id == id);
        let Some(index) = live else {
            if message_number == message::START {
                return self.start_process(tick, id, param);
            }

            self.result = WINDOW_RESULT_ABSENT;
            return false;
        };

        if id == 19 && !matches!(message_number, 1 | 2 | 5 | 6 | 7 | 8 | 9 | 10) {
            self.note_refusal(
                tick,
                id,
                message_number,
                Some("memory card window system"),
                RefusalReason::RunNotSimulated,
            );
            return false;
        }
        match message_number {
            message::START => false,

            message::STOP => {
                // The window's own STOP handling, then deletion.
                self.delete_process(index);
                true
            }
            _ if matches!(self.processes[index].state, WindowProcessState::Clock(_)) => {
                let before = stage_of(&self.processes[index]);
                let handled =
                    if let WindowProcessState::Clock(window) = &mut self.processes[index].state {
                        window.send(
                            message_number,
                            self.session_clock_ticks,
                            self.session_clock_can_frame,
                        )
                    } else {
                        false
                    };
                let after = stage_of(&self.processes[index]);
                self.note_transition(tick, id, before, after);
                if message_number == message::PUBLISH_RESULT {
                    self.result = self.processes[index].result();
                } else if message_number == message::WINDOW_STATUS {
                    self.result = window_status(&self.processes[index]);
                }
                handled
            }
            _ => {
                let before = stage_of(&self.processes[index]);
                let handled = deliver(&mut self.processes[index], message_number, param);
                let after = stage_of(&self.processes[index]);
                self.note_transition(tick, id, before, after);
                note_stick_dpad(
                    &self.processes[index],
                    &mut self.stick_dpad_holders,
                    &mut self.stick_dpad_writes,
                );

                if message_number == message::PUBLISH_RESULT {
                    self.result = self.processes[index].result();
                } else if message_number == message::WINDOW_STATUS {
                    self.result = window_status(&self.processes[index]);
                } else if message_number == 6 {
                    if let WindowProcessState::Mission(window) = &self.processes[index].state {
                        self.result = window.index_number() as i32;
                    }
                } else if matches!(message_number, 1000 | 1001)
                    && let WindowProcessState::ItemSelect(window) = &self.processes[index].state
                {
                    self.result = if message_number == 1000 {
                        window.committed_item.map_or(-1, i32::from)
                    } else {
                        -1
                    };
                }
                handled
            }
        }
    }

    /// The window list's removal of one process (for STOP, and for a Run that
    /// answered non-zero): it is unlinked and freed. Freeing the memory card
    /// writes the saved stick-as-dpad byte back; the other managers restore
    /// it only when their frame closes, which deletion does not run, so their
    /// store is simply never made.
    fn delete_process(&mut self, index: usize) {
        let id = self.processes[index].id;
        let key = (id, self.processes[index].opened_tick);
        if let Some(at) = self
            .stick_dpad_holders
            .iter()
            .position(|holder| *holder == key)
        {
            self.stick_dpad_holders.remove(at);
            if matches!(self.processes[index].state, WindowProcessState::SaveLoad(_)) {
                self.stick_dpad_writes.push(StickDpadWrite::Restore {
                    window: key.0,
                    opened_tick: key.1,
                });
            }
        }
        // The window's end runs only for a window that built a manager; the
        // warp's sets the world's warp-ended flag (status bit 5).
        if let WindowProcessState::CampStyle(window) = &self.processes[index].state
            && window.has_manager
            && window.program.is_some_and(|row| row.window == 18)
        {
            self.warp_manager_ended = true;
        }
        // Deleting a message box clears id 0x16's messages and cells when it
        // made text.
        if let WindowProcessState::MessageBox(window) = &self.processes[index].state
            && window.stage != super::window::box_stage::IDLE
        {
            self.text_ops.extend(message_box_text_release());
        }
        // A window can be removed in the same pass that queued its final clear.
        match &self.processes[index].state {
            WindowProcessState::NameDisp(window) => {
                for (i, plate) in window.plates.iter().enumerate() {
                    let (slot, id) = plate
                        .text_release
                        .unwrap_or((plate.text_slot, plate.text_id));
                    release_plate(&mut self.text_ops, slot, id);
                    self.name_packets[i] = None;
                }
            }
            WindowProcessState::MapName(window) => {
                release_plate(
                    &mut self.text_ops,
                    window.text_release.unwrap_or(window.text_slot),
                    window_camp::name_plate::TEXT_MESSAGE_ID,
                );
                self.name_packets[window::MAP_PLATE] = None;
            }
            _ => {}
        }
        self.processes.remove(index);
        self.card_cursors.retain(|owner| owner.window != id);
        self.closed = self.closed.saturating_add(1);
    }

    /// The talk's name-window callback. `cmd[4]` bit 3 picks window 5, else
    /// window 6. A command with source 0, or whose speaker is not found, sends
    /// that window CLOSE. Otherwise START, SET_PARAMETER and OPEN follow,
    /// except under the two Voice Only display modes with no bust-up for the
    /// speaker: nothing is sent then and the answer is `false`. `bustup_slot`
    /// is the speaker's bust-up slot (its flags bits 6-7); `file_slot` is the
    /// talk's file slot.
    pub fn talk_name_command(
        &mut self,
        tick: u64,
        name: &super::NameWindow,
        entry: Option<super::SpeakerEntry>,
        bustup_slot: Option<u8>,
        file_slot: i8,
    ) -> bool {
        const NAME_DISP: u32 = 6;
        const MAP_NAME: u32 = 5;
        let wanted = entry.filter(|_| name.mode & 3 != 0);
        if wanted.is_some() && name.flipped && bustup_slot.is_none() {
            return false;
        }
        if u32::from(name.window) == MAP_NAME {
            // The same CLOSE or START / parameter / OPEN to window 5. Its
            // parameter's y is -0x8000, the default, unless the Voice Only
            // branch set 0xB8; frames are 0, so the plate holds until a later
            // source-0 command with bit 3 hides it: the talk's end hides
            // window 6 only.
            let Some(entry) = wanted else {
                self.send(tick, MAP_NAME, message::CLOSE, None);
                return true;
            };
            let param = window::NameDispParam::from_talk(name, entry, bustup_slot, file_slot);
            self.send(tick, MAP_NAME, message::START, None);
            let mut delivered = false;
            for process in &mut self.processes {
                if process.id == MAP_NAME
                    && let WindowProcessState::MapName(window) = &mut process.state
                {
                    window.set_talk_name_parameter(name, param);
                    delivered = true;
                }
            }
            if delivered {
                self.send(tick, MAP_NAME, message::OPEN, None);
            } else {
                // Messages 7 and 0x0B to a window that could not start.
                self.result = WINDOW_RESULT_ABSENT;
            }
            return true;
        }
        self.talk_name_routed = true;
        let Some(entry) = wanted else {
            self.send(tick, NAME_DISP, message::CLOSE, None);
            return true;
        };
        let param = window::NameDispParam::from_talk(name, entry, bustup_slot, file_slot);
        self.send(tick, NAME_DISP, message::START, None);
        let mut delivered = false;
        for process in &mut self.processes {
            if process.id == NAME_DISP
                && let WindowProcessState::NameDisp(window) = &mut process.state
            {
                window.set_parameter(param);
                delivered = true;
            }
        }
        if delivered {
            self.send(tick, NAME_DISP, message::OPEN, None);
        } else {
            // Messages 7 and 0x0B to a window that could not start.
            self.result = WINDOW_RESULT_ABSENT;
        }
        true
    }

    fn start_process(&mut self, tick: u64, id: u32, param: Option<&WindowParam>) -> bool {
        let Some(class) = window::class(id) else {
            self.note_refusal(tick, id, message::START, None, RefusalReason::NoSuchProcess);

            return false;
        };
        if id == window::OBI_ID {
            self.note_refusal(
                tick,
                id,
                message::START,
                Some(class.name),
                RefusalReason::OwnedElsewhere,
            );
            return false;
        }
        if !(self.overlay_running(class.overlay)
            || (id == 19 && self.overlay_running(window::Overlay::Field)))
        {
            self.note_refusal(
                tick,
                id,
                message::START,
                Some(class.name),
                RefusalReason::OverlayUnavailable,
            );
            return false;
        }
        let state = match id {
            // Title takes precedence, then Field.
            19 => WindowProcessState::SaveLoad(SaveLoadRuntime::new(
                if self.overlay_running(window::Overlay::Title) {
                    super::save_load_window::Mode::Load
                } else {
                    super::save_load_window::Mode::Save
                },
                self.opened + 1,
            )),
            1 => WindowProcessState::Mission(mission_window::MissionWindow::default()),
            10 => WindowProcessState::FieldItemGet(field_item_get::ItemGetWindow::default()),
            12 => WindowProcessState::Lottery(lottery_window::LotteryWindow::default()),
            17 => WindowProcessState::Training(training_window::TrainingWindow::new(
                self.session_training_weapon,
                self.session_training_states,
            )),
            26 => WindowProcessState::Clock(clock_window::ClockWindow::default()),
            7 => {
                let mut window = item_select_window::ItemSelectWindow::default();
                window.set_session(
                    &self.session_item_rows,
                    self.session_item_money.unwrap_or(self.session_money),
                );
                WindowProcessState::ItemSelect(window)
            }
            22 => {
                let mut window = friend_dictionary_window::FriendDictionaryWindow::default();
                window.set_rows(&self.session_dictionary_rows);
                WindowProcessState::FriendDictionary(window)
            }
            9 => {
                let param = match param {
                    Some(WindowParam::MessageBox(param)) => *param,
                    _ => super::window::MessageBoxParam::defaults(),
                };
                let mut window = MessageBoxWindow::new(param);
                window.widescreen = self.session_widescreen;
                WindowProcessState::MessageBox(window)
            }
            6 => WindowProcessState::NameDisp(NameDispWindow::default()),
            5 => {
                let mut window = window_camp::MapNameWindow::default();
                window.live_map = self.session_map;
                window.widescreen = self.session_widescreen;
                WindowProcessState::MapName(window)
            }
            _ if window_camp::program(id).is_some() => {
                let mut window = window_camp::CampStyleWindow::for_window(id);
                if id == 18 {
                    window.warp_base_seed = self.session_warp_base;
                    window.warp_icons_seed = self.session_warp_icons;
                }
                if id == 18 {
                    window.set_warp_session(
                        self.session_warp_location,
                        self.session_warp_blocked,
                        self.session_warp_fade,
                    );
                    window.set_warp_selected(&self.session_warp_selected);
                    window.set_warp_geometry(&self.session_warp_geometry);
                    window.set_warp_navigable(&self.session_warp_cursor_ids);
                }
                // The manager reads the live party and money when it is
                // created, not from the parameter.
                window.set_party_protection(self.session_party_protected);
                window.set_session(&self.session_party, self.session_money);
                window.set_face_selectors(&self.session_face_selectors);
                if self.session_party_roster.is_empty() && self.session_party_members.is_empty() {
                    window
                        .set_party_roster(&self.session_recruited, self.session_current_character);
                } else {
                    window.set_party_roster_entries(
                        &self.session_party_roster,
                        &self.session_party_members,
                        self.session_current_character,
                    );
                }
                WindowProcessState::CampStyle(Box::new(window))
            }
            _ => {
                self.note_refusal(
                    tick,
                    id,
                    message::START,
                    Some(class.name),
                    RefusalReason::RunNotSimulated,
                );
                WindowProcessState::Opaque(OpaqueWindow::default())
            }
        };
        self.processes.push(WindowProcess {
            id,
            state,
            opened_tick: tick,
            local_tiles: None,
            text: if id == 18 {
                self.session_warp_name.clone().into_iter().collect()
            } else {
                Vec::new()
            },
        });
        self.opened = self.opened.saturating_add(1);

        true
    }

    pub fn run(
        &mut self,
        tick: u64,
        sync: f32,
        input: Option<WindowInput>,
        auto_confirm: Option<u32>,
    ) {
        self.run_with_random(tick, sync, input, auto_confirm, None);
    }

    /// World-owned form used by lottery window 12 so its draws advance the
    /// same afx RNG stream as scripts and field systems.
    pub fn run_with_random(
        &mut self,
        tick: u64,
        sync: f32,
        input: Option<WindowInput>,
        auto_confirm: Option<u32>,
        mut random: Option<&mut crate::rng::EngineRandom>,
    ) {
        let save_load_pad = std::mem::take(&mut self.save_load_pad);
        self.delivered_save_load_pad = save_load_pad;
        let held_pad = std::mem::take(&mut self.held_pad);
        let mut input = input;
        // Which of the two supplied it, so the report can say whether the run
        // completed on a player or on the knob.
        let mut from_policy = false;
        if input.is_none()
            && let Some(after) = auto_confirm
            && let Some(wanted) = self
                .processes
                .iter()
                .filter(|process| auto_confirm_due(process, after))
                .find_map(WindowProcess::wanted_input)
        {
            self.auto_confirms = self.auto_confirms.saturating_add(1);
            input = Some(wanted);
            from_policy = true;
        }
        let mut se = Vec::new();
        let mut sounds = Vec::new();
        let mut transitions = Vec::new();
        // Every window whose Run answers non-zero is deleted on the spot, in
        // the same pass.
        let mut answered = Vec::new();
        for (index, process) in self.processes.iter_mut().enumerate() {
            let mut run_answer = false;
            let before = stage_of(process);
            let cursor_moving = self.card_cursors.iter().any(|owner| {
                owner.window == process.id
                    && owner.opened_tick == process.opened_tick
                    && owner.cursor.moving()
            });
            // The words a card cursor hands its stop window's push: without
            // a new confirm while the cursor stands off the screen. Words a
            // window reads itself (cards, the mission detail, the shop's
            // money) stay whole.
            let cursor_pad = if self.card_cursors.iter().any(|owner| {
                owner.window == process.id
                    && owner.opened_tick == process.opened_tick
                    && owner.offscreen
            }) {
                super::list_navigation::drop_offscreen_confirm(save_load_pad.0, save_load_pad.1)
            } else {
                save_load_pad
            };
            // A physical Run whose only button the cursor dropped: the
            // window reads empty words, and the session's copy of that same
            // press must not stand in for them.
            let words_emptied = save_load_pad != (0, 0) && cursor_pad == (0, 0);
            match &mut process.state {
                WindowProcessState::SaveLoad(window) => {
                    window.run(save_load_pad.0, save_load_pad.1);
                    for sound in window.model.take_sounds() {
                        use super::save_load_window::Sound;
                        use super::window::WindowSeReason;
                        se.push(WindowSe {
                            bank: 0,
                            id: sound.id(),
                            reason: match sound {
                                Sound::Cursor => WindowSeReason::CampCursor,
                                Sound::Decide => WindowSeReason::CampDecide,
                                Sound::Cancel => WindowSeReason::CampCancel,
                                Sound::Warning => WindowSeReason::CampWarning,
                                Sound::Complete => WindowSeReason::SaveLoadComplete,
                            },
                        });
                    }
                    // The memory card copies the held, repeat and new-press
                    // words and clears none of them, so the Run's input stays
                    // for the windows after it.
                }
                WindowProcessState::Mission(window) => {
                    let delivered = input
                        .filter(|_| !cursor_moving && !words_emptied && window.accepting_input());
                    // The card cursor and the mission manager read the repeat
                    // and new-press words themselves and clear nothing; L2/R2
                    // page from the same words.
                    let pad = if !cursor_moving && window.accepting_input() {
                        cursor_pad
                    } else {
                        (0, 0)
                    };
                    window.run_with_pad(sync, delivered, pad);
                    for id in window.take_sounds() {
                        se.push(WindowSe {
                            bank: 0,
                            id: u32::from(id),
                            reason: match id {
                                0 => super::window::WindowSeReason::Move,
                                1 => super::window::WindowSeReason::Confirm,
                                2 => super::window::WindowSeReason::Cancel,
                                _ => super::window::WindowSeReason::CampOpen,
                            },
                        });
                    }
                    // Live words decided the Run and the input was left alone;
                    // only a queued or policy press is taken.
                    if delivered.is_some() && pad == (0, 0) {
                        input = None;
                    }
                }
                WindowProcessState::FieldItemGet(window) => {
                    // The item get card reads held confirm itself. A Run with
                    // live words has its press there, so the Run's input is
                    // then the same press (or a queued one for a later
                    // window) and is neither used nor taken here; only a
                    // queued or policy Confirm in a wordless Run is.
                    let live_words = save_load_pad != (0, 0);
                    let delivered = input.filter(|button| {
                        !live_words && window.accepting_input() && *button == WindowInput::Confirm
                    });
                    window.run(
                        sync,
                        delivered,
                        held_pad & crate::pad::confirm_button() != 0,
                    );
                    // The window answers 1 once its manager does: item get
                    // answers 1 in the Run its exit animation ends with no
                    // failure talk, or in the Run after the failure talk
                    // ended; a suspended window answers 0.
                    run_answer = window.phase == field_item_get::ItemGetPhase::Finished
                        && window.window_status() & 2 == 0;
                    for id in window.take_sounds() {
                        se.push(WindowSe {
                            bank: 0,
                            id: u32::from(id),
                            reason: match id {
                                0 => super::window::WindowSeReason::Move,
                                1 => super::window::WindowSeReason::Confirm,
                                2 => super::window::WindowSeReason::Cancel,
                                _ => super::window::WindowSeReason::Open,
                            },
                        });
                    }
                    if delivered.is_some() {
                        input = None;
                    }
                }
                WindowProcessState::ItemSelect(window) => {
                    // The shop and present lists are card cursor windows:
                    // they read the repeat and new-press words themselves and
                    // clear nothing, and the shop's money window reads the
                    // new-press confirm itself. With live words the push comes
                    // from them, so every open window sees the press; the
                    // Run's input is then the same press (or a queued one for
                    // a later window) and is neither used nor taken. A
                    // wordless Run takes the queued or policy input as before.
                    let live = !cursor_moving && window.accepting_input();
                    let live_words = save_load_pad != (0, 0);
                    let (pressed, repeated) = if live { cursor_pad } else { (0, 0) };
                    let delivered = if !live {
                        None
                    } else if live_words {
                        super::list_navigation::camp_cursor_input(pressed, repeated)
                    } else {
                        input.filter(|button| {
                            matches!(
                                button,
                                WindowInput::Up
                                    | WindowInput::Down
                                    | WindowInput::PreviousTab
                                    | WindowInput::NextTab
                                    | WindowInput::Confirm
                                    | WindowInput::Cancel
                            )
                        })
                    };
                    let money_confirm = save_load_pad.0 & crate::pad::confirm_button() != 0;
                    let detail_consumed = window.run_with_pad_words(
                        sync,
                        delivered,
                        pressed,
                        repeated,
                        money_confirm,
                    );
                    for sound in window.take_sounds() {
                        let (id, reason) = match sound {
                            item_select_window::ItemSelectSound::Cursor => {
                                (0, super::window::WindowSeReason::CampCursor)
                            }
                            item_select_window::ItemSelectSound::Decide => {
                                (1, super::window::WindowSeReason::CampDecide)
                            }
                            item_select_window::ItemSelectSound::WinMove => {
                                (15, super::window::WindowSeReason::CampWindowMove)
                            }
                            item_select_window::ItemSelectSound::Cancel => {
                                (2, super::window::WindowSeReason::CampCancel)
                            }
                            item_select_window::ItemSelectSound::Warning => {
                                (3, super::window::WindowSeReason::CampWarning)
                            }
                            item_select_window::ItemSelectSound::MoneyUp => (
                                super::camp_windows::MONEY_COUNT_UP_SE.id,
                                super::window::WindowSeReason::Open,
                            ),
                            item_select_window::ItemSelectSound::MoneyDown => (
                                super::camp_windows::MONEY_COUNT_DOWN_SE.id,
                                super::window::WindowSeReason::Open,
                            ),
                        };
                        se.push(WindowSe {
                            bank: 0,
                            id,
                            reason,
                        });
                    }
                    if !live_words && (delivered.is_some() || detail_consumed) {
                        input = None;
                    }
                }
                WindowProcessState::Lottery(window) => {
                    if let Some(random) = random.as_deref_mut() {
                        if window.phase == lottery_window::LotteryPhase::Waiting {
                            let effects = window.start(self.session_lottery_lucky, random);
                            if effects.sound == Some(lottery_window::LotterySound::Open) {
                                se.push(WindowSe {
                                    bank: 0,
                                    id: 15,
                                    reason: super::window::WindowSeReason::CampOpen,
                                });
                            }
                            if effects != lottery_window::LotteryEffects::default() {
                                self.lottery_effects.push(effects);
                            }
                        }
                        // The lottery card reads new-press confirm
                        // itself, so no earlier window can take the press
                        // from it. With live words the Run's input is that
                        // press (or a queued one for a later window): neither
                        // used nor taken here.
                        let live_words = save_load_pad != (0, 0);
                        let delivered = input.filter(|button| {
                            !live_words
                                && window.accepting_input()
                                && *button == WindowInput::Confirm
                        });
                        let confirm_pressed = window.accepting_input()
                            && save_load_pad.0 & crate::pad::confirm_button() != 0;
                        let effects =
                            window.run_with_confirm(sync, delivered, confirm_pressed, random);
                        if let Some(sound) = effects.sound {
                            let (id, reason) = match sound {
                                lottery_window::LotterySound::Open => {
                                    (15, super::window::WindowSeReason::CampOpen)
                                }
                                lottery_window::LotterySound::Reveal => {
                                    (1, super::window::WindowSeReason::LotteryReveal)
                                }
                                lottery_window::LotterySound::Win => {
                                    (8, super::window::WindowSeReason::LotteryWin)
                                }
                                lottery_window::LotterySound::Lose => {
                                    (3, super::window::WindowSeReason::LotteryLose)
                                }
                            };
                            se.push(WindowSe {
                                bank: 0,
                                id,
                                reason,
                            });
                        }
                        if effects != lottery_window::LotteryEffects::default() {
                            self.lottery_effects.push(effects);
                        }
                        if delivered.is_some() {
                            input = None;
                        }
                    }
                }
                WindowProcessState::Training(window) => {
                    let delivered = input.filter(|button| {
                        !cursor_moving
                            && !words_emptied
                            && window.accepting_input()
                            && matches!(
                                button,
                                WindowInput::Up
                                    | WindowInput::Down
                                    | WindowInput::PreviousTab
                                    | WindowInput::NextTab
                                    | WindowInput::Confirm
                                    | WindowInput::Cancel
                            )
                    });
                    // The card cursor reads the repeat and new-press words
                    // itself and clears nothing; L2/R2 page from the same
                    // words.
                    let pad = if !cursor_moving && window.accepting_input() {
                        cursor_pad
                    } else {
                        (0, 0)
                    };
                    for sound in window.run_with_pad(sync, delivered, pad) {
                        let (id, reason) = match sound {
                            training_window::TrainingSound::Open => {
                                (15, super::window::WindowSeReason::CampOpen)
                            }
                            training_window::TrainingSound::Move => {
                                (0, super::window::WindowSeReason::TrainingMove)
                            }
                            training_window::TrainingSound::Decide => {
                                (1, super::window::WindowSeReason::TrainingDecide)
                            }
                            training_window::TrainingSound::Cancel => {
                                (2, super::window::WindowSeReason::TrainingCancel)
                            }
                            training_window::TrainingSound::Error => {
                                (3, super::window::WindowSeReason::TrainingError)
                            }
                        };
                        se.push(WindowSe {
                            bank: 0,
                            id,
                            reason,
                        });
                    }
                    // Live words decided the Run and the input was left alone;
                    // only a queued or policy press is taken.
                    if delivered.is_some() && pad == (0, 0) {
                        input = None;
                    }
                }
                WindowProcessState::Clock(window) => {
                    window.run(
                        sync,
                        self.session_clock_ticks,
                        self.session_clock_invalidated,
                    );
                    for _ in 0..window.take_move_sounds() {
                        se.push(WindowSe {
                            bank: 0,
                            id: 15,
                            reason: super::window::WindowSeReason::CampWindowMove,
                        });
                    }
                }
                WindowProcessState::FriendDictionary(window) => {
                    let delivered = input.filter(|button| {
                        window.accepting_input()
                            && matches!(
                                button,
                                WindowInput::Up
                                    | WindowInput::Down
                                    | WindowInput::PreviousTab
                                    | WindowInput::NextTab
                                    | WindowInput::Confirm
                                    | WindowInput::Cancel
                            )
                    });
                    // The card cursor, the dictionary detail and the complete
                    // window read the repeat and new-press words themselves
                    // and clear nothing; L2/R2 page from the same words, the
                    // tab input is L1/R1.
                    let pad = if window.accepting_input() {
                        save_load_pad
                    } else {
                        (0, 0)
                    };
                    window.run_with_pad(sync, delivered, pad);
                    for sound in window.take_sounds() {
                        let (id, reason) = match sound {
                            friend_dictionary_window::FriendDictionarySound::Cursor => {
                                (0, super::window::WindowSeReason::CampCursor)
                            }
                            friend_dictionary_window::FriendDictionarySound::Decide => {
                                (1, super::window::WindowSeReason::CampDecide)
                            }
                            friend_dictionary_window::FriendDictionarySound::Cancel => {
                                (2, super::window::WindowSeReason::CampCancel)
                            }
                            friend_dictionary_window::FriendDictionarySound::Warning => {
                                (3, super::window::WindowSeReason::CampWarning)
                            }
                            friend_dictionary_window::FriendDictionarySound::WindowMove => {
                                (15, super::window::WindowSeReason::CampWindowMove)
                            }
                        };
                        se.push(WindowSe {
                            bank: 0,
                            id,
                            reason,
                        });
                    }
                    // Live words decided the Run and the input was left alone;
                    // only a queued or policy press is taken.
                    if delivered.is_some() && pad == (0, 0) {
                        input = None;
                    }
                }
                WindowProcessState::MessageBox(window) if window.refuses_build() => {
                    // No text slot: the Run answers 1 and the box is deleted
                    // (the deletion's releases come from `delete_process`).
                    run_answer = true;
                }
                WindowProcessState::MessageBox(window) => {
                    // The message box reads the repeat and new-press words
                    // itself and clears neither. With live words the Run's
                    // input is that press (or a queued one for a later
                    // window): neither used nor taken here. A wordless Run's
                    // queued or policy input is.
                    let live_words = save_load_pad != (0, 0);
                    let delivered = if window.accepting_input() && !live_words {
                        input
                    } else {
                        None
                    };
                    let pad = if window.accepting_input() {
                        save_load_pad
                    } else {
                        (0, 0)
                    };
                    // Its stick-as-dpad stores are plain writes with no saved
                    // copy.
                    let mut stick_dpad = Vec::new();
                    let deleting = window.stage == super::window::box_stage::DELETING;
                    window.run_with_stick_dpad(sync, delivered, pad, &mut se, &mut stick_dpad);
                    if deleting && window.stage == super::window::box_stage::FINISHED {
                        // Stage 5 deletes the box, which clears its text
                        // (both id 0x16).
                        self.text_ops.extend(message_box_text_release());
                    }
                    self.stick_dpad_writes
                        .extend(stick_dpad.into_iter().map(StickDpadWrite::Store));
                    if delivered.is_some() {
                        input = None;
                    }
                }
                // Both plates run their process every Run, and the window
                // answers 1 once the live one is at state 0.
                WindowProcessState::NameDisp(window) => {
                    run_answer = window.run(sync);
                }
                WindowProcessState::CampStyle(window) => {
                    // Every class reads the Run's words itself and clears
                    // nothing: the cursors, the warp's free cursor, window
                    // 20's notices, party select's sort and the cards. With
                    // live words the push comes from them, so every open
                    // window sees the press; the Run's input is then the same
                    // press (or a queued one for a later window) and is
                    // neither used nor taken. A wordless Run takes the queued
                    // or policy input as before.
                    let live = !cursor_moving && window.accepting_input();
                    let live_words = save_load_pad != (0, 0);
                    let delivered = if !live {
                        None
                    } else if live_words {
                        window.pad_input(cursor_pad.0, cursor_pad.1)
                    } else {
                        input.filter(|button| window.accepts_input(*button))
                    };
                    // The lists page L2/R2 and the castle steps floors from
                    // the live words.
                    let list_pad = if live { cursor_pad } else { (0, 0) };
                    let reads_pad_words = window.card_reads_pad_words();
                    window.run_input_with_card_pad(
                        sync,
                        delivered,
                        &mut se,
                        list_pad.0,
                        list_pad,
                        window_camp::CardPad {
                            held: held_pad,
                            pressed: save_load_pad.0,
                        },
                    );
                    // The window's answer: -1 without a manager, else its
                    // manager's (money, event character in/out and event item
                    // get can answer non-zero; the other field classes always
                    // answer 0).
                    run_answer = window.run_answer;
                    if process.id == 18 {
                        if let Some(base) = &mut window.warp_base {
                            if window.frame == window_camp::camp_state::ON
                                && !window.warp_fade_working
                                && !window.warp_blocked
                                && let Some(source) = &self.session_warp_region
                            {
                                base.work(&source.points, |flag| {
                                    self.session_warp_name_points.iter().any(|point| {
                                        let map = u32::from(point.map);
                                        let unvisited = match point.map {
                                            1..=0xDD => Some(6999 + map),
                                            0x3E9..=0x475 => Some(3791 + map),
                                            0x7D1..=0x885 => Some(5219 + map),
                                            _ => None,
                                        };
                                        unvisited == Some(flag) && point.unvisited
                                    })
                                });
                                base.cursor_orbit.run(base.cursor(), base.home.is_some());
                                window.warp_name_map = match base.name() {
                                    Some(crate::world::game_mode::MapName::Point(map)) => Some(map),
                                    _ => None,
                                };
                            }
                        }
                        if let Some(position) = window.warp_name_probe.take() {
                            window.warp_name_map = super::warp::hovered_name(
                                &self.session_warp_name_points,
                                position.map(f32::from),
                            );
                        }
                    }
                    if delivered.is_some() {
                        if !reads_pad_words && !live_words {
                            input = None;
                        }
                        window.closed_by_policy = from_policy && !live_words;
                    }
                }
                WindowProcessState::MapName(window) => {
                    // A map name plate that is not suspended and not at state
                    // 0 answers 1 without processing once the displayed map
                    // differs from the one it showed. A session with no
                    // displayed map publishes 0 for it, which names no map, so
                    // it is not compared.
                    run_answer = if !window.suspended
                        && window.phase != window_camp::NamePlatePhase::Dead
                        && window.live_map != 0
                        && window.map != window.live_map
                    {
                        true
                    } else {
                        // Process, then 1 once state 0.
                        window.run_sync(sync) != 0
                    };
                }
                WindowProcessState::Opaque(window) => {
                    window.runs = window.runs.saturating_add(1);
                }
            }
            let after = stage_of(process);
            if before != after {
                transitions.push((process.id, before, after));
            }
            note_stick_dpad(
                process,
                &mut self.stick_dpad_holders,
                &mut self.stick_dpad_writes,
            );
            for request in se.drain(..) {
                sounds.push((process.id, request));
            }
            if run_answer {
                answered.push(index);
            }
        }
        for (id, request) in sounds {
            self.note_sound(tick, id, request);
        }
        for (id, from, to) in transitions {
            self.note_transition(tick, id, from, to);
        }
        // Deletion after the pass: no window's Run here reads the list, so
        // this removes the same processes in the same Run.
        for index in answered.into_iter().rev() {
            self.delete_process(index);
        }
    }

    fn note_transition(&mut self, tick: u64, window: u32, from: u32, to: u32) {
        if from == to {
            return;
        }
        if self.transitions.len() < TRANSITION_LIMIT {
            self.transitions.push(WindowTransition {
                tick,
                window,
                from,
                to,
            });
        } else {
            self.transitions_dropped = self.transitions_dropped.saturating_add(1);
        }
    }

    /// Transfer every live callback once; a full report history never mutes playback.
    pub fn take_sounds(&mut self) -> Vec<(u64, u32, WindowSe)> {
        std::mem::take(&mut self.pending_sounds)
    }

    fn note_sound(&mut self, tick: u64, window: u32, request: WindowSe) {
        self.pending_sounds.push((tick, window, request));
        if self.sounds.len() < TRANSITION_LIMIT {
            self.sounds.push((tick, window, request));
        } else {
            self.sounds_dropped = self.sounds_dropped.saturating_add(1);
        }
    }

    fn note_refusal(
        &mut self,
        tick: u64,
        window: u32,
        message_number: i32,
        class: Option<&'static str>,
        reason: RefusalReason,
    ) {
        if let Some(existing) = self
            .refusals
            .iter_mut()
            .find(|row| row.window == window && row.reason == reason)
        {
            existing.count = existing.count.saturating_add(1);
            return;
        }
        if self.refusals.len() >= REFUSAL_LIMIT {
            self.refusals_dropped = self.refusals_dropped.saturating_add(1);
            return;
        }
        self.refusals.push(WindowRefusal {
            window,
            message: message_number,
            class,
            reason,
            first_tick: tick,
            count: 1,
        });
    }
}

/// Deliver one message to a live window, returning the window's own `v0`.
fn deliver(process: &mut WindowProcess, message_number: i32, param: Option<&WindowParam>) -> bool {
    match &mut process.state {
        WindowProcessState::SaveLoad(window) => {
            match message_number {
                message::SET_PARAMETER => {
                    if let Some(WindowParam::MemoryCard { load }) = param {
                        return window.set_load_parameter(*load).is_ok();
                    }
                }
                3 => window.flags |= 1,
                4 => window.flags &= !1,
                message::SUSPEND => window.flags |= 2,
                message::RESUME => window.flags &= !2,
                _ => {}
            }
            true
        }
        WindowProcessState::Mission(window) => window.send(message_number),
        WindowProcessState::FieldItemGet(window) => {
            if message_number == message::SET_PARAMETER {
                window.set_parameter(param);
                true
            } else {
                window.send(message_number)
            }
        }
        WindowProcessState::ItemSelect(window) => {
            if message_number == message::SET_PARAMETER {
                window.set_parameter(param);
                return true;
            }
            window.send(message_number)
        }
        WindowProcessState::FriendDictionary(window) => window.send(message_number),
        WindowProcessState::Lottery(window) => window.send(message_number),
        WindowProcessState::Training(window) => window.send(message_number),
        WindowProcessState::Clock(_) => true,
        WindowProcessState::MessageBox(window) => {
            if message_number == message::SET_PARAMETER {
                // The rebuilt box keeps the live display bit the manager set.
                let widescreen = window.widescreen;
                if let Some(WindowParam::MessageBox(param)) = param {
                    *window = MessageBoxWindow::new(*param);
                } else {
                    *window = MessageBoxWindow::new(super::window::MessageBoxParam::defaults());
                }
                window.widescreen = widescreen;
                return true;
            }
            window.send(message_number)
        }
        // 3 and 4 set the live plate's show state, 7 stores the parameter, 8
        // and 9 the suspend byte, 0x0B is Show and 0x0C is Hide.
        WindowProcessState::NameDisp(window) => window.send(message_number, param),

        WindowProcessState::CampStyle(window) => {
            if message_number == message::SET_PARAMETER {
                window.set_parameter(param);
            }
            window.send(message_number)
        }

        WindowProcessState::MapName(window) => {
            if message_number == message::SET_PARAMETER {
                window.set_parameter(param);
            }
            window.send(message_number)
        }
        WindowProcessState::Opaque(window) => match message_number {
            3 => {
                window.flags |= 1;
                true
            }
            4 => {
                window.flags &= !1;
                true
            }
            message::SUSPEND => {
                window.flags |= 2;
                true
            }
            message::RESUME => {
                window.flags &= !2;
                true
            }
            _ => true,
        },
    }
}

/// Whether this window's manager is between the store that saved the stick-as-dpad byte and
/// the one that writes it back, and whether the save also wrote 1. Every manager here saves
/// when its frame state reaches 2 (frame in) and restores when it reaches -2 (frame out); the
/// memory card saves when it starts and restores when it clears. Money (2), item get (10),
/// lottery (12), warp (18), friend get (23), clock (26), map name and character name have no
/// such store.
fn stick_dpad_hold(process: &WindowProcess) -> Option<bool> {
    match &process.state {
        // The memory card saves when it starts; its clear runs when the exit
        // stage publishes the result and when it is freed.
        WindowProcessState::SaveLoad(window) => (window.result == 0).then_some(true),
        // The mission manager saves always and writes 1 only for the list;
        // frame out restores either way.
        WindowProcessState::Mission(window) => matches!(
            window.phase,
            mission_window::MissionPhase::Entering | mission_window::MissionPhase::Active
        )
        .then_some(window.current_mission == 0),
        // The shop, and the present managers (present, bookshelf, library,
        // gramophone): frame in / frame out.
        WindowProcessState::ItemSelect(window) => matches!(
            window.phase,
            item_select_window::ItemSelectPhase::Entering
                | item_select_window::ItemSelectPhase::Active
                | item_select_window::ItemSelectPhase::Decided
        )
        .then_some(true),
        // Training: frame in / frame out.
        WindowProcessState::Training(window) => matches!(
            window.phase,
            training_window::TrainingPhase::Entering | training_window::TrainingPhase::Active
        )
        .then_some(true),
        // Friend dictionary: frame in / frame out.
        WindowProcessState::FriendDictionary(window) => matches!(
            window.phase,
            friend_dictionary_window::DictionaryPhase::Entering
                | friend_dictionary_window::DictionaryPhase::List
                | friend_dictionary_window::DictionaryPhase::Detail
                | friend_dictionary_window::DictionaryPhase::Complete
        )
        .then_some(true),
        // Party select, event character in/out and event item get: frame in /
        // frame out.
        WindowProcessState::CampStyle(window) => (window.frame == window_camp::camp_state::ON
            && window
                .program
                .is_some_and(|row| matches!(row.window, 13 | 20 | 24)))
        .then_some(true),
        WindowProcessState::FieldItemGet(_)
        | WindowProcessState::MessageBox(_)
        | WindowProcessState::Lottery(_)
        | WindowProcessState::Clock(_)
        | WindowProcessState::NameDisp(_)
        | WindowProcessState::MapName(_)
        | WindowProcessState::Opaque(_) => None,
    }
}

/// Queue the stick-as-dpad store a manager made when it crossed its saving or restoring call
/// since the last look.
fn note_stick_dpad(
    process: &WindowProcess,
    holders: &mut Vec<(u32, u64)>,
    writes: &mut Vec<StickDpadWrite>,
) {
    let key = (process.id, process.opened_tick);
    let held = holders.contains(&key);
    match stick_dpad_hold(process) {
        Some(set) if !held => {
            holders.push(key);
            writes.push(StickDpadWrite::Save {
                window: key.0,
                opened_tick: key.1,
                set,
            });
        }
        None if held => {
            holders.retain(|holder| *holder != key);
            writes.push(StickDpadWrite::Restore {
                window: key.0,
                opened_tick: key.1,
            });
        }
        _ => {}
    }
}

/// The message box deletion's text releases: clear id 0x16's messages and its text cache.
fn message_box_text_release() -> [super::text_pool::TextPoolOp; 2] {
    use super::text_pool::{MESSAGE_BOX_TEXT_ID, TextPoolOp};
    [
        TextPoolOp::ClearById(i32::from(MESSAGE_BOX_TEXT_ID)),
        TextPoolOp::ClearTextCache(i32::from(MESSAGE_BOX_TEXT_ID)),
    ]
}

fn stage_of(process: &WindowProcess) -> u32 {
    match &process.state {
        WindowProcessState::SaveLoad(window) => window.stage(),
        WindowProcessState::MessageBox(window) => window.stage,
        WindowProcessState::Mission(window) => window.phase as u32,
        WindowProcessState::FieldItemGet(window) => window.phase as u32,
        WindowProcessState::ItemSelect(window) => window.phase as u32,
        WindowProcessState::FriendDictionary(window) => window.phase as u32,
        WindowProcessState::Lottery(window) => window.phase as u32,
        WindowProcessState::Training(window) => window.phase as u32,
        WindowProcessState::Clock(window) => u32::from(window.framed_in()),
        WindowProcessState::NameDisp(window) => u32::from(window.finished),
        WindowProcessState::CampStyle(window) => window.stage(),
        WindowProcessState::MapName(window) => {
            u32::from(window.visible) | (u32::from(window.hidden) << 1)
        }
        WindowProcessState::Opaque(window) => u32::from(window.flags),
    }
}

fn window_status(process: &WindowProcess) -> i32 {
    match &process.state {
        WindowProcessState::SaveLoad(window) => i32::from(window.flags & 3),
        WindowProcessState::Mission(window) => window.window_status(),
        WindowProcessState::FieldItemGet(window) => window.window_status(),
        WindowProcessState::MessageBox(window) => window.window_status(),
        WindowProcessState::ItemSelect(window) => window.window_status(),
        WindowProcessState::FriendDictionary(window) => window.window_status(),
        WindowProcessState::Lottery(window) => window.window_status(),
        WindowProcessState::Training(window) => window.window_status(),
        WindowProcessState::Clock(window) => window.window_status(),
        // The character name window's status.
        WindowProcessState::NameDisp(window) => window.window_status(),
        // The map name plate's status.
        WindowProcessState::MapName(window) => window.window_status(),

        WindowProcessState::CampStyle(window) => window.window_status(),
        WindowProcessState::Opaque(window) => i32::from(window.flags & 3),
    }
}

fn auto_confirm_due(process: &WindowProcess, after: u32) -> bool {
    match &process.state {
        // The policy acts only once the list's entry has played.
        WindowProcessState::ItemSelect(window) => {
            window.phase == item_select_window::ItemSelectPhase::Active
                && window.accepting_input()
                && window.idle_runs >= after
        }
        WindowProcessState::FriendDictionary(window) => {
            window.accepting_input() && window.idle_runs >= after
        }
        WindowProcessState::MessageBox(window) => {
            window.accepting_input() && window.idle_runs >= after
        }
        WindowProcessState::CampStyle(window) => window.close_due(after),
        _ => false,
    }
}

/// The calls a window's manager has made on its cursor.
fn card_cursor_calls(state: &WindowProcessState) -> crate::cursor_orbit::CursorCalls {
    match state {
        WindowProcessState::ItemSelect(window) => window.cursor_calls,
        WindowProcessState::Mission(window) => window.cursor_calls,
        WindowProcessState::Training(window) => window.cursor_calls,
        WindowProcessState::CampStyle(window) => window.cursor_calls,
        _ => crate::cursor_orbit::CursorCalls::default(),
    }
}

/// Whether the windows that held a shown cursor's point have been deleted:
/// the hand then stays, alone, until the window itself is deleted.
fn card_cursor_points_gone(
    state: &WindowProcessState,
    cursor: &crate::cursor_orbit::CampCursor,
) -> bool {
    use super::item_select_window::ItemSelectPhase;
    use super::mission_window::MissionPhase;
    use super::training_window::TrainingPhase;
    match state {
        WindowProcessState::ItemSelect(window) => {
            window.shown
                && (matches!(
                    window.phase,
                    ItemSelectPhase::Exiting | ItemSelectPhase::Finished
                ) || window.list_deleted())
        }
        WindowProcessState::Mission(window) => {
            window.visible()
                && matches!(window.phase, MissionPhase::Exiting | MissionPhase::Finished)
        }
        WindowProcessState::Training(window) => {
            window.shown
                && matches!(
                    window.phase,
                    TrainingPhase::Exiting | TrainingPhase::Finished
                )
        }
        WindowProcessState::CampStyle(window) => {
            window.show == super::window_camp::camp_state::ON
                && match window.program.map(|row| row.window) {
                    Some(24) => window
                        .event_item_replacement
                        .as_ref()
                        .is_none_or(|list| list.exiting || list.finished),
                    Some(13 | 20) => {
                        cursor.hand.deleted()
                            && !window
                                .camp_cards()
                                .into_iter()
                                .flatten()
                                .any(|card| card.visible && card.cursor_only)
                    }
                    _ => false,
                }
        }
        _ => false,
    }
}

/// A newly made cursor starts fresh, with no position, orbit or point; the
/// manager's deletions then play on its hand.
fn run_card_cursor_calls(
    cursor: &mut crate::cursor_orbit::CampCursor,
    calls: crate::cursor_orbit::CursorCalls,
    sync: f32,
    duration: impl Fn(u16) -> Option<u16> + Copy,
) {
    if calls.made != cursor.hand.taken().made {
        *cursor = crate::cursor_orbit::CampCursor::default();
        cursor.hand = crate::cursor_orbit::CursorHand::created(calls.made);
    }
    if calls.made != 0 {
        cursor.hand.run_calls(calls, sync, duration);
    }
}

#[cfg(test)]
#[path = "../../tests/unit/message/window_manager/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../../tests/unit/message/window_manager/card_cursor_hand_tests.rs"]
mod card_cursor_hand_tests;

#[cfg(test)]
#[path = "../../tests/unit/message/window_manager/message_box_display_tests.rs"]
mod message_box_display_tests;

#[cfg(test)]
#[path = "../../tests/unit/message/window_manager/stick_dpad_tests.rs"]
mod stick_dpad_tests;

#[cfg(test)]
#[path = "../../tests/unit/message/window_manager/message_box_text_pool_tests.rs"]
mod message_box_text_pool_tests;
