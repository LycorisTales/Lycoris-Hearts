//! Delivery of already synthesized source sound PCM; no sequencer or DSP runs here.
use lycoris_engine::native_sound::NativeSoundPcm;
use std::{collections::VecDeque, io};

#[derive(Clone)]
struct Pending {
    body: NativeSoundPcm,
    offset: usize,
}

#[derive(Clone, Default)]
pub(crate) struct NativeSoundConsumer {
    enabled: bool,
    queue: VecDeque<Pending>,
    last_service: u64,
    last_iop: u64,
    consumed: u64,
}
impl NativeSoundConsumer {
    /// An empty lane continuing after `service`/`iop` (a delivery rebind).
    pub fn resumed(enabled: bool, service: u64, iop: u64) -> Self {
        Self {
            enabled,
            last_service: service,
            last_iop: iop,
            ..Self::default()
        }
    }
    pub fn enabled(&self) -> bool {
        self.enabled
    }
    pub fn ready_frames(&self) -> usize {
        self.queue
            .iter()
            .map(|value| value.body.pcm.len() - value.offset)
            .sum()
    }
    pub fn spans(&self) -> usize {
        self.queue.len()
    }
    pub fn bytes(&self) -> usize {
        self.queue
            .iter()
            .map(|value| {
                value.body.pcm.len() * 4
                    + value
                        .body
                        .alternate_pcm
                        .as_ref()
                        .map_or(0, |pcm| pcm.len() * 4)
                    + value
                        .body
                        .speech_pcm
                        .as_ref()
                        .map_or(0, |pcm| pcm.len() * 4)
            })
            .sum()
    }
    pub fn empty(&self) -> bool {
        self.queue.is_empty()
    }
    pub fn accept(&mut self, body: &NativeSoundPcm, discard: bool) -> io::Result<()> {
        body.validate()?;
        if body.service_serial != self.last_service + 1 || body.iop_frame != self.last_iop + 1 {
            return Err(invalid("sound delivery skipped its admitted source credit"));
        }
        if self.queue.len() >= 8 {
            return Err(invalid(
                "source sound delivery exceeds eight credited blocks",
            ));
        }
        self.enabled = true;
        self.last_service = body.service_serial;
        self.last_iop = body.iop_frame;
        if discard {
            self.consumed = self
                .consumed
                .checked_add(body.pcm.len() as u64)
                .ok_or_else(|| invalid("source sound consumption overflow"))?;
        } else {
            self.queue.push_back(Pending {
                body: body.clone(),
                offset: 0,
            });
        }
        Ok(())
    }
    /// `speech` receives the dry speech share already inside `primary`.
    pub fn read(
        &mut self,
        primary: &mut [i16],
        mut alternate: Option<&mut [i16]>,
        mut speech: Option<&mut [i16]>,
    ) -> io::Result<([u8; 2], usize)> {
        if primary.len() % 2 != 0
            || alternate
                .as_ref()
                .is_some_and(|other| other.len() < primary.len())
            || speech
                .as_ref()
                .is_some_and(|other| other.len() < primary.len())
        {
            return Err(invalid("source sound output has an invalid stereo extent"));
        }
        primary.fill(0);
        if let Some(other) = alternate.as_deref_mut() {
            other[..primary.len()].fill(0);
        }
        if let Some(other) = speech.as_deref_mut() {
            other[..primary.len()].fill(0);
        }
        let mut written = 0;
        let mut sounding = [0; 2];
        while written < primary.len() / 2 {
            let Some(next) = self.queue.front_mut() else {
                break;
            };
            let count = (next.body.pcm.len() - next.offset).min(primary.len() / 2 - written);
            for index in 0..count {
                primary[(written + index) * 2..][..2]
                    .copy_from_slice(&next.body.pcm[next.offset + index]);
                if let (Some(other), Some(pcm)) =
                    (alternate.as_deref_mut(), next.body.alternate_pcm.as_ref())
                {
                    other[(written + index) * 2..][..2].copy_from_slice(&pcm[next.offset + index]);
                }
                if let (Some(other), Some(pcm)) =
                    (speech.as_deref_mut(), next.body.speech_pcm.as_ref())
                {
                    other[(written + index) * 2..][..2].copy_from_slice(&pcm[next.offset + index]);
                }
            }
            sounding[0] = sounding[0].max(next.body.sounding_se);
            sounding[1] = sounding[1].max(next.body.sounding_voice);
            next.offset += count;
            written += count;
            self.consumed = self
                .consumed
                .checked_add(count as u64)
                .ok_or_else(|| invalid("source sound consumption overflow"))?;
            if next.offset == next.body.pcm.len() {
                self.queue.pop_front();
            }
        }
        Ok((sounding, written))
    }
    pub fn fold_future(&self, word: &mut dyn FnMut(u32)) {
        if !self.enabled {
            return;
        }
        word(0x534e_444f);
        for value in [self.last_service, self.last_iop, self.consumed] {
            word(value as u32);
            word((value >> 32) as u32);
        }
        word(self.queue.len() as u32);
        for value in &self.queue {
            value.body.fold_digest(word);
            word(value.offset as u32);
        }
    }
}
fn invalid(detail: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, detail)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn body(serial: u64) -> NativeSoundPcm {
        let pcm: std::sync::Arc<[[i16; 2]]> = vec![[7, -3]; 800].into();
        let other: std::sync::Arc<[[i16; 2]]> = vec![[11, -5]; 800].into();
        NativeSoundPcm {
            ee_tick: serial,
            iop_frame: serial,
            service_serial: serial,
            sha256: lycoris_formats::sac::work::pcm_hash(&pcm),
            pcm,
            alternate_sha256: Some(lycoris_formats::sac::work::pcm_hash(&other)),
            alternate_pcm: Some(other),
            speech_pcm: None,
            sounding_se: 1,
            sounding_voice: 1,
            writes: Vec::new().into(),
        }
    }
    #[test]
    fn fractional_block_prefix_and_checkpoint_keep_primary_and_secondary_synchronized()
    -> io::Result<()> {
        let mut state = NativeSoundConsumer::default();
        state.accept(&body(1), false)?;
        state.accept(&body(2), false)?;
        let mut out = vec![0; 1598];
        let mut second = vec![0; 1598];
        assert_eq!(
            state.read(&mut out, Some(&mut second), None)?,
            ([1, 1], 799)
        );
        assert!(out.chunks_exact(2).all(|pair| pair == [7, -3]));
        assert!(second.chunks_exact(2).all(|pair| pair == [11, -5]));
        let mut replay = state.clone();
        let mut a = vec![0; 1602];
        let mut b = vec![0; 1602];
        state.read(&mut a, None, None)?;
        replay.read(&mut b, None, None)?;
        assert_eq!(a, b);
        assert!(state.empty());
        assert_eq!(state.consumed, 1600);
        Ok(())
    }
    #[test]
    fn native_credit_is_not_synthesized_twice_or_replaced_by_a_gap() -> io::Result<()> {
        let mut state = NativeSoundConsumer::default();
        state.accept(&body(1), true)?;
        assert!(state.accept(&body(1), false).is_err());
        assert!(state.accept(&body(3), false).is_err());
        state.accept(&body(2), false)?;
        assert_eq!(state.ready_frames(), 800);
        assert_eq!(state.consumed, 800);
        Ok(())
    }
}
