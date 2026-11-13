//! Game data built into the code rather than read from the disc.

/// Status icon `{state, [u, v], rgb}` rows (the table ends with state -1).
/// The USA and Japan discs share these rows.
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

/// The decoded RMF1 save-location names from the field program, one table per
/// release.
pub(crate) static SAVE_PLACES_USA: &[u8; 752] = include_bytes!("embedded/save_places_usa.bin");
pub(crate) static SAVE_PLACES_JAPAN: &[u8; 10332] =
    include_bytes!("embedded/save_places_japan.bin");

/// The battle-entry mask (128x128 PSMT8): each texel's palette alpha,
/// row-major. The USA and Japan discs share it.
pub(crate) static BATTLE_IN_MASK_ALPHA: &[u8; 16384] =
    include_bytes!("embedded/battle_in_mask_alpha.bin");
