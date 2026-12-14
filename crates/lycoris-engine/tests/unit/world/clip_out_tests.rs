use super::*;
use crate::actors::{ClipOutList, ClipOutMesh, CreateOutcome};
use crate::interpreter::Interpreter;
use lycoris_core::GameBuild;

struct NoAssets;

impl EventAssets for NoAssets {}

fn listed(world: &mut World, number: u32, armed: bool) -> io::Result<ActorId> {
    let CreateOutcome::Created(id) = world.actors.create(number, 0, None, 0)? else {
        return Err(io::Error::other("the store refused a create"));
    };
    let entry = world.actors.get_mut(id).unwrap();
    entry.data_attached = true;
    let mesh = ClipOutMesh {
        node: 0,
        centre: [0.0; 3],
        radius: 1.0,
        culled: true,
        ..Default::default()
    };
    entry.clip_out_list = Some(ClipOutList {
        meshes: vec![mesh, ClipOutMesh { node: 1, ..mesh }],
        armed,
    });
    Ok(id)
}

/// The character display update: all culled enters clip-out and, armed by
/// Command 0x22, halts the character and pauses its mode-2/4 scripts; one
/// mesh back in view leaves it and undoes both. The lists here start culled;
/// without a camera frame the kicker changes no bit.
#[test]
fn an_armed_character_halts_off_screen_and_resumes_in_view() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let armed = listed(&mut world, 1062, true)?;
    let plain = listed(&mut world, 1063, false)?;
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(9),
    );
    {
        let slot = interpreter.slot_mut(3).unwrap();
        slot.cursor = crate::script::Cursor(Some(0x10));
        slot.defaults.status = 2;
        slot.defaults.character = 1062;
    }
    world.run_clip_out(&mut NoAssets, &mut interpreter)?;
    for id in [armed, plain] {
        assert!(world.actors.get(id).unwrap().render.clip_out);
    }
    assert_eq!(world.actors.get(armed).unwrap().halt_mask, 1);
    assert_eq!(world.actors.get(plain).unwrap().halt_mask, 0);
    assert_eq!(interpreter.slots()[3].pause_mask, 1);
    // A synchronized slot resolves its own locals. Explicit pause lookup
    // above still matches the stored pair literally.
    let mut indirect = interpreter.slots()[3].clone();
    indirect.defaults.character = 9953;
    indirect.values.local[0] = 1062;
    let host = WorldHost {
        world: &mut world,
        assets: &mut NoAssets,
    };
    assert_eq!(host.slot_character_halt(&indirect), Some(1));
    indirect.values.local[0] = 1063;
    assert_eq!(host.slot_character_halt(&indirect), Some(0));
    indirect.values.local[0] = 65534;
    assert_eq!(host.slot_character_halt(&indirect), None);
    assert!(world.actors.get(armed).unwrap().clip_out_skips_managers());

    for id in [armed, plain] {
        world
            .actors
            .get_mut(id)
            .unwrap()
            .clip_out_list
            .as_mut()
            .unwrap()
            .meshes[1]
            .culled = false;
    }
    world.chara_disp_manager_run(&mut interpreter);
    for id in [armed, plain] {
        assert!(!world.actors.get(id).unwrap().render.clip_out);
    }
    assert_eq!(world.actors.get(armed).unwrap().halt_mask, 0);
    assert_eq!(interpreter.slots()[3].pause_mask, 0);
    Ok(())
}

/// The kicker's culling (level 10) and the character display manager (level
/// 12) are separate phases, with the modifiers between them: culling alone
/// enters no clip-out, the display manager's own Run does.
#[test]
fn view_culling_leaves_clip_out_to_the_display_manager() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = listed(&mut world, 1062, false)?;
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(9),
    );
    world.run_view_culling(&mut NoAssets)?;
    assert!(!world.actors.get(id).unwrap().render.clip_out);
    world.run_chara_disp(&mut interpreter);
    assert!(world.actors.get(id).unwrap().render.clip_out);
    Ok(())
}

struct OneMeshModel;

impl EventAssets for OneMeshModel {
    fn actor_clip_out_model(
        &mut self,
        _disk: lycoris_core::DiskIndex,
        _selector: Option<u8>,
    ) -> io::Result<Option<std::sync::Arc<crate::clip_out_model::ClipOutModel>>> {
        Ok(Some(std::sync::Arc::new(
            crate::clip_out_model::ClipOutModel {
                meshes: vec![crate::clip_out_model::ClipOutModelMesh {
                    node: 1,
                    centre: [0.0; 3],
                    radius: 1.0,
                    flags: 0,
                    facing_parent: None,
                    camera_bound: false,
                }],
            },
        )))
    }
}

/// Tree creation clears a mesh's culled bit before the clip-out list is made,
/// so a new list is on screen: an armed character attached
/// no-render, whose meshes the culling never tests, never clips out.
#[test]
fn a_new_list_starts_on_screen() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(
        1062,
        0,
        crate::placement::character_file(1062, GameBuild::Usa),
        0,
    )?
    else {
        return Err(io::Error::other("the store refused a create"));
    };
    world.make_clip_out_list(&mut OneMeshModel, id)?;
    let entry = world.actors.get_mut(id).unwrap();
    entry.data_attached = true;
    entry.render.no_render = true;
    let list = entry.clip_out_list.as_mut().unwrap();
    assert!(list.meshes.iter().all(|mesh| !mesh.culled));
    list.armed = true;
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(9),
    );
    world.run_clip_out(&mut OneMeshModel, &mut interpreter)?;
    let entry = world.actors.get(id).unwrap();
    assert!(!entry.render.clip_out);
    assert_eq!(entry.halt_mask, 0);
    Ok(())
}

/// Fit to window: the planes span what the window shows. A sphere beside the
/// camera's own window is off screen at no extent (the native 4:3 planes) and
/// on screen once the window shows that far; the other axis is untouched, and
/// an axis with no extent keeps its window's exact bits.
#[test]
fn the_planes_span_what_the_window_shows() -> io::Result<()> {
    use lycoris_core::frustum::SphereFrustumClass;
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let identity = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    world.camera_system.frame = Some(crate::camera_runtime::CameraFrame {
        world: identity,
        eye: [0.0; 3],
        target: [0.0, 0.0, 1.0],
        roll: 0.0,
        ratio_27c: 1.0,
        viewport_290: [1760.0, 1840.0, 10.0, 1.0],
        viewport_2a0: [2336.0, 2256.0, 5000.0, 1.0],
        scale_254: 1.0,
        scale_258: 1.0,
        angle_260: 1.0,
        field_274: 1.0,
        flag_3dd: 0,
        shake_3f0: 0.0,
        shake_3f4: 0.0,
        scale_x: 500.0,
        scale_y: 500.0,
        near_z: 10.0,
        centre_284: None,
        centre_288: None,
        depth_3cc: None,
        depth_3d0: None,
        context_3dc: None,
    });
    // The window is 288 either side at depth 500: this sphere is beside it.
    let beside = ([400.0, 0.0, 500.0], 10.0);
    let above = ([0.0, 300.0, 500.0], 10.0);
    let class = |world: &World, (centre, radius): ([f32; 3], f32)| {
        world
            .clip_out_planes()
            .unwrap()
            .classify_sphere(centre, radius)
    };
    assert_eq!(world.view_extent(), [1.0; 2]);
    assert_eq!(
        world.shown_window([1760.0, 1840.0, 10.0, 1.0], [2336.0, 2256.0, 5000.0, 1.0]),
        ([1760.0, 1840.0, 10.0, 1.0], [2336.0, 2256.0, 5000.0, 1.0])
    );
    assert_eq!(class(&world, beside)?, SphereFrustumClass::Outside);
    assert_eq!(class(&world, above)?, SphereFrustumClass::Outside);

    world.set_view_extent([1.5, 1.0]);
    assert_eq!(
        world.shown_window([1760.0, 1840.0, 10.0, 1.0], [2336.0, 2256.0, 5000.0, 1.0]),
        ([1616.0, 1840.0, 10.0, 1.0], [2480.0, 2256.0, 5000.0, 1.0])
    );
    assert_ne!(class(&world, beside)?, SphereFrustumClass::Outside);
    assert_eq!(class(&world, above)?, SphereFrustumClass::Outside);

    world.set_view_extent([1.0, 1.5]);
    assert_eq!(class(&world, beside)?, SphereFrustumClass::Outside);
    assert_ne!(class(&world, above)?, SphereFrustumClass::Outside);

    let camera = world.object_camera(&mut NoAssets, None)?.unwrap();
    for (z, outside) in [(-230., true), (-210., false), (1470., false), (1490., true)] {
        assert_eq!(
            camera.planes.classify_sphere([0., 0., z], 1.)? == SphereFrustumClass::Outside,
            outside
        );
    }
    assert!(world.object_camera(&mut NoAssets, Some(0))?.is_none());
    // A window never shows less than the native 4:3 one.
    world.set_view_extent([0.5, f32::NAN]);
    assert_eq!(world.view_extent(), [1.0; 2]);
    Ok(())
}
