use crate::actors::ActorId;
use std::io;

/// Exact eight-byte RVTC_DATA payload preceding its embedded vtable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LifeCondition {
    pub kind: u8,
    pub subkind: u8,
    pub flags: u16,
    pub value: u32,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DeleteDecision {
    pub include_children: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LifeState {
    pub owner: ActorId,

    pub flags: u32,
    pub field18: u32,
    pub conditions: Vec<LifeCondition>,
}
impl LifeState {
    pub fn new(owner: ActorId) -> Self {
        Self {
            owner,
            flags: 0,
            field18: 0,
            conditions: Vec::new(),
        }
    }
    /// USA Command35 2CFE20..2CFE4C clears the entire condition list and
    /// both control words, then installs only argument bit4 as the all selector.
    /// Equipment's append path deliberately has different retention rules.
    pub fn replace_script(&mut self, request: &crate::commands::actor_requests::LifeController) {
        use crate::commands::actor_requests::LifeTrigger;
        self.flags = u32::from(request.inhibit_delete);
        self.field18 = 0;
        self.conditions.clear();
        self.conditions
            .extend(request.triggers.iter().map(|entry| match entry.trigger {
                LifeTrigger::Timer { seconds } => LifeCondition {
                    kind: 1,
                    subkind: 0,
                    flags: 0,
                    value: seconds.to_bits(),
                },
                LifeTrigger::While {
                    character: (number, variant),
                    condition,
                } => LifeCondition {
                    kind: 6,
                    subkind: 0,
                    flags: condition,
                    value: u32::from(number as u16) | (u32::from(variant as u8) << 16),
                },
            }));
    }
    /// Equipment appends; it never clears an existing list or changes flags.
    /// Native stores the full source word then truncates its low variant byte.
    pub fn append_equipment_transparency(
        &mut self,
        number: u32,
        packed: u32,
        owner_number: u32,
        owner_packed: u32,
    ) -> io::Result<()> {
        let number = if number == 0 { owner_number } else { number };
        let packed = if packed == 0 { owner_packed } else { packed };
        self.conditions.try_reserve(1).map_err(io::Error::other)?;
        self.conditions.push(LifeCondition {
            kind: 6,
            subkind: 0,
            flags: 0x10,
            value: u32::from(number as u16) | (u32::from(packed as u8) << 16),
        });
        Ok(())
    }

    pub fn poll_equipment(
        &self,
        mut transparency_working: impl FnMut(u16, u8) -> io::Result<bool>,
    ) -> io::Result<Option<DeleteDecision>> {
        let mut settled = 0;
        for condition in &self.conditions {
            let held = match condition.kind {
                0 => false,
                6 if condition.flags == 0x10 => {
                    transparency_working(condition.value as u16, (condition.value >> 16) as u8)?
                }
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        format!(
                            "life condition type{} flags{:04x} is not owned by equipment polling",
                            condition.kind, condition.flags
                        ),
                    ));
                }
            };
            if !held {
                settled += 1;
                if self.flags & 1 == 0 {
                    return Ok(Some(DeleteDecision {
                        include_children: self.flags & 2 != 0,
                    }));
                }
            }
        }
        Ok(
            (settled == self.conditions.len()).then_some(DeleteDecision {
                include_children: self.flags & 2 != 0,
            }),
        )
    }
}
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LifeControllers {
    #[serde_as(as = "[_; 196]")]
    slots: [Option<LifeState>; 196],
}
impl Default for LifeControllers {
    fn default() -> Self {
        Self {
            slots: std::array::from_fn(|_| None),
        }
    }
}
impl LifeControllers {
    pub fn get(&self, id: ActorId) -> Option<&LifeState> {
        self.slots
            .get(usize::from(id.index))
            .and_then(Option::as_ref)
            .filter(|s| s.owner == id)
    }
    pub fn get_mut(&mut self, id: ActorId) -> Option<&mut LifeState> {
        self.slots
            .get_mut(usize::from(id.index))
            .and_then(Option::as_mut)
            .filter(|s| s.owner == id)
    }
    /// Native allocation succeeds in this host state path; host allocation
    /// failures remain explicit errors, never simulated native successes.
    pub fn ensure(&mut self, id: ActorId) -> io::Result<&mut LifeState> {
        let slot = self.slots.get_mut(usize::from(id.index)).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "life controller slot outside196",
            )
        })?;
        if slot.as_ref().is_some_and(|s| s.owner != id) {
            return Err(io::Error::other(
                "life controller slot reused without release",
            ));
        }
        Ok(slot.get_or_insert_with(|| LifeState::new(id)))
    }
    /// CharacterRelease286050 destroys conditions and clears the slot.
    pub fn release(&mut self, id: ActorId) -> io::Result<()> {
        let slot = self.slots.get_mut(usize::from(id.index)).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "life controller slot outside196",
            )
        })?;
        if slot.as_ref().is_some_and(|s| s.owner != id) {
            return Err(io::Error::other("life release generation mismatch"));
        }
        *slot = None;
        Ok(())
    }
    pub fn is_pristine(&self) -> bool {
        self.slots.iter().all(Option::is_none)
    }
    pub fn retained_bytes(&self) -> usize {
        self.slots
            .iter()
            .flatten()
            .map(|s| s.conditions.capacity() * std::mem::size_of::<LifeCondition>())
            .sum()
    }
    pub fn fold_digest(&self, bytes: &mut dyn FnMut(&[u8])) {
        for slot in &self.slots {
            bytes(&[slot.is_some() as u8]);
            if let Some(s) = slot {
                bytes(&s.owner.index.to_le_bytes());
                bytes(&s.owner.generation.to_le_bytes());
                bytes(&s.flags.to_le_bytes());
                bytes(&s.field18.to_le_bytes());
                bytes(&(s.conditions.len() as u64).to_le_bytes());
                for c in &s.conditions {
                    bytes(&[c.kind, c.subkind]);
                    bytes(&c.flags.to_le_bytes());
                    bytes(&c.value.to_le_bytes());
                }
            }
        }
    }
}
#[cfg(test)]
#[path = "../tests/unit/life_controller/tests.rs"]
mod tests;
