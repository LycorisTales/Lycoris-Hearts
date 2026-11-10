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

/// One window the corpus asked for that this port does not simulate.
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

/// One store a window made to Radi+0x580, the byte that lets
/// CRadiPad::ReadPad OR the left stick's directions into the held word
/// (USA2BE0F8..2BE188). The byte is the world's; the stores wait here in
/// order until [`WindowRuntime::settle_stick_as_dpad`] applies them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum StickDpadWrite {
    /// winFrameIn (or the memory card's winInit) copies the byte into its
    /// manager and, when `set`, writes 1.
    Save {
        window: u32,
        opened_tick: u64,
        set: bool,
    },
    /// winFrameOut (or the memory card's Clear) writes the manager's copy
    /// back.
    Restore { window: u32, opened_tick: u64 },
    /// A plain store: CMessageBoxWindow::Run 2FFF88 / 3001E8 and
    /// CTalk::_CbWaitSelect 2F2360 / 2F248C, _CbWaitSelect2 2F1E18 / 2F1FE4.
    Store(u8),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct WindowRuntime {
    processes: Vec<WindowProcess>,
    card_cursors: Vec<super::window::WindowCursor>,
    save_load_pad: (u16, u16),
    /// Radi's single pad/repeat sample remains readable by native overlay
    /// bodies after generic windows consume the queued delivery.
    delivered_save_load_pad: (u16, u16),
    /// The Run's held pad word (Radi+0x528), for window bodies that read it
    /// directly. Set before each Run and consumed by it.
    #[serde(skip)]
    held_pad: u16,
    /// Radi+0x580 stores the windows made and the world has not applied yet,
    /// oldest first.
    stick_dpad_writes: Vec<StickDpadWrite>,
    /// `(window, opened tick)` of each manager between the store that saved
    /// Radi+0x580 and the one that writes it back.
    stick_dpad_holders: Vec<(u32, u64)>,
    /// `(window, opened tick, saved byte)`: the manager's copy, once its save
    /// has been applied.
    stick_dpad_saved: Vec<(u32, u64, u8)>,
    /// Native overlay numbers 0..=5. Resident (0) is always available.
    /// The application task owner changes the other bits at load/release.
    running_overlays: u8,

    pub result: i32,
    inputs: Vec<WindowInput>,
    pub inputs_dropped: u64,
    pub inputs_consumed: u64,
    pub opened: u64,
    pub closed: u64,
    /// Every `PlaySe` the live windows asked for this session, as
    /// `(tick, window, request)`, bounded by the same limit as the
    /// transitions.
    pub sounds: Vec<(u64, u32, WindowSe)>,
    pub sounds_dropped: u64,
    /// Undelivered PlaySe callbacks, independent of the bounded diagnostic history.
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
    /// `[[gpBackGround] + 4]`, the displayed map.
    pub session_map: u32,

    pub session_widescreen: bool,
    /// Character ids admitted by the party selector's personal-data bit.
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
                    _ => [None, None, None, None],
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
        }
    }

    /// Set live display option bit 1 for windows whose layout reads it.
    pub fn set_display_mode(&mut self, widescreen: bool) {
        self.session_widescreen = widescreen;
        for process in &mut self.processes {
            match &mut process.state {
                WindowProcessState::MapName(window) => window.widescreen = widescreen,
                // CMessageBoxWindow::Run 2FF538 reads the live bit at its
                // build stage, so a box not yet built takes the new value.
                WindowProcessState::MessageBox(window) => window.widescreen = widescreen,
                _ => {}
            }
        }
    }

    /// Set an id-only selector candidate table, for fixtures that do not own
    /// live personal data.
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
    /// draws and all eight native sort modes compare. `members` are the info
    /// rows of current-party members the friends list does not hold.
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
    /// The shop customer's CShopChrParamWindow facts (R1 panel).
    pub fn set_shop_param_facts(&mut self, facts: Option<item_select_window::ShopParamFacts>) {
        for process in &mut self.processes {
            if let WindowProcessState::ItemSelect(window) = &mut process.state {
                window.set_param_facts(facts.clone());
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
    /// Supply the native training menu's weapon group and paired progress flags.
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
    /// The active native id-7 parameter, used to prepare its source rows.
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
    /// The Run's held pad word (Radi+0x528).
    pub fn set_held_pad(&mut self, held: u16) {
        self.held_pad = held;
    }

    /// Apply the queued Radi+0x580 stores to `byte`, oldest first. The world
    /// calls it before ReadPad and before any of its own managers reads or
    /// writes the byte, so every store lands in the order it was made.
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
        // A manager destroyed without its winFrameOut wrote nothing back.
        let holders = &self.stick_dpad_holders;
        self.stick_dpad_saved
            .retain(|saved| holders.contains(&(saved.0, saved.1)));
    }

    /// Plain Radi+0x580 stores made outside the windows this Run (the talk
    /// selection callbacks), queued behind the stores already waiting.
    pub fn push_stick_dpad_stores(&mut self, stores: Vec<u8>) {
        self.stick_dpad_writes
            .extend(stores.into_iter().map(StickDpadWrite::Store));
    }

    /// Whether any Radi+0x580 store is still waiting for the world.
    #[must_use]
    pub fn stick_dpad_pending(&self) -> bool {
        !self.stick_dpad_writes.is_empty()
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

    /// The single repeat sample shared by native window consumers this Run.
    pub fn current_save_load_pad(&self) -> (u16, u16) {
        self.delivered_save_load_pad
    }
    /// The Run's (new-press, repeat) words (Radi+0x54E, Radi+0x54C) before
    /// the window Run takes them, for the owners that read Radi earlier in
    /// the Run: CTalk::Process (USA2EB310) and its selection callbacks.
    #[must_use]
    pub fn run_pad_words(&self) -> (u16, u16) {
        self.save_load_pad
    }
    /// Actual physical shoulders, not semantic viewer input. Party sort uses
    /// 400/800 (3A21CC/3A2218). The Mission, Training, item-select/shop and
    /// event-item lists test no L1 (and the shop's R1 SwitchParamWindow is
    /// not ported); they page L2/R2 from the raw (new-press, repeat) words
    /// (USA38EAB8, 3A30C0, 2F8CC8, 39A890, 396420 and CCampCursor::Run
    /// 31F1A0), so no shoulder becomes a semantic input for them and a Cross
    /// in the same Run still arrives.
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
        // USA38D4B0: one owner survives the manager's child panel changes.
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
            let held_row = match &process.state {
                WindowProcessState::ItemSelect(window)
                    if window.phase == item_select_window::ItemSelectPhase::Active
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
                WindowProcessState::Mission(window) => {
                    window.snapshot().is_some_and(|s| s.scroll_from.is_some())
                }
                WindowProcessState::Training(window) => window.snapshot().scroll_from.is_some(),
                WindowProcessState::CampStyle(window) => window
                    .event_item_replacement
                    .as_ref()
                    .is_some_and(|s| s.scroll_from.is_some()),
                _ => false,
            };
            match layout.stop(&process.state, self.session_widescreen) {
                Ok(stop) => self.card_cursors[index]
                    .cursor
                    .run_scrolling(stop, sync, scrolling),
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
    ) -> std::io::Result<()> {
        self.save_load_mut()?
            .complete_catalog_with_completed(sequence, result, completed)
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
    /// Called only after the requested native close fade has completed.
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
    }

    /// Queue one session input. The console has no queue — it reads the pad
    /// once a field — so the queue exists only because a viewer's key press and
    /// a Run are not the same clock, and it is bounded.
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
                // The memory card's destructor calls Clear (USA3AED1C ->
                // 3AD934..3AD944), which writes the saved Radi+0x580 back.
                // The other managers restore only in winFrameOut, which the
                // window destructor (317BB8..317BEC: winEnd, then delete)
                // does not call, so their store is simply never made.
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
                self.processes.remove(index);
                self.card_cursors.retain(|owner| owner.window != id);
                self.closed = self.closed.saturating_add(1);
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

    /// USA `CTalk::_CbNameWindow` 2F27C0 for window 6 (`cmd[4]` bit 3
    /// clear). A command with source 0, or whose speaker `GetCharaNo` does
    /// not find, sends CLOSE (2F29F0). Otherwise START, SET_PARAMETER and
    /// OPEN follow (2F29A0..2F29E4), except under the two Voice Only display
    /// modes with no bust-up for the speaker: nothing is sent then and the
    /// answer is `false` (2F2920). `bustup_slot` is `SearchBustup`'s
    /// `(bustup+0x10 >> 6) & 3`; `file_slot` is `CTalk+0xB5`.
    pub fn talk_name_command(
        &mut self,
        tick: u64,
        name: &super::NameWindow,
        entry: Option<super::SpeakerEntry>,
        bustup_slot: Option<u8>,
        file_slot: i8,
    ) -> bool {
        const NAME_DISP: u32 = 6;
        let wanted = entry.filter(|_| name.mode & 3 != 0);
        if wanted.is_some() && name.flipped && bustup_slot.is_none() {
            return false;
        }
        if u32::from(name.window) != NAME_DISP {
            // Window 5 (`cmd[4]` bit 3) is not routed here.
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
            // Messages 7 and 0x0B to a window that could not start (USA
            // 301348).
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
            // USA301CB0 gives Title precedence, then tests Field at301D18.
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
        for process in &mut self.processes {
            let before = stage_of(process);
            let cursor_moving = self.card_cursors.iter().any(|owner| {
                owner.window == process.id
                    && owner.opened_tick == process.opened_tick
                    && owner.cursor.moving()
            });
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
                    if save_load_pad.0 != 0 || save_load_pad.1 != 0 {
                        input = None;
                    }
                }
                WindowProcessState::Mission(window) => {
                    let delivered = input.filter(|_| !cursor_moving && window.accepting_input());
                    // L2/R2 page from the cursor's raw (new-press, repeat) words.
                    let pad = if !cursor_moving && window.accepting_input() {
                        save_load_pad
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
                    if delivered.is_some() {
                        input = None;
                    }
                }
                WindowProcessState::FieldItemGet(window) => {
                    let delivered = input.filter(|button| {
                        window.accepting_input() && *button == WindowInput::Confirm
                    });
                    window.run(sync, delivered, held_pad & crate::pad::CROSS != 0);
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
                    let (pressed, repeated) = if !cursor_moving && window.accepting_input() {
                        save_load_pad
                    } else {
                        (0, 0)
                    };
                    let delivered = input.filter(|button| {
                        !cursor_moving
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
                    let detail_consumed = window.run_with_pads(sync, delivered, pressed, repeated);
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
                    if delivered.is_some() || detail_consumed {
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
                        let delivered = input.filter(|button| {
                            window.accepting_input() && *button == WindowInput::Confirm
                        });
                        // CLotteryCard::Work USA391C64 reads Radi+0x54E &
                        // 0x4000 itself, so no earlier window can take the
                        // press from it.
                        let cross_pressed =
                            window.accepting_input() && save_load_pad.0 & crate::pad::CROSS != 0;
                        let effects = window.run_with_cross(sync, delivered, cross_pressed, random);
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
                    // L2/R2 page from the cursor's raw (new-press, repeat) words.
                    let pad = if !cursor_moving && window.accepting_input() {
                        save_load_pad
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
                    if delivered.is_some() {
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
                    // L2/R2 page from the raw words; the tab input is L1/R1.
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
                    if delivered.is_some() {
                        input = None;
                    }
                }
                WindowProcessState::MessageBox(window) => {
                    // Only the window that reads the pad consumes the input.
                    let delivered = if window.accepting_input() {
                        input
                    } else {
                        None
                    };
                    // CMessageBoxWindow::Run reads Radi+0x54C and +0x54E
                    // itself (USA2FFD4C, 2FFFEC..2FFFFC).
                    let pad = if window.accepting_input() {
                        save_load_pad
                    } else {
                        (0, 0)
                    };
                    // Its Radi+0x580 stores (USA2FFF88, 3001E8) are plain
                    // writes with no saved copy.
                    let mut stick_dpad = Vec::new();
                    window.run_with_stick_dpad(sync, delivered, pad, &mut se, &mut stick_dpad);
                    self.stick_dpad_writes
                        .extend(stick_dpad.into_iter().map(StickDpadWrite::Store));
                    if delivered.is_some() {
                        input = None;
                    }
                }
                // USA CCharaNameDispWindow::Run 2F43C0: both plates run
                // CNameWindowPrimitive::Process 2F4A70 every Run.
                WindowProcessState::NameDisp(window) => {
                    window.run(sync);
                }
                WindowProcessState::CampStyle(window) => {
                    let delivered = input.filter(|button| {
                        !cursor_moving && window.accepting_input() && window.accepts_input(*button)
                    });
                    // The party friends list pages L2/R2 from the raw words.
                    let list_pad = if !cursor_moving && window.accepting_input() {
                        save_load_pad
                    } else {
                        (0, 0)
                    };
                    // Windows 24, 23 and 2 read the held and new-press words
                    // from Radi themselves and clear nothing (USA394B14,
                    // 3913D4, 38CEAC), so the Run's input stays for the
                    // windows after them.
                    let reads_pad_words = window.card_reads_pad_words();
                    window.run_input_with_card_pad(
                        sync,
                        delivered,
                        &mut se,
                        save_load_pad.0,
                        list_pad,
                        window_camp::CardPad {
                            held: held_pad,
                            pressed: save_load_pad.0,
                        },
                    );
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
                        if !reads_pad_words {
                            input = None;
                        }
                        window.closed_by_policy = from_policy;
                    }
                }
                WindowProcessState::MapName(window) => {
                    window.run_sync(sync);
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
        }
        for (id, request) in sounds {
            self.note_sound(tick, id, request);
        }
        for (id, from, to) in transitions {
            self.note_transition(tick, id, from, to);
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
        // USA CCharaNameDispWindow::SendMessage 2F4780: 3 and 4 are SetShow on
        // the live plate, 7 stores the parameter, 8 and 9 the suspend byte,
        // 0x0B is Show and 0x0C is Hide.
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

/// Whether this window's manager is between the store that saved Radi+0x580
/// and the one that writes it back, and whether the save also wrote 1.
/// Every manager here saves in winFrameIn and restores in winFrameOut, both
/// called by CCampStyleWindowBase when its frame state (+0x10) reaches 2 and
/// -2 (OnFrameIn USA317468..31747C, OnFrameOut 3172F0..317300); the memory
/// card saves in winInit and restores in Clear. Money (2), item get (10),
/// lottery (12), warp (18), frend get (23), clock (26), map name and chara
/// name have no such store.
fn stick_dpad_hold(process: &WindowProcess) -> Option<bool> {
    match &process.state {
        // Field_McWindow::CMemoryCardWindowManager::winInit USA3AE918..3AE938
        // (Title_McWindow 389328..389348); Clear 3AD934..3AD944 (388304) runs
        // when state_exit2 publishes the result (3ADC30) and in the
        // destructor (3AED1C).
        WindowProcessState::SaveLoad(window) => (window.result == 0).then_some(true),
        // CMissionManager::winFrameIn USA38F438..38F44C saves always and
        // writes 1 only for the list (config+0x45C == 0, 38F43C); winFrameOut
        // 38F380..38F388 restores either way.
        WindowProcessState::Mission(window) => matches!(
            window.phase,
            mission_window::MissionPhase::Entering | mission_window::MissionPhase::Active
        )
        .then_some(window.current_mission == 0),
        // CShopWindowBase::winFrameIn USA2FB7CC..2FB7D8 / winFrameOut
        // 2FB794..2FB79C; CPresentWindowManagerBase (present, bookshelf,
        // library, gramophone) winFrameIn 39B9C4..39B9D4 / winFrameOut
        // 39B960..39B96C.
        WindowProcessState::ItemSelect(window) => matches!(
            window.phase,
            item_select_window::ItemSelectPhase::Entering
                | item_select_window::ItemSelectPhase::Active
                | item_select_window::ItemSelectPhase::Decided
        )
        .then_some(true),
        // CTrainingWindowManager::winFrameIn USA3A3AE8..3A3AFC / winFrameOut
        // 3A3A60..3A3A68.
        WindowProcessState::Training(window) => matches!(
            window.phase,
            training_window::TrainingPhase::Entering | training_window::TrainingPhase::Active
        )
        .then_some(true),
        // CFrendDictionaryWindowManager::winFrameIn USA3AB884..3AB890 /
        // winFrameOut 3AB840..3AB848.
        WindowProcessState::FriendDictionary(window) => matches!(
            window.phase,
            friend_dictionary_window::DictionaryPhase::Entering
                | friend_dictionary_window::DictionaryPhase::List
                | friend_dictionary_window::DictionaryPhase::Detail
                | friend_dictionary_window::DictionaryPhase::Complete
        )
        .then_some(true),
        // CPartySelectWindowManager::winFrameIn USA3A1C4C..3A1C58 /
        // winFrameOut 3A1B60..3A1B68; CEventChrInOutWindowManager
        // 39FED0..39FEDC / 39FE70..39FE7C; CEvItemGetWindowManager
        // 3976A4..3976B4 / 397660..39766C.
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

/// Queue the Radi+0x580 store a manager made when it crossed its saving or
/// restoring call since the last look.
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
        // USA CCharaNameDispWindow::OnGetWindowStatus 2F4280.
        WindowProcessState::NameDisp(window) => window.window_status(),
        // USA390928..390998.
        WindowProcessState::MapName(window) => window.window_status(),

        WindowProcessState::CampStyle(window) => window.window_status(),
        WindowProcessState::Opaque(window) => i32::from(window.flags & 3),
    }
}

fn auto_confirm_due(process: &WindowProcess, after: u32) -> bool {
    match &process.state {
        WindowProcessState::ItemSelect(window) => {
            window.accepting_input() && window.idle_runs >= after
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

#[cfg(test)]
#[path = "../../tests/unit/message/window_manager/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../../tests/unit/message/window_manager/message_box_display_tests.rs"]
mod message_box_display_tests;

#[cfg(test)]
#[path = "../../tests/unit/message/window_manager/stick_dpad_tests.rs"]
mod stick_dpad_tests;
