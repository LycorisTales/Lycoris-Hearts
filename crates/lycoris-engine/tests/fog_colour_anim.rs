use lycoris_core::GameBuild;
use lycoris_engine::camera_runtime::{
    AUTO_RATE_END_MARGIN, CLEAR_ENVIRONMENT_ALPHA, CREATE_TREE_CLEAR_ALPHA, CameraRequest,
    CameraSystem, FOG_ANIM_KEEP_RUNNING, FogColourAnim, SCRIPT_COLOUR_SCALE, SYNC_COUNT,
    decode_camera_command, environment_colour_word, script_colour,
};
use lycoris_engine::checkpoint::WorldState;
use lycoris_engine::commands::DecodedCommand;
use lycoris_engine::world::{EventAssets, PlaybackPolicy, World};
use std::io;

fn other(message: impl ToString) -> io::Error {
    io::Error::other(message.to_string())
}

#[test]
fn the_rate_law_is_duration_plus_a_tenth_advanced_by_gfsynccount() -> io::Result<()> {
    assert_eq!(AUTO_RATE_END_MARGIN, 0.1_f32);
    let from = [1.0, 0.0, 0.0];
    let to = [0.0, 0.0, 1.0];
    let mut anim = FogColourAnim::set_param(0, 4.0, from, to)?;
    assert_eq!(anim.rate().end(), 4.1_f32, "end is duration + 0.1");
    assert_eq!(anim.rate().time(), 0.0, "t starts at zero");

    assert_eq!(anim.run(SYNC_COUNT), [0.75, 0.0, 0.25]);
    assert_eq!(anim.rate().time(), 1.0);
    for _ in 0..3 {
        anim.run(SYNC_COUNT);
    }
    assert_eq!(anim.rate().time(), 4.0, "t = 4 after four ticks");
    assert_eq!(
        anim.rate().value(),
        to,
        "the destination is reached at t = N"
    );
    assert!(!anim.finished(), "4.0 < 4.1, so one more tick is live");
    // t = 5 is past `end`; the loop bit is clear, so `Run` returns zero — and
    // the tail still samples, which holds the destination colour.
    assert_eq!(anim.run(SYNC_COUNT), to);
    assert!(anim.finished());
    assert_eq!(anim.run(SYNC_COUNT), to, "a finished slot is not released");
    assert_eq!(anim.rate().time(), 5.0, "and t stops advancing");
    Ok(())
}

/// `gfSyncCount` is a multiplier, not a tick count: savestate 9 froze at 2.0.
#[test]
fn the_sync_count_scales_the_step() -> io::Result<()> {
    let mut fast = FogColourAnim::set_param(0, 8.0, [1.0; 3], [0.0; 3])?;
    let mut slow = FogColourAnim::set_param(0, 8.0, [1.0; 3], [0.0; 3])?;
    for _ in 0..2 {
        fast.run(2.0);
    }
    for _ in 0..4 {
        slow.run(1.0);
    }
    assert_eq!(fast.rate().time(), slow.rate().time());
    assert_eq!(fast.rate().value(), slow.rate().value());
    Ok(())
}

#[test]
fn the_duration_sign_selects_arm_install_or_release() -> io::Result<()> {
    let mut system = CameraSystem::new();
    system.set_environment_colour(0x0022_2D32);

    system.play_fog_colour_anim(0, 30.0, None, [0.0; 3], 0x0022_2D32)?;
    assert_eq!(system.environment_colour(), Some(0x0022_2D32));
    let Some(armed) = system.fog_colour_anim() else {
        return Err(other("a positive duration armed nothing"));
    };

    let Some(first) = armed.rate().controller().points().first() else {
        return Err(other("the borrowed controller has no key 0"));
    };
    assert_eq!(environment_colour_word(first.value), 0x0022_2D32);

    system.play_fog_colour_anim(FOG_ANIM_KEEP_RUNNING, 5.0, Some([1.0; 3]), [1.0; 3], 0)?;
    let Some(kept) = system.fog_colour_anim() else {
        return Err(other("the keep-running bit released the animation"));
    };
    assert_eq!(kept.rate().end(), 30.1_f32, "the running animation stands");

    system.play_fog_colour_anim(0, 0.0, None, [1.0, 0.0, 0.0], 0)?;
    assert_eq!(system.environment_colour(), Some(0x0000_00ff));
    let Some(instant) = system.fog_colour_anim() else {
        return Err(other("a zero duration armed nothing"));
    };
    assert_eq!(instant.rate().end(), 1.1_f32);

    system.play_fog_colour_anim(0, -1.0, None, [0.0, 1.0, 0.0], 0)?;
    assert!(system.fog_colour_anim().is_none());
    assert_eq!(system.environment_colour(), Some(0x0000_00ff));
    Ok(())
}

#[test]
fn the_animation_overwrites_the_day_channel_and_absence_installs_nothing() -> io::Result<()> {
    let mut system = CameraSystem::new();
    system.set_environment_colour(0x0022_2D32);
    assert_eq!(
        system.set_wld_fog_colour(None, SYNC_COUNT),
        None,
        "no channel and no animation: SetClearEnviromentColor is never reached"
    );
    assert_eq!(system.environment_colour(), Some(0x0022_2D32));
    let day = [148.0 / 255.0, 188.0 / 255.0, 205.0 / 255.0];
    assert_eq!(
        system.set_wld_fog_colour(Some(day), SYNC_COUNT),
        Some(0x00cd_bc94)
    );
    system.play_fog_colour_anim(0, 2.0, Some([1.0; 3]), [0.0; 3], 0x00cd_bc94)?;

    assert_eq!(
        system.set_wld_fog_colour(Some(day), SYNC_COUNT),
        Some(0x007f_7f7f)
    );
    Ok(())
}

struct MapFogAssets {
    colour: Option<[f32; 3]>,
    // This synthetic FogColor controller receives the native direct frame;
    // no clock reconstruction, wrap or source archive supplies its colour.
    calls: Vec<(u32, u32)>,
}

impl EventAssets for MapFogAssets {
    fn sample_map_fog_colour_at_frame(
        &mut self,
        map: u32,
        frame: f32,
    ) -> io::Result<Option<[f32; 3]>> {
        self.calls.push((map, frame.to_bits()));
        Ok(self.colour)
    }
}

#[test]
fn world_camera_keeps_the_day_colour_for_implicit_animation_starts() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.displayed = Some(312);
    world.map.world_clock.counters[0] = 17_325_120;
    let day = [148.0 / 255.0, 188.0 / 255.0, 205.0 / 255.0];
    let mut assets = MapFogAssets {
        colour: Some(day),
        calls: Vec::new(),
    };

    world.run_camera(&mut assets, SYNC_COUNT)?;
    let expected_frame = world.map.background_phase()?;
    assert_eq!(assets.calls, [(312, expected_frame.to_bits())]);
    assert_eq!(
        world.camera_system.system.environment_colour(),
        Some(0x00cd_bc94)
    );
    assert_eq!(world.map.environment_colour, Some(0x00cd_bc94));

    let checkpoint = WorldState::capture(&world);
    assets.colour = Some([1.0, 0.0, 0.0]);
    world.run_camera(&mut assets, SYNC_COUNT)?;
    assert_eq!(
        world.camera_system.system.environment_colour(),
        Some(0x0000_00ff)
    );
    checkpoint.restore(&mut world)?;
    assert_eq!(world.map.environment_colour, Some(0x00cd_bc94));
    assert_eq!(
        world.camera_system.system.environment_colour(),
        Some(0x00cd_bc94),
        "checkpoint restore keeps the implicit-start source with its published map word"
    );
    assets.colour = Some(day);

    let current = world
        .camera_system
        .system
        .environment_colour()
        .ok_or_else(|| other("the map day colour was not installed"))?;
    world
        .camera_system
        .system
        .play_fog_colour_anim(0, 2.0, None, [0.0; 3], current)?;
    let start = world
        .camera_system
        .system
        .fog_colour_anim()
        .and_then(|anim| anim.rate().controller().points().first())
        .map(|point| environment_colour_word(point.value));
    assert_eq!(start, Some(0x00cd_bc94));

    world.run_camera(&mut assets, SYNC_COUNT)?;
    assert_eq!(
        world.camera_system.system.environment_colour(),
        Some(0x0066_5e4a),
        "the event animation overwrites the sampled day vector at t=1/2"
    );
    world
        .camera_system
        .system
        .play_fog_colour_anim(0, -1.0, None, [0.0; 3], 0)?;
    world.run_camera(&mut assets, SYNC_COUNT)?;
    assert_eq!(
        world.camera_system.system.environment_colour(),
        Some(0x00cd_bc94),
        "release yields to a present map day writer"
    );

    assets.colour = None;
    world
        .camera_system
        .system
        .play_fog_colour_anim(0, 0.0, Some([0.0; 3]), [1.0, 0.0, 0.0], 0)?;
    world
        .camera_system
        .system
        .play_fog_colour_anim(0, -1.0, None, [0.0; 3], 0)?;
    world.run_camera(&mut assets, SYNC_COUNT)?;
    assert_eq!(
        world.camera_system.system.environment_colour(),
        Some(0x0000_00ff),
        "without a day writer SetWldFog makes no call and retains the last word"
    );
    Ok(())
}

#[test]
fn the_colour_composition_is_exact_in_both_directions() {
    assert_eq!(SCRIPT_COLOUR_SCALE, 1.0_f32 / 255.0);
    assert_eq!(CLEAR_ENVIRONMENT_ALPHA, 128);
    assert_eq!(CREATE_TREE_CLEAR_ALPHA, 127);
    for word in [
        0x0000_0000u32,
        0x0022_2D32,
        0x00cd_bc94,
        0x0028_1003,
        0x00ff_ffff,
    ] {
        assert_eq!(
            environment_colour_word(script_colour(word)),
            word,
            "byte -> float -> byte is the identity for {word:#08x}"
        );
    }
    // Every byte survives the round trip: (int)(255.0 * (b / 255.0)) == b.
    for byte in 0..=255u32 {
        let word = byte | (byte << 8) | (byte << 16);
        assert_eq!(environment_colour_word(script_colour(word)), word);
    }

    assert_eq!(environment_colour_word([-1.0, 2.0, f32::NAN]), 0x0000_ff00);
}

#[test]
fn command_fifty_nine_mode_fourteen_decodes_the_fog_colour_animation() -> io::Result<()> {
    let command = |argument: u8, operands: Vec<u32>| DecodedCommand {
        offset: 0,
        header: 0,
        opcode: 0x59,
        argument,
        operand_count: u8::try_from(operands.len()).unwrap_or(0),
        keep_going: false,
        operands,
    };
    // mode 14, `arg & 8` set, `(arg >> 1) & 1` set.
    let with_start = command(
        (14 << 4) | 8 | 2,
        vec![0x0022_2D32, 0x0000_0000, 30.0_f32.to_bits()],
    );
    let mut diagnostics = Vec::new();
    let requests = decode_camera_command(&with_start, &mut diagnostics)?;
    assert_eq!(
        requests,
        vec![CameraRequest::PlayFogColourAnim {
            flags: 1,
            duration: 30.0,
            from: Some(script_colour(0x0022_2D32)),
            to: [0.0; 3],
        }]
    );
    assert!(diagnostics.is_empty());
    // Without bit 3 there is no start colour and the duration moves up a word.
    let without_start = command(14 << 4, vec![0x0000_0000, 30.0_f32.to_bits()]);
    let requests = decode_camera_command(&without_start, &mut diagnostics)?;
    assert_eq!(
        requests,
        vec![CameraRequest::PlayFogColourAnim {
            flags: 0,
            duration: 30.0,
            from: None,
            to: [0.0; 3],
        }]
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// The one savestate whose animation is live
// ---------------------------------------------------------------------------

#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
fn savestate_nine_reproduces_its_live_fog_colour_animation() -> io::Result<()> {
    let memory = crate::common::references::read("fog-animation/eeMemory.bin")?;
    let word = |address: usize| -> io::Result<u32> {
        let at = address & 0x01ff_ffff;
        memory
            .get(at..at + 4)
            .and_then(|slice| <[u8; 4]>::try_from(slice).ok())
            .map(u32::from_le_bytes)
            .ok_or_else(|| other(format!("{address:#010x} is outside the EE image")))
    };
    let background = word(0x003b_2ce8)? as usize;
    let system = word(background + 0x1514)? as usize;
    let object = word(system + 0x02c0)? as usize;
    assert_ne!(object, 0, "this savestate has a live +0x2C0");
    let controller = word(object + 0x04)? as usize;
    assert_ne!(controller, 0);
    let time = f32::from_bits(word(object + 0x08)?);
    let speed = f32::from_bits(word(object + 0x0c)?);
    let end = f32::from_bits(word(object + 0x10)?);
    assert_eq!(speed, 1.0);
    assert_eq!(time, 32.0);
    assert_eq!(end, 30.099_998_f32, "duration 30 plus 0.1");
    // The margin is the engine's, not this test's — and the sum lands **one
    // ulp** apart, the same R5900-chops-where-a-host-rounds difference
    // `fog.md` already measures on the coefficients. Asserted as one ulp, not
    // as a relative epsilon.
    let ulps = |left: f32, right: f32| i64::from(left.to_bits()) - i64::from(right.to_bits());
    assert_eq!(
        ulps(30.0_f32 + AUTO_RATE_END_MARGIN, end),
        1,
        "host {} against console {end}",
        30.0_f32 + AUTO_RATE_END_MARGIN
    );
    let interpolator = controller + 0x40;
    let key = |index: usize| -> io::Result<([f32; 3], f32)> {
        Ok((
            [
                f32::from_bits(word(interpolator + 0x20 + 0x10 * index)?),
                f32::from_bits(word(interpolator + 0x24 + 0x10 * index)?),
                f32::from_bits(word(interpolator + 0x28 + 0x10 * index)?),
            ],
            f32::from_bits(word(interpolator + 0x40 + 4 * index)?),
        ))
    };
    let (from, from_frame) = key(0)?;
    let (to, to_frame) = key(1)?;
    assert_eq!(from_frame, 0.0);
    assert_eq!(to_frame, 30.0);
    assert_eq!(
        environment_colour_word(from),
        0x00cd_bc93,
        "(147, 188, 205)"
    );
    assert_eq!(to, [0.0; 3], "the fade ends at black");
    // Rebuild the animation from the script's own operands and run it to the
    // console's `t`, then compare the sample — never `+0x540` itself.
    let mut anim = FogColourAnim::set_param(word(object)?, to_frame, from, to)?;
    assert_eq!(ulps(anim.rate().end(), end), 1, "the same one ulp");
    let mut sample = [0.0f32; 3];
    while anim.rate().time() < time {
        sample = anim.run(2.0);
    }
    assert_eq!(anim.rate().time(), time, "gfSyncCount is 2.0 in this state");
    assert_eq!(sample, to);
    let installed = environment_colour_word(sample);
    let camera = word(0x00a3_8770 + 0x540)? & 0x00ff_ffff;
    assert_eq!(installed, camera, "camera+0x540");
    let cdb = word(word(0x003b_0d38)? as usize + 0x3e74)?;
    assert_eq!(installed, cdb & 0x00ff_ffff, "CDB+0x3E74's RGB");
    assert_eq!(
        (cdb >> 24) as u8,
        CLEAR_ENVIRONMENT_ALPHA,
        "the clear alpha SetClearEnviromentColor(unsigned int) hands it"
    );
    assert_eq!(word(background + 0x14b0)?, installed, "background+0x14B0");
    Ok(())
}
