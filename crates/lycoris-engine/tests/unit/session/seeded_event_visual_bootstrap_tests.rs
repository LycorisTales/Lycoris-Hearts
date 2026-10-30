//! Source capability admission at the real seeded event entry boundary.
use super::*;
use crate::world::global_visual::{ORDINARY_USA_PERSISTENCE, ORDINARY_USA_VIRTUAL_GS};

struct Assets {
    persistence: Option<[u8; 32]>,
    video: Option<[u8; 32]>,
}

impl EventAssets for Assets {
    fn persistence_main_loop_identity(&self) -> Option<[u8; 32]> {
        self.persistence
    }

    fn native_video_main_loop_identity(&self) -> Option<[u8; 32]> {
        self.video
    }
}

fn start(assets: Assets) -> io::Result<PlaybackSession> {
    start_route(assets, true)
}

fn start_route(assets: Assets, seeded: bool) -> io::Result<PlaybackSession> {
    let prepared = PreparedEvent {
        identity: PreparedIdentity {
            source_revision: "seeded-event-visual-fixture".into(),
            build: GameBuild::Usa,
            semantic_version: "test",
            layout_version: LAYOUT_VERSION,
        },
        entry: EventEntry {
            file: 500,
            script: 2,
            mode: 1,
            schedule_percent: 0.0,
        },
        payload: [0x0144_5645u32, 0, 0, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>()
            .into(),
        dependencies: Default::default(),
        discovery: Default::default(),
        diagnostics: vec![],
    };
    let seed = crate::game_state::SessionSeed::blank(
        GameBuild::Usa,
        prepared.identity.source_revision.clone(),
        vec![0; crate::game_state::ITEM_PARAMETER_BYTES].into(),
    )?;
    let mut options =
        SessionOptions::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(7));
    options.policy.preload_trigger_map = false;
    options.policy.hero_loaded_at_entry = false;
    if seeded {
        PlaybackSession::start_seeded(prepared, Box::new(assets), options, &seed)
    } else {
        PlaybackSession::start(prepared, Box::new(assets), options)
    }
}

/// MainLoop2B5A40 builds CPersistence and the DB before any script session,
/// so an unseeded route owns the same display (Command68, BattleIn 2D7FB0).
#[test]
fn an_unseeded_event_admits_the_source_qualified_display() -> io::Result<()> {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(|| -> io::Result<()> {
            let session = start_route(
                Assets {
                    persistence: Some(ORDINARY_USA_PERSISTENCE),
                    video: Some(ORDINARY_USA_VIRTUAL_GS),
                },
                false,
            )?;
            assert!(session.world().global_visual.native_dimensions().is_some());
            assert!(session.world().global_visual.source_qualified_persistence());
            Ok(())
        })?
        .join()
        .map_err(|_| io::Error::other("unseeded event visual bootstrap test panicked"))?
}

#[test]
fn seeded_event_admits_only_source_qualified_visuals_without_starting_application_tasks()
-> io::Result<()> {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(|| -> io::Result<()> {
            for (persistence, video, dimensions, host_aa) in [
                (None, None, false, false),
                (Some(ORDINARY_USA_PERSISTENCE), None, true, false),
                (
                    Some(ORDINARY_USA_PERSISTENCE),
                    Some(ORDINARY_USA_VIRTUAL_GS),
                    true,
                    true,
                ),
            ] {
                let session = start(Assets { persistence, video })?;
                let world = session.world();
                assert_eq!(
                    world.global_visual.native_dimensions().is_some(),
                    dimensions
                );
                assert_eq!(world.global_visual.source_qualified_host_aa(), host_aa);
                assert!(!world.global_visual.source_qualified_video());
                assert_eq!(world.global_visual.event_serial, 0);
                assert_eq!(world.global_visual.copy_serial, 0);
                assert_eq!(
                    world.application,
                    crate::world::application::ApplicationTasks::default()
                );
                assert_eq!(session.tick(), Tick(0));
                assert!(!session.is_field());
            }
            let error = start(Assets {
                persistence: Some(ORDINARY_USA_PERSISTENCE),
                video: Some([0; 32]),
            })
            .err()
            .expect("invalid source receipt must refuse startup");
            assert_eq!(error.kind(), io::ErrorKind::Unsupported);
            Ok(())
        })?
        .join()
        .map_err(|_| io::Error::other("seeded event visual bootstrap test panicked"))?
}
