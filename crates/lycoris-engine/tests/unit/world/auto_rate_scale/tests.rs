use super::*;
use crate::{
    actors::CreateOutcome,
    auto_rate_named::{AutoRateModelLayout, AutoRateModelNode, AutoRateNodeClass},
    commands::{
        actor_requests::{AutoRateAction, AutoRateChannel, AutoRatePlay, AutoRateValue},
        actor_semantics::{ActorRef, NodeName},
    },
    dynamics::{IDENTITY, NodeChannels},
    placement,
    world::{PlaybackPolicy, World},
};
use lycoris_core::{DiskIndex, GameBuild};
use std::sync::Arc;

struct OneShot {
    calls: usize,
}

struct ScaleSource {
    layout: Option<Arc<AutoRateModelLayout>>,
}
impl EventAssets for ScaleSource {
    fn actor_auto_rate_layout(
        &mut self,
        _: DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<AutoRateModelLayout>>> {
        Ok(self.layout.clone())
    }
}

fn scale_fixture() -> io::Result<(World, ActorId, ActorRef, ScaleSource)> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let file = placement::character_file(1061, GameBuild::Usa);
    let CreateOutcome::Created(id) = world.actors.create(1061, 0, file, 0)? else {
        return Err(io::Error::other("fixture actor not created"));
    };
    let mut name = [0; 16];
    name[..4].copy_from_slice(b"Root");
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.animation.applied.prepare_nodes(
        &[name],
        &[NodeChannels {
            position: [0.; 3],
            rotation: [0., 0., 0., 1.],
            scale: [1.; 3],
            pivot: IDENTITY,
            runtime_root: false,
        }],
    )?;
    let target = ActorRef {
        index: id.index,
        number: 1061,
        variant: 0,
    };
    let source = ScaleSource {
        layout: Some(Arc::new(AutoRateModelLayout {
            nodes: vec![AutoRateModelNode {
                name,
                class: AutoRateNodeClass::Renderer,
                node_type: 1,
                category: 0,
                parent: None,
                children: Vec::new(),
            }],
        })),
    };
    Ok((world, id, target, source))
}

fn scale_request(name: &[u8], to: f32) -> AutoRateAction {
    let mut bytes = [0; 16];
    bytes[..name.len()].copy_from_slice(name);
    AutoRateAction::Play(AutoRatePlay {
        channel: AutoRateChannel::Scale,
        with_child: true,
        flags: 0x0001_0000,
        mode: None,
        duration: 0.0,
        from: None,
        to: AutoRateValue::Vector(placement::Vector3 {
            x: to,
            y: to,
            z: to,
        }),
        palette: None,
        name: NodeName::Inline(bytes),
    })
}

#[test]
fn qualified_scale_noops_are_consumed_without_fabricating_a_write() -> io::Result<()> {
    let (mut world, id, target, mut source) = scale_fixture()?;
    // Native named selection walks the real model but finds no matching object.
    assert!(world.apply_auto_rate(&mut source, target, &[scale_request(b"Missing", 2.3)], None)?);
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.animation.node_scale(0), Some([1.; 3]));
    assert!(actor.auto_rate.node_scales().is_empty());

    // An already-equal endpoint is another native early-out, not an unknown arm.
    assert!(world.apply_auto_rate(&mut source, target, &[scale_request(b"Root", 1.)], None)?);
    assert!(!world.actors.get(id).unwrap().auto_rate.scale_is_working());
    assert_eq!(
        world.actors.get(id).unwrap().animation.node_scale(0),
        Some([1.; 3])
    );

    let change = scale_request(b"Root", 2.3);
    assert!(world.apply_auto_rate(&mut source, target, &[change.clone()], None)?);
    assert_eq!(
        world.actors.get(id).unwrap().animation.node_scale(0),
        Some([2.3; 3])
    );
    let digest = world.seeded_digest("same-scale".into());
    assert!(world.apply_auto_rate(&mut source, target, &[change], None)?);
    assert_eq!(world.seeded_digest("same-scale".into()), digest);
    Ok(())
}

#[test]
fn scale_noop_qualification_still_requires_the_selected_model_source() -> io::Result<()> {
    let (mut world, _, target, mut source) = scale_fixture()?;
    source.layout = None;
    let error = world
        .apply_auto_rate(&mut source, target, &[scale_request(b"Root", 1.)], None)
        .unwrap_err();
    let fault = error
        .get_ref()
        .and_then(|value| value.downcast_ref::<crate::accuracy::UnsupportedBehavior>())
        .unwrap();
    assert_eq!(fault.finding, "AM20");
    Ok(())
}

#[test]
fn authored_scale_dispatch_executes_once_without_an_unimplemented_marker() -> io::Result<()> {
    use crate::commands::{DecodedCommand, actor_semantics::Call, request::RequestOrigin};
    // USA1207#3.1/51 +0x114, with the local character reference resolved to
    // this fixture's real actor. Both world adapters consume the ordered call.
    let command = DecodedCommand {
        offset: 0x114,
        header: 0x8003_0a32,
        opcode: 0x32,
        argument: 3,
        operand_count: 10,
        keep_going: true,
        operands: vec![
            1061,
            0xa000_0800,
            0,
            0x746f_6f52,
            0,
            0,
            0,
            2.3_f32.to_bits(),
            2.3_f32.to_bits(),
            2.3_f32.to_bits(),
        ],
    };
    for scripts in [false, true] {
        let (mut world, id, _, mut source) = scale_fixture()?;
        let mut interpreter = crate::interpreter::Interpreter::new(
            crate::flags::EventFlags::from_words([0; 256]),
            crate::rng::EngineRandom::from_seed(17),
        );
        // The repeated request exercises the unchanged-value early-out too.
        for _ in 0..2 {
            let mutation = world.decode_actor_mutation(&command, None).unwrap();
            assert_eq!(mutation.words_consumed, 10);
            assert_eq!(
                mutation
                    .calls()
                    .filter(|call| matches!(call, Call::AutoRate { .. }))
                    .count(),
                1
            );
            assert!(mutation.unimplemented().next().is_none());
            let origin = RequestOrigin {
                tick: 0,
                slot: 0,
                mode: 0,
                script: 0,
            };
            if scripts {
                world.apply_mutation_with_scripts(
                    &mut source,
                    origin,
                    0x32,
                    mutation,
                    &mut interpreter,
                )?;
            } else {
                world.apply_mutation(&mut source, origin, 0x32, mutation, None)?;
            }
            assert_eq!(
                world.actors.get(id).unwrap().animation.node_scale(0),
                Some([2.3; 3])
            );
            assert!(world.diagnostics().is_empty());
        }
    }
    Ok(())
}

fn indirect_scale_command() -> crate::commands::DecodedCommand {
    // USA e33#3.1/27 +0x160 uses argument0x13 and duration local1008.
    // The fixture substitutes its prepared Root node and the caller's subject.
    crate::commands::DecodedCommand {
        offset: 0x160,
        header: 0x8013_0a32,
        opcode: 0x32,
        argument: 0x13,
        operand_count: 10,
        keep_going: true,
        operands: vec![
            9953,
            0xa000_0800,
            0xabcd_03f0,
            0x746f_6f52,
            0,
            0,
            0,
            2.3_f32.to_bits(),
            2.3_f32.to_bits(),
            2.3_f32.to_bits(),
        ],
    }
}

fn scale_origin() -> crate::commands::request::RequestOrigin {
    crate::commands::request::RequestOrigin {
        tick: 0,
        slot: 4,
        mode: 3,
        script: 27,
    }
}

fn scale_interpreter() -> crate::interpreter::Interpreter {
    crate::interpreter::Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(17),
    )
}

#[test]
fn indirect_scale_duration_uses_the_originating_local_and_its_signed_stop_arm() -> io::Result<()> {
    let (mut world, id, _, mut source) = scale_fixture()?;
    let mut interpreter = scale_interpreter();
    let command = indirect_scale_command();
    interpreter.with_script_value_access(4, |values| -> io::Result<()> {
        let values = values.unwrap();
        values.set(1000, 1061);
        values.set(1008, 30);
        world.actor_semantics_command_with_values(
            &mut source,
            scale_origin(),
            &command,
            Some(values),
        )?;
        assert_eq!(values.get(1008)?, 30);
        Ok(())
    })?;
    assert!(world.actors.get(id).unwrap().auto_rate.scale_is_working());
    assert_eq!(
        world.actors.get(id).unwrap().animation.node_scale(0),
        Some([1.; 3])
    );

    // A negative local selects Stop before any endpoint operands are decoded.
    let mut stop = command.clone();
    stop.operands[1] = 0xa000_0400;
    stop.operands.truncate(7);
    stop.operand_count = 7;
    stop.header = 0x8013_0732;
    interpreter.with_script_value_access(4, |values| -> io::Result<()> {
        let values = values.unwrap();
        values.set(1008, (-1_i32) as u32);
        world.actor_semantics_command_with_values(&mut source, scale_origin(), &stop, Some(values))
    })?;
    assert!(!world.actors.get(id).unwrap().auto_rate.scale_is_working());
    assert_eq!(
        world.actors.get(id).unwrap().animation.node_scale(0),
        Some([1.; 3])
    );

    interpreter.with_script_value_access(4, |values| -> io::Result<()> {
        let values = values.unwrap();
        values.set(1008, 0);
        world.actor_semantics_command_with_values(
            &mut source,
            scale_origin(),
            &command,
            Some(values),
        )
    })?;
    assert_eq!(
        world.actors.get(id).unwrap().animation.node_scale(0),
        Some([2.3; 3])
    );
    assert!(!world.actors.get(id).unwrap().auto_rate.scale_is_working());
    assert!(world.diagnostics().is_empty());
    assert_eq!(
        command.operands[2], 0xabcd_03f0,
        "raw script remains unchanged"
    );
    Ok(())
}

#[test]
fn indirect_duration_consumes_shared_rng_once_before_name_or_model_refusal() -> io::Result<()> {
    let mut random = crate::rng::EngineRandom::from_seed(17);
    let first = random.next_event_value() & 0x7fff_ffff;
    let second = random.next_event_value() & 0x7fff_ffff;
    for missing_name in [false, true] {
        let (mut world, _, _, mut source) = scale_fixture()?;
        let mut interpreter = scale_interpreter();
        let mut command = indirect_scale_command();
        command.operands[2] = 0;
        if missing_name {
            command.operands.truncate(3);
        } else {
            source.layout = None;
        }
        interpreter.with_script_value_access(4, |values| -> io::Result<()> {
            let values = values.unwrap();
            values.set(1000, 1061);
            values.set(0, 30);
            let error = world
                .actor_semantics_command_with_values(
                    &mut source,
                    scale_origin(),
                    &command,
                    Some(values),
                )
                .unwrap_err();
            let fault = error
                .get_ref()
                .and_then(|value| value.downcast_ref::<crate::accuracy::UnsupportedBehavior>())
                .unwrap();
            assert_eq!(fault.finding, if missing_name { "IN01" } else { "AM20" });
            assert_eq!(
                values.get(0)?,
                first,
                "the failed command consumed one draw"
            );
            assert_eq!(values.get(0)?, second, "no duplicate duration read");
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn missing_scale_target_returns_before_reading_the_indirect_duration() -> io::Result<()> {
    let (mut world, _, _, mut source) = scale_fixture()?;
    let mut interpreter = scale_interpreter();
    let mut command = indirect_scale_command();
    command.operands[2] = 0;
    interpreter.with_script_value_access(4, |values| -> io::Result<()> {
        let values = values.unwrap();
        values.set(1000, 12345);
        values.set(0, 30);
        let _ = world.actor_semantics_command_with_values(
            &mut source,
            scale_origin(),
            &command,
            Some(values),
        );
        assert_eq!(values.get(0)?, 30, "target lookup precedes GetEventValue");
        assert_eq!(
            values.get(0)?,
            crate::rng::EngineRandom::from_seed(17).next_event_value() & 0x7fff_ffff
        );
        Ok(())
    })
}

#[test]
fn indirect_scale_duration_refuses_a_missing_script_owner() -> io::Result<()> {
    let (mut world, _, _, mut source) = scale_fixture()?;
    let mut command = indirect_scale_command();
    command.operands[0] = 1061;
    let error = world
        .actor_semantics_command_with_values(&mut source, scale_origin(), &command, None)
        .unwrap_err();
    let fault = error
        .get_ref()
        .and_then(|value| value.downcast_ref::<crate::accuracy::UnsupportedBehavior>())
        .unwrap();
    assert_eq!(fault.finding, "AM20");
    assert_eq!(fault.opcode, Some(0x32));
    assert_eq!(fault.offset, Some(0x160));
    assert_eq!(fault.slot, Some(4));
    assert_eq!(fault.script, Some(27));
    Ok(())
}

impl EventAssets for OneShot {
    fn actor_node_tree(
        &mut self,
        _: DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<crate::particles::tree::Hierarchy>>> {
        self.calls += 1;
        Ok(None)
    }
}

#[test]
fn retained_hierarchy_survives_one_shot_provider_but_model_change_requires_source() -> io::Result<()>
{
    let mut actors = ActorStore::new();
    let file = placement::character_file(1061, GameBuild::Usa)
        .ok_or_else(|| io::Error::other("fixture character file absent"))?;
    let CreateOutcome::Created(id) = actors.create(1061, 0, Some(file), 0)? else {
        return Err(io::Error::other("fixture actor not created"));
    };
    actors
        .get_mut(id)
        .unwrap()
        .animation
        .applied
        .prepare_nodes(
            &[[0; 16]],
            &[NodeChannels {
                position: [0.; 3],
                rotation: [0., 0., 0., 1.],
                scale: [1.; 3],
                pivot: IDENTITY,
                runtime_root: false,
            }],
        )?;
    let mut provider = OneShot { calls: 0 };
    prepare(&mut actors, &mut provider, id, 0, &[0])?;
    assert_eq!(provider.calls, 0, "retained live model must not refetch");
    actors.get_mut(id).unwrap().invalidate_model_facts();
    let error = prepare(&mut actors, &mut provider, id, 1, &[0]).unwrap_err();
    assert_eq!(provider.calls, 1, "model change must demand new source");
    let fault = error
        .get_ref()
        .and_then(|value| value.downcast_ref::<crate::accuracy::UnsupportedBehavior>())
        .ok_or_else(|| io::Error::other("missing typed Scale source fault"))?;
    assert_eq!(fault.finding, "AM20");
    Ok(())
}
