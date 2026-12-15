use super::*;

fn actor(actors: &mut ActorStore, number: u32, packed: u32, attached: bool) -> ActorId {
    let id = match actors.create(number, packed, None, 0) {
        Ok(crate::actors::CreateOutcome::Created(id)) => id,
        other => panic!("creation failed: {other:?}"),
    };
    if let Some(actor) = actors.get_mut(id) {
        actor.data_attached = attached;
    }
    id
}

#[test]
fn check_one_uses_the_exact_exemptions_and_empty_list_rule() {
    let mut actors = ActorStore::new();
    let entered = actor(&mut actors, 1, 0, true);
    let missing = actor(&mut actors, 2092, 0, true);
    let no_data = actor(&mut actors, 2093, 0, false);
    let exempt_id = actor(&mut actors, 4001, 0, true);
    let exempt_variant = actor(&mut actors, 2094, 0x100, true);
    let parented = actor(&mut actors, 2095, 0, true);
    if let Some(actor) = actors.get_mut(parented) {
        actor.attachment = Some(Attachment::CharacterBone {
            parent: entered,
            bone: [0; 16],
            transform: Default::default(),
        });
    }
    let mut manager = EventLeaveManager::default();
    manager.field_run(&mut actors, true);
    assert!(actors.iter().all(|actor| !actor.render.no_render));
    manager.add(1, 0);
    manager.field_run(&mut actors, true);
    assert!(
        actors
            .get(missing)
            .is_some_and(|actor| actor.render.no_render)
    );
    for id in [entered, no_data, exempt_id, exempt_variant, parented] {
        assert!(actors.get(id).is_some_and(|actor| !actor.render.no_render));
    }
}

#[test]
fn showing_a_parent_does_not_readmit_an_excluded_child() -> std::io::Result<()> {
    let mut actors = ActorStore::new();
    let parent = actor(&mut actors, 1, 0, true);
    let mut manager = EventLeaveManager::default();
    manager.add(1, 0);
    manager.field_run(&mut actors, true);

    // Both models have the same number. Only the scripted one was excluded
    // before parenting; the equipment variant is exempt from that decision.
    let scripted = actor(&mut actors, 3001, 0, true);
    let equipped = actor(&mut actors, 3001, 0x1000_0101, true);
    for child in [scripted, equipped] {
        manager.character_attach(&mut actors, child);
        actors.set_attachment_native(
            child,
            Some(Attachment::CharacterBone {
                parent,
                bone: [0; 16],
                transform: Default::default(),
            }),
        )?;
        manager.character_parent_changed();
    }
    manager.field_run(&mut actors, true);
    assert_eq!(
        manager.slots[usize::from(scripted.index)],
        DECIDED | LEFT | MANAGER_HID
    );
    assert_eq!(
        manager.slots[usize::from(equipped.index)],
        ATTACHED_DURING_EVENT
    );

    actors.set_no_render_with_children(parent, false);
    assert!(!actors.get(scripted).unwrap().render.no_render);
    manager.character_run(&mut actors, scripted);
    manager.character_run(&mut actors, equipped);
    assert!(actors.get(scripted).unwrap().render.no_render);
    assert!(actors.get(scripted).unwrap().event_leave_paused);
    assert!(!actors.get(equipped).unwrap().render.no_render);
    assert!(!actors.get(equipped).unwrap().event_leave_paused);

    manager.field_run(&mut actors, false);
    assert!(!actors.get(scripted).unwrap().render.no_render);
    assert!(!actors.get(scripted).unwrap().event_leave_paused);
    assert_eq!(actors.children_native(parent).len(), 2);
    Ok(())
}

#[test]
fn detaching_a_child_rechecks_membership_without_losing_hide_ownership() -> std::io::Result<()> {
    let mut actors = ActorStore::new();
    let parent = actor(&mut actors, 1, 0, true);
    let child = actor(&mut actors, 2, 0, true);
    let mut manager = EventLeaveManager::default();
    manager.add(1, 0);
    manager.field_run(&mut actors, true);
    actors.set_attachment_native(
        child,
        Some(Attachment::CharacterBone {
            parent,
            bone: [0; 16],
            transform: Default::default(),
        }),
    )?;
    manager.character_parent_changed();
    manager.add(2, 0);
    manager.field_run(&mut actors, true);
    assert!(actors.get(child).unwrap().render.no_render);

    actors.set_attachment_native(child, None)?;
    manager.character_parent_changed();
    manager.field_run(&mut actors, true);
    assert!(!actors.get(child).unwrap().render.no_render);
    assert!(!actors.get(child).unwrap().event_leave_paused);
    Ok(())
}

#[test]
fn fade_mode_and_resolved_veto_follow_the_live_transparency_channel() {
    let mut actors = ActorStore::new();
    let entered = actor(&mut actors, 1, 0, true);
    let left = actor(&mut actors, 2, 0, true);
    let mut manager = EventLeaveManager::default();
    manager.add(1, 0);
    manager.set_fade_mode(true);
    manager.field_run(&mut actors, true);
    assert!(
        actors
            .get(left)
            .is_some_and(|actor| !actor.render.no_render)
    );
    assert!(
        actors
            .get(left)
            .unwrap()
            .auto_rate
            .transparency_is_working(2)
    );
    actors.get_mut(left).unwrap().auto_rate.run(11.0);
    manager.character_run(&mut actors, left);
    assert!(
        actors
            .get(left)
            .is_some_and(|actor| !actor.render.no_render)
    );
    actors
        .get_mut(left)
        .unwrap()
        .auto_rate
        .stop_transparency(Some(2));
    manager.character_run(&mut actors, left);
    assert!(actors.get(left).is_some_and(|actor| actor.render.no_render));

    let held = actor(&mut actors, 3, 0, true);
    if let Some(actor) = actors.get_mut(held) {
        actor.event_leave_hold = true;
    }
    manager.character_attach(&mut actors, held);
    assert!(
        actors
            .get(held)
            .is_some_and(|actor| !actor.render.no_render)
    );
    if let Some(actor) = actors.get_mut(held) {
        actor.event_leave_hold = false;
    }
    manager.field_run(&mut actors, true);
    for _ in 0..14 {
        actors.get_mut(held).unwrap().auto_rate.run(1.0);
        manager.character_run(&mut actors, held);
    }
    assert!(actors.get(held).is_some_and(|actor| actor.render.no_render));
    assert!(
        actors
            .get(entered)
            .is_some_and(|actor| !actor.render.no_render)
    );
}

#[test]
fn halted_actor_waits_for_its_own_manager_turn() -> std::io::Result<()> {
    let mut world = crate::world::World::new(lycoris_core::GameBuild::Debug, Default::default());
    let left = actor(&mut world.actors, 7, 0, true);
    world.actors.get_mut(left).unwrap().halt_mask = 1;
    world.event_leave.add(8, 0);
    world.event_leave.set_fade_mode(true);
    world.run_event_leave_field(true);
    world.run_actors(&mut crate::world::NoAssets, 15.)?;
    let entry = world.actors.get(left).unwrap();
    assert!(entry.auto_rate.transparency_is_working(2));
    assert!(!entry.render.no_render && !entry.event_leave_paused);
    let entry = world.actors.get_mut(left).unwrap();
    entry.halt_mask = 0;
    entry.auto_rate.stop_transparency(Some(2));
    world.run_actors(&mut crate::world::NoAssets, 1.)?;
    assert!(world.actors.get(left).unwrap().event_leave_paused);
    Ok(())
}
