//! P00: native owner misses must not become unsupported effects.
use lycoris_core::GameBuild;
use lycoris_engine::{
    accuracy::{AccuracyPolicy, UnsupportedBehavior},
    world::PlaybackPolicy,
};
use std::io;

fn finding(error: &io::Error) -> &str {
    error
        .get_ref()
        .and_then(|source| source.downcast_ref::<UnsupportedBehavior>())
        .expect("typed accuracy refusal")
        .finding
        .as_str()
}

#[test]
fn interpreter_predispatch_defers_named_rate_and_character_se_to_world() -> io::Result<()> {
    for candidate in [
        crate::common::command(
            0x4d,
            2,
            &[2, 40, u32::from_le_bytes(*b"Tree"), 0, 0, 0, 0, 0, 0],
        ),
        crate::common::command(0x75, 0x40, &[0, 24, 0]),
    ] {
        let mut words = vec![0, 0];
        words.extend(candidate);
        words.extend(crate::common::command(0x10, 0, &[501 | (1 << 16)]));
        words.extend(crate::common::command(0x00, 0, &[]));
        let mut session = crate::common::session_with(
            crate::common::evd(&words),
            crate::common::FactsAssets::default(),
            GameBuild::Debug,
            PlaybackPolicy {
                accuracy: AccuracyPolicy::Strict,
                ..PlaybackPolicy::default()
            },
        )?;
        for _ in 0..3 {
            session.run()?;
        }
        assert!(session.interpreter().flags.get(501));
    }
    Ok(())
}

#[test]
fn generic_strict_fallback_keeps_proven_noops_and_stops_unknown_admission() -> io::Result<()> {
    for candidate in [
        crate::common::command(0x18, 0, &[0]),
        crate::common::command(0x0a, 0, &[]),
    ] {
        let mut words = vec![0, 0];
        words.extend(candidate);
        words.extend(crate::common::command(0x10, 0, &[501 | (1 << 16)]));
        words.extend(crate::common::command(0x00, 0, &[]));
        let mut session = crate::common::session_with(
            crate::common::evd(&words),
            crate::common::FactsAssets::default(),
            GameBuild::Debug,
            PlaybackPolicy {
                accuracy: AccuracyPolicy::Strict,
                ..PlaybackPolicy::default()
            },
        )?;
        for _ in 0..3 {
            session.run()?;
        }
        assert!(session.interpreter().flags.get(501));
    }
    let mut words = vec![0, 0];
    words.extend(crate::common::command(0x1f, 0, &[0x3f80_0000]));
    words.extend(crate::common::command(0x00, 0, &[]));
    let mut session = crate::common::session_with(
        crate::common::evd(&words),
        crate::common::FactsAssets::default(),
        GameBuild::Debug,
        PlaybackPolicy {
            accuracy: AccuracyPolicy::Strict,
            ..PlaybackPolicy::default()
        },
    )?;
    let error = session.run().expect_err("pause admission has no owner");
    assert_eq!(finding(&error), "SC21");
    Ok(())
}
