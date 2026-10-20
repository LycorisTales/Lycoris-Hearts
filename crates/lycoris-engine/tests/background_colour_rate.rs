use lycoris_engine::auto_rate::CharaAutoRate;
use lycoris_engine::background::{self, BackgroundColourRateArm, BackgroundScalarRateArm};
use lycoris_engine::commands::DecodedCommand;
use std::io;

fn command(argument: u8, operands: Vec<u32>) -> DecodedCommand {
    let count = u8::try_from(operands.len()).unwrap_or(0);
    DecodedCommand {
        offset: 0,
        header: 0x4d | (u32::from(count) << 8) | (u32::from(argument) << 16),
        opcode: 0x4d,
        argument,
        operand_count: count,
        keep_going: false,
        operands,
    }
}

/// Play one decoded request on a fresh background manager, the way
/// `World::background_auto_rate` does.
fn play(request: &background::BackgroundAutoRateRequest, store: &mut CharaAutoRate) {
    let Some(arm) = request.colour else {
        return;
    };
    if request.stop {
        store.stop_colour_rate(Some(arm.index));
        return;
    }
    store.play_colour_rate(arm.flags, arm.index, request.duration, arm.from, arm.to);
}

#[test]
fn event_500_4_ramps_the_map_to_black_over_forty_frames() -> io::Result<()> {
    // 500/4 tick 1861. One `gfSyncCount` of 1.0 per Run, which is what a
    // sixty-frame session advances the background manager by.
    let request = background::command_4d(&command(0x00, vec![0x0A, 40, 0, 0, 0]))?;
    let mut store = CharaAutoRate::default();
    play(&request, &mut store);
    assert_eq!(store.colour_rate_product(), [1.0, 1.0, 1.0, 1.0]);
    for frame in 1..=40u32 {
        store.run(1.0);
        let expected = 1.0 - f32::from(u16::try_from(frame - 1).unwrap_or(u16::MAX)) / 40.0;
        let product = store.colour_rate_product();
        for lane in 0..3 {
            let value = product.get(lane).copied().unwrap_or(f32::NAN);
            assert!(
                (value - expected).abs() < 1e-5,
                "frame {frame} lane {lane}: {value} is not {expected}"
            );
        }

        assert_eq!(product.get(3).copied(), Some(1.0));
    }
    // Held at the destination once the ramp finishes, which is the state the
    // whole-background hide at tick 1901 arrives into.
    store.run(1.0);
    assert_eq!(store.colour_rate_product(), [0.0, 0.0, 0.0, 1.0]);

    let restore = background::command_4d(&command(
        0x00,
        vec![
            0x0A,
            0,
            1.0f32.to_bits(),
            1.0f32.to_bits(),
            1.0f32.to_bits(),
        ],
    ))?;
    play(&restore, &mut store);
    assert_eq!(store.colour_rate_product(), [1.0, 1.0, 1.0, 1.0]);
    Ok(())
}

#[test]
fn event_516_2_ramps_the_map_to_black_over_ten_seconds() -> io::Result<()> {
    // 516/2 tick 3: six hundred frames, slot 0. The two retail savestates sit
    // inside this ramp — `516 - Mid Fade` with the wall still bright and
    // `516 - Textbox Window` near black — and neither carries a fade quad.
    let request = background::command_4d(&command(0x00, vec![0x02, 600, 0, 0, 0]))?;
    assert_eq!(
        request.colour,
        Some(BackgroundColourRateArm {
            flags: 0xE,
            index: 0,
            from: None,
            to: [0.0; 3],
        })
    );
    let mut store = CharaAutoRate::default();
    play(&request, &mut store);
    for _ in 0..300 {
        store.run(1.0);
    }
    let half = store.colour_rate_product();
    for lane in 0..3 {
        let value = half.get(lane).copied().unwrap_or(f32::NAN);
        assert!(
            (value - (1.0 - 299.0 / 600.0)).abs() < 1e-5,
            "Run300 lane {lane}: {value} must sample the counter before its increment"
        );
    }
    for _ in 0..301 {
        // Sample the endpoint before advancing, USA270C38..270ED0.
        store.run(1.0);
    }
    assert_eq!(store.colour_rate_product(), [0.0, 0.0, 0.0, 1.0]);
    Ok(())
}

#[test]
fn a_named_call_decodes_its_name_and_element_arms() {
    // Map 46/49/120 script 256 fades the lamp in over 200 frames:
    // transparency slot 0 with byte 3 bit 6 (children, flag 0x02000000).
    let lamp = background::command_4d(&command(
        0x02,
        vec![
            0x4000_0040,
            200,
            u32::from_le_bytes(*b"EVA_"),
            u32::from_le_bytes(*b"Lt01"),
            0,
            0,
            1.0f32.to_bits(),
        ],
    ));
    match lamp {
        Ok(request) => {
            assert_eq!(
                request.name.map(|name| name[..8] == *b"EVA_Lt01"),
                Some(true)
            );
            assert_eq!(request.colour, None);
            assert_eq!(
                request.transparency,
                Some(BackgroundScalarRateArm {
                    flags: 0x0200_0000,
                    index: 0,
                    from: -1.0,
                    to: 1.0,
                })
            );
        }
        Err(error) => panic!("the named transparency arm must decode: {error}"),
    }
    // 708/7 grows ground05 from nothing: transparency 0 -> 1, then scale
    // (byte 1 bit 3, with its start vector) 0 -> 1, in that operand order.
    let mut words = vec![0xc60, 120];
    words.extend([b"grou", b"nd05"].map(|chunk| u32::from_le_bytes(*chunk)));
    words.extend([0, 0]);
    words.extend([0.0f32, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0].map(f32::to_bits));
    match background::command_4d(&command(0x02, words)) {
        Ok(request) => {
            assert_eq!(
                request.transparency.map(|arm| (arm.from, arm.to)),
                Some((0.0, 1.0))
            );
            assert_eq!(
                request.scale.map(|arm| (arm.flags, arm.from, arm.to)),
                Some((0xE, Some([0.0; 3]), [1.0; 3]))
            );
        }
        Err(error) => panic!("the named scale arm must decode: {error}"),
    }
    let named = background::command_4d(&command(
        0x02,
        vec![
            0x02,
            30,
            u32::from_le_bytes(*b"EVA_"),
            0,
            0,
            0,
            0.25f32.to_bits(),
            0.5f32.to_bits(),
            0.75f32.to_bits(),
        ],
    ));
    match named {
        Ok(request) => {
            assert_eq!(request.name_mode, 1);
            assert_eq!(request.colour.map(|arm| arm.to), Some([0.25, 0.5, 0.75]));
        }
        Err(error) => panic!("the named arm must still decode: {error}"),
    }
    // `argument & 0x10` reads the rate from an event value this session does
    // not resolve, so it is refused rather than guessed.
    assert!(background::command_4d(&command(0x10, vec![0x02, 30, 0, 0, 0])).is_err());
}
