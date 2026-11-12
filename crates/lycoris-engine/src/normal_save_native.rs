//! Native version-5 save construction for each supported source layout.
//! This constructs persistent bytes only; the caller owns RTC, save context,
//! shared fast RNG and atomic file publication.
use crate::game_state::PersistentGameState;
use lycoris_core::GameBuild;
use lycoris_formats::save::{self, SaveEncoding};
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NativeSaveTimestamp {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

/// Replayable external inputs to one confirmed native save operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NativeSaveRequest {
    /// One-based memory-card slot, 1..=99.
    pub slot: u8,
    pub timestamp: NativeSaveTimestamp,
    pub encoding: SaveEncoding,

    pub bgm_state: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NativeSaveMetadata {
    pub slot: u32,
    pub playtime: u32,
    pub timestamp: NativeSaveTimestamp,
    /// Playing BGM bank captured before menu pause; -1 is stored as 0xFFFF.
    pub bgm_bank: u16,
    /// Sound manager bank 2 track (+2C), stored at save+8D2/config+852.
    pub bgm_bank2_track: u16,
    /// The save list's place (header 0x58) when it is not cfg+0x500's: a
    /// save from the camp (mod feature `camp-save`) writes 0, the list's
    /// "Other". The saved config keeps its own cfg+0x500.
    #[serde(default)]
    pub place: Option<u16>,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// Construct the unsealed MEMORYCARD_FORMAT that native Encode receives.
/// Record0 and allocation padding are zero, matching the initial memset.
pub fn build_decoded_payload(
    state: &PersistentGameState,
    metadata: &NativeSaveMetadata,
) -> io::Result<Vec<u8>> {
    build_decoded_payload_for_build(state, metadata, GameBuild::Usa)
}

pub fn build_decoded_payload_for_build(
    state: &PersistentGameState,
    metadata: &NativeSaveMetadata,
    build: GameBuild,
) -> io::Result<Vec<u8>> {
    let layout =
        save::SaveLayout::for_build(build).ok_or_else(|| invalid("Invalid game source"))?;
    if state.people.len() != save::PERSONAL_COUNT {
        return Err(invalid("native save personal record count mismatch"));
    }
    if state.config.flags() != state.flags || state.config.global_values() != state.global_values {
        return Err(invalid(
            "native save config and live script domains disagree",
        ));
    }
    let time = metadata.timestamp;
    if !(2000..=2099).contains(&time.year)
        || !(1..=12).contains(&time.month)
        || !(1..=31).contains(&time.day)
        || time.hour > 23
        || time.minute > 59
        || time.second > 59
    {
        return Err(invalid(
            "native save timestamp is outside the RTC representation",
        ));
    }
    let mut bytes = vec![0; layout.total_size];
    bytes[0x49] = time.second;
    bytes[0x4a] = time.minute;
    bytes[0x4b] = time.hour;
    bytes[0x4c] = time.day;
    bytes[0x4d] = time.month;
    bytes[0x4e..0x50].copy_from_slice(&time.year.to_le_bytes());
    bytes[save::SAVE_SLOT_OFFSET..save::SAVE_SLOT_OFFSET + 4]
        .copy_from_slice(&metadata.slot.to_le_bytes());
    bytes[save::PLAYTIME_OFFSET..save::PLAYTIME_OFFSET + 4]
        .copy_from_slice(&metadata.playtime.to_le_bytes());
    // Native truncates cfg+500 to u16. This is progress, not current map.
    let place = match metadata.place {
        Some(place) => place.to_le_bytes(),
        None => [state.config.bytes()[0x500], state.config.bytes()[0x501]],
    };
    bytes[save::SUMMARY_PROGRESS_OFFSET..save::SUMMARY_PROGRESS_OFFSET + 2].copy_from_slice(&place);
    let mut summary_flags = 0u8;
    for index in 0..5 {
        if state.flags.get(454 + index) {
            summary_flags |= 1 << if index == 4 { 7 } else { index };
        }
    }
    bytes[save::SUMMARY_FLAGS_OFFSET] = summary_flags;
    let current = state.config.current_character();
    bytes[save::SUMMARY_LEVEL_OFFSET] = state
        .people
        .get(u32::from(current))
        .map_or(1, |person| person.prefix()[0x25]);
    for (index, character) in state.config.party().into_iter().enumerate() {
        let packed = if character == 0 {
            0
        } else {
            let person = state
                .people
                .get(u32::from(character))
                .ok_or_else(|| invalid("native save party character has no persistent record"))?;
            u32::from(character) | (u32::from(person.armor_model()) << 24)
        };
        let offset = save::SUMMARY_PARTY_OFFSET + index * 4;
        bytes[offset..offset + 4].copy_from_slice(&packed.to_le_bytes());
    }
    bytes[save::CONFIG_OFFSET..save::CONFIG_OFFSET + save::CONFIG_SIZE]
        .copy_from_slice(state.config.bytes());
    // The saved speed/effect alias is cleared; live state is untouched.
    bytes[0x560..0x564].fill(0);
    bytes[0x8d0..0x8d2].copy_from_slice(&metadata.bgm_bank.to_le_bytes());
    bytes[0x8d2..0x8d4].copy_from_slice(&metadata.bgm_bank2_track.to_le_bytes());
    for (index, person) in state.people.iter().enumerate().skip(1) {
        let offset = save::PERSONAL_OFFSET + index * layout.personal_stride;
        let target = &mut bytes[offset..offset + layout.personal_stride];
        person.write_native_bytes(build, target)?;
        target[8..12].fill(0);
        for bonus in [0x16, 0x1a, 0x1e, 0x22] {
            target[bonus..bonus + 2].fill(0);
        }
        // The original HP is restored after a temporary clamp, so the final
        // saved value remains unchanged.
    }
    Ok(bytes)
}

pub fn encode(
    state: &PersistentGameState,
    metadata: &NativeSaveMetadata,
    fast_random_state: &mut u32,
    encoding: SaveEncoding,
) -> io::Result<Vec<u8>> {
    encode_for_build(state, metadata, GameBuild::Usa, fast_random_state, encoding)
}

pub fn encode_for_build(
    state: &PersistentGameState,
    metadata: &NativeSaveMetadata,
    build: GameBuild,
    fast_random_state: &mut u32,
    encoding: SaveEncoding,
) -> io::Result<Vec<u8>> {
    let decoded = build_decoded_payload_for_build(state, metadata, build)?;
    save::encode_native_for_build(&decoded, build, fast_random_state, encoding)
}

#[cfg(test)]
#[path = "../tests/unit/normal_save_native/tests.rs"]
mod tests;
