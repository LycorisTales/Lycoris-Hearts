use crate::common;
use lycoris_core::Tick;
use lycoris_engine::world::script_pause::{PauseAdmission, PauseGate, ScriptPauseFloat};
use lycoris_engine::{
    session::PlaybackSession,
    world::{NoAssets, PlaybackPolicy},
};
use std::io;

fn allowed_gate() -> PauseGate {
    PauseGate {
        app_flags_176: Some(0x20),
        app_flags_177: Some(0),
        movie_active_4c: Some(false),
        app_flags_174: Some(0),
        app_pending_1ac: Some(false),
        background_mode_low6: Some(false),
    }
}

#[test]
fn command_1f_preserves_raw_bits_and_requires_the_entire_native_gate() {
    let original = 0x3F80_0000;
    let payload = 0x7FC1_2345; // retain even a noncanonical NaN payload
    let mut field = ScriptPauseFloat::from_bits(original);
    assert_eq!(
        field.command_1f(payload, PauseGate::default()),
        PauseAdmission::Unknown
    );
    assert_eq!(field.bits(), original);

    let mut gate = allowed_gate();
    gate.movie_active_4c = Some(true);
    gate.background_mode_low6 = None;
    assert_eq!(field.command_1f(payload, gate), PauseAdmission::Denied);
    assert_eq!(field.bits(), original);

    gate = allowed_gate();
    gate.app_flags_174 = Some(0x04);
    gate.app_pending_1ac = None;
    assert_eq!(field.command_1f(payload, gate), PauseAdmission::Denied);
    assert_eq!(field.bits(), original);

    assert_eq!(
        field.command_1f(payload, allowed_gate()),
        PauseAdmission::Allowed
    );
    assert_eq!(field.bits(), payload);
}

#[test]
fn unknown_admission_rolls_back_the_entire_strict_run() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend([common::header(0x14, 3, 0, true), 0xf30, 11, 1]);
    words.extend(common::command(0x1f, 0, &[1.25f32.to_bits()]));
    words.extend(common::command(0x00, 0, &[]));
    let mut options = common::session_options();
    options.policy = PlaybackPolicy::default();
    let mut session = PlaybackSession::start(
        common::prepared(common::evd(&words)),
        Box::new(NoAssets),
        options,
    )?;
    let error = session
        .run()
        .expect_err("unknown native admission must stop Strict");
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert_eq!(session.accuracy_stop().unwrap().finding, "SC21");
    assert_eq!(session.tick(), Tick(0));
    assert_eq!(session.world().system_parameters.read_11(), 0);
    assert_eq!(session.world().script_pause.bits(), 0);
    Ok(())
}
