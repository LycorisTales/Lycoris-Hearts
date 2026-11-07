//! Event-value helpers recovered at debug 2E4E10..2E4FDC.
use std::io;

/// Global values belong to the session; locals and mode byte belong to a script
/// slot. Initialization must come from the caller's explicit entry profile.
#[serde_with::serde_as]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EventValues {
    #[serde_as(as = "[_; 256]")]
    pub global: [u32; 256],
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ScriptValues {
    pub local: [u32; 10],
    pub mode: u8,
}

impl EventValues {
    pub fn set(&mut self, id: i32, value: u32, slot: Option<&mut ScriptValues>) {
        if let Some(target) = usize::try_from(id)
            .ok()
            .and_then(|id| self.global.get_mut(id))
        {
            *target = value;
        } else if let Some(target) = slot.and_then(|slot| {
            id.checked_sub(1000)
                .and_then(|id| usize::try_from(id).ok())
                .and_then(|id| slot.local.get_mut(id))
        }) {
            *target = value;
        }
    }

    pub fn get(
        &mut self,
        id: i32,
        slot: Option<&ScriptValues>,
        random: impl FnOnce() -> io::Result<u32>,
    ) -> io::Result<u32> {
        if id < 1000 {
            let previous = usize::try_from(id)
                .ok()
                .and_then(|id| self.global.get(id))
                .copied()
                .unwrap_or(0);
            if id == 0 {
                self.global[0] = random()? & 0x7fff_ffff;
            }
            return Ok(previous);
        }
        let Some(slot) = slot else { return Ok(0) };
        Ok(match id {
            1000..=1009 => slot.local[(id - 1000) as usize],
            1100 => u32::from(slot.mode & 3),
            1101 => u32::from((slot.mode >> 2) & 1),
            1102 => u32::from((slot.mode >> 3) & 1),
            _ => 0,
        })
    }
}
