use super::*;
#[test]
fn native_permission_bits_respect_context_equipment_and_restriction() -> io::Result<()> {
    let mut bytes = vec![0u8; 56];
    bytes[28 + 0x14] = 0x70;
    bytes[28 + 0x15] = 0x80 | 2 | (5 << 3);
    let table = ItemParameters::parse(&bytes, 2)?;
    let item = ItemInfo([1, 0, 4, 0]);
    let field = CampItemActions::project(0, item, table.record(1)?, false, 0);
    assert!(field.can_use && field.can_discard);
    assert_eq!((field.kind, field.target_mode), (7, 5));
    assert!(!CampItemActions::project(0, item, table.record(1)?, true, 0).can_use);
    assert!(
        !CampItemActions::project(0, ItemInfo([1, 0, 4, 1]), table.record(1)?, false, 0)
            .can_discard
    );
    let locked = CampItemActions::project(0, item, table.record(1)?, false, 2);
    assert!(!locked.can_use && !locked.can_discard);
    Ok(())
}
#[test]
fn stacked_discard_is_transactional_and_restores_persistent_aliases() -> io::Result<()> {
    use crate::{
        checkpoint::WorldState,
        game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
        world::PlaybackPolicy,
    };
    use lycoris_core::GameBuild;
    use std::sync::Arc;
    let mut bytes = vec![0u8; ITEM_PARAMETER_BYTES];
    bytes[28 + 0x14] = 0x70;
    bytes[28 + 0x15] = 0x82;
    let mut seed = SessionSeed::blank(GameBuild::Usa, "item-stack".into(), Arc::from(bytes))?;
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_current_character(1);
    ready.state.people.get_mut(1).unwrap().inventory.second[0] = ItemInfo([1, 0, 5, 0]);
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    let mut flags = ready.state.flags.clone();
    let action = world.camp_item_actions(0, &flags)?;
    assert!(!world.commit_camp_item_discard(action, 6, &mut flags)?);
    assert_eq!(world.camp_item_actions(0, &flags)?.quantity, 5);
    assert!(!flags.get(437));
    assert!(world.commit_camp_item_discard(action, 2, &mut flags)?);
    assert_eq!(world.camp_item_actions(0, &flags)?.quantity, 3);
    let checkpoint = WorldState::capture(&world);
    let remaining = world.camp_item_actions(0, &flags)?;
    assert!(world.commit_camp_item_discard(remaining, 3, &mut flags)?);
    checkpoint.restore(&mut world)?;
    let state = &world.session_seed.as_ref().unwrap().state;
    assert_eq!(state.flags, state.config.flags());
    assert!(state.flags.get(437));
    assert_eq!(world.camp_item_actions(0, &state.flags)?.quantity, 3);
    Ok(())
}
#[test]
fn discard_commits_exact_individual_row_and_rejects_stale_selection() -> io::Result<()> {
    use crate::{
        game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
        world::PlaybackPolicy,
    };
    use lycoris_core::GameBuild;
    use std::sync::Arc;
    let mut bytes = vec![0u8; ITEM_PARAMETER_BYTES];
    bytes[28 + 0x14] = 0x10;
    bytes[28 + 0x15] = 0x80;
    bytes[28 + 0x16] = 0x10;
    let mut seed = SessionSeed::blank(GameBuild::Usa, "item-discard".into(), Arc::from(bytes))?;
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_current_character(1);
    let person = ready.state.people.get_mut(1).unwrap();
    person.inventory.second[0] = ItemInfo([1, 0, 1, 1]);
    person.inventory.second[1] = ItemInfo([1, 0, 1, 0]);
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    let mut flags = ready.state.flags.clone();
    let action = world.camp_item_actions(1, &flags)?;
    assert!(world.commit_camp_item_discard(action, 1, &mut flags)?);
    let inventory = &world
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(1)
        .unwrap()
        .inventory;
    assert_eq!(inventory.entries().count(), 1);
    assert!(inventory.get(0).unwrap().equipped());
    assert!(flags.get(437));
    assert!(
        world
            .commit_camp_item_discard(action, 1, &mut flags)
            .is_err()
    );
    Ok(())
}
