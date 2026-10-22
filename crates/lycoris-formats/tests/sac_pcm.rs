use lycoris_formats::sac::decoder::DecodedFrame;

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
