//! Delivery of already synthesized source sound PCM; no sequencer or DSP runs here.
use lycoris_engine::native_sound::{NativeSoundPcm, RECORDING_LANES};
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
    /// A snapshot-restored lane knows its service cut but not the IOP ordinal
    /// at it; the first accepted body supplies that, then the chain is strict.
    iop_unanchored: bool,
    /// Per recording lane: every frame of the last read came with that lane's
    /// sound bus.
    alternate_read: [bool; RECORDING_LANES],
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
    /// An empty, not yet enabled lane continuing after a restored `service`
    /// cut with no history before it. Its IOP ordinal is adopted from the
    /// first body; every later body must continue both chains as usual.
    pub fn restored(service: u64) -> Self {
        Self {
            last_service: service,
            iop_unanchored: true,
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
                        .iter()
                        .flatten()
                        .map(|pcm| pcm.len() * 4)
                        .sum::<usize>()
                    + value
                        .body
                        .speech_pcm
                        .as_ref()
                        .map_or(0, |pcm| pcm.len() * 4)
                    + value.body.felt_pcm.as_ref().map_or(0, |pcm| pcm.len() * 4)
            })
            .sum()
    }
    pub fn accept(&mut self, body: &NativeSoundPcm) -> io::Result<()> {
        body.validate()?;
        if body.service_serial != self.last_service + 1
            || (!self.iop_unanchored && body.iop_frame != self.last_iop + 1)
        {
            return Err(invalid("sound delivery skipped its admitted source credit"));
        }
        if self.queue.len() >= 8 {
            return Err(invalid(
                "source sound delivery exceeds eight credited blocks",
            ));
        }
        self.enabled = true;
        self.iop_unanchored = false;
        self.last_service = body.service_serial;
        self.last_iop = body.iop_frame;
        self.queue.push_back(Pending {
            body: body.clone(),
            offset: 0,
        });
        Ok(())
    }
    /// `alternates[i]` receives recording lane `i`'s sound bus; `speech`
    /// receives the dry speech share already inside `primary`, `felt` the
    /// dry world-sound share.
    pub fn read(
        &mut self,
        primary: &mut [i16],
        mut alternates: [Option<&mut [i16]>; RECORDING_LANES],
        mut speech: Option<&mut [i16]>,
        mut felt: Option<&mut [i16]>,
    ) -> io::Result<([u8; 2], usize)> {
        if primary.len() % 2 != 0
            || alternates
                .iter()
                .flatten()
                .any(|other| other.len() < primary.len())
            || speech
                .as_ref()
                .is_some_and(|other| other.len() < primary.len())
            || felt
                .as_ref()
                .is_some_and(|other| other.len() < primary.len())
        {
            return Err(invalid("source sound output has an invalid stereo extent"));
        }
        primary.fill(0);
        for other in alternates.iter_mut().flatten() {
            other[..primary.len()].fill(0);
        }
        if let Some(other) = speech.as_deref_mut() {
            other[..primary.len()].fill(0);
        }
        if let Some(other) = felt.as_deref_mut() {
            other[..primary.len()].fill(0);
        }
        let mut written = 0;
        let mut sounding = [0; 2];
        let mut alternate_read = [true; RECORDING_LANES];
        while written < primary.len() / 2 {
            let Some(next) = self.queue.front_mut() else {
                break;
            };
            let count = (next.body.pcm.len() - next.offset).min(primary.len() / 2 - written);
            for (read, pcm) in alternate_read.iter_mut().zip(&next.body.alternate_pcm) {
                *read &= count == 0 || pcm.is_some();
            }
            for index in 0..count {
                primary[(written + index) * 2..][..2]
                    .copy_from_slice(&next.body.pcm[next.offset + index]);
                for (other, pcm) in alternates.iter_mut().zip(&next.body.alternate_pcm) {
                    if let (Some(other), Some(pcm)) = (other, pcm) {
                        other[(written + index) * 2..][..2]
                            .copy_from_slice(&pcm[next.offset + index]);
                    }
                }
                if let (Some(other), Some(pcm)) =
                    (speech.as_deref_mut(), next.body.speech_pcm.as_ref())
                {
                    other[(written + index) * 2..][..2].copy_from_slice(&pcm[next.offset + index]);
                }
                if let (Some(other), Some(pcm)) = (felt.as_deref_mut(), next.body.felt_pcm.as_ref())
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
        self.alternate_read = alternate_read.map(|read| read && written > 0);
        Ok((sounding, written))
    }
    /// Whether the last read filled recording lane `lane`'s bus for every
    /// frame.
    pub fn alternate_read(&self, lane: usize) -> bool {
        self.alternate_read.get(lane).copied().unwrap_or(false)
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
            pcm,
            alternate_pcm: [Some(other), None, None],
            speech_pcm: None,
            felt_pcm: None,
            sounding_se: 1,
            sounding_voice: 1,
            writes: Vec::new().into(),
        }
    }
    #[test]
    fn fractional_block_prefix_and_checkpoint_keep_primary_and_secondary_synchronized()
    -> io::Result<()> {
        let mut state = NativeSoundConsumer::default();
        state.accept(&body(1))?;
        state.accept(&body(2))?;
        let mut out = vec![0; 1598];
        let mut second = vec![0; 1598];
        assert_eq!(
            state.read(&mut out, [Some(&mut second), None, None], None, None)?,
            ([1, 1], 799)
        );
        assert!(out.chunks_exact(2).all(|pair| pair == [7, -3]));
        assert!(second.chunks_exact(2).all(|pair| pair == [11, -5]));
        let mut replay = state.clone();
        let mut a = vec![0; 1602];
        let mut b = vec![0; 1602];
        state.read(&mut a, Default::default(), None, None)?;
        replay.read(&mut b, Default::default(), None, None)?;
        assert_eq!(a, b);
        assert_eq!(state.ready_frames(), 0);
        assert_eq!(state.consumed, 1600);
        Ok(())
    }
    #[test]
    fn a_restored_lane_adopts_its_first_iop_ordinal_then_stays_strict() -> io::Result<()> {
        let mut state = NativeSoundConsumer::restored(40);
        assert!(!state.enabled());
        let mut first = body(41);
        first.iop_frame = 900;
        assert!(state.accept(&body(42)).is_err(), "service gap");
        state.accept(&first)?;
        assert!(state.enabled());
        let mut skipped = body(42);
        skipped.iop_frame = 902;
        assert!(state.accept(&skipped).is_err(), "IOP gap after anchoring");
        let mut next = body(42);
        next.iop_frame = 901;
        state.accept(&next)?;
        assert_eq!(state.ready_frames(), 1600);
        Ok(())
    }
    #[test]
    fn native_credit_is_not_synthesized_twice_or_replaced_by_a_gap() -> io::Result<()> {
        let mut state = NativeSoundConsumer::default();
        state.accept(&body(1))?;
        assert!(state.accept(&body(1)).is_err());
        assert!(state.accept(&body(3)).is_err());
        let mut out = vec![0; 1600];
        state.read(&mut out, Default::default(), None, None)?;
        state.accept(&body(2))?;
        assert_eq!(state.ready_frames(), 800);
        assert_eq!(state.consumed, 800);
        Ok(())
    }
}
