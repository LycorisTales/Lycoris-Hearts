use super::*;
use crate::{
    actors::CreateOutcome,
    commands::actor_semantics::NodeName,
    placement::{AttachedTransform, Attachment, Placement, Vector3},
};
use lycoris_core::GameBuild;

struct NoAssets;

impl EventAssets for NoAssets {}

fn created(world: &mut World, number: u32) -> io::Result<ActorId> {
    let CreateOutcome::Created(id) = world.actors.create(number, 0, None, 0)? else {
        return Err(io::Error::other("the store refused a create"));
    };
    if let Some(entry) = world.actors.get_mut(id) {
        entry.data_attached = true;
        entry.file = crate::placement::character_file(number, GameBuild::Usa);
    }
    Ok(id)
}

fn placed(world: &World, id: ActorId) -> [f32; 3] {
    world
        .actors
        .get(id)
        .map_or([0.; 3], |entry| entry.placement.position.as_array())
}

fn close(left: [f32; 3], right: [f32; 3]) -> bool {
    left.iter()
        .zip(right.iter())
        .all(|(a, b)| (a - b).abs() <= 1e-3)
}

fn translation(matrix: &crate::dynamics::Matrix) -> [f32; 3] {
    [matrix[0][3], matrix[1][3], matrix[2][3]]
}

#[test]
fn a_model_less_character_answers_unnamed_handler_reads() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(anchor) = world.actors.create(1062, 1, None, 0)? else {
        return Err(io::Error::other("the store refused a create"));
    };
    if let Some(entry) = world.actors.get_mut(anchor) {
        entry.placement.position = Vector3::new(100.0, 0.0, 50.0);
    }
    let mut assets = NoAssets;
    // Capture_sub 291578..2915B0 rejects a missing model.
    assert!(
        world
            .position_character_matrix(&mut assets, anchor, NodeName::None, &mut Vec::new())?
            .is_none()
    );
    // GetPosisionCode30_38 (MakeMatrixEx) and Command_36 (MakeMatrix) take
    // CCharacter+5C, which exists without a model.
    for ex in [true, false] {
        let matrix = world
            .handler_matrix(&mut assets, anchor, ex, &mut Vec::new())?
            .ok_or_else(|| io::Error::other("no handler matrix"))?;
        assert!(close(translation(&matrix), [100.0, 0.0, 50.0]));
    }
    Ok(())
}

#[test]
fn a_plain_handler_read_remakes_a_hidden_parent_for_its_children() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let parent = created(&mut world, 1142)?;
    let child = created(&mut world, 4001)?;
    if let Some(entry) = world.actors.get_mut(parent) {
        entry.render.no_render = true;
        entry.placement.position = Vector3::new(-9636.0, 0.0, 1331.0);
    }
    if let Some(entry) = world.actors.get_mut(child) {
        entry.attachment = Some(Attachment::CharacterBone {
            parent,
            bone: [0; 16],
            transform: AttachedTransform {
                local: Placement {
                    position: Vector3::new(5.0, -145.0, 21.0),
                    ..Default::default()
                },
                ..Default::default()
            },
        });
    }
    let mut assets = NoAssets;
    world.run_actors(&mut assets, 1.0)?;
    assert!(close(placed(&world, child), [5.0, -145.0, 21.0]));
    // Command_36's MakeMatrix on +5C remakes the dirty handler from its PRS.
    world.handler_matrix(&mut assets, parent, false, &mut Vec::new())?;
    world.run_actors(&mut assets, 1.0)?;
    assert!(
        close(placed(&world, child), [-9631.0, -145.0, 1352.0]),
        "{:?}",
        placed(&world, child)
    );
    Ok(())
}

#[test]
fn a_node_query_remakes_a_hidden_parent_for_its_children() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let parent = created(&mut world, 1142)?;
    let child = created(&mut world, 4001)?;
    if let Some(entry) = world.actors.get_mut(parent) {
        entry.render.no_render = true;
        entry.placement.position = Vector3::new(-9636.0, 0.0, 1331.0);
    }
    if let Some(entry) = world.actors.get_mut(child) {
        entry.attachment = Some(Attachment::CharacterBone {
            parent,
            bone: [0; 16],
            transform: AttachedTransform {
                local: Placement {
                    position: Vector3::new(5.0, -145.0, 21.0),
                    ..Default::default()
                },
                ..Default::default()
            },
        });
    }
    let mut assets = NoAssets;
    world.run_actors(&mut assets, 1.0)?;
    // Hidden since it was created, so the child's MakeMatrix 1CEAF0 reads the
    // identity handler, not the PRS SetCharaPosition 28AE34 dirtied.
    assert!(
        close(placed(&world, child), [5.0, -145.0, 21.0]),
        "{:?}",
        placed(&world, child)
    );

    // A position read is MakeMatrixEx 2A8BD0: it remakes the dirty handler,
    // and the child folds under that from then on.
    world.position_character_matrix(&mut assets, parent, NodeName::None, &mut Vec::new())?;
    world.run_actors(&mut assets, 1.0)?;
    assert!(
        close(placed(&world, child), [-9631.0, -145.0, 1352.0]),
        "{:?}",
        placed(&world, child)
    );
    Ok(())
}
