//! P02 state survives seeks and rolls back at the strict Run boundary.
use crate::common::{self, command, evd};
use lycoris_core::Tick;
use lycoris_engine::{
    session::PlaybackSession,
    world::{NoAssets, PlaybackPolicy},
};
use std::io;

#[test]
fn strict_query_failure_rolls_back_earlier_system_store() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend([common::header(0x14, 3, 0, true), 0xf30, 11, 1]);
    // The BIOS progressive-mode getter is explicitly unowned.
    words.extend(command(0x14, 0, &[0x310, 7, 1]));
    words.extend(command(0x00, 0, &[]));
    let mut options = common::session_options();
    options.policy = PlaybackPolicy::default();
    let mut session =
        PlaybackSession::start(common::prepared(evd(&words)), Box::new(NoAssets), options)?;
    let before_rng = session.interpreter().random.state();
    let error = session
        .run()
        .expect_err("unowned BIOS query must stop Strict");
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert_eq!(session.accuracy_stop().unwrap().finding, "SC15");
    assert_eq!(session.tick(), Tick(0));
    assert_eq!(session.world().system_parameters.read_11(), 0);
    assert_eq!(session.interpreter().values.global[7], 0);
    assert_eq!(session.interpreter().random.state(), before_rng);
    Ok(())
}

#[test]
fn authored_system_flag_survives_a_restore_during_native_wait() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend([common::header(0x14, 3, 0, true), 0xf30, 11, 1]);
    // Type1 time wait uses its owned countdown, no asset manager involved.
    words.extend(command(0x03, 0, &[1, 150f32.to_bits()]));
    words.extend(command(0x14, 0, &[0x310, 7, 11]));
    words.extend(command(0x00, 0, &[]));
    let start = || {
        let mut options = common::session_options();
        options.policy = PlaybackPolicy::default();
        PlaybackSession::start(common::prepared(evd(&words)), Box::new(NoAssets), options)
    };
    let mut session = start()?;
    session.advance(125)?;
    assert_eq!(session.world().system_parameters.read_11(), 1);
    let saved = common::save(&mut session)?;
    session.advance(35)?;
    let expected = session.interpreter().values.global[7];
    let expected_rng = session.interpreter().random.state();
    assert_eq!(expected, 1);
    let mut session = common::restore(start()?, &saved)?;
    assert_eq!(session.world().system_parameters.read_11(), 1);
    session.advance(35)?;
    assert_eq!(session.interpreter().values.global[7], expected);
    assert_eq!(session.interpreter().random.state(), expected_rng);
    Ok(())
}
