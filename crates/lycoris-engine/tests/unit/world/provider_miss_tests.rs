use super::*;
use crate::actors::ModelFacts;

/// A provider with no face facts and no scene objects; `names` is what
/// SearchCamera/SearchName answer for every name it is asked about.
#[derive(Default)]
struct Provider {
    names: Option<bool>,
}

impl EventAssets for Provider {
    fn camera_scene_names(
        &mut self,
        _map: u32,
        _name: SceneCameraName,
    ) -> io::Result<Option<bool>> {
        Ok(self.names)
    }
}

fn noted(world: &World, code: &str) -> usize {
    world
        .diagnostics()
        .iter()
        .filter(|row| row.code == code)
        .count()
}

/// An attached, visible actor whose installed RCAD facts say whether it
/// carries the CHRFM table.
fn attached(world: &mut World, number: u32, face_morph: bool) -> io::Result<ActorId> {
    let file = placement::character_file(number, GameBuild::Usa);
    let CreateOutcome::Created(id) = world.actors.create(number, 0, file, 0)? else {
        return Err(io::Error::other("actor creation refused"));
    };
    let actor = world
        .actors
        .get_mut(id)
        .ok_or_else(|| io::Error::other("no actor"))?;
    actor.data_attached = true;
    actor.model_facts = ModelFacts::Installed(None);
    actor.attributes = Some(AttributeFacts {
        face_morph,
        ..AttributeFacts::default()
    });
    Ok(id)
}

/// CExpressionControl::Initialize (USA 2AF5F0..2AF5FC) builds nothing for a
/// package whose RCAD+0x09 bit 7 is clear, so an object's empty answer is the
/// engine's own outcome rather than a provider miss.
#[test]
fn a_package_without_a_chrfm_table_builds_no_face_and_is_not_a_miss() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let object = attached(&mut world, 2011, false)?;
    world.run_faces(&mut Provider::default(), 1.0)?;
    assert!(!world.faces.has(object));
    assert_eq!(noted(&world, "session.face.package_unresolved"), 0);
    Ok(())
}

#[test]
fn a_package_whose_rcad_names_the_table_and_gets_no_facts_is_noted() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    attached(&mut world, 2011, false)?;
    let jack = attached(&mut world, 1, true)?;
    world.run_faces(&mut Provider::default(), 1.0)?;
    assert!(!world.faces.has(jack));
    assert_eq!(noted(&world, "session.face.package_unresolved"), 1);
    Ok(())
}

/// Facts installed for another model selector say nothing about this one.
#[test]
fn facts_of_another_model_are_no_answer() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let object = attached(&mut world, 2011, false)?;
    if let Some(actor) = world.actors.get_mut(object) {
        actor.model_facts = ModelFacts::Installed(Some(2));
    }
    world.run_faces(&mut Provider::default(), 1.0)?;
    assert_eq!(noted(&world, "session.face.package_unresolved"), 1);
    Ok(())
}

/// Command_50 operand 0x00010001, argument 0: AnimCam01 and AnimCam01Target.
fn select_cut_one(world: &mut World, provider: &mut Provider) -> io::Result<()> {
    world.camera_command(
        provider,
        RequestOrigin {
            tick: 1,
            slot: 0,
            mode: 1,
            script: 1,
        },
        &DecodedCommand {
            offset: 0,
            header: 0,
            opcode: 0x50,
            argument: 0,
            operand_count: 1,
            keep_going: false,
            operands: vec![0x0001_0001],
        },
    )
}

/// SearchCamera/SearchName finding nothing is GetCameraObject's own +0x100
/// and GetCameraTargetObject's +0x104 (USA 27A8F8/27A830).
#[test]
fn a_cut_the_displayed_scene_does_not_name_takes_the_system_objects() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.displayed = Some(312);
    select_cut_one(&mut world, &mut Provider { names: Some(false) })?;
    assert_eq!(noted(&world, "session.camera.scene_unresolved"), 0);
    assert_eq!(noted(&world, "session.camera.scene_no_map"), 0);
    Ok(())
}

#[test]
fn a_named_node_left_unplaced_or_an_unsearchable_scene_is_noted() -> io::Result<()> {
    for names in [Some(true), None] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        world.map.displayed = Some(312);
        select_cut_one(&mut world, &mut Provider { names })?;
        assert_eq!(
            noted(&world, "session.camera.scene_unresolved"),
            2,
            "camera and target, provider answer {names:?}"
        );
        assert_eq!(noted(&world, "session.camera.scene_no_map"), 0);
    }
    Ok(())
}

/// With no background data attached the handler is null (27A88C..27A8AC):
/// the same system objects, and nothing a provider could have answered.
#[test]
fn a_cut_with_no_map_attached_is_the_no_data_arm() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    assert_eq!(world.map.displayed, None);
    select_cut_one(&mut world, &mut Provider { names: Some(true) })?;
    assert_eq!(noted(&world, "session.camera.scene_no_map"), 2);
    assert_eq!(noted(&world, "session.camera.scene_unresolved"), 0);
    Ok(())
}
