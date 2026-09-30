//! Secondary-volume slot lifecycle from 0x2439EC..0x243C38.
use std::io;

#[derive(Debug, Clone, Copy)]
pub struct Secondary<Id> {
    pub object: Id,
    /// Original caster light-row index, not the manager light index.
    pub light_row: Option<u8>,
    pub remaining: u32,
}

pub struct SecondaryShadows<Id> {
    slots: [Option<Secondary<Id>>; 3],
}

impl<Id: Copy> Default for SecondaryShadows<Id> {
    fn default() -> Self {
        Self { slots: [None; 3] }
    }
}

impl<Id: Copy> SecondaryShadows<Id> {
    pub fn slots(&self) -> &[Option<Secondary<Id>>; 3] {
        &self.slots
    }

    /// Call after mesh/caster/light preparation gates. `selected_rows` already
    /// reflects sorting and limits; eligible_light_count is counted before limits; row zero uses the primary shadow. The owner
    /// creates/clones scene objects and releases caster references on destruction.
    /// A failed allocation/clone is None, which leaves that slot unavailable.
    pub fn prepare(
        &mut self,
        selected_rows: &[u8],
        eligible_light_count: usize,
        shared_rate: f32,
        retention: u32,
        mut create: impl FnMut(usize) -> io::Result<Option<Id>>,
        mut release: impl FnMut(Id) -> io::Result<()>,
    ) -> io::Result<()> {
        if eligible_light_count > 4
            || selected_rows.len() > eligible_light_count
            || selected_rows.iter().any(|&row| row > 3)
            || !shared_rate.is_finite()
            || shared_rate < 0.0
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid secondary shadow selection",
            ));
        }
        // Engine branches before the aging loop on these two gates.
        if eligible_light_count == 0 || shared_rate == 0.0 {
            return Ok(());
        }
        for slot in &mut self.slots {
            if let Some(secondary) = slot {
                secondary.light_row = None;
                secondary.remaining = secondary.remaining.wrapping_sub(1);
                if secondary.remaining == 0 {
                    release(secondary.object)?;
                    *slot = None;
                }
            }
        }
        for (slot_index, &row) in selected_rows.iter().skip(1).enumerate() {
            let slot = &mut self.slots[slot_index];
            if slot.is_none() {
                *slot = create(slot_index)?.map(|object| Secondary {
                    object,
                    light_row: None,
                    remaining: 0,
                });
            }
            if let Some(secondary) = slot {
                secondary.remaining = retention;
                secondary.light_row = Some(row);
            }
        }
        Ok(())
    }
}
