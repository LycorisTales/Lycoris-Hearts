//! Mission (window 1) and item get (window 10) effects crossing the camp/window boundary.
use super::{EventAssets, World};
use crate::message::{AttachMode, SpeakerEntry, TalkRmfRequest, field_item_get, mission_window};
use lycoris_formats::item_parameters::ItemParameters;
use std::io;

fn resolve_window_item_parameter(
    parameter: &mut crate::message::WindowParam,
    locals: &crate::event_values::ScriptValues,
) {
    use crate::message::WindowParam;
    match parameter {
        WindowParam::ItemGet {
            abstraction: 0,
            item,
        } => {
            *item = crate::abstraction::item(*item, locals).unwrap_or(*item);
        }
        WindowParam::EventItemGet { item, .. } => {
            let raw = u32::from(*item);
            *item = crate::abstraction::item(raw, locals).unwrap_or(raw) as u16;
        }
        _ => {}
    }
}

/// Window command 0x1b for windows 4, 20 and 23: word 1's low half is resolved
/// as a script character number with the caller's script data before the
/// window parameter stores it, so zero names the calling script's own
/// character. Window 4 starts the variant at zero and keeps the resolved one;
/// windows 20 and 23 keep only the number. The card's character name rejects
/// zero.
fn resolve_window_character_parameter(
    parameter: &mut crate::message::WindowParam,
    defaults: &crate::defaults::ScriptDefaults,
    locals: &crate::event_values::ScriptValues,
    common: impl FnOnce(u32) -> io::Result<u32>,
    external: impl FnOnce(u32) -> io::Result<(u32, u32)>,
) {
    use crate::message::WindowParam;
    let (character, variant) = match parameter {
        WindowParam::BattleAnalysis { character, variant } => (character, Some(variant)),
        WindowParam::EventChrInOut { character, .. } | WindowParam::FriendGet { character } => {
            (character, None)
        }
        _ => return,
    };
    let raw = u32::from(*character);
    if let Ok((number, resolved)) =
        crate::abstraction::character(raw, 0, defaults, locals, common, external)
    {
        *character = number as u16;
        if let Some(variant) = variant {
            *variant = resolved as u16;
        }
    }
}

impl World {
    /// The window command's script-side operand abstraction, before the parameter is set.
    pub(super) fn resolve_window_parameter(
        &self,
        parameter: &mut crate::message::WindowParam,
        values: Option<&crate::interpreter::ScriptValueAccess<'_>>,
    ) {
        let fallback_defaults = crate::defaults::ScriptDefaults {
            status: 0,
            character: self.slot_defaults.0,
            variant: self.slot_defaults.1,
            object_name: [0; 16],
        };
        let fallback_locals = crate::event_values::ScriptValues {
            local: [0; 10],
            mode: 0,
        };
        let (defaults, locals) = values.map_or((&fallback_defaults, &fallback_locals), |values| {
            values.character_context()
        });
        if values.is_some() {
            resolve_window_item_parameter(parameter, locals);
        }
        resolve_window_character_parameter(
            parameter,
            defaults,
            locals,
            |code| match code {
                9900 if self.session_seed.is_none() => Ok(u32::from(self.policy.current_character)),
                9906 => Ok(self
                    .talk
                    .snapshot
                    .speaker
                    .map_or(code, |(_, speaker)| u32::from(speaker.character))),
                _ => self.resolve_inventory_character(code),
            },
            |code| {
                let pair = match code {
                    9950..=9952 => {
                        self.equipment_reference(code, (defaults.character, defaults.variant))?
                    }
                    _ => self
                        .person_attachment_reference(code, defaults.character)
                        .ok_or_else(|| {
                            io::Error::other("window character reference unavailable")
                        })?,
                };
                Ok((u32::from(pair.0), u32::from(pair.1)))
            },
        );
    }

    /// Before the Mission open (message 11) or index number 6. The config's
    /// mission word is script global 19.
    pub(super) fn prepare_mission_window(
        &mut self,
        current: Option<u32>,
        flags: Option<&crate::flags::EventFlags>,
    ) {
        let (mut rows, saved_current) = self.session_seed.as_ref().map_or_else(
            || (Vec::new(), 0),
            |seed| {
                (
                    mission_window::rows(&seed.state.flags),
                    seed.state.global_values[19],
                )
            },
        );
        if let Some(flags) = flags {
            rows = mission_window::rows(flags);
        }
        self.messages
            .windows
            .set_mission_session(&rows, current.unwrap_or(saved_current));
    }

    /// Immediately after the parameter is set (message 7), before a later same-Run poll.
    pub(super) fn apply_field_item_get_grant(&mut self) -> io::Result<()> {
        let Some(request) = self.messages.windows.take_item_get_grant() else {
            return Ok(());
        };
        let seed = self.session_seed.as_mut().ok_or_else(|| {
            io::Error::other("ItemGet10 needs the persistent personal/inventory owner")
        })?;
        let current = u32::from(seed.state.config.current_character());
        let table_bytes = &seed.resources.item_parameters;
        let table = ItemParameters::parse(table_bytes, table_bytes.len() / 28)?;
        let person = seed.state.people.get_mut(current).ok_or_else(|| {
            io::Error::other("ItemGet10 abstraction character has no personal record")
        })?;
        let mut money = i64::from(person.money());
        let granted = field_item_get::grant(request, &mut person.inventory, &mut money, &table)?;
        if request.abstraction == 1 {
            person.set_money(money as u32);
        }
        self.messages.windows.resolve_item_get_grant(granted);
        Ok(())
    }

    pub(super) fn prepare_event_item_parameter(&mut self) -> io::Result<()> {
        let Some((item, count)) = self
            .messages
            .windows
            .event_item_window_mut()
            .and_then(|w| w.event_item_parameter.take())
        else {
            return Ok(());
        };
        // Mod feature `kh2-combo`: a show-only number (2000-4999) names a
        // grant, not an item; it has no record and takes one card a give.
        if crate::combat::kh2_progress::card::is_shown(item) {
            if let Some(window) = self.messages.windows.event_item_window_mut() {
                window.queue_event_item(item, count, true);
            }
            return Ok(());
        }
        let seed = self
            .session_seed
            .as_ref()
            .ok_or_else(|| io::Error::other("EventItemGet24 requires personal inventory"))?;
        let bytes = &seed.resources.item_parameters;
        let table = ItemParameters::parse(bytes, bytes.len() / 28)?;
        let individual = table.record(u32::from(item))?.bytes()[0x16] & 0x10 != 0;
        if let Some(window) = self.messages.windows.event_item_window_mut() {
            window.queue_event_item(item, count, individual);
        }
        Ok(())
    }

    fn apply_event_item_grant(&mut self) -> io::Result<()> {
        let Some((item, count)) = self
            .messages
            .windows
            .event_item_window_mut()
            .and_then(|w| w.take_event_item_grant())
        else {
            return Ok(());
        };
        // A show-only card gives nothing and is always accepted, so no
        // replacement list opens; what Jack owns comes from the beat record.
        if crate::combat::kh2_progress::card::is_shown(item) {
            if let Some(window) = self.messages.windows.event_item_window_mut() {
                window.resolve_event_item_grant(true);
            }
            return Ok(());
        }
        let seed = self
            .session_seed
            .as_mut()
            .ok_or_else(|| io::Error::other("EventItemGet24 requires personal inventory"))?;
        let bytes = &seed.resources.item_parameters;
        let table = ItemParameters::parse(bytes, bytes.len() / 28)?;
        let individual = table.record(u32::from(item))?.bytes()[0x16] & 0x10 != 0;
        let person = seed
            .state
            .people
            .get_mut(u32::from(seed.state.config.current_character()))
            .ok_or_else(|| io::Error::other("EventItemGet24 current person is missing"))?;
        let remainder =
            person
                .inventory
                .set_possession_item(&table, u32::from(item), i32::from(count))?;
        // Partial/existing consumable stacks are accepted; individual refusals
        // and new stacks without a slot remain for the replacement list.
        let accepted = remainder >= 0
            || (!individual
                && (remainder != -i32::from(count)
                    || person.inventory.search(u32::from(item), 0).is_some()));
        if let Some(window) = self.messages.windows.event_item_window_mut() {
            window.resolve_event_item_grant(accepted);
        }
        Ok(())
    }

    fn apply_event_item_replacement(&mut self) -> io::Result<()> {
        let Some(window) = self.messages.windows.event_item_window_mut() else {
            return Ok(());
        };
        if !window.event_item_refused && window.event_item_replacement.is_none() {
            return Ok(());
        }
        let seed = self
            .session_seed
            .as_mut()
            .ok_or_else(|| io::Error::other("Event item replacement needs personal inventory"))?;
        let bytes = &seed.resources.item_parameters;
        let table = ItemParameters::parse(bytes, bytes.len() / 28)?;
        let person = seed
            .state
            .people
            .get_mut(u32::from(seed.state.config.current_character()))
            .ok_or_else(|| io::Error::other("Event item replacement current person missing"))?;
        if window.event_item_replacement.is_none() {
            let rows = &window.event_items
                [usize::from(window.event_items_cursor)..usize::from(window.event_items_len)];
            window.event_item_replacement =
                Some(crate::message::event_item_replace::Replacement::new(
                    rows,
                    &person.inventory,
                    &table,
                )?);
            // The replacement list comes with a new cursor.
            window.cursor_calls.create();
        }
        let replacement = window.event_item_replacement.as_mut().unwrap();
        replacement.apply_pending(&mut person.inventory, &table)?;
        if replacement.gone {
            window.event_items_cursor = 0;
            window.event_items_len = 0;
            window.event_items = [(0, 0); 5];
            window.event_item_refused = false;
            window.event_item_replacement = None;
        }
        Ok(())
    }

    /// Add Item's event, one step a Run: the sends and result waits of the
    /// disc's item events around `0x1b` window 24 (408/4 0x3754..0x37CC),
    /// whose `0x0f` waits put each send in its own frame. SET_PARAMETER
    /// prepares the item exactly as the script dispatch does, and the grant
    /// follows below in `apply_event_item_grant`. A window that vanishes
    /// ends the event.
    #[cfg(feature = "step2-debug")]
    pub(super) fn run_debug_item_event(&mut self) -> io::Result<()> {
        use crate::debug_actions::{DebugItemEvent, DebugItemStage};
        use crate::message::window::{WindowParam, message};
        const EVENT_ITEM: u32 = 24;
        let Some(DebugItemEvent { item, stage }) = self.debug_runtime.item_event else {
            return Ok(());
        };
        if stage != DebugItemStage::Start && self.messages.windows.get(EVENT_ITEM).is_none() {
            self.debug_runtime.item_event = None;
            return Ok(());
        }
        let result = |world: &mut Self| {
            world.window_send(EVENT_ITEM, message::PUBLISH_RESULT, None);
            world.messages.windows.result
        };
        let next = match stage {
            DebugItemStage::Start => {
                self.window_send(EVENT_ITEM, message::START, None);
                self.window_send(
                    EVENT_ITEM,
                    message::SET_PARAMETER,
                    Some(&WindowParam::EventItemGet { item, field_06: 1 }),
                );
                self.prepare_event_item_parameter()?;
                Some(DebugItemStage::Ready)
            }
            DebugItemStage::Ready if result(self) != -1 => {
                self.window_send(EVENT_ITEM, message::OPEN, None);
                Some(DebugItemStage::Shown)
            }
            DebugItemStage::Shown if result(self) == 1 => {
                self.window_send(EVENT_ITEM, message::CLOSE, None);
                Some(DebugItemStage::Closed)
            }
            DebugItemStage::Closed if result(self) == -1 => {
                self.window_send(EVENT_ITEM, message::STOP, None);
                None
            }
            waiting => Some(waiting),
        };
        self.debug_runtime.item_event = next.map(|stage| DebugItemEvent { item, stage });
        Ok(())
    }

    /// After the camp windows' Run, before publishing this Run's world state.
    pub(super) fn run_field_window_effects(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<()> {
        // The debug menu's Add Item, played as an item event script plays
        // window 24.
        #[cfg(feature = "step2-debug")]
        self.run_debug_item_event()?;
        self.apply_event_item_grant()?;
        self.apply_event_item_replacement()?;
        if let Some(mission) = self.messages.windows.take_mission_change() {
            if let Some(seed) = self.session_seed.as_mut() {
                let mut values = seed.state.global_values;
                values[19] = mission;
                let flags = seed.state.flags.clone();
                seed.state.update_script_domains(&flags, values);
            }
            // The interpreter consumes this before its next Script phase.
            self.pending_event_values.push((19, mission));
        }
        if self.messages.windows.take_item_get_failure_talk() {
            let asset = assets
                .fixed_message_asset(
                    field_item_get::FAILURE_MESSAGE_DATA,
                    field_item_get::FAILURE_PACKET,
                )?
                .ok_or_else(|| {
                    io::Error::other("ItemGet10 failure needs native message data7 packet24")
                })?;
            if let Some(reason) = self.talk.attach_font(assets) {
                self.note_once(
                    "session.message.spacing_table_unavailable",
                    reason,
                    Some(0x1b),
                );
            }
            let request = TalkRmfRequest {
                attach_mode: AttachMode::None,
                character: SpeakerEntry {
                    character: 0,
                    variant: 0,
                },
                explicit_character: true,
                speaker_default: SpeakerEntry {
                    character: 0,
                    variant: 0,
                },
                packet: field_item_get::FAILURE_PACKET,
                raise_obi: false,
                argument5: false,
            };
            let opened =
                self.talk
                    .start_asset(&request, asset, self.tick, self.policy.current_character)?;
            self.drain_message_events();
            if opened {
                self.calc_cam_side();
            }
            for diagnostic in std::mem::take(&mut self.talk.diagnostics) {
                self.note_message(diagnostic);
            }
            if !opened && !self.talk.runtime.window_open() {
                self.messages.windows.finish_item_get_failure_talk();
            }
        } else if self.messages.windows.item_get_waiting_for_failure_talk()
            && !self.talk.blocking(0)
        {
            self.messages.windows.finish_item_get_failure_talk();
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/field_windows/window_item_parameter_tests.rs"]
mod window_item_parameter_tests;
