use super::*;

fn sample_compressed_full(
    times: &[f32],
    values: &[[f32; 4]],
    before: WrapMode,
    after: WrapMode,
    placement: Placement,
) -> [f32; 4] {
    let count = values.len();
    let (a, b, frame, cycles, cycle_endpoint) = match placement {
        Placement::Key(index) => return values.get(index).copied().unwrap_or([0.0; 4]),
        Placement::Segment {
            a,
            b,
            frame,
            cycles,
            cycle_endpoint,
            ..
        } => (a, b, frame, cycles, cycle_endpoint),
    };
    let (Some(&ta), Some(&tb)) = (times.get(a), times.get(b)) else {
        return [0.0; 4];
    };
    let far = if cycle_endpoint { 0 } else { b };
    let far_time = if cycle_endpoint {
        times.first().copied().unwrap_or(tb)
    } else {
        tb
    };
    let s = linear_ratio(ta, far_time, frame);
    let (Some(&qa), Some(&qb)) = (values.get(a), values.get(far)) else {
        return [0.0; 4];
    };
    let mut value = fast_slerp(qa, qb, s);
    if offset_applies(before, after, cycles) && count >= 2 {
        let scale = cycles as f32;
        for (lane, component) in value.iter_mut().enumerate() {
            *component += (values[count - 1][lane] - values[0][lane]) * scale;
        }
    }
    value
}

impl Scratch {
    fn fill(&mut self, keys: &Keys<'_>) -> Result<(), SampleError> {
        self.times.clear();
        self.values.clear();
        let count = keys.len();
        if count > self.times.capacity() {
            self.times
                .try_reserve(count - self.times.capacity())
                .map_err(|_| SampleError::Storage)?;
            self.values
                .try_reserve(count.saturating_sub(self.values.capacity()))
                .map_err(|_| SampleError::Storage)?;
        }
        match keys {
            Keys::CompRot(k) => {
                for key in k {
                    self.times.push(key.time_frames());
                    self.values.push(key.quaternion());
                }
            }
            Keys::LowCompRot(k) => {
                for key in k {
                    self.times.push(key.time_frames());
                    self.values.push(key.quaternion());
                }
            }
            _ => {}
        }
        Ok(())
    }
}
use lycoris_formats::fas::{CompRotKey, LowCompRotKey};

fn full_fill_reference(channel: &Channel<'_>, frame: f32) -> Result<[u32; 4], SampleError> {
    let before = WrapMode::from_nibble(channel.out_of_range_before().nibble());
    let after = WrapMode::from_nibble(channel.out_of_range_after().nibble());
    let placement = place(&channel.keys, before, after, frame)?;
    let mut scratch = Scratch::new();
    scratch.fill(&channel.keys)?;
    Ok(
        sample_compressed_full(&scratch.times, &scratch.values, before, after, placement)
            .map(f32::to_bits),
    )
}

#[test]
fn compressed_endpoints_match_full_fill_bits_and_refusals() -> io::Result<()> {
    // Zero, opposite signs, and a stored vector outside the unit sphere
    // exercise positive/negative zero, slerp's sign rule and sqrt clamping.
    let components = [
        [0, 0, 0],
        [30000, -12000, 0],
        [-30000, 12000, -1],
        [32767, 32767, 32767],
    ];
    let frames = [
        f32::NEG_INFINITY,
        -65536.0,
        -40.0,
        -10.0,
        -f32::EPSILON,
        -0.0,
        0.0,
        f32::EPSILON,
        1.0,
        5.0,
        9.999,
        10.0,
        10.001,
        20.0,
        29.999,
        30.0,
        30.001,
        40.0,
        65536.0,
        f32::INFINITY,
        f32::NAN,
    ];
    for times in [
        [0i16, 10, 20, 30],
        [0, 10, 10, 30],
        [-10, -10, -10, -10],
        [30, 20, 10, 0],
    ] {
        for count in 0..=4 {
            for low in [false, true] {
                let keys = if low {
                    Keys::LowCompRot(
                        (0..count)
                            .map(|index| LowCompRotKey {
                                components: components[index].map(|value| i32::from(value) * 256),
                                time: i32::from(times[index]),
                            })
                            .collect(),
                    )
                } else {
                    Keys::CompRot(
                        (0..count)
                            .map(|index| CompRotKey {
                                components: components[index],
                                time: times[index],
                            })
                            .collect(),
                    )
                };
                let mut channel = Channel {
                    offset: 0,
                    raw_out_of_range: [0; 2],
                    axis: 0,
                    slot: 0,
                    type_id: if low { 336 } else { 309 },
                    key_count: count as i16,
                    size: 0,
                    per_object_flag: 0,
                    parameter_kind: 0,
                    unknown_0e: [0; 2],
                    class: Some(if low {
                        ControllerClass::LowCompRot
                    } else {
                        ControllerClass::CompRot
                    }),
                    parameter: (&[][..]).into(),
                    keys,
                    spare: (&[][..]).into(),
                    data: (&[][..]).into(),
                };
                for before in 0..16 {
                    for after in 0..16 {
                        // High bits must remain ignored by the ordinary API.
                        channel.raw_out_of_range = [before | 0xa0, after | 0x50];
                        for frame in frames {
                            let mut scratch = Scratch::new();
                            let actual = match try_sample_channel(&channel, frame, &mut scratch) {
                                Ok(Sample::Quaternion(value)) => Ok(value.map(f32::to_bits)),
                                Ok(_) => {
                                    return Err(io::Error::other(
                                        "compressed channel sampled another kind",
                                    ));
                                }
                                Err(error) => Err(error),
                            };
                            assert_eq!(
                                actual,
                                full_fill_reference(&channel, frame),
                                "low={low}, times={times:?}, count={count}, modes={before}/{after}, frame={frame:?}"
                            );
                            assert!(scratch.times.is_empty() && scratch.values.is_empty());
                            assert_eq!(
                                (scratch.times.capacity(), scratch.values.capacity()),
                                (0, 0)
                            );
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

#[test]
fn vector_curve_accumulates_four_rounded_products() {
    let v = crate::animation::vector_hermite(
        [0., 16., 12.],
        [-15.51234; 3],
        [2.77; 3],
        [0.83; 3],
        [0.83; 3],
    );
    assert_eq!(v.map(f32::to_bits), [0xbe285fd4; 3]);
}
