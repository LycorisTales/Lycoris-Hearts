//! Frame-stage orchestration with explicit arithmetic and VU boundary state.
use super::{
    EntropyHistory, ExpandedChannels, Frame, ProbabilityModel,
    arithmetic::{self, Deferred, Portable},
    pass1, pass3,
};
use std::io;

pub struct Tables {
    pub pass1: pass1::Tables,
    pub idct: super::idct::Tables,
    pub pass3: pass3::Tables,
}

/// Values must come from verified host/VU setup. They are not stream-header
/// defaults. Cross-channel register continuity remains the caller's obligation.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FrameParameters {
    pub gain: i16,
    pub pass1_entry_vf1: [[u32; 4]; 2],
    pub pass3_entry_vf2: [[u32; 4]; 2],
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct State {
    pub entropy: EntropyHistory,
    pub synthesis: pass3::History,
}

#[serde_with::serde_as]
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DecodedFrame {
    pub sequence: u16,
    /// Original packed channel blocks. No interleaving or device conversion.
    #[serde_as(as = "[serde_with::Bytes; 2]")]
    pub channels: [[u8; 2048]; 2],
    pub entropy_bytes_consumed: usize,
}

impl DecodedFrame {
    /// Write the two packed little-endian channel blocks as interleaved i16 samples.
    pub fn write_interleaved(&self, output: &mut [i16; 2048]) {
        for sample in 0..1024 {
            let byte = sample * 2;
            output[sample * 2] =
                i16::from_le_bytes([self.channels[0][byte], self.channels[0][byte + 1]]);
            output[sample * 2 + 1] =
                i16::from_le_bytes([self.channels[1][byte], self.channels[1][byte + 1]]);
        }
    }

    /// Write output according to the recovered Csd 0x3440..0x349c tail loop.
    /// Joint mode stores saturated channel sum/difference; ordinary mode keeps
    /// the direct ordinal channel interleave.
    pub fn write_output_interleaved(&self, joint_stereo: bool, output: &mut [i16; 2048]) {
        self.write_interleaved(output);
        if joint_stereo {
            for pair in output.as_chunks_mut::<2>().0 {
                let channel0 = pair[0];
                let channel1 = pair[1];
                pair[0] = channel0.saturating_add(channel1);
                pair[1] = channel0.saturating_sub(channel1);
            }
        }
    }
}

impl State {
    /// Reconstruct both channels and commit both histories only after success.
    /// This does not roll back caller-owned arithmetic instrumentation/state.
    /// No default numerical backend, control policy or reset policy is supplied.
    pub fn decode_frame(
        &mut self,
        model: &ProbabilityModel,
        frame: &Frame<'_>,
        tables: &Tables,
        parameters: &FrameParameters,
        arithmetic: &mut impl pass3::VuPass3Arithmetic,
    ) -> io::Result<DecodedFrame> {
        let mut next = self.clone();
        let expanded = next.entropy.decode(model, *frame)?;
        let result =
            next.reconstruct_expanded(frame.sequence, &expanded, tables, parameters, arithmetic)?;
        *self = next;
        Ok(result)
    }

    /// [`Self::decode_frame`] through [`Self::reconstruct_portable`].
    pub fn decode_frame_portable(
        &mut self,
        model: &ProbabilityModel,
        frame: &Frame<'_>,
        tables: &Tables,
        parameters: &FrameParameters,
        arithmetic: &mut Portable,
    ) -> io::Result<DecodedFrame> {
        let mut next = self.clone();
        let expanded = next.entropy.decode(model, *frame)?;
        let result =
            next.reconstruct_portable(frame.sequence, &expanded, tables, parameters, arithmetic)?;
        *self = next;
        Ok(result)
    }

    /// Reuse the same reconstruction stages for an actually prepared producer
    /// frame. Entropy is already owned by that producer and is not decoded again.
    /// Both synthesis channels commit after success; arithmetic is caller-owned.
    pub fn reconstruct_expanded(
        &mut self,
        sequence: u16,
        expanded: &ExpandedChannels,
        tables: &Tables,
        parameters: &FrameParameters,
        arithmetic: &mut impl pass3::VuPass3Arithmetic,
    ) -> io::Result<DecodedFrame> {
        let (frame, synthesis) =
            self.reconstruct_channels(sequence, expanded, tables, parameters, arithmetic)?;
        self.synthesis = synthesis;
        Ok(frame)
    }

    /// [`Self::reconstruct_expanded`] with [`Portable`], with the same frame,
    /// history, arithmetic state and errors. The frame first runs with the
    /// non-finite checks deferred; a run that met a non-finite value or failed
    /// is dropped and the frame runs again with `Portable` from the start.
    pub fn reconstruct_portable(
        &mut self,
        sequence: u16,
        expanded: &ExpandedChannels,
        tables: &Tables,
        parameters: &FrameParameters,
        arithmetic: &mut Portable,
    ) -> io::Result<DecodedFrame> {
        if let Some((frame, synthesis, finished)) =
            self.reconstruct_deferred(sequence, expanded, tables, parameters, arithmetic)
        {
            self.synthesis = synthesis;
            *arithmetic = finished;
            return Ok(frame);
        }
        self.reconstruct_expanded(sequence, expanded, tables, parameters, arithmetic)
    }

    /// The deferred run, or `None` when `Portable` itself must decide.
    fn reconstruct_deferred(
        &self,
        sequence: u16,
        expanded: &ExpandedChannels,
        tables: &Tables,
        parameters: &FrameParameters,
        arithmetic: &Portable,
    ) -> Option<(DecodedFrame, pass3::History, Portable)> {
        // Portable refuses these as operands, so leave such frames to it.
        if nonfinite_inputs(&self.synthesis, tables, parameters) {
            return None;
        }
        let mut deferred = Deferred::new(arithmetic);
        let result =
            self.reconstruct_channels(sequence, expanded, tables, parameters, &mut deferred);
        let (frame, synthesis) = result.ok()?;
        Some((frame, synthesis, deferred.into_portable()?))
    }

    /// Both channels from the current history, without committing it.
    fn reconstruct_channels(
        &self,
        sequence: u16,
        expanded: &ExpandedChannels,
        tables: &Tables,
        parameters: &FrameParameters,
        arithmetic: &mut impl pass3::VuPass3Arithmetic,
    ) -> io::Result<(DecodedFrame, pass3::History)> {
        let mut synthesis = self.synthesis.clone();
        let mut channels = [[0; 2048]; 2];
        for (channel, output) in channels.iter_mut().enumerate() {
            let mut zero = parameters.pass1_entry_vf1[channel];
            for lane in &mut zero {
                *lane = arithmetic.mul(*lane, 0)?;
            }
            // Current interpolation/zero-group translation requires positive
            // zero, so refuse an incompatible boundary instead of hiding it.
            if zero != [0; 4] {
                return Err(super::invalid(
                    "SAC Pass1 requires verified positive-zero vf1",
                ));
            }
            let groups =
                pass1::expand_groups(&expanded.pass1_channel(channel)?, &tables.pass1, arithmetic)?;
            let scratch = pass1::prepare_scratch(&groups, zero);
            let transformed = pass1::transform_groups(&scratch, &tables.pass1, arithmetic)?;
            let idct = super::idct::transform(&transformed, &tables.idct.vectors, arithmetic)?;
            let gain = super::gain::prepare(parameters.gain, arithmetic)?;
            let result = pass3::process(
                &idct,
                &synthesis.channels[channel],
                &tables.pass3,
                gain,
                parameters.pass3_entry_vf2[channel],
                arithmetic,
            )?;
            *output = super::output::pack_channel(&result.words);
            synthesis.channels[channel] = result.history;
        }
        let frame = DecodedFrame {
            sequence,
            channels,
            entropy_bytes_consumed: expanded.entropy_bytes_consumed,
        };
        Ok((frame, synthesis))
    }
}

/// Whether any table, history or entry register word has exponent 255.
fn nonfinite_inputs(
    history: &pass3::History,
    tables: &Tables,
    parameters: &FrameParameters,
) -> bool {
    let words: [&[u32]; 8] = [
        tables.pass1.transform.as_flattened(),
        tables.pass1.lookup.as_flattened(),
        tables.idct.vectors.as_flattened(),
        tables.pass3.window.as_flattened(),
        tables.pass3.synthesis.as_flattened(),
        history.channels.as_flattened().as_flattened(),
        parameters.pass1_entry_vf1.as_flattened(),
        parameters.pass3_entry_vf2.as_flattened(),
    ];
    words.into_iter().any(arithmetic::any_nonfinite)
}

#[cfg(test)]
#[path = "../../tests/unit/sac/decoder/tests.rs"]
mod tests;
