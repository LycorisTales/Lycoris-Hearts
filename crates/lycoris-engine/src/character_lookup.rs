use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CharacterCreationSlot {
    /// Native error01AB, null fallback.
    InvalidNumber,
    /// Native error01B2, existing-character fallback. No reinitialization.
    Duplicate(usize),
    /// Native error01B7, null fallback.
    Full,
    Free(usize),
}

/// CreateCharacter299290's selection phase. The manager's high-water mark
/// (+0x10, USA 282E40/2827C0) bounds duplicate lookup, not the live count;
/// GetEmptyCharacterClass297480 scans all196 slots.
pub fn creation_slot(
    slots: &[CharacterIdentity; 196],
    active_count: usize,
    number: u32,
    packed: u32,
) -> io::Result<CharacterCreationSlot> {
    let active = slots.get(..active_count).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "character active count exceeds196",
        )
    })?;
    if number == 0 || number >= 9900 {
        return Ok(CharacterCreationSlot::InvalidNumber);
    }
    if let Some(index) = find_character(active, number as i32, packed, None, 255, Ok)? {
        return Ok(CharacterCreationSlot::Duplicate(index));
    }
    Ok(slots
        .iter()
        .position(|slot| slot.number == 0)
        .map_or(CharacterCreationSlot::Full, CharacterCreationSlot::Free))
}

/// GetEmptyCharaID297300. Collect variants in live-slot order, then restart
/// the collision scan after each increment. This does not reserve a slot.
pub fn empty_variant(
    slots: &[CharacterIdentity],
    number: u32,
    initial: u32,
    mask: u32,
    mut resolve_common: impl FnMut(u32) -> io::Result<u32>,
) -> io::Result<u32> {
    let mut occupied = [0u32; 196];
    let mut count = 0;
    let mut after = None;
    while let Some(index) = find_character(slots, number as i32, 0, after, 0, &mut resolve_common)?
    {
        occupied[count] = slots[index].packed & mask;
        count += 1;
        after = Some(index);
    }
    if count == 0 {
        return Ok(initial);
    }
    let mut candidate = initial & mask;
    while occupied[..count].contains(&candidate) {
        candidate = candidate.wrapping_add(1);
    }
    // USA2810A8..2810B4 masks an overflowing candidate without a report
    // (only debug raises error0580). Mask0 thus returns `initial` exactly,
    // and a wrapped collision reaches CreateCharacter's duplicate fallback.
    if candidate & !mask != 0 {
        candidate &= mask;
    }
    Ok((initial & !mask) | candidate)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CharacterIdentity {
    /// Zero denotes an unused slot.
    pub number: u32,
    /// Entire native word at character+4, not just its low variant byte.
    pub packed: u32,
}

pub fn find_character(
    slots: &[CharacterIdentity],
    number: i32,
    variant: u32,
    after: Option<usize>,
    mask: u32,
    resolve_common: impl FnOnce(u32) -> io::Result<u32>,
) -> io::Result<Option<usize>> {
    if slots.len() > 196 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "character slot count exceeds196",
        ));
    }
    // USA 280ED8..280EE8 returns null for character 0 without a report, and
    // every caller treats that as not found (Command_20 2D4154 goes on to
    // CreateCharacter, which returns null for 0 at 282DB0).
    if number == 0 {
        return Ok(None);
    }
    let number = if number >= 9900 {
        resolve_common(number as u32)? as i32
    } else {
        number
    };
    let start = match after {
        None => 0,
        Some(index) if index < slots.len() => index + 1,
        Some(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "character continuation outside slots",
            ));
        }
    };
    Ok(slots
        .iter()
        .enumerate()
        .skip(start)
        .find_map(|(index, slot)| {
            (slot.number != 0
                && (number < 0 || slot.number == number as u32)
                && slot.packed & mask == variant & mask)
                .then_some(index)
        }))
}
