use super::*;

fn actor(world: &mut World, number: u32) -> ActorId {
    let crate::actors::CreateOutcome::Created(id) =
        world.actors.create(number, 0, None, 0).unwrap()
    else {
        panic!("expected fresh actor")
    };
    id
}

#[test]
fn manager_order_uses_original_signed_slot_priorities_and_cleared_holes() {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let a = actor(&mut world, 1);
    let b = actor(&mut world, 2);
    let c = actor(&mut world, 3);
    world.actors.get_mut(a).unwrap().run_priority = 2;
    world.actors.get_mut(b).unwrap().run_priority = 0;
    world.actors.get_mut(c).unwrap().run_priority = 1;
    // This is intentionally not a stable sort: native compares slot2's
    // priority against original slot0 first and inserts before it.
    assert_eq!(world.actors.manager_run_order(), [c, b, a]);
    world.actors.remove(b);
    assert_eq!(world.actors.manager_run_order(), [c, a]);
    world.actors.get_mut(c).unwrap().run_priority = -1;
    assert_eq!(world.actors.manager_run_order(), [c, a]);
}

#[test]
fn native_child_pending_mask_does_not_wait_on_parent_or_auto_attach_bit() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = actor(&mut world, 3001);
    let mut assets = NoAssets;
    world.actors.get_mut(id).unwrap().shared_model_load = Some(0x800);
    let mut context = EquipmentRunContext {
        world: &mut world,
        assets: &mut assets,
        interpreter: None,
        released: vec![],
    };
    assert_eq!(context.is_loading(&id, 0xffff)?, 0);
    context.world.actors.get_mut(id).unwrap().shared_model_load = Some(0x200);
    assert_eq!(context.is_loading(&id, 0xffff)?, 1);
    assert_eq!(context.is_loading(&id, 1)?, 0);
    context.world.actors.get_mut(id).unwrap().shared_model_load = Some(0);
    context.world.action_bindings.insert(
        id,
        super::super::action_files::ActionBinding {
            key: crate::character_files::CharacterFileKey::action(3001, 1),
            pending: true,
        },
    );
    assert_eq!(context.is_loading(&id, 0xffff)?, 1);
    assert_eq!(context.is_loading(&id, 1)?, 0);
    Ok(())
}

#[test]
fn bare_parent_fails_after_detaching_old_link_and_preserves_local() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let parent = actor(&mut world, 1);
    let child = actor(&mut world, 3001);
    let local = Placement {
        position: Vector3::new(1., 2., 3.),
        ..Placement::default()
    };
    let entry = world.actors.get_mut(child).unwrap();
    entry.placement.position = Vector3::new(100., 200., 300.);
    entry.attachment = Some(Attachment::CharacterBone {
        parent,
        bone: [0; 16],
        transform: AttachedTransform {
            local,
            ..AttachedTransform::default()
        },
    });
    let mut assets = NoAssets;
    let mut context = EquipmentRunContext {
        world: &mut world,
        assets: &mut assets,
        interpreter: None,
        released: vec![],
    };
    assert!(!context.attach_parent(&child, &parent, b"Weapon01\0")?);
    let entry = context.world.actors.get(child).unwrap();
    assert!(entry.attachment.is_none());
    assert_eq!(entry.placement, local);
    Ok(())
}

#[test]
fn repeated_reset_clears_native_collision_and_bits_without_changing_visibility() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let child = actor(&mut world, 3001);
    let mut assets = NoAssets;
    let mut context = EquipmentRunContext {
        world: &mut world,
        assets: &mut assets,
        interpreter: None,
        released: vec![],
    };
    for override_active in [false, true] {
        let entry = context.world.actors.get_mut(child).unwrap();
        entry.collision_override = override_active;
        entry.collision_stash = 17;
        entry.floor.attribute = 31;
        entry.render.no_render = true;
        entry.render.differential_motion = true;
        entry.render.hierarchy_transform = true;
        entry.floor.landscape_follow = true;
        entry.set_local_posture(Posture::from_yaw(1.));
        entry.set_local_position(Vector3::new(1., 2., 3.));
        context.reset_transform(&child)?;
        context.clear_collision(&child)?;
        context.clear_render_flags(&child)?;
        let entry = context.world.actors.get(child).unwrap();
        assert_eq!(entry.local_position(), Vector3::ZERO);
        assert_eq!(entry.local_posture(), Posture::default());
        assert_eq!(entry.floor.attribute, 0);
        assert_eq!(entry.collision_stash, if override_active { 0 } else { 17 });
        assert_eq!(entry.collision_override, override_active);
        assert!(entry.render.no_render);
        assert!(!entry.render.differential_motion);
        assert!(!entry.render.hierarchy_transform);
        assert!(!entry.floor.landscape_follow);
    }
    Ok(())
}
