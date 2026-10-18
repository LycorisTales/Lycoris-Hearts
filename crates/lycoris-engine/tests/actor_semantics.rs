use lycoris_engine::{
    commands::actor_requests::{
        ActorRequest, AttributeValue, AttributeWrite, AutoRateAction, AutoRateChannel,
        AutoRatePlay, AutoRateStop, AutoRateValue, CaptureOperation, CaptureSetup, ChrEffect,
        ChrEffectKind, ConnectRotate, ConnectTarget, ConnectWrites, FallControl, LifeController,
        LifeTrigger, LifeTriggerEntry, MosaicSettings, TailObjectParam, TailSettings,
        WalkCollisionOverride,
    },
    commands::actor_semantics::{
        AbstractionEntry, ActorRef, ActorView, BackgroundView, Call, CharaPutQuery, DataCentreKind,
        DataCentrePriority, DecodedArgs, Effect, FieldValue, ModellingSelector, NodeName,
        NodeQuery, QueryCombine, RotatePostProcess, RotateTarget, SubMode, Target, Unimplemented,
        WorldMutation, WorldView, execute, owns, position_code,
    },
    complement::SwitchRequest,
    head_look::{HeadLookRequest, LookTarget},
    movement::{ConnectParams, MoveStartSource, PostureController, VibrationCount},
    placement::{PositionSource, Vector3},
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
        person_action_present: false,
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
fn command_20_modelling_sentinel_reads_the_personal_record() -> io::Result<()> {
    let live = one();
    let mut world = view(&live, &[]);
    world.armour_type = Some(2);
    let operands = [0x0000_0001, 0x0000_00FF];
    let mutation = execute(&args(0x20, 0x00, &operands), &world).map_err(io::Error::from)?;
    let Call::LoadModelingData { modelling, .. } = first_call(&mutation)? else {
        return Err(io::Error::other("expected a modelling load"));
    };
    assert_eq!(modelling, ModellingSelector::FromPersonalData(Some(2)));

    world.armour_type = None;
    let mutation = execute(&args(0x20, 0x00, &operands), &world).map_err(io::Error::from)?;
    let Call::LoadModelingData { modelling, .. } = first_call(&mutation)? else {
        return Err(io::Error::other("expected a modelling load"));
    };
    assert_eq!(modelling, ModellingSelector::FromPersonalData(None));
    Ok(())
}

#[test]
fn command_20_high_variant_becomes_ten_and_writes_back() -> io::Result<()> {
    // character word: number 11, variant 200.
    let operands = [0x00C8_000B, 0x0000_0000];
    let entries = [AbstractionEntry {
        code: 11,
        number: 11,
        variant: 1,
    }];
    let world = view(&[], &entries);
    let mutation = execute(&args(0x20, 0x01, &operands), &world).map_err(io::Error::from)?;
    let Call::CreateCharacter { variant, .. } = first_call(&mutation)? else {
        return Err(io::Error::other("expected a create"));
    };
    assert_eq!(variant, 10);
    let writes: Vec<_> = mutation.writes().collect();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].target, Target::ScriptSlot);
    // 200 - 199 = 1, so the byte index is 40 - 1 = 39 and the offset 0x34 + 39.
    assert_eq!(writes[0].offset, 0x34 + 39);
    assert_eq!(writes[0].value, FieldValue::U8(10));
    Ok(())
}

#[test]
fn command_20_data_centre_arm_loads_and_releases() -> io::Result<()> {
    // flags = 1 | 2 | 0x400; modelling loads at 5, action releases at 3,
    // algorithm loads at the lowest priority.
    let operands = [0x0000_0403, 0x0005_0207, 0xFFFD_0011, 0x8000_0022];
    let mutation = run(0x20, 0x80, &operands, &[])?;
    assert_eq!(mutation.words_consumed, 4);
    assert!(mutation.target.is_none());
    let calls: Vec<Call> = mutation.calls().cloned().collect();
    assert_eq!(calls.len(), 3);
    assert_eq!(
        calls[0],
        Call::DataCentre {
            kind: DataCentreKind::Modeling,
            character: 7,
            id: 7,
            second: 2,
            priority: DataCentrePriority::Load(5),
        }
    );
    assert_eq!(
        calls[1],
        Call::DataCentre {
            kind: DataCentreKind::Action,
            character: 7,
            id: 0x11,
            second: 0,
            priority: DataCentrePriority::Release(3),
        }
    );
    assert_eq!(
        calls[2],
        Call::DataCentre {
            kind: DataCentreKind::Algorithm,
            character: 7,
            id: 0x22,
            second: 0,
            priority: DataCentrePriority::LoadLowest,
        }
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

#[test]
fn command_22_attach_arm_skips_the_no_render_bit() -> io::Result<()> {
    let mut live = one();
    live[0].handler = false;
    let mutation = run(0x22, 0x80, &[], &live)?;
    assert_eq!(
        first_call(&mutation)?,
        Call::AttachData {
            actor: target(3, 7, 0),
            no_render: true,
        }
    );
    let writes: Vec<_> = mutation.writes().collect();
    assert!(writes.iter().all(|write| {
        write.target != Target::Character(target(3, 7, 0))
            || write.offset != 0x0A
            || !matches!(write.value, FieldValue::Bit { bit: 0, .. })
    }));

    assert_eq!(writes.len(), 3);

    // A character that is not live fails with line 295.
    let mutation = run(0x22, 0x00, &[], &[])?;
    let failure = mutation
        .failure()
        .ok_or_else(|| io::Error::other("expected a error"))?;
    assert_eq!(failure.line, 295);
    assert_eq!(failure.code, 10008);
    Ok(())
}

// ---------------------------------------------------------------------------
// 0x23 — the animation switch
// ---------------------------------------------------------------------------

#[test]
fn command_23_bit_4_is_the_play_speed_not_a_repeat() -> io::Result<()> {
    let live = one();

    let operands = [0x0000_0006, 0x0400_0001, bits(2.0), 0xFFFF_FFFF];
    let mutation = run(0x23, 0x30, &operands, &live)?;
    assert_eq!(mutation.words_consumed, 4);

    assert_eq!(
        first_call(&mutation)?,
        Call::ClearEzMotion {
            actor: target(3, 7, 0),
        }
    );
    let Call::Animation { request, .. } = nth_call(&mutation, 1)? else {
        return Err(io::Error::other("expected a switch"));
    };
    let SwitchRequest::Direct(direct) = request else {
        return Err(io::Error::other("expected the direct arm"));
    };
    assert_eq!(direct.index, 1);
    assert_eq!(direct.slot, 3);
    assert_eq!(direct.behaviour, 6);
    assert_eq!(direct.play_speed, 2.0);
    assert_eq!(direct.repeats, -1);
    assert_eq!(direct.blend, 0.0);
    Ok(())
}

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
    Ok(())
}

#[test]
fn command_23_ez_arm_takes_the_low_bytes() -> io::Result<()> {
    let live = one();
    let operands = [0x0000_0006, 0x0000_0203];
    let mutation = run(0x23, 0x00, &operands, &live)?;
    assert_eq!(mutation.calls().count(), 1);
    let Call::Animation { request, .. } = first_call(&mutation)? else {
        return Err(io::Error::other("expected a switch"));
    };
    let SwitchRequest::Ez(ez) = request else {
        return Err(io::Error::other("expected the Ez arm"));
    };
    assert_eq!(ez.request, 3);
    assert_eq!(ez.flags, 6);
    assert_eq!(ez.play_speed, 1.0);
    Ok(())
}

#[test]
fn command_23_argument_bits_six_and_seven_take_the_sub_animation_arm() -> io::Result<()> {
    let live = one();
    let operands = [0x0000_0006, 0x0300_0009, bits(4.0)];
    let mutation = run(0x23, 0x50, &operands, &live)?;
    let Call::SubAnimation { request, .. } = first_call(&mutation)? else {
        return Err(io::Error::other("expected a sub-animation"));
    };
    assert_eq!(request.index, 9);
    assert_eq!(request.slot, 2);
    assert_eq!(request.behaviour, 6);
    assert_eq!(request.play_speed, 4.0);
    Ok(())
}

// ---------------------------------------------------------------------------
// 0x24
// ---------------------------------------------------------------------------

#[test]
fn command_24_mode_one_sets_the_play_speed_or_the_option_float() -> io::Result<()> {
    let live = one();
    let operands = [0x0000_0001, bits(0.5)];
    let mutation = run(0x24, 0x00, &operands, &live)?;
    assert_eq!(
        first_call(&mutation)?,
        Call::PlaySpeed {
            actor: target(3, 7, 0),
            speed: 0.5,
        }
    );
    let mutation = run(0x24, 0x40, &operands, &live)?;
    let writes: Vec<_> = mutation.writes().collect();
    assert_eq!(writes[0].target, Target::Anim(target(3, 7, 0)));
    assert_eq!(writes[0].offset, 0x324);
    assert_eq!(writes[0].value, FieldValue::F32(0.5));
    Ok(())
}

#[test]
fn command_24_mode_two_stores_the_absolute_rate() -> io::Result<()> {
    let live = one();
    let mutation = run(0x24, 0x00, &[0x0000_0002, bits(-3.0)], &live)?;
    let writes: Vec<_> = mutation.writes().collect();
    assert_eq!(writes[0].target, Target::AnimSpeedDiffer(target(3, 7, 0)));
    assert_eq!(writes[0].value, FieldValue::F32(3.0));
    assert_eq!(mutation.words_consumed, 2);

    // mode 0 with bits 3-4 = 2 and 5-6 = 1: position differ set, rotation
    // differ cleared; no float consumed.
    let mutation = run(0x24, 0x00, &[0x0000_0030], &live)?;
    assert_eq!(mutation.words_consumed, 1);
    assert_eq!(mutation.writes().count(), 0);
    assert_eq!(
        first_call(&mutation)?,
        Call::AnimationDiffer {
            actor: target(3, 7, 0),
            position: 2,
            rotation: 1,
        }
    );
    let defaults = run(0x24, 0x00, &[0], &live)?;
    assert_eq!(
        first_call(&defaults)?,
        Call::AnimationDiffer {
            actor: target(3, 7, 0),
            position: 0,
            rotation: 0,
        }
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// 0x25
// ---------------------------------------------------------------------------

#[test]
fn command_25_chooses_stop_or_stop_sub() -> io::Result<()> {
    let live = one();
    let mutation = run(0x25, 0x00, &[], &live)?;
    assert_eq!(
        first_call(&mutation)?,
        Call::StopAnimation {
            actor: target(3, 7, 0),
            sub: false,
        }
    );
    let mutation = run(0x25, 0x40, &[], &live)?;
    assert_eq!(
        first_call(&mutation)?,
        Call::StopAnimation {
            actor: target(3, 7, 0),
            sub: true,
        }
    );

    let mut without = one();
    without[0].anim = false;
    let mutation = run(0x25, 0x00, &[], &without)?;
    assert_eq!(mutation.calls().count(), 0);
    assert!(mutation.failure().is_none());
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
    assert_eq!(
        calls[1],
        Call::SetCollisionAttribute {
            actor: target(3, 7, 0),
            attribute: 223,
        }
    );
    // The restore runs before the attach and the override after it.
    let writes: Vec<_> = mutation.writes().collect();
    assert_eq!(writes[0].target, Target::Collision(target(3, 7, 0)));
    assert_eq!(writes[0].offset, 0x04);
    assert_eq!(writes[0].value, FieldValue::U32(0));
    assert_eq!(writes[1].value, FieldValue::Bit { bit: 2, set: false });
    assert_eq!(writes[3].value, FieldValue::Bit { bit: 2, set: true });

    let same = [0x0000_0007, 0x0000_0007];
    let mutation = run(0x26, 0x03, &same, &live)?;
    let failure = mutation
        .failure()
        .ok_or_else(|| io::Error::other("expected a error"))?;
    assert_eq!(failure.line, 582);
    Ok(())
}

#[test]
fn command_26_background_arm_needs_a_scene() -> io::Result<()> {
    let live = one();
    let mutation = run(0x26, 0x10 | 0x20, &[], &live)?;
    assert_eq!(
        first_call(&mutation)?,
        Call::AttachBackgroundParent {
            child: target(3, 7, 0),
            name: NodeName::None,
            flags: 1,
        }
    );
    let mut world = view(&live, &[]);
    world.background = BackgroundView {
        kind: 0x2000,
        scene: true,
    };
    let mutation = execute(&args(0x26, 0x10, &[]), &world).map_err(io::Error::from)?;
    assert_eq!(mutation.calls().count(), 0);
    Ok(())
}

#[test]
fn command_27_detaches_from_the_right_owner() -> io::Result<()> {
    let mut live = one();
    live[0].parent = true;
    let mutation = run(0x27, 0x10 | 0x40, &[], &live)?;
    assert_eq!(
        first_call(&mutation)?,
        Call::DetachParent {
            actor: target(3, 7, 0),
            flags: 1 | 2,
        }
    );
    live[0].parent = false;
    let mutation = run(0x27, 0x10, &[], &live)?;
    assert_eq!(
        first_call(&mutation)?,
        Call::DetachBackgroundParent {
            actor: target(3, 7, 0),
            flags: 1,
        }
    );
    live[0].parent_node = true;
    live[0].collision_override = true;
    let mutation = run(0x27, 0x00, &[], &live)?;
    let writes: Vec<_> = mutation.writes().collect();
    assert_eq!(writes.len(), 2);
    assert_eq!(writes[1].value, FieldValue::Bit { bit: 2, set: false });
    // A character that is not live returns zero with no SetError at all.
    let mutation = run(0x27, 0x00, &[], &[])?;
    assert!(mutation.failure().is_none());
    Ok(())
}

// ---------------------------------------------------------------------------
// 0x28 / 0x29 / 0x2a — movement entry
// ---------------------------------------------------------------------------

#[test]
fn command_28_routes_to_the_ported_point_decoder() -> io::Result<()> {
    let live = one();
    let operands = [0x0064_00C8, 0x0000_0032, 0x0503_01F4];
    let world = view(&live, &[]);
    let mut command = args(0x28, 0x06, &operands);
    // `$t0` is the whole header count; the character selector is not set, so
    // all three words are point data.
    command.operand_count = 3;
    let mutation = execute(&command, &world).map_err(io::Error::from)?;
    let Call::MovePointBuffer { request, .. } = first_call(&mutation)? else {
        return Err(io::Error::other("expected a point buffer"));
    };
    assert_eq!(request.flags, 3);
    assert_eq!(request.points.len(), 1);
    assert_eq!(request.points[0].x, 200);
    assert_eq!(request.points[0].y, 100);
    assert_eq!(request.points[0].z, 50);
    assert_eq!(request.points[0].speed, 500);
    assert_eq!(request.points[0].radius, 3);
    assert_eq!(request.points[0].motion, 5);
    Ok(())
}

#[test]
fn command_29_pauses_with_two_argument_bits() -> io::Result<()> {
    let live = one();
    let mutation = run(0x29, 0x04, &[], &live)?;
    assert_eq!(
        first_call(&mutation)?,
        Call::MovePause {
            actor: target(3, 7, 0),
            mode: 2,
        }
    );
    let mutation = run(0x29, 0x00, &[], &[])?;
    let failure = mutation
        .failure()
        .ok_or_else(|| io::Error::other("expected a error"))?;
    assert_eq!(failure.line, 742);
    Ok(())
}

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

#[test]
fn command_2a_mode_one_is_the_tables_own_return() -> io::Result<()> {
    let live = one();
    let mutation = run(0x2a, 0x10, &[], &live)?;
    assert_eq!(mutation.calls().count(), 0);
    assert!(mutation.failure().is_none());
    // A selector of nine or more never dispatches (`sltiu at, v0, 9`).
    let mutation = run(0x2a, 0x90, &[], &live)?;
    assert_eq!(mutation.calls().count(), 0);
    Ok(())
}

#[test]
fn command_2a_mode_two_arms_the_vibration_vector() -> io::Result<()> {
    let live = one();

    let operands = [
        0x0000_0000,
        bits(12.75),
        bits(-1.5),
        bits(2.0),
        bits(3.0),
        bits(4.0),
        bits(-5.0),
        bits(-6.0),
    ];
    let mutation = run(0x2a, 0x20, &operands, &live)?;
    assert_eq!(mutation.words_consumed, 8);
    let Call::MoveVibration { params, .. } = first_call(&mutation)? else {
        return Err(io::Error::other("expected a vibration"));
    };
    assert_eq!(params.attribute, 0);

    assert_eq!(params.count, VibrationCount::Frames(12.0));
    assert_eq!(params.field_10, 1.5);
    assert_eq!(params.field_14, 2.0);
    assert_eq!(params.field_18, 3.0);
    assert_eq!(params.field_1c, 4.0);
    assert_eq!(params.field_20, 5.0);
    assert_eq!(params.field_24, 6.0);

    let mut raw = operands;
    raw[0] = 0x0000_0100;
    raw[1] = 9;
    let mutation = run(0x2a, 0x20, &raw, &live)?;
    let Call::MoveVibration { params, .. } = first_call(&mutation)? else {
        return Err(io::Error::other("expected a vibration"));
    };
    assert_eq!(params.count, VibrationCount::Raw(9));

    raw[0] = 0x0000_0200;
    let mutation = run(0x2a, 0x20, &raw, &live)?;
    let Call::MoveVibration { params, .. } = first_call(&mutation)? else {
        return Err(io::Error::other("expected a vibration"));
    };
    assert_eq!(params.count, VibrationCount::One);
    Ok(())
}

#[test]
fn command_2a_mode_three_throws_along_the_look_vector() -> io::Result<()> {
    let live = one();
    let operands = [bits(1.0), bits(2.0), bits(3.0), bits(4.0)];
    let mutation = run(0x2a, 0x30, &operands, &live)?;
    assert_eq!(mutation.words_consumed, 4);
    assert_eq!(
        first_call(&mutation)?,
        Call::MoveThrow {
            actor: target(3, 7, 0),
            lanes: [1.0, 2.0, 3.0, 4.0],
        }
    );
    Ok(())
}

#[test]
fn command_2a_mode_four_builds_the_connect_record() -> io::Result<()> {
    let live = one();
    // Connect type 0: the record carries the untouched defaults.
    let mutation = run(0x2a, 0x40, &[0x0000_0000], &live)?;
    assert_eq!(mutation.words_consumed, 1);
    let ActorRequest::MoveConnect(record) = first_request(&mutation)? else {
        return Err(io::Error::other("expected a connect record"));
    };
    assert_eq!(record.connect_type, 0);
    assert_eq!(record.target, None);

    assert!(!record.reset);
    assert_eq!(record.params, ConnectParams::init());
    assert_eq!(record.written, ConnectWrites::default());
    assert!(mutation.unimplemented().next().is_none());
    assert_eq!(
        first_call(&mutation)?,
        Call::MoveConnect {
            request: record.clone()
        }
    );

    // Type 2, control: target selector 1 (an inline character word), name
    // selector 0, capture offset (bit 4), angle lanes (bits 5 and 6), rate
    // (bit 7), limits (bits 10, 8, 11), the offset quad (bit 9), rotate 2 and
    // tail 2.
    let control: u32 = 0x0001
        | 0x0010
        | 0x0020
        | 0x0040
        | 0x0080
        | 0x0100
        | 0x0200
        | 0x0400
        | 0x0800
        | (2 << 12)
        | (2 << 14);
    let operands = [
        (control << 16) | 0x02,
        0x0000_0007, // the inline character word
        bits(1.0),
        bits(2.0),
        bits(3.0), // capture offset
        bits(0.25),
        bits(-4.0),  // angle x, then a negative angle y the store skips
        bits(0.125), // bit 7 -> rate_b
        bits(9.0),   // bit 10 -> limit_a
        bits(0.5),   // bit 8 -> speed_b
        bits(8.0),   // bit 11 -> limit_b
        bits(10.0),
        bits(11.0),
        bits(12.0), // bit 9 -> the offset quad
    ];
    let mutation = run(0x2a, 0x40, &operands, &live)?;
    assert_eq!(mutation.words_consumed, 14);
    let ActorRequest::MoveConnect(record) = first_request(&mutation)? else {
        return Err(io::Error::other("expected a connect record"));
    };
    assert_eq!(record.connect_type, 2);
    assert_eq!(
        record.target,
        Some(ConnectTarget::Character { character: (7, 0) })
    );
    assert_eq!(record.name, None);
    assert_eq!(record.capture_offset, Some(Vector3::new(1.0, 2.0, 3.0)));
    assert_eq!(record.params.angle_x, 0.25);

    assert_eq!(record.params.angle_y, ConnectParams::init().angle_y);
    assert_eq!(record.params.rate_b, 0.125);
    assert_eq!(record.params.limit_a, 9.0);
    assert_eq!(record.params.speed_b, 0.5);
    assert_eq!(record.params.limit_b, 8.0);
    assert_eq!(record.params.offset, [10.0, 11.0, 12.0, 1.0]);
    assert!(record.reset, "a target selection runs ConnectParamInit");
    assert!(record.written.angle_x);
    assert!(
        !record.written.angle_y,
        "the negative lane is read and not stored"
    );
    assert!(record.written.rate_b && record.written.limit_a);
    assert!(record.written.speed_b && record.written.limit_b);
    assert!(record.written.offset && record.written.field_152);
    assert_eq!(record.rotate, ConnectRotate::Target);
    // Tail 2 stores one; tail 1 stores zero and tail 0 stores nothing.
    assert_eq!(record.params.field_152, 1);
    assert!(mutation.unimplemented().next().is_none());
    assert_eq!(
        first_call(&mutation)?,
        Call::MoveConnect {
            request: record.clone()
        }
    );

    // `0xFF` skips the target but keeps everything after it.
    let mutation = run(0x2a, 0x40, &[((3u32 << 12) << 16) | 0xFF], &live)?;
    let ActorRequest::MoveConnect(record) = first_request(&mutation)? else {
        return Err(io::Error::other("expected a connect record"));
    };
    assert_eq!(record.target, None);
    assert!(!record.reset, "0xFF selects no target, so no init runs");
    assert_eq!(record.rotate, ConnectRotate::Stop);
    Ok(())
}

#[test]
fn command_2a_mode_five_takes_four_optional_vectors() -> io::Result<()> {
    let live = one();
    let operands = [0x0000_0000, bits(1.0), bits(2.0), bits(3.0)];
    let mutation = run(0x2a, 0x50, &operands, &live)?;
    assert_eq!(mutation.words_consumed, 4);
    let Call::MoveStraight { params, .. } = first_call(&mutation)? else {
        return Err(io::Error::other("expected a straight move"));
    };
    assert_eq!(params.start, [1.0, 2.0, 3.0, 1.0]);
    assert_eq!(params.second, [0.0, 0.0, 0.0, 1.0]);
    assert_eq!(params.low, [f32::MIN, f32::MIN, f32::MIN, 1.0]);
    assert_eq!(params.high, [f32::MAX, f32::MAX, f32::MAX, 1.0]);
    assert_eq!(params.duration, -1.0);

    // All four flag bits: three more vectors and the duration.
    let operands = [
        0x0000_000F,
        bits(1.0),
        bits(2.0),
        bits(3.0),
        bits(4.0),
        bits(5.0),
        bits(6.0),
        bits(7.0),
        bits(8.0),
        bits(9.0),
        bits(10.0),
        bits(11.0),
        bits(12.0),
        bits(30.0),
    ];
    let mutation = run(0x2a, 0x50, &operands, &live)?;
    assert_eq!(mutation.words_consumed, 14);
    let Call::MoveStraight { params, .. } = first_call(&mutation)? else {
        return Err(io::Error::other("expected a straight move"));
    };
    assert_eq!(params.second, [4.0, 5.0, 6.0, 1.0]);
    assert_eq!(params.low, [7.0, 8.0, 9.0, 1.0]);
    assert_eq!(params.high, [10.0, 11.0, 12.0, 1.0]);
    assert_eq!(params.duration, 30.0);
    Ok(())
}

#[test]
fn command_2a_mode_six_skips_operand_word_three() -> io::Result<()> {
    let live = one();
    let operands = [
        0x0000_0001,
        bits(5.0),
        bits(6.0),
        0xDEAD_BEEF,
        bits(7.0),
        bits(8.0),
        bits(9.0),
    ];
    let mutation = run(0x2a, 0x60, &operands, &live)?;
    assert_eq!(mutation.words_consumed, 7);
    assert_eq!(
        first_call(&mutation)?,
        Call::MoveThrowToPoint {
            actor: target(3, 7, 0),
            flags: 1,
            speed: 5.0,
            rise: 6.0,
            point: [7.0, 8.0, 9.0],
        }
    );
    Ok(())
}

#[test]
fn command_2a_mode_seven_sets_the_inertia_move() -> io::Result<()> {
    let live = one();
    let operands = [0x0000_0002, bits(1.0), bits(2.0), bits(3.0)];
    let mutation = run(0x2a, 0x70, &operands, &live)?;
    assert_eq!(mutation.words_consumed, 4);
    assert_eq!(mutation.requests().count(), 1);
    assert_eq!(
        first_request(&mutation)?,
        ActorRequest::FallControl {
            actor: target(3, 7, 0),
            request: FallControl::SetInertiaMove {
                velocity: [1.0, 2.0, 3.0],
                flag: true,
            },
        }
    );
    assert_eq!(mutation.unimplemented().count(), 0);
    assert_eq!(
        first_call(&mutation)?,
        Call::FallControl {
            actor: target(3, 7, 0),
            request: FallControl::SetInertiaMove {
                velocity: [1.0, 2.0, 3.0],
                flag: true,
            },
        }
    );

    // Bit 2 adds the null-parameter fall start; bit 1 clear is the `false`.
    let operands = [0x0000_0004, bits(1.0), bits(2.0), bits(3.0)];
    let mutation = run(0x2a, 0x70, &operands, &live)?;
    let requests: Vec<ActorRequest> = mutation.requests().cloned().collect();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[0],
        ActorRequest::FallControl {
            actor: target(3, 7, 0),
            request: FallControl::SetInertiaMove {
                velocity: [1.0, 2.0, 3.0],
                flag: false,
            },
        }
    );
    assert_eq!(
        requests[1],
        ActorRequest::FallControl {
            actor: target(3, 7, 0),
            request: FallControl::FallStartDefault,
        }
    );
    assert_eq!(
        mutation.calls().cloned().collect::<Vec<_>>(),
        vec![
            Call::FallControl {
                actor: target(3, 7, 0),
                request: FallControl::SetInertiaMove {
                    velocity: [1.0, 2.0, 3.0],
                    flag: false,
                }
            },
            Call::FallControl {
                actor: target(3, 7, 0),
                request: FallControl::FallStartDefault
            },
        ]
    );
    assert_eq!(mutation.effects.len(), 2);
    assert_eq!(mutation.unimplemented().count(), 0);
    Ok(())
}

#[test]
fn command_2a_mode_eight_gates_on_the_first_float() -> io::Result<()> {
    let live = one();
    let operands = [bits(0.5), bits(1.0), bits(2.0), bits(3.0)];
    let mutation = run(0x2a, 0x80, &operands, &live)?;
    assert_eq!(mutation.words_consumed, 4);
    assert_eq!(
        first_call(&mutation)?,
        Call::CatchCameraPosition {
            actor: target(3, 7, 0),
            lanes: [0.5, 1.0, 2.0, 3.0],
        }
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// 0x2b / 0x2c
// ---------------------------------------------------------------------------

#[test]
fn command_2b_precreates_animation_controllers() -> io::Result<()> {
    let live = one();
    let mutation = run(0x2b, 0x40, &[0x0000_0003], &live)?;
    assert_eq!(
        first_call(&mutation)?,
        Call::PrecreateAnimation {
            actor: target(3, 7, 0),
            count: 3,
            mode: 1,
        }
    );
    let mutation = run(0x2b, 0x00, &[0x0000_0003], &[])?;
    let failure = mutation
        .failure()
        .ok_or_else(|| io::Error::other("expected a error"))?;
    assert_eq!(failure.line, 1152);
    Ok(())
}

#[test]
fn command_2c_picks_persistence_all_or_with_child() -> io::Result<()> {
    let live = one();
    let mutation = run(0x2c, 0x80, &[], &live)?;
    assert_eq!(
        first_call(&mutation)?,
        Call::SetPersistenceAll {
            actor: target(3, 7, 0),
            value: true,
        }
    );
    // Name selector 2 with the slot's own object name.
    let world = view(&live, &[]);
    let mut command = args(0x2c, 0x40 | 0x04, &[]);
    command.object_name = Some(*b"ROOT\0\0\0\0\0\0\0\0\0\0\0\0");
    let mutation = execute(&command, &world).map_err(io::Error::from)?;
    let Call::SetPersistenceWithChild { value, name, .. } = first_call(&mutation)? else {
        return Err(io::Error::other("expected a persistence call"));
    };
    assert!(!value);
    let NodeName::Default(bytes) = name else {
        return Err(io::Error::other("expected the slot's default name"));
    };
    assert_eq!(&bytes[..4], b"ROOT");
    Ok(())
}

// ---------------------------------------------------------------------------
// 0x2d — rotate and head-look
// ---------------------------------------------------------------------------

#[test]
fn command_2d_zero_frames_stops_the_rotate_or_the_look() -> io::Result<()> {
    let live = one();
    let mutation = run(0x2d, 0x00, &[0x0000_0000], &live)?;
    assert_eq!(
        first_call(&mutation)?,
        Call::CaptureInitialize {
            target: Target::Rotate(target(3, 7, 0)),
            reset_rotation: true,
        }
    );
    let writes: Vec<_> = mutation.writes().collect();
    assert_eq!(writes.len(), 2);
    assert_eq!(writes[0].offset, 0x08);
    assert_eq!(writes[1].offset, 0x0C);

    let mutation = run(0x2d, 0x00, &[0x0000_0200], &live)?;
    assert_eq!(
        first_call(&mutation)?,
        Call::SetCharacterAttribute {
            actor: target(3, 7, 0),
            index: 3,
            value: 0,
        }
    );
    let writes: Vec<_> = mutation.writes().collect();
    assert_eq!(writes.len(), 4);
    assert_eq!(writes[0].offset, 0x10);
    assert_eq!(writes[3].offset, 0x1C);
    Ok(())
}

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
fn command_2d_rotate_operation_nine_forces_flag_bit_three() -> io::Result<()> {
    let live = [actor(3, 7, 0), actor(4, 9, 0)];
    // frames 15, operation 9, control bit 0x800; argument bit 1 supplies the
    // target word, name selector 0.
    let control = 0x000F_0809;
    let operands = [control, 0x0000_0009];
    let mutation = run(0x2d, 0x02, &operands, &live)?;
    let Call::Rotate { request, .. } = nth_call(&mutation, 1)? else {
        return Err(io::Error::other("expected a rotate"));
    };
    assert_eq!(request.flags & 8, 8);
    assert_eq!(request.flags & 0x10, 0x10);
    assert_eq!(
        request.target,
        RotateTarget::Character {
            character: (9, 0),
            name: NodeName::None,
            offset: Default::default(),
        }
    );
    // Operation 1 is the same arm without the forced bit.
    let control = 0x000F_0001;
    let operands = [control, 0x0000_0009];
    let mutation = run(0x2d, 0x02, &operands, &live)?;
    let Call::Rotate { request, .. } = nth_call(&mutation, 1)? else {
        return Err(io::Error::other("expected a rotate"));
    };
    assert_eq!(request.flags & 8, 0);
    Ok(())
}

#[test]
fn command_2d_rotate_operation_two_takes_a_map_object() -> io::Result<()> {
    let live = one();
    // frames 1, operation 2, control bit 0x400, name selector 1.
    let control = 0x0001_0402;
    let operands = [
        control,
        0x544F_4F52,
        0,
        0,
        0,
        bits(1.0),
        bits(2.0),
        bits(3.0),
    ];
    let mutation = run(0x2d, 0x04, &operands, &live)?;
    assert_eq!(mutation.words_consumed, 8);
    let Call::Rotate { request, .. } = nth_call(&mutation, 1)? else {
        return Err(io::Error::other("expected a rotate"));
    };
    let RotateTarget::MapObject { name, offset } = request.target else {
        return Err(io::Error::other("expected a map object"));
    };
    let NodeName::Inline(bytes) = name else {
        return Err(io::Error::other("expected an inline name"));
    };
    assert_eq!(&bytes[..4], b"ROOT");
    assert_eq!(offset.map(|value| value.as_array()), Some([1.0, 2.0, 3.0]));
    Ok(())
}

#[test]
fn command_2d_rotate_stand_operations() -> io::Result<()> {
    let live = one();
    let control = 0x0001_0C03;
    let operands = [control, 0x0000_0042, bits(1.0), bits(2.0), bits(3.0)];
    let mutation = run(0x2d, 0x00, &operands, &live)?;
    let Call::Rotate { request, .. } = nth_call(&mutation, 1)? else {
        return Err(io::Error::other("expected a rotate"));
    };
    let RotateTarget::StandVector {
        stand,
        offset,
        rotate_offset,
    } = request.target
    else {
        return Err(io::Error::other("expected a stand vector"));
    };
    assert_eq!(stand, 0x42);
    assert_eq!(offset.map(|value| value.as_array()), Some([1.0, 2.0, 3.0]));
    assert!(rotate_offset);

    let mutation = run(0x2d, 0x00, &[0x0001_000B, 0x0000_0042], &live)?;
    let Call::Rotate { request, .. } = nth_call(&mutation, 1)? else {
        return Err(io::Error::other("expected a rotate"));
    };
    assert_eq!(request.target, RotateTarget::StandPosture { stand: 0x42 });
    Ok(())
}

#[test]
fn command_2d_rotate_operation_six_halts() -> io::Result<()> {
    let live = one();
    let mutation = run(0x2d, 0x00, &[0x0001_0006], &live)?;
    let Call::Rotate { request, .. } = nth_call(&mutation, 1)? else {
        return Err(io::Error::other("expected a rotate"));
    };
    assert_eq!(request.target, RotateTarget::Halt);
    let halt = mutation
        .writes()
        .filter(|write| write.target == Target::Rotate(target(3, 7, 0)) && write.offset == 0x08)
        .last()
        .ok_or_else(|| io::Error::other("expected the halt write"))?;
    assert_eq!(halt.offset, 0x08);
    assert_eq!(halt.value, FieldValue::U32(3));
    Ok(())
}

#[test]
fn command_2d_rotate_operation_seven_uses_the_differ() -> io::Result<()> {
    let live = one();
    let mutation = run(0x2d, 0x00, &[0x0001_0007], &live)?;
    let Call::Rotate { request, .. } = nth_call(&mutation, 1)? else {
        return Err(io::Error::other("expected a rotate"));
    };
    assert_eq!(
        request.target,
        RotateTarget::CharacterDiffer { character: (7, 0) }
    );
    Ok(())
}

#[test]
fn command_2d_rotate_operation_eight_sets_a_posture() -> io::Result<()> {
    let live = one();
    let control = 0x0001_00C8;
    let operands = [control, bits(1.0), bits(2.0), bits(3.0), bits(4.0)];
    let mutation = run(0x2d, 0x00, &operands, &live)?;
    assert_eq!(mutation.words_consumed, 5);
    let Call::Rotate { request, .. } = nth_call(&mutation, 1)? else {
        return Err(io::Error::other("expected a rotate"));
    };
    assert_eq!(request.euler, [1.0, 2.0, 0.0]);
    assert_eq!(request.target, RotateTarget::Posture([3.0, 4.0, 0.0]));
    Ok(())
}

#[test]
fn command_2d_rotate_operation_fifteen_without_lanes_sets_no_target() -> io::Result<()> {
    let live = one();
    let mutation = run(0x2d, 0x00, &[0x0005_000F], &live)?;
    let Call::Rotate { request, .. } = nth_call(&mutation, 1)? else {
        return Err(io::Error::other("expected a rotate"));
    };
    assert_eq!(request.operation, 16);
    assert_eq!(request.target, RotateTarget::None);
    assert_eq!(mutation.unimplemented().count(), 0);

    // With a lane bit, operation 15 survives and forces flag bit 3.
    let mutation = run(0x2d, 0x00, &[0x0005_004F, bits(1.0)], &live)?;
    let Call::Rotate { request, .. } = nth_call(&mutation, 1)? else {
        return Err(io::Error::other("expected a rotate"));
    };
    assert_eq!(request.operation, 15);
    assert_eq!(request.flags & 8, 8);
    assert_eq!(
        request.target,
        RotateTarget::SelfCharacter { character: (7, 0) }
    );

    let mutation = run(0x2d, 0x00, &[0xFFFF_000F], &live)?;
    let Call::Rotate { request, .. } = nth_call(&mutation, 1)? else {
        return Err(io::Error::other("expected a rotate"));
    };
    assert_eq!(request.duration, -1.0);

    let mutation = run(0x2d, 0x00, &[0x0005_002F], &live)?;
    let Call::Rotate { request, .. } = nth_call(&mutation, 1)? else {
        return Err(io::Error::other("expected a rotate"));
    };
    assert_eq!(request.duration, 1.0);
    assert_eq!(request.postprocess, 2);

    // Command_2d 2D1F08: SetSpeedLimit is the last call, after SetMovePosture.
    let mutation = run(0x2d, 0x00, &[0x0005_1026, bits(3.0), bits(4.0)], &live)?;
    let calls: Vec<_> = mutation.calls().collect();
    let post = calls
        .iter()
        .position(|call| matches!(call, Call::RotatePostProcess { .. }))
        .ok_or_else(|| io::Error::other("expected a post-process"))?;
    assert!(matches!(
        calls.last(),
        Some(Call::RotateSpeedLimit {
            speed: 3.0,
            frames: 4.0,
            ..
        })
    ));
    assert!(post < calls.len() - 1);
    Ok(())
}

#[test]
fn command_2d_rotate_postprocess_zero_is_a_quaternion_product() -> io::Result<()> {
    let live = one();
    // Operation 6 sets a target without consuming any operand.
    let mutation = run(0x2d, 0x00, &[0x0001_0006], &live)?;
    assert_eq!(mutation.unimplemented().count(), 0);
    assert_eq!(
        nth_call(&mutation, 2)?,
        Call::RotatePostProcess {
            actor: target(3, 7, 0),
            request: RotatePostProcess::Product,
        }
    );
    assert_eq!(
        nth_call(&mutation, 3)?,
        Call::SetNodePosture {
            actor: target(3, 7, 0),
        }
    );
    let writes: Vec<_> = mutation.writes().collect();
    assert!(
        writes
            .iter()
            .any(|write| write.offset == 0x30 && write.value == FieldValue::CopyFrom(0x20))
    );
    assert!(
        writes
            .iter()
            .any(|write| write.offset == 0x40 && write.value == FieldValue::F32(1.0))
    );
    assert!(writes.iter().any(|write| write.offset == 0x0C));
    Ok(())
}

#[test]
fn command_2d_rotate_postprocess_one_runs_nothing() -> io::Result<()> {
    let live = one();
    let mutation = run(0x2d, 0x00, &[0x000F_0016], &live)?;
    let Call::Rotate { request, .. } = nth_call(&mutation, 1)? else {
        return Err(io::Error::other("expected a rotate"));
    };
    assert_eq!(request.postprocess, 1);
    assert_eq!(request.duration, 15.0);
    assert_eq!(
        nth_call(&mutation, 2)?,
        Call::RotatePostProcess {
            actor: target(3, 7, 0),
            request: RotatePostProcess::None,
        }
    );
    assert_eq!(mutation.calls().count(), 3);
    Ok(())
}

#[test]
fn command_2d_rotate_postprocess_two_and_three_move_the_posture() -> io::Result<()> {
    let live = one();
    let mutation = run(0x2d, 0x00, &[0x000F_0026], &live)?;
    assert_eq!(
        nth_call(&mutation, 2)?,
        Call::RotatePostProcess {
            actor: target(3, 7, 0),
            request: RotatePostProcess::MovePosture {
                flags: 0,
                frames: 15.0,
                controller: PostureController::Linear,
                dead_to_euler: true,
            },
        }
    );
    // Selector 3 with a continuous duration: the request says -1.0 forced to
    // 1.0, and the post-process says 65535.0.
    let mutation = run(0x2d, 0x00, &[0xFFFF_0036], &live)?;
    let Call::Rotate { request, .. } = nth_call(&mutation, 1)? else {
        return Err(io::Error::other("expected a rotate"));
    };
    assert_eq!(request.duration, 1.0);
    assert_eq!(
        nth_call(&mutation, 2)?,
        Call::RotatePostProcess {
            actor: target(3, 7, 0),
            request: RotatePostProcess::MovePosture {
                flags: 8,
                frames: 65535.0,
                controller: PostureController::Hermite,
                dead_to_euler: true,
            },
        }
    );
    Ok(())
}

#[test]
fn command_2d_option_arm_builds_a_head_look_command() -> io::Result<()> {
    let live = one();
    // frames 15, control bit 0x200, lane bits 6 and 7, mode 0.
    let control = 0x000F_02C0;
    let operands = [
        control,
        bits(0.1),
        bits(0.2),
        bits(1.0),
        bits(2.0),
        bits(3.0),
    ];
    let mutation = run(0x2d, 0x00, &operands, &live)?;
    assert_eq!(mutation.words_consumed, 6);
    assert_eq!(
        first_call(&mutation)?,
        Call::SetCharacterAttribute {
            actor: target(3, 7, 0),
            index: 3,
            value: 1,
        }
    );
    let writes: Vec<_> = mutation.writes().collect();
    assert_eq!(writes[0].offset, 0x28);
    assert_eq!(writes[0].value, FieldValue::F32(0.1));
    assert_eq!(writes[1].offset, 0x2C);
    assert_eq!(writes[1].value, FieldValue::F32(0.2));
    let Call::HeadLook { command, .. } = nth_call(&mutation, 1)? else {
        return Err(io::Error::other("expected a head-look command"));
    };
    assert_eq!(command.pitch_offset, Some(0.1));
    assert_eq!(command.yaw_offset, Some(0.2));
    let HeadLookRequest::Capture {
        target: look,
        postprocess,
        duration,
    } = command.request
    else {
        return Err(io::Error::other("expected a capture"));
    };
    assert_eq!(look, LookTarget::Vector([1.0, 2.0, 3.0]));
    assert_eq!(postprocess, 0);
    assert_eq!(duration, 15.0);

    let control = 0x000F_0201;
    let operands = [control, 0x0000_0009];
    let mutation = run(0x2d, 0x02, &operands, &live)?;
    let Call::HeadLook { command, .. } = nth_call(&mutation, 1)? else {
        return Err(io::Error::other("expected a head-look command"));
    };
    let HeadLookRequest::Capture { target: look, .. } = command.request else {
        return Err(io::Error::other("expected a capture"));
    };
    assert_eq!(
        look,
        LookTarget::Character {
            character: 9,
            variant: 0,
            offset: Default::default(),
        }
    );
    Ok(())
}

#[test]
fn command_2d_option_mode_two_is_a_map_object() -> io::Result<()> {
    let live = one();
    let control = 0x000F_0602;
    let operands = [control, bits(1.0), bits(2.0), bits(3.0)];
    let mutation = run(0x2d, 0x00, &operands, &live)?;
    let Call::HeadLook { command, .. } = nth_call(&mutation, 1)? else {
        return Err(io::Error::other("expected a head-look command"));
    };
    let HeadLookRequest::Capture { target: look, .. } = command.request else {
        return Err(io::Error::other("expected a capture"));
    };
    assert_eq!(
        look,
        LookTarget::MapObject {
            offset: lycoris_engine::head_look::CaptureOffset {
                vector: [1.0, 2.0, 3.0],
                local: false
            },
        }
    );
    assert_eq!(mutation.words_consumed, 4);
    Ok(())
}

#[test]
fn command_2d_option_mode_eight_adds_a_second_operand_per_lane() -> io::Result<()> {
    let live = one();
    // lane bits 6 and 7 set, mode 8.
    let control = 0x000F_02C8;
    let operands = [control, bits(1.0), bits(2.0), bits(10.0), bits(20.0)];
    let mutation = run(0x2d, 0x00, &operands, &live)?;
    assert_eq!(mutation.words_consumed, 5);
    let Call::HeadLook { command, .. } = nth_call(&mutation, 1)? else {
        return Err(io::Error::other("expected a head-look command"));
    };
    let HeadLookRequest::HeadAngle { pitch, yaw, flags } = command.request else {
        return Err(io::Error::other("expected a head angle"));
    };
    assert_eq!(pitch, 11.0);
    assert_eq!(yaw, 22.0);
    assert_eq!(flags, 0);
    Ok(())
}

#[test]
fn command_2d_option_mode_fifteen_clears_the_capture() -> io::Result<()> {
    let live = one();
    let mutation = run(0x2d, 0x00, &[0x000F_020F], &live)?;
    let calls: Vec<Call> = mutation.calls().cloned().collect();
    assert_eq!(
        calls[1],
        Call::CaptureInitialize {
            target: Target::Option(target(3, 7, 0)),
            reset_rotation: false,
        }
    );
    let writes: Vec<_> = mutation.writes().collect();
    assert_eq!(writes.len(), 4);
    assert_eq!(writes[0].offset, 0x10);
    assert_eq!(writes[3].offset, 0x1C);

    // Mode 3 has no arm: only the attribute call survives.
    let mutation = run(0x2d, 0x00, &[0x000F_0203], &live)?;
    assert_eq!(mutation.calls().count(), 1);
    assert_eq!(mutation.writes().count(), 0);
    Ok(())
}

#[test]
fn command_2d_look_duration_is_the_unsigned_high_halfword() -> io::Result<()> {
    let live = one();
    let capture_duration = |frames: u32| -> io::Result<f32> {
        let operands = [(frames << 16) | 0x0201, 0x0000_0009];
        let mutation = run(0x2d, 0x02, &operands, &live)?;
        let Call::HeadLook { command, .. } = nth_call(&mutation, 1)? else {
            return Err(io::Error::other("expected a head-look command"));
        };
        let HeadLookRequest::Capture { duration, .. } = command.request else {
            return Err(io::Error::other("expected a capture"));
        };
        Ok(duration)
    };

    assert_eq!(capture_duration(1)?, 1.0);
    assert_eq!(capture_duration(15)?, 15.0);
    assert_eq!(capture_duration(0xFFFE)?, 65534.0);

    assert_eq!(capture_duration(0x8000)?, 32768.0);

    assert_eq!(capture_duration(0xFFFF)?, -1.0);

    let mutation = run(0x2d, 0x02, &[0x0000_0201, 0x0000_0009], &live)?;
    assert_eq!(mutation.words_consumed, 1);
    assert!(
        !mutation
            .calls()
            .any(|call| matches!(call, Call::HeadLook { .. })),
        "a zero frame field is the stop path (0x002EFE00), not a zero duration"
    );
    assert_eq!(
        first_call(&mutation)?,
        Call::SetCharacterAttribute {
            actor: target(3, 7, 0),
            index: 3,
            value: 0,
        }
    );

    for (mode, extra) in [(0x0u32, 3usize), (0x2, 0)] {
        let operands = [0xFFFF_0200 | mode, bits(1.0), bits(2.0), bits(3.0)];
        let mutation = run(0x2d, 0x00, &operands[..1 + extra], &live)?;
        let Call::HeadLook { command, .. } = nth_call(&mutation, 1)? else {
            return Err(io::Error::other("expected a head-look command"));
        };
        let HeadLookRequest::Capture { duration, .. } = command.request else {
            return Err(io::Error::other("expected a capture"));
        };
        assert_eq!(duration, -1.0, "mode {mode} takes the same f22");
    }

    let operands = [0xFFFF_0211, 0x0000_0118];
    let mutation = run(0x2d, 0x02, &operands, &live)?;
    let Call::HeadLook { command, .. } = nth_call(&mutation, 1)? else {
        return Err(io::Error::other("expected a head-look command"));
    };
    let HeadLookRequest::Capture {
        target: look,
        postprocess,
        duration,
    } = command.request
    else {
        return Err(io::Error::other("expected a capture"));
    };
    assert_eq!(
        look,
        LookTarget::Character {
            character: 280,
            variant: 0,
            offset: Default::default(),
        }
    );
    assert_eq!(postprocess, 1);
    assert_eq!(duration, -1.0);
    Ok(())
}

// ---------------------------------------------------------------------------
// 0x2e / 0x2f / 0xa1
// ---------------------------------------------------------------------------

#[test]
fn the_two_actor_family_nops_do_nothing() -> io::Result<()> {
    for opcode in [0x2eu8, 0xa1] {
        let mutation = run(opcode, 0xFF, &[0xDEAD_BEEF], &one())?;
        assert_eq!(mutation, WorldMutation::default());
    }
    Ok(())
}

#[test]
fn command_2f_inverts_the_floor_follow_bit() -> io::Result<()> {
    let live = one();
    let mutation = run(0x2f, 0x00, &[0x0000_00FF, 0x0000_0003], &live)?;
    assert_eq!(mutation.words_consumed, 2);
    assert_eq!(
        first_call(&mutation)?,
        Call::SetCharaCollisionAttribute {
            actor: target(3, 7, 0),
            mask: 0xFF,
            value: 3,
        }
    );
    assert_eq!(
        nth_call(&mutation, 1)?,
        Call::SetCharacterAttribute {
            actor: target(3, 7, 0),
            index: 2,
            value: 1,
        }
    );
    let mutation = run(0x2f, 0x02, &[0, 0], &live)?;
    let Call::SetCharacterAttribute { value, .. } = nth_call(&mutation, 1)? else {
        return Err(io::Error::other("expected the attribute call"));
    };
    assert_eq!(value, 0);
    let mutation = run(0x2f, 0x00, &[0, 0], &[])?;
    let failure = mutation
        .failure()
        .ok_or_else(|| io::Error::other("expected a error"))?;
    assert_eq!(failure.line, 1590);
    Ok(())
}

#[test]
fn command_30_instant_form_snaps_and_inhibits() -> io::Result<()> {
    let live = one();
    // argument: source code 4 (`(arg >> 5) & 7`), no name, no offset.
    let argument = 4 << 5;
    let operands = [0x0000_0000, bits(1.0), bits(2.0), bits(3.0)];
    let mutation = run(0x30, argument, &operands, &live)?;
    assert_eq!(mutation.words_consumed, 4);
    let Call::SetCharaPosition { request, .. } = first_call(&mutation)? else {
        return Err(io::Error::other("expected a position set"));
    };
    assert_eq!(request.source, PositionSource::Inline);
    assert_eq!(
        request.inline.map(|value| value.as_array()),
        Some([1.0, 2.0, 3.0])
    );
    assert_eq!(
        nth_call(&mutation, 1)?,
        Call::InhibitionCharacter {
            actor: target(3, 7, 0),
        }
    );

    // No move class: the same arm, even with a non-zero duration.
    let mut without = one();
    without[0].move_class = false;
    let operands = [0x0000_001E, bits(1.0), bits(2.0), bits(3.0)];
    let mutation = run(0x30, argument, &operands, &without)?;
    assert!(matches!(
        first_call(&mutation)?,
        Call::SetCharaPosition { .. }
    ));
    Ok(())
}

#[test]
fn command_30_timed_form_asks_move_position() -> io::Result<()> {
    let live = one();
    let argument = 4 << 5;
    let operands = [0x0006_001E, bits(1.0), bits(2.0), bits(3.0)];
    let mutation = run(0x30, argument, &operands, &live)?;
    let Call::MovePosition {
        flags,
        duration,
        speed_is_distance_rate,
        ..
    } = first_call(&mutation)?
    else {
        return Err(io::Error::other("expected a MovePosition"));
    };
    assert_eq!(flags, 1);
    assert_eq!(duration, 30);
    assert!(!speed_is_distance_rate);

    let operands = [0x0000_001E, bits(1.0), bits(2.0), bits(3.0)];
    let mutation = run(0x30, argument, &operands, &live)?;
    let Call::MovePosition {
        flags,
        speed_is_distance_rate,
        ..
    } = first_call(&mutation)?
    else {
        return Err(io::Error::other("expected a MovePosition"));
    };
    assert_eq!(flags, 0);
    assert!(speed_is_distance_rate);
    Ok(())
}

#[test]
fn position_code_four_reads_three_floats() -> io::Result<()> {
    let operands = [
        bits(1.0),
        bits(2.0),
        bits(3.0),
        bits(0.5),
        bits(0.25),
        bits(0.125),
    ];
    let command = args(0x30, 0x00, &operands);
    let request = position_code(&command, 4, 0, 0, false, 0)?;
    assert_eq!(request.source, PositionSource::Inline);
    assert_eq!(request.words, 3);
    assert!(request.offset.is_none());
    let request = position_code(&command, 4, 0, 1, true, 0)?;
    assert_eq!(request.words, 6);
    assert_eq!(
        request.offset.map(|value| value.as_array()),
        Some([0.5, 0.25, 0.125])
    );
    assert!(request.ground_snap);
    Ok(())
}

#[test]
fn position_code_three_reads_a_stand_number() -> io::Result<()> {
    let operands = [0x0000_0042];
    let command = args(0x30, 0x00, &operands);
    let request = position_code(&command, 3, 0, 0, false, 0)?;
    assert_eq!(request.source, PositionSource::Stand);
    assert_eq!(request.stand, Some(0x42));
    assert_eq!(request.words, 1);
    Ok(())
}

#[test]
fn position_code_one_consumes_its_own_character_word() -> io::Result<()> {
    let operands = [0x0001_0009, 0x4441_4548, 0, 0, 0];
    let command = args(0x30, 0x00, &operands);
    let request = position_code(&command, 1, 1, 0, false, 0)?;
    assert_eq!(request.source, PositionSource::CharacterNode);
    assert_eq!(request.character, Some((9, 1)));
    assert_eq!(request.words, 5);
    let NodeName::Inline(bytes) = request.name else {
        return Err(io::Error::other("expected an inline name"));
    };
    assert_eq!(&bytes[..4], b"HEAD");

    let request = position_code(&command, 0, 0, 0, false, 0)?;
    assert_eq!(request.character, Some((7, 0)));
    assert_eq!(request.words, 0);
    Ok(())
}

#[test]
fn position_code_two_takes_a_background_node() -> io::Result<()> {
    let operands = [0x544F_4F52, 0, 0, 0];
    let command = args(0x30, 0x00, &operands);
    let request = position_code(&command, 2, 1, 0, false, 0)?;
    assert_eq!(request.source, PositionSource::BackgroundNode);
    assert!(request.character.is_none());
    assert_eq!(request.words, 4);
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
    // The record is paired with the `Unimplemented` that names the callee.
    let open = first_open(&mutation)?;
    assert_eq!(open.opcode, 0x31);
    assert_eq!(open.mode, SubMode::Whole);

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
fn command_31_bits_ten_and_eleven_toggle_the_flag() -> io::Result<()> {
    let live = one();
    for (selector, value) in [(1u32, 0u8), (2, 1)] {
        let mutation = run(0x31, 0x00, &[selector << 10], &live)?;
        assert_eq!(mutation.words_consumed, 1);
        let ActorRequest::AttributeSetup(setup) = first_request(&mutation)? else {
            return Err(io::Error::other("expected an attribute setup"));
        };
        assert_eq!(
            setup.writes,
            [AttributeWrite {
                offset: 0x0B,
                value: AttributeValue::Field {
                    shift: 6,
                    mask: 1,
                    value,
                },
                indirect: false,
            }]
        );
    }
    for selector in [0u32, 3] {
        let mutation = run(0x31, 0x00, &[selector << 10], &live)?;
        assert_eq!(mutation.words_consumed, 1);
        let ActorRequest::AttributeSetup(setup) = first_request(&mutation)? else {
            return Err(io::Error::other("expected an attribute setup"));
        };
        assert!(setup.writes.is_empty());
    }
    Ok(())
}

#[test]
fn command_31_bit_twelve_overrides_the_walk_collision() -> io::Result<()> {
    let live = one();
    let operands = [0x0000_1000, 0x0064_00C8, 0x0000_012C];
    let mutation = run(0x31, 0x00, &operands, &live)?;
    assert_eq!(mutation.words_consumed, 3);
    let ActorRequest::AttributeSetup(setup) = first_request(&mutation)? else {
        return Err(io::Error::other("expected an attribute setup"));
    };
    assert!(setup.writes.is_empty());
    assert_eq!(
        setup.walk,
        Some(WalkCollisionOverride {
            radius: 3.0,
            centre_x: 2.0,
            centre_z: 1.0,
            resetup: false,
        })
    );

    let mutation = run(0x31, 0x00, &[0x0000_1000, 0x0064_00C8, 0], &live)?;
    let ActorRequest::AttributeSetup(setup) = first_request(&mutation)? else {
        return Err(io::Error::other("expected an attribute setup"));
    };
    assert_eq!(setup.walk.map(|walk| walk.resetup), Some(true));

    // No collision class: the two words are still consumed, the record is not
    // touched.
    let mut without = one();
    without[0].collision_class = false;
    let mutation = run(0x31, 0x00, &operands, &without)?;
    assert_eq!(mutation.words_consumed, 3);
    let ActorRequest::AttributeSetup(setup) = first_request(&mutation)? else {
        return Err(io::Error::other("expected an attribute setup"));
    };
    assert!(setup.walk.is_none());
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

#[test]
fn command_32_507_1_hides_a_character_through_transparency_slot_one() -> io::Result<()> {
    let live = one();
    // The script's own argument is 1, which names the character in the first
    // operand (111); the fixture actor is resolved from the world instead, so
    // the operand list here starts at word 0 and the decode below is the same.
    for (to, bits_to) in [(0.0f32, 0u32), (1.0, bits(1.0))] {
        let mutation = run(0x32, 0x00, &[0x0000_0148, 0, bits_to], &live)?;
        assert_eq!(mutation.words_consumed, 3);
        let ActorRequest::AutoRate { actions, .. } = first_request(&mutation)? else {
            return Err(io::Error::other("expected an auto-rate request"));
        };
        assert_eq!(
            actions,
            vec![AutoRateAction::Play(AutoRatePlay {
                channel: AutoRateChannel::Transparent,
                with_child: false,
                flags: 0,
                mode: Some(1),
                duration: 0.0,
                from: None,
                to: AutoRateValue::Scalar(to),
                palette: None,
                name: NodeName::None,
            })]
        );
    }
    Ok(())
}

#[test]
fn command_32_stop_arms_cross_the_two_mode_fields() -> io::Result<()> {
    let live = one();
    let word0 = 0x0001_2531u32;
    let mutation = run(0x32, 0x00, &[word0, 0xFFFF_FFFF], &live)?;
    assert_eq!(mutation.words_consumed, 2);
    let ActorRequest::AutoRate { actions, .. } = first_request(&mutation)? else {
        return Err(io::Error::other("expected an auto-rate request"));
    };
    assert_eq!(
        actions,
        vec![
            AutoRateAction::Stop(AutoRateStop {
                channel: AutoRateChannel::Transparent,
                with_child: false,
                mode: Some(2),
            }),
            AutoRateAction::Stop(AutoRateStop {
                channel: AutoRateChannel::ColorRate,
                with_child: false,
                mode: Some(1),
            }),
            AutoRateAction::Stop(AutoRateStop {
                channel: AutoRateChannel::Scale,
                with_child: false,
                mode: None,
            }),
            AutoRateAction::Stop(AutoRateStop {
                channel: AutoRateChannel::PaletteMorph,
                with_child: false,
                mode: Some(-1),
            }),
            AutoRateAction::Stop(AutoRateStop {
                channel: AutoRateChannel::Visibility,
                with_child: false,
                mode: None,
            }),
        ]
    );
    assert!(mutation.unimplemented().next().is_none());
    assert!(matches!(first_call(&mutation)?, Call::AutoRate { .. }));

    // No stop bit at all: no record and nothing reported.
    let mutation = run(0x32, 0x00, &[0, 0xFFFF_FFFF], &live)?;
    assert_eq!(mutation.requests().count(), 0);
    assert_eq!(mutation.words_consumed, 2);
    Ok(())
}

#[test]
fn command_32_event_value_duration_reports_the_sign_test() -> io::Result<()> {
    let live = one();
    let mutation = run(0x32, 0x10, &[0x0003_6E6F, 0x0000_0042], &live)?;
    assert_eq!(mutation.words_consumed, 2);
    assert_eq!(first_call(&mutation)?, Call::GetEventValue { id: 0x42 });
    let open = first_open(&mutation)?;
    assert_eq!(open.opcode, 0x32);
    assert_eq!(
        open.mode,
        SubMode::Argument {
            shift: 4,
            mask: 1,
            value: 1,
        }
    );
    assert_eq!(mutation.requests().count(), 0);
    Ok(())
}

// ---------------------------------------------------------------------------
// 0x33 / 0x34
// ---------------------------------------------------------------------------

#[test]
fn command_33_sets_the_eyeball_number_and_the_move_type() -> io::Result<()> {
    let live = one();
    let mutation = run(0x33, 0x02, &[0x0000_0002], &live)?;
    assert_eq!(
        first_call(&mutation)?,
        Call::SetEyeBallNumber {
            actor: target(3, 7, 0),
            number: 2,
        }
    );
    for (selector, kind) in [(0u32, 0u8), (1, 1), (2, 2), (4, 3), (5, 4)] {
        let mutation = run(0x33, 0x04, &[selector << 8], &live)?;
        let Call::SetEyeMoveType { kind: actual, .. } = first_call(&mutation)? else {
            return Err(io::Error::other("expected an eye move type"));
        };
        assert_eq!(actual, kind);
    }
    // Selector six and above has no table entry.
    let mutation = run(0x33, 0x04, &[6 << 8], &live)?;
    assert_eq!(mutation.calls().count(), 0);
    Ok(())
}

#[test]
fn command_33_manual_eye_takes_two_signed_bytes() -> io::Result<()> {
    let live = one();
    // bytes 0xF0 (-16) and 0x20 (+32).
    let operands = [0x20F0_0300, bits(0.75)];
    let mutation = run(0x33, 0x04, &operands, &live)?;
    assert_eq!(mutation.words_consumed, 2);
    assert_eq!(
        first_call(&mutation)?,
        Call::SetEyeMoveManual {
            actor: target(3, 7, 0),
            direction: [-16.0, 32.0],
            speed: 0.75,
        }
    );
    Ok(())
}

#[test]
fn command_34_three_fields_use_ff_as_the_sentinel() -> io::Result<()> {
    let live = one();
    // face 3, blink 1, mouth 2; word1: mouth args 4 and 5, blink duration 20.
    let operands = [0x0002_0103, 0x0014_0504];
    let mutation = run(0x34, 0x00, &operands, &live)?;
    let writes: Vec<_> = mutation.writes().collect();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].target, Target::Option(target(3, 7, 0)));
    assert_eq!(writes[0].offset, 0x2C5);
    assert_eq!(writes[0].value, FieldValue::U8(3));
    assert_eq!(
        first_call(&mutation)?,
        Call::BlinkControl {
            actor: target(3, 7, 0),
            mode: 1,
            duration: 10.0,
        }
    );
    assert_eq!(
        nth_call(&mutation, 1)?,
        Call::MouthControl {
            actor: target(3, 7, 0),
            kind: 2,
            first: 4,
            second: 5,
        }
    );

    // All three sentinels: nothing at all.
    let mutation = run(0x34, 0x00, &[0x00FF_FFFF, 0], &live)?;
    assert_eq!(mutation.calls().count(), 0);
    assert_eq!(mutation.writes().count(), 0);
    Ok(())
}

#[test]
fn command_35_bit_zero_is_an_unsigned_timer() -> io::Result<()> {
    let live = one();

    let mutation = run(0x35, 0x00, &[0x0000_0001, 0x8000_0000], &live)?;
    assert_eq!(mutation.words_consumed, 2);
    let ActorRequest::LifeController(controller) = first_request(&mutation)? else {
        return Err(io::Error::other("expected a life controller"));
    };
    assert_eq!(
        controller,
        LifeController {
            actor: target(3, 7, 0),
            inhibit_delete: false,
            mask: 1,
            triggers: vec![LifeTriggerEntry {
                bit: 0,
                trigger: LifeTrigger::Timer {
                    seconds: 2_147_483_648.0,
                },
            }],
        }
    );
    let open = first_open(&mutation)?;
    assert_eq!(open.opcode, 0x35);
    assert_eq!(
        open.mode,
        SubMode::Operand {
            word: 0,
            shift: 0,
            mask: 0xFFFF_FFFF,
            value: 1,
        }
    );

    // Argument bit 4 is the inhibit bit.
    let mutation = run(0x35, 0x10, &[0x0000_0001, 0x0000_000A], &live)?;
    let ActorRequest::LifeController(controller) = first_request(&mutation)? else {
        return Err(io::Error::other("expected a life controller"));
    };
    assert!(controller.inhibit_delete);
    assert_eq!(
        controller.triggers[0].trigger,
        LifeTrigger::Timer { seconds: 10.0 }
    );

    let mutation = run(0x35, 0x00, &[0], &live)?;
    assert_eq!(mutation.words_consumed, 1);
    let ActorRequest::LifeController(controller) = first_request(&mutation)? else {
        return Err(io::Error::other("expected a life controller"));
    };
    assert_eq!(controller.mask, 0);
    assert!(controller.triggers.is_empty());

    // Bits 5-31 name no arm and consume no operand.
    let mutation = run(0x35, 0x00, &[0xFFFF_FFE0], &live)?;
    assert_eq!(mutation.words_consumed, 1);
    let ActorRequest::LifeController(controller) = first_request(&mutation)? else {
        return Err(io::Error::other("expected a life controller"));
    };
    assert!(controller.triggers.is_empty());

    let mutation = run(0x35, 0x00, &[0x0000_0001, 0], &[])?;
    let failure = mutation
        .failure()
        .ok_or_else(|| io::Error::other("expected a error"))?;
    assert_eq!(failure.line, 2163);
    assert_eq!(mutation.requests().count(), 0);
    Ok(())
}

#[test]
fn command_35_bits_one_to_four_are_character_conditions() -> io::Result<()> {
    let live = one();
    let operands = [
        0x0000_001E,
        0x0002_0009,
        0x0000_0000,
        0x0000_000B,
        0x0003_0000,
    ];
    let mutation = run(0x35, 0x00, &operands, &live)?;
    assert_eq!(mutation.words_consumed, 5);
    let ActorRequest::LifeController(controller) = first_request(&mutation)? else {
        return Err(io::Error::other("expected a life controller"));
    };
    assert_eq!(controller.mask, 0x1E);
    assert_eq!(
        controller.triggers,
        vec![
            LifeTriggerEntry {
                bit: 1,
                trigger: LifeTrigger::While {
                    character: (9, 2),
                    condition: 0x0001,
                },
            },
            LifeTriggerEntry {
                bit: 2,
                trigger: LifeTrigger::While {
                    character: (7, 0),
                    condition: 0x0020,
                },
            },
            LifeTriggerEntry {
                bit: 3,
                trigger: LifeTrigger::While {
                    character: (11, 0),
                    condition: 0x0010,
                },
            },
            LifeTriggerEntry {
                bit: 4,
                trigger: LifeTrigger::While {
                    character: (7, 3),
                    condition: 0x0080,
                },
            },
        ]
    );

    // A non-zero number goes through the abstraction rows; a zero one does
    // not, so no row can ever rewrite it.
    let abstraction = [
        AbstractionEntry {
            code: 9,
            number: 12,
            variant: 1,
        },
        AbstractionEntry {
            code: 0,
            number: 99,
            variant: 9,
        },
    ];
    let world = view(&live, &abstraction);
    let mutation = execute(&args(0x35, 0x00, &operands), &world).map_err(io::Error::from)?;
    let ActorRequest::LifeController(controller) = first_request(&mutation)? else {
        return Err(io::Error::other("expected a life controller"));
    };
    assert_eq!(
        controller.triggers[0].trigger,
        LifeTrigger::While {
            character: (12, 1),
            condition: 0x0001,
        }
    );
    assert_eq!(
        controller.triggers[1].trigger,
        LifeTrigger::While {
            character: (7, 0),
            condition: 0x0020,
        }
    );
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
fn command_36_query_fourteen_is_the_animation_signal() -> io::Result<()> {
    let live = one();
    let mutation = run(0x36, 0x00, &[0x000E_0042], &live)?;
    let Call::QueryNode { query, .. } = first_call(&mutation)? else {
        return Err(io::Error::other("expected a query"));
    };
    assert_eq!(query, NodeQuery::AnimationSignal);
    // 13 and every selector above 14 stay at zero.
    for selector in [13u32, 15, 200] {
        let mutation = run(0x36, 0x00, &[(selector << 16) | 0x42], &live)?;
        let Call::QueryNode { query, .. } = first_call(&mutation)? else {
            return Err(io::Error::other("expected a query"));
        };
        assert_eq!(query, NodeQuery::None);
    }
    Ok(())
}

#[test]
fn command_36_decodes_each_result_combination() -> io::Result<()> {
    let live = one();
    let expected = [
        (0u8, QueryCombine::Replace),
        (1, QueryCombine::Add),
        (2, QueryCombine::ReverseSubtract),
        (3, QueryCombine::Multiply),
        (4, QueryCombine::Divide),
        (5, QueryCombine::Modulo),
        (6, QueryCombine::And),
        (7, QueryCombine::Or),
    ];
    for (selector, combine) in expected {
        let mutation = run(0x36, selector << 2, &[0x0001_0042], &live)?;
        let query = mutation
            .calls()
            .find_map(|call| match call {
                Call::QueryNode { combine, .. } => Some(*combine),
                _ => None,
            })
            .ok_or_else(|| io::Error::other("expected a query"))?;
        assert_eq!(query, combine);
        // Every combine except Replace reads the destination value first.
        let reads = mutation
            .calls()
            .filter(|call| matches!(call, Call::GetEventValue { .. }))
            .count();
        assert_eq!(reads, usize::from(selector != 0));
    }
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
fn command_37_tail_subs_share_the_settings_word() -> io::Result<()> {
    let live = one();
    // bits 26-27 = 0 (clear), 28-29 = 1 (set), 30-31 = 2 (leave).
    let settings = 0x9000_0000u32;
    let expected = TailSettings {
        enabled: Some(false),
        virtual_9c: Some(true),
        no_draw: None,
    };
    for (sub, leading) in [
        (0u32, Vec::new()),
        (
            2,
            vec![ChrEffect::Delete {
                kind: ChrEffectKind::Tail,
                id: 0x42,
            }],
        ),
        (3, vec![ChrEffect::ClearTailPoints { id: 0x42 }]),
    ] {
        let operands = [(sub << 24) | 0x0001_0042, settings];
        let mutation = run(0x37, 0x00, &operands, &live)?;
        assert_eq!(mutation.words_consumed, 2);
        let ActorRequest::ChrEffect { actions, .. } = first_request(&mutation)? else {
            return Err(io::Error::other("expected a chr-effect request"));
        };
        let mut wanted = leading;
        wanted.push(ChrEffect::TailSettings {
            id: 0x42,
            settings: expected,
        });
        assert_eq!(actions, wanted);
        let Call::ChrEffect {
            actor,
            actions: called_actions,
        } = first_call(&mutation)?
        else {
            return Err(io::Error::other(
                "tail settings did not reach its ordered World owner",
            ));
        };
        assert_eq!(actor, target(3, 7, 0));
        assert_eq!(called_actions, wanted);
        assert!(mutation.unimplemented().next().is_none());
    }

    // Sub 4 has no arm: no settings word, no record.
    let mutation = run(0x37, 0x00, &[0x0401_0042, settings], &live)?;
    assert_eq!(mutation.words_consumed, 1);
    assert_eq!(mutation.requests().count(), 0);
    assert_eq!(mutation.effects.len(), 0);
    Ok(())
}

#[test]
fn command_37_creates_a_mosaic_filter() -> io::Result<()> {
    let live = one();
    // level byte 3 → level 2; settings level 5 → 4; `+0x27C` 100.
    let operands = [0x0102_0042, 0x0064_0503, 0x0032_0019];
    let mutation = run(0x37, 0x00, &operands, &live)?;
    assert_eq!(mutation.words_consumed, 3);
    let ActorRequest::ChrEffect { actions, .. } = first_request(&mutation)? else {
        return Err(io::Error::other("expected a chr-effect request"));
    };
    assert_eq!(
        actions,
        vec![
            ChrEffect::CreateMosaic {
                id: 0x42,
                name: NodeName::None,
                level: 2,
            },
            ChrEffect::MosaicSettings {
                id: 0x42,
                settings: MosaicSettings {
                    level: Some(4),
                    field_27c: Some(100.0),
                    field_26c: Some(25.0),
                    field_270: Some(50.0),
                },
            },
        ]
    );
    let open = first_open(&mutation)?;
    assert_eq!(
        open.mode,
        SubMode::Operand {
            word: 0,
            shift: 16,
            mask: 0xFF,
            value: 2,
        }
    );

    // A zero low byte reports and then continues.
    let mutation = run(0x37, 0x00, &[0x0102_0042, 0x0064_0500, 0x0032_0019], &live)?;
    assert_eq!(mutation.words_consumed, 3);
    let failure = mutation
        .failure()
        .ok_or_else(|| io::Error::other("expected a error"))?;
    assert_eq!(failure.line, 2590);
    assert_eq!(failure.code, 10027);
    let ActorRequest::ChrEffect { actions, .. } = first_request(&mutation)? else {
        return Err(io::Error::other("expected a chr-effect request"));
    };
    assert_eq!(
        actions[0],
        ChrEffect::CreateMosaic {
            id: 0x42,
            name: NodeName::None,
            level: 0,
        }
    );

    let mut without = one();
    without[0].handler = false;
    let named = [0x0102_0042, 0x4C49_4154, 0, 0, 0, 0x0064_0503, 0x0032_0019];
    let mutation = run(0x37, 0x02, &named, &without)?;
    assert_eq!(mutation.words_consumed, 5);
    let failure = mutation
        .failure()
        .ok_or_else(|| io::Error::other("expected a error"))?;
    assert_eq!(failure.line, 2582);
    assert_eq!(failure.code, 10009);
    Ok(())
}

#[test]
fn command_37_mosaic_settings_read_one_more_word() -> io::Result<()> {
    let live = one();
    let settings = 0x0064_0503u32;
    let next = 0x0032_0019u32;
    for (sub, leading) in [
        (0u32, Vec::new()),
        (
            2,
            vec![ChrEffect::Delete {
                kind: ChrEffectKind::Mosaic,
                id: 0x42,
            }],
        ),
    ] {
        let operands = [(sub << 24) | 0x0002_0042, settings, next];
        let mutation = run(0x37, 0x00, &operands, &live)?;
        assert_eq!(mutation.words_consumed, 3);
        let ActorRequest::ChrEffect { actions, .. } = first_request(&mutation)? else {
            return Err(io::Error::other("expected a chr-effect request"));
        };
        let mut wanted = leading;
        wanted.push(ChrEffect::MosaicSettings {
            id: 0x42,
            settings: MosaicSettings {
                level: Some(4),
                field_27c: Some(100.0),
                field_26c: Some(25.0),
                field_270: Some(50.0),
            },
        });
        assert_eq!(actions, wanted);
    }

    // Sub 5: `word0` is the settings word and word 1 is the extra one.
    let mutation = run(0x37, 0x00, &[0x0502_0042, next], &live)?;
    assert_eq!(mutation.words_consumed, 2);
    let ActorRequest::ChrEffect { actions, .. } = first_request(&mutation)? else {
        return Err(io::Error::other("expected a chr-effect request"));
    };
    assert_eq!(
        actions,
        vec![ChrEffect::MosaicSettings {
            id: 0x42,
            settings: MosaicSettings {
                level: None,
                field_27c: Some(1282.0),
                field_26c: Some(25.0),
                field_270: Some(50.0),
            },
        }]
    );

    // The two sentinels: a zero level byte and `0xFFFF` at `+0x27C`, and a
    // zero halfword in either lane of the extra word.
    let mutation = run(0x37, 0x00, &[0x0002_0042, 0xFFFF_0003, 0], &live)?;
    let ActorRequest::ChrEffect { actions, .. } = first_request(&mutation)? else {
        return Err(io::Error::other("expected a chr-effect request"));
    };
    assert_eq!(
        actions,
        vec![ChrEffect::MosaicSettings {
            id: 0x42,
            settings: MosaicSettings::default(),
        }]
    );
    Ok(())
}

#[test]
fn command_37_family_ff_sets_the_second_record_flag() -> io::Result<()> {
    let live = one();
    for (sub, value) in [(1u32, true), (2, false)] {
        let mutation = run(0x37, 0x00, &[(sub << 24) | 0x00FF_0042], &live)?;
        assert_eq!(mutation.words_consumed, 1);
        let ActorRequest::ChrEffect { actions, .. } = first_request(&mutation)? else {
            return Err(io::Error::other("expected a chr-effect request"));
        };
        assert_eq!(actions, vec![ChrEffect::SetSecondRecordFlag { value }]);
        let Call::ChrEffect {
            actor,
            actions: called_actions,
        } = first_call(&mutation)?
        else {
            return Err(io::Error::other(
                "ground flag did not reach its ordered World owner",
            ));
        };
        assert_eq!(actor, target(3, 7, 0));
        assert_eq!(called_actions, actions);
        assert!(mutation.unimplemented().next().is_none());
    }
    for sub in [0u32, 3] {
        let mutation = run(0x37, 0x00, &[(sub << 24) | 0x00FF_0042], &live)?;
        assert_eq!(mutation.words_consumed, 1);
        assert_eq!(mutation.requests().count(), 0);
        assert_eq!(mutation.effects.len(), 0);
    }
    // A family with no arm at all is the same silence.
    let mutation = run(0x37, 0x00, &[0x0103_0042], &live)?;
    assert_eq!(mutation.words_consumed, 1);
    assert_eq!(mutation.requests().count(), 0);
    Ok(())
}

// ---------------------------------------------------------------------------
// 0x38 / 0x39 / 0x3b
// ---------------------------------------------------------------------------

#[test]
fn command_38_packs_the_position_selectors_into_one_halfword() -> io::Result<()> {
    let live = one();
    // name selector 1 (four words), then control: code 0, name 0, offset 1,
    // snap 1, id 0x0033.
    let argument = 0x02;
    // code 0, name selector 0, offset mode 1, ground snap 1.
    let high = (1u32 << 4) | (1 << 6);
    let operands = [
        0x4C49_4154,
        0,
        0,
        0,
        (high << 16) | 0x0033,
        bits(1.0),
        bits(2.0),
        bits(3.0),
    ];
    let mutation = run(0x38, argument, &operands, &live)?;
    assert_eq!(mutation.words_consumed, 8);
    let Call::Particle {
        name, id, position, ..
    } = first_call(&mutation)?
    else {
        return Err(io::Error::other("expected a particle"));
    };
    assert_eq!(id, 0x33);
    let NodeName::Inline(bytes) = name else {
        return Err(io::Error::other("expected an inline name"));
    };
    assert_eq!(&bytes[..4], b"TAIL");
    assert_eq!(position.source, PositionSource::CharacterNode);
    assert!(position.ground_snap);
    assert_eq!(
        position.offset.map(|value| value.as_array()),
        Some([1.0, 2.0, 3.0])
    );

    let mut without = one();
    without[0].handler = false;
    let mutation = run(0x38, 0x00, &operands, &without)?;
    let failure = mutation
        .failure()
        .ok_or_else(|| io::Error::other("expected a error"))?;
    assert_eq!(failure.line, 2710);
    Ok(())
}

#[test]
fn command_39_enters_releases_and_writes_the_manager_byte() -> io::Result<()> {
    let mutation = run(0x39, 0x80, &[], &[])?;
    assert_eq!(first_call(&mutation)?, Call::EventLeaveEnterAll {});

    let operands = [0x0100_0009, 0x0000_0000];
    let mutation = run(0x39, 0x02 | 0x20, &operands, &[])?;
    assert_eq!(mutation.words_consumed, 2);
    let calls: Vec<Call> = mutation.calls().cloned().collect();
    assert_eq!(
        calls[0],
        Call::EventLeaveCharacter {
            character: (9, 0x100),
            release: false,
        }
    );

    assert_eq!(
        calls[1],
        Call::EventLeaveCharacter {
            character: (7, 0),
            release: false,
        }
    );
    let writes: Vec<_> = mutation.writes().collect();
    assert_eq!(writes[0].target, Target::EventLeaveManager);
    assert_eq!(writes[0].offset, 0x3FA);
    assert_eq!(writes[0].value, FieldValue::U8(0));

    let mutation = run(0x39, 0x81 | 0x40, &[0x0000_0009], &[])?;
    let Call::EventLeaveCharacter { release, .. } = first_call(&mutation)? else {
        return Err(io::Error::other("expected a release"));
    };
    assert!(release);
    let writes: Vec<_> = mutation.writes().collect();
    assert_eq!(writes[0].value, FieldValue::U8(1));
    Ok(())
}

#[test]
fn command_3b_blends_strong_motion() -> io::Result<()> {
    let live = one();
    let mutation = run(0x3b, 0x00, &[bits(12.0)], &live)?;
    assert_eq!(
        first_call(&mutation)?,
        Call::StrongMotionBlend {
            actor: target(3, 7, 0),
            value: 12.0,
        }
    );
    let mut without = one();
    without[0].handler = false;
    let mutation = run(0x3b, 0x00, &[bits(12.0)], &without)?;
    assert_eq!(mutation.calls().count(), 0);
    let mutation = run(0x3b, 0x00, &[bits(12.0)], &[])?;
    let failure = mutation
        .failure()
        .ok_or_else(|| io::Error::other("expected a error"))?;
    assert_eq!(failure.line, 2927);
    Ok(())
}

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

#[test]
fn command_3a_releases_and_optionally_restores() -> io::Result<()> {
    let live = one();
    for (word0, restore) in [(0x0000_0102u32, false), (0x0400_0102, true)] {
        let mutation = run(0x3a, 0x00, &[word0], &live)?;
        assert_eq!(mutation.words_consumed, 1);
        let ActorRequest::Capture(setup) = first_request(&mutation)? else {
            return Err(io::Error::other("expected a capture request"));
        };
        assert_eq!(setup.index, 2);
        assert_eq!(
            setup.operation,
            CaptureOperation::Release {
                restore_node: restore,
            }
        );
        let open = first_open(&mutation)?;
        assert_eq!(
            open.mode,
            SubMode::Operand {
                word: 0,
                shift: 8,
                mask: 0xFF,
                value: 1,
            }
        );
    }

    // Selector 2 writes the fields and does nothing else.
    let mutation = run(0x3a, 0x00, &[0x0000_0203], &live)?;
    let ActorRequest::Capture(setup) = first_request(&mutation)? else {
        return Err(io::Error::other("expected a capture request"));
    };
    assert_eq!(setup.index, 3);
    assert_eq!(setup.operation, CaptureOperation::None);
    assert!(mutation.unimplemented().next().is_some());
    Ok(())
}

#[test]
fn command_3a_index_four_and_up_does_nothing() -> io::Result<()> {
    let live = one();
    for index in [4u32, 5, 0xFF] {
        let mutation = run(0x3a, 0x00, &[index], &live)?;
        assert_eq!(mutation.words_consumed, 1);
        assert_eq!(mutation.requests().count(), 0);
        assert_eq!(mutation.effects.len(), 0);
    }
    // With argument bit 0 the character word is word 1, so two words stand.
    let mutation = run(0x3a, 0x01, &[0x0000_0004, 0x0000_0007], &live)?;
    assert_eq!(mutation.words_consumed, 2);
    assert_eq!(mutation.requests().count(), 0);

    let mutation = run(0x3a, 0x00, &[0x0000_0004], &[])?;
    let failure = mutation
        .failure()
        .ok_or_else(|| io::Error::other("expected a error"))?;
    assert_eq!(failure.line, 2822);
    assert_eq!(failure.code, 10008);
    Ok(())
}

// ---------------------------------------------------------------------------
// 0xa0 and the chara-put family
// ---------------------------------------------------------------------------

#[test]
fn command_a0_mode_one_skips_source_start_and_reads_four_endpoints() -> io::Result<()> {
    let live = one();
    let operands = [-999.0f32, 10.0, 20.0, 30.0, 40.0].map(f32::to_bits);
    let mutation = run(0xa0, 0x01, &operands, &live)?;
    assert_eq!(mutation.words_consumed, 5);
    assert_eq!(
        first_request(&mutation)?,
        ActorRequest::FallControl {
            actor: target(3, 7, 0),
            request: FallControl::FallStart {
                params: [10.0, 20.0, 30.0, 40.0],
            },
        }
    );
    assert_eq!(
        first_call(&mutation)?,
        Call::FallControl {
            actor: target(3, 7, 0),
            request: FallControl::FallStart {
                params: [10.0, 20.0, 30.0, 40.0]
            },
        }
    );
    assert_eq!(mutation.unimplemented().count(), 0);
    assert!(run(0xa0, 0x01, &operands[..4], &live).is_err());

    let mut without = one();
    without[0].move_class = false;
    let mutation = run(0xa0, 0x01, &operands, &without)?;
    assert_eq!(mutation.words_consumed, 0);
    assert_eq!(mutation.requests().count(), 0);
    assert!(mutation.effects.is_empty());
    assert!(
        run(0xa0, 0x01, &[], &without)?.effects.is_empty(),
        "missing Move returns before reading its unused parameter words"
    );

    let mutation = run(0xa0, 0x01, &operands, &[])?;
    assert_eq!(mutation.words_consumed, 0);
    assert_eq!(mutation.effects.len(), 0);
    assert!(mutation.failure().is_none());
    Ok(())
}

#[test]
fn command_a0_modes_four_and_five_drive_the_fall_control() -> io::Result<()> {
    let live = one();
    let mutation = run(0xa0, 0x04, &[], &live)?;
    assert_eq!(mutation.words_consumed, 0);
    assert_eq!(
        first_call(&mutation)?,
        Call::FallControl {
            actor: target(3, 7, 0),
            request: FallControl::Land,
        }
    );
    assert_eq!(
        first_request(&mutation)?,
        ActorRequest::FallControl {
            actor: target(3, 7, 0),
            request: FallControl::Land,
        }
    );
    assert_eq!(mutation.unimplemented().count(), 0);
    assert_eq!(mutation.effects.len(), 1);

    let mutation = run(0xa0, 0x05, &[bits(7.5)], &live)?;
    assert_eq!(mutation.words_consumed, 1);
    assert_eq!(
        first_request(&mutation)?,
        ActorRequest::FallControl {
            actor: target(3, 7, 0),
            request: FallControl::JumpDown { speed: 7.5 },
        }
    );
    assert_eq!(
        first_call(&mutation)?,
        Call::FallControl {
            actor: target(3, 7, 0),
            request: FallControl::JumpDown { speed: 7.5 },
        }
    );
    assert_eq!(mutation.unimplemented().count(), 0);
    assert_eq!(mutation.effects.len(), 1);

    // Land still reaches the conditional flag220 tail without a Move row.
    // JumpDown returns before that predicate when the row is absent.
    let mut without = one();
    without[0].move_class = false;
    let mutation = run(0xa0, 0x04, &[], &without)?;
    assert_eq!(mutation.requests().count(), 1);
    assert_eq!(mutation.calls().count(), 1);
    assert_eq!(
        first_call(&mutation)?,
        Call::FallControl {
            actor: target(3, 7, 0),
            request: FallControl::Land,
        }
    );
    assert_eq!(mutation.unimplemented().count(), 0);
    let mutation = run(0xa0, 0x05, &[bits(7.5)], &without)?;
    assert_eq!(mutation.words_consumed, 0);
    assert_eq!(mutation.requests().count(), 0);
    assert!(mutation.effects.is_empty());
    assert!(
        run(0xa0, 0x05, &[], &without)?.effects.is_empty(),
        "missing Move returns before reading the JumpDown speed"
    );
    Ok(())
}

#[test]
fn command_a0_modes_seven_to_nine_write_one_flag_bit() -> io::Result<()> {
    let live = one();
    for (mode, bit) in [(7u8, 2u8), (8, 3), (9, 4)] {
        for set in [false, true] {
            let argument = mode | if set { 0x80 } else { 0 };
            let mutation = run(0xa0, argument, &[], &live)?;
            assert_eq!(mutation.words_consumed, 0);
            assert_eq!(
                first_call(&mutation)?,
                Call::CharacterFlag {
                    actor: target(3, 7, 0),
                    bit,
                    set,
                }
            );
            assert_eq!(mutation.unimplemented().count(), 0);
        }
    }
    Ok(())
}

#[test]
fn command_a0_table_entries_zero_two_six_and_ten_are_no_ops() -> io::Result<()> {
    let live = one();
    for mode in [0u8, 2, 6, 10] {
        let mutation = run(0xa0, mode, &[0x1234_5678], &live)?;
        assert_eq!(mutation.words_consumed, 0);
        assert_eq!(mutation.requests().count(), 0);
        assert_eq!(mutation.effects.len(), 0);
    }
    for mode in [14u8, 20, 0x3F] {
        let mutation = run(0xa0, mode, &[0x1234_5678], &live)?;
        assert_eq!(mutation.words_consumed, 0);
        assert_eq!(mutation.effects.len(), 0);
    }
    Ok(())
}

#[test]
fn command_a0_battle_arms_report_their_table_entry() -> io::Result<()> {
    let live = one();
    for (mode, words) in [(3u8, 1usize), (12, 0), (13, 0)] {
        let mutation = run(0xa0, mode, &[0x0000_0000, 0, 0], &live)?;
        assert_eq!(mutation.words_consumed, words);
        assert_eq!(mutation.requests().count(), 0);
        let open = first_open(&mutation)?;
        assert_eq!(open.opcode, 0xa0);
        assert_eq!(
            open.mode,
            SubMode::Argument {
                shift: 0,
                mask: 0x3F,
                value: mode,
            }
        );
    }
    // Source word bits24/25/26 govern subject/Volty/victim. The parameter
    // alone consumes one word; only explicit identities add operand words.
    for (word0, words) in [
        (0u32, 1usize),
        (0x0100_0000, 2),
        (0x0400_0000, 1),
        (0x0600_0000, 2),
        (0x0700_0000, 3),
        (0x0000_0700, 1),
    ] {
        let mutation = run(0xa0, 11, &[word0, 0, 0], &live)?;
        assert_eq!(mutation.words_consumed, words);
        assert!(mutation.unimplemented().next().is_some());
    }
    Ok(())
}

#[test]
fn chara_put_family_attaches_queries_and_sets() -> io::Result<()> {
    let mutation = run(0xe0, 0x01, &[0x0002_0009, 0x0000_0011], &[])?;
    assert_eq!(mutation.words_consumed, 2);
    assert_eq!(
        first_call(&mutation)?,
        Call::AttachLifeFlag {
            character: (9, 2),
            group: 0x11,
        }
    );

    for (argument, query) in [
        (0u8, CharaPutQuery::Total),
        (1, CharaPutQuery::Live),
        (2, CharaPutQuery::DefaultLive),
        (3, CharaPutQuery::Zero),
    ] {
        let mutation = run(0xe1, argument, &[0x0007_0042], &[])?;
        let Call::CharaPutQuery {
            query: actual,
            group,
            value_id,
            ..
        } = first_call(&mutation)?
        else {
            return Err(io::Error::other("expected a chara-put query"));
        };
        assert_eq!(actual, query);
        assert_eq!(group, 7);
        assert_eq!(value_id, 0x42);
    }

    let mutation = run(0xe2, 0x00, &[0x0007_0042], &[])?;
    assert_eq!(
        first_call(&mutation)?,
        Call::SetGroupLiveFlagNumber {
            group: 7,
            value_id: 0x42,
        }
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// The open handlers, and the table itself
// ---------------------------------------------------------------------------

#[test]
fn an_unowned_opcode_names_the_shared_default() -> io::Result<()> {
    let world = view(&[], &[]);
    assert!(!owns(0x40));
    let error = execute(&args(0x40, 0x00, &[]), &world)
        .err()
        .ok_or_else(|| io::Error::other("expected an Unimplemented"))?;
    assert_eq!(error.mode, SubMode::Whole);
    Ok(())
}

#[test]
fn command_2d_carries_the_capture_offsets_frame_flag() -> io::Result<()> {
    use lycoris_engine::head_look::CaptureOffset;
    let live = one();
    // Mode 1, no 0x400 operand, bit 11 clear: a zero offset in world frame.
    let control = 0x000F_0201;
    let operands = [control, 0x0000_0009];
    let mutation = run(0x2d, 0x02, &operands, &live)?;
    let Call::HeadLook { command, .. } = nth_call(&mutation, 1)? else {
        return Err(io::Error::other("expected a head-look command"));
    };
    let HeadLookRequest::Capture { target: look, .. } = command.request else {
        return Err(io::Error::other("expected a capture"));
    };
    assert_eq!(
        look,
        LookTarget::Character {
            character: 9,
            variant: 0,
            offset: CaptureOffset {
                vector: [0.0, 0.0, 0.0],
                local: false
            },
        }
    );

    // The same command with bit 11 set: still no operand, still a zero vector,
    // but the flag is now on.
    let control = 0x000F_0A01;
    let operands = [control, 0x0000_0009];
    let mutation = run(0x2d, 0x02, &operands, &live)?;
    let Call::HeadLook { command, .. } = nth_call(&mutation, 1)? else {
        return Err(io::Error::other("expected a head-look command"));
    };
    let HeadLookRequest::Capture { target: look, .. } = command.request else {
        return Err(io::Error::other("expected a capture"));
    };
    assert_eq!(
        look,
        LookTarget::Character {
            character: 9,
            variant: 0,
            offset: CaptureOffset {
                vector: [0.0, 0.0, 0.0],
                local: true
            },
        }
    );

    // Mode 2 with both bits: the three floats and the frame flag together.
    let control = 0x000F_0E02;
    let operands = [control, bits(1.0), bits(2.0), bits(3.0)];
    let mutation = run(0x2d, 0x00, &operands, &live)?;
    let Call::HeadLook { command, .. } = nth_call(&mutation, 1)? else {
        return Err(io::Error::other("expected a head-look command"));
    };
    let HeadLookRequest::Capture { target: look, .. } = command.request else {
        return Err(io::Error::other("expected a capture"));
    };
    assert_eq!(
        look,
        LookTarget::MapObject {
            offset: CaptureOffset {
                vector: [1.0, 2.0, 3.0],
                local: true
            },
        }
    );
    assert_eq!(mutation.words_consumed, 4);
    Ok(())
}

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
