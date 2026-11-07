use crate::{
    combat::reward_results::{LevelGrowth, ReflectionRecord},
    personal::PersonalData,
    world::{EventAssets, World},
};
use std::{io, mem::size_of};

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct State {
    pub stage: u8,
    pub cooldown: f32,
    pub requests: Vec<(u32, u32)>,
    no_window: Vec<u32>,
    completed: Vec<ReflectionRecord>,
}
impl State {
    pub fn request(&mut self, character: u32, current: u32, target: u32) {
        let delta = target.wrapping_sub(current);
        if delta as i32 <= 0 {
            return;
        }
        // CharaParaCode068 passes noWindow=true (USA2868F4).
        self.request_amount(character, delta, true);
    }
    /// Native SetParameter accepts zero EXP and rejects duplicate elements,
    /// including completed elements retained for the results window.
    pub fn request_amount(&mut self, character: u32, delta: u32, no_window: bool) -> bool {
        if self.requests.iter().any(|r| r.0 == character)
            || self.completed.iter().any(|r| r.character == character)
        {
            return false;
        }
        self.requests.push((character, delta));
        if no_window {
            self.no_window.push(character);
        }
        if self.stage == 0 {
            self.stage = 1;
        }
        true
    }
    /// USA2AD800 tests the element's done byte, independently of cooldown.
    pub fn is_waiting(&self, character: u32) -> bool {
        self.requests.iter().any(|request| request.0 == character)
    }
    /// USA2AD850 only exposes completed records in stage3. Acquisition passes
    /// consume=true and owns the copied records before the manager cools down.
    pub fn take_parameter(&mut self, character: u32) -> Option<ReflectionRecord> {
        if self.stage != 3 {
            return None;
        }
        let index = self
            .completed
            .iter()
            .position(|r| r.character == character)?;
        Some(self.completed.remove(index))
    }
    pub fn retained_bytes(&self) -> usize {
        self.requests.capacity() * size_of::<(u32, u32)>()
            + self.no_window.capacity() * size_of::<u32>()
            + self.completed.capacity() * size_of::<ReflectionRecord>()
            + self
                .completed
                .iter()
                .map(|r| r.levels.capacity() * size_of::<LevelGrowth>())
                .sum::<usize>()
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.stage));
        fold(self.cooldown.to_bits());
        fold(self.requests.len() as u32);
        for (character, amount) in &self.requests {
            fold(*character);
            fold(*amount);
            fold(u32::from(self.no_window.contains(character)));
        }
        fold(self.completed.len() as u32);
        for record in &self.completed {
            record.fold_digest(fold);
        }
    }
}
pub fn total(record: &PersonalData) -> u32 {
    u32::from_le_bytes(record.prefix()[0x50..0x54].try_into().unwrap())
}
fn i32_at(bytes: &[u8], at: usize) -> i32 {
    i32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}
fn set_i32(bytes: &mut [u8], at: usize, value: i32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
/// Native growth adds five unsigned source bytes, with signed stat clamps.
pub fn grow(record: &mut PersonalData, growth: [u8; 5]) {
    let b = record.prefix_mut();
    let cap = i32_at(b, 0x0c);
    let base = i32_at(b, 4)
        .wrapping_add(i32::from(growth[0]))
        .max(0)
        .min(cap);
    set_i32(b, 4, base);
    let maximum = base.wrapping_add(i32_at(b, 8)).max(0).min(cap);
    let hp = i32_at(b, 0).max(0).min(maximum);
    set_i32(b, 0, hp);
    for (at, amount) in [0x14, 0x18, 0x1c, 0x20].into_iter().zip(growth[1..].iter()) {
        let value = i32::from(i16::from_le_bytes(b[at..at + 2].try_into().unwrap()));
        b[at..at + 2]
            .copy_from_slice(&((value + i32::from(*amount)).clamp(0, 999) as i16).to_le_bytes());
    }
}

/// Reflect the personal status and retain the original five-stat baseline and
/// source growth rows. The results countdown only reads this snapshot.
fn reflect(
    assets: &mut dyn EventAssets,
    character: u32,
    delta: u32,
    record: &mut PersonalData,
    with_window: bool,
) -> io::Result<ReflectionRecord> {
    if character >= 305 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "experience reflection requires a native person",
        ));
    }
    let mut result = ReflectionRecord::before(character, record);
    let total = total(record).wrapping_add(delta);
    let mut level = record.prefix()[0x25];
    let group = (record.prefix()[0x11] >> 1) & 3;
    while level < 99 {
        let threshold = if group < 3 {
            assets
                .party_experience_threshold(group, level)?
                .ok_or_else(|| io::Error::other("experience threshold unavailable"))?
                as u32
        } else {
            0
        };
        if total < threshold {
            break;
        }
        level += 1;
        let growth = assets
            .experience_growth(character as u16, level)?
            .ok_or_else(|| io::Error::other("experience growth unavailable"))?;
        grow(record, growth);
        if with_window {
            result.levels.push(LevelGrowth { level, growth });
        }
    }
    result.final_level = level.min(99);
    result.final_experience = total.min(9_999_999);
    record.prefix_mut()[0x25] = result.final_level;
    record.prefix_mut()[0x50..0x54].copy_from_slice(&result.final_experience.to_le_bytes());
    Ok(result)
}
impl World {
    pub(crate) fn run_experience(
        &mut self,
        assets: &mut dyn EventAssets,
        sync: f32,
    ) -> io::Result<()> {
        match self.experience.stage {
            1 => {
                // OtherData5 and6 requests. Host assets are synchronous, but
                // the manager's request/wait/reflect stages remain separate.
                if assets.party_experience_threshold(0, 0)?.is_none()
                    || assets.experience_growth(0, 1)?.is_none()
                {
                    return Err(io::Error::other("experience tables unavailable"));
                }
                self.experience.stage = 2;
            }
            2 => self.experience.stage = 3,
            3 => {
                for (character, delta) in self.experience.requests.clone() {
                    self.require_camp_use_write_access(
                        Some(character),
                        "experience growth HP cap writer",
                    )?;
                    let seed = self
                        .session_seed
                        .as_mut()
                        .ok_or_else(|| io::Error::other("experience personal state absent"))?;
                    let record = seed
                        .state
                        .people
                        .get_mut(character)
                        .ok_or_else(|| io::Error::other("experience person absent"))?;
                    let mut staged = record.clone();
                    let no_window = self.experience.no_window.contains(&character);
                    let reflected = reflect(assets, character, delta, &mut staged, !no_window)?;
                    *record = staged;
                    if !no_window {
                        self.experience.completed.push(reflected);
                    }
                    self.experience
                        .requests
                        .retain(|request| request.0 != character);
                    self.experience.no_window.retain(|id| *id != character);
                    self.experience.cooldown = 10.0;
                    self.battle_reflect_personal_growth(character)?;
                }
                self.experience.cooldown -= sync;
                if self.experience.cooldown < 0.0 {
                    self.experience.stage = 0;
                    self.experience.cooldown = 10.0;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/unit/experience/tests.rs"]
mod tests;
