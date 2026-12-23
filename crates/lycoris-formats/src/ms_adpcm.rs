//! Microsoft ADPCM: blocks of a per-channel header (predictor, delta and the
//! first two samples) followed by 4-bit nibbles, each predicting from the
//! last two samples with the block's coefficient pair.
use std::io;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

const ADAPT: [i32; 16] = [
    230, 230, 230, 230, 307, 409, 512, 614, 768, 614, 512, 409, 307, 230, 230, 230,
];

/// A stream's layout: block size in bytes, frames per block and the
/// coefficient pairs its blocks name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Format {
    pub block: u16,
    pub per_block: u16,
    pub coefs: Vec<(i16, i16)>,
}

impl Format {
    /// From a WAVEFORMATEX with its ADPCM extension: block align at 12,
    /// frames per block at 18, the pair count at 20 and the pairs from 22.
    pub fn from_wave_format(format: &[u8]) -> io::Result<Self> {
        let word = |o: usize| {
            format
                .get(o..o + 2)
                .map(|s| u16::from_le_bytes([s[0], s[1]]))
                .ok_or_else(|| invalid("the MS ADPCM format block is cut short"))
        };
        let count = usize::from(word(20)?);
        let coefs = (0..count)
            .map(|i| Ok((word(22 + 4 * i)? as i16, word(24 + 4 * i)? as i16)))
            .collect::<io::Result<_>>()?;
        Ok(Self {
            block: word(12)?,
            per_block: word(18)?,
            coefs,
        })
    }

    /// The interleaved samples of `body`, `channels` channels.
    pub fn decode(&self, body: &[u8], channels: u8) -> io::Result<Vec<i16>> {
        let block = usize::from(self.block);
        let per_block = usize::from(self.per_block);
        let ch = usize::from(channels);
        if ch == 0 || block < 7 * ch || per_block < 2 {
            return Err(invalid("an MS ADPCM stream has a bad block layout"));
        }
        let short = |data: &[u8], o: usize| i32::from(i16::from_le_bytes([data[o], data[o + 1]]));
        let mut out = Vec::with_capacity(body.len() / block * per_block * ch);
        let mut coef = vec![(0, 0); ch];
        let mut delta = vec![0i32; ch];
        let mut s1 = vec![0i32; ch];
        let mut s2 = vec![0i32; ch];
        for data in body.chunks(block) {
            if data.len() < 7 * ch {
                break;
            }
            for c in 0..ch {
                let (a, b) = *self
                    .coefs
                    .get(usize::from(data[c]))
                    .ok_or_else(|| invalid("an MS ADPCM block names no coefficient pair"))?;
                coef[c] = (i32::from(a), i32::from(b));
                delta[c] = short(data, ch + 2 * c);
                s1[c] = short(data, 3 * ch + 2 * c);
                s2[c] = short(data, 5 * ch + 2 * c);
            }
            let frames = per_block.min(2 + (data.len() - 7 * ch) * 2 / ch);
            out.extend(s2.iter().chain(&s1).map(|sample| *sample as i16));
            let nibbles = data[7 * ch..]
                .iter()
                .flat_map(|byte| [byte >> 4, byte & 15])
                .take((frames - 2) * ch);
            for (i, nibble) in nibbles.enumerate() {
                let c = i % ch;
                let signed = i32::from(nibble) - if nibble & 8 != 0 { 16 } else { 0 };
                let predicted = (s1[c] * coef[c].0 + s2[c] * coef[c].1) >> 8;
                let sample = (predicted + signed * delta[c]).clamp(-32768, 32767);
                s2[c] = s1[c];
                s1[c] = sample;
                delta[c] = ((ADAPT[usize::from(nibble)] * delta[c]) >> 8).max(16);
                out.push(sample as i16);
            }
        }
        Ok(out)
    }

    /// Frames `length` bytes of blocks decode to, `channels` channels.
    pub fn frames(&self, length: usize, channels: u8) -> usize {
        let (block, ch) = (usize::from(self.block), usize::from(channels));
        if ch == 0 || block < 7 * ch {
            return 0;
        }
        let whole = length / block * usize::from(self.per_block).min(2 + (block - 7 * ch) * 2 / ch);
        let rest = length % block;
        whole
            + if rest >= 7 * ch {
                usize::from(self.per_block).min(2 + (rest - 7 * ch) * 2 / ch)
            } else {
                0
            }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A one-block mono stream: the header's two samples come out first,
    /// then each nibble predicts from the last two.
    #[test]
    fn decodes_the_block_header_then_its_nibbles() {
        let mut format = vec![0u8; 22];
        format[12..14].copy_from_slice(&9u16.to_le_bytes());
        format[18..20].copy_from_slice(&6u16.to_le_bytes());
        format[20..22].copy_from_slice(&1u16.to_le_bytes());
        format.extend_from_slice(&256i16.to_le_bytes());
        format.extend_from_slice(&0i16.to_le_bytes());
        let format = Format::from_wave_format(&format).unwrap();
        // Predictor 0, delta 16, sample1 100, sample2 50, nibbles 1 1 -1 0.
        let mut body = vec![0u8];
        body.extend_from_slice(&16i16.to_le_bytes());
        body.extend_from_slice(&100i16.to_le_bytes());
        body.extend_from_slice(&50i16.to_le_bytes());
        body.extend_from_slice(&[0x11, 0xf0]);
        assert_eq!(
            format.decode(&body, 1).unwrap(),
            vec![50, 100, 116, 132, 116, 116]
        );
        assert_eq!(format.frames(body.len(), 1), 6);
        assert_eq!(format.frames(2 * body.len() + 7, 1), 14);
        assert!(format.decode(&body, 0).is_err());
    }
}
