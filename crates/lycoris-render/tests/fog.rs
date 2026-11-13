use lycoris_assets::camera::non_linear_fog_coefficient;
use lycoris_render::fog::{
    self, ChannelValue, FogDayChannels, FogRecord, FogSource, FogState, blend, blend_channel,
    vertex_f,
};
use std::io;

#[test]
fn absent_fog_controllers_do_not_require_an_unavailable_animation_frame() -> io::Result<()> {
    let channels = fog::sample_fog_at_frames(
        None,
        65536,
        lycoris_formats::fas::Limits::default(),
        33.0,
        None,
    )?;
    assert_eq!(channels.frame, 33.0);
    assert_eq!(channels.colour_control_frame, None);
    assert!(!channels.any());
    Ok(())
}

/// The record maps 1, 312 and 490 all carry: enabled, min 120, max 200,
/// `FOGCOL` unset in the file, near 5750, far 20000.
fn outdoor_unread() -> [u8; 16] {
    [
        0x01, 0x78, 0xc8, 0x08, // +0x0C enable, +0x0D min, +0x0E max, +0x0F unread
        0x00, 0x00, 0x00, 0x00, // +0x10 colour
        0x76, 0x16, 0x00, 0x00, // +0x14 near = 5750
        0x20, 0x4e, 0x00, 0x00, // +0x18 far = 20000
    ]
}

/// Map 6's, and map 754's but for one byte of `+0x0F`: fog **off**, with an
/// authored colour the disabled branch never installs.
fn interior_unread() -> [u8; 16] {
    [
        0x00, 0x00, 0xff, 0x07, 0x32, 0x2d, 0x22, 0x00, 0xe8, 0x03, 0x00, 0x00, 0x10, 0x27, 0x00,
        0x00,
    ]
}

#[test]
fn the_opcode_four_record_decodes_the_six_fog_fields() {
    let record = FogRecord::from_unread(&outdoor_unread());
    assert!(record.enabled(), "+0x0C is 1");

    assert_eq!(record.min, 120);
    assert_eq!(record.max, 200);
    assert_eq!(record.near, 5750);
    assert_eq!(record.far, 20000);
    assert_eq!(record.colour, 0);

    let interior = FogRecord::from_unread(&interior_unread());
    assert!(
        !interior.enabled(),
        "+0x0C is 0: the scene tree skips the fog branch"
    );
    assert_eq!(interior.colour_bytes(), [50, 45, 34], "0x00222D32");
}

#[test]
fn the_f_rule_is_clamped_at_both_ends_and_truncated() {
    let (a, b) = non_linear_fog_coefficient(120.0, 200.0, 5750.0, 20000.0);
    // At the near plane F is the maximum, at the far plane the minimum. `B` is
    // one ulp above the EE's here (the EE FPU chops where this rounds to
    // nearest), and at both planes the byte is the same either way.
    assert_eq!(vertex_f(a, b, 5750.0), Some(200));
    assert_eq!(
        vertex_f(87.7193, 645_614.0, 5750.0),
        Some(200),
        "the EE's B"
    );
    assert_eq!(vertex_f(a, b, 20000.0), Some(120));
    // Mid depth, on the curve rather than on a linear ramp: A + B/z at 10000 is
    // 152.28, which a linear near/far ramp would put at 160.
    assert_eq!(vertex_f(a, b, 10000.0), Some(152));
    // Nearer than the near plane the curve runs above the maximum; MINIi.w
    // against 255.0 stops it, and it is reached well before the near clip.
    assert_eq!(vertex_f(a, b, 3000.0), Some(255));
    assert_eq!(vertex_f(a, b, 100.0), Some(255));
    // Far past the far plane it falls toward A and MAXx.w against 0.0 holds it.
    assert_eq!(vertex_f(a, b, 1.0e9), Some(87), "trunc(A) = 87");
    assert_eq!(vertex_f(-10.0, 0.0, 5000.0), Some(0), "clamped at zero");
    // A vertex the raster never sees is reported, not given a value.
    assert_eq!(vertex_f(a, b, 0.0), None);
    assert_eq!(vertex_f(a, b, -1.0), None);
    assert_eq!(vertex_f(a, b, f32::NAN), None);
}

#[test]
fn the_integer_blend_is_the_manual_form_and_f255_is_not_the_identity() {
    // Cv = (C*F + FOGCOL*(255-F)) >> 8.
    assert_eq!(blend_channel(255, 0, 255), 254, "(255*255)>>8");
    assert_eq!(blend_channel(0, 255, 0), 254, "the fog colour loses it too");
    assert_eq!(blend_channel(0, 0, 0), 0);
    assert_eq!(blend_channel(255, 255, 128), 254);
    // Map 312's own numbers: C = 200, FOGCOL = 148, F = 120.
    assert_eq!(
        u32::from(blend_channel(200, 148, 120)),
        (200u32 * 120 + 148 * 135) >> 8
    );
    assert_eq!(blend([200, 100, 40], [148, 188, 205], 120), [171, 146, 126]);
    // Every input is a byte, so the shift can never leave more than 255 and the
    // clamp is unreachable; assert that rather than trusting it.
    for colour in [0u8, 1, 127, 128, 254, 255] {
        for fog_colour in [0u8, 1, 127, 128, 254, 255] {
            for f in [0u8, 1, 127, 128, 254, 255] {
                let expected = (u32::from(colour) * u32::from(f)
                    + u32::from(fog_colour) * (255 - u32::from(f)))
                    >> 8;
                assert!(expected <= 255);
                assert_eq!(u32::from(blend_channel(colour, fog_colour, f)), expected);
            }
        }
    }
}

#[test]
fn the_day_channels_rewrite_the_colour_and_the_rates_in_setwldfogs_order() -> io::Result<()> {
    let record = FogRecord::from_unread(&outdoor_unread());
    // Savestate 8's sampled channels.
    let channels = FogDayChannels {
        frame: 114.13264,
        colour_control_frame: Some(114.13264),
        colour: ChannelValue::Vector([0.015686275, 0.06666667, 0.16078433]),
        near_rate: ChannelValue::Scalar(-0.24999999),
        far_rate: ChannelValue::Scalar(1.0),
    };
    let state = FogState::resolve(Some(record), channels)?;
    assert_eq!(state.source, FogSource::DayChannels);
    assert!(state.enabled());

    assert_eq!(state.colour_bytes(), [4, 17, 41]);
    assert_eq!(state.coefficients(), (110.17544, 196_491.25));
    assert!(state.notes.is_empty());

    // With no channel at all the authored record stands.
    let authored = FogState::resolve(Some(record), FogDayChannels::none(0.0))?;
    assert_eq!(authored.source, FogSource::AuthoredRecord);
    assert_eq!(authored.coefficients(), (87.7193, 645_614.06));

    // A refused channel is reported and leaves the parameter it would have
    // written exactly as the record left it.
    let refused = FogState::resolve(
        Some(record),
        FogDayChannels {
            frame: 0.0,
            colour_control_frame: Some(0.0),
            colour: ChannelValue::Absent,
            near_rate: ChannelValue::Refused("no control points".into()),
            far_rate: ChannelValue::Absent,
        },
    )?;
    assert_eq!(refused.camera.near_rate_554, 0.0);
    assert_eq!(refused.notes.len(), 1);
    assert!(refused.notes[0].starts_with("FogNear: "));
    Ok(())
}

#[test]
fn the_environment_colour_is_the_animation_then_the_channel_then_the_install() -> io::Result<()> {
    let interior = FogRecord::from_unread(&interior_unread());

    let install = FogState::resolve(Some(interior), FogDayChannels::none(34.3))?;
    assert_eq!(
        install.environment_source,
        fog::EnvironmentSource::MapInstall
    );
    assert_eq!(install.environment_colour, 0x0022_2D32);
    assert_eq!(
        install.clear_colour(),
        ([50, 45, 34], fog::CREATE_TREE_CLEAR_ALPHA)
    );

    assert_eq!(install.camera.colour_540, 0);

    // Map 312 at savestate 4's frame: the day channel supplies it.
    let outdoor = FogRecord::from_unread(&outdoor_unread());
    let channels = FogDayChannels {
        frame: 39.757_59,
        colour_control_frame: Some(39.757_59),
        colour: ChannelValue::Vector([148.0 / 255.0, 188.0 / 255.0, 205.0 / 255.0]),
        near_rate: ChannelValue::Scalar(0.0),
        far_rate: ChannelValue::Scalar(1.0),
    };
    let day = FogState::resolve(Some(outdoor), channels.clone())?;
    assert_eq!(day.environment_source, fog::EnvironmentSource::DayChannel);
    assert_eq!(
        day.clear_colour(),
        ([148, 188, 205], fog::CLEAR_ENVIRONMENT_ALPHA)
    );
    assert_eq!(
        day.camera.colour_540, day.environment_colour,
        "one call, two writes"
    );

    // Savestate 9's animation: it overwrites the same stack vector, so the
    // channel's colour never reaches the setter.
    let animated = FogState::resolve_with_anim(Some(outdoor), channels, Some([0.0; 3]))?;
    assert_eq!(
        animated.environment_source,
        fog::EnvironmentSource::ColourAnimation
    );
    assert_eq!(animated.environment_colour, 0);
    assert_eq!(animated.camera.colour_540, 0, "FOGCOL is black too");
    // The fog parameters are untouched by the colour override.
    assert_eq!(animated.coefficients(), day.coefficients());
    Ok(())
}
