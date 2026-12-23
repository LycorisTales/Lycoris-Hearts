//! Equipment element model slots.
use std::io;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EquipmentModelSlot<T> {
    pub number: u16,
    pub flags: u8,
    pub character: Option<T>,
}

impl<T> Default for EquipmentModelSlot<T> {
    fn default() -> Self {
        Self {
            number: 0,
            flags: 0,
            character: None,
        }
    }
}

pub trait EquipmentModelOwner<T> {
    fn request_data(&mut self, number: u16) -> io::Result<()>;

    fn empty_variant(&mut self, number: u16) -> io::Result<u32>;
    fn create_character(&mut self, number: u16, packed: u32) -> io::Result<Option<T>>;

    fn load_character(&mut self, character: &T) -> io::Result<()>;
}

/// Scene-owned removal operations for an equipment character.
/// T is a character handle; the scene retains the character after slot release.
pub trait EquipmentRemovalOwner<T> {
    type FadeContext;
    /// Host bridge: broadcasts issued while the current list is borrowed out.
    fn take_released_characters(&mut self) -> Vec<T> {
        Vec::new()
    }
    /// Resolve submanagers7/1, slot<196, auto-rate animator and per-character
    /// life controller (creating the latter when absent). None selects immediate
    /// deletion when either required per-character manager is unavailable.
    fn prepare_fade(&mut self, character: &T) -> io::Result<Option<Self::FadeContext>>;

    fn play_fade(&mut self, context: &Self::FadeContext, duration: f32) -> io::Result<()>;
    /// Allocate/register RVTC type6 condition with flags10 and the character's ID/variant
    /// (falling back to the life owner's ID/variant when either is zero).
    /// A condition allocation failure leaves the fade running, with no
    /// immediate-delete fallback. Implementations must preserve that behavior.
    fn queue_delete(&mut self, context: &Self::FadeContext, character: &T) -> io::Result<()>;

    fn delete_immediately(&mut self, character: &T) -> io::Result<()>;
}

pub trait EquipmentResourceOwner<T>: EquipmentRemovalOwner<T> {
    fn release_model(&mut self, number: u16) -> io::Result<()>;

    fn release_animation(&mut self, number: u16) -> io::Result<()>;
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EquipmentElement<T> {
    pub item: u16,
    pub category: u8,
    pub attachment_code: u8,
    pub models: [EquipmentModelSlot<T>; 2],
}

impl<T> Default for EquipmentElement<T> {
    fn default() -> Self {
        Self {
            item: 0,
            category: 0,
            attachment_code: 0,
            models: std::array::from_fn(|_| EquipmentModelSlot::default()),
        }
    }
}

impl<T> EquipmentElement<T> {
    /// Explicit teardown is fallible, so it cannot be a Rust Drop
    /// implementation. Consumes the detached element;
    /// errors require the session to halt, not retry already-released resources.
    pub fn destroy(
        mut self,
        fade_duration: f32,
        owner: &mut impl EquipmentResourceOwner<T>,
    ) -> io::Result<()> {
        for index in 0..2 {
            let number = self.models[index].number;
            if number == 0 {
                continue;
            }
            self.delete(index as u32, fade_duration, owner)?;
            owner.release_model(number)?;
            owner.release_animation(number)?;
        }
        Ok(())
    }

    pub fn delete(
        &mut self,
        index: u32,
        fade_duration: f32,
        owner: &mut impl EquipmentRemovalOwner<T>,
    ) -> io::Result<()> {
        let Some(slot) = self.models.get_mut(index as usize) else {
            return Ok(());
        };
        let Some(character) = slot.character.take() else {
            return Ok(());
        };
        slot.flags = (slot.flags & !3) | 2;
        // An EE float compare against zero: negative durations and NaN also
        // take the nonzero branch; input validation belongs to the global owner.
        if fade_duration != 0.0
            && let Some(context) = owner.prepare_fade(&character)?
        {
            owner.play_fade(&context, fade_duration)?;
            return owner.queue_delete(&context, &character);
        }
        owner.delete_immediately(&character)
    }

    pub fn set_number(
        &mut self,
        index: u32,
        number: u32,
        owner: &mut impl EquipmentModelOwner<T>,
    ) -> io::Result<()> {
        let Some(slot) = self.models.get_mut(index as usize) else {
            return Ok(());
        };
        if slot.number != 0 || !is_equipment_model(number) {
            return Ok(());
        }
        slot.number = number as u16;
        // The number is stored first; a host failure must not roll it back.
        owner.request_data(slot.number)
    }

    pub fn create(
        &mut self,
        index: u32,
        parent: u32,
        mode: u32,
        owner: &mut impl EquipmentModelOwner<T>,
    ) -> io::Result<()> {
        let Some(slot) = self.models.get_mut(index as usize) else {
            return Ok(());
        };
        if slot.character.is_some() || slot.number == 0 {
            return Ok(());
        }
        let packed = ((parent & 0xffff) << 8)
            | (mode << 20)
            | (u32::from(self.category) << 28)
            | owner.empty_variant(slot.number)?;
        slot.character = owner.create_character(slot.number, packed)?;
        if let Some(character) = &slot.character {
            owner.load_character(character)?;
            slot.flags = (slot.flags & !0xc) | 4;
        }
        Ok(())
    }
}

/// The disc's equipment band (3001 to 3186) and the models a mod adds past it.
pub fn is_equipment_model(number: u32) -> bool {
    (3001..3187).contains(&number)
        || lycoris_formats::datacenter::added_equipment_disk(number).is_some()
}

pub trait EquipmentRunOwner<T> {
    fn is_loading(&mut self, child: &T, mask: u16) -> io::Result<i32>;
    /// True when the parent has no render data, otherwise its no-render bit.
    fn parent_no_render(&mut self, parent: &T) -> io::Result<bool>;
    /// The return value is ignored; an already-attached handler can refuse.
    fn attach_data(&mut self, child: &T, no_render: bool) -> io::Result<()>;

    fn attach_parent(&mut self, child: &T, parent: &T, bone: &[u8; 9]) -> io::Result<bool>;

    fn delete_character(&mut self, child: &T) -> io::Result<()>;
    /// Identity posture then zero local position, in that order.
    fn reset_transform(&mut self, child: &T) -> io::Result<()>;

    fn clear_collision(&mut self, child: &T) -> io::Result<()>;

    fn clear_render_flags(&mut self, child: &T) -> io::Result<()>;

    fn play_attach_fade(&mut self, child: &T, duration: f32) -> io::Result<()>;
}

impl<T: Clone + PartialEq> EquipmentElement<T> {
    /// Releases a character deleted from outside; visits both slots.
    pub fn release_external(&mut self, character: &T) {
        for slot in &mut self.models {
            if slot.character.as_ref() == Some(character) {
                slot.character = None;
                slot.flags = (slot.flags & !3) | 2;
            }
        }
    }

    /// Advances both slots. Completion bit 8 can still be set on later Runs.
    /// A host error is terminal for this Run; callers must not silently retry
    /// callbacks which already mutated state.
    pub fn run(
        &mut self,
        parent: &T,
        fade_duration: f32,
        owner: &mut impl EquipmentRunOwner<T>,
    ) -> io::Result<()> {
        for index in 0..2 {
            if self.models[index].flags & 12 == 0 {
                continue;
            }
            let Some(child) = self.models[index].character.clone() else {
                continue;
            };
            if owner.is_loading(&child, 0xffff)? != 0 {
                continue;
            }
            if is_equipment_model(u32::from(self.models[index].number)) {
                let mut bone = match self.category {
                    1 => *b"Weapon01\0",
                    2 => *b"Shield01\0",
                    3 => *b"Acceso01\0",
                    _ => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "equipment category outside native bone table",
                        ));
                    }
                };
                bone[6] = b'0' + self.attachment_code / 10;
                bone[7] = b'0' + self.attachment_code % 10;
                let no_render = owner.parent_no_render(parent)?;
                owner.attach_data(&child, no_render)?;
                if owner.attach_parent(&child, parent, &bone)? {
                    owner.reset_transform(&child)?;
                    owner.clear_collision(&child)?;
                    owner.clear_render_flags(&child)?;
                    if fade_duration != 0.0 {
                        owner.play_attach_fade(&child, fade_duration)?;
                    }
                    self.models[index].flags = (self.models[index].flags & !3) | 1;
                } else {
                    owner.delete_character(&child)?;

                    self.release_external(&child);
                    self.models[index].flags = (self.models[index].flags & !3) | 2;
                }
            }
            self.models[index].flags = (self.models[index].flags & !12) | 8;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/unit/equipment_element/usa_run_tests.rs"]
mod usa_run_tests;
