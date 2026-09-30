//! Buffered SAC PCM decoding and transactional sample-position seeking.
use crate::{sac_source::SacSource, transport::StereoFrame};
use lycoris_formats::sac::{decoder, pass3::VuPass3Arithmetic};
use std::io;

#[derive(Clone)]
pub struct Decoder<'a, A: VuPass3Arithmetic + Clone> {
    input: &'a [u8],
    tables: &'a decoder::Tables,
    source: SacSource<'a>,
    initial_source: SacSource<'a>,
    parameters: decoder::FrameParameters,
    initial_parameters: decoder::FrameParameters,
    arithmetic: A,
    initial_arithmetic: A,
    pcm: [StereoFrame; 1024],
    cursor: usize,
    valid: usize,
    position: u64,
    gain_events: Vec<(u64, i16)>,
    gain_cursor: usize,
}

#[derive(Clone)]
pub struct Checkpoint<'a, A: VuPass3Arithmetic + Clone>(Box<Decoder<'a, A>>);

/// Native IOP Push state. It deliberately excludes EE synthesis/arithmetic and PCM.
#[derive(Clone)]
pub struct ProducerCheckpoint<'a> {
    input: &'a [u8],
    tables: &'a decoder::Tables,
    source: SacSource<'a>,
    position: u64,
}

impl<'a, A: VuPass3Arithmetic + Clone> Decoder<'a, A> {
    pub fn new(
        input: &'a [u8],
        tables: &'a decoder::Tables,
        parameters: decoder::FrameParameters,
        initial_state: decoder::State,
        arithmetic: A,
        looping: bool,
    ) -> io::Result<Self> {
        let source = SacSource::new(input, initial_state, looping)?;
        Ok(Self {
            input,
            tables,
            initial_source: source.clone(),
            source,
            initial_parameters: parameters.clone(),
            parameters,
            initial_arithmetic: arithmetic.clone(),
            arithmetic,
            pcm: [[0; 2]; 1024],
            cursor: 0,
            valid: 0,
            position: 0,
            gain_events: Vec::new(),
            gain_cursor: 0,
        })
    }

    /// Position counts delivered stereo sample frames, including repeated loops.
    pub fn position(&self) -> u64 {
        self.position
    }

    /// Engine gain is latched when the next compressed frame is decoded.
    /// Already buffered PCM retains the gain used to produce it.
    pub fn set_gain(&mut self, gain: i16) -> io::Result<()> {
        let effective = self
            .position
            .checked_add((self.valid - self.cursor) as u64)
            .ok_or_else(|| io::Error::other("SAC gain position overflow"))?;
        let retained = self
            .gain_events
            .partition_point(|event| event.0 < effective);
        if retained >= 65536 {
            return Err(io::Error::other("SAC gain event budget exceeded"));
        }
        self.gain_events.truncate(retained);
        self.gain_cursor = self.gain_cursor.min(retained);
        self.gain_events.push((effective, gain));
        Ok(())
    }

    pub fn producer_checkpoint(&self) -> ProducerCheckpoint<'a> {
        ProducerCheckpoint {
            input: self.input,
            tables: self.tables,
            source: self.source.clone(),
            position: self.position + (self.valid - self.cursor) as u64,
        }
    }

    pub fn restore_producer(&mut self, saved: &ProducerCheckpoint<'a>) -> io::Result<()> {
        if self.input.len() != saved.input.len()
            || !std::ptr::eq(self.input.as_ptr(), saved.input.as_ptr())
            || !std::ptr::eq(self.tables, saved.tables)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "SAC producer checkpoint belongs to another source",
            ));
        }
        self.source.restore_producer(&saved.source);
        self.position = saved.position;
        self.cursor = 0;
        self.valid = 0;
        self.gain_events.clear();
        self.gain_cursor = 0;
        Ok(())
    }

    pub fn checkpoint(&self) -> Checkpoint<'a, A> {
        Checkpoint(Box::new(self.clone()))
    }

    /// Source/table references identify a prepared asset in this process. A
    /// checkpoint cannot be restored into another input or table allocation.
    pub fn restore(&mut self, checkpoint: &Checkpoint<'a, A>) -> io::Result<()> {
        if self.input.len() != checkpoint.0.input.len()
            || !std::ptr::eq(self.input.as_ptr(), checkpoint.0.input.as_ptr())
            || !std::ptr::eq(self.tables, checkpoint.0.tables)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "SAC checkpoint belongs to another prepared source",
            ));
        }
        *self = (*checkpoint.0).clone();
        Ok(())
    }

    pub fn restart(&mut self) {
        self.source = self.initial_source.clone();
        self.parameters = self.initial_parameters.clone();
        self.arithmetic = self.initial_arithmetic.clone();
        self.cursor = 0;
        self.valid = 0;
        self.position = 0;
        self.gain_cursor = 0;
    }

    /// Fill PCM outside the device callback. Zero means logical EOF. Each
    /// whole-frame reconstruction is transactional, including backend state.
    /// An error after earlier copied frames leaves those frames counted by
    /// position(); callers should stop or restore a checkpoint on such errors.
    pub fn read_frames(&mut self, output: &mut [StereoFrame]) -> io::Result<usize> {
        self.position
            .checked_add(output.len() as u64)
            .ok_or_else(|| io::Error::other("SAC sample position overflow"))?;
        let mut written = 0;
        while written < output.len() {
            if self.cursor == self.valid {
                while let Some(&(position, gain)) = self.gain_events.get(self.gain_cursor) {
                    if position > self.position {
                        break;
                    }
                    self.parameters.gain = gain;
                    self.gain_cursor += 1;
                }
                let mut arithmetic = self.arithmetic.clone();
                let Some(block) = self.source.next_block(
                    self.tables,
                    &self.parameters,
                    &mut arithmetic,
                    &mut self.pcm,
                )?
                else {
                    break;
                };
                if block.frames == 0 || block.frames > self.pcm.len() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid SAC output block length",
                    ));
                }
                self.arithmetic = arithmetic;
                self.cursor = 0;
                self.valid = block.frames;
            }
            let count = (self.valid - self.cursor).min(output.len() - written);
            output[written..written + count]
                .copy_from_slice(&self.pcm[self.cursor..self.cursor + count]);
            self.cursor += count;
            written += count;
            self.position += count as u64;
        }
        Ok(written)
    }

    /// Replay from the current position when moving forward, or constructor
    /// state when moving backward. Restore a nearer checkpoint first to reduce
    /// work. Cancellation, bounds and EOF errors preserve the entire decoder.
    /// The progress callback returns false to cancel and runs outside audio I/O.
    pub fn seek(
        &mut self,
        target: u64,
        replay_budget: u64,
        mut progress: impl FnMut(u64, u64) -> bool,
    ) -> io::Result<()> {
        let start = if target >= self.position {
            self.position
        } else {
            0
        };
        if target - start > replay_budget {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "SAC seek exceeds replay budget",
            ));
        }
        let mut next = self.clone();
        if target < next.position {
            next.restart();
        }
        let mut discarded = [[0; 2]; 1024];
        while next.position < target {
            if !progress(next.position, target) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "SAC seek cancelled",
                ));
            }
            let count = (target - next.position).min(1024) as usize;
            if next.read_frames(&mut discarded[..count])? == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "SAC seek beyond stream end",
                ));
            }
        }
        *self = next;
        Ok(())
    }
}
