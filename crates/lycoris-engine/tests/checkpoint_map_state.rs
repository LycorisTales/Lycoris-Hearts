use crate::common;
use lycoris_core::{GameBuild, Tick};
use lycoris_engine::{
    background::{LandscapeVisibilityRequest, VisibilityRequest, VisibilityTarget},
    checkpoint::WorldState,
    session::PlaybackSession,
    world::{EventAssets, PlaybackPolicy, World, clock::TimeTransition},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    sync::{Arc, Mutex},
};

const MAP_A: u32 = 504;
const MAP_B: u32 = 507;
const NODE_A: &[u8] = b"CHECKPOINT_A";
const NODE_B: &[u8] = b"CHECKPOINT_B";

#[derive(Default)]
struct MapScripts {
    scripts: BTreeMap<u32, Arc<[u8]>>,
}

impl EventAssets for MapScripts {
    common::background::empty_controller_fixture!();
    // This authored source contains map scripts only; no packing archive exists.
    fn packing_file_size(&mut self, _file: u16) -> io::Result<Option<u64>> {
        Ok(Some(0))
    }
    fn map_script(&mut self, map: u32, script: u32) -> io::Result<Option<Arc<[u8]>>> {
        Ok((script == 0)
            .then(|| self.scripts.get(&map).cloned())
            .flatten())
    }
}

struct BoundaryMapScripts {
    scripts: BTreeMap<u32, Arc<[u8]>>,
    prepared: Arc<Mutex<BTreeSet<u32>>>,
}

impl EventAssets for BoundaryMapScripts {
    common::background::empty_controller_fixture!();
    // This authored source contains map scripts only; no packing archive exists.
    fn packing_file_size(&mut self, _file: u16) -> io::Result<Option<u64>> {
        Ok(Some(0))
    }
    fn prepare_map_load(&mut self, map: u32) -> io::Result<bool> {
        self.prepared
            .lock()
            .map_err(|_| io::Error::other("prepared-map test lock poisoned"))?
            .insert(map);
        Ok(true)
    }

    fn map_script(&mut self, map: u32, script: u32) -> io::Result<Option<Arc<[u8]>>> {
        if map == MAP_B
            && script == 0
            && !self
                .prepared
                .lock()
                .map_err(|_| io::Error::other("prepared-map test lock poisoned"))?
                .contains(&map)
        {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                format!("map {map} was not prepared at a Run boundary"),
            ));
        }
        Ok((script == 0)
            .then(|| self.scripts.get(&map).cloned())
            .flatten())
    }
}

fn name_words(name: &[u8]) -> [u32; 4] {
    let mut bytes = [0u8; 16];
    let length = name.len().min(bytes.len().saturating_sub(1));
    bytes[..length].copy_from_slice(&name[..length]);
    std::array::from_fn(|index| {
        let at = index * 4;
        u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
    })
}

fn named_visibility(name: &[u8]) -> Vec<u32> {
    common::command(0x47, 0x43, &name_words(name))
}

fn map_script(name: &[u8], landscape_id: u8, colour: [f32; 3]) -> Arc<[u8]> {
    let mut words = vec![0, 0];
    words.extend(named_visibility(name));
    words.extend(common::command(0x48, 0x81, &[u32::from(landscape_id)]));
    words.extend(common::command(
        0x4d,
        0,
        &[
            0x02,
            0,
            colour[0].to_bits(),
            colour[1].to_bits(),
            colour[2].to_bits(),
        ],
    ));
    words.extend(common::command(0x00, 0, &[]));
    Arc::from(common::evd(&words))
}

fn changing_session() -> io::Result<PlaybackSession> {
    let mut scripts = BTreeMap::new();
    scripts.insert(MAP_A, map_script(NODE_A, 3, [0.75, 0.5, 0.25]));
    scripts.insert(MAP_B, map_script(NODE_B, 7, [0.25, 0.5, 0.75]));

    let mut words = vec![0, 0];
    // Enter map A and let its mode-3 script establish map-local state.
    words.extend(common::command(0x40, 0, &[MAP_A]));
    words.extend(common::command(0x42, 0x02, &[]));
    // Checkpoint 120 and target 140 are both before the change.
    for _ in 0..150 {
        words.extend(common::command(0x0f, 0, &[]));
    }
    // The same general staging/promotion pair 401/1 uses at payload 1736.
    words.extend(common::command(0x40, 1, &[MAP_B]));
    words.extend(common::command(0x44, 0x33, &[]));
    for _ in 0..180 {
        words.extend(common::command(0x0f, 0, &[]));
    }
    words.extend(common::command(0x00, 0, &[]));

    let mut options = common::session_options();
    options.policy = PlaybackPolicy {
        hero_loaded_at_entry: false,
        ..PlaybackPolicy::default()
    };
    PlaybackSession::start(
        common::prepared(common::evd(&words)),
        Box::new(MapScripts { scripts }),
        options,
    )
}

fn visibility_request(name: &[u8]) -> VisibilityRequest {
    let words = name_words(name);
    let mut bytes = [0u8; 16];
    for (index, word) in words.iter().enumerate() {
        bytes[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    VisibilityRequest {
        slot: 0,
        target: VisibilityTarget::Named,
        value: 0.0,
        with_children: true,
        light_shadow_mode: None,
        name: bytes,
        name_len: name.len(),
    }
}

/// Every mutable field owned by `MapState` survives a checkpoint, including
/// the transition record that is not itself published. The heap-backed rows
/// also increase the checkpoint budget charge.
#[test]
fn map_owner_checkpoint_restores_all_mutable_fields_and_charges_their_heaps() -> io::Result<()> {
    let mut world = World::new(GameBuild::Debug, PlaybackPolicy::default());
    let empty = WorldState::capture(&world);

    world.map.visibility.push(visibility_request(NODE_A), 8)?;
    world.map.landscape_visibility.push(
        LandscapeVisibilityRequest {
            slot: 0,
            kind: 1,
            id: 3,
            hidden: true,
        },
        8,
    )?;
    assert!(
        world
            .map
            .auto_rate
            .play_colour_rate(0x0e, 1, 12.0, None, [0.25, 0.5, 0.75])
    );
    world.map.auto_rate.run(3.0);
    world.map.environment_colour = Some(0x0012_3456);
    world.map.time_transition = Some(TimeTransition {
        mode: 3,
        target_hour: 6,
        target_minute: 55,
        step: 4,
        sub_state: 3,
        started_tick: 90,
        applied_tick: None,
        load_hold: 4,
    });
    let expected_colour_rate = world.map.auto_rate.colour_rate_product();
    let mut saved = WorldState::capture(&world);
    saved.camera_display_instant = [1, 2, 4, 8];
    saved.debug_text.origin = (17, -23);
    saved.debug_text.colour = 0x8040_2010;
    saved.debug_text.laid_out = true;
    saved.pad.policy_rows_walked = 3;
    saved.pad.policy_committed = true;
    saved.pad.last_decisions = lycoris_engine::world::pad::bit::CIRCLE;

    assert!(
        saved.retained_bytes()
            >= empty.retained_bytes()
                + std::mem::size_of::<VisibilityRequest>()
                + std::mem::size_of::<LandscapeVisibilityRequest>()
                + std::mem::size_of::<lycoris_engine::auto_rate::ColourRateChannel>()
    );

    world.map.visibility.clear();
    world.map.landscape_visibility.clear();
    world.map.auto_rate = Default::default();
    world.map.environment_colour = Some(0x00ab_cdef);
    world.map.time_transition = None;
    saved.restore(&mut world)?;

    assert_eq!(world.map.visibility.resolved(0, NODE_A), Some(0.0));
    assert_eq!(world.map.landscape_visibility.ops().len(), 1);
    assert_eq!(
        world.map.auto_rate.colour_rate_product(),
        expected_colour_rate
    );
    assert_eq!(world.map.environment_colour, Some(0x0012_3456));
    assert_eq!(world.map.time_transition, saved.time_transition);
    let restored = WorldState::capture(&world);
    assert_eq!(restored.camera_display_instant, [1, 2, 4, 8]);
    assert_eq!(restored.debug_text.origin, (17, -23));
    assert_eq!(restored.debug_text.colour, 0x8040_2010);
    assert!(restored.debug_text.laid_out);
    assert_eq!(restored.pad.policy_rows_walked, 3);
    assert!(restored.pad.policy_committed);
    assert_eq!(
        restored.pad.last_decisions,
        lycoris_engine::world::pad::bit::CIRCLE
    );
    Ok(())
}

#[test]
fn object_visibility_writes_survive_a_checkpoint() -> io::Result<()> {
    let mut world = World::new(GameBuild::Debug, PlaybackPolicy::default());
    world
        .map
        .object_visibility
        .record(MAP_A, 3, false, 0.0, true)?;
    world.map.object_visibility.advance_stage();
    world
        .map
        .object_visibility
        .record(MAP_A, 5, true, 1.0, false)?;
    let saved = WorldState::capture(&world);
    world.map.object_visibility.clear_writes();
    saved.restore(&mut world)?;
    let state = &world.map.object_visibility;
    assert_eq!(state.writes_for(MAP_A).len(), 2);
    assert_eq!(state.stage(), 1);
    let named = state.explicit(MAP_A, 3, false).copied();
    assert_eq!(
        named.map(|write| (write.value, write.latch, write.stage)),
        Some((0.0, true, 0))
    );
    assert!(state.explicit(MAP_A, 5, true).is_some());
    Ok(())
}

#[test]
fn lod_members_survive_a_checkpoint() -> io::Result<()> {
    use lycoris_engine::lod::{LodGroup, LodMembers};
    let groups = [LodGroup {
        node_index: 1,
        point: [0.0, 0.0, 1000.0],
        ranges: vec![(0.5, 1.0), (0.0, 0.5)],
        levels: vec![vec![2], vec![3]],
        never_shown: vec![4],
    }];
    let mut members = LodMembers::new(9, &groups)?;
    members.run(&groups, Some(&lycoris_engine::dynamics::IDENTITY), None)?;
    assert_eq!(members.hidden_nodes(), [3, 4]);
    let mut world = World::new(GameBuild::Debug, PlaybackPolicy::default());
    world.map.lod_members.insert(MAP_A, members.clone());
    let saved = WorldState::capture(&world);
    let empty = WorldState::capture(&World::new(GameBuild::Debug, PlaybackPolicy::default()));
    assert!(saved.retained_bytes() > empty.retained_bytes());
    world.map.lod_members.clear();
    saved.restore(&mut world)?;
    assert_eq!(world.map.lod_members.get(&MAP_A), Some(&members));
    assert_eq!(world.map.lod_members.len(), 1);
    Ok(())
}

#[test]
fn replays_to_either_side_of_a_map_change_keep_map_assets_state_digest_and_generation_together()
-> io::Result<()> {
    let mut session = changing_session()?;
    session.record_inputs(true);
    let identity = session.prepared().identity.clone();
    let generation = session.generation();
    let outcomes = session.advance(300)?;
    let digest_at = |target: u64| -> io::Result<String> {
        outcomes
            .iter()
            .find(|outcome| outcome.tick == Tick(target))
            .map(|outcome| outcome.digest.clone())
            .ok_or_else(|| io::Error::other(format!("no uninterrupted tick {target}")))
    };
    let before_digest = digest_at(140)?;
    let after_digest = digest_at(245)?;
    let before_picture = session.history().peek(Tick(140)).unwrap().digest();
    let after_picture = session.history().peek(Tick(245)).unwrap().digest();
    assert_eq!(session.world().map.displayed, Some(MAP_B));
    assert_eq!(
        session.world().map.visibility.resolved(0, NODE_B),
        Some(0.0)
    );

    let transcript = common::recorded(&mut session)?;
    let (session, digest) = common::replay_to(changing_session()?, &transcript, 140)?;
    assert_eq!(digest, before_digest);
    assert_eq!(session.generation(), generation);
    assert_eq!(session.prepared().identity, identity);
    assert_eq!(session.world().map.displayed, Some(MAP_A));
    assert_eq!(
        session.world().map.slots.slots()[0]
            .resource
            .map(|resource| (resource.map, resource.disk.map(|disk| disk.0))),
        Some((MAP_A, Some(710)))
    );
    assert_eq!(
        session.world().map.visibility.resolved(0, NODE_A),
        Some(0.0)
    );
    assert_eq!(session.world().map.visibility.resolved(0, NODE_B), None);
    assert_eq!(
        session
            .history()
            .peek(Tick(140))
            .map(|snapshot| snapshot.digest()),
        Some(before_picture)
    );

    let (session, digest) = common::replay_to(changing_session()?, &transcript, 245)?;
    assert_eq!(digest, after_digest);
    assert_eq!(session.generation(), generation);
    assert_eq!(session.prepared().identity, identity);
    assert_eq!(session.world().map.displayed, Some(MAP_B));
    assert_eq!(
        session.world().map.slots.slots()[0]
            .resource
            .map(|resource| (resource.map, resource.disk.map(|disk| disk.0))),
        Some((MAP_B, Some(713)))
    );
    assert_eq!(session.world().map.visibility.resolved(0, NODE_A), None);
    assert_eq!(
        session.world().map.visibility.resolved(0, NODE_B),
        Some(0.0)
    );
    assert_eq!(
        session
            .history()
            .peek(Tick(245))
            .map(|snapshot| snapshot.digest()),
        Some(after_picture)
    );
    Ok(())
}

#[test]
fn a_restore_on_a_map_request_reprepares_the_resident_slot_before_next_run() -> io::Result<()> {
    let mut scripts = BTreeMap::new();
    scripts.insert(MAP_A, map_script(NODE_A, 3, [0.75, 0.5, 0.25]));
    scripts.insert(MAP_B, map_script(NODE_B, 7, [0.25, 0.5, 0.75]));
    let prepared = Arc::new(Mutex::new(BTreeSet::new()));

    let mut words = vec![0, 0];
    words.extend(common::command(0x40, 0, &[MAP_A]));
    words.extend(common::command(0x42, 0x02, &[]));

    for _ in 0..113 {
        words.extend(common::command(0x0f, 0, &[]));
    }
    words.extend(common::command(0x40, 1, &[MAP_B]));
    words.extend(common::command(0x44, 0x33, &[]));
    for _ in 0..180 {
        words.extend(common::command(0x0f, 0, &[]));
    }
    words.extend(common::command(0x00, 0, &[]));

    let start = || {
        let provider = BoundaryMapScripts {
            scripts: scripts.clone(),
            prepared: Arc::clone(&prepared),
        };
        let mut options = common::session_options();
        options.policy = PlaybackPolicy {
            hero_loaded_at_entry: false,
            ..PlaybackPolicy::default()
        };
        PlaybackSession::start(
            common::prepared(common::evd(&words)),
            Box::new(provider),
            options,
        )
    };
    let mut session = start()?;
    session.advance(120)?;
    let saved = common::save(&mut session)?;
    session.advance(60)?;
    let mut session = common::restore(start()?, &saved)?;
    let staged = &session.world().map.slots.slots()[1];
    assert_eq!(u32::from(staged.map), MAP_B);

    prepared
        .lock()
        .map_err(|_| io::Error::other("prepared-map test lock poisoned"))?
        .remove(&MAP_B);
    session.run()?;
    assert!(
        prepared
            .lock()
            .map_err(|_| io::Error::other("prepared-map test lock poisoned"))?
            .contains(&MAP_B),
        "replayed resident slot must be prepared before tick 121"
    );
    session.advance(80)?;
    assert_eq!(session.world().map.displayed, Some(MAP_B));
    Ok(())
}
