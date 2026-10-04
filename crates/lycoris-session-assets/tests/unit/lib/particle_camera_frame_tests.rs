use super::*;
use lycoris_engine::{
    actors::CreateOutcome,
    background::BackgroundLoad,
    checkpoint::WorldState,
    commands::request::{EngineRequest, RequestOrigin},
    particles::{Matrix, frame},
    world::{EventAssets, PlaybackPolicy, World},
};

fn camera(world: lycoris_engine::dynamics::Matrix) -> lycoris_engine::camera_runtime::CameraFrame {
    lycoris_engine::camera_runtime::CameraFrame {
        world,
        eye: [world[0][3], world[1][3], world[2][3]],
        target: [0.0; 3],
        roll: 0.0,
        ratio_27c: 1.0,
        viewport_290: [0.0; 4],
        viewport_2a0: [0.0; 4],
        scale_254: 1.0,
        scale_258: 1.0,
        angle_260: 1.0,
        field_274: 1.0,
        flag_3dd: 0,
        shake_3f0: 0.0,
        shake_3f4: 0.0,
        scale_x: 1.0,
        scale_y: 1.0,
        near_z: 1.0,
    }
}

fn actor_rotation(world: &World, actor: lycoris_engine::actors::ActorId) -> io::Result<[f32; 4]> {
    world
        .actors
        .get(actor)
        .and_then(|actor| actor.billboards.rotations().find(|entry| entry.node == 9))
        .map(|entry| entry.rotation)
        .ok_or_else(|| io::Error::other("original P_Drkbolt01 camera owner absent"))
}

type FrameState = ([f32; 4], [f32; 4], Matrix, Matrix, String);

fn state(world: &World, actor: lycoris_engine::actors::ActorId) -> io::Result<FrameState> {
    let actor_owner = world
        .actor_particle_owners
        .iter()
        .find(|owner| owner.actor == actor)
        .ok_or_else(|| io::Error::other("original actor particle tree not admitted"))?;
    let actor_pack = actor_owner
        .pack
        .as_ref()
        .ok_or_else(|| io::Error::other("original actor pack missing"))?;
    let actor_slot = actor_pack
        .tree
        .iter()
        .position(|entry| entry.node_index == 9)
        .ok_or_else(|| io::Error::other("original actor emitter9 absent"))?;
    let map_owner = world
        .map_particle_owner
        .as_ref()
        .ok_or_else(|| io::Error::other("original map particle tree not admitted"))?;
    let map_slot = map_owner
        .pack
        .tree
        .iter()
        .position(|entry| entry.node_index == 59)
        .ok_or_else(|| io::Error::other("original map emitter59 absent"))?;
    Ok((
        actor_rotation(world, actor)?,
        map_owner
            .locals
            .get(59)
            .ok_or_else(|| io::Error::other("original map local59 absent"))?
            .rotation,
        world.particles.emitters[actor_owner.emitters[actor_slot]]
            .frame
            .emitter,
        world.particles.emitters[map_owner.emitters[map_slot]]
            .frame
            .emitter,
        world.seeded_digest("original-usa-particle-camera-frame".into()),
    ))
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH original USA source"]
fn usa_actor_1152_and_map_517_camera_frames_use_admitted_names_hierarchy_and_replay()
-> io::Result<()> {
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, build, _) = SourceAssets::open(Path::new(&path))?;
    assert_eq!(build, GameBuild::Usa);
    assets.prepare_battle_character_models(&[(1152, 1)])?;
    assets.prepare_map(517, &mut || false)?;
    let actor_pack = assets
        .actor_particle_pack(DiskIndex(1663), Some(1))?
        .ok_or_else(|| io::Error::other("original 1663#0.1/1~0 particle pack absent"))?;
    let actor_slot = actor_pack
        .tree
        .iter()
        .position(|entry| entry.node_index == 9)
        .ok_or_else(|| io::Error::other("original P_Drkbolt01 emitter absent"))?;
    assert_eq!(actor_pack.tree[actor_slot].camera_frame_flags, 0x380);
    let hierarchy = actor_pack
        .camera_hierarchy
        .as_ref()
        .ok_or_else(|| io::Error::other("original actor camera hierarchy absent"))?;
    let authored_actor = hierarchy.nodes[9].local;

    let map_pack = assets
        .map_particle_pack(517)?
        .ok_or_else(|| io::Error::other("original 723/3~0 particle pack absent"))?;
    let map_slot = map_pack
        .tree
        .iter()
        .position(|entry| entry.node_index == 59)
        .ok_or_else(|| io::Error::other("original P_light01 emitter absent"))?;
    assert_eq!(map_pack.tree[map_slot].camera_frame_flags, 0x100);
    assert!(map_pack.names[map_slot].starts_with(b"P_light01"));
    assert!(map_pack.camera_hierarchy.is_some());

    let mut policy = PlaybackPolicy::default();
    policy.particle_unsupported_tree_skip = false;
    let mut world = World::new(build, policy);
    world.execute(
        &mut assets,
        EngineRequest::BackgroundLoad {
            origin: RequestOrigin {
                tick: 1,
                slot: 0,
                mode: 1,
                script: 1,
            },
            request: BackgroundLoad {
                slot: 0,
                map: 517,
                option: false,
            },
        },
    )?;
    assert_eq!(world.map.displayed, Some(517));
    let CreateOutcome::Created(actor) = world.actors.create(
        1152,
        0,
        lycoris_engine::placement::character_file(1152, build),
        0,
    )?
    else {
        return Err(io::Error::other("original actor shell not created"));
    };
    let entry = world
        .actors
        .get_mut(actor)
        .ok_or_else(|| io::Error::other("original actor shell lost"))?;
    entry.data_attached = true;
    entry.modelling_selector = Some(1);
    // Keep this bounded to native particle Run and real provider admission;
    // the hidden character does not start an unrelated AI or field walk.
    entry.render.no_render = true;
    entry.placement.position = lycoris_engine::placement::Vector3::new(20.0, -30.0, 40.0);
    let first_world =
        lycoris_engine::dynamics::root_matrix([0.2, -0.4, 0.3], [100.0, -200.0, 300.0]);
    world.camera_system.frame = Some(camera(first_world));
    world.run_actors_with_scripts(&mut assets, 0.0, None)?;
    let first = state(&world, actor)?;
    assert_eq!(
        first.0,
        frame::camera_rotation(
            authored_actor.rotation,
            frame::CameraFrame::from_world(&first_world).euler,
            0x380
        )?
    );
    let owner = world
        .actor_particle_owners
        .iter()
        .find(|owner| owner.actor == actor)
        .ok_or_else(|| io::Error::other("original actor owner lost"))?;
    assert!(owner.names[9].starts_with(b"P_Drkbolt01"));
    assert!(
        world
            .actors
            .get(actor)
            .is_some_and(|actor| actor.billboards.owns_particle_node(9))
    );
    assert!(
        first
            .2
            .iter()
            .flatten()
            .chain(first.3.iter().flatten())
            .all(|lane| lane.is_finite())
    );
    let map_local = world
        .map_particle_owner
        .as_ref()
        .ok_or_else(|| io::Error::other("map owner lost"))?
        .locals[59];
    let checkpoint = WorldState::capture(&world);
    let second_world = lycoris_engine::dynamics::root_matrix([-0.1, 0.6, -0.2], [-7.0, -8.0, -9.0]);
    world.camera_system.frame = Some(camera(second_world));
    world.run_actors_with_scripts(&mut assets, 0.0, None)?;
    let second = state(&world, actor)?;
    assert_ne!(first.0, second.0);
    assert_ne!(first.1, second.1);
    assert_ne!(first.2, second.2);
    assert_ne!(first.3, second.3);
    let next = world
        .map_particle_owner
        .as_ref()
        .ok_or_else(|| io::Error::other("map owner lost"))?
        .locals[59];
    assert_eq!(next.position, map_local.position);
    assert_eq!(next.scale, map_local.scale);
    checkpoint.restore(&mut world)?;
    assert_eq!(state(&world, actor)?, first);
    world.camera_system.frame = Some(camera(second_world));
    world.run_actors_with_scripts(&mut assets, 0.0, None)?;
    assert_eq!(state(&world, actor)?, second);
    eprintln!(
        "PA04 original actor1663/node9 flags380 and map723/node59 flags100 admitted and replayed"
    );
    Ok(())
}
