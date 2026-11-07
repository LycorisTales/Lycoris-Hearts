//! Version-5 native save payload encoding, decoding and validation.
//! Input is an extracted save payload, not a whole memory-card filesystem.
//! Older save versions are not supported.
use lycoris_core::GameBuild;
use std::io;

/// Legacy constants describe the English layout. Use [`SaveLayout`] when the
/// source build is selected at runtime.
pub const TITLE_SAVE_SIZE: usize = 0x2b300;
pub const CRC_OFFSET: usize = 0x2b274;
pub const HEADER_CRC_OFFSET: usize = 0x74;
pub const CONFIG_OFFSET: usize = 0x80;
pub const CONFIG_SIZE: usize = 0x870;
pub const PERSONAL_OFFSET: usize = 0x8f4;
pub const PERSONAL_STRIDE: usize = 0x23c;
pub const PERSONAL_COUNT: usize = 305;
pub const SAVE_SLOT_OFFSET: usize = 0x50;
pub const PLAYTIME_OFFSET: usize = 0x54;
pub const SUMMARY_PROGRESS_OFFSET: usize = 0x58;
pub const SUMMARY_FLAGS_OFFSET: usize = 0x5a;
pub const SUMMARY_LEVEL_OFFSET: usize = 0x5b;
pub const SUMMARY_PARTY_OFFSET: usize = 0x5c;
pub const JAMMING_SEED_OFFSETS: [usize; 3] = [0x70, 0x8f0, 0x2b270];

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SaveLayout {
    pub build: GameBuild,
    pub total_size: usize,
    pub personal_stride: usize,
    pub personal_seed_offset: usize,
    pub crc_offset: usize,
}

pub const USA_LAYOUT: SaveLayout = SaveLayout {
    build: GameBuild::Usa,
    total_size: TITLE_SAVE_SIZE,
    personal_stride: PERSONAL_STRIDE,
    personal_seed_offset: JAMMING_SEED_OFFSETS[2],
    crc_offset: CRC_OFFSET,
};

pub const JAPAN_LAYOUT: SaveLayout = SaveLayout {
    build: GameBuild::Japan,
    total_size: 0x29ff0,
    personal_stride: 0x22c,
    personal_seed_offset: 0x29f60,
    crc_offset: 0x29f64,
};

impl SaveLayout {
    pub const fn for_build(build: GameBuild) -> Option<Self> {
        match build {
            GameBuild::Usa => Some(USA_LAYOUT),
            GameBuild::Japan => Some(JAPAN_LAYOUT),
            _ => None,
        }
    }

    /// The two supported layouts have distinct, exact payload extents.
    pub const fn for_size(size: usize) -> Option<Self> {
        match size {
            size if size == USA_LAYOUT.total_size => Some(USA_LAYOUT),
            size if size == JAPAN_LAYOUT.total_size => Some(JAPAN_LAYOUT),
            _ => None,
        }
    }

    fn jamming_seed_offsets(self) -> [usize; 3] {
        [0x70, CONFIG_OFFSET + CONFIG_SIZE, self.personal_seed_offset]
    }
}

/// Plaintext retains the native layout and checksums, omitting only jamming.
/// It is a host editing option; native memory-card output uses `Native`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SaveEncoding {
    #[default]
    Native,
    Plaintext,
}

/// The caller supplies the current native fast-LCG state; exactly 53 draws
/// update filler words and three XOR seeds in either supported layout.
/// Persistent fields and the final eight allocation-padding bytes are retained.
pub fn encode_native(
    decoded: &[u8],
    random_state: &mut u32,
    encoding: SaveEncoding,
) -> io::Result<Vec<u8>> {
    let layout = SaveLayout::for_size(decoded.len()).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "title save payload extent mismatch",
        )
    })?;
    encode_native_for_build(decoded, layout.build, random_state, encoding)
}

/// Encode only when the payload extent belongs to the selected source build.
/// Invalid build/extent combinations leave the caller's random state untouched.
pub fn encode_native_for_build(
    decoded: &[u8],
    build: GameBuild,
    random_state: &mut u32,
    encoding: SaveEncoding,
) -> io::Result<Vec<u8>> {
    let layout = SaveLayout::for_build(build)
        .filter(|layout| decoded.len() == layout.total_size)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "title save layout mismatch"))?;
    let mut bytes = decoded.to_vec();
    let mut random = *random_state;
    for offset in (0..0x40)
        .step_by(4)
        .chain((0x78..0x80).step_by(4))
        .chain((layout.crc_offset + 4..layout.total_size - 8).step_by(4))
        .chain(layout.jamming_seed_offsets())
    {
        random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        bytes[offset..offset + 4].copy_from_slice(&random.to_le_bytes());
    }
    bytes[0x40..0x44].copy_from_slice(&0x5253_7364u32.to_le_bytes());
    bytes[0x44..0x48].copy_from_slice(&5u32.to_le_bytes());
    seal_checksums_with_layout(&mut bytes, layout);
    if encoding == SaveEncoding::Native {
        convert_jamming(&mut bytes, layout);
    }
    *random_state = random;
    Ok(bytes)
}

/// Recompute both native checksums after editing plaintext persistent fields.
pub fn seal_checksums(bytes: &mut [u8]) -> io::Result<()> {
    let layout = SaveLayout::for_size(bytes.len()).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "title save payload extent mismatch",
        )
    })?;
    seal_checksums_with_layout(bytes, layout);
    Ok(())
}

fn seal_checksums_with_layout(bytes: &mut [u8], layout: SaveLayout) {
    let header = crc_bytes(bytes[..HEADER_CRC_OFFSET].iter().copied());
    bytes[HEADER_CRC_OFFSET..HEADER_CRC_OFFSET + 4].copy_from_slice(&header.to_le_bytes());
    let crc = checksum(bytes, layout);
    bytes[layout.crc_offset..layout.crc_offset + 4].copy_from_slice(&crc.to_le_bytes());
}

fn convert_jamming(bytes: &mut [u8], layout: SaveLayout) {
    for (start, end) in [0, CONFIG_OFFSET, PERSONAL_OFFSET]
        .into_iter()
        .zip(layout.jamming_seed_offsets())
    {
        let mut key =
            u32::from_le_bytes([bytes[end], bytes[end + 1], bytes[end + 2], bytes[end + 3]]);
        for word in bytes[start..end].as_chunks_mut::<4>().0 {
            *word = (u32::from_le_bytes(*word) ^ key).to_le_bytes();
            key = key.wrapping_add(0x04c1_1db7);
        }
    }
}

pub struct TitleSave {
    bytes: Vec<u8>,
    layout: SaveLayout,
}

impl TitleSave {
    pub fn decode(payload: &[u8]) -> io::Result<Self> {
        Self::decode_with_encoding(payload, SaveEncoding::Native)
    }

    pub fn decode_with_encoding(payload: &[u8], encoding: SaveEncoding) -> io::Result<Self> {
        let layout = SaveLayout::for_size(payload.len()).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "title save payload extent mismatch",
            )
        })?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(layout.total_size)
            .map_err(io::Error::other)?;
        bytes.extend_from_slice(payload);
        if encoding == SaveEncoding::Native {
            convert_jamming(&mut bytes, layout);
        }
        DecodedTitleSave::parse(&bytes)?;
        Ok(Self { bytes, layout })
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn layout(&self) -> SaveLayout {
        self.layout
    }

    pub fn build(&self) -> GameBuild {
        self.layout.build
    }

    /// Lossless serialization of an already validated image. Unlike a fresh
    /// native save operation this preserves filler, seeds and stored checksums.
    pub fn reencode(&self, encoding: SaveEncoding) -> Vec<u8> {
        let mut bytes = self.bytes.clone();
        if encoding == SaveEncoding::Native {
            convert_jamming(&mut bytes, self.layout);
        }
        bytes
    }
}

pub struct DecodedTitleSave<'a> {
    bytes: &'a [u8],
    layout: SaveLayout,
}

impl<'a> DecodedTitleSave<'a> {
    pub fn parse(bytes: &'a [u8]) -> io::Result<Self> {
        let layout = SaveLayout::for_size(bytes.len()).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "decoded title save extent mismatch",
            )
        })?;
        let word = |offset| {
            u32::from_le_bytes([
                bytes[offset],
                bytes[offset + 1],
                bytes[offset + 2],
                bytes[offset + 3],
            ])
        };
        if checksum(bytes, layout) != word(layout.crc_offset) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "title save CRC mismatch",
            ));
        }
        if word(0x40) != 0x5253_7364 || word(0x44) != 5 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "title save signature or version mismatch",
            ));
        }
        Ok(Self { bytes, layout })
    }

    pub fn bytes(&self) -> &'a [u8] {
        self.bytes
    }

    pub fn layout(&self) -> SaveLayout {
        self.layout
    }

    pub fn build(&self) -> GameBuild {
        self.layout.build
    }
}

fn checksum(bytes: &[u8], layout: SaveLayout) -> u32 {
    crc_bytes(
        bytes[..layout.crc_offset]
            .iter()
            .chain(&bytes[layout.crc_offset + 4..layout.crc_offset + 36])
            .copied(),
    )
}

fn crc_bytes(bytes: impl IntoIterator<Item = u8>) -> u32 {
    let table: [u32; 256] = std::array::from_fn(|index| {
        let mut value = (index as u32) << 24;
        for _ in 0..8 {
            value = (value << 1)
                ^ if value & 0x8000_0000 != 0 {
                    0x04c1_1db7
                } else {
                    0
                };
        }
        value
    });
    let mut crc = u32::MAX;
    for byte in bytes {
        crc = (crc << 8) ^ table[((crc >> 24) as u8 ^ byte) as usize];
    }
    !crc
}
