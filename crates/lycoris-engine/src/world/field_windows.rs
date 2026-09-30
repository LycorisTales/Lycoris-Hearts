//! Native Mission1 and ItemGet10 effects crossing the camp/window boundary.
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

impl World {
    pub(super) fn resolve_window_item_parameter(
        &self,
        parameter: &mut crate::message::WindowParam,
        values: Option<&crate::interpreter::ScriptValueAccess<'_>>,
    ) {
        if let Some(values) = values {
            resolve_window_item_parameter(parameter, values.character_context().1);
        }
    }

    /// Before Mission Open11 or IndexNumber6. Config+45C is script global19.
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

    /// Immediately after OnSetParameter7, before a later same-Run poll.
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
        // Native accepts partial/existing consumable stacks; individual refusals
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
        }
        let replacement = window.event_item_replacement.as_mut().unwrap();
        replacement.apply_pending(&mut person.inventory, &table)?;
        if replacement.finished {
            window.event_items_cursor = 0;
            window.event_items_len = 0;
            window.event_items = [(0, 0); 5];
            window.event_item_refused = false;
            window.event_item_replacement = None;
        }
        Ok(())
    }

    /// After the camp windows' Run, before publishing this Run's world state.
    pub(super) fn run_field_window_effects(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<()> {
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
