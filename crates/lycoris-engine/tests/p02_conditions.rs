//! Focused P02 condition acceptance against slot-qualified world hooks.
use lycoris_core::GameBuild;
use lycoris_engine::{
    actors::CreateOutcome,
    condition::BaseResult,
    defaults::ScriptDefaults,
    event_values::ScriptValues,
    interpreter::{ConditionSlots, ScriptHost, ScriptSlot},
    movement::GroundHit,
    placement::Vector3,
    script::Cursor,
    trigger_entry::StandPose,
    wait::TRIGGER_SLOTS,
    world::{EventAssets, PlaybackPolicy, World, WorldHost},
};
use std::io;

fn slot() -> ScriptSlot {
    ScriptSlot {
        invocation: std::sync::Arc::new(()),
        index: 0,
        defaults: ScriptDefaults {
            status: 0x40,
            character: 1,
            variant: 0,
            object_name: [0; 16],
        },
        values: ScriptValues {
            local: [0; 10],
            mode: 0,
        },
        script_number: 1,
        payload: None,
        cursor: Cursor(None),
        word_2c: 0,
        last_signal: None,
        schedule_percent: 0.0,
        pause_mask: 0,
        triggers: [None; TRIGGER_SLOTS],
        float_slot: [0; 4],
        angle_slot: [0; 4],
    }
}

#[derive(Default)]
struct MapAssets {
    probes: Vec<(u32, u32)>,
}
impl EventAssets for MapAssets {
    fn map_stand_position(&mut self, map: u32, index: u32) -> io::Result<Option<StandPose>> {
        self.probes.push((map, index));
        Ok((map == 303 && matches!(index, 7 | 8)).then_some(StandPose {
            authored: [30.0, 40.0, 0.0],
            rotation: [0.0; 3],
            empty: index == 8,
        }))
    }
    fn has_landscape(&mut self, map: u32) -> bool {
        map == 303
    }
    fn ground_height(&mut self, _: Option<u32>, _: [f32; 3]) -> io::Result<Option<GroundHit>> {
        Ok(Some(GroundHit {
            height: 120.0,
            accepted: true,
            payload: 0,
            group: 0,
            land_event: 0,
            camera_payload: 0,
        }))
    }
}

fn actor(
    world: &mut World,
    number: u32,
    variant: u32,
    position: Vector3,
    land: u32,
) -> io::Result<()> {
    let CreateOutcome::Created(id) = world.actors.create(number, variant, None, 0)? else {
        return Err(io::Error::other("actor creation refused"));
    };
    let actor = world
        .actors
        .get_mut(id)
        .ok_or_else(|| io::Error::other("actor missing"))?;
    actor.placement.position = position;
    actor.floor.land_normal = land;
    actor.data_attached = true;
    Ok(())
}

fn ask(
    world: &mut World,
    assets: &mut MapAssets,
    base: u8,
    w0: u32,
    w1: u32,
    slot: &ScriptSlot,
) -> Option<BaseResult> {
    let slots = [slot.clone()];
    let view = ConditionSlots::new(&slots, 0);
    WorldHost { world, assets }.condition_base(base, w0, w1, &view)
}

#[test]
fn character_local_and_variant_byte_reach_world_conditions() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = MapAssets::default();
    let mut seed = lycoris_engine::game_state::SessionSeed::blank(
        GameBuild::Usa,
        "p02-character-abstraction".into(),
        std::sync::Arc::from(vec![0; lycoris_engine::game_state::ITEM_PARAMETER_BYTES]),
    )?;
    seed.ready_mut()
        .unwrap()
        .state
        .config
        .set_party([22, 0, 0, 0, 0]);
    world.install_session_seed(seed.ready().unwrap().clone());
    world.map.displayed = Some(303);
    world.field_active = true;
    actor(&mut world, 22, 3, Vector3::new(0.0, 20.0, 0.0), 9)?;
    let mut caller = slot();
    caller.values.local[0] = 22 | (3 << 16);
    caller.values.local[1] = 3;
    actor(&mut world, 23, 0, Vector3::new(10.0, 20.0, 0.0), 0)?;
    world
        .actors
        .get_mut(world.actors.find(22, 3).unwrap())
        .unwrap()
        .placement
        .posture
        .yaw = std::f32::consts::FRAC_PI_2;
    world.persons.initialized = true;
    world.persons.get_mut(22).unwrap().map = 303;
    world.persons.get_mut(22).unwrap().list = 7;
    // Local 9953 supplies both number and variant.
    assert_eq!(
        ask(&mut world, &mut assets, 0x0e, 9953, 0, &caller)
            .unwrap()
            .ret,
        1
    );
    assert_eq!(
        ask(&mut world, &mut assets, 0x0e, 9901 | (3 << 16), 0, &caller)
            .unwrap()
            .ret,
        1
    );
    assert_eq!(
        (9907..=9911)
            .filter(|&code| {
                ask(&mut world, &mut assets, 0x0e, code | (3 << 16), 0, &caller)
                    .is_some_and(|result| result.ret == 1)
            })
            .count(),
        1,
        "ranked party forms contain the same one live member"
    );
    world.talk.snapshot.speaker = Some((
        0,
        lycoris_engine::message::SpeakerEntry {
            character: 22,
            variant: 0,
        },
    ));
    assert_eq!(
        ask(&mut world, &mut assets, 0x0e, 9906 | (3 << 16), 0, &caller)
            .unwrap()
            .ret,
        1
    );
    assert_eq!(
        ask(&mut world, &mut assets, 0x0b, 9953, 9, &caller)
            .unwrap()
            .left,
        9
    );
    assert_eq!(
        ask(&mut world, &mut assets, 0x12, 9953, 100, &caller)
            .unwrap()
            .left,
        100
    );
    assert_eq!(
        ask(
            &mut world,
            &mut assets,
            0x06,
            (23 << 24) | 9953,
            10 << 16,
            &caller
        )
        .unwrap()
        .ret,
        1
    );
    assert_eq!(
        ask(
            &mut world,
            &mut assets,
            0x09,
            (23 << 24) | 9953,
            0x10a0_0000,
            &caller
        )
        .unwrap()
        .ret,
        1
    );
    // Missing subject returns false before an unowned equipment target is read.
    assert_eq!(
        ask(
            &mut world,
            &mut assets,
            0x09,
            (0xde << 24) | 999,
            0x1000_0026,
            &caller
        )
        .unwrap()
        .ret,
        0
    );
    assert_eq!(
        ask(&mut world, &mut assets, 0x0c, 9953, 303, &caller)
            .unwrap()
            .ret,
        1
    );
    assert_eq!(
        ask(&mut world, &mut assets, 0x0d, 9953, 7, &caller)
            .unwrap()
            .ret,
        1
    );
    // Condition0A qualifies the script search by the same packed local.
    let mut running = slot();
    running.index = 1;
    running.script_number = 77;
    running.defaults.character = 22;
    running.defaults.variant = 3;
    let slots = [caller.clone(), running];
    let view = ConditionSlots::new(&slots, 0);
    assert_eq!(
        WorldHost {
            world: &mut world,
            assets: &mut assets
        }
        .condition_base(0x0a, 9953, 0x4000_004d, &view)
        .unwrap()
        .ret,
        1
    );
    // Variant byte 235 reads local[1]'s low byte (200..239 reverse map).
    assert_eq!(
        ask(&mut world, &mut assets, 0x0e, 22 | (235 << 16), 0, &caller)
            .unwrap()
            .ret,
        1
    );
    Ok(())
}

#[test]
fn item_count_resolves_character_local_before_person_lookup() -> io::Result<()> {
    use lycoris_engine::game_state::{ITEM_PARAMETER_BYTES, SessionSeed};
    use std::sync::Arc;
    let seed = SessionSeed::blank(
        GameBuild::Usa,
        "p02-item-abstraction".into(),
        Arc::from(vec![0; ITEM_PARAMETER_BYTES]),
    )?;
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(
        seed.ready()
            .ok_or_else(|| io::Error::other("seed unavailable"))?
            .clone(),
    );
    let mut assets = MapAssets::default();
    let mut caller = slot();
    caller.values.local[0] = 22;
    // Item zero sums both inventory banks, both empty in the blank seed.
    let result = ask(&mut world, &mut assets, 0x10, 9953, 0, &caller)
        .ok_or_else(|| io::Error::other("item condition unanswered"))?;
    assert_eq!(result.left, 0);
    Ok(())
}

#[test]
fn stand_distance_and_height_use_authored_position() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = MapAssets::default();
    world.map.displayed = Some(303);
    actor(&mut world, 1, 0, Vector3::new(0.0, 0.0, 0.0), 0)?;
    let mut caller = slot();
    caller.values.local[0] = 7;
    // Stand code 7 at bits 24..39: full distance 50, horizontal 30.
    assert_eq!(
        ask(
            &mut world,
            &mut assets,
            0x06,
            (7u32 << 24) | 1,
            0x4000_0000 | (49 << 16),
            &caller
        )
        .unwrap()
        .ret,
        0
    );
    assert_eq!(
        ask(
            &mut world,
            &mut assets,
            0x06,
            (7u32 << 24) | 1,
            0x4000_0000 | (50 << 16),
            &caller
        )
        .unwrap()
        .ret,
        1
    );
    assert_eq!(
        ask(
            &mut world,
            &mut assets,
            0x06,
            (7u32 << 24) | 1,
            0xC000_0000 | (30 << 16),
            &caller
        )
        .unwrap()
        .ret,
        1
    );
    assert_eq!(
        ask(
            &mut world,
            &mut assets,
            0x06,
            ((1000u32 & 0xff) << 24) | 1,
            0x4000_0000 | (50 << 16) | (1000 >> 8),
            &caller
        )
        .unwrap()
        .ret,
        1
    );

    assert_eq!(
        ask(&mut world, &mut assets, 0x12, 0x1000_0007, 80, &caller)
            .unwrap()
            .left,
        80
    );
    assert_eq!(
        ask(&mut world, &mut assets, 0x12, 0x1000_03e8, 80, &caller)
            .unwrap()
            .left,
        80
    );
    caller.float_slot[..3].copy_from_slice(&[30f32.to_bits(), 40f32.to_bits(), 0f32.to_bits()]);
    assert_eq!(
        ask(&mut world, &mut assets, 0x12, 0x1000_03f3, 80, &caller)
            .unwrap()
            .left,
        80
    );
    // 1013 swaps the slot's two vectors.
    caller.angle_slot[..3].copy_from_slice(&[30f32.to_bits(), 40f32.to_bits(), 0f32.to_bits()]);
    assert_eq!(
        ask(&mut world, &mut assets, 0x12, 0x1000_03f5, 80, &caller)
            .unwrap()
            .left,
        80
    );
    // 1010 reads the default character's collision exit, tries +250 then bare.
    world
        .actors
        .get_mut(world.actors.find(1, 0).unwrap())
        .unwrap()
        .floor
        .land_normal = 7 << 16;
    assert_eq!(
        ask(&mut world, &mut assets, 0x12, 0x1000_03f2, 80, &caller)
            .unwrap()
            .left,
        80
    );
    assert!(assets.probes.ends_with(&[(303, 257), (303, 7)]));
    // An empty record returns native -1 for distance. Height's native caller
    // ignores -1 and reads an unspecified stack vector, so it stays unowned.
    assert_eq!(
        ask(
            &mut world,
            &mut assets,
            0x06,
            (8u32 << 24) | 1,
            0x4000_0000 | (50 << 16),
            &caller
        )
        .unwrap()
        .ret,
        0
    );
    assert!(ask(&mut world, &mut assets, 0x12, 0x1000_0008, 80, &caller).is_none());
    assert!(
        ask(&mut world, &mut assets, 0x12, 0x1000_03f4, 80, &caller).is_none(),
        "1012 battle source is P27 state"
    );
    // Local row is a single lookup. A local containing 1000 does not recurse.
    caller.values.local[0] = 1000;
    assert!(ask(&mut world, &mut assets, 0x12, 0x1000_03e8, 80, &caller).is_none());
    assert_eq!(assets.probes.last(), Some(&(303, 1000)));
    Ok(())
}

#[test]
fn all_character_land_scan_short_circuits_and_reads_value_per_candidate() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = MapAssets::default();
    let caller = slot();
    let slots = [caller];
    let normal = ConditionSlots::new(&slots, 0);
    let inverted = ConditionSlots::new(&slots, 0).with_inversion(true);
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut assets,
    };
    assert_eq!(
        host.condition_base(0x0b, 0x1000_0000, 0, &normal)
            .unwrap()
            .ret,
        0
    );
    actor(host.world, 1, 0, Vector3::ZERO, 3)?;
    actor(host.world, 2, 0, Vector3::ZERO, 7)?;
    assert_eq!(
        host.condition_base(0x0b, 0x1000_0000, 7, &normal)
            .unwrap()
            .ret,
        1
    );
    assert_eq!(
        host.condition_base(0x0b, 0x1000_0000, 8, &normal)
            .unwrap()
            .ret,
        0
    );

    assert_eq!(
        host.condition_base(0x0b, 0x1000_0000, 7, &inverted)
            .unwrap()
            .ret,
        1
    );
    let mut reads = 0;
    let mut get = |_id: i32| {
        reads += 1;
        Some(7)
    };
    assert_eq!(
        host.condition_base_with_values(0x0b, 0x9000_0000, 0, &normal, &mut get)
            .unwrap()
            .ret,
        1
    );
    assert_eq!(
        reads, 2,
        "RHS is fetched once for each visited actor until match"
    );
    Ok(())
}
