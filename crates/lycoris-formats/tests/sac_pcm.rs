use lycoris_formats::sac::decoder::DecodedFrame;

#[test]
fn interleaves_little_endian_channels_across_boundaries() {
    let mut channels = [[0u8; 2048]; 2];
    for sample in 0..1024 {
        let channel0 = match sample {
            0 => i16::MIN,
            1023 => i16::MAX,
            _ => sample as i16,
        };
        let channel1 = -(sample as i16);
        channels[0][sample * 2..sample * 2 + 2].copy_from_slice(&channel0.to_le_bytes());
        channels[1][sample * 2..sample * 2 + 2].copy_from_slice(&channel1.to_le_bytes());
    }
    let frame = DecodedFrame {
        sequence: 7,
        channels,
        entropy_bytes_consumed: 0,
    };
    let mut output = [0i16; 2048];
    frame.write_interleaved(&mut output);
    assert_eq!(output[0], i16::MIN);
    assert_eq!(output[1], 0);
    assert_eq!(output[2], 1);
    assert_eq!(output[3], -1);
    assert_eq!(output[2046], i16::MAX);
    assert_eq!(output[2047], -1023);
    for sample in 1..1023 {
        assert_eq!(output[sample * 2], sample as i16);
        assert_eq!(output[sample * 2 + 1], -(sample as i16));
    }
}

#[test]
fn joint_output_saturates_sum_and_difference() {
    let mut channels = [[0u8; 2048]; 2];
    let pairs = [
        (i16::MIN, i16::MIN),
        (i16::MAX, i16::MIN),
        (i16::MAX, i16::MAX),
    ];
    for (sample, &(channel0, channel1)) in pairs.iter().enumerate() {
        channels[0][sample * 2..sample * 2 + 2].copy_from_slice(&channel0.to_le_bytes());
        channels[1][sample * 2..sample * 2 + 2].copy_from_slice(&channel1.to_le_bytes());
    }
    let frame = DecodedFrame {
        sequence: 0,
        channels,
        entropy_bytes_consumed: 0,
    };
    let mut output = [0i16; 2048];
    frame.write_output_interleaved(true, &mut output);
    assert_eq!(&output[..6], &[i16::MIN, 0, -1, i16::MAX, i16::MAX, 0]);
    frame.write_output_interleaved(false, &mut output);
    assert_eq!(
        &output[..6],
        &[i16::MIN, i16::MIN, i16::MAX, i16::MIN, i16::MAX, i16::MAX]
    );
}
