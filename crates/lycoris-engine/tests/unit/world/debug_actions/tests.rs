use super::*;
use crate::{
    actors::{ActorId, CreateOutcome},
    background::{BackgroundSlot, BackgroundSlots},
    checkpoint::WorldState,
    flags::EventFlags,
    game_state::SessionSeed,
    rng::EngineRandom,
    trigger_entry::StandPose,
    world::{MapResource, PlaybackPolicy},
};
use lycoris_core::GameBuild;

#[derive(Default)]
struct Assets {
    maps: Vec<u16>,
    checked: Vec<u16>,
    stands: std::collections::BTreeMap<u32, StandPose>,
}
impl EventAssets for Assets {
    // Debug stand/map fixtures supply no raw RBAD or SAF controllers.
    crate::world::background_global::empty_controller_fixture!();
    fn debug_map_exists(&mut self, map: u16) -> io::Result<bool> {
        self.checked.push(map);
        Ok(self.maps.contains(&map))
    }
    fn map_stand_position(&mut self, _: u32, index: u32) -> io::Result<Option<StandPose>> {
        Ok(self.stands.get(&index).copied())
    }
    fn script_file_ready(&mut self, _: i32) -> io::Result<Option<bool>> {
        Ok(Some(true))
    }
}

fn fixture() -> io::Result<(World, Interpreter, ActorId)> {
    let seed = SessionSeed::blank(
        GameBuild::Debug,
        "debug-runtime-test".into(),
        vec![0; crate::game_state::ITEM_PARAMETER_BYTES].into(),
    )?;
    let mut world = World::new(GameBuild::Debug, PlaybackPolicy::default());
    world.install_session_seed(seed.ready().unwrap().clone());
    world.policy.current_character = 1;
    world.map.displayed = Some(754);
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
        map: if index == 0 { 754 } else { 0 },
        status: if index == 0 { 0x40 } else { 0 },
        flags: 0,
        resource: (index == 0).then_some(MapResource {
            map: 754,
            disk: None,
            serial: 1,
        }),
    }));
    crate::world::background_global::attach_owner(
        &mut world.map.background_globals,
        world.map.slots.slots()[0].resource.unwrap(),
        &crate::world::background_global::PreparedRbad::Absent,
    )?;
    let CreateOutcome::Created(hero) = world.actors.create(1, 0, None, 0)? else {
        panic!("hero");
    };
    let actor = world.actors.get_mut(hero).unwrap();
    actor.placement.position = Vector3::new(123.75, -45.5, 789.9);
    actor.placement.posture = Posture {
        pitch: 0.4,
        yaw: 0.8,
        roll: -0.3,
    };
    actor.rotate.set_chara_posture(actor.placement.posture);
    let interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    Ok((world, interpreter, hero))
}

#[test]
fn runtime_checkpoint_restores_camera_stand_and_pending_map_digest() -> io::Result<()> {
    let (mut world, mut interpreter, _) = fixture()?;
    let mut assets = Assets::default();
    assets.stands.insert(
        0,
        StandPose {
            authored: [1.0, 2.0, 3.0],
            rotation: [0.0; 3],
            empty: false,
        },
    );
    world
        .camera_system
        .system
        .set_camera_position([0.0, 0.0, -9000.0]);
    world.camera_system.system.set_target_position([0.0; 3]);
    for command in [
        DebugMenuCommand::BeginStandPositions,
        DebugMenuCommand::ToggleFreeCamera,
        DebugMenuCommand::ChangeMap(999),
        DebugMenuCommand::ToggleProcessingStatus,
    ] {
        world.apply_debug_menu_command(&mut assets, &mut interpreter, command)?;
    }
    world.run_debug_free_camera(Ps2PadState::default(), 1.0);
    world.run_debug_free_camera(
        Ps2PadState {
            connected: true,
            held: pad::UP,
            ..Default::default()
        },
        1.0,
    );
    let before = world.seeded_digest("debug-actions".into());
    let checkpoint = WorldState::capture(&world);
    assert!(
        checkpoint.debug_runtime.retained_bytes() >= 256 * std::mem::size_of::<Option<StandPose>>()
    );
    world.debug_runtime = Default::default();
    assert_ne!(before, world.seeded_digest("debug-actions".into()));
    checkpoint.restore(&mut world)?;
    assert_eq!(world.debug_runtime, checkpoint.debug_runtime);
    assert_eq!(before, world.seeded_digest("debug-actions".into()));
    Ok(())
}
