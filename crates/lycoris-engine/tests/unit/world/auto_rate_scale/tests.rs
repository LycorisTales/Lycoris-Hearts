use super::*;
use crate::{
    actors::CreateOutcome,
    auto_rate_named::{AutoRateModelLayout, AutoRateModelNode, AutoRateNodeClass},
    commands::actor_semantics::ActorRef,
    dynamics::{IDENTITY, NodeChannels},
    placement,
    world::{PlaybackPolicy, World},
};
use lycoris_core::{DiskIndex, GameBuild};
use std::sync::Arc;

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

#[test]
fn authored_scale_dispatch_executes_once_without_an_unimplemented_marker() -> io::Result<()> {
    use crate::commands::{DecodedCommand, actor_semantics::Call, request::RequestOrigin};
    // The USA disc's 1207#3.1/51 at +0x114, with the local character reference
    // resolved to this fixture's real actor. Both world adapters consume the
    // ordered call.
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
    // The USA disc's e33#3.1/27 at +0x160 uses argument 0x13 and duration
    // local 1008. The fixture substitutes its prepared Root node and the
    // caller's subject.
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
