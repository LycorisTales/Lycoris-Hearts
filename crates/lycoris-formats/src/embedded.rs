//! Game data built into the code rather than read from the disc. Each item
//! names where the game keeps it; the USA and Japan releases carry the same
//! bytes for every item here.

/// LBA of the scrambled file TOC on the disc. The boot executable encodes it
/// as a `lui v0`/`ori v0` pair; USA SLUS-21262 and Japan SLPM-65800 share it.
pub const TOC_LBA: u32 = 0x0007_8d83;

/// The message font's text CLUT: 64 stored words, before unswizzling, from
/// decoded disc file 2 (step0_00) at 0x1AD750 (USA) / 0x1AD4D0 (Japan).
pub const TEXT_CLUT_WORDS: [u32; 64] = [
    0x00000000, 0x00141d2c, 0x80141d2c, 0x60141d2c, 0x17141d2c, 0x3b141d2c, 0x802b3643, 0x80405060,
    0x00000000, 0x10505050, 0x20505050, 0x30505050, 0x40505050, 0x50505050, 0x60505050, 0x70505050,
    0x80a46b6c, 0x80627081, 0x803c61cf, 0x806d8a92, 0x809472b9, 0x8082b762, 0x8082a5ab, 0x80a6d0d4,
    0x80505050, 0x805b5b5b, 0x80767676, 0x80919191, 0x80acacac, 0x80c7c7c7, 0x80e2e2e2, 0x80ffffff,
    0x00000000, 0x00464646, 0x004b4b4b, 0x01505050, 0x03555555, 0x065a5a5a, 0x0b696969, 0x0f787878,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x14878787, 0x28969696, 0x32a5a5a5, 0x50b4b4b4, 0x64c3c3c3, 0x73d2d2d2, 0x80e2e2e2, 0x80ffffff,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
];

/// `ucSystemTextureDat`: the complete FIS of the 512x256 PSMT8 page the
/// message cursor and script sprites sample, from decoded disc file 2
/// (step0_00) at 0x18BF00 (USA) / 0x18BC80 (Japan).
pub static SYSTEM_PAGE: &[u8; 132096] = include_bytes!("embedded/system_page.bin");
