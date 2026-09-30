use crate::common;
use lycoris_core::{GameBuild, Tick};
use lycoris_engine::world::script_pause::{PauseAdmission, PauseGate, ScriptPauseFloat};
use lycoris_engine::{
    commands::request::{EngineRequest, RequestOrigin, ScriptSystemCommand},
    interpreter::ScriptHost,
    movie::{PlayMovieCommand, PlayOutcome},
    session::PlaybackSession,
    world::{NoAssets, PlaybackPolicy, World, WorldHost},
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
fn app_flag_blockers_each_refuse_independently() {
    let mut field = ScriptPauseFloat::default();
    let mut gate = allowed_gate();
    gate.app_flags_176 = Some(0);
    assert_eq!(field.command_1f(1, gate), PauseAdmission::Denied);
    gate = allowed_gate();
    gate.app_flags_177 = Some(0x02);
    assert_eq!(field.command_1f(1, gate), PauseAdmission::Denied);
    gate = allowed_gate();
    gate.app_pending_1ac = Some(true);
    assert_eq!(field.command_1f(1, gate), PauseAdmission::Denied);
    gate = allowed_gate();
    gate.background_mode_low6 = Some(true);
    assert_eq!(field.command_1f(1, gate), PauseAdmission::Denied);
    assert_eq!(field.bits(), 0);
}

#[test]
fn is_pause_and_watcher_follow_the_native_float_comparisons() {
    let mut field = ScriptPauseFloat::from_bits((-0.0f32).to_bits());
    assert_eq!(field.is_pause_bit_4(PauseGate::default()), Some(false));

    field = ScriptPauseFloat::from_bits(1.25f32.to_bits());
    assert_eq!(field.is_pause_bit_4(PauseGate::default()), None);
    assert_eq!(field.is_pause_bit_4(allowed_gate()), Some(true));
    field.watcher_tick(0.5);
    assert_eq!(field.bits(), 0.75f32.to_bits());
    field.watcher_tick(1.0);
    assert_eq!(field.bits(), 0);

    field = ScriptPauseFloat::from_bits(f32::NAN.to_bits());
    assert_eq!(field.is_pause_bit_4(allowed_gate()), Some(true));
    field.watcher_tick(1.0);
    assert!(f32::from_bits(field.bits()).is_nan());
}

fn pause_request(bits: u32) -> EngineRequest {
    EngineRequest::ScriptSystem(ScriptSystemCommand {
        origin: RequestOrigin {
            tick: 0,
            slot: 0,
            mode: 1,
            script: 1,
        },
        command: common::decoded_command(0x1f, 0, &[bits]),
    })
}

#[test]
fn world_host_executes_the_native_movie_denial_without_writing() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.script_pause = ScriptPauseFloat::from_bits(2.0f32.to_bits());
    let play = world.movie.play(
        0,
        1,
        PlayMovieCommand {
            id: 7,
            x: 0,
            y: 0,
            extra: 0,
        },
        false,
        world.limits.movie_requests,
    );
    assert!(matches!(play, PlayOutcome::Started { .. }));
    let mut assets = NoAssets;
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut assets,
    };
    host.request(pause_request(8.0f32.to_bits()))?;
    assert!(host.accuracy_fault().is_none());
    assert_eq!(host.world.script_pause.bits(), 2.0f32.to_bits());
    Ok(())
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
#[test]
fn world_host_executes_native_transition_denial_without_writing() -> io::Result<()> {
    use lycoris_engine::world::clock::TimeTransition;
    let mut world = World::new(GameBuild::Debug, PlaybackPolicy::default());
    world.script_pause = ScriptPauseFloat::from_bits(2.0f32.to_bits());
    world.map.time_transition = Some(TimeTransition {
        mode: 3,
        target_hour: 0,
        target_minute: 1,
        step: 4,
        sub_state: 5,
        started_tick: 0,
        applied_tick: None,
        load_hold: 0,
    });
    let mut assets = NoAssets;
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut assets,
    };
    host.request(pause_request(8.0f32.to_bits()))?;
    assert!(host.accuracy_fault().is_none());
    assert_eq!(host.world.script_pause.bits(), 2.0f32.to_bits());
    Ok(())
}
