use lycoris_engine::{commands::DecodedCommand, script_sprites};
use std::io;

#[test]
fn session_dispatch_publishes_and_replays_the_sprite_animation() -> io::Result<()> {
    use lycoris_engine::session::PlaybackSession;
    let mut words = vec![0, 0];
    for command in [white_sprite(), alpha_move(128.0)] {
        words.push(command.header);
        words.extend(command.operands);
    }
    words.extend(super::common::command(0x03, 0, &[1, 1000.0f32.to_bits()]));
    words.extend(super::common::command(0x00, 0, &[]));
    let start = || {
        PlaybackSession::start(
            super::common::prepared(super::common::evd(&words)),
            Box::new(super::common::FactsAssets::default()),
            super::common::session_options(),
        )
    };
    let mut session = start()?;
    session.record_inputs(true);
    let mut expected = String::new();
    // Creation follows the primitive pass. The first scheduled sample is
    // time zero on update 2, then time 60 on update 62.
    for tick in 1..=62 {
        expected = session.run()?.digest;
        if tick <= 2 {
            assert_eq!(
                session.world().script_sprites.sprite(0, 1).unwrap().corners,
                [0x00ff_ffff; 4]
            );
        }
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
            .peek(lycoris_core::Tick(62))
            .ok_or_else(|| io::Error::other("sprite snapshot missing"))?
            .script_sprites
            .len(),
        1
    );
    session.advance(80)?;
    let (session, digest) =
        super::common::replay_to(start()?, &super::common::recorded(&mut session)?, 62)?;
    assert_eq!(digest, expected);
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
fn first_primitive_pass_samples_zero_then_the_linear_move_reaches_gs_unity() -> io::Result<()> {
    let mut state = script_sprites::State::default();
    state.command(&white_sprite())?;
    state.command(&alpha_move(128.0))?;

    // The first primitive pass after the command samples time zero.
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
