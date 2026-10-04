use crate::common;
use common::command;
use common::evd;

use lycoris_core::DiagnosticEvent;
use lycoris_engine::{
    movement::GroundHit,
    session::PlaybackSession,
    trigger_entry::{
        EntrySource, StandPose, StandSource, TriggerKind, TriggerMapEntry, TriggerMapOrigin,
    },
    world::{EventAssets, PlaybackPolicy, map_change},
};
use std::{io, sync::Arc};

/// A script that never ends, so the session keeps running while the entry is
/// inspected. `conditional_relative_jump` with a zero condition kind and a
/// `-2` word displacement is an unconditional branch onto itself.
fn spinning_script() -> Vec<u8> {
    let mut words = vec![0, 0];
    words.extend(command(0x02, 0, &[0x00ff_fffe]));
    evd(&words)
}

/// Map script 0 launches the prepared fixture's event 419/1 and immediately
/// ends, the source shape proven for map 393 -> 660/2.
fn terminal_init_script() -> Vec<u8> {
    let mut words = vec![0, 0];
    words.extend(command(0x06, 0, &[419]));
    words.extend(command(0x04, 1, &[1]));
    words.extend(command(0x00, 0, &[]));
    evd(&words)
}

/// With gate true this is the terminal 419/1 launcher. Before that story flag
/// is raised, the same map init reaches its ordinary field setup and hides the
/// phonobox particle node. The relative jump is based at offset 24 and lands
/// on the visibility command at offset 44.
fn terminal_init_with_field_visibility(gate: u32) -> Vec<u8> {
    let mut words = vec![0, 0];
    words.extend(command(0x02, 0, &[0x8100_0005, gate, 1]));
    words.extend(command(0x06, 0, &[419]));
    words.extend(command(0x04, 1, &[1]));
    words.extend(command(0x00, 0, &[]));
    words.extend(command(
        0x47,
        0x41,
        &[u32::from_le_bytes(*b"EVA_"), u32::from_le_bytes(*b"NOTE")],
    ));
    words.extend(command(0x00, 0, &[]));
    evd(&words)
}

fn terminal_init_with_unfinished_field_setup(gate: u32) -> Vec<u8> {
    let mut words = vec![0, 0];
    words.extend(command(0x02, 0, &[0x8100_0005, gate, 1]));
    words.extend(command(0x06, 0, &[419]));
    words.extend(command(0x04, 1, &[1]));
    words.extend(command(0x00, 0, &[]));
    words.extend(command(0x02, 0, &[0x00ff_fffe]));
    evd(&words)
}

/// The provider a trigger-map entry needs: the row, the map's own script, one
/// stand record and a ground height under it.
#[derive(Default)]
struct TriggerAssets {
    row: Option<TriggerMapEntry>,
    map_script: Option<Arc<[u8]>>,
    stand: Option<StandPose>,
    ground: Option<f32>,
}

impl EventAssets for TriggerAssets {
    // Stand/ground/script facts are the complete synthetic map catalog.
    common::background::empty_controller_fixture!();
    fn map_script(&mut self, _map: u32, script: u32) -> io::Result<Option<Arc<[u8]>>> {
        Ok((script == 0).then(|| self.map_script.clone()).flatten())
    }

    fn trigger_map_entry(
        &mut self,
        _file: i32,
        _script: u32,
    ) -> io::Result<Option<TriggerMapEntry>> {
        Ok(self.row.clone())
    }

    fn map_stand_position(&mut self, _map: u32, _index: u32) -> io::Result<Option<StandPose>> {
        Ok(self.stand)
    }

    fn ground_height(
        &mut self,
        _map: Option<u32>,
        _point: [f32; 3],
    ) -> io::Result<Option<GroundHit>> {
        Ok(self.ground.map(|height| GroundHit {
            height,
            accepted: true,
            payload: 0,
            group: 0,
            land_event: 0,
            camera_payload: 0,
        }))
    }
}

fn row(map: Option<u32>) -> TriggerMapEntry {
    let candidates = map.map_or_else(|| vec![130, 131, 210], |value| vec![value]);
    TriggerMapEntry {
        entry_source: EntrySource::MapTrigger,
        map,
        origins: candidates
            .iter()
            .map(|candidate| TriggerMapOrigin {
                map: *candidate,
                kinds: vec![TriggerKind::Contact],
                selected_trigger: format!("{candidate}:100:30"),
                triggers: format!("{candidate}:100:30"),
                stand: 7,
                stand_source: StandSource::RbadEntrance,
                flags_set: vec![276],
                flags_clear: vec![4503],
                alternative_count: 1,
                ..TriggerMapOrigin::default()
            })
            .collect(),
        candidates,
        kinds: vec![TriggerKind::Contact],
        triggers: "170:100:30".to_owned(),
        stand: 7,
        stand_source: StandSource::RbadEntrance,
        clock_ticks: None,
        clock_window: "-".to_owned(),
        flags_set: vec![276],
        flags_clear: vec![4503],
        verdict: "map-triggered".to_owned(),
        own_map: None,
    }
}

fn session_with(assets: TriggerAssets, policy: PlaybackPolicy) -> io::Result<PlaybackSession> {
    session_with_payload(assets, policy, spinning_script())
}

fn session_with_payload(
    assets: TriggerAssets,
    policy: PlaybackPolicy,
    payload: Vec<u8>,
) -> io::Result<PlaybackSession> {
    let prepared = {
        let mut event = common::prepared(payload);
        event.entry.file = 419;
        event
    };
    let mut options = common::session_options();
    options.policy = policy;
    PlaybackSession::start(prepared, Box::new(assets), options)
}

fn reported(diagnostics: &[DiagnosticEvent], code: &str) -> bool {
    diagnostics.iter().any(|event| event.code == code)
}

// ---------------------------------------------------------------------------

#[test]
fn field_entry_arguments_preserve_the_two_setting_map_bits() {
    assert_eq!(map_change::FIELD_ENTRY_SETTING_MAP_ARGUMENT, 0x33 >> 4);
    assert_eq!(map_change::FIELD_ENTRY_SETTING_MAP_ARGUMENT, 3);
    assert_eq!(map_change::FIELD_MODE_ENTRY_CHANGE_FLAGS, 0x7f);
    assert_eq!(map_change::FIELD_MODE_ENTRY_SETTING_MAP_ARGUMENT, 7);
    assert_eq!(map_change::INIT_TRIGGER_RESUME_SETTING_MAP_ARGUMENT, 5);
    assert_eq!(map_change::ENTRY_SETTING_MAP_ARGUMENT, 2);
    assert_eq!(
        map_change::FIELD_ENTRY_SETTING_MAP_ARGUMENT & 1,
        1,
        "bit 0 is SettingMap's placement block at 0x0028A0A0"
    );
    assert_eq!(
        map_change::FIELD_ENTRY_SETTING_MAP_ARGUMENT & 2,
        2,
        "bit 1 starts the map's own mode-3 script 0 at 0x0028A47C"
    );
    assert_eq!(
        map_change::FIELD_MODE_ENTRY_SETTING_MAP_ARGUMENT & 3,
        map_change::FIELD_ENTRY_SETTING_MAP_ARGUMENT,
        "SettingMap observes the same placement and script-start bits"
    );
    assert_eq!(
        map_change::INIT_TRIGGER_RESUME_SETTING_MAP_ARGUMENT & 3,
        1,
        "the post-launch resume keeps placement and does not restart script 0"
    );
}

#[test]
fn only_an_init_trigger_inherits_step3s_held_black_fade() -> io::Result<()> {
    let mut init = row(Some(170));
    init.kinds = vec![TriggerKind::Init];
    init.origins[0].kinds = vec![TriggerKind::Init];

    // Preset 0 is black -> clear over 60 Runs. It must replace, rather than
    // compose with, the field-mode entry's completed black fade.
    let mut event_words = vec![0, 0];
    event_words.extend(command(0x67, 0, &[60, 0]));
    event_words.extend(command(0x02, 0, &[0x00ff_fffe]));
    let assets = TriggerAssets {
        row: Some(init),
        map_script: Some(Arc::from(terminal_init_script().as_slice())),
        stand: Some(StandPose::default()),
        ground: Some(0.0),
    };
    let mut session = session_with_payload(assets, PlaybackPolicy::default(), evd(&event_words))?;
    let inherited = session
        .world()
        .fade
        .get(0)
        .ok_or_else(|| io::Error::other("init entry did not install fade slot 0"))?;
    assert_eq!(inherited.target_color(), map_change::CHANGE_FADE_END);
    assert_eq!(inherited.working(), 3, "the pre-event fade is held");
    let initial = session
        .checkpoints()
        .initial()
        .ok_or_else(|| io::Error::other("the initial checkpoint is missing"))?;
    assert!(
        initial.world.pending_script_starts.is_empty(),
        "script 0 already launched the init-trigger event and ended before this boundary"
    );
    assert_eq!(
        initial.world.fade[0]
            .as_ref()
            .map(lycoris_engine::fade::ColorFade::target_color),
        Some(map_change::CHANGE_FADE_END)
    );

    session.advance(1)?;
    assert_eq!(
        session
            .history()
            .peek(lycoris_core::Tick(1))
            .and_then(|snapshot| snapshot.fade[0]),
        Some([map_change::CHANGE_FADE_END; 4]),
        "Command67's first frame starts from black"
    );
    let authored = session
        .world()
        .fade
        .get(0)
        .ok_or_else(|| io::Error::other("Command67 removed fade slot 0"))?;
    assert_eq!(authored.target_color(), 0, "Command67 replaced the seed");
    assert_eq!(authored.working(), 1);

    session.seek(lycoris_core::Tick(0), |_| false)?;
    let restored = session
        .world()
        .fade
        .get(0)
        .ok_or_else(|| io::Error::other("seek zero did not restore entry fade"))?;
    assert_eq!(restored.target_color(), map_change::CHANGE_FADE_END);
    assert_eq!(restored.working(), 3);

    let assets = TriggerAssets {
        row: Some(row(Some(170))),
        map_script: Some(Arc::from(spinning_script().as_slice())),
        stand: Some(StandPose::default()),
        ground: Some(0.0),
    };
    let contact = session_with(assets, PlaybackPolicy::default())?;
    assert!(
        contact.world().fade.get(0).is_none(),
        "a contact launch keeps the visible field and its inherited BGM state"
    );
    assert_eq!(
        contact
            .checkpoints()
            .initial()
            .map(|checkpoint| checkpoint.world.pending_script_starts.len()),
        Some(1),
        "contact entry still starts the live field's map script"
    );
    Ok(())
}

#[test]
fn an_init_events_command_42_starts_one_map_script_after_its_guards() -> io::Result<()> {
    const MAP_FADE_GUARD: u32 = 270;
    const MAP_NAME_GUARD: u32 = 921;
    let mut init = row(Some(393));
    init.kinds = vec![TriggerKind::Init];
    init.origins[0].kinds = vec![TriggerKind::Init];

    let mut event_words = vec![0, 0];
    event_words.extend(command(0x10, 0, &[MAP_FADE_GUARD | (1 << 16)]));
    event_words.extend(command(0x10, 0, &[MAP_NAME_GUARD | (1 << 16)]));
    event_words.extend(command(0x42, 0x03, &[]));
    event_words.extend(command(0x02, 0, &[0x00ff_fffe]));
    let assets = TriggerAssets {
        row: Some(init),
        map_script: Some(Arc::from(terminal_init_script().as_slice())),
        stand: Some(StandPose::default()),
        ground: Some(0.0),
    };
    let mut session = session_with_payload(assets, PlaybackPolicy::default(), evd(&event_words))?;
    assert_eq!(
        session
            .checkpoints()
            .initial()
            .map(|checkpoint| checkpoint.world.pending_script_starts.len()),
        Some(0),
        "the already-ended init launcher is absent at tick zero"
    );
    assert!(
        session.world().field_transition_flags.is_empty(),
        "SettingMap's skipped-initializer cleanup precedes the event boundary"
    );
    assert!(!session.interpreter().flags.get(MAP_FADE_GUARD));
    assert!(!session.interpreter().flags.get(MAP_NAME_GUARD));
    // The synthetic helper deliberately clears the EVD keep-going bit, so the
    // two flag writes and Command42 occupy one Run each.
    session.advance(1)?;
    assert!(session.interpreter().flags.get(MAP_FADE_GUARD));
    assert!(!session.interpreter().flags.get(MAP_NAME_GUARD));
    session.advance(1)?;
    assert!(session.interpreter().flags.get(MAP_FADE_GUARD));
    assert!(session.interpreter().flags.get(MAP_NAME_GUARD));
    session.advance(1)?;
    assert!(session.interpreter().flags.get(MAP_FADE_GUARD));
    assert!(session.interpreter().flags.get(MAP_NAME_GUARD));
    assert_eq!(
        session
            .interpreter()
            .slots()
            .iter()
            .filter(|slot| {
                slot.live()
                    && slot.mode() == map_change::MAP_SCRIPT_MODE
                    && slot.script_number == map_change::MAP_SCRIPT_NUMBER
            })
            .count(),
        1,
        "only the event's authored opcode 0x42 starts map script 0"
    );
    let digest = session.last_digest().to_owned();
    let random = session.interpreter().random.clone();
    session.seek(lycoris_core::Tick(0), |_| false)?;
    assert!(session.world().field_transition_flags.is_empty());
    assert!(!session.interpreter().flags.get(MAP_FADE_GUARD));
    assert!(!session.interpreter().flags.get(MAP_NAME_GUARD));
    let replay = session.seek(lycoris_core::Tick(3), |_| false)?;
    assert_eq!(replay.digest, digest);
    assert_eq!(session.interpreter().random, random);
    assert!(session.interpreter().flags.get(MAP_FADE_GUARD));
    assert!(session.interpreter().flags.get(MAP_NAME_GUARD));
    assert_eq!(
        session
            .interpreter()
            .slots()
            .iter()
            .filter(|slot| {
                slot.live()
                    && slot.mode() == map_change::MAP_SCRIPT_MODE
                    && slot.script_number == map_change::MAP_SCRIPT_NUMBER
            })
            .count(),
        1
    );
    Ok(())
}

/// A terminal init's script-0 start is consumed, but the attached scene keeps
/// the visibility written by the earlier ordinary field entry. Reconstructing
/// that state must not replay script 0 beside the event or consume the live
/// script RNG.
#[test]
fn a_terminal_init_inherits_its_completed_field_visibility() -> io::Result<()> {
    const INIT_GATE: u32 = 276;
    let mut init = row(Some(754));
    init.kinds = vec![TriggerKind::Init];
    init.origins[0].kinds = vec![TriggerKind::Init];
    init.origins[0].flags_set = vec![INIT_GATE];
    init.flags_set = vec![INIT_GATE];
    let assets = TriggerAssets {
        row: Some(init),
        map_script: Some(Arc::from(
            terminal_init_with_field_visibility(INIT_GATE).as_slice(),
        )),
        stand: Some(StandPose::default()),
        ground: Some(0.0),
    };
    let session = session_with(assets, PlaybackPolicy::default())?;

    assert_eq!(session.world().map.visibility.applied(), 1);
    assert_eq!(
        session.world().map.visibility.resolved(0, b"EVA_NOTE"),
        Some(0.0),
        "the ordinary setup's Command47 hide survives at the event boundary"
    );
    assert!(
        session.world().pending_script_starts.is_empty(),
        "the already-consumed terminal launcher is not queued again"
    );
    assert!(
        !session
            .interpreter()
            .script_running(map_change::MAP_SCRIPT_MODE, map_change::MAP_SCRIPT_NUMBER)
    );

    let cold_policy = PlaybackPolicy {
        preload_trigger_map: false,
        ..PlaybackPolicy::default()
    };
    let cold = session_with(TriggerAssets::default(), cold_policy)?;
    assert_eq!(
        session.interpreter().random,
        cold.interpreter().random,
        "the disposable field setup must not advance the event's RNG"
    );
    Ok(())
}

#[test]
fn an_unfinished_field_setup_is_diagnosed_and_never_partially_inherited() -> io::Result<()> {
    const INIT_GATE: u32 = 276;
    let mut init = row(Some(754));
    init.kinds = vec![TriggerKind::Init];
    init.origins[0].kinds = vec![TriggerKind::Init];
    init.origins[0].flags_set = vec![INIT_GATE];
    init.flags_set = vec![INIT_GATE];
    let assets = TriggerAssets {
        row: Some(init),
        map_script: Some(Arc::from(
            terminal_init_with_unfinished_field_setup(INIT_GATE).as_slice(),
        )),
        stand: Some(StandPose::default()),
        ground: Some(0.0),
    };
    let mut session = session_with(assets, PlaybackPolicy::default())?;
    assert_eq!(session.world().map.visibility.applied(), 0);
    session.advance(1)?;
    assert!(reported(
        session.diagnostics(),
        "session.entry.visibility_reconstruction_refused"
    ));
    Ok(())
}

/// Init provenance alone does not prove that map script 0 ended at the launch.
/// A continuing launcher, or a source row that can also be reached as a
/// contact trigger, preserves the prior visible entry and script-0 start.
#[test]
fn only_an_unambiguous_terminal_init_uses_the_post_launch_resume() -> io::Result<()> {
    let mut continuing_words = vec![0, 0];
    continuing_words.extend(command(0x06, 0, &[419]));
    continuing_words.extend(command(0x04, 1, &[1]));
    continuing_words.extend(command(0x0f, 0, &[]));
    continuing_words.extend(command(0x00, 0, &[]));
    let mut continuing = row(Some(170));
    continuing.kinds = vec![TriggerKind::Init];
    continuing.origins[0].kinds = vec![TriggerKind::Init];
    let assets = TriggerAssets {
        row: Some(continuing),
        map_script: Some(Arc::from(evd(&continuing_words))),
        stand: Some(StandPose::default()),
        ground: Some(0.0),
    };
    let session = session_with(assets, PlaybackPolicy::default())?;
    assert!(
        session.world().fade.get(0).is_some(),
        "an unambiguous init still inherits Step3's fade even when its continuation is retained"
    );
    assert_eq!(
        session
            .checkpoints()
            .initial()
            .map(|checkpoint| checkpoint.world.pending_script_starts.len()),
        Some(1),
        "a continuing init launcher keeps the ordinary script start"
    );

    let mut unknown_words = vec![0, 0];
    unknown_words.extend(command(0xa1, 0, &[]));
    unknown_words.extend(command(0x06, 0, &[419]));
    unknown_words.extend(command(0x04, 1, &[1]));
    unknown_words.extend(command(0x00, 0, &[]));
    let mut unknown = row(Some(170));
    unknown.kinds = vec![TriggerKind::Init];
    unknown.origins[0].kinds = vec![TriggerKind::Init];
    let assets = TriggerAssets {
        row: Some(unknown),
        map_script: Some(Arc::from(evd(&unknown_words))),
        stand: Some(StandPose::default()),
        ground: Some(0.0),
    };
    let session = session_with(assets, PlaybackPolicy::default())?;
    assert_eq!(
        session
            .checkpoints()
            .initial()
            .map(|checkpoint| checkpoint.world.pending_script_starts.len()),
        Some(1),
        "an unowned opcode makes terminal consumption unproven"
    );

    let mut mixed = row(Some(170));
    mixed.kinds = vec![TriggerKind::Init, TriggerKind::Contact];
    mixed.origins[0].kinds = vec![TriggerKind::Init, TriggerKind::Contact];
    mixed.origins[0].context_ambiguous = true;
    mixed.origins[0].alternative_count = 2;
    let assets = TriggerAssets {
        row: Some(mixed),
        map_script: Some(Arc::from(terminal_init_script().as_slice())),
        stand: Some(StandPose::default()),
        ground: Some(0.0),
    };
    let session = session_with(assets, PlaybackPolicy::default())?;
    assert!(session.world().fade.get(0).is_none());
    assert_eq!(
        session
            .checkpoints()
            .initial()
            .map(|checkpoint| checkpoint.world.pending_script_starts.len()),
        Some(1),
        "a mixed/ambiguous source does not select the init-only resume"
    );
    Ok(())
}

#[test]
fn a_trigger_row_enters_its_map_settled_before_tick_one() -> io::Result<()> {
    let assets = TriggerAssets {
        row: Some(row(Some(170))),
        map_script: Some(Arc::from(spinning_script().as_slice())),
        stand: Some(StandPose {
            authored: [-321.0, 12.0, -1558.0],
            rotation: [0.0, 1.5, 0.0],
            empty: false,
        }),
        ground: Some(-4.0),
    };
    let mut session = session_with(assets, PlaybackPolicy::default())?;
    assert_eq!(
        session.world().map.displayed,
        Some(170),
        "the map is there before any Run"
    );
    // `World` holds its notes until a Run drains them into the session, so one
    // Run is executed before the diagnostic channel is read.
    session.advance(1)?;
    assert_eq!(session.world().map.displayed, Some(170));
    assert!(
        session.world().map.animation.settled,
        "setting map's 0x1000 bit is what back ground process's whole animation stage is gated on"
    );
    assert!(reported(session.diagnostics(), "session.entry.trigger_map"));

    assert!(
        session
            .interpreter()
            .script_running(map_change::MAP_SCRIPT_MODE, map_change::MAP_SCRIPT_NUMBER)
    );
    Ok(())
}

#[test]
fn a_seek_from_zero_replays_the_preloaded_map_init_script() -> io::Result<()> {
    const MAP_INIT_FLAG: u32 = 777;
    let mut map_words = vec![0, 0];
    map_words.extend(command(0x10, 0, &[MAP_INIT_FLAG | (1 << 16)]));
    map_words.extend(command(0x00, 0, &[]));
    let assets = TriggerAssets {
        row: Some(row(Some(170))),
        map_script: Some(Arc::from(evd(&map_words))),
        stand: Some(StandPose {
            authored: [-321.0, 12.0, -1558.0],
            rotation: [0.0, 1.5, 0.0],
            empty: false,
        }),
        ground: Some(-4.0),
    };
    let mut session = session_with(assets, PlaybackPolicy::default())?;
    let initial = session
        .checkpoints()
        .initial()
        .ok_or_else(|| io::Error::other("the initial checkpoint is missing"))?;
    assert_eq!(initial.world.pending_script_starts.len(), 1);
    assert!(initial.world.pending_rail_arm);

    let outcomes = session.advance(130)?;
    assert!(session.interpreter().flags.get(MAP_INIT_FLAG));
    let expected = outcomes
        .iter()
        .find(|outcome| outcome.tick.0 == 120)
        .map(|outcome| outcome.digest.clone())
        .ok_or_else(|| io::Error::other("uninterrupted playback missed tick 120"))?;
    let report = session.seek(lycoris_core::Tick(120), |_| false)?;
    assert_eq!(report.from, lycoris_core::Tick(0));
    assert_eq!(report.replayed, 120);
    assert_eq!(report.digest, expected);
    assert!(
        session.interpreter().flags.get(MAP_INIT_FLAG),
        "the restored pre-tick-one start must run map script 0 again"
    );
    assert!(session.history().peek(lycoris_core::Tick(120)).is_some());
    Ok(())
}

#[test]
fn the_stand_pose_is_the_record_with_the_ground_height_substituted() -> io::Result<()> {
    let assets = TriggerAssets {
        row: Some(row(Some(170))),
        map_script: Some(Arc::from(spinning_script().as_slice())),
        stand: Some(StandPose {
            authored: [-321.0, 12.0, -1558.0],
            rotation: [0.0, 1.5, 0.0],
            empty: false,
        }),
        ground: Some(-4.0),
    };
    let mut session = session_with(assets, PlaybackPolicy::default())?;

    assert_eq!(session.world().entry_context.stand(), 7);
    assert_eq!(session.world().entry_context.map(), 170);
    assert!(session.world().entry_context.written);
    // The pose is applied in the same call, and cleared.
    assert!(
        session.world().entry_stand.is_none(),
        "the placement is applied once and cleared"
    );
    let hero = session
        .world()
        .actors
        .iter()
        .find(|actor| actor.number == 1)
        .ok_or_else(|| io::Error::other("the session entry created no hero"))?;
    assert_eq!(
        [
            hero.placement.position.x,
            hero.placement.position.y,
            hero.placement.position.z
        ],
        [-321.0, -4.0, -1558.0],
        "GetStandPosition's record with GetHeight's Y (0x0028A190-0x0028A1A4)"
    );
    assert_eq!(hero.placement.posture.yaw, 1.5);
    session.advance(3)?;
    assert!(session.world().entry_stand.is_none());
    Ok(())
}

#[test]
fn an_empty_stand_record_places_nothing() -> io::Result<()> {
    let assets = TriggerAssets {
        row: Some(row(Some(170))),
        map_script: Some(Arc::from(spinning_script().as_slice())),
        stand: Some(StandPose {
            authored: [1.0, 2.0, 3.0],
            rotation: [0.0; 3],
            empty: true,
        }),
        ground: Some(0.0),
    };
    let mut session = session_with(assets, PlaybackPolicy::default())?;
    assert!(session.world().entry_stand.is_none());
    session.advance(1)?;
    assert!(reported(session.diagnostics(), "session.entry.stand_empty"));
    Ok(())
}

/// Several source-valid maps use the first sorted candidate as the documented
/// preview default, and an explicit source-valid choice replaces it.
#[test]
fn a_multi_map_row_has_an_automatic_default_and_an_override() -> io::Result<()> {
    let mut multi = row(None);
    let default_origin = multi
        .origins
        .iter_mut()
        .find(|origin| origin.map == 130)
        .ok_or_else(|| io::Error::other("missing map 130 origin"))?;
    default_origin.kinds = vec![TriggerKind::Init];
    default_origin.clock_ticks = Some(1_300);
    default_origin.clock_window = "1300..".to_owned();
    let override_origin = multi
        .origins
        .iter_mut()
        .find(|origin| origin.map == 210)
        .ok_or_else(|| io::Error::other("missing map 210 origin"))?;
    override_origin.flags_set = vec![999];
    override_origin.flags_clear.clear();
    override_origin.clock_ticks = Some(2_100);
    override_origin.clock_window = "2100..".to_owned();
    let assets = TriggerAssets {
        row: Some(multi.clone()),
        map_script: Some(Arc::from(spinning_script().as_slice())),
        ..TriggerAssets::default()
    };
    let session = session_with(assets, PlaybackPolicy::default())?;
    assert_eq!(session.world().map.displayed, Some(130));
    assert_eq!(session.world().map.world_clock.counters[0], 1_300);
    assert!(
        !session.interpreter().flags.get(276),
        "the selected default is an init trigger, so its gate is withheld"
    );

    let assets = TriggerAssets {
        row: Some(multi),
        map_script: Some(Arc::from(spinning_script().as_slice())),
        ..TriggerAssets::default()
    };
    let policy = PlaybackPolicy {
        starting_map_override: Some(210),
        ..PlaybackPolicy::default()
    };
    let session = session_with(assets, policy)?;
    assert_eq!(session.world().map.displayed, Some(210));
    assert_eq!(session.world().map.world_clock.counters[0], 2_100);
    assert!(session.interpreter().flags.get(999));
    assert!(!session.interpreter().flags.get(276));
    Ok(())
}

/// The knob off is the cold start the port had: no map, no settle, no
/// placement, and the provider is not even asked for a stand.
#[test]
fn the_policy_off_restores_the_cold_start() -> io::Result<()> {
    let assets = TriggerAssets {
        row: Some(row(Some(170))),
        map_script: Some(Arc::from(spinning_script().as_slice())),
        stand: Some(StandPose {
            authored: [1.0, 2.0, 3.0],
            rotation: [0.0; 3],
            empty: false,
        }),
        ground: Some(0.0),
    };
    let policy = PlaybackPolicy {
        preload_trigger_map: false,
        ..PlaybackPolicy::default()
    };
    let mut session = session_with(assets, policy)?;
    assert_eq!(session.world().map.displayed, None);
    assert!(!session.world().map.animation.settled);
    assert!(session.world().entry_stand.is_none());
    session.advance(1)?;
    assert!(!reported(
        session.diagnostics(),
        "session.entry.trigger_map"
    ));
    Ok(())
}

/// An event with no observed direct field origin is untouched whatever the
/// knob says. Event-body map loads remain responsible for their own later map.
#[test]
fn an_event_with_no_row_is_untouched() -> io::Result<()> {
    let assets = TriggerAssets {
        row: None,
        map_script: Some(Arc::from(spinning_script().as_slice())),
        ..TriggerAssets::default()
    };
    let session = session_with(assets, PlaybackPolicy::default())?;
    assert_eq!(session.world().map.displayed, None);
    assert!(!session.world().map.animation.settled);
    assert!(session.world().entry_stand.is_none());
    Ok(())
}

/// A contact or map-local trigger's launch gate is written: nothing this
/// session starts is armed by it. An init trigger's gate is withheld because
/// it was a precondition already consumed by the init script before this
/// post-launch boundary; replaying it would rewind source state.
#[test]
fn a_contact_gate_is_written_and_an_init_gate_is_withheld() -> io::Result<()> {
    let assets = TriggerAssets {
        row: Some(row(Some(170))),
        map_script: Some(Arc::from(spinning_script().as_slice())),
        stand: Some(StandPose::default()),
        ground: Some(0.0),
    };
    let mut session = session_with(assets, PlaybackPolicy::default())?;
    assert!(session.interpreter().flags.get(276));
    assert!(!session.interpreter().flags.get(4503));
    session.advance(1)?;
    assert!(reported(
        session.diagnostics(),
        "session.entry.trigger_gate_flags"
    ));

    let mut init = row(Some(170));
    init.kinds = vec![TriggerKind::Init];
    init.origins[0].kinds = vec![TriggerKind::Init];
    let assets = TriggerAssets {
        row: Some(init),
        map_script: Some(Arc::from(spinning_script().as_slice())),
        stand: Some(StandPose::default()),
        ground: Some(0.0),
    };
    let mut session = session_with(assets, PlaybackPolicy::default())?;
    assert!(
        !session.interpreter().flags.get(276),
        "the init script's consumed precondition is not written after event launch"
    );
    session.advance(1)?;
    assert!(reported(
        session.diagnostics(),
        "session.entry.trigger_gate_withheld"
    ));
    Ok(())
}

/// A time-gated row starts `[cfg+0x08]` at the earliest tick the gate allows,
/// and a run that stated its own clock keeps it.
#[test]
fn the_chains_clock_is_applied_only_when_the_run_stated_none() -> io::Result<()> {
    let mut timed = row(Some(170));
    timed.clock_ticks = Some(1_296_000);
    timed.clock_window = "1296000..5180400".to_owned();
    timed.origins[0].clock_ticks = Some(1_296_000);
    timed.origins[0].clock_window = "1296000..5180400".to_owned();
    let assets = TriggerAssets {
        row: Some(timed.clone()),
        map_script: Some(Arc::from(spinning_script().as_slice())),
        stand: Some(StandPose::default()),
        ground: Some(0.0),
    };
    let mut session = session_with(assets, PlaybackPolicy::default())?;
    assert_eq!(session.world().map.world_clock.counters[0], 1_296_000);
    session.advance(1)?;
    assert!(reported(
        session.diagnostics(),
        "session.entry.trigger_clock"
    ));

    let assets = TriggerAssets {
        row: Some(timed),
        map_script: Some(Arc::from(spinning_script().as_slice())),
        stand: Some(StandPose::default()),
        ground: Some(0.0),
    };
    let policy = PlaybackPolicy {
        world_clock_start_ticks: Some(2_808_000),
        ..PlaybackPolicy::default()
    };
    let session = session_with(assets, policy)?;
    assert_eq!(
        session.world().map.world_clock.counters[0],
        2_808_000,
        "an explicit session input always wins over a derived one"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// A direct source map predates every event-body map command
// ---------------------------------------------------------------------------

fn debug_gated_script(displacement: u32, guarded: &[u32]) -> Vec<u8> {
    let mut words = vec![0, 0];
    words.extend(command(0x14, 0, &[0x0000_0010, 0x0000_03f1, 0x0000_1f40]));
    words.extend(command(0x10, 0, &[0x0000_1f40]));
    words.extend(command(
        0x02,
        0,
        &[0x0200_0000 | displacement, 0x0000_03f1, 0x0000_0000],
    ));
    words.extend_from_slice(guarded);
    // The spin the other fixtures use, so the session keeps running.
    words.extend(command(0x02, 0, &[0x00ff_fffe]));
    evd(&words)
}

/// A direct field origin remains the entry map even when the event body loads
/// another map. The latter can replace it only after the event begins.
#[test]
fn a_script_that_loads_another_map_still_enters_its_source_map() -> io::Result<()> {
    let mut own = row(Some(170));
    own.own_map = Some(6);
    let assets = TriggerAssets {
        row: Some(own),
        map_script: Some(Arc::from(spinning_script().as_slice())),
        stand: Some(StandPose::default()),
        ground: Some(0.0),
    };

    let mut words = vec![0, 0];
    words.extend(command(0x40, 0, &[6]));
    words.extend(command(0x02, 0, &[0x00ff_fffe]));
    let mut session = session_with_payload(assets, PlaybackPolicy::default(), evd(&words))?;
    assert_eq!(
        session.world().map.displayed,
        Some(170),
        "the field-origin map exists before the event body's first Run"
    );
    assert!(
        session.interpreter().flags.get(276),
        "the direct contact launch gate is part of the source context"
    );
    session.advance(1)?;
    assert_eq!(session.world().map.displayed, Some(6));
    assert!(reported(session.diagnostics(), "session.entry.trigger_map"));
    Ok(())
}

#[test]
fn a_map_load_only_a_debug_run_reaches_does_not_count_as_an_own_map() -> io::Result<()> {
    let mut own = row(Some(393));
    own.own_map = Some(393);
    let assets = TriggerAssets {
        row: Some(own),
        map_script: Some(Arc::from(spinning_script().as_slice())),
        stand: Some(StandPose {
            authored: [-1314.0, 0.0, 1001.0],
            rotation: [0.0, 4.0, 0.0],
            empty: false,
        }),
        ground: Some(4014.0),
    };

    let guarded = command(0x40, 0, &[393]);
    let displacement = u32::try_from(guarded.len()).unwrap_or(0);
    let mut session = session_with_payload(
        assets,
        PlaybackPolicy::default(),
        debug_gated_script(displacement, &guarded),
    )?;
    assert_eq!(
        session.world().map.displayed,
        Some(393),
        "the trigger's map is entered before the first Run"
    );
    session.advance(1)?;
    assert!(session.world().map.animation.settled);
    assert!(reported(session.diagnostics(), "session.entry.trigger_map"));
    assert!(
        session.interpreter().flags.get(276),
        "a contact trigger's launch gate is written"
    );
    Ok(())
}

/// The option still governs: with it off, a debug-only own map enters nothing.
#[test]
fn the_policy_switch_still_turns_the_whole_entry_off() -> io::Result<()> {
    let mut own = row(Some(393));
    own.own_map = Some(393);
    let assets = TriggerAssets {
        row: Some(own),
        map_script: Some(Arc::from(spinning_script().as_slice())),
        stand: Some(StandPose::default()),
        ground: Some(0.0),
    };
    let guarded = command(0x40, 0, &[393]);
    let displacement = u32::try_from(guarded.len()).unwrap_or(0);
    let policy = PlaybackPolicy {
        preload_trigger_map: false,
        ..PlaybackPolicy::default()
    };
    let session = session_with_payload(assets, policy, debug_gated_script(displacement, &guarded))?;
    assert_eq!(session.world().map.displayed, None);
    Ok(())
}

/// A row with **no** own-map claim is entered whatever its payload shows: the
/// chain's `own_map` means "displayed before the first content line", and the
/// five rows that display one only mid-scene (419/1, 501/5, 501/6, 508/2,
/// 701/1) still began on the trigger's map on the console.
#[test]
fn a_row_with_no_own_map_claim_is_entered_even_when_the_script_loads_later() -> io::Result<()> {
    let assets = TriggerAssets {
        row: Some(row(Some(170))),
        map_script: Some(Arc::from(spinning_script().as_slice())),
        stand: Some(StandPose::default()),
        ground: Some(0.0),
    };
    let mut words = vec![0, 0];
    words.extend(command(0x40, 0, &[6]));
    words.extend(command(0x02, 0, &[0x00ff_fffe]));
    let mut session = session_with_payload(assets, PlaybackPolicy::default(), evd(&words))?;
    assert_eq!(session.world().map.displayed, Some(170));
    session.advance(1)?;
    assert!(reported(session.diagnostics(), "session.entry.trigger_map"));
    Ok(())
}
