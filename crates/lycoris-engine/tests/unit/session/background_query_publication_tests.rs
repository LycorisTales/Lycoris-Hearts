use super::*;
use crate::world::fall_ground::{BackgroundPayload, BackgroundQueryState, GroundSourceIdentity};

#[test]
fn retained_background_query_is_published_hashed_and_restored_by_replay() -> io::Result<()> {
    let prepared = PreparedEvent {
        identity: PreparedIdentity {
            source_revision: "retained-background-query-fixture".into(),
            build: GameBuild::Usa,
            semantic_version: "test",
            layout_version: LAYOUT_VERSION,
        },
        entry: EventEntry {
            file: 0,
            script: 1,
            mode: 1,
            schedule_percent: 0.0,
        },
        payload: [0x0144_5645u32, 0, 0, 0x0f, 0x0f, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>()
            .into(),
        dependencies: Default::default(),
        discovery: Default::default(),
        diagnostics: vec![],
    };
    let options = SessionOptions::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(7));
    let mut session =
        PlaybackSession::start(prepared.clone(), Box::new(crate::world::NoAssets), options)?;
    // Shared query memory can outlive the map that wrote it. No actor queries
    // this fixture's absent map, so ordinary Runs must preserve every lane.
    let query = BackgroundQueryState {
        payload: Some(BackgroundPayload::reset(true)),
        source: Some(GroundSourceIdentity {
            resource: crate::world::MapResource {
                map: 163,
                serial: 9,
                disk: Some(lycoris_core::DiskIndex(369)),
            },
            archive_digest: [3; 32],
            geometry_digest: Some([7; 32]),
        }),
    };
    session.world.background_query = query.clone();
    session.record_inputs(true);
    let first = session.run()?;
    let published = session.history.peek(Tick(1)).unwrap().clone();
    assert_eq!(published.background_query, query);
    let digest = published.digest();
    for variation in 0..4 {
        let mut changed = published.clone();
        let state = &mut changed.background_query;
        match variation {
            0 => state.payload.as_mut().unwrap().words_1430_145f[0] ^= 0x0100_0000,
            1 => state.payload.as_mut().unwrap().words_1430_145f[6] = 1,
            2 => state.payload.as_mut().unwrap().rejected_14e0 = 0,
            _ => state.source.as_mut().unwrap().archive_digest[31] ^= 1,
        }
        assert_ne!(
            changed.digest(),
            digest,
            "hidden future variation {variation}"
        );
    }
    session
        .world
        .background_query
        .payload
        .as_mut()
        .unwrap()
        .words_1430_145f[6] = 1;
    session.run()?;
    assert_eq!(
        published.background_query, query,
        "retained pictures are immutable"
    );
    let transcript = crate::session::test_replay::recorded(&mut session)?;
    let mut fresh = PlaybackSession::start(
        prepared,
        Box::new(crate::world::NoAssets),
        SessionOptions::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(7)),
    )?;
    fresh.world.background_query = query.clone();
    let (session, digest) = crate::session::test_replay::replay_to(fresh, &transcript, 1)?;
    assert_eq!(digest, first.digest);
    assert_eq!(session.world.background_query, query);
    assert_eq!(
        session.history.peek(Tick(1)).unwrap().background_query,
        query
    );
    Ok(())
}
