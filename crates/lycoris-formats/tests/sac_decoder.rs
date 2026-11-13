//! Full Pass3 translation probe. Host IEEE behaviour is NOT hardware validation.
use lycoris_formats::sac::{
    idct::VuDotAccumulator,
    output::VuOutputArithmetic,
    pass1::{VuAccumulator, VuArithmetic},
    pass3::{self, VuPass3Arithmetic},
};
use std::io;
#[derive(Default)]
struct HostProbe {
    signs: u8,
    lanes: usize,
    windows: usize,
    fail_at: Option<usize>,
}
impl VuArithmetic for HostProbe {
    fn itof0(&mut self, value: i32) -> io::Result<u32> {
        Ok((value as f32).to_bits())
    }
    fn ftoi0(&mut self, a: u32) -> io::Result<i32> {
        Ok(f32::from_bits(a) as i32)
    }
    fn add(&mut self, a: u32, b: u32) -> io::Result<u32> {
        Ok((f32::from_bits(a) + f32::from_bits(b)).to_bits())
    }
    fn sub(&mut self, a: u32, b: u32) -> io::Result<u32> {
        Ok((f32::from_bits(a) - f32::from_bits(b)).to_bits())
    }
    fn mul(&mut self, a: u32, b: u32) -> io::Result<u32> {
        Ok((f32::from_bits(a) * f32::from_bits(b)).to_bits())
    }
    fn div(&mut self, _: u32, _: u32) -> io::Result<u32> {
        unreachable!()
    }
}
impl VuAccumulator for HostProbe {
    type Accumulator = u32;
    fn mula(&mut self, a: u32, b: u32) -> io::Result<u32> {
        self.mul(a, b)
    }
    fn madd(&mut self, acc: u32, a: u32, b: u32) -> io::Result<u32> {
        let product = self.mul(a, b)?;
        let value = self.add(acc, product)?;
        if self.lanes >= 4 {
            self.lanes = 0;
            self.signs = 0;
        }
        if value & 0x8000_0000 != 0 {
            self.signs |= 0x80 >> self.lanes;
        }
        self.lanes += 1;
        Ok(value)
    }
    fn msub(&mut self, acc: u32, a: u32, b: u32) -> io::Result<u32> {
        let product = self.mul(a, b)?;
        self.sub(acc, product)
    }
}
impl VuDotAccumulator for HostProbe {
    fn madda(&mut self, acc: u32, a: u32, b: u32) -> io::Result<u32> {
        let product = self.mul(a, b)?;
        self.add(acc, product)
    }
}
impl VuOutputArithmetic for HostProbe {
    fn mini(&mut self, a: u32, b: u32) -> io::Result<u32> {
        Ok(f32::from_bits(a).min(f32::from_bits(b)).to_bits())
    }
    fn max(&mut self, a: u32, b: u32) -> io::Result<u32> {
        Ok(f32::from_bits(a).max(f32::from_bits(b)).to_bits())
    }
}
impl VuPass3Arithmetic for HostProbe {
    fn take_window_sign_mask(&mut self) -> io::Result<u8> {
        if self.lanes != 4 {
            return Err(io::Error::other("incomplete window lanes"));
        }
        self.windows += 1;
        if self.fail_at == Some(self.windows) {
            return Err(io::Error::other("injected second-channel failure"));
        }
        let signs = self.signs;
        self.signs = 0;
        self.lanes = 0;
        Ok(signs)
    }
}

#[test]
fn second_channel_failure_preserves_both_histories() -> io::Result<()> {
    use lycoris_formats::sac::{Frame, ProbabilityModel, decoder};
    let mut model_bytes = vec![0; 257];
    model_bytes[0] = 0xff;
    model_bytes[1] = 0x7f;
    let model = ProbabilityModel::parse(&model_bytes)?.0;
    let frame = Frame {
        dependent: false,
        sequence: 7,
        unknown: [0; 2],
        entropy: &[0; 4],
    };
    let tables = decoder::Tables {
        pass1: lycoris_formats::sac::pass1::Tables {
            transform: [[0; 4]; 16],
            lookup: [[0; 2]; 512],
        },
        idct: lycoris_formats::sac::idct::Tables {
            vectors: [[0; 4]; 256],
        },
        pass3: pass3::Tables {
            window: [[1.0_f32.to_bits(); 4]; 128],
            synthesis: [[0; 4]; 8],
        },
    };
    let parameters = decoder::FrameParameters {
        gain: 1,
        pass1_entry_vf1: [[0; 4]; 2],
        pass3_entry_vf2: [[0; 4]; 2],
    };
    let mut state = decoder::State::default();
    state.synthesis.channels = [[[1.0_f32.to_bits(); 4]; 256]; 2];
    let before = state.clone();
    let mut arithmetic = HostProbe {
        fail_at: Some(257),
        ..Default::default()
    };
    let error = state
        .decode_frame(&model, &frame, &tables, &parameters, &mut arithmetic)
        .err()
        .ok_or_else(|| io::Error::other("expected injected failure"))?;
    assert!(error.to_string().contains("second-channel"));
    assert_eq!(state.entropy, before.entropy);
    assert_eq!(state.synthesis.channels, before.synthesis.channels);
    let output = state.decode_frame(
        &model,
        &frame,
        &tables,
        &parameters,
        &mut HostProbe::default(),
    )?;
    assert_eq!(output.sequence, 7);
    assert_eq!(output.channels[0], output.channels[1]);
    assert_ne!(state.synthesis.channels, before.synthesis.channels);
    // Repeat through the physical cursor while recovering: second-channel
    // failure must preserve the final frame and recovery state for retry.
    use lycoris_formats::sac::{
        EncodedStream,
        recovery::{DamagedInput, Outcome, Recovery},
    };
    let mut bytes = vec![0; 32];
    bytes[0] = 32;
    bytes[12] = 7;
    bytes.extend_from_slice(&model_bytes);

    bytes.extend_from_slice(&[0xd9, 0x09, 4, 0, 7, 0, 0, 0, 0, 0, 0, 0]);
    let mut stream = EncodedStream::parse(&bytes)?;
    let mut recovery = Recovery::default();
    let _ = recovery.process(&[], DamagedInput::Advance, |_| Ok(()))?;
    let mut retried = before.clone();
    let mut failing = HostProbe {
        fail_at: Some(257),
        ..Default::default()
    };
    assert!(
        stream
            .process_next(&mut recovery, DamagedInput::Advance, |m, f| {
                retried.decode_frame(m, &f, &tables, &parameters, &mut failing)
            })
            .is_err()
    );
    assert_eq!(retried.entropy, before.entropy);
    assert_eq!(retried.synthesis.channels, before.synthesis.channels);
    assert!(recovery.awaiting_independent());
    let result = stream.process_next(&mut recovery, DamagedInput::Advance, |m, f| {
        retried.decode_frame(m, &f, &tables, &parameters, &mut HostProbe::default())
    })?;
    let Some(Outcome::Decoded { value, .. }) = result else {
        return Err(io::Error::other(
            "retry did not decode retained final frame",
        ));
    };
    assert_eq!(value.channels, output.channels);
    assert_eq!(retried.entropy, state.entropy);
    assert_eq!(retried.synthesis.channels, state.synthesis.channels);
    assert!(!recovery.awaiting_independent());
    assert!(
        stream
            .process_next(&mut recovery, DamagedInput::Advance, |_, _| {
                Err::<(), _>(io::Error::other("decoder called after final frame"))
            })?
            .is_none()
    );
    Ok(())
}
