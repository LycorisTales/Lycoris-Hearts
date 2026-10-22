use super::*;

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
