use lycoris_engine::fade::{FadeRequest, command_67};
use lycoris_formats::evd::Instruction;

#[test]
fn curve_15_holds_its_second_vertex_at_the_start_color() -> std::io::Result<()> {
    // Fade row [0, FFFFFFFF, denormal, 0]: mul.s clamps the second delay to
    // -max, so cvt.w.s keeps its t below zero.
    let mut fade = lycoris_engine::fade::ColorFade::new(0, 0x8000_0000, 4., 0x11, 15)?;
    for _ in 0..4 {
        fade.run(1., false)?;
    }
    let colors = fade.run(1., false)?.expect("held fade");
    assert_eq!(colors, [0x8000_0000, 0, 0x8000_0000, 0x8000_0000]);
    Ok(())
}

#[test]
fn dissolve_waits_for_capture_then_authored_delay_and_releases() -> std::io::Result<()> {
    use lycoris_engine::fade::DissolveFade;
    let mut effect = DissolveFade::new(7, 0x80808080, 0x00808080, 2., 17, 4.)?;
    for _ in 0..20 {
        let frame = effect
            .run(1.)?
            .ok_or_else(|| std::io::Error::other("dissolve released before expected frame"))?;
        assert!(frame.capture_pending);
        assert_eq!(frame.color, 0x80808080);
        assert_eq!(effect.working(), 5);
    }
    effect.capture_ready(6);
    assert!(
        effect
            .run(1.)?
            .ok_or_else(|| std::io::Error::other("dissolve released before expected frame"))?
            .capture_pending
    );
    effect.capture_ready(7);
    assert!(effect.take_exclusive());
    assert!(!effect.take_exclusive());
    for _ in 0..5 {
        assert_eq!(
            effect
                .run(1.)?
                .ok_or_else(|| std::io::Error::other("dissolve released before expected frame"))?
                .color,
            0x80808080
        );
    }
    assert_eq!(
        effect
            .run(1.)?
            .ok_or_else(|| std::io::Error::other("dissolve released before expected frame"))?
            .color,
        0x40808080
    );
    assert!(effect.run(1.)?.is_none());
    assert_eq!(effect.working(), 0);
    Ok(())
}

#[test]
fn fade_requests_preserve_mode_controls_and_lazy_color() -> std::io::Result<()> {
    let make = |mode: u32, control: u32, extra: u32| {
        let data: Vec<u8> = [(control << 16) | 60, extra]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        (0x80000267 | (mode << 20), data)
    };
    for (control, start, end, flags, curve) in [
        (0, 0x80000000, 0, 16, 0),
        (0x0113, 0, 0x80000000, 17, 1),
        (0x1000, 0x80e8e8e8, 0xe8e8e8, 16, 0),
        (4, 0x42123456, 0x123456, 16, 0),
    ] {
        let (header, data) = make(0, control, 0x42123456);
        assert_eq!(
            command_67(
                &Instruction {
                    offset: 12,
                    header,
                    operands: &data
                },
                || unreachable!(),
                || unreachable!()
            )?,
            Some(FadeRequest::Color {
                start,
                end,
                duration: 60.,
                flags,
                curve
            })
        );
    }
    let (header, data) = make(0, 0xf000, 0);
    assert_eq!(
        command_67(
            &Instruction {
                offset: 12,
                header,
                operands: &data
            },
            || unreachable!(),
            || Ok(0xffabcdef)
        )?,
        Some(FadeRequest::Color {
            start: 0x80abcdef,
            end: 0xabcdef,
            duration: 60.,
            flags: 16,
            curve: 0
        })
    );
    for (control, extra, value) in [(0, 99, 0.), (1, 0x7777ffff, -1.), (1, 23, 23.)] {
        let (header, data) = make(1, control, extra);
        assert_eq!(
            command_67(
                &Instruction {
                    offset: 12,
                    header,
                    operands: &data
                },
                || unreachable!(),
                || unreachable!()
            )?,
            Some(FadeRequest::Dissolve {
                start: 0x80808080,
                end: 0x808080,
                duration: 60.,
                flags: control | 16,
                value
            })
        );
    }
    let (header, data) = make(2, 0xabcd, 0);
    assert_eq!(
        command_67(
            &Instruction {
                offset: 12,
                header,
                operands: &data
            },
            || unreachable!(),
            || unreachable!()
        )?,
        Some(FadeRequest::BattleIn {
            duration: 60.,
            flags: 0xabdd
        })
    );
    let (header, data) = make(3, 4, 0);
    assert_eq!(
        command_67(
            &Instruction {
                offset: 12,
                header,
                operands: &data[..4]
            },
            || unreachable!(),
            || unreachable!()
        )?,
        None
    );
    let (header, data) = make(0, 4, 0);
    assert!(
        command_67(
            &Instruction {
                offset: 12,
                header,
                operands: &data[..4]
            },
            || unreachable!(),
            || unreachable!()
        )
        .is_err()
    );
    // Presets 2..14 colour with the handler's int (slot or -1).
    for (control, register, start, end) in [
        (0x2000, 7, 0x8000_0007, 7),
        (0xe001, u32::MAX, u32::MAX, u32::MAX),
    ] {
        let (header, data) = make(0, control, 0);
        assert_eq!(
            command_67(
                &Instruction {
                    offset: 12,
                    header,
                    operands: &data
                },
                || Ok(register),
                || unreachable!()
            )?,
            Some(FadeRequest::Color {
                start,
                end,
                duration: 60.,
                flags: 16,
                curve: 0
            })
        );
    }
    Ok(())
}

#[test]
fn light_fade_truncates_after_accumulation() -> std::io::Result<()> {
    let mut fade = lycoris_engine::fade::ColorFade::new(0xe8e8e8, 0x80e8e8e8, 6., 0x11, 0)?;
    for byte in [232, 231, 231, 232, 231, 231] {
        let result = fade
            .run(1., false)?
            .ok_or_else(|| std::io::Error::other("missing colour frame"))?;
        assert_eq!(result[0] & 255, byte);
    }
    Ok(())
}
