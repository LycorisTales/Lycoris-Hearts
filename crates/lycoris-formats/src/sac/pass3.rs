//! Original Pass3 static input tables; full history orchestration is separate.
use std::io;

/// Backend must retain each lane's MAC sign from the four final MADD calls
/// issued by window::accumulate, in x/y/z/w order, until this explicit transition.
/// These flags precede gain/bias arithmetic and must not be inferred from host
/// IEEE results when that differs from the backend's verified VU semantics.
pub trait VuPass3Arithmetic:
    super::idct::VuDotAccumulator + super::output::VuOutputArithmetic
{
    fn take_window_sign_mask(&mut self) -> io::Result<u8>;
}

pub struct ChannelResult {
    pub history: [[u32; 4]; 256],
    pub words: [[i32; 4]; 256],
}

#[serde_with::serde_as]
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct History {
    #[serde_as(as = "[[_; 256]; 2]")]
    pub channels: [[[u32; 4]; 256]; 2],
}

impl Default for History {
    fn default() -> Self {
        Self {
            channels: [[[0; 4]; 256]; 2],
        }
    }
}

/// Execute Pass3 stored results using the original 32-iteration ring layout.
/// `gain` is the prepared vector stored at VU address zero; `entry_vf2` is the
/// incoming raw register before the first MULx. Setup/pipeline verification is
/// caller-owned. History input stays unchanged if any arithmetic operation fails.
pub fn process(
    input: &[[u32; 4]; 256],
    history: &[[u32; 4]; 256],
    tables: &Tables,
    gain: [u32; 4],
    entry_vf2: [u32; 4],
    arithmetic: &mut impl VuPass3Arithmetic,
) -> io::Result<ChannelResult> {
    let mut history = *history;
    let mut output = [[0; 4]; 256];
    let mut vf2 = entry_vf2;
    for group in 0..32 {
        for value in &mut vf2 {
            *value = arithmetic.mul(*value, 0)?;
        }
        let block = std::array::from_fn(|q| input[group * 8 + q]);
        let synthesis = super::synthesis::synthesize(&block, &tables.synthesis, vf2, arithmetic)?;
        let position = (256 - ((group * 16) & 255)) & 255;
        history[position..position + 16].copy_from_slice(&synthesis);
        for column in 0..8 {
            let vector = super::window::accumulate(
                &history,
                &tables.window,
                (position + column) & 255,
                column,
                arithmetic,
            )?;
            let signs = arithmetic.take_window_sign_mask()?;
            let (value, bias) =
                super::window::apply_gain_bias_with_register(vector, gain, signs, arithmetic)?;
            output[group * 8 + column] = value;
            vf2 = bias;
        }
    }
    let words = super::output::convert(&output, arithmetic)?;
    Ok(ChannelResult { history, words })
}

#[derive(Debug, Clone)]
pub struct Tables {
    pub window: [[u32; 4]; 128],
    pub synthesis: [[u32; 4]; 8],
}

impl Tables {
    /// Parse the original 2,208-byte static reference before MSCAL patching.
    /// Preserves raw bits and checks all upload destinations and the FLUSH tail.
    pub fn from_static_reference(bytes: &[u8]) -> io::Result<Self> {
        if bytes.len() != 2208 {
            return Err(super::invalid("SAC Pass3 reference must be 2208 bytes"));
        }
        let reader = crate::reader::Reader::new(bytes);
        let word = |offset| reader.u32(offset).map_err(io::Error::other);
        let mut vectors = [[0; 4]; 136];
        let mut offset = 0;
        for (base, count, destination) in [(0, 64, 0x100_u32), (64, 64, 0x140), (128, 8, 0x180)] {
            if word(offset)? != 0x0100_0404
                || word(offset + 4)? != 0x6c00_0000 | ((count as u32) << 16) | destination
            {
                return Err(super::invalid("unexpected SAC Pass3 table command"));
            }
            let packet = crate::vif::unpack(bytes, offset + 4)?
                .ok_or_else(|| super::invalid("missing SAC Pass3 UNPACK"))?;
            for vector in 0..count {
                for (lane, value) in vectors[base + vector].iter_mut().enumerate() {
                    *value = packet.integer(vector, lane)? as u32;
                }
            }
            offset += 8 + count * 16;
        }
        if word(offset)? != 0x1400_0000 || word(offset + 4)? != 0x1100_0000 {
            return Err(super::invalid("unexpected SAC static Pass3 terminator"));
        }
        Ok(Self {
            window: std::array::from_fn(|i| vectors[i]),
            synthesis: std::array::from_fn(|i| vectors[128 + i]),
        })
    }
}
