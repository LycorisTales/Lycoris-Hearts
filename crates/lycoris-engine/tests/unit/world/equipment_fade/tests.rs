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
fn life_source_command_replaces_flags_and_all_conditions_then_polls_native_timers() -> io::Result<()>
{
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
                    trigger: LifeTrigger::Timer { seconds: 0.5 },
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
#[test]
fn life_unowned_predicate_is_strict_stop_or_named_preview_fallback() -> io::Result<()> {
    for preview in [false, true] {
        let mut policy = PlaybackPolicy::default();
        if preview {
            policy.accuracy = crate::accuracy::AccuracyPolicy::Preview;
        }
        let mut world = World::new(GameBuild::Usa, policy);
        let id = actor(&mut world);
        world
            .equipment_fades
            .life
            .ensure(id)?
            .conditions
            .push(LifeCondition {
                kind: 6,
                subkind: 0,
                flags: 0x80,
                value: 3001,
            });
        world.actors.get_mut(id).unwrap().data_attached = true;
        let mut interpreter = crate::interpreter::Interpreter::new(
            crate::flags::EventFlags::from_words([0; 256]),
            crate::rng::EngineRandom::from_seed(17),
        );
        let result =
            world.character_life_run_timed(&mut NoAssets, Some(&mut interpreter), id, 1. / 60.);
        if preview {
            assert!(result?);
            assert!(world.diagnostics().iter().any(|d| {
                d.message.contains("LC01")
                    && d.message
                        .contains("treat only the unresolved life condition as settled")
            }));
        } else {
            assert!(result.unwrap_err().to_string().contains("LC01"));
            assert!(world.actors.get(id).is_some());
            assert_eq!(
                world.equipment_fades.life.get(id).unwrap().conditions.len(),
                1
            );
        }
    }
    Ok(())
}
#[test]
fn native_absence_allocates_life_then_immediate_fallback_and_attach_skip() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = actor(&mut world);
    assert_eq!(world.equipment_fade_prepare(id)?, None);
    assert!(
        world
            .equipment_fades
            .life
            .get(id)
            .unwrap()
            .conditions
            .is_empty()
    );
    world.equipment_fade_play(id, 4., 0., 1.)?;
    assert!(
        world
            .actors
            .get(id)
            .unwrap()
            .auto_rate
            .colour_rates()
            .is_empty()
    );
    Ok(())
}
#[test]
fn unowned_destination_retains_native_presence_and_refuses_only_real_fade() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = actor(&mut world);
    world.equipment_fade_attach(&mut NoAssets, id)?;
    assert_eq!(world.equipment_fade_prepare(id)?, Some(id));
    assert_eq!(
        world
            .equipment_fade_play(id, 4., 1., 0.)
            .unwrap_err()
            .kind(),
        io::ErrorKind::Unsupported
    );
    world.equipment_fade_append_delete(id)?;
    let saved = crate::checkpoint::WorldState::capture(&world);
    let digest = world.seeded_digest("fade binding".into());
    world.equipment_fade_detach(id)?;
    assert!(
        world.equipment_fades.life.get(id).is_some(),
        "model detach retains life controller"
    );
    assert!(world.equipment_fades.slot(id)?.is_none());
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("fade binding".into()), digest);
    Ok(())
}
#[test]
fn life_polls_all_indices_and_missing_autorate_settles() -> io::Result<()> {
    let mut interpreter = crate::interpreter::Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(17),
    );
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let id = actor(&mut world);
    world.equipment_fades.slots[usize::from(id.index)] = Some(AutoRateSlot {
        owner: id,
        destinations: Destinations::Qualified(Vec::new()),
    });
    world.equipment_fade_prepare(id)?;
    world.equipment_fade_append_delete(id)?;
    // Independent channel2 holds the native kind1,indexFF condition.
    world
        .actors
        .get_mut(id)
        .unwrap()
        .auto_rate
        .play_transparency(0, 2, 10., Some(1.), 0.);
    assert!(!world.equipment_life_run_with_scripts(&mut NoAssets, Some(&mut interpreter), id)?);
    assert!(world.actors.get(id).is_some());
    world
        .actors
        .get_mut(id)
        .unwrap()
        .auto_rate
        .stop_transparency(None);
    assert!(world.equipment_life_run_with_scripts(&mut NoAssets, Some(&mut interpreter), id)?);
    assert!(world.actors.get(id).is_none());
    assert!(world.equipment_fades.life.get(id).is_none());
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
                !world.equipment_life_run_with_scripts(&mut source, Some(&mut interpreter), id)?,
                "life polls before this Run's ramp update"
            );
            super::super::auto_rate_colour::run(world.actors.get_mut(id).unwrap(), 1., 0)?;
            assert_eq!(named_alpha(&world, id, 1), expected);
        }
        assert!(
            world.actors.get(id).is_some(),
            "final ramp sample cannot delete early"
        );
        assert!(world.equipment_life_run_with_scripts(&mut source, Some(&mut interpreter), id)?);
        assert!(world.actors.get(id).is_none());
        outcomes.push(world.seeded_digest("qualified fade completion".into()));
    }
    assert_eq!(outcomes[0], outcomes[1]);
    Ok(())
}
#[test]
fn qualified_negative_and_nan_duration_preserve_native_float_branches() -> io::Result<()> {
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
    assert!(!world.equipment_life_run_with_scripts(&mut source, Some(&mut interpreter), id)?);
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
    assert!(world.equipment_life_run_with_scripts(&mut source, Some(&mut interpreter), id)?);
    Ok(())
}
#[test]
fn qualified_settled_fade_honours_hidden_and_halt_life_admission() -> io::Result<()> {
    let mut interpreter = crate::interpreter::Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(17),
    );
    let (mut world, mut source, id) = qualified()?;
    world.equipment_fade_prepare(id)?;
    world.equipment_fade_play(id, -1., 1., 0.)?;
    world.equipment_fade_append_delete(id)?;
    world.actors.get_mut(id).unwrap().render.no_render = true;
    world.equipment_loadcheck_stage_with_scripts(&mut source, Some(&mut interpreter))?;
    assert!(world.actors.get(id).is_some());
    let a = world.actors.get_mut(id).unwrap();
    a.render.no_render = false;
    a.halt_mask = 1;
    world.equipment_loadcheck_stage_with_scripts(&mut source, Some(&mut interpreter))?;
    assert!(world.actors.get(id).is_some());
    world.actors.get_mut(id).unwrap().halt_mask = 0;
    world.equipment_loadcheck_stage_with_scripts(&mut source, Some(&mut interpreter))?;
    assert!(world.actors.get(id).is_none());
    Ok(())
}

#[test]
fn qualified_other_named_transparency_index_holds_equipment_deletion() -> io::Result<()> {
    let mut interpreter = crate::interpreter::Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(17),
    );
    let (mut world, mut source, id) = qualified()?;
    world.equipment_fade_prepare(id)?;
    world.equipment_fade_play(id, -1., 1., 0.)?;
    world.equipment_fade_append_delete(id)?;
    world
        .actors
        .get_mut(id)
        .unwrap()
        .auto_rate
        .play_transparency_nodes(&[0], 0, 2, 3., Some(1.), 0.);
    assert!(
        !world
            .actors
            .get(id)
            .unwrap()
            .auto_rate
            .named_rate(0)
            .unwrap()
            .transparency_is_working(1)
    );
    assert!(
        !world.equipment_life_run_with_scripts(&mut source, Some(&mut interpreter), id)?,
        "native indexFF sees independent named index2"
    );
    world
        .actors
        .get_mut(id)
        .unwrap()
        .auto_rate
        .stop_transparency(Some(2));
    assert!(world.equipment_life_run_with_scripts(&mut source, Some(&mut interpreter), id)?);
    Ok(())
}
