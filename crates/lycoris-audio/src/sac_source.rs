//! Worker-side SAC reconstruction. Never call decoding from a device callback.
//! Arithmetic and controls remain explicit; no research profile is selected here.
use lycoris_formats::sac::{
    EncodedStream, decoder,
    pass3::VuPass3Arithmetic,
    pcm_window::{self, OutputMarker},
    recovery::{self, Recovery},
};
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Block {
    pub sequence: u16,
    pub frames: usize,
    pub loop_iteration: u64,
}

#[derive(Clone)]
pub struct SacSource<'a> {
    stream: EncodedStream<'a>,
    state: decoder::State,
    recovery: Recovery,
    final_samples: usize,
    loop_offset: usize,
    looping: bool,
    pending_loop_entry: bool,
    loop_iteration: u64,
}

impl<'a> SacSource<'a> {
    /// Caller supplies the constructor/checkpoint history and loop policy.
    /// Metadata is validated before any decoding or output-state mutation.
    pub fn new(input: &'a [u8], state: decoder::State, looping: bool) -> io::Result<Self> {
        let stream = EncodedStream::parse(input)?;
        let final_samples = stream.final_frame_samples()?;
        let entry = stream.loop_entry()?;
        Ok(Self {
            stream,
            state,
            recovery: Recovery::default(),
            final_samples,
            loop_offset: entry.as_ref().map_or(0, |entry| entry.sample_offset),
            looping: looping && entry.is_some(),
            pending_loop_entry: false,
            loop_iteration: 0,
        })
    }

    /// Csd Push/Pop restores IOP producer state while EE synthesis continues.
    pub(crate) fn restore_producer(&mut self, saved: &Self) {
        let synthesis = self.state.synthesis.clone();
        *self = saved.clone();
        self.state.synthesis = synthesis;
    }

    pub fn decoder_state(&self) -> &decoder::State {
        &self.state
    }

    /// Produce one valid PCM block into caller-owned storage. The complete
    /// compressed frame updates history before output trimming/prefix removal.
    /// Loop jumps retain both histories; an independent target replaces entropy
    /// selectors naturally. Corruption/refill fails explicitly in this physical
    /// file adapter; it does not silently discard audio or reset history.
    /// Caller-owned arithmetic state is not rolled back on failure; retry may
    /// require a fresh backend. Current original-input loop evidence covers
    /// independent targets; dependent-target PCM acceptance remains unverified.
    pub fn next_block(
        &mut self,
        tables: &decoder::Tables,
        parameters: &decoder::FrameParameters,
        arithmetic: &mut impl VuPass3Arithmetic,
        output: &mut [[i16; 2]; 1024],
    ) -> io::Result<Option<Block>> {
        // At most one EOF transition and one decode per call; a malformed loop
        // cannot spin indefinitely without producing a block or returning error.
        for _ in 0..2 {
            let state = &mut self.state;
            let result = self.stream.process_next(
                &mut self.recovery,
                recovery::DamagedInput::Retain,
                |model, frame| state.decode_frame(model, &frame, tables, parameters, arithmetic),
            )?;
            match result {
                Some(recovery::Outcome::Decoded { value, .. }) => {
                    // Original consumer tests exact markers; final marker wins
                    // when the loop target is also the final frame.
                    let marker = if value.sequence == self.stream.final_sequence() {
                        OutputMarker::Final
                    } else if self.pending_loop_entry {
                        OutputMarker::LoopEntry
                    } else {
                        OutputMarker::Ordinary
                    };
                    let frames = pcm_window::render(
                        &value,
                        marker,
                        self.final_samples,
                        self.loop_offset,
                        self.stream.joint_stereo(),
                        output,
                    )?;
                    self.pending_loop_entry = false;
                    return Ok(Some(Block {
                        sequence: value.sequence,
                        frames,
                        loop_iteration: self.loop_iteration,
                    }));
                }
                None if self.looping => {
                    let iteration = self
                        .loop_iteration
                        .checked_add(1)
                        .ok_or_else(|| io::Error::other("SAC loop counter overflow"))?;
                    if self.stream.rewind_to_loop()?.is_none() {
                        return Err(io::Error::other("SAC loop metadata disappeared"));
                    }
                    self.loop_iteration = iteration;
                    self.pending_loop_entry = true;
                }
                None => return Ok(None),
                Some(recovery::Outcome::NeedMore { .. }) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "SAC source requires more encoded data",
                    ));
                }
                Some(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "SAC source cannot produce PCM from a damaged/skipped frame",
                    ));
                }
            }
        }
        Err(io::Error::other("SAC loop produced no frame"))
    }
}
