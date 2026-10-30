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
            effect: Some(first),
            registration: 1,
            mosaic: MyopiaMosaic::new(true, false),
        },
        MyopiaFilter {
            owner: second,
            effect: Some(second),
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

fn controlled_hero(world: &mut World, actor: ActorId) -> io::Result<()> {
    let order = crate::combat::setup::BattleOrder {
        character: 1,
        instance: 0,
        stand: 0,
        placement_a: 0,
        placement_b: 0,
        placement_c: 0,
        flags: crate::combat::setup::OrderFlags(0),
    };
    let character = crate::combat::character::BattleCharacter::new(
        actor,
        order,
        crate::combat::character::CharacterParameters {
            hp: 100,
            hp_max: 100,
            damage: crate::combat::damage::DamageStats::base_parameter(),
            volty: 0,
            ailment: 8,
        },
        crate::combat::action::ActionState::new(true, [0xff; 5], 0),
    )?;
    world.battle.characters.push(character);
    Ok(())
}

#[test]
fn myopia_filter_belongs_to_the_controller_not_to_its_effect() -> io::Result<()> {
    use crate::combat::ailments::{AilmentControl, AilmentOp};
    // USA Myopia::Process stage0 (3B1D80..3B1E34) builds the current hero's
    // filter without testing controller +0xC, and SetNeglect (3B1CA8) tests
    // only the filter +0x28. A NULL effect must not cost the screen mosaic.
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let owner = actor(&mut world, 4014)?;
    controlled_hero(&mut world, owner)?;
    let mut control = AilmentControl::new(8, false)?;
    assert!(control.effect.is_none());
    world.battle_ailment_class_visual(
        &mut NoAssets,
        owner,
        &mut control,
        AilmentOp::VisualSetup(8),
    )?;
    assert_eq!(world.battle.myopia.filters.len(), 1);
    assert_eq!(world.battle.myopia.filters[0].effect, None);
    world.battle_myopia_mosaic_run(false);
    world.battle_myopia_mosaic_run(false);
    assert!(world.battle_myopia_frame().is_some());
    world.battle_ailment_class_visual(
        &mut NoAssets,
        owner,
        &mut control,
        AilmentOp::VisualNeglect(true),
    )?;
    assert!(world.battle_myopia_frame().is_none());
    world.battle_ailment_class_visual(
        &mut NoAssets,
        owner,
        &mut control,
        AilmentOp::VisualNeglect(false),
    )?;
    assert!(world.battle_myopia_frame().is_some());
    // A later controller's stage0 builds a fresh filter (DeleteThis 3B2250
    // always deleted the earlier one), restarting the two-Run draw delay.
    let first = world.battle.myopia.filters[0].registration;
    let mut next = AilmentControl::new(8, false)?;
    world.battle_ailment_class_visual(
        &mut NoAssets,
        owner,
        &mut next,
        AilmentOp::VisualSetup(8),
    )?;
    assert_eq!(world.battle.myopia.filters.len(), 1);
    assert_ne!(world.battle.myopia.filters[0].registration, first);
    assert!(world.battle_myopia_frame().is_none());
    // A non-hero owner never receives a filter.
    world.battle.character_mut(owner).unwrap().controlled_hero = false;
    world.battle_ailment_class_visual(
        &mut NoAssets,
        owner,
        &mut next,
        AilmentOp::VisualSetup(8),
    )?;
    assert!(world.battle.myopia.filters.is_empty());
    Ok(())
}

fn identity_camera() -> crate::camera_runtime::CameraFrame {
    crate::camera_runtime::CameraFrame {
        world: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ],
        eye: [0.0; 3],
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
        near_z: 10.0,
        centre_284: None,
        centre_288: None,
        depth_3cc: None,
        depth_3d0: None,
        context_3dc: None,
    }
}

#[test]
fn myopia_cure_without_a_particle_tree_still_registers_its_task() -> io::Result<()> {
    use crate::combat::ailments::{AilmentControl, AilmentOp};
    // USA DeleteThis(true) (3B21D0..3B21F4) builds the synchronizer for any
    // effect character. Its constructor edits only the particles the handler
    // holds (SearchParticle/SearchNext 3B1638..3B1684, SearchName 3B16C0,
    // NULL skip 3B16D0) and registers the task regardless (3B18E8..3B1920):
    // a refused or absent tree is skipped, never an error that stops the frame.
    for refused in [true, false] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let owner = actor(&mut world, 4014)?;
        let effect = actor(&mut world, 4015)?;
        controlled_hero(&mut world, owner)?;
        world.camera_system.frame = Some(identity_camera());
        let entry = world.actors.get_mut(effect).unwrap();
        entry.data_attached = true;
        if refused {
            let disk = entry
                .file
                .map(|file| file.disk)
                .ok_or_else(|| io::Error::other("effect fixture has no package"))?;
            let selector = entry.modelling_selector;
            world.record_empty_actor_particle_tree(effect, disk, selector, true);
        } else {
            // An attached handler whose package cannot be read has no tree.
            entry.file = None;
        }
        let mut control = AilmentControl::new(8, false)?;
        control.effect = Some(effect);
        world.battle_ailment_class_visual(
            &mut NoAssets,
            owner,
            &mut control,
            AilmentOp::VisualCure(8),
        )?;
        assert_eq!(world.battle.myopia.cures.len(), 1);
        let task = &world.battle.myopia.cures[0];
        assert_eq!(task.effect, effect);
        assert!(task.frozen_engine_frames.is_empty());
        assert_eq!(task.selected_emitter, None);
        // Run (3B5850) only repositions the effect in front of the camera.
        world.battle_myopia_cure_run()?;
        assert_eq!(world.battle.myopia.cures.len(), 1);
    }
    Ok(())
}
