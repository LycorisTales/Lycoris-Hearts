use super::*;
use crate::{
    actors::CreateOutcome,
    animation_colour::*,
    checkpoint::WorldState,
    world::{PlaybackPolicy, World},
};
use lycoris_core::GameBuild;
use std::sync::Arc;

#[test]
fn active_lanes_publish_over_saf_and_restore_without_reapplying_idle_lanes() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let file = crate::placement::character_file(1141, GameBuild::Usa);
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, file, 0)? else {
        unreachable!()
    };
    let object = ColourObjectId {
        tree_offset: 0,
        node: 0,
    };
    let layout = Arc::new(ColourModelLayout {
        nodes: vec![ColourModelNode {
            source_node_type: 1,
            source_group_shadow_volume: false,
            render_flags: 0,
            name: [0; 16],
            name_hash: 0,
            object,
            destination: ColourDestination::Mesh(object),
        }],
    });
    let actor = world.actors.get_mut(id).unwrap();
    let mut colours = ModelColourState::new(layout)?;
    colours
        .write_colour_value_for_node(0, [0.2, 0.3, 0.4, 0.5])
        .unwrap();
    actor.animation.colours = Some(colours);
    actor
        .auto_rate
        .sync_node_colour_value(0, 0, [0.2, 0.3, 0.4, 0.5]);
    assert!(
        actor
            .auto_rate
            .play_colour_rate_nodes(&[0], 0x0e, 0, 1.0, None, [0.8, 0.7, 0.6])
    );
    let saved = WorldState::capture(&world);
    let mut traces = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        let actor = world.actors.get_mut(id).unwrap();
        // A later SAF alpha write must survive an RGB-only ramp sample.
        actor
            .animation
            .colours
            .as_mut()
            .unwrap()
            .write_colour_value_for_node(0, [0.9, 0.9, 0.9, 0.25])
            .unwrap();
        run(actor, 2.0, 0)?;
        assert_eq!(
            actor
                .animation
                .colours
                .as_ref()
                .unwrap()
                .colour_value_for_node(0)
                .unwrap(),
            [0.2, 0.3, 0.4, 0.25],
            "native writes GetValue before advancing the ramp clock"
        );
        run(actor, 1.0, 0)?;
        let first = actor
            .animation
            .colours
            .as_ref()
            .unwrap()
            .colour_value_for_node(0)
            .unwrap();
        assert_eq!(first, [0.8, 0.7, 0.6, 0.25]);
        // The preceding Run writes the endpoint before removing its record.
        actor
            .animation
            .colours
            .as_mut()
            .unwrap()
            .write_colour_value_for_node(0, [0.1, 0.2, 0.3, 0.4])
            .unwrap();
        run(actor, 1.0, 0)?;
        let idle = actor
            .animation
            .colours
            .as_ref()
            .unwrap()
            .colour_value_for_node(0)
            .unwrap();
        assert_eq!(idle, [0.1, 0.2, 0.3, 0.4]);
        traces.push((first, idle, world.seeded_digest("shared-colour".into())));
    }
    assert_eq!(traces[0], traces[1]);
    Ok(())
}
