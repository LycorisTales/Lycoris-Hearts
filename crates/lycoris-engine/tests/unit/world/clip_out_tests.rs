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
    };
    entry.clip_out_list = Some(ClipOutList {
        meshes: vec![mesh, ClipOutMesh { node: 1, ..mesh }],
        armed,
    });
    Ok(id)
}

/// CCharaDispManager::Run 291C90: all culled enters clip-out and, armed by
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
                }],
            },
        )))
    }
}

/// CreateTree clears a mesh's culled bit (23B02C, 23B4A4) before
/// MakeClipOutList, so a new list is on screen: an armed character attached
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
