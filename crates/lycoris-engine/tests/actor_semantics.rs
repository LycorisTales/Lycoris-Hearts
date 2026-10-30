use lycoris_engine::{
    commands::actor_requests::{
        ActorRequest, AttributeValue, AttributeWrite, AutoRateAction, AutoRateChannel,
        AutoRatePlay, AutoRateValue, CaptureOperation, CaptureSetup, ChrEffect, TailObjectParam,
        TailSettings,
    },
    commands::actor_semantics::{
        AbstractionEntry, ActorRef, ActorView, BackgroundView, Call, DecodedArgs, Effect,
        FieldValue, ModellingSelector, NodeName, NodeQuery, RotateTarget, SubMode, Target,
        Unimplemented, WorldMutation, WorldView, execute,
    },
    head_look::{HeadLookRequest, LookTarget},
    movement::MoveStartSource,
    person::PersonManager,
    placement::Vector3,
};
use std::io;

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// One live character with every sub-manager present, so a test that wants a
/// missing one removes it explicitly.
fn actor(index: u16, number: u32, variant: u32) -> ActorView {
    ActorView {
        index,
        number,
        packed: variant,
        flags_0a: 0,
        handler: true,
        parent: false,
        parent_node: false,
        anim: true,
        move_class: true,
        rotate_class: true,
        option_class: true,
        collision_class: true,
        display_record: true,
        auto_rate_record: true,
        animation_speed_record: true,
        collision_override: false,
    }
}

fn view<'a>(actors: &'a [ActorView], abstraction: &'a [AbstractionEntry]) -> WorldView<'a> {
    WorldView {
        actors,
        background: BackgroundView {
            kind: 1,
            scene: true,
        },
        abstraction,
        script_characters: None,
        current_character: 0,
        armour_type: None,
        persons: None,
        battle: false,
    }
}

fn args<'a>(opcode: u8, argument: u8, operands: &'a [u32]) -> DecodedArgs<'a> {
    DecodedArgs {
        opcode,
        argument,
        operand_count: operands.len() as u8,
        operands,
        default_character: 7,
        default_variant: 0,
        object_name: None,
    }
}

fn run(
    opcode: u8,
    argument: u8,
    operands: &[u32],
    actors: &[ActorView],
) -> io::Result<WorldMutation> {
    let world = view(actors, &[]);
    execute(&args(opcode, argument, operands), &world).map_err(io::Error::from)
}

/// The one live actor the shared fixtures resolve to: character 7, variant 0.
fn one() -> [ActorView; 1] {
    [actor(3, 7, 0)]
}

fn target(index: u16, number: u32, variant: u32) -> ActorRef {
    ActorRef {
        index,
        number,
        variant,
    }
}

fn first_call(mutation: &WorldMutation) -> io::Result<Call> {
    mutation
        .calls()
        .next()
        .cloned()
        .ok_or_else(|| io::Error::other("the mutation made no call"))
}

fn nth_call(mutation: &WorldMutation, index: usize) -> io::Result<Call> {
    mutation
        .calls()
        .nth(index)
        .cloned()
        .ok_or_else(|| io::Error::other("the mutation made too few calls"))
}

fn first_request(mutation: &WorldMutation) -> io::Result<ActorRequest> {
    mutation
        .requests()
        .next()
        .cloned()
        .ok_or_else(|| io::Error::other("the mutation carried no typed request"))
}

/// The `Effect::Unimplemented` every typed request is paired with, in the
/// position the callee would have run.
fn first_open(mutation: &WorldMutation) -> io::Result<Unimplemented> {
    mutation
        .unimplemented()
        .next()
        .ok_or_else(|| io::Error::other("the mutation reported no open arm"))
}

fn bits(value: f32) -> u32 {
    value.to_bits()
}

// ---------------------------------------------------------------------------
// 0x20 — create and load
// ---------------------------------------------------------------------------

#[test]
fn command_20_creates_and_loads_every_flagged_slot() -> io::Result<()> {
    // flags = 1 (modelling) | 2 (action) | 0x20 (bit 5 => animation slot 3).
    let operands = [
        0x0000_000B,
        0x0000_0023,
        0x0000_0004,
        0x0000_0011,
        0x0000_1402,
    ];
    let mutation = run(0x20, 0x01, &operands, &[])?;
    assert_eq!(mutation.words_consumed, 5);
    let calls: Vec<Call> = mutation.calls().cloned().collect();
    assert_eq!(calls.len(), 5);
    assert_eq!(
        calls[0],
        Call::CreateCharacter {
            number: 11,
            variant: 0,
            mask: 0xFF,
        }
    );
    assert_eq!(calls[1], Call::SetEventValue { id: 17, value: 11 });
    let Call::LoadModelingData {
        modelling,
        second,
        attach,
        ..
    } = calls[2]
    else {
        return Err(io::Error::other("expected a modelling load"));
    };
    assert_eq!(modelling, ModellingSelector::Literal(4));
    assert_eq!(second, 0);
    assert!(
        !attach,
        "opcode 0x20 passes zero as load modeling data's attach argument"
    );
    assert!(matches!(
        calls[3],
        Call::LoadActionData { action: 0x11, .. }
    ));
    assert!(matches!(
        calls[4],
        Call::LoadAnimationData {
            slot: 3,
            set: 0x1402,
            ..
        }
    ));
    Ok(())
}

#[test]
fn command_20_stores_the_empty_variant_and_yields_to_schedule_lists() -> io::Result<()> {
    // Raw variant 200 creates from 10; GetEmptyCharaID (USA2D4188) skips the
    // live 10, and the slot byte (2D4208) stores the 11 it picked.
    let live = [actor(3, 11, 10)];
    let mutation = run(0x20, 0x01, &[0x00C8_000B, 0], &live)?;
    assert_eq!(
        first_call(&mutation)?,
        Call::CreateCharacter {
            number: 11,
            variant: 11,
            mask: 0xFF,
        }
    );
    let writes: Vec<_> = mutation.writes().collect();
    assert_eq!(writes[0].target, Target::ScriptSlot);
    assert_eq!(writes[0].offset, 0x5B);
    assert_eq!(writes[0].value, FieldValue::U8(11));

    // USA2D434C..2D4418: outside battle a scheduled person loads neither its
    // action nor its animation sets, and no SetError is raised.
    let mut persons = PersonManager::default();
    persons.people[11].list = 4;
    let operands = [0x0000_000B, 0x6, 0x11, 0x1402];
    let world = WorldView {
        persons: Some(&persons),
        ..view(&[], &[])
    };
    let mutation = execute(&args(0x20, 0x01, &operands), &world).map_err(io::Error::from)?;
    assert!(mutation.failure().is_none());
    assert!(!mutation.calls().any(|call| matches!(
        call,
        Call::LoadActionData { .. } | Call::LoadAnimationData { .. }
    )));
    let world = WorldView {
        battle: true,
        ..world
    };
    let mutation = execute(&args(0x20, 0x01, &operands), &world).map_err(io::Error::from)?;
    assert!(
        mutation
            .calls()
            .any(|call| matches!(call, Call::LoadActionData { .. }))
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// 0x21 — delete / detach
// ---------------------------------------------------------------------------

#[test]
fn command_21_deletes_or_detaches() -> io::Result<()> {
    let live = one();
    let mutation = run(0x21, 0x80, &[0x0000_0001], &live)?;
    assert_eq!(
        first_call(&mutation)?,
        Call::DeleteCharacter {
            actor: target(3, 7, 0),
            flags: 1,
        }
    );
    let mutation = run(0x21, 0x00, &[0x0000_0006], &live)?;
    assert_eq!(
        first_call(&mutation)?,
        Call::DetachData {
            actor: target(3, 7, 0),
            mode: 3,
        }
    );
    // Neither arm raises a SetError when the character is not live.
    let mutation = run(0x21, 0x00, &[0x0000_0000], &[])?;
    assert!(mutation.failure().is_none());
    assert_eq!(mutation.calls().count(), 0);
    Ok(())
}

// ---------------------------------------------------------------------------
// 0x22 — attach and render flags
// ---------------------------------------------------------------------------

#[test]
fn command_22_writes_the_four_flag_fields_in_order() -> io::Result<()> {
    let live = one();
    // argument 0x82: bit 7 no-render, bit 1 display halt, bit 2 clear.
    let mutation = run(0x22, 0x82, &[], &live)?;
    let effects = &mutation.effects;
    assert_eq!(effects.len(), 6);
    let writes: Vec<_> = mutation.writes().collect();
    assert_eq!(writes[0].target, Target::Character(target(3, 7, 0)));
    assert_eq!(writes[0].offset, 0x0A);
    assert_eq!(writes[0].value, FieldValue::Bit { bit: 0, set: true });
    assert_eq!(writes[1].target, Target::DisplayRecord(target(3, 7, 0)));
    assert_eq!(writes[1].value, FieldValue::Bit { bit: 0, set: true });
    // bit 1 is the *inverse* of argument bit 2.
    assert_eq!(writes[2].value, FieldValue::Bit { bit: 1, set: true });
    assert_eq!(writes[3].value, FieldValue::Bit { bit: 2, set: true });

    let mutation = run(0x22, 0xC4, &[], &live)?;
    assert_eq!(
        first_call(&mutation)?,
        Call::SetNoRenderFlagWithChild {
            actor: target(3, 7, 0),
            value: true,
        }
    );
    let writes: Vec<_> = mutation.writes().collect();
    // Argument bit 2 set => `+0x0A` bit 1 is cleared.
    assert_eq!(writes[1].value, FieldValue::Bit { bit: 1, set: false });
    Ok(())
}

// ---------------------------------------------------------------------------
// 0x23 — the animation switch
// ---------------------------------------------------------------------------

#[test]
fn command_23_sub_flags_select_the_animdat_copies() -> io::Result<()> {
    let live = one();
    let world = view(&live, &[]);
    let operands = [0x000E_0006, 0x0400_0001];
    let mut command = args(0x23, 0x00, &operands);
    command.object_name = Some(*b"HEAD\0\0\0\0\0\0\0\0\0\0\0\0");
    let mutation = execute(&command, &world).map_err(io::Error::from)?;
    let Call::Animation { copies, .. } = nth_call(&mutation, 1)? else {
        return Err(io::Error::other("expected a switch"));
    };
    assert!(copies.object_name);
    assert!(copies.event_floats);
    assert!(copies.slot_quads);

    let mutation = execute(&args(0x23, 0x00, &operands), &world).map_err(io::Error::from)?;
    let Call::Animation { copies, .. } = nth_call(&mutation, 1)? else {
        return Err(io::Error::other("expected a switch"));
    };
    assert!(!copies.object_name);

    // USA2D3C0C: selector 0 takes the Ez arm whatever argument bits 6-7 say.
    let mutation = run(0x23, 0x40, &[0x0000_0001, 0x0000_0005], &live)?;
    assert!(matches!(first_call(&mutation)?, Call::Animation { .. }));
    Ok(())
}

// ---------------------------------------------------------------------------
// 0x26 / 0x27 — parents
// ---------------------------------------------------------------------------

#[test]
fn command_26_attaches_to_a_bone_and_overrides_collision() -> io::Result<()> {
    let mut live = [actor(3, 7, 0), actor(4, 9, 0)];
    live[0].parent_node = true;
    live[0].collision_override = true;
    // argument: bit 0 child word, bit 1 parent word, name selector 1
    // (`(arg >> 2) & 3 == 1`), flags `arg >> 5 == 2`.
    let argument = 0x01 | 0x02 | 0x04 | 0x40;
    let operands = [
        0x0000_0007,
        0x0000_0009,
        0x4441_4548,
        0x0000_0000,
        0x0000_0000,
        0x0000_0000,
    ];
    let mutation = run(0x26, argument, &operands, &live)?;
    assert_eq!(mutation.words_consumed, 6);
    let calls: Vec<Call> = mutation.calls().cloned().collect();
    let Call::AttachParent {
        child,
        parent,
        name,
        flags,
    } = calls[0]
    else {
        return Err(io::Error::other("expected an attach"));
    };
    assert_eq!(child, target(3, 7, 0));
    assert_eq!(parent, target(4, 9, 0));
    assert_eq!(flags, 2);
    let NodeName::Inline(bytes) = name else {
        return Err(io::Error::other("expected an inline name"));
    };
    assert_eq!(&bytes[..4], b"HEAD");
    // USA2D3708: the override is keyed on the parent the attach leaves, so
    // it follows every attach of a child with a collision record.
    assert_eq!(
        calls[1],
        Call::ParentCollisionOverride {
            actor: target(3, 7, 0),
            attached: true,
        }
    );
    // The restore of an earlier override runs before the attach.
    let writes: Vec<_> = mutation.writes().collect();
    assert_eq!(writes.len(), 2);
    assert_eq!(writes[0].target, Target::Collision(target(3, 7, 0)));
    assert_eq!(writes[0].offset, 0x04);
    assert_eq!(writes[0].value, FieldValue::U32(0));
    assert_eq!(writes[1].value, FieldValue::Bit { bit: 2, set: false });

    // A first attach (no override yet) still asks for it.
    live[0].collision_override = false;
    live[0].parent_node = false;
    let mutation = run(0x26, argument, &operands, &live)?;
    assert_eq!(mutation.writes().count(), 0);
    assert!(matches!(
        nth_call(&mutation, 1)?,
        Call::ParentCollisionOverride { attached: true, .. }
    ));

    let same = [0x0000_0007, 0x0000_0007];
    let mutation = run(0x26, 0x03, &same, &live)?;
    let failure = mutation
        .failure()
        .ok_or_else(|| io::Error::other("expected a error"))?;
    assert_eq!(failure.line, 582);
    Ok(())
}

#[test]
fn command_27_follows_the_parent_character_pointer() -> io::Result<()> {
    // USA2D336C: a background parent leaves chr+0x34 null, so even flags 6
    // take the CBackGround arm; the collision restore follows either arm.
    let mut live = one();
    live[0].parent = true;
    let mutation = run(0x27, 0xC0, &[], &live)?;
    assert_eq!(
        first_call(&mutation)?,
        Call::DetachBackgroundParent {
            actor: target(3, 7, 0),
            flags: 0,
        }
    );
    assert_eq!(
        nth_call(&mutation, 1)?,
        Call::ParentCollisionOverride {
            actor: target(3, 7, 0),
            attached: false,
        }
    );
    live[0].parent_node = true;
    let mutation = run(0x27, 0xC0, &[], &live)?;
    assert_eq!(
        first_call(&mutation)?,
        Call::DetachParent {
            actor: target(3, 7, 0),
            flags: 6,
        }
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// 0x28 / 0x29 / 0x2a — movement entry
// ---------------------------------------------------------------------------

#[test]
fn command_2a_mode_zero_starts_a_walk() -> io::Result<()> {
    let live = one();
    let mutation = run(0x2a, 0x00, &[0x0000_0000], &live)?;
    let Call::MoveControl { request, .. } = first_call(&mutation)? else {
        return Err(io::Error::other("expected a move control"));
    };
    assert_eq!(request.mode, 0);
    assert_eq!(
        request.source,
        Some(MoveStartSource::Literal {
            percent: 0.0,
            flags: 0,
        })
    );
    assert_eq!(
        nth_call(&mutation, 1)?,
        Call::InhibitionCharacter {
            actor: target(3, 7, 0),
        }
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// 0x2d — rotate and head-look
// ---------------------------------------------------------------------------

#[test]
fn command_2d_rotate_operation_zero_sets_a_vector_target() -> io::Result<()> {
    let live = one();
    // frames 30, operation 0, lane bits 6 and 7 set.
    let control = 0x001E_00C0;
    let operands = [
        control,
        bits(0.25),
        bits(0.5),
        bits(1.0),
        bits(2.0),
        bits(3.0),
    ];
    let mutation = run(0x2d, 0x00, &operands, &live)?;
    assert_eq!(mutation.words_consumed, 6);
    let writes: Vec<_> = mutation.writes().collect();
    assert_eq!(writes[0].offset, 0x40);
    assert_eq!(writes[0].value, FieldValue::F32(0.2));
    let Call::Rotate { request, .. } = nth_call(&mutation, 1)? else {
        return Err(io::Error::other("expected a rotate"));
    };
    assert_eq!(request.operation, 0);
    assert_eq!(request.duration, 30.0);
    assert_eq!(request.euler, [0.25, 0.5, 0.0]);

    assert_eq!(request.flags, 0b11);
    let RotateTarget::Vector(value) = request.target else {
        return Err(io::Error::other("expected a vector target"));
    };
    assert_eq!(value.as_array(), [1.0, 2.0, 3.0]);
    Ok(())
}

#[test]
fn command_2d_option_passes_the_node_and_tests_the_class_first() -> io::Result<()> {
    let mut live = [actor(3, 7, 0), actor(4, 9, 0)];
    // frames 10, control bit 11, option arm, mode 1; argument: inline name
    // (selector 1) and a second character word with a nonzero top byte.
    let control = 0x000A_0A01;
    let operands = [control, 0x4441_4548, 0, 0, 0, 0x0100_0009];
    let mutation = run(0x2d, 0x06, &operands, &live)?;
    let calls: Vec<Call> = mutation.calls().cloned().collect();
    assert!(matches!(
        calls[0],
        Call::SetCharacterAttribute {
            index: 3,
            value: 1,
            ..
        }
    ));
    let Call::HeadLook { command, .. } = &calls[1] else {
        return Err(io::Error::other("expected a head look"));
    };
    let HeadLookRequest::Capture {
        target:
            LookTarget::Character {
                character,
                variant,
                name,
                offset,
            },
        ..
    } = &command.request
    else {
        return Err(io::Error::other("expected a character capture"));
    };
    // USA2D20B4 keeps `word >> 16` unmasked; 2D2100 passes the name through;
    // 2D2114 reads bit 11 of the argument byte, never of the control word.
    assert_eq!((*character, *variant), (9, 0x100));
    assert_eq!(*name, Some(*b"HEAD\0\0\0\0\0\0\0\0\0\0\0\0"));
    assert!(!offset.local);

    // USA2D1F30..2D1F60: no Option class, no attribute-3 write.
    live[0].option_class = false;
    let mutation = run(0x2d, 0x06, &operands, &live)?;
    assert_eq!(mutation.calls().count(), 0);
    Ok(())
}

#[test]
fn command_31_streams_the_attribute_block() -> io::Result<()> {
    let live = one();
    let operands = [
        0x0000_03FF,
        0x0000_0002,
        bits(1.5),
        bits(2.5),
        bits(3.0),
        bits(4.0),
        bits(5.0),
        bits(6.0),
        bits(7.0),
        bits(8.0),
        0x0000_1234,
        0xDEAD_BEEF,
        0x1111_2222,
        0x3333_4444,
        0x5555_6666,
    ];
    let mutation = run(0x31, 0x00, &operands, &live)?;
    assert_eq!(mutation.words_consumed, 15);
    let ActorRequest::AttributeSetup(setup) = first_request(&mutation)? else {
        return Err(io::Error::other("expected an attribute setup"));
    };
    assert_eq!(setup.actor, target(3, 7, 0));
    assert_eq!(setup.flags, 0x3FF);
    assert!(setup.through_clone_when_present);
    assert!(setup.walk.is_none());
    let expected = [
        AttributeWrite {
            offset: 0x0A,
            value: AttributeValue::Field {
                shift: 1,
                mask: 7,
                value: 2,
            },
            indirect: false,
        },
        AttributeWrite {
            offset: 0x64,
            value: AttributeValue::F32(1.5),
            indirect: false,
        },
        AttributeWrite {
            offset: 0x68,
            value: AttributeValue::F32(2.5),
            indirect: false,
        },
        AttributeWrite {
            offset: 0x80,
            value: AttributeValue::F32(3.0),
            indirect: false,
        },
        AttributeWrite {
            offset: 0x84,
            value: AttributeValue::F32(4.0),
            indirect: false,
        },
        AttributeWrite {
            offset: 0x88,
            value: AttributeValue::F32(5.0),
            indirect: false,
        },
        AttributeWrite {
            offset: 0x8C,
            value: AttributeValue::F32(6.0),
            indirect: false,
        },
        AttributeWrite {
            offset: 0x0C,
            value: AttributeValue::F32(7.0),
            indirect: false,
        },
        AttributeWrite {
            offset: 0x10,
            value: AttributeValue::F32(8.0),
            indirect: false,
        },
        AttributeWrite {
            offset: 0x14,
            value: AttributeValue::U16(0x1234),
            indirect: true,
        },
        AttributeWrite {
            offset: 0x92,
            value: AttributeValue::U16(0x1111),
            indirect: false,
        },
        AttributeWrite {
            offset: 0x94,
            value: AttributeValue::U16(0x4444),
            indirect: false,
        },
        AttributeWrite {
            offset: 0x96,
            value: AttributeValue::U16(0x3333),
            indirect: false,
        },
        AttributeWrite {
            offset: 0x98,
            value: AttributeValue::U16(0x6666),
            indirect: false,
        },
        AttributeWrite {
            offset: 0x9A,
            value: AttributeValue::U16(0x5555),
            indirect: false,
        },
    ];
    assert_eq!(setup.writes, expected);
    // Every flag form reaches the RCAD owner (USA2D0EC8..2D1244).
    let Call::AttributeSetup { request } = first_call(&mutation)? else {
        return Err(io::Error::other("expected an attribute setup call"));
    };
    assert_eq!(request, setup);
    assert!(mutation.unimplemented().next().is_none());

    // A zero flags word consumes nothing beyond itself.
    let mutation = run(0x31, 0x00, &[0], &live)?;
    assert_eq!(mutation.words_consumed, 1);
    let ActorRequest::AttributeSetup(setup) = first_request(&mutation)? else {
        return Err(io::Error::other("expected an attribute setup"));
    };
    assert!(setup.writes.is_empty());

    let mutation = run(0x31, 0x00, &operands, &[])?;
    let failure = mutation
        .failure()
        .ok_or_else(|| io::Error::other("expected a error"))?;
    assert_eq!(failure.line, 1676);
    assert_eq!(failure.code, 10008);
    assert_eq!(mutation.requests().count(), 0);
    Ok(())
}

#[test]
fn command_32_play_arms_take_five_channel_groups() -> io::Result<()> {
    let live = one();
    // Every group's play bit and start bit, colour mode 1 and colour flag bit
    // 2, transparency mode 2.
    let word0 = 0x0003_6E6Fu32;
    let operands = [
        word0,
        30,
        bits(1.0),
        bits(2.0),
        bits(3.0),
        bits(4.0),
        bits(5.0),
        bits(6.0),
        bits(0.25),
        bits(0.75),
        bits(7.0),
        bits(8.0),
        bits(9.0),
        bits(10.0),
        bits(11.0),
        bits(12.0),
        bits(0.5),
        bits(1.5),
        0x0000_0007,
        bits(0.125),
        bits(0.875),
    ];
    let mutation = run(0x32, 0x00, &operands, &live)?;
    assert_eq!(mutation.words_consumed, 21);
    let ActorRequest::AutoRate { actor, actions } = first_request(&mutation)? else {
        return Err(io::Error::other("expected an auto-rate request"));
    };
    assert_eq!(actor, target(3, 7, 0));
    let expected = vec![
        AutoRateAction::Play(AutoRatePlay {
            channel: AutoRateChannel::ColorRate,
            with_child: false,
            flags: 0x0F,
            mode: Some(1),
            duration: 30.0,
            from: Some(AutoRateValue::Vector(Vector3::new(1.0, 2.0, 3.0))),
            to: AutoRateValue::Vector(Vector3::new(4.0, 5.0, 6.0)),
            palette: None,
            name: NodeName::None,
        }),
        AutoRateAction::Play(AutoRatePlay {
            channel: AutoRateChannel::Transparent,
            with_child: false,
            flags: 0,
            mode: Some(2),
            duration: 30.0,
            from: Some(AutoRateValue::Scalar(0.25)),
            to: AutoRateValue::Scalar(0.75),
            palette: None,
            name: NodeName::None,
        }),
        AutoRateAction::Play(AutoRatePlay {
            channel: AutoRateChannel::Scale,
            with_child: false,
            flags: 0x0E,
            mode: None,
            duration: 30.0,
            from: Some(AutoRateValue::Vector(Vector3::new(7.0, 8.0, 9.0))),
            to: AutoRateValue::Vector(Vector3::new(10.0, 11.0, 12.0)),
            palette: None,
            name: NodeName::None,
        }),
        AutoRateAction::Play(AutoRatePlay {
            channel: AutoRateChannel::PaletteMorph,
            with_child: false,
            flags: 0,
            mode: None,
            duration: 30.0,
            from: Some(AutoRateValue::Scalar(0.5)),
            to: AutoRateValue::Scalar(1.5),
            palette: Some(7),
            name: NodeName::None,
        }),
        AutoRateAction::Play(AutoRatePlay {
            channel: AutoRateChannel::Visibility,
            with_child: false,
            flags: 0,
            mode: None,
            duration: 30.0,
            from: Some(AutoRateValue::Scalar(0.125)),
            to: AutoRateValue::Scalar(0.875),
            palette: None,
            name: NodeName::None,
        }),
    ];
    assert_eq!(actions, expected);
    assert!(mutation.unimplemented().next().is_none());
    assert!(matches!(first_call(&mutation)?, Call::AutoRate { .. }));

    let mutation = run(0x32, 0x08, &[0xF000_0040, 10, bits(0.5)], &live)?;
    assert_eq!(mutation.words_consumed, 3);
    let ActorRequest::AutoRate { actions, .. } = first_request(&mutation)? else {
        return Err(io::Error::other("expected an auto-rate request"));
    };
    assert_eq!(
        actions,
        vec![AutoRateAction::Play(AutoRatePlay {
            channel: AutoRateChannel::Transparent,
            with_child: true,
            flags: 0x0601_00C0,
            mode: Some(0),
            duration: 10.0,
            from: None,
            to: AutoRateValue::Scalar(0.5),
            palette: None,
            name: NodeName::None,
        })]
    );

    let mut without = one();
    without[0].auto_rate_record = false;
    let mutation = run(0x32, 0x00, &operands, &without)?;
    assert_eq!(mutation.words_consumed, 2);
    assert_eq!(mutation.requests().count(), 0);
    assert_eq!(mutation.effects.len(), 0);

    let mutation = run(0x32, 0x00, &operands, &[])?;
    let failure = mutation
        .failure()
        .ok_or_else(|| io::Error::other("expected a error"))?;
    assert_eq!(failure.line, 1835);
    Ok(())
}

// ---------------------------------------------------------------------------
// 0x36
// ---------------------------------------------------------------------------

#[test]
fn command_36_defers_transform_publication_until_the_node_resolves() -> io::Result<()> {
    let live = one();
    for (selector, query) in [
        (1u32, NodeQuery::WorldPosition(0)),
        (5, NodeQuery::LocalPosition(1)),
        (9, NodeQuery::WorldEuler(2)),
        (10, NodeQuery::LocalEuler(0)),
    ] {
        let mutation = run(0x36, 0x00, &[(selector << 16) | 0x0042], &live)?;
        assert_eq!(mutation.writes().count(), 0);
        let Call::QueryNode {
            query: actual,
            value_id,
            ..
        } = first_call(&mutation)?
        else {
            return Err(io::Error::other("expected a query"));
        };
        assert_eq!(actual, query);
        assert_eq!(value_id, 0x42);
    }
    // Query 0 publishes nothing.
    let mutation = run(0x36, 0x00, &[0x0000_0042], &live)?;
    assert_eq!(mutation.writes().count(), 0);
    let Call::QueryNode { query, .. } = first_call(&mutation)? else {
        return Err(io::Error::other("expected a query"));
    };
    assert_eq!(query, NodeQuery::DrawFlags);
    Ok(())
}

#[test]
fn command_37_creates_a_tail_object() -> io::Result<()> {
    let live = one();
    // id 0x42, family 1, sub 1; kind 2, length 8, width 4; settings bits
    // 26-27 = 1 (set), 28-29 = 2 (leave), 30-31 = 0 (clear).
    let word1 = 0x2502_0804u32;
    let operands = [
        0x0101_0042,
        0x4C49_4154,
        0,
        0,
        0,
        word1,
        0x00FF_8040,
        0x0000_000D,
        0x0000_000E,
    ];
    // Name selector 1 for the first lane, 0 for the second.
    let mutation = run(0x37, 0x02, &operands, &live)?;
    assert_eq!(mutation.words_consumed, 7);
    let ActorRequest::ChrEffect { actor, actions } = first_request(&mutation)? else {
        return Err(io::Error::other("expected a chr-effect request"));
    };
    assert_eq!(actor, target(3, 7, 0));
    let mut name = [0u8; 16];
    name[..4].copy_from_slice(b"TAIL");
    assert_eq!(
        actions,
        vec![
            ChrEffect::CreateTail {
                id: 0x42,
                nodes: [NodeName::Inline(name), NodeName::None],
                param: TailObjectParam {
                    zero: 0,
                    extra: None,
                    width: 4,
                    length: 8,
                    colour_a: 0x00FF_8040,
                    colour_b: 0x00FF_8040,
                    kind: 2,
                    reserved: 0,
                },
            },
            ChrEffect::TailSettings {
                id: 0x42,
                settings: TailSettings {
                    enabled: Some(true),
                    virtual_9c: None,
                    no_draw: Some(false),
                },
            },
        ]
    );
    let Call::ChrEffect {
        actor: called_actor,
        actions: called_actions,
    } = first_call(&mutation)?
    else {
        return Err(io::Error::other(
            "tail create did not reach its ordered World owner",
        ));
    };
    assert_eq!(called_actor, actor);
    assert_eq!(called_actions, actions);
    assert!(mutation.unimplemented().next().is_none());

    let mutation = run(0x37, 0x22, &operands, &live)?;
    assert_eq!(mutation.words_consumed, 9);
    let ActorRequest::ChrEffect { actions, .. } = first_request(&mutation)? else {
        return Err(io::Error::other("expected a chr-effect request"));
    };
    let ChrEffect::CreateTail { param, .. } = &actions[0] else {
        return Err(io::Error::other("expected a tail create"));
    };
    assert_eq!(param.extra, Some((0x0D, 0x0E)));

    let mut without_flag = operands;
    without_flag[5] = word1 & !0x0100_0000;
    let mutation = run(0x37, 0x02, &without_flag, &live)?;
    assert_eq!(mutation.words_consumed, 6);
    let failure = mutation
        .failure()
        .ok_or_else(|| io::Error::other("expected a error"))?;
    assert_eq!(failure.line, 2451);
    assert_eq!(failure.code, 10027);
    assert_eq!(mutation.requests().count(), 0);

    let mut without = one();
    without[0].handler = false;
    let mutation = run(0x37, 0x02, &operands, &without)?;
    assert_eq!(mutation.words_consumed, 5);
    let failure = mutation
        .failure()
        .ok_or_else(|| io::Error::other("expected a error"))?;
    assert_eq!(failure.line, 2440);
    assert_eq!(failure.code, 10009);

    let mutation = run(0x37, 0x02, &operands, &[])?;
    let failure = mutation
        .failure()
        .ok_or_else(|| io::Error::other("expected a error"))?;
    assert_eq!(failure.line, 2394);
    Ok(())
}

#[test]
fn command_37_mosaic_reaches_its_owner_and_a_zero_level_is_one() -> io::Result<()> {
    // id 0x42, family 2, sub 1; level byte 0 (USA2CF51C takes it as 1).
    let mutation = run(0x37, 0x00, &[0x0102_0042, 0, 0], &one())?;
    assert!(mutation.failure().is_none());
    assert!(mutation.unimplemented().next().is_none());
    let Call::ChrEffect { actions, .. } = first_call(&mutation)? else {
        return Err(io::Error::other("mosaic did not reach its World owner"));
    };
    assert_eq!(
        actions[0],
        ChrEffect::CreateMosaic {
            id: 0x42,
            name: NodeName::None,
            level: 0,
        }
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// 0x38 / 0x39 / 0x3b
// ---------------------------------------------------------------------------

#[test]
fn command_3a_connects_a_capture_slot() -> io::Result<()> {
    let live = one();
    // slot 1, connect, with an offset (bit 19), its flag (bit 20), a posture
    // (bit 21), its flag (bit 22) and the extra flag (bit 25).
    let operands = [
        0x0278_0001,
        bits(1.0),
        bits(2.0),
        bits(3.0),
        bits(4.0),
        bits(5.0),
        bits(6.0),
    ];
    let mutation = run(0x3a, 0x00, &operands, &live)?;
    assert_eq!(mutation.words_consumed, 7);
    let ActorRequest::Capture(setup) = first_request(&mutation)? else {
        return Err(io::Error::other("expected a capture request"));
    };
    assert_eq!(
        setup,
        CaptureSetup {
            actor: target(3, 7, 0),
            index: 1,
            node: NodeName::None,
            offset: Vector3::new(1.0, 2.0, 3.0),
            offset_flag: true,
            posture: Some(Vector3::new(4.0, 5.0, 6.0)),
            posture_flag: true,
            extra_flag: true,
            operation: CaptureOperation::Connect {
                target: (7, 0),
                name: NodeName::None,
            },
        }
    );
    let open = first_open(&mutation)?;
    assert_eq!(open.opcode, 0x3a);
    assert_eq!(
        open.mode,
        SubMode::Operand {
            word: 0,
            shift: 8,
            mask: 0xFF,
            value: 0,
        }
    );

    let named = [0x0000_0000, 0x4C49_4154, 0, 0, 0, 0x0002_0009];
    let mutation = run(0x3a, 0x0A, &named, &live)?;
    assert_eq!(mutation.words_consumed, 6);
    let ActorRequest::Capture(setup) = first_request(&mutation)? else {
        return Err(io::Error::other("expected a capture request"));
    };
    let NodeName::Inline(bytes) = setup.node else {
        return Err(io::Error::other("expected an inline name"));
    };
    assert_eq!(&bytes[..4], b"TAIL");
    assert_eq!(setup.offset, Vector3::ZERO);
    assert!(setup.posture.is_none());
    assert_eq!(
        setup.operation,
        CaptureOperation::Connect {
            target: (9, 2),
            name: NodeName::None,
        }
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// The open handlers, and the table itself
// ---------------------------------------------------------------------------

/// Debug 2F2370..239C: only the main selector consumes the frame operand.
#[test]
fn command_24_frame_consumption_and_order() -> io::Result<()> {
    let live = one();
    let mutation = run(0x24, 0, &[5, bits(2.0), bits(7.5)], &live)?;
    assert_eq!(mutation.words_consumed, 3);
    let calls: Vec<_> = mutation
        .effects
        .iter()
        .filter_map(|effect| {
            if let Effect::Call(call) = effect {
                Some(call)
            } else {
                None
            }
        })
        .collect();
    assert!(matches!(calls[0], Call::PlaySpeed { speed: 2.0, .. }));
    assert_eq!(
        *calls[1],
        Call::AnimationFrame {
            actor: target(3, 7, 0),
            frame: 7.5,
        }
    );
    assert!(matches!(calls[2], Call::AnimationDiffer { .. }));
    let sub = run(0x24, 0x40, &[4], &live)?;
    assert_eq!(sub.words_consumed, 1);
    assert!(matches!(first_call(&sub)?, Call::AnimationDiffer { .. }));
    Ok(())
}

#[test]
fn equipment_reference_failures_propagate_only_at_character_operands() -> io::Result<()> {
    let live = [actor(0, 7, 0)];
    let unresolved = view(&live, &[]);
    for code in 9950..=9952 {
        assert!(unresolved.resolve(code, 0).is_err());
        // E0 carries a character without requiring a live actor. A raw ID
        // must not escape as a life-flag mutation.
        assert!(execute(&args(0xe0, 1, &[code, 17]), &unresolved).is_err());
        // Secondary parent operand must propagate the same failure.
        assert!(execute(&args(0x26, 3, &[7, code]), &unresolved).is_err());
    }
    // The group is an ordinary integer, even when equal to an abstraction.
    let unrelated = execute(&args(0xe0, 1, &[7, 9950]), &unresolved).map_err(io::Error::from)?;
    assert!(matches!(
        unrelated.calls().next(),
        Some(Call::AttachLifeFlag {
            character: (7, 0),
            group: 9950,
            ..
        })
    ));
    // A traced miss is an owned (0,0) result, distinct from lookup failure.
    let miss = [AbstractionEntry {
        code: 9950,
        number: 0,
        variant: 0,
    }];
    assert_eq!(view(&live, &miss).resolve(9950, 0)?, (0, 0));
    let hit = [AbstractionEntry {
        code: 9950,
        number: 3001,
        variant: 9,
    }];
    let resolved =
        execute(&args(0xe0, 1, &[9950, 17]), &view(&live, &hit)).map_err(io::Error::from)?;
    assert!(matches!(
        resolved.calls().next(),
        Some(Call::AttachLifeFlag {
            character: (3001, 9),
            group: 17,
            ..
        })
    ));
    Ok(())
}

/// GetCharacterClass2 (USA 280EF0) runs 2A88F0 again on a number of 9900 or
/// more: 9900 is the current character, 9901..9911 their rows, and 9912 stays
/// literal.
#[test]
fn find_resolves_surviving_common_codes_again() {
    let live = [actor(0, 5, 0), actor(1, 12, 0)];
    let rows = [AbstractionEntry {
        code: 9907,
        number: 12,
        variant: 0,
    }];
    let mut world = view(&live, &rows);
    world.current_character = 5;
    assert_eq!(world.find(9900, 0).map(|found| found.index), Some(0));
    assert_eq!(world.find(9907, 0).map(|found| found.index), Some(1));
    assert_eq!(world.find(9912, 0), None);
}
