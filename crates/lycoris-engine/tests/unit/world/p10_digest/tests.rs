use crate::{
    actors::CreateOutcome,
    checkpoint::WorldState,
    world::{PlaybackPolicy, World},
};
use lycoris_core::GameBuild;

#[test]
fn repeated_eye_mode_preserves_hidden_restore_state_in_digest_and_checkpoint() -> std::io::Result<()>
{
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        panic!("create");
    };
    let eye = &mut world.actors.get_mut(id).unwrap().head_look.eye;
    eye.set_eye_move_type(1);
    eye.set_eye_move_type(3);
    let saved = WorldState::capture(&world);
    let before = world.seeded_digest("same-visible-pose".into());
    world
        .actors
        .get_mut(id)
        .unwrap()
        .head_look
        .eye
        .set_eye_move_type(3);
    assert_ne!(world.seeded_digest("same-visible-pose".into()), before);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .head_look
        .eye
        .set_eye_move_type(4);
    assert_eq!(world.actors.get(id).unwrap().head_look.eye.move_type(), 3);
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("same-visible-pose".into()), before);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .head_look
        .eye
        .set_eye_move_type(4);
    assert_eq!(world.actors.get(id).unwrap().head_look.eye.move_type(), 1);
    Ok(())
}

#[test]
fn pending_head_ease_origin_and_eye_goal_change_world_identity() -> std::io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        panic!("create");
    };
    let saved = WorldState::capture(&world);
    let initial = world.seeded_digest("same-visible-pose".into());
    world.actors.get_mut(id).unwrap().head_look.origin = [0.25, -0.5];
    assert_ne!(world.seeded_digest("same-visible-pose".into()), initial);
    saved.restore(&mut world)?;
    world.actors.get_mut(id).unwrap().head_look.eye.goal = [4.0, 8.0];
    assert_ne!(world.seeded_digest("same-visible-pose".into()), initial);
    saved.restore(&mut world)?;
    world.actors.get_mut(id).unwrap().eye_uv_output = Some(crate::head_look::eye::EyeUvOutput {
        object: crate::animation_colour::ColourObjectId {
            tree_offset: 0,
            node: 3,
        },
        pair: [0.125, -0.25],
    });
    let eye_publication = world.seeded_digest("same-visible-pose".into());
    assert_ne!(eye_publication, initial);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .eye_uv_output
        .as_mut()
        .unwrap()
        .object
        .node = 4;
    assert_ne!(
        world.seeded_digest("same-visible-pose".into()),
        eye_publication
    );
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("same-visible-pose".into()), initial);
    Ok(())
}
