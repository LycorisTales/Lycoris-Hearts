use super::World;
use crate::message::{OBI_WINDOW, window::message};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CampWindowStatus {
    statuses: Vec<(u32, u8)>,
}

impl CampWindowStatus {
    pub fn push(world: &mut World) -> Self {
        world.window_list_changed();
        let ids = world.messages.open_windows.clone();
        let mut statuses = Vec::with_capacity(ids.len());
        for id in ids {
            send(world, id, message::WINDOW_STATUS);
            statuses.push((id, world.messages.obi_window_result as u8));
            send(world, id, message::SUSPEND);
        }
        Self { statuses }
    }

    /// Pop sends Show/Hide then Suspend/Resume for each captured process ID.
    /// It neither recreates a deleted process nor touches a newly added ID.
    pub fn restore(self, world: &mut World) {
        for (id, status) in self.statuses {
            send(
                world,
                id,
                if status & 1 != 0 {
                    message::SHOW
                } else {
                    message::HIDE
                },
            );
            send(
                world,
                id,
                if status & 2 != 0 {
                    message::SUSPEND
                } else {
                    message::RESUME
                },
            );
        }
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

fn send(world: &mut World, id: u32, message: i32) {
    if id == OBI_WINDOW {
        world.obi_send(message);
    } else {
        world.window_send(id, message, None);
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/camp_window_status/tests.rs"]
mod tests;
