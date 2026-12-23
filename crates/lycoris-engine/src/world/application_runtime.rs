//! World-side application task events. Source bytes are prepared at the host
//! boundary; readiness is published only after the Rust task starts.

use super::{
    EventAssets, World,
    application::TaskArtifact,
    game_mode::{CampEnvironment, CampPage, CampRequest, ModeEffect, ModeInputs},
};
use crate::{
    fade::ColorFade,
    interpreter::Interpreter,
    message::window::{self, Overlay},
    pad::Ps2PadState,
};
use std::io;

const TOP_CURSOR_MOVE_FRAMES: f32 = 6.0;

impl World {
    pub fn set_dialogue_mode(&mut self, mode: crate::game_state::DialogueMode) {
        if let Some(seed) = self.session_seed.as_mut() {
            seed.state.config.set_dialogue_mode(mode);
        }
        self.talk
            .runtime
            .set_observed_message_speed(mode.native_bits());
    }

    /// Mod feature `camp-save`: the camp's Load row opens a Save/Load choice.
    /// Off, the row is the plain Load.
    pub fn set_camp_save(&mut self, enabled: bool) {
        self.camp_save = enabled;
    }

    /// Swap the buttons that confirm and cancel in windows and menus
    /// ([`crate::pad::confirm_button`]).
    pub fn set_confirm_swapped(&mut self, swapped: bool) {
        self.confirm_swapped = swapped;
        self.apply_confirm_layout();
    }

    /// This thread's confirm layout: the setting over the disc's own, Circle
    /// on the Japanese disc and Cross on the others.
    pub(crate) fn apply_confirm_layout(&self) {
        crate::pad::set_confirm_layout(
            self.confirm_swapped,
            self.build == lycoris_core::GameBuild::Japan,
        );
    }

    #[must_use]
    pub fn confirm_swapped(&self) -> bool {
        self.confirm_swapped
    }

    /// Whether the save screen open now is one the camp opened (mod feature
    /// `camp-save`): its saves record the place "Other" and the field the
    /// camp returns to.
    #[must_use]
    pub fn camp_save_in_progress(&self) -> bool {
        self.game_mode.menu.active
            && self.game_mode.menu.kind == 3
            && self.game_mode.menu.request == Some(CampRequest::Save)
    }

    /// The stick-as-D-pad byte with every window store made so far applied in
    /// order. The pad read and each world-side manager that saves or writes the
    /// byte read it through here, so a window's frame-in or frame-out that ran
    /// earlier in the frame is already in the value.
    pub(crate) fn stick_as_dpad_mut(&mut self) -> &mut u8 {
        self.messages
            .windows
            .settle_stick_as_dpad(&mut self.application.stick_as_dpad);
        &mut self.application.stick_as_dpad
    }

    #[must_use]
    pub fn camp_settings_request(&self) -> Option<super::game_mode::CampSettingsRequest> {
        self.game_mode.menu.settings_request
    }

    pub(crate) fn play_camp_sound(&mut self, sound: super::game_mode::CampSound) {
        self.push_audio_request(super::audio::AudioRequestKind::SePlay {
            bank: 0,
            id: sound.id(),
            packed: 0,
            positional: false,
            in_world: false,
            spatial: None,
            params: super::audio::SeParams {
                p5: 0,
                p6: window::WINDOW_SE_P6,
                p7: window::WINDOW_SE_P7,
                p8: 0,
            },
        });
    }

    fn prepare_camp_items_child(&self) -> io::Result<crate::message::window_items::CampItemsChild> {
        let seed = self
            .session_seed
            .as_ref()
            .ok_or_else(|| io::Error::other("camp Items has no session seed"))?;
        let number =
            self.resolve_inventory_character(u32::from(seed.state.config.current_character()))?;
        let person = seed
            .state
            .people
            .get(number)
            .ok_or_else(|| io::Error::other("camp Items character has no personal record"))?;
        let table = lycoris_formats::item_parameters::ItemParameters::parse(
            &seed.resources.item_parameters,
            1024,
        )?;
        crate::message::window_items::CampItemsChild::start(&person.inventory, &table)
    }

    /// Live Items rows are republished from the personal inventory, so grants
    /// and equipment changes by their own owners are reflected.
    pub fn camp_items_rows(
        &self,
        flags: Option<&crate::flags::EventFlags>,
    ) -> io::Result<Option<Vec<crate::message::window_items::CampItemRow>>> {
        let Some(child) = self.game_mode.menu.items.as_ref() else {
            return Ok(None);
        };
        let seed = self
            .session_seed
            .as_ref()
            .ok_or_else(|| io::Error::other("camp Items has no session seed"))?;
        let number =
            self.resolve_inventory_character(u32::from(seed.state.config.current_character()))?;
        let person = seed
            .state
            .people
            .get(number)
            .ok_or_else(|| io::Error::other("camp Items character has no personal record"))?;
        let table = lycoris_formats::item_parameters::ItemParameters::parse(
            &seed.resources.item_parameters,
            1024,
        )?;
        let mut rows = child.visible_rows(&person.inventory, &table)?;
        let config = seed.state.config.bytes();
        let restricted =
            u32::from_le_bytes([config[0x520], config[0x521], config[0x522], config[0x523]]);
        let battle = flags.unwrap_or(&seed.state.flags).get(220);
        for row in &mut rows {
            let entry = person
                .inventory
                .get(u32::from(row.inventory_index))
                .copied()
                .ok_or_else(|| io::Error::other("camp Items row lost its inventory entry"))?;
            let actions = super::camp_item_actions::CampItemActions::project(
                row.inventory_index,
                entry,
                table.record(u32::from(row.item))?,
                battle,
                restricted,
            );
            row.can_discard = actions.can_discard;
            row.can_use = actions.can_use;
        }
        Ok(Some(rows))
    }
    fn camp_items_normal_usage(&self) -> io::Result<Option<(u16, u16)>> {
        if self.game_mode.menu.items.is_none() {
            return Ok(None);
        }
        let seed = self
            .session_seed
            .as_ref()
            .ok_or_else(|| io::Error::other("camp Items has no session seed"))?;
        let number =
            self.resolve_inventory_character(u32::from(seed.state.config.current_character()))?;
        let person = seed
            .state
            .people
            .get(number)
            .ok_or_else(|| io::Error::other("camp Items character has no personal record"))?;
        let count = person
            .inventory
            .second
            .iter()
            .take_while(|item| item.item() != 0)
            .count();
        Ok(Some((
            count as u16,
            crate::inventory::NORMAL_BANK_CAPACITY as u16,
        )))
    }
    /// Fallible presentation refresh at the Publish boundary. Scripts or
    /// inventory actions may mutate persistent state after Mode Sync, so this
    /// runs before each packet instead of projecting from a pure snapshot.
    pub fn refresh_camp_presentations(
        &mut self,
        flags: Option<&crate::flags::EventFlags>,
    ) -> io::Result<()> {
        let rows = self.camp_items_rows(flags)?;
        let usage = self.camp_items_normal_usage()?;
        self.normalize_camp_accessories()?;
        let personal = self.camp_personal_presentation()?;
        if let (Some(items), Some(rows)) = (self.game_mode.menu.items.as_mut(), rows.as_ref()) {
            items.refresh_selection(rows.len());
        }
        self.game_mode.menu.items_rows = rows;
        self.game_mode.menu.items_normal_usage = usage;
        self.game_mode.menu.personal_facts = personal;
        Ok(())
    }

    /// Sorts the list's personal record. Its per-tab table word is passed to the
    /// sort, which overwrites the argument; the order comes only from the sort
    /// table, other-data 1 member 9.
    fn sort_camp_items(&mut self) -> io::Result<()> {
        let Some(keys) = self.camp_item_sort_keys.clone() else {
            return Err(crate::accuracy::UnsupportedBehavior::new(
                "FL02",
                "camp Items sort has no OtherData 1 member 9 source",
                self.tick,
            )
            .into_error());
        };
        let current = self
            .session_seed
            .as_ref()
            .ok_or_else(|| io::Error::other("camp Items has no session seed"))?
            .state
            .config
            .current_character();
        let number = self.resolve_inventory_character(u32::from(current))?;
        let person = self
            .session_seed
            .as_mut()
            .and_then(|seed| seed.state.people.get_mut(number))
            .ok_or_else(|| io::Error::other("camp Items character has no personal record"))?;
        person.inventory.item_data_sort(&keys)
    }

    fn run_camp_items_browse(
        &mut self,
        pad: Ps2PadState,
        directions: u16,
        fresh_directions: u16,
        flags: &crate::flags::EventFlags,
        sync: f32,
    ) -> io::Result<()> {
        use super::game_mode::CampItemsFocus;
        use crate::message::window_items::ItemTab;
        let Some(focus) = self.game_mode.menu.items_focus else {
            return Err(io::Error::other("camp Items has no focus owner"));
        };
        if self.game_mode.menu.items.is_none() {
            return Err(io::Error::other("camp Items has no child"));
        }
        use super::game_mode::CampSound;
        let bank = pad.pressed & (crate::pad::L1 | crate::pad::R1) != 0;
        match focus {
            CampItemsFocus::Tabs => {
                let tab = self.game_mode.menu.items.as_ref().unwrap().tab.index();
                let back = if pad.pressed & crate::pad::confirm_button() != 0 {
                    Some(CampSound::Ok)
                } else if fresh_directions & crate::pad::RIGHT != 0 {
                    Some(CampSound::Cursor)
                } else {
                    None
                };
                if let Some(sound) = back {
                    self.game_mode.menu.items_focus = Some(CampItemsFocus::List);
                    self.game_mode.menu.items_view.play_tab(tab, 124);
                    self.game_mode.menu.items_view.icons_armed = true;
                    self.play_camp_sound(sound);
                } else if pad.pressed & crate::pad::cancel_button() != 0 {
                    let items = self.game_mode.menu.items.as_mut().unwrap();
                    items.begin_return();
                    self.game_mode.menu.items_view.play_tab(tab, 124);
                    self.play_camp_sound(CampSound::Cancel);
                } else if directions & (crate::pad::UP | crate::pad::DOWN) != 0 {
                    let step = if directions & crate::pad::DOWN != 0 {
                        1
                    } else {
                        3
                    };
                    let next = (usize::from(tab) + step) % 4;
                    let items = self.game_mode.menu.items.as_mut().unwrap();
                    items.select_tab(ItemTab::ALL[next]);
                    self.game_mode.menu.items_view.play_tab(tab, 122);
                    self.game_mode.menu.items_view.play_tab(next as u8, 120);
                    self.play_camp_sound(CampSound::Cursor);
                }
            }
            CampItemsFocus::List => {
                if self.game_mode.menu.items_list_moving()
                    || self
                        .game_mode
                        .menu
                        .items_view
                        .list_anim()
                        .is_some_and(|(_, clock)| clock < super::game_mode::ITEMS_BANK_ANIM_FRAMES)
                {
                    return Ok(());
                }
                if self.game_mode.menu.items_detail.is_some() {
                    if pad.pressed & !0x0004 != 0 {
                        self.game_mode.menu.finish_items_detail();
                        if pad.pressed & 0xEF0F != 0 {
                            self.play_camp_sound(CampSound::Ok);
                        }
                    }
                    return Ok(());
                }
                let special = self.game_mode.menu.items.as_ref().unwrap().special_bank;
                // The list's push handler is an else-if chain on the new press:
                // Left, Square, Select (sort), cancel, confirm and L1/R1 return before
                // the fits guard and L2/R2. Past eight rows the cursor points bind
                // the scroll and the cursor's run pages on the repeat word
                // (`directions`) after the push handler, unless it stopped the
                // window, held the cursor or rebuilt the cursor points (the tab row,
                // the action child, the bank).
                let count = self.game_mode.menu.items_rows.as_ref().map_or(0, Vec::len);
                let bound = count > 8;
                let page = {
                    let items = self.game_mode.menu.items.as_ref().unwrap();
                    let slot = items.selected_row.saturating_sub(items.first_visible_row);
                    // Up at the top point and Down at the bottom point scroll a
                    // row before L2/R2.
                    let edge = bound
                        && (directions & crate::pad::UP != 0 && slot == 0
                            || directions & crate::pad::DOWN != 0 && slot == 7);
                    if edge {
                        None
                    } else {
                        crate::message::list_navigation::shoulder_page_bound(
                            bound,
                            pad.pressed,
                            directions,
                        )
                    }
                };
                let (pushed, kept) = if fresh_directions & crate::pad::LEFT != 0 {
                    if !special {
                        let tab = self.game_mode.menu.items.as_ref().unwrap().tab.index();
                        self.game_mode.menu.items_focus = Some(CampItemsFocus::Tabs);
                        self.game_mode.menu.items_view.delete_icons();
                        self.game_mode.menu.items_view.play_tab(tab, 120);
                        self.play_camp_sound(CampSound::Cursor);
                    }
                    (true, special)
                } else if pad.pressed & crate::pad::SQUARE != 0 {
                    let item = self
                        .game_mode
                        .menu
                        .items
                        .as_ref()
                        .and_then(|items| {
                            self.game_mode
                                .menu
                                .items_rows
                                .as_ref()
                                .and_then(|rows| items.selected(rows))
                        })
                        .map_or(0, |row| row.item);

                    // The detail sets the cursor hold. Item 0 warns; two detail
                    // windows already in the list return silently.
                    let opened = self.game_mode.menu.start_items_detail(item);
                    if opened {
                        self.play_camp_sound(CampSound::Ok);
                    } else if item == 0 {
                        self.play_camp_sound(CampSound::Warning);
                    }
                    (true, !opened)
                } else if pad.pressed & crate::pad::SELECT != 0 {
                    // The special bank takes the press and does nothing. Otherwise
                    // the sort orders every possession, the cursor keeps its index,
                    // the simple info shows the item now under it, and the camp
                    // plays its orderly sound.
                    if !special {
                        self.sort_camp_items()?;
                        self.play_camp_sound(CampSound::Orderly);
                    }
                    (true, true)
                } else if pad.pressed & crate::pad::cancel_button() != 0 {
                    self.game_mode.menu.items.as_mut().unwrap().begin_return();
                    self.game_mode.menu.items_view.delete_icons();
                    self.play_camp_sound(CampSound::Cancel);
                    (true, false)
                } else if pad.pressed & crate::pad::confirm_button() != 0 {
                    let items = self.game_mode.menu.items.as_ref().unwrap();
                    let row = self
                        .game_mode
                        .menu
                        .items_rows
                        .as_ref()
                        .and_then(|rows| items.selected(rows))
                        .copied();
                    let mut opened = false;
                    if let Some(row) = row
                        && !row.equipped
                    {
                        let facts = self.camp_item_actions(row.inventory_index, flags).map_err(
                            |error| {
                                crate::accuracy::UnsupportedBehavior::new(
                                    "FL02",
                                    format!("camp Items action source is unavailable: {error}"),
                                    self.tick,
                                )
                                .into_error()
                            },
                        )?;
                        if facts.can_use || facts.can_discard {
                            let selection = if facts.can_use {
                                Some(self.capture_camp_use_selection(row.inventory_index, flags)?)
                            } else {
                                None
                            };
                            opened = self.game_mode.menu.start_items_action(facts);
                            if opened {
                                self.game_mode
                                    .menu
                                    .items_action
                                    .as_mut()
                                    .unwrap()
                                    .use_source = selection;
                            }
                        }
                    }

                    // The action child's cursor points take the cursor; a warning
                    // keeps it.
                    if opened {
                        self.game_mode.menu.items_view.delete_icons();
                        self.play_camp_sound(CampSound::Ok);
                    } else {
                        self.play_camp_sound(CampSound::Warning);
                    }
                    (true, !opened)
                } else if bank {
                    let items = self.game_mode.menu.items.as_mut().unwrap();
                    items.select_bank(!special);
                    self.game_mode.menu.items_view.switch_bank(!special);
                    self.play_camp_sound(CampSound::WinMove);
                    (true, false)
                } else {
                    (false, true)
                };
                if let Some((next, fresh)) = page {
                    // A page takes the frame's directions. A true page plays the
                    // camp's Cursor sound.
                    if crate::message::list_navigation::page_survives(bound, pushed, kept)
                        && self
                            .game_mode
                            .menu
                            .items
                            .as_mut()
                            .unwrap()
                            .page(next, count, fresh)
                    {
                        self.play_camp_sound(CampSound::Cursor);
                    }
                } else if !pushed && directions & (crate::pad::UP | crate::pad::DOWN) != 0 {
                    let items = self.game_mode.menu.items.as_mut().unwrap();
                    if items.move_row(directions & crate::pad::DOWN != 0, count) {
                        self.play_camp_sound(CampSound::Cursor);
                    }
                }
            }
            CampItemsFocus::Action if self.game_mode.menu.items_book.is_some() => {
                self.run_camp_book(pad.pressed, sync)?;
            }
            CampItemsFocus::Action => {
                // The action window: confirm is tested before cancel, which plays
                // Cancel; Use and Discard play OK once their child opens, else Warning.
                if pad.pressed & crate::pad::confirm_button() == 0
                    && pad.pressed & crate::pad::cancel_button() != 0
                {
                    if self.game_mode.menu.cancel_items_action() {
                        self.play_camp_sound(CampSound::Cancel);
                    }
                } else if pad.pressed & crate::pad::confirm_button() == 0
                    && directions & (crate::pad::UP | crate::pad::DOWN) != 0
                {
                    let action = self.game_mode.menu.items_action.as_mut().unwrap();
                    let before = action.selected;
                    action.select_action(directions & crate::pad::DOWN != 0);
                    if action.selected != before {
                        self.play_camp_sound(CampSound::Cursor);
                    }
                } else if pad.pressed & crate::pad::confirm_button() != 0 {
                    let action = self.game_mode.menu.items_action.unwrap();
                    let book = (action.selected != 2)
                        .then(|| {
                            super::camp_book::CampBook::open(
                                action.facts.item,
                                action.facts.kind,
                                action.facts.can_use,
                            )
                        })
                        .flatten();
                    if let Some((book, effect)) = book {
                        // The push starts the book: a fade, then the view.
                        self.apply_camp_book_effect(effect)?;
                        self.play_camp_sound(CampSound::BookOpen);
                        self.game_mode.menu.items_book = Some(book);
                    } else if action.selected == 2 {
                        let sound = if self.game_mode.menu.start_items_count() {
                            CampSound::Ok
                        } else {
                            CampSound::Warning
                        };
                        self.play_camp_sound(sound);
                    } else if action.facts.can_use {
                        match self.start_camp_item_use(flags, sync) {
                            Ok(true) => self.play_camp_sound(CampSound::Ok),
                            Ok(false) => {}
                            Err(error) => {
                                self.accuracy_limitation(
                                    crate::accuracy::UnsupportedBehavior::new(
                                        "FL02",
                                        format!(
                                            "Camp Use start item={} effect={:04x}: {error}",
                                            action.facts.item, action.facts.effect
                                        ),
                                        self.tick,
                                    ),
                                    "item Use declined; Action menu and inventory unchanged",
                                )?;
                            }
                        }
                    } else {
                        self.play_camp_sound(CampSound::Warning);
                    }
                }
            }
            CampItemsFocus::Count => {
                // The count window's push: confirm runs its OK then plays OK, cancel
                // runs its cancel then plays Cancel, and a quantity step plays
                // Cursor. The cursor's run plays Cursor when the digit point moves.
                let moving = self
                    .game_mode
                    .menu
                    .items_action
                    .as_ref()
                    .is_some_and(|action| action.count_moving());
                // Down and Up are tested before confirm and cancel; a new button
                // drops the frame's directions, so confirm wins over cancel.
                if pad.pressed & crate::pad::confirm_button() != 0 {
                    self.game_mode.menu.start_items_last_ask();
                    self.play_camp_sound(CampSound::Ok);
                } else if pad.pressed & crate::pad::cancel_button() != 0 {
                    self.game_mode.menu.cancel_items_count();
                    self.play_camp_sound(CampSound::Cancel);
                } else if !moving && directions & (crate::pad::LEFT | crate::pad::RIGHT) != 0 {
                    let tens = directions & crate::pad::LEFT != 0;
                    if self
                        .game_mode
                        .menu
                        .items_action
                        .as_mut()
                        .unwrap()
                        .select_digit(tens)
                    {
                        self.play_camp_sound(CampSound::Cursor);
                    }
                } else if !moving && directions & (crate::pad::UP | crate::pad::DOWN) != 0 {
                    // Down (0x40) is tested first.
                    let increment = directions & crate::pad::DOWN == 0;
                    let edge = if increment {
                        crate::pad::UP
                    } else {
                        crate::pad::DOWN
                    };
                    if self
                        .game_mode
                        .menu
                        .items_action
                        .as_mut()
                        .unwrap()
                        .adjust_count(increment, fresh_directions & edge != 0)
                    {
                        self.play_camp_sound(CampSound::Cursor);
                    }
                }
            }
            CampItemsFocus::LastAsk => {
                // The push skips every button while entry PAF92 is moving.
                // Yes/No cursor movement has no separate PAF in this path.
                if self
                    .game_mode
                    .menu
                    .items_action
                    .as_ref()
                    .is_some_and(|action| action.ask_moving())
                {
                    return Ok(());
                }
                // The last-ask push: confirm is tested before cancel. Cancel plays
                // Cancel, confirm on No plays OK, and confirm on Yes plays nothing (the
                // list plays OK after the discard). The cursor's run plays Cursor
                // on a move.
                if pad.pressed & crate::pad::confirm_button() == 0
                    && pad.pressed & crate::pad::cancel_button() != 0
                {
                    self.game_mode.menu.finish_items_last_ask(false);
                    self.play_camp_sound(CampSound::Cancel);
                } else if pad.pressed & crate::pad::confirm_button() == 0
                    && directions & (crate::pad::UP | crate::pad::DOWN) != 0
                {
                    let action = self.game_mode.menu.items_action.as_mut().unwrap();
                    let yes = directions & crate::pad::UP != 0;
                    if action.ask_yes != yes {
                        action.ask_yes = yes;
                        self.play_camp_sound(CampSound::Cursor);
                    }
                } else if pad.pressed & crate::pad::confirm_button() != 0 {
                    let yes = self.game_mode.menu.items_action.unwrap().ask_yes;
                    self.game_mode.menu.finish_items_last_ask(yes);
                    if !yes {
                        self.play_camp_sound(CampSound::Ok);
                    }
                }
            }
            CampItemsFocus::AskResult
            | CampItemsFocus::CountResult
            | CampItemsFocus::ActionResult => {
                // advance_camp_items_parent consumes these before input.
            }
            CampItemsFocus::Use => {
                self.run_camp_use_input(pad, directions, sync);
            }
        }
        Ok(())
    }

    fn run_map_camp(
        &mut self,
        pad: Ps2PadState,
        directions: u16,
        fresh_directions: u16,
        sync: f32,
    ) -> io::Result<()> {
        let fade_running = self.fade.get(0).is_some_and(|fade| fade.working() == 1);
        let axis = pad.native_stick_position().map(|axis| axis as i16);
        let region = self.game_mode.menu.map_region.clone();
        let flags = self.session_seed.as_ref().map(|seed| &seed.state.flags);
        let Some(map) = self.game_mode.menu.map.as_mut() else {
            return Ok(());
        };
        let mut cancelled = false;
        let mut floor_changed = false;
        if map.working {
            match map.cursor() {
                Some(_) => {
                    // The castle map display's push returns at once (floors, cancel,
                    // R1 and L1 alike) while the floor number window is moving: its
                    // animation is moving or its PAF animation queue indices differ
                    // (nothing queues once this gate holds). It is the test the
                    // number's own run makes, and the cursor runs before it (the
                    // manager appends in creation order).
                    let sliding = map.region == Some(2)
                        && map.floor_number.as_ref().is_some_and(|number| {
                            number.slide().is_some_and(|(_, clock)| {
                                clock < super::game_mode::FLOOR_SLIDE_FRAMES
                            })
                        });
                    if map.run_cursor(axis, sync) && pad.connected && !sliding {
                        // The free cursor hands the push the unmasked repeat and
                        // new-press words. The castle map display tests the fresh
                        // Up/Down edge, then the repeat, and reaches the base map
                        // display's push (its close buttons leave, else its shortcut snaps home) only
                        // when none is set. The stick drives the cursor, so only the
                        // D-pad steps floors.
                        let mut stepped = false;
                        if map.region == Some(2) {
                            let digital = pad.held;
                            for (bits, fresh) in [
                                (fresh_directions & digital, true),
                                (directions & digital, false),
                            ] {
                                if bits & crate::pad::UP != 0 {
                                    floor_changed = map.step_floor(true, fresh);
                                    stepped = true;
                                    break;
                                }
                                if bits & crate::pad::DOWN != 0 {
                                    floor_changed = map.step_floor(false, fresh);
                                    stepped = true;
                                    break;
                                }
                            }
                        }
                        if !stepped {
                            let (close, jump) = crate::pad::map_buttons();
                            if pad.pressed & close != 0 {
                                map.working = false;
                                cancelled = true;
                            } else if pad.pressed & jump != 0 {
                                map.shortcut_move();
                            }
                        }
                    }
                    if let Some(region) = region.as_ref() {
                        map.work(&region.points, |flag| {
                            flags.as_ref().is_some_and(|flags| flags.get(flag))
                        });
                    }
                }
                // The free cursor runs whatever the point records hold, and play
                // carries on. Without records there is no cursor position to
                // move, so the stick moves nothing and the buttons still act.
                None => {
                    if pad.connected && pad.pressed & crate::pad::map_buttons().0 != 0 {
                        map.working = false;
                        cancelled = true;
                    }
                }
            }
        } else if !fade_running && self.game_mode.menu.request.is_none() {
            self.game_mode.menu.request = Some(CampRequest::Exit);
        }
        if let Some(map) = self.game_mode.menu.map.as_mut() {
            map.cursor_orbit
                .run(map.cursor_draw_position(), map.home.is_some());
            map.run_floor_number(sync);
        }
        if cancelled {
            self.play_camp_sound(super::game_mode::CampSound::Cancel);
        }
        if floor_changed {
            // The floor push plays the camp's window-move sound.
            self.play_camp_sound(super::game_mode::CampSound::WinMove);
        }
        Ok(())
    }

    fn open_camp_tec_edit(&mut self) -> io::Result<()> {
        let Some(facts) = self.game_mode.menu.personal_facts.clone() else {
            return Ok(());
        };
        if !facts.current_hero {
            return Ok(());
        }
        let (Some(slots), Some(_), Some(_)) = (
            facts.technique_rows()?,
            facts.technique_costs,
            facts.technique_requirements,
        ) else {
            return Err(crate::accuracy::UnsupportedBehavior::new(
                "FL02",
                "Tec editing needs the source technique record and hero skill table",
                self.tick,
            )
            .into_error());
        };
        if let Some(personal) = self.game_mode.menu.status_personal.as_mut()
            && personal.open_tec(super::camp_personal::TecEdit::open(
                slots,
                facts.attacks.capacity,
            ))
        {
            self.play_camp_sound(super::game_mode::CampSound::Ok);
        }
        Ok(())
    }

    fn run_camp_tec_list(
        &mut self,
        interpreter: &mut Interpreter,
        pressed: u16,
        directions: u16,
    ) -> io::Result<()> {
        let Some(facts) = self.game_mode.menu.personal_facts.clone() else {
            return Ok(());
        };
        let (Some(costs), Some(requirements)) =
            (facts.technique_costs, facts.technique_requirements)
        else {
            return Ok(());
        };
        let Some(tec) = self
            .game_mode
            .menu
            .status_personal
            .as_mut()
            .and_then(|personal| personal.tec.as_mut())
        else {
            return Ok(());
        };
        let mut commit = None;
        let mut sound = None;
        if pressed & crate::pad::confirm_button() != 0 {
            sound = Some(super::game_mode::CampSound::Warning);
            if tec.row == 10 {
                if let Some(slots) = tec.edit.decide(&costs) {
                    commit = Some(slots);
                    tec.list_working = false;
                    sound = Some(super::game_mode::CampSound::Ok);
                }
            } else if tec
                .edit
                .add(tec.row, &costs, &requirements, facts.weapon_level)
            {
                tec.after_add();
                sound = Some(super::game_mode::CampSound::Ok);
            }
        } else if pressed & crate::pad::cancel_button() != 0 {
            sound = Some(super::game_mode::CampSound::Cancel);
            let (kept, restored) = tec.edit.sub(&costs);
            commit = restored;
            if !kept {
                tec.list_working = false;
            }
        } else if directions & crate::pad::DOWN != 0 {
            tec.move_row(true);
            sound = Some(super::game_mode::CampSound::Cursor);
        } else if directions & crate::pad::UP != 0 {
            tec.move_row(false);
            sound = Some(super::game_mode::CampSound::Cursor);
        }
        if let Some(sound) = sound {
            self.play_camp_sound(sound);
        }
        if let Some(slots) = commit {
            if let Some(bases) =
                facts.attacks.weapon_class.checked_sub(1).and_then(|row| {
                    super::camp_personal::TECHNIQUE_FLAG_BASES.get(usize::from(row))
                })
            {
                for (slot, base) in slots.iter().zip(bases) {
                    for bit in 0..4 {
                        interpreter.flags.set(base + bit, slot & (1 << bit) != 0);
                    }
                }
                if let Some(seed) = self.session_seed.as_mut() {
                    let values = seed.state.global_values;
                    seed.state.update_script_domains(&interpreter.flags, values);
                }
            }
        }
        Ok(())
    }

    /// Session-owned other-data 8 read for the map camp display's init: the talk
    /// slot's data and its packet count. Absent data leaves the view loading, as
    /// the talk would.
    pub fn load_camp_book(&mut self, assets: &mut dyn super::EventAssets) -> io::Result<()> {
        let Some(book) = self.game_mode.menu.items_book.as_ref() else {
            return Ok(());
        };
        if book.stage != super::camp_book::CampBookStage::Loading || book.pages.is_some() {
            return Ok(());
        }
        let Some(bytes) = assets.prepare_fixed_message_data(book.message())? else {
            return Ok(());
        };
        let pages = super::camp_book::rmf_packet_count(&bytes);
        if let Some(book) = self.game_mode.menu.items_book.as_mut() {
            book.admit_pages(pages);
        }
        Ok(())
    }

    fn apply_camp_book_effect(
        &mut self,
        effect: super::camp_book::CampBookEffect,
    ) -> io::Result<()> {
        use super::camp_book::{CampBookEffect, FADE_FLAGS, FADE_FRAMES, FADE_HOLD};
        match effect {
            // The authored fades to black are unheld (flags 0x10), so each one
            // released the frame after it finished and the scene showed for a
            // frame before the fade in replaced it. The book is unused on
            // the disc; its fades to black hold until that replacement.
            CampBookEffect::Fade { from, to } => {
                let flags = if to == 0x8000_0000 {
                    FADE_FLAGS | FADE_HOLD
                } else {
                    FADE_FLAGS
                };
                self.set_color_fade(
                    crate::fade::ColorFade::new(from, to, FADE_FRAMES, flags, 0)?,
                    None,
                )?
            }
            CampBookEffect::PageSound => {
                self.play_camp_sound(super::game_mode::CampSound::BookOpen)
            }
            // Window visibility and the cursor hold are read from the book's
            // stage by the presentation and the Items input owner.
            CampBookEffect::Created | CampBookEffect::Deleted => {}
        }
        Ok(())
    }

    /// The book action's work and, once created, the view's run.
    fn run_camp_book(&mut self, pressed: u16, sync: f32) -> io::Result<()> {
        let fade_working = self
            .fade
            .get(0)
            .is_some_and(|fade| crate::fade::FadeEffect::working(fade) == 1);
        let Some(book) = self.game_mode.menu.items_book.as_mut() else {
            return Ok(());
        };
        let (effects, finished) = book.run(fade_working, pressed, sync)?;
        for effect in effects {
            self.apply_camp_book_effect(effect)?;
        }
        if finished {
            self.game_mode.menu.items_book = None;
        }
        Ok(())
    }

    pub fn fill_map_camp_points(&mut self, assets: &mut dyn super::EventAssets) -> io::Result<()> {
        let Some(map) = self.game_mode.menu.map else {
            return Ok(());
        };
        if map.cursor().is_some() {
            return Ok(());
        }
        let Some(region) = map.region else {
            return Ok(());
        };
        let Some(points) = assets.warp_region(region)? else {
            return Ok(());
        };
        let hero_yaw = self.session_seed.as_ref().and_then(|seed| {
            let hero = seed.state.config.current_character();
            self.actors
                .find_any_variant(u32::from(hero))
                .and_then(|id| self.actors.get(id))
                .map(|actor| actor.placement.posture.yaw)
        });
        let targets = self
            .session_seed
            .as_ref()
            .map_or([0; 4], |seed| seed.state.config.map_icon_targets());
        let flags = self.session_seed.as_ref().map(|seed| &seed.state.flags);
        if let Some(map) = self.game_mode.menu.map.as_mut() {
            map.attach_source(
                &points,
                self.messages.windows.session_map,
                hero_yaw,
                targets,
                |id| flags.is_some_and(|flags| flags.get(id)),
            );
        }
        self.game_mode.menu.map_region = Some(std::sync::Arc::new(points));
        Ok(())
    }

    fn run_camp_personal_focus(&mut self, pressed: u16, directions: u16) -> io::Result<()> {
        use crate::pad::{DOWN, L1, LEFT, R1, RIGHT, UP};
        let Some(child) = self.game_mode.menu.status_personal else {
            return Ok(());
        };
        if child.returning || child.focus_move() > 0.0 {
            return Ok(());
        }
        let Some(facts) = self.game_mode.menu.personal_facts.clone() else {
            return Ok(());
        };
        if pressed & (L1 | R1) != 0 && facts.party_count >= 2 {
            let count = facts.party_count;
            let index = if pressed & L1 != 0 {
                if child.party_index == 0 {
                    count - 1
                } else {
                    child.party_index - 1
                }
            } else if child.party_index + 1 >= count {
                0
            } else {
                child.party_index + 1
            };
            let character = self
                .session_seed
                .as_ref()
                .and_then(|seed| seed.state.config.party().get(usize::from(index)).copied())
                .unwrap_or(0);
            let next = self
                .prepare_camp_personal_presentation(
                    index,
                    character,
                    child.command_page,
                    child.command_scroll,
                )
                .map_err(|error| {
                    crate::accuracy::UnsupportedBehavior::new(
                        "FL02",
                        format!("Status personal party change source is unavailable: {error}"),
                        self.tick,
                    )
                    .into_error()
                })?;
            let points = super::camp_personal::personal_focus_points(&next)?;
            if let Some(personal) = self.game_mode.menu.status_personal.as_mut() {
                // The tag keeps the face it shows until the swap's in
                // animation.
                let (shown, style, leader) = match personal.face_change {
                    Some(change) if !change.swapped() => (
                        change.shown_character,
                        change.shown_style,
                        change.shown_leader,
                    ),
                    _ => (facts.character, facts.attacks.style, facts.leader),
                };
                if character > 0 {
                    personal.face_change = Some(super::game_mode::TagFaceChange::new(
                        shown,
                        style,
                        leader,
                        pressed & L1 != 0,
                    ));
                }
                personal.change_character(index, character);
                // L1/R1 keep the pushed point's user data and update the
                // personal data, which settles it on the new member's points.
                match points.as_ref() {
                    Some(points) => {
                        personal.focus =
                            super::camp_personal::personal_focus_settle(points, personal.focus);
                    }
                    None => personal.focus = 1,
                }
            }
            self.game_mode.menu.personal_facts = Some(next);

            self.play_camp_sound(super::game_mode::CampSound::WinMove);
            return Ok(());
        }
        let direction = [UP, DOWN, LEFT, RIGHT]
            .into_iter()
            .find(|mask| directions & mask != 0);
        let Some(direction) = direction else {
            return Ok(());
        };
        // The facts kept since the page last changed can predate an equip;
        // the current ones decide.
        let facts = match super::camp_personal::personal_focus_points(&facts)? {
            Some(_) => facts,
            None => self.camp_personal_presentation()?.unwrap_or(facts),
        };
        let Some(points) = super::camp_personal::personal_focus_points(&facts)? else {
            return Err(crate::accuracy::UnsupportedBehavior::new(
                "FL02",
                format!(
                    "personal Status cursor graph needs the source Tec record \
                     (character {}, style {}, class {}, Keyblade class {:?})",
                    facts.character,
                    facts.attacks.style,
                    facts.attacks.weapon_class,
                    self.kh2_keyblades().map(|keyblades| keyblades.class),
                ),
                self.tick,
            )
            .into_error());
        };
        let Some(personal) = self.game_mode.menu.status_personal.as_mut() else {
            return Ok(());
        };
        if direction == LEFT {
            match personal.focus {
                3..=6 => personal.remembered_right[0] = Some(personal.focus),
                7..=13 => personal.remembered_right[1] = Some(personal.focus),
                _ => {}
            }
        }
        // A page without attacks keeps no right link to them.
        let remembered = if facts.attacks_hidden {
            personal
                .remembered_right
                .map(|point| point.filter(|point| points.contains(point)))
        } else {
            personal.remembered_right
        };
        if let Some(next) = super::camp_personal::personal_focus_step(
            &points,
            remembered,
            personal.focus,
            direction,
        ) && next != personal.focus
        {
            personal.move_focus(next);
            self.play_camp_sound(super::game_mode::CampSound::Cursor);
        }
        Ok(())
    }

    fn run_camp_friends_dictionary(&mut self) -> io::Result<()> {
        use crate::message::window::message;
        const DICTIONARY: u32 = 22;
        let fade = self.fade.get(0).map_or(0, |fade| fade.working());
        let Some(mut wrapper) = self.game_mode.menu.dictionary else {
            return Ok(());
        };
        if !wrapper.constructed {
            if fade & 2 != 0 {
                wrapper.constructed = true;
                // Clearing (true) deletes the camp windows, the cursor and any
                // control-info bar with them.
                self.game_mode.menu.ctrl_info = None;
                self.game_mode.menu.ctrl_info_exit = None;
                wrapper.state = 0;
            }
            self.game_mode.menu.dictionary = Some(wrapper);
            return Ok(());
        }
        if self.messages.windows.take_friend_dictionary_fade_in() {
            self.set_color_fade(ColorFade::new(0x8000_0000, 0, 20.0, 16, 0)?, None)?;
        }
        let windows = &mut self.messages.windows;
        match wrapper.state {
            0 => {
                windows.send(self.tick, DICTIONARY, message::START, None);
                wrapper.state = 1;
            }
            1 => {
                windows.send(self.tick, DICTIONARY, message::PUBLISH_RESULT, None);
                if windows.result == 0 {
                    windows.send(self.tick, DICTIONARY, message::OPEN, None);
                    wrapper.state = 2;
                }
            }
            2 => {
                windows.send(self.tick, DICTIONARY, message::PUBLISH_RESULT, None);
                if windows.result == 2 {
                    self.set_color_fade(ColorFade::new(0, 0x8000_0000, 20.0, 17, 0)?, None)?;
                    wrapper.state = 3;
                }
            }
            3 => {
                if fade != 1 {
                    windows.send(self.tick, DICTIONARY, message::CLOSE, None);
                    windows.send(self.tick, DICTIONARY, message::STOP, None);
                    wrapper.state = -1;
                }
            }
            _ => {}
        }
        self.game_mode.menu.dictionary = Some(wrapper);

        if self.game_mode.menu.finish_dictionary() {
            self.set_color_fade(ColorFade::new(0x8000_0000, 0, 15.0, 16, 0)?, None)?;
        }
        Ok(())
    }

    /// Mod feature `camp-save`: the pad on the Save/Load choice, read as the
    /// action window reads Use/Discard: confirm before cancel, cancel closes with
    /// Cancel, Up/Down move without wrapping and play Cursor. Confirm plays OK and
    /// starts the fade the Load row starts, then `run_camp_load` opens the save
    /// screen.
    fn run_camp_save_load_choice(&mut self, pressed: u16, directions: u16) -> io::Result<()> {
        use super::game_mode::CampSound;
        if pressed & crate::pad::confirm_button() != 0 {
            if self.game_mode.menu.choose_save_load().is_some() {
                self.play_camp_sound(CampSound::Ok);
                self.set_color_fade(ColorFade::new(0, 0x8000_0000, 20.0, 17, 0)?, None)?;
            }
        } else if pressed & crate::pad::cancel_button() != 0 {
            if self.game_mode.menu.close_save_load_choice() {
                self.play_camp_sound(CampSound::Cancel);
            }
        } else if directions & (crate::pad::UP | crate::pad::DOWN) != 0
            && self
                .game_mode
                .menu
                .move_save_load_choice(directions & crate::pad::DOWN != 0)
        {
            self.play_camp_sound(CampSound::Cursor);
        }
        Ok(())
    }

    /// Mod feature `kh2-combo`: the pad on the Abilities screen. Confirm turns
    /// the row on or off, Left/Right change a growth level, Up/Down move;
    /// a change the AP refuses plays Warning. Cancel goes back to the Status
    /// page.
    fn run_camp_abilities(&mut self, pressed: u16, directions: u16) {
        use super::camp_abilities::AbilityChange;
        use super::game_mode::CampSound;
        let Some(personal) = self.game_mode.menu.status_personal.as_mut() else {
            return;
        };
        if pressed & crate::pad::cancel_button() != 0 && pressed & crate::pad::confirm_button() == 0
        {
            if personal.close_abilities() {
                self.play_camp_sound(CampSound::Cancel);
            }
            return;
        }
        let Some(mut screen) = personal.abilities else {
            return;
        };
        let change = if pressed & crate::pad::confirm_button() != 0 {
            screen.toggle()
        } else if pressed & (crate::pad::L1 | crate::pad::R1) != 0 {
            screen.change_page(pressed & crate::pad::R1 != 0);
            self.play_camp_sound(CampSound::WinMove);
            None
        } else if let Some((down, _)) =
            crate::message::list_navigation::shoulder_page_bound(true, pressed, directions)
        {
            if screen.move_page(down) {
                self.play_camp_sound(CampSound::Cursor);
            }
            None
        } else if directions & (crate::pad::UP | crate::pad::DOWN) != 0 {
            if screen.move_row(directions & crate::pad::DOWN != 0) {
                self.play_camp_sound(CampSound::Cursor);
            }
            None
        } else if directions & (crate::pad::LEFT | crate::pad::RIGHT) != 0 {
            screen.step_level(directions & crate::pad::RIGHT != 0)
        } else {
            None
        };
        match change {
            Some(AbilityChange::Accepted) => {
                if let Some(seed) = self.session_seed.as_mut() {
                    seed.state.kh2_abilities = screen.values;
                }
                self.play_camp_sound(CampSound::Ok);
            }
            Some(AbilityChange::Refused) => self.play_camp_sound(CampSound::Warning),
            None => {}
        }
        if let Some(personal) = self.game_mode.menu.status_personal.as_mut() {
            personal.abilities = Some(screen);
        }
    }

    /// Mod feature `kh2-combo`: the pad on the Customize screen. Up/Down move
    /// between the slots; Confirm and Right step the slot to the next spell,
    /// Left to the previous. Cancel goes back to the Status page.
    fn run_camp_customize(&mut self, pressed: u16, directions: u16) {
        use super::game_mode::CampSound;
        let Some(personal) = self.game_mode.menu.status_personal.as_mut() else {
            return;
        };
        if pressed & crate::pad::cancel_button() != 0 && pressed & crate::pad::confirm_button() == 0
        {
            if personal.close_customize() {
                self.play_camp_sound(CampSound::Cancel);
            }
            return;
        }
        let Some(mut screen) = personal.customize else {
            return;
        };
        let tiers = self.kh2_owned().spells;
        let stepped = if pressed & crate::pad::confirm_button() != 0 {
            screen.step(true, &tiers)
        } else if directions & (crate::pad::UP | crate::pad::DOWN) != 0 {
            if screen.move_row(directions & crate::pad::DOWN != 0) {
                self.play_camp_sound(CampSound::Cursor);
            }
            false
        } else if directions & (crate::pad::LEFT | crate::pad::RIGHT) != 0 {
            screen.step(directions & crate::pad::RIGHT != 0, &tiers)
        } else {
            false
        };
        if stepped {
            if let Some(seed) = self.session_seed.as_mut() {
                seed.state.kh2_shortcuts = screen.values;
            }
            if let Some(facts) = self.game_mode.menu.personal_facts.as_mut() {
                facts.kh2_shortcuts = screen.values;
            }
            self.play_camp_sound(CampSound::Ok);
        }
        if let Some(personal) = self.game_mode.menu.status_personal.as_mut() {
            personal.customize = Some(screen);
        }
    }

    /// Camp Load delegates IO and input to the memory card window. Returns
    /// whether that window owns the cleared camp after this call.
    ///
    /// A Save request (mod feature `camp-save`) runs the unused camp save loop:
    /// the same fade wait and memory card window with load byte 0, ending at
    /// result 1 (or 2, which a Save never gives) back to the rows, which is the
    /// cancelled Load's return below.
    fn run_camp_load(&mut self, interpreter: &Interpreter, sync: f32) -> io::Result<bool> {
        use crate::message::window::{WindowParam, message};
        let load = match self.game_mode.menu.request {
            Some(CampRequest::Load) => true,
            Some(CampRequest::Save) => false,
            _ => return Ok(false),
        };
        if !self.game_mode.menu.load_started {
            if self.fade.get(0).is_some_and(|fade| fade.working() == 1) {
                return Ok(false);
            }
            if !self
                .messages
                .windows
                .send(self.tick, 19, message::START, None)
                || !self.messages.windows.send(
                    self.tick,
                    19,
                    message::SET_PARAMETER,
                    Some(&WindowParam::MemoryCard { load }),
                )
            {
                return Err(io::Error::other(if load {
                    "Camp Load could not create/configure native Window19"
                } else {
                    "Camp Save could not create/configure native Window19"
                }));
            }
            self.messages.windows.set_save_load_caller_ready(false)?;
            // Clearing (false), run before the memory card window opens,
            // empties the camp.
            self.game_mode.menu.open_save_screen();
            // The Load row's held black stays. The memory card window's own fades,
            // in from that black as it opens and back to black before it publishes
            // its result, are the host save screen's, drawn over this picture:
            // every camp frame under it, and so the last ones shown when it
            // closes, is black until the loading state's fade in.
            return Ok(true);
        }
        let result = self
            .messages
            .windows
            .save_load_snapshot()
            .ok_or_else(|| io::Error::other("Camp Load lost Window19 before result"))?
            .result;
        // The save loop ends on result 1 or 2 alike.
        if result == 1 || (!load && result == 2) {
            self.messages
                .windows
                .send(self.tick, 19, message::STOP, None);
            // Init and loading rebuild the camp as the config loop's return
            // does, and loading's last act is a colour fade (0x80000000, 0, 15,
            // 0x10): the fade in from the black the memory card window's exit
            // fade left.
            self.game_mode
                .menu
                .refresh_tag_states(Some(&interpreter.flags));
            self.game_mode.menu.close_save_screen();
            self.set_color_fade(ColorFade::new(0x8000_0000, 0, 15.0, 16, 0)?, None)?;
            return Ok(false);
        } else if matches!(result, 2 | 3) {
            // Either loaded result waits 60 sync frames.
            let elapsed =
                (f32::from_bits(self.game_mode.menu.load_wait_bits) + sync.max(0.0)).min(60.0);
            self.game_mode.menu.load_wait_bits = elapsed.to_bits();
            if elapsed >= 60.0 {
                self.messages.windows.set_save_load_caller_ready(true)?;
            }
        }
        Ok(true)
    }

    /// The config loop shares the dictionary wrapper's clear/init parent
    /// lifecycle. Its host child is opened only after the outgoing fade holds
    /// black; the child's own 15-frame fades belong to the host.
    fn run_camp_settings(&mut self, interpreter: &Interpreter) -> io::Result<bool> {
        use super::game_mode::CampSettingsStage;
        let fade = self.fade.get(0).map_or(0, |fade| fade.working());
        match self.game_mode.menu.settings_stage {
            Some(CampSettingsStage::FadingOut) => {
                if self
                    .game_mode
                    .menu
                    .admit_settings(self.tick, fade)
                    .is_some()
                {
                    return Ok(true);
                }
            }
            Some(CampSettingsStage::Active) => return Ok(true),
            Some(CampSettingsStage::Reinitializing) => {
                self.game_mode
                    .menu
                    .refresh_tag_states(Some(&interpreter.flags));
                if self.game_mode.menu.initialize_settings_return() {
                    self.set_color_fade(ColorFade::new(0x8000_0000, 0, 15.0, 16, 0)?, None)?;
                }
            }
            Some(CampSettingsStage::Returning) if fade == 0 => {
                self.game_mode.menu.settings_stage = None;
            }
            _ => {}
        }
        Ok(false)
    }

    fn advance_camp_items_parent(
        &mut self,
        interpreter: &mut Interpreter,
        sync: f32,
    ) -> io::Result<bool> {
        use super::game_mode::{CampItemsFocus, CampSound};
        if self.game_mode.menu.items_use.is_some() {
            match self.advance_camp_item_use(&mut interpreter.flags, &mut interpreter.random, sync)
            {
                Ok(advanced) => {
                    if advanced || self.game_mode.menu.items_focus == Some(CampItemsFocus::Use) {
                        return Ok(advanced);
                    }
                }
                Err(error) => {
                    self.accuracy_limitation(
                        crate::accuracy::UnsupportedBehavior::new(
                            "FL02",
                            format!("Camp Use Work: {error}"),
                            self.tick,
                        ),
                        "item Use state kept; recovery/consume skipped",
                    )?;
                    return Ok(true);
                }
            }
        }
        match self.game_mode.menu.items_focus {
            Some(CampItemsFocus::AskResult) => {
                // The count's Work deletes the ask, which plays its exit.
                let menu = &mut self.game_mode.menu;
                menu.items_action_exits.ask = menu
                    .items_action
                    .map(|action| super::game_mode::CampItemsWindowExit::new(action, 0));
                menu.items_focus = Some(CampItemsFocus::CountResult);
                Ok(true)
            }
            Some(CampItemsFocus::CountResult) => {
                let result = self
                    .game_mode
                    .menu
                    .items_action
                    .as_ref()
                    .ok_or_else(|| io::Error::other("camp Count result lost Action child"))?
                    .result;
                // The action's Work deletes the count, which plays its exit
                // where it opened, beside the selected row.
                let menu = &mut self.game_mode.menu;
                let row = menu.items.as_ref().map_or(0, |items| {
                    let rows = menu.items_rows.as_ref().map_or(0, Vec::len);
                    items
                        .selected_row
                        .saturating_sub(items.visible_window(rows).start)
                });
                menu.items_action_exits.count = menu
                    .items_action
                    .map(|action| super::game_mode::CampItemsWindowExit::new(action, row));
                self.game_mode.menu.items_focus = Some(if result == 2 {
                    CampItemsFocus::ActionResult
                } else {
                    CampItemsFocus::Action
                });
                Ok(true)
            }
            Some(CampItemsFocus::ActionResult) => {
                let action = self
                    .game_mode
                    .menu
                    .items_action
                    .ok_or_else(|| io::Error::other("camp Action result lost selected row"))?;
                if action.result != 2
                    || !self.commit_camp_item_discard(
                        action.facts,
                        action.count,
                        &mut interpreter.flags,
                    )?
                {
                    return Err(crate::accuracy::UnsupportedBehavior::new(
                        "FL02",
                        "camp Items discard row changed before List Work commit",
                        self.tick,
                    )
                    .into_error());
                }
                // Item data result 3 plays OK after the possession change and
                // flag 437.
                self.play_camp_sound(CampSound::Ok);
                self.game_mode.menu.items_action_exits.action =
                    Some(super::game_mode::CampItemsWindowExit::new(action, 0));
                self.game_mode.menu.items_action = None;
                self.game_mode.menu.no_exit_shortcut = false;
                self.game_mode.menu.items_focus = Some(CampItemsFocus::List);
                self.refresh_camp_presentations(Some(&interpreter.flags))?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// The background's low six mode bits. The parameter reset clears the whole
    /// byte, so with no map change in flight it reads 0 even before any map is
    /// attached (title, New Game).
    #[must_use]
    pub fn background_mode_low6(&self) -> u8 {
        self.map
            .transition
            .map_or(0, |transition| transition.state & 0x3f)
    }

    pub fn install_title_application_task(&mut self, artifact: TaskArtifact) -> bool {
        if artifact.number != 1 || self.field_active {
            return false;
        }
        if self
            .application
            .records
            .iter()
            .all(|record| record.status == 0)
            && !self.application.register_title_preloads()
        {
            return false;
        }
        if !self.application.publish_artifact(artifact) || !self.application.publish_started(1) {
            return false;
        }
        // The title writes the stick-as-D-pad byte = 1 with no saved copy:
        // the stick steers the title until field step 0.
        *self.stick_as_dpad_mut() = 1;
        self.application.installed = true;
        self.messages
            .windows
            .set_overlay_running(Overlay::Title, true);
        true
    }

    pub fn release_title_application_task(&mut self) -> bool {
        self.application.publish_releasing(1)
    }
    /// Call only after enter_native_field/enter_native_script_field succeeds.
    /// The source image is a prerequisite; it does not by itself make a task.
    pub fn install_field_application_task(&mut self, artifact: TaskArtifact) -> bool {
        if artifact.number != 2 || !self.field_active {
            return false;
        }
        if self
            .application
            .records
            .iter()
            .all(|record| record.status == 0)
        {
            if !self.application.register_title_preloads() {
                return false;
            }
        }
        if self.application.task_readiness(2) == 0
            && self.application.set_process_task(2, 0).is_none()
        {
            return false;
        }
        if !self.application.publish_artifact(artifact) || !self.application.publish_started(2) {
            return false;
        }
        if self.application.records[0].number == 1 {
            self.application.retire_title_at_field_transition();
        }
        self.application.installed = true;
        // Field step 1 sets `flags_176` bits 0x10, 0x40, 0x20 and 0x08 one
        // after another, with no test; at event 516/1 the byte reads 0x78.
        // Nothing here reads 0x40; 0x10 only lets the debug menu open.
        self.application.flags_176 |= 0x20 | 0x10 | 0x40;
        if self.map.displayed.is_some() {
            self.application.flags_176 |= 0x08;
        }
        // Field step 1 state 2 sets config byte 3 bit 4, the world-clock
        // enable, on every field start. A normal save made with world time
        // pushed off (Camp/script environment) stores it clear; the load path
        // must reopen it exactly as the battle return.
        if let Some(seed) = self.session_seed.as_mut()
            && seed
                .state
                .config
                .update_application_flag_byte(3, 0x10, 0x10)
                .is_err()
        {
            return false;
        }
        self.map.world_clock.enabled = true;
        self.application.request_talk_primitive();
        self.messages
            .windows
            .set_overlay_running(Overlay::Field, true);
        true
    }

    /// Step 3 state 4 requests task 4 (flags 3) after its background/flag-99
    /// gate. This is registration only; Actors cannot perform source I/O. The
    /// fixed free-heap safety threshold is replaced by modern host capacity.
    pub fn request_battle_preload_application_task(&mut self) -> bool {
        if !self.field_active
            || !self.application.installed
            || self.application.task_readiness(2) != 4
            || self.application.task_readiness(4) != 0
        {
            return false;
        }
        self.application.set_process_task(4, 3).is_some()
    }

    /// Pre-frame source completion (or settled bootstrap construction) for an
    /// already requested task-4 row. Loaded status 3 is readiness 2; this does
    /// not start battle or publish readiness 4.
    pub fn publish_battle_preload_application_artifact(&mut self, artifact: TaskArtifact) -> bool {
        if artifact.number != 4 || artifact.disk != 29 || artifact.overlay_index != 4 {
            return false;
        }
        let Some(row) = self
            .application
            .records
            .iter()
            .find(|row| row.number == 4 && row.status != 0)
        else {
            return false;
        };
        if row.status != 1 || row.flags != 3 {
            return false;
        }
        self.application.publish_artifact(artifact) && self.application.publish_source_loaded(4)
    }

    /// The direct settled-field bootstrap reconstructs the late Step3 state4
    /// request and completes its actual source read before its first Run.
    pub fn prepare_battle_preload_application_task(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<bool> {
        if !self.request_battle_preload_application_task() {
            return Ok(false);
        }
        let artifact = assets.prepare_process_task(4)?.ok_or_else(|| {
            crate::accuracy::UnsupportedBehavior::new(
                "FL02",
                "Step3 task4 battle preload source is unavailable",
                self.tick,
            )
            .into_error()
        })?;
        if !self.publish_battle_preload_application_artifact(artifact) {
            return Err(io::Error::other(
                "Step3 task4 source prepared but row0 publication refused",
            ));
        }
        Ok(true)
    }
    /// The host prepares the task3 image after stage1 registered its row and
    /// before a later watcher Run. This retains exact bytes for restore.
    pub fn publish_camp_application_artifact(&mut self, artifact: TaskArtifact) -> bool {
        artifact.number == 3
            && self.application.publish_artifact(artifact)
            && self.application.publish_preloaded(3)
    }

    pub(crate) fn apply_camp_mode_request(
        &mut self,
        command: &crate::commands::DecodedCommand,
    ) -> bool {
        if command.opcode != 0x0a || !matches!(command.argument & 0x3f, 3 | 4) {
            return false;
        }
        if !self.application.installed {
            self.refuse_accuracy(
                "FL02",
                "camp mode request has no installed application task".to_owned(),
            );
            return true;
        }
        if self.map.time_transition.is_some() {
            // The clock transition holds `flags_174` bits 2..3 (command
            // 0xC5), so the game mode change rejects it.
            self.publish_game_mode_flags(false);
            self.executed();
            return true;
        }
        let mode = command.argument & 0x3f;
        let background_mode = self.background_mode_low6();
        match self
            .game_mode
            .request(mode, &mut self.application, background_mode)
        {
            super::game_mode::ModeRequest::Accepted => self.publish_game_mode_flags(true),
            // Pending scene, busy background or application transition.
            _ => self.publish_game_mode_flags(false),
        }
        self.executed();
        true
    }

    /// The game mode change rejects mode 0 before reading any owner, so command
    /// 0x0A only clears config flag 0.
    pub(crate) fn apply_zero_mode_request(
        &mut self,
        command: &crate::commands::DecodedCommand,
    ) -> bool {
        if command.opcode != 0x0a || command.argument & 0x3f != 0 {
            return false;
        }
        self.publish_game_mode_flags(false);
        self.executed();
        true
    }

    /// Modes 7..63: the game mode change admits them like any other (storing the
    /// request and clearing `flags_174` bits 2-3 and `flags_176` bit 5), but the
    /// mode-change table has no arm past 6, so the scene keeps the request and
    /// every later change is refused. Mode 1 outside a live battle takes the same
    /// check; its field arm runs in `run_field_mode`.
    pub(crate) fn apply_unhandled_mode_request(
        &mut self,
        command: &crate::commands::DecodedCommand,
    ) -> bool {
        let mode = command.argument & 0x3f;
        if command.opcode != 0x0a || (mode < 7 && mode != 1) {
            return false;
        }
        if !self.application.installed {
            self.refuse_accuracy(
                "FL02",
                "game mode request has no installed application task".to_owned(),
            );
            return true;
        }
        let pending = self.game_mode.pending != 0 || self.battle.scene_mode != 0;
        let accepted = if pending {
            false
        } else {
            // The clock transition holds `flags_174` bits 2..3 (command
            // 0xC5), as for the camp request.
            self.background_mode_low6() == 0
                && self.map.time_transition.is_none()
                && self.application.flags_174 & 0x0c == 0
        };
        self.publish_game_mode_flags(accepted);
        if accepted {
            self.game_mode.pending = mode;
            self.game_mode.stage = 0;
            self.application.flags_174 &= !0x0c;
            self.application.flags_176 &= !0x20;
        }
        self.executed();
        true
    }

    /// Releasing a started task removes it from the task list before its task
    /// end: once the field row is releasing (9) or released (8), the field game no
    /// longer runs.
    pub(crate) fn field_task_removed(&self) -> bool {
        self.application.installed
            && self
                .application
                .records
                .iter()
                .any(|row| row.number == 2 && matches!(row.status, 8 | 9))
    }

    /// The game mode change sets config flag 0 on accept and clears it on every
    /// reject; command 0x0A then sets flag 99 for an accepted mode.
    pub(crate) fn publish_game_mode_flags(&mut self, accepted: bool) {
        self.field_transition_flags.push((0, accepted));
        if accepted {
            self.field_transition_flags.push((99, true));
        }
        if let Some(seed) = &mut self.session_seed {
            seed.state.set_config_event_flag(0, accepted);
            if accepted {
                seed.state.set_config_event_flag(99, true);
            }
        }
    }
    /// Run after the pause watcher decrement and task status events.
    /// The caller applies the emitted environment/audio/script/window effects
    /// in this order. World owns task registration/residency and menu lifetime.
    pub fn advance_application_mode(&mut self, fade_running: bool) -> Vec<ModeEffect> {
        let mut effects = self.advance_camp_exit(fade_running);
        effects.extend(self.advance_scene_mode(fade_running));
        effects
    }

    fn advance_camp_exit(&mut self, fade_running: bool) -> Vec<ModeEffect> {
        let mut prelude = Vec::new();
        if self.game_mode.stage == 3 {
            if self.game_mode.menu.request == Some(CampRequest::Exit) {
                if self.game_mode.menu.exit_stage == 0 {
                    self.game_mode.menu.exit_stage = 1;
                    prelude.push(ModeEffect::BeginExitFade);
                } else if self.game_mode.menu.exit_stage == 1 && !fade_running {
                    // The fade's end clears the camp; the stick stops acting as
                    // the D-pad while the exit waits for the equipment return.
                    if let Some(saved) = self.game_mode.menu.saved_pause_byte.take() {
                        *self.stick_as_dpad_mut() = saved;
                    }
                    if !self.game_mode.equipment_return_pending
                        && self.battle_camp_equipment_return_ready()
                    {
                        // Exit 2 clears the camp attachment's working flag. The camp's
                        // run removes its task; the ordinary watcher must finish task
                        // end 9 before the scene observes kept status 8/readiness 6.
                        self.game_mode.menu.exit_stage = 2;
                        self.application.publish_releasing(3);
                        self.game_mode.menu.active = false;
                    }
                }
            }
        }
        prelude
    }

    fn advance_scene_mode(&mut self, fade_running: bool) -> Vec<ModeEffect> {
        let mut prelude = Vec::new();
        if self.game_mode.stage == 3 {
            if !self.game_mode.menu.active
                && self
                    .application
                    .records
                    .iter()
                    .any(|row| row.number == 3 && matches!(row.status, 5..=7))
                && self
                    .application
                    .artifacts
                    .iter()
                    .any(|artifact| artifact.as_ref().is_some_and(|a| a.number == 3))
            {
                let started = if self.game_mode.pending == 4 {
                    let location = self
                        .session_seed
                        .as_ref()
                        .map_or(0, |seed| seed.state.config.warp_location_code());
                    self.game_mode.menu.start_map(location)
                } else {
                    self.game_mode.menu.start(self.game_mode.pending)
                };
                if started {
                    // The camp field's task start hides the three script
                    // helpers without changing individual sprite attributes.
                    for group in 0..crate::script_sprites::GROUP_COUNT {
                        self.script_sprites.set_helper_display(group, false);
                    }
                    if self.game_mode.menu.kind == 3 {
                        // The camp's init saves the stick-as-D-pad byte and writes 1.
                        let stick_as_dpad = self.stick_as_dpad_mut();
                        let saved = *stick_as_dpad;
                        *stick_as_dpad = 1;
                        self.game_mode.menu.saved_pause_byte = Some(saved);
                    }
                    self.game_mode.menu.refresh_tag_states(
                        self.session_seed.as_ref().map(|seed| &seed.state.flags),
                    );
                    self.application.publish_started(3);
                    self.messages
                        .windows
                        .set_overlay_running(Overlay::Camp, true);
                    prelude.push(ModeEffect::CampFadeIn);
                }
            }
        }
        let mut effects = self.game_mode.advance(ModeInputs {
            // Process task 2 is the field task even from a battle Camp.
            task_2_ready: self.application.task_readiness(2),
            task_3_ready: self.application.task_readiness(3),
            fade_running,
        });
        prelude.append(&mut effects);
        let effects = prelude;
        for effect in &effects {
            match effect {
                ModeEffect::BeginCamp => {
                    if matches!(self.application.task_readiness(3), 0 | 6) {
                        self.application.set_process_task(3, 2);
                    }
                }
                ModeEffect::RestoreField => {
                    self.messages
                        .windows
                        .set_overlay_running(Overlay::Camp, false);
                    // This restores the environment but does not destroy the
                    // kept Camp image. A later task of the same group or the
                    // parameter reset releases that file.
                }
                _ => {}
            }
        }
        effects
    }

    /// The camp's task end runs even when no battle owner exists. Its child
    /// destructor clears (false), restoring the saved pause byte and releasing
    /// the Camp windows/providers before watcher state 9 becomes 8.
    pub(crate) fn retire_camp_application_task(&mut self) -> io::Result<()> {
        self.cancel_camp_item_use_for_owner_change("native Camp TaskEnd")?;
        if let Some(saved) = self.game_mode.menu.saved_pause_byte.take() {
            // Clearing restores the saved byte.
            *self.stick_as_dpad_mut() = saved;
        }
        // Clearing (false) deletes the window manager and with it every
        // window: each window's text goes.
        {
            let text = &mut self.game_mode.menu.text;
            text.retire_all();
            let pool = &mut self.talk.runtime.text_pool;
            for mut window in std::mem::take(&mut text.released) {
                window.release(&mut text.ids, pool);
            }
        }
        self.game_mode.menu = Default::default();
        for group in 0..crate::script_sprites::GROUP_COUNT {
            self.script_sprites.set_helper_display(group, true);
        }
        self.messages
            .windows
            .set_overlay_running(Overlay::Camp, false);
        Ok(())
    }

    pub fn run_application_mode(
        &mut self,
        interpreter: &mut Interpreter,
        pad: Ps2PadState,
        sync: f32,
    ) -> io::Result<Vec<ModeEffect>> {
        self.run_application_mode_with_repeat(
            interpreter,
            pad,
            pad.pressed & 0x00f0,
            pad.pressed & 0x00f0,
            sync,
        )
    }

    pub fn run_application_mode_with_repeat(
        &mut self,
        interpreter: &mut Interpreter,
        pad: Ps2PadState,
        directions: u16,
        fresh_directions: u16,
        sync: f32,
    ) -> io::Result<Vec<ModeEffect>> {
        self.run_pause_watcher(sync);
        let mut effects =
            self.run_camp_task(interpreter, pad, directions, fresh_directions, sync)?;
        effects.extend(self.run_scene_mode_change(interpreter)?);
        Ok(effects)
    }

    /// The application watcher is outside the scene's pause branch.
    /// Sessions invoke it before reading the pause mask, including held frames.
    pub(crate) fn run_pause_watcher(&mut self, sync: f32) {
        if self.application.installed {
            self.script_pause.watcher_tick(sync);
        }
    }

    pub(crate) fn run_camp_task(
        &mut self,
        interpreter: &mut Interpreter,
        pad: Ps2PadState,
        directions: u16,
        fresh_directions: u16,
        sync: f32,
    ) -> io::Result<Vec<ModeEffect>> {
        // Windows deleted since the last frame (a cleared camp for Settings, a
        // reset menu) release their text before anything else runs.
        self.run_camp_text();
        if self.game_mode.menu.settings_request.is_some() {
            return Ok(Vec::new());
        }
        if self.run_camp_settings(interpreter)? {
            return Ok(Vec::new());
        }
        // After the load loop's clear the camp has no cursor or window manager
        // to run: until the memory card window returns, the load loop is the
        // camp's whole frame. Its return continues this frame from the rebuilt
        // Top, as the config loop's does.
        if self.game_mode.menu.load_started && self.run_camp_load(interpreter, sync)? {
            return Ok(Vec::new());
        }
        let settings_releasing = self.game_mode.menu.settings_release_pending;
        if settings_releasing {
            if pad.held == 0
                && pad.pressed == 0
                && pad.sticks.iter().all(|axis| axis.abs_diff(128) <= 32)
                && pad.pressure.iter().all(|pressure| *pressure == 0)
            {
                self.game_mode.menu.settings_release_pending = false;
            }
        }
        // Consume the first neutral sample as well as held input, while
        // allowing the ordinary Camp return windows and fade to advance.
        let pad = if settings_releasing {
            Ps2PadState::default()
        } else {
            pad
        };
        let (directions, fresh_directions) = if settings_releasing {
            (0, 0)
        } else {
            (directions, fresh_directions)
        };
        self.game_mode.menu.advance_window_primitives(sync);
        if self.game_mode.menu.active && self.game_mode.menu.kind == 3 {
            self.capture_camp_use_provider()?;
        }
        if self.game_mode.menu.active {
            self.game_mode
                .menu
                .refresh_tag_states(Some(&interpreter.flags));
        }
        if let Some(link) = self.game_mode.menu.link.as_mut() {
            link.refresh_equipped(&interpreter.flags);
        }
        let status_returned = self.game_mode.menu.finish_status_return();
        let personal_started = self.game_mode.menu.finish_status_personal_start();
        let personal_returned = self.game_mode.menu.finish_status_personal_return();
        let link_returned = self.game_mode.menu.finish_link_return();
        let items_returned = self.game_mode.menu.finish_items_return();
        let child = self.game_mode.menu.page;

        let mut pad = pad;
        let (mut directions, mut fresh_directions) = (directions, fresh_directions);
        // A newly pressed button (new-press word & 0xFF0F) masks both that
        // word and the repeat word with 0xFF0F, so the frame's directions are
        // dropped and only the button acts. L2/R2 stay for the list paging.
        // The map camp's free cursor hands its push the unmasked words.
        if self.game_mode.menu.kind == 3 && pad.pressed & 0xff0f != 0 {
            directions &= 0xff0f;
            fresh_directions &= 0xff0f;
        }
        // Once the exit has started the cursor stays locked through its fade,
        // and the fade's end clears the cursor and windows before they run, so
        // no camp window reads the pad again.
        let camp_cursor_locked = self.game_mode.menu.active
            && self.game_mode.menu.kind == 3
            && (matches!(
                self.game_mode.menu.request,
                Some(CampRequest::Load | CampRequest::Save)
            ) || self.game_mode.menu.settings_stage.is_some()
                || settings_releasing
                || self.game_mode.menu.exit_stage != 0
                || self.fade.get(0).is_some_and(|fade| fade.working() == 1));
        let exit_shortcut = !camp_cursor_locked
            && pad.connected
            && pad.pressed & crate::pad::TRIANGLE != 0
            && self.game_mode.menu.exit_shortcut();
        if exit_shortcut {
            // Only an accepted exit takes the Use windows down. A refused one
            // (no exit after LastAsk Yes) leaves the applied Use running to its
            // item data; nothing is undone.
            self.cancel_camp_item_use_for_owner_change("Camp Triangle exit")?;
            self.play_camp_sound(super::game_mode::CampSound::Cancel);
        }
        if camp_cursor_locked || exit_shortcut {
            pad.pressed = 0;
            directions = 0;
            fresh_directions = 0;
        }
        let items_parent_advanced = if child == CampPage::Items {
            self.advance_camp_items_parent(interpreter, sync)?
        } else {
            false
        };
        let link_parent_advanced = if child == CampPage::Link {
            self.game_mode
                .menu
                .link
                .as_mut()
                .is_some_and(|link| link.advance_parent(&mut interpreter.flags))
        } else {
            false
        };
        let top_confirm = self.game_mode.menu.active
            && !self.game_mode.menu.native_cursor.moving()
            && child == CampPage::Top
            && self.game_mode.menu.request.is_none()
            && pad.connected
            && pad.pressed & crate::pad::confirm_button() != 0
            && self.game_mode.menu.selected_tag_state() != Some(2)
            && self
                .game_mode
                .menu
                .tag_visible(self.game_mode.menu.selection)
                != Some(false);
        if (child == CampPage::Dictionary && self.game_mode.menu.dictionary.is_none())
            || (child == CampPage::Items && self.game_mode.menu.items.is_none())
            || (child == CampPage::Status && self.game_mode.menu.status_party.is_none())
            || (child == CampPage::PersonalStatus && self.game_mode.menu.status_personal.is_none())
            || (child == CampPage::Link && self.game_mode.menu.link.is_none())
        {
            return Err(crate::accuracy::UnsupportedBehavior::new(
                "FL02",
                "camp visible child owner for Items or Friends is unavailable",
                self.tick,
            )
            .into_error());
        }

        let personal_source = if child == CampPage::Status
            && pad.connected
            && pad.pressed & crate::pad::confirm_button() != 0
            && !self
                .game_mode
                .menu
                .status_party
                .is_some_and(|cursor| cursor.returning)
        {
            let selected = self.game_mode.menu.status_party.unwrap().selected;
            let character = self
                .session_seed
                .as_ref()
                .and_then(|seed| {
                    seed.state
                        .config
                        .party()
                        .get(usize::from(selected))
                        .copied()
                })
                .unwrap_or(0);
            let facts = self
                .prepare_camp_personal_presentation(selected, character, 0, 0)
                .map_err(|error| {
                    crate::accuracy::UnsupportedBehavior::new(
                        "FL02",
                        format!("Status personal-detail source is unavailable: {error}"),
                        self.tick,
                    )
                    .into_error()
                })?;
            Some((character, facts))
        } else {
            None
        };
        let items_source = if top_confirm
            && self.game_mode.menu.selection == 2
            && self.game_mode.menu.items.is_none()
        {
            Some(self.prepare_camp_items_child().map_err(|error| {
                crate::accuracy::UnsupportedBehavior::new(
                    "FL02",
                    format!("camp Items child source is unavailable: {error}"),
                    self.tick,
                )
                .into_error()
            })?)
        } else {
            None
        };
        let status_source = if top_confirm && self.game_mode.menu.selection == 1 {
            let facts = self.camp_presentation().ok_or_else(|| {
                crate::accuracy::UnsupportedBehavior::new(
                    "FL02",
                    "Status party provider has no session data",
                    self.tick,
                )
                .into_error()
            })?;
            // The camp provider stops at four config slots; its count feeds
            // the status init.
            let count = facts
                .party
                .iter()
                .take(4)
                .take_while(|card| card.is_some())
                .count();
            if count == 0 {
                return Err(crate::accuracy::UnsupportedBehavior::new(
                    "FL02",
                    "Status party provider has no first cursor point",
                    self.tick,
                )
                .into_error());
            }
            // The kept list's selection is reactivated. A newly constructed
            // list reads the provider's selection; constructor zero is only the
            // first entry, not every Top return.
            Some((count as u8, self.game_mode.menu.party_card_selection))
        } else {
            None
        };
        self.game_mode.menu.tick_animation(sync);
        // The Items list's hand shows while the list has the focus and slides
        // in while the list is still.
        {
            let menu = &self.game_mode.menu;
            let count = menu.items_rows.as_ref().map_or(0, Vec::len).max(1);
            let working = menu.items_focus == Some(super::game_mode::CampItemsFocus::List)
                && menu.items_detail.is_none()
                && menu.items_use.is_none();
            let moving = menu.items_list_moving()
                || menu
                    .items_view
                    .list_anim()
                    .is_some_and(|(_, clock)| clock < super::game_mode::ITEMS_BANK_ANIM_FRAMES);
            if let Some(items) = self.game_mode.menu.items.as_mut() {
                let selected = u8::try_from(items.selected_row).unwrap_or(u8::MAX);
                items.hand.tick(
                    u8::try_from(count).unwrap_or(u8::MAX),
                    selected,
                    moving,
                    working,
                    sync.max(0.0),
                );
            }
        }
        // The held word carries the left stick's directions while the
        // stick-as-D-pad byte is set (the camp's init writes 1), so steering
        // with the stick ends the idle wait and retires the scrolling control
        // guide like the buttons do.
        self.game_mode
            .menu
            .run_idle(pad.held | self.pad.stick_directions, sync);

        if let Some(mut personal) = self.game_mode.menu.status_personal {
            if personal.run_equipment_work() {
                self.drop_unaffordable_techniques(
                    personal.party_index,
                    personal.character,
                    &mut interpreter.flags,
                )?;
            }
            if personal.run_tec_work() && interpreter.flags.get(220) {
                self.battle_camp_reflect_hero_combo(personal.character, &interpreter.flags)?;
            }
            if let Some(change) = personal.face_change.as_mut() {
                let layout = self.camp_cursor_layout.as_deref();
                let running = change.run(sync, |id| {
                    layout
                        .and_then(|layout| layout.use_member(id))
                        .map(|member| f32::from(member.duration))
                });
                if !running {
                    personal.face_change = None;
                }
            }
            // The personal data is updated once its countdown reaches zero;
            // its cursor points come from the refreshed page facts.
            let updating = personal.rebuild_countdown == 0;
            personal.run_rebuild();
            if updating
                && let Some(facts) = self.game_mode.menu.personal_facts.as_ref()
                && let Some(points) = super::camp_personal::personal_focus_points(facts)?
            {
                personal.reflect_cursor_points(&points);
            }
            self.game_mode.menu.status_personal = Some(personal);
        }
        if self.game_mode.menu.kind == 4 {
            self.run_map_camp(pad, directions, fresh_directions, sync)?;
        }
        if self.game_mode.menu.active
            && self.game_mode.menu.kind == 3
            && !self.game_mode.menu.native_cursor.moving()
            && pad.connected
            && !status_returned
            && !personal_started
            && !personal_returned
            && !link_returned
            && !items_returned
            && !items_parent_advanced
            && !link_parent_advanced
        {
            use super::game_mode::CampSound;
            if child == CampPage::Status
                && self
                    .game_mode
                    .menu
                    .status_party
                    .is_some_and(|cursor| cursor.selection_clock() < TOP_CURSOR_MOVE_FRAMES)
            {
            } else if child == CampPage::Status {
                // The cursor stands on a party card, so the press reaches the
                // character status window first. With its list working and no
                // warning up, confirm stops the card and plays OK, else cancel stops
                // it and plays Cancel; then the press goes on to the list. The
                // party status list itself plays nothing: confirm sets result 2 and
                // changes the party member, else cancel sets result 1. Up/Down are
                // cursor moves.
                if let Some((character, facts)) = personal_source {
                    if self.game_mode.menu.begin_status_personal(character) {
                        self.game_mode.menu.personal_facts = Some(facts);
                        self.play_camp_sound(CampSound::Ok);
                    }
                } else if pad.pressed & crate::pad::cancel_button() != 0 {
                    if self.game_mode.menu.begin_status_return() {
                        self.play_camp_sound(CampSound::Cancel);
                    }
                } else if directions & crate::pad::UP != 0 {
                    if self.game_mode.menu.move_status_party(false) {
                        self.play_camp_sound(CampSound::Cursor);
                    }
                } else if directions & crate::pad::DOWN != 0 {
                    if self.game_mode.menu.move_status_party(true) {
                        self.play_camp_sound(CampSound::Cursor);
                    }
                }
            } else if child == CampPage::PersonalStatus {
                let volty = self
                    .game_mode
                    .menu
                    .status_personal
                    .and_then(|personal| personal.volty);
                let tec = self
                    .game_mode
                    .menu
                    .status_personal
                    .and_then(|personal| personal.tec);
                let abilities = self
                    .game_mode
                    .menu
                    .status_personal
                    .and_then(|personal| personal.abilities);
                let customize = self
                    .game_mode
                    .menu
                    .status_personal
                    .and_then(|personal| personal.customize);
                if self
                    .game_mode
                    .menu
                    .status_personal
                    .is_some_and(|p| p.list.is_some())
                {
                    self.run_camp_status_list(
                        interpreter,
                        pad.pressed,
                        directions,
                        fresh_directions,
                    )?;
                } else if self
                    .game_mode
                    .menu
                    .status_personal
                    .is_some_and(|p| p.equipment.is_some())
                {
                    self.run_camp_equipment(pad.pressed, directions, fresh_directions)?;
                } else if let Some(tec) = tec {
                    if tec.accepts_input() {
                        self.run_camp_tec_list(interpreter, pad.pressed, directions)?;
                    }
                } else if let Some(screen) = abilities {
                    // The screen owns the pad until its exit ends.
                    if screen.exit_clock().is_none() {
                        self.run_camp_abilities(pad.pressed, directions);
                    }
                } else if let Some(screen) = customize {
                    if screen.exit_clock().is_none() {
                        self.run_camp_customize(pad.pressed, directions);
                    }
                } else if let Some(volty) = volty {
                    // The nested view owns the cursor; its push runs only
                    // after PAF216 settles, and nothing reaches the parent.
                    if volty.accepts_input() {
                        let second = self
                            .game_mode
                            .menu
                            .personal_facts
                            .as_ref()
                            .is_some_and(|facts| facts.current_hero);
                        if let Some(personal) = self.game_mode.menu.status_personal.as_mut() {
                            let before = personal.volty.map(|view| view.row);
                            let mut sound = None;
                            if pad.pressed & crate::pad::confirm_button() != 0 {
                                // The Volty window tests confirm first; with the
                                // view open it returns at once, so cancel in the
                                // same frame does not close it.
                            } else if pad.pressed & crate::pad::cancel_button() != 0 {
                                personal.close_volty();
                                sound = Some(CampSound::Cancel);
                            } else if directions & crate::pad::DOWN != 0 {
                                personal.move_volty_row(true, second);
                            } else if directions & crate::pad::UP != 0 {
                                personal.move_volty_row(false, second);
                            }
                            if personal.volty.map(|view| view.row) != before {
                                sound = Some(CampSound::Cursor);
                            }
                            if let Some(sound) = sound {
                                self.play_camp_sound(sound);
                            }
                        }
                    }
                } else if self.run_camp_personal_detail(pad.pressed) {
                    // The point's own window reads the press first: confirm in the
                    // personal status, equipment select (then Square), technique,
                    // Volty and order list windows. Anything else goes on to the
                    // personal status base (cancel, Left, L1/R1), so confirm wins over
                    // cancel in one frame.
                } else if pad.pressed & crate::pad::confirm_button() != 0
                    && self.game_mode.menu.status_personal.is_some_and(|personal| {
                        personal.focus_move() <= 0.0
                            && (personal.focus == 1
                                || matches!(personal.focus, 2..=6 | 7..=11)
                                    && !self
                                        .game_mode
                                        .menu
                                        .personal_facts
                                        .as_ref()
                                        .is_some_and(|facts| facts.current_hero)
                                || matches!(personal.focus, 3..=6) && interpreter.flags.get(530))
                    })
                {
                    self.play_camp_sound(CampSound::Warning);
                } else if pad.pressed & crate::pad::confirm_button() != 0
                    && self.game_mode.menu.status_personal.is_some_and(|personal| {
                        personal.focus == 13 && personal.focus_move() <= 0.0
                    })
                {
                    // With a Keyblade, Jack's entry opens the Abilities screen.
                    let abilities_entry = self
                        .game_mode
                        .menu
                        .personal_facts
                        .as_ref()
                        .is_some_and(|facts| facts.abilities_entry());
                    let current = self.kh2_chosen_abilities();
                    let owned = self.kh2_owned();
                    if let Some(personal) = self.game_mode.menu.status_personal.as_mut()
                        && if abilities_entry {
                            personal.open_abilities(&current, &owned)
                        } else {
                            personal.open_volty()
                        }
                    {
                        self.play_camp_sound(CampSound::Ok);
                    }
                } else if pad.pressed & crate::pad::confirm_button() != 0
                    && self.game_mode.menu.status_personal.is_some_and(|personal| {
                        matches!(personal.focus, 7..=11) && personal.focus_move() <= 0.0
                    })
                {
                    self.open_camp_tec_edit()?;
                } else if pad.pressed & crate::pad::confirm_button() != 0
                    && self
                        .game_mode
                        .menu
                        .status_personal
                        .is_some_and(|p| matches!(p.focus, 3..=6) && p.focus_move() <= 0.0)
                {
                    self.open_camp_equipment_with_scripts(interpreter)?;
                } else if pad.pressed & crate::pad::confirm_button() != 0
                    && self.game_mode.menu.status_personal.is_some_and(|personal| {
                        personal.focus == 12 && personal.focus_move() <= 0.0
                    })
                    && self
                        .game_mode
                        .menu
                        .personal_facts
                        .as_ref()
                        .is_some_and(|facts| facts.customize_entry())
                {
                    // With a Keyblade, Jack's entry opens the Customize screen.
                    let current = self.kh2_shortcuts();
                    if let Some(personal) = self.game_mode.menu.status_personal.as_mut()
                        && personal.open_customize(&current)
                    {
                        self.play_camp_sound(CampSound::Ok);
                    }
                } else if pad.pressed & crate::pad::confirm_button() != 0
                    && self
                        .game_mode
                        .menu
                        .status_personal
                        .is_some_and(|p| matches!(p.focus, 2 | 12) && p.focus_move() <= 0.0)
                {
                    let skills = self
                        .game_mode
                        .menu
                        .status_personal
                        .is_some_and(|p| p.focus == 2);
                    self.open_camp_status_list(interpreter, skills)?;
                } else if pad.pressed & crate::pad::cancel_button() != 0 {
                    if self.game_mode.menu.begin_status_personal_return() {
                        self.play_camp_sound(CampSound::Cancel);
                    }
                } else {
                    self.run_camp_personal_focus(pad.pressed, directions)?;
                }
            } else if child == CampPage::Link {
                // The Link windows are cursor stops: the push takes the new-press
                // word and the cursor's run moves along the registered links from
                // the repeat word, so a held direction repeats. The provider's
                // count sizes the Rank points.
                let party = self.session_seed.as_ref().map_or(0, |seed| {
                    seed.state
                        .config
                        .party()
                        .iter()
                        .take(4)
                        .take_while(|character| **character != 0)
                        .count()
                }) as u8;
                let pressed = (pad.pressed & 0xff0f) | fresh_directions;
                let Some(link) = self.game_mode.menu.link.as_mut() else {
                    unreachable!("Link child was checked before input")
                };
                let (_, sounds) = link
                    .run_input_with_sound(pressed, directions, party, &mut interpreter.flags)
                    .map_err(|gap| {
                        crate::accuracy::UnsupportedBehavior::new(
                            "FL02",
                            format!("camp Link child reached unowned branch: {gap:?}"),
                            self.tick,
                        )
                        .into_error()
                    })?;
                for sound in sounds {
                    self.play_camp_sound(sound);
                }
            } else if child == CampPage::Items {
                self.run_camp_items_browse(
                    pad,
                    directions,
                    fresh_directions,
                    &interpreter.flags,
                    sync,
                )?;
            } else if child == CampPage::Dictionary {
            } else if self.game_mode.menu.save_load_choice.is_some() {
                self.run_camp_save_load_choice(pad.pressed, directions)?;
            } else if self.game_mode.menu.selection_clock() < TOP_CURSOR_MOVE_FRAMES {
            } else if self.game_mode.menu.request.is_none()
                && pad.pressed & crate::pad::confirm_button() != 0
            {
                // The top loop tests confirm (or a constructor flag that is always
                // zero) before cancel: with both pressed in one frame, confirm enters
                // the tag and cancel is never read.
                {
                    let tag = self.game_mode.menu.selection;
                    let denied = self.game_mode.menu.selected_tag_state() == Some(2);
                    if denied {
                        self.play_camp_sound(CampSound::Warning);
                    } else if self.game_mode.menu.confirm_with_camp_save(self.camp_save) {
                        let settings_entry =
                            self.game_mode.menu.request == Some(CampRequest::Settings);
                        let sound_order = self.audio_requests.len();
                        self.play_camp_sound(if tag <= 3 {
                            CampSound::Cursor
                        } else {
                            CampSound::Ok
                        });
                        if settings_entry && self.audio_requests.len() > sound_order {
                            // For diagnostics only: the opening cue
                            // plays in the caller during the outgoing fade.
                            self.audio_camp_settings_opening_order = Some(sound_order);
                        }
                        if let Some(link) = self.game_mode.menu.link.as_mut() {
                            link.refresh_equipped(&interpreter.flags);
                        }
                        if let Some((count, selected)) = status_source {
                            self.game_mode.menu.start_status_party(count, selected);
                        }
                        if let Some(items) = items_source {
                            self.game_mode.menu.start_items_child(items);
                        }
                        if settings_entry
                            || self.game_mode.menu.page == CampPage::Dictionary
                            || self.game_mode.menu.request == Some(CampRequest::Load)
                        {
                            self.set_color_fade(
                                ColorFade::new(0, 0x8000_0000, 20.0, 17, 0)?,
                                Some(&mut interpreter.random),
                            )?;
                        }
                    }
                }
            } else if pad.pressed & crate::pad::cancel_button() != 0 {
                if self.game_mode.menu.cancel() {
                    self.play_camp_sound(CampSound::Cancel);
                }
            } else if self.game_mode.menu.request.is_none() {
                if directions & crate::pad::UP != 0 {
                    if self.game_mode.menu.move_selection(false) {
                        self.play_camp_sound(CampSound::Cursor);
                    }
                } else if directions & crate::pad::DOWN != 0 {
                    if self.game_mode.menu.move_selection(true) {
                        self.play_camp_sound(CampSound::Cursor);
                    }
                }
            }
        }
        if child == CampPage::Dictionary {
            self.run_camp_friends_dictionary()?;
        }
        // The load loop's start ends the frame: clearing (false) left no window
        // manager or cursor to run after it, and the next frame releases the
        // deleted windows' text before anything else.
        if self.run_camp_load(interpreter, sync)? {
            return Ok(Vec::new());
        }
        if let Some(layout) = &self.camp_cursor_layout
            && !layout.run_top_rows(&mut self.game_mode.menu, sync)
        {
            self.refuse_accuracy(
                "CB10c",
                "Camp row PAF5 animation unavailable; last row geometry kept",
            );
        }
        let card_count = self.session_seed.as_ref().map_or(0, |seed| {
            seed.state
                .config
                .party()
                .iter()
                .take(4)
                .take_while(|character| **character != 0)
                .count()
        });
        if let Some(layout) = &self.camp_cursor_layout
            && !layout.run_party_cards(&mut self.game_mode.menu, card_count, sync)
        {
            self.refuse_accuracy(
                "CB10c",
                "Camp party-card PAF5 animation unavailable; last card geometry kept",
            );
        }
        // The cards and the control guide made or deleted this Run.
        self.run_camp_text();
        if let Some(layout) = &self.camp_cursor_layout
            && !layout.run_items_parent(
                &mut self.game_mode.menu,
                self.camera_system.display_option.widescreen(),
                sync,
            )
        {
            self.refuse_accuracy("CB10c", "Camp item footer animation unavailable");
        }
        if let Some(child) = self.game_mode.menu.items_use.as_mut() {
            child.run_windows(sync);
        }
        self.game_mode.menu.track_cursor(sync);
        if let Some(layout) = &self.camp_cursor_layout
            && !self.game_mode.menu.run_native_cursor(
                layout,
                self.camera_system.display_option.widescreen(),
                sync,
            )
        {
            self.refuse_accuracy(
                "CB10c",
                "Camp cursor stop has no PAF5 geometry; last cursor position kept",
            );
        }
        let fade_running = self.fade.get(0).is_some_and(|fade| fade.working() == 1);
        let effects = self.advance_camp_exit(fade_running);
        self.apply_mode_effects(interpreter, effects)
    }

    pub(crate) fn run_scene_mode_change(
        &mut self,
        interpreter: &mut Interpreter,
    ) -> io::Result<Vec<ModeEffect>> {
        let fade_running = self.fade.get(0).is_some_and(|fade| fade.working() == 1);
        let effects = self.advance_scene_mode(fade_running);
        self.apply_mode_effects(interpreter, effects)
    }

    fn apply_mode_effects(
        &mut self,
        interpreter: &mut Interpreter,
        effects: Vec<ModeEffect>,
    ) -> io::Result<Vec<ModeEffect>> {
        if self.game_mode.menu.active {
            self.game_mode
                .menu
                .refresh_tag_states(Some(&interpreter.flags));
        }
        for effect in &effects {
            match effect {
                ModeEffect::SaveAndHalt => {
                    if self.game_mode.environment.is_none() {
                        let clock = &self.map.world_clock;
                        let environment = CampEnvironment {
                            clock: super::clock::ClockEnvironment {
                                counters: clock.counters,
                                selected: clock.selected,
                                running: clock.running,
                                enabled: clock.enabled,
                            },
                            map_halt: self.map.animation.halt_byte(),
                            actor_halts: std::array::from_fn(|index| {
                                self.actors
                                    .id_at_index(index)
                                    .and_then(|id| self.actors.get(id))
                                    .map_or(0, |actor| actor.halt_mask)
                            }),
                            camera_halted: self.clock_environment.camera_halted,
                            scripts_halted: self.clock_environment.scripts_halted,
                            display: None,
                            windows: None,
                            camera: None,
                            audio_pushed: false,
                        };
                        self.game_mode.environment = Some(environment);
                        self.push_scene_lights_off();
                        self.map.world_clock.selected = 0;
                        self.map.animation.set_halt(
                            super::map_animation::HALT_SCENE_ENVIRONMENT,
                            super::map_animation::HALT_SCENE_ENVIRONMENT,
                        );
                        self.set_all_character_halts(8, 8);
                        self.clock_environment.camera_halted = true;
                        self.clock_environment.scripts_halted = true;
                    }
                }
                ModeEffect::BeginCamp => {
                    self.set_color_fade(ColorFade::new(0, 0x8000_0000, 30.0, 17, 0)?, None)?;
                    for index in 0..interpreter.slots().len() {
                        if let Some(slot) = interpreter.slot_mut(index) {
                            if slot.defaults.status & 0x0f == 3 {
                                slot.pause_mask |= 8;
                            }
                        }
                    }
                }
                ModeEffect::StopMapNameAndLoadCampAssets => {
                    // The live hero is saved before camp assets load. Exit 2
                    // consumes the saved pose after an armor reattachment.
                    if let Some(seed) = self.session_seed.as_mut()
                        && let Some(hero) = self
                            .actors
                            .find(u32::from(seed.state.config.current_character()), 0)
                            .and_then(|id| self.actors.get(id))
                    {
                        let p = hero.local_position();
                        seed.state.config.set_hero_position([p.x, p.y, p.z, 1.0]);
                        let r = hero.rotate.target_euler_for_save();
                        seed.state.config.set_hero_posture([r[0], r[1], r[2], 0.0]);
                    }
                    self.messages
                        .windows
                        .send(self.tick, 5, window::message::STOP, None);
                }
                ModeEffect::RunCampTask => {
                    if self
                        .game_mode
                        .environment
                        .as_ref()
                        .is_some_and(|environment| environment.display.is_none())
                    {
                        let display = super::camp_display::CampDisplay::push(self);
                        self.game_mode.environment.as_mut().unwrap().display = Some(display);
                    }

                    if let Some(environment) = self.game_mode.environment.as_mut()
                        && environment.camera.is_none()
                    {
                        environment.camera = Some(super::camp_camera::CampCameraSnapshot::push(
                            &mut self.camera_system,
                        )?);
                    }
                    if self
                        .game_mode
                        .environment
                        .as_ref()
                        .is_some_and(|environment| environment.windows.is_none())
                    {
                        let windows = super::camp_window_status::CampWindowStatus::push(self)?;
                        self.game_mode.environment.as_mut().unwrap().windows = Some(windows);
                    }
                    if let Some(environment) = self.game_mode.environment.as_mut()
                        && !environment.audio_pushed
                    {
                        environment.audio_pushed = true;
                        self.push_audio_request(super::audio::AudioRequestKind::SeStack {
                            pushed: true,
                            fade: 12,
                        });
                    }
                }
                ModeEffect::CampFadeIn => {
                    self.set_color_fade(ColorFade::new(0x8000_0000, 0, 15.0, 16, 0)?, None)?;
                }
                ModeEffect::BeginExitFade => {
                    let frames = if self.game_mode.menu.kind == 4 {
                        20.0
                    } else {
                        15.0
                    };
                    self.set_color_fade(ColorFade::new(0, 0x8000_0000, frames, 17, 0)?, None)?;
                }
                ModeEffect::RestoreField => {
                    if self.battle.active() {
                        self.battle.scene_mode = 0;
                    } else {
                        self.application.flags_176 |= 0x20;
                    }
                    #[cfg(feature = "step2-debug")]
                    {
                        if !self.battle.active() {
                            self.application.flags_176 |= 0x10;
                        }
                    }
                    self.set_color_fade(ColorFade::new(0x8000_0000, 0, 15.0, 16, 0)?, None)?;
                    interpreter.flags.set(0, false);
                    // Ending camp mode: after the config-flag loop, the field
                    // game's timer is set to 30.
                    self.application.field_game.camp_mode_ended();
                    for index in 0..interpreter.slots().len() {
                        if let Some(slot) = interpreter.slot_mut(index) {
                            if slot.defaults.status & 0x0f == 3 {
                                slot.pause_mask &= !8;
                            }
                        }
                    }
                    if let Some(mut environment) = self.game_mode.environment.take() {
                        self.pop_scene_lights(false);
                        if environment.audio_pushed {
                            self.push_audio_request(super::audio::AudioRequestKind::SeStack {
                                pushed: false,
                                fade: 12,
                            });
                        }
                        let clock = &mut self.map.world_clock;
                        clock.counters = environment.clock.counters;
                        clock.selected = environment.clock.selected;
                        clock.running = environment.clock.running;
                        clock.enabled = environment.clock.enabled;
                        self.map.animation.set_halt(environment.map_halt, 0xff);
                        self.restore_character_halts(environment.actor_halts, 0xff);
                        if let Some(display) = environment.display.take() {
                            display.restore(self);
                        }

                        if let Some(camera) = environment.camera.take() {
                            camera.pop(&mut self.camera_system);
                        }
                        self.clock_environment.camera_halted = environment.camera_halted;
                        self.clock_environment.scripts_halted = environment.scripts_halted;
                        if let Some(windows) = environment.windows.take() {
                            windows.restore(self)?;
                        }
                    }
                }
            }
        }
        Ok(effects)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/application_runtime/tests.rs"]
mod tests;

#[path = "camp_text.rs"]
mod camp_text;
