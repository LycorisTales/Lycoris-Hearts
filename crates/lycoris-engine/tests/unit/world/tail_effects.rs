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

/// CCharacter+5C exists before AttachData: two NULL names are one object, so
/// CreateTailObject 2EA6E4 refuses it and Command37 returns 0 (2CF1A0).
#[test]
fn unattached_root_tail_is_one_object_at_both_ends() -> io::Result<()> {
    let (mut world, id, mut assets) = tail_fixture()?;
    world.actors.get_mut(id).unwrap().data_attached = false;
    let tail = create_tail([NodeName::None, NodeName::None]);
    assert!(!world.apply_character_effects(&mut assets, id, &[tail])?);
    assert!(world.tails.effects.effects().is_empty());
    Ok(())
}

/// CreateObject 312F38 binds +5C only into a category3/type0 node. Without
/// one a NULL name is the lone +5C, whose point is its own +20 (AddNextPoint
/// 314D10..314D78) and whose clear +6C gate reads visibility 0 (2EA3F8).
#[test]
fn unbound_root_tail_end_is_the_lone_character_object() -> io::Result<()> {
    let (mut world, id, mut assets) = tail_fixture()?;
    let actor = world.actors.get_mut(id).unwrap();
    let mut layout = (*actor.animation.colours.as_ref().unwrap().layout).clone();
    layout.nodes[0].destination = ColourDestination::Mesh(layout.nodes[0].object);
    actor.animation.colours = Some(ModelColourState::new(Arc::new(layout))?);
    assert!(world.apply_character_effects(
        &mut assets,
        id,
        &[create_tail([
            NodeName::None,
            NodeName::Inline(named(b"TracDummy02")),
        ])],
    )?);
    let anchors = world.tails.effects.effects()[0].anchors;
    assert!(anchors[0].is_lone_root());
    let frame = world.tail_frame(&mut assets, id, anchors)?;
    assert_eq!(frame.points, [frame.root, [14.0, 25.0, 36.0]]);
    assert_eq!(frame.visibility, 0.0);
    Ok(())
}

/// Command37 2CF4D0..2CF508: a NULL name is CCharacter+5C before AttachData
/// too, so the mosaic is created on that lone object.
#[test]
fn unattached_null_name_mosaic_anchors_on_the_lone_character_object() -> io::Result<()> {
    let (mut world, id, mut assets) = tail_fixture()?;
    world.actors.get_mut(id).unwrap().data_attached = false;
    assert!(world.apply_character_effects(
        &mut assets,
        id,
        &[ChrEffect::CreateMosaic {
            id: 3,
            name: NodeName::None,
            level: 0,
        }],
    )?);
    assert!(world.tails.mosaics[0].lone_root);
    Ok(())
}

/// Command_36 selector 0 (2CFA58): CCharacter+5C takes SetNoRenderFlag while
/// bound and keeps its bits after DetachData; a gated object (PlayVisibility
/// AnimOne 26EB44) is hidden below 0.5 (SetVisibility 1CE8C8).
#[test]
fn draw_flags_follow_no_render_and_gated_visibility() -> io::Result<()> {
    let (mut world, id, mut assets) = tail_fixture()?;
    world.actors.get_mut(id).unwrap().render.no_render = true;
    assert_eq!(world.object_draw_flags(&mut assets, id, None)? & 0x41, 1);
    let actor = world.actors.get_mut(id).unwrap();
    actor.retain_root_draw_flags();
    actor.data_attached = false;
    actor.render.no_render = false;
    assert_eq!(world.object_draw_flags(&mut assets, id, None)? & 0x41, 1);
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    let model = actor.animation.colours.clone().unwrap();
    actor.animation.applied.mark_visibility_animation(1, true);
    actor
        .animation
        .applied
        .write_visibility_for_node(&model, 1, 0.25)?;
    assert_eq!(world.object_draw_flags(&mut assets, id, Some(1))?, 0x60);
    Ok(())
}

/// Clip-out's culling skips a listed mesh carrying +0x6C 0x40 (1F409C) and
/// keeps its culled bit: a gated mesh below 0.5 is hidden, an ungated one
/// is not.
#[test]
fn clip_out_skips_a_gated_mesh_below_half_visibility() -> io::Result<()> {
    let (mut world, id, mut assets) = tail_fixture()?;
    assert!(!world.clip_out_mesh_hidden(&mut assets, id, 1));
    let actor = world.actors.get_mut(id).unwrap();
    let model = actor.animation.colours.clone().unwrap();
    actor.animation.applied.mark_visibility_animation(1, true);
    actor
        .animation
        .applied
        .write_visibility_for_node(&model, 1, 0.25)?;
    assert!(world.clip_out_mesh_hidden(&mut assets, id, 1));
    assert!(!world.clip_out_mesh_hidden(&mut assets, id, 2));
    Ok(())
}
