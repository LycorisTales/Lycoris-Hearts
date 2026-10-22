use super::LoadingWaits;

#[test]
fn animation_loading_checks_linked_equipment_by_identity_with_full_load_mask() {
    let mut world =
        crate::world::World::new_session(lycoris_core::GameBuild::Usa, Default::default());
    let crate::actors::CreateOutcome::Created(equipment) =
        world.actors.create(2001, (304 << 8) | 7, None, 0).unwrap()
    else {
        panic!("equipment required");
    };
    world.actors.get_mut(equipment).unwrap().shared_model_load = Some(1);
    assert!(!super::animations_loading(&world), "no live person owner");
    let crate::actors::CreateOutcome::Created(person) =
        world.actors.create(304, 23, None, 0).unwrap()
    else {
        panic!("person required");
    };
    assert!(world.actors.get(equipment).unwrap().attachment.is_none());
    for flags in [1, 2, 0x200] {
        world.actors.get_mut(equipment).unwrap().shared_model_load = Some(flags);
        assert!(super::animations_loading(&world), "linked flags{flags:#x}");
    }
    world.actors.get_mut(equipment).unwrap().shared_model_load = Some(1);
    world.actors.get_mut(equipment).unwrap().packed = (305 << 8) | 7;
    assert!(!super::animations_loading(&world), "different packed owner");
    world.actors.get_mut(person).unwrap().number = 305;
    assert!(
        !super::animations_loading(&world),
        "305 is outside person range"
    );
    world.actors.get_mut(person).unwrap().number = 304;
    world.actors.get_mut(equipment).unwrap().packed = (304 << 8) | 255;
    assert!(
        super::animations_loading(&world),
        "low identity byte is ignored"
    );
    world.actors.get_mut(equipment).unwrap().shared_model_load = Some(0x400);
    assert!(!super::animations_loading(&world), "load mask ends at03FF");
    let action = crate::world::action_files::ActionBinding {
        key: crate::character_files::CharacterFileKey::action(2001, 1),
        pending: true,
    };
    world.action_bindings.insert(person, action);
    assert!(
        !super::animations_loading(&world),
        "person action alone is excluded"
    );
    world.action_bindings.insert(equipment, action);
    assert!(
        super::animations_loading(&world),
        "linked action bit1 holds"
    );
    world.action_bindings.get_mut(&equipment).unwrap().pending = false;
    assert!(
        !super::animations_loading(&world),
        "action attachment completed"
    );
}

/// A wait that holds for three Runs and then settles reports exactly three
/// held Runs, the tick it was installed on and the tick it settled.
#[test]
fn a_wait_counts_the_runs_it_cost_the_script() {
    let mut waits = LoadingWaits::default();
    let mut progress = crate::wait::LoadingProgress::default();
    for (held, tick) in (10..13u64).enumerate() {
        assert_eq!(progress.held_runs as usize, held);
        waits.record_wait(&mut progress, tick, 0x0418, 0x0418, 0, 0);
    }
    waits.record_wait(&mut progress, 13, 0x0418, 0, 0, 0x0418);
    let wait = &waits.waits()[0];
    assert_eq!(wait.hold_runs, 3);
    assert_eq!(wait.first_tick, 10);
    assert_eq!(wait.settled_tick, Some(13));
    assert_eq!(wait.policy_settled_bits, 0x0418);
    assert_eq!(waits.hold_runs, 3);
    assert_eq!(waits.checks, 4);
    // A later wait on the same mask opens a new row.
    progress = Default::default();
    waits.record_wait(&mut progress, 40, 0x0418, 0, 0, 0x0418);
    assert_eq!(waits.waits().len(), 2);
    assert_eq!(waits.waits()[1].first_tick, 40);
}
