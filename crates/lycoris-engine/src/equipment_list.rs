use crate::equipment_element::{EquipmentElement, EquipmentModelOwner, EquipmentResourceOwner};
use lycoris_formats::item_parameters::ItemParameters;
use std::io;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EquipmentList<T> {
    elements: Vec<EquipmentElement<T>>,
    pending: Option<EquipmentElement<T>>,
    failed: bool,
}
impl<T> Default for EquipmentList<T> {
    fn default() -> Self {
        Self {
            elements: Vec::new(),
            pending: None,
            failed: false,
        }
    }
}
pub struct EquipmentDisplay {
    pub item: i32,
    pub kind: i32,
    pub mode: u32,
    pub parent: u32,
    pub fade_duration: f32,
}
impl<T: Clone + PartialEq> EquipmentList<T> {
    /// List destructor visits insertion order. On host failure, retain the
    /// remaining elements and latch failure; the session must not retry teardown.
    pub fn release(
        &mut self,
        fade_duration: f32,
        owner: &mut impl EquipmentResourceOwner<T>,
    ) -> io::Result<()> {
        self.remove_matching(None, fade_duration, owner)
    }

    pub fn elements(&self) -> &[EquipmentElement<T>] {
        &self.elements
    }
    pub fn failed(&self) -> bool {
        self.failed
    }
    pub fn display(
        &mut self,
        request: EquipmentDisplay,
        table: &ItemParameters<'_>,
        owner: &mut (impl EquipmentModelOwner<T> + EquipmentResourceOwner<T>),
    ) -> io::Result<()> {
        if self.failed {
            return Err(io::Error::other("equipment list previously failed"));
        }
        let result = self.apply(request, table, owner);
        self.receive_releases(owner);
        if result.is_err() {
            self.failed = true;
        }
        result
    }
    fn apply(
        &mut self,
        r: EquipmentDisplay,
        table: &ItemParameters<'_>,
        owner: &mut (impl EquipmentModelOwner<T> + EquipmentResourceOwner<T>),
    ) -> io::Result<()> {
        let parameter = if r.item >= 0 {
            Some(table.record(r.item as u32)?)
        } else {
            None
        };
        if r.kind > 0 {
            let p = parameter.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "negative equipment item with positive category requires invalid native table access"))?;
            if r.kind != i32::from(p.kind()) {
                return Ok(());
            }
        }
        let mode = r.mode & 0x7f;
        let mut index = 0;
        let mut found = false;
        while index < self.elements.len() {
            if r.item >= 0 && r.item != i32::from(self.elements[index].item) {
                index += 1;
                continue;
            }
            found = true;
            if mode == 0 {
                // Native unlinks before invoking the destructor.
                let result = self.elements.remove(index).destroy(r.fade_duration, owner);
                self.receive_releases(owner);
                result?;
            } else {
                for slot in 0..2 {
                    if mode == 1 {
                        self.elements[index].create(slot, r.parent, 0, owner)?;
                    } else {
                        self.elements[index].delete(slot, r.fade_duration, owner)?;
                    }
                }
                self.receive_releases(owner);
                index += 1;
            }
            if r.item >= 0 {
                break;
            }
        }
        if found || r.item < 0 || mode == 0 {
            return Ok(());
        }
        let p = parameter.ok_or_else(|| io::Error::other("missing equipment parameter"))?;
        if p.modeling_value() == 0 {
            return Ok(());
        }
        self.elements.try_reserve(1).map_err(io::Error::other)?;
        let bytes = p.bytes();
        let mut element = EquipmentElement {
            item: r.item as u16,
            category: p.kind(),
            attachment_code: (((u16::from_le_bytes([bytes[0x18], bytes[0x19]]) >> 7) & 15) as u8
                * 10)
                | (bytes[0x1b] >> 6),
            ..EquipmentElement::default()
        };
        // Keep partial initialization on host failure for diagnostics; do not
        // publish it into the live list before the native Add point.
        let result = (|| {
            for slot in 0..2 {
                let offset = slot as usize * 2;
                element.set_number(
                    slot,
                    u32::from(u16::from_le_bytes([bytes[offset], bytes[offset + 1]])),
                    owner,
                )?;
                if mode == 1 {
                    element.create(slot, r.parent, 0, owner)?;
                }
            }
            Ok(())
        })();
        match result {
            Ok(()) => self.elements.push(element),
            Err(error) => {
                self.pending = Some(element);
                return Err(error);
            }
        }
        Ok(())
    }
}

/// USA CharacterRun297280: personal pruning applies only to ordinary person
/// identities (number<305 and the entire packed word zero).
impl<T: Clone + PartialEq> EquipmentList<T> {
    pub fn run(
        &mut self,
        parent: &T,
        identity: crate::character_lookup::CharacterIdentity,
        fade_duration: f32,
        is_equipped: impl FnMut(u16) -> io::Result<bool>,
        owner: &mut (impl crate::equipment_element::EquipmentRunOwner<T> + EquipmentResourceOwner<T>),
    ) -> io::Result<()> {
        self.run_with_fades(
            parent,
            identity,
            fade_duration,
            fade_duration,
            is_equipped,
            owner,
        )
    }

    pub fn run_with_fades(
        &mut self,
        parent: &T,
        identity: crate::character_lookup::CharacterIdentity,
        delete_fade: f32,
        attach_fade: f32,
        mut is_equipped: impl FnMut(u16) -> io::Result<bool>,
        owner: &mut (impl crate::equipment_element::EquipmentRunOwner<T> + EquipmentResourceOwner<T>),
    ) -> io::Result<()> {
        if self.failed {
            return Err(io::Error::other("equipment list previously failed"));
        }
        let result = (|| {
            let mut index = 0;
            while index < self.elements.len() {
                if identity.number < 305
                    && identity.packed == 0
                    && !is_equipped(self.elements[index].item)?
                {
                    // Unlink before destructor; visit the saved successor next.
                    let result = self.elements.remove(index).destroy(delete_fade, owner);
                    self.receive_releases(owner);
                    result?;
                } else {
                    let result = self.elements[index].run(parent, attach_fade, owner);
                    self.receive_releases(owner);
                    result?;
                    index += 1;
                }
            }
            Ok(())
        })();
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    fn receive_releases(
        &mut self,
        owner: &mut impl crate::equipment_element::EquipmentRemovalOwner<T>,
    ) {
        for character in owner.take_released_characters() {
            self.release_external(&character);
        }
    }
    /// Detach's removal arm requires no new model admission or parameter read.
    pub(crate) fn remove_matching(
        &mut self,
        item: Option<u16>,
        fade: f32,
        owner: &mut impl EquipmentResourceOwner<T>,
    ) -> io::Result<()> {
        if self.failed {
            return Err(io::Error::other("equipment list previously failed"));
        }
        let mut index = 0;
        while index < self.elements.len() {
            if item.is_some_and(|id| id != self.elements[index].item) {
                index += 1;
                continue;
            }
            let result = self.elements.remove(index).destroy(fade, owner);
            self.receive_releases(owner);
            if let Err(error) = result {
                self.failed = true;
                return Err(error);
            }
            if item.is_some() {
                break;
            }
        }
        Ok(())
    }
    pub fn release_external(&mut self, character: &T) {
        for element in &mut self.elements {
            element.release_external(character);
        }
    }
}

/// Character-manager slot ownership. Empty entries are absent native managers,
/// not allocated lists; callers must invoke character_created at actual creation.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(bound(
    serialize = "T: serde::Serialize",
    deserialize = "T: serde::Deserialize<'de>"
))]
pub struct EquipmentSlots<T> {
    #[serde_as(as = "[_; 196]")]
    slots: [Option<EquipmentList<T>>; 196],
    // A temporarily moved list still exists natively. Never mistake its host
    // borrow for an absent manager during a synchronous script callback.
    #[serde_as(as = "[_; 196]")]
    borrowed: [bool; 196],
    pub attach_fade_bits: u32,
    pub delete_fade_bits: u32,
}
impl<T> Default for EquipmentSlots<T> {
    fn default() -> Self {
        Self {
            slots: std::array::from_fn(|_| None),
            borrowed: [false; 196],
            attach_fade_bits: 0,
            delete_fade_bits: 0,
        }
    }
}
impl<T: Clone + PartialEq> EquipmentSlots<T> {
    pub fn find_for_display(
        &mut self,
        identities: &[crate::character_lookup::CharacterIdentity],
        number: i32,
        variant: u32,
        resolve_common: impl FnOnce(u32) -> io::Result<u32>,
    ) -> io::Result<
        Option<(
            crate::character_lookup::CharacterIdentity,
            &mut EquipmentList<T>,
        )>,
    > {
        let Some(index) = crate::character_lookup::find_character(
            identities,
            number,
            variant,
            None,
            255,
            resolve_common,
        )?
        else {
            return Ok(None);
        };
        self.require_available(index)?;
        Ok(self.get_mut(index).map(|list| (identities[index], list)))
    }
    /// USA GetEquipedCharacterCls296CF0. Count matching list elements, not
    /// actors: an empty primary at the requested ordinal returns null immediately.
    pub fn equipped_character(
        &self,
        identities: &[crate::character_lookup::CharacterIdentity],
        parent: (u16, u16),
        category: u32,
        ordinal: u32,
        resolve_common: impl FnOnce(u32) -> io::Result<u32>,
    ) -> io::Result<Option<&T>> {
        // Native zero-character lookup reports an error and returns null.
        // Keep the port's explicit error from find_character for that boundary.
        let Some(index) = crate::character_lookup::find_character(
            identities,
            i32::from(parent.0),
            u32::from(parent.1),
            None,
            255,
            resolve_common,
        )?
        else {
            return Ok(None);
        };
        self.require_available(index)?;
        let Some(list) = self.get(index) else {
            return Ok(None);
        };
        if list.failed() {
            return Err(io::Error::other("equipment lookup on failed list"));
        }
        Ok(list
            .elements
            .iter()
            .filter(|element| u32::from(element.category) == category)
            .nth(ordinal as usize)
            .and_then(|element| element.models[0].character.as_ref()))
    }

    pub fn require_available(&self, slot: usize) -> io::Result<()> {
        let borrowed = self.borrowed.get(slot).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "equipment slot outside196")
        })?;
        if *borrowed {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "reentrant equipment access to a borrowed live list is not owned",
            ));
        }
        Ok(())
    }
    pub(crate) fn take(&mut self, slot: usize) -> io::Result<Option<EquipmentList<T>>> {
        self.require_available(slot)?;
        let list = self.slots[slot].take();
        self.borrowed[slot] = list.is_some();
        Ok(list)
    }
    pub(crate) fn put(&mut self, slot: usize, list: EquipmentList<T>) {
        assert!(
            self.borrowed[slot] && self.slots[slot].is_none(),
            "equipment callback replaced or lost active list ownership"
        );
        self.slots[slot] = Some(list);
        self.borrowed[slot] = false;
    }
    /// End a successful native list destruction without returning its value.
    pub(crate) fn finish_release(&mut self, slot: usize) {
        assert!(
            self.borrowed[slot] && self.slots[slot].is_none(),
            "equipment release lost active list ownership"
        );
        self.borrowed[slot] = false;
    }
    pub fn get(&self, slot: usize) -> Option<&EquipmentList<T>> {
        self.slots.get(slot).and_then(Option::as_ref)
    }
    pub fn get_mut(&mut self, slot: usize) -> Option<&mut EquipmentList<T>> {
        self.slots.get_mut(slot).and_then(Option::as_mut)
    }
    /// USA CharacterCreate297660. Existing lists indicate missing release by the
    /// caller; refuse to overwrite owned resources. Native assumes a fresh slot.
    pub fn character_created(&mut self, slot: usize, character: u32) -> io::Result<()> {
        self.require_available(slot)?;
        let target = self.slots.get_mut(slot).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "equipment slot outside196")
        })?;
        if character >= 2251 {
            return Ok(());
        }
        if target.is_some() {
            return Err(io::Error::other("equipment slot reused before release"));
        }
        *target = Some(EquipmentList::default());
        Ok(())
    }
    /// USA CharacterRelease297590: destroy the list before clearing its slot.
    pub fn character_released(
        &mut self,
        slot: usize,
        fade_duration: f32,
        owner: &mut impl EquipmentResourceOwner<T>,
    ) -> io::Result<()> {
        self.require_available(slot)?;
        let target = self.slots.get_mut(slot).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "equipment slot outside196")
        })?;
        if let Some(list) = target {
            list.release(fade_duration, owner)?;
        }
        *target = None;
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/unit/equipment_list/usa_reference_tests.rs"]
mod usa_reference_tests;

impl<T: Clone + PartialEq> EquipmentSlots<T> {
    /// USA CharacterDettachData2974E8..29753C broadcasts through all196 lists.
    /// The caller owns the flags&1 gate and removal of the character's own items.
    pub fn release_external(&mut self, character: &T) {
        for list in self.slots.iter_mut().flatten() {
            list.release_external(character);
        }
    }
}

/// CharacterDettachData297460 selection. `equipped` follows the personal
/// inventory's compact row order, including duplicate equipped item IDs.
pub struct EquipmentModelDetach<'a> {
    pub slot: usize,
    pub identity: crate::character_lookup::CharacterIdentity,
    pub mode: u32,
    pub equipped: &'a [u16],
    pub fade_duration: f32,
}
impl<T: Clone + PartialEq> EquipmentSlots<T> {
    pub fn character_detached(
        &mut self,
        character: &T,
        request: EquipmentModelDetach<'_>,
        table: &ItemParameters<'_>,
        owner: &mut (impl EquipmentModelOwner<T> + EquipmentResourceOwner<T>),
    ) -> io::Result<()> {
        if request.mode & 1 == 0 {
            return Ok(());
        }
        self.require_available(request.slot)?;
        if let Some(list) = self.get_mut(request.slot) {
            let display = |item| EquipmentDisplay {
                item,
                kind: -1,
                mode: 0,
                parent: request.identity.number,
                fade_duration: request.fade_duration,
            };
            if request.identity.number < 305 && request.identity.packed == 0 {
                for &item in request.equipped {
                    list.display(display(i32::from(item)), table, owner)?;
                }
            } else {
                list.display(display(-1), table, owner)?;
            }
        }
        // This occurs even when the detached character has no own list.
        self.release_external(character);
        Ok(())
    }

    pub fn character_attached(
        &mut self,
        slot: usize,
        character: &T,
        identity: crate::character_lookup::CharacterIdentity,
        mode: u32,
        fade_duration: f32,
        is_equipped: impl FnMut(u16) -> io::Result<bool>,
        owner: &mut (impl crate::equipment_element::EquipmentRunOwner<T> + EquipmentResourceOwner<T>),
    ) -> io::Result<()> {
        if mode & 1 == 0 {
            return Ok(());
        }
        self.require_available(slot)?;
        if let Some(list) = self.get_mut(slot) {
            list.run(character, identity, fade_duration, is_equipped, owner)?;
        }
        Ok(())
    }
}

impl<T> EquipmentSlots<T> {
    /// Preview recovery after a Run stopped part-way: a list whose failure
    /// latched retries on its next use, and a list lost while it was borrowed
    /// leaves its slot empty instead of refusing every later access. Strict
    /// rolls the whole Run back and never needs this.
    pub fn release_failures(&mut self) {
        for list in self.slots.iter_mut().flatten() {
            list.failed = false;
        }
        self.borrowed = [false; 196];
    }

    pub fn is_pristine(&self) -> bool {
        self.attach_fade_bits == 0
            && self.delete_fade_bits == 0
            && self.slots.iter().all(Option::is_none)
            && !self.borrowed.iter().any(|borrowed| *borrowed)
    }
    /// Slot array, list metadata and partial pending element are inline in the
    /// owning WorldState. Only live Vec allocations are charged here.
    pub fn retained_bytes(&self) -> usize {
        self.slots
            .iter()
            .flatten()
            .map(|list| list.elements.capacity() * std::mem::size_of::<EquipmentElement<T>>())
            .sum()
    }
}
impl EquipmentSlots<crate::actors::ActorId> {
    /// Retains native list order and slot flags, including detached children,
    /// failed partial creation and generational scene identities.
    pub fn fold_digest(&self, bytes: &mut dyn FnMut(&[u8])) {
        fn element(e: &EquipmentElement<crate::actors::ActorId>, bytes: &mut dyn FnMut(&[u8])) {
            bytes(&e.item.to_le_bytes());
            bytes(&[e.category, e.attachment_code]);
            for slot in &e.models {
                bytes(&slot.number.to_le_bytes());
                bytes(&[slot.flags, u8::from(slot.character.is_some())]);
                if let Some(id) = slot.character {
                    bytes(&id.index.to_le_bytes());
                    bytes(&id.generation.to_le_bytes());
                }
            }
        }
        // Settled states keep their historical digest. An interrupted callback
        // snapshot must remain distinguishable from truly absent native lists.
        if self.borrowed.iter().any(|borrowed| *borrowed) {
            bytes(b"equipment-borrowed");
            for borrowed in self.borrowed {
                bytes(&[u8::from(borrowed)]);
            }
        }
        bytes(&self.attach_fade_bits.to_le_bytes());
        bytes(&self.delete_fade_bits.to_le_bytes());
        for list in &self.slots {
            bytes(&[u8::from(list.is_some())]);
            if let Some(list) = list {
                bytes(&[u8::from(list.failed)]);
                bytes(&(list.elements.len() as u64).to_le_bytes());
                for e in &list.elements {
                    element(e, bytes);
                }
                bytes(&[u8::from(list.pending.is_some())]);
                if let Some(e) = &list.pending {
                    element(e, bytes);
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/equipment_list/checkpoint_tests.rs"]
mod checkpoint_tests;

#[cfg(test)]
#[path = "../tests/unit/equipment_list/helpers.rs"]
mod test_helpers;
