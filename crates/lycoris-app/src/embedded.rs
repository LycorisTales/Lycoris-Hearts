//! Game data built into the code rather than read from the disc. Each item
//! names where the game keeps it.

/// QUEERICONINFO `{state, [u, v], rgb}` rows before the state -1 terminator,
/// step0_00 (disc file 2) address 0x351510. USA and Japan are identical.
pub(crate) const QUEER_ICONS: [(u32, [u16; 2], u32); 9] = [
    (6, [0x0060, 0x0032], 0x000a2414),
    (1, [0x007a, 0x0032], 0x002e3214),
    (8, [0x0094, 0x0032], 0x000f1519),
    (9, [0x0060, 0x004c], 0x0030192d),
    (5, [0x007a, 0x004c], 0x00262a2a),
    (2, [0x0094, 0x004c], 0x00321e42),
    (3, [0x0060, 0x0066], 0x005a2d1e),
    (7, [0x007a, 0x0066], 0x000f3732),
    (4, [0x0094, 0x0066], 0x000a113c),
];

/// The decoded RMF1 save-location names from the field overlay step1_01
/// (disc file 28): USA 0x3C0080, Japan 0x3BFC80.
pub(crate) static SAVE_PLACES_USA: &[u8; 752] = include_bytes!("embedded/save_places_usa.bin");
pub(crate) static SAVE_PLACES_JAPAN: &[u8; 10332] =
    include_bytes!("embedded/save_places_japan.bin");

/// The battle-entry mask `ucMaskSif` (step0_00 0x3294E0, 128x128 PSMT8): each
/// texel's palette alpha, row-major. USA and Japan are identical.
pub(crate) static BATTLE_IN_MASK_ALPHA: &[u8; 16384] =
    include_bytes!("embedded/battle_in_mask_alpha.bin");
