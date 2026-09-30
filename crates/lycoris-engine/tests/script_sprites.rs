use lycoris_engine::{commands::DecodedCommand, script_sprites};
use std::io;

#[test]
fn session_dispatch_publishes_and_seeks_the_sprite_animation() -> io::Result<()> {
    use lycoris_engine::session::PlaybackSession;
    let mut words = vec![0, 0];
    for command in [white_sprite(), alpha_move(128.0)] {
        words.push(command.header);
        words.extend(command.operands);
    }
    words.extend(super::common::command(0x03, 0, &[1, 1000.0f32.to_bits()]));
    words.extend(super::common::command(0x00, 0, &[]));
    let mut session = PlaybackSession::start(
        super::common::prepared(super::common::evd(&words)),
        Box::new(super::common::FactsAssets::default()),
        super::common::session_options(),
    )?;
    let mut expected = String::new();
    for _ in 0..61 {
        expected = session.run()?.digest;
    }
    assert_eq!(
        session
            .world()
            .script_sprites
            .sprite(0, 1)
            .ok_or_else(|| io::Error::other("script sprite missing"))?
            .corners,
        [0x40ff_ffff; 4]
    );
    assert_eq!(
        session
            .history()
            .peek(lycoris_core::Tick(61))
            .ok_or_else(|| io::Error::other("sprite snapshot missing"))?
            .script_sprites
            .len(),
        1
    );
    session.advance(80)?;
    let replay = session.seek(lycoris_core::Tick(61), |_| false)?;
    assert_eq!(replay.digest, expected);
    assert_eq!(
        session
            .world()
            .script_sprites
            .sprite(0, 1)
            .ok_or_else(|| io::Error::other("restored sprite missing"))?
            .corners,
        [0x40ff_ffff; 4]
    );
    Ok(())
}

fn command(opcode: u8, argument: u8, operands: &[u32]) -> DecodedCommand {
    DecodedCommand {
        offset: 0,
        header: u32::from(opcode)
            | (u32::try_from(operands.len()).unwrap_or(u32::MAX) << 8)
            | (u32::from(argument) << 16)
            | 0x8000_0000,
        opcode,
        argument,
        operand_count: operands.len() as u8,
        keep_going: true,
        operands: operands.to_vec(),
    }
}

fn white_sprite() -> DecodedCommand {
    command(
        0x62,
        0,
        &[
            0x0100_0fe7,
            0x4000_0000,
            1000,
            0xff2b_fec0,
            0,
            0x01ac_0280,
            0x00ff_ffff,
            1.0f32.to_bits(),
            1.0f32.to_bits(),
            0,
            0,
        ],
    )
}

fn alpha_move(delta: f32) -> DecodedCommand {
    command(
        0x6a,
        0x10,
        &[0x4003_0001, 120.0f32.to_bits(), delta.to_bits(), 1],
    )
}

#[test]
fn command_62_consumes_the_unconditional_tail_and_reproduces_660_3() -> io::Result<()> {
    let mut state = script_sprites::State::default();
    let result = state.command(&white_sprite())?;
    assert!(result.executed);
    assert!(result.diagnostics.is_empty());
    let sprite = state
        .sprite(0, 1)
        .ok_or_else(|| io::Error::other("group 0 slot 1 is absent"))?;
    assert_eq!(sprite.attribute, 0x4000_0000);
    assert_eq!(sprite.depth, 1000);
    assert_eq!(sprite.position, [-320, -213]);
    assert_eq!(sprite.origin, [0, 0]);
    assert_eq!(sprite.size, [640, 428]);
    assert_eq!(sprite.corners, [0x00ff_ffff; 4]);
    assert_eq!(sprite.scale, [1.0, 1.0]);
    assert_eq!(sprite.rotation, 0.0);
    assert_eq!(sprite.alpha, [0x44, 0x80]);
    assert_eq!(state.published().len(), 1);

    let mut missing_tail = white_sprite();
    missing_tail.operands.pop();
    assert!(state.command(&missing_tail).is_err());
    Ok(())
}

#[test]
fn the_command_frame_publishes_alpha_zero_then_the_linear_move_reaches_gs_unity() -> io::Result<()>
{
    let mut state = script_sprites::State::default();
    state.command(&white_sprite())?;
    state.command(&alpha_move(128.0))?;

    // The global primitive manager samples time zero in the command frame.
    state.run(1.0)?;
    assert_eq!(
        state.sprite(0, 1).map(|sprite| sprite.corners[0]),
        Some(0x00ff_ffff)
    );
    assert_eq!(state.active_moves(), 1);

    for _ in 0..120 {
        state.run(1.0)?;
    }
    assert_eq!(
        state.sprite(0, 1).map(|sprite| sprite.corners[0]),
        Some(0x80ff_ffff)
    );
    assert_eq!(state.active_moves(), 0);

    state.run(1.0)?;
    assert_eq!(
        state.sprite(0, 1).map(|sprite| sprite.corners[0]),
        Some(0x80ff_ffff)
    );
    Ok(())
}

#[test]
fn the_second_660_move_fades_the_same_persistent_sprite_back_to_zero() -> io::Result<()> {
    let mut state = script_sprites::State::default();
    state.command(&white_sprite())?;
    state.command(&alpha_move(128.0))?;
    for _ in 0..=120 {
        state.run(1.0)?;
    }
    state.command(&alpha_move(-128.0))?;
    for _ in 0..=120 {
        state.run(1.0)?;
    }
    assert_eq!(
        state.sprite(0, 1).map(|sprite| sprite.corners[0]),
        Some(0x00ff_ffff)
    );
    Ok(())
}

#[test]
fn command_63_hides_the_range_and_optionally_deletes_its_moves() -> io::Result<()> {
    let mut state = script_sprites::State::default();
    state.command(&white_sprite())?;
    state.command(&alpha_move(128.0))?;
    state.command(&command(0x63, 0x40, &[0x0001_0001]))?;
    assert!(!state.sprite(0, 1).is_some_and(|sprite| sprite.visible()));
    assert_eq!(state.active_moves(), 0);
    assert!(state.published().is_empty());
    Ok(())
}

#[test]
fn command_66_changes_a_whole_groups_published_priority() -> io::Result<()> {
    let mut state = script_sprites::State::default();
    state.command(&white_sprite())?;
    state.command(&command(0x66, 0, &[1000]))?;
    assert_eq!(state.group_priority(0), Some(1000));
    assert_eq!(
        state
            .published()
            .first()
            .map(|sprite| sprite.group_priority),
        Some(1000)
    );
    Ok(())
}

#[test]
fn texture_and_untranscribed_controller_forms_are_retained_or_diagnosed() -> io::Result<()> {
    let mut state = script_sprites::State::default();
    let textured = command(
        0x62,
        0,
        &[
            0x0100_00cf,
            0x5000_0000,
            2,
            0xff10_fec0,
            0x0000_0005,
            0x01e0_0280,
            0x8080_8080,
            0,
        ],
    );
    let result = state.command(&textured)?;
    assert!(result.diagnostics.is_empty());
    assert_eq!(
        state
            .published()
            .first()
            .map(|sprite| sprite.render_support),
        Some(script_sprites::RenderSupport::Textured)
    );

    let hermite = command(
        0x6a,
        0x10,
        &[0x5003_0000, 10.0f32.to_bits(), 128.0f32.to_bits(), 1],
    );
    let result = state.command(&hermite)?;
    assert_eq!(result.diagnostics.len(), 1);
    assert_eq!(
        result.diagnostics[0].code(),
        "script-sprite.move-unsupported"
    );
    Ok(())
}

#[test]
fn kinds_six_through_ten_address_uv_colour_position_scale_and_rotation() -> io::Result<()> {
    let mut state = script_sprites::State::default();
    state.command(&white_sprite())?;
    let cases: [(u8, u32, f32); 5] = [
        (0x00, 0x4001_0001, 4.0),
        (0x10, 0x4002_0001, 20.0),
        (0x20, 0x4001_0001, 8.0),
        (0x30, 0x4001_0001, 0.5),
        (0x40, 0x4000_0001, 1.0),
    ];
    for (argument, first, delta) in cases {
        state.command(&command(
            0x6a,
            argument,
            &[first, 1.0f32.to_bits(), delta.to_bits(), 1],
        ))?;
    }
    state.run(1.0)?;
    state.run(1.0)?;
    let sprite = state
        .sprite(0, 1)
        .ok_or_else(|| io::Error::other("group 0 slot 1 is absent"))?;
    assert_eq!(sprite.source_uv[1], 4);
    assert_eq!((sprite.corners[0] >> 16) & 0xff, 255);
    // Run adds 0.5 to the current value before truncation, including a
    // negative coordinate: -213 + 8 becomes trunc(-204.5) = -204.
    assert_eq!(sprite.position[1], -204);
    assert_eq!(sprite.scale[1], 1.5);
    assert_eq!(sprite.rotation, 1.0);
    Ok(())
}

#[test]
fn negative_integer_moves_quantize_a_biased_current_against_an_unbiased_origin() -> io::Result<()> {
    let mut state = script_sprites::State::default();
    state.command(&white_sprite())?;
    state.command(&command(
        0x6a,
        0x20,
        &[0x4001_0001, 1.0f32.to_bits(), 8.0f32.to_bits(), 2],
    ))?;
    state.run(1.0)?;
    state.run(1.0)?;
    // current trunc(-205 + 0.5) = -204; origin trunc(-213) = -213;
    // (-204 - -213) / 2 truncates to 4, hence -213 + 8 = -205.
    assert_eq!(
        state.sprite(0, 1).map(|sprite| sprite.position[1]),
        Some(-205)
    );
    Ok(())
}

#[test]
fn clone_digest_and_retained_bytes_include_in_flight_move_state() -> io::Result<()> {
    let mut state = script_sprites::State::default();
    assert!(state.is_pristine());
    state.command(&white_sprite())?;
    assert!(!state.is_pristine());
    state.command(&alpha_move(128.0))?;
    let clone = state.clone();
    assert_eq!(clone, state);
    let mut a = Vec::new();
    let mut b = Vec::new();
    state.fold_digest(|word| a.push(word));
    clone.fold_digest(|word| b.push(word));
    assert_eq!(a, b);
    let mut published = Vec::new();
    if let Some(sprite) = state.published().first() {
        sprite.fold_digest(|word| published.push(word));
    }
    assert!(!published.is_empty());
    assert_eq!(published[0..5], [0, 1, 100, 1000, 0]);
    assert!(state.retained_bytes() >= std::mem::size_of::<script_sprites::State>());
    state.run(1.0)?;
    let mut advanced = Vec::new();
    state.fold_digest(|word| advanced.push(word));
    assert_ne!(advanced, a);
    Ok(())
}

#[test]
fn zero_duration_move_samples_endpoint_once_and_can_reverse_it() -> io::Result<()> {
    let mut state = script_sprites::State::default();
    state.command(&white_sprite())?;
    for (delta, expected) in [(128.0, 0x80ff_ffff), (-128.0, 0x00ff_ffff)] {
        let mut movement = alpha_move(delta);
        movement.operands[1] = 0;
        assert!(state.command(&movement)?.diagnostics.is_empty());
        assert_eq!(state.active_moves(), 1);
        state.run(1.0)?;
        assert_eq!(state.sprite(0, 1).unwrap().corners, [expected; 4]);
        assert_eq!(state.active_moves(), 0);
        state.run(1.0)?;
        assert_eq!(state.sprite(0, 1).unwrap().corners, [expected; 4]);
    }
    Ok(())
}
