use super::World;
use crate::message::{OBI_WINDOW, window::message};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CampWindowStatus {
    statuses: Vec<(u32, u8)>,
}

impl CampWindowStatus {
    pub fn push(world: &mut World) -> std::io::Result<Self> {
        Self::push_with_flags(world, true, true)
    }

    /// USA2C1BF8..2C1C40: false keep_show hides, true halt suspends.
    /// Camp keeps visibility; Command11 mode1 hides and suspends.
    pub fn push_with_flags(
        world: &mut World,
        keep_show: bool,
        halt: bool,
    ) -> std::io::Result<Self> {
        world.window_list_changed();
        let ids = world.messages.open_windows.clone();
        let mut statuses = Vec::with_capacity(ids.len());
        for id in ids {
            send(world, id, message::WINDOW_STATUS)?;
            statuses.push((id, world.messages.obi_window_result as u8));
            if !keep_show {
                send(world, id, message::HIDE)?;
            }
            if halt {
                send(world, id, message::SUSPEND)?;
            }
        }
        Ok(Self { statuses })
    }

    /// Pop sends Show/Hide then Suspend/Resume for each captured process ID.
    /// It neither recreates a deleted process nor touches a newly added ID.
    pub fn restore(self, world: &mut World) -> std::io::Result<()> {
        for (id, status) in self.statuses {
            send(
                world,
                id,
                if status & 1 != 0 {
                    message::SHOW
                } else {
                    message::HIDE
                },
            )?;
            send(
                world,
                id,
                if status & 2 != 0 {
                    message::SUSPEND
                } else {
                    message::RESUME
                },
            )?;
        }
        Ok(())
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.statuses.len() as u32);
        for (id, status) in &self.statuses {
            fold(*id);
            fold(u32::from(*status));
        }
    }

    pub fn retained_bytes(&self) -> usize {
        self.statuses.capacity() * std::mem::size_of::<(u32, u8)>()
    }
}

fn send(world: &mut World, id: u32, message: i32) -> std::io::Result<()> {
    if id == OBI_WINDOW {
        world.obi_send(message);
    } else if matches!(id, 3 | 4 | 8 | 0xe | 0x0f | 0x10 | 0x15 | 0x1b)
        && (world.battle.presentation.windows.contains_key(&(id as u16))
            || id == 3 && world.battle.presentation.results.is_some()
            || id == 4 && world.battle.presentation.analysis.is_some()
            || id == 0x0f && world.battle.presentation.countdown.is_some()
            || id == 0x15 && world.battle.presentation.tactics.is_some())
    {
        // PushWindowStatus2C1B70 walks the common native process list;
        // battle facades participate in the same status/suspend messages.
        world.battle_window_message(id as u16, message as u32)?;
    } else {
        world.window_send(id, message, None);
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/unit/world/camp_window_status/tests.rs"]
mod tests;
