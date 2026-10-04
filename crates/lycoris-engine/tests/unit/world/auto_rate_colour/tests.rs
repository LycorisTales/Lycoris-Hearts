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
fn visibility_writes_share_saf_field_without_early_or_idle_republication() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(1, 0, None, 0)? else {
        unreachable!()
    };
    let object = ColourObjectId {
        tree_offset: 0,
        node: 0,
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.animation.colours = Some(ModelColourState::new(Arc::new(ColourModelLayout {
        nodes: vec![ColourModelNode {
            source_node_type: 1,
            source_group_shadow_volume: false,
            render_flags: 0,
            name: [0; 16],
            name_hash: 0,
            object,
            destination: ColourDestination::Mesh(object),
        }],
    }))?);
    actor.animation.applied.prepare_nodes(
        &[[0; 16]],
        &[crate::dynamics::NodeChannels {
            position: [0.; 3],
            rotation: [0., 0., 0., 1.],
            scale: [1.; 3],
            pivot: crate::dynamics::IDENTITY,
            runtime_root: false,
        }],
    )?;
    publish_visibility(actor, 0, 0.6, 0)?;
    let live = visibility_value(actor, 0, 0)?;
    actor.auto_rate.sync_node_visibility(0, live);
    actor
        .auto_rate
        .play_visibility(0, &[0], 4.0, Some(0.0), 1.0);
    assert_eq!(
        visibility_value(actor, 0, 0)?,
        0.6,
        "allocating a timed curve must not publish its explicit start"
    );
    let saved = WorldState::capture(&world);
    let mut digests = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        let actor = world.actors.get_mut(id).unwrap();
        run(actor, 1.0, 0)?;
        assert_eq!(visibility_value(actor, 0, 0)?, 0.0);
        // A SAF write shares +0x200; the active AutoRate writes afterward.
        publish_visibility(actor, 0, 0.9, 0)?;
        run(actor, 1.0, 0)?;
        assert_eq!(visibility_value(actor, 0, 0)?, 0.25);
        actor.auto_rate.stop_visibility();
        publish_visibility(actor, 0, 0.7, 0)?;
        run(actor, 1.0, 0)?;
        assert_eq!(
            visibility_value(actor, 0, 0)?,
            0.7,
            "an idle visibility cache cannot clobber a later SAF write"
        );
        digests.push(world.seeded_digest("shared-visibility".into()));
    }
    assert_eq!(digests[0], digests[1]);
    Ok(())
}

#[test]
fn clone_alias_records_publish_in_append_order_to_shared_renderer() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let file = crate::placement::character_file(1141, GameBuild::Usa);
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, file, 0)? else {
        unreachable!()
    };
    let object = ColourObjectId {
        tree_offset: 0,
        node: 0,
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.animation.colours = Some(ModelColourState::new(Arc::new(ColourModelLayout {
        nodes: vec![ColourModelNode {
            source_node_type: 1,
            source_group_shadow_volume: false,
            render_flags: 0,
            name: [0; 16],
            name_hash: 0,
            object,
            destination: ColourDestination::Mesh(object),
        }],
    }))?);
    actor
        .animation
        .colours
        .as_mut()
        .unwrap()
        .write_colour_value_for_node(0, [1.0, 1.0, 1.0, 0.25])
        .unwrap();
    // Cache insertion order differs from the native active list order.
    actor
        .auto_rate
        .play_colour_rate_nodes(&[2], 0, 0, 0.0, None, [1.0; 3]);
    actor
        .auto_rate
        .play_colour_rate_nodes(&[4], 0, 0, 4.0, Some([0.8; 3]), [0.1; 3]);
    actor
        .auto_rate
        .play_colour_rate_nodes(&[2], 0, 0, 4.0, Some([0.4; 3]), [0.2; 3]);
    actor
        .auto_rate
        .rebind_named_for_clone(&[(2, 0), (4, 0)])
        .unwrap();
    let saved = WorldState::capture(&world);
    let mut traces = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        let actor = world.actors.get_mut(id).unwrap();
        run(actor, 1.0, 0)?;
        assert_eq!(
            actor
                .animation
                .colours
                .as_ref()
                .unwrap()
                .colour_value_for_node(0)
                .unwrap(),
            [0.4, 0.4, 0.4, 0.25]
        );
        // Native replacement removes the first alias record and appends
        // the new record after the surviving older duplicate.
        actor
            .auto_rate
            .play_colour_rate_nodes(&[0], 0, 0, 4.0, Some([0.6; 3]), [0.3; 3]);
        run(actor, 1.0, 0)?;
        assert_eq!(
            actor
                .animation
                .colours
                .as_ref()
                .unwrap()
                .colour_value_for_node(0)
                .unwrap(),
            [0.6, 0.6, 0.6, 0.25]
        );
        traces.push(world.seeded_digest("clone-shared-colour-order".into()));
    }
    assert_eq!(traces[0], traces[1]);
    Ok(())
}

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
            .play_colour_rate_nodes(&[0], 0, 0, 1.0, None, [0.8, 0.7, 0.6])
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

#[test]
fn palette_commands_share_modifier_values_preserve_duplicate_records_and_restore() -> io::Result<()>
{
    use crate::{
        animation_texture_modifier::{
            TextureModifierLayout, TextureModifierOwner, TextureModifierValue,
        },
        auto_rate_named::{AutoRateModelLayout, AutoRateModelNode, AutoRateNodeClass},
        commands::{
            actor_requests::{AutoRateAction, AutoRateChannel, AutoRatePlay, AutoRateValue},
            actor_semantics::{ActorRef, NodeName},
        },
        world::EventAssets,
    };
    struct PaletteAssets {
        colours: Arc<ColourModelLayout>,
        rates: Arc<AutoRateModelLayout>,
        textures: Arc<TextureModifierLayout>,
    }
    impl EventAssets for PaletteAssets {
        fn actor_colour_layout(
            &mut self,
            _: lycoris_core::DiskIndex,
            _: Option<u8>,
        ) -> io::Result<Option<Arc<ColourModelLayout>>> {
            Ok(Some(self.colours.clone()))
        }
        fn actor_auto_rate_layout(
            &mut self,
            _: lycoris_core::DiskIndex,
            _: Option<u8>,
        ) -> io::Result<Option<Arc<AutoRateModelLayout>>> {
            Ok(Some(self.rates.clone()))
        }
        fn actor_texture_modifier_layout(
            &mut self,
            _: lycoris_core::DiskIndex,
            _: Option<u8>,
        ) -> io::Result<Option<Arc<TextureModifierLayout>>> {
            Ok(Some(self.textures.clone()))
        }
    }
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let file = crate::placement::character_file(1141, GameBuild::Usa);
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, file, 0)? else {
        unreachable!()
    };
    world.actors.get_mut(id).unwrap().data_attached = true;
    let mesh = ColourObjectId {
        tree_offset: 0,
        node: 0,
    };
    let mut name = [0; 16];
    name[..4].copy_from_slice(b"Face");
    let mut assets = PaletteAssets {
        colours: Arc::new(ColourModelLayout {
            nodes: vec![ColourModelNode {
                source_node_type: 1,
                source_group_shadow_volume: false,
                render_flags: 0,
                name,
                name_hash: 0,
                object: mesh,
                destination: ColourDestination::Mesh(mesh),
            }],
        }),
        rates: Arc::new(AutoRateModelLayout {
            nodes: vec![AutoRateModelNode {
                name,
                class: AutoRateNodeClass::Renderer,
                node_type: 1,
                category: 0,
                parent: None,
                children: Vec::new(),
            }],
        }),
        textures: Arc::new(TextureModifierLayout {
            owners: vec![
                TextureModifierOwner {
                    mesh,
                    segment_offset: 64,
                    record_offset: 128,
                    slot: 7,
                    id: 42,
                    name: [1, 2],
                    value: TextureModifierValue::Palette {
                        parameter_bits: 0.25f32.to_bits(),
                        variant: 0,
                    },
                    scroll_record: None,
                },
                TextureModifierOwner {
                    mesh,
                    segment_offset: 64,
                    record_offset: 160,
                    slot: 7,
                    id: 42,
                    name: [1, 2],
                    value: TextureModifierValue::Palette {
                        parameter_bits: 0.75f32.to_bits(),
                        variant: 1,
                    },
                    scroll_record: None,
                },
            ],
            unresolved_names: Vec::new(),
        }),
    };
    let action = |duration, to| {
        AutoRateAction::Play(AutoRatePlay {
            channel: AutoRateChannel::PaletteMorph,
            with_child: false,
            flags: 0,
            mode: None,
            duration,
            from: None,
            to: AutoRateValue::Scalar(to),
            palette: Some(42),
            name: NodeName::Inline(name),
        })
    };
    let target = ActorRef {
        index: id.index,
        number: 1141,
        variant: 0,
    };
    assert!(world.apply_auto_rate(&mut assets, target, &[action(2.0, 0.5)], None)?);
    assert_eq!(
        palette_value(world.actors.get(id).unwrap(), 0, 42, 0)?,
        0.25
    );
    let saved = WorldState::capture(&world);
    let mut traces = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        world.run_actors(&mut assets, 3.0)?;
        assert_eq!(
            palette_value(world.actors.get(id).unwrap(), 0, 42, 0)?,
            0.25
        );
        world.run_actors(&mut assets, 1.0)?;
        assert_eq!(palette_value(world.actors.get(id).unwrap(), 0, 42, 0)?, 0.5);
        world
            .actors
            .get_mut(id)
            .unwrap()
            .animation
            .texture_modifiers
            .set_palette_value(mesh, 42, 0.8)
            .unwrap();
        assert!(world.apply_auto_rate(&mut assets, target, &[action(0.0, 0.9)], None)?);
        let values: Vec<_> = world
            .actors
            .get(id)
            .unwrap()
            .animation
            .texture_modifiers
            .palette_values_for_mesh(mesh)
            .map(|row| row.value)
            .collect();
        assert_eq!(
            values,
            vec![0.9, 0.75],
            "native first-ID setter preserves the duplicate attachment"
        );
        traces.push((values, world.seeded_digest("shared-palette".into())));
    }
    assert_eq!(traces[0], traces[1]);
    Ok(())
}
