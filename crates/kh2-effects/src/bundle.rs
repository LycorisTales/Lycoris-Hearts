//! The effect file the pack writes: tagged blobs (the weapon and player PAX
//! and the shared texture DPD) behind a small table.

/// The weapon's effect table (`obj/W_EX010.a.fm`'s PAX).
pub const WEAPON_PAX: u32 = 1;
/// The player's effect table (`obj/P_EX100.a.fm`'s PAX).
pub const PLAYER_PAX: u32 = 2;
/// The shared textures (`effect/texcommon.dpd`).
pub const TEXCOMMON: u32 = 3;
/// Caster rows the player's table lacks, from another of his effect
/// tables, with the effects they play.
pub const PLAYER_FORM_PAX: u32 = 4;

/// First tag of the Keyblades' own weapon tables: the tag is this plus the
/// Keyblade's item number.
pub const KEYBLADE_PAX: u32 = 0x1_0000;

/// The tag of the weapon table of the Keyblade at item `item`.
pub const fn keyblade_pax(item: u16) -> u32 {
    KEYBLADE_PAX + item as u32
}

/// First tag of the spell scripts: the tag is this plus the element.
pub const SPELL_SCRIPT: u32 = 0x2_0000;
/// First tag of the spells' effect tables: plus element × 4 + level.
pub const SPELL_PAX: u32 = 0x2_0100;
/// The spells' tier table (row count, row offsets, 31-word rows).
pub const SPELL_TIERS: u32 = 0x2_0200;
/// The spells' attack rows (version, count, then 48-byte rows in table order).
pub const SPELL_ATTACKS: u32 = 0x2_0201;

/// The tag of element `element`'s spell script.
pub const fn spell_script(element: u8) -> u32 {
    SPELL_SCRIPT + element as u32
}

/// The tag of element `element`'s effect table at `level` (1–3).
pub const fn spell_pax(element: u8, level: u8) -> u32 {
    SPELL_PAX + element as u32 * 4 + level as u32
}

/// The MP gauge's 2D sequence.
pub const MP_GAUGE_SEQUENCE: u32 = 0x3_0000;
/// The MP gauge's texture: its width and height, the width and height its
/// sequence's texels refer to (all u32), then RGBA rows with alpha 0x80 as
/// opaque.
pub const MP_GAUGE_IMAGE: u32 = 0x3_0001;

const MAGIC: &[u8; 4] = b"KH2E";

/// `KH2E`, the count, then per blob its tag, offset and length.
pub fn write(parts: &[(u32, &[u8])]) -> Vec<u8> {
    let head = 8 + 12 * parts.len();
    let mut out = Vec::with_capacity(head + parts.iter().map(|p| p.1.len()).sum::<usize>());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(parts.len() as u32).to_le_bytes());
    let mut at = head;
    for (tag, data) in parts {
        out.extend_from_slice(&tag.to_le_bytes());
        out.extend_from_slice(&(at as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        at += data.len();
    }
    for (_, data) in parts {
        out.extend_from_slice(data);
    }
    out
}

/// Every blob with its tag, in file order; empty when the file is no bundle.
pub fn parts(b: &[u8]) -> Vec<(u32, &[u8])> {
    let word = |o: usize| -> Option<usize> {
        Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?) as usize)
    };
    if b.get(..4) != Some(MAGIC.as_slice()) {
        return Vec::new();
    }
    let n = word(4).unwrap_or(0);
    (0..n)
        .map_while(|k| {
            let e = 8 + 12 * k;
            let at = word(e + 4)?;
            Some((word(e)? as u32, b.get(at..at.checked_add(word(e + 8)?)?)?))
        })
        .collect()
}

/// The blob with `tag`; `None` when the file is no bundle or lacks it.
pub fn part(b: &[u8], tag: u32) -> Option<&[u8]> {
    if b.get(..4)? != MAGIC {
        return None;
    }
    let word = |o: usize| -> Option<usize> {
        Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?) as usize)
    };
    let n = word(4)?;
    for k in 0..n {
        let e = 8 + 12 * k;
        if word(e)? as u32 == tag {
            let at = word(e + 4)?;
            return b.get(at..at.checked_add(word(e + 8)?)?);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let b = write(&[(WEAPON_PAX, b"PAX_w"), (TEXCOMMON, b"dpd")]);
        assert_eq!(part(&b, WEAPON_PAX), Some(&b"PAX_w"[..]));
        assert_eq!(part(&b, TEXCOMMON), Some(&b"dpd"[..]));
        assert_eq!(part(&b, PLAYER_PAX), None);
        assert_eq!(part(b"PAX_", WEAPON_PAX), None);
        let b = write(&[(WEAPON_PAX, b"w"), (keyblade_pax(34), b"k")]);
        assert_eq!(parts(&b), [(WEAPON_PAX, &b"w"[..]), (0x1_0022, &b"k"[..])]);
        assert!(parts(b"PAX_").is_empty());
    }
}
