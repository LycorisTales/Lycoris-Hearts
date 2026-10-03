use lycoris_assets::camera::{CameraFogRenderFields, non_linear_fog_coefficient};
use lycoris_render::fog::{
    self, ChannelValue, FogDayChannels, FogRecord, FogSource, FogState, blend, blend_channel,
    blend_channel_lerp, vertex_f,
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

#[test]
#[ignore = "requires original USA data in LYCORIS_GAME_PATH"]
fn original_usa_740_fog_direct_distance_and_colour_frames_remain_independent() -> io::Result<()> {
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs,
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH is required"))?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut files = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let bytes = files.read(&"946/4~0".parse().map_err(io::Error::other)?)?;
    let mut hash = lycoris_core::sha256::Sha256::new();
    hash.update(&bytes);
    assert_eq!(
        hash.finish_hex(),
        "871530319e96ec42de39b8481199ac3eccbe2ca99a8129085f06c26943fbd67a"
    );
    let first = fog::sample_fog_at_frames(
        Some(&bytes),
        65536,
        lycoris_formats::fas::Limits::default(),
        33.0,
        35.0,
    )?;
    let second = fog::sample_fog_at_frames(
        Some(&bytes),
        65536,
        lycoris_formats::fas::Limits::default(),
        33.0,
        0.0,
    )?;
    assert_eq!(first.frame.to_bits(), 33.0f32.to_bits());
    assert_eq!(
        first.colour_control_frame.map(f32::to_bits),
        Some(35.0f32.to_bits())
    );
    // USA SetWldFog interfaces5/6 use the colour/control phase too; only
    // interface3's distance uses f20. Compare with independent day samplers.
    let expected = fog::sample_fog_at_frames(
        Some(&bytes),
        65536,
        lycoris_formats::fas::Limits::default(),
        35.0,
        35.0,
    )?;
    assert_eq!(first.near_rate, expected.near_rate);
    assert_eq!(first.far_rate, expected.far_rate);
    assert!(matches!(first.near_rate, ChannelValue::Scalar(_)));
    assert!(matches!(first.far_rate, ChannelValue::Scalar(_)));
    assert!(matches!(first.colour, ChannelValue::Vector(_)));
    assert_ne!(first.colour, second.colour);
    // A reached unqualified colour domain is retained as Refused; it is not
    // wrapped into the old day clock. World admission rejects such a write.
    let negative = fog::sample_fog_at_frames(
        Some(&bytes),
        65536,
        lycoris_formats::fas::Limits::default(),
        33.0,
        -85.0,
    )?;
    assert!(matches!(negative.colour, ChannelValue::Refused(_)));
    let unavailable = fog::sample_fog_at_frames(
        Some(&bytes),
        65536,
        lycoris_formats::fas::Limits::default(),
        33.0,
        None,
    )?;
    assert_eq!(unavailable.colour_control_frame, None);
    assert!(matches!(unavailable.colour, ChannelValue::Refused(_)));
    assert!(matches!(unavailable.near_rate, ChannelValue::Refused(_)));
    assert!(matches!(unavailable.far_rate, ChannelValue::Refused(_)));
    Ok(())
}

#[test]
fn released_event_colour_yields_to_day_channel_but_holds_without_one() -> io::Result<()> {
    let record = FogRecord::from_unread(&outdoor_unread());
    let mut channels = FogDayChannels::none(59.5);
    channels.colour = ChannelValue::Vector([147.0 / 255.0, 188.0 / 255.0, 205.0 / 255.0]);
    let day = FogState::resolve(Some(record), channels)?;
    let mut black = day.clone();
    black.apply_event_colour(Some(0), true);
    assert_eq!(black.camera.colour_540, 0);
    let mut restored = day.clone();
    restored.apply_event_colour(Some(0), false);
    assert_eq!(restored.camera.colour_540, day.camera.colour_540);
    assert_eq!(restored.environment_colour, day.environment_colour);
    let mut no_day = FogState::resolve(Some(record), FogDayChannels::none(59.5))?;
    no_day.apply_event_colour(Some(0x123456), false);
    assert_eq!(no_day.camera.colour_540, 0x123456);
    assert_eq!(no_day.environment_colour, 0x123456);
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
        "+0x0C is 0: CreateTree skips the branch"
    );
    assert_eq!(interior.colour_bytes(), [50, 45, 34], "0x00222D32");
}

#[test]
fn a_disabled_record_leaves_the_camera_at_attach_data_reset() {
    let camera = FogRecord::from_unread(&interior_unread()).apply_to_camera();
    assert_eq!(camera.enabled_544, 0);
    assert!(!camera.coefficients_are_engine_state());

    assert_eq!(camera.near_rate_554, 0.0);
    assert_eq!(camera.far_rate_550, 1.0);

    assert_eq!(camera.colour_540, 0);
}

#[test]
fn get_non_linear_fog_coefficent_hits_max_at_z0_and_min_at_z1() {
    let (a, b) = non_linear_fog_coefficient(120.0, 200.0, 5750.0, 20000.0);
    // The live values in savestates 4, 7 and 9, to the last f32 digit.
    assert_eq!(a, 87.7193_f32, "A");
    assert_eq!(b, 645_614.06_f32, "B");
    assert!((a + b / 5750.0 - 200.0).abs() < 1e-3, "F(near) is max");
    assert!((a + b / 20000.0 - 120.0).abs() < 1e-3, "F(far) is min");
}

#[test]
fn the_rates_move_the_two_evaluation_depths_not_the_authored_pair() {
    let mut camera = FogRecord::from_unread(&outdoor_unread()).apply_to_camera();

    camera.set_fog_near_rate(-0.24999999);
    camera.set_fog_far_rate(1.0);
    assert_eq!(camera.near_55c, 5750.0, "the authored near is untouched");
    assert_eq!(camera.far_558, 20000.0, "the authored far is untouched");
    assert_eq!(camera.coefficient_a_548, 110.17544_f32);
    assert_eq!(camera.coefficient_b_54c, 196_491.25_f32);
}

#[test]
fn the_f_rule_is_clamped_at_both_ends_and_truncated() {
    let (a, b) = non_linear_fog_coefficient(120.0, 200.0, 5750.0, 20000.0);
    // At the near plane F is the maximum, at the far plane the minimum. `B` is
    // one ulp above the console's here (the EE FPU chops where this rounds to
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
fn pcsx2s_lerp_form_differs_from_the_manual_form_by_at_most_one_lsb() {
    let mut worst = 0u8;
    let mut differing = 0usize;
    for colour in 0..=255u8 {
        for fog_colour in [0u8, 1, 34, 45, 50, 128, 148, 188, 205, 254, 255] {
            for f in [0u8, 1, 87, 120, 152, 199, 200, 254, 255] {
                let manual = blend_channel(colour, fog_colour, f);
                let lerp = blend_channel_lerp(colour, fog_colour, f);
                let delta = manual.abs_diff(lerp);
                worst = worst.max(delta);
                if delta != 0 {
                    differing += 1;
                }
                if fog_colour == 0 {
                    assert_eq!(delta, 0, "the two forms agree when FOGCOL is black");
                }
            }
        }
    }
    assert_eq!(worst, 1, "measured, not asserted: the gap is one LSB");
    assert!(differing > 0, "and it is not always zero");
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
fn the_environment_colour_conversion_is_the_engines_three_branches() {
    assert_eq!(fog::environment_colour_bytes([-0.5, 0.0, 1.0]), [0, 0, 255]);
    assert_eq!(
        fog::environment_colour_bytes([2.0, 0.5, 0.999]),
        [255, 127, 254]
    );
    // 148/255 as f32, the value map 312's FogColor channel holds at its peak.
    assert_eq!(fog::environment_colour_bytes([148.0 / 255.0; 3]), [148; 3]);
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

#[test]
fn the_volume_fade_is_the_vertex_curve_over_255() -> io::Result<()> {
    let (a, b) = non_linear_fog_coefficient(120.0, 200.0, 5750.0, 20000.0);
    // At the authored depths the fade is exactly the vertex byte over 255.
    for z in [5750.0_f32, 10000.0, 20000.0] {
        let (Some(t), Some(byte)) = (fog::volume_fade(a, b, z), vertex_f(a, b, z)) else {
            return Err(io::Error::other(format!("{z} is a depth the raster draws")));
        };
        assert_eq!(
            (t * 255.0) as u8,
            byte,
            "the same curve, normalised: z = {z}"
        );
    }
    // The clamps are min.s against 1.0 then max.s against 0.0.
    assert_eq!(fog::volume_fade(a, b, 100.0), Some(1.0), "nearer than near");
    assert_eq!(fog::volume_fade(-10.0, 0.0, 5000.0), Some(0.0));
    // A depth the raster never produces is reported, not given a value.
    assert_eq!(fog::volume_fade(a, b, 0.0), None);
    assert_eq!(fog::volume_fade(a, b, -1.0), None);
    assert_eq!(fog::volume_fade(a, b, f32::NAN), None);

    // The composition: trunc(base*t + FOGCOL*(1-t)) per lane, alpha untouched.
    let base = [19u8, 51, 43];
    let fog_colour = [148u8, 188, 205];
    assert_eq!(fog::fade_volume_colour(base, fog_colour, 1.0), base);
    assert_eq!(
        fog::fade_volume_colour(base, fog_colour, 0.0),
        fog_colour,
        "fully faded, the volume *is* the fog colour"
    );
    // An exact half, where the truncation is visible: (19 + 148)/2 = 83.5 -> 83.
    assert_eq!(
        fog::fade_volume_colour(base, fog_colour, 0.5),
        [83, 119, 124]
    );
    // Against a float oracle over the whole byte range, at the fade the two
    // fog maps actually produce.
    for t in [0.0_f32, 0.25, 0.470_588_25, 0.5, 0.784_313_7, 1.0] {
        for value in 0..=255u8 {
            let lane = fog::fade_volume_colour([value; 3], [0, 128, 255], t);
            for (index, fog_lane) in [0u8, 128, 255].into_iter().enumerate() {
                let expected = (f32::from(value) * t + f32::from(fog_lane) * (1.0 - t)) as u8;
                assert_eq!(lane[index], expected);
            }
        }
    }
    Ok(())
}

#[test]
fn the_culling_threshold_is_the_sentinel_whenever_the_maximum_is_below_255() -> io::Result<()> {
    // Every fog-enabled shipped map in the corpus authors max = 200.
    let outdoor = FogRecord::from_unread(&outdoor_unread()).apply_to_camera();
    let culling = outdoor.culling_fields().prepare()?;
    assert!(
        culling.always(),
        "0xE0AD78EC: every accepted object is fogged"
    );
    assert_eq!(culling.threshold().map(f32::to_bits), Some(0xe0ad_78ec));

    // A camera whose maximum is the constructor's 255 keeps a finite threshold,
    // which is the per-object depth compare this pass reports instead of
    // guessing.
    let mut finite = CameraFogRenderFields::from_constructor().attach_data_reset();
    finite.set_fog_parameter(0, 0.0, 255.0, 1000.0, 9000.0);
    finite.enabled_544 = 1;
    let culling = finite.culling_fields().prepare()?;
    assert!(!culling.always());
    assert_eq!(culling.threshold(), Some(1000.0));

    // Fog off means no object is fogged at all, whatever its depth.
    let interior = FogRecord::from_unread(&interior_unread()).apply_to_camera();
    assert_eq!(interior.culling_fields().prepare()?.threshold(), None);
    Ok(())
}

// ---------------------------------------------------------------------------
// Real assets
// ---------------------------------------------------------------------------

fn game_path() -> Option<std::path::PathBuf> {
    let path = std::env::var_os("LYCORIS_GAME_PATH").map(std::path::PathBuf::from)?;
    path.exists().then_some(path)
}

struct LiveFog {
    enable: u8,
    colour: u32,
    a: f32,
    b: f32,
    near_rate: f32,
    far_rate: f32,

    clear: u32,

    cached: u32,
}

fn live_fog(stem: &str) -> io::Result<Option<LiveFog>> {
    let Some(memory) = super::common::reference_memory(stem)? else {
        return Ok(None);
    };
    let path = super::common::reference_path(
        std::path::Path::new("states")
            .join(stem)
            .join("camera.json"),
    )
    .ok_or_else(|| io::Error::other("reference root changed while reading a capture"))?;
    let text = std::fs::read_to_string(path)?;
    decode_live_fog(&memory, &text)
        .map(Some)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid fog reference capture"))
}

fn decode_live_fog(memory: &[u8], text: &str) -> Option<LiveFog> {
    // `camera.address` is the only "address" key inside the `camera` object.
    let at = text.find("\"camera\": {")? + "\"camera\": {".len();
    let marker = text[at..].find("\"address\": \"0x")? + at + "\"address\": \"0x".len();
    let base = usize::from_str_radix(text.get(marker..marker + 8)?, 16).ok()? & 0x01ff_ffff;
    let word = |at: usize| -> Option<u32> {
        Some(u32::from_le_bytes(
            memory.get(base + at..base + at + 4)?.try_into().ok()?,
        ))
    };

    let absolute = |address: usize| -> Option<u32> {
        let at = address & 0x01ff_ffff;
        Some(u32::from_le_bytes(memory.get(at..at + 4)?.try_into().ok()?))
    };
    let background = absolute(0x003b_2ce8)? as usize;
    let cdb = absolute(0x003b_0d38)? as usize;
    Some(LiveFog {
        enable: *memory.get(base + 0x544)?,
        colour: word(0x540)? & 0x00ff_ffff,
        a: f32::from_bits(word(0x548)?),
        b: f32::from_bits(word(0x54c)?),
        near_rate: f32::from_bits(word(0x554)?),
        far_rate: f32::from_bits(word(0x550)?),
        clear: absolute(cdb + 0x3e74)?,
        cached: absolute(background + 0x14b0)?,
    })
}

#[test]
fn the_environment_colour_reproduces_every_savestates_live_clear() -> io::Result<()> {
    use lycoris_formats::{
        datacenter::map_file,
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs::{Address, Vfs},
    };
    let Some(path) = game_path() else {
        println!("skipped: LYCORIS_GAME_PATH is not set or absent");
        return Ok(());
    };
    // (stem, map, day frame, the live +0x2C0 animation's sample if one is
    // attached). Only savestate 9 has one, and `lycoris-engine`'s
    // `fog_colour_anim` test reproduces its two keys and its `t` from the same
    // image; here it is the input, so the *clear* is what is being checked.
    let states: [(&str, u32, f64, Option<[f32; 3]>); 9] = [
        ("map-006-day", 6, 77.00984780662489, None),
        ("map-001-day", 1, 34.708353419186004, None),
        ("map-754-day", 754, 76.84594724881207, None),
        ("map-312-day", 312, 39.75759245231045, None),
        ("map-006-event", 6, 34.29515873562427, None),
        ("map-006-fade", 6, 34.29515873562427, None),
        ("map-312-wide", 312, 76.34184973486674, None),
        ("map-001-night", 1, 114.13263549342332, None),
        ("map-490-title", 490, 75.08298326561531, Some([0.0; 3])),
    ];
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let limit = DEFAULT_READ_LIMIT as usize;
    let mut checked = 0;
    for (stem, map, day_frame, anim) in states {
        let Some(live) = live_fog(stem)? else {
            return Ok(());
        };
        let Some(file) = map_file(source.as_ref(), map)? else {
            println!("skipped {stem}: map {map} is absent from this source");
            continue;
        };
        let mut vfs = Vfs::new(source.as_ref(), limit);
        let scene: Address = format!("{}/3~0", file.disk.0).parse()?;
        let bytes = vfs.read(&scene)?;
        let segments = lycoris_formats::chain::segments(&bytes, 65536)?;
        let seed = lycoris_render::ambient::seed_from_package(&segments, 65536, 65536)?;
        let slot_four: Address = format!("{}/4~0", file.disk.0).parse()?;
        let slot4 = vfs.read(&slot_four).ok();
        let channels = fog::sample_day_fog(
            slot4.as_deref(),
            65536,
            lycoris_formats::fas::Limits::default(),
            day_frame,
        )?;
        let state = FogState::resolve_with_anim(fog::record_from_seed(&seed), channels, anim)?;
        let ([r, g, b], alpha) = state.clear_colour();
        println!(
            "{stem}: clear ({r}, {g}, {b}) alpha {alpha} from {} against live CDB+0x3E74 \
             {:#010x}",
            state.environment_source.name(),
            live.clear
        );
        // The GS clears from the RGB; the alpha differs between the attach
        // install (127) and the per-tick setter (128) and is reported, not
        // compared, because a savestate only ever holds the last writer's.
        let expected = [
            (live.clear & 0xff) as u8,
            ((live.clear >> 8) & 0xff) as u8,
            ((live.clear >> 16) & 0xff) as u8,
        ];
        assert_eq!(
            [r, g, b],
            expected,
            "{stem}: the shared FogColor profile must reproduce the live clear word"
        );
        assert_eq!(
            live.cached & 0x00ff_ffff,
            live.clear & 0x00ff_ffff,
            "{stem}: CBackGround+0x14B0 and CDB+0x3E74 are the same write"
        );
        checked += 1;
    }
    assert!(checked > 0);
    Ok(())
}

/// The model, from the archive and the day frame alone, against the console's
/// own live camera fields. Nothing here reads a picture.
#[test]
fn the_resolved_fog_reproduces_each_savestates_live_camera_block() -> io::Result<()> {
    use lycoris_formats::{
        datacenter::map_file,
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs::{Address, Vfs},
    };
    let Some(path) = game_path() else {
        println!("skipped: LYCORIS_GAME_PATH is not set or absent");
        return Ok(());
    };

    let states: [(&str, u32, f64); 5] = [
        ("map-006-day", 6, 77.00984780662489),
        ("map-754-day", 754, 76.84595416773178),
        ("map-312-day", 312, 39.75759245231045),
        ("map-006-event", 6, 34.29515827906615),
        ("map-001-night", 1, 114.13263540159543),
    ];
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let limit = DEFAULT_READ_LIMIT as usize;
    let mut checked = 0;
    for (stem, map, day_frame) in states {
        let Some(live) = live_fog(stem)? else {
            return Ok(());
        };
        let Some(file) = map_file(source.as_ref(), map)? else {
            println!("skipped {stem}: map {map} is absent from this source");
            continue;
        };
        let mut vfs = Vfs::new(source.as_ref(), limit);
        let scene: Address = format!("{}/3~0", file.disk.0).parse()?;
        let bytes = vfs.read(&scene)?;
        let segments = lycoris_formats::chain::segments(&bytes, 65536)?;
        let seed = lycoris_render::ambient::seed_from_package(&segments, 65536, 65536)?;
        let slot_four: Address = format!("{}/4~0", file.disk.0).parse()?;
        let slot4 = vfs.read(&slot_four).ok();
        let channels = fog::sample_day_fog(
            slot4.as_deref(),
            65536,
            lycoris_formats::fas::Limits::default(),
            day_frame,
        )?;
        let state = FogState::resolve(fog::record_from_seed(&seed), channels)?;
        println!("{stem}: {}", state.summary());

        assert_eq!(
            u8::from(state.enabled()),
            live.enable,
            "{stem}: CCamera+0x544"
        );
        if !state.enabled() {
            checked += 1;
            continue;
        }
        // The R5900 FPU chops where a host f32 rounds to nearest, so a
        // coefficient may land one ulp apart. Measured, not tolerated blindly:
        // the assertion is one ulp, not a relative epsilon.
        let ulps = |modelled: f32, live: f32| -> i64 {
            i64::from(modelled.to_bits()) - i64::from(live.to_bits())
        };
        assert!(
            ulps(state.coefficients().0, live.a).abs() <= 1,
            "{stem}: CCamera+0x548 modelled {} against live {}",
            state.coefficients().0,
            live.a
        );
        assert!(
            ulps(state.coefficients().1, live.b).abs() <= 1,
            "{stem}: CCamera+0x54C modelled {} against live {}",
            state.coefficients().1,
            live.b
        );
        // The two rates come from `FogNear`/`FogFar`'s own hermite evaluation,
        // which is the same one-ulp class: state 4's live far rate is
        // 0.9999999 where this sampler produces 1.0.
        assert!(
            ulps(state.camera.near_rate_554, live.near_rate).abs() <= 2,
            "{stem}: +0x554 modelled {} against live {}",
            state.camera.near_rate_554,
            live.near_rate
        );
        assert!(
            ulps(state.camera.far_rate_550, live.far_rate).abs() <= 2,
            "{stem}: +0x550 modelled {} against live {}",
            state.camera.far_rate_550,
            live.far_rate
        );
        // FogColor uses the shared per-operation captured-profile evaluator.
        // The old host sampler was one byte high on states 7 and 8.
        let modelled = state.colour_bytes();
        let expected = [
            (live.colour & 0xff) as u8,
            ((live.colour >> 8) & 0xff) as u8,
            ((live.colour >> 16) & 0xff) as u8,
        ];
        assert_eq!(modelled, expected, "{stem}: live CCamera+0x540");
        checked += 1;
    }
    assert!(checked > 0);
    Ok(())
}

/// Which packages carry `PRIM.FGE`, from the archives themselves.
#[test]
fn only_the_maps_whose_record_enables_fog_turn_it_on() -> io::Result<()> {
    use lycoris_formats::{
        datacenter::map_file,
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs::{Address, Vfs},
    };
    let Some(path) = game_path() else {
        println!("skipped: LYCORIS_GAME_PATH is not set or absent");
        return Ok(());
    };
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let limit = DEFAULT_READ_LIMIT as usize;
    for (map, expected) in [
        (1u32, Some(true)),
        (6, Some(false)),
        (312, Some(true)),
        (754, Some(false)),
    ] {
        let Some(file) = map_file(source.as_ref(), map)? else {
            println!("skipped map {map}: absent from this source");
            continue;
        };
        let mut vfs = Vfs::new(source.as_ref(), limit);
        let scene: Address = format!("{}/3~0", file.disk.0).parse()?;
        let bytes = vfs.read(&scene)?;
        let segments = lycoris_formats::chain::segments(&bytes, 65536)?;
        assert_eq!(
            fog::package_enables_fog(&segments, 65536, 65536)?,
            expected,
            "map {map}"
        );
    }
    Ok(())
}
