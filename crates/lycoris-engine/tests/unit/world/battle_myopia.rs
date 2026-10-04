use super::*;
use crate::particles::{math, parameters};
use lycoris_formats::fisp::LoopMode;

fn actor(world: &mut World, number: u32) -> io::Result<ActorId> {
    match world.actors.create(
        number,
        1,
        placement::character_file(number, GameBuild::Usa),
        0,
    )? {
        CreateOutcome::Created(actor) => Ok(actor),
        _ => Err(io::Error::other("Myopia fixture actor allocation")),
    }
}
fn matrix(x: f32) -> Matrix {
    let mut result = math::IDENTITY;
    result[3][0] = x;
    result
}
fn digest(state: &BattleMyopia) -> Vec<u32> {
    let mut words = Vec::new();
    state.fold_digest(&mut |word| words.push(word));
    words
}

#[test]
fn native_mosaic_tasks_keep_creation_order_pause_and_independent_clear() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let first = actor(&mut world, 4014)?;
    let second = actor(&mut world, 4015)?;
    world.battle.myopia.filters = vec![
        MyopiaFilter {
            owner: first,
            effect: first,
            registration: 1,
            mosaic: MyopiaMosaic::new(true, false),
        },
        MyopiaFilter {
            owner: second,
            effect: second,
            registration: 2,
            mosaic: MyopiaMosaic::new(false, false),
        },
    ];
    world.battle_myopia_mosaic_run(true);
    assert!(world.battle_myopia_frame().is_none());
    world.battle_myopia_mosaic_run(true);
    assert_eq!(
        world
            .battle_myopia_frame()
            .unwrap()
            .intensities()
            .collect::<Vec<_>>(),
        [0.0, 1.0]
    );
    let saved = world.battle.myopia.clone();
    assert_eq!(digest(&saved), digest(&world.battle.myopia));
    world.battle_myopia_neglect(first, true);
    assert_eq!(
        world
            .battle_myopia_frame()
            .unwrap()
            .intensities()
            .collect::<Vec<_>>(),
        [1.0]
    );
    world.battle_myopia_clear(second);
    assert!(world.battle_myopia_frame().is_none());
    world.battle_myopia_neglect(first, false);
    assert_eq!(world.battle_myopia_frame().unwrap().intensity, 0.0);
    world.battle_myopia_clear(first);
    assert!(world.battle.myopia.filters.is_empty());
    assert_ne!(digest(&saved), digest(&world.battle.myopia));
    Ok(())
}

#[test]
fn usa_3b1654_cure_engine_detachment_refreshes_earlier_together_slot() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let effect = actor(&mut world, 4014)?;
    let mut raw = vec![0; parameters::PAYLOAD_BYTES];
    raw[parameters::offsets::VERSION] = parameters::VERSION;
    raw[parameters::offsets::POOL_SIZE..parameters::offsets::POOL_SIZE + 4]
        .copy_from_slice(&1u32.to_le_bytes());
    let params = parameters::decode(&raw, &mut Vec::new())?.unwrap();
    let frozen = world
        .particles
        .add_emitter(params.clone(), Vec::new(), LoopMode::Restart)?;
    let selected = world
        .particles
        .add_emitter(params.clone(), Vec::new(), LoopMode::Restart)?;
    let mut together_params = params;
    together_params.together = true;
    let together = world
        .particles
        .add_emitter(together_params, Vec::new(), LoopMode::Restart)?;
    world.particles.attach(together, frozen)?;
    world.particles.set_live_frame(together, matrix(1.0), None);
    world
        .particles
        .set_live_frame(frozen, matrix(100.0), Some(matrix(100.0)));
    world
        .particles
        .set_live_frame(selected, matrix(300.0), Some(matrix(300.0)));
    world.actor_particle_owners.push(ActorParticleOwner {
        actor: effect,
        disk: world.actors.get(effect).unwrap().file.unwrap().disk,
        selector: None,
        pack: None,
        particle_tree_refused: false,
        emitters: vec![together, frozen, selected],
        names: Vec::new(),
        skeleton: None,
        track_nodes: Vec::new(),
        track_clip: None,
        particle_pose_sample: u64::MAX,
        drives: Vec::new(),
    });
    world.battle.myopia.cures.push(MyopiaCureSynchronizer {
        effect,
        frozen_engine_frames: vec![(1, matrix(10.0)), (2, matrix(20.0))],
        selected_emitter: Some(2),
    });
    let retained = world.battle.myopia.clone();
    world.battle_myopia_particle_frame(0);
    assert_eq!(
        world.particles.engines[world.particles.emitters[frozen].engine].matrix,
        matrix(10.0)
    );
    assert_eq!(
        world.particles.engines[world.particles.emitters[selected].engine].matrix,
        matrix(300.0)
    );
    assert_eq!(
        world.particles.emitters[together].frame.engine_inverse,
        math::inverse(&matrix(10.0))
    );
    assert_eq!(
        world.particles.emitters[selected].frame.engine_inverse,
        math::inverse(&matrix(300.0))
    );
    assert_eq!(digest(&retained), digest(&world.battle.myopia));
    // The renderer hook continues restoring the frozen engine on later poses.
    world
        .particles
        .set_live_frame(frozen, matrix(500.0), Some(matrix(500.0)));
    world.battle_myopia_particle_frame(0);
    assert_eq!(
        world.particles.emitters[together].frame.engine_inverse,
        math::inverse(&matrix(10.0))
    );
    Ok(())
}
