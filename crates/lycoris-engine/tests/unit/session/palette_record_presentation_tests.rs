use super::*;
use crate::{
    actors::CreateOutcome,
    animation_colour::{
        ColourDestination, ColourModelLayout, ColourModelNode, ColourObjectId, ModelColourState,
    },
    animation_texture_modifier::{
        TextureModifierLayout, TextureModifierOwner, TextureModifierRuntimeState,
        TextureModifierValue,
    },
    world::object_registration::ObjectRegistration,
};

#[test]
fn actor_snapshot_reads_live_visibility_instead_of_pending_rate_start() -> io::Result<()> {
    let mut store = ActorStore::new();
    let CreateOutcome::Created(id) = store.create(7, 0, None, 0)? else {
        unreachable!()
    };
    let object = ColourObjectId {
        tree_offset: 16,
        node: 0,
    };
    let actor = store.get_mut(id).unwrap();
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
    actor.animation.applied.write_visibility_for_node(
        actor.animation.colours.as_ref().unwrap(),
        0,
        0.6,
    )?;
    actor
        .auto_rate
        .play_visibility(0, &[0], 4.0, Some(0.0), 1.0);
    assert_eq!(
        presentation(&store, &ObjectRegistration::default())[0].node_visibility[0].value,
        0.6
    );
    let actor = store.get_mut(id).unwrap();
    actor.animation.applied.write_visibility_for_node(
        actor.animation.colours.as_ref().unwrap(),
        0,
        0.7,
    )?;
    assert_eq!(
        presentation(&store, &ObjectRegistration::default())[0].node_visibility[0].value,
        0.7,
        "later SAF object writes must not be hidden by the rate cache"
    );
    Ok(())
}

#[test]
fn actor_snapshot_reads_retained_scale_after_saf_and_auto_rate() -> io::Result<()> {
    let mut store = ActorStore::new();
    let CreateOutcome::Created(id) = store.create(7, 0, None, 0)? else {
        unreachable!()
    };
    let actor = store.get_mut(id).unwrap();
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
    actor.auto_rate.sync_node_scale_value(0, [1.; 3]);
    assert!(
        actor
            .auto_rate
            .play_scale_nodes(&[0], 0, 4.0, Some([1.; 3]), [2.; 3])
    );
    assert_eq!(
        presentation(&store, &ObjectRegistration::default())[0].node_scales[0].value,
        [1.; 3]
    );
    // SAF or a later rate write changes the same retained object owner.
    assert!(
        store
            .get_mut(id)
            .unwrap()
            .animation
            .set_node_scale(0, [1.25; 3])
    );
    assert_eq!(
        presentation(&store, &ObjectRegistration::default())[0].node_scales[0].value,
        [1.25; 3]
    );
    Ok(())
}
#[test]
fn actor_snapshot_uses_shared_per_record_palette_owner() -> io::Result<()> {
    let mut store = ActorStore::new();
    let CreateOutcome::Created(id) = store.create(7, 0, None, 0)? else {
        return Err(io::Error::other("actor refused"));
    };
    let mesh = ColourObjectId {
        tree_offset: 16,
        node: 0,
    };
    let mut name = [0; 16];
    name[..4].copy_from_slice(b"mesh");
    let actor = store.get_mut(id).unwrap();
    actor.animation.colours = Some(ModelColourState::new(Arc::new(ColourModelLayout {
        nodes: vec![ColourModelNode {
            source_node_type: 1,
            source_group_shadow_volume: false,
            render_flags: 0,
            name_hash: 429,
            name,
            object: mesh,
            destination: ColourDestination::Mesh(mesh),
        }],
    }))?);
    actor.animation.texture_modifiers =
        TextureModifierRuntimeState::from_layout(TextureModifierLayout {
            owners: vec![TextureModifierOwner {
                mesh,
                segment_offset: 128,
                record_offset: 0x104,
                slot: 5,
                id: 7,
                name: [0; 2],
                value: TextureModifierValue::Palette {
                    parameter_bits: 0.0f32.to_bits(),
                    variant: 2,
                },
                scroll_record: None,
            }],
            unresolved_names: Vec::new(),
        })?;
    actor
        .animation
        .texture_modifiers
        .set_palette_value(mesh, 7, 0.75)
        .map_err(io::Error::other)?;
    actor.auto_rate.play_palette_morph(0, 7, 0.0, None, 0.25);
    let published = presentation(&store, &ObjectRegistration::default());
    let row = &published[0];
    assert!(
        row.palette_morph.is_empty(),
        "global ID cache must not repaint all SPF records"
    );
    assert_eq!(
        row.node_palette_morphs,
        vec![NodePaletteMorphPresentation {
            mesh,
            segment_offset: 128,
            record_offset: 0x104,
            slot: 5,
            id: 7,
            variant: 2,
            value: 0.75,
        }]
    );
    assert_eq!(
        row.texture_modifiers,
        vec![NodeTextureModifierPresentation {
            mesh,
            segment_offset: 128,
            record_offset: 0x104,
            slot: 5,
            id: 7,
            name: [0; 2],
            initial: TextureModifierValue::Palette {
                parameter_bits: 0.0f32.to_bits(),
                variant: 2,
            },
            value: TextureModifierValue::Palette {
                parameter_bits: 0.75f32.to_bits(),
                variant: 2,
            },
        }]
    );
    Ok(())
}

#[test]
fn command_cursor_hide_and_retarget_publish_native_model_visibility() -> io::Result<()> {
    use crate::{
        combat::{
            action::ActionState,
            character::{BattleCharacter, CharacterParameters},
            presentation::{TargetCursor, TargetCursorState},
            runtime::BattleEffect,
            setup::{BattleOrder, OrderFlags},
            tactics::{TacticsHistory, TacticsHistoryKind, TacticsOrder, TacticsUser},
        },
        world::background_global::EmptyMapFixtureAssets,
    };

    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(18),
    );
    let mut actors = Vec::new();
    for (number, team) in [(1, 0), (2, 0), (3, 1)] {
        let CreateOutcome::Created(id) = world.actors.create(number, 0, None, 0)? else {
            return Err(io::Error::other("cursor publication fighter absent"));
        };
        let mut character = BattleCharacter::new(
            id,
            BattleOrder {
                character: number,
                instance: 0,
                stand: 0,
                placement_a: 0,
                placement_b: 0,
                placement_c: 0,
                flags: OrderFlags(team | 0x10),
            },
            CharacterParameters {
                hp: 100,
                hp_max: 100,
                ..Default::default()
            },
            ActionState::new(number == 1, [0; 5], 0),
        )?;
        character.leader = true;
        world.battle.characters.push(character);
        world.actors.get_mut(id).unwrap().data_attached = true;
        actors.push(id);
    }
    let [hero, leader, target] = [actors[0], actors[1], actors[2]];
    let mut plugins = crate::world::battle_actors::BattlePlugins::default();
    plugins.ids[0] = 0x101;
    plugins.ids[3] = 0x401;
    world.battle.plugins.insert(hero, plugins);
    let target_actor = world.actors.get_mut(target).unwrap();
    target_actor.placement.position = crate::placement::Vector3::new(12.0, 3.0, 45.0);
    target_actor.display_world = Some(target_actor.placement);
    let mut user = TacticsUser::default();
    user.permanent.push(TacticsHistory {
        serial: 1,
        order: TacticsOrder {
            id: 1,
            sender: leader,
            target: Some(target),
            lifetime: f32::MAX,
        },
        active: true,
        finished: false,
        kind: TacticsHistoryKind::Once,
    });
    world.battle.progression.tactics_users.insert(hero, user);

    let CreateOutcome::Created(cursor_actor) = world.actors.create(0x1029, 0, None, 0)? else {
        return Err(io::Error::other("cursor publication model absent"));
    };
    // USA 2263#0.1/1~0: FSS at 0x2CD0, exactly these four objects.
    // The ring and icon both spawn visible; their +1C words are 4 and 0x20,
    // so hiding must publish the direct handler write, not an authored gate.
    let definitions = [
        ("Root", 3, 0, 0, 420),
        ("maru_Command", 0, 1, 4, 1235),
        ("BillDummy01", 0, 9, 0, 1008),
        ("CommandIcon", 0, 1, 0x20, 1096),
    ];
    let nodes = definitions
        .iter()
        .enumerate()
        .map(
            |(node, &(text, category, node_type, render_flags, name_hash))| {
                let mut name = [0; 16];
                name[..text.len()].copy_from_slice(text.as_bytes());
                let object = ColourObjectId {
                    tree_offset: 0x2CD0,
                    node,
                };
                ColourModelNode {
                    name,
                    name_hash,
                    object,
                    render_flags,
                    source_node_type: node_type,
                    source_group_shadow_volume: false,
                    destination: if node_type == 1 {
                        ColourDestination::Mesh(object)
                    } else {
                        ColourDestination::Unqualified {
                            category,
                            node_type,
                        }
                    },
                }
            },
        )
        .collect::<Vec<_>>();
    let names = nodes.iter().map(|node| node.name).collect::<Vec<_>>();
    let actor = world.actors.get_mut(cursor_actor).unwrap();
    actor.data_attached = true;
    actor.modelling_selector = Some(1);
    actor.animation.colours = Some(ModelColourState::new(Arc::new(ColourModelLayout {
        nodes,
    }))?);
    actor.animation.applied.prepare_nodes(
        &names,
        &vec![
            crate::dynamics::NodeChannels {
                position: [0.; 3],
                rotation: [0., 0., 0., 1.],
                scale: [1.; 3],
                pivot: crate::dynamics::IDENTITY,
                runtime_root: false,
            };
            names.len()
        ],
    )?;
    let mut cursors = [TargetCursor::new(0x1029), TargetCursor::new(0xfc3)];
    for cursor in &mut cursors {
        cursor.state = TargetCursorState::Run;
        cursor.hidden = false;
    }
    cursors[0].actor = Some(cursor_actor);
    world.battle.presentation.cursors = Some(cursors);
    let assert_visibility = |world: &World, value: f32| -> io::Result<TickSnapshot> {
        let snapshot = battle_digest_publication_tests::snapshot_for(world, &interpreter)?;
        let actor = snapshot
            .actors
            .iter()
            .find(|actor| actor.id == cursor_actor)
            .unwrap();
        assert!(actor.visible && actor.data_attached);
        assert_eq!(actor.modelling_selector, Some(1));
        assert_eq!(
            actor.node_visibility,
            (0..4)
                .map(|node| NodeVisibilityPresentation { node, value })
                .collect::<Vec<_>>(),
            "the actual Session publisher must carry every native cursor object write"
        );
        let other = snapshot
            .actors
            .iter()
            .find(|actor| actor.id == target)
            .unwrap();
        assert!(other.visible && other.node_visibility.is_empty());
        Ok(snapshot)
    };
    let run = |world: &mut World, effect: BattleEffect| -> io::Result<()> {
        world.battle_presentation_lifecycle_effect(&mut EmptyMapFixtureAssets, None, &effect)?;
        Ok(())
    };

    // With Jack still the leader, the command marker has no eligible target.
    // Previously model_hidden became true but this snapshot had zero hide rows.
    run(&mut world, BattleEffect::RunTargetCursors)?;
    let hidden = assert_visibility(&world, 0.0)?;
    assert!(world.battle.presentation.cursors.as_ref().unwrap()[0].model_hidden);
    assert!(
        world
            .actors
            .get(cursor_actor)
            .unwrap()
            .auto_rate
            .node_visibilities()
            .iter()
            .all(|channel| channel.ramp.is_none())
    );
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    for _ in 0..2 {
        world.battle.character_mut(hero).unwrap().leader = false;
        run(&mut world, BattleEffect::RunTargetCursors)?;
        let shown = assert_visibility(&world, 1.0)?;
        let published = shown
            .actors
            .iter()
            .find(|actor| actor.id == cursor_actor)
            .unwrap();
        assert_eq!(
            published.placement.position,
            crate::placement::Vector3::new(12.0, 3.0, 45.0)
        );
        assert_eq!(
            world.battle.presentation.cursors.as_ref().unwrap()[0].target,
            Some(target)
        );

        world
            .battle
            .progression
            .tactics_users
            .get_mut(&hero)
            .unwrap()
            .permanent
            .clear();
        run(&mut world, BattleEffect::RunTargetCursors)?;
        let retired = assert_visibility(&world, 0.0)?;
        run(&mut world, BattleEffect::RunTargetCursors)?;
        assert_eq!(assert_visibility(&world, 0.0)?.digest(), retired.digest());

        run(&mut world, BattleEffect::ShowTargetCursors(false))?;
        assert_visibility(&world, 0.0)?;
        run(&mut world, BattleEffect::ShowTargetCursors(true))?;
        assert_visibility(&world, 1.0)?;
        run(&mut world, BattleEffect::RunTargetCursors)?;
        assert_visibility(&world, 0.0)?;
        checkpoint.restore(&mut world)?;
        assert_eq!(assert_visibility(&world, 0.0)?.digest(), hidden.digest());
    }
    Ok(())
}
