use lycoris_engine::fade::{FadeRequest, command_67};
use lycoris_formats::evd::Instruction;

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
fn manager_exclusivity_follows_slot_order_and_clears_request() -> std::io::Result<()> {
    use lycoris_engine::fade::{ColorFade, FadeEffect, FadeManager};
    let mut manager = FadeManager::empty();
    manager.replace(0, ColorFade::new(0, 1, 2., 1, 0)?)?;
    manager.replace(1, ColorFade::new(0, 2, 0., 17, 0)?)?;
    manager.replace(2, ColorFade::new(0, 3, 2., 17, 0)?)?;
    // Slot1 stops both the already-run0 and not-yet-run2, clearing output0.
    assert_eq!(manager.run(1., false)?, [None, Some([2; 4]), None]);
    let middle = manager
        .get(1)
        .ok_or_else(|| std::io::Error::other("missing effect"))?;
    assert!(!middle.exclusive());
    assert_eq!(middle.working(), 3);
    // Its cleared exclusive request must not stop a newly installed effect.
    manager.replace(0, ColorFade::new(0, 4, 0., 1, 0)?)?;
    assert_eq!(manager.run(1., false)?, [Some([4; 4]), Some([2; 4]), None]);
    assert!(manager.replace(3, ColorFade::new(0, 0, 0., 0, 0)?).is_err());
    Ok(())
}

#[test]
fn color_fade_lifetime_delays_and_zero_duration() -> std::io::Result<()> {
    use lycoris_engine::fade::ColorFade;
    let mut instant = ColorFade::new(0, 0x80000000, 0., 17, 0)?;
    assert_eq!(instant.working(), 3);
    assert_eq!(instant.run(1., false)?, Some([0x80000000; 4]));
    assert_eq!(instant.run(1., true)?, Some([0x40000000; 4]));
    instant.stop();
    assert_eq!(instant.working(), 0);
    assert_eq!(instant.run(1., false)?, None);
    let mut released = ColorFade::new(0, 0x80000000, 0., 16, 0)?;
    assert_eq!(released.working(), 1);
    assert_eq!(released.run(1., false)?, None);
    let mut linear = ColorFade::new(0, 0x80604020, 2., 16, 0)?;
    assert_eq!(linear.run(1., false)?, Some([0; 4]));
    assert_eq!(linear.run(1., false)?, Some([0x40302010; 4]));
    assert_eq!(linear.working(), 1);
    assert_eq!(linear.run(1., false)?, None);
    let mut delayed = ColorFade::new(0, 0x80000000, 2., 17, 1)?;
    assert_eq!(delayed.run(1., false)?, Some([0; 4]));
    assert_eq!(
        delayed.run(1., false)?,
        Some([0x40000000, 0x40000000, 0, 0])
    );
    assert_eq!(
        delayed.run(1., false)?,
        Some([0x80000000, 0x80000000, 0x40000000, 0x40000000])
    );
    assert_eq!(delayed.working(), 3);
    assert_eq!(delayed.run(1., false)?, Some([0x80000000; 4]));
    assert!(ColorFade::new(0, 0, 1., 0, 11).is_err());
    assert!(ColorFade::new(0, 0, f32::NAN, 0, 0).is_err());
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
            || unreachable!()
        )
        .is_err()
    );
    let (header, data) = make(0, 0x2000, 0);
    assert!(
        command_67(
            &Instruction {
                offset: 12,
                header,
                operands: &data
            },
            || unreachable!()
        )
        .is_err()
    );
    Ok(())
}
