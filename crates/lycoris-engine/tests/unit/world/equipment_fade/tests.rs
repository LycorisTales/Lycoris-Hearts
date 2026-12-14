use super::*;
use crate::{
    commands::actor_requests::{ActorRequest, LifeController, LifeTrigger, LifeTriggerEntry},
    commands::actor_semantics::{ActorRef, WorldMutation},
    life_controller::LifeCondition,
};
fn actor(world: &mut World) -> ActorId {
    let CreateOutcome::Created(id) = world.actors.create(3001, 0, None, 0).unwrap() else {
        panic!("actor")
    };
    id
}
#[test]
fn life_source_command_replaces_flags_and_all_conditions_then_polls_timers() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = actor(&mut world);
    let old = world.equipment_fades.life.ensure(id)?;
    old.flags = 0x83;
    old.field18 = 7;
    old.conditions.push(LifeCondition {
        kind: 6,
        subkind: 0,
        flags: 0x80,
        value: 3001,
    });
    let actor_ref = ActorRef {
        index: 0,
        number: 3001,
        variant: 0,
    };
    let mut mutation = WorldMutation {
        target: Some(actor_ref),
        ..WorldMutation::default()
    };
    mutation
        .requests
        .push(ActorRequest::LifeController(LifeController {
            actor: actor_ref,
            inhibit_delete: true,
            mask: 9,
            triggers: vec![
                LifeTriggerEntry {
                    bit: 0,
                    trigger: LifeTrigger::Timer { frames: 0.5 },
                },
                LifeTriggerEntry {
                    bit: 3,
                    trigger: LifeTrigger::While {
                        character: (3001, 0),
                        condition: 0x10,
                    },
                },
            ],
        }));
    world.apply_mutation(
        &mut NoAssets,
        RequestOrigin {
            tick: 0,
            slot: 0,
            mode: 0,
            script: 0,
        },
        0x35,
        mutation,
        None,
    )?;
    let life = world.equipment_fades.life.get(id).unwrap();
    assert_eq!((life.flags, life.field18, life.conditions.len()), (1, 0, 2));
    world
        .actors
        .get_mut(id)
        .unwrap()
        .auto_rate
        .play_transparency(0, 2, 10., Some(1.), 0.);
    assert!(!world.character_life_run_timed(&mut NoAssets, None, id, 0.25)?);
    assert_eq!(
        world.equipment_fades.life.get(id).unwrap().conditions[0].value,
        0.25f32.to_bits()
    );
    assert!(!world.character_life_run_timed(&mut NoAssets, None, id, 0.25)?);
    assert!(
        world.actors.get(id).is_some(),
        "settled timer does not bypass the remaining fade"
    );
    let saved = crate::checkpoint::WorldState::capture(&world);
    let digest = world.seeded_digest("life timer".into());
    world
        .actors
        .get_mut(id)
        .unwrap()
        .auto_rate
        .stop_transparency(None);
    let mut interpreter = crate::interpreter::Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(17),
    );
    assert!(world.character_life_run_timed(&mut NoAssets, Some(&mut interpreter), id, 0.25)?);
    assert!(world.actors.get(id).is_none());
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("life timer".into()), digest);
    Ok(())
}
struct QualifiedSource;
impl EventAssets for QualifiedSource {
    fn actor_auto_rate_layout(
        &mut self,
        _: lycoris_core::DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<std::sync::Arc<crate::auto_rate_named::AutoRateModelLayout>>> {
        use crate::auto_rate_named::*;
        Ok(Some(std::sync::Arc::new(AutoRateModelLayout {
            nodes: vec![AutoRateModelNode {
                name: [0; 16],
                class: AutoRateNodeClass::Renderer,
                node_type: 1,
                category: 0,
                parent: None,
                children: Vec::new(),
            }],
        })))
    }
    fn actor_colour_layout(
        &mut self,
        _: lycoris_core::DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<std::sync::Arc<crate::animation_colour::ColourModelLayout>>> {
        use crate::animation_colour::*;
        let object = ColourObjectId {
            tree_offset: 0,
            node: 0,
        };
        Ok(Some(std::sync::Arc::new(ColourModelLayout {
            nodes: vec![ColourModelNode {
                source_node_type: 1,
                source_group_shadow_volume: false,
                render_flags: 0,
                name: [0; 16],
                name_hash: 0,
                object,
                destination: ColourDestination::Mesh(object),
            }],
        })))
    }
}
fn qualified() -> io::Result<(World, QualifiedSource, ActorId)> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let file = crate::placement::character_file(3001, GameBuild::Usa);
    let CreateOutcome::Created(id) = world.actors.create(3001, 0, file, 0)? else {
        panic!("actor")
    };
    let a = world.actors.get_mut(id).unwrap();
    a.data_attached = true;
    a.modelling_selector = Some(1);
    let mut source = QualifiedSource;
    world.equipment_fade_attach(&mut source, id)?;
    Ok((world, source, id))
}
fn named_alpha(world: &World, id: ActorId, index: u32) -> f32 {
    world
        .actors
        .get(id)
        .unwrap()
        .auto_rate
        .named_rate(0)
        .unwrap()
        .transparency(index)
}
#[test]
fn qualified_named_attach_then_delete_fade_obeys_life_before_rate_order() -> io::Result<()> {
    let mut interpreter = crate::interpreter::Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(17),
    );
    let (mut world, mut source, id) = qualified()?;
    world.equipment_fade_play(id, 2., 0., 1.)?;
    assert_eq!(named_alpha(&world, id, 1), 0.);
    assert!(
        world
            .actors
            .get(id)
            .unwrap()
            .auto_rate
            .colour_rates()
            .is_empty(),
        "only selected renderer receives fade"
    );
    for expected in [0., 0.5, 1., 1.] {
        super::super::auto_rate_colour::run(world.actors.get_mut(id).unwrap(), 1., 0)?;
        assert_eq!(named_alpha(&world, id, 1), expected);
    }
    assert!(
        !world
            .actors
            .get(id)
            .unwrap()
            .auto_rate
            .named_transparency_is_working()
    );
    assert_eq!(world.equipment_fade_prepare(id)?, Some(id));
    world.equipment_fade_play(id, 2., 1., 0.)?;
    world.equipment_fade_append_delete(id)?;
    let saved = crate::checkpoint::WorldState::capture(&world);
    let mut outcomes = Vec::new();
    for replay in 0..2 {
        if replay != 0 {
            saved.restore(&mut world)?;
        }
        for expected in [1., 0.5, 0., 0.] {
            assert!(
                !world.character_life_run_timed(&mut source, Some(&mut interpreter), id, 1.)?,
                "life polls before this Run's ramp update"
            );
            super::super::auto_rate_colour::run(world.actors.get_mut(id).unwrap(), 1., 0)?;
            assert_eq!(named_alpha(&world, id, 1), expected);
        }
        assert!(
            world.actors.get(id).is_some(),
            "final ramp sample cannot delete early"
        );
        assert!(world.character_life_run_timed(&mut source, Some(&mut interpreter), id, 1.)?);
        assert!(world.actors.get(id).is_none());
        outcomes.push(world.seeded_digest("qualified fade completion".into()));
    }
    assert_eq!(outcomes[0], outcomes[1]);
    Ok(())
}
#[test]
fn qualified_negative_and_nan_duration_preserve_float_branches() -> io::Result<()> {
    let mut interpreter = crate::interpreter::Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(17),
    );
    let (mut world, mut source, id) = qualified()?;
    world.equipment_fade_play(id, -2., 0., 1.)?;
    assert_eq!(named_alpha(&world, id, 1), 1.);
    assert!(
        !world
            .actors
            .get(id)
            .unwrap()
            .auto_rate
            .named_transparency_is_working()
    );
    world.equipment_fade_play(id, -2., 1., 0.)?;
    assert_eq!(named_alpha(&world, id, 1), 0.);
    world.equipment_fade_play(id, f32::NAN, 1., 0.)?;
    assert!(
        world
            .actors
            .get(id)
            .unwrap()
            .auto_rate
            .named_transparency_is_working(),
        "NaN does not take rate<=0 arm"
    );
    assert_eq!(named_alpha(&world, id, 1), 1.);
    world.equipment_fade_prepare(id)?;
    world.equipment_fade_append_delete(id)?;
    assert!(!world.character_life_run_timed(&mut source, Some(&mut interpreter), id, 1.)?);
    super::super::auto_rate_colour::run(world.actors.get_mut(id).unwrap(), 1., 0)?;
    assert_eq!(named_alpha(&world, id, 1), 1.);
    assert!(
        !world
            .actors
            .get(id)
            .unwrap()
            .auto_rate
            .named_transparency_is_working(),
        "0<NaN end is false"
    );
    assert!(world.character_life_run_timed(&mut source, Some(&mut interpreter), id, 1.)?);
    Ok(())
}

#[test]
fn expiration_uses_only_the_second_flag_bit_for_recursive_deletion() -> io::Result<()> {
    for flags in 0..4 {
        let mut world = World::new(GameBuild::Debug, PlaybackPolicy::default());
        let root = actor(&mut world);
        let mut parent = root;
        for variant in 1..=2 {
            world.actors.create(3001, variant, None, 0)?;
            let child = world.actors.find(3001, variant).unwrap();
            world.actors.set_attachment_native(
                child,
                Some(crate::placement::Attachment::CharacterBone {
                    parent,
                    bone: [0; 16],
                    transform: Default::default(),
                }),
            )?;
            parent = child;
        }
        world.equipment_fades.life.ensure(root)?.flags = flags;
        let mut interpreter = crate::interpreter::Interpreter::new(
            crate::flags::EventFlags::from_words([0; 256]),
            crate::rng::EngineRandom::from_seed(17),
        );
        assert!(world.character_life_run_timed(
            &mut NoAssets,
            Some(&mut interpreter),
            root,
            1.0
        )?);
        assert!(world.actors.get(root).is_none());
        assert_eq!(
            world.actors.iter().count(),
            if flags & 2 != 0 { 0 } else { 2 }
        );
        if flags & 2 == 0 {
            let child = world.actors.find(3001, 1).unwrap();
            assert!(world.actors.get(child).unwrap().attachment.is_none());
            assert_eq!(world.actors.children_native(child), vec![parent]);
        }
    }
    Ok(())
}
