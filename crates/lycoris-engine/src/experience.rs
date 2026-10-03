use crate::{
    personal::PersonalData,
    world::{EventAssets, World},
};
use std::io;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub stage: u8,
    pub cooldown: f32,
    pub requests: Vec<(u32, u32)>,
}
impl State {
    pub fn request(&mut self, character: u32, current: u32, target: u32) {
        let delta = target.wrapping_sub(current);
        if delta as i32 <= 0 || self.requests.iter().any(|r| r.0 == character) {
            return;
        }
        self.requests.push((character, delta));
        if self.stage == 0 {
            self.stage = 1;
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
                    let Some(seed) = self.session_seed.as_mut() else {
                        continue;
                    };
                    let Some(record) = seed.state.people.get_mut(character) else {
                        continue;
                    };
                    let total = total(record).wrapping_add(delta);
                    let mut level = record.prefix()[0x25];
                    let group = (record.prefix()[0x11] >> 1) & 3;
                    while level < 99 {
                        let threshold = if group < 3 {
                            assets
                                .party_experience_threshold(group, level)?
                                .ok_or_else(|| {
                                    io::Error::other("experience threshold unavailable")
                                })? as u32
                        } else {
                            0
                        };
                        if total < threshold {
                            break;
                        }
                        level += 1;
                        let growth = if character < 350 {
                            assets
                                .experience_growth(character as u16, level)?
                                .ok_or_else(|| io::Error::other("experience growth unavailable"))?
                        } else {
                            [0; 5]
                        };
                        grow(record, growth);
                    }
                    record.prefix_mut()[0x25] = level.min(99);
                    record.prefix_mut()[0x50..0x54]
                        .copy_from_slice(&total.min(9_999_999).to_le_bytes());
                    self.experience.cooldown = 10.0;
                }
                self.experience.requests.clear();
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
