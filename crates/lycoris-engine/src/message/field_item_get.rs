use super::window::{WindowInput, WindowParam};
use crate::inventory::{PersonalInventory, special_bank};
use lycoris_formats::item_parameters::ItemParameters;
use std::io;

pub const TRANSITION_FRAMES: f32 = 11.0; // shared PAF182/184
pub const DWELL_FRAMES: f32 = 600.0;
pub const FAILURE_MESSAGE_DATA: u16 = 7;
pub const FAILURE_PACKET: u16 = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Grant {
    pub abstraction: u8,
    pub item: u32,
}

/// Adds the item. The host invokes this once, synchronously with parameter 7.
/// Money is the personal money field; item banks are the same personal inventory
/// script command 19 owns.
pub fn grant(
    request: Grant,
    inventory: &mut PersonalInventory,
    money: &mut i64,
    table: &ItemParameters<'_>,
) -> io::Result<bool> {
    if request.abstraction == 1 {
        *money = money
            .saturating_add(i64::from(request.item as i32))
            .clamp(0, 99_999_999);
        return Ok(true);
    }
    let record = table.record(request.item)?;
    if record.bytes()[0x16] & 0x10 != 0 {
        let special = special_bank(table, request.item)?;
        let mut left = if special { 10i32 } else { 100i32 };
        for entry in inventory.entries() {
            if special_bank(table, u32::from(entry.item()))? == special {
                left -= 1;
            }
        }

        if left < 0 {
            return Ok(false);
        }
    } else if inventory
        .search(request.item, 0)
        .is_some_and(|(_, row)| row.quantity() >= 99)
    {
        return Ok(false);
    }
    Ok(inventory.set_possession_item(table, request.item, 1)? >= 0)
}

/// `(float)(u32)value` as a width is converted: a negative word is halved with
/// its low bit kept, converted and doubled.
fn unsigned_to_float(value: i32) -> f32 {
    use crate::camera_runtime::r5900;
    if value >= 0 {
        return r5900::cvt_s_w(value);
    }
    let bits = value as u32;
    let half = r5900::cvt_s_w(((bits >> 1) | (bits & 1)) as i32);
    r5900::add_register(half, half)
}

/// Text positions for an item (parameter 0): the caption (object 6) and the
/// name (object 5) as one row centred on the plate (object 2). `x0 =
/// (float)(plate_width - caption - name) / 2.0 + plate_x`; the caption takes
/// `cvt.w.s(x0)`, the name `cvt.w.s(x0 + caption)`, each stored as a
/// halfword. Answers `[caption_x, name_x]`.
#[must_use]
pub fn item_text_positions(plate_x: i32, plate_width: i32, caption: i32, name: i32) -> [i16; 2] {
    use crate::camera_runtime::r5900;
    let free = plate_width.wrapping_sub(caption.wrapping_add(name));
    let mut x = r5900::add_register(
        r5900::div_register(r5900::cvt_s_w(free), 2.0),
        r5900::cvt_s_w(plate_x),
    );
    let caption_x = r5900::cvt_w_s(x) as i16;
    x = r5900::add_register(x, unsigned_to_float(caption));
    [caption_x, r5900::cvt_w_s(x) as i16]
}

/// Text positions for money (parameter 1): the row is the caption (object 6),
/// the number's shown digits (object 3, `visible`) and the currency mark
/// (object 4). The caption takes `cvt.w.s(x0)`; the number object starts
/// `caption - (number_width - visible)` further on, so its blank leading digits
/// stand under the caption; the mark follows the whole number object. Answers
/// `[caption_x, number_x, mark_x]`.
#[must_use]
pub fn money_text_positions(
    plate_x: i32,
    plate_width: i32,
    caption: i32,
    number_width: i32,
    visible: i32,
    mark: i32,
) -> [i16; 3] {
    use crate::camera_runtime::r5900;
    let row = caption.wrapping_add(visible).wrapping_add(mark);
    let mut x = r5900::add_register(
        r5900::div_register(r5900::cvt_s_w(plate_width.wrapping_sub(row)), 2.0),
        r5900::cvt_s_w(plate_x),
    );
    let caption_x = r5900::cvt_w_s(x) as i16;
    let blank = number_width.wrapping_sub(visible);
    x = r5900::add_register(x, unsigned_to_float(caption.wrapping_sub(blank)));
    let number_x = r5900::cvt_w_s(x) as i16;
    x = r5900::add_register(x, unsigned_to_float(number_width));
    [caption_x, number_x, r5900::cvt_w_s(x) as i16]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ItemGetPhase {
    WaitingParameter,
    Entering,
    Active,
    Exiting,
    FailureTalk,
    Finished,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ItemGetSnapshot {
    pub abstraction: u8,
    pub item: u32,
    pub result: i32,
    pub phase: ItemGetPhase,
    clock_bits: u32,
    dwell_bits: u32,
    #[serde(default = "settled_entry_bits")]
    exit_entry_bits: u32,
    #[serde(default)]
    earlier_exit_bits: Vec<u32>,
}
/// An entry clock past its end: the card stands settled.
fn settled_entry_bits() -> u32 {
    f32::MAX.to_bits()
}
impl ItemGetSnapshot {
    #[must_use]
    pub fn clock(&self) -> f32 {
        f32::from_bits(self.clock_bits)
    }
    #[must_use]
    pub fn dwell(&self) -> f32 {
        f32::from_bits(self.dwell_bits)
    }
    /// Where the card's entry stood when its exit started.
    #[must_use]
    pub fn exit_entry(&self) -> f32 {
        f32::from_bits(self.exit_entry_bits)
    }
    /// Where each earlier exit stood when a delete played the exit again.
    pub fn earlier_exits(&self) -> impl Iterator<Item = f32> + '_ {
        self.earlier_exit_bits.iter().copied().map(f32::from_bits)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ItemGetWindow {
    pub abstraction: u8,
    pub item: u32,
    pub result: i32,
    pub phase: ItemGetPhase,
    clock_bits: u32,
    dwell_bits: u32,
    pending_grant: Option<Grant>,
    pending_failure_talk: bool,
    opened: bool,
    suspended: bool,
    visible: bool,
    pending_sounds: Vec<u16>,
    /// The card's entry clock when it was deleted: its exit plays on from
    /// that pose.
    #[serde(default = "settled_entry_bits")]
    exit_entry_bits: u32,
    /// The exit clocks at which deletes played the exit again from its pose.
    #[serde(default)]
    earlier_exit_bits: Vec<u32>,
    /// Deleted while it ran: the window ends with the exit, no failure talk.
    #[serde(default)]
    deleted: bool,
    /// Deleted once opened but before the card entered.
    #[serde(default)]
    delete_pending: bool,
}
impl Default for ItemGetWindow {
    fn default() -> Self {
        Self {
            abstraction: 0,
            item: 0,
            result: -1,
            phase: ItemGetPhase::WaitingParameter,
            clock_bits: 0,
            dwell_bits: 0,
            pending_grant: None,
            pending_failure_talk: false,
            opened: false,
            suspended: false,
            visible: true,
            pending_sounds: Vec::new(),
            exit_entry_bits: settled_entry_bits(),
            earlier_exit_bits: Vec::new(),
            deleted: false,
            delete_pending: false,
        }
    }
}
impl ItemGetWindow {
    pub fn set_parameter(&mut self, parameter: Option<&WindowParam>) {
        let Some(WindowParam::ItemGet { abstraction, item }) = parameter else {
            return;
        };
        self.abstraction = *abstraction;
        self.item = *item;
        self.pending_grant = Some(Grant {
            abstraction: *abstraction,
            item: *item,
        });
        self.result = -1;
    }
    pub fn take_grant(&mut self) -> Option<Grant> {
        self.pending_grant.take()
    }
    /// Publishes 1 on grant, 2 on capacity refusal.
    pub fn resolve_grant(&mut self, granted: bool) {
        self.result = if granted { 1 } else { 2 };
        if self.opened {
            self.begin_entering();
        }
    }
    pub fn send(&mut self, message: i32) -> bool {
        match message {
            3 => self.visible = true,
            4 => self.visible = false,
            8 => self.suspended = true,
            9 => self.suspended = false,
            11 => {
                self.opened = true;
                if self.result >= 1 {
                    self.begin_entering();
                }
            }
            12 => match self.phase {
                // An opened card that has not entered yet leaves as it enters.
                ItemGetPhase::WaitingParameter => self.delete_pending = self.opened,
                ItemGetPhase::Entering | ItemGetPhase::Active => {
                    self.deleted = true;
                    self.begin_exit();
                }
                // The exit plays again from where the card stands.
                ItemGetPhase::Exiting | ItemGetPhase::FailureTalk => {
                    self.earlier_exit_bits
                        .push(if self.phase == ItemGetPhase::Exiting {
                            self.clock_bits
                        } else {
                            f32::MAX.to_bits()
                        });
                    if self.phase == ItemGetPhase::FailureTalk {
                        self.deleted = true;
                    }
                    self.phase = ItemGetPhase::Exiting;
                    self.clock_bits = 0;
                }
                ItemGetPhase::Finished => {}
            },
            2 | 5 | 6 | 7 | 10 | 13 | 1000 | 1001 => {}
            _ => return false,
        }
        true
    }
    /// Deleted mid-entry, the card stops where it stands.
    fn begin_exit(&mut self) {
        self.exit_entry_bits = if self.phase == ItemGetPhase::Entering {
            self.clock_bits
        } else {
            settled_entry_bits()
        };
        self.phase = ItemGetPhase::Exiting;
        self.clock_bits = 0;
    }
    fn begin_entering(&mut self) {
        if self.phase == ItemGetPhase::Entering {
            return;
        }
        self.phase = ItemGetPhase::Entering;
        self.clock_bits = 0;
        self.dwell_bits = 0;
        self.earlier_exit_bits.clear();
        self.deleted = false;

        self.pending_sounds.push(6);
        if std::mem::take(&mut self.delete_pending) {
            self.deleted = true;
            self.begin_exit();
        }
    }
    /// Drain the bank-0 KEEPSE ids emitted since the previous drain.
    pub fn take_sounds(&mut self) -> Vec<u16> {
        std::mem::take(&mut self.pending_sounds)
    }

    #[must_use]
    pub const fn window_status(&self) -> i32 {
        self.visible as i32 | ((self.suspended as i32) << 1)
    }
    /// `confirm_held` is confirm in the update's held pad word: the card reads the
    /// held word itself, so a press another window also reads (the money card
    /// snapping its roll) still closes it.
    pub fn run(&mut self, sync: f32, input: Option<WindowInput>, confirm_held: bool) {
        if self.suspended {
            return;
        }
        match self.phase {
            ItemGetPhase::Entering | ItemGetPhase::Exiting => {
                self.clock_bits = (f32::from_bits(self.clock_bits) + sync.max(0.0)).to_bits();
                if f32::from_bits(self.clock_bits) >= TRANSITION_FRAMES {
                    self.phase = match self.phase {
                        ItemGetPhase::Entering => ItemGetPhase::Active,
                        _ if self.result == 2 && !self.deleted => {
                            self.pending_failure_talk = true;
                            ItemGetPhase::FailureTalk
                        }
                        _ => ItemGetPhase::Finished,
                    };
                    self.clock_bits = 0;
                    if self.phase == ItemGetPhase::Finished {
                        self.result = -1;
                    }
                }
            }
            ItemGetPhase::Active => {
                if input == Some(WindowInput::Confirm)
                    || confirm_held
                    || f32::from_bits(self.dwell_bits) >= DWELL_FRAMES
                {
                    self.begin_exit();
                } else {
                    self.dwell_bits = (f32::from_bits(self.dwell_bits) + sync.max(0.0)).to_bits();
                }
            }
            _ => {}
        }
    }

    pub fn take_failure_talk(&mut self) -> bool {
        std::mem::take(&mut self.pending_failure_talk)
    }
    pub fn failure_talk_finished(&mut self) {
        if self.phase == ItemGetPhase::FailureTalk {
            self.phase = ItemGetPhase::Finished;
            self.result = -1;
        }
    }
    #[must_use]
    pub fn accepting_input(&self) -> bool {
        !self.suspended && self.phase == ItemGetPhase::Active
    }
    #[must_use]
    pub fn snapshot(&self) -> Option<ItemGetSnapshot> {
        (self.visible
            && matches!(
                self.phase,
                ItemGetPhase::Entering | ItemGetPhase::Active | ItemGetPhase::Exiting
            ))
        .then(|| ItemGetSnapshot {
            abstraction: self.abstraction,
            item: self.item,
            result: self.result,
            phase: self.phase,
            clock_bits: self.clock_bits,
            dwell_bits: self.dwell_bits,
            exit_entry_bits: self.exit_entry_bits,
            earlier_exit_bits: self.earlier_exit_bits.clone(),
        })
    }
}

#[cfg(test)]
#[path = "../../tests/unit/message/field_item_get/tests.rs"]
mod tests;
