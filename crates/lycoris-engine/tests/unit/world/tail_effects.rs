use super::*;
use crate::{actors::CreateOutcome, world::PlaybackPolicy};
use crate::{
    animation_colour::{
        ColourDestination, ColourModelLayout, ColourModelNode, ColourObjectId, ModelColourState,
    },
    commands::actor_requests::TailObjectParam,
    dynamics::{IDENTITY, NodeChannels},
    particles::tree::Hierarchy,
    placement::Vector3,
};
use std::sync::Arc;

struct TailAssets(Arc<Hierarchy>);
impl EventAssets for TailAssets {
    fn actor_node_tree(
        &mut self,
        _: lycoris_core::DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<Hierarchy>>> {
        Ok(Some(self.0.clone()))
    }
}
fn named(value: &[u8]) -> [u8; 16] {
    let mut name = [0; 16];
    for (slot, byte) in name.iter_mut().zip(value) {
        *slot = *byte;
    }
    name
}
fn tail_fixture() -> io::Result<(World, ActorId, TailAssets)> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(
        4034,
        0,
        crate::placement::character_file(4034, lycoris_core::GameBuild::Usa),
        0,
    )?
    else {
        return Err(io::Error::other("tail fixture actor absent"));
    };
    let names = vec![[0; 16], named(b"TracDummy01"), named(b"TracDummy02")];
    let channels = vec![
        NodeChannels {
            position: [999.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            pivot: IDENTITY,
            runtime_root: true,
        },
        NodeChannels {
            position: [1.0, 2.0, 3.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            pivot: IDENTITY,
            runtime_root: false,
        },
        NodeChannels {
            position: [4.0, 5.0, 6.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            pivot: IDENTITY,
            runtime_root: false,
        },
    ];
    let layout = ColourModelLayout {
        nodes: names
            .iter()
            .enumerate()
            .map(|(node, name)| {
                let object = ColourObjectId {
                    tree_offset: 0,
                    node,
                };
                ColourModelNode {
                    source_node_type: if node == 0 { 0 } else { 1 },
                    source_group_shadow_volume: false,
                    render_flags: 8,
                    name: *name,
                    name_hash: 0,
                    object,
                    destination: if node == 0 {
                        ColourDestination::Unqualified {
                            category: 3,
                            node_type: 0,
                        }
                    } else {
                        ColourDestination::Mesh(object)
                    },
                }
            })
            .collect(),
    };
    let model = ModelColourState::new(Arc::new(layout))?;
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.collision_present = false;
    actor.modelling_selector = Some(1);
    actor.placement.position = Vector3::new(10.0, 20.0, 30.0);
    actor.run_display_matrix();
    actor.animation.applied.prepare_nodes(&names, &channels)?;
    for node in 0..3 {
        actor
            .animation
            .applied
            .write_visibility_for_node(&model, node, 1.0)?;
    }
    actor.animation.colours = Some(model);
    Ok((
        world,
        id,
        TailAssets(Arc::new((
            names,
            channels,
            vec![None, Some(0), Some(0)],
            vec![8; 3],
        ))),
    ))
}
fn create_tail(nodes: [NodeName; 2]) -> ChrEffect {
    ChrEffect::CreateTail {
        id: 7,
        nodes,
        param: TailObjectParam {
            zero: 0,
            extra: None,
            width: 4,
            length: 1,
            colour_a: 0x00500a64,
            colour_b: 0x00283c80,
            kind: 1,
            reserved: 0,
        },
    }
}

#[test]
fn model_only_tail_uses_retained_hierarchy_and_replays_its_visibility_and_group_lifetime()
-> io::Result<()> {
    let (mut world, id, mut assets) = tail_fixture()?;
    world.apply_character_effects(
        &mut assets,
        id,
        &[create_tail([
            NodeName::Inline(named(b"TracDummy01")),
            NodeName::Inline(named(b"TracDummy02")),
        ])],
    )?;
    world.run_character_tails(&mut assets)?;
    assert!(!world.actors.get(id).unwrap().collision_present);
    assert_eq!(world.tails.draws.len(), 1);
    // Init seeds a pair with no valid predecessor. The first Run retains
    // MakeSpf's [0,0,1] vertices; the second Run fills the first real strip.
    let anchors = world.tails.effects.effects()[0].anchors;
    assert_eq!(
        world.tail_frame(&mut assets, id, anchors)?.points,
        [[11.0, 22.0, 33.0], [14.0, 25.0, 36.0]]
    );
    assert_eq!(
        world.tails.draws[0].vertices[0].position,
        [10.0, 20.0, 31.0]
    );
    world.run_character_tails(&mut assets)?;
    assert_eq!(
        world.tails.draws[0].vertices[0].position,
        [11.0, 22.0, 33.0]
    );
    assert_eq!(
        world.tails.draws[0].vertices[1].position,
        [14.0, 25.0, 36.0]
    );
    let saved = crate::checkpoint::WorldState::capture(&world);
    let run = |world: &mut World, assets: &mut TailAssets| -> io::Result<Vec<TailDraw>> {
        let actor = world.actors.get_mut(id).unwrap();
        actor.render.no_render = true;
        actor.placement.position = Vector3::new(100.0, 200.0, 300.0);
        world.run_character_tails(assets)?;
        assert!(world.tails.draws.is_empty());
        let anchors = world.tails.effects.effects()[0].anchors;
        let frame = world.tail_frame(assets, id, anchors)?;
        assert_eq!(frame.root, [10.0, 20.0, 30.0]);
        assert_eq!(frame.points, [[11.0, 22.0, 33.0], [14.0, 25.0, 36.0]]);
        world.actors.get_mut(id).unwrap().render.no_render = false;
        world.run_character_tails(assets)?;
        Ok(world.tails.draws.clone())
    };
    let first = run(&mut world, &mut assets)?;
    saved.restore(&mut world)?;
    assert_eq!(run(&mut world, &mut assets)?, first);
    world.release_tail_effects(id);
    assert!(world.tails.effects.effects().is_empty());
    assert!(world.tails.draws.is_empty());
    assert!(world.tails.registrations.is_empty());
    Ok(())
}

#[test]
fn null_anchor_binds_the_real_unnamed_root_and_missing_named_anchors_refuse_creation()
-> io::Result<()> {
    let (mut world, id, mut assets) = tail_fixture()?;
    world.apply_character_effects(
        &mut assets,
        id,
        &[create_tail([
            NodeName::None,
            NodeName::Inline(named(b"TracDummy02")),
        ])],
    )?;
    assert_eq!(world.tails.effects.effects()[0].anchors[0].node, 0);
    world.run_character_tails(&mut assets)?;
    world.run_character_tails(&mut assets)?;
    assert_eq!(
        world.tails.draws[0].vertices[0].position,
        [10.0, 20.0, 30.0]
    );
    world.release_tail_effects(id);
    let before = world.tails.clone();
    assert!(
        world
            .apply_character_effects(
                &mut assets,
                id,
                &[create_tail([
                    NodeName::Inline(named(b"absent")),
                    NodeName::Inline(named(b"absent")),
                ])]
            )
            .is_err()
    );
    assert_eq!(world.tails, before);
    assert!(
        !world
            .tails
            .effects
            .effects()
            .iter()
            .any(|effect| effect.id == 7)
    );
    Ok(())
}

#[test]
fn ground_toggle_requires_an_existing_native_record_and_checkpoint_preserves_it() -> io::Result<()>
{
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(actor) = world.actors.create(1127, 0, None, 0)? else {
        panic!("fixture actor absent");
    };
    let actions = [ChrEffect::SetSecondRecordFlag { value: true }];
    world.apply_character_effects(&mut super::super::NoAssets, actor, &actions)?;
    assert!(!world.actors.get(actor).unwrap().ground_effect_enabled);
    let entry = world.actors.get_mut(actor).unwrap();
    entry.data_attached = true;
    entry.attributes = Some(crate::actors::AttributeFacts {
        ground_effect: true,
        ..Default::default()
    });
    entry.ground_effect_warmup = 3;
    world.apply_character_effects(&mut super::super::NoAssets, actor, &actions)?;
    assert!(world.actors.get(actor).unwrap().ground_effect_enabled);
    let saved = crate::checkpoint::WorldState::capture(&world);
    world.apply_character_effects(
        &mut super::super::NoAssets,
        actor,
        &[ChrEffect::SetSecondRecordFlag { value: false }],
    )?;
    assert!(!world.actors.get(actor).unwrap().ground_effect_enabled);
    saved.restore(&mut world)?;
    assert!(world.actors.get(actor).unwrap().ground_effect_enabled);
    assert_eq!(world.actors.get(actor).unwrap().ground_effect_warmup, 3);
    world
        .actors
        .get_mut(actor)
        .unwrap()
        .invalidate_model_facts();
    assert!(!world.actors.get(actor).unwrap().ground_effect_enabled);
    Ok(())
}

#[test]
fn independent_tail_task_is_between_native_level_four_and_twelve() {
    use crate::session::{RUN_ORDER, RunPhase};
    let index = |phase| RUN_ORDER.iter().position(|value| *value == phase).unwrap();
    assert!(index(RunPhase::BattleVisuals) < index(RunPhase::CharacterTails));
    assert!(index(RunPhase::CharacterTails) < index(RunPhase::BattleVisualTail));
}

#[test]
fn model_admission_enables_only_the_qualified_ground_class() -> io::Result<()> {
    for (has_class, clone) in [(true, false), (false, false), (true, true)] {
        let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
        let CreateOutcome::Created(id) = world.actors.create(1127, 0, None, 0)? else {
            return Err(io::Error::other("actor fixture absent"));
        };
        let actor = world.actors.get_mut(id).unwrap();
        actor.data_attached = true;
        actor.attributes = Some(crate::actors::AttributeFacts {
            ground_effect: has_class,
            ..Default::default()
        });
        actor.clone_of = clone.then_some(id);
        world.tail_model_attached(&mut super::super::NoAssets, id)?;
        assert_eq!(
            world.actors.get(id).unwrap().ground_effect_enabled,
            has_class && !clone
        );
    }
    Ok(())
}

#[test]
fn disabling_an_existing_ground_record_holds_warmup_and_foot_history() -> io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.field_active = true;
    world.map.displayed = Some(14);
    let CreateOutcome::Created(id) = world.actors.create(1127, 0, None, 0)? else {
        return Err(io::Error::other("actor fixture absent"));
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.collision_present = true;
    actor.attributes = Some(crate::actors::AttributeFacts {
        ground_effect: true,
        ..Default::default()
    });
    actor.ground_effect_warmup = 3;
    actor.ground_airborne_mask = 5;
    world.ground_effect_audio_stage(&mut super::super::NoAssets)?;
    assert_eq!(world.actors.get(id).unwrap().ground_effect_warmup, 3);
    assert_eq!(world.actors.get(id).unwrap().ground_airborne_mask, 5);
    world.apply_character_effects(
        &mut super::super::NoAssets,
        id,
        &[ChrEffect::SetSecondRecordFlag { value: true }],
    )?;
    world.ground_effect_audio_stage(&mut super::super::NoAssets)?;
    assert_eq!(world.actors.get(id).unwrap().ground_effect_warmup, 2);
    assert_eq!(world.actors.get(id).unwrap().ground_airborne_mask, 5);
    Ok(())
}
